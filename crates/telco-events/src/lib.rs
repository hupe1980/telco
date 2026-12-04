//! The events telco emits, as a contract a subscriber can build on.
//!
//! One constant per type, so a producer cannot misspell one and a subscriber matches
//! the same spelling; each service refuses a type spelled as a literal anywhere else. The
//! [`CloudEvent`] envelope reads and writes the wire form, and [`matches()`] is the
//! subscription-pattern matcher the feed's `types` filter uses.
//!
//! No I/O, no clock: `serde`, `uuid` and `time` only.
//!
//! ```
//! use telco_events::{CloudEvent, bill, matches};
//!
//! let page = r#"{"specversion":"1.0","id":"0193a4e2-7c1a-7000-8000-000000000001",
//!   "source":"urn:telco:billd","type":"de.telco.bill.sealed","subject":"bill/42",
//!   "time":"2026-11-01T05:00:00Z","datacontenttype":"application/json",
//!   "dataschema":"https://hupe1980.github.io/telco/schemas/events/v1/de.telco.bill.sealed.json",
//!   "partitionkey":"bill/42","dataclassification":"confidential","dataregulation":"GDPR",
//!   "datacategory":"standard","businessdate":"2026-11-01","data":{"number":"RE-2026-000042"}}"#;
//! let event: CloudEvent = serde_json::from_str(page)?;
//! assert_eq!(event.kind, bill::SEALED);
//! assert!(matches("de.telco.bill.*", &event.kind));
//! assert_eq!(event.partitionkey.as_deref(), Some("bill/42"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! - Every type is `de.telco.<aggregate>.<fact>`: lowercase, the words of a segment
//!   joined with `-`. `de.telco.*` is telco's namespace; nothing else emits under it,
//!   and telco emits under no other.
//! - A fact is named for what happened, in the past: `sealed`, `plan-changed`.
//!   (`renewal-notice-due` is the one deadline that fell due.)
//! - Data carries ids, states, dates and rule ids — never a name, an address, an amount
//!   or an identifier value.
//!
//! In [`matches()`], `*` is any run of characters.
//!
//! # The contract with subscribers
//!
//! - a type is never renamed or removed; a fact that changes meaning gets a new type;
//! - `data` only gains optional fields;
//! - every event is a [`CloudEvent`] 1.0 envelope, the same on the feed and on a
//!   webhook: a subscriber de-duplicates on `source` and `id`, events with the same
//!   `partitionkey` come in order, and a feed reader pages with the feed's `next`;
//! - every event carries its classification (`dataclassification`, `dataregulation`,
//!   `datacategory`) from the catalogue: telco's data names a customer's account,
//!   contract or bill by id, so every type is `confidential` personal data under GDPR.

#[cfg(feature = "webhook")]
pub mod webhook;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

/// The typed data of one event type. Emit it with [`Payload::of`]; read it with
/// [`CloudEvent::data`].
pub trait Event: serde::Serialize + serde::de::DeserializeOwned {
    /// The `type` attribute this payload belongs to.
    const TYPE: &'static str;
}

/// An event's type and data, made only from a typed payload: what a producer hands to
/// its outbox. There is no other way to build one, so the data always matches its type.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload {
    kind: &'static str,
    data: serde_json::Value,
}

impl Payload {
    /// The payload of `event`.
    ///
    /// # Panics
    /// Never: every payload type serialises to a JSON object (checked by this crate's tests).
    #[must_use]
    pub fn of<E: Event>(event: &E) -> Self {
        Self {
            kind: E::TYPE,
            data: serde_json::to_value(event).expect("a payload serialises"),
        }
    }

    /// The `type` attribute.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        self.kind
    }

    /// The data as JSON.
    #[must_use]
    pub const fn data(&self) -> &serde_json::Value {
        &self.data
    }
}

/// A calendar date on the wire: `YYYY-MM-DD`.
mod date {
    use serde::{Deserialize, Deserializer, Serializer};

    const FORMAT: &[time::format_description::FormatItem<'static>] =
        time::macros::format_description!("[year]-[month]-[day]");

    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's `with` passes a reference"
    )]
    pub fn serialize<S: Serializer>(d: &time::Date, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&d.format(FORMAT).map_err(serde::ser::Error::custom)?)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<time::Date, D::Error> {
        let s = <&str>::deserialize(d)?;
        time::Date::parse(s, FORMAT).map_err(serde::de::Error::custom)
    }
}

/// How a date appears in a schema.
#[cfg(feature = "schema")]
struct Day;

#[cfg(feature = "schema")]
impl schemars::JsonSchema for Day {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Date".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "format": "date", "examples": ["2026-10-05"] })
    }
}

/// `de.telco.bill.*` — emitted by billd.
pub mod bill {
    /// `de.telco.bill.credited`: A Stornorechnung cancelled a bill: id, number, the cited number.
    pub const CREDITED: &str = "de.telco.bill.credited";

    /// `de.telco.bill.held`: A bill could not be sealed: the refusal code, the failed e-invoice rules, and the one field that fixes it.
    pub const HELD: &str = "de.telco.bill.held";

    /// `de.telco.bill.sealed`: A bill was sealed: id, number, kind, billing account.
    pub const SEALED: &str = "de.telco.bill.sealed";

    /// The Stornorechnung.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Credited {
        /// The Stornorechnung.
        pub id: uuid::Uuid,
        /// Its number (`ST-2026-000001`).
        pub number: String,
        /// The number of the bill it cancels.
        pub cites: String,
    }

    impl crate::Event for Credited {
        const TYPE: &'static str = CREDITED;
    }

    /// A month that waits.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Held {
        /// The account whose month waits.
        pub billing_account: uuid::Uuid,
        /// The month, `YYYY-MM`.
        pub period: String,
        /// The refusal code (`bill.einvoice-invalid`).
        pub code: String,
        /// The failed EN 16931 / XRechnung rule ids, for an e-invoice.
        pub rules: Vec<String>,
        /// The one field that fixes it, when telco knows.
        pub fix: Option<Fix>,
    }

    impl crate::Event for Held {
        const TYPE: &'static str = HELD;
    }

    /// A sealed bill.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Sealed {
        /// The bill.
        pub id: uuid::Uuid,
        /// Its number (`RE-2026-000042`).
        pub number: String,
        /// `invoice` or `final`.
        pub kind: String,
        /// The account it bills.
        pub billing_account: uuid::Uuid,
    }

    impl crate::Event for Sealed {
        const TYPE: &'static str = SEALED;
    }

    /// The one field that fixes a held bill, and the operation that sets it.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Fix {
        /// The field (`invoice_email`, `buyer_reference`, `book_version`).
        pub field: String,
        /// What sets it.
        pub operation: String,
    }
}

/// `de.telco.billing-account.*` — emitted by contractd.
pub mod billing_account {
    /// `de.telco.billing-account.changed`: How the account pays or where its invoices go changed: id, the field, from when.
    pub const CHANGED: &str = "de.telco.billing-account.changed";

    /// `de.telco.billing-account.created`: A billing account was created.
    pub const CREATED: &str = "de.telco.billing-account.created";

    /// A dated change of the account.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Changed {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `payment_method` or `invoice_email`.
        pub field: String,
        /// From when it applies.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub from: time::Date,
    }

    impl crate::Event for Changed {
        const TYPE: &'static str = CHANGED;
    }

    /// A new billing account.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Created {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The customer it belongs to.
        pub customer: uuid::Uuid,
    }

    impl crate::Event for Created {
        const TYPE: &'static str = CREATED;
    }
}

/// `de.telco.contract.*` — emitted by contractd.
pub mod contract {
    /// `de.telco.contract.approved`: The consumer approved the contract summary (TKG § 54 Abs. 3).
    pub const APPROVED: &str = "de.telco.contract.approved";

    /// `de.telco.contract.created`: A contract was created.
    pub const CREATED: &str = "de.telco.contract.created";

    /// `de.telco.contract.ended`: The contract ended.
    pub const ENDED: &str = "de.telco.contract.ended";

    /// `de.telco.contract.renewal-notice-due`: The renewal notice is due (TKG § 56 Abs. 3). Emitted once.
    pub const RENEWAL_NOTICE_DUE: &str = "de.telco.contract.renewal-notice-due";

    /// `de.telco.contract.renewed`: The initial term ended without a termination; the contract runs on indefinitely.
    pub const RENEWED: &str = "de.telco.contract.renewed";

    /// `de.telco.contract.term-extended`: An add-on extended the term with explicit consent (TKG § 66 Abs. 3).
    pub const TERM_EXTENDED: &str = "de.telco.contract.term-extended";

    /// `de.telco.contract.termination-received`: A termination arrived; the data carries the effective date and the rule that decided it.
    pub const TERMINATION_RECEIVED: &str = "de.telco.contract.termination-received";

    /// `de.telco.contract.voided`: An unapproved contract was voided; nothing is billed.
    pub const VOIDED: &str = "de.telco.contract.voided";

    /// The approval in text form `[TKG § 54 Abs. 3]`.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Approved {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `effective`.
        pub state: String,
    }

    impl crate::Event for Approved {
        const TYPE: &'static str = APPROVED;
    }

    /// A new contract.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Created {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `effective` or `awaiting_approval`.
        pub state: String,
    }

    impl crate::Event for Created {
        const TYPE: &'static str = CREATED;
    }

    /// The contract ended.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Ended {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// Its last day.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub ended_on: time::Date,
    }

    impl crate::Event for Ended {
        const TYPE: &'static str = ENDED;
    }

    /// The renewal notice is due `[TKG § 56 Abs. 3]`; emitted once.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct RenewalNoticeDue {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The last day a termination must arrive.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub last_day_to_cancel: time::Date,
        /// The end of the minimum term.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub initial_term_end: time::Date,
    }

    impl crate::Event for RenewalNoticeDue {
        const TYPE: &'static str = RENEWAL_NOTICE_DUE;
    }

    /// The contract runs on indefinitely.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Renewed {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The first day after the minimum term.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub renewed_on: time::Date,
        /// The rule that decided (`DE-TKG-56-3-renewed`).
        pub rule: String,
    }

    impl crate::Event for Renewed {
        const TYPE: &'static str = RENEWED;
    }

    /// The term was extended with consent `[TKG § 66 Abs. 3]`.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct TermExtended {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The new initial term in months.
        pub initial_months: u32,
        /// The rule that allowed it.
        pub rule: String,
    }

    impl crate::Event for TermExtended {
        const TYPE: &'static str = TERM_EXTENDED;
    }

    /// A termination arrived.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct TerminationReceived {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The day the contract ends.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub effective_on: time::Date,
        /// Why that day: `end-of-initial-term`, `renewed-one-month`, `requested`.
        pub basis: String,
        /// The rule that decided, when one did.
        pub rule: Option<String>,
    }

    impl crate::Event for TerminationReceived {
        const TYPE: &'static str = TERMINATION_RECEIVED;
    }

    /// An unapproved contract was voided.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Voided {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `voided`.
        pub state: String,
    }

    impl crate::Event for Voided {
        const TYPE: &'static str = VOIDED;
    }
}

/// `de.telco.customer.*` — emitted by contractd.
pub mod customer {
    /// `de.telco.customer.created`: A customer was created.
    pub const CREATED: &str = "de.telco.customer.created";

    /// `de.telco.customer.moved`: The customer moved: id, from when. Bills sealed before keep the old address.
    pub const MOVED: &str = "de.telco.customer.moved";

    /// A new customer.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Created {
        /// The aggregate.
        pub id: uuid::Uuid,
    }

    impl crate::Event for Created {
        const TYPE: &'static str = CREATED;
    }

    /// The customer moved; read the new address from contractd.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Moved {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// From when the new address applies.
        #[serde(with = "crate::date")]
        #[cfg_attr(feature = "schema", schemars(with = "crate::Day"))]
        pub from: time::Date,
    }

    impl crate::Event for Moved {
        const TYPE: &'static str = MOVED;
    }
}

/// `de.telco.subscription.*` — emitted by contractd.
pub mod subscription {
    /// An operator approved the statutory compensation for a missed appointment.
    pub const APPOINTMENT_CREDIT_APPROVED: &str =
        "de.telco.subscription.appointment-credit-approved";

    /// Identifiers for retrieving the immutable award from the source.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct AppointmentCreditApproved {
        /// The subscription on which the visit was agreed.
        pub id: uuid::Uuid,
        /// The appointment case that owns the award.
        pub case_id: uuid::Uuid,
    }

    impl crate::Event for AppointmentCreditApproved {
        const TYPE: &'static str = APPOINTMENT_CREDIT_APPROVED;
    }

    /// A reviewer approved compensation for a complete service outage.
    pub const OUTAGE_CREDIT_APPROVED: &str = "de.telco.subscription.outage-credit-approved";

    /// Identifies the frozen outage award at the contract service.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct OutageCreditApproved {
        /// Subscription affected by the outage.
        pub id: uuid::Uuid,
        /// Outage case that owns the award.
        pub case_id: uuid::Uuid,
    }

    impl crate::Event for OutageCreditApproved {
        const TYPE: &'static str = OUTAGE_CREDIT_APPROVED;
    }

    /// `de.telco.subscription.activated`: The service works from this day; billing starts.
    pub const ACTIVATED: &str = "de.telco.subscription.activated";

    /// `de.telco.subscription.created`: A subscription was ordered.
    pub const CREATED: &str = "de.telco.subscription.created";

    /// `de.telco.subscription.ended`: The subscription ended.
    pub const ENDED: &str = "de.telco.subscription.ended";

    /// `de.telco.subscription.identifier-assigned`: A line id, number or key was assigned from a date.
    pub const IDENTIFIER_ASSIGNED: &str = "de.telco.subscription.identifier-assigned";

    /// `de.telco.subscription.plan-changed`: The plan changes from a date.
    pub const PLAN_CHANGED: &str = "de.telco.subscription.plan-changed";

    /// `de.telco.subscription.restricted`: The service was restricted.
    pub const RESTRICTED: &str = "de.telco.subscription.restricted";

    /// `de.telco.subscription.restriction-lifted`: A restriction was lifted.
    pub const RESTRICTION_LIFTED: &str = "de.telco.subscription.restriction-lifted";

    /// `de.telco.subscription.termination-scheduled`: The contract was terminated; the subscription ends on the effective date.
    pub const TERMINATION_SCHEDULED: &str = "de.telco.subscription.termination-scheduled";

    /// `de.telco.subscription.voided`: The subscription was voided with its contract.
    pub const VOIDED: &str = "de.telco.subscription.voided";

    /// The service works; billing starts.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Activated {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `active`.
        pub state: String,
    }

    impl crate::Event for Activated {
        const TYPE: &'static str = ACTIVATED;
    }

    /// A subscription was ordered.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Created {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The contract it belongs to.
        pub contract: uuid::Uuid,
        /// `ordered`.
        pub state: String,
    }

    impl crate::Event for Created {
        const TYPE: &'static str = CREATED;
    }

    /// The subscription ended.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Ended {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `ended`.
        pub state: String,
    }

    impl crate::Event for Ended {
        const TYPE: &'static str = ENDED;
    }

    /// An identifier was assigned; its value stays in contractd.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct IdentifierAssigned {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `line-id`, `msisdn`, `imsi` or `api-key`.
        pub kind: String,
    }

    impl crate::Event for IdentifierAssigned {
        const TYPE: &'static str = IDENTIFIER_ASSIGNED;
    }

    /// The plan changes.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct PlanChanged {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// The new plan id.
        pub plan: String,
        /// The price-book version it is billed from.
        pub book_version: String,
    }

    impl crate::Event for PlanChanged {
        const TYPE: &'static str = PLAN_CHANGED;
    }

    /// The service was restricted.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Restricted {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `restricted`.
        pub state: String,
    }

    impl crate::Event for Restricted {
        const TYPE: &'static str = RESTRICTED;
    }

    /// A restriction was lifted.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct RestrictionLifted {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `active`.
        pub state: String,
    }

    impl crate::Event for RestrictionLifted {
        const TYPE: &'static str = RESTRICTION_LIFTED;
    }

    /// The subscription will end with its contract.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct TerminationScheduled {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `terminating`.
        pub state: String,
    }

    impl crate::Event for TerminationScheduled {
        const TYPE: &'static str = TERMINATION_SCHEDULED;
    }

    /// The subscription was voided.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Voided {
        /// The aggregate.
        pub id: uuid::Uuid,
        /// `voided`.
        pub state: String,
    }

    impl crate::Event for Voided {
        const TYPE: &'static str = VOIDED;
    }
}

/// `de.telco.test.*` — what a webhook's test sends.
pub mod test {
    /// `de.telco.test.ping`: A test delivery to one webhook, sent on request; never on the feed.
    pub const PING: &str = "de.telco.test.ping";

    /// A test delivery: nothing happened; the endpoint answered.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct Ping {
        /// The webhook the test was sent to.
        pub webhook: String,
    }

    impl crate::Event for Ping {
        const TYPE: &'static str = PING;
    }
}

/// Usage batch completion from usaged.
pub mod usage {
    /// A redacted receipt is ready for a completed batch.
    pub const BATCH_RECONCILED: &str = "de.telco.usage.batch-reconciled";

    /// The reference of the receipt, readable under the caller's own role.
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
    #[serde(deny_unknown_fields)]
    pub struct BatchReconciled {
        /// The batch UUID.
        pub id: uuid::Uuid,
    }
    impl crate::Event for BatchReconciled {
        const TYPE: &'static str = BATCH_RECONCILED;
    }
}

/// The registry: every type in one list, so the catalogue, the strict reader and the
/// schemas cannot disagree.
macro_rules! registry {
    ($(($ty:ty, $source:expr, $meaning:literal)),* $(,)?) => {
        /// Every type, in order.
        pub const ALL: &[&str] = &[$(<$ty as Event>::TYPE),*];

        /// Every type with its emitter and meaning, in the order of [`ALL`].
        pub const CATALOGUE: &[Type] = &[$(Type { name: <$ty as Event>::TYPE, source: $source, meaning: $meaning }),*];

        /// Reads `data` strictly as the payload of `kind`: an unknown type, a missing field
        /// or a field the type does not declare is refused.
        ///
        /// # Errors
        /// [`DataError`] naming what did not fit.
        pub fn validate(kind: &str, data: &serde_json::Value) -> Result<(), DataError> {
            $(
                if kind == <$ty as Event>::TYPE {
                    return <$ty as serde::Deserialize>::deserialize(data)
                        .map(|_| ())
                        .map_err(|e| DataError::Invalid { kind: kind.to_owned(), reason: e.to_string() });
                }
            )*
            Err(DataError::UnknownType(kind.to_owned()))
        }

        /// The JSON Schema of `kind`'s data (draft 2020-12).
        #[cfg(feature = "schema")]
        #[must_use]
        pub fn schema(kind: &str) -> Option<schemars::Schema> {
            $(
                if kind == <$ty as Event>::TYPE {
                    let mut s = schemars::schema_for!($ty);
                    s.insert("$id".to_owned(), dataschema(kind).into());
                    s.insert("title".to_owned(), kind.into());
                    s.insert("description".to_owned(), $meaning.into());
                    let object = s.ensure_object();
                    object.sort_keys();
                    for value in object.values_mut() {
                        value.sort_all_objects();
                    }
                    return Some(s);
                }
            )*
            None
        }
    };
}

registry![
    (
        test::Ping,
        sources::ANY,
        "A test delivery to one webhook, sent on request; never on the feed."
    ),
    (
        bill::Credited,
        sources::BILLD,
        "A Stornorechnung cancelled a bill: id, number, the cited number."
    ),
    (
        bill::Held,
        sources::BILLD,
        "A bill could not be sealed: the refusal code, the failed e-invoice rules, and the one field that fixes it."
    ),
    (
        bill::Sealed,
        sources::BILLD,
        "A bill was sealed: id, number, kind, billing account."
    ),
    (
        billing_account::Changed,
        sources::CONTRACTD,
        "How the account pays or where its invoices go changed: id, the field, from when."
    ),
    (
        billing_account::Created,
        sources::CONTRACTD,
        "A billing account was created."
    ),
    (
        contract::Approved,
        sources::CONTRACTD,
        "The consumer approved the contract summary (TKG § 54 Abs. 3)."
    ),
    (
        contract::Created,
        sources::CONTRACTD,
        "A contract was created."
    ),
    (contract::Ended, sources::CONTRACTD, "The contract ended."),
    (
        contract::RenewalNoticeDue,
        sources::CONTRACTD,
        "The renewal notice is due (TKG § 56 Abs. 3). Emitted once."
    ),
    (
        contract::Renewed,
        sources::CONTRACTD,
        "The initial term ended without a termination; the contract runs on indefinitely."
    ),
    (
        contract::TermExtended,
        sources::CONTRACTD,
        "An add-on extended the term with explicit consent (TKG § 66 Abs. 3)."
    ),
    (
        contract::TerminationReceived,
        sources::CONTRACTD,
        "A termination arrived; the data carries the effective date and the rule that decided it."
    ),
    (
        contract::Voided,
        sources::CONTRACTD,
        "An unapproved contract was voided; nothing is billed."
    ),
    (
        customer::Created,
        sources::CONTRACTD,
        "A customer was created."
    ),
    (
        customer::Moved,
        sources::CONTRACTD,
        "The customer moved: id, from when. Bills sealed before keep the old address."
    ),
    (
        subscription::Activated,
        sources::CONTRACTD,
        "The service works from this day; billing starts."
    ),
    (
        subscription::AppointmentCreditApproved,
        sources::CONTRACTD,
        "An operator approved compensation for a missed appointment: subscription and case id."
    ),
    (
        subscription::Created,
        sources::CONTRACTD,
        "A subscription was ordered."
    ),
    (
        subscription::Ended,
        sources::CONTRACTD,
        "The subscription ended."
    ),
    (
        subscription::IdentifierAssigned,
        sources::CONTRACTD,
        "A line id, number or key was assigned from a date."
    ),
    (
        subscription::OutageCreditApproved,
        sources::CONTRACTD,
        "Compensation approved for a complete outage: subscription and case id."
    ),
    (
        subscription::PlanChanged,
        sources::CONTRACTD,
        "The plan changes from a date."
    ),
    (
        subscription::Restricted,
        sources::CONTRACTD,
        "The service was restricted."
    ),
    (
        subscription::RestrictionLifted,
        sources::CONTRACTD,
        "A restriction was lifted."
    ),
    (
        subscription::TerminationScheduled,
        sources::CONTRACTD,
        "The contract was terminated; the subscription ends on the effective date."
    ),
    (
        subscription::Voided,
        sources::CONTRACTD,
        "The subscription was voided with its contract."
    ),
    (
        usage::BatchReconciled,
        sources::USAGED,
        "A voice batch has its final redacted receipt."
    ),
];

/// Why event data did not read as its type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    /// No payload is declared for this type.
    UnknownType(String),
    /// The event is of another type than the one asked for.
    WrongType {
        /// The type asked for.
        expected: &'static str,
        /// The event's type.
        found: String,
    },
    /// The data does not fit the type.
    Invalid {
        /// The type.
        kind: String,
        /// What did not fit.
        reason: String,
    },
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownType(k) => write!(f, "{k} is not a telco event type"),
            Self::WrongType { expected, found } => write!(f, "expected {expected}, found {found}"),
            Self::Invalid { kind, reason } => write!(f, "{kind}: {reason}"),
        }
    }
}

impl std::error::Error for DataError {}

/// The `source` of each service's events.
pub mod sources {
    /// Customers, billing accounts, contracts and subscriptions.
    pub const CONTRACTD: &str = "urn:telco:contractd";
    /// Reconciled voice batches.
    pub const USAGED: &str = "urn:telco:usaged";
    /// Bills.
    pub const BILLD: &str = "urn:telco:billd";
    /// Any webhook emitter, for the on-demand test ping.
    pub const ANY: &str = "urn:telco:*";
}

/// One type of the catalogue: its name, the service that emits it, and what it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Type {
    /// The `type` attribute.
    #[serde(rename = "type")]
    pub name: &'static str,
    /// The `source` of the service that emits it.
    pub source: &'static str,
    /// One sentence.
    pub meaning: &'static str,
}

impl Type {
    /// The classification every event of this type carries. Each type's data names a
    /// customer's account, contract, subscription or bill by id, which is pseudonymous
    /// personal data, so every type is `confidential`, `GDPR`, `standard`; an emitter may
    /// raise it for one event, never lower it.
    #[must_use]
    pub const fn classification(&self) -> (Classification, &'static str, Category) {
        (Classification::Confidential, "GDPR", Category::Standard)
    }
}

/// Where the JSON Schema of `kind`'s data is published: one path per major version.
#[must_use]
pub fn dataschema(kind: &str) -> String {
    format!("https://hupe1980.github.io/telco/schemas/events/v1/{kind}.json")
}

/// The `dataclassification` extension: how widely an event may travel.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Classification {
    /// Anyone.
    Public,
    /// Inside the organisation.
    Internal,
    /// Named recipients with a need; personal data at least.
    Confidential,
    /// The narrowest circle.
    Restricted,
}

/// The `datacategory` extension: what kind of personal data an event holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Ordinary personal data.
    Standard,
    /// Data whose disclosure harms the person (bank details, location).
    Sensitive,
    /// Art. 9 GDPR data.
    SpecialCategory,
}

/// The catalogue entry of `name`.
#[must_use]
pub fn describe(name: &str) -> Option<&'static Type> {
    CATALOGUE.iter().find(|t| t.name == name)
}

/// The types a service emits, by its `source`.
pub fn emitted_by(source: &str) -> impl Iterator<Item = &'static Type> + '_ {
    CATALOGUE.iter().filter(move |t| {
        t.source == source
            || (t.source == sources::ANY && matches!(source, sources::CONTRACTD | sources::BILLD))
    })
}

/// One event as a `CloudEvents` 1.0 structured-mode JSON envelope.
///
/// A pure function of the stored row, so what the feed shows is what a webhook will
/// send, byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CloudEvent {
    /// Always `"1.0"`.
    pub specversion: String,
    /// With `source`, what a subscriber de-duplicates on; telco writes a UUID, a reader
    /// accepts any string of at most 256 characters.
    pub id: String,
    /// The emitting service, one of [`sources`].
    pub source: String,
    /// A type from this catalogue.
    #[serde(rename = "type")]
    pub kind: String,
    /// The aggregate: `bill/{id}`, `contract/{id}`, `billing-account/{id}`. telco's own
    /// types always set it; a role contract sets what the shared profile's envelope table
    /// says (`product.id`, a `client_reference`, or nothing on `erasure@1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// When telco recorded the fact, RFC 3339 in UTC.
    pub time: String,
    /// Always `application/json`.
    pub datacontenttype: String,
    /// The schema of `data`: telco's own (`…/schemas/events/v1/<type>.json`), or a shared
    /// profile's URN for a role contract (`urn:open-utility-stack:erasure:1`).
    pub dataschema: String,
    /// The key events arrive in order by: on telco's own types the aggregate, equal to
    /// `subject`; on a role contract what the shared profile says, absent on `erasure@1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partitionkey: Option<String>,
    /// How widely the event may travel; a reader refuses an event without one.
    pub dataclassification: Classification,
    /// `GDPR` when the event holds personal data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataregulation: Option<String>,
    /// The kind of personal data, present whenever `dataregulation` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datacategory: Option<Category>,
    /// Extension: the business day the fact belongs to (the clock's today, which on a
    /// test clock is not the wall-clock day of `time`). telco always sends it; a reader
    /// takes another platform's event without it (empty).
    #[serde(default)]
    pub businessdate: String,
    /// Extension: the seller's order reference, on every event of a contract that came
    /// through the signup call — so a shop matches them without a lookup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orderref: Option<String>,
    /// Extension: the chain the event belongs to — a command's `Correlation-Id`
    /// or request id, or the `correlationid` of the event that caused it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlationid: Option<String>,
    /// Extension: the direct cause — the request's id, or the causing event's `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causationid: Option<String>,
    /// Extension (auth context): `api_key` for a command, `service_account` for an
    /// inbound delivery; absent on a scheduled pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authtype: Option<String>,
    /// Extension (auth context): the key's or the sender's name, never a person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authid: Option<String>,
    /// Ids, states, dates and rule ids; never a name, an address or an amount.
    pub data: serde_json::Value,
}

/// Builds the envelope of a stored event, with the type's classification from the
/// catalogue, so no emitter can leave it out.
#[must_use]
pub fn envelope(
    source: &str,
    id: uuid::Uuid,
    kind: String,
    subject: String,
    recorded_at: time::OffsetDateTime,
    business_date: time::Date,
    data: serde_json::Value,
) -> CloudEvent {
    use time::format_description::well_known::Rfc3339;
    let utc = recorded_at.to_offset(time::UtcOffset::UTC);
    let (class, regulation, category) = describe(&kind).map_or(
        (Classification::Confidential, "GDPR", Category::Standard),
        Type::classification,
    );
    CloudEvent {
        specversion: "1.0".to_owned(),
        id: id.to_string(),
        source: source.to_owned(),
        dataschema: dataschema(&kind),
        kind,
        partitionkey: Some(subject.clone()),
        subject: Some(subject),
        time: utc
            .format(&Rfc3339)
            .unwrap_or_else(|_| format!("{}T00:00:00Z", utc.date())),
        datacontenttype: "application/json".to_owned(),
        dataclassification: class,
        dataregulation: Some(regulation.to_owned()),
        datacategory: Some(category),
        businessdate: business_date
            .format(DATE)
            .unwrap_or_else(|_| business_date.to_string()),
        orderref: None,
        correlationid: None,
        causationid: None,
        authtype: None,
        authid: None,
        data,
    }
}

const DATE: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

impl CloudEvent {
    /// The data as its payload type, refused when the event is of another type or the
    /// data does not fit.
    ///
    /// ```
    /// use telco_events::{CloudEvent, Event, bill};
    /// # let page = r#"{"specversion":"1.0","id":"0193a4e2-7c1a-7000-8000-000000000001",
    /// #   "source":"urn:telco:billd","type":"de.telco.bill.sealed","subject":"bill/0193a4e2-7c1a-7000-8000-000000000002",
    /// #   "time":"2026-11-01T05:00:00Z","datacontenttype":"application/json","businessdate":"2026-11-01",
    /// #   "dataschema":"https://hupe1980.github.io/telco/schemas/events/v1/de.telco.bill.sealed.json",
    /// #   "partitionkey":"bill/0193a4e2-7c1a-7000-8000-000000000002","dataclassification":"confidential",
    /// #   "data":{"id":"0193a4e2-7c1a-7000-8000-000000000002","number":"RE-2026-000042","kind":"invoice",
    /// #   "billing_account":"0193a4e2-7c1a-7000-8000-000000000003"}}"#;
    /// let event: CloudEvent = serde_json::from_str(page)?;
    /// let sealed: bill::Sealed = event.data()?;
    /// assert_eq!(sealed.number, "RE-2026-000042");
    /// assert!(event.data::<bill::Held>().is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    /// [`DataError::WrongType`] or [`DataError::Invalid`].
    pub fn data<E: Event>(&self) -> Result<E, DataError> {
        if self.kind != E::TYPE {
            return Err(DataError::WrongType {
                expected: E::TYPE,
                found: self.kind.clone(),
            });
        }
        E::deserialize(&self.data).map_err(|e| DataError::Invalid {
            kind: self.kind.clone(),
            reason: e.to_string(),
        })
    }
}

/// A pattern as people write it, in full: `bill` and `bill.*` mean `de.telco.bill.*`,
/// `bill.sealed` means `de.telco.bill.sealed`; a full pattern (`de.…`) or `*` stays.
#[must_use]
pub fn expand(pattern: &str) -> String {
    let p = if pattern.contains('.') || pattern.contains('*') {
        pattern.to_owned()
    } else {
        format!("{pattern}.*")
    };
    if p.starts_with("de.") || p == "*" {
        p
    } else {
        format!("de.telco.{p}")
    }
}

/// Whether a subscription pattern is well formed: lowercase letters, digits, `.`, `-`
/// and `*`, at most 200 characters.
#[must_use]
pub fn is_pattern(pattern: &str) -> bool {
    !pattern.is_empty()
        && pattern.len() <= 200
        && pattern
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"*.-".contains(&b))
}

/// Whether `event_type` matches a subscription `pattern`, where `*` is any run of
/// characters: `de.telco.bill.*`, `*`.
#[must_use]
pub fn matches(pattern: &str, event_type: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(mut rest) = event_type.strip_prefix(first) else {
        return false;
    };
    let mut last = first;
    let mut starred = false;
    for part in parts {
        starred = true;
        last = part;
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    if starred {
        last.is_empty() || event_type.ends_with(last)
    } else {
        rest.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_in_telcos_namespace_and_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for t in ALL {
            let segments: Vec<&str> = t.split('.').collect();
            assert_eq!(segments.len(), 4, "{t}");
            assert_eq!(&segments[..2], ["de", "telco"], "{t}");
            assert!(
                t.bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'.' || b == b'-'),
                "{t}"
            );
            assert!(seen.insert(*t), "{t} twice");
        }
    }

    #[test]
    fn an_envelope_is_cloudevents_1_0() {
        let id = uuid::Uuid::nil();
        let at = time::macros::datetime!(2026-10-05 08:30:00 +02:00);
        let e = envelope(
            sources::BILLD,
            id,
            bill::SEALED.to_owned(),
            "bill/1".to_owned(),
            at,
            time::macros::date!(2026 - 10 - 05),
            serde_json::json!({ "number": "RE-2026-000001" }),
        );
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["specversion"], "1.0");
        assert_eq!(v["type"], "de.telco.bill.sealed");
        assert_eq!(v["source"], sources::BILLD);
        assert_eq!(v["time"], "2026-10-05T06:30:00Z");
        assert!(v.get("sequence").is_none());
        assert_eq!(v["partitionkey"], "bill/1");
        assert_eq!(v["subject"], "bill/1");
        assert_eq!(
            (
                &v["dataclassification"],
                &v["dataregulation"],
                &v["datacategory"]
            ),
            (&"confidential".into(), &"GDPR".into(), &"standard".into())
        );
        assert_eq!(
            v["dataschema"],
            "https://hupe1980.github.io/telco/schemas/events/v1/de.telco.bill.sealed.json"
        );
        assert_eq!(v["businessdate"], "2026-10-05");
        assert!(is_pattern("de.telco.bill.*") && !is_pattern("de.telco.%") && !is_pattern(""));
        let back: CloudEvent = serde_json::from_value(v).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn the_catalogue_is_every_type_once_with_a_meaning() {
        let names: Vec<&str> = CATALOGUE.iter().map(|t| t.name).collect();
        assert_eq!(names, ALL);
        for t in CATALOGUE {
            assert!(
                t.meaning.ends_with('.') && t.meaning.len() > 10,
                "{}",
                t.name
            );
            let owner = if t.name.starts_with("de.telco.bill.") {
                sources::BILLD
            } else if t.name.starts_with("de.telco.usage.") {
                sources::USAGED
            } else if t.name.starts_with("de.telco.test.") {
                sources::ANY
            } else {
                sources::CONTRACTD
            };
            assert_eq!(t.source, owner, "{}", t.name);
        }
        // Its three bill types and the test ping every service sends.
        assert_eq!(emitted_by(sources::BILLD).count(), 4);
        assert_eq!(emitted_by(sources::USAGED).count(), 1);
        assert!(describe("de.telco.nothing.here").is_none());
    }

    #[test]
    fn patterns_match_by_prefix_and_wildcard() {
        assert!(matches("*", bill::SEALED));
        assert!(matches("de.telco.bill.*", bill::SEALED));
        assert!(matches("de.telco.*.created", customer::CREATED));
        assert!(matches(bill::SEALED, bill::SEALED));
        assert!(!matches("de.telco.bill.*", contract::ENDED));
        assert!(!matches("de.telco.bill", bill::SEALED));
        assert!(!matches("de.telco.*.created", bill::SEALED));
    }
}

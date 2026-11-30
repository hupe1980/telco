//! The bill as the customer reads it: one frozen view per sealed bill, and the letters.
//!
//! [`bill`] turns a sealed bill into a [`BillDocument`]: who sends it and to whom, the
//! lines grouped per subscription with their explanations, the totals, the
//! TK-TransparenzV § 4 contract blocks, how to pay, the right to object and what changed
//! since the last bill. Every German sentence is written here; renderers only print.
//! The document is frozen at the seal, so a later change of address, configuration or
//! renderer cannot change what a sealed bill says.
//!
//! ```
//! use telco_core::document::{Address, Issuer, TaxId};
//!
//! let issuer = Issuer {
//!     name: "Stadtwerke Musterstadt GmbH".into(),
//!     address: Address::de("Am Werk 1", "12345", "Musterstadt"),
//!     phone: "0800 1234567".into(),
//!     email: "service@stadtwerke.example".into(),
//!     web: "www.stadtwerke.example".into(),
//!     tax_id: TaxId::VatId("DE123456789".into()),
//!     agent: None,
//!     iban: "DE02120300000000202051".into(),
//!     bic: "BYLADEM1001".into(),
//!     creditor_id: Some("DE98ZZZ09999999999".into()),
//!     register: None,
//!     accent: None,
//! };
//! assert!(issuer.validate().is_ok());
//!
//! let mut abroad = issuer.clone();
//! abroad.address.country = "AT".into();
//! // An issuer abroad must name a domestic agent for service (§ 62 Abs. 1 Nr. 3 TKG).
//! assert_eq!(abroad.validate().unwrap_err().at.as_deref(), Some("agent"));
//! ```

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use crate::bill::{BillCharge, LineKind};
use crate::book::Prices;
use crate::contract::{self, Salutation, Terms, TransparencyBlock};
use crate::money::{cents, dec_str, eur, german_number, round_line};
use crate::period::{date_str, german, opt_date_str};
use crate::rate::ChargeKind;
use crate::refusal::{Refusal, codes};
use crate::rules;
use crate::totals::Totals;

/// A postal address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    /// Street and number.
    pub street: String,
    /// Postcode.
    pub postcode: String,
    /// City.
    pub city: String,
    /// ISO 3166 alpha-2 country code.
    #[serde(default = "de")]
    pub country: String,
}

fn de() -> String {
    "DE".to_owned()
}

impl Address {
    /// A German address.
    pub fn de(street: &str, postcode: &str, city: &str) -> Self {
        Self {
            street: street.to_owned(),
            postcode: postcode.to_owned(),
            city: city.to_owned(),
            country: de(),
        }
    }

    /// The address as lines: street, then postcode and city, then the country if not DE.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            self.street.clone(),
            format!("{} {}", self.postcode, self.city),
        ];
        if self.country != "DE" {
            lines.push(self.country.clone());
        }
        lines
    }

    fn check(&self, at: &str) -> Result<(), Refusal> {
        for (field, value) in [
            ("street", &self.street),
            ("postcode", &self.postcode),
            ("city", &self.city),
        ] {
            if value.trim().is_empty() {
                return Err(issuer_refusal(&format!("{at}.{field}"), "is empty"));
            }
        }
        if self.country.len() != 2 || !self.country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(issuer_refusal(
                &format!("{at}.country"),
                "is not an ISO 3166 alpha-2 code",
            ));
        }
        Ok(())
    }
}

/// The issuer's tax identification (§ 14 Abs. 4 Nr. 2 UStG).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind", content = "value")]
pub enum TaxId {
    /// Umsatzsteuer-Identifikationsnummer.
    VatId(String),
    /// Steuernummer.
    TaxNumber(String),
}

impl TaxId {
    /// The label and the value as printed.
    pub fn printed(&self) -> (&'static str, &str) {
        match self {
            Self::VatId(v) => ("USt-IdNr.", v),
            Self::TaxNumber(v) => ("Steuernummer", v),
        }
    }
}

/// A domestic agent for service, for an issuer abroad (§ 62 Abs. 1 Nr. 3 TKG).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Name.
    pub name: String,
    /// Address in Germany.
    pub address: Address,
}

/// The operator as its bills name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Issuer {
    /// Legal name.
    pub name: String,
    /// The summonable address.
    pub address: Address,
    /// A national landline number or a free hotline.
    pub phone: String,
    /// Email address.
    pub email: String,
    /// Website.
    pub web: String,
    /// Tax number or VAT id.
    pub tax_id: TaxId,
    /// Agent for service, required when the address is abroad.
    #[serde(default)]
    pub agent: Option<Agent>,
    /// The account customers pay to.
    pub iban: String,
    /// Its BIC.
    pub bic: String,
    /// SEPA creditor identifier, required to collect by direct debit.
    #[serde(default)]
    pub creditor_id: Option<String>,
    /// Commercial register and managing directors, as one line.
    #[serde(default)]
    pub register: Option<String>,
    /// The brand colour as `#rrggbb`.
    #[serde(default)]
    pub accent: Option<String>,
}

fn issuer_refusal(at: &str, what: &str) -> Refusal {
    Refusal::new(codes::DOCUMENT_ISSUER, format!("the issuer's {at} {what}"))
        .at(at)
        .rule(rules::TKG_62_1_CONTENT.id)
}

impl Issuer {
    /// Checks every field a bill must carry: § 62 Abs. 1 TKG (name, summonable address,
    /// phone, email, website, an agent for service when abroad), § 14 Abs. 4 Nr. 2 UStG
    /// (tax id), and the payment data (IBAN, BIC, creditor id).
    pub fn validate(&self) -> Result<(), Refusal> {
        for (field, value) in [
            ("name", &self.name),
            ("phone", &self.phone),
            ("web", &self.web),
        ] {
            if value.trim().is_empty() {
                return Err(issuer_refusal(field, "is empty"));
            }
        }
        if !plausible_email(&self.email) {
            return Err(issuer_refusal("email", "is not an email address"));
        }
        self.address.check("address")?;
        let (_, tax) = self.tax_id.printed();
        if tax.trim().is_empty() {
            return Err(issuer_refusal("tax_id", "is empty").rule(rules::USTG_14_4_FIELDS.id));
        }
        match &self.agent {
            None if self.address.country != "DE" => {
                return Err(issuer_refusal(
                    "agent",
                    "is missing: an issuer abroad must name an agent for service in Germany",
                ));
            }
            Some(agent) => {
                if agent.name.trim().is_empty() {
                    return Err(issuer_refusal("agent.name", "is empty"));
                }
                agent.address.check("agent.address")?;
                if agent.address.country != "DE" {
                    return Err(issuer_refusal("agent.address.country", "is not DE"));
                }
            }
            None => {}
        }
        sepa::validate_iban(&self.iban)
            .map_err(|e| issuer_refusal("iban", &format!("is invalid: {e}")))?;
        sepa::validate_bic(&self.bic)
            .map_err(|e| issuer_refusal("bic", &format!("is invalid: {e}")))?;
        if let Some(id) = &self.creditor_id {
            sepa::validate_creditor_id(id)
                .map_err(|e| issuer_refusal("creditor_id", &format!("is invalid: {e}")))?;
        }
        if let Some(accent) = &self.accent {
            let hex = accent.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(issuer_refusal("accent", "is not a colour like #0a5c8a"));
            }
        }
        Ok(())
    }
}

fn plausible_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !s.chars().any(char::is_whitespace)
}

/// Who receives the bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    /// Name as on the contract.
    pub name: String,
    /// Postal address.
    pub address: Address,
    /// Whether the customer is a consumer.
    pub consumer: bool,
    /// „Sie" or „du".
    pub salutation: Salutation,
    /// The customer number printed on the bill.
    pub customer_number: String,
    /// The buyer's VAT id, for business customers.
    pub vat_id: Option<String>,
    /// The buyer reference (Leitweg-ID for public buyers).
    pub buyer_reference: Option<String>,
    /// Where e-invoices go.
    pub email: Option<String>,
}

/// How an account pays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "method")]
pub enum PaymentMethod {
    /// The customer transfers the amount.
    Transfer,
    /// The operator collects by SEPA direct debit.
    DirectDebit {
        /// Mandate reference.
        mandate: String,
        /// Date the mandate was signed.
        #[serde(with = "date_str")]
        signed_on: Date,
        /// The debtor's IBAN, in full or already masked (`DE…2051`): the document only
        /// ever prints the masked form, so a billing service may hold no more.
        iban: String,
    },
}

impl PaymentMethod {
    /// Checks a direct debit: a mandate reference of at most 35 characters and a valid
    /// IBAN, or a masked one ([`is_masked_iban`]).
    pub fn validate(&self) -> Result<(), Refusal> {
        if let Self::DirectDebit { mandate, iban, .. } = self {
            if mandate.trim().is_empty() || mandate.len() > 35 {
                return Err(Refusal::new(
                    codes::DOCUMENT_PAYMENT,
                    "a direct debit needs a mandate reference of 1 to 35 characters",
                )
                .at("mandate_reference"));
            }
            if !is_masked_iban(iban) {
                check_iban(iban)?;
            }
        }
        Ok(())
    }
}

/// Checks an IBAN: ISO 13616 check digits and the national format.
pub fn check_iban(iban: &str) -> Result<(), Refusal> {
    sepa::validate_iban(iban).map(|_| ()).map_err(|e| {
        Refusal::new(codes::DOCUMENT_PAYMENT, format!("the IBAN is invalid: {e}")).at("iban")
    })
}

/// Whether `s` is an IBAN as [`mask_iban`] prints it: a country, `…`, four characters.
pub fn is_masked_iban(s: &str) -> bool {
    let mut parts = s.split('…');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(country), Some(tail), None) => {
            country.len() == 2
                && country.bytes().all(|b| b.is_ascii_uppercase())
                && tail.len() == 4
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        }
        _ => false,
    }
}

/// An IBAN with all but its last four characters hidden; a masked IBAN stays as it is: `DE•• •••• •••• •••• ••20 51`
/// becomes `…2051`, printed as „DE…2051".
pub fn mask_iban(iban: &str) -> String {
    let compact: String = iban.chars().filter(|c| !c.is_whitespace()).collect();
    let n = compact.chars().count();
    if n <= 6 {
        return "…".to_owned();
    }
    let country: String = compact.chars().take(2).collect();
    let tail: String = compact.chars().skip(n - 4).collect();
    format!("{country}…{tail}")
}

/// An IBAN in groups of four, as printed.
pub fn print_iban(iban: &str) -> String {
    let compact: Vec<char> = iban.chars().filter(|c| !c.is_whitespace()).collect();
    compact
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The kind of document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DocumentKind {
    /// A monthly bill.
    Invoice,
    /// The last bill of an account.
    Final,
    /// The cancellation of a bill.
    CreditNote,
}

impl DocumentKind {
    /// The title printed on the document. A credit note is a „Stornorechnung": in German
    /// VAT law „Gutschrift" means a self-billed invoice (§ 14 Abs. 2 Satz 5 UStG).
    pub fn title(self) -> &'static str {
        match self {
            Self::Invoice => "Rechnung",
            Self::Final => "Schlussrechnung",
            Self::CreditNote => "Stornorechnung",
        }
    }
}

/// The bill a credit note cancels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cited {
    /// Its number.
    pub number: String,
    /// Its issue date.
    #[serde(with = "date_str")]
    pub issued: Date,
}

/// One printed line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocLine {
    /// Label.
    pub label: String,
    /// First day covered.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last day covered.
    #[serde(with = "date_str")]
    pub to: Date,
    /// Amount as on the bill (gross for gross books, net for net books).
    #[serde(with = "cents")]
    pub amount: Decimal,
    /// VAT rate in percent.
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    /// Charge kind.
    pub kind: ChargeKind,
    /// Price-book item.
    pub item: String,
    /// Advance, correction or usage.
    pub billing: LineKind,
    /// „Warum?": the charge's explanation in German.
    pub why: String,
}

impl DocLine {
    fn key(&self) -> (ChargeKind, &str, Decimal, &str) {
        (self.kind, &self.item, self.rate, &self.label)
    }
}

/// The lines of one subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// The subscription id.
    pub subscription: String,
    /// The product as the customer knows it.
    pub product: String,
    /// The lines.
    pub lines: Vec<DocLine>,
}

/// Totals for one VAT rate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VatLine {
    /// Rate in percent.
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    /// Net.
    #[serde(with = "cents")]
    pub net: Decimal,
    /// VAT.
    #[serde(with = "cents")]
    pub vat: Decimal,
    /// Gross.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// The totals as printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocTotals {
    /// Gross or net prices.
    pub prices: Prices,
    /// One line per rate.
    pub by_rate: Vec<VatLine>,
    /// Net.
    #[serde(with = "cents")]
    pub net: Decimal,
    /// VAT.
    #[serde(with = "cents")]
    pub vat: Decimal,
    /// Gross: the amount due.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// How the bill is settled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Payment {
    /// The customer transfers.
    Transfer {
        /// Amount.
        #[serde(with = "cents")]
        amount: Decimal,
        /// Due date.
        #[serde(with = "date_str")]
        due: Date,
        /// Account holder.
        holder: String,
        /// IBAN, compact.
        iban: String,
        /// BIC.
        bic: String,
        /// ISO 11649 creditor reference.
        reference: String,
        /// The EPC069-12 payload for the GiroCode.
        girocode: String,
        /// The sentence.
        text: String,
    },
    /// The operator collects; the bill is the SEPA pre-notification.
    DirectDebit {
        /// Amount.
        #[serde(with = "cents")]
        amount: Decimal,
        /// Debit date.
        #[serde(with = "date_str")]
        on: Date,
        /// Mandate reference.
        mandate: String,
        /// Creditor identifier.
        creditor_id: String,
        /// The debtor IBAN, masked.
        iban: String,
        /// The sentence.
        text: String,
    },
    /// Nothing to pay: the amount is credited.
    Credit {
        /// Amount credited, positive.
        #[serde(with = "cents")]
        amount: Decimal,
        /// The sentence.
        text: String,
    },
    /// Nothing to pay and nothing to credit.
    None,
}

/// The right to object (§ 62 Abs. 4, § 67 Abs. 2 TKG).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objection {
    /// Weeks after receipt.
    pub weeks: u8,
    /// Eight weeks after the issue date.
    #[serde(with = "date_str")]
    pub until: Date,
    /// The sentence.
    pub text: String,
    /// The rules.
    pub rules: Vec<String>,
}

/// How one line changed against the previous bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Change {
    /// The line is new.
    New,
    /// The line is gone.
    Gone,
    /// The amount changed.
    Changed,
}

/// One cause of the difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    /// New, gone or changed.
    pub change: Change,
    /// The line's label.
    pub label: String,
    /// The contribution to the difference.
    #[serde(with = "cents")]
    pub amount: Decimal,
    /// The sentence fragment.
    pub text: String,
}

/// What changed against the previous invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    /// The previous invoice's number.
    pub previous: String,
    /// This bill minus the previous one, in the price basis of the lines.
    #[serde(with = "cents")]
    pub delta: Decimal,
    /// The largest causes, at most three.
    pub causes: Vec<Cause>,
    /// How many smaller causes there are.
    pub rest_count: u32,
    /// Their sum.
    #[serde(with = "cents")]
    pub rest_amount: Decimal,
    /// The sentence.
    pub text: String,
}

/// A contract block (TK-TransparenzV § 4), as printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractBlock {
    /// The lines.
    pub lines: Vec<String>,
    /// Contract start.
    #[serde(with = "date_str")]
    pub start: Date,
    /// End of the minimum term, while it runs.
    pub minimum_term_end: Option<String>,
    /// Notice in words.
    pub notice: String,
    /// The last day a termination must arrive.
    pub last_day_to_cancel: Option<String>,
    /// The end of the minimum term as a date, while it runs.
    #[serde(default, with = "opt_date_str")]
    pub minimum_term_end_on: Option<Date>,
    /// The last day to cancel as a date, while it is ahead.
    #[serde(default, with = "opt_date_str")]
    pub last_day_to_cancel_on: Option<Date>,
    /// The rule.
    pub rule: String,
}

impl From<TransparencyBlock> for ContractBlock {
    fn from(b: TransparencyBlock) -> Self {
        Self {
            lines: b.lines,
            start: b.start,
            minimum_term_end: b.minimum_term_end,
            notice: b.notice,
            last_day_to_cancel: b.last_day_to_cancel,
            minimum_term_end_on: b.minimum_term_end_on,
            last_day_to_cancel_on: b.last_day_to_cancel_on,
            rule: b.rule.to_owned(),
        }
    }
}

/// Measured consumption and the agreed volume of one dated tariff allowance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeStatement {
    /// Subscription reference.
    pub subscription: String,
    /// Allowance identifier in the tariff.
    pub allowance: String,
    /// Customer-facing tariff label.
    pub label: String,
    /// First applicable day within the month.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last applicable day within the month.
    #[serde(with = "date_str")]
    pub to: Date,
    /// Consumed share in percent, rounded down to tenths.
    pub percent: String,
    /// Last contiguous day for which all feeds were confirmed when measured.
    #[serde(default, with = "opt_date_str")]
    pub coverage_through: Option<Date>,
    /// Actual bytes, in exact decimal notation.
    pub used_bytes: String,
    /// Contractual bytes, in exact decimal notation.
    pub agreed_bytes: String,
}

/// The frozen view of one sealed bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillDocument {
    /// Invoice, final bill or credit note.
    pub kind: DocumentKind,
    /// „Rechnung", „Schlussrechnung" or „Stornorechnung".
    pub title: String,
    /// The headline („Ihre Rechnung für Oktober 2026").
    pub headline: String,
    /// The number.
    pub number: String,
    /// The issue date.
    #[serde(with = "date_str")]
    pub issued: Date,
    /// First day of service on the bill.
    #[serde(with = "opt_date_str")]
    pub service_from: Option<Date>,
    /// Last day of service on the bill.
    #[serde(with = "opt_date_str")]
    pub service_to: Option<Date>,
    /// The cancelled bill, for a credit note.
    pub cites: Option<Cited>,
    /// The sender.
    pub issuer: Issuer,
    /// The recipient.
    pub recipient: Recipient,
    /// Lines per subscription.
    pub groups: Vec<Group>,
    /// Totals.
    pub totals: DocTotals,
    /// TK-TransparenzV § 4 blocks.
    pub contracts: Vec<ContractBlock>,
    /// Closing volume statements for limited-volume consumer plans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_volumes: Vec<VolumeStatement>,
    /// Settlement.
    pub payment: Payment,
    /// The right to object.
    pub objection: Objection,
    /// What changed.
    pub diff: Option<Diff>,
    /// What the following month will probably cost, composed at the seal.
    #[serde(default)]
    pub next: Option<NextBill>,
    /// Rules the document fulfils.
    pub rules: Vec<String>,
}

impl BillDocument {
    /// Every line, in print order.
    pub fn lines(&self) -> impl Iterator<Item = &DocLine> {
        self.groups.iter().flat_map(|g| g.lines.iter())
    }
}

/// The following month as composed on the seal day: an estimate („voraussichtlich"),
/// frozen with the document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextBill {
    /// The month.
    pub period: crate::Period,
    /// The expected gross.
    #[serde(with = "cents")]
    pub gross: Decimal,
}

/// What [`bill`] needs.
#[derive(Debug, Clone)]
pub struct BillInput<'a> {
    /// Invoice, final or credit note.
    pub kind: DocumentKind,
    /// The sealed number.
    pub number: &'a str,
    /// The seal date.
    pub issued: Date,
    /// The cancelled bill, for a credit note.
    pub cites: Option<Cited>,
    /// The operator.
    pub issuer: &'a Issuer,
    /// The customer as of the seal.
    pub recipient: &'a Recipient,
    /// How the account pays.
    pub payment: &'a PaymentMethod,
    /// Days until due.
    pub payment_terms_days: u16,
    /// The bill's charges.
    pub charges: &'a [BillCharge],
    /// The sealed totals.
    pub totals: &'a Totals,
    /// Product per subscription id.
    pub products: &'a BTreeMap<String, String>,
    /// The terms of the account's consumer contracts.
    pub contracts: &'a [Terms],
    /// The previous invoice's document.
    pub previous: Option<&'a BillDocument>,
    /// The month billed in advance.
    pub period: crate::Period,
    /// The following month, if it could be composed.
    pub next: Option<NextBill>,
}

/// Builds the document of a sealed bill.
///
/// Refuses invalid issuer data and an incomplete payment method; a direct debit needs
/// the issuer's creditor id.
pub fn bill(input: &BillInput<'_>) -> Result<BillDocument, Refusal> {
    input.issuer.validate()?;
    input.payment.validate()?;
    let you = input.recipient.salutation;
    let groups = groups(input);
    let totals = doc_totals(input.totals);
    let service_from = groups.iter().flat_map(|g| &g.lines).map(|l| l.from).min();
    let service_to = groups.iter().flat_map(|g| &g.lines).map(|l| l.to).max();
    let due = input.issued + Duration::days(i64::from(input.payment_terms_days));
    let payment = payment(input, totals.gross, due)?;
    let mut contracts: Vec<ContractBlock> = Vec::new();
    if input.recipient.consumer && input.kind != DocumentKind::CreditNote {
        for terms in input.contracts.iter().filter(|t| t.consumer) {
            if let Some(block) = contract::transparency(terms, input.issued, you) {
                contracts.push(block.into());
            }
        }
    }
    let lines: Vec<DocLine> = groups.iter().flat_map(|g| g.lines.clone()).collect();
    let diff = match (input.kind, input.previous) {
        (DocumentKind::CreditNote, _) | (_, None) => None,
        (_, Some(prev)) => Some(diff(prev, &lines, you)),
    };
    let headline = match input.kind {
        DocumentKind::CreditNote => format!(
            "Stornorechnung zu Rechnung {}",
            input.cites.as_ref().map_or("", |c| c.number.as_str())
        ),
        DocumentKind::Final => format!(
            "{} Schlussrechnung für {}",
            you.pick("Ihre", "Deine"),
            input.period.german()
        ),
        DocumentKind::Invoice => format!(
            "{} Rechnung für {}",
            you.pick("Ihre", "Deine"),
            input.period.german()
        ),
    };
    let mut rules_used = vec![
        rules::TKG_62_1_CONTENT.id.to_owned(),
        rules::TKG_62_4_OBJECTION.id.to_owned(),
        rules::TKG_67_2_EIGHT_WEEKS.id.to_owned(),
        rules::USTG_14_4_FIELDS.id.to_owned(),
    ];
    if !contracts.is_empty() {
        rules_used.push(rules::TKTV_4_BLOCK.id.to_owned());
    }
    Ok(BillDocument {
        kind: input.kind,
        title: input.kind.title().to_owned(),
        headline,
        number: input.number.to_owned(),
        issued: input.issued,
        service_from,
        service_to,
        cites: input.cites.clone(),
        issuer: input.issuer.clone(),
        recipient: input.recipient.clone(),
        groups,
        totals,
        contracts,
        data_volumes: Vec::new(),
        payment,
        objection: objection(input.issued, you),
        diff,
        next: input.next.clone(),
        rules: rules_used,
    })
}

fn groups(input: &BillInput<'_>) -> Vec<Group> {
    let by_id: BTreeMap<&str, &BillCharge> = input
        .charges
        .iter()
        .map(|c| (c.charge.id.as_str(), c))
        .collect();
    let mut groups: BTreeMap<String, Vec<DocLine>> = BTreeMap::new();
    for line in &input.totals.lines {
        let behind: Vec<&BillCharge> = line
            .charges
            .iter()
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        let subscription = behind
            .first()
            .map_or_else(String::new, |c| c.subscription.clone());
        let billing = behind.first().map_or(LineKind::Advance, |c| c.kind);
        let mut why: Vec<&str> = Vec::new();
        for c in &behind {
            let e = c.charge.explanation.trim();
            if !e.is_empty() && !why.contains(&e) {
                why.push(e);
            }
        }
        groups.entry(subscription).or_default().push(DocLine {
            label: line.label.clone(),
            from: line.from,
            to: line.to,
            amount: line.amount,
            rate: line.rate,
            kind: line.kind,
            item: line.item.clone(),
            billing,
            why: why.join(" "),
        });
    }
    groups
        .into_iter()
        .map(|(subscription, lines)| Group {
            product: input
                .products
                .get(&subscription)
                .cloned()
                .unwrap_or_else(|| "Vertrag".to_owned()),
            subscription,
            lines,
        })
        .collect()
}

fn doc_totals(t: &Totals) -> DocTotals {
    DocTotals {
        prices: t.prices,
        by_rate: t
            .by_rate
            .iter()
            .map(|r| VatLine {
                rate: r.rate,
                net: r.net,
                vat: r.vat,
                gross: r.gross,
            })
            .collect(),
        net: t.net,
        vat: t.vat,
        gross: t.gross,
    }
}

fn payment(input: &BillInput<'_>, gross: Decimal, due: Date) -> Result<Payment, Refusal> {
    let you = input.recipient.salutation;
    if gross.is_zero() {
        return Ok(Payment::None);
    }
    if gross.is_sign_negative() {
        let amount = -gross;
        return Ok(Payment::Credit {
            amount,
            text: format!(
                "Den Betrag von {} schreiben wir {} Kundenkonto gut. Wir verrechnen ihn mit der nächsten Rechnung oder erstatten ihn {}.",
                eur(amount),
                you.pick("Ihrem", "deinem"),
                you.pick("Ihnen", "dir")
            ),
        });
    }
    Ok(match input.payment {
        PaymentMethod::Transfer => {
            let reference = rf_reference(input.number)?;
            let iban: String = input
                .issuer
                .iban
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let girocode = girocode(
                &input.issuer.name,
                &iban,
                &input.issuer.bic,
                gross,
                &reference,
            );
            Payment::Transfer {
                amount: gross,
                due,
                holder: input.issuer.name.clone(),
                text: format!(
                    "Bitte {} {} bis zum {} auf das Konto {} (BIC {}) und {} als Verwendungszweck {} an.",
                    you.pick("überweisen Sie", "überweise"),
                    eur(gross),
                    german(due),
                    print_iban(&iban),
                    input.issuer.bic,
                    you.pick("geben Sie", "gib"),
                    reference
                ),
                iban,
                bic: input.issuer.bic.clone(),
                reference,
                girocode,
            }
        }
        PaymentMethod::DirectDebit { mandate, iban, .. } => {
            let creditor_id = input.issuer.creditor_id.clone().ok_or_else(|| {
                Refusal::new(
                    codes::DOCUMENT_PAYMENT,
                    "a direct debit needs the operator's creditor identifier",
                )
                .at("creditor_id")
            })?;
            let masked = mask_iban(iban);
            Payment::DirectDebit {
                amount: gross,
                on: due,
                text: format!(
                    "Wir buchen {} am {} von {} Konto {} ab (Mandatsreferenz {}, Gläubiger-ID {}).",
                    eur(gross),
                    german(due),
                    you.pick("Ihrem", "deinem"),
                    masked,
                    mandate,
                    creditor_id
                ),
                mandate: mandate.clone(),
                creditor_id,
                iban: masked,
            }
        }
    })
}

/// The ISO 11649 creditor reference of a bill number: `RE-2026-000001` →
/// `RF…RE2026000001`.
pub fn rf_reference(number: &str) -> Result<String, Refusal> {
    sepa::reference::RfReference::generate(number)
        .map(|r| r.as_str().to_owned())
        .map_err(|e| {
            Refusal::new(
                codes::DOCUMENT_PAYMENT,
                format!("no creditor reference for {number}: {e}"),
            )
        })
}

/// The EPC069-12 (version 002) payload of a GiroCode: SEPA credit transfer, UTF-8, with
/// a structured creditor reference and no free text.
///
/// ```
/// use telco_core::Decimal;
/// let p = telco_core::document::girocode("Stadtwerke", "DE02120300000000202051", "BYLADEM1001", Decimal::new(9610, 2), "RF69RE2026000001");
/// assert_eq!(p, "BCD\n002\n1\nSCT\nBYLADEM1001\nStadtwerke\nDE02120300000000202051\nEUR96.10\n\nRF69RE2026000001");
/// ```
pub fn girocode(name: &str, iban: &str, bic: &str, amount: Decimal, reference: &str) -> String {
    let name: String = name.chars().take(70).collect();
    format!(
        "BCD\n002\n1\nSCT\n{bic}\n{name}\n{iban}\nEUR{}\n\n{reference}",
        round_line(amount)
    )
}

fn objection(issued: Date, you: Salutation) -> Objection {
    let until = issued + Duration::weeks(8);
    Objection {
        weeks: 8,
        until,
        text: format!(
            "{} gegen einzelne Forderungen dieser Rechnung begründete Einwendungen erheben (§ 62 Abs. 4 TKG), und zwar innerhalb von acht Wochen nach Zugang (§ 67 Abs. 2 TKG) – bei Zugang am Rechnungsdatum bis zum {}.",
            you.pick("Sie können", "Du kannst"),
            german(until)
        ),
        rules: vec![
            rules::TKG_62_4_OBJECTION.id.to_owned(),
            rules::TKG_67_2_EIGHT_WEEKS.id.to_owned(),
        ],
    }
}

/// What changed between the previous invoice and these lines.
///
/// Lines are matched by kind, item, VAT rate and label. Causes are ordered by the size of
/// their contribution, then by label; three are named and the rest is counted and summed,
/// so the causes and the rest add up to the difference.
pub fn diff(previous: &BillDocument, lines: &[DocLine], you: Salutation) -> Diff {
    type Key<'a> = (ChargeKind, &'a str, Decimal, &'a str);
    let mut before: BTreeMap<Key<'_>, Decimal> = BTreeMap::new();
    for l in previous.lines() {
        *before.entry(l.key()).or_default() += l.amount;
    }
    let mut after: BTreeMap<Key<'_>, Decimal> = BTreeMap::new();
    for l in lines {
        *after.entry(l.key()).or_default() += l.amount;
    }
    let mut causes: Vec<Cause> = Vec::new();
    for (key, now) in &after {
        let label = key.3.to_owned();
        match before.get(key) {
            None => causes.push(Cause {
                change: Change::New,
                text: format!("„{label}“ kommt hinzu ({})", signed(*now)),
                label,
                amount: *now,
            }),
            Some(was) if was != now => causes.push(Cause {
                change: Change::Changed,
                text: format!(
                    "„{label}“ ändert sich von {} auf {} ({})",
                    eur(*was),
                    eur(*now),
                    signed(*now - *was)
                ),
                label,
                amount: *now - *was,
            }),
            Some(_) => {}
        }
    }
    for (key, was) in &before {
        if !after.contains_key(key) {
            let label = key.3.to_owned();
            causes.push(Cause {
                change: Change::Gone,
                text: format!("„{label}“ entfällt ({})", signed(-*was)),
                label,
                amount: -*was,
            });
        }
    }
    pair_renamed(&mut causes, previous, lines);
    causes.retain(|c| !c.amount.is_zero());
    causes.sort_by(|a, b| {
        b.amount
            .abs()
            .cmp(&a.amount.abs())
            .then_with(|| a.label.cmp(&b.label))
    });
    let delta: Decimal = causes.iter().map(|c| c.amount).sum();
    let rest: Vec<Cause> = causes.split_off(causes.len().min(3));
    let rest_amount: Decimal = rest.iter().map(|c| c.amount).sum();
    let rest_count = u32::try_from(rest.len()).unwrap_or(u32::MAX);
    let comparison = match delta.cmp(&Decimal::ZERO) {
        std::cmp::Ordering::Greater => format!("{} höher", eur(delta)),
        std::cmp::Ordering::Less => format!("{} niedriger", eur(-delta)),
        std::cmp::Ordering::Equal => "genauso hoch".to_owned(),
    };
    let basis = if previous.totals.prices == Prices::Net {
        " (netto)"
    } else {
        ""
    };
    let mut text = format!(
        "Diese Rechnung ist {comparison}{basis} als {} letzte Rechnung {}",
        you.pick("Ihre", "deine"),
        previous.number
    );
    if !causes.is_empty() {
        let mut parts: Vec<String> = causes.iter().map(|c| c.text.clone()).collect();
        if rest_count > 0 {
            parts.push(format!(
                "{} kleinere {} ({})",
                rest_count,
                if rest_count == 1 {
                    "Änderung"
                } else {
                    "Änderungen"
                },
                signed(rest_amount)
            ));
        }
        text.push_str(": ");
        text.push_str(&join_german(&parts));
    }
    text.push('.');
    Diff {
        previous: previous.number.clone(),
        delta,
        causes,
        rest_count,
        rest_amount,
        text,
    }
}

/// A line of one item and rate that is gone, and one that is new, are one change: the
/// plan or the promotion month changed its name („Glasfaser 2000 statt Glasfaser 1000").
fn pair_renamed(causes: &mut Vec<Cause>, previous: &BillDocument, lines: &[DocLine]) {
    type Identity = Option<(LineKind, ChargeKind, String, Decimal)>;
    fn identity<'a>(label: &str, mut set: impl Iterator<Item = &'a DocLine>) -> Identity {
        set.find(|l| l.label == label)
            .map(|l| (l.billing, l.kind, l.item.clone(), l.rate))
    }
    let identity_now = |label: &str| identity(label, lines.iter());
    let identity_before = |label: &str| identity(label, previous.lines());
    let mut i = 0;
    while i < causes.len() {
        if causes[i].change != Change::New {
            i += 1;
            continue;
        }
        let new_id = identity_now(&causes[i].label);
        let gone: Vec<usize> = causes
            .iter()
            .enumerate()
            .filter(|(_, c)| c.change == Change::Gone)
            .filter(|(_, c)| identity_before(&c.label) == new_id)
            .map(|(j, _)| j)
            .collect();
        let news = causes
            .iter()
            .filter(|c| c.change == Change::New)
            .filter(|c| identity_now(&c.label) == new_id)
            .count();
        if let ([j], 1) = (gone.as_slice(), news) {
            let old = causes.remove(*j);
            let k = if *j < i { i - 1 } else { i };
            let new = &mut causes[k];
            let was = -old.amount;
            let now = new.amount;
            new.change = Change::Changed;
            new.amount = now - was;
            new.text = format!(
                "„{}“ statt „{}“ ({} statt {}, {})",
                new.label,
                old.label,
                eur(now),
                eur(was),
                signed(now - was)
            );
            i = k + 1;
        } else {
            i += 1;
        }
    }
}

fn signed(amount: Decimal) -> String {
    if amount.is_sign_negative() {
        eur(amount)
    } else {
        format!("+{}", eur(amount))
    }
}

fn join_german(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} und {last}", init.join("; ")),
    }
}

/// A letter of the same design as the bill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    /// What letter.
    pub kind: String,
    /// Its date.
    #[serde(with = "date_str")]
    pub date: Date,
    /// The sender.
    pub issuer: Issuer,
    /// The recipient.
    pub recipient: Recipient,
    /// Subject line.
    pub subject: String,
    /// The one next action, first.
    pub opening: String,
    /// Key dates as label and value.
    pub facts: Vec<(String, String)>,
    /// The body.
    pub paragraphs: Vec<String>,
    /// Greeting at the end.
    pub closing: String,
    /// The rules the letter fulfils.
    pub rules: Vec<String>,
}

/// The renewal notice of § 56 Abs. 3 Satz 2 TKG for a consumer contract that renews
/// tacitly: the renewal, how to prevent it, and the right to cancel afterwards.
///
/// Refused for business contracts, contracts that do not renew, terminated contracts and
/// once the last day to cancel has passed.
pub fn renewal_notice(
    issuer: &Issuer,
    recipient: &Recipient,
    terms: &Terms,
    terminated: bool,
    today: Date,
) -> Result<Letter, Refusal> {
    issuer.validate()?;
    let refuse = |why: &str| {
        Refusal::new(codes::LETTER_NOT_APPLICABLE, why.to_owned()).rule(rules::TKG_56_3_NOTICE.id)
    };
    if !terms.consumer {
        return Err(refuse(
            "the renewal notice is owed to consumers; this is a business contract",
        ));
    }
    if !terms.renews || terms.initial_months == 0 {
        return Err(refuse(
            "the contract does not renew tacitly, so there is nothing to notify",
        ));
    }
    if terminated {
        return Err(refuse("the contract is terminated; it will not renew"));
    }
    let (Some(end), Some(last)) = (
        contract::initial_term_end(terms),
        contract::last_day_to_cancel(terms),
    ) else {
        return Err(refuse("the contract has no initial term end"));
    };
    if today > last {
        return Err(refuse(
            "the last day to cancel has passed; the contract renews",
        ));
    }
    let you = recipient.salutation;
    let opening = format!(
        "{} {} Vertrag nicht verlängern {}, muss {} Kündigung spätestens am {} bei uns eingehen.",
        you.pick("Wenn Sie", "Wenn du"),
        you.pick("Ihren", "deinen"),
        you.pick("möchten", "möchtest"),
        you.pick("Ihre", "deine"),
        german(last)
    );
    let paragraphs = vec![
        format!(
            "{} Mindestvertragslaufzeit endet am {}. Ohne Kündigung verlängert sich der Vertrag danach stillschweigend auf unbestimmte Zeit.",
            you.pick("Ihre", "Deine"),
            german(end)
        ),
        format!(
            "{} die Verlängerung verhindern, indem {} rechtzeitig {}. Die Kündigung kostet nichts.",
            you.pick("Sie können", "Du kannst"),
            you.pick("Sie", "du"),
            you.pick("kündigen", "kündigst")
        ),
        format!(
            "Nach der Verlängerung {} den Vertrag jederzeit mit einer Frist von einem Monat kündigen, ebenfalls ohne Kosten.",
            you.pick("können Sie", "kannst du")
        ),
        format!(
            "Fragen? {} {} unter {}, per E-Mail an {} oder auf {}.",
            you.pick("Sie erreichen", "Du erreichst"),
            "uns",
            issuer.phone,
            issuer.email,
            issuer.web
        ),
    ];
    let notice = if terms.notice_months == 1 {
        "1 Monat".to_owned()
    } else {
        format!("{} Monate", terms.notice_months)
    };
    Ok(Letter {
        kind: "renewal-notice".to_owned(),
        date: today,
        issuer: issuer.clone(),
        recipient: recipient.clone(),
        subject: format!(
            "{} Vertrag verlängert sich am {}",
            you.pick("Ihr", "Dein"),
            german(end + Duration::days(1))
        ),
        opening,
        facts: vec![
            ("Vertragsbeginn".to_owned(), german(terms.start)),
            ("Mindestvertragslaufzeit bis".to_owned(), german(end)),
            ("Kündigungsfrist".to_owned(), notice),
            ("Kündigung muss eingehen bis".to_owned(), german(last)),
            (
                "Danach".to_owned(),
                "unbefristet, jederzeit mit 1 Monat kündbar".to_owned(),
            ),
        ],
        paragraphs,
        closing: "Freundliche Grüße".to_owned(),
        rules: vec![
            rules::TKG_56_3_NOTICE.id.to_owned(),
            rules::TKG_56_3_RENEWED.id.to_owned(),
        ],
    })
}

/// A percentage as printed: `19 %`, `7 %`.
pub fn percent(rate: Decimal) -> String {
    format!(
        "{} %",
        german_number(rate.normalize(), rate.normalize().scale())
    )
}

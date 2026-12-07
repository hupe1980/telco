//! Build and open telco's `CloudEvents` 1.0 envelopes, through `cloudevents-kit`.
//!
//! [`Envelope::new`] takes everything a stack consumer requires as arguments, so none
//! can be forgotten: the partition key (the aggregate), the chain (`correlationid`,
//! `causationid`) and the actor (`authtype`, `authid`) — the last two `None` only for a
//! scheduled pass — and sets the type's classification from the catalogue as a floor
//! that [`Envelope::raise`] can only raise. [`open`] and [`open_as`] refuse an envelope a
//! telco consumer cannot rely on.
//!
//! ```
//! use telco_events::envelope::{self, Actor, Correlation, Envelope, Required};
//! use telco_events::{Payload, bill};
//!
//! let sealed = bill::Sealed {
//!     id: uuid::Uuid::nil(),
//!     number: "RE-2026-000042".into(),
//!     kind: "invoice".into(),
//!     billing_account: uuid::Uuid::nil(),
//! };
//! let event = Envelope::new(
//!     &Payload::of(&sealed),
//!     "bill/42",
//!     Required {
//!         source: "urn:telco:billd",
//!         id: "0193a4e2-7c1a-7000-8000-000000000001",
//!         time: time::macros::datetime!(2026-11-01 05:00 UTC),
//!         business_date: time::macros::date!(2026 - 11 - 01),
//!         correlation: Some(Correlation { correlationid: "seal-2026-11", causationid: "req-7" }),
//!         actor: Some(Actor::ApiKey("billing")),
//!     },
//! )
//! .build()?;
//! let bytes = cloudevents_kit::json::to_vec(&event);
//! let read: bill::Sealed = envelope::open_as(&bytes)?;
//! assert_eq!(read.number, "RE-2026-000042");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub use cloudevents_kit::{self, Event as CloudEvent, Refusal};

use crate::{Category, Classification, DataError, Event, Payload};

/// The chain an event belongs to and its direct cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Correlation<'a> {
    /// The chain: a command's `Correlation-Id` or request id, or the `correlationid` of
    /// the event that caused it.
    pub correlationid: &'a str,
    /// The direct cause: the request's id, or the causing event's `id`.
    pub causationid: &'a str,
}

/// Who caused an event (the `CloudEvents` auth-context extension). A name, never a person's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor<'a> {
    /// A command under an API key, by the key's name.
    ApiKey(&'a str),
    /// An inbound delivery, by the sender's name.
    ServiceAccount(&'a str),
}

impl Actor<'_> {
    /// The `authtype` value.
    #[must_use]
    pub const fn authtype(&self) -> &'static str {
        match self {
            Self::ApiKey(_) => "api_key",
            Self::ServiceAccount(_) => "service_account",
        }
    }

    /// The `authid` value.
    #[must_use]
    pub const fn authid(&self) -> &str {
        match self {
            Self::ApiKey(n) | Self::ServiceAccount(n) => n,
        }
    }
}

/// What every telco envelope must state.
#[derive(Debug, Clone, Copy)]
pub struct Required<'a> {
    /// The emitting service: `urn:telco:<service>` or `<TELCO_SOURCE>/<service>`.
    pub source: &'a str,
    /// Unique per `source`; telco writes a `UUIDv7`.
    pub id: &'a str,
    /// When the fact was recorded (written in UTC).
    pub time: time::OffsetDateTime,
    /// The business day it belongs to (the injected clock's today).
    pub business_date: time::Date,
    /// The chain and cause; `None` only for a scheduled pass.
    pub correlation: Option<Correlation<'a>>,
    /// Who acted; `None` only for a scheduled pass.
    pub actor: Option<Actor<'a>>,
}

/// An envelope being built. Only [`Envelope::raise`] changes the classification, and only
/// upwards.
#[derive(Debug)]
#[must_use]
pub struct Envelope {
    builder: cloudevents_kit::EventBuilder,
    data: Result<cloudevents_kit::Data, Refusal>,
    classification: Classification,
    category: Category,
}

/// Raising refused: the asked level is below the type's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lowered {
    /// The type's level.
    pub floor: Classification,
    /// The level asked for.
    pub asked: Classification,
}

impl std::fmt::Display for Lowered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "dataclassification {} is below the type's {}",
            self.asked.as_str(),
            self.floor.as_str()
        )
    }
}

impl std::error::Error for Lowered {}

const DATE: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

impl Envelope {
    /// One of telco's own types: `dataschema` and classification from the catalogue,
    /// `subject` and `partitionkey` both the aggregate (`bill/{id}`).
    ///
    /// # Panics
    /// Never: a [`Payload`] is only made for a catalogue type.
    pub fn new(payload: &Payload, aggregate: &str, r: Required<'_>) -> Self {
        let t = crate::find(payload.kind()).expect("a payload's type is in the catalogue");
        Self::with(
            payload.kind(),
            t.dataschema,
            payload.data(),
            Some(aggregate),
            Some(aggregate),
            r,
        )
    }

    /// A type outside the catalogue that a service declares (a shared contract's
    /// document under telco's own type): its own `dataschema`, `subject` and
    /// `partitionkey` as its rules say. It is classified as telco's types are
    /// (`confidential` personal data) unless raised.
    pub fn declared(
        kind: &str,
        dataschema: &str,
        data: &serde_json::Value,
        subject: Option<&str>,
        partitionkey: Option<&str>,
        r: Required<'_>,
    ) -> Self {
        Self::with(kind, dataschema, data, subject, partitionkey, r)
    }

    fn with(
        kind: &str,
        dataschema: &str,
        data: &serde_json::Value,
        subject: Option<&str>,
        partitionkey: Option<&str>,
        r: Required<'_>,
    ) -> Self {
        let utc = r.time.to_offset(time::UtcOffset::UTC);
        let mut b = CloudEvent::builder(r.id, r.source, kind)
            .time(utc)
            .datacontenttype("application/json")
            .dataschema(dataschema)
            .extension(
                "businessdate",
                r.business_date
                    .format(DATE)
                    .unwrap_or_else(|_| r.business_date.to_string()),
            );
        if let Some(s) = subject {
            b = b.subject(s);
        }
        if let Some(k) = partitionkey {
            b = b.partitionkey(k);
        }
        if let Some(c) = r.correlation {
            b = b.correlationid(c.correlationid).causationid(c.causationid);
        }
        if let Some(a) = r.actor {
            b = b.authtype(a.authtype()).authid(a.authid());
        }
        let (classification, _, category) = crate::find(kind).map_or(
            (Classification::Confidential, "GDPR", Category::Standard),
            crate::Type::classification,
        );
        Self {
            builder: b,
            data: cloudevents_kit::Data::json(data),
            classification,
            category,
        }
    }

    /// The seller's order reference the event belongs to (extension `orderref`).
    pub fn orderref(mut self, reference: &str) -> Self {
        self.builder = self.builder.extension("orderref", reference);
        self
    }

    /// Raises the classification for this one event.
    ///
    /// # Errors
    /// [`Lowered`] when `level` is below the type's.
    pub fn raise(mut self, level: Classification) -> Result<Self, Lowered> {
        if level < self.classification {
            return Err(Lowered {
                floor: self.classification,
                asked: level,
            });
        }
        self.classification = level;
        Ok(self)
    }

    /// The envelope.
    ///
    /// # Errors
    /// The library's [`Refusal`] when a value is not a valid `CloudEvents` attribute.
    pub fn build(self) -> Result<CloudEvent, Refusal> {
        self.builder
            .data(self.data?)
            .dataclassification(self.classification.as_str())
            .dataregulation(&["GDPR"])
            .datacategory(self.category.as_str())
            .build()
    }
}

const KNOWN: cloudevents_kit::Classifications = cloudevents_kit::Classifications {
    levels: cloudevents_kit::ext::CLASSIFICATION_LEVELS,
    regulations: &["GDPR"],
    categories: &["standard", "sensitive", "special-category"],
};

/// What a telco consumer needs of any event: `time` and a known classification.
const ANY: cloudevents_kit::Profile = cloudevents_kit::Profile::new()
    .require(&["time"])
    .classification(KNOWN);

/// And of telco's own types: their aggregate in `subject` and `partitionkey`.
const OWN: cloudevents_kit::Profile = cloudevents_kit::Profile::new()
    .require(&["time", "subject", "partitionkey"])
    .classification(KNOWN);

/// Why an envelope was not opened.
#[derive(Debug)]
pub enum Opened {
    /// Not a `CloudEvents` 1.0 envelope telco relies on.
    Envelope(Refusal),
    /// The data did not read as the type asked for.
    Data(DataError),
}

impl std::fmt::Display for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Envelope(r) => write!(f, "{r}"),
            Self::Data(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Opened {}

/// Checks a received envelope: `time`, a known classification, and on telco's own types
/// `subject` and `partitionkey`.
///
/// # Errors
/// The first [`Refusal`].
pub fn check(event: &CloudEvent) -> Result<(), Refusal> {
    if crate::find(event.ty()).is_some() {
        OWN.check(event)
    } else {
        ANY.check(event)
    }
}

/// Reads and checks an envelope ([`check`]).
///
/// # Errors
/// The library's [`Refusal`].
pub fn open(bytes: &[u8]) -> Result<CloudEvent, Refusal> {
    let event = cloudevents_kit::json::from_slice(bytes)?;
    check(&event)?;
    Ok(event)
}

/// The data of `event` as `E`, refused for another type or data that does not fit.
///
/// # Errors
/// [`DataError::WrongType`] or [`DataError::Invalid`].
pub fn data_as<E: Event>(event: &CloudEvent) -> Result<E, DataError> {
    if event.ty() != E::TYPE {
        return Err(DataError::WrongType {
            expected: E::TYPE,
            found: event.ty().to_owned(),
        });
    }
    event.data_as::<E>().map_err(|e| DataError::Invalid {
        kind: E::TYPE.to_owned(),
        reason: e.to_string(),
    })
}

/// [`open`], then [`data_as`].
///
/// # Errors
/// [`Opened`].
pub fn open_as<E: Event>(bytes: &[u8]) -> Result<E, Opened> {
    let event = open(bytes).map_err(Opened::Envelope)?;
    data_as(&event).map_err(Opened::Data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bill, contract};

    fn sealed() -> Payload {
        Payload::of(&bill::Sealed {
            id: uuid::Uuid::nil(),
            number: "RE-2026-000001".into(),
            kind: "invoice".into(),
            billing_account: uuid::Uuid::nil(),
        })
    }

    fn required() -> Required<'static> {
        Required {
            source: crate::sources::BILLD,
            id: "0193a4e2-7c1a-7000-8000-000000000001",
            time: time::macros::datetime!(2026-10-05 08:30:00 +02:00),
            business_date: time::macros::date!(2026 - 10 - 05),
            correlation: Some(Correlation {
                correlationid: "chain-1",
                causationid: "req-1",
            }),
            actor: Some(Actor::ApiKey("billing")),
        }
    }

    #[test]
    fn an_envelope_carries_what_a_stack_consumer_requires() {
        let e = Envelope::new(&sealed(), "bill/1", required())
            .build()
            .unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&cloudevents_kit::json::to_vec(&e)).unwrap();
        assert_eq!(v["specversion"], "1.0");
        assert_eq!(v["type"], "de.telco.bill.sealed");
        assert_eq!(v["time"], "2026-10-05T06:30:00Z");
        assert_eq!(
            (&v["subject"], &v["partitionkey"]),
            (&"bill/1".into(), &"bill/1".into())
        );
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
        assert_eq!(
            (&v["correlationid"], &v["causationid"]),
            (&"chain-1".into(), &"req-1".into())
        );
        assert_eq!(
            (&v["authtype"], &v["authid"]),
            (&"api_key".into(), &"billing".into())
        );
        assert!(v.get("sequence").is_none());
        assert_eq!(v["data"]["number"], "RE-2026-000001");
    }

    #[test]
    fn a_scheduled_pass_carries_no_chain_and_no_actor() {
        let r = Required {
            correlation: None,
            actor: None,
            ..required()
        };
        let e = Envelope::new(&sealed(), "bill/1", r).build().unwrap();
        assert!(e.correlation().is_none());
        assert!(e.auth().unwrap().is_none());
    }

    #[test]
    fn the_classification_can_be_raised_never_lowered() {
        let raised = Envelope::new(&sealed(), "bill/1", required())
            .raise(Classification::Restricted)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            raised.classification().unwrap().unwrap().level,
            "restricted"
        );
        let lowered =
            Envelope::new(&sealed(), "bill/1", required()).raise(Classification::Internal);
        assert_eq!(
            lowered.unwrap_err(),
            Lowered {
                floor: Classification::Confidential,
                asked: Classification::Internal
            }
        );
    }

    #[test]
    fn open_as_refuses_another_type_and_a_missing_partition_key_or_time() {
        let e = Envelope::new(&sealed(), "bill/1", required())
            .build()
            .unwrap();
        let bytes = cloudevents_kit::json::to_vec(&e);
        let read: bill::Sealed = open_as(&bytes).unwrap();
        assert_eq!(read.number, "RE-2026-000001");
        match open_as::<contract::Created>(&bytes) {
            Err(Opened::Data(DataError::WrongType { expected, found })) => {
                assert_eq!(
                    (expected, found.as_str()),
                    (contract::CREATED, bill::SEALED)
                );
            }
            other => panic!("{other:?}"),
        }
        for attribute in ["partitionkey", "time", "dataclassification"] {
            let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            v.as_object_mut().unwrap().remove(attribute);
            if attribute == "dataclassification" {
                v.as_object_mut().unwrap().remove("dataregulation");
                v.as_object_mut().unwrap().remove("datacategory");
            }
            let refused = open_as::<bill::Sealed>(&serde_json::to_vec(&v).unwrap());
            assert!(
                matches!(&refused, Err(Opened::Envelope(r)) if r.to_string().contains(attribute)),
                "{attribute}: {refused:?}"
            );
        }
        let mut unknown: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        unknown["dataclassification"] = "secret".into();
        assert!(open_as::<bill::Sealed>(&serde_json::to_vec(&unknown).unwrap()).is_err());
    }

    #[test]
    fn a_declared_type_sets_its_own_subject_and_partition_key() {
        let e = Envelope::declared(
            "de.telco.customer.erased",
            "urn:example:erasure:1",
            &serde_json::json!({"profile": "x"}),
            None,
            None,
            required(),
        )
        .build()
        .unwrap();
        assert!(e.subject().is_none() && e.partitionkey().is_none());
        assert_eq!(e.dataschema(), Some("urn:example:erasure:1"));
        check(&e).unwrap();
    }
}

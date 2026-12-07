//! The payloads are the contract: one per type, strict, free of personal data, and the
//! only way to make an event.

#![cfg(feature = "envelope")]

use telco_events::envelope::{Envelope, Required, data_as};
use telco_events::{ALL, DataError, Event, Payload, bill, contract, customer, validate};
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

#[test]
fn every_type_has_one_payload_and_reads_strictly() {
    assert_eq!(ALL.len(), 28);
    for kind in ALL {
        // An empty object lacks the id every payload carries.
        assert!(
            matches!(
                validate(kind, &serde_json::json!({})),
                Err(DataError::Invalid { .. })
            ),
            "{kind}"
        );
    }
    assert_eq!(
        validate("de.telco.bill.paid", &serde_json::json!({})),
        Err(DataError::UnknownType("de.telco.bill.paid".into()))
    );
}

#[test]
fn a_payload_round_trips_and_an_unknown_field_is_refused() {
    let moved = customer::Moved {
        id: id(1),
        from: time::macros::date!(2026 - 11 - 01),
    };
    let p = Payload::of(&moved);
    assert_eq!(p.kind(), customer::MOVED);
    assert_eq!(
        p.data(),
        &serde_json::json!({ "id": id(1), "from": "2026-11-01" })
    );
    assert_eq!(validate(p.kind(), p.data()), Ok(()));
    let mut extra = p.data().clone();
    extra["street"] = "Hauptstr. 1".into();
    assert!(matches!(
        validate(p.kind(), &extra),
        Err(DataError::Invalid { .. })
    ));
}

#[test]
fn reading_the_wrong_type_is_refused() {
    let p = Payload::of(&contract::Renewed {
        id: id(2),
        renewed_on: time::macros::date!(2028 - 10 - 01),
        rule: "DE-TKG-56-3-renewed".into(),
    });
    let aggregate = format!("contract/{}", id(2));
    let event_id = id(3).to_string();
    let e = Envelope::new(
        &p,
        &aggregate,
        Required {
            source: telco_events::sources::CONTRACTD,
            id: &event_id,
            time: time::OffsetDateTime::UNIX_EPOCH,
            business_date: time::macros::date!(2028 - 10 - 01),
            correlation: None,
            actor: None,
        },
    )
    .build()
    .unwrap();
    let back: contract::Renewed = data_as(&e).unwrap();
    assert_eq!(back.rule, "DE-TKG-56-3-renewed");
    assert_eq!(
        data_as::<bill::Sealed>(&e),
        Err(DataError::WrongType {
            expected: bill::SEALED,
            found: contract::RENEWED.into()
        })
    );
    assert_eq!(<contract::Renewed as Event>::TYPE, contract::RENEWED);
}

#[cfg(feature = "schema")]
#[test]
fn no_payload_carries_personal_data() {
    // Events reach every subscriber and cannot be recalled: a name, an address or a
    // contact belongs behind the API, read under the reader's own rights.
    const PERSONAL: &[&str] = &[
        "name", "street", "postcode", "city", "address", "email", "phone", "iban", "msisdn",
        "imsi", "value", "amount",
    ];
    fn walk(v: &serde_json::Value, kind: &str) {
        if let Some(props) = v.get("properties").and_then(|p| p.as_object()) {
            for (k, inner) in props {
                assert!(
                    !PERSONAL.iter().any(|p| k.contains(p)),
                    "{kind}: property {k}"
                );
                walk(inner, kind);
            }
        }
        for key in ["$defs", "definitions"] {
            if let Some(defs) = v.get(key).and_then(|d| d.as_object()) {
                for inner in defs.values() {
                    walk(inner, kind);
                }
            }
        }
    }
    for kind in ALL {
        let s = telco_events::schema(kind).expect("a schema");
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["title"], *kind);
        assert_eq!(v["additionalProperties"], false, "{kind} must be strict");
        walk(&v, kind);
    }
}

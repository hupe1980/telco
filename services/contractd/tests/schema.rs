//! What the database itself guarantees, as the runtime role.

mod common;

use contractd::store::{Change, record};
use serde_json::json;
use time::macros::date;

/// The SQLSTATE: 42501 is `insufficient_privilege` — refused for lack of rights, not
/// because the statement was wrong.
fn code(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
}

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

#[tokio::test]
async fn history_cannot_be_changed_by_the_runtime_role() {
    let c = ctx!(date!(2026 - 10 - 01));
    c.signup().await;
    for sql in [
        "UPDATE facts SET kind = 'x'",
        "DELETE FROM facts",
        "UPDATE events SET type = 'de.telco.x.y'",
        "DELETE FROM events",
        "DROP TRIGGER facts_append_only ON facts",
        "ALTER TABLE contracts DROP CONSTRAINT contracts_check",
        "ALTER TABLE identifiers DROP CONSTRAINT identifiers_kind_value_valid_excl",
    ] {
        let err = sqlx::query(sql).execute(&c.pool).await.expect_err(sql);
        assert_eq!(code(&err).as_deref(), Some("42501"), "{sql}: {err}");
    }
    // Not even the owner rewrites history: the trigger refuses every role.
    let err = sqlx::query("UPDATE facts SET kind = 'x'")
        .execute(&c.owner)
        .await
        .unwrap_err();
    assert_eq!(code(&err).as_deref(), Some("42501"), "{err}");
    c.finish().await;
}

#[tokio::test]
async fn hostile_text_round_trips_as_data() {
    let c = ctx!(date!(2026 - 10 - 01));
    let name = "Robert'); DROP TABLE customers; --";
    let (s, v) = c.call("POST", "/customers", Some(json!({ "name": name, "street": "S", "postcode": "1", "city": "C", "consumer": true, "salutation": "du" }))).await;
    assert_eq!(s, axum::http::StatusCode::CREATED);
    let (_, back) = c
        .call(
            "GET",
            &format!("/customers/{}", v["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert_eq!(back["name"], name);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM customers")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    c.finish().await;
}

#[tokio::test]
async fn a_failing_event_rolls_back_the_change_and_its_fact() {
    let c = ctx!(date!(2026 - 10 - 01));
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("INSERT INTO customers (id, name, street, postcode, city, consumer, salutation, created_on) VALUES ($1, 'A', 'S', '1', 'C', true, 'sie', $2)")
        .bind(uuid::Uuid::now_v7())
        .bind(date!(2026 - 10 - 01))
        .execute(&mut *tx)
        .await
        .unwrap();
    // A well-typed event contractd does not own: its schema refuses `de.telco.bill.*`.
    let bad = Change {
        subject: "customer/x".into(),
        kind: "customer-created",
        event: telco_events::Payload::of(&telco_events::bill::Sealed {
            id: uuid::Uuid::nil(),
            billing_account: uuid::Uuid::nil(),
            number: "UE-2026-000001".into(),
            kind: "invoice".into(),
        }),
        business_date: date!(2026 - 10 - 01),
        effective_on: None,
        actor: "api",
        dedup: None,
    };
    assert!(record(&mut tx, bad).await.is_err());
    drop(tx); // rolled back
    let customers: i64 = sqlx::query_scalar("SELECT count(*) FROM customers")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM facts")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!((customers, facts), (0, 0));
    c.finish().await;
}

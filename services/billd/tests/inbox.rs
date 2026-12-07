//! The boundary: signed deliveries, the inbox, the projection read back from a source
//! that need not be contractd, schema isolation, the clock in dependency order, the open
//! product routes and MCP.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use telco_service::auth::Keys;
use telco_service::webhook::{self, Secret};
use time::macros::date;
use tower::ServiceExt;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

/// SQLSTATE 42501, `insufficient_privilege`.
fn code(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
}

fn envelope(id: uuid::Uuid, kind: &str, subject: &str) -> Value {
    json!({
        "specversion": "1.0", "id": id, "source": "urn:telco:crm", "type": kind,
        "subject": subject, "time": "2026-10-05T06:00:00Z", "datacontenttype": "application/json",
        "dataschema": format!("https://hupe1980.github.io/telco/schemas/events/v1/{kind}.json"),
        "partitionkey": subject, "dataclassification": "confidential", "dataregulation": "GDPR",
        "datacategory": "standard", "businessdate": "2026-10-05", "data": {}
    })
}

/// A signed `POST /inbox`.
fn delivery(event: &Value, secret: &str, ts: i64) -> Request<Body> {
    let body = event.to_string();
    let id = event["id"].as_str().unwrap().to_owned();
    let sig = webhook::sign(&Secret::parse(secret).unwrap(), &id, ts, body.as_bytes());
    Request::builder()
        .method("POST")
        .uri("/inbox")
        .header(header::CONTENT_TYPE, "application/cloudevents+json")
        .header(webhook::ID, &id)
        .header(webhook::TIMESTAMP, ts.to_string())
        .header(webhook::SIGNATURE, sig)
        .body(Body::from(body))
        .unwrap()
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn inbox_rows(c: &common::Ctx) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM inbox")
        .fetch_one(&c.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn outage_approvals_require_the_source_bound_subscription_and_an_id_only_payload() {
    let c = ctx!(date!(2026 - 11 - 08));
    let case = uuid::Uuid::new_v4();
    let mut valid = envelope(
        uuid::Uuid::new_v4(),
        telco_events::subscription::OUTAGE_CREDIT_APPROVED,
        &format!("subscription/{SUBSCRIPTION}"),
    );
    valid["source"] = telco_events::sources::CONTRACTD.into();
    valid["data"] = json!({"id":SUBSCRIPTION,"case_id":case});
    for (field, value) in [
        ("source", json!("urn:telco:crm")),
        ("subject", json!(format!("subscription/{ACCOUNT}"))),
        (
            "data",
            json!({"id":SUBSCRIPTION,"case_id":case,"amount":"20.00"}),
        ),
    ] {
        let mut invalid = valid.clone();
        invalid[field] = value;
        let (status, problem) = send(
            &c.app,
            delivery(&invalid, common::SECRET, webhook::now_unix()),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(problem["code"], "request.invalid");
    }
    let (status, _) = send(
        &c.app,
        delivery(&valid, common::SECRET, webhook::now_unix()),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(inbox_rows(&c).await, 0);
    c.finish().await;
}

#[tokio::test]
async fn a_queued_award_is_retried_until_the_accounting_peer_confirms_posting() {
    let c = ctx!(date!(2026 - 11 - 08));
    let case = uuid::Uuid::new_v4();
    let award = json!({"id":case,"subscription":SUBSCRIPTION,"account":ACCOUNT,"approved_on":"2026-11-08",
        "amount":"20.00","rule":telco_core::rules::TKG_58_3_OUTAGE.id});
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = attempts.clone();
    let peers = Router::new()
        .route(
            &format!("/outage-cases/{case}/award"),
            get(move || async move { Json(award) }),
        )
        .route(
            "/outage-credits",
            axum::routing::post(move || async move {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::NO_CONTENT
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, peers).await.unwrap() });
    let mut state = c.billd_state.clone();
    state.source = Arc::new(billd::source::Source::new(&url, None));
    state.ledger = Some(Arc::new(billd::ledger::Handle::new(
        &url,
        "test-only".into(),
    )));
    let billing = billd::router(state, Keys::operator(common::TOKEN), None);
    let mut event = envelope(
        uuid::Uuid::new_v4(),
        telco_events::subscription::OUTAGE_CREDIT_APPROVED,
        &format!("subscription/{SUBSCRIPTION}"),
    );
    event["source"] = telco_events::sources::CONTRACTD.into();
    event["data"] = json!({"id":SUBSCRIPTION,"case_id":case});
    let retry = || delivery(&event, common::SECRET, webhook::now_unix());
    let (status, problem) = send(&billing, retry()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(problem["code"], "ledger.unavailable");
    assert_eq!(inbox_rows(&c).await, 0);
    assert_eq!(send(&billing, retry()).await.1["outcome"], "applied");
    assert_eq!(send(&billing, retry()).await.1["outcome"], "duplicate");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    server.abort();
    c.finish().await;
}

// ---------------------------------------------------------------- a stand-in source

/// A source that is not contractd: the four reads from a map, counting requests.
#[derive(Clone, Default)]
struct StandIn {
    resources: Arc<Mutex<BTreeMap<String, Value>>>,
    requests: Arc<AtomicUsize>,
    down: Arc<std::sync::atomic::AtomicBool>,
}

async fn read(
    State(s): State<StandIn>,
    Path((collection, id)): Path<(String, String)>,
) -> (StatusCode, Json<Value>) {
    s.requests.fetch_add(1, Ordering::SeqCst);
    if s.down.load(Ordering::SeqCst) {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
    }
    match s
        .resources
        .lock()
        .unwrap()
        .get(&format!("/{collection}/{id}"))
    {
        Some(v) => (StatusCode::OK, Json(v.clone())),
        None => (StatusCode::NOT_FOUND, Json(json!({}))),
    }
}

/// billd over the estate's database, reading from a stand-in on a loopback port.
async fn with_stand_in(c: &common::Ctx, secrets: Vec<Secret>) -> (Router, StandIn) {
    let stand_in = StandIn::default();
    let app = Router::new()
        .route("/{collection}/{id}", get(read))
        .with_state(stand_in.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let mut state = c.billd_state.clone();
    state.source = Arc::new(billd::source::Source::new(
        &url,
        Some("crm-token-0123456789".into()),
    ));
    state.inbox_secrets = Arc::new(secrets);
    let router = billd::router(state, Keys::operator(common::TOKEN), None);
    (router, stand_in)
}

const ACCOUNT: &str = "0193a4e2-7c1a-7000-8000-00000000a001";
const CUSTOMER: &str = "0193a4e2-7c1a-7000-8000-00000000c001";
const CONTRACT: &str = "0193a4e2-7c1a-7000-8000-00000000d001";
const SUBSCRIPTION: &str = "0193a4e2-7c1a-7000-8000-00000000e001";

/// A CRM's fibre customer paying by direct debit, with its own customer number.
fn crm_resources(s: &StandIn) {
    let mut r = s.resources.lock().unwrap();
    r.insert(format!("/customers/{CUSTOMER}"), json!({
        "id": CUSTOMER, "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345",
        "city": "Musterstadt", "country": "DE", "consumer": true, "salutation": "sie"
    }));
    r.insert(format!("/billing-accounts/{ACCOUNT}"), json!({
        "id": ACCOUNT, "number": "CRM-77-0042", "customer_id": CUSTOMER, "payment_terms_days": 14,
        "vat_id": null, "buyer_reference": null, "peppol_id": null, "invoice_email": null,
        "payment_method": "direct-debit", "mandate_reference": "CRM-M-0042",
        "mandate_signed_on": "2026-09-20", "iban": "DE89370400440532013000"
    }));
    r.insert(format!("/contracts/{CONTRACT}"), json!({
        "id": CONTRACT, "billing_account_id": ACCOUNT, "consumer": true, "start_on": "2026-10-01",
        "initial_months": 24, "notice_months": 1, "renews": true, "state": "effective",
        "termination_effective_on": null, "ended_on": null
    }));
    r.insert(format!("/subscriptions/{SUBSCRIPTION}"), json!({
        "id": SUBSCRIPTION, "contract_id": CONTRACT, "product": "Glasfaser", "state": "active",
        "active_from": "2026-10-01", "ends_on": null,
        "plans": [{ "plan": "glasfaser-1000", "book_version": "example-fibre@2026-11", "from_on": "2026-10-01", "to_on": null }]
    }));
}

/// The customer is erased at the source: the projection follows, the sealed bill stays.
async fn erased_at_the_source(
    c: &common::Ctx,
    billd: &Router,
    crm: &StandIn,
    now: i64,
    bill: &Value,
) {
    crm.resources.lock().unwrap().insert(
        format!("/customers/{CUSTOMER}"),
        json!({
            "id": CUSTOMER, "name": null, "street": null, "postcode": null, "city": null,
            "country": "DE", "consumer": true, "salutation": "du", "erased_on": "2026-11-01"
        }),
    );
    // The stack's erasure@1 envelope: the request's reference, never the person, and no
    // partition key; the customer is the data's telco-scheme party.
    let mut erased = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.customer.erased",
        "DSAR-2026-0173",
    );
    erased.as_object_mut().unwrap().remove("partitionkey");
    erased["dataschema"] = json!("urn:open-utility-stack:erasure:1");
    erased["data"] = json!({
        "profile": "erasure@1", "client_reference": "DSAR-2026-0173", "basis": "request",
        "subject": { "kind": "party", "id": CUSTOMER, "scheme": "telco" },
        "erased_at": "2026-11-01T09:00:00Z"
    });
    let journal = c.ledger.head().await.expect("the journal's head");
    let (_, v) = send(billd, delivery(&erased, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "applied", "{v}");
    let (name, street, iban, email): (String, String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT name, street, iban_masked, invoice_email FROM accounts WHERE id = $1::uuid",
        )
        .bind(ACCOUNT)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        (name.as_str(), street.as_str(), iban, email),
        ("", "", None, None)
    );
    let (_, kept) = c
        .call("GET", &format!("/billing-accounts/{ACCOUNT}/bills"), None)
        .await;
    assert_eq!(
        kept[0]["content"], bill["content"],
        "a sealed bill is retained"
    );
    assert_eq!(
        format!("{:?}", c.ledger.head().await.expect("the journal's head")),
        format!("{journal:?}"),
        "the ledger's journal is unchanged"
    );
}

#[tokio::test]
async fn a_source_that_is_not_contractd_is_billed_and_its_iban_stays_masked() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (billd, crm) = with_stand_in(&c, vec![Secret::parse(common::SECRET).unwrap()]).await;
    crm_resources(&crm);
    let now = webhook::now_unix();
    let event = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.subscription.activated",
        &format!("subscription/{SUBSCRIPTION}"),
    );
    let (s, v) = send(&billd, delivery(&event, common::SECRET, now)).await;
    assert_eq!(
        (s, v["outcome"].clone()),
        (StatusCode::OK, json!("applied")),
        "{v}"
    );
    // The whole chain was read: subscription, contract, account, customer.
    assert_eq!(crm.requests.load(Ordering::SeqCst), 4);
    let (number, iban): (String, Option<String>) =
        sqlx::query_as("SELECT customer_number, iban_masked FROM accounts WHERE id = $1::uuid")
            .bind(ACCOUNT)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(
        (number.as_str(), iban.as_deref()),
        ("CRM-77-0042", Some("DE…3000"))
    );
    // The customer moves: a customer event refreshes every account of that customer.
    crm.resources.lock().unwrap().insert(
        format!("/customers/{CUSTOMER}"),
        json!({
            "id": CUSTOMER, "name": "Erika Mustermann", "street": "Neuer Weg 9", "postcode": "12345",
            "city": "Musterstadt", "country": "DE", "consumer": true, "salutation": "du"
        }),
    );
    let moved = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.customer.created",
        &format!("customer/{CUSTOMER}"),
    );
    let (_, v) = send(&billd, delivery(&moved, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "applied");
    let (street, salutation, by): (String, String, String) =
        sqlx::query_as("SELECT street, salutation, source_event FROM accounts WHERE id = $1::uuid")
            .bind(ACCOUNT)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(
        (street.as_str(), salutation.as_str()),
        ("Neuer Weg 9", "du")
    );
    assert_eq!(
        by,
        moved["id"].as_str().unwrap(),
        "the row names the event that wrote it"
    );
    // billd seals the CRM's customer like its own.
    let (s, b) = send(
        &billd,
        Request::builder()
            .method("PUT")
            .uri("/clock")
            .header(header::AUTHORIZATION, format!("Bearer {}", common::TOKEN))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "today": "2026-11-01" }).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert!(b["passes"]["sealed"].as_u64().unwrap() >= 1, "{b}");
    let (_, sealed) = c
        .call("GET", &format!("/billing-accounts/{ACCOUNT}/bills"), None)
        .await;
    let bill = &sealed[0];
    let doc = &bill["content"]["document"];
    assert_eq!(doc["recipient"]["customer_number"], "CRM-77-0042");
    assert_eq!(doc["payment"]["iban"], "DE…3000");
    // No billd table holds the full IBAN.
    let dump: String = sqlx::query_scalar(
        "SELECT concat((SELECT string_agg(a::text, '') FROM accounts a),
                       (SELECT string_agg(b::text, '') FROM bills b),
                       (SELECT string_agg(f::text, '') FROM facts f),
                       (SELECT string_agg(e::text, '') FROM events e))",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert!(!dump.contains("0532013000"), "a full IBAN reached billd");

    erased_at_the_source(&c, &billd, &crm, now, bill).await;
    c.finish().await;
}

#[tokio::test]
async fn forged_stale_or_unsigned_deliveries_are_refused_and_nothing_is_recorded() {
    let c = ctx!(date!(2026 - 10 - 01));
    let other = "another-secret-entirely-0123456789";
    let (billd, crm) = with_stand_in(
        &c,
        vec![
            Secret::parse(other).unwrap(),
            Secret::parse(common::SECRET).unwrap(),
        ],
    )
    .await;
    crm_resources(&crm);
    let now = webhook::now_unix();
    let subject = format!("subscription/{SUBSCRIPTION}");
    let ev = || {
        envelope(
            uuid::Uuid::now_v7(),
            "de.telco.subscription.activated",
            &subject,
        )
    };
    let wrong = "wrong-secret-wrong-secret-0123456789";
    for (name, req) in [
        ("wrong secret", delivery(&ev(), wrong, now)),
        (
            "ten minutes old",
            delivery(&ev(), common::SECRET, now - 600),
        ),
        (
            "from the future",
            delivery(&ev(), common::SECRET, now + 600),
        ),
        ("no signature", {
            let mut r = delivery(&ev(), common::SECRET, now);
            r.headers_mut().remove(webhook::SIGNATURE);
            r
        }),
        ("no id", {
            let mut r = delivery(&ev(), common::SECRET, now);
            r.headers_mut().remove(webhook::ID);
            r
        }),
    ] {
        let (s, v) = send(&billd, req).await;
        assert_eq!(
            (s, v["code"].clone()),
            (StatusCode::UNAUTHORIZED, json!("inbox.unauthenticated")),
            "{name}: {v}"
        );
        assert!(!v.to_string().contains(common::SECRET), "{name}");
    }
    assert_eq!(inbox_rows(&c).await, 0);
    assert_eq!(
        crm.requests.load(Ordering::SeqCst),
        0,
        "nothing was read for a refused delivery"
    );
    // The second of two accepted secrets is accepted (rotation).
    let (s, v) = send(&billd, delivery(&ev(), common::SECRET, now)).await;
    assert_eq!(
        (s, v["outcome"].clone()),
        (StatusCode::OK, json!("applied")),
        "{v}"
    );
    // A body over the limit is refused before anything else.
    let big = json!({ "pad": "x".repeat(70_000) });
    let mut req = delivery(
        &envelope(
            uuid::Uuid::now_v7(),
            "de.telco.subscription.activated",
            &subject,
        ),
        common::SECRET,
        now,
    );
    *req.body_mut() = Body::from(big.to_string());
    let (s, _) = send(&billd, req).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    c.finish().await;
}

#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one delivery story, step by step")]
async fn redeliveries_hostile_subjects_unknown_types_gone_and_unavailable_sources() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (billd, crm) = with_stand_in(&c, vec![Secret::parse(common::SECRET).unwrap()]).await;
    crm_resources(&crm);
    let now = webhook::now_unix();
    let subject = format!("subscription/{SUBSCRIPTION}");
    let first = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.subscription.activated",
        &subject,
    );
    let (_, v) = send(&billd, delivery(&first, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "applied");
    let rows = inbox_rows(&c).await;
    let reads = crm.requests.load(Ordering::SeqCst);
    // Redelivered: taken before, nothing read, nothing written.
    let (s, v) = send(&billd, delivery(&first, common::SECRET, now)).await;
    assert_eq!(
        (s, v["outcome"].clone()),
        (StatusCode::OK, json!("duplicate"))
    );
    assert_eq!(inbox_rows(&c).await, rows);
    assert_eq!(crm.requests.load(Ordering::SeqCst), reads);
    // A subject that is a path, another kind, or garbage: ignored, never requested.
    for hostile in [
        "subscription/../billing-accounts".to_owned(),
        format!("subscription/{SUBSCRIPTION}/../../billing-accounts/{ACCOUNT}"),
        "subscription/http://evil.example/x".to_owned(),
        format!("bill/{SUBSCRIPTION}"),
    ] {
        let e = envelope(
            uuid::Uuid::now_v7(),
            "de.telco.subscription.activated",
            &hostile,
        );
        let (s, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
        assert_eq!(
            (s, v["outcome"].clone()),
            (StatusCode::OK, json!("ignored")),
            "{hostile}"
        );
    }
    assert_eq!(
        crm.requests.load(Ordering::SeqCst),
        reads,
        "a hostile subject was requested"
    );
    // A type billd does not use: taken, no effect.
    let e = envelope(uuid::Uuid::now_v7(), "de.esales.order.captured", &subject);
    let (_, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "ignored");
    // An id need not be a UUID: CloudEvents allows any string, and the inbox keys on
    // (sender, source, id). The same id again is a duplicate.
    let mut e = envelope(uuid::Uuid::now_v7(), "de.esales.order.captured", &subject);
    e["id"] = json!("esales-2026-12-04-000017");
    let (s, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(
        (s, v["outcome"].clone()),
        (StatusCode::OK, json!("ignored"))
    );
    let (_, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "duplicate");
    // Without a classification an event is refused before anything is recorded.
    let before = inbox_rows(&c).await;
    for class in [Value::Null, json!("secret")] {
        let mut e = envelope(
            uuid::Uuid::now_v7(),
            "de.telco.subscription.restricted",
            &subject,
        );
        e["dataclassification"] = class;
        let (s, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
        assert_eq!(
            (s, v["code"].clone()),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                json!("inbox.classification")
            )
        );
    }
    assert_eq!(inbox_rows(&c).await, before);
    // The source no longer knows the subscription: gone, recorded, nothing changed.
    let unknown = uuid::Uuid::now_v7();
    let e = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.subscription.ended",
        &format!("subscription/{unknown}"),
    );
    let (_, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "gone");
    // The source cannot answer: 503, nothing recorded, so the sender delivers again.
    crm.down.store(true, Ordering::SeqCst);
    let before = inbox_rows(&c).await;
    let e = envelope(
        uuid::Uuid::now_v7(),
        "de.telco.subscription.restricted",
        &subject,
    );
    let (s, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!("inbox.source-unavailable")
        )
    );
    assert_eq!(inbox_rows(&c).await, before);
    crm.down.store(false, Ordering::SeqCst);
    let (_, v) = send(&billd, delivery(&e, common::SECRET, now)).await;
    assert_eq!(v["outcome"], "applied", "the retry succeeds");
    // Every inbox entry says what it was.
    let entries: Vec<(String, String, String)> =
        sqlx::query_as("SELECT type, subject, outcome FROM inbox ORDER BY received_at")
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert!(
        entries
            .iter()
            .any(|(t, s, o)| t == "de.telco.subscription.activated"
                && *s == subject
                && o == "applied")
    );
    assert!(entries.iter().any(|(_, _, o)| o == "gone"));
    // The inbox is history.
    let err = sqlx::query("DELETE FROM inbox")
        .execute(&c.pool)
        .await
        .unwrap_err();
    assert_eq!(code(&err).as_deref(), Some("42501"));
    c.finish().await;
}

#[tokio::test]
async fn neither_service_can_read_the_others_schema() {
    let c = ctx!(date!(2026 - 10 - 01));
    c.signup().await;
    for (pool, sql) in [
        (&c.pool, "SELECT count(*) FROM contractd.customers"),
        (&c.pool, "SELECT count(*) FROM contractd.billing_accounts"),
        (&c.contracts, "SELECT count(*) FROM billd.bills"),
        (&c.contracts, "SELECT count(*) FROM billd.accounts"),
        (&c.contracts, "SELECT count(*) FROM ledger.entries"),
    ] {
        let err = sqlx::query(sql).execute(pool).await.expect_err(sql);
        assert_eq!(code(&err).as_deref(), Some("42501"), "{sql}: {err}");
    }
    c.finish().await;
}

/// An approved fibre contract with an active subscription: (account, contract, subscription).
async fn fibre_line(c: &common::Ctx) -> (String, String, String) {
    let (_, account, contract) = c.signup().await;
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (s, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser", "plan": "glasfaser-1000", "book_version": "example-fibre@2026-11" })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sid = sub["id"].as_str().unwrap().to_owned();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": "2026-10-01" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    (account, contract, sid)
}

#[tokio::test]
async fn the_clock_moves_contractd_first_and_billd_bills_a_current_world() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, contract, _) = fibre_line(&c).await;
    c.set_today(date!(2028 - 12 - 02)).await;
    let (st, t) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/termination"),
            Some(json!({ "received_on": "2028-08-15", "requested_on": "2028-12-15" })),
        )
        .await;
    assert_eq!(
        (st, t["effective"].clone()),
        (StatusCode::OK, json!("2028-12-15"))
    );
    let after = date!(2029 - 01 - 02);
    // contractd's clock alone: it ends the contract and delivers before it answers.
    let s = c
        .contractd
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/clock")
                .header(header::AUTHORIZATION, format!("Bearer {}", common::TOKEN))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "today": telco_core::period::iso(after) }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
        .status();
    assert_eq!(s, StatusCode::OK);
    let state: String = sqlx::query_scalar("SELECT state FROM contracts WHERE id = $1::uuid")
        .bind(&contract)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        state, "ended",
        "billd's projection is current when contractd answers"
    );
    // Then billd's: the final bill.
    c.set_today(after).await;
    let (_, bills) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert!(
        bills
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["kind"] == "final"),
        "{bills}"
    );
    c.finish().await;
}

#[tokio::test]
async fn each_service_says_what_it_is_without_a_token() {
    let c = ctx!(date!(2026 - 10 - 01));
    for (app, source, emits) in [
        (
            &c.contractd,
            "urn:telco:contractd",
            "de.telco.contract.ended",
        ),
        (&c.app, "urn:telco:billd", "de.telco.bill.sealed"),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/openapi.yaml")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let text = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
            .unwrap();
        assert!(text.starts_with("openapi: 3.1.0"));
        let (s, v) = send(
            app,
            Request::builder()
                .uri("/event-types")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["source"], source);
        assert!(
            v["emits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["type"] == emits && t["meaning"].as_str().is_some_and(|m| m.len() > 10)),
            "{v}"
        );
    }
    let (_, v) = send(
        &c.app,
        Request::builder()
            .uri("/event-types")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        v["consumes"].as_array().unwrap().len(),
        telco_events::CATALOGUE
            .iter()
            .filter(|t| t.source == telco_events::sources::CONTRACTD)
            .count(),
        "every type contractd owns (not the test ping every service sends): {v}"
    );
    c.finish().await;
}

async fn mcp(
    app: &Router,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::HOST, "127.0.0.1");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let res = app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes);
    // JSON, or one server-sent event whose data is the JSON.
    let json_text = text
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .map_or_else(|| text.to_string(), str::to_owned);
    (
        status,
        serde_json::from_str(&json_text).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn mcp_tools_are_read_only_twins_of_the_rest_routes() {
    let c = ctx!(date!(2026 - 10 - 01));
    // Off unless mounted: contractd's router in the estate has none.
    let (s, _) = mcp(&c.contractd, Some(common::TOKEN), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // Behind the token.
    let (s, _) = mcp(&c.app, None, "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = mcp(&c.app, Some(common::TOKEN), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let tools = v["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, billd::mcp::TOOLS);
    for t in tools {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{t}");
    }
    // explain_bill quotes the bill's own lines.
    let (account, _, _) = fibre_line(&c).await;
    c.set_today(date!(2026 - 10 - 01)).await;
    let (_, bills) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    let id = bills[0]["id"].as_str().unwrap();
    let (_, rest) = c.call("GET", &format!("/bills/{id}"), None).await;
    let (_, v) = mcp(
        &c.app,
        Some(common::TOKEN),
        "tools/call",
        json!({ "name": "explain_bill", "arguments": { "id": id } }),
    )
    .await;
    let content = &v["result"]["content"][0];
    let answer: Value = content
        .get("text")
        .and_then(Value::as_str)
        .and_then(|t| serde_json::from_str(t).ok())
        .or_else(|| content.get("json").cloned())
        .unwrap_or_else(|| panic!("{v}"));
    let rest_lines: Vec<Value> = rest["content"]["document"]["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["lines"].as_array().unwrap().clone())
        .collect();
    assert_eq!(answer["lines"], Value::Array(rest_lines));
    assert!(
        answer["lines"][0]["why"]
            .as_str()
            .is_some_and(|w| !w.is_empty()),
        "{answer}"
    );
    c.finish().await;
}

#[test]
fn billd_reads_the_erasure_type_contractd_emits() {
    assert_eq!(
        billd::api::CUSTOMER_ERASED,
        contractd::roles::CUSTOMER_ERASED
    );
}

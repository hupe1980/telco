//! The conformance kit: holds a running service to telco's boundary.
//!
//! [`contractd`] checks what billd relies on from whatever stands where contractd stands:
//! the four reads with the fields billd reads (the IBAN masked), the event feed as
//! `CloudEvents` in order with a working type filter, the catalogue and the API
//! description, authentication and RFC 9457 problems. [`billd`] checks billd's inbox:
//! a forged delivery refused, an unknown type taken without effect, a redelivery
//! answered as a duplicate. Each failed check names the operation and what was expected.

use std::fmt;

use serde_json::{Value, json};
use telco_service::webhook::{self, Secret};

/// One check.
#[derive(Debug, Clone)]
pub struct Check {
    /// What was checked: an operation or an event type.
    pub name: String,
    /// Whether it held.
    pub ok: bool,
    /// What was found when it did not.
    pub detail: String,
}

/// Every check against one service.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The checks, in the order run.
    pub checks: Vec<Check>,
}

impl Report {
    fn check(&mut self, name: impl Into<String>, ok: bool, detail: impl Into<String>) -> bool {
        self.checks.push(Check {
            name: name.into(),
            ok,
            detail: if ok { String::new() } else { detail.into() },
        });
        ok
    }

    /// Whether every check held.
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in &self.checks {
            if c.ok {
                writeln!(f, "✓ {}", c.name)?;
            } else {
                writeln!(f, "✗ {} — {}", c.name, c.detail)?;
            }
        }
        let failed = self.checks.iter().filter(|c| !c.ok).count();
        write!(f, "{} checks, {failed} failed", self.checks.len())
    }
}

/// A target: its base URL and the bearer token.
#[derive(Debug, Clone)]
pub struct Target {
    /// `http://127.0.0.1:9401`.
    pub base: String,
    /// The API token.
    pub token: String,
    /// The deployment's `TELCO_SOURCE`, when it sets one: the target's events then
    /// carry `<source>/<service>` instead of `urn:telco:<service>`.
    pub source: Option<String>,
}

impl Target {
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base.trim_end_matches('/'))
    }
}

struct Http {
    client: reqwest::Client,
    target: Target,
}

struct Answer {
    status: u16,
    media: String,
    body: Value,
    text: String,
}

impl Http {
    async fn send(&self, method: &str, path: &str, body: Option<&Value>, token: bool) -> Answer {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut req = self.client.request(method, self.target.url(path));
        if token {
            req = req.bearer_auth(&self.target.token);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        match req.send().await {
            Ok(res) => {
                let status = res.status().as_u16();
                let media = res
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let text = res.text().await.unwrap_or_default();
                let body = serde_json::from_str(&text).unwrap_or(Value::Null);
                Answer {
                    status,
                    media,
                    body,
                    text,
                }
            }
            Err(e) => Answer {
                status: 0,
                media: String::new(),
                body: Value::Null,
                text: format!(
                    "no answer: {}",
                    if e.is_connect() {
                        "cannot connect"
                    } else {
                        "request failed"
                    }
                ),
            },
        }
    }
}

fn is_problem(a: &Answer, status: u16) -> Result<(), String> {
    if a.status != status {
        return Err(format!(
            "expected {status}, got {} {}",
            a.status,
            short(&a.text)
        ));
    }
    if !a.media.starts_with("application/problem+json") {
        return Err(format!(
            "expected application/problem+json, got {}",
            a.media
        ));
    }
    for k in ["type", "title", "status", "code", "detail"] {
        if a.body.get(k).is_none() {
            return Err(format!("the problem has no `{k}`"));
        }
    }
    Ok(())
}

fn short(s: &str) -> String {
    s.chars().take(160).collect()
}

fn missing(v: &Value, fields: &[&str]) -> Vec<String> {
    fields
        .iter()
        .filter(|f| v.get(**f).is_none())
        .map(|f| (*f).to_owned())
        .collect()
}

async fn common_checks(r: &mut Report, h: &Http, catalogue: &str) {
    let source = telco_service::source::of(h.target.source.as_deref(), catalogue);
    let a = h.send("GET", "/livez", None, false).await;
    r.check(
        "GET /livez is not on the public port",
        a.status == 404,
        format!(
            "expected 404 (probes belong on the operations listener), got {}",
            a.status
        ),
    );
    let a = h.send("GET", "/openapi.yaml", None, false).await;
    r.check(
        "GET /openapi.yaml",
        a.status == 200 && a.text.starts_with("openapi: 3.1"),
        "expected an OpenAPI 3.1 document without a token",
    );
    let a = h.send("GET", "/event-types", None, false).await;
    r.check(
        "GET /event-types",
        a.status == 200 && a.body["source"] == source && a.body["emits"].is_array(),
        format!(
            "expected source {source} and the emitted types, got {}",
            short(&a.text)
        ),
    );
    let id = uuid::Uuid::now_v7();
    let a = h.send("GET", &format!("/bills/{id}"), None, false).await;
    let a2 = h
        .send("GET", &format!("/customers/{id}"), None, false)
        .await;
    let refused = [a, a2]
        .into_iter()
        .find(|a| a.status != 404)
        .unwrap_or(Answer {
            status: 0,
            media: String::new(),
            body: Value::Null,
            text: String::new(),
        });
    let ok = is_problem(&refused, 401);
    r.check(
        "a request without a token",
        ok.is_ok(),
        ok.err().unwrap_or_default(),
    );
}

/// Checks a service standing where contractd stands. `ids` names an existing customer,
/// billing account, contract and subscription when the target does not take creations.
pub async fn contractd(target: Target, ids: Option<[String; 4]>) -> Report {
    let h = Http {
        client: telco_service::delivery::client(),
        target,
    };
    let mut r = Report::default();
    common_checks(&mut r, &h, telco_events::sources::CONTRACTD).await;
    let unknown = uuid::Uuid::now_v7();
    let a = h
        .send("GET", &format!("/contracts/{unknown}"), None, true)
        .await;
    let ok = is_problem(&a, 404);
    r.check(
        "GET /contracts/{unknown}",
        ok.is_ok(),
        ok.err().unwrap_or_default(),
    );

    let ids = match ids {
        Some(ids) => Some(ids),
        None => create_chain(&h, &mut r).await,
    };
    let Some([customer, account, contract, subscription]) = ids else {
        r.check(
            "the four reads",
            false,
            "nothing to read: the target took no creation; give --ids customer,account,contract,subscription",
        );
        return r;
    };
    check_reads(&h, &mut r, [&customer, &account, &contract, &subscription]).await;
    check_feed(&h, &mut r).await;
    r
}

/// The four reads with the fields billd reads; the IBAN masked.
async fn check_reads(h: &Http, r: &mut Report, ids: [&String; 4]) {
    let [customer, account, contract, subscription] = ids;
    for (name, path, fields) in [
        (
            "GET /customers/{id}",
            format!("/customers/{customer}"),
            &[
                "name",
                "street",
                "postcode",
                "city",
                "country",
                "consumer",
                "salutation",
            ][..],
        ),
        (
            "GET /billing-accounts/{id}",
            format!("/billing-accounts/{account}"),
            &[
                "id",
                "number",
                "customer_id",
                "payment_terms_days",
                "payment_method",
            ][..],
        ),
        (
            "GET /contracts/{id}",
            format!("/contracts/{contract}"),
            &[
                "id",
                "billing_account_id",
                "consumer",
                "start_on",
                "initial_months",
                "notice_months",
                "renews",
                "state",
            ][..],
        ),
        (
            "GET /subscriptions/{id}",
            format!("/subscriptions/{subscription}"),
            &["id", "contract_id", "product", "state", "plans"][..],
        ),
    ] {
        let a = h.send("GET", &path, None, true).await;
        let m = missing(&a.body, fields);
        if r.check(
            name,
            a.status == 200 && m.is_empty(),
            format!("status {}, missing {m:?}", a.status),
        ) && name.starts_with("GET /billing-accounts")
        {
            let iban = a.body["iban"].as_str().unwrap_or("");
            r.check(
                "the billing account's IBAN is served masked",
                iban.is_empty() || telco_masked(iban),
                format!(
                    "`iban` must be null or masked like DE…3000, got {} characters",
                    iban.chars().count()
                ),
            );
        }
    }
}

/// The feed: envelopes, source, order, the creations, then the filter.
async fn check_feed(h: &Http, r: &mut Report) {
    let a = h.send("GET", "/events?limit=500", None, true).await;
    let events = a.body["events"].as_array().cloned().unwrap_or_default();
    let envelope_fields = [
        "specversion",
        "id",
        "source",
        "type",
        "time",
        "datacontenttype",
        "dataschema",
        "dataclassification",
        "businessdate",
        "data",
    ];
    // telco's own types always name their aggregate; a role contract (a shared
    // profile's URN in `dataschema`) sets subject and partitionkey as its profile says.
    let own = |e: &Value| {
        !e["dataschema"]
            .as_str()
            .is_some_and(|d| d.starts_with("urn:open-utility-stack:"))
    };
    let bad: Vec<String> = events
        .iter()
        .filter(|e| {
            !missing(e, &envelope_fields).is_empty()
                || (own(e) && !missing(e, &["subject", "partitionkey"]).is_empty())
                || e["specversion"] != "1.0"
        })
        .map(|e| e["type"].as_str().unwrap_or("?").to_owned())
        .collect();
    r.check(
        "GET /events: CloudEvents 1.0 envelopes",
        a.status == 200 && !events.is_empty() && bad.is_empty(),
        format!("status {}, not envelopes: {bad:?}", a.status),
    );
    let source =
        telco_service::source::of(h.target.source.as_deref(), telco_events::sources::CONTRACTD);
    let foreign: Vec<&str> = events
        .iter()
        .filter_map(|e| e["source"].as_str())
        .filter(|s| *s != source)
        .collect();
    r.check(
        "GET /events: every event's source is the deployment's",
        foreign.is_empty(),
        format!("expected {source}, found {foreign:?}"),
    );
    let times: Vec<&str> = events.iter().filter_map(|e| e["time"].as_str()).collect();
    r.check(
        "GET /events: in feed order",
        times.windows(2).all(|w| w[0] <= w[1]),
        format!("{times:?}"),
    );
    for t in [
        "de.telco.customer.created",
        "de.telco.billing-account.created",
        "de.telco.contract.created",
        "de.telco.subscription.created",
    ] {
        r.check(
            t,
            events.iter().any(|e| e["type"] == t),
            "not on the feed after the creation",
        );
    }
    check_feed_filter(h, r).await;
}

/// The feed's `filter`: a prefix on type, and a dialect it refuses.
async fn check_feed_filter(h: &Http, r: &mut Report) {
    let a = h
        .send(
            "GET",
            "/events?limit=500&filter=%5B%7B%22prefix%22%3A%7B%22type%22%3A%22de.telco.contract.%22%7D%7D%5D",
            None,
            true,
        )
        .await;
    let types: Vec<String> = a.body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|e| e["type"].as_str().unwrap_or("").to_owned())
        .collect();
    r.check(
        "GET /events with a prefix filter on type",
        a.status == 200
            && !types.is_empty()
            && types.iter().all(|t| t.starts_with("de.telco.contract.")),
        format!("{types:?}"),
    );
    let a = h
        .send(
            "GET",
            "/events?filter=%5B%7B%22regex%22%3A%7B%22type%22%3A%22.%22%7D%7D%5D",
            None,
            true,
        )
        .await;
    let ok = is_problem(&a, 422);
    r.check(
        "GET /events with an unsupported filter dialect",
        ok.is_ok(),
        ok.err().unwrap_or_default(),
    );
}

fn telco_masked(s: &str) -> bool {
    let mut parts = s.split('…');
    matches!((parts.next(), parts.next(), parts.next()), (Some(c), Some(t), None) if c.len() == 2 && t.len() == 4)
}

async fn create_chain(h: &Http, r: &mut Report) -> Option<[String; 4]> {
    let a = h.send("POST", "/customers", Some(&json!({ "name": "Konformität Test", "street": "Prüfweg 1", "postcode": "12345", "city": "Musterstadt", "consumer": true, "salutation": "sie" })), true).await;
    if a.status != 201 {
        return None;
    }
    let customer = a.body["id"].as_str()?.to_owned();
    let a = h
        .send(
            "POST",
            "/billing-accounts",
            Some(&json!({ "customer": customer })),
            true,
        )
        .await;
    let account = a.body["id"].as_str()?.to_owned();
    let a = h.send("POST", "/contracts", Some(&json!({ "customer": customer, "billing_account": account, "start": "2026-10-01", "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": true })), true).await;
    let contract = a.body["id"].as_str()?.to_owned();
    let a = h.send("POST", &format!("/contracts/{contract}/subscriptions"), Some(&json!({ "product": "Glasfaser", "plan": "glasfaser-1000", "book_version": "example-fibre@2026-11" })), true).await;
    let subscription = a.body["id"].as_str()?.to_owned();
    r.check("creating a customer chain", true, "");
    Some([customer, account, contract, subscription])
}

/// Checks billd, or a service standing where billd stands, signing deliveries with
/// `secret` (one of its accepted inbox secrets).
pub async fn billd(target: Target, secret: &str) -> Report {
    let h = Http {
        client: telco_service::delivery::client(),
        target,
    };
    let mut r = Report::default();
    common_checks(&mut r, &h, telco_events::sources::BILLD).await;
    let a = h.send("GET", "/event-types", None, false).await;
    let consumes: Vec<String> = a.body["consumes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t["type"].as_str().map(str::to_owned))
        .collect();
    r.check(
        "GET /event-types: consumes the contract facts",
        [
            "de.telco.contract.ended",
            "de.telco.subscription.activated",
            "de.telco.billing-account.created",
        ]
        .iter()
        .all(|t| consumes.iter().any(|c| c == t)),
        format!("{consumes:?}"),
    );
    let Ok(secret) = Secret::parse(secret) else {
        r.check(
            "the inbox secret",
            false,
            "the secret given is not a valid Standard Webhooks secret",
        );
        return r;
    };
    let Ok(forged) = Secret::parse("conformance-forged-secret-0123456789") else {
        unreachable!("a 35-byte secret is valid")
    };
    let event = inbound;
    let deliver = |e: &Value, s: &Secret| {
        let body = e.to_string();
        let id = e["id"].as_str().unwrap_or_default().to_owned();
        let ts = webhook::now_unix();
        h.client
            .post(h.target.url("/inbox"))
            .header("content-type", "application/cloudevents+json")
            .header(webhook::ID, &id)
            .header(webhook::TIMESTAMP, ts.to_string())
            .header(
                webhook::SIGNATURE,
                webhook::sign(s, &id, ts, body.as_bytes()),
            )
            .body(body)
            .send()
    };
    let e = event("de.telco.contract.created");
    let a = deliver(&e, &forged).await;
    let status = a.as_ref().map_or(0, |a| a.status().as_u16());
    r.check(
        "POST /inbox signed with another secret",
        status == 401,
        format!("expected 401, got {status}"),
    );
    let e = event("de.telco.conformance.probe");
    let first = deliver(&e, &secret).await;
    let (s1, b1) = match first {
        Ok(a) => (
            a.status().as_u16(),
            a.json::<Value>().await.unwrap_or(Value::Null),
        ),
        Err(_) => (0, Value::Null),
    };
    r.check(
        "POST /inbox with an unknown type",
        s1 == 200 && b1["outcome"] == "ignored",
        format!("expected 200 ignored, got {s1} {b1}"),
    );
    let again = deliver(&e, &secret).await;
    let (s2, b2) = match again {
        Ok(a) => (
            a.status().as_u16(),
            a.json::<Value>().await.unwrap_or(Value::Null),
        ),
        Err(_) => (0, Value::Null),
    };
    r.check(
        "POST /inbox redelivered",
        s2 == 200 && b2["outcome"] == "duplicate",
        format!("expected 200 duplicate, got {s2} {b2}"),
    );
    r
}

/// A minimal inbound event of `kind`, classified as telco's inbox requires.
fn inbound(kind: &str) -> Value {
    let subject = format!("contract/{}", uuid::Uuid::now_v7());
    json!({
        "specversion": "1.0", "id": uuid::Uuid::now_v7(), "source": "urn:telco:conformance",
        "type": kind, "subject": subject, "partitionkey": subject,
        "time": "2026-10-01T00:00:00Z", "datacontenttype": "application/json",
        "dataschema": format!("https://hupe1980.github.io/telco/schemas/events/v1/{kind}.json"),
        "dataclassification": "confidential", "dataregulation": "GDPR", "datacategory": "standard",
        "businessdate": "2026-10-01", "data": {}
    })
}

//! The account system telco hands its months to, as strict as the real one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::Query;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use billd::handoff::payments::OUTCOME;
use billd::handoff::{CHARGE, SECTION};
use serde_json::{Value, json};
use telco_service::webhook::{self, Secret};

use super::{HANDOFF_SECRET, HANDOFF_TOKEN};

/// How the invoicing system behaves.
#[derive(Clone, Copy, PartialEq)]
pub enum Mood {
    Accepts,
    Down,
    /// Takes the batch, then fails to say so.
    LosesTheAnswer,
    Refuses,
    /// Knows the id with other content.
    Conflicts,
    /// Is busy with the same delivery, and says so.
    IsBusy,
}

/// A receiver as the contract asks for: it checks the signature, takes a repeated event
/// once, wants to know whose account it is before the first line, and lets a correction
/// name only a line it has.
pub struct Accounts {
    mood: Mutex<Mood>,
    pub deliveries: Mutex<Vec<(String, Vec<Value>)>>,
    pub charges: Mutex<BTreeMap<String, Value>>,
    /// The statements about each account's recipient.
    pub holders: Mutex<BTreeMap<String, Vec<Value>>>,
    /// Which account and contract each payment reference belongs to.
    pub payment_references: Mutex<BTreeMap<String, Value>>,
    /// The payments booked under them, by id, as their `booked` outcome.
    payments: Mutex<BTreeMap<String, Value>>,
    /// The feed's events by position, and the oldest position still kept.
    feed: Mutex<(Vec<Value>, i64)>,
    pub schemas: Schemas,
}

impl Accounts {
    pub fn set(&self, mood: Mood) {
        *self.mood.lock().unwrap() = mood;
    }

    /// The lines of one account whose reference starts with `prefix`, by reference.
    pub fn lines(&self, account: &str, prefix: &str) -> Vec<Value> {
        let all = self.charges.lock().unwrap();
        all.iter()
            .filter(|(r, c)| r.starts_with(prefix) && c["account"] == account)
            .map(|(_, c)| c.clone())
            .collect()
    }

    /// A transfer under the reference `rf` arrives and is booked for its contract.
    pub fn transfer(&self, rf: &str, id: &str, amount: &str, date: &str) {
        let owner = self.payment_references.lock().unwrap()[rf].clone();
        let booked = json!({"profile": "payment-outcome@1", "client_reference": format!("{id}-booked"),
            "account": owner["account"], "payment": id, "state": "booked", "direction": "in",
            "on": date, "amount": {"currency": "EUR", "value": amount, "scale": 2},
            "contract": owner["contract"], "rf_reference": rf});
        self.payments
            .lock()
            .unwrap()
            .insert(id.to_owned(), booked.clone());
        self.outcome(&booked);
    }

    /// The feed states an outcome, which must be one the profile allows.
    pub fn outcome(&self, data: &Value) {
        let faults: Vec<String> = self
            .schemas
            .outcome
            .iter_errors(data)
            .map(|e| e.to_string())
            .collect();
        assert!(faults.is_empty(), "{faults:?}: {data}");
        self.state(data);
    }

    /// The feed carries `data` as an outcome, whatever it is.
    pub fn state(&self, data: &Value) {
        // Its type is the account system's own name; telco routes on the dataschema alone.
        let event = json!({"specversion": "1.0", "type": "example.payment.outcome",
            "dataschema": OUTCOME, "subject": data["payment"], "partitionkey": data["account"], "data": data.clone()});
        self.feed.lock().unwrap().0.push(event);
    }

    /// The account system takes a payment back, as the bank returned it for `reason`.
    pub fn take_back(&self, id: &str, reason: &str, on: &str) {
        let mut back = self.payments.lock().unwrap()[id].clone();
        back["client_reference"] = json!(format!("{id}-returned"));
        back["state"] = json!("returned");
        back["on"] = json!(on);
        back["reason"] = json!(reason);
        self.outcome(&back);
    }

    /// The feed forgets its first `n` events.
    pub fn forget(&self, n: i64) {
        self.feed.lock().unwrap().1 = n;
    }

    pub fn references(&self) -> Vec<String> {
        let all = self.deliveries.lock().unwrap();
        all.iter().map(|(id, _)| id.clone()).collect()
    }

    pub fn batch(&self, reference: &str) -> Vec<Value> {
        let all = self.deliveries.lock().unwrap();
        let found = all.iter().find(|(id, _)| id == reference);
        found
            .unwrap_or_else(|| panic!("{reference} never arrived"))
            .1
            .clone()
    }
}

async fn take(State(s): State<Arc<Accounts>>, headers: HeaderMap, body: Bytes) -> Response {
    let mood = *s.mood.lock().unwrap();
    if mood == Mood::Down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let id = webhook::verify(
        &[Secret::parse(HANDOFF_SECRET).unwrap()],
        |h| headers.get(h)?.to_str().ok().map(str::to_owned),
        &body,
        webhook::now_unix(),
    )
    .expect("a signed delivery");
    assert_eq!(
        headers["content-type"],
        "application/cloudevents-batch+json"
    );
    if mood == Mood::Refuses {
        let problem =
            json!({"title": "Unprocessable", "detail": "Das Konto hat keinen Empfänger."});
        return (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(problem)).into_response();
    }
    if mood == Mood::Conflicts {
        return StatusCode::CONFLICT.into_response();
    }
    if mood == Mood::IsBusy {
        return (StatusCode::CONFLICT, [("retry-after", "1")]).into_response();
    }
    let batch: Vec<Value> = serde_json::from_slice(&body).unwrap();
    for event in &batch {
        s.schemas.check(event);
        if event["dataschema"] != CHARGE.1 {
            continue;
        }
        let charge = &event["data"];
        let account = charge["account"].as_str().unwrap();
        assert!(
            s.holders.lock().unwrap().contains_key(account),
            "whose account is {account}?"
        );
        let stated = amount(charge);
        let decimal = stated["value"].as_str().unwrap();
        assert_eq!(decimal.split_once('.').unwrap().1.len(), 2, "{decimal}");
        assert_eq!(stated["scale"], 2);
        // A line with a quantity stands at one price: konto refuses a credit on a part of it.
        assert!(charge["quantity"].is_null() && charge["unit_price"].is_null());
        let period = &charge["service_period"];
        assert!(period["from"].as_str().unwrap() <= period["to"].as_str().unwrap());
        let reference = charge["client_reference"].as_str().unwrap().to_owned();
        let mut charges = s.charges.lock().unwrap();
        if let Some(corrects) = charge["corrects"].as_str() {
            assert!(charges.contains_key(corrects), "{corrects} is unknown");
            // Corrections never take a line past zero, and keep its VAT and kind of price.
            let original = &charges[corrects];
            assert_eq!(
                charge["gross_amount"].is_null(),
                original["gross_amount"].is_null()
            );
            let price = |c: &Value| cents(&amount(c)["value"]);
            let left: i64 = charges
                .iter()
                .filter(|(r, c)| **r != reference && (*r == corrects || c["corrects"] == corrects))
                .map(|(_, c)| price(c))
                .sum::<i64>()
                + price(charge);
            assert!(
                left == 0 || (left > 0) == (price(original) > 0),
                "{reference} takes {corrects} past zero"
            );
            assert_eq!(charge["tax_rate"], original["tax_rate"]);
        }
        if let Some(earlier) = charges.insert(reference.clone(), charge.clone()) {
            assert_eq!(&earlier, charge, "{reference} changed");
        }
    }
    s.deliveries.lock().unwrap().push((id, batch));
    if mood == Mood::LosesTheAnswer {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    StatusCode::ACCEPTED.into_response()
}

/// The routes that are no event: telco's token, and its reference as the key.
fn authorised(headers: &HeaderMap, reference: &str) {
    assert_eq!(headers["authorization"], format!("Bearer {HANDOFF_TOKEN}"));
    assert_eq!(headers["idempotency-key"], reference);
}

async fn state_holder(
    State(s): State<Arc<Accounts>>,
    Path(account): Path<String>,
    headers: HeaderMap,
    axum::Json(statement): axum::Json<Value>,
) -> Response {
    let mood = *s.mood.lock().unwrap();
    if mood == Mood::Down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if mood == Mood::Refuses {
        let problem =
            json!({"title": "Unzulässiger Text", "detail": statement["party"].to_string()});
        return (StatusCode::UNPROCESSABLE_ENTITY, axum::Json(problem)).into_response();
    }
    authorised(&headers, statement["client_reference"].as_str().unwrap());
    let errors: Vec<String> = s
        .schemas
        .holder
        .iter_errors(&statement)
        .map(|e| e.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}: {statement}");
    // As strict as konto 0.21: a person by one name form, a consent only to e-mail, and no
    // paper alone for a business in Germany.
    assert!(
        statement["party"]["kind"] != "individual"
            || statement["party"]["full_name"].is_null()
                != statement["party"]["family_name"].is_null(),
        "konto 0.21 refuses both name forms, or neither: {statement}"
    );
    assert!(
        statement["delivery"]["consented_on"].is_null()
            || statement["delivery"]["channel"] == "email",
        "konto 0.21 refuses consented_on outside email: {statement}"
    );
    assert!(
        statement["party"]["kind"] != "organization"
            || statement["postal_address"]["country"] != "DE"
            || statement["delivery"]["channel"] != "post"
            || statement["contact"]["email"].is_string(),
        "konto 0.21 refuses einvoice_route_missing: {statement}"
    );
    s.holders
        .lock()
        .unwrap()
        .entry(account)
        .or_default()
        .push(statement);
    axum::Json(json!({"use": "now"})).into_response()
}

async fn register(
    State(s): State<Arc<Accounts>>,
    Path(rf): Path<String>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let mood = *s.mood.lock().unwrap();
    if mood == Mood::Down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let account = body["account"].as_str().unwrap();
    authorised(&headers, &format!("aufladung/{account}"));
    assert!(rf.starts_with("RF"), "{rf}");
    if !s.holders.lock().unwrap().contains_key(account) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut known = s.payment_references.lock().unwrap();
    let kept = known.entry(rf).or_insert_with(|| body.clone());
    if *kept != body {
        return StatusCode::UNPROCESSABLE_ENTITY.into_response();
    }
    axum::Json(json!({"replayed": false})).into_response()
}

/// Whether a request carries telco's token; the feed is read with nothing else.
fn bearer(headers: &HeaderMap) {
    assert_eq!(headers["authorization"], format!("Bearer {HANDOFF_TOKEN}"));
}

async fn feed(
    State(s): State<Arc<Accounts>>,
    Query(q): Query<BTreeMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    bearer(&headers);
    if *s.mood.lock().unwrap() == Mood::Down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    assert_eq!(
        serde_json::from_str::<Value>(&q["filter"]).unwrap(),
        json!([{"exact": {"dataschema": OUTCOME}}]),
        "the shared profile, by its dataschema, and nothing else"
    );
    let after: i64 = q["after"].parse().unwrap();
    let (events, oldest) = &*s.feed.lock().unwrap();
    if after < *oldest {
        let problem = json!({"status": 410, "next": oldest,
            "detail": format!("Die Ereignisse nach {after} werden nicht mehr aufbewahrt; ab after={oldest} weiterlesen und den Rest über die API abgleichen.")});
        return (StatusCode::GONE, axum::Json(problem)).into_response();
    }
    // Two at a time, so that a reader has to come back.
    let page: Vec<&Value> = events
        .iter()
        .skip(usize::try_from(after).unwrap())
        .take(2)
        .collect();
    let next = after + i64::try_from(page.len()).unwrap();
    axum::Json(json!({"events": page, "next": next})).into_response()
}

pub async fn start() -> (Arc<Accounts>, String) {
    let state = Arc::new(Accounts {
        mood: Mutex::new(Mood::Accepts),
        deliveries: Mutex::default(),
        charges: Mutex::default(),
        holders: Mutex::default(),
        payment_references: Mutex::default(),
        payments: Mutex::default(),
        feed: Mutex::default(),
        schemas: Schemas::load(),
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new()
        .route("/events", post(take))
        .route("/accounts/{account}/holder", post(state_holder))
        .route("/payment-references/{rf}", put(register))
        .route("/feed", get(feed))
        .with_state(state.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    (state, url)
}

/// The vendored contracts.
pub struct Schemas {
    pub holder: jsonschema::Validator,
    pub charge: jsonschema::Validator,
    pub section: jsonschema::Validator,
    pub outcome: jsonschema::Validator,
}

pub fn profile(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/profiles")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

impl Schemas {
    pub fn load() -> Self {
        let mut registry = jsonschema::Registry::new();
        for common in ["money", "reference", "time"] {
            let schema = profile(&format!("common-{common}@1.schema.json"));
            let urn = schema["$id"].as_str().unwrap().to_owned();
            registry = registry.add(urn, schema).unwrap();
        }
        let registry = registry.prepare().unwrap();
        let build = |name: &str| {
            jsonschema::options()
                .with_registry(&registry)
                .should_validate_formats(true)
                .build(&profile(name))
                .unwrap()
        };
        Self {
            holder: build("account-holder@1.schema.json"),
            charge: build("rated-charge@1.schema.json"),
            section: build("bill-section@1.schema.json"),
            outcome: build("payment-outcome@1.schema.json"),
        }
    }

    fn check(&self, event: &Value) {
        let (validator, kind) = match event["dataschema"].as_str().unwrap() {
            s if s == CHARGE.1 => (&self.charge, CHARGE.0),
            s if s == SECTION.1 => (&self.section, SECTION.0),
            other => panic!("{other} is not agreed"),
        };
        assert_eq!(event["type"], kind);
        assert_eq!(event["source"], billd::api::SOURCE);
        assert_eq!(event["dataclassification"], "confidential");
        assert_eq!(event["dataregulation"], "GDPR");
        let faults: Vec<String> = validator
            .iter_errors(&event["data"])
            .map(|e| format!("{}: {e}", e.instance_path()))
            .collect();
        assert!(faults.is_empty(), "{faults:?} in {}", event["data"]);
    }
}

/// What a line states: its price with VAT or without.
pub fn amount(charge: &Value) -> &Value {
    match &charge["gross_amount"] {
        Value::Null => &charge["net_amount"],
        gross => gross,
    }
}

/// An amount of money in cents.
pub fn cents(v: &Value) -> i64 {
    v.as_str().unwrap().replace('.', "").parse().unwrap()
}

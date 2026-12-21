//! The estate: contractd, billd and chargingd on loopback ports over one fresh database,
//! each in its own schema as its own roles, and a stand-in for the account system. contractd delivers its events to billd's inbox, signed;
//! billd reads the resources back from contractd. A test calls one `Ctx` as it called the
//! single daemon: each path goes to the service that serves it, every write to contractd
//! is followed by a delivery drain, and setting the clock sets contractd's first.
#![allow(dead_code)]
pub mod accounts;
pub mod wallet;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::postgres::PgPool;
use telco_service::clock::{Clock, TestClock};
use telco_service::delivery::Subscriber;
use telco_service::testing::{TestDb, database};
use telco_service::webhook::Secret;
use time::Date;
use tower::ServiceExt;

pub const TOKEN: &str = "test-token-0123456789";
pub const SECRET: &str = "inbox-secret-of-the-estate-0123456789";
pub const HANDOFF_TOKEN: &str = "test-handoff-token";
pub const HANDOFF_SECRET: &str = "whsec_MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=";

pub struct Ctx {
    /// billd's router (as the single daemon's `app`).
    pub app: Router,
    /// contractd's router.
    pub contractd: Router,
    /// billd's runtime pool.
    pub pool: PgPool,
    /// billd's owner pool.
    pub owner: PgPool,
    /// contractd's runtime pool.
    pub contracts: PgPool,
    /// contractd's owner pool.
    pub contracts_owner: PgPool,
    /// billd's clock.
    pub clock: Arc<TestClock>,
    /// contractd's clock.
    pub contract_clock: Arc<TestClock>,
    /// The account system.
    pub accounts: Arc<accounts::Accounts>,
    /// chargingd, and where it listens.
    pub charging: chargingd::App,
    pub charging_url: String,
    pub contractd_state: contractd::AppState,
    pub billd_state: billd::AppState,
    /// `http://127.0.0.1:<port>` of each service.
    pub contractd_url: String,
    pub billd_url: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
    db: TestDb,
}

/// The example operator from `deploy/operator.example.toml`.
fn operator() -> telco_core::document::Operator {
    let operator: telco_core::document::Operator =
        toml::from_str(include_str!("../../../../deploy/operator.example.toml")).unwrap();
    operator.validate().unwrap();
    operator
}

/// chargingd on a free port.
async fn charging(
    db: &TestDb,
    clock: Arc<TestClock>,
    billd_url: &str,
) -> (chargingd::App, String, tokio::task::JoinHandle<()>) {
    let (_, pool) = db.service(&chargingd::SCHEMA).await;
    let books = chargingd::load_books(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks"),
    )
    .unwrap();
    let app = chargingd::App {
        pool,
        clock,
        books: Arc::new(books),
        client: reqwest::Client::new(),
        billd_url: billd_url.to_owned(),
        token: "test-charging-service-token".into(),
        instant: Arc::new(|| 12 * 3600),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = chargingd::router(app.clone(), telco_service::testing::keys(TOKEN));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (app, url, server)
}

/// A fresh estate, or `None` (and a message) when no test database is configured.
pub async fn ctx(today: Date) -> Option<Ctx> {
    ctx_at(today, None).await
}

/// [`ctx`] with both services under the tenant's `TELCO_SOURCE`.
#[allow(
    clippy::too_many_lines,
    reason = "one estate, wired from top to bottom"
)]
pub async fn ctx_at(today: Date, tenant: Option<&str>) -> Option<Ctx> {
    let db = database().await?;
    let (contracts_owner, contracts) = db.service(&contractd::SCHEMA).await;
    let (owner, pool) = db.service(&billd::SCHEMA).await;
    let clock = Arc::new(TestClock::new(today));
    let c_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let b_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let contractd_url = format!("http://{}", c_listener.local_addr().unwrap());
    let billd_url = format!("http://{}", b_listener.local_addr().unwrap());
    let (charging, charging_url, charging_server) = charging(&db, clock.clone(), &billd_url).await;
    let (accounts, accounts_url) = accounts::start().await;
    let tokens = || telco_service::testing::keys(TOKEN);

    let contract_clock = Arc::new(TestClock::new(today));
    let contractd_state = contractd::AppState {
        billing: Some(contractd::config::BillingPeer {
            url: billd_url.clone(),
            token: "test-outage-receipt-token".into(),
            client: telco_service::delivery::client(),
        }),
        inbox: Arc::new(Vec::new()),
        pool: contracts.clone(),
        clock: contract_clock.clone(),
        lead_days: 30,
        operator: Arc::new(operator()),
        hub: telco_service::testing::hub_at(
            contractd::api::SOURCE,
            vec![Subscriber::configured(
                "billd".into(),
                format!("{billd_url}/inbox"),
                Secret::parse(SECRET).unwrap(),
                telco_service::filter::Filters::default(),
            )],
            tenant,
        ),
    };
    let books = billd::books::Registry::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks"),
    )
    .expect("sample price books");
    let billd_state = billd::AppState {
        pool: pool.clone(),
        clock: clock.clone(),
        books: Arc::new(books),
        chargingd: Some(Arc::new(billd::chargingd::Handle::new(
            &charging_url,
            "test-booking-token".into(),
        ))),
        receiver: Some(Arc::new(billd::handoff::Receiver::new(
            &accounts_url,
            Secret::parse(HANDOFF_SECRET).unwrap(),
            HANDOFF_TOKEN.to_owned(),
        ))),
        source: Arc::new(billd::source::Source::new(
            &contractd_url,
            Some("test-billing-source-token".into()),
        )),
        inbox_secrets: Arc::new(vec![Secret::parse(SECRET).unwrap()]),
        hub: telco_service::testing::hub_at(billd::api::SOURCE, Vec::new(), tenant),
    };
    let s = billd_state.clone();
    let mcp = telco_service::mcp::router(
        move || billd::mcp::Handler::new(s.clone()),
        tokio_util::sync::CancellationToken::new(),
    );
    let app = billd::router(billd_state.clone(), tokens(), Some(mcp));
    let c_router = contractd::router(contractd_state.clone(), tokens(), None);
    let servers = vec![
        charging_server,
        tokio::spawn({
            let r = c_router.clone();
            async move {
                let _ = axum::serve(c_listener, r).await;
            }
        }),
        tokio::spawn({
            let r = app.clone();
            async move {
                let _ = axum::serve(b_listener, r).await;
            }
        }),
    ];
    Some(Ctx {
        app,
        contractd: c_router,
        pool,
        owner,
        contracts,
        contracts_owner,
        clock,
        contract_clock,
        accounts,
        charging,
        charging_url,
        contractd_state,
        billd_state,
        contractd_url,
        billd_url,
        servers,
        db,
    })
}

/// Whether `path` (without its query) is one of contractd's routes.
fn is_contractd(method: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    contractd::api::ROUTES.iter().any(|(m, pattern)| {
        *m == method
            && !matches!(
                *pattern,
                "/events" | "/clock" | "/status" | "/openapi.yaml" | "/event-types"
            )
            && matches(pattern, path)
    })
}

fn matches(pattern: &str, path: &str) -> bool {
    let a: Vec<&str> = pattern.split('/').collect();
    let b: Vec<&str> = path.split('/').collect();
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| *x == "{id}" || x == y)
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<String>,
    token: Option<&str>,
) -> (StatusCode, Vec<u8>, axum::http::HeaderMap) {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b)),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, bytes, headers)
}

impl Ctx {
    /// Restarts billd without an account system, as in development.
    pub fn disconnect(&mut self) {
        self.billd_state.receiver = None;
        self.app = billd::router(
            self.billd_state.clone(),
            telco_service::testing::keys(TOKEN),
            None,
        );
    }

    pub fn database(&self) -> &TestDb {
        &self.db
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.raw(method, path, body.map(|b| b.to_string()), Some(TOKEN))
            .await
    }

    /// The handovers of lines nobody accepted yet.
    pub async fn waiting(&self) -> Vec<Value> {
        let (status, page) = self.call("GET", "/handoffs", None).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let mut items = page["items"].as_array().unwrap().clone();
        items.retain(|h| h["kind"] != "holder");
        items
    }

    /// Delivers contractd's pending events to billd now.
    pub async fn drain(&self) -> telco_service::delivery::Drained {
        let s = &self.contractd_state;
        telco_service::delivery::drain(&s.pool, &s.hub, true)
            .await
            .expect("drain")
    }

    pub async fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<String>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
        if method == "GET" && path.split('?').next() == Some("/events") {
            // Both feeds, contractd's first: the tests look for types.
            let (s1, c, _) = send(&self.contractd, method, path, None, token).await;
            let (_, b, _) = send(&self.app, method, path, None, token).await;
            let c: Value = serde_json::from_slice(&c).unwrap_or(Value::Null);
            let b: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            let mut events = c["events"].as_array().cloned().unwrap_or_default();
            events.extend(b["events"].as_array().cloned().unwrap_or_default());
            return (s1, json!({ "events": events, "next": b["next"] }));
        }
        let to_contractd = is_contractd(method, path);
        let app = if to_contractd {
            &self.contractd
        } else {
            &self.app
        };
        let (status, bytes, _) = send(app, method, path, body, token).await;
        if to_contractd && method != "GET" {
            self.drain().await;
        }
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    /// A GET whose answer is not JSON: status, content type, `ETag` and bytes.
    pub async fn bytes(&self, path: &str) -> (StatusCode, String, Option<String>, Vec<u8>) {
        let app = if is_contractd("GET", path) {
            &self.contractd
        } else {
            &self.app
        };
        let (status, bytes, headers) = send(app, "GET", path, None, Some(TOKEN)).await;
        let header_of = |h: header::HeaderName| {
            headers
                .get(h)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let media = header_of(header::CONTENT_TYPE).unwrap_or_default();
        (status, media, header_of(header::ETAG), bytes)
    }

    /// Sets both clocks in dependency order: contractd (its passes, then delivery), then
    /// billd. Answers billd's answer with both services' pass counts in `passes`.
    pub async fn set_today(&self, d: Date) -> Value {
        let body = json!({ "today": telco_core::period::iso(d) }).to_string();
        let (s, c, _) = send(
            &self.contractd,
            "PUT",
            "/clock",
            Some(body.clone()),
            Some(TOKEN),
        )
        .await;
        let c: Value = serde_json::from_slice(&c).unwrap();
        assert_eq!(s, StatusCode::OK, "{c}");
        assert_eq!(c["behind"], json!([]), "contractd could not deliver: {c}");
        let (s, b, _) = send(&self.app, "PUT", "/clock", Some(body), Some(TOKEN)).await;
        let mut b: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(s, StatusCode::OK, "{b}");
        if let (Some(bp), Some(cp)) = (b["passes"].as_object_mut(), c["passes"].as_object()) {
            for (k, v) in cp {
                if k != "skipped" {
                    bp.insert(k.clone(), v.clone());
                }
            }
        }
        b["delivered"] = c["delivered"].clone();
        b
    }

    pub fn today(&self) -> Date {
        self.clock.today()
    }

    /// Customer, account and a 24-month consumer contract (summary after conclusion).
    pub async fn signup(&self) -> (String, String, String) {
        let (s, c) = self.call("POST", "/customers", Some(json!({
            "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345", "city": "Musterstadt",
            "consumer": true, "salutation": "sie"
        }))).await;
        assert_eq!(s, StatusCode::CREATED, "{c}");
        let customer = c["id"].as_str().unwrap().to_owned();
        let (s, a) = self
            .call(
                "POST",
                "/billing-accounts",
                Some(json!({ "customer": customer })),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{a}");
        let account = a["id"].as_str().unwrap().to_owned();
        let (s, k) = self.call("POST", "/contracts", Some(json!({
            "customer": customer, "billing_account": account, "start": "2026-10-01",
            "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": false
        }))).await;
        assert_eq!(s, StatusCode::CREATED, "{k}");
        (customer, account, k["id"].as_str().unwrap().to_owned())
    }

    /// An active Smart 25 subscription for a consumer.
    pub async fn mobile_subscription(&self) -> (String, String) {
        let (_, account, contract) = self.signup().await;
        let (s, v) = self
            .call(
                "POST",
                &format!("/contracts/{contract}/approval"),
                Some(json!({"approved_on":"2026-10-01"})),
            )
            .await;
        assert!(s.is_success(), "{v}");
        let (s,v) = self.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({"product":"Mobilfunk","plan":"smart-25","book_version":"example-mobile@2026-11"}))).await;
        assert!(s.is_success(), "{v}");
        let sub = v["id"].as_str().unwrap().to_owned();
        let (s, v) = self
            .call(
                "POST",
                &format!("/subscriptions/{sub}/activation"),
                Some(json!({"on":"2026-11-01"})),
            )
            .await;
        assert!(s.is_success(), "{v}");
        (account, sub)
    }

    pub async fn finish(self) {
        for s in &self.servers {
            s.abort();
        }
        telco_service::testing::assert_events_are_typed(&self.pool).await;
        telco_service::testing::assert_events_are_typed(&self.contracts).await;
        self.pool.close().await;
        self.owner.close().await;
        self.contracts.close().await;
        self.contracts_owner.close().await;
        self.db.drop().await;
    }
}

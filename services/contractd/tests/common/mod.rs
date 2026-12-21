//! Test harness: one fresh database per test, contractd's schema applied by its owner,
//! the app connected as the DML-only runtime role — exactly as in production.
#![allow(dead_code)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use contractd::{AppState, SCHEMA, router};
use http_body_util::BodyExt;
use serde_json::Value;
use sqlx::postgres::PgPool;
use telco_service::clock::{Clock, TestClock};
use telco_service::delivery::Subscriber;
use telco_service::testing::{TestDb, database};
use time::Date;
use tower::ServiceExt;

pub const TOKEN: &str = "test-token-0123456789";

/// The inbox's senders: `crm` (the integration key that hands signups over) and
/// `fieldlink`, each with its own secret.
pub const CRM_INBOX_SECRET: &str = "whsec_Y3JtLWluYm94LXNlY3JldC0wMTIzNDU2Nzg5";
pub const FIELDLINK_INBOX_SECRET: &str = "whsec_ZmllbGRsaW5rLWluYm94LXNlY3JldC0wMTIzNDU=";

pub struct Ctx {
    pub app: Router,
    pub state: AppState,
    pub pool: PgPool,
    pub owner: PgPool,
    pub clock: Arc<TestClock>,
    db: TestDb,
}

/// A fresh database, or `None` (and a message) when no test database is configured.
pub async fn ctx(today: Date) -> Option<Ctx> {
    with_subscribers(today, Vec::new()).await
}

/// As [`ctx`], delivering to `subscribers`; MCP mounted.
pub async fn with_subscribers(today: Date, subscribers: Vec<Subscriber>) -> Option<Ctx> {
    let db = database().await?;
    let (owner, pool) = db.service(&SCHEMA).await;
    let clock = Arc::new(TestClock::new(today));
    let state = AppState {
        billing: None,
        inbox: Arc::new(
            [
                ("crm", CRM_INBOX_SECRET),
                ("fieldlink", FIELDLINK_INBOX_SECRET),
            ]
            .into_iter()
            .map(|(name, secret)| contractd::config::InboxSender {
                name: name.into(),
                secrets: vec![telco_service::webhook::Secret::parse(secret).unwrap()],
            })
            .collect(),
        ),
        pool: pool.clone(),
        clock: clock.clone(),
        lead_days: 30,
        operator: Arc::new(operator()),
        hub: telco_service::testing::hub(contractd::api::SOURCE, subscribers),
    };
    let s = state.clone();
    let mcp = telco_service::mcp::router(
        move || contractd::mcp::Handler::new(s.clone()),
        tokio_util::sync::CancellationToken::new(),
    );
    let app = router(
        state.clone(),
        telco_service::testing::keys(TOKEN),
        Some(mcp),
    );
    Some(Ctx {
        app,
        state,
        pool,
        owner,
        clock,
        db,
    })
}

impl Ctx {
    pub fn database(&self) -> &TestDb {
        &self.db
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.raw(method, path, body.map(|b| b.to_string()), Some(TOKEN))
            .await
    }

    pub async fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<String>,
        token: Option<&str>,
    ) -> (StatusCode, Value) {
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
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    pub async fn set_today(&self, d: Date) -> Value {
        let (s, v) = self
            .call(
                "PUT",
                "/clock",
                Some(serde_json::json!({ "today": telco_core::period::iso(d) })),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }

    pub fn today(&self) -> Date {
        self.clock.today()
    }

    /// Customer, account and a 24-month consumer contract (summary after conclusion).
    pub async fn signup(&self) -> (String, String, String) {
        let (s, c) = self.call("POST", "/customers", Some(serde_json::json!({
            "name": "Erika Mustermann", "street": "Hauptstr. 1", "postcode": "12345", "city": "Musterstadt",
            "consumer": true, "salutation": "sie"
        }))).await;
        assert_eq!(s, StatusCode::CREATED, "{c}");
        let customer = c["id"].as_str().unwrap().to_owned();
        let (s, a) = self
            .call(
                "POST",
                "/billing-accounts",
                Some(serde_json::json!({ "customer": customer })),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{a}");
        let account = a["id"].as_str().unwrap().to_owned();
        let (s, k) = self.call("POST", "/contracts", Some(serde_json::json!({
            "customer": customer, "billing_account": account, "start": "2026-10-01",
            "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": false
        }))).await;
        assert_eq!(s, StatusCode::CREATED, "{k}");
        (customer, account, k["id"].as_str().unwrap().to_owned())
    }

    pub async fn finish(self) {
        telco_service::testing::assert_events_are_typed(&self.pool).await;
        self.pool.close().await;
        self.owner.close().await;
        self.db.drop().await;
    }
}

/// The example operator from `deploy/operator.example.toml`.
pub fn operator() -> telco_core::document::Operator {
    let operator: telco_core::document::Operator =
        toml::from_str(include_str!("../../../../deploy/operator.example.toml")).unwrap();
    operator.validate().unwrap();
    operator
}

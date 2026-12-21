//! The API description, the route table and the router agree — no database needed.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use billd::api::{OPENAPI, ROUTES};
use billd::{AppState, router};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use telco_service::auth::Keys;
use telco_service::clock::TestClock;
use time::macros::date;
use tower::ServiceExt;

/// `(METHOD, /path)` pairs under `paths:` in the `OpenAPI` document.
fn openapi_routes() -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    let mut in_paths = false;
    let mut path = String::new();
    for line in OPENAPI.lines() {
        if line.starts_with("paths:") {
            in_paths = true;
            continue;
        }
        if !in_paths {
            continue;
        }
        if let Some(p) = line.strip_prefix("  /") {
            path = format!("/{}", p.trim_end_matches(':'));
        } else if let Some(m) = line.strip_prefix("    ").and_then(|l| l.strip_suffix(':'))
            && ["get", "post", "put", "patch", "delete"].contains(&m)
        {
            out.insert((m.to_uppercase(), path.clone()));
        }
    }
    out
}

#[test]
fn the_openapi_paths_are_exactly_the_route_table() {
    let table: BTreeSet<(String, String)> = ROUTES
        .iter()
        .map(|(m, p)| ((*m).to_owned(), (*p).to_owned()))
        .collect();
    assert_eq!(openapi_routes(), table);
}

#[test]
fn every_problem_code_is_described() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut text = String::new();
    for f in [
        "billing.rs",
        "chargingd.rs",
        "handoff.rs",
        "handoff/alone.rs",
        "handoff/holder.rs",
        "api/handoffs.rs",
        "prepaid.rs",
        "api/mod.rs",
        "api/inbox.rs",
        "api/billing.rs",
        "selfcare/mod.rs",
        "selfcare/objections.rs",
        "selfcare/proof.rs",
        "selfcare/preview.rs",
        "api/product_usage.rs",
        "api/mobile.rs",
        "api/meter.rs",
        "mobile_policy/spending.rs",
        "mobile_policy/assessment.rs",
        "api/voice.rs",
        "api/voice_facts.rs",
        "prepaid.rs",
        "passes.rs",
        "mcp.rs",
        "public_mcp.rs",
    ] {
        text.push_str(&std::fs::read_to_string(src.join(f)).unwrap());
    }
    text.push_str(include_str!("../../../crates/telco-service/src/problem.rs"));
    text.push_str(include_str!("../../../crates/telco-service/src/auth.rs"));
    text.push_str(include_str!(
        "../../../crates/telco-service/src/webhooks.rs"
    ));
    text.push_str(include_str!(
        "../../../crates/telco-service/src/idempotency.rs"
    ));
    text.push_str(include_str!("../../../crates/telco-service/src/inbox.rs"));
    text.push_str(include_str!("../../../crates/telco-service/src/slots.rs"));
    let prefixes = [
        "quote.",
        "selfcare.",
        "auth.",
        "webhook.",
        "idempotency.",
        "prepaid.",
        "request.",
        "usage.",
        "voice.",
        "mobile.",
        "bill.",
        "handoff.",
        "prepaid.",
        "inbox.",
    ];
    let mut codes: BTreeSet<String> = BTreeSet::new();
    for piece in text.split('"').skip(1).step_by(2) {
        if prefixes.iter().any(|p| piece.starts_with(p))
            && piece
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '.' || c == '-')
        {
            codes.insert(piece.to_owned());
        }
    }
    for c in telco_core::refusal::codes::ALL {
        if c.starts_with("bill.") {
            codes.insert((*c).to_owned());
        }
    }
    // chargingd's, which billd reads to know a held amount frees up later.
    codes.remove("prepaid.online-budget");
    for c in &codes {
        assert!(
            OPENAPI.contains(&format!("- {c}\n")),
            "{c} is not in the OpenAPI problem codes"
        );
    }
    // Each problem's `type` is docs/services/#<code>: the anchor must exist.
    let page = include_str!("../../../site/content/docs/services.md");
    for c in &codes {
        assert!(
            page.contains(&format!("<a id=\"{c}\"></a>")),
            "site/content/docs/services.md has no anchor for {c}"
        );
    }
}

#[tokio::test]
async fn every_route_in_the_table_is_routed() {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy_with(PgConnectOptions::new().host("127.0.0.1").port(1));
    let state = AppState {
        pool,
        clock: Arc::new(TestClock::new(date!(2026 - 10 - 01))),
        books: Arc::new(
            billd::books::Registry::default()
                .selfcare_origin(Some("https://kunden.example"))
                .unwrap(),
        ),
        chargingd: None,
        receiver: None,
        source: Arc::new(billd::source::Source::new("http://127.0.0.1:1", None)),
        inbox_secrets: Arc::new(Vec::new()),
        hub: telco_service::testing::hub(billd::api::SOURCE, Vec::new()),
    };
    let app = router(state, Keys::operator("route-check-token-0123"), None);
    for (m, p) in ROUTES {
        let path = p
            .replace("{token}", "0123456789abcdef0123456789abcdef")
            .replace("{id}", "00000000-0000-0000-0000-000000000000");
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(*m)
                    .uri(&path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(res.status(), StatusCode::NOT_FOUND, "{m} {p} is not routed");
        assert_ne!(
            res.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{m} {p} is not routed for {m}"
        );
    }
}

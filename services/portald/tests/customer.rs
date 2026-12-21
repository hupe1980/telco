//! Exercise customer-only forwarding, partial service availability and stable mailbox links over real HTTP.
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use portald::{App, OPENAPI, PREFIX, ROUTES, router};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};
use telco_service::config::Environment;
use tower::ServiceExt;

const ACCOUNT: &str = "a0000000-0000-4000-a000-000000000001";
const BILL: &str = "a0000000-0000-4000-a000-000000000002";
const CASE: &str = "a0000000-0000-4000-a000-000000000003";
const DOC: &str = "a0000000-0000-4000-a000-000000000004";

#[derive(Clone)]
struct Peer {
    response: Arc<Mutex<(StatusCode, Value)>>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}
impl Peer {
    async fn start(value: Value) -> (Self, String) {
        let peer = Self {
            response: Arc::new(Mutex::new((StatusCode::OK, value))),
            calls: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(handle).with_state(peer.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (peer, origin)
    }
    fn respond(&self, status: StatusCode, body: Value) {
        *self.response.lock().unwrap() = (status, body);
    }
}
async fn handle(State(peer): State<Peer>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let path = parts.uri.to_string();
    let body = to_bytes(body, 65536).await.unwrap();
    let detail = json!({"method":parts.method.as_str(),"body":String::from_utf8_lossy(&body),"authorization":parts.headers.get("authorization").unwrap().to_str().unwrap(),
        "cookie":parts.headers.contains_key("cookie"),"forwarded":parts.headers.contains_key("x-telco-customer-authorization"),
        "idempotency":parts.headers.get("idempotency-key").and_then(|v|v.to_str().ok())});
    peer.calls.lock().unwrap().push((path, detail));
    if parts.headers["authorization"] != "Bearer customer" {
        return StatusCode::FORBIDDEN.into_response();
    }
    if parts.uri.path().starts_with("/evn/") {
        return (
            [
                (header::CONTENT_TYPE, "application/pdf"),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=calls.pdf",
                ),
                (header::ETAG, "\"proof\""),
                (header::SET_COOKIE, "private-peer=secret"),
            ],
            vec![0, 255, 37],
        )
            .into_response();
    }
    if parts.method != Method::GET && !parts.uri.path().contains("/outages/") {
        return StatusCode::NO_CONTENT.into_response();
    }
    let (status, body) = peer.response.lock().unwrap().clone();
    if status.is_redirection() {
        return (status, [(header::LOCATION, "/another-origin")]).into_response();
    }
    (status, Json(body)).into_response()
}
struct Estate {
    app: Router,
    billing: Peer,
    service: Peer,
    usage: Peer,
}
impl Estate {
    async fn new() -> Self {
        let (billing,b)=Peer::start(json!({"account":ACCOUNT,"bills":[{"id":BILL,"number":"UE-17","kind":"invoice","period":"2026-10-01","sealed_on":"2026-11-01"}],"objections":[{"id":CASE,"line":1,"answered_on":"2026-11-10","status":"answered"}]})).await;
        let (service,s)=Peer::start(json!({"account":ACCOUNT,"receipts":[{"id":DOC,"date":"2026-11-02","type":"notice","sender":"Anbieter"}]})).await;
        let (usage, u) = Peer::start(json!({})).await;
        Self {
            usage,
            app: router(App::new(&b, &s, &u, Environment::Test).unwrap()),
            billing,
            service,
        }
    }
    async fn call(&self, method: &str, path: &str, key: Option<&str>, body: &str) -> Response {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("{PREFIX}{path}"))
            .header(header::COOKIE, "session=hidden")
            .header("X-Telco-Customer-Authorization", "Bearer forged")
            .header("Idempotency-Key", "retry-17");
        if let Some(key) = key {
            req = req.header(header::AUTHORIZATION, format!("Bearer {key}"));
        }
        if !body.is_empty() {
            req = req.header(header::CONTENT_TYPE, "application/json");
        }
        self.app
            .clone()
            .oneshot(req.body(Body::from(body.to_owned())).unwrap())
            .await
            .unwrap()
    }
    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let r = self.call("GET", path, Some("customer"), "").await;
        assert_eq!(r.headers()[header::CACHE_CONTROL], "private, no-store");
        (
            r.status(),
            serde_json::from_slice(&to_bytes(r.into_body(), 100_000).await.unwrap()).unwrap(),
        )
    }
}

#[tokio::test]
async fn two_owners_compose_one_account_and_each_document_marks_its_own_version() {
    let e = Estate::new().await;
    let (status, v) = e.get("/overview?lang=en").await;
    assert_eq!(status, 200);
    assert_eq!(v["billing"]["account"], v["service"]["account"]);
    assert_eq!(v["unavailable"], json!([]));
    assert_eq!(
        e.billing.calls.lock().unwrap()[0].0,
        "/selfcare/billing?lang=en"
    );
    assert_eq!(e.service.calls.lock().unwrap()[0].0, "/selfcare/service");
    let (status, m) = e.get("/mailbox").await;
    assert_eq!(status, 200);
    let docs = m["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 3);
    assert_eq!(docs[0]["ref"], format!("objection:{CASE}"));
    assert_eq!(docs[1]["sender"], "Anbieter");
    assert_eq!(docs[2]["title"], "Abrechnung Oktober 2026");
    for doc in docs {
        let action = doc["read_path"]
            .as_str()
            .unwrap()
            .strip_prefix(PREFIX)
            .unwrap();
        assert_eq!(
            e.call("PUT", action, Some("customer"), "").await.status(),
            204
        );
    }
    assert_eq!(
        e.billing.calls.lock().unwrap()[2].0,
        format!("/selfcare/mailbox/{CASE}/read?version=answered")
    );
    assert_eq!(
        e.service.calls.lock().unwrap()[2].0,
        format!("/selfcare/mailbox/{DOC}/read?kind=notice")
    );
    assert_eq!(
        e.billing.calls.lock().unwrap()[3].0,
        format!("/selfcare/mailbox/{BILL}/read?version=issued")
    );
}
#[tokio::test]
async fn a_network_confirmation_has_its_own_read_action() {
    let e = Estate::new().await;
    for version in ["requested", "confirmed"] {
        e.service.respond(StatusCode::OK,json!({"account":ACCOUNT,"receipts":[{"id":DOC,"date":"2026-11-02","type":"block","status":version}]}));
        let (_, mail) = e.get("/mailbox").await;
        let doc = mail["documents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["kind"] == "block")
            .unwrap();
        let path = format!("/mailbox/block:{DOC}/read?version={version}");
        assert_eq!(doc["read_path"], format!("{PREFIX}{path}"));
        assert_eq!(
            e.call("PUT", &path, Some("customer"), "").await.status(),
            204
        );
        assert_eq!(
            e.service.calls.lock().unwrap().last().unwrap().0,
            format!("/selfcare/mailbox/{DOC}/read?version={version}&kind=block")
        );
    }
}
#[tokio::test]
async fn a_missing_section_is_distinct_from_empty_and_identity_failures_close_the_whole_view() {
    let e = Estate::new().await;
    e.service.respond(
        StatusCode::OK,
        json!({"account":ACCOUNT,"receipts":[{"type":"unsupported"}]}),
    );
    let (status, items) = e.get("/mailbox").await;
    assert_eq!(status, 200);
    assert_eq!(items["unavailable"], json!(["service"]));
    assert_eq!(items["documents"].as_array().unwrap().len(), 2);
    e.service
        .respond(StatusCode::SERVICE_UNAVAILABLE, Value::Null);
    let (status, v) = e.get("/overview").await;
    assert_eq!(status, 200);
    assert_eq!(v["unavailable"], json!(["service"]));
    assert!(v["service"].is_null());
    assert!(v["billing"].is_object());
    let (status, m) = e.get("/mailbox").await;
    assert_eq!(status, 200);
    assert_eq!(m["documents"].as_array().unwrap().len(), 2);
    e.billing.respond(StatusCode::BAD_GATEWAY, Value::Null);
    assert_eq!(e.get("/overview").await.0, 503);
    e.billing.respond(StatusCode::UNAUTHORIZED, Value::Null);
    assert_eq!(e.get("/overview").await.0, 401);
    e.service
        .respond(StatusCode::OK, json!({"account":ACCOUNT,"receipts":[]}));
    e.billing.respond(StatusCode::FORBIDDEN, Value::Null);
    let (status, v) = e.get("/mailbox").await;
    assert_eq!(status, 403);
    assert!(v.get("documents").is_none());
    e.billing.respond(
        StatusCode::OK,
        json!({"account":BILL,"bills":[],"objections":[]}),
    );
    assert_eq!(
        e.get("/overview").await.1["code"],
        "portal.account-mismatch"
    );
}
#[tokio::test]
async fn relay_preserves_artifacts_and_commands_and_limits_the_private_surface() {
    let e = Estate::new().await;
    assert_eq!(e.call("GET", "/billing", None, "").await.status(), 401);
    for path in [
        "/overview?account=another",
        "/overview?lang=en&lang=de",
        "/bills/malformed",
        "/bills/%2Fadmin",
        "/subscriptions/abc/facts/other",
    ] {
        assert!(
            e.call("GET", path, Some("customer"), "")
                .await
                .status()
                .is_client_error()
        );
    }
    assert!(e.billing.calls.lock().unwrap().is_empty());
    assert!(e.service.calls.lock().unwrap().is_empty());
    assert_eq!(
        e.call("GET", "/billing", Some("operator"), "")
            .await
            .status(),
        403
    );
    let file = e
        .call(
            "GET",
            &format!("/bills/{BILL}/itemisation?format=pdf"),
            Some("customer"),
            "",
        )
        .await;
    assert_eq!(file.status(), 200);
    assert_eq!(file.headers()[header::CONTENT_TYPE], "application/pdf");
    assert_eq!(file.headers()[header::ETAG], "\"proof\"");
    assert_eq!(
        file.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=calls.pdf"
    );
    assert!(!file.headers().contains_key(header::SET_COOKIE));
    assert_eq!(
        to_bytes(file.into_body(), 100).await.unwrap().as_ref(),
        [0, 255, 37]
    );
    let objection = format!("/bills/{BILL}/objections/{CASE}");
    let request = r#"{"line":0,"reason":"Zeitraum prüfen"}"#;
    for _ in 0..2 {
        assert_eq!(
            e.call("PUT", &objection, Some("customer"), request)
                .await
                .status(),
            204
        );
    }
    assert_eq!(
        e.call(
            "POST",
            &format!("/bills/{BILL}/verification"),
            Some("customer"),
            ""
        )
        .await
        .status(),
        204
    );
    let calls = e.billing.calls.lock().unwrap();
    assert_eq!(calls[1], calls[2]);
    assert_eq!(calls[1].0, format!("/selfcare{objection}"));
    assert_eq!(
        calls[1].1,
        json!({"method":"PUT","body":request,"authorization":"Bearer customer","cookie":false,"forwarded":false,"idempotency":"retry-17"})
    );
    assert_eq!(calls[3].1["idempotency"], "retry-17");
}
#[tokio::test]
async fn outage_claim_and_recovery_forward_only_the_customer_identity() {
    let e = Estate::new().await;
    let receipt = json!({"id":CASE,"claim":{"id":DOC,"received_on":"2026-11-10"}});
    e.service.respond(StatusCode::OK, receipt.clone());
    let path = format!("/subscriptions/{BILL}/outages/{CASE}");
    let command = format!("{path}/claims/{DOC}");
    assert_eq!(e.call("GET", &path, None, "").await.status(), 401);
    assert_eq!(e.get(&format!("{path}?account={ACCOUNT}")).await.0, 422);
    for _ in 0..2 {
        let r = e.call("PUT", &command, Some("customer"), "{}").await;
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[header::CACHE_CONTROL], "private, no-store");
    }
    assert_eq!(e.get(&path).await.1, receipt);
    let original = json!({"id":DOC,"channel":"phone","received_at":"2026-11-10T12:00:00Z","received_on":"2026-11-10"});
    e.service.respond(StatusCode::OK, original.clone());
    assert_eq!(e.call("GET", &command, None, "").await.status(), 401);
    assert_eq!(
        e.call("GET", &command, Some("customer"), "{}")
            .await
            .status(),
        422
    );
    assert_eq!(e.get(&format!("{command}?account={ACCOUNT}")).await.0, 422);
    assert_eq!(e.get(&command).await, (StatusCode::OK, original));
    let calls = e.service.calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[3].0, format!("/selfcare{command}"));
    assert_eq!(calls[3].1["method"], "GET");
    assert_eq!(calls[3].1["authorization"], "Bearer customer");
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0].0, format!("/selfcare{command}"));
    assert_eq!(calls[0].1["authorization"], "Bearer customer");
    assert_eq!(calls[0].1["cookie"], false);
    assert_eq!(calls[0].1["forwarded"], false);
    assert_eq!(calls[2].0, format!("/selfcare{path}"));
    assert!(e.billing.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn redirects_and_oversize_commands_do_not_reach_another_owner_path() {
    let e = Estate::new().await;
    let too_large = "x".repeat(telco_service::extract::BODY_LIMIT + 1);
    let url = format!("/bills/{BILL}/objections/{CASE}");
    assert_eq!(
        e.call("PUT", &url, Some("customer"), &too_large)
            .await
            .status(),
        413
    );
    assert!(e.billing.calls.lock().unwrap().is_empty());
    e.billing
        .respond(StatusCode::TEMPORARY_REDIRECT, Value::Null);
    assert_eq!(e.get("/billing").await.0, 503);
    assert_eq!(e.billing.calls.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn itemisation_is_fetched_only_from_the_usage_owner() {
    let e = Estate::new().await;
    let path = format!("/bills/{BILL}/itemisation?format=pdf");
    assert_eq!(e.call("GET", &path, None, "").await.status(), 401);
    assert_eq!(
        e.call("GET", &path, Some("customer"), "").await.status(),
        200
    );
    let calls = e.usage.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, format!("/evn/bills/{BILL}?format=pdf"));
    assert!(e.billing.calls.lock().unwrap().is_empty());
}

#[test]
fn routes_match_the_published_contract() {
    let mut entries = BTreeSet::new();
    let mut path = "";
    for line in OPENAPI
        .split_once("\npaths:\n")
        .unwrap()
        .1
        .split("\ncomponents:")
        .next()
        .unwrap()
        .lines()
    {
        if let Some(p) = line.strip_prefix("  /") {
            path = p.trim_end_matches(':');
        }
        if let Some(m) = line.strip_prefix("    ").and_then(|s| s.strip_suffix(':'))
            && matches!(m, "get" | "post" | "put" | "delete")
        {
            entries.insert((m.to_uppercase(), format!("/{path}")));
        }
    }
    let table = ROUTES
        .iter()
        .map(|(m, p)| (m.to_string(), p.to_string()))
        .collect();
    assert_eq!(entries, table);
}
#[test]
fn production_credentials_go_only_to_configured_tls_or_loopback_origins() {
    for invalid in [
        "http://example.test",
        "http://127.0.0.1@other.example",
        "https://test.invalid/path",
        "https://test.invalid/?secret=x",
        "file:///etc",
    ] {
        assert!(
            App::new(
                invalid,
                "https://service.test",
                "https://usage.test",
                Environment::Production
            )
            .is_err()
        );
    }
    assert!(
        App::new(
            "https://billing.test",
            "http://127.0.0.1",
            "https://usage.test",
            Environment::Production
        )
        .is_ok()
    );
}

#[test]
fn each_private_operation_targets_customer_only_routes_in_the_authoritative_role_table() {
    use telco_service::auth::{Role, forbidden};
    let account = uuid::Uuid::nil();
    let roles = [
        Role::Operator,
        Role::Read,
        Role::Integration,
        Role::Charging,
        Role::ChargingClient,
        Role::Mediation,
        Role::Reviewer,
        Role::Proposer(account),
        Role::ReplyDelivery,
        Role::PrepaidOss,
        Role::Booking,
        Role::Switch,
        Role::Field,
        Role::Carrier,
        Role::UsageReader(account),
    ];
    for &(method, path) in ROUTES {
        let Some(resource) = path.strip_prefix(PREFIX) else {
            continue;
        };
        if resource == "/openapi.yaml" {
            continue;
        }
        let method = Method::from_bytes(method.as_bytes()).unwrap();
        let owners = match resource {
            "/overview" | "/mailbox" => {
                vec!["/selfcare/billing".into(), "/selfcare/service".into()]
            }
            "/bills/{id}/itemisation" => vec!["/evn/bills/{id}".into()],
            "/mailbox/{ref}/read" => vec!["/selfcare/mailbox/{id}/read".into()],
            _ => vec![format!("/selfcare{resource}")],
        };
        for owner in owners {
            assert!(
                !forbidden(Role::Customer(account), &method, &owner),
                "{method} {owner}"
            );
            for role in roles {
                assert!(
                    forbidden(role, &method, &owner),
                    "{role:?} {method} {owner}"
                );
            }
        }
    }
}

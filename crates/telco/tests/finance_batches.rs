//! Exercise the preparer command over HTTP, including a traversal that fails after page one.

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Uri},
    response::{IntoResponse, Redirect, Response},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    path::Path,
    process::{Command, Output},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const KEY: &str = "personal-finance-test-key";
const JOURNAL: &str = "test/books&close";

struct Peer {
    origin: String,
    calls: Arc<Mutex<Vec<(Uri, HeaderMap)>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn peer(replies: Vec<Response>) -> Peer {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
    let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
        let replies = replies.clone();
        let recorded = recorded.clone();
        async move {
            recorded.lock().unwrap().push((uri, headers));
            replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| "unexpected request".into_response())
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Peer {
        origin,
        calls,
        server,
    }
}

fn issue(id: u128) -> Value {
    json!({"id":Uuid::from_u128(id),"issued_on":"2026-11-12","profile_revision":"test-1",
        "entries":3,"rows":5,"parts":1})
}

fn page(items: &[Value], next: Option<&str>) -> Value {
    json!({"month":"2026-11","journal":JOURNAL,"adviser":"12345","client":"1234","items":items,"next":next})
}

fn request(origin: &str, token_file: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_telco"))
        .args([
            "finance",
            "batches",
            "2026-11",
            "--journal",
            JOURNAL,
            "--adviser",
            "12345",
            "--client",
            "1234",
        ])
        .env("TELCO_ACCOUNTING_URL", origin)
        .env("TELCO_FINANCE_TOKEN_FILE", token_file)
        .env("TELCO_TOKEN", "unrelated-operator-key")
        .env("TELCO_EDGE", "http://127.0.0.1:1")
        .output()
        .unwrap()
}

fn run(origin: &str) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("private-finance-key");
    fs::write(&file, format!("{KEY}\r\n")).unwrap();
    request(origin, &file)
}

fn result(output: &Output, status: i32) -> Value {
    assert_eq!(output.status.code(), Some(status));
    assert!(output.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&output.stdout).contains(KEY));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refuses(output: &Output, code: &str) {
    let message = result(output, 2);
    assert_eq!(message["code"], code);
    assert!(message.get("batches").is_none());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PRIVATE-SENTINEL"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_every_page_origin_first_and_repeats_exact_selectors() {
    let server = peer(vec![
        axum::Json(page(&[issue(4), issue(1)], Some("opaque/part&2"))).into_response(),
        axum::Json(page(&[issue(3)], None)).into_response(),
    ])
    .await;
    let output = result(&run(&server.origin), 0);
    assert_eq!(
        output,
        json!({"format":"telco.datev-batches.v1","month":"2026-11","journal":JOURNAL,"adviser":"12345","client":"1234","batches":[issue(3),issue(1),issue(4)]})
    );
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    for (i, (uri, headers)) in calls.iter().enumerate() {
        let url = reqwest::Url::parse(&format!("{}{uri}", server.origin)).unwrap();
        assert_eq!(url.path(), "/finance/exports");
        let query: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["month"], "2026-11");
        assert_eq!(query["journal"], JOURNAL);
        assert_eq!(query["adviser"], "12345");
        assert_eq!(query["client"], "1234");
        assert_eq!(query["limit"], "100");
        assert_eq!(
            query.get("cursor").map(AsRef::as_ref),
            (i == 1).then_some("opaque/part&2")
        );
        assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_register_is_a_success_and_cross_scope_or_partial_pages_are_refused() {
    let empty = peer(vec![axum::Json(page(&[], None)).into_response()]).await;
    assert_eq!(result(&run(&empty.origin), 0)["batches"], json!([]));
    let mut wrong = page(&[issue(1)], None);
    wrong["client"] = json!("PRIVATE-SENTINEL");
    let mut truncated = page(&[issue(1)], None);
    truncated.as_object_mut().unwrap().remove("next");
    for second in [
        wrong,
        truncated,
        page(&[issue(2)], None),
        page(&[issue(1)], Some("again")),
        page(&[], None),
    ] {
        let server = peer(vec![
            axum::Json(page(&[issue(2)], Some("again"))).into_response(),
            axum::Json(second).into_response(),
        ])
        .await;
        refuses(&run(&server.origin), "finance.page");
        assert_eq!(server.calls.lock().unwrap().len(), 2);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limits_and_access_errors_emit_only_safe_diagnostics() {
    let too_large = Response::new(Body::from(vec![b'x'; 128 * 1024 + 1]));
    let unknown = (axum::http::StatusCode::FORBIDDEN, "PRIVATE-SENTINEL").into_response();
    let redirected = peer(vec![axum::Json(page(&[], None)).into_response()]).await;
    for (reply, code) in [
        (too_large, "finance.page"),
        (unknown, "finance.access"),
        (
            Redirect::temporary(&redirected.origin).into_response(),
            "finance.redirect",
        ),
    ] {
        let server = peer(vec![reply]).await;
        refuses(&run(&server.origin), code);
        assert_eq!(server.calls.lock().unwrap().len(), 1);
    }
    assert!(redirected.calls.lock().unwrap().is_empty());
}

#[test]
fn rejects_unsafe_origins_and_credentials() {
    for origin in [
        "http://finance.example",
        "http://PRIVATE-SENTINEL@127.0.0.1",
        "https://example.com/api",
        "http://localhost/?key=PRIVATE-SENTINEL",
    ] {
        refuses(&run(origin), "finance.origin");
    }
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("PRIVATE-SENTINEL");
    for content in [format!("{KEY}\nsecond-line"), "x".repeat(8193)] {
        fs::write(&token, content).unwrap();
        refuses(&request("http://localhost", &token), "finance.credential");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refuses_a_register_beyond_the_page_budget_without_an_incomplete_result() {
    let replies = (1..=100)
        .map(|n| axum::Json(page(&[issue(n)], Some(&format!("cursor-{n}")))).into_response())
        .collect();
    let server = peer(replies).await;
    refuses(&run(&server.origin), "finance.register-limit");
    assert_eq!(server.calls.lock().unwrap().len(), 100);
}

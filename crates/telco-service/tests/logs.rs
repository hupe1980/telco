//! A request's JSON log lines name the caller, the route template and the status, never
//! the key it presented or the path.

use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::{Router, middleware, routing::get};
use telco_service::auth::{Keys, require_key};
use telco_service::ops;
use tower::ServiceExt;

const KEY: &str = "operator-key-0123456789";

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_json_log_line_names_the_caller_and_holds_no_key() {
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = Router::new()
        .route("/x/{id}", get(|| async { "ok" }))
        .route_layer(middleware::from_fn_with_state(
            Keys::operator(KEY),
            require_key,
        ));
    let app = ops::instrument(app, "logs");
    let res = app
        .oneshot(
            Request::get("/x/customer-4711")
                .header("authorization", format!("Bearer {KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let out = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    let line = out
        .lines()
        .find(|l| l.contains("\"request\""))
        .unwrap_or_else(|| panic!("no request line in {out}"));
    let json: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(json["fields"]["caller"], "operator", "{line}");
    let answered = out
        .lines()
        .find(|l| l.contains("\"answered\""))
        .unwrap_or_else(|| panic!("no answered line in {out}"));
    let json: serde_json::Value = serde_json::from_str(answered).unwrap();
    assert_eq!(
        (&json["fields"]["route"], &json["fields"]["status"]),
        (&"/x/{id}".into(), &200.into()),
        "{answered}"
    );
    assert!(!out.contains(KEY), "the key is in the log: {out}");
    assert!(
        !out.contains("customer-4711"),
        "a path is in the log: {out}"
    );
}

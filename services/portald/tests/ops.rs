//! Probes and metrics live on the operations listener; the public router does not
//! answer them, and no metric label carries a path, an id or an unbounded value.
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use portald::{App, router};
use telco_service::config::Environment;
use tower::ServiceExt;

async fn get(app: &axum::Router, path: &str) -> (StatusCode, String, String) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("authorization", "Bearer customer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let media = res
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = to_bytes(res.into_body(), 1 << 20).await.unwrap();
    (status, media, String::from_utf8(body.to_vec()).unwrap())
}

fn is_uuid_like(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_hexdigit() && c != '-')
        .any(|w| uuid::Uuid::parse_str(w).is_ok())
}

#[tokio::test]
async fn probes_and_metrics_are_only_on_the_operations_listener() {
    let public = router(
        App::new(
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            Environment::Test,
        )
        .unwrap(),
    );
    let ops = telco_service::ops::router("portald", None);
    for path in ["/livez", "/readyz", "/metrics", "/health", "/health/ready"] {
        assert_eq!(get(&public, path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(get(&ops, "/livez").await.0, StatusCode::OK);
    assert_eq!(get(&ops, "/readyz").await.0, StatusCode::OK);

    let id = uuid::Uuid::now_v7();
    get(&public, &format!("/api/v1/portal/bills/{id}")).await;
    let (_, _, before) = get(&ops, "/metrics").await;
    for n in 0..1000 {
        get(&public, &format!("/scan/{n}/{}", uuid::Uuid::now_v7())).await;
    }
    let (status, media, text) = get(&ops, "/metrics").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        media,
        "application/openmetrics-text; version=1.0.0; charset=utf-8"
    );
    assert!(text.ends_with("# EOF\n"), "{text}");
    assert!(text.contains(
        r#"telco_http_server_requests_total{service="portald",route="/api/v1/portal/bills/{id}",method="GET","#
    ));
    // Every label value is a template, a name or a number: never an id.
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        assert!(!is_uuid_like(line), "{line}");
    }
    // The thousand unknown paths share one series per status.
    let unmatched = |t: &str| {
        t.lines()
            .filter(|l| {
                l.starts_with(
                    "telco_http_server_requests_total{service=\"portald\",route=\"unmatched\"",
                )
            })
            .count()
    };
    assert_eq!(unmatched(&text), 1, "{text}");
    assert!(unmatched(&before) <= 1);
    let series = |t: &str| {
        t.lines()
            .filter(|l| l.starts_with("telco_http_server_requests_total"))
            .count()
    };
    assert!(series(&text) <= series(&before) + 1);
}

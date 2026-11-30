use super::*;
use axum::extract::Query;
use axum::http::Uri;
use sqlx::PgConnection;

const SCOPE: &str = "month=2026-11&journal=test.datev%2Fbooks&adviser=12345&client=10001";

async fn list(app: &App, parameters: &str) -> Result<Value, Problem> {
    let uri: Uri = format!("/finance/exports?{parameters}").parse().unwrap();
    let result = register::list(State(app.clone()), Query::try_from_uri(&uri)).await?;
    Ok(serde_json::to_value(result.0).unwrap())
}

// Retained rows need only the fields this projection uses. The historic client and
// profile can outlive the running configuration. The original receipt stays private.
async fn seed(c: &mut PgConnection, id: Uuid, client: &str) {
    sqlx::query(
        "INSERT INTO finance_batches(id, month, ledger_id, adviser, client, preview_digest, receipt)
         VALUES ($1, DATE '2026-11-01', $2, '12345', $3, 'fixture', $4)",
    )
    .bind(id)
    .bind(JOURNAL)
    .bind(client)
    .bind(json!({
        "issued_on":"2026-12-01", "profile_revision":"old-chart", "entries":2, "rows":3,
        "files":[{"sha256":"private-file-hash"}], "issuer":"private-preparer",
        "controls":{"private-account":{"debit_cents":"99999"}},
    }))
    .execute(c)
    .await
    .unwrap();
}

#[tokio::test]
async fn anchored_pages_survive_new_issues_and_preserve_the_historical_scope() {
    let Some(db) = database().await else { return };
    let (owner, mut app, peer) = setup(&db).await;
    peer.abort();
    app.close_peer = None;
    app.datev = None;
    let mut conn = owner.acquire().await.unwrap();
    let original = Uuid::from_u128(99);
    let later = Uuid::from_u128(1);
    let foreign = Uuid::from_u128(3);
    seed(&mut conn, original, "10001").await;
    seed(&mut conn, foreign, "10002").await;
    seed(&mut conn, later, "10001").await;

    let first = list(&app, &format!("{SCOPE}&limit=1")).await.unwrap();
    assert_eq!(first["month"], "2026-11");
    assert_eq!(first["journal"], JOURNAL);
    assert_eq!(first["adviser"], "12345");
    assert_eq!(first["client"], "10001");
    assert_eq!(
        first["items"],
        json!([{
            "id":later, "issued_on":"2026-12-01", "profile_revision":"old-chart",
            "entries":2, "rows":3, "parts":1
        }])
    );
    let cursor = first["next"].as_str().unwrap();
    let newest = Uuid::from_u128(2);
    seed(&mut conn, newest, "10001").await;
    let page = list(&app, &format!("{SCOPE}&cursor={cursor}"))
        .await
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!(original));
    assert_eq!(page["next"], Value::Null);
    let all = list(&app, &format!("{SCOPE}&limit=3")).await.unwrap();
    assert_eq!(all["next"], Value::Null);
    assert_eq!(all["items"][0]["id"], json!(newest));

    for (field, other) in [
        ("month=2026-11", "month=2026-12"),
        ("journal=test.datev%2Fbooks", "journal=old"),
        ("adviser=12345", "adviser=98765"),
        ("client=10001", "client=10002"),
    ] {
        let other_scope = SCOPE.replace(field, other);
        let bad = format!("{other_scope}&cursor={cursor}");
        assert_eq!(list(&app, &bad).await.unwrap_err().code(), "datev.cursor");
    }
    let empty = list(&app, &SCOPE.replace("2026-11", "2026-12"))
        .await
        .unwrap();
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["next"], Value::Null);
    for invalid in ["", "private-input", &Uuid::from_u128(404).to_string()] {
        let bad = list(&app, &format!("{SCOPE}&cursor={invalid}"))
            .await
            .unwrap_err();
        assert_eq!(bad.code(), "datev.cursor");
        assert!(
            !serde_json::to_string(&bad)
                .unwrap()
                .contains("private-input")
        );
    }
    drop(conn);
    drop(app);
    owner.close().await;
    db.drop().await;
}

#[tokio::test]
async fn selections_require_all_four_fields_and_enforce_page_limits() {
    let Some(db) = database().await else { return };
    let (owner, app, peer) = setup(&db).await;
    for remove in SCOPE.split('&') {
        let rest = SCOPE
            .split('&')
            .filter(|p| *p != remove)
            .collect::<Vec<_>>()
            .join("&");
        assert_eq!(
            list(&app, &rest).await.unwrap_err().code(),
            "datev.selection"
        );
    }
    for (field, invalid) in [
        ("month=2026-11", "month=2026-13"),
        ("journal=test.datev%2Fbooks", "journal=not+a+journal"),
        ("adviser=12345", "adviser=1000"),
        ("client=10001", "client=001"),
        ("client=10001", "client=10001&client=10001"),
        ("client=10001", "client=10001&unknown=raw-private-input"),
    ] {
        let bad = list(&app, &SCOPE.replace(field, invalid))
            .await
            .unwrap_err();
        assert_eq!(bad.code(), "datev.selection");
        assert!(
            !serde_json::to_string(&bad)
                .unwrap()
                .contains("raw-private-input")
        );
    }
    for value in ["0", "101", "100000", "abc"] {
        assert_eq!(
            list(&app, &format!("{SCOPE}&limit={value}"))
                .await
                .unwrap_err()
                .code(),
            "datev.selection"
        );
    }
    let mut conn = owner.acquire().await.unwrap();
    for n in 1..=101 {
        seed(&mut conn, Uuid::from_u128(n), "10001").await;
    }
    let default = list(&app, SCOPE).await.unwrap();
    assert_eq!(default["items"].as_array().unwrap().len(), 50);
    let max = list(&app, &format!("{SCOPE}&limit=100")).await.unwrap();
    assert_eq!(max["items"].as_array().unwrap().len(), 100);
    assert!(max["next"].is_string());
    drop(conn);
    peer.abort();
    drop(app);
    owner.close().await;
    db.drop().await;
}

#[tokio::test]
async fn register_keeps_authentication_and_query_refusals_private() {
    let Some(db) = database().await else { return };
    let (owner, app, peer) = setup(&db).await;
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/finance/exports", socket.local_addr().unwrap());
    let router = crate::router(app, telco_service::testing::keys("operator-test-key"));
    let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    let http = reqwest::Client::new();
    let valid = format!("{origin}?{SCOPE}");
    let bad = format!("{valid}&cursor=private-cursor-value");
    for (request, status) in [
        (http.get(&valid), StatusCode::UNAUTHORIZED),
        (
            http.get(&valid).bearer_auth("operator-test-key"),
            StatusCode::FORBIDDEN,
        ),
        (
            http.head(&valid).bearer_auth("operator-test-key"),
            StatusCode::FORBIDDEN,
        ),
        (
            http.get(&bad).bearer_auth("test-finance-token"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            http.head(&valid).bearer_auth("test-finance-token"),
            StatusCode::OK,
        ),
        (
            http.get(&valid).bearer_auth("test-finance-token"),
            StatusCode::OK,
        ),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        if status == StatusCode::UNAUTHORIZED {
            assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
        }
        let body = response.text().await.unwrap();
        for private in [
            "private-cursor-value",
            "operator-test-key",
            "test-finance-token",
        ] {
            assert!(!body.contains(private));
        }
    }
    server.abort();
    let _ = server.await;
    peer.abort();
    owner.close().await;
    db.drop().await;
}

//! Live and ready, as a platform reads them apart: a database outage must not restart a
//! healthy process, only take it out of routing. Answers are fixed words — never a driver
//! error, a URL or a credential — because they are served without a token.

use axum::Json;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

/// `GET /health/live`: the process serves. (`async` because axum's handlers are.)
#[allow(clippy::unused_async, reason = "an axum handler")]
pub async fn live() -> Json<Value> {
    Json(json!({ "status": "live" }))
}

/// `GET /health/ready`: 200 when the database answers, 503 naming what does not.
pub async fn ready(pool: &PgPool) -> (StatusCode, Json<Value>) {
    let db = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .is_ok();
    if db {
        (StatusCode::OK, Json(json!({ "status": "ready" })))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "not ready", "reasons": ["database: unavailable"] })),
        )
    }
}

/// `<service> healthcheck`: asks the running service on `listen` whether it is ready, for
/// an image without a shell or curl. Exit 0 when ready.
pub async fn probe(listen: &str) -> std::process::ExitCode {
    let port = listen.rsplit(':').next().unwrap_or("80");
    let url = format!("http://127.0.0.1:{port}/health/ready");
    let ok = reqwest::Client::new()
        .get(url)
        .timeout(std::time::Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn not_ready_names_the_database_and_nothing_about_it() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(500))
            .connect_lazy("postgres://secret_user:secret_pass@127.0.0.1:1/telco")
            .unwrap();
        let (status, Json(body)) = ready(&pool).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body,
            json!({ "status": "not ready", "reasons": ["database: unavailable"] })
        );
        let text = body.to_string();
        for leak in ["secret", "127.0.0.1", "postgres://", "refused"] {
            assert!(!text.contains(leak), "{text}");
        }
        assert_eq!(live().await.0, json!({ "status": "live" }));
    }
}

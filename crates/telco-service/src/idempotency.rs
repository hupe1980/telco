//! `Idempotency-Key` on POST: a client that retries after a timeout gets the first
//! answer again, never a second customer or a second credit note.
//!
//! Keys are scoped to the caller and bound to the request: another caller's key is
//! another key, and the same key with another body is refused. The first request claims
//! the key before it runs, so a concurrent duplicate is told it is in progress. Answers of
//! 5xx are not kept, so a failed request can be retried. Kept 24 hours.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::auth::Caller;
use crate::problem::Problem;

/// The table every service has.
pub const SQL: &str = r"
CREATE TABLE IF NOT EXISTS idempotency (
    caller        text NOT NULL,
    key           text NOT NULL,
    request       bytea NOT NULL,
    status        integer,
    content_type  text,
    body          bytea,
    created_at    timestamptz NOT NULL,
    PRIMARY KEY (caller, key)
);
";

/// The header.
pub const HEADER: &str = "idempotency-key";
/// How long an answer is kept.
pub const KEEP: Duration = Duration::from_secs(24 * 3600);

#[derive(sqlx::FromRow)]
struct Stored {
    request: Vec<u8>,
    status: Option<i32>,
    content_type: Option<String>,
    body: Option<Vec<u8>>,
}

fn valid(key: &str) -> bool {
    (1..=255).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

/// The middleware (as a route layer, inside the key layer, which supplies the caller).
pub async fn remember(State(pool): State<PgPool>, req: Request, next: Next) -> Response {
    let key = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (Some(key), true) = (
        key,
        req.method() == Method::POST
            && !req.uri().path().starts_with("/mcp")
            && req.uri().path() != "/agent/mcp"
            // Evidence lookups and retention sweeps always observe current deletion state.
            && !req.uri().path().starts_with("/voice-invoice-facts/")
            // Capability issuance stores only a digest. Never retain the raw link in a replay body.
            && !(req.uri().path().starts_with("/selfcare/bills/") && req.uri().path().ends_with("/verification")),
    ) else {
        return next.run(req).await;
    };
    if !valid(&key) {
        return Problem::invalid(
            "idempotency.invalid",
            "Idempotency-Key: 1 to 255 visible ASCII characters",
        )
        .into_response();
    }
    let caller = req
        .extensions()
        .get::<Caller>()
        .map_or_else(|| "anonymous".to_owned(), |c| c.name.clone());
    let (parts, body) = req.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, crate::extract::BODY_LIMIT).await else {
        return Problem::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request.too-large",
            "the request body is too large",
        )
        .into_response();
    };
    // A rotated credential may reuse a name with a different account or role.
    // Bind the saved response to the authorization that produced it.
    let mut h = Sha256::new();
    if let Some(c) = parts.extensions.get::<Caller>() {
        let scope = serde_json::json!([c.role, c.patterns]).to_string();
        h.update(scope);
        h.update([0]);
    }
    h.update(parts.method.as_str());
    h.update([0]);
    h.update(parts.uri.to_string());
    h.update([0]);
    h.update(&bytes);
    let fingerprint = h.finalize().to_vec();

    let claimed = sqlx::query(
        "INSERT INTO idempotency (caller, key, request, created_at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (caller, key) DO NOTHING",
    )
    .bind(&caller)
    .bind(&key)
    .bind(&fingerprint)
    .bind(crate::clock::wall_time())
    .execute(&pool)
    .await;
    match claimed {
        Ok(r) if r.rows_affected() == 1 => {}
        Ok(_) => return replay(&pool, &caller, &key, &fingerprint).await,
        Err(e) => return Problem::from(e).into_response(),
    }

    let res = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    let (rparts, rbody) = res.into_parts();
    let Ok(out) = axum::body::to_bytes(rbody, 16 * 1024 * 1024).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let status = rparts.status;
    let stored = if status.is_server_error() {
        sqlx::query("DELETE FROM idempotency WHERE caller = $1 AND key = $2")
            .bind(&caller)
            .bind(&key)
            .execute(&pool)
            .await
    } else {
        sqlx::query("UPDATE idempotency SET status = $3, content_type = $4, body = $5 WHERE caller = $1 AND key = $2")
            .bind(&caller)
            .bind(&key)
            .bind(i32::from(status.as_u16()))
            .bind(rparts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()))
            .bind(out.as_ref())
            .execute(&pool)
            .await
    };
    if let Err(e) = stored {
        tracing::warn!(error = %e, "an idempotent answer was not kept");
    }
    Response::from_parts(rparts, Body::from(out))
}

async fn replay(pool: &PgPool, caller: &str, key: &str, fingerprint: &[u8]) -> Response {
    let stored: Result<Option<Stored>, _> =
        sqlx::query_as("SELECT request, status, content_type, body FROM idempotency WHERE caller = $1 AND key = $2")
            .bind(caller)
            .bind(key)
            .fetch_optional(pool)
            .await;
    match stored {
        Ok(Some(s)) if s.request != fingerprint => Problem::invalid(
            "idempotency.mismatch",
            "this Idempotency-Key was used for another request",
        )
        .fix("use a new key for a new request")
        .into_response(),
        Ok(Some(Stored { status: None, .. })) => Problem::conflict(
            "idempotency.in-progress",
            "a request with this Idempotency-Key is still running",
        )
        .fix("retry in a moment")
        .into_response(),
        Ok(Some(Stored {
            status: Some(code),
            content_type,
            body,
            ..
        })) => {
            let status = u16::try_from(code)
                .ok()
                .and_then(|c| StatusCode::from_u16(c).ok())
                .unwrap_or(StatusCode::OK);
            let mut res = (status, Bytes::from(body.unwrap_or_default())).into_response();
            if let Some(ct) = content_type.and_then(|c| HeaderValue::from_str(&c).ok()) {
                res.headers_mut().insert(header::CONTENT_TYPE, ct);
            }
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            res.headers_mut()
                .insert("idempotent-replayed", HeaderValue::from_static("true"));
            res
        }
        // Expired between the claim and now: answer as in progress, the client retries.
        Ok(None) => {
            Problem::conflict("idempotency.in-progress", "retry in a moment").into_response()
        }
        Err(e) => Problem::from(e).into_response(),
    }
}

/// Forgets answers older than [`KEEP`].
///
/// # Errors
/// The database's.
pub async fn prune(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let cutoff = crate::clock::wall_time() - KEEP;
    Ok(sqlx::query("DELETE FROM idempotency WHERE created_at < $1")
        .bind(cutoff)
        .execute(pool)
        .await?
        .rows_affected())
}

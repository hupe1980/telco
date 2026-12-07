//! The operations listener: `/livez`, `/readyz` and `OpenMetrics` `/metrics` on their own
//! address (`TELCO_OPS_LISTEN`, by default the public port + 100), never on the public
//! port.
//!
//! Metrics are written by hand: requests and their latency by the matched route
//! template (an unmatched path is `unmatched`, so a scan adds one series), and, read at
//! scrape time, each subscriber's undelivered events and consecutive failures. No label
//! carries a raw path, an id, an account, a contract or an address.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Instant;

use axum::Router;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use sqlx::PgPool;

/// The media type of `/metrics`.
pub const OPENMETRICS: &str = "application/openmetrics-text; version=1.0.0; charset=utf-8";

/// The upper bounds of the latency histogram, in seconds.
const BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

/// The operations address: `ops` when given, otherwise the public address with its port
/// + 100. Refused when it equals the public address.
///
/// # Errors
/// A finding naming `TELCO_OPS_LISTEN`.
pub fn address(listen: SocketAddr, ops: Option<&str>) -> Result<SocketAddr, String> {
    let addr = if let Some(s) = ops {
        s.parse()
            .map_err(|_| "TELCO_OPS_LISTEN is not an address such as 127.0.0.1:9501".to_owned())?
    } else {
        let port = listen.port().checked_add(100).ok_or_else(|| {
            "TELCO_OPS_LISTEN is required when the public port is above 65435".to_owned()
        })?;
        SocketAddr::new(listen.ip(), port)
    };
    if addr == listen {
        return Err("TELCO_OPS_LISTEN must differ from TELCO_LISTEN".to_owned());
    }
    Ok(addr)
}

#[derive(Default)]
struct Histogram {
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

type Requests = BTreeMap<(&'static str, String, &'static str, u16), u64>;
type Durations = BTreeMap<(&'static str, String, &'static str), Histogram>;

#[derive(Default)]
struct Registry {
    requests: Requests,
    durations: Durations,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

fn method_label(m: &axum::http::Method) -> &'static str {
    match m.as_str() {
        "GET" => "GET",
        "HEAD" => "HEAD",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        _ => "other",
    }
}

/// Middleware (`Router::layer`, so it sees the matched route): counts the request and
/// its latency under `service`.
pub async fn record(State(service): State<&'static str>, req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |m| m.as_str().to_owned());
    let method = method_label(req.method());
    let started = Instant::now();
    let res = next.run(req).await;
    let elapsed = started.elapsed().as_secs_f64();
    let status = res.status().as_u16();
    // The route template, never the path: a path can carry an id.
    tracing::debug!(service, %route, method, status, seconds = elapsed, "answered");
    let mut r = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
    *r.requests
        .entry((service, route.clone(), method, status))
        .or_default() += 1;
    let h = r.durations.entry((service, route, method)).or_default();
    h.count += 1;
    h.sum += elapsed;
    for (n, le) in h.buckets.iter_mut().zip(BUCKETS) {
        if elapsed <= le {
            *n += 1;
        }
    }
    drop(r);
    res
}

/// The public router of `service` with its request metrics and each request's
/// provenance ([`crate::provenance::layer`]).
pub fn instrument(router: Router, service: &'static str) -> Router {
    router
        .layer(middleware::from_fn(crate::provenance::layer))
        .layer(middleware::from_fn_with_state(service, record))
}

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// The `OpenMetrics` exposition: the request metrics of this process, and `service`'s
/// delivery backlog read from `pool`.
pub async fn exposition(service: &'static str, pool: Option<&PgPool>) -> String {
    let mut out = String::new();
    {
        let r = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
        out.push_str("# TYPE telco_http_server_requests counter\n# HELP telco_http_server_requests HTTP requests answered, by route template and status.\n");
        for ((s, route, method, status), n) in &r.requests {
            let _ = writeln!(
                out,
                "telco_http_server_requests_total{{service=\"{s}\",route=\"{}\",method=\"{method}\",status=\"{status}\"}} {n}",
                escape(route)
            );
        }
        out.push_str("# TYPE telco_http_server_request_duration_seconds histogram\n# HELP telco_http_server_request_duration_seconds Time to answer, by route template.\n# UNIT telco_http_server_request_duration_seconds seconds\n");
        for ((s, route, method), h) in &r.durations {
            let labels = format!(
                "service=\"{s}\",route=\"{}\",method=\"{method}\"",
                escape(route)
            );
            for (le, n) in BUCKETS.iter().zip(h.buckets) {
                let _ = writeln!(
                    out,
                    "telco_http_server_request_duration_seconds_bucket{{{labels},le=\"{le:?}\"}} {n}"
                );
            }
            let _ = writeln!(
                out,
                "telco_http_server_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {}\ntelco_http_server_request_duration_seconds_count{{{labels}}} {}\ntelco_http_server_request_duration_seconds_sum{{{labels}}} {}",
                h.count, h.count, h.sum
            );
        }
    }
    if let Some(pool) = pool
        && let Ok(backlog) = crate::delivery::backlog(pool).await
    {
        out.push_str("# TYPE telco_outbox_pending_events gauge\n# HELP telco_outbox_pending_events Events not yet delivered, by subscriber.\n");
        for b in &backlog {
            let _ = writeln!(
                out,
                "telco_outbox_pending_events{{service=\"{service}\",subscriber=\"{}\"}} {}",
                escape(&b.subscriber),
                b.pending
            );
        }
        out.push_str("# TYPE telco_delivery_failures gauge\n# HELP telco_delivery_failures Consecutive failed deliveries, by subscriber.\n");
        for b in &backlog {
            let _ = writeln!(
                out,
                "telco_delivery_failures{{service=\"{service}\",subscriber=\"{}\"}} {}",
                escape(&b.subscriber),
                b.attempts
            );
        }
    }
    out.push_str("# EOF\n");
    out
}

/// The operations router: `/livez`, `/readyz` (the database when `pool` is given) and
/// `/metrics`.
pub fn router(service: &'static str, pool: Option<PgPool>) -> Router {
    let ready = pool.clone();
    Router::new()
        .route("/livez", get(crate::health::live))
        .route(
            "/readyz",
            get(move || {
                let pool = ready.clone();
                async move {
                    match pool {
                        Some(pool) => crate::health::ready(&pool).await.into_response(),
                        None => (
                            StatusCode::OK,
                            axum::Json(serde_json::json!({ "status": "ready" })),
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .route(
            "/metrics",
            get(move || {
                let pool = pool.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, OPENMETRICS)],
                        exposition(service, pool.as_ref()).await,
                    )
                }
            }),
        )
}

/// Binds `addr` and serves [`router`] in the background.
///
/// # Errors
/// The address cannot be bound.
pub async fn spawn(
    addr: SocketAddr,
    service: &'static str,
    pool: Option<PgPool>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(ops = %addr, "operations listener");
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router(service, pool)).await {
            tracing::error!(error = %e, "operations listener stopped");
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_operations_port_defaults_beside_the_public_one() {
        let listen: SocketAddr = "0.0.0.0:9401".parse().unwrap();
        assert_eq!(
            address(listen, None).unwrap(),
            "0.0.0.0:9501".parse().unwrap()
        );
        assert_eq!(
            address(listen, Some("127.0.0.1:9999")).unwrap(),
            "127.0.0.1:9999".parse().unwrap()
        );
        assert!(address(listen, Some("0.0.0.0:9401")).is_err());
        assert!(address(listen, Some("nope")).is_err());
        assert!(address("127.0.0.1:65500".parse().unwrap(), None).is_err());
    }
}

//! MCP on a service's own port: stateless streamable HTTP at `/mcp`.
//!
//! A service mounts its handler with [`router`] inside its bearer-token layer, only when
//! `TELCO_MCP=on`. Tools are read-only twins of REST routes; [`answer`] turns the
//! route's result into a tool result, a refusal into a tool error carrying the problem.

use std::sync::Arc;

use axum::Router;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tokio_util::sync::CancellationToken;

use crate::problem::Problem;

/// Mounts `handler` at `/mcp`. Sessions are not kept (stateless, JSON answers); the
/// service's token layer authenticates every request, so the host allowlist is off.
pub fn router<H, F>(handler: F, shutdown: CancellationToken) -> Router
where
    H: rmcp::ServerHandler + Send + Sync + 'static,
    F: Fn() -> H + Send + Sync + 'static,
{
    let config = StreamableHttpServerConfig::default()
        .disable_allowed_hosts()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_cancellation_token(shutdown);
    let service = StreamableHttpService::new(
        move || Ok(handler()),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new().route_service("/mcp", service)
}

/// A route's answer as a tool result: the JSON on success, the problem (code, detail,
/// rule) as a tool error otherwise.
pub fn answer<T: serde::Serialize>(result: Result<T, Problem>) -> CallToolResult {
    let (value, ok) = match result {
        Ok(v) => (serde_json::to_value(v), true),
        Err(p) => (serde_json::to_value(p), false),
    };
    let block = value
        .ok()
        .and_then(|v| ContentBlock::json(&v).ok())
        .unwrap_or_else(|| ContentBlock::text("the answer could not be serialised"));
    if ok {
        CallToolResult::success(vec![block])
    } else {
        CallToolResult::error(vec![block])
    }
}

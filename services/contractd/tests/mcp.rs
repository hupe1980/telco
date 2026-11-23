//! contractd's MCP tools: behind the token, exactly the allowlist, read-only, and the
//! same answers as their REST twins.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use time::macros::date;
use tower::ServiceExt;

async fn mcp(
    c: &common::Ctx,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::HOST, "127.0.0.1");
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let res = c
        .app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let text =
        String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    let json_text = text
        .lines()
        .find_map(|l| l.strip_prefix("data: "))
        .map_or(text.clone(), str::to_owned);
    (
        status,
        serde_json::from_str(&json_text).unwrap_or(Value::Null),
    )
}

fn tool_answer(v: &Value) -> Value {
    let content = &v["result"]["content"][0];
    content
        .get("text")
        .and_then(Value::as_str)
        .and_then(|t| serde_json::from_str(t).ok())
        .or_else(|| content.get("json").cloned())
        .unwrap_or_else(|| panic!("{v}"))
}

#[tokio::test]
async fn the_tools_are_the_allowlist_read_only_and_answer_as_rest_does() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (s, _) = mcp(&c, None, "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = mcp(&c, Some(common::TOKEN), "tools/list", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let tools = v["result"]["tools"].as_array().unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort_unstable();
    assert_eq!(names, contractd::mcp::TOOLS);
    assert!(
        tools
            .iter()
            .all(|t| t["annotations"]["readOnlyHint"] == true)
    );
    let (_, _, contract) = c.signup().await;
    let (_, v) = mcp(
        &c,
        Some(common::TOKEN),
        "tools/call",
        json!({ "name": "get_contract_dates", "arguments": { "id": contract, "received_on": "2026-11-15" } }),
    )
    .await;
    let answer = tool_answer(&v);
    let (_, rest) = c
        .call(
            "GET",
            &format!("/contracts/{contract}/termination-preview?received_on=2026-11-15"),
            None,
        )
        .await;
    assert_eq!(answer["termination"], rest, "{answer}");
    // A refusal is a tool error carrying the problem code.
    let (_, v) = mcp(
        &c,
        Some(common::TOKEN),
        "tools/call",
        json!({ "name": "get_contract", "arguments": { "id": "nope" } }),
    )
    .await;
    assert_eq!(v["result"]["isError"], true, "{v}");
    assert_eq!(tool_answer(&v)["code"], "not-found");
    c.finish().await;
}

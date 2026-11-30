//! Anonymous price checks. The handler has a tariff allowlist and no service credentials.

use std::{collections::BTreeMap, sync::Arc};

use axum::{Router, http::StatusCode, routing::post_service};
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::{
    CallToolResult, Implementation, InitializeResult, ServerCapabilities, ServerConfig,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use telco_core::{
    PriceBook,
    quote::{Quote, QuotedBill},
};
use telco_service::{mcp::answer, problem::Problem};

static QUOTE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

type Catalog = Arc<BTreeMap<String, Arc<PriceBook>>>;

pub(crate) fn router(plans: Catalog) -> Router {
    let config = StreamableHttpServerConfig::default()
        .enforce_origin_validation()
        .with_max_request_body_bytes(16 * 1024)
        .with_legacy_session_mode(false)
        .with_json_response(true);
    let service = StreamableHttpService::new(
        move || {
            Ok(Handler {
                plans: plans.clone(),
                tool_router: Handler::tool_router(),
            })
        },
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new().route("/mcp/public", post_service(service))
}

#[derive(Clone)]
struct Handler {
    plans: Catalog,
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Tariff {
    /// Published book@version/plan shown in the server instructions.
    plan: String,
    /// First day of service, YYYY-MM-DD.
    start: String,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Cycle {
    First,
    Next,
}

/// A receipt contains tariff facts only. The order of its lines follows the quote.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Receipt {
    plan: String,
    start: String,
    cycle: Cycle,
    book_hash: String,
    /// Amounts as euros with two decimal places, in printed order.
    lines: Vec<String>,
    net: String,
    vat: String,
    gross: String,
}

fn receipt(quote: &Quote, hash: &str, cycle: Cycle) -> Receipt {
    let bill: &QuotedBill = match cycle {
        Cycle::First => &quote.first,
        Cycle::Next => &quote.next,
    };
    let cents = |value| telco_core::money::round_line(value).to_string();
    Receipt {
        plan: quote.plan.clone(),
        start: telco_core::period::iso(quote.start),
        cycle,
        book_hash: hash.to_owned(),
        lines: bill.lines.iter().map(|line| cents(line.amount)).collect(),
        net: cents(bill.net),
        vat: cents(bill.vat),
        gross: cents(bill.gross),
    }
}

impl Handler {
    async fn quote(&self, plan: &str, start: &str) -> Result<(Quote, String), Problem> {
        let unavailable = || {
            Problem::new(
                StatusCode::NOT_FOUND,
                "not-found",
                "Der Tarif ist nicht veröffentlicht.",
            )
        };
        let book = self.plans.get(plan).ok_or_else(unavailable)?;
        let start = telco_core::period::parse_date(start)?;
        if !(1..=9995).contains(&start.year()) {
            return Err(Problem::invalid(
                "request.invalid",
                "Der Leistungsbeginn liegt außerhalb des unterstützten Zeitraums.",
            ));
        }
        let (_, id) = plan.split_once('/').ok_or_else(unavailable)?;
        let busy = || {
            Problem::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "quote.busy",
                "Die Tarifprüfung ist ausgelastet. Bitte erneut versuchen.",
            )
        };
        let slot = QUOTE_SLOTS.try_acquire().map_err(|_| busy())?;
        let book = Arc::clone(book);
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            Ok((
                telco_core::quote::quote(&book, &id, start)?,
                book.hash().to_owned(),
            ))
        })
        .await
        .map_err(|_| busy())?
    }
}

#[tool_router]
impl Handler {
    #[tool(
        description = "Calculate first and next bills for a published tariff. Each redacted receipt can be passed to check_public_receipt.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn quote_public_plan(
        &self,
        Parameters(p): Parameters<Tariff>,
    ) -> Result<CallToolResult, McpError> {
        Ok(answer(self.quote(&p.plan, &p.start).await.map(|(quote, hash)| json!({
            "quote": quote, "receipts": {
                "first": receipt(&quote, &hash, Cycle::First), "next": receipt(&quote, &hash, Cycle::Next)
            }
        }))))
    }

    #[tool(
        description = "Replay a redacted first or next tariff receipt from a published price book. Returns each differing figure's JSON Pointer and expected value. This checks tariff arithmetic only.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn check_public_receipt(
        &self,
        Parameters(input): Parameters<Receipt>,
    ) -> Result<CallToolResult, McpError> {
        Ok(answer(self.quote(&input.plan, &input.start).await.map(
            |(quote, hash)| {
                let expected = receipt(&quote, &hash, input.cycle);
                let mut mismatches = Vec::new();
                if input.lines.len() != expected.lines.len() {
                    mismatches
                        .push(json!({"path":"/lines", "expected_count":expected.lines.len()}));
                }
                for (i, (actual, want)) in input.lines.iter().zip(&expected.lines).enumerate() {
                    if actual != want {
                        mismatches.push(json!({"path":format!("/lines/{i}"), "expected":want}));
                    }
                }
                for (path, actual, want) in [
                    ("/book_hash", input.book_hash, expected.book_hash),
                    ("/net", input.net, expected.net),
                    ("/vat", input.vat, expected.vat),
                    ("/gross", input.gross, expected.gross),
                ] {
                    if actual != want {
                        mismatches.push(json!({"path":path, "expected":want}));
                    }
                }
                json!({"scope":"published_tariff_arithmetic","matches":mismatches.is_empty(),"mismatches":mismatches})
            },
        )))
    }
}

#[tool_handler]
impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        let plans: Vec<_> = self.plans.keys().map(String::as_str).collect();
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "billd-public",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(format!(
                "Automatisierte Tarifprüfung. Veröffentlichte Tarifreferenzen: {}",
                plans.join(", ")
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use serde_json::Value;
    use tower::ServiceExt;

    const PLAN: &str = "example-fibre@2026-11/glasfaser-1000";

    async fn request(
        app: &Router,
        method: &str,
        params: Value,
        origin: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut req = Request::post("/mcp/public")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(origin) = origin {
            req = req.header("origin", origin);
        }
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let res = app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn call(app: &Router, name: &str, args: Value) -> Value {
        let (status, response) = request(
            app,
            "tools/call",
            json!({"name":name,"arguments":args}),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{response}");
        response
    }

    fn content(response: &Value) -> Value {
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn anonymous_tools_rate_only_explicitly_published_plans_and_replay_each_figure() {
        let books = crate::books::Registry::load(std::path::Path::new("../../pricebooks")).unwrap();
        assert!(books.clone().publish("missing@1/plan").is_err());
        assert!(books.published.is_empty());
        let app = router(books.publish(PLAN).unwrap().published);
        let (status, response) = request(&app, "tools/list", json!({}), None).await;
        assert_eq!(status, StatusCode::OK);
        let mut names: Vec<_> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                assert_eq!(t["annotations"]["readOnlyHint"], true);
                t["name"].as_str().unwrap()
            })
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["check_public_receipt", "quote_public_plan"]);
        let tariff = |plan| json!({"plan":plan,"start":"2026-11-15"});
        let quote = content(&call(&app, "quote_public_plan", tariff(PLAN)).await);
        for cycle in ["first", "next"] {
            let receipt = &quote["receipts"][cycle];
            assert_eq!(receipt["gross"], quote["quote"][cycle]["gross"]);
            let checked = content(&call(&app, "check_public_receipt", receipt.clone()).await);
            assert_eq!(
                checked,
                json!({"scope":"published_tariff_arithmetic","matches":true,"mismatches":[]})
            );
        }
        let mut private_input = quote["receipts"]["first"].clone();
        private_input["bill_id"] = json!("private-reference");
        let refused = call(&app, "check_public_receipt", private_input).await;
        assert!(refused["error"].is_object() || refused["result"]["isError"] == true);
        let slots = QUOTE_SLOTS.try_acquire_many(2).unwrap();
        let busy = call(&app, "quote_public_plan", tariff(PLAN)).await;
        assert_eq!(content(&busy)["code"], "quote.busy");
        drop(slots);
        let mut amended = quote["receipts"]["first"].clone();
        let old = amended["lines"][0].clone();
        let changed = old
            .as_str()
            .unwrap()
            .parse::<telco_core::Decimal>()
            .unwrap()
            + telco_core::Decimal::new(1, 2);
        amended["lines"][0] = json!(changed.to_string());
        let checked = content(&call(&app, "check_public_receipt", amended).await);
        assert_eq!(
            checked,
            json!({"scope":"published_tariff_arithmetic","matches":false,"mismatches":[{"path":"/lines/0","expected": old}]})
        );
        let hidden = call(
            &app,
            "quote_public_plan",
            tariff("example-fibre@2026-11/glasfaser-2000"),
        )
        .await;
        let unknown = call(&app, "quote_public_plan", tariff("unknown@1/a")).await;
        assert_eq!(hidden["result"]["isError"], true);
        assert_eq!(content(&hidden), content(&unknown));
        assert!(call(&app, "get_bill", json!({})).await["error"].is_object());
        let (status, _) = request(
            &app,
            "tools/list",
            json!({}),
            Some("https://unlisted.example"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = request(
            &app,
            "tools/list",
            json!({"padding":"x".repeat(16384)}),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    }
}

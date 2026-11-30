//! billd's MCP tools: read-only twins of its REST reads, each calling the function the
//! route calls. An assistant quotes telco's own „Warum?" sentences; it never composes a
//! figure of its own. Changes are REST operations a person performs.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, Implementation, InitializeResult, ServerCapabilities, ServerConfig,
};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use telco_core::period::Period;
use telco_service::mcp::answer;
use telco_service::problem::Problem;
use uuid::Uuid;

use crate::api::AppState;
use crate::{billing, documents};

/// The tools, by name: the allowlist the tests hold the server to.
pub const TOOLS: &[&str] = &[
    "explain_bill",
    "get_bill",
    "get_open_bill",
    "list_bills",
    "list_price_books",
    "quote_plan",
];

/// One resource by id.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ById {
    /// The UUID.
    pub id: String,
}

/// A billing account and, optionally, the month.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct OpenBill {
    /// The billing account's UUID.
    pub account: String,
    /// `YYYY-MM`; default: next month (the bill the next seal produces).
    pub period: Option<String>,
}

/// No parameters.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Nothing {}

/// A plan and the first day of service.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct QuotePlan {
    /// `book@version/plan`, e.g. `example-fibre@2026-11/glasfaser-1000`.
    pub plan: String,
    /// `YYYY-MM-DD`; default: today.
    pub start: Option<String>,
}

fn uuid(s: &str) -> Result<Uuid, Problem> {
    Uuid::parse_str(s.trim()).map_err(|_| Problem::not_found("resource"))
}

/// The handler.
#[derive(Clone)]
pub struct Handler {
    state: AppState,
    #[allow(dead_code)]
    tool_router: ToolRouter<Handler>,
}

#[tool_router]
impl Handler {
    /// A handler over the service's state.
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "A sealed bill: number, kind, period, totals (net, VAT, gross in euros \
                       as decimal strings), its SHA-256. A sealed bill never changes; a \
                       correction is a Stornorechnung citing it.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_bill(&self, Parameters(p): Parameters<ById>) -> Result<CallToolResult, McpError> {
        let r = async {
            let b = billing::bill(&self.state.pool, uuid(&p.id)?).await?;
            Ok(json!({
                "id": b.id, "number": b.number, "kind": b.kind, "period": telco_core::period::iso(b.period),
                "sealed_on": telco_core::period::iso(b.sealed_on), "prices": b.prices,
                "net": b.net.to_string(), "vat": b.vat.to_string(), "gross": b.gross.to_string(),
                "cites": b.cites, "sha256": b.sha256,
            }))
        }
        .await;
        Ok(answer(r))
    }

    #[tool(
        description = "Why a sealed bill says what it says: every line with its period, VAT \
                       rate, amount and telco's own German explanation („Warum?\"), the totals, \
                       and what changed against the previous bill. Quote these sentences; do \
                       not recompute the figures.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn explain_bill(
        &self,
        Parameters(p): Parameters<ById>,
    ) -> Result<CallToolResult, McpError> {
        let r = async {
            let doc = documents::document(&self.state.pool, uuid(&p.id)?).await?;
            Ok(json!({
                "number": doc.number,
                "headline": doc.headline,
                "lines": doc.lines().collect::<Vec<_>>(),
                "totals": doc.totals,
                "diff": doc.diff,
            }))
        }
        .await;
        Ok(answer(r))
    }

    #[tool(
        description = "The sealed bills of a billing account, oldest first, with their totals.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_bills(
        &self,
        Parameters(p): Parameters<ById>,
    ) -> Result<CallToolResult, McpError> {
        let r = async {
            let bills = billing::bills_of(&self.state.pool, uuid(&p.id)?).await?;
            Ok(bills
                .iter()
                .map(|b| {
                    json!({
                        "id": b.id, "number": b.number, "kind": b.kind,
                        "period": telco_core::period::iso(b.period), "gross": b.gross.to_string(),
                    })
                })
                .collect::<Vec<_>>())
        }
        .await;
        Ok(answer(r))
    }

    #[tool(
        description = "The bill the next seal would produce for a billing account and month \
                       (default: next month): every charge with its trace and the totals. A \
                       preview; it seals nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_open_bill(
        &self,
        Parameters(p): Parameters<OpenBill>,
    ) -> Result<CallToolResult, McpError> {
        let s = &self.state;
        let r = async {
            let period = match p.period.as_deref() {
                None => Period::containing(s.today()).next(),
                Some(m) => serde_json::from_value(json!(m))
                    .map_err(|_| Problem::invalid("request.invalid", "period is YYYY-MM"))?,
            };
            billing::open_bill(&s.pool, &s.books, uuid(&p.account)?, period).await
        }
        .await;
        Ok(answer(r))
    }

    #[tool(
        description = "What a plan will cost from a day: the first bill and the next with every \
                       line and its German explanation, each later monthly price step, and one \
                       sentence to quote verbatim. The same composition a seal runs; starts \
                       nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn quote_plan(
        &self,
        Parameters(p): Parameters<QuotePlan>,
    ) -> Result<CallToolResult, McpError> {
        let s = &self.state;
        let r = (|| {
            let start = match p.start.as_deref() {
                None => s.today(),
                Some(d) => telco_core::period::parse_date(d)?,
            };
            billing::quote(&s.books, &p.plan, start)
        })();
        Ok(answer(r))
    }

    #[tool(
        description = "The loaded price books: id, version, whether prices are gross or net, \
                       and their content hash.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_price_books(
        &self,
        Parameters(_): Parameters<Nothing>,
    ) -> Result<CallToolResult, McpError> {
        Ok(answer::<_>(Ok(self.state.books.list())))
    }
}

#[tool_handler]
impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("billd", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "# billd — the bills of a telecom operator\n\
                 \n\
                 Every tool reads; none changes anything. Amounts are euros as decimal \
                 strings; `prices` says whether a book's amounts are gross or net. Dates \
                 are Europe/Berlin days. A sealed bill never changes.\n\
                 \n\
                 To answer „why does my bill say this?\", call explain_bill and quote its \
                 sentences: they are computed from the bill's trace, so they are right \
                 by construction. Do not recompute a figure.\n\
                 \n\
                 A change is a REST operation a person performs on billd:\n\
                 - cancel a bill: POST /bills/{id}/credit-note (a Stornorechnung)\n\
                 Contract changes are contractd's (terminate, change plan).",
            )
    }
}

//! contractd's MCP tools: read-only twins of its REST reads, each calling the function
//! the route calls. Changes are REST operations a person performs; the instructions name
//! them.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, Implementation, InitializeResult, ServerCapabilities, ServerConfig,
};
use rmcp::{ErrorData as McpError, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use telco_service::mcp::answer;
use telco_service::problem::Problem;
use uuid::Uuid;

use crate::api::AppState;
use crate::store::{self, NewTermination};

/// The tools, by name: the allowlist the tests hold the server to.
pub const TOOLS: &[&str] = &[
    "get_contract",
    "get_contract_dates",
    "get_customer",
    "get_subscription",
];

/// One resource by id.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ById {
    /// The resource's UUID.
    pub id: String,
}

/// A contract and, optionally, the day a termination would arrive.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Dates {
    /// The contract's UUID.
    pub id: String,
    /// `YYYY-MM-DD`: the day a termination arrives (default: today). The answer says
    /// when the contract would end and which rule decides.
    pub received_on: Option<String>,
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
        description = "A customer: name, address, consumer or business, Sie or du.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_customer(
        &self,
        Parameters(p): Parameters<ById>,
    ) -> Result<CallToolResult, McpError> {
        let r = async { store::customer(&self.state.pool, uuid(&p.id)?).await }.await;
        Ok(answer(r))
    }

    #[tool(
        description = "A contract with the dates the law derives from it: end of the initial \
                       term, last day to cancel, when the renewal notice is due, whether it \
                       renewed, and its subscriptions. Dates are Europe/Berlin days.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_contract(
        &self,
        Parameters(p): Parameters<ById>,
    ) -> Result<CallToolResult, McpError> {
        let s = &self.state;
        let r = async { store::contract_view(&s.pool, uuid(&p.id)?, s.lead_days, s.today()).await }
            .await;
        Ok(answer(r))
    }

    #[tool(
        description = "What a consumer's bill states about the contract (TK-TransparenzV § 4: \
                       start, end of the minimum term, notice, last day a termination must \
                       arrive) and when a termination arriving on `received_on` would take \
                       effect, with the rule that decides (§ 56 TKG, § 309 Nr. 9 BGB). \
                       This answers; it terminates nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_contract_dates(
        &self,
        Parameters(p): Parameters<Dates>,
    ) -> Result<CallToolResult, McpError> {
        let s = &self.state;
        let r = async {
            let id = uuid(&p.id)?;
            let received_on = match p.received_on.as_deref() {
                None => s.today(),
                Some(d) => telco_core::period::parse_date(d).map_err(|_| {
                    Problem::invalid("request.invalid", "received_on is a date YYYY-MM-DD")
                })?,
            };
            let block = store::transparency(&s.pool, id, s.today()).await.ok();
            let termination = store::preview_termination(
                &s.pool,
                id,
                &NewTermination {
                    received_on,
                    requested_on: None,
                },
            )
            .await?;
            Ok(serde_json::json!({ "transparency": block, "termination": termination }))
        }
        .await;
        Ok(answer(r))
    }

    #[tool(
        description = "A subscription: its state, activation and end, the plans pinned by \
                       price-book version with their dates, and its identifiers.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_subscription(
        &self,
        Parameters(p): Parameters<ById>,
    ) -> Result<CallToolResult, McpError> {
        let r = async { store::subscription_view(&self.state.pool, uuid(&p.id)?).await }.await;
        Ok(answer(r))
    }
}

#[tool_handler]
impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("contractd", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "# contractd — customers, contracts and subscriptions of a telecom operator\n\
                 \n\
                 Every tool reads; none changes anything. Dates are Europe/Berlin days \
                 (YYYY-MM-DD). Legal dates come with the rule that decided them.\n\
                 \n\
                 A change is a REST operation a person performs on contractd:\n\
                 - terminate: POST /contracts/{id}/termination\n\
                 - approve the summary (§ 54 Abs. 3 TKG): POST /contracts/{id}/approval\n\
                 - void: POST /contracts/{id}/void\n\
                 - change plan: POST /subscriptions/{id}/plan-change\n\
                 \n\
                 Bills are billd's: ask its explain_bill.",
            )
    }
}

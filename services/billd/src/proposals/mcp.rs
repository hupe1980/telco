//! Scoped agent tools create the same immutable review item as the REST client.
use super::{Action, AppState, Caller, Request, forbidden, invalid, submit};
use rmcp::{
    RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, InitializeResult, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use telco_service::{mcp::answer, problem::Problem};
use uuid::Uuid;

#[derive(Clone)]
pub struct Handler {
    state: AppState,
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Common {
    /// Unique proposal UUID, stable across retries.
    id: String,
    /// Open support contact UUID.
    contact_id: String,
    /// Billing account UUID.
    account: String,
    /// Rationale shown to the reviewer.
    reason: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Credit {
    proposal: Common,
    bill: String,
    /// Zero-based sealed totals line index.
    line: i32,
    amount_cents: i64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Switch {
    proposal: Common,
    subscription: String,
    /// Fully qualified book@version/plan.
    plan: String,
    /// Effective date in YYYY-MM-DD.
    from: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reply {
    proposal: Common,
    answer_id: String,
}

fn uuid(v: &str) -> Result<Uuid, Problem> {
    Uuid::parse_str(v).map_err(|_| invalid())
}

#[tool_router]
impl Handler {
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }
    async fn draft(
        &self,
        ctx: RequestContext<RoleServer>,
        p: Common,
        a: Result<Action, Problem>,
    ) -> CallToolResult {
        answer(
            async {
                let c = ctx
                    .extensions
                    .get::<axum::http::request::Parts>()
                    .and_then(|parts| parts.extensions.get::<Caller>())
                    .ok_or_else(forbidden)?;
                submit(
                    &self.state,
                    c,
                    Request {
                        id: uuid(&p.id)?,
                        contact_id: uuid(&p.contact_id)?,
                        account: uuid(&p.account)?,
                        reason: p.reason,
                        action: a?,
                    },
                )
                .await
            }
            .await,
        )
    }
    #[tool(
        description = "Prepare a goodwill credit on a sealed invoice line for human review.",
        annotations(
            read_only_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn propose_credit(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<Credit>,
    ) -> CallToolResult {
        self.draft(
            ctx,
            p.proposal,
            uuid(&p.bill).map(|bill| Action::Credit {
                bill,
                line: p.line,
                amount_cents: p.amount_cents,
            }),
        )
        .await
    }
    #[tool(
        description = "Prepare a dated tariff switch for review with the customer's consent.",
        annotations(
            read_only_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn propose_plan_switch(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<Switch>,
    ) -> CallToolResult {
        let action = (|| {
            Ok(Action::PlanSwitch {
                subscription: uuid(&p.subscription)?,
                plan: p.plan,
                from: telco_core::period::parse_date(&p.from)?,
            })
        })();
        self.draft(ctx, p.proposal, action).await
    }
    #[tool(
        description = "Prepare a checked dispute response for human review before dispatch.",
        annotations(
            read_only_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn propose_dispute_answer(
        &self,
        ctx: RequestContext<RoleServer>,
        Parameters(p): Parameters<Reply>,
    ) -> CallToolResult {
        self.draft(
            ctx,
            p.proposal,
            uuid(&p.answer_id).map(|answer_id| Action::DisputeAnswer { answer_id }),
        )
        .await
    }
}
#[tool_handler]
impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
    .with_server_info(Implementation::new("telco-proposals",env!("CARGO_PKG_VERSION")))
    .with_instructions("KI-Assistenz: Vorschläge werden vor ihrer Ausführung von einer berechtigten Person geprüft.")
    }
}

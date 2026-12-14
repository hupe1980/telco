//! Named keys with a role and an event scope, compared in constant time, never logged.
//!
//! Every request carries its [`Caller`] — who, in which role, seeing which events — so a
//! handler, the feed and the webhooks decide by it. The role table ([`forbidden`]) is
//! one function over method and route, tested against every route a service serves.

use std::sync::Arc;

use axum::extract::{MatchedPath, Request, State};
use axum::http::{Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::problem::Problem;

/// What a key may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Named finance preparer or billing-close reader.
    Finance,
    /// Classified usage handoff and invoice evidence reader.
    Mediation,
    /// Online charging service calling the entitlement and wallet owners.
    Charging,
    /// Named network function or API consumer requesting grants.
    #[serde(rename = "charging-client")]
    ChargingClient,
    /// Drafts remedies for one account.
    Proposer(uuid::Uuid),
    /// A named human authorized to decide proposed remedies.
    Reviewer,
    /// Delivers reviewed dispute replies and records receipts.
    #[serde(rename = "reply-delivery")]
    ReplyDelivery,
    /// Estate administration and business operations.
    Operator,
    /// Receives prepaid network actions and acknowledges their outcome.
    #[serde(rename = "prepaid-oss")]
    PrepaidOss,
    /// Supplies timestamped outage observations for its bound incidents.
    FaultDesk,
    /// Reads only bill explanations, for agentd's reply drafts.
    Drafter,
    /// Reads the contract facts and approved awards consumed by billd.
    BillingSource,
    /// Reads posted outage receipts for contractd.
    OutageReceipt,
    /// Invoice posting client.
    Booking,
    /// Reads and the business operations an integration performs; not money, not time.
    Integration,
    /// Reads only (and MCP's read-only tools).
    Read,
    /// Switch restricted to attributed voice imports and its own receipts.
    Switch,
    /// Reports field evidence only on assigned appointment cases.
    Field,
    /// Carrier gateway restricted to its own provisioning orders.
    Carrier,
    /// Consumer portal for one billing account.
    Customer(uuid::Uuid),
    /// Reads the TMF bills of one billing account.
    BillReader(uuid::Uuid),
    /// Reads accepted TMF635 traffic records for one account.
    UsageReader(uuid::Uuid),
}

impl Role {
    /// Parses a configured role name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "finance" => Some(Self::Finance),
            "mediation" => Some(Self::Mediation),
            "charging" => Some(Self::Charging),
            "charging-client" => Some(Self::ChargingClient),
            "reviewer" => Some(Self::Reviewer),
            "reply-delivery" => Some(Self::ReplyDelivery),
            "fault-desk" => Some(Self::FaultDesk),
            "drafter" => Some(Self::Drafter),
            "billing-source" => Some(Self::BillingSource),
            "outage-receipt" => Some(Self::OutageReceipt),
            "booking" => Some(Self::Booking),
            "prepaid-oss" => Some(Self::PrepaidOss),
            "operator" => Some(Self::Operator),
            "integration" => Some(Self::Integration),
            "switch" => Some(Self::Switch),
            "field" => Some(Self::Field),
            "carrier" => Some(Self::Carrier),
            "read" => Some(Self::Read),
            _ => {
                let (role, id) = s.split_once(':')?;
                let account = id.parse().ok()?;
                match role {
                    "proposer" => Some(Self::Proposer(account)),
                    "customer" => Some(Self::Customer(account)),
                    "bill-reader" => Some(Self::BillReader(account)),
                    "usage-reader" => Some(Self::UsageReader(account)),
                    _ => None,
                }
            }
        }
    }

    /// The name, as configured.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposer(_) => "proposer",
            Self::Finance => "finance",
            Self::Mediation => "mediation",
            Self::Charging => "charging",
            Self::ChargingClient => "charging-client",
            Self::Reviewer => "reviewer",
            Self::ReplyDelivery => "reply-delivery",
            Self::FaultDesk => "fault-desk",
            Self::Drafter => "drafter",
            Self::BillingSource => "billing-source",
            Self::OutageReceipt => "outage-receipt",
            Self::Booking => "booking",
            Self::PrepaidOss => "prepaid-oss",
            Self::Operator => "operator",
            Self::Integration => "integration",
            Self::Read => "read",
            Self::Switch => "switch",
            Self::Field => "field",
            Self::Carrier => "carrier",
            Self::UsageReader(_) => "usage-reader",
            Self::Customer(_) => "customer",
            Self::BillReader(_) => "bill-reader",
        }
    }
}

/// One configured key.
#[derive(Clone)]
pub struct Key {
    /// `[a-z][a-z0-9-]{0,31}`: what logs and webhooks name.
    pub name: String,
    /// What it may do.
    pub role: Role,
    /// The bearer secret, at least 16 characters.
    pub secret: String,
    /// The event types it may read (`de.telco.contract.`); empty means all.
    pub scope: crate::filter::Scope,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key")
            .field("name", &self.name)
            .field("role", &self.role)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

/// Who is calling: the key's name, role and scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The key's name (`development` when keys are off).
    pub name: String,
    /// Its role.
    pub role: Role,
    /// The event types it may read; empty means all.
    pub scope: crate::filter::Scope,
}

impl Caller {
    /// The caller when no keys are configured (development only).
    pub fn development() -> Self {
        Self {
            name: "development".into(),
            role: Role::Operator,
            scope: crate::filter::Scope::ALL,
        }
    }

    /// Whether this caller may see an event of `kind`.
    pub fn sees(&self, kind: &str) -> bool {
        self.scope.allows(kind)
    }

    /// Whether this caller manages every webhook, not only its own.
    pub fn is_operator(&self) -> bool {
        self.role == Role::Operator
    }
}

/// The configured keys; none means auth is off (development only).
#[derive(Debug, Clone, Default)]
pub struct Keys(pub Arc<Vec<Key>>);

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

impl Keys {
    /// One operator key, for tests and tools.
    pub fn operator(secret: &str) -> Self {
        Self(Arc::new(vec![Key {
            name: "operator".into(),
            role: Role::Operator,
            secret: secret.into(),
            scope: crate::filter::Scope::ALL,
        }]))
    }

    /// The caller a presented secret belongs to; every key is compared.
    pub fn caller(&self, presented: &str) -> Option<Caller> {
        let mut found = None;
        for k in self.0.iter() {
            if constant_time_eq(k.secret.as_bytes(), presented.as_bytes()) && found.is_none() {
                found = Some(Caller {
                    name: k.name.clone(),
                    role: k.role,
                    scope: k.scope.clone(),
                });
            }
        }
        found
    }

    /// The key named `name`, for a webhook's owner.
    pub fn named(&self, name: &str) -> Option<Caller> {
        self.0.iter().find(|k| k.name == name).map(|k| Caller {
            name: k.name.clone(),
            role: k.role,
            scope: k.scope.clone(),
        })
    }
}

/// The routes only an operator may call, as (method, route).
pub const OPERATOR_ONLY: &[(&str, &str)] = &[
    ("PUT", "/clock"),
    ("POST", "/bills/{id}/credit-note"),
    ("POST", "/carrier-orders"),
    ("PUT", "/mobile-mappings/{id}"),
    ("POST", "/mobile-holds/{id}/retry"),
    ("PUT", "/mobile-holds/{id}/disposition"),
    ("PUT", "/subscriptions/{id}/mobile-meter/coverage"),
    ("POST", "/mobile/roaming-controls"),
    ("POST", "/mobile/roaming-assessments"),
    ("POST", "/appointment-cases"),
    ("POST", "/appointment-cases/{id}/decision"),
    ("POST", "/appointment-cases/{id}/approval"),
    ("POST", "/customers/{id}/erasure"),
];

fn allows_prepaid(role: Role, method: &Method, route: &str) -> bool {
    match (method.as_str(), route) {
        ("GET" | "HEAD", "/prepaid/wallets/{id}" | "/prepaid/wallets/{id}/html") => {
            matches!(role, Role::Customer(_) | Role::Read | Role::Operator)
        }
        ("GET" | "HEAD", "/prepaid/ratings/{id}") => matches!(role, Role::Read | Role::Operator),
        ("POST", "/prepaid/wallets" | "/prepaid/charges") => role == Role::Booking,
        ("PUT", "/prepaid/proposals/{id}/ack") => role == Role::PrepaidOss,
        ("GET" | "HEAD", "/prepaid/proposals") => {
            matches!(role, Role::Operator | Role::PrepaidOss)
        }
        (
            "POST",
            "/prepaid/top-ups"
            | "/prepaid/shortfall-resolutions"
            | "/prepaid/reversals"
            | "/prepaid/caps"
            | "/prepaid/enrollments",
        )
        | ("GET" | "HEAD", "/prepaid/metrics" | "/prepaid/rating-metrics")
        | ("PUT", "/prepaid/wallets/{id}/disputes/{case_id}") => role == Role::Operator,
        _ => false,
    }
}

fn agent_allowed(role: Role, method: &Method, route: &str) -> bool {
    let scoped = matches!(role, Role::Proposer(_) | Role::Customer(_) | Role::Operator);
    match (method.as_str(), route) {
        ("POST", "/agent/mcp" | "/agent/proposals") => {
            matches!(role, Role::Proposer(_) | Role::Operator)
        }
        ("GET" | "HEAD", "/agent/proposals" | "/agent/proposals/{id}") => {
            matches!(role, Role::Reviewer | Role::Operator)
        }
        ("PUT", "/agent/proposals/{id}/decision") => role == Role::Reviewer,
        ("GET" | "HEAD", "/agent/dispatches") | ("PUT", "/agent/dispatches/{id}/ack") => {
            role == Role::ReplyDelivery
        }
        ("POST", "/agent-credits" | "/agent-plan-changes")
        | ("GET" | "HEAD", "/agent-credit-basis/{id}" | "/prepaid/wallets/{id}/agent-evidence") => {
            role == Role::Booking
        }
        (
            "POST",
            "/billing-accounts/{id}/agent-evidence" | "/billing-accounts/{id}/agent-answers",
        )
        | ("GET" | "HEAD", "/billing-accounts/{id}/agent-answers/{answer}") => {
            scoped || role == Role::Read
        }
        ("PUT", "/agent/contacts/{id}") => scoped,
        ("PUT", "/agent/contacts/{id}/outcome") => {
            matches!(role, Role::Customer(_) | Role::Operator)
        }
        ("GET" | "HEAD", "/agent/contact-metrics") => role == Role::Operator,
        _ => false,
    }
}

fn charging_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    let denied = match (method.as_str(), route) {
        (
            "POST",
            "/nchf-convergedcharging/v3/chargingdata"
            | "/nchf-convergedcharging/v3/chargingdata/{id}/update"
            | "/nchf-convergedcharging/v3/chargingdata/{id}/release",
        ) => role != Role::ChargingClient,
        (
            "POST",
            "/prepaid/online-budget" | "/prepaid/online-postings" | "/online-charging/entitlements",
        )
        | ("PUT", "/online-charging/reports/{id}") => role != Role::Charging,
        ("GET" | "HEAD", "/online-charging/reconciliation") => {
            !matches!(role, Role::Charging | Role::Operator)
        }
        ("PUT", "/charging-bindings/{id}") => role != Role::Operator,
        (
            "GET" | "HEAD",
            "/charging-sessions" | "/charging-sessions/{id}" | "/charging-metrics",
        ) => !matches!(role, Role::Operator | Role::Read),
        _ if matches!(role, Role::Charging | Role::ChargingClient) => true,
        _ => return None,
    };
    Some(denied)
}

fn mobile_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    let reading = matches!(*method, Method::GET | Method::HEAD);
    if matches!(
        route,
        "/subscriptions/{id}/mobile-meter" | "/subscriptions/{id}/mobile-meter/html"
    ) {
        return Some(!reading || !matches!(role, Role::Customer(_) | Role::Operator | Role::Read));
    }
    if route == "/subscriptions/{id}/mobile-meter/preference" {
        return Some(method != Method::PUT || !matches!(role, Role::Customer(_) | Role::Operator));
    }
    if matches!(route, "/mobile-warnings" | "/mobile-warnings/{id}/delivery") {
        return Some(!matches!(role, Role::Operator | Role::Integration));
    }
    if matches!(route, "/mobile-holds" | "/mobile-measurements/{id}") {
        return Some(!reading || !matches!(role, Role::Read | Role::Operator));
    }
    if route == "/mobile-batches/{id}" {
        return Some(method != Method::PUT || !matches!(role, Role::Switch | Role::Operator));
    }
    None
}

fn selfcare_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    let allowed = match (method.as_str(), route) {
        (
            "GET" | "HEAD",
            "/selfcare/service"
            | "/selfcare/subscriptions/{id}/outages/{case}"
            | "/selfcare/subscriptions/{id}/outages/{case}/claims/{request}"
            | "/selfcare/billing"
            | "/selfcare/bills/{id}"
            | "/selfcare/bills/{id}/original"
            | "/selfcare/preview",
        )
        | (
            "PUT",
            "/selfcare/bills/{id}/objections/{case_id}"
            | "/selfcare/subscriptions/{id}/outages/{case}/claims/{request}"
            | "/selfcare/mailbox/{id}/read"
            | "/selfcare/subscriptions/{id}/blocks/{request}",
        )
        | ("POST" | "DELETE", "/selfcare/bills/{id}/verification") => {
            matches!(role, Role::Customer(_))
        }
        (
            "GET" | "HEAD",
            "/selfcare/cancellations" | "/selfcare/block-requests" | "/billing-objections",
        )
        | (
            "PUT",
            "/selfcare/subscriptions/{id}/facts/{request}"
            | "/billing-objections/{id}/decision"
            | "/billing-objections/{id}/resolution",
        )
        | ("POST", "/selfcare/cancellations/{id}/decision") => role == Role::Operator,
        (_, path) if path.starts_with("/selfcare/") || path.starts_with("/billing-objections") => {
            false
        }
        _ => return None,
    };
    Some(!allowed)
}

fn voice_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    let allowed = match (method.as_str(), route) {
        ("GET" | "HEAD", "/usage/events") => matches!(role, Role::Read | Role::Operator),
        ("PUT", "/classified-voice-batches/{id}")
        | ("GET" | "HEAD", "/voice-invoice-facts/{id}")
        | ("POST", "/voice-invoice-facts/lookup" | "/voice-invoice-facts/purge") => {
            role == Role::Mediation
        }
        ("GET" | "HEAD", "/invoice-dispatches") => role == Role::Operator,
        ("PUT", "/invoice-dispatches/{id}" | "/evn/preferences/{id}") | ("POST", "/evn/purge") => {
            role == Role::Operator
        }
        ("GET" | "HEAD", "/evn/bills/{id}") => matches!(role, Role::Customer(_)),
        ("PUT", "/voice-batches/{id}") => role == Role::Switch,
        ("GET" | "HEAD", "/voice-batches" | "/voice-batches/{id}") => {
            matches!(role, Role::Switch | Role::Operator | Role::Read)
        }
        _ if role == Role::Mediation => false,
        _ => return None,
    };
    Some(!allowed)
}

fn outage_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    let reading = matches!(*method, Method::GET | Method::HEAD);
    if role == Role::FaultDesk {
        return Some(
            !(*method == Method::PUT && route == "/selfcare/subscriptions/{id}/facts/{request}"),
        );
    }
    if role == Role::BillingSource {
        return Some(
            !reading
                || !matches!(
                    route,
                    "/customers/{id}"
                        | "/billing-accounts/{id}"
                        | "/contracts/{id}"
                        | "/subscriptions/{id}"
                        | "/appointment-cases/{id}/award"
                        | "/outage-cases/{case}/award"
                ),
        );
    }
    if role == Role::OutageReceipt || route == "/outage-credits/{id}" {
        return Some(!(role == Role::OutageReceipt && reading && route == "/outage-credits/{id}"));
    }
    let allowed = match (method.as_str(), route) {
        ("POST", "/outage-credits") => role == Role::Booking,
        ("GET" | "HEAD", "/outage-cases" | "/outage-cases/{case}" | "/outage-claims/{request}")
        | (
            "PUT",
            "/outage-cases/{case}/claims/{request}" | "/outage-cases/{case}/reviews/{revision}",
        )
        | ("POST", "/outage-cases/{case}/approval") => role == Role::Operator,
        (_, path)
            if path.starts_with("/outage-cases")
                || path.starts_with("/outage-credits")
                || path.starts_with("/outage-claims") =>
        {
            false
        }
        _ => return None,
    };
    Some(!allowed)
}

fn finance_policy(role: Role, method: &Method, route: &str) -> Option<bool> {
    if role == Role::Finance
        || route.starts_with("/finance/")
        || route.starts_with("/finance-close/")
    {
        let allowed = matches!(
            (method.as_str(), route),
            (
                "GET" | "HEAD",
                "/finance-close/{period}"
                    | "/finance/exports"
                    | "/finance/exports/preview"
                    | "/finance/exports/{id}"
                    | "/finance/exports/{id}/files/{part}"
            ) | ("PUT", "/finance/exports/{id}")
        );
        return Some(role != Role::Finance || !allowed);
    }
    None
}

/// Whether `role` is refused `method` on `route` (the route template, `/bills/{id}/…`).
pub fn forbidden(role: Role, method: &Method, route: &str) -> bool {
    let reading = matches!(*method, Method::GET | Method::HEAD);
    // Explanations read retained rating facts: the Desk's operator and agentd's reader
    // only. The comparison is the Desk's; the reader drafts from explanations alone.
    if route == "/bills/{id}/explanation" {
        return !(reading && matches!(role, Role::Drafter | Role::Operator));
    }
    if role == Role::Drafter || route == "/bills/{id}/comparison" {
        return !(reading && route == "/bills/{id}/comparison" && role == Role::Operator);
    }
    if let Some(denied) = outage_policy(role, method, route)
        .or_else(|| finance_policy(role, method, route))
        .or_else(|| voice_policy(role, method, route))
        .or_else(|| selfcare_policy(role, method, route))
        .or_else(|| charging_policy(role, method, route))
    {
        return denied;
    }
    if route.starts_with("/agent") || route.contains("/agent-") {
        return !agent_allowed(role, method, route);
    }
    if matches!(
        role,
        Role::Proposer(_) | Role::ReplyDelivery | Role::Reviewer
    ) {
        return true;
    }
    if route.starts_with("/prepaid/") {
        return !allows_prepaid(role, method, route);
    }
    if role == Role::PrepaidOss {
        return true;
    }
    if let Some(denied) = mobile_policy(role, method, route) {
        return denied;
    }
    if matches!(route, "/appointment-cases" | "/appointment-cases/{id}") && reading {
        return role != Role::Operator;
    }
    if matches!(
        route,
        "/appointment-credits/{id}" | "/appointment-cases/{id}/award"
    ) {
        return !reading || !matches!(role, Role::Operator | Role::Read);
    }
    if matches!(route, "/bookings" | "/appointment-credits") {
        return role != Role::Booking || method != Method::POST;
    }
    if role == Role::Booking {
        return !(reading && route == "/receivables/{id}");
    }
    if matches!(route, "/bank-imports" | "/payment-review") {
        return role != Role::Operator;
    }
    if route == "/bill-replays/{reference}" {
        return role != Role::Operator || !reading;
    }
    if route == "/carrier-messages" {
        return role != Role::Carrier || method != Method::POST;
    }
    if route == "/carrier-orders" {
        return !(role == Role::Operator || (role == Role::Carrier && reading));
    }
    match role {
        Role::BillReader(_) => {
            !(reading
                && matches!(
                    route,
                    "/tmf-api/customerBillManagement/v5/customerBill"
                        | "/tmf-api/customerBillManagement/v5/customerBill/{id}"
                ))
        }
        Role::UsageReader(_) => {
            !(reading
                && matches!(
                    route,
                    "/tmf-api/productUsageManagement/v5/productUsage"
                        | "/tmf-api/productUsageManagement/v5/productUsage/{id}"
                ))
        }
        Role::Field => !(method == Method::POST && route == "/appointment-cases/{id}/evidence"),
        Role::Carrier
        | Role::Finance
        | Role::BillingSource
        | Role::Drafter
        | Role::OutageReceipt
        | Role::FaultDesk
        | Role::Switch
        | Role::Mediation
        | Role::Charging
        | Role::ChargingClient
        | Role::Booking
        | Role::PrepaidOss
        | Role::Customer(_)
        | Role::Reviewer
        | Role::ReplyDelivery
        | Role::Proposer(_) => true,
        Role::Operator => false,
        // MCP is a POST protocol over read-only tools.
        Role::Read => !(reading || (method == Method::POST && route.starts_with("/mcp"))),
        Role::Integration => OPERATOR_ONLY
            .iter()
            .any(|(m, r)| method.as_str() == *m && route == *r),
    }
}

/// Middleware (as a route layer): finds the caller, refuses what its role may not do, and
/// puts the [`Caller`] on the request.
pub async fn require_key(State(keys): State<Keys>, mut req: Request, next: Next) -> Response {
    let caller = if keys.0.is_empty() {
        Caller::development()
    } else {
        let presented = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        let Some(caller) = presented.and_then(|p| keys.caller(p)) else {
            let problem = Problem::new(
                StatusCode::UNAUTHORIZED,
                "auth.missing",
                "Gültigen Zugangsschlüssel als Bearer-Token angeben.",
            );
            return ([(header::WWW_AUTHENTICATE, "Bearer")], problem).into_response();
        };
        caller
    };
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| req.uri().path().to_owned(), |m| m.as_str().to_owned());
    if forbidden(caller.role, req.method(), &route) {
        return Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            format!(
                "Der Schlüssel {} mit der Rolle {} ist für {} {route} nicht berechtigt.",
                caller.name,
                caller.role.as_str(),
                req.method()
            ),
        )
        .fix("Zugangsschlüssel mit der erforderlichen Rolle verwenden.")
        .into_response();
    }
    tracing::debug!(caller = %caller.name, role = caller.role.as_str(), %route, "request");
    crate::provenance::authenticate(&caller.name);
    req.extensions_mut().insert(caller);
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        Keys(Arc::new(vec![
            Key {
                name: "desk".into(),
                role: Role::Operator,
                secret: "0123456789abcdef".into(),
                scope: crate::filter::Scope::ALL,
            },
            Key {
                name: "crm".into(),
                role: Role::Integration,
                secret: "fedcba9876543210".into(),
                scope: crate::filter::Scope::of(&["de.telco.contract."]),
            },
        ]))
    }

    #[test]
    fn compares_whole_secrets_and_names_the_caller() {
        let k = keys();
        assert_eq!(
            k.caller("0123456789abcdef").map(|c| c.name),
            Some("desk".into())
        );
        assert_eq!(
            k.caller("fedcba9876543210").map(|c| c.role),
            Some(Role::Integration)
        );
        assert!(k.caller("0123456789abcde").is_none());
        assert!(k.caller("0123456789abcdefX").is_none());
        assert!(k.caller("").is_none());
    }

    #[test]
    fn a_caller_sees_its_scope_only() {
        let crm = keys().named("crm").unwrap();
        assert!(crm.sees("de.telco.contract.ended"));
        assert!(!crm.sees("de.telco.bill.sealed"));
        assert!(Caller::development().sees("de.telco.bill.sealed"));
    }

    #[test]
    fn the_role_table() {
        assert!(!forbidden(Role::Read, &Method::GET, "/bills/{id}"));
        assert!(forbidden(Role::Read, &Method::POST, "/customers"));
        assert!(!forbidden(Role::Read, &Method::POST, "/mcp"));
        assert!(forbidden(Role::Integration, &Method::PUT, "/clock"));
        assert!(forbidden(
            Role::Integration,
            &Method::POST,
            "/bills/{id}/credit-note"
        ));
        assert!(!forbidden(Role::Integration, &Method::POST, "/customers"));
        assert!(!forbidden(Role::Operator, &Method::PUT, "/clock"));
        assert!(forbidden(
            Role::Integration,
            &Method::POST,
            "/customers/{id}/erasure"
        ));
        assert!(!forbidden(
            Role::Operator,
            &Method::POST,
            "/customers/{id}/erasure"
        ));
    }
}

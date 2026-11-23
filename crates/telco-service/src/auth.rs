//! Named keys with a role and event patterns, compared in constant time, never logged.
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
    /// Everything: the Desk, the clock, credit notes.
    Operator,
    /// Reads and the business operations an integration performs; not money, not time.
    Integration,
    /// Reads only (and MCP's read-only tools).
    Read,
}

impl Role {
    /// `operator`, `integration` or `read`.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "operator" => Some(Self::Operator),
            "integration" => Some(Self::Integration),
            "read" => Some(Self::Read),
            _ => None,
        }
    }

    /// The name, as configured.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Integration => "integration",
            Self::Read => "read",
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
    /// The event types it may see (`de.telco.contract.*`); empty means all.
    pub patterns: Vec<String>,
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key")
            .field("name", &self.name)
            .field("role", &self.role)
            .field("patterns", &self.patterns)
            .finish_non_exhaustive()
    }
}

/// Who is calling: the key's name, role and patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The key's name (`development` when keys are off).
    pub name: String,
    /// Its role.
    pub role: Role,
    /// The event types it may see; empty means all.
    pub patterns: Vec<String>,
}

impl Caller {
    /// The caller when no keys are configured (development only).
    pub fn development() -> Self {
        Self {
            name: "development".into(),
            role: Role::Operator,
            patterns: Vec::new(),
        }
    }

    /// Whether this caller may see an event of `kind`.
    pub fn sees(&self, kind: &str) -> bool {
        self.patterns.is_empty() || self.patterns.iter().any(|p| telco_events::matches(p, kind))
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
            patterns: Vec::new(),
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
                    patterns: k.patterns.clone(),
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
            patterns: k.patterns.clone(),
        })
    }
}

/// The routes only an operator may call, as (method, route).
pub const OPERATOR_ONLY: &[(&str, &str)] =
    &[("PUT", "/clock"), ("POST", "/bills/{id}/credit-note")];

/// Whether `role` is refused `method` on `route` (the route template, `/bills/{id}/…`).
pub fn forbidden(role: Role, method: &Method, route: &str) -> bool {
    let reading = matches!(*method, Method::GET | Method::HEAD);
    match role {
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
        match presented.and_then(|p| keys.caller(p)) {
            Some(c) => c,
            None => {
                return Problem::new(
                    StatusCode::UNAUTHORIZED,
                    "auth.missing",
                    "a valid bearer token is required",
                )
                .into_response();
            }
        }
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
                "the key {} has the role {} and may not {} {route}",
                caller.name,
                caller.role.as_str(),
                req.method()
            ),
        )
        .fix("use a key with a role that may, or ask the operator")
        .into_response();
    }
    tracing::debug!(caller = %caller.name, role = caller.role.as_str(), %route, "request");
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
                patterns: vec![],
            },
            Key {
                name: "crm".into(),
                role: Role::Integration,
                secret: "fedcba9876543210".into(),
                patterns: vec!["de.telco.contract.*".into()],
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
    fn a_caller_sees_its_patterns_only() {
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
    }
}

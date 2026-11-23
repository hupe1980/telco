//! The role table covers every route of both services: read reads, integration does
//! everything but move money or time, operator everything.

use axum::http::Method;
use telco_service::auth::{OPERATOR_ONLY, Role, forbidden};

#[test]
fn every_route_of_both_services_has_its_role() {
    let routes: Vec<(&str, &str)> = contractd::api::ROUTES
        .iter()
        .chain(billd::api::ROUTES)
        .copied()
        .collect();
    for (m, r) in &routes {
        let method = Method::from_bytes(m.as_bytes()).unwrap();
        let reading = matches!(*m, "GET" | "HEAD") || (*m == "POST" && r.starts_with("/mcp"));
        assert_eq!(forbidden(Role::Read, &method, r), !reading, "read {m} {r}");
        let money_or_time = OPERATOR_ONLY.contains(&(*m, *r));
        assert_eq!(
            forbidden(Role::Integration, &method, r),
            money_or_time,
            "integration {m} {r}"
        );
        assert!(!forbidden(Role::Operator, &method, r), "operator {m} {r}");
    }
    // No stale entry: every operator-only route exists.
    for op in OPERATOR_ONLY {
        assert!(routes.contains(op), "{op:?} is not a route");
    }
}

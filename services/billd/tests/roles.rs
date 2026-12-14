//! Every authenticated route has an explicit effective policy for all roles.

use axum::http::Method;
use telco_service::auth::{OPERATOR_ONLY, Role, forbidden};

#[test]
fn every_service_route_has_its_role() {
    let routes: Vec<(&str, &str)> = contractd::api::ROUTES
        .iter()
        .chain(billd::api::ROUTES)
        .chain(accountingd::ROUTES)
        .chain(chargingd::ROUTES)
        .copied()
        .collect();
    for (m, r) in &routes {
        let method = Method::from_bytes(m.as_bytes()).unwrap();
        assert_eq!(
            !forbidden(Role::Drafter, &method, r),
            *m == "GET" && *r == "/bills/{id}/explanation"
        );
        if check_outage_roles(r, &method)
            || check_finance_roles(r, &method)
            || check_voice_roles(r, &method)
            || check_selfcare_roles(r, &method)
            || check_charging_roles(m, r, &method)
        {
            continue;
        }
        check_specialist_roles(&method, r);
        check_agent_roles(&method, r);
        if r.starts_with("/agent") || r.contains("/agent-") {
            continue;
        }
        check_general_roles(m, r, &method);
    }
    // No stale entry: every operator-only route exists.
    for op in OPERATOR_ONLY {
        assert!(routes.contains(op), "{op:?} is not a route");
    }
}

fn check_general_roles(m: &str, r: &str, method: &Method) {
    let prepaid = r.starts_with("/prepaid/");
    let wallet = matches!(r, "/prepaid/wallets/{id}" | "/prepaid/wallets/{id}/html");
    let booking = matches!(
        r,
        "/bookings" | "/appointment-credits" | "/prepaid/charges" | "/prepaid/wallets"
    );
    let private_cases = m == "GET" && matches!(r, "/appointment-cases" | "/appointment-cases/{id}");
    let accounting_read = matches!(
        r,
        "/appointment-credits/{id}" | "/appointment-cases/{id}/award"
    );
    let finance = matches!(r, "/bank-imports" | "/payment-review");
    assert_eq!(
        forbidden(Role::Booking, method, r),
        !(booking || r == "/receivables/{id}")
    );
    let meter = r.starts_with("/subscriptions/{id}/mobile-meter") && !r.ends_with("/coverage");
    assert_eq!(
        forbidden(Role::Customer(uuid::Uuid::nil()), method, r),
        !(meter || wallet)
    );

    assert_eq!(
        forbidden(Role::BillReader(uuid::Uuid::nil()), method, r),
        !(r.starts_with("/tmf-api/customerBillManagement/") && m == "GET")
    );
    assert_eq!(
        forbidden(Role::UsageReader(uuid::Uuid::nil()), method, r),
        !(r.starts_with("/tmf-api/productUsageManagement/") && m == "GET")
    );
    let replay = r == "/bill-replays/{reference}";
    let orders = r == "/carrier-orders";
    let messages = r == "/carrier-messages";
    assert_eq!(
        forbidden(Role::Carrier, method, r),
        !((orders && m == "GET") || (messages && m == "POST"))
    );
    let reading = matches!(m, "GET" | "HEAD") || (m == "POST" && r.starts_with("/mcp"));
    assert_eq!(
        forbidden(Role::Read, method, r),
        !reading
            || (prepaid && !wallet && r != "/prepaid/ratings/{id}")
            || r == "/mobile-warnings"
            || orders
            || messages
            || replay
            || booking
            || finance
            || private_cases
            || r == "/bills/{id}/explanation"
            || r == "/bills/{id}/comparison",
        "read {m} {r}"
    );
    let money_or_time = OPERATOR_ONLY.contains(&(m, r));
    assert_eq!(
        forbidden(Role::Integration, method, r),
        prepaid
            || meter
            || matches!(
                r,
                "/mobile-holds" | "/mobile-measurements/{id}" | "/mobile-batches/{id}"
            )
            || money_or_time
            || orders
            || messages
            || replay
            || booking
            || finance
            || private_cases
            || r == "/bills/{id}/explanation"
            || r == "/bills/{id}/comparison"
            || accounting_read,
        "integration {m} {r}"
    );
    assert_eq!(
        forbidden(Role::Operator, method, r),
        messages || booking || r == "/prepaid/proposals/{id}/ack",
        "operator {m} {r}"
    );
}

fn check_outage_roles(path: &str, method: &Method) -> bool {
    assert_eq!(
        !forbidden(Role::FaultDesk, method, path),
        *method == Method::PUT && path == "/selfcare/subscriptions/{id}/facts/{request}"
    );
    let reads = *method == Method::GET;
    let source = matches!(
        path,
        "/customers/{id}"
            | "/billing-accounts/{id}"
            | "/contracts/{id}"
            | "/subscriptions/{id}"
            | "/appointment-cases/{id}/award"
            | "/outage-cases/{case}/award"
    );
    assert_eq!(
        !forbidden(Role::BillingSource, method, path),
        reads && source,
        "{method} {path}"
    );
    assert_eq!(
        !forbidden(Role::OutageReceipt, method, path),
        reads && path == "/outage-credits/{id}"
    );
    if !path.starts_with("/outage-") {
        return false;
    }
    let expected = match path {
        "/outage-credits" => Role::Booking,
        "/outage-credits/{id}" => Role::OutageReceipt,
        "/outage-cases/{case}/award" => Role::BillingSource,
        "/outage-claims/{request}"
        | "/outage-cases"
        | "/outage-cases/{case}"
        | "/outage-cases/{case}/claims/{request}"
        | "/outage-cases/{case}/reviews/{revision}"
        | "/outage-cases/{case}/approval" => Role::Operator,
        _ => panic!("Missing outage role expectation for {path}"),
    };
    let id = uuid::Uuid::nil();
    for role in [
        Role::Operator,
        Role::BillingSource,
        Role::OutageReceipt,
        Role::Booking,
        Role::Reviewer,
        Role::Field,
        Role::Read,
        Role::Integration,
        Role::Customer(id),
        Role::Finance,
        Role::Carrier,
        Role::Switch,
        Role::Mediation,
        Role::Proposer(id),
        Role::ReplyDelivery,
        Role::Charging,
        Role::ChargingClient,
        Role::PrepaidOss,
        Role::BillReader(id),
        Role::UsageReader(id),
    ] {
        assert_eq!(
            !forbidden(role, method, path),
            role == expected,
            "{role:?} {method} {path}"
        );
    }
    true
}

fn check_finance_roles(r: &str, method: &Method) -> bool {
    let finance_route = matches!(
        r,
        "/finance-close/{period}"
            | "/finance/exports"
            | "/finance/exports/preview"
            | "/finance/exports/{id}"
            | "/finance/exports/{id}/files/{part}"
    );
    assert_eq!(
        !forbidden(Role::Finance, method, r),
        finance_route,
        "{method} {r}"
    );
    if finance_route {
        let account = uuid::Uuid::nil();
        for role in [
            Role::Operator,
            Role::Read,
            Role::Integration,
            Role::Mediation,
            Role::Charging,
            Role::ChargingClient,
            Role::Booking,
            Role::ReplyDelivery,
            Role::Reviewer,
            Role::Proposer(account),
            Role::PrepaidOss,
            Role::Field,
            Role::Switch,
            Role::Carrier,
            Role::Customer(account),
            Role::BillReader(account),
            Role::UsageReader(account),
        ] {
            assert!(forbidden(role, method, r), "{role:?} {r}");
        }
        return true;
    }
    false
}

fn check_voice_roles(path: &str, method: &Method) -> bool {
    let mediation = matches!(
        path,
        "/classified-voice-batches/{id}"
            | "/voice-invoice-facts/{id}"
            | "/voice-invoice-facts/lookup"
            | "/voice-invoice-facts/purge"
    );
    let dispatch = matches!(path, "/invoice-dispatches" | "/invoice-dispatches/{id}");
    assert_eq!(!forbidden(Role::Mediation, method, path), mediation);
    if !mediation && !dispatch {
        return false;
    }
    let id = uuid::Uuid::nil();
    for role in [
        Role::Mediation,
        Role::Switch,
        Role::Read,
        Role::Operator,
        Role::Integration,
        Role::Booking,
        Role::Charging,
        Role::ChargingClient,
        Role::Customer(id),
        Role::UsageReader(id),
        Role::BillReader(id),
        Role::PrepaidOss,
        Role::Field,
        Role::Carrier,
        Role::Reviewer,
        Role::ReplyDelivery,
        Role::Proposer(id),
    ] {
        assert_eq!(
            !forbidden(role, method, path),
            (mediation && role == Role::Mediation) || (dispatch && role == Role::Operator),
            "{role:?} {method} {path}"
        );
    }
    true
}

fn check_specialist_roles(method: &Method, route: &str) {
    assert_eq!(
        forbidden(Role::Switch, method, route),
        !matches!(
            (method.as_str(), route),
            ("GET", "/voice-batches" | "/voice-batches/{id}")
                | ("PUT", "/voice-batches/{id}" | "/mobile-batches/{id}")
        )
    );
    assert_eq!(
        forbidden(Role::Field, method, route),
        !matches!(
            (method.as_str(), route),
            ("POST", "/appointment-cases/{id}/evidence")
        )
    );
    let oss = matches!(
        (method.as_str(), route),
        ("GET", "/prepaid/proposals") | ("PUT", "/prepaid/proposals/{id}/ack")
    );
    assert_eq!(forbidden(Role::PrepaidOss, method, route), !oss);
}

fn check_agent_roles(method: &Method, route: &str) {
    let id = uuid::Uuid::nil();
    let draft = Role::Proposer(id);
    let owner = Role::Customer(id);
    let m = method.as_str();
    let grants: &[Role] = match (m, route) {
        ("POST", "/agent/proposals" | "/agent/mcp") => &[draft, Role::Operator],
        ("GET", "/agent/proposals" | "/agent/proposals/{id}") => &[Role::Operator, Role::Reviewer],
        ("PUT", "/agent/proposals/{id}/decision") => &[Role::Reviewer],
        ("GET", "/agent/dispatches") | ("PUT", "/agent/dispatches/{id}/ack") => {
            &[Role::ReplyDelivery]
        }
        ("GET", "/agent-credit-basis/{id}" | "/prepaid/wallets/{id}/agent-evidence")
        | ("POST", "/agent-credits" | "/agent-plan-changes") => &[Role::Booking],
        (
            "POST",
            "/billing-accounts/{id}/agent-evidence" | "/billing-accounts/{id}/agent-answers",
        )
        | ("GET", "/billing-accounts/{id}/agent-answers/{answer}") => {
            &[draft, owner, Role::Operator, Role::Read]
        }
        ("PUT", "/agent/contacts/{id}") => &[draft, owner, Role::Operator],
        ("PUT", "/agent/contacts/{id}/outcome") => &[owner, Role::Operator],
        ("GET", "/agent/contact-metrics") => &[Role::Operator],
        _ => &[],
    };
    for role in [
        draft,
        Role::Reviewer,
        Role::ReplyDelivery,
        owner,
        Role::Operator,
        Role::Read,
        Role::Booking,
        Role::Integration,
        Role::Field,
        Role::Switch,
        Role::Carrier,
        Role::PrepaidOss,
        Role::BillReader(id),
        Role::UsageReader(id),
    ] {
        if route.starts_with("/agent")
            || route.contains("/agent-")
            || matches!(
                role,
                Role::Reviewer | Role::ReplyDelivery | Role::Proposer(_)
            )
        {
            assert_eq!(
                forbidden(role, method, route),
                !grants.contains(&role),
                "{role:?} {method} {route}"
            );
        }
    }
}

fn check_charging_roles(verb: &str, path: &str, method: &Method) -> bool {
    let network = verb == "POST"
        && matches!(
            path,
            "/nchf-convergedcharging/v3/chargingdata"
                | "/nchf-convergedcharging/v3/chargingdata/{id}/update"
                | "/nchf-convergedcharging/v3/chargingdata/{id}/release"
        );
    let service = (verb == "GET" && path == "/online-charging/reconciliation")
        || matches!(
            (verb, path),
            (
                "POST",
                "/online-charging/entitlements"
                    | "/prepaid/online-budget"
                    | "/prepaid/online-postings"
            ) | ("PUT", "/online-charging/reports/{id}")
        );
    let reader = verb == "GET"
        && matches!(
            path,
            "/charging-sessions" | "/charging-sessions/{id}" | "/charging-metrics"
        );
    let operator = reader
        || matches!(
            (verb, path),
            ("GET", "/online-charging/reconciliation") | ("PUT", "/charging-bindings/{id}")
        );
    assert_eq!(
        !forbidden(Role::ChargingClient, method, path),
        network,
        "{verb} {path}"
    );
    assert_eq!(
        !forbidden(Role::Charging, method, path),
        service,
        "{verb} {path}"
    );
    if network || service || operator {
        let account = uuid::Uuid::nil();
        for role in [
            Role::Operator,
            Role::Read,
            Role::Integration,
            Role::Booking,
            Role::PrepaidOss,
            Role::Reviewer,
            Role::ReplyDelivery,
            Role::Switch,
            Role::Field,
            Role::Carrier,
            Role::Customer(account),
            Role::Proposer(account),
            Role::BillReader(account),
            Role::UsageReader(account),
        ] {
            assert_eq!(
                !forbidden(role, method, path),
                (role == Role::Operator && operator) || (role == Role::Read && reader),
                "{role:?} {verb} {path}"
            );
        }
        return true;
    }
    false
}

fn check_selfcare_roles(path: &str, method: &Method) -> bool {
    // Public form and capability routes have dedicated no-credential HTTP tests.
    if path.starts_with("/kuendigen") || path.starts_with("/nachrechnen/") {
        return true;
    }
    if !path.starts_with("/selfcare/") && !path.starts_with("/billing-objections") {
        return false;
    }
    let operator = path.starts_with("/billing-objections")
        || path.starts_with("/selfcare/cancellations")
        || path == "/selfcare/block-requests"
        || path.contains("/facts/");
    let id = uuid::Uuid::nil();
    for role in [
        Role::Operator,
        Role::Read,
        Role::Customer(id),
        Role::Booking,
        Role::Integration,
        Role::Reviewer,
        Role::PrepaidOss,
        Role::ReplyDelivery,
        Role::Switch,
        Role::Field,
        Role::Carrier,
        Role::Charging,
        Role::ChargingClient,
        Role::Proposer(id),
        Role::UsageReader(id),
        Role::BillReader(id),
    ] {
        assert_eq!(
            !forbidden(role, method, path),
            if operator {
                role == Role::Operator
            } else {
                role == Role::Customer(id)
            },
            "{role:?} {method} {path}"
        );
    }
    true
}

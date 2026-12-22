//! Review and deliver real commands over the service boundaries, including lost acknowledgements.
mod common;
use common::{Ctx, TOKEN};
use serde_json::{Value, json};
use time::macros::date;
use uuid::Uuid;

const REVIEWER: &str = "test-reviewer-0123456789";
const COURIER: &str = "test-reply-delivery-0123456789";

async fn call(c: &Ctx, role: &str, verb: &str, path: &str, body: Option<Value>) -> Value {
    let (status, v) = c
        .raw(verb, path, body.map(|j| j.to_string()), Some(role))
        .await;
    assert!(status.is_success(), "{verb} {path} {status} {v}");
    v
}
async fn draft(c: &Ctx, account: &str, contact: Uuid, action: &Value) -> Value {
    let input = json!({"id":Uuid::new_v4(),"account":account,"contact_id":contact,"reason":"Kundenvorgang geprüft","action":action});
    let v = call(c, TOKEN, "POST", "/agent/proposals", Some(input.clone())).await;
    assert_eq!(v["status"], "pending");
    assert_eq!(
        v,
        call(c, TOKEN, "POST", "/agent/proposals", Some(input)).await
    );
    v
}
async fn decision(c: &Ctx, p: &Value, choice: &str) -> Value {
    call(c,REVIEWER,"PUT",&format!("/agent/proposals/{}/decision",p["id"].as_str().unwrap()),Some(json!({"decision":choice,"reason":"Beleg geprüft","consent_reference":"case-approval-25"}))).await
}

#[tokio::test]
async fn reviewed_remedies_reach_their_owners_once() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (account, sub) = c.mobile_subscription().await;
    c.set_today(date!(2026 - 11 - 01)).await;
    let contact = Uuid::new_v4();
    call(
        &c,
        TOKEN,
        "PUT",
        &format!("/agent/contacts/{contact}"),
        Some(json!({"account":account})),
    )
    .await;
    let bills = call(
        &c,
        TOKEN,
        "GET",
        &format!("/billing-accounts/{account}/bills"),
        None,
    )
    .await;
    let bill = bills.as_array().unwrap().last().unwrap()["id"]
        .as_str()
        .unwrap();
    scoped_mcp(&c, &account, contact, bill).await;
    credit(&c, &account, contact, bill).await;
    plan_switch(&c, &account, contact, &sub).await;
    dispute(&c, &account, contact, bill).await;
    c.finish().await;
}

async fn credit(c: &Ctx, account: &str, contact: Uuid, bill: &str) {
    let action = json!({"kind":"credit","bill":bill,"line":0,"amount_cents":100});
    let rejected = draft(c, account, contact, &action).await;
    assert_eq!(decision(c, &rejected, "reject").await["status"], "rejected");
    let a = draft(c, account, contact, &action).await;
    let another = draft(c, account, contact, &action).await;
    let queue = call(c, TOKEN, "GET", "/agent/proposals?pending_only=true", None).await;
    let rows = queue.as_array().unwrap();
    assert!(rows.iter().any(|p| p["id"] == a["id"]));
    assert!(rows.iter().all(|p| p["status"] == "pending"));
    let cursor = rows[0]["id"].as_str().unwrap();
    let next = call(
        c,
        TOKEN,
        "GET",
        &format!("/agent/proposals?pending_only=true&before={cursor}"),
        None,
    )
    .await;
    assert_eq!(next.as_array().unwrap(), &rows[1..]);
    let expired = draft(c, account, contact, &action).await;
    let id = expired["id"].as_str().unwrap();
    sqlx::query("UPDATE agent_proposals SET expires_on=created_on-1 WHERE id=$1")
        .bind(id.parse::<Uuid>().unwrap())
        .execute(&c.owner)
        .await
        .unwrap();
    assert_eq!(
        call(c, TOKEN, "GET", &format!("/agent/proposals/{id}"), None).await["status"],
        "expired"
    );
    let pending = call(c, TOKEN, "GET", "/agent/proposals?pending_only=true", None).await;
    assert!(
        pending
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != expired["id"])
    );
    let history = call(c, TOKEN, "GET", "/agent/proposals", None).await;
    assert!(
        history
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == expired["id"] && p["status"] == "expired")
    );
    let handed = || c.accounts.lines(account, "gutschrift/");
    assert!(handed().is_empty());
    let (first, concurrent) = tokio::join!(decision(c, &a, "approve"), decision(c, &a, "approve"));
    assert!(matches!(
        first["status"].as_str(),
        Some("approved" | "completed")
    ));
    assert!(matches!(
        concurrent["status"].as_str(),
        Some("approved" | "completed")
    ));
    let completed = decision(c, &a, "approve").await;
    assert_eq!(completed["status"], "completed", "{completed}");
    assert_eq!(
        completed["receipt"]["reference"],
        format!("gutschrift/{}", a["id"].as_str().unwrap())
    );
    assert_eq!(decision(c, &another, "approve").await["status"], "stale");
    c.set_today(c.today()).await;
    let after = handed();
    assert_eq!(after.len(), 1, "{after:?}");
    let month = call(c, TOKEN, "GET", &format!("/bills/{bill}"), None).await;
    let line = format!("{}/01", month["number"].as_str().unwrap());
    assert_eq!(after[0]["corrects"], json!(line));
    assert_eq!(after[0]["gross_amount"]["value"], "-1.00", "with VAT");
    // Simulate a crash after the credit was queued: it is the same credit.
    sqlx::query("UPDATE agent_proposals SET status='approved',receipt=NULL WHERE id=$1")
        .bind(a["id"].as_str().unwrap().parse::<Uuid>().unwrap())
        .execute(&c.owner)
        .await
        .unwrap();
    billd::proposals::deliver(&c.billd_state).await.unwrap();
    c.set_today(c.today()).await;
    assert_eq!(after, handed());
}

async fn plan_switch(c: &Ctx, account: &str, contact: Uuid, sub: &str) {
    let switch = json!({"kind":"plan-switch","subscription":sub,"plan":"example-mobile@2026-11/daten-flex","from":"2026-12-01"});
    let rejected = draft(c, account, contact, &switch).await;
    assert_eq!(decision(c, &rejected, "reject").await["status"], "rejected");
    let p = draft(c, account, contact, &switch).await;
    let outdated = draft(c, account, contact, &switch).await;
    let path = format!("/agent/proposals/{}/decision", p["id"].as_str().unwrap());
    let missing = json!({"decision":"approve","reason":"Beleg geprüft"}).to_string();
    assert_eq!(
        c.raw("PUT", &path, Some(missing.clone()), Some(TOKEN))
            .await
            .0,
        403
    );
    assert_eq!(
        c.raw("PUT", &path, Some(missing), Some(REVIEWER)).await.0,
        422
    );
    let done = decision(c, &p, "approve").await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!(done, decision(c, &p, "approve").await);
    let current = call(c, TOKEN, "GET", &format!("/subscriptions/{sub}"), None).await;
    assert!(current.to_string().contains("daten-flex"));
    // The source rejects this even before the projection has caught up.
    assert_eq!(decision(c, &outdated, "approve").await["status"], "stale");
}

async fn dispute(c: &Ctx, account: &str, contact: Uuid, bill: &str) {
    let evidence = call(
        c,
        TOKEN,
        "POST",
        &format!("/billing-accounts/{account}/agent-evidence"),
        Some(json!({"kind":"bill","bill":bill})),
    )
    .await;
    let answer = call(
        c,
        TOKEN,
        "POST",
        &format!("/billing-accounts/{account}/agent-answers"),
        Some(
            json!({"contact_id":contact,"evidence":evidence["id"],"claims":[evidence["facts"][0]]}),
        ),
    )
    .await;
    let reply = json!({"kind":"dispute-answer","answer_id":answer["id"]});
    sqlx::query("UPDATE billing_accounts SET invoice_email='mail@example.test', invoice_email_since=created_on WHERE id=$1")
        .bind(account.parse::<Uuid>().unwrap())
        .execute(&c.contracts_owner)
        .await
        .unwrap();
    let rejected = draft(c, account, contact, &reply).await;
    assert_eq!(decision(c, &rejected, "reject").await["status"], "rejected");
    let p = draft(c, account, contact, &reply).await;
    assert_eq!(decision(c, &p, "approve").await["status"], "approved");
    let ready = call(c, COURIER, "GET", "/agent/dispatches", None).await;
    assert_eq!(ready[0]["answer"]["text"], answer["text"]);
    assert_eq!(ready[0]["recipient"], "mail@example.test");
    let ack = json!({"outcome":"sent","recipient":"mail@example.test","reference":"smtp-123"});
    let ack_path = format!("/agent/dispatches/{}/ack", p["id"].as_str().unwrap());
    let receipt = call(c, COURIER, "PUT", &ack_path, Some(ack.clone())).await;
    assert_eq!(receipt, call(c, COURIER, "PUT", &ack_path, Some(ack)).await);
    assert_eq!(decision(c, &p, "approve").await["status"], "completed");
    let outdated = draft(c, account, contact, &reply).await;
    assert_eq!(
        decision(c, &outdated, "approve").await["status"],
        "approved"
    );
    sqlx::query("UPDATE billing_accounts SET invoice_email='changed@example.test' WHERE id=$1")
        .bind(account.parse::<Uuid>().unwrap())
        .execute(&c.contracts_owner)
        .await
        .unwrap();
    assert_eq!(
        call(c, COURIER, "GET", "/agent/dispatches", None).await,
        json!([])
    );
    assert_eq!(decision(c, &outdated, "approve").await["status"], "stale");
}

async fn scoped_mcp(c: &Ctx, account: &str, contact: Uuid, bill: &str) {
    use axum::{body::Body, http::Request};
    use std::sync::Arc;
    use telco_service::auth::{Key, Keys, Role};
    use tower::ServiceExt;
    let token = "proposer-private-test-4567";
    let keys = Keys(Arc::new(vec![Key {
        name: "agent-one".into(),
        role: Role::Proposer(account.parse().unwrap()),
        secret: token.into(),
        scope: telco_service::filter::Scope::ALL,
    }]));
    let app = billd::router(c.billd_state.clone(), keys, Some(axum::Router::new()));
    let rpc = async |method: &str, params: Value| {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let req = Request::post("/agent/mcp")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("host", "127.0.0.1")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200);
        let bytes = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let listed = rpc("tools/list", json!({})).await;
    let names: std::collections::BTreeSet<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "propose_credit",
            "propose_plan_switch",
            "propose_dispute_answer"
        ]
        .into_iter()
        .collect()
    );
    for (account, allowed) in [
        (account.to_owned(), true),
        (Uuid::new_v4().to_string(), false),
    ] {
        let args = json!({"proposal":{"id":Uuid::new_v4(),"contact_id":contact,"account":account,"reason":"Prüfung"},"bill":bill,"line":0,"amount_cents":1});
        let answer = rpc(
            "tools/call",
            json!({"name":"propose_credit","arguments":args}),
        )
        .await;
        assert_eq!(
            answer["result"]["isError"].as_bool().unwrap_or(false),
            !allowed,
            "{answer}"
        );
        assert!(
            answer
                .to_string()
                .contains(if allowed { "pending" } else { "auth.forbidden" }),
            "{answer}"
        );
    }
}

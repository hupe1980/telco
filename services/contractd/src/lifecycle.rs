//! Role contracts of the contract lifecycle: `product-lifecycle@1` for each state a
//! contract reaches, `order@1` for each state of a signup hand-over. Both are written in
//! the transaction of the fact they report, next to telco's own event of it.
//!
//! The product is the contract: `product.id`, `subject` and `partitionkey` are its id.
//! The order is the hand-over: `client_reference`, `subject` and `partitionkey` are its
//! order reference (telco keeps no other order id). Its items are the hand-over's
//! subscriptions, numbered from 1 in the order sent, each naming the contract as its
//! product. Data holds ids, states, dates and rule ids only.

use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_core::period::iso;
use telco_core::rules;
use telco_service::roles::{self, RoleEvent};
use time::Date;
use uuid::Uuid;

/// The stack's business zone.
const ZONE: &str = "Europe/Berlin";

fn zoned(d: Date) -> Value {
    json!({ "date": iso(d), "zone": ZONE })
}

/// A state of `product-lifecycle@1` that a contract reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    /// The contract was recorded.
    Created,
    /// The contract became effective: concluded, or approved in text form.
    Active,
    /// A termination was received; the contract ends on its effective date.
    PendingTerminate,
    /// The contract ended.
    Terminated,
    /// The contract was voided before it became effective.
    Cancelled,
}

impl Product {
    fn state(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Active => "active",
            Self::PendingTerminate => "pendingTerminate",
            Self::Terminated => "terminated",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Emits `product-lifecycle@1` for `contract` reaching `state`, effective `effective`.
/// `rule` is the legal rule that decided it, when one did.
pub async fn product(
    conn: &mut PgConnection,
    today: Date,
    contract: Uuid,
    state: Product,
    effective: Date,
    rule: Option<&str>,
) -> Result<(), sqlx::Error> {
    // Inside the signup call the contract's order reference is not written yet; the
    // transaction names it (`telco.orderref`).
    let (account, reference, terminated, basis): (Uuid, Option<String>, bool, Option<String>) =
        sqlx::query_as(
            "SELECT billing_account_id,
                    COALESCE(order_reference, NULLIF(current_setting('telco.orderref', true), '')),
                    termination_received_on IS NOT NULL, termination_basis
             FROM contracts WHERE id = $1",
        )
        .bind(contract)
        .fetch_one(&mut *conn)
        .await?;
    let previous = match state {
        Product::Created => None,
        Product::Active | Product::Cancelled => Some("created"),
        Product::Terminated if terminated => Some("pendingTerminate"),
        Product::PendingTerminate | Product::Terminated => Some("active"),
    };
    let mut data = json!({
        "profile": "product-lifecycle@1",
        "contract": format!("telco:contract/{contract}"),
        "product": { "id": contract.to_string(), "account": account.to_string() },
        "state": state.state(),
        "effective": zoned(effective),
        "sector": "telco",
    });
    if let Some(r) = reference {
        data["client_reference"] = json!(r);
    }
    if let Some(p) = previous {
        data["previous_state"] = json!(p);
    }
    let mut own = serde_json::Map::new();
    if state == Product::PendingTerminate {
        // contractd records the customer's terminations only.
        data["reason"] = json!({ "code": "terminated-by-customer" });
        if let Some(b) = basis {
            own.insert("basis".into(), json!(b));
        }
    }
    if let Some(r) = rule {
        own.insert("rule".into(), json!(r));
    }
    if !own.is_empty() {
        data["extensions"] = json!({ "de.telco": own });
    }
    roles::emit(
        conn,
        RoleEvent {
            role: roles::PRODUCT_STATE,
            subject: Some(contract.to_string()),
            partitionkey: Some(contract.to_string()),
            data,
            business_date: today,
        },
    )
    .await?;
    Ok(())
}

/// Emits `order@1` for the hand-over that made `contract`, when its state or an item's
/// changed since the last one: `acknowledged` once the hand-over is taken (and the
/// contract awaits approval), `inProgress` while a subscription waits for activation,
/// then `completed`, `partial` or `failed` as the subscriptions are activated or voided;
/// `cancelled` when the contract is voided. A contract not made by a hand-over has none.
pub async fn order(
    conn: &mut PgConnection,
    today: Date,
    contract: Uuid,
) -> Result<(), sqlx::Error> {
    let row: Option<(String, String, Value)> = sqlx::query_as(
        "SELECT c.state, s.order_reference, s.answer FROM contracts c
         JOIN signups s ON s.order_reference = c.order_reference
         WHERE c.id = $1 FOR UPDATE OF c",
    )
    .bind(contract)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((state, reference, answer)) = row else {
        return Ok(());
    };
    let ids: Vec<Uuid> = answer["subscriptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["id"].as_str()?.parse().ok())
        .collect();
    let rows: Vec<(Uuid, String, Option<Date>, bool)> = sqlx::query_as(
        "SELECT s.id, s.state, s.active_from,
                EXISTS (SELECT 1 FROM carrier_orders o WHERE o.subscription = s.id AND o.cancelled_on IS NOT NULL)
         FROM subscriptions s WHERE s.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let last: Option<Value> = sqlx::query_scalar(
        "SELECT data FROM events WHERE type = $1 AND subject = $2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(roles::ORDER_CHANGED)
    .bind(&reference)
    .fetch_optional(&mut *conn)
    .await?;
    let subs: Vec<Sub> = ids
        .iter()
        .filter_map(|id| rows.iter().find(|r| r.0 == *id))
        .map(|(_, s, from, cancelled)| Sub {
            state: s.clone(),
            active_from: *from,
            carrier_cancelled: *cancelled,
        })
        .collect();
    let mut docs = Vec::new();
    if last.is_none() {
        docs.push(document(
            &reference,
            contract,
            &ids,
            "awaiting_approval",
            &subs,
        ));
    }
    docs.push(document(&reference, contract, &ids, &state, &subs));
    let mut last = last;
    for data in docs {
        if last.as_ref() == Some(&data) {
            continue;
        }
        roles::emit(
            &mut *conn,
            RoleEvent {
                role: roles::ORDER_STATE,
                subject: Some(reference.clone()),
                partitionkey: Some(reference.clone()),
                data: data.clone(),
                business_date: today,
            },
        )
        .await?;
        last = Some(data);
    }
    Ok(())
}

/// A hand-over's subscription, as the order reports it.
struct Sub {
    state: String,
    active_from: Option<Date>,
    carrier_cancelled: bool,
}

/// The `order@1` document for a contract in `contract_state` with `subs`.
fn document(
    reference: &str,
    contract: Uuid,
    ids: &[Uuid],
    contract_state: &str,
    subs: &[Sub],
) -> Value {
    let reason =
        |carrier: bool| json!({ "code": if carrier { "market.rejected" } else { "other" } });
    let items: Vec<Value> = subs
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut item = json!({
                "id": (i + 1).to_string(),
                "action": "add",
                "product": { "id": contract.to_string() },
            });
            let state = match (contract_state, s.state.as_str()) {
                ("awaiting_approval", _) => "acknowledged",
                ("voided", _) => "cancelled",
                (_, "ordered") => "inProgress",
                (_, "voided") => {
                    item["reason"] = reason(s.carrier_cancelled);
                    "failed"
                }
                _ => {
                    if let Some(on) = s.active_from {
                        item["effective"] = zoned(on);
                    }
                    "completed"
                }
            };
            item["state"] = json!(state);
            item
        })
        .collect();
    let states: Vec<&str> = items.iter().filter_map(|i| i["state"].as_str()).collect();
    let all = |s: &str| !states.is_empty() && states.iter().all(|x| *x == s);
    let failed: Vec<&Sub> = subs
        .iter()
        .zip(&states)
        .filter(|(_, s)| **s == "failed")
        .map(|(s, _)| s)
        .collect();
    let mut data = json!({
        "profile": "order@1",
        "client_reference": reference,
    });
    let state = if contract_state == "awaiting_approval" {
        "acknowledged"
    } else if contract_state == "voided" {
        data["reason"] = json!({ "code": "other" });
        data["extensions"] = json!({ "de.telco": { "rule": rules::TKG_54_3_APPROVAL.id } });
        "cancelled"
    } else if states.contains(&"inProgress") {
        "inProgress"
    } else if all("completed") {
        "completed"
    } else {
        data["reason"] = reason(!failed.is_empty() && failed.iter().all(|s| s.carrier_cancelled));
        if all("failed") { "failed" } else { "partial" }
    };
    data["state"] = json!(state);
    if !items.is_empty() {
        data["items"] = Value::Array(items);
    }
    let own = data["extensions"]["de.telco"].clone();
    let mut own = own.as_object().cloned().unwrap_or_default();
    own.insert(
        "subscriptions".into(),
        json!(ids.iter().map(Uuid::to_string).collect::<Vec<_>>()),
    );
    data["extensions"] = json!({ "de.telco": own });
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn sub(state: &str, cancelled: bool) -> Sub {
        Sub {
            state: state.into(),
            active_from: (state == "active").then_some(date!(2026 - 12 - 01)),
            carrier_cancelled: cancelled,
        }
    }

    #[test]
    fn the_order_follows_its_subscriptions() {
        let k = Uuid::nil();
        let ids = [Uuid::nil(), Uuid::max()];
        let d = |c: &str, s: &[Sub]| document("ORD-1", k, &ids, c, s);
        let state = |v: Value| v["state"].as_str().unwrap().to_owned();
        assert_eq!(
            state(d("awaiting_approval", &[sub("ordered", false)])),
            "acknowledged"
        );
        assert_eq!(
            state(d(
                "effective",
                &[sub("ordered", false), sub("active", false)]
            )),
            "inProgress"
        );
        assert_eq!(
            state(d(
                "effective",
                &[sub("active", false), sub("terminating", false)]
            )),
            "completed"
        );
        let failed = d("effective", &[sub("voided", true), sub("voided", true)]);
        assert_eq!(
            (state(failed.clone()), failed["reason"]["code"].clone()),
            ("failed".into(), json!("market.rejected"))
        );
        let partial = d("effective", &[sub("active", false), sub("voided", false)]);
        assert_eq!(
            (state(partial.clone()), partial["reason"]["code"].clone()),
            ("partial".into(), json!("other"))
        );
        let cancelled = d("voided", &[sub("voided", false)]);
        assert_eq!(state(cancelled.clone()), "cancelled");
        assert_eq!(cancelled["items"][0]["state"], "cancelled");
        let done = d("effective", &[sub("active", false)]);
        assert_eq!(
            done["items"][0]["effective"],
            json!({ "date": "2026-12-01", "zone": ZONE })
        );
    }
}

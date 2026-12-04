//! Evidence from the serving network's online data-spending controller.
//! A final-record feed cannot stop a session. A source without a commissioned
//! controller remains held even if it submits plausible receipt values.
use axum::{Extension, Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_core::period::date_str;
use telco_service::{auth::Caller, extract::Body, problem::Problem};
use time::Date;
use uuid::Uuid;

use super::{Classification, NetworkContext, PolicyHold};
use crate::AppState;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    alert: Uuid,
    cutoff: Uuid,
    continuation: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Commission {
    id: Uuid,
    source: String,
    book: String,
    book_hash: String,
    plan: String,
    #[serde(with = "date_str")]
    valid_from: Date,
    #[serde(with = "date_str")]
    valid_through: Date,
    tests: Witness,
}

pub(crate) async fn provision(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Body(c): Body<Commission>,
) -> Result<Json<Value>, Problem> {
    if !caller.is_operator() {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Nur der Betreiber kann den Netznachweis bestätigen.",
        ));
    }
    let t = &c.tests;
    let valid_tests = [t.alert, t.cutoff, t.continuation]
        .iter()
        .all(|id| !id.is_nil())
        && t.alert != t.cutoff
        && t.alert != t.continuation
        && t.cutoff != t.continuation;
    if c.source.is_empty()
        || c.source.len() > 128
        || !c
            .source
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || c.id.is_nil()
        || c.valid_through < c.valid_from
        || s.books
            .get(&c.book)
            .is_none_or(|b| b.hash() != c.book_hash || b.plan(&c.plan).is_none())
        || !valid_tests
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Netznachweis, Tarifstand, Quelle oder Gültigkeitszeitraum ungültig.",
        ));
    }
    // Exact retries remain valid after the start date; only new proof must
    // predate the first service day it covers.
    let tests = json!(c.tests);
    let today = s.today();
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    if c.valid_from >= today {
        sqlx::query("INSERT INTO mobile_roaming_controls(id,source,valid_from,valid_through,tests,approved_by,approved_on,book_hash,plan) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(id) DO NOTHING")
            .bind(c.id).bind(&c.source).bind(c.valid_from).bind(c.valid_through)
            .bind(&tests).bind(&caller.name).bind(today).bind(&c.book_hash).bind(&c.plan).execute(&mut *tx).await?;
    }
    let matches: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mobile_roaming_controls WHERE id=$1 AND source=$2 AND valid_from=$3 AND valid_through=$4 AND tests=$5 AND approved_by=$6 AND book_hash=$7 AND plan=$8)")
        .bind(c.id).bind(&c.source).bind(c.valid_from).bind(c.valid_through)
        .bind(&tests).bind(&caller.name).bind(&c.book_hash).bind(&c.plan).fetch_one(&mut *tx).await?;
    if !matches {
        return Err(Problem::conflict(
            "mobile.roaming-control",
            "Der Netznachweis wurde geändert oder rückwirkend beantragt.",
        ));
    }
    tx.commit().await?;
    Ok(Json(
        json!({"id":c.id,"source":c.source,"rule":telco_core::rules::EU_ROAMING_SPEND.id}),
    ))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    id: Uuid,
    control_id: Uuid,
    // Accumulated spend for the subscription's calendar billing month, rounded
    // up to cents by the network. No session or location identifier is needed.
    spent_net_cents: u64,
    warning: Option<Uuid>,
    cutoff_notice: Option<Uuid>,
    continuation: Option<Consent>,
    additional_notice: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    receipt: Uuid,
    through_net_cents: u64,
}

impl Receipt {
    fn valid(&self) -> bool {
        let delivered = |v: Option<Uuid>| v.is_some_and(|id| !id.is_nil());
        !self.id.is_nil()
            && !self.control_id.is_nil()
            && (self.spent_net_cents < 4_000 || delivered(self.warning))
            && (self.spent_net_cents < 5_000 || delivered(self.cutoff_notice))
            && (self.spent_net_cents <= 5_000
                || self.continuation.as_ref().is_some_and(|c| {
                    !c.receipt.is_nil() && self.spent_net_cents <= c.through_net_cents
                }))
            && (self.spent_net_cents <= 10_000 || delivered(self.additional_notice))
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn control(
    db: &mut PgConnection,
    source: &str,
    subscription: Uuid,
    record: &str,
    day: Date,
    network: &NetworkContext,
    class: &Classification,
    unit: &str,
    plan: &str,
    book_hash: &str,
) -> Result<Result<(), PolicyHold>, sqlx::Error> {
    if class.zone != "regulated-roaming" || unit != "bytes" {
        return Ok(Ok(()));
    }
    let Some(proof) = &network.spend_control else {
        return Ok(Err(PolicyHold("roaming.network-proof")));
    };
    if !proof.valid() {
        return Ok(Err(PolicyHold("roaming.spend-limit")));
    }
    let evidence = json!(proof);
    let enabled: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mobile_roaming_controls WHERE id=$1 AND source=$2 AND $3 BETWEEN valid_from AND valid_through AND plan=$4 AND book_hash=$5)")
        .bind(proof.control_id).bind(source).bind(day).bind(plan).bind(book_hash).fetch_one(&mut *db).await?;
    if !enabled {
        return Ok(Err(PolicyHold("roaming.network-proof")));
    }
    sqlx::query("INSERT INTO mobile_roaming_spend_receipts(source,receipt,control_id,subscription_id,record_id,used_on,evidence) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(source,receipt) DO NOTHING")
        .bind(source).bind(proof.id).bind(proof.control_id).bind(subscription).bind(record).bind(day).bind(&evidence).execute(&mut *db).await?;
    let matches: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mobile_roaming_spend_receipts WHERE source=$1 AND receipt=$2 AND subscription_id=$3 AND record_id=$4 AND used_on=$5 AND evidence=$6)")
        .bind(source).bind(proof.id).bind(subscription).bind(record).bind(day).bind(evidence).fetch_one(&mut *db).await?;
    Ok(if matches {
        Ok(())
    } else {
        Err(PolicyHold("roaming.receipt-conflict"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_net_spend_requires_delivered_notices_and_explicit_continuation() {
        let mut r = Receipt {
            id: Uuid::new_v4(),
            control_id: Uuid::new_v4(),
            spent_net_cents: 3_999,
            warning: None,
            cutoff_notice: None,
            continuation: None,
            additional_notice: None,
        };
        assert!(r.valid());
        r.spent_net_cents = 4_000;
        assert!(!r.valid());
        r.warning = Some(Uuid::new_v4());
        assert!(r.valid());
        r.spent_net_cents = 5_000;
        assert!(!r.valid());
        r.cutoff_notice = Some(Uuid::new_v4());
        assert!(r.valid());
        r.spent_net_cents += 1;
        assert!(!r.valid());
        r.continuation = Some(Consent {
            receipt: Uuid::new_v4(),
            through_net_cents: 20_000,
        });
        r.spent_net_cents = 10_000;
        assert!(r.valid());
        r.spent_net_cents += 1;
        assert!(!r.valid());
        r.additional_notice = Some(Uuid::new_v4());
        assert!(r.valid());
        r.spent_net_cents = 20_001;
        assert!(!r.valid());
    }
}

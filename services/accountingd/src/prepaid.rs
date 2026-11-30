//! Closed-loop EUR credit. Each command and its journal outbox entry commit together.
pub(super) mod online;

use axum::{Extension, Json, extract::State};
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use telco_service::{
    auth::{Caller, Role},
    clock::wall_time,
    extract::{Body, Id},
    finance::{Draft, Leg, Posting},
    problem::Problem,
};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use super::{App, flush, locked, prepaid_control};

const LIABILITY: &str = "Liabilities:Prepaid";
const EXPOSURE: &str = "Expenses:PrepaidExcess";
const USAGE: &str = "Income:PrepaidUsage";

fn invalid() -> Problem {
    Problem::invalid("prepaid.invalid", "Prepaid-Auftrag oder Betrag ungültig.")
}
fn conflict() -> Problem {
    Problem::conflict(
        "prepaid.conflict",
        "Abweichender Auftrag oder unpassender Zahlungsnachweis.",
    )
}
pub(super) fn missing() -> Problem {
    Problem::new(
        axum::http::StatusCode::NOT_FOUND,
        "prepaid.not-found",
        "Kein passendes Prepaid-Konto vorhanden.",
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Enrollment {
    account: Uuid,
    subscriptions: Vec<Uuid>,
    cap_cents: i64,
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
}
pub(super) async fn enroll(
    State(s): State<App>,
    Body(mut cmd): Body<Enrollment>,
) -> Result<Json<Value>, Problem> {
    cmd.subscriptions.sort_unstable();
    if cmd.subscriptions.len() > 100
        || cmd.subscriptions.is_empty()
        || cmd.subscriptions.windows(2).any(|p| p[0] == p[1])
        || cmd.cap_cents < 0
        || cmd.date > s.today()
    {
        return Err(invalid());
    }
    let mut tx = locked(&s.pool).await?;
    let input = json!(cmd);
    let existing: Option<Value> =
        sqlx::query_scalar("SELECT enrollment FROM prepaid_wallets WHERE account=$1")
            .bind(cmd.account)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(existing) = existing {
        if existing != input {
            return Err(conflict());
        }
    } else {
        let overlaps: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM prepaid_wallets WHERE subscriptions && $1)",
        )
        .bind(&cmd.subscriptions)
        .fetch_one(&mut *tx)
        .await?;
        if overlaps {
            return Err(conflict());
        }
        let seq: i64 = sqlx::query_scalar("SELECT nextval('prepaid_rf_seq')")
            .fetch_one(&mut *tx)
            .await?;
        let rf = telco_core::document::rf_reference(&format!("PW{seq}"))?;
        sqlx::query("INSERT INTO prepaid_wallets(account,subscriptions,rf,cap_cents,enrolled_on,enrollment) VALUES($1,$2,$3,$4,$5,$6)")
            .bind(cmd.account)
        .bind(&cmd.subscriptions)
        .bind(rf)
        .bind(cmd.cap_cents)
        .bind(cmd.date)
        .bind(input)
        .execute(&mut *tx).await?;
        prepaid_control::reconcile(&mut tx, cmd.account, s.today()).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"account":cmd.account})))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Funding {
    account: Uuid,
    receipt: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reversal {
    account: Uuid,
    receipt: String,
    reason: String,
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeLimit {
    id: Uuid,
    account: Uuid,
    cap_cents: i64,
    reason: String,
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Charge {
    account: Uuid,
    subscription: Uuid,
    revision: i64,
    rated_cents: i64,
    evidence: Uuid,
    #[serde(with = "telco_core::period::date_str")]
    month: Date,
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
}
#[derive(sqlx::FromRow)]
struct Wallet {
    account: Uuid,
    subscriptions: Vec<Uuid>,
    cap_cents: i64,
    available_cents: i64,
    shortfall_cents: i64,
    shortfall_review: Option<Uuid>,
    enrolled_on: Date,
    rf: String,
}
async fn wallet(c: &mut PgConnection, account: Uuid) -> Result<Wallet, Problem> {
    sqlx::query_as(
        "SELECT account,subscriptions,cap_cents,available_cents,shortfall_cents,shortfall_review,
                enrolled_on,rf FROM prepaid_wallets WHERE account=$1",
    )
    .bind(account)
    .fetch_optional(c)
    .await?
    .ok_or_else(missing)
}
pub(super) async fn get(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Id(account): Id,
) -> Result<Json<Value>, Problem> {
    if matches!(caller.role,Role::Customer(id) if id!=account) {
        return Err(missing());
    }
    let mut tx = s.pool.begin().await?;
    let today = s.today();
    prepaid_control::refresh_wallet(&mut tx, account, today)
        .await
        .map_err(|problem| {
            if problem.code() == "not-found" {
                missing()
            } else {
                problem
            }
        })?;
    let w = wallet(&mut tx, account).await?;
    let month = today.replace_day(1).map_err(|_| invalid())?;
    let (spent, cap) = sqlx::query_as::<_, (i64, i64)>(
        "SELECT spent_cents,cap_cents FROM prepaid_months WHERE account=$1 AND month=$2",
    )
    .bind(account)
    .bind(month)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or((0, w.cap_cents));
    let (reserved, _) = online::reserved(&mut tx, account, month).await?;
    let movements: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
             'kind', m.kind, 'date', m.business_date, 'delta_cents', m.delta_cents,
             'service_month', m.input->>'month', 'exposure_cents', m.exposure_cents,
             'journal', p.draft->>'reference', 'recorded_at', m.recorded_at
         ) || CASE WHEN $2 THEN jsonb_build_object(
             'input', m.input, 'result', m.result, 'actor', m.actor
         ) ELSE '{}'::jsonb END
         || CASE WHEN $3 AND m.kind='charge' THEN jsonb_build_object(
             'rating_evidence', m.input->>'evidence'
         ) ELSE '{}'::jsonb END
         FROM prepaid_movements m LEFT JOIN postings p ON p.seq=m.posting AND p.journal_entry IS NOT NULL
         WHERE m.account=$1 ORDER BY m.seq DESC LIMIT 100",
    )
    .bind(account)
    .bind(caller.role == Role::Operator)
    .bind(matches!(caller.role, Role::Operator | Role::Read))
    .fetch_all(&mut *tx)
    .await?;
    let last_rated: Option<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(recorded_at) FROM prepaid_movements
         WHERE account=$1 AND kind='charge' ORDER BY seq DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?;
    let restriction = prepaid_control::status(&mut tx, account).await?;
    let last = movements.first().and_then(|row| row.get("recorded_at"));
    let mut result = json!({
        "business_date": today.to_string(),
        "account": account,
        "available_cents": w.available_cents - reserved,
        "reserved_cents": reserved,
        "balance_cents": w.available_cents,
        "cap_cents": cap,
        "spent_cents": spent,
        "shortfall_cents": w.shortfall_cents,
        "subscriptions": w.subscriptions,
        "rf": w.rf,
        "restriction": restriction,
        "movements": movements,
        "enrolled_on": w.enrolled_on.to_string(),
        "last_rated_at": last_rated,
        "last_processed_at": last
    });
    if caller.role == Role::Operator {
        result["shortfall_review"] = json!(w.shortfall_review);
    }
    tx.commit().await?;
    Ok(Json(result))
}

struct Movement {
    kind: &'static str,
    key: String,
    account: Uuid,
    input: Value,
    date: Date,
    received_at: OffsetDateTime,
    delta: i64,
    exposure: i64,
    postings: Vec<Posting>,
    reference: String,
}
impl Movement {
    fn new(kind: &'static str, key: String, account: Uuid, input: Value, date: Date) -> Self {
        Self {
            kind,
            key,
            account,
            input,
            date,
            received_at: wall_time(),
            delta: 0,
            exposure: 0,
            postings: Vec::new(),
            reference: format!("PW-{}", Uuid::now_v7()),
        }
    }
    async fn replay(&self, c: &mut PgConnection) -> Result<Option<Value>, Problem> {
        let row: Option<(Value, Value)> =
            sqlx::query_as("SELECT input,result FROM prepaid_movements WHERE key=$1")
                .bind(&self.key)
                .fetch_optional(c)
                .await?;
        match row {
            Some((input, result)) if input == self.input => Ok(Some(result)),
            Some(_) if self.kind == "online" => Err(online::conflict()),
            Some(_) => Err(conflict()),
            None => Ok(None),
        }
    }
    fn transfer(&mut self, debit: &str, credit: &str, cents: i64) {
        if cents == 0 {
            return;
        }
        let (dr, cr) = if cents > 0 {
            (debit, credit)
        } else {
            (credit, debit)
        };
        let amount = format!("{:.2}", rust_decimal::Decimal::new(cents, 2).abs());
        self.postings.push(Posting {
            account: dr.into(),
            side: Leg::Debit,
            amount: amount.clone(),
        });
        self.postings.push(Posting {
            account: cr.into(),
            side: Leg::Credit,
            amount,
        });
    }
    async fn record(
        self,
        c: &mut PgConnection,
        caller: &Caller,
        today: Date,
        result: &Value,
    ) -> Result<(), Problem> {
        let posting = if self.postings.is_empty() {
            None
        } else {
            let reference = self.reference;
            let draft = Draft {
                key: reference.clone(),
                date: self.date,
                kind: format!("prepaid-{}", self.kind),
                reference,
                sha256: String::new(),
                postings: self.postings,
            };
            Some(
                sqlx::query_scalar::<_, i64>(
                    "INSERT INTO postings(draft) VALUES($1) RETURNING seq",
                )
                .bind(sqlx::types::Json(draft))
                .fetch_one(&mut *c)
                .await?,
            )
        };
        sqlx::query(
            "UPDATE prepaid_wallets SET available_cents=available_cents+$2 WHERE account=$1",
        )
        .bind(self.account)
        .bind(self.delta)
        .execute(&mut *c)
        .await?;
        prepaid_control::reconcile(c, self.account, today).await?;
        sqlx::query(
            "INSERT INTO prepaid_movements(
                 key,account,kind,input,result,business_date,actor,received_at,recorded_at,
                 delta_cents,exposure_cents,posting)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
        )
        .bind(self.key)
        .bind(self.account)
        .bind(self.kind)
        .bind(self.input)
        .bind(result)
        .bind(self.date)
        .bind(&caller.name)
        .bind(self.received_at)
        .bind(wall_time())
        .bind(self.delta)
        .bind(self.exposure)
        .bind(posting)
        .execute(&mut *c)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .is_some_and(|db| db.constraint() == Some("prepaid_charge_evidence"))
            {
                conflict()
            } else {
                Problem::from(error)
            }
        })?;
        Ok(())
    }
}

async fn finish(
    s: &App,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    result: Value,
) -> Result<Json<Value>, Problem> {
    tx.commit().await?;
    flush(s).await?;
    Ok(Json(result))
}

pub(super) async fn fund(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(cmd): Body<Funding>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let mut m = Movement::new(
        "fund",
        format!("fund:{}", cmd.receipt),
        cmd.account,
        json!(cmd),
        today,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = m.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    let w = wallet(&mut tx, cmd.account).await?;
    let amount: rust_decimal::Decimal = sqlx::query_scalar(
        "SELECT amount FROM receipts
         WHERE id=$1 AND rf=$2 AND reason='prepaid-reference' AND invoice IS NULL
           AND booked_on BETWEEN $3 AND $4",
    )
    .bind(&cmd.receipt)
    .bind(w.rf)
    .bind(w.enrolled_on)
    .bind(today)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(conflict)?;
    let cents = (amount * rust_decimal::Decimal::ONE_HUNDRED)
        .to_i64()
        .ok_or_else(invalid)?;
    w.available_cents.checked_add(cents).ok_or_else(invalid)?;
    m.delta = cents;
    m.transfer("Liabilities:Unapplied", LIABILITY, cents);
    let result = json!({"receipt":cmd.receipt,"funded_cents":cents});
    m.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}
pub(super) async fn reverse(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(cmd): Body<Reversal>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let mut m = Movement::new(
        "reversal",
        format!("reverse:{}", cmd.receipt),
        cmd.account,
        json!(cmd),
        cmd.date,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = m.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    if cmd.date != today || cmd.reason.trim().is_empty() || cmd.reason.len() > 500 {
        return Err(invalid());
    }
    let w = wallet(&mut tx, cmd.account).await?;
    let original: i64 =
        sqlx::query_scalar("SELECT delta_cents FROM prepaid_movements WHERE account=$1 AND key=$2")
            .bind(cmd.account)
            .bind(format!("fund:{}", cmd.receipt))
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(conflict)?;
    let covered = original.min(w.available_cents);
    let (held, _) = online::reserved(&mut tx, cmd.account, today).await?;
    if covered > w.available_cents - held {
        return Err(online::insufficient());
    }
    let shortfall = original - covered;
    w.shortfall_cents
        .checked_add(shortfall)
        .ok_or_else(invalid)?;
    sqlx::query("UPDATE prepaid_wallets SET shortfall_cents=shortfall_cents+$2,shortfall_review=$3 WHERE account=$1 AND $2>0")
        .bind(cmd.account)
        .bind(shortfall)
        .bind(Uuid::now_v7())
        .execute(&mut *tx)
        .await?;
    m.delta = -covered;
    m.transfer(LIABILITY, "Assets:Bank", covered);
    m.transfer("Expenses:PrepaidChargeback", "Assets:Bank", shortfall);
    let result =
        json!({"receipt":cmd.receipt,"reversed_cents":original,"shortfall_cents":shortfall});
    m.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolution {
    account: Uuid,
    id: Uuid,
    shortfall_cents: i64,
    reason: String,
    #[serde(with = "telco_core::period::date_str")]
    date: Date,
}

pub(super) async fn resolve(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(cmd): Body<Resolution>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let m = Movement::new(
        "resolution",
        format!("resolution:{}", cmd.id),
        cmd.account,
        json!(cmd),
        cmd.date,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = m.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    if cmd.date != today
        || cmd.shortfall_cents <= 0
        || cmd.reason.trim().is_empty()
        || cmd.reason.len() > 500
    {
        return Err(invalid());
    }
    let updated = sqlx::query(
        "UPDATE prepaid_wallets SET shortfall_cents=0,shortfall_review=NULL
         WHERE account=$1 AND shortfall_review=$2 AND shortfall_cents=$3",
    )
    .bind(cmd.account)
    .bind(cmd.id)
    .bind(cmd.shortfall_cents)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(conflict());
    }
    // The reversal already recognized the loss. Finance releases only the review hold.
    let result = json!({"review":cmd.id,"resolved_cents":cmd.shortfall_cents});
    m.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}

async fn period(c: &mut PgConnection, w: &Wallet, month: Date) -> Result<(i64, i64), Problem> {
    // The first late record in a past month uses the cap in force in that month.
    sqlx::query(
        "INSERT INTO prepaid_months(account,month,cap_cents)
         SELECT account,$2,COALESCE((
             SELECT (input->>'cap_cents')::bigint FROM prepaid_movements
             WHERE account=$1 AND kind='cap' AND business_date<($2::date + interval '1 month')
             ORDER BY seq DESC LIMIT 1
         ),(enrollment->>'cap_cents')::bigint)
         FROM prepaid_wallets WHERE account=$1 ON CONFLICT DO NOTHING",
    )
    .bind(w.account)
    .bind(month)
    .execute(&mut *c)
    .await?;
    Ok(sqlx::query_as(
        "SELECT spent_cents,cap_cents FROM prepaid_months WHERE account=$1 AND month=$2",
    )
    .bind(w.account)
    .bind(month)
    .fetch_one(c)
    .await?)
}

pub(super) async fn set_cap(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(cmd): Body<ChangeLimit>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let m = Movement::new(
        "cap",
        format!("cap:{}", cmd.id),
        cmd.account,
        json!(cmd),
        cmd.date,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = m.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    if cmd.date != today
        || cmd.cap_cents < 0
        || cmd.reason.trim().is_empty()
        || cmd.reason.len() > 500
    {
        return Err(invalid());
    }
    let w = wallet(&mut tx, cmd.account).await?;
    let month = today.replace_day(1).map_err(|_| invalid())?;
    let (spent, _) = period(&mut tx, &w, month).await?;
    let (_, held) = online::reserved(&mut tx, cmd.account, month).await?;
    if held > 0 && cmd.cap_cents.saturating_sub(spent) < held {
        return Err(online::insufficient());
    }
    sqlx::query("UPDATE prepaid_months SET cap_cents=$3 WHERE account=$1 AND month=$2")
        .bind(cmd.account)
        .bind(month)
        .bind(cmd.cap_cents)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE prepaid_wallets SET cap_cents=$2 WHERE account=$1")
        .bind(cmd.account)
        .bind(cmd.cap_cents)
        .execute(&mut *tx)
        .await?;
    let result = json!({"cap_cents":cmd.cap_cents});
    m.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}

pub(super) async fn charge(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(cmd): Body<Charge>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    let mut m = Movement::new(
        "charge",
        format!(
            "charge:{}:{}:{}:{}",
            cmd.account, cmd.subscription, cmd.month, cmd.revision
        ),
        cmd.account,
        json!(cmd),
        cmd.date,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = m.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    let w = wallet(&mut tx, cmd.account).await?;
    if !w.subscriptions.contains(&cmd.subscription)
        || cmd.date > today
        || cmd.date < w.enrolled_on
        || cmd.month.day() != 1
        || cmd.month > cmd.date
        || cmd.month < w.enrolled_on.replace_day(1).map_err(|_| invalid())?
        || cmd.rated_cents < 0
        || cmd.revision < 1
        || cmd.evidence.is_nil()
    {
        return Err(invalid());
    }
    let (revision, rated, funded, absorbed) = sqlx::query_as::<_, (i64, i64, i64, i64)>(
        "SELECT (input->>'revision')::bigint,(input->>'rated_cents')::bigint,
                (result->>'funded_cents')::bigint,(result->>'absorbed_cents')::bigint
         FROM prepaid_movements WHERE account=$1 AND kind='charge'
           AND input->>'subscription'=$2 AND input->>'month'=$3
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(cmd.account)
    .bind(cmd.subscription.to_string())
    .bind(cmd.month.to_string())
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or_default();
    if revision.checked_add(1) != Some(cmd.revision) {
        return Err(Problem::conflict(
            "prepaid.revision",
            "Die vorherige Bewertung muss zuerst gebucht werden.",
        ));
    }
    let (spent, cap) = period(&mut tx, &w, cmd.month).await?;
    let change = cmd.rated_cents - rated;
    let charged = if change < 0 {
        // Cancel absorbed exposure before refunding any previously paid usage.
        (change + absorbed).min(0)
    } else if w.shortfall_cents > 0 {
        0
    } else {
        let (held, month_held) = online::reserved(&mut tx, cmd.account, cmd.month).await?;
        change
            .min(w.available_cents - held)
            .min((cap - spent).saturating_sub(month_held).max(0))
    };
    let excess = change - charged;
    m.delta = -charged;
    w.available_cents.checked_add(m.delta).ok_or_else(invalid)?;
    m.exposure = excess;
    m.transfer(LIABILITY, USAGE, charged);
    m.transfer(EXPOSURE, USAGE, excess);
    sqlx::query(
        "UPDATE prepaid_months SET spent_cents=spent_cents+$3 WHERE account=$1 AND month=$2",
    )
    .bind(cmd.account)
    .bind(cmd.month)
    .bind(charged)
    .execute(&mut *tx)
    .await?;
    let result = json!({"funded_cents":funded+charged,"absorbed_cents":absorbed+excess});
    m.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}

#[cfg(test)]
mod tests;

/// A single committed view of the figures billd may cite in a customer answer.
pub(super) async fn agent_evidence(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Id(account): Id,
) -> Result<impl axum::response::IntoResponse, Problem> {
    if caller.role != Role::Booking {
        return Err(Problem::new(
            axum::http::StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Buchhaltungszugang erforderlich.",
        ));
    }
    let snapshot: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('account',w.account,'as_of',$2::date,
          'available_cents',w.available_cents - (SELECT COALESCE(sum(held_cents),0) FROM prepaid_online_positions WHERE account=w.account AND held_cents>0),'spent_cents',coalesce(m.spent_cents,0),
          'last_topup_cents',f.delta_cents,'last_topup_date',f.business_date)
         FROM prepaid_wallets w LEFT JOIN prepaid_months m ON m.account=w.account
          AND m.month=date_trunc('month',$2::date)::date
         LEFT JOIN LATERAL (SELECT delta_cents,business_date FROM prepaid_movements
          WHERE account=w.account AND kind='fund' ORDER BY seq DESC LIMIT 1) f ON true
         WHERE w.account=$1",
    )
    .bind(account)
    .bind(s.today())
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(missing)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "private, no-store")],
        Json(snapshot),
    ))
}

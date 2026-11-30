//! Replace a single session's monetary hold and settle its reported use atomically.
use super::{
    App, Body, Caller, Date, EXPOSURE, Extension, Json, LIABILITY, Movement, PgConnection, Problem,
    State, USAGE, Uuid, Value, finish, invalid, json, locked, missing, period, wallet,
};
use serde::{Deserialize, Serialize};

pub(super) fn insufficient() -> Problem {
    Problem::conflict(
        "prepaid.online-budget",
        "Die Reservierung überschreitet den verfügbaren Betrag oder das Zeitfenster. Den verfügbaren Betrag erneut abrufen.",
    )
}

pub(super) fn conflict() -> Problem {
    Problem::conflict(
        "prepaid.online-conflict",
        "Die Sitzungskennung oder Reihenfolge passt nicht zum gespeicherten Auftrag.",
    )
}

/// Across all service months, then for this month alone.
pub(super) async fn reserved(
    c: &mut PgConnection,
    account: Uuid,
    month: Date,
) -> Result<(i64, i64), Problem> {
    Ok(sqlx::query_as(
        "SELECT COALESCE(sum(held_cents),0)::bigint,
                COALESCE(sum(held_cents) FILTER (WHERE month=$2),0)::bigint
         FROM prepaid_online_positions WHERE account=$1 AND held_cents>0",
    )
    .bind(account)
    .bind(month)
    .fetch_one(c)
    .await?)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Budget {
    pub(super) account: Uuid,
    pub(super) subscription: Uuid,
    pub(super) session: Uuid,
    #[serde(with = "telco_core::period::date_str")]
    pub(super) month: Date,
    pub(super) settle_cents: i64,
    #[serde(default)]
    pub(super) covered_cents: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Posting {
    pub(super) account: Uuid,
    pub(super) subscription: Uuid,
    pub(super) session: Uuid,
    #[serde(with = "telco_core::period::date_str")]
    pub(super) month: Date,
    pub(super) sequence: i64,
    pub(super) settle_cents: i64,
    #[serde(default)]
    pub(super) covered_cents: i64,
    pub(super) reserve_cents: i64,
    pub(super) grant: bool,
}

impl From<&Posting> for Budget {
    fn from(p: &Posting) -> Self {
        Self {
            account: p.account,
            subscription: p.subscription,
            session: p.session,
            month: p.month,
            settle_cents: p.settle_cents,
            covered_cents: p.covered_cents,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Position {
    account: Uuid,
    subscription: Uuid,
    month: Date,
    sequence: i64,
    held_cents: i64,
}

struct Capacity {
    held: i64,
    funded: i64,
    next_budget: i64,
    grant_allowed: bool,
    prior_sequence: Option<i64>,
}
async fn capacity(c: &mut PgConnection, today: Date, b: &Budget) -> Result<Capacity, Problem> {
    if b.account.is_nil()
        || b.subscription.is_nil()
        || b.session.is_nil()
        || b.covered_cents < 0
        || b.settle_cents < b.covered_cents
        || b.month.day() != 1
        || b.month > today
    {
        return Err(invalid());
    }
    let w = wallet(c, b.account).await?;
    if w.enrolled_on > today
        || !w.subscriptions.contains(&b.subscription)
        || b.month < w.enrolled_on.replace_day(1).map_err(|_| invalid())?
    {
        return Err(missing());
    }
    let prior = sqlx::query_as::<_, Position>(
        "SELECT account, subscription, month, sequence, held_cents
         FROM prepaid_online_positions WHERE session=$1",
    )
    .bind(b.session)
    .fetch_optional(&mut *c)
    .await?;
    if prior.as_ref().is_some_and(|p| {
        p.account != b.account || p.subscription != b.subscription || p.month != b.month
    }) || (prior.is_none() && b.settle_cents != 0)
    {
        return Err(conflict());
    }
    let held = prior.as_ref().map_or(0, |p| p.held_cents);
    let (all, monthly) = reserved(c, b.account, b.month).await?;
    let (spent, cap) = period(c, &w, b.month).await?;
    let funded = (b.settle_cents - b.covered_cents).min(held);
    let balance = w.available_cents - (all - held) - funded;
    let cap_headroom = (cap - spent)
        .saturating_sub(monthly - held)
        .saturating_sub(funded);
    let grant_allowed =
        w.shortfall_cents == 0 && b.month == today.replace_day(1).map_err(|_| invalid())?;
    let next_budget = if grant_allowed {
        balance.min(cap_headroom).max(0)
    } else {
        held - funded
    };
    Ok(Capacity {
        held,
        funded,
        next_budget,
        grant_allowed,
        prior_sequence: prior.map(|p| p.sequence),
    })
}

pub(crate) async fn budget(
    State(s): State<App>,
    Body(b): Body<Budget>,
) -> Result<Json<Value>, Problem> {
    let mut tx = locked(&s.pool).await?;
    let cap = capacity(&mut tx, s.today(), &b).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"budget_cents":cap.next_budget,"held_cents":cap.held,"grant_allowed":cap.grant_allowed}),
    ))
}

pub(crate) async fn post(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Body(p): Body<Posting>,
) -> Result<Json<Value>, Problem> {
    let today = s.today();
    if p.sequence < 0 || p.reserve_cents < 0 {
        return Err(invalid());
    }
    let mut movement = Movement::new(
        "online",
        format!("online:{}:{}", p.session, p.sequence),
        p.account,
        json!(p),
        today,
    );
    let mut tx = locked(&s.pool).await?;
    if let Some(result) = movement.replay(&mut tx).await? {
        return finish(&s, tx, result).await;
    }
    let cap = capacity(&mut tx, today, &Budget::from(&p)).await?;
    if cap.prior_sequence.is_some_and(|prior| prior >= p.sequence) {
        return Err(conflict());
    }
    if p.reserve_cents > cap.next_budget
        || (!p.grant && p.reserve_cents > cap.held - cap.funded)
        || (p.grant && !cap.grant_allowed)
    {
        return Err(insufficient());
    }
    sqlx::query(
        "INSERT INTO prepaid_online_positions(session,account,subscription,month,sequence,held_cents)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(session) DO UPDATE
         SET sequence=excluded.sequence, held_cents=excluded.held_cents",
    )
    .bind(p.session)
    .bind(p.account)
    .bind(p.subscription)
    .bind(p.month)
    .bind(p.sequence)
    .bind(p.reserve_cents)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE prepaid_months SET spent_cents=spent_cents+$3 WHERE account=$1 AND month=$2",
    )
    .bind(p.account)
    .bind(p.month)
    .bind(cap.funded)
    .execute(&mut *tx)
    .await?;
    movement.delta = -cap.funded;
    movement.exposure = p.settle_cents - cap.funded;
    movement.transfer(LIABILITY, USAGE, cap.funded);
    movement.transfer(EXPOSURE, USAGE, movement.exposure);
    let journal = (p.settle_cents > 0).then_some(&movement.reference);
    let result = json!({"budget_cents":cap.next_budget-p.reserve_cents,"held_cents":p.reserve_cents,"funded_cents":cap.funded,
        "excess_cents":movement.exposure,"journal":journal});
    movement.record(&mut tx, &caller, today, &result).await?;
    finish(&s, tx, result).await
}

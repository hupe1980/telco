//! Holds: what the balance promises to sessions that are still running. Replacing a hold
//! and settling the use it covered is one step.
use super::{Date, Movement, PgConnection, Problem, Uuid, invalid, json, missing, period, wallet};

pub(super) fn insufficient() -> Problem {
    Problem::conflict(
        "prepaid.online-budget",
        "Laufende Sitzungen haben diesen Betrag reserviert. Nach ihrem Ende erneut versuchen.",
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

/// The use of one pool of sessions: what it cost, and the part the operator bears.
#[derive(Clone, Copy)]
pub(crate) struct Use {
    pub account: Uuid,
    pub subscription: Uuid,
    pub pool: Uuid,
    /// First day of the month the use belongs to.
    pub month: Date,
    pub settle_cents: i64,
    pub covered_cents: i64,
}

/// What the balance can promise once the use is settled.
pub(crate) struct Budget {
    pub cents: i64,
    pub grant_allowed: bool,
    held: i64,
    funded: i64,
}

pub(crate) struct Receipt {
    pub funded_cents: i64,
    pub excess_cents: i64,
}

#[derive(sqlx::FromRow)]
struct Position {
    account: Uuid,
    subscription: Uuid,
    month: Date,
    held_cents: i64,
}

/// Reads only. Holding [`super::hold_wallet`] makes the answer good until commit.
pub(crate) async fn budget(c: &mut PgConnection, today: Date, u: &Use) -> Result<Budget, Problem> {
    if u.covered_cents < 0 || u.settle_cents < u.covered_cents || u.month > today {
        return Err(invalid());
    }
    let w = wallet(c, u.account).await?;
    if w.enrolled_on > today
        || !w.subscriptions.contains(&u.subscription)
        || u.month < w.enrolled_on.replace_day(1).map_err(|_| invalid())?
    {
        return Err(missing());
    }
    let prior = sqlx::query_as::<_, Position>(
        "SELECT account, subscription, month, held_cents
         FROM prepaid_online_positions WHERE session=$1",
    )
    .bind(u.pool)
    .fetch_optional(&mut *c)
    .await?;
    if prior.as_ref().is_some_and(|p| {
        p.account != u.account || p.subscription != u.subscription || p.month != u.month
    }) {
        return Err(super::conflict());
    }
    let held = prior.as_ref().map_or(0, |p| p.held_cents);
    let (all, monthly) = reserved(c, u.account, u.month).await?;
    let (spent, cap) = period(c, &w, u.month).await?;
    let funded = (u.settle_cents - u.covered_cents).min(held);
    let balance = w.available_cents - (all - held) - funded;
    let cap_headroom = (cap - spent)
        .saturating_sub(monthly - held)
        .saturating_sub(funded);
    let grant_allowed =
        w.shortfall_cents == 0 && u.month == today.replace_day(1).map_err(|_| invalid())?;
    Ok(Budget {
        cents: if grant_allowed {
            balance.min(cap_headroom).max(0)
        } else {
            held - funded
        },
        grant_allowed,
        held,
        funded,
    })
}

/// The hold that replaces the pool's earlier one.
pub(crate) struct Promise<'a> {
    pub sequence: i64,
    pub reserve_cents: i64,
    /// Whether it authorizes further use, or only keeps what is promised already.
    pub grant: bool,
    pub actor: &'a str,
}

/// Settles the use and replaces the hold of its pool. The caller holds the wallet.
pub(crate) async fn settle(
    c: &mut PgConnection,
    today: Date,
    u: &Use,
    promise: Promise<'_>,
) -> Result<Receipt, Problem> {
    let Promise {
        sequence,
        reserve_cents,
        grant,
        actor,
    } = promise;
    let cap = budget(c, today, u).await?;
    if reserve_cents < 0
        || reserve_cents > cap.cents
        || (!grant && reserve_cents > cap.held - cap.funded)
        || (grant && !cap.grant_allowed)
    {
        return Err(insufficient());
    }
    sqlx::query(
        "INSERT INTO prepaid_online_positions(session,account,subscription,month,held_cents)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT(session) DO UPDATE SET held_cents=excluded.held_cents",
    )
    .bind(u.pool)
    .bind(u.account)
    .bind(u.subscription)
    .bind(u.month)
    .bind(reserve_cents)
    .execute(&mut *c)
    .await?;
    super::spend(c, u.account, u.month, cap.funded).await?;
    let receipt = Receipt {
        funded_cents: cap.funded,
        excess_cents: u.settle_cents - cap.funded,
    };
    let input = json!({"subscription":u.subscription,"session":u.pool,"month":u.month.to_string(),
        "sequence":sequence,"settle_cents":u.settle_cents,"covered_cents":u.covered_cents,
        "reserve_cents":reserve_cents,"grant":grant});
    let mut movement = Movement::new(
        "online",
        format!("online:{}:{sequence}", u.pool),
        u.account,
        input,
        today,
    );
    movement.delta = -receipt.funded_cents;
    movement.exposure = receipt.excess_cents;
    let result = json!({"funded_cents":receipt.funded_cents,"excess_cents":receipt.excess_cents,
        "held_cents":reserve_cents});
    movement.record(c, actor, today, &result).await?;
    Ok(receipt)
}

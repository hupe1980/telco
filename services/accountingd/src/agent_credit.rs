//! Reviewed goodwill reduces one open invoice and the account receivable together.
use super::{App, Draft, Leg, Posting, flush, locked, receivable};
use axum::{Json, extract::State};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use telco_service::{
    extract::{Body, Id},
    problem::Problem,
    remedy::Credit,
};
use uuid::Uuid;

async fn current(conn: &mut sqlx::PgConnection, id: Uuid) -> Result<Value, Problem> {
    sqlx::query_scalar("SELECT jsonb_build_object('account',account,'due_cents',((gross+credits-paid)*100)::bigint,'credited_lines',COALESCE((SELECT jsonb_object_agg(line,used) FROM (SELECT line,(sum(amount)*100)::bigint used FROM agent_credits WHERE bill=$1 GROUP BY line) a),'{}'::jsonb)) FROM settlement WHERE id=$1")
    .bind(id).fetch_optional(conn).await?.ok_or_else(||Problem::not_found("Rechnung"))
}

pub(super) async fn basis(State(s): State<App>, Id(id): Id) -> Result<Json<Value>, Problem> {
    let mut c = s.pool.acquire().await?;
    Ok(Json(current(&mut c, id).await?))
}

pub(super) async fn issue(
    State(s): State<App>,
    Body(cmd): Body<Credit>,
) -> Result<Json<Value>, Problem> {
    let mut tx = locked(&s.pool).await?;
    let prior: Option<Value> = sqlx::query_scalar("SELECT command FROM agent_credits WHERE id=$1")
        .bind(cmd.id)
        .fetch_optional(&mut *tx)
        .await?;
    let serialized = json!(cmd);
    let reference = format!("KD-{}", cmd.id);
    if let Some(prior) = prior {
        if prior != serialized {
            return Err(Problem::conflict(
                "agent.command-conflict",
                "Abweichender Auftrag für dieselbe Freigabe.",
            ));
        }
    } else {
        let basis = current(&mut tx, cmd.bill).await?;
        let used = basis["credited_lines"][cmd.line.to_string()]
            .as_i64()
            .unwrap_or(0);
        if cmd.line < 0
            || cmd.amount_cents <= 0
            || cmd.reviewer.trim().is_empty()
            || basis["account"] != json!(cmd.account)
            || basis["due_cents"] != cmd.due_cents
            || cmd.line_cents.checked_sub(used) != Some(cmd.remaining_line_cents)
            || cmd.amount_cents > cmd.remaining_line_cents.min(cmd.due_cents)
        {
            return Err(Problem::conflict(
                "agent.credit-stale",
                "Der offene Betrag oder die Rechnungsposition hat sich geändert.",
            ));
        }
        let amount = Decimal::new(cmd.amount_cents, 2);
        let leg = |account, side| Posting {
            account,
            side,
            amount: format!("{amount:.2}"),
        };
        let draft = Draft {
            date: cmd.approved_on,
            key: reference.clone(),
            reference: reference.clone(),
            kind: "goodwill".into(),
            sha256: String::new(),
            postings: vec![
                leg("Expenses:CustomerGoodwill".into(), Leg::Debit),
                leg(receivable(cmd.account), Leg::Credit),
            ],
        };
        let seq: i64 = sqlx::query_scalar("INSERT INTO postings(draft) VALUES($1) RETURNING seq")
            .bind(json!(draft))
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO agent_credits VALUES($1,$2,$3,$4,$5,$6)")
            .bind(cmd.id)
            .bind(cmd.bill)
            .bind(cmd.line)
            .bind(amount)
            .bind(serialized)
            .bind(seq)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    flush(&s).await?;
    Ok(Json(json!({"id":cmd.id,"reference":reference})))
}

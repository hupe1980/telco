use super::{Action, AppState, Problem, invalid, stale, unavailable};
use crate::handoff::alone;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

pub(super) async fn read(
    s: &AppState,
    c: &mut PgConnection,
    action: &Action,
    account: Uuid,
    contact: Uuid,
) -> Result<Value, Problem> {
    match action {
        Action::Credit {
            bill,
            line,
            amount_cents,
        } => {
            if *line < 0 || *amount_cents <= 0 {
                return Err(invalid());
            }
            let (sha, label, price): (String, String, i64) = sqlx::query_as(
                "SELECT sha256,l->>'label',round((l->>'amount')::numeric * CASE prices WHEN 'gross' THEN 1 ELSE 1+(l->>'rate')::numeric/100 END * 100)::bigint
                 FROM bills CROSS JOIN LATERAL (SELECT content->'totals'->'lines'->$3::int AS l) x
                 WHERE id=$1 AND billing_account_id=$2 AND l IS NOT NULL",
            )
            .bind(bill)
            .bind(account)
            .bind(line)
            .fetch_optional(&mut *c)
            .await?
            .ok_or_else(|| Problem::not_found("Rechnungsposition"))?;
            let left = alone::creditable(c, account, *bill, *line)
                .await?
                .and_then(|l| l.cents())
                .ok_or_else(stale)?;
            if *amount_cents > left {
                return Err(stale());
            }
            Ok(
                json!({"bill":bill,"sha256":sha,"line":line,"label":label,"line_cents":price,"remaining_line_cents":left,"amount_cents":amount_cents}),
            )
        }
        Action::PlanSwitch {
            subscription,
            plan,
            from,
        } => {
            if *from < s.today() {
                return Err(stale());
            }
            let current:Value=sqlx::query_scalar("SELECT jsonb_build_object('plan',plan,'book',book_version,'from',lower(valid),'to',upper(valid)) FROM plan_slices p JOIN subscriptions s ON s.id=p.subscription_id JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 AND c.billing_account_id=$2 AND valid @> $3::date AND c.state='effective' AND s.state IN ('active','ordered','restricted') AND (c.termination_effective_on IS NULL OR c.termination_effective_on>$3) AND (s.ends_on IS NULL OR s.ends_on>$3)")
            .bind(subscription).bind(account).bind(from).fetch_optional(&mut *c).await?.ok_or_else(stale)?;
            let target: telco_core::quote::PlanRef = plan.parse()?;
            if current["book"] == target.book_reference() && current["plan"] == target.plan {
                return Err(invalid());
            }
            let quote = crate::billing::quote(&s.books, plan, *from)?;
            let book = s.books.get(&target.book_reference()).ok_or_else(stale)?;
            Ok(
                json!({"book_hash":book.hash(),"current":current,"quote":quote,"plan":plan,"from":from.to_string()}),
            )
        }
        Action::DisputeAnswer { answer_id } => {
            let checked = crate::answers::reply_evidence_current(s, c, *answer_id, account).await?;
            if checked["contact_id"] != json!(contact) {
                return Err(stale());
            }
            // Re-read the delivery address from the account owner even when event delivery lags.
            let source = s
                .source
                .read::<Value>(&crate::source::Subject::new(
                    crate::source::Kind::BillingAccount,
                    account,
                ))
                .await
                .map_err(|_| unavailable())?
                .ok_or_else(stale)?;
            let recipient = source["invoice_email"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(stale)?;
            Ok(json!({"case":contact,"recipient":recipient,"answer":checked}))
        }
    }
}

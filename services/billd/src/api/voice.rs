//! Receive classified usage from a mediation feeder. Raw destinations never cross this boundary.
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Acquire;
use std::collections::BTreeSet;
use uuid::Uuid;

use super::{AppState, Body, Id, Problem};
use crate::billing::{USAGE_BATCH_LIMIT, UsageIn, lock_usage_accounts, store_call};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delivery {
    source: String,
    rows: Vec<ClassifiedCall>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ClassifiedCall {
    row: usize,
    subscription: Uuid,
    id: String,
    kind: String,
    #[serde(with = "telco_core::period::date_str")]
    date: time::Date,
    quantity: u32,
}

pub(super) fn valid_id(id: &str) -> bool {
    id.strip_prefix("voice:").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

struct Outcome {
    status: &'static str,
    reason: &'static str,
}
const DUPLICATE: Outcome = Outcome {
    status: "duplicate",
    reason: "Bereits übernommen",
};
const CHANGED: Outcome = Outcome {
    status: "rejected",
    reason: "Gesprächskennung mit abweichenden Daten",
};

async fn save_call(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    today: time::Date,
    source: &str,
    record: &UsageIn,
) -> Result<Outcome, Problem> {
    // Keep the replay identity independent of the customer's expiring usage.
    let fingerprint = Sha256::digest(
        serde_json::to_vec(&(
            source,
            &record.id,
            record.subscription,
            &record.kind,
            telco_core::period::iso(record.date),
            record.quantity,
        ))
        .expect("serializable charge identity"),
    )
    .to_vec();
    let mut save = tx.begin().await?;
    let claimed = sqlx::query(
        "INSERT INTO voice_dedup(record,fingerprint) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(&record.id)
    .bind(&fingerprint)
    .execute(&mut *save)
    .await?
    .rows_affected();
    if claimed == 0 {
        let matches_delivery: bool =
            sqlx::query_scalar("SELECT fingerprint=$2 FROM voice_dedup WHERE record=$1")
                .bind(&record.id)
                .bind(fingerprint)
                .fetch_one(&mut *save)
                .await?;
        return Ok(if matches_delivery { DUPLICATE } else { CHANGED });
    }

    let month = telco_core::Period::containing(record.date);
    let online = crate::online::owned(&mut save, record.subscription, month).await?;
    if online {
        if record.date > today {
            return Ok(Outcome {
                status: "held",
                reason: "Leistungstag liegt in der Zukunft",
            });
        }
        // A switch copy has no CHF invocation reference. Count the unmatched
        // observation without retaining attributed traffic that cannot be matched.
        sqlx::query(
            "INSERT INTO voice_online_unmatched(month,total) VALUES($1,1)
            ON CONFLICT(month) DO UPDATE SET total=voice_online_unmatched.total+1",
        )
        .bind(month.first_day())
        .execute(&mut *save)
        .await?;
        save.commit().await?;
        return Ok(Outcome {
            status: "reconciliation",
            reason: "Zur Online-Abstimmung übernommen",
        });
    }
    let prepaid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM prepaid_subscriptions WHERE subscription=$1 AND first_month <= $2)")
        .bind(record.subscription).bind(month.first_day()).fetch_one(&mut *save).await?;
    if prepaid {
        return Ok(Outcome {
            status: "held",
            reason: "Über die Prepaid-Nutzungsschnittstelle einliefern",
        });
    }
    Ok(match store_call(&mut save, today, record).await {
        Ok(r) => {
            save.commit().await?;
            if r {
                Outcome {
                    status: "accepted",
                    reason: "Zur Abrechnung übernommen",
                }
            } else {
                DUPLICATE
            }
        }
        Err(p) => {
            save.rollback().await?;
            match p.code() {
                "usage.period-closed" => Outcome {
                    status: "held",
                    reason: "Zeitraum bereits abgerechnet",
                },

                "usage.conflict" => CHANGED,
                _ => return Err(p),
            }
        }
    })
}

pub(super) async fn import(
    State(s): State<AppState>,
    Id(id): Id,
    Body(batch): Body<Delivery>,
) -> Result<Json<Value>, Problem> {
    if batch.source.trim().is_empty()
        || batch.source.len() > 128
        || batch.rows.len() > USAGE_BATCH_LIMIT
        || batch.rows.windows(2).any(|p| p[0].row >= p[1].row)
        || batch.rows.iter().any(|r| {
            !(1..=USAGE_BATCH_LIMIT).contains(&r.row)
                || !valid_id(&r.id)
                || r.quantity == 0
                || !matches!(
                    r.kind.as_str(),
                    "calls-mobile" | "calls-landline" | "calls-eu" | "calls-premium"
                )
        })
    {
        return Err(Problem::invalid(
            "request.invalid",
            "Ungültige klassifizierte Gesprächsdaten.",
        ));
    }
    let fingerprint =
        Sha256::digest(serde_json::to_vec(&batch).expect("serializable delivery")).to_vec();
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,19))")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    if let Some((digest, receipt)) = sqlx::query_as::<_, (Vec<u8>, Value)>(
        "SELECT fingerprint, receipt FROM classified_voice_deliveries WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    {
        if digest != fingerprint {
            return Err(Problem::conflict(
                "voice.batch-conflict",
                "Importkennung bereits belegt.",
            ));
        }
        return Ok(Json(receipt));
    }
    let known = lock_usage_accounts(&mut tx, batch.rows.iter().map(|r| r.subscription)).await?;
    let today = s.today();
    let mut observed = BTreeSet::new();
    let mut rows = Vec::with_capacity(batch.rows.len());
    for r in batch.rows {
        let record = UsageIn {
            online_report: None,
            subscription: r.subscription,
            id: r.id,
            kind: r.kind,
            date: r.date,
            quantity: u64::from(r.quantity),
        };
        let outcome = if known.contains(&record.subscription) {
            save_call(&mut tx, today, &batch.source, &record).await?
        } else {
            Outcome {
                status: "held",
                reason: "Anschluss unbekannt",
            }
        };
        if outcome.status == "accepted" {
            observed.insert((
                record.subscription,
                telco_core::Period::containing(record.date).first_day(),
            ));
        }
        rows.push(json!({"row":r.row,"status":outcome.status,"reason":outcome.reason}));
    }
    for (sub, day) in observed {
        super::meter::observe(&mut tx, &s.books, sub, day, today).await?;
    }
    let receipt = json!({"rows":rows});
    sqlx::query("INSERT INTO classified_voice_deliveries(id,fingerprint,receipt) VALUES($1,$2,$3)")
        .bind(id)
        .bind(fingerprint)
        .bind(&receipt)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(receipt))
}

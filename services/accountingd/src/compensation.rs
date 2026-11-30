//! Book an approved statutory award once against its billing account.
use axum::{
    Extension, Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use telco_service::{
    extract::{Body, Id},
    finance::{CompensationAward, CompensationReceipt, Draft, Leg, Posting, receivable},
    problem::Problem,
};

use super::{App, flush, locked};

/// The trusted route selects the rule, journal namespace and expense account.
#[derive(Clone, Copy)]
struct Credit {
    kind: &'static str,
    rule: &'static str,
    effective: time::Date,
    prefix: &'static str,
    expense: &'static str,
    invalid: &'static str,
    conflict: &'static str,
}

const APPOINTMENT: Credit = Credit {
    kind: "appointment",
    rule: telco_core::rules::TKG_58_4_APPOINTMENT.id,
    effective: telco_core::rules::TKG_58_4_EFFECTIVE,
    prefix: "ET",
    expense: "Expenses:AppointmentCompensation",
    invalid: "appointment.invalid-credit",
    conflict: "appointment.credit-conflict",
};
const OUTAGE: Credit = Credit {
    kind: "outage",
    rule: telco_core::rules::TKG_58_3_OUTAGE.id,
    effective: telco_core::rules::TKG_58_3_EFFECTIVE,
    prefix: "EA",
    expense: "Expenses:OutageCompensation",
    invalid: "outage.invalid-credit",
    conflict: "outage.credit-conflict",
};

pub(super) fn routes() -> Router<App> {
    let appointment = Router::new()
        .route("/appointment-credits", post(issue))
        .route("/appointment-credits/{id}", get(receipt))
        .layer(Extension(APPOINTMENT));
    let outage = Router::new()
        .route("/outage-credits", post(issue))
        .route("/outage-credits/{id}", get(receipt))
        .layer(Extension(OUTAGE));
    appointment.merge(outage)
}

impl Credit {
    fn draft(self, award: &CompensationAward) -> Result<Draft, Problem> {
        if award.rule != self.rule || award.approved_on < self.effective {
            return Err(Problem::invalid(
                self.invalid,
                "Freigabedatum oder Rechtsgrundlage der Entschädigung ungültig.",
            ));
        }
        let reference = format!("{}-{}", self.prefix, award.id);
        let amount = format!("{:.2}", award.amount);
        Ok(Draft {
            key: reference.clone(),
            date: award.approved_on,
            kind: "compensation".into(),
            reference,
            sha256: String::new(),
            postings: vec![
                Posting {
                    account: self.expense.into(),
                    side: Leg::Debit,
                    amount: amount.clone(),
                },
                Posting {
                    account: receivable(award.account),
                    side: Leg::Credit,
                    amount,
                },
            ],
        })
    }
}

async fn issue(
    State(s): State<App>,
    Extension(credit): Extension<Credit>,
    Body(award): Body<CompensationAward>,
) -> Result<StatusCode, Problem> {
    let draft = credit.draft(&award)?;
    let mut tx = locked(&s.pool).await?;
    let existing: Option<sqlx::types::Json<CompensationAward>> =
        sqlx::query_scalar("SELECT award FROM compensation_credits WHERE kind=$1 AND id=$2")
            .bind(credit.kind)
            .bind(award.id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(existing) = existing {
        if existing.0 != award {
            return Err(Problem::conflict(
                credit.conflict,
                "Für diesen Fall liegt bereits eine abweichende Freigabe vor.",
            ));
        }
    } else {
        let seq: i64 = sqlx::query_scalar("INSERT INTO postings(draft) VALUES($1) RETURNING seq")
            .bind(sqlx::types::Json(draft))
            .fetch_one(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO compensation_credits(kind,id,award,posting) VALUES($1,$2,$3,$4)")
            .bind(credit.kind)
            .bind(award.id)
            .bind(sqlx::types::Json(&award))
            .bind(seq)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    flush(&s).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn receipt(
    State(s): State<App>,
    Extension(credit): Extension<Credit>,
    Id(id): Id,
) -> Result<Json<CompensationReceipt>, Problem> {
    let (award, entry, document): (sqlx::types::Json<CompensationAward>, uuid::Uuid, String) = sqlx::query_as(
        "SELECT c.award,p.journal_entry,p.draft->>'reference' FROM compensation_credits c
         JOIN postings p ON p.seq=c.posting WHERE c.kind=$1 AND c.id=$2 AND p.journal_entry IS NOT NULL",
    ).bind(credit.kind).bind(id).fetch_optional(&s.pool).await?
    .ok_or_else(|| Problem::not_found("Buchungsbeleg"))?;
    // The appointment API exposes its original document reference.
    let reference = if credit.kind == "appointment" {
        document
    } else {
        entry.simple().to_string()
    };
    Ok(Json(CompensationReceipt {
        award: award.0,
        reference,
    }))
}

#[cfg(test)]
mod tests;

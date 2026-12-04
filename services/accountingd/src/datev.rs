//! Frozen monthly booking batches. A client may claim a posted entry only once.
mod register;

use crate::{
    App,
    datev_format::{self, Entry, Leg, Pair, Profile},
    ledger,
};
use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::PathRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use doubleentry::{Error, Layer, Side, TreeHead, error::QueryError, prelude::EUR};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use std::collections::BTreeSet;
use telco_core::Period;
use telco_service::{
    auth::Caller,
    extract::{Body, Id, Params},
    problem::Problem,
};
use uuid::Uuid;

/// Trusted billing peer used to observe committed, undelivered finance commands.
pub struct ClosePeer {
    pub client: reqwest::Client,
    pub origin: String,
    pub token: String,
}

pub(crate) fn router() -> Router<App> {
    Router::new()
        .route("/finance/exports", get(register::list))
        .route("/finance/exports/preview", get(preview))
        .route("/finance/exports/{id}", put(issue).get(receipt))
        .route("/finance/exports/{id}/files/{part}", get(file))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    month: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Issue {
    month: String,
    preview_digest: String,
}

#[derive(Deserialize)]
struct BillingClose {
    period: String,
    pending: u64,
}

fn month(value: &str) -> Result<Period, Problem> {
    value
        .parse()
        .map_err(|_| Problem::invalid("datev.month", "Buchungsmonat im Format JJJJ-MM angeben."))
}
fn unconfigured() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "datev.unconfigured",
        "DATEV-Profil und Abrechnungsdienst einrichten.",
    )
}
fn peer_problem() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "datev.peer-unavailable",
        "Buchungsstand von billd nicht bestätigt. Verbindung und Zugang prüfen.",
    )
}
fn journal_problem(_: Error) -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "ledger.unavailable",
        "Journal nicht lesbar. Journalverbindung prüfen.",
    )
}
fn reconciliation() -> Problem {
    Problem::conflict(
        "datev.reconciliation",
        "Gebuchte Journalpositionen sind für diesen EUR-Abgleich nicht darstellbar.",
    )
}
fn stale() -> Problem {
    Problem::conflict(
        "datev.stale",
        "Journal, Profil oder Auswahl geändert. Vorschau erneut abrufen.",
    )
}
fn not_found() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "datev.not-found",
        "Buchungsstapel oder Datei nicht gefunden.",
    )
}

async fn billing_ready(s: &App, period: Period) -> Result<(), Problem> {
    if period.first_day() > s.today() {
        return Err(Problem::invalid(
            "datev.month",
            "Buchungsmonat liegt in der Zukunft.",
        ));
    }
    let peer = s.close_peer.as_ref().ok_or_else(unconfigured)?;
    let res = peer
        .client
        .get(format!("{}/finance-close/{period}", peer.origin))
        .bearer_auth(&peer.token)
        .send()
        .await
        .map_err(|_| peer_problem())?
        .error_for_status()
        .map_err(|_| peer_problem())?;
    let state: BillingClose = res.json().await.map_err(|_| peer_problem())?;
    if state.period != period.to_string() {
        return Err(peer_problem());
    }
    if state.pending != 0 {
        return Err(Problem::conflict(
            "datev.pending",
            format!(
                "{} offene Buchungsaufträge in billd. Zustellung abschließen.",
                state.pending
            ),
        ));
    }
    Ok(())
}

async fn local_ready(c: &mut PgConnection, period: Period) -> Result<(), Problem> {
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM postings WHERE journal_entry IS NULL AND (draft->>'date')::date BETWEEN $1 AND $2")
        .bind(period.first_day()).bind(period.last_day()).fetch_one(&mut *c).await?;
    if pending > 0 {
        return Err(Problem::conflict(
            "datev.pending",
            format!("{pending} offene Journalbuchungen. Buchungslauf abschließen."),
        ));
    }
    let importing: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM migration_receipt r WHERE NOT EXISTS(SELECT FROM migration_reconciled c WHERE c.digest=r.digest))").fetch_one(c).await?;
    if importing {
        return Err(Problem::conflict(
            "datev.pending",
            "Abgleich der Eröffnungsbuchungen abschließen.",
        ));
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            use std::fmt::Write;
            let _ = write!(text, "{byte:02x}");
            text
        })
}
fn json_digest(value: &impl Serialize) -> Result<String, Problem> {
    serde_json::to_vec(value)
        .map(|v| digest(&v))
        .map_err(|_| reconciliation())
}

/// One period's settled legs at `head`, read from the journal's period index. Claimed entries
/// and entries without a settled leg are left out; every settled leg must use the pilot
/// journal precision.
async fn read_entries(
    journal: &ledger::Handle,
    period: Period,
    head: TreeHead,
    claims: &BTreeSet<Uuid>,
) -> Result<Vec<Entry>, Problem> {
    let mut pages = match journal.bookings(period.to_string(), Some(head)).await {
        Ok(pages) => pages,
        Err(Error::Query(QueryError::UnknownPeriod { .. })) => return Ok(vec![]),
        Err(e) => return Err(journal_problem(e)),
    };
    let pilot = |currency, exponent| {
        if currency == EUR && exponent == 2 {
            Ok(())
        } else {
            Err(reconciliation())
        }
    };
    let mut entries = Vec::new();
    let mut count = 0_usize;
    while let Some(bookings) = pages.next_page(500).await.map_err(journal_problem)? {
        for b in bookings {
            let id = Uuid::from_bytes(*b.entry.entry.as_bytes());
            if claims.contains(&id) {
                continue;
            }
            count += b.postings.len() + b.pairs.len();
            if count > 1_000_000 {
                return Err(Problem::invalid(
                    "datev.limit",
                    "Der Buchungsmonat überschreitet die unterstützte Zahl von Journalpositionen.",
                ));
            }
            let mut entry = Entry {
                id,
                date: b.entry.booking_date,
                postings: vec![],
                pairs: vec![],
            };
            for p in b.postings.into_iter().filter(|p| p.layer == Layer::Settled) {
                pilot(p.currency, p.exponent)?;
                entry.postings.push(Leg {
                    path: p.path.to_string(),
                    debit: p.side == Side::Debit,
                    cents: p.minor_units,
                });
            }
            for p in b.pairs.into_iter().filter(|p| p.layer == Layer::Settled) {
                pilot(p.currency, p.exponent)?;
                entry.pairs.push(Pair {
                    debit: p.debit_path.to_string(),
                    credit: p.credit_path.to_string(),
                    cents: p.minor_units,
                });
            }
            if !entry.postings.is_empty() || !entry.pairs.is_empty() {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

struct Prepared {
    created_on: time::Date,
    head: TreeHead,
    summary: Value,
    preview_digest: String,
    entries: Vec<Uuid>,
    files: Vec<Vec<u8>>,
}

async fn prepare(
    s: &App,
    c: &mut PgConnection,
    period: Period,
    profile: &Profile,
) -> Result<Prepared, Problem> {
    local_ready(c, period).await?;
    let journal = s.journal.id().as_str();
    let claimed: Vec<Uuid> = sqlx::query_scalar(
        "SELECT entry FROM finance_claims WHERE ledger_id=$1 AND adviser=$2 AND client=$3 AND month=$4",
    )
    .bind(journal)
    .bind(&profile.adviser)
    .bind(&profile.client)
    .bind(period.first_day())
    .fetch_all(c)
    .await?;
    let head = s.journal.head().await.map_err(journal_problem)?;
    let entries = read_entries(&s.journal, period, head, &claimed.into_iter().collect()).await?;
    let created_on = s.today();
    let built = datev_format::encode(profile, period.first_day(), created_on, &entries).map_err(
        |error| {
            if error.code == "datev.control" {
                Problem::conflict(error.code, error.detail)
            } else {
                Problem::invalid(error.code, error.detail)
            }
        },
    )?;
    let files: Vec<_> = built
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            json!({
                "part": i + 1, "sha256": digest(&f.bytes), "bytes": f.bytes.len(),
                "first_entry": f.first_entry, "last_entry": f.last_entry,
                "entries": f.entries, "rows": f.rows
            })
        })
        .collect();
    let mut summary = json!({
        "month": period, "journal": journal, "adviser": profile.adviser, "client": profile.client,
        "profile_revision": profile.revision, "profile_sha256": json_digest(profile)?,
        "journal_bound": head.size, "journal_root": head.root.to_string(), "entries": entries.len(),
        "rows": built.rows, "controls": built.controls, "files": files,
    });
    // The stored receipt returns through JSONB, which can reorder nested object keys.
    summary.sort_all_objects();
    let preview_digest = json_digest(&summary)?;
    summary["preview_digest"] = json!(preview_digest);
    Ok(Prepared {
        created_on,
        head,
        summary,
        preview_digest,
        entries: entries.into_iter().map(|e| e.id).collect(),
        files: built.files.into_iter().map(|f| f.bytes).collect(),
    })
}
async fn preview(
    State(s): State<App>,
    Params(q): Params<Selection>,
) -> Result<Json<Value>, Problem> {
    let profile = s.datev.as_ref().ok_or_else(unconfigured)?;
    let period = month(&q.month)?;
    billing_ready(&s, period).await?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let available: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(9404003)")
        .fetch_one(&mut *tx)
        .await?;
    if !available {
        return Err(Problem::conflict(
            "datev.busy",
            "Ein Buchungsstapel wird erstellt. Vorschau erneut abrufen.",
        ));
    }
    Ok(Json(prepare(&s, &mut tx, period, profile).await?.summary))
}

async fn issue(
    State(s): State<App>,
    Extension(caller): Extension<Caller>,
    Id(id): Id,
    Body(cmd): Body<Issue>,
) -> Result<Json<Value>, Problem> {
    let period = month(&cmd.month)?;
    if cmd.preview_digest.len() != 64
        || !cmd
            .preview_digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Problem::invalid(
            "datev.digest",
            "SHA-256 der Vorschau angeben.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(9404003)")
        .execute(&mut *tx)
        .await?;
    let existing: Option<(time::Date, String, Value)> =
        sqlx::query_as("SELECT month, preview_digest, receipt FROM finance_batches WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some((day, check, receipt)) = existing {
        if day != period.first_day() || check != cmd.preview_digest {
            return Err(Problem::conflict(
                "datev.conflict",
                "Kennung bereits mit anderem Auftrag verwendet.",
            ));
        }
        return Ok(Json(receipt));
    }
    let profile = s.datev.as_ref().ok_or_else(unconfigured)?;
    billing_ready(&s, period).await?;
    let prepared = prepare(&s, &mut tx, period, profile).await?;
    if prepared.preview_digest != cmd.preview_digest {
        return Err(stale());
    }
    if prepared.entries.is_empty() {
        return Err(Problem::conflict(
            "datev.empty",
            "Keine neuen Buchungen für diesen Monat.",
        ));
    }

    // Hold normal posting locks only for the final check and commit. Rendering may take longer.
    sqlx::query("SELECT pg_advisory_xact_lock(9404001)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(9404002)")
        .execute(&mut *tx)
        .await?;
    local_ready(&mut tx, period).await?;
    if s.journal.head().await.map_err(journal_problem)? != prepared.head {
        return Err(stale());
    }
    let mut receipt = prepared.summary;
    receipt["id"] = json!(id);
    receipt["issuer"] = json!(caller.name);
    receipt["issued_on"] = json!(prepared.created_on.to_string());
    let journal = s.journal.id().as_str();
    sqlx::query("INSERT INTO finance_batches(id,month,preview_digest,ledger_id,adviser,client,receipt) VALUES($1,$2,$3,$4,$5,$6,$7)")
        .bind(id).bind(period.first_day()).bind(cmd.preview_digest).bind(journal).bind(&profile.adviser).bind(&profile.client).bind(&receipt).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO finance_claims(batch, ledger_id, adviser, client, month, entry) SELECT $1,$2,$3,$4,$5,unnest($6::uuid[])")
        .bind(id).bind(journal).bind(&profile.adviser).bind(&profile.client).bind(period.first_day()).bind(&prepared.entries).execute(&mut *tx).await?;
    for (part, bytes) in (1_i32..).zip(prepared.files) {
        sqlx::query("INSERT INTO finance_files(batch,part,content) VALUES($1,$2,$3)")
            .bind(id)
            .bind(part)
            .bind(bytes)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(receipt))
}
async fn receipt(State(s): State<App>, Id(id): Id) -> Result<Json<Value>, Problem> {
    sqlx::query_scalar("SELECT receipt FROM finance_batches WHERE id=$1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .map(Json)
        .ok_or_else(not_found)
}
async fn file(
    State(s): State<App>,
    path: Result<Path<(Uuid, i32)>, PathRejection>,
) -> Result<Response, Problem> {
    let Path((id, part)) = path.map_err(|_| not_found())?;
    let bytes: Vec<u8> =
        sqlx::query_scalar("SELECT content FROM finance_files WHERE batch=$1 AND part=$2")
            .bind(id)
            .bind(part)
            .fetch_optional(&s.pool)
            .await?
            .ok_or_else(not_found)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/csv; charset=windows-1252".to_owned(),
            ),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"EXTF_{id}_{part}.csv\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests;

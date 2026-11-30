//! Operator accounts receivable and bank reconciliation.
mod agent_credit;
mod camt;
mod compensation;
pub mod datev;
pub mod datev_format;
pub mod ledger;
pub mod migration;
mod prepaid;
pub mod prepaid_control;
mod wallet_page;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    middleware,
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::Serialize;
use sha2::Digest;

use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use telco_service::{
    auth::{Keys, require_key},
    db::Schema,
    extract::{Body, Id, Params},
    finance::{Booking, Draft, Leg, Posting, receivable},
    problem::Problem,
};
use uuid::Uuid;

pub const SCHEMA: Schema = Schema {
    name: "accountingd",
    sql: &[include_str!("../migrations/schema.sql")],
    history: &[
        "finance_batches",
        "finance_files",
        "finance_claims",
        "documents",
        "receipts",
        "agent_credits",
        "compensation_credits",
        "prepaid_movements",
        "prepaid_disputes",
        "journal_binding",
        "migration_receipt",
        "migration_open_items",
        "migration_openings",
        "migration_reconciled",
    ],
};
#[derive(Clone)]
pub struct App {
    pub pool: PgPool,
    pub journal: Arc<ledger::Handle>,
    pub iban: String,
    pub datev: Option<Arc<datev_format::Profile>>,
    pub close_peer: Option<Arc<datev::ClosePeer>>,
    pub clock: Arc<dyn telco_service::clock::Clock>,
}

impl App {
    pub fn today(&self) -> time::Date {
        self.clock.today()
    }
}

pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/finance/exports"),
    ("GET", "/finance/exports/preview"),
    ("PUT", "/finance/exports/{id}"),
    ("GET", "/finance/exports/{id}"),
    ("GET", "/finance/exports/{id}/files/{part}"),
    ("GET", "/agent-credit-basis/{id}"),
    ("POST", "/agent-credits"),
    ("GET", "/prepaid/proposals"),
    ("PUT", "/prepaid/proposals/{id}/ack"),
    ("GET", "/prepaid/metrics"),
    ("PUT", "/prepaid/wallets/{id}/disputes/{case_id}"),
    ("GET", "/prepaid/wallets/{id}/agent-evidence"),
    ("GET", "/prepaid/wallets/{id}/html"),
    ("GET", "/health"),
    ("GET", "/health/ready"),
    ("GET", "/health/live"),
    ("GET", "/openapi.yaml"),
    ("POST", "/prepaid/wallets"),
    ("GET", "/prepaid/wallets/{id}"),
    ("POST", "/prepaid/top-ups"),
    ("POST", "/prepaid/reversals"),
    ("POST", "/prepaid/shortfall-resolutions"),
    ("POST", "/prepaid/online-budget"),
    ("POST", "/prepaid/online-postings"),
    ("POST", "/prepaid/charges"),
    ("POST", "/prepaid/caps"),
    ("GET", "/clock"),
    ("PUT", "/clock"),
    ("POST", "/bookings"),
    ("POST", "/appointment-credits"),
    ("GET", "/appointment-credits/{id}"),
    ("POST", "/outage-credits"),
    ("GET", "/outage-credits/{id}"),
    ("GET", "/receivables/{id}"),
    ("POST", "/bank-imports"),
    ("GET", "/payment-review"),
    ("GET", "/settlements/{id}"),
];
pub fn router(s: App, keys: Keys) -> Router {
    let mut protected = Router::new()
        .route("/agent-credit-basis/{id}", get(agent_credit::basis))
        .route("/agent-credits", post(agent_credit::issue))
        .merge(datev::router())
        .merge(prepaid_control::router())
        .route("/prepaid/wallets", post(prepaid::enroll))
        .route("/prepaid/wallets/{id}", get(prepaid::get))
        .route("/prepaid/top-ups", post(prepaid::fund))
        .route("/prepaid/reversals", post(prepaid::reverse))
        .route("/prepaid/shortfall-resolutions", post(prepaid::resolve))
        .route("/prepaid/online-budget", post(prepaid::online::budget))
        .route("/prepaid/online-postings", post(prepaid::online::post))
        .route("/prepaid/charges", post(prepaid::charge))
        .route("/prepaid/caps", post(prepaid::set_cap))
        .route(
            "/prepaid/wallets/{id}/agent-evidence",
            get(prepaid::agent_evidence),
        )
        .route("/prepaid/wallets/{id}/html", get(wallet_page::page))
        .route("/bookings", post(book))
        .merge(compensation::routes())
        .route("/receivables/{id}", get(balance))
        .route("/bank-imports", post(import))
        .route("/payment-review", get(review))
        .route("/settlements/{id}", get(settlement));
    if s.clock.is_test() {
        protected = protected.route("/clock", get(get_clock).put(set_clock));
    }
    protected
        .route_layer(middleware::from_fn_with_state(keys, require_key))
        .layer(middleware::map_response(private_cache))
        .route("/health/live", get(telco_service::health::live))
        .route(
            "/health",
            get(|State(s):State<App>| async move { Json(serde_json::json!({"status":"ok","service":"accountingd","clock":if s.clock.is_test() {"test"} else {"system"}})) }),
        )
        .route(
            "/health/ready",
            get(|State(s): State<App>| async move { telco_service::health::ready(&s.pool).await }),
        )
        .route(
            "/openapi.yaml",
            get(|| async {
                (
                    [(axum::http::header::CONTENT_TYPE, "application/yaml")],
                    include_str!("../openapi.yaml"),
                )
            }),
        )
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(s)
}

async fn private_cache(mut response: axum::response::Response) -> axum::response::Response {
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn get_clock(State(s): State<App>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"kind":"test","today":s.today().to_string()}))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetClock {
    #[serde(with = "telco_core::period::date_str")]
    today: time::Date,
}
async fn set_clock(
    State(s): State<App>,
    Body(cmd): Body<SetClock>,
) -> Result<Json<serde_json::Value>, Problem> {
    s.clock.set(cmd.today);
    prepaid_control::rollover(&s).await?;
    Ok(get_clock(State(s)).await)
}

fn invalid() -> Problem {
    Problem::invalid(
        "booking.invalid",
        "Buchungsbeleg oder Soll/Haben-Summe ungültig.",
    )
}
fn money(v: &str) -> Result<Decimal, Problem> {
    v.parse::<Decimal>()
        .ok()
        .filter(|v| v.round_dp(2) == *v)
        .ok_or_else(invalid)
}
fn validate(b: &Booking) -> Result<Decimal, Problem> {
    let d = &b.draft;
    let gross = money(&b.gross)?;
    if d.key != d.reference
        || !matches!(d.kind.as_str(), "invoice" | "final" | "credit-note")
        || (d.kind == "credit-note") != b.cites.is_some()
        || !d
            .reference
            .starts_with(if b.cites.is_some() { "ST-" } else { "RE-" })
        || d.sha256.len() != 64
        || !d.sha256.bytes().all(|x| x.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    let account = receivable(b.account);
    let mut total = Decimal::ZERO;
    let mut ar = Decimal::ZERO;
    for p in &d.postings {
        let amount = money(&p.amount)?;
        if amount.is_sign_negative()
            || !(p.account == account
                || p.account == telco_service::finance::REVENUE
                || p.account.starts_with("Liabilities:VAT:R"))
        {
            return Err(invalid());
        }
        let signed = if matches!(p.side, Leg::Debit) {
            amount
        } else {
            -amount
        };
        total = total.checked_add(signed).ok_or_else(invalid)?;
        if p.account == account {
            ar = ar.checked_add(signed).ok_or_else(invalid)?;
        }
    }
    if !total.is_zero() || ar != gross || d.postings.is_empty() {
        return Err(invalid());
    }
    if d.date.year() < 2000
        || (!empty_draft(d)
            && !doubleentry::validate(&ledger::build_entry(d).map_err(|_| invalid())?).is_empty())
    {
        return Err(invalid());
    }
    Ok(gross)
}

fn empty_draft(d: &Draft) -> bool {
    d.postings
        .iter()
        .all(|p| money(&p.amount).is_ok_and(|n| n.is_zero()))
}

async fn write_lock(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(9404001)")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
async fn locked(pool: &PgPool) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Problem> {
    let mut tx = write_lock(pool).await?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM migration_receipt r WHERE NOT EXISTS(SELECT FROM migration_reconciled c WHERE c.digest=r.digest))"
    ).fetch_one(&mut *tx).await? {
        return Err(Problem::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "migration.pending", "Abgleich der Eröffnungsbuchungen ausstehend."));
    }
    Ok(tx)
}
async fn enqueue(c: &mut PgConnection, d: &Draft) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO postings(draft) VALUES($1)")
        .bind(sqlx::types::Json(d))
        .execute(c)
        .await?;
    Ok(())
}
/// A committed outbox row survives a journal outage. Recording its key twice has one effect.
pub async fn flush(s: &App) -> Result<(), Problem> {
    flush_journal(&s.pool, &s.journal).await
}

async fn flush_journal(pool: &PgPool, journal: &ledger::Handle) -> Result<(), Problem> {
    loop {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(9404002)")
            .execute(&mut *tx)
            .await?;
        let row: Option<(i64, sqlx::types::Json<Draft>)> = sqlx::query_as(
            "SELECT seq,draft FROM postings WHERE journal_entry IS NULL ORDER BY seq LIMIT 1 FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((seq, draft)) = row else {
            tx.commit().await?;
            return Ok(());
        };
        let entry = ledger::post(journal, &draft).await.map_err(|_| {
            Problem::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "ledger.unavailable",
                "Journalbuchung ausstehend.",
            )
        })?;
        sqlx::query("UPDATE postings SET journal_entry=$2 WHERE seq=$1")
            .bind(seq)
            .bind(Uuid::from_bytes(*entry.as_bytes()))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
}

async fn book(
    State(s): State<App>,
    Body(b): Body<Booking>,
) -> Result<axum::http::StatusCode, Problem> {
    let gross = validate(&b)?;
    let mut tx = locked(&s.pool).await?;
    if let Some(original) = b.cites {
        let (account, original_gross): (Uuid, Decimal) =
            sqlx::query_as("SELECT account,gross FROM documents WHERE id=$1 AND cites IS NULL")
                .bind(original)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| {
                    Problem::new(
                        axum::http::StatusCode::SERVICE_UNAVAILABLE,
                        "booking.original-pending",
                        "Ursprungsrechnung noch nicht gebucht.",
                    )
                })?;
        if account != b.account || original_gross != -gross {
            return Err(invalid());
        }
    }
    let rf = if b.cites.is_none() {
        Some(telco_core::document::rf_reference(&b.draft.reference)?)
    } else {
        None
    };
    let content = serde_json::to_value(&b).map_err(|_| invalid())?;
    let inserted=sqlx::query("INSERT INTO documents(id,account,number,cites,gross,rf,booking) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING").bind(b.bill).bind(b.account).bind(&b.draft.reference).bind(b.cites).bind(gross).bind(&rf).bind(&content).execute(&mut *tx).await?.rows_affected();
    if inserted == 0 {
        let same: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM documents WHERE id=$1 AND booking=$2)")
                .bind(b.bill)
                .bind(content)
                .fetch_one(&mut *tx)
                .await?;
        if !same {
            return Err(Problem::conflict(
                "booking.conflict",
                "Belegkennung bereits mit anderem Inhalt gebucht.",
            ));
        }
    } else if !empty_draft(&b.draft) {
        enqueue(&mut tx, &b.draft).await?;
    }
    tx.commit().await?;
    flush(&s).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

async fn balance(State(s): State<App>, Id(id): Id) -> Result<Json<String>, Problem> {
    flush(&s).await?;
    let balance = ledger::balance(&s.journal, id).await.map_err(|_| {
        Problem::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "ledger.unavailable",
            "Journal nicht erreichbar.",
        )
    })?;
    Ok(Json(format!("{balance:.2}")))
}

#[derive(Serialize, Default)]
struct ImportResult {
    matched: usize,
    review: usize,
    duplicates: usize,
    skipped: usize,
}

async fn import(
    State(s): State<App>,
    axum::Extension(caller): axum::Extension<telco_service::auth::Caller>,
    body: Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Result<Json<ImportResult>, Problem> {
    let body = body.map_err(|e| {
        Problem::new(
            e.status(),
            "bank.body",
            "Bankdatei nicht lesbar oder größer als 2 MiB.",
        )
    })?;
    let xml = std::str::from_utf8(&body)
        .map_err(|_| Problem::invalid("bank.invalid", "UTF-8 erforderlich."))?;
    let (credits, skipped) = camt::read(xml, &s.iban)?;
    let mut result = ImportResult {
        skipped,
        ..Default::default()
    };
    let mut tx = locked(&s.pool).await?;
    for credit in credits {
        let id = sha2::Sha256::digest(format!("{}:{}", s.iban, credit.bank_ref))
            .iter()
            .fold(String::with_capacity(64), |mut out, byte| {
                use std::fmt::Write;
                let _ = write!(out, "{byte:02x}");
                out
            });
        let prev: Option<(Decimal, time::Date, Option<String>)> =
            sqlx::query_as("SELECT amount,booked_on,rf FROM receipts WHERE id=$1")
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some((amount, day, rf)) = prev {
            if amount != credit.amount || day != credit.day || rf != credit.rf {
                return Err(Problem::conflict(
                    "bank.conflict",
                    "Abweichende Buchung zur selben Bankreferenz.",
                ));
            }
            result.duplicates += 1;
            continue;
        }
        let found:Option<(Uuid,Uuid,Decimal)>=sqlx::query_as("SELECT s.id,s.account,s.gross+s.credits-s.paid FROM settlement s JOIN documents d ON s.id=d.id WHERE d.rf=$1").bind(&credit.rf).fetch_optional(&mut *tx).await?;
        let (invoice, counter, reason) = match found {
            Some((id, account, due)) if due >= credit.amount => {
                (Some(id), receivable(account), "matched")
            }
            Some(_) => (None, "Liabilities:Unapplied".into(), "amount-exceeds-due"),
            None => (
                None,
                "Liabilities:Unapplied".into(),
                match &credit.rf {
                    None => "no-unique-reference",
                    Some(reference) => {
                        let enrolled: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT FROM prepaid_wallets WHERE rf=$1 AND enrolled_on<=$2)",
                        )
                        .bind(reference)
                        .bind(credit.day)
                        .fetch_one(&mut *tx)
                        .await?;
                        if enrolled {
                            "prepaid-reference"
                        } else {
                            "unknown-reference"
                        }
                    }
                },
            ),
        };
        sqlx::query("INSERT INTO receipts(id,bank_ref,amount,booked_on,rf,reason,invoice,imported_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(&id).bind(&credit.bank_ref).bind(credit.amount).bind(credit.day).bind(&credit.rf).bind(reason).bind(invoice).bind(&caller.name).execute(&mut *tx).await?;
        let amount = format!("{:.2}", credit.amount);
        let draft = Draft {
            key: format!("payment-{id}"),
            date: credit.day,
            kind: "payment".into(),
            reference: id,
            sha256: String::new(),
            postings: vec![
                Posting {
                    account: "Assets:Bank".into(),
                    side: Leg::Debit,
                    amount: amount.clone(),
                },
                Posting {
                    account: counter,
                    side: Leg::Credit,
                    amount,
                },
            ],
        };
        enqueue(&mut tx, &draft).await?;
        if invoice.is_some() {
            result.matched += 1;
        } else {
            result.review += 1;
        }
    }
    tx.commit().await?;
    flush(&s).await?;
    Ok(Json(result))
}

#[derive(Serialize, sqlx::FromRow)]
struct Receipt {
    id: String,
    bank_ref: String,
    #[serde(with = "telco_core::period::date_str")]
    booked_on: time::Date,
    #[serde(with = "telco_core::money::cents")]
    amount: Decimal,
    reason: String,
}
#[derive(serde::Deserialize)]
struct ReviewPage {
    before: Option<i64>,
}

async fn review(
    State(s): State<App>,
    Params(page): Params<ReviewPage>,
) -> Result<Json<serde_json::Value>, Problem> {
    let mut rows: Vec<(i64, String, String, time::Date, Decimal, String)> = sqlx::query_as(
        "SELECT seq,id,bank_ref,booked_on,amount,reason FROM receipts r WHERE invoice IS NULL AND NOT EXISTS (SELECT FROM prepaid_movements m WHERE m.key='fund:' || r.id) AND ($1::bigint IS NULL OR seq < $1) ORDER BY seq DESC LIMIT 101"
    ).bind(page.before).fetch_all(&s.pool).await?;
    let more = rows.len() > 100;
    rows.truncate(100);
    let next = rows.last().filter(|_| more).map(|row| row.0.to_string());
    let items: Vec<_> = rows
        .into_iter()
        .map(|(_, id, bank_ref, booked_on, amount, reason)| Receipt {
            id,
            bank_ref,
            booked_on,
            amount,
            reason,
        })
        .collect();
    Ok(Json(serde_json::json!({"items":items,"next":next})))
}
async fn settlement(State(s): State<App>, Id(id): Id) -> Result<Json<serde_json::Value>, Problem> {
    let mut tx = s.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let (gross, paid, credits): (Decimal, Decimal, Decimal) =
        sqlx::query_as("SELECT gross,paid,credits FROM settlement WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Problem::not_found("Buchungsbeleg"))?;
    let rows:Vec<Receipt>=sqlx::query_as("SELECT id,bank_ref,booked_on,amount,reason FROM receipts WHERE invoice=$1 ORDER BY booked_on,id").bind(id).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(
        serde_json::json!({"gross":format!("{gross:.2}"),"paid":format!("{paid:.2}"),"credits":format!("{credits:.2}"),"open":format!("{:.2}",gross+credits-paid),"payments":rows}),
    ))
}

#[cfg(test)]
mod tests {
    use super::ROUTES;
    use std::collections::BTreeSet;
    const OPENAPI: &str = include_str!("../openapi.yaml");
    /// `(METHOD, /path)` pairs under `paths:` in the `OpenAPI` document.
    fn openapi_routes() -> BTreeSet<(String, String)> {
        let mut out = BTreeSet::new();
        let mut in_paths = false;
        let mut path = String::new();
        for line in OPENAPI.lines() {
            if line.starts_with("paths:") {
                in_paths = true;
                continue;
            }
            if !in_paths {
                continue;
            }
            if let Some(p) = line.strip_prefix("  /") {
                path = format!("/{}", p.trim_end_matches(':'));
            } else if let Some(m) = line.strip_prefix("    ").and_then(|l| l.strip_suffix(':'))
                && ["get", "post", "put", "patch", "delete"].contains(&m)
            {
                out.insert((m.to_uppercase(), path.clone()));
            }
        }
        out
    }

    #[test]
    fn the_openapi_paths_are_exactly_the_route_table() {
        let table: BTreeSet<(String, String)> = ROUTES
            .iter()
            .map(|(m, p)| ((*m).to_owned(), (*p).to_owned()))
            .collect();
        assert_eq!(openapi_routes(), table);
    }
}

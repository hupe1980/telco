//! Bill documents.
//!
//! The seal builds a bill's document from the account as it is on that day and stores
//! it in the sealed, hashed content; [`html`], [`pdf`] and [`xml`] render that stored
//! document and never re-read the customer or the configuration. A PDF and an e-invoice
//! are rendered at most once: the first rendering is stored with its SHA-256 in the
//! append-only `bill_files` and served from there.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use telco_core::bill::BillCharge;
use telco_core::contract::Terms;
use telco_core::document::{BillDocument, BillInput, Cited, DocumentKind, Issuer, Recipient};
use telco_core::{Period, Refusal, Totals};
use time::Date;
use uuid::Uuid;

use crate::problem::Problem;
use crate::projection::{Account, Contract};

/// What a bill's document needs besides the bill itself, read in the seal transaction.
pub struct Context {
    /// The customer as of the seal.
    pub recipient: Recipient,
    /// How the account pays.
    pub payment: telco_core::document::PaymentMethod,
    /// Days until due.
    pub payment_terms_days: u16,
    /// Terms of the account's effective consumer contracts.
    pub contracts: Vec<Terms>,
    /// Product per subscription id.
    pub products: BTreeMap<String, String>,
    /// The previous invoice's document.
    pub previous: Option<BillDocument>,
}

/// Reads the document context of `account` from the projection.
pub async fn context(conn: &mut PgConnection, account: Uuid) -> Result<Context, Problem> {
    let a: Account = sqlx::query_as("SELECT * FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_one(&mut *conn)
        .await?;
    let contracts: Vec<Contract> = sqlx::query_as(
        "SELECT * FROM contracts WHERE billing_account_id = $1 AND consumer AND state = 'effective' ORDER BY start_on, id",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    let products: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT s.id, s.product FROM subscriptions s JOIN contracts c ON c.id = s.contract_id
         WHERE c.billing_account_id = $1",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    let previous: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT content->'document' FROM bills
         WHERE billing_account_id = $1 AND kind <> 'credit-note' ORDER BY period DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    Ok(Context {
        recipient: a.recipient(),
        payment: a.payment(),
        payment_terms_days: u16::try_from(a.payment_terms_days).unwrap_or(14),
        contracts: contracts.iter().map(Contract::terms).collect(),
        products: products
            .into_iter()
            .map(|(id, p)| (id.to_string(), p))
            .collect(),
        previous: previous.and_then(|v| serde_json::from_value(v).ok()),
    })
}

/// What one bill puts into its document.
pub struct Sealing<'a> {
    /// Invoice, final or credit note.
    pub kind: DocumentKind,
    /// The number.
    pub number: &'a str,
    /// The seal date.
    pub issued: Date,
    /// The month billed.
    pub period: Period,
    /// The cancelled bill.
    pub cites: Option<Cited>,
    /// The charges.
    pub charges: &'a [BillCharge],
    /// The totals.
    pub totals: &'a Totals,
    /// The following month, an estimate.
    pub next: Option<telco_core::document::NextBill>,
}

/// Builds the document of a bill being sealed.
pub fn build(issuer: &Issuer, ctx: &Context, s: &Sealing<'_>) -> Result<BillDocument, Refusal> {
    telco_core::document::bill(&BillInput {
        kind: s.kind,
        number: s.number,
        issued: s.issued,
        cites: s.cites.clone(),
        issuer,
        recipient: &ctx.recipient,
        payment: &ctx.payment,
        payment_terms_days: ctx.payment_terms_days,
        charges: s.charges,
        totals: s.totals,
        products: &ctx.products,
        contracts: &ctx.contracts,
        previous: ctx.previous.as_ref(),
        period: s.period,
        next: s.next.clone(),
    })
}

/// Builds a provisional document and proves its e-invoice before a number is spent.
/// Returns why the bill must wait — a refusal code and the failed e-invoice rules — or
/// `None` when it can be numbered.
pub fn hold_reason(
    issuer: &Issuer,
    ctx: &Context,
    s: &Sealing<'_>,
) -> Option<(&'static str, Vec<String>)> {
    match build(issuer, ctx, s) {
        Err(refusal) => Some((refusal.code, Vec::new())),
        Ok(doc) => check_einvoice(&doc)
            .err()
            .map(|e| ("bill.einvoice-invalid", e.rules)),
    }
}

/// Validates a business bill's e-invoice; the error lists the failed rules.
pub fn check_einvoice(doc: &BillDocument) -> Result<(), telco_render::RenderError> {
    if telco_render::einvoice::format_of(doc).is_none() {
        return Ok(());
    }
    telco_render::einvoice::prove(doc).map(|_| ())
}

/// The stored document of a sealed bill.
pub async fn document(pool: &PgPool, id: Uuid) -> Result<BillDocument, Problem> {
    let v: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT content->'document' FROM bills WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let v = v.ok_or_else(|| Problem::not_found("bill"))?;
    serde_json::from_value(v).map_err(|e| {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            format!("a stored document does not decode: {e}"),
        )
    })
}

/// The bill as HTML, from its stored document.
pub async fn html(pool: &PgPool, id: Uuid) -> Result<String, Problem> {
    Ok(telco_render::html::bill(&document(pool, id).await?))
}

/// A rendered file: bytes and media type.
pub struct File {
    /// The bytes as first rendered.
    pub bytes: Vec<u8>,
    /// Its media type.
    pub media_type: String,
    /// Its SHA-256.
    pub sha256: String,
}

async fn stored(pool: &PgPool, id: Uuid, format: &str) -> Result<Option<File>, Problem> {
    let row: Option<(Vec<u8>, String, String)> = sqlx::query_as(
        "SELECT bytes, media_type, sha256 FROM bill_files WHERE bill_id = $1 AND format = $2",
    )
    .bind(id)
    .bind(format)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(bytes, media_type, sha256)| File {
        bytes,
        media_type,
        sha256,
    }))
}

async fn render_once(
    pool: &PgPool,
    id: Uuid,
    format: &'static str,
    media_type: &'static str,
    today: Date,
    work: impl FnOnce(BillDocument) -> Result<Vec<u8>, telco_render::RenderError> + Send + 'static,
) -> Result<File, Problem> {
    if let Some(f) = stored(pool, id, format).await? {
        return Ok(f);
    }
    let doc = document(pool, id).await?;
    let bytes = telco_service::slots::bounded(move || work(doc)).await?;
    let sha256 = Sha256::digest(&bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
    // Renderings are deterministic, so a concurrent first rendering wrote the same bytes.
    sqlx::query(
        "INSERT INTO bill_files (bill_id, format, media_type, bytes, sha256, created_on)
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (bill_id, format) DO NOTHING",
    )
    .bind(id)
    .bind(format)
    .bind(media_type)
    .bind(&bytes)
    .bind(&sha256)
    .bind(today)
    .execute(pool)
    .await?;
    stored(pool, id, format)
        .await?
        .ok_or_else(|| Problem::not_found("bill file"))
}

/// The bill's PDF: stored at the first request, the stored bytes afterwards.
pub async fn pdf(
    pool: &PgPool,
    id: Uuid,
    today: Date,
    portal: Option<String>,
) -> Result<File, Problem> {
    render_once(pool, id, "pdf", "application/pdf", today, move |doc| {
        telco_render::einvoice::pdf_with_portal(&doc, portal.as_deref())
    })
    .await
}

/// The business bill's e-invoice XML (XRechnung UBL or ZUGFeRD CII).
pub async fn xml(pool: &PgPool, id: Uuid, today: Date) -> Result<File, Problem> {
    let doc = document(pool, id).await?;
    if telco_render::einvoice::format_of(&doc).is_none() {
        return Err(Problem::conflict(
            "bill.no-einvoice",
            "consumer bills carry no e-invoice; fetch the PDF or the HTML",
        ));
    }
    render_once(pool, id, "xml", "application/xml", today, |doc| {
        telco_render::einvoice::xml(&doc).map(String::into_bytes)
    })
    .await
}

/// The open month of `account` as the bill page, marked „Vorschau": composed as the next
/// seal would compose it, never stored, without a number or a payment request.
pub async fn preview_html(
    pool: &PgPool,
    books: &crate::books::Registry,
    issuer: &Issuer,
    account: Uuid,
    period: Period,
    today: Date,
) -> Result<String, Problem> {
    let composed = crate::billing::open_bill(pool, books, account, period).await?;
    let mut conn = pool.acquire().await?;
    let ctx = context(&mut conn, account).await?;
    let doc = build(
        issuer,
        &ctx,
        &Sealing {
            kind: DocumentKind::Invoice,
            number: "Vorschau",
            issued: today,
            period,
            cites: None,
            charges: &composed.charges,
            totals: &composed.totals,
            next: None,
        },
    )?;
    Ok(telco_render::html::preview(&doc))
}

//! The bill as the customer reads it: HTML, PDF and the e-invoice.

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, ETAG};
use axum::response::{IntoResponse, Response};

use super::{AppState, Id, Params};
use crate::documents::{self, File};
use crate::problem::Problem;

const HTML: &str = "text/html; charset=utf-8";

fn html(body: String) -> Response {
    (
        [(CONTENT_TYPE, HTML), (CACHE_CONTROL, "private, no-store")],
        body,
    )
        .into_response()
}

fn file(f: File, name: &str) -> Response {
    (
        [
            (CONTENT_TYPE, f.media_type),
            (ETAG, format!("\"{}\"", f.sha256)),
            (CONTENT_DISPOSITION, format!("inline; filename=\"{name}\"")),
            (CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        f.bytes,
    )
        .into_response()
}

async fn number(s: &AppState, id: uuid::Uuid) -> Result<String, Problem> {
    sqlx::query_scalar::<_, String>("SELECT number FROM bills WHERE id = $1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(|| Problem::not_found("bill"))
}

/// The bill as an accessible HTML page.
pub async fn bill_html(State(s): State<AppState>, Id(id): Id) -> Result<Response, Problem> {
    Ok(html(documents::html(&s.pool, id).await?))
}

/// The bill as PDF/UA-1 and PDF/A-3b; business bills with the e-invoice embedded.
pub async fn bill_pdf(State(s): State<AppState>, Id(id): Id) -> Result<Response, Problem> {
    let f = documents::pdf(&s.pool, id, s.today(), s.books.invoice_url(id)).await?;
    Ok(file(f, &format!("{}.pdf", number(&s, id).await?)))
}

/// The business bill's e-invoice: XRechnung (UBL) or ZUGFeRD (CII).
pub async fn bill_xml(State(s): State<AppState>, Id(id): Id) -> Result<Response, Problem> {
    let f = documents::xml(&s.pool, id, s.today()).await?;
    Ok(file(f, &format!("{}.xml", number(&s, id).await?)))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewQuery {
    period: Option<telco_core::Period>,
}

/// The open month as the bill page, marked „Vorschau" (default: next month).
pub async fn open_bill_html(
    State(s): State<AppState>,
    Id(id): Id,
    Params(q): Params<PreviewQuery>,
) -> Result<Response, Problem> {
    let period = q
        .period
        .unwrap_or_else(|| telco_core::Period::containing(s.today()).next());
    Ok(html(
        documents::preview_html(&s.pool, &s.books, &s.issuer, id, period, s.today()).await?,
    ))
}

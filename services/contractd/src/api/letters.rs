//! The renewal notice as HTML and PDF.

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{IntoResponse, Response};
use telco_service::problem::Problem;

use super::{AppState, Id};
use crate::letters;

/// The renewal notice as HTML.
pub async fn renewal_notice_html(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Response, Problem> {
    let letter = letters::renewal_notice(&s.pool, &s.operator, id, s.today()).await?;
    Ok((
        [
            (CONTENT_TYPE, "text/html; charset=utf-8"),
            (CACHE_CONTROL, "private, no-store"),
        ],
        telco_render::html::letter(&letter),
    )
        .into_response())
}

/// The renewal notice as PDF/UA-1 and PDF/A-3b.
pub async fn renewal_notice_pdf(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Response, Problem> {
    let letter = letters::renewal_notice(&s.pool, &s.operator, id, s.today()).await?;
    let name = format!("Verlaengerungshinweis-{}.pdf", letter.date);
    let bytes = letters::pdf(letter).await?;
    Ok((
        [
            (CONTENT_TYPE, "application/pdf".to_owned()),
            (CONTENT_DISPOSITION, format!("inline; filename=\"{name}\"")),
            (CACHE_CONTROL, "private, no-store".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

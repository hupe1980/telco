use axum::extract::State;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};

use super::{AppState, Body};
use crate::problem::Problem;
use crate::signup::{self, Signup};
use telco_service::auth::Caller;

/// `POST /signups`: 201 when taken, 200 for a probe, 200 with `Idempotent-Replayed` when
/// the same order was taken before.
pub async fn create(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Body(n): Body<Signup>,
) -> Result<Response, Problem> {
    let probe = n.probe;
    let o = signup::signup(&s.pool, s.today(), &s.issuer, &caller.name, n).await?;
    let status = if o.replayed || probe {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    let mut res = (status, Json(o.answer)).into_response();
    if o.replayed {
        res.headers_mut()
            .insert("idempotent-replayed", HeaderValue::from_static("true"));
    }
    Ok(res)
}

//! Request extractors: strict JSON bodies, path ids, query parameters — every rejection a
//! problem, never plain text.

use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::problem::Problem;

/// The largest request body accepted.
pub const BODY_LIMIT: usize = 64 * 1024;
/// The largest page of a list or feed.
pub const PAGE_LIMIT: i64 = 500;

/// A JSON body that refuses unknown fields and maps every rejection to a problem.
pub struct Body<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Body<T> {
    type Rejection = Problem;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(v) = Json::<T>::from_request(req, state)
            .await
            .map_err(|e: JsonRejection| Problem::from(e))?;
        Ok(Self(v))
    }
}

/// `value` read as `T`, a refusal under `code` located below `at` (a JSON pointer such as
/// `/data`): for a member a body carries as raw JSON and reads once it knows its shape.
///
/// # Errors
///
/// A problem naming where `value` does not fit `T`.
pub fn typed<T: DeserializeOwned>(
    value: serde_json::Value,
    at: &str,
    code: &'static str,
) -> Result<T, Problem> {
    serde_path_to_error::deserialize(value).map_err(|e| Problem::data_error(&e, code).pointer(at))
}

/// A path id; a malformed id is simply not found.
pub struct Id(pub Uuid);

impl<S: Send + Sync> FromRequestParts<S> for Id {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Path::<Uuid>::from_request_parts(parts, state)
            .await
            .map(|p| Self(p.0))
            .map_err(|_: PathRejection| Problem::not_found("resource"))
    }
}

/// Query parameters with problems instead of plain-text rejections.
pub struct Params<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequestParts<S> for Params<T> {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        axum::extract::Query::<T>::from_request_parts(parts, state)
            .await
            .map(|q| Self(q.0))
            .map_err(|_: QueryRejection| {
                Problem::invalid(
                    "request.invalid",
                    "Ein Abfrageparameter fehlt oder ist ungültig.",
                )
            })
    }
}

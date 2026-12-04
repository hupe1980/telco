//! Map only declared customer operations to owner paths. Relay no browser credentials except the bearer.
use super::{App, invalid, missing, unavailable};
use axum::{
    body::{Body, Bytes},
    extract::Query,
    http::{HeaderMap, HeaderName, StatusCode, Uri, header, request::Parts},
    response::{IntoResponse, Response},
};
use reqwest::Url;
use std::collections::{BTreeMap, BTreeSet};
use telco_service::problem::Problem;
use uuid::Uuid;

pub(super) type Pairs = Vec<(String, String)>;

pub(super) fn query(route: &str, uri: &Uri) -> Result<Pairs, Problem> {
    let Query(pairs) = Query::<Pairs>::try_from_uri(uri).map_err(|_| invalid())?;
    let mut seen = BTreeSet::new();
    for (key, value) in &pairs {
        let allowed = match (route, key.as_str()) {
            ("/billing" | "/overview" | "/bills/{id}", "lang") => {
                matches!(value.as_str(), "de" | "de-easy" | "en")
            }
            ("/bills/{id}/itemisation", "format") => matches!(value.as_str(), "json" | "pdf"),
            ("/bills/{id}/original", "format") => matches!(value.as_str(), "html" | "pdf"),
            ("/preview", "subscription" | "plan" | "from") => true,
            ("/mailbox/{ref}/read", "version") => {
                matches!(
                    value.as_str(),
                    "issued" | "received" | "answered" | "requested" | "confirmed"
                )
            }
            _ => false,
        };
        if !allowed || !seen.insert(key) {
            return Err(invalid());
        }
    }
    Ok(pairs)
}

pub(super) fn destination<'a>(
    s: &'a App,
    route: &str,
    params: &BTreeMap<String, String>,
    mut query: Pairs,
) -> Result<(&'a Url, String, Pairs), Problem> {
    if route == "/bills/{id}/itemisation" {
        let id = params
            .get("id")
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(missing)?;
        return Ok((&s.usage, format!("/evn/bills/{id}"), query));
    }
    if let Some(reference) = params.get("ref") {
        let (kind, id) = reference.split_once(':').ok_or_else(missing)?;
        let id = Uuid::parse_str(id).map_err(|_| missing())?;
        let version = query.first().map(|(_, v)| v.as_str());
        let origin = match (kind, version) {
            ("bill", None | Some("issued")) | ("objection", Some("received" | "answered")) => {
                &s.billing
            }
            ("block", Some("requested" | "confirmed")) | ("cancellation" | "notice", None) => {
                query.push(("kind".into(), kind.into()));
                &s.service
            }
            ("bill" | "objection" | "block" | "cancellation" | "notice", _) => {
                return Err(invalid());
            }
            _ => return Err(missing()),
        };
        return Ok((origin, format!("/selfcare/mailbox/{id}/read"), query));
    }
    let origin = if route == "/service" || route.starts_with("/subscriptions/") {
        &s.service
    } else {
        &s.billing
    };
    let mut path = format!("/selfcare{route}");
    for (key, value) in params {
        let id = Uuid::parse_str(value).map_err(|_| missing())?;
        path = path.replace(&format!("{{{key}}}"), &id.to_string());
    }
    Ok((origin, path, query))
}

pub(super) async fn send(
    s: &App,
    origin: &Url,
    path: &str,
    query: &Pairs,
    parts: &Parts,
    body: Bytes,
) -> Result<reqwest::Response, Problem> {
    let url = url(origin, path, query)?;
    let mut req = s
        .http
        .request(parts.method.clone(), url)
        .header(header::AUTHORIZATION, &parts.headers[header::AUTHORIZATION]);
    for name in [
        header::CONTENT_TYPE,
        header::ACCEPT,
        HeaderName::from_static("idempotency-key"),
        HeaderName::from_static(telco_service::provenance::HEADER),
    ] {
        if let Some(value) = parts.headers.get(&name) {
            req = req.header(name, value);
        }
    }
    let response = req.body(body).send().await.map_err(|_| unavailable())?;
    if response.status().is_redirection() {
        return Err(unavailable());
    }
    Ok(response)
}
pub(super) fn url(origin: &Url, path: &str, query: &[(String, String)]) -> Result<Url, Problem> {
    let mut url = origin.join(path).map_err(|_| unavailable())?;
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url)
}

pub(super) fn response(upstream: reqwest::Response) -> Response {
    let is_problem = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next() == Some("application/problem+json"));
    if upstream.status().is_server_error() && !is_problem {
        return unavailable().into_response();
    }
    let status = upstream.status();
    let mut headers = HeaderMap::new();
    for key in [
        header::CONTENT_TYPE,
        header::CONTENT_DISPOSITION,
        header::ETAG,
        header::CONTENT_LENGTH,
        header::RETRY_AFTER,
    ] {
        if let Some(value) = upstream.headers().get(&key) {
            headers.insert(key, value.clone());
        }
    }
    // Owner errors, JSON, HTML and the immutable PDF travel with their original bytes.
    if status == StatusCode::NO_CONTENT {
        return (status, headers).into_response();
    }
    (status, headers, Body::new(reqwest::Body::from(upstream))).into_response()
}

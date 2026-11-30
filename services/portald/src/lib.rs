//! A stateless customer API. Credentials, access checks and command receipts belong to the owners.
mod mailbox;
mod relay;

use axum::{
    Json, Router,
    body::Body,
    extract::{MatchedPath, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{MethodFilter, get, on},
};
use reqwest::Url;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use telco_service::problem::Problem;
use uuid::Uuid;

pub const OPENAPI: &str = include_str!("../openapi.yaml");
pub const PREFIX: &str = "/api/v1/portal";
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/health/live"),
    ("GET", "/health/ready"),
    ("GET", "/api/v1/portal/openapi.yaml"),
    ("GET", "/api/v1/portal/overview"),
    ("GET", "/api/v1/portal/mailbox"),
    ("GET", "/api/v1/portal/billing"),
    ("GET", "/api/v1/portal/service"),
    ("GET", "/api/v1/portal/preview"),
    ("GET", "/api/v1/portal/bills/{id}"),
    ("GET", "/api/v1/portal/bills/{id}/original"),
    ("GET", "/api/v1/portal/bills/{id}/itemisation"),
    ("PUT", "/api/v1/portal/bills/{id}/objections/{case_id}"),
    ("POST", "/api/v1/portal/bills/{id}/verification"),
    ("DELETE", "/api/v1/portal/bills/{id}/verification"),
    ("GET", "/api/v1/portal/subscriptions/{id}/outages/{case}"),
    (
        "GET",
        "/api/v1/portal/subscriptions/{id}/outages/{case}/claims/{request}",
    ),
    (
        "PUT",
        "/api/v1/portal/subscriptions/{id}/outages/{case}/claims/{request}",
    ),
    ("PUT", "/api/v1/portal/subscriptions/{id}/blocks/{request}"),
    ("PUT", "/api/v1/portal/mailbox/{ref}/read"),
];

#[derive(Clone)]
pub struct App {
    billing: Url,
    service: Url,
    usage: Url,
    http: reqwest::Client,
}
impl App {
    pub fn new(
        billing: &str,
        service: &str,
        usage: &str,
        environment: telco_service::config::Environment,
    ) -> Result<Self, String> {
        let origin = |raw: &str| -> Result<Url, String> {
            let url = Url::parse(raw).map_err(|_| "invalid upstream origin")?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.path() != "/"
                || url.fragment().is_some()
                || url.query().is_some()
            {
                return Err(
                    "upstream must be an HTTP(S) origin without user information, path or query"
                        .into(),
                );
            }
            let loopback = url.host_str().is_some_and(|host| {
                host == "localhost"
                    || host
                        .trim_matches(&['[', ']'][..])
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            });
            if environment == telco_service::config::Environment::Production
                && url.scheme() == "http"
                && !loopback
            {
                return Err("production upstreams require HTTPS outside loopback".into());
            }
            Ok(url)
        };
        Ok(Self {
            billing: origin(billing)?,
            service: origin(service)?,
            usage: origin(usage)?,
            http: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .connect_timeout(Duration::from_secs(2))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "could not initialize HTTP client")?,
        })
    }
}
/// Construct the routes specified in [`ROUTES`].
///
/// # Panics
/// If a route in the compile-time inventory declares an unsupported HTTP method.
pub fn router(app: App) -> Router {
    let mut router = Router::new();
    for &(method, path) in ROUTES {
        router = match path {
            "/health/live" => router.route(path, get(telco_service::health::live)),
            "/health/ready" => {
                router.route(path, get(|| async { Json(json!({"status":"ready"})) }))
            }
            "/api/v1/portal/openapi.yaml" => router.route(
                path,
                get(|| async { ([(header::CONTENT_TYPE, "application/yaml")], OPENAPI) }),
            ),
            _ => router.route(
                path,
                on(
                    MethodFilter::try_from(
                        Method::from_bytes(method.as_bytes()).expect("known HTTP method"),
                    )
                    .expect("supported method"),
                    private,
                ),
            ),
        };
    }
    router
        .fallback(|| async { missing() })
        .method_not_allowed_fallback(|| async {
            Problem::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "method-not-allowed",
                "Diese Methode ist hier nicht verfügbar.",
            )
        })
        .layer(middleware::map_response(|mut res: Response| async move {
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            res.headers_mut().insert(
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            );
            res.headers_mut().insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            res
        }))
        .with_state(app)
}
fn missing() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "not-found",
        "Der Beleg oder Anschluss wurde nicht gefunden.",
    )
}
fn invalid() -> Problem {
    Problem::invalid(
        "portal.invalid",
        "Bitte prüfen Sie Pfad, Parameter und Eingaben.",
    )
}
fn unavailable() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "portal.unavailable",
        "Die Daten sind vorübergehend nicht verfügbar.",
    )
}
fn bearer(headers: &HeaderMap) -> Result<HeaderValue, Problem> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next().filter(|v| {
        values.next().is_none()
            && v.to_str()
                .ok()
                .and_then(|s| s.strip_prefix("Bearer "))
                .is_some_and(|s| !s.is_empty() && !s.contains([' ', ',']))
    });
    value.cloned().ok_or_else(|| {
        Problem::new(
            StatusCode::UNAUTHORIZED,
            "auth.required",
            "Bitte melden Sie sich an.",
        )
    })
}

async fn private(
    State(s): State<App>,
    matched: MatchedPath,
    params: Result<Path<BTreeMap<String, String>>, axum::extract::rejection::PathRejection>,
    req: Request,
) -> Result<Response, Problem> {
    let (parts, body) = req.into_parts();
    let auth = bearer(&parts.headers)?;
    let Path(params) = params.map_err(|_| missing())?;
    let route = matched.as_str().strip_prefix(PREFIX).ok_or_else(missing)?;
    let query = relay::query(route, &parts.uri)?;
    let body = axum::body::to_bytes(body, telco_service::extract::BODY_LIMIT)
        .await
        .map_err(|_| {
            Problem::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request.too-large",
                "Die Eingabe ist zu groß.",
            )
        })?;
    let accepts_body = parts.method == Method::PUT
        && matches!(
            route,
            "/bills/{id}/objections/{case_id}"
                | "/subscriptions/{id}/blocks/{request}"
                | "/subscriptions/{id}/outages/{case}/claims/{request}"
        );
    if !body.is_empty() && !accepts_body {
        return Err(invalid());
    }
    if matches!(route, "/overview" | "/mailbox") {
        return aggregate(&s, route, &auth, &query).await;
    }
    let (origin, path, query) = relay::destination(&s, route, &params, query)?;
    let response = relay::send(&s, origin, &path, &query, &parts, body).await?;
    Ok(relay::response(response))
}

async fn aggregate(
    s: &App,
    route: &str,
    auth: &HeaderValue,
    query: &[(String, String)],
) -> Result<Response, Problem> {
    let (billing, service) = tokio::join!(
        section(s, &s.billing, "/selfcare/billing", auth, query),
        section(s, &s.service, "/selfcare/service", auth, &[])
    );
    let mut unavailable_sources = Vec::new();
    let mut section_value = |name, result| match result {
        Ok(value) => Ok(Some(value)),
        Err(problem)
            if matches!(
                Problem::status(&problem),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            ) =>
        {
            Err(problem)
        }
        Err(_) => {
            unavailable_sources.push(name);
            Ok(None)
        }
    };
    let billing = section_value("billing", billing)?;
    let service = section_value("service", service)?;
    if billing.is_none() && service.is_none() {
        return Err(unavailable());
    }
    if let (Some((a, _)), Some((b, _))) = (&billing, &service)
        && a != b
    {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "portal.account-mismatch",
            "Das Kundenkonto konnte nicht eindeutig zugeordnet werden.",
        ));
    }
    let billing = billing.map(|(_, v)| v);
    let service = service.map(|(_, v)| v);
    let value = if route == "/mailbox" {
        json!({"documents":mailbox::documents(billing.as_ref(),service.as_ref(),&mut unavailable_sources)?,"unavailable":unavailable_sources})
    } else {
        json!({"billing":billing,"service":service,"unavailable":unavailable_sources})
    };
    Ok(Json(value).into_response())
}
async fn section(
    s: &App,
    origin: &Url,
    path: &str,
    auth: &HeaderValue,
    query: &[(String, String)],
) -> Result<(Uuid, Value), Problem> {
    let res = s
        .http
        .get(relay::url(origin, path, query)?)
        .header(header::AUTHORIZATION, auth)
        .send()
        .await
        .map_err(|_| unavailable())?;
    match res.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => {
            return Err(Problem::new(
                StatusCode::UNAUTHORIZED,
                "auth.required",
                "Bitte melden Sie sich an.",
            ));
        }
        StatusCode::FORBIDDEN => {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "auth.forbidden",
                "Dieser Zugang ist für diese Daten nicht berechtigt.",
            ));
        }
        _ => return Err(unavailable()),
    }
    let body = Body::new(reqwest::Body::from(res));
    let bytes = axum::body::to_bytes(body, 16 * 1024 * 1024)
        .await
        .map_err(|_| unavailable())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    let account = value["account"]
        .as_str()
        .and_then(|a| a.parse().ok())
        .ok_or_else(unavailable)?;
    Ok((account, value))
}

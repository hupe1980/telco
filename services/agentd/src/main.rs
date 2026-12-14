//! Optional Desk colleague: words a rules briefing as a German reply draft.
//!
//! billd explains the line (`GET /bills/{id}/explanation`); only a confirmed briefing is
//! drafted, and a draft is shown only if every number in it occurs in the briefing. Drafts
//! are recorded once per bill, line, briefing and model in a durable journal.
mod drafter;
use std::{env, sync::Arc, time::Duration};

use agentplane::core::{Operator, Timestamp};
use agentplane::model::chat_completions::ChatCompletions;
use agentplane::prelude::*;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use drafter::{Drafter, MAX_DRAFT, SKILL, projection};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use telco_core::explain::{Briefing, Explanation, Verdict, check_draft};
use tokio::sync::Semaphore;
use uuid::Uuid;

const PATH: &str = "/drafts/{bill}/{line}";
#[cfg(test)]
const ROUTES: &[(&str, &str)] = &[("GET", PATH), ("PUT", PATH), ("DELETE", PATH)];

struct App {
    token: String,
    bill_token: String,
    bill_url: String,
    model: String,
    client: reqwest::Client,
    runtime: Arc<Runtime>,
    store: Arc<dyn JournalStore>,
    slots: Semaphore,
}
struct Problem(StatusCode, &'static str, &'static str);
const UPSTREAM: Problem = Problem(
    StatusCode::BAD_GATEWAY,
    "billing.unavailable",
    "Die Begründung der Rechnung ist nicht verfügbar.",
);
const JOURNAL: Problem = Problem(
    StatusCode::SERVICE_UNAVAILABLE,
    "draft.unavailable",
    "Der Entwurf ist nicht verfügbar.",
);
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        (
            self.0,
            [
                (header::CONTENT_TYPE, "application/problem+json"),
                (header::CACHE_CONTROL, "private, no-store"),
            ],
            Json(json!({"type":"about:blank","status":self.0.as_u16(),"code":self.1,"title":self.2,"detail":self.2})),
        )
            .into_response()
    }
}

async fn draft(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    method: Method,
    Path((bill, line)): Path<(String, String)>,
) -> Result<Response, Problem> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bool::from(app.token.as_bytes().ct_eq(token.as_bytes())) {
        return Err(Problem(
            StatusCode::UNAUTHORIZED,
            "auth.required",
            "Anmeldung erforderlich.",
        ));
    }
    let invalid = Problem(
        StatusCode::BAD_REQUEST,
        "draft.invalid",
        "Ungültige Rechnung oder Zeile.",
    );
    let id = Uuid::parse_str(&bill).map_err(|_| invalid)?;
    let line = line
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=10_000).contains(n))
        .ok_or(Problem(
            StatusCode::BAD_REQUEST,
            "draft.invalid",
            "Ungültige Rechnung oder Zeile.",
        ))?;
    let _slot = app.slots.try_acquire().map_err(|_| {
        Problem(
            StatusCode::TOO_MANY_REQUESTS,
            "draft.busy",
            "Bitte gleich erneut versuchen.",
        )
    })?;
    let response = app
        .client
        .get(format!("{}/bills/{id}/explanation", app.bill_url))
        .bearer_auth(&app.bill_token)
        .send()
        .await
        .map_err(|_| UPSTREAM)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Problem(
            StatusCode::NOT_FOUND,
            "bill.unknown",
            "Rechnung nicht gefunden.",
        ));
    }
    let explanation: Explanation = response
        .error_for_status()
        .map_err(|_| UPSTREAM)?
        .json()
        .await
        .map_err(|_| UPSTREAM)?;
    let briefing = explanation
        .lines
        .into_iter()
        .find(|b| b.line == line)
        .ok_or(Problem(
            StatusCode::NOT_FOUND,
            "line.unknown",
            "Diese Rechnung hat keine solche Zeile.",
        ))?;
    let mut result = if briefing.verdict == Verdict::Confirmed {
        run_state(&app, &method, id, &briefing).await?
    } else {
        // An unconfirmed line is never worded: the rules version says what is missing.
        json!({"status": "unavailable"})
    };
    result["briefing"] = json!(briefing);
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(result)).into_response())
}

async fn run_state(
    app: &App,
    method: &Method,
    bill: Uuid,
    briefing: &Briefing,
) -> Result<Value, Problem> {
    let seen = projection(briefing);
    let identity =
        json!({"bill": bill, "line": briefing.line, "briefing": seen, "model": app.model});
    let key = format!(
        "draft:v1:{}",
        hex::encode(Sha256::digest(
            serde_json::to_vec(&identity).map_err(|_| JOURNAL)?
        ))
    );
    let run = if method == Method::PUT {
        Some(
            app.runtime
                .start(
                    SKILL,
                    Tainted::trusted(json!({"briefing": seen, "model": app.model})),
                )
                .once(key)
                .spawn()
                .await
                .map_err(|_| JOURNAL)?
                .run,
        )
    } else {
        app.store.admitted_as(&key).await.map_err(|_| JOURNAL)?
    };
    let Some(run) = run else {
        return Ok(json!({"status": "ready"}));
    };
    let mut outcome = app
        .runtime
        .recorded_outcome(run)
        .await
        .map_err(|_| JOURNAL)?;
    if method == Method::DELETE && outcome.is_none() {
        let stop = app
            .runtime
            .request_cancel(
                run,
                &Operator::asserted("desk").map_err(|_| JOURNAL)?,
                "Am Desk beendet",
            )
            .await;
        outcome = app
            .runtime
            .recorded_outcome(run)
            .await
            .map_err(|_| JOURNAL)?;
        if outcome.is_none() {
            stop.map_err(|_| JOURNAL)?;
        }
    }
    Ok(match outcome {
        None => json!({"status": "running"}),
        Some(o) => match o.status {
            RunStatus::Succeeded => {
                let text = app
                    .runtime
                    .output(run)
                    .await
                    .map_err(|_| JOURNAL)?
                    .and_then(|v| v.peek()["text"].as_str().map(str::to_owned))
                    .filter(|t| !t.trim().is_empty() && t.chars().count() <= MAX_DRAFT);
                match text.map(|t| (check_draft(briefing, &t), t)) {
                    Some((Ok(()), draft)) => json!({"status": "completed", "draft": draft}),
                    Some((Err(value), _)) => json!({"status": "withheld", "value": value}),
                    None => json!({"status": "withheld", "value": null}),
                }
            }
            RunStatus::Cancelled { .. } => json!({"status": "cancelled"}),
            _ => json!({"status": "failed"}),
        },
    })
}

fn endpoint(key: &str, default: &str) -> Result<String, Box<dyn std::error::Error>> {
    let value = env::var(key).unwrap_or_else(|_| default.into());
    let url = reqwest::Url::parse(&value)?;
    let local = url.host_str().is_some_and(|h| {
        h == "localhost"
            || h.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !(url.scheme() == "https" || url.scheme() == "http" && local)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("Invalid service origin in {key}").into());
    }
    Ok(value.trim_end_matches('/').into())
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = env::var("AGENTD_TOKEN")?;
    let bill_token = env::var("AGENTD_BILLD_TOKEN")?;
    if token.len() < 16 || bill_token.is_empty() || token == bill_token {
        return Err("Configure separate Desk and billing credentials".into());
    }
    let mut provider =
        ChatCompletions::new(endpoint("AGENTD_MODEL_URL", "http://127.0.0.1:11434/v1")?)?
            .structured_via(agentplane::model::SchemaMode::Native)
            .buffered()
            .timeout(Duration::from_secs(90));
    if let Ok(key) = env::var("AGENTD_MODEL_TOKEN") {
        provider = provider.bearer(key);
    }
    let store: Arc<dyn JournalStore> = Arc::new(RedbStore::open(env::var("AGENTD_JOURNAL")?)?);
    let runtime = Runtime::builder(store.clone())
        .owner(Uuid::now_v7().to_string())
        .skill(Drafter {
            provider: Arc::new(drafter::LimitedProvider {
                provider: Arc::new(provider),
                slots: Semaphore::new(2),
            }),
        })
        .build();
    let app = Arc::new(App {
        token,
        model: env::var("AGENTD_MODEL")?,
        bill_token,
        bill_url: endpoint("AGENTD_BILLD_URL", "http://127.0.0.1:9402")?,
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?,
        runtime,
        store,
        slots: Semaphore::new(16),
    });
    let worker = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            interval.tick().await;
            if worker
                .runtime
                .sweep(Timestamp::now_utc(), Duration::from_secs(3600))
                .await
                .is_err()
            {
                eprintln!("Draft journal sweep failed");
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(
        env::var("AGENTD_LISTEN").unwrap_or_else(|_| "127.0.0.1:9408".into()),
    )
    .await?;
    axum::serve(
        listener,
        Router::new()
            .route(PATH, get(draft).put(draft).delete(draft))
            .with_state(app),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn published_operations_match_the_service() {
        let mut path = "";
        let mut documented = BTreeSet::new();
        for line in include_str!("../openapi.yaml").lines() {
            if line.starts_with("components:") {
                break;
            }
            if let Some(value) = line.strip_prefix("  /") {
                path = value.trim_end_matches(':');
            } else if let Some(verb) = line.strip_prefix("    ").and_then(|s| s.strip_suffix(':'))
                && ["get", "put", "delete", "post", "patch"].contains(&verb)
            {
                documented.insert((verb.to_uppercase(), format!("/{path}")));
            }
        }
        assert_eq!(
            documented,
            ROUTES
                .iter()
                .map(|(m, p)| (m.to_string(), p.to_string()))
                .collect()
        );
    }
}

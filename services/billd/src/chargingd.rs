//! billd's client for chargingd, which keeps the prepaid balance.
use reqwest::{Method, RequestBuilder, Response};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use telco_core::Period;
use uuid::Uuid;

/// chargingd at its address.
pub struct Handle {
    base: String,
    token: String,
    http: reqwest::Client,
}

/// Why chargingd did not take a request.
pub struct Refused {
    /// Whether the same request may succeed later.
    pub transient: bool,
    /// Whether chargingd already has it with other content.
    pub conflict: bool,
    /// The reason in German.
    pub message: String,
}

/// What a balance paid for a finished month, in all.
#[derive(Deserialize)]
pub(crate) struct Settlement {
    pub account: Uuid,
    #[serde(with = "telco_core::period::date_str")]
    pub month: time::Date,
    pub cents: i64,
}

fn unavailable(_: reqwest::Error) -> Refused {
    Refused {
        transient: true,
        conflict: false,
        message: "chargingd nicht erreichbar.".into(),
    }
}

/// Sends a request and reads why it was refused.
pub(crate) async fn checked(request: RequestBuilder) -> Result<Response, Refused> {
    let response = request.send().await.map_err(unavailable)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let problem = response.json::<serde_json::Value>().await.ok();
    // Money a live session holds is free again once it ends.
    let held = problem
        .as_ref()
        .is_some_and(|p| p["code"] == "prepaid.online-budget");
    Err(Refused {
        transient: held || !matches!(status.as_u16(), 409 | 422),
        conflict: status.as_u16() == 409 && !held,
        message: problem
            .and_then(|v| v["detail"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("Antwort {}", status.as_u16())),
    })
}

impl Handle {
    /// chargingd at `url`, spoken to with `token`.
    #[must_use]
    pub fn new(url: &str, token: String) -> Self {
        Self {
            base: url.trim_end_matches('/').to_owned(),
            token,
            http: telco_service::delivery::client(),
        }
    }

    fn request(&self, method: Method, path: &str, seconds: u64) -> RequestBuilder {
        self.http
            .request(method, format!("{}/prepaid/{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(seconds))
    }

    /// Enrols a balance (`wallets`), adds a payment (`top-ups`), takes one back
    /// (`reversals`) or charges rated use (`charges`).
    pub(crate) async fn send(
        &self,
        resource: &str,
        body: &serde_json::Value,
    ) -> Result<Response, Refused> {
        checked(self.request(Method::POST, resource, 30).json(body)).await
    }

    /// Finished months whose paid use billd has not taken over.
    pub(crate) async fn settlements(&self) -> Result<Vec<Settlement>, Refused> {
        checked(self.request(Method::GET, "settlements", 30))
            .await?
            .json()
            .await
            .map_err(unavailable)
    }

    /// Says how much of a month billd has taken over.
    pub(crate) async fn settled(
        &self,
        account: Uuid,
        month: Period,
        cents: i64,
    ) -> Result<(), Refused> {
        let body = json!({"month": telco_core::period::iso(month.first_day()), "cents": cents});
        let path = format!("settlements/{account}");
        checked(self.request(Method::PUT, &path, 30).json(&body))
            .await
            .map(drop)
    }

    /// The figures of a balance billd may cite.
    pub(crate) async fn evidence(
        &self,
        account: Uuid,
    ) -> Result<crate::answers::Wallet, telco_service::problem::Problem> {
        use crate::answers::{missing, unavailable};
        let path = format!("wallets/{account}/agent-evidence");
        let response = self
            .request(Method::GET, &path, 5)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(missing());
        }
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let wallet: crate::answers::Wallet = response.json().await.map_err(|_| unavailable())?;
        if wallet.account != account {
            return Err(unavailable());
        }
        Ok(wallet)
    }
}

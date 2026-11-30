//! billd's client for the replaceable accounting interface.
use reqwest::{Client, Response};
pub use telco_service::finance::{Booking, Draft, Leg, Posting, REVENUE, receivable, vat};

pub struct Handle {
    base: String,
    token: String,
    http: Client,
}

impl Handle {
    pub fn new(url: &str, token: String) -> Self {
        Self {
            base: url.trim_end_matches('/').to_owned(),
            token,
            http: telco_service::delivery::client(),
        }
    }
}

pub struct PostError {
    pub transient: bool,
    pub message: String,
}

fn unavailable(_: reqwest::Error) -> PostError {
    PostError {
        transient: true,
        message: "Buchhaltung nicht erreichbar.".into(),
    }
}

async fn checked(response: Response) -> Result<Response, PostError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let code = response.json::<serde_json::Value>().await.ok();
    Err(PostError {
        transient: !matches!(status.as_u16(), 409 | 422),
        message: code
            .and_then(|v| v["detail"].as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("Buchhaltung: HTTP {status}")),
    })
}

pub async fn post(h: &Handle, b: &Booking) -> Result<(), PostError> {
    send(h, "bookings", b).await.map(drop)
}

pub(crate) async fn send<T: serde::Serialize>(
    h: &Handle,
    resource: &str,
    body: &T,
) -> Result<Response, PostError> {
    checked(
        h.http
            .post(format!("{}/{resource}", h.base))
            .timeout(std::time::Duration::from_secs(30))
            .bearer_auth(&h.token)
            .json(body)
            .send()
            .await
            .map_err(unavailable)?,
    )
    .await
}

pub async fn balance(h: &Handle, id: uuid::Uuid) -> Result<rust_decimal::Decimal, PostError> {
    let amount: String = checked(
        h.http
            .get(format!("{}/receivables/{id}", h.base))
            .timeout(std::time::Duration::from_secs(30))
            .bearer_auth(&h.token)
            .send()
            .await
            .map_err(unavailable)?,
    )
    .await?
    .json()
    .await
    .map_err(unavailable)?;
    rust_decimal::Decimal::from_str_exact(&amount).map_err(|_| PostError {
        transient: true,
        message: "Die Buchhaltung hat einen ungültigen Saldo geliefert.".into(),
    })
}

pub(crate) async fn wallet_evidence(
    h: &Handle,
    account: uuid::Uuid,
) -> Result<crate::answers::Wallet, telco_service::problem::Problem> {
    use crate::answers::{missing, unavailable};
    let response = h
        .http
        .get(format!(
            "{}/prepaid/wallets/{account}/agent-evidence",
            h.base
        ))
        .bearer_auth(&h.token)
        .timeout(std::time::Duration::from_secs(5))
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

pub(crate) async fn credit_basis(
    h: &Handle,
    id: uuid::Uuid,
) -> Result<serde_json::Value, PostError> {
    checked(
        h.http
            .get(format!("{}/agent-credit-basis/{id}", h.base))
            .timeout(std::time::Duration::from_secs(5))
            .bearer_auth(&h.token)
            .send()
            .await
            .map_err(unavailable)?,
    )
    .await?
    .json()
    .await
    .map_err(unavailable)
}

pub(crate) async fn remedy<T: serde::Serialize>(
    h: &Handle,
    url: String,
    command: &T,
) -> Result<serde_json::Value, PostError> {
    checked(
        h.http
            .post(url)
            .timeout(std::time::Duration::from_secs(10))
            .bearer_auth(&h.token)
            .json(command)
            .send()
            .await
            .map_err(unavailable)?,
    )
    .await?
    .json()
    .await
    .map_err(unavailable)
}

impl Handle {
    pub(crate) fn credit_url(&self) -> String {
        format!("{}/agent-credits", self.base)
    }
}

//! Read the private issue register completely before releasing its first row.

use super::{Object, number, parse};
use crate::input::read_with_limit;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};
use telco_core::Period;
use uuid::Uuid;

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 100;
const PAGE_BYTES: usize = 128 * 1024;

#[derive(clap::Args)]
pub struct Selection {
    #[command(flatten)]
    scope: Scope,
    /// Private accountingd origin. HTTPS is required outside loopback.
    #[arg(long, env = "TELCO_ACCOUNTING_URL", hide_env_values = true)]
    url: Option<String>,
    /// File containing a named preparer's finance bearer token.
    #[arg(long, env = "TELCO_FINANCE_TOKEN_FILE", hide_env_values = true)]
    token_file: Option<PathBuf>,
}

#[derive(clap::Args, Serialize)]
struct Scope {
    /// Booking month, YYYY-MM.
    month: String,
    /// Journal identifier used at issuance.
    #[arg(long)]
    journal: String,
    /// DATEV adviser number.
    #[arg(long)]
    adviser: String,
    /// DATEV client number.
    #[arg(long)]
    client: String,
}

impl Scope {
    fn valid(&self) -> bool {
        valid_scope(&self.month, &self.journal, &self.adviser, &self.client)
    }

    fn matches(&self, page: &Page) -> bool {
        self.month == page.month
            && self.journal == page.journal
            && self.adviser == page.adviser
            && self.client == page.client
    }
}

fn valid_scope(month: &str, journal: &str, adviser: &str, client: &str) -> bool {
    month.parse::<Period>().is_ok()
        && (1..=255).contains(&journal.len())
        && journal.bytes().all(|b| b.is_ascii_graphic() && b != b'+')
        && number(adviser, 4, 7)
        && adviser != "1000"
        && number(client, 1, 5)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Register {
    format: String,
    pub(super) month: String,
    pub(super) journal: String,
    pub(super) adviser: String,
    pub(super) client: String,
    pub(super) batches: Vec<Object<Batch>>,
}

impl Register {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, Value> {
        let register: Self = parse(bytes, "register")?;
        let mut seen = BTreeSet::new();
        if register.format != "telco.datev-batches.v1"
            || !valid_scope(
                &register.month,
                &register.journal,
                &register.adviser,
                &register.client,
            )
            || register.batches.len() > MAX_PAGES * PAGE_SIZE
            || !register
                .batches
                .iter()
                .all(|Object(batch)| batch.valid() && seen.insert(batch.id))
        {
            return Err(
                json!({"code":"finance.register","message":"Vollständiges Monatsregister mit eindeutigen Stapeln angeben."}),
            );
        }
        Ok(register)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    month: String,
    journal: String,
    adviser: String,
    client: String,
    items: Vec<Object<Batch>>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    next: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    pub(super) id: Uuid,
    pub(super) issued_on: String,
    pub(super) profile_revision: String,
    pub(super) entries: u64,
    pub(super) rows: u64,
    pub(super) parts: u64,
}

impl Batch {
    fn valid(&self) -> bool {
        self.parts > 0
            && self.parts <= self.entries
            && self.entries <= self.rows
            && telco_core::period::parse_date(&self.issued_on).is_ok()
            && (1..=64).contains(&self.profile_revision.len())
            && self
                .profile_revision
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }
}

fn invalid_page() -> Value {
    json!({"code":"finance.page","message":"Unvollständige oder unpassende Registerseite. Dienst und Auswahl prüfen und den Abruf neu starten."})
}

fn unavailable() -> Value {
    json!({"code":"finance.unavailable","message":"Finanzdienst nicht erreichbar. Private Adresse, TLS und Verbindung prüfen."})
}

fn origin(raw: Option<&str>) -> Result<Url, Value> {
    let invalid = || json!({"code":"finance.origin","message":"Private accountingd-Adresse mit --url oder TELCO_ACCOUNTING_URL angeben. HTTPS verwenden. HTTP ist nur lokal möglich."});
    let mut url = Url::parse(raw.ok_or_else(invalid)?).map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?;
    let local = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !(url.scheme() == "https" || url.scheme() == "http" && local)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    url.set_path("/finance/exports");
    Ok(url)
}

fn token(selection: &Selection) -> Result<String, Value> {
    let error = || json!({"code":"finance.credential","message":"Persönlichen Finanzschlüssel über --token-file oder TELCO_FINANCE_TOKEN_FILE als einzeilige Datei bis 8 KiB angeben."});
    let bytes = read_with_limit(selection.token_file.as_deref().ok_or_else(error)?, 8192)
        .map_err(|_| error())?;
    let text = std::str::from_utf8(&bytes).map_err(|_| error())?;
    let secret = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if secret.len() < 16 || !secret.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(error());
    }
    Ok(secret.to_owned())
}

pub(super) fn read(selection: &Selection) -> Result<Register, Value> {
    if !selection.scope.valid() {
        return Err(
            json!({"code":"finance.selection","message":"Buchungsmonat, Journal, Beraternummer und Mandantennummer prüfen."}),
        );
    }
    let url = origin(selection.url.as_deref())?;
    let secret = token(selection)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| unavailable())?;
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            collect(&selection.scope, url, &secret),
        )
        .await
        .map_err(|_| json!({"code":"finance.timeout","message":"Zeitlimit für das Register erreicht. Erneut versuchen oder die private Register-API seitenweise abrufen."}))?
    })
}

async fn collect(scope: &Scope, mut url: Url, secret: &str) -> Result<Register, Value> {
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(
            "localhost",
            &[
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
            ],
        )
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| unavailable())?;
    url.query_pairs_mut()
        .append_pair("month", &scope.month)
        .append_pair("journal", &scope.journal)
        .append_pair("adviser", &scope.adviser)
        .append_pair("client", &scope.client)
        .append_pair("limit", &PAGE_SIZE.to_string());
    let mut next_url = url.clone();
    let mut batches = Vec::new();
    let mut ids = BTreeSet::new();
    let mut cursors = BTreeSet::new();
    for page_index in 0..MAX_PAGES {
        let page = fetch(&client, next_url, secret).await?;
        if !scope.matches(&page)
            || page.items.len() > PAGE_SIZE
            || (page.items.is_empty() && (page.next.is_some() || page_index > 0))
        {
            return Err(invalid_page());
        }
        for Object(batch) in page.items {
            if !batch.valid() || !ids.insert(batch.id) {
                return Err(invalid_page());
            }
            batches.push(Object(batch));
        }
        let Some(cursor) = page.next else {
            batches.reverse();
            return Ok(Register {
                format: "telco.datev-batches.v1".to_owned(),
                month: scope.month.clone(),
                journal: scope.journal.clone(),
                adviser: scope.adviser.clone(),
                client: scope.client.clone(),
                batches,
            });
        };
        if !(1..=512).contains(&cursor.len())
            || !cursor.bytes().all(|b| b.is_ascii_graphic())
            || !cursors.insert(cursor.clone())
        {
            return Err(invalid_page());
        }
        next_url = url.clone();
        next_url.query_pairs_mut().append_pair("cursor", &cursor);
    }
    Err(
        json!({"code":"finance.register-limit","message":"Register umfasst mehr als 100 Seiten. Für diesen Monat die private Register-API seitenweise abrufen."}),
    )
}

async fn fetch(client: &Client, url: Url, secret: &str) -> Result<Page, Value> {
    let mut res = client
        .get(url)
        .bearer_auth(secret)
        .send()
        .await
        .map_err(|_| unavailable())?;
    match res.status() {
        StatusCode::OK => (),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(
                json!({"code":"finance.access","message":"Persönlichen Schlüssel und Finanzrolle in accountingd prüfen."}),
            );
        }
        StatusCode::UNPROCESSABLE_ENTITY | StatusCode::BAD_REQUEST => {
            return Err(
                json!({"code":"finance.selection","message":"Auswahl oder Fortsetzung abgelehnt. Monat und Mandant prüfen und den Abruf neu starten."}),
            );
        }
        status if status.is_redirection() => {
            return Err(
                json!({"code":"finance.redirect","message":"Finanzdienst antwortet mit einer Weiterleitung. Die endgültige private Adresse mit --url angeben."}),
            );
        }
        _ => return Err(unavailable()),
    }
    if res.content_length().is_some_and(|n| n > PAGE_BYTES as u64) {
        return Err(invalid_page());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| unavailable())? {
        if chunk.len() > PAGE_BYTES - bytes.len() {
            return Err(invalid_page());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice::<Object<Page>>(&bytes)
        .map(|Object(page)| page)
        .map_err(|_| invalid_page())
}

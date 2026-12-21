//! contractd's configuration: the common variables plus the renewal lead time and the
//! subscribers its events are delivered to.

use std::collections::BTreeMap;

use telco_service::compensation::{CompensationAward, CompensationReceipt};
use telco_service::config::{Common, Reader};
use telco_service::delivery::{Subscriber, is_name};

/// contractd's configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// What every service reads.
    pub common: Common,
    /// The operator every letter names, read from `TELCO_OPERATOR`.
    pub operator: telco_core::document::Operator,
    /// Trusted HTTP adapter for transactional cancellation email.
    pub confirmation: Option<MailAdapter>,
    /// Reads the receipt of an approved compensation from billd.
    pub billing: Option<BillingPeer>,
    /// Days before the last day to cancel that the renewal notice is due.
    pub renewal_lead_days: u16,
    /// Where the events go.
    pub subscribers: Vec<Subscriber>,
    /// Who may deliver to `POST /inbox`, each with its own secrets.
    pub inbox: Vec<InboxSender>,
}

/// A sender `POST /inbox` takes events from: `TELCO_CONTRACTD_INBOX_<SENDER>=whsec_…`
/// (comma-separated during a rotation, or one per line in `…_FILE`).
#[derive(Clone)]
pub struct InboxSender {
    /// The sender's name, from the variable (`ESALES` → `esales`): the key name its
    /// signups were handed over with.
    pub name: String,
    /// Its Standard Webhooks secrets.
    pub secrets: Vec<telco_service::webhook::Secret>,
}
impl std::fmt::Debug for InboxSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "InboxSender({}, {} secrets)",
            self.name,
            self.secrets.len()
        )
    }
}

/// The prefix of the inbox senders' variables.
pub const INBOX_PREFIX: &str = "TELCO_CONTRACTD_INBOX_";

#[derive(Clone)]
pub struct MailAdapter {
    pub url: String,
    pub token: String,
}
impl std::fmt::Debug for MailAdapter {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("MailAdapter(configured)")
    }
}

/// An authenticated, bounded connection to billd.
#[derive(Clone)]
pub struct BillingPeer {
    pub url: String,
    pub token: String,
    pub client: reqwest::Client,
}
impl BillingPeer {
    /// The name the account system knows the credit by, `None` while it has not accepted it.
    /// An unreachable billd or an answer that is not about this award is an error.
    pub(crate) async fn accepted(&self, award: &CompensationAward) -> Result<Option<String>, ()> {
        let mut response = self
            .client
            .get(format!(
                "{}/compensations/{}",
                self.url.trim_end_matches('/'),
                award.id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| ())?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if response.status() != reqwest::StatusCode::OK {
            return Err(());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if chunk.len() > 8192 - body.len() {
                return Err(());
            }
            body.extend_from_slice(&chunk);
        }
        let receipt: CompensationReceipt = serde_json::from_slice(&body).map_err(|_| ())?;
        (receipt.confirms(award) && (1..=200).contains(&receipt.reference.len()))
            .then_some(Some(receipt.reference))
            .ok_or(())
    }
}
impl std::fmt::Debug for BillingPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BillingPeer(configured)")
    }
}

/// Reads `TELCO_*` variables. Subscribers: `TELCO_SUBSCRIBERS=billd=http://…/inbox,…`;
/// each needs `TELCO_SUBSCRIBER_<NAME>_SECRET` (or `…_SECRET_FILE`) and may restrict
/// itself with `TELCO_SUBSCRIBER_<NAME>_FILTERS`, a Subscriptions API filter list.
pub fn from_vars(
    vars: &BTreeMap<String, String>,
    read_file: impl Fn(&str) -> std::io::Result<String>,
) -> Result<Config, Vec<String>> {
    let mut r = Reader::new(vars, read_file);
    let common = r.common("contractd", 9401);
    let renewal_lead_days = r.number("TELCO_RENEWAL_NOTICE_LEAD_DAYS", 30, "a number of days");
    let environment = common.as_ref().map(|c| c.environment);
    let mut subscribers = Vec::new();
    for entry in r
        .get("TELCO_SUBSCRIBERS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let Some((name, url)) = entry.split_once('=') else {
            r.findings
                .push("TELCO_SUBSCRIBERS holds name=url pairs separated by commas".to_owned());
            continue;
        };
        let name = name.trim().to_owned();
        if !is_name(&name) {
            r.findings.push(format!(
                "TELCO_SUBSCRIBERS: „{name}“ is not a name such as billd (a-z, 0-9, -)"
            ));
            continue;
        }
        let key = format!("TELCO_SUBSCRIBER_{}", name.to_uppercase().replace('-', "_"));
        if let Some(env) = environment {
            r.check_url("TELCO_SUBSCRIBERS", url.trim(), env);
        }
        let mut secrets = r.secrets(&format!("{key}_SECRET"));
        let Some(secret) = secrets.pop() else {
            r.findings.push(format!("{key}_SECRET is required"));
            continue;
        };
        if r.get(&format!("{key}_TYPES")).is_some() {
            r.findings.push(format!(
                "{key}_TYPES is gone: set {key}_FILTERS to a filter list such as [{{\"prefix\":{{\"type\":\"de.telco.contract.\"}}}}]"
            ));
        }
        let filters = match r.get(&format!("{key}_FILTERS")) {
            None => telco_service::filter::Filters::default(),
            Some(json) => telco_service::filter::parse(&json).unwrap_or_else(|e| {
                r.findings.push(format!("{key}_FILTERS: {e}"));
                telco_service::filter::Filters::default()
            }),
        };
        subscribers.push(Subscriber::configured(
            name,
            url.trim().to_owned(),
            secret,
            filters,
        ));
    }
    let confirmation = match (
        r.get("TELCO_CONFIRMATION_URL"),
        r.secret("TELCO_CONFIRMATION_TOKEN"),
    ) {
        (None, None) => None,
        (Some(url), Some(token)) if token.trim().len() >= 16 => {
            if let Some(env) = environment {
                r.check_url("TELCO_CONFIRMATION_URL", &url, env);
            }
            Some(MailAdapter { url, token })
        }
        _ => {
            r.findings.push("Set both TELCO_CONFIRMATION_URL and a private TELCO_CONFIRMATION_TOKEN (16 or more characters).".into());
            None
        }
    };
    let billing = billing_peer(&mut r, environment);
    let inbox = inbox_senders(vars, &mut r);
    let operator = r.operator();
    let config = common.zip(operator).map(|(common, operator)| Config {
        common,
        operator,
        confirmation,
        billing,
        renewal_lead_days,
        subscribers,
        inbox,
    });
    r.finish(config)
}

fn inbox_senders<F: Fn(&str) -> std::io::Result<String>>(
    vars: &BTreeMap<String, String>,
    r: &mut Reader<'_, F>,
) -> Vec<InboxSender> {
    let keys: std::collections::BTreeSet<&str> = vars
        .keys()
        .filter_map(|k| k.strip_prefix(INBOX_PREFIX))
        .map(|k| k.strip_suffix("_FILE").unwrap_or(k))
        .collect();
    let mut senders = Vec::new();
    for key in keys {
        let name = key.to_lowercase().replace('_', "-");
        if !is_name(&name) {
            r.findings.push(format!(
                "{INBOX_PREFIX}{key}: „{name}“ is not a sender name such as esales (a-z, 0-9, -)"
            ));
            continue;
        }
        let secrets = r.secrets(&format!("{INBOX_PREFIX}{key}"));
        if secrets.is_empty() {
            r.findings
                .push(format!("{INBOX_PREFIX}{key} needs a whsec_ secret"));
            continue;
        }
        senders.push(InboxSender { name, secrets });
    }
    senders
}

fn billing_peer<F: Fn(&str) -> std::io::Result<String>>(
    r: &mut Reader<'_, F>,
    environment: Option<telco_service::config::Environment>,
) -> Option<BillingPeer> {
    match (r.get("TELCO_BILLD_URL"), r.secret("TELCO_BILLD_TOKEN")) {
        (Some(url), Some(token)) if token.trim().len() >= 16 => {
            if let Some(env) = environment {
                r.check_url("TELCO_BILLD_URL", &url, env);
            }
            if let Ok(client) = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(3))
                .build()
            {
                Some(BillingPeer { url, token, client })
            } else {
                r.findings
                    .push("Cannot configure the HTTP client for billd".into());
                None
            }
        }
        (None, None) => None,
        _ => {
            r.findings.push(
                "Set both TELCO_BILLD_URL and a private TELCO_BILLD_TOKEN (16 or more characters)."
                    .into(),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPERATOR: &str = include_str!("../../../deploy/operator.example.toml");

    fn read(pairs: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let v: BTreeMap<String, String> = [
            ("TELCO_OPERATOR", "op.toml"),
            ("TELCO_DATABASE_URL", "postgres://x"),
            ("TELCO_API_KEYS", "desk operator 0123456789abcdef-token"),
        ]
        .iter()
        .chain(pairs)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        from_vars(&v, |_| Ok(OPERATOR.to_owned()))
    }

    #[test]
    fn subscribers_need_a_secret_and_https_in_production() {
        let secret = "s".repeat(40);
        let ok = read(&[
            ("TELCO_SUBSCRIBERS", "billd=https://billd.example/inbox"),
            ("TELCO_SUBSCRIBER_BILLD_SECRET", &secret),
            (
                "TELCO_SUBSCRIBER_BILLD_FILTERS",
                r#"[{"prefix":{"type":"de.telco.contract."}}]"#,
            ),
        ])
        .unwrap();
        assert_eq!(ok.subscribers.len(), 1);
        assert_eq!(
            ok.subscribers[0].filters.to_string(),
            r#"[{"prefix":{"type":"de.telco.contract."}}]"#
        );
        assert_eq!(ok.common.listen.port(), 9401);
        assert!(!format!("{ok:?}").contains(&secret));
        let f = read(&[("TELCO_SUBSCRIBERS", "billd=http://billd:9402/inbox")]).unwrap_err();
        assert!(f.iter().any(|m| m.contains("must use https")), "{f:?}");
        assert!(f.iter().any(|m| m.contains("SECRET is required")), "{f:?}");
        let f = read(&[("TELCO_SUBSCRIBERS", "Bill D=https://x")]).unwrap_err();
        assert!(f.iter().any(|m| m.contains("is not a name")), "{f:?}");
        let old = read(&[
            ("TELCO_SUBSCRIBERS", "billd=https://billd.example/inbox"),
            ("TELCO_SUBSCRIBER_BILLD_SECRET", &secret),
            ("TELCO_SUBSCRIBER_BILLD_TYPES", "de.telco.contract.*"),
            ("TELCO_SUBSCRIBER_BILLD_FILTERS", r#"[{"sql": "type ="}]"#),
        ])
        .unwrap_err();
        assert!(
            old.iter()
                .any(|m| m.contains("_TYPES is gone") && m.contains("_FILTERS")),
            "{old:?}"
        );
        assert!(
            old.iter().any(|m| m.contains("_FILTERS: at /0/sql")),
            "{old:?}"
        );
    }

    #[test]
    fn each_inbox_sender_has_its_own_secret() {
        let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
        let ok = read(&[("TELCO_CONTRACTD_INBOX_ESALES", secret)]).unwrap();
        assert_eq!(ok.inbox.len(), 1);
        assert_eq!(ok.inbox[0].name, "esales");
        assert!(!format!("{ok:?}").contains("MfKQ9r8"));
        let f = read(&[("TELCO_CONTRACTD_INBOX_ESALES", "")]).unwrap_err();
        assert!(
            f.iter().any(|m| m.contains("needs a whsec_ secret")),
            "{f:?}"
        );
    }
}

//! contractd's configuration: the common variables plus the renewal lead time and the
//! subscribers its events are delivered to.

use std::collections::BTreeMap;

use telco_service::config::{Common, Reader};
use telco_service::delivery::{Subscriber, is_name};

/// contractd's configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// What every service reads.
    pub common: Common,
    /// Trusted HTTP adapter for transactional cancellation email.
    pub confirmation: Option<MailAdapter>,
    /// Private accounting receipt reader.
    pub accounting: Option<AccountingPeer>,
    /// Days before the last day to cancel that the renewal notice is due.
    pub renewal_lead_days: u16,
    /// Where the events go.
    pub subscribers: Vec<Subscriber>,
}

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

/// An authenticated, bounded connection to the journal service.
#[derive(Clone)]
pub struct AccountingPeer {
    pub url: String,
    pub token: String,
    pub client: reqwest::Client,
}
impl std::fmt::Debug for AccountingPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccountingPeer(configured)")
    }
}

/// Reads `TELCO_*` variables. Subscribers: `TELCO_SUBSCRIBERS=billd=http://…/inbox,…`;
/// each needs `TELCO_SUBSCRIBER_<NAME>_SECRET` (or `…_SECRET_FILE`) and may restrict
/// itself with `TELCO_SUBSCRIBER_<NAME>_TYPES=de.telco.contract.*,…`.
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
        let types: Vec<String> = r
            .get(&format!("{key}_TYPES"))
            .map(|t| {
                t.split(',')
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(bad) = types.iter().find(|p| !telco_events::is_pattern(p)) {
            r.findings
                .push(format!("{key}_TYPES: „{bad}“ is not a type pattern"));
        }
        subscribers.push(Subscriber::configured(
            name,
            url.trim().to_owned(),
            secret,
            types,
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
    let accounting = accounting_peer(&mut r, environment);
    let config = common.map(|common| Config {
        common,
        confirmation,
        accounting,
        renewal_lead_days,
        subscribers,
    });
    r.finish(config)
}

fn accounting_peer<F: Fn(&str) -> std::io::Result<String>>(
    r: &mut Reader<'_, F>,
    environment: Option<telco_service::config::Environment>,
) -> Option<AccountingPeer> {
    match (
        r.get("TELCO_ACCOUNTINGD_URL"),
        r.secret("TELCO_ACCOUNTINGD_TOKEN"),
    ) {
        (Some(url), Some(token)) if token.trim().len() >= 16 => {
            if let Some(env) = environment {
                r.check_url("TELCO_ACCOUNTINGD_URL", &url, env);
            }
            if let Ok(client) = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(3))
                .build()
            {
                Some(AccountingPeer { url, token, client })
            } else {
                r.findings
                    .push("Cannot configure the accounting HTTP client".into());
                None
            }
        }
        (None, None) => None,
        _ => {
            r.findings.push("Set both TELCO_ACCOUNTINGD_URL and a private TELCO_ACCOUNTINGD_TOKEN (16 or more characters).".into());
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
            ("TELCO_SUBSCRIBER_BILLD_TYPES", "de.telco.contract.*"),
        ])
        .unwrap();
        assert_eq!(ok.subscribers.len(), 1);
        assert_eq!(ok.subscribers[0].types, ["de.telco.contract.*"]);
        assert_eq!(ok.common.listen.port(), 9401);
        assert!(!format!("{ok:?}").contains(&secret));
        let f = read(&[("TELCO_SUBSCRIBERS", "billd=http://billd:9402/inbox")]).unwrap_err();
        assert!(f.iter().any(|m| m.contains("must use https")), "{f:?}");
        assert!(f.iter().any(|m| m.contains("SECRET is required")), "{f:?}");
        let f = read(&[("TELCO_SUBSCRIBERS", "Bill D=https://x")]).unwrap_err();
        assert!(f.iter().any(|m| m.contains("is not a name")), "{f:?}");
    }
}

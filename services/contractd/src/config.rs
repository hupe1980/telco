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
    /// Days before the last day to cancel that the renewal notice is due.
    pub renewal_lead_days: u16,
    /// Where the events go.
    pub subscribers: Vec<Subscriber>,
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
    let config = common.map(|common| Config {
        common,
        renewal_lead_days,
        subscribers,
    });
    r.finish(config)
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

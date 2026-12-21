//! billd's configuration: the common variables plus the price books, the source it reads
//! contract facts from, the secrets its inbox accepts and the system that issues the
//! invoices.

use std::collections::BTreeMap;

use telco_service::config::{Common, Environment, Reader};
use telco_service::webhook::Secret;

/// billd's configuration.
#[derive(Clone)]
pub struct Config {
    /// What every service reads.
    pub common: Common,
    /// The directory of price-book directories; none means no books are loaded.
    pub pricebooks: Option<String>,
    /// Comma-separated pinned tariffs offered to the anonymous MCP checker.
    pub public_plans: String,
    /// Complete tariff sources approved for client-side bill verification.
    pub replay_books: String,
    /// Canonical customer-facing origin.
    pub selfcare_origin: Option<String>,
    /// chargingd and billd's token for it (`TELCO_CHARGING_URL`, `TELCO_BOOKING_TOKEN` or
    /// `…_FILE`): only where services are prepaid.
    pub charging: Option<(String, String)>,
    /// Where contract facts are read (`TELCO_SOURCE_URL`, contractd or a replacement).
    pub source_url: String,
    /// billd's token for the source (`TELCO_SOURCE_TOKEN` or `…_FILE`).
    pub source_token: Option<String>,
    /// The secrets an inbox delivery may be signed with (`TELCO_INBOX_SECRETS`).
    pub inbox_secrets: Vec<Secret>,
    /// The system that issues the invoices and keeps the accounts. `None` only in
    /// development: months close, and their handovers wait.
    pub handoff: Option<Handoff>,
}

/// Where handovers go.
#[derive(Clone)]
pub struct Handoff {
    /// The base address (`TELCO_HANDOFF_URL`).
    pub url: String,
    /// What signs event batches (`TELCO_HANDOFF_SECRET` or `…_FILE`).
    pub secret: Secret,
    /// What authorises the other requests (`TELCO_HANDOFF_TOKEN` or `…_FILE`).
    pub token: String,
}

/// The receiver of the handovers: required outside development, and never half configured.
fn handoff<F: Fn(&str) -> std::io::Result<String>>(
    r: &mut Reader<'_, F>,
    environment: Environment,
) -> Option<Handoff> {
    let url = r.get("TELCO_HANDOFF_URL");
    let secret = r.secret("TELCO_HANDOFF_SECRET");
    let token = r.secret("TELCO_HANDOFF_TOKEN").filter(|t| !t.is_empty());
    if environment == Environment::Development
        && url.is_none()
        && secret.is_none()
        && token.is_none()
    {
        return None;
    }
    for (name, missing, what) in [
        (
            "TELCO_HANDOFF_URL",
            url.is_none(),
            "the base address of the system that issues the invoices and keeps the accounts",
        ),
        (
            "TELCO_HANDOFF_SECRET",
            secret.is_none(),
            "what signs each batch, agreed with that system",
        ),
        (
            "TELCO_HANDOFF_TOKEN",
            token.is_none(),
            "telco's own token there",
        ),
    ] {
        if missing {
            r.findings.push(format!("{name} is required: {what}"));
        }
    }
    let secret = secret.and_then(|s| match Secret::parse(&s) {
        Ok(secret) => Some(secret),
        Err(why) => {
            r.findings.push(format!("TELCO_HANDOFF_SECRET: {why}"));
            None
        }
    });
    let url = url.filter(|u| r.check_url("TELCO_HANDOFF_URL", u, environment));
    Some(Handoff {
        url: url?,
        secret: secret?,
        token: token?,
    })
}

/// chargingd, where services are prepaid: both settings or none.
fn charging<F: Fn(&str) -> std::io::Result<String>>(
    r: &mut Reader<'_, F>,
    environment: Environment,
) -> Option<(String, String)> {
    let token = r.secret("TELCO_BOOKING_TOKEN").filter(|t| !t.is_empty());
    if token.is_none() && r.get("TELCO_CHARGING_URL").is_none() {
        return None;
    }
    let url = r.url("TELCO_CHARGING_URL", environment);
    if token.is_none() {
        r.findings
            .push("TELCO_BOOKING_TOKEN is required: billd's own token at chargingd".into());
    }
    url.zip(token)
}

/// Reads `TELCO_*` variables.
pub fn from_vars(
    vars: &BTreeMap<String, String>,
    read_file: impl Fn(&str) -> std::io::Result<String>,
) -> Result<Config, Vec<String>> {
    let mut r = Reader::new(vars, &read_file);
    let common = r.common("billd", 9402);
    let environment = common
        .as_ref()
        .map_or(Environment::Production, |c| c.environment);
    let source_url = r.url("TELCO_SOURCE_URL", environment);
    let source_token = match (
        r.get("TELCO_SOURCE_TOKEN"),
        r.get("TELCO_SOURCE_TOKEN_FILE"),
    ) {
        (Some(t), _) => Some(t),
        (None, Some(path)) => match read_file(&path) {
            Ok(t) => Some(t.trim().to_owned()),
            Err(e) => {
                r.findings
                    .push(format!("TELCO_SOURCE_TOKEN_FILE cannot be read: {e}"));
                None
            }
        },
        (None, None) => None,
    };
    if source_token.is_none() && environment != Environment::Development {
        r.findings.push(
            "TELCO_SOURCE_TOKEN is required: billd's own token for reading contract facts"
                .to_owned(),
        );
    }
    let inbox_secrets = r.secrets("TELCO_INBOX_SECRETS");
    if inbox_secrets.is_empty() {
        r.findings.push(
            "TELCO_INBOX_SECRETS is required: the secrets contract facts are signed with"
                .to_owned(),
        );
    }
    let handoff = handoff(&mut r, environment);
    let charging = charging(&mut r, environment);
    let pricebooks = r.get("TELCO_PRICEBOOKS");
    let config = match (common, source_url) {
        (Some(common), Some(source_url)) => Some(Config {
            common,
            pricebooks,
            selfcare_origin: r.get("TELCO_SELFCARE_ORIGIN"),
            replay_books: r.get("TELCO_PUBLIC_REPLAY_BOOKS").unwrap_or_default(),
            public_plans: r.get("TELCO_PUBLIC_PLANS").unwrap_or_default(),
            charging,
            source_url,
            source_token,
            inbox_secrets,
            handoff,
        }),
        _ => None,
    };
    r.finish(config)
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("common", &self.common)
            .field("pricebooks", &self.pricebooks)
            .field("selfcare_origin", &self.selfcare_origin)
            .field("replay_books", &self.replay_books)
            .field("public_plans", &self.public_plans)
            .field(
                "charging",
                &self
                    .charging
                    .as_ref()
                    .map(|(url, _)| telco_service::config::redact_url(url)),
            )
            .field(
                "source_url",
                &telco_service::config::redact_url(&self.source_url),
            )
            .field(
                "source_token",
                &self.source_token.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "inbox_secrets",
                &format_args!("[{} redacted]", self.inbox_secrets.len()),
            )
            .field(
                "handoff",
                &self
                    .handoff
                    .as_ref()
                    .map(|h| telco_service::config::redact_url(&h.url)),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPERATOR: &str = include_str!("../../../deploy/operator.example.toml");

    fn read(pairs: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let v: BTreeMap<String, String> = [
            ("TELCO_DATABASE_URL", "postgres://x"),
            ("TELCO_API_KEYS", "desk operator 0123456789abcdef-token"),
        ]
        .iter()
        .chain(pairs)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        from_vars(&v, |_| Ok(OPERATOR.to_owned()))
    }

    const SECRET: &str = "uebergabe-uebergabe-uebergabe-uebergabe-";
    const RECEIVER: [(&str, &str); 3] = [
        ("TELCO_HANDOFF_URL", "https://konto.example/v1"),
        ("TELCO_HANDOFF_SECRET", SECRET),
        ("TELCO_HANDOFF_TOKEN", "kontotoken-0123456789"),
    ];

    fn with(more: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let base = [
            ("TELCO_SOURCE_URL", "https://contractd.example"),
            ("TELCO_SOURCE_TOKEN", "billd-source-token-0123"),
            ("TELCO_INBOX_SECRETS", SECRET),
        ];
        let all: Vec<_> = base.iter().chain(more).copied().collect();
        read(&all)
    }

    #[test]
    fn the_receiver_is_required_checked_and_never_printed() {
        let f = with(&[]).unwrap_err();
        for (name, _) in RECEIVER {
            let wanted = format!("{name} is required");
            assert!(f.iter().any(|m| m.starts_with(&wanted)), "{f:?}");
        }
        let f = with(&[
            ("TELCO_HANDOFF_URL", "http://konto.example/v1"),
            ("TELCO_HANDOFF_SECRET", "kurz"),
        ])
        .unwrap_err();
        assert!(f.iter().any(|m| m.contains("must use https")), "{f:?}");
        assert!(f.iter().any(|m| m.contains("at least")), "{f:?}");
        assert!(!f.iter().any(|m| m.contains("kurz")), "{f:?}");
        let ok = with(&RECEIVER).unwrap();
        assert!(ok.handoff.is_some() && ok.charging.is_none());
        let shown = format!("{ok:?}");
        assert!(
            !shown.contains("uebergabe-") && !shown.contains("kontotoken"),
            "{shown}"
        );
    }

    #[test]
    fn in_development_handovers_may_wait_for_a_receiver() {
        let development = ("TELCO_ENVIRONMENT", "development");
        assert!(with(&[development]).unwrap().handoff.is_none());
        let f = with(&[development, RECEIVER[0]]).unwrap_err();
        assert!(
            f.iter().any(|m| m.contains("TELCO_HANDOFF_TOKEN")),
            "half a receiver is a mistake: {f:?}"
        );
    }

    #[test]
    fn chargingd_is_named_with_its_token_or_not_at_all() {
        let [url, secret, token] = RECEIVER;
        let charging = ("TELCO_CHARGING_URL", "https://charging.example");
        let f = with(&[url, secret, token, charging]).unwrap_err();
        assert!(f.iter().any(|m| m.contains("TELCO_BOOKING_TOKEN")), "{f:?}");
        let booking = ("TELCO_BOOKING_TOKEN", "prepaid-token-0123456");
        let ok = with(&[url, secret, token, charging, booking]).unwrap();
        assert!(ok.charging.is_some() && !format!("{ok:?}").contains("prepaid-token"));
    }

    #[test]
    fn the_source_and_the_inbox_secret_are_required_and_never_printed() {
        let ok = with(&RECEIVER).unwrap();
        assert!(!format!("{ok:?}").contains("billd-source-token"));
        assert_eq!(ok.common.listen.port(), 9402);
        let f = read(&[]).unwrap_err();
        for name in [
            "TELCO_SOURCE_URL",
            "TELCO_SOURCE_TOKEN",
            "TELCO_INBOX_SECRETS",
        ] {
            let wanted = format!("{name} is required");
            assert!(f.iter().any(|m| m.contains(&wanted)), "{f:?}");
        }
        let f = read(&[
            ("TELCO_SOURCE_URL", "http://contractd:9401"),
            ("TELCO_SOURCE_TOKEN", "billd-source-token-0123"),
            ("TELCO_INBOX_SECRETS", "short"),
        ])
        .unwrap_err();
        assert!(f.iter().any(|m| m.contains("must use https")), "{f:?}");
        assert!(f.iter().any(|m| m.contains("at least 32 bytes")), "{f:?}");
        assert!(
            !f.iter()
                .any(|m| m.contains("short\"") || m.contains("contractd:9401")),
            "{f:?}"
        );
    }
}

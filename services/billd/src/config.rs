//! billd's configuration: the common variables plus the price books, the ledger, the
//! source it reads contract facts from and the secrets its inbox accepts.

use std::collections::BTreeMap;

use telco_service::config::{Common, Reader};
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
    /// Tariff book versions eligible for the billing investigator.
    pub investigation_books: String,
    /// Canonical customer-facing origin.
    pub selfcare_origin: Option<String>,
    pub accounting_url: String,
    pub booking_token: String,
    /// Where contract facts are read (`TELCO_SOURCE_URL`, contractd or a replacement).
    pub source_url: String,
    /// billd's token for the source (`TELCO_SOURCE_TOKEN` or `…_FILE`).
    pub source_token: Option<String>,
    /// The secrets an inbox delivery may be signed with (`TELCO_INBOX_SECRETS`).
    pub inbox_secrets: Vec<Secret>,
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
        .map_or(telco_service::config::Environment::Production, |c| {
            c.environment
        });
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
    if source_token.is_none() && environment != telco_service::config::Environment::Development {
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
    let pricebooks = r.get("TELCO_PRICEBOOKS");
    let accounting_url = r
        .url("TELCO_ACCOUNTING_URL", environment)
        .unwrap_or_default();
    let booking_token = r.secret("TELCO_BOOKING_TOKEN").unwrap_or_default();
    if booking_token.trim().is_empty() {
        r.findings
            .push("TELCO_BOOKING_TOKEN is required for the accounting handoff".into());
    }
    let config = match (common, source_url) {
        (Some(common), Some(source_url)) => Some(Config {
            common,
            pricebooks,
            investigation_books: r.get("TELCO_INVESTIGATION_BOOKS").unwrap_or_default(),
            selfcare_origin: r.get("TELCO_SELFCARE_ORIGIN"),
            replay_books: r.get("TELCO_PUBLIC_REPLAY_BOOKS").unwrap_or_default(),
            public_plans: r.get("TELCO_PUBLIC_PLANS").unwrap_or_default(),
            accounting_url,
            booking_token,
            source_url,
            source_token,
            inbox_secrets,
        }),
        _ => None,
    };
    r.finish(config)
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("common", &self.common)
            .field("booking_token", &"[redacted]")
            .field("pricebooks", &self.pricebooks)
            .field("investigation_books", &self.investigation_books)
            .field("selfcare_origin", &self.selfcare_origin)
            .field("replay_books", &self.replay_books)
            .field("public_plans", &self.public_plans)
            .field(
                "accounting_url",
                &telco_service::config::redact_url(&self.accounting_url),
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
            .finish()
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
    fn the_source_and_the_inbox_secret_are_required_and_never_printed() {
        let secret = "geheim-".repeat(6);
        let token = "billd-source-token-0123";
        let ok = read(&[
            ("TELCO_SOURCE_URL", "https://contractd.example"),
            ("TELCO_ACCOUNTING_URL", "https://accounting.example"),
            ("TELCO_BOOKING_TOKEN", token),
            ("TELCO_SOURCE_TOKEN", token),
            ("TELCO_INBOX_SECRETS", &secret),
        ])
        .unwrap();
        let debug = format!("{ok:?}");
        assert!(
            !debug.contains("geheim") && !debug.contains(token),
            "{debug}"
        );
        assert_eq!(ok.common.listen.port(), 9402);
        let f = read(&[]).unwrap_err();
        assert!(
            f.iter().any(|m| m.contains("TELCO_SOURCE_URL is required")),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|m| m.contains("TELCO_SOURCE_TOKEN is required")),
            "{f:?}"
        );
        assert!(
            f.iter()
                .any(|m| m.contains("TELCO_INBOX_SECRETS is required")),
            "{f:?}"
        );
        let f = read(&[
            ("TELCO_SOURCE_URL", "http://contractd:9401"),
            ("TELCO_SOURCE_TOKEN", token),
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

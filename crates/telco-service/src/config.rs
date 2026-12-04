//! Configuration from the environment, checked into findings before anything starts.
//!
//! [`Reader`] collects every problem, not just the first, so an operator fixes them in
//! one go; [`Common`] is what every service reads; each service adds its own variables
//! with the same reader. No value of a secret, token or password ever appears in a
//! finding or in `Debug`.

use std::collections::BTreeMap;
use std::fmt;
use std::net::SocketAddr;
use std::time::Duration;

use time::Date;

use crate::webhook::Secret;

/// Where the service runs; production forbids the test clock and plain-http links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    /// A live deployment.
    Production,
    /// A developer machine: auth may be disabled when no token is configured.
    Development,
    /// Automated tests.
    Test,
}

/// Which clock supplies "today".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockConfig {
    /// The Europe/Berlin date of the system clock.
    System,
    /// A settable test clock starting at the given date.
    Test(Date),
}

impl ClockConfig {
    /// Interpret the service and deployment tool clock settings under the same production policy.
    pub fn from_setting(
        value: Option<&str>,
        environment: Environment,
    ) -> Result<Self, &'static str> {
        match value {
            None | Some("system") => Ok(Self::System),
            Some(setting) => {
                let date = setting
                    .strip_prefix("test:")
                    .and_then(|date| telco_core::period::parse_date(date).ok())
                    .ok_or("TELCO_CLOCK is `system` or `test:YYYY-MM-DD`")?;
                if environment == Environment::Production {
                    return Err(
                        "a test clock is refused in production (set TELCO_ENVIRONMENT=test or development)",
                    );
                }
                Ok(Self::Test(date))
            }
        }
    }
}

/// What every service reads.
#[derive(Clone)]
pub struct Common {
    /// Listen address.
    pub listen: SocketAddr,
    /// The operations listener (`TELCO_OPS_LISTEN`, by default the public port + 100).
    pub ops_listen: SocketAddr,
    /// The tenant's prefix of every service's `source` (`TELCO_SOURCE`).
    pub source: Option<String>,
    /// Runtime database URL (the DML-only role).
    pub database_url: String,
    /// Owner database URL used to apply the schema; none means "do not migrate".
    pub migration_url: Option<String>,
    /// The runtime role the schema grants DML to (`<service>_app` by default).
    pub runtime_role: String,
    /// The API keys: name, role, secret, event patterns.
    pub keys: Vec<crate::auth::Key>,
    /// The clock.
    pub clock: ClockConfig,
    /// The environment.
    pub environment: Environment,
    /// How often the passes run.
    pub pass_interval: Duration,
    /// The operator every document names, read from `TELCO_OPERATOR` and validated.
    pub operator: telco_core::document::Issuer,
    /// Whether `/mcp` is served (`TELCO_MCP=on`).
    pub mcp: bool,
    /// The master key webhook secrets are derived from (`TELCO_WEBHOOK_KEY`).
    pub webhook_key: Option<crate::webhooks::WebhookKey>,
}

impl fmt::Debug for Common {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Common")
            .field("listen", &self.listen)
            .field("ops_listen", &self.ops_listen)
            .field("source", &self.source)
            .field("database_url", &redact_url(&self.database_url))
            .field(
                "migration_url",
                &self.migration_url.as_deref().map(redact_url),
            )
            .field("runtime_role", &self.runtime_role)
            .field("keys", &self.keys)
            .field("clock", &self.clock)
            .field("environment", &self.environment)
            .field("pass_interval", &self.pass_interval)
            .field("operator", &self.operator.name)
            .field("mcp", &self.mcp)
            .field(
                "webhook_key",
                &self.webhook_key.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

/// Hides the password of a `scheme://user:password@host/…` URL.
pub fn redact_url(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(scheme), Some(at)) if at > scheme => {
            let creds = &url[scheme + 3..at];
            let user = creds.split(':').next().unwrap_or_default();
            format!("{}{user}:***{}", &url[..scheme + 3], &url[at..])
        }
        _ => url.to_owned(),
    }
}

/// Reads variables and collects findings.
pub struct Reader<'a, F> {
    vars: &'a BTreeMap<String, String>,
    read_file: F,
    /// Every problem found so far.
    pub findings: Vec<String>,
}

impl<'a, F: Fn(&str) -> std::io::Result<String>> Reader<'a, F> {
    /// A reader over `vars`; `read_file` loads files named by `*_FILE` variables.
    pub fn new(vars: &'a BTreeMap<String, String>, read_file: F) -> Self {
        Self {
            vars,
            read_file,
            findings: Vec::new(),
        }
    }

    /// A trimmed, non-empty variable.
    pub fn get(&self, k: &str) -> Option<String> {
        self.vars
            .get(k)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    /// A number with a default; a malformed value is a finding.
    pub fn number<T: std::str::FromStr + Copy>(&mut self, k: &str, default: T, what: &str) -> T {
        match self.get(k) {
            None => default,
            Some(s) => s.parse().unwrap_or_else(|_| {
                self.findings.push(format!("{k} is {what}"));
                default
            }),
        }
    }

    /// The common variables of `service`, listening on `default_port` unless told otherwise.
    #[allow(
        clippy::too_many_lines,
        reason = "one block per variable, read top to bottom"
    )]
    pub fn common(&mut self, service: &str, default_port: u16) -> Option<Common> {
        let environment = match self.get("TELCO_ENVIRONMENT").as_deref() {
            None | Some("production") => Environment::Production,
            Some("development") => Environment::Development,
            Some("test") => Environment::Test,
            Some(other) => {
                self.findings.push(format!(
                    "TELCO_ENVIRONMENT „{other}“ is not production, development or test"
                ));
                Environment::Production
            }
        };
        let default_listen = SocketAddr::from(([127, 0, 0, 1], default_port));
        let listen = match self.get("TELCO_LISTEN") {
            None => default_listen,
            Some(s) => s.parse().unwrap_or_else(|_| {
                self.findings.push(format!(
                    "TELCO_LISTEN is not an address such as 0.0.0.0:{default_port}"
                ));
                default_listen
            }),
        };
        let ops_listen = crate::ops::address(listen, self.get("TELCO_OPS_LISTEN").as_deref())
            .unwrap_or_else(|finding| {
                self.findings.push(finding);
                listen
            });
        let source = self.get("TELCO_SOURCE");
        if source
            .as_deref()
            .is_some_and(|s| !crate::source::is_valid(s))
        {
            self.findings.push(
                "TELCO_SOURCE is an absolute URI without a trailing slash, such as https://estate.example/tenants/swm/telco"
                    .to_owned(),
            );
        }
        let database_url = self.get("TELCO_DATABASE_URL").unwrap_or_else(|| {
            self.findings
                .push("TELCO_DATABASE_URL is required".to_owned());
            String::new()
        });
        let runtime_role = self
            .get("TELCO_RUNTIME_ROLE")
            .unwrap_or_else(|| format!("{service}_app"));
        if !crate::db::is_identifier(&runtime_role) {
            self.findings
                .push("TELCO_RUNTIME_ROLE must be a lower-case SQL identifier".to_owned());
        }
        let keys = self.keys(environment);
        let webhook_key =
            self.secret("TELCO_WEBHOOK_KEY").and_then(
                |k| match crate::webhooks::WebhookKey::parse(&k) {
                    Ok(k) => Some(k),
                    Err(e) => {
                        self.findings.push(e);
                        None
                    }
                },
            );
        let clock = ClockConfig::from_setting(self.get("TELCO_CLOCK").as_deref(), environment)
            .unwrap_or_else(|error| {
                self.findings.push(error.to_owned());
                ClockConfig::System
            });
        let pass_interval = Duration::from_secs(self.number(
            "TELCO_PASS_INTERVAL_SECS",
            3_600,
            "a number of seconds",
        ));
        let mcp = match self.get("TELCO_MCP").as_deref() {
            None | Some("off") => false,
            Some("on") => true,
            Some(_) => {
                self.findings.push("TELCO_MCP is `on` or `off`".to_owned());
                false
            }
        };
        let operator = self.operator();
        Some(Common {
            listen,
            ops_listen,
            source,
            database_url,
            migration_url: self.get("TELCO_MIGRATION_URL"),
            runtime_role,
            keys,
            webhook_key,
            clock,
            environment,
            pass_interval,
            operator: operator?,
            mcp,
        })
    }

    /// `TELCO_API_KEYS` (and `_FILE`): entries separated by `;` or new lines, each
    /// `name role secret [patterns]` — `crm integration s3cr3t… contract,customer`.
    fn keys(&mut self, environment: Environment) -> Vec<crate::auth::Key> {
        use crate::auth::{Key, Role};
        let mut text = self.get("TELCO_API_KEYS").unwrap_or_default();
        if let Some(path) = self.get("TELCO_API_KEYS_FILE") {
            match (self.read_file)(&path) {
                Ok(t) => {
                    text.push('\n');
                    text.push_str(&t);
                }
                Err(e) => self
                    .findings
                    .push(format!("TELCO_API_KEYS_FILE cannot be read: {e}")),
            }
        }
        let mut keys: Vec<Key> = Vec::new();
        for (n, entry) in text
            .split(['\n', ';'])
            .map(str::trim)
            .filter(|e| !e.is_empty() && !e.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<&str> = entry.split_whitespace().collect();
            let at = format!("TELCO_API_KEYS entry {}", n + 1);
            let (Some(name), Some(role), Some(secret)) =
                (fields.first(), fields.get(1), fields.get(2))
            else {
                self.findings
                    .push(format!("{at}: expected `name role secret [patterns]`"));
                continue;
            };
            if !crate::delivery::is_name(name) {
                self.findings
                    .push(format!("{at}: the name must be [a-z][a-z0-9-]{{0,31}}"));
            }
            let Some(role) = Role::parse(role) else {
                self.findings.push(format!(
                    "{at}: the role must be a known role (for example operator, read, finance or customer:<account-uuid>)"
                ));
                continue;
            };
            if secret.len() < 16 {
                self.findings
                    .push(format!("{at}: the secret must have at least 16 characters"));
            }
            let mut patterns = Vec::new();
            if let Some(raw) = fields.get(3) {
                for pattern in raw.split(',') {
                    let expanded = telco_events::expand(pattern);
                    if pattern.is_empty() || !telco_events::is_pattern(&expanded) {
                        self.findings.push(format!("{at}: not a type pattern"));
                        break;
                    }
                    patterns.push(expanded);
                }
                patterns.sort_unstable();
                patterns.dedup();
            }
            if fields.len() > 4 {
                self.findings.push(format!("{at}: more than four fields"));
            }
            if keys.iter().any(|key| key.secret == *secret) {
                self.findings
                    .push(format!("{at}: bearer secret already used in another entry"));
            }
            if keys
                .iter()
                .any(|key| key.name == *name && (key.role != role || key.patterns != patterns))
            {
                self.findings.push(format!(
                    "{at}: overlapping credentials must have the same role and event patterns"
                ));
            }
            keys.push(Key {
                name: (*name).to_owned(),
                role,
                secret: (*secret).to_owned(),
                patterns,
            });
        }
        if keys.is_empty() && environment != Environment::Development {
            self.findings
                .push("no API key configured (TELCO_API_KEYS or TELCO_API_KEYS_FILE)".to_owned());
        }
        keys
    }

    /// A required http(s) URL; outside development it must be https unless it points
    /// at the loopback interface.
    pub fn url(&mut self, k: &str, environment: Environment) -> Option<String> {
        let Some(url) = self.get(k) else {
            self.findings.push(format!("{k} is required"));
            return None;
        };
        self.check_url(k, &url, environment).then_some(url)
    }

    /// Whether `url` is acceptable for `environment`, recording a finding otherwise.
    pub fn check_url(&mut self, k: &str, url: &str, environment: Environment) -> bool {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            self.findings.push(format!("{k} must be an http(s) URL"));
            return false;
        };
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
        {
            self.findings.push(format!(
                "{k} requires an HTTP(S) host without credentials or fragment"
            ));
            return false;
        }
        let host = parsed.host_str().unwrap_or_default();
        let loopback = host == "localhost"
            || host
                .trim_matches(&['[', ']'][..])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        if parsed.scheme() == "http" && !loopback && environment == Environment::Production {
            self.findings.push(format!(
                "{k} must use https outside development (only loopback may be plain http)"
            ));
            return false;
        }
        true
    }

    /// One secret value from `TELCO_X` or the file named by `TELCO_X_FILE`.
    pub fn secret(&mut self, k: &str) -> Option<String> {
        let file = format!("{k}_FILE");
        match (self.get(k), self.get(&file)) {
            (Some(v), _) => Some(v.trim().to_owned()),
            (None, Some(path)) => match (self.read_file)(&path) {
                Ok(text) => Some(text.trim().to_owned()),
                Err(e) => {
                    self.findings.push(format!("{file} cannot be read: {e}"));
                    None
                }
            },
            (None, None) => None,
        }
    }

    /// Comma-separated secrets (`TELCO_X`) and/or one per line from `TELCO_X_FILE`.
    pub fn secrets(&mut self, k: &str) -> Vec<Secret> {
        let mut raw: Vec<String> = self
            .get(k)
            .map(|s| s.split(',').map(|t| t.trim().to_owned()).collect())
            .unwrap_or_default();
        let file = format!("{k}_FILE");
        if let Some(path) = self.get(&file) {
            match (self.read_file)(&path) {
                Ok(text) => raw.extend(text.lines().map(|l| l.trim().to_owned())),
                Err(e) => self.findings.push(format!("{file} cannot be read: {e}")),
            }
        }
        let mut secrets = Vec::new();
        for s in raw.into_iter().filter(|s| !s.is_empty()) {
            match Secret::parse(&s) {
                Ok(secret) => secrets.push(secret),
                Err(why) => self.findings.push(format!("{k}: {why}")),
            }
        }
        secrets
    }

    /// Reads and validates the operator file: a document without § 62 TKG fields must
    /// not be produced, so a missing field stops the start, naming the field.
    fn operator(&mut self) -> Option<telco_core::document::Issuer> {
        let Some(path) = self.get("TELCO_OPERATOR") else {
            self.findings.push(
                "TELCO_OPERATOR is required: the file with the operator's name, address, \
                 contact, tax id and bank account that every document carries \
                 (see deploy/operator.example.toml)"
                    .to_owned(),
            );
            return None;
        };
        let text = match (self.read_file)(&path) {
            Ok(t) => t,
            Err(e) => {
                self.findings
                    .push(format!("TELCO_OPERATOR {path} cannot be read: {e}"));
                return None;
            }
        };
        let issuer: telco_core::document::Issuer = match toml::from_str(&text) {
            Ok(i) => i,
            Err(e) => {
                self.findings
                    .push(format!("TELCO_OPERATOR {path}: {}", e.message()));
                return None;
            }
        };
        if let Err(r) = issuer.validate() {
            self.findings.push(format!(
                "TELCO_OPERATOR {path}: {} ({})",
                r.message,
                r.rule.unwrap_or_default()
            ));
            return None;
        }
        Some(issuer)
    }

    /// The value, if nothing was found wrong.
    pub fn finish<T>(self, value: Option<T>) -> Result<T, Vec<String>> {
        match value {
            Some(v) if self.findings.is_empty() => Ok(v),
            _ => Err(self.findings),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    const TOKEN: &str = "0123456789abcdef-token";
    const KEY: &str = "desk operator 0123456789abcdef-token";
    const OPERATOR: &str = include_str!("../../../deploy/operator.example.toml");

    /// Reads the example operator for any `.toml` path, `content` otherwise.
    fn files(content: &str) -> impl Fn(&str) -> std::io::Result<String> + '_ {
        move |p: &str| {
            let toml = std::path::Path::new(p)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
            Ok(if toml {
                OPERATOR.to_owned()
            } else {
                content.to_owned()
            })
        }
    }

    fn read(pairs: &[(&str, &str)], file: &str) -> Result<Common, Vec<String>> {
        let v = vars(pairs);
        let mut r = Reader::new(&v, files(file));
        let c = r.common("billd", 9402);
        r.finish(c)
    }

    const BASE: [(&str, &str); 3] = [
        ("TELCO_OPERATOR", "op.toml"),
        ("TELCO_DATABASE_URL", "postgres://x"),
        ("TELCO_API_KEYS", KEY),
    ];

    fn with(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        BASE.iter().chain(extra).copied().collect()
    }

    #[test]
    fn defaults_name_the_service() {
        let c = read(&BASE, "").unwrap();
        assert_eq!(c.listen.port(), 9402);
        assert_eq!(c.runtime_role, "billd_app");
        assert!(!c.mcp);
        assert!(read(&with(&[("TELCO_MCP", "on")]), "").unwrap().mcp);
        assert!(read(&with(&[("TELCO_MCP", "yes")]), "").is_err());
    }

    #[test]
    fn a_key_named_like_a_person_is_refused_naming_the_entry() {
        let f = read(
            &with(&[(
                "TELCO_API_KEYS",
                "desk operator 0123456789abcdef-token; Anna operator 0123456789abcdef-anna",
            )]),
            "",
        )
        .unwrap_err();
        assert!(
            f.iter()
                .any(|m| m.starts_with("TELCO_API_KEYS entry 2:") && m.contains("[a-z][a-z0-9-]")),
            "{f:?}"
        );
        let c = read(
            &with(&[("TELCO_API_KEYS", "support operator 0123456789abcdef-supp")]),
            "",
        )
        .unwrap();
        assert_eq!(c.keys[0].name, "support");
    }

    #[test]
    fn the_source_and_the_operations_listener_are_checked_at_start() {
        let c = read(&BASE, "").unwrap();
        assert_eq!(c.ops_listen.port(), 9502);
        assert_eq!(c.source, None);
        let c = read(
            &with(&[
                ("TELCO_SOURCE", "https://estate.example/tenants/swm/telco"),
                ("TELCO_LISTEN", "0.0.0.0:8080"),
                ("TELCO_OPS_LISTEN", "127.0.0.1:9090"),
            ]),
            "",
        )
        .unwrap();
        assert_eq!(
            c.source.as_deref(),
            Some("https://estate.example/tenants/swm/telco")
        );
        assert_eq!(c.ops_listen, "127.0.0.1:9090".parse().unwrap());
        for (k, v, want) in [
            (
                "TELCO_SOURCE",
                "https://estate.example/tenants/swm/",
                "TELCO_SOURCE",
            ),
            ("TELCO_SOURCE", "tenants/swm", "TELCO_SOURCE"),
            ("TELCO_OPS_LISTEN", "127.0.0.1:9402", "must differ"),
        ] {
            let f = read(&with(&[(k, v)]), "").unwrap_err();
            assert!(f.iter().any(|m| m.contains(want)), "{v}: {f:?}");
        }
    }

    #[test]
    fn a_test_clock_is_refused_in_production() {
        let f = read(&with(&[("TELCO_CLOCK", "test:2026-10-01")]), "").unwrap_err();
        assert!(
            f.iter().any(|m| m.contains("refused in production")),
            "{f:?}"
        );
        assert!(
            read(
                &with(&[
                    ("TELCO_CLOCK", "test:2026-10-01"),
                    ("TELCO_ENVIRONMENT", "test")
                ]),
                ""
            )
            .is_ok()
        );
    }

    #[test]
    fn keys_are_required_outside_development() {
        let f = read(
            &[
                ("TELCO_DATABASE_URL", "postgres://x"),
                ("TELCO_OPERATOR", "op.toml"),
            ],
            "",
        )
        .unwrap_err();
        assert!(f.iter().any(|m| m.contains("no API key")));
        assert!(
            read(
                &[
                    ("TELCO_DATABASE_URL", "postgres://x"),
                    ("TELCO_ENVIRONMENT", "development"),
                    ("TELCO_OPERATOR", "op.toml"),
                ],
                ""
            )
            .is_ok()
        );
    }

    #[test]
    fn bad_keys_are_named() {
        let f = read(
            &[
                ("TELCO_OPERATOR", "op.toml"),
                ("TELCO_DATABASE_URL", "postgres://x"),
                ("TELCO_API_KEYS", "desk operator short; crm boss 0123456789abcdef-x; Bad read 0123456789abcdef-y; bi read 0123456789abcdef-z b@d"),
            ],
            "",
        )
        .unwrap_err();
        for want in [
            "16 characters",
            "a known role (for example operator, read, finance or customer:<account-uuid>)",
            "[a-z][a-z0-9-]",
            "not a type pattern",
        ] {
            assert!(f.iter().any(|m| m.contains(want)), "{want}: {f:?}");
        }
    }

    #[test]
    fn keys_carry_a_role_and_patterns_in_full() {
        let c = read(
            &[
                ("TELCO_OPERATOR", "op.toml"),
                ("TELCO_DATABASE_URL", "postgres://x"),
                ("TELCO_API_KEYS", "desk operator 0123456789abcdef-a\ncrm integration 0123456789abcdef-b contract,customer.moved\nedge prepaid-oss 0123456789abcdef-c"),
            ],
            "",
        )
        .unwrap();
        assert_eq!(c.keys.len(), 3);
        assert_eq!(c.keys[2].role, crate::auth::Role::PrepaidOss);
        assert_eq!(c.keys[1].role, crate::auth::Role::Integration);
        assert_eq!(
            c.keys[1].patterns,
            ["de.telco.contract.*", "de.telco.customer.moved"]
        );
    }

    #[test]
    fn rotating_credentials_preserves_the_caller_and_retires_the_old_secret() {
        use crate::auth::Keys;
        let old = "old-credential-012345";
        let new = "new-credential-012345";
        let line = format!("crm integration {new} de.telco.customer.*,contract,contract");
        let env = with(&[("TELCO_API_KEYS_FILE", "keys")]);
        let mut combined = env.clone();
        let old_line = format!("crm integration {old} contract,customer");
        combined.push(("TELCO_API_KEYS", &old_line));
        let overlap = Keys(read(&combined, &line).unwrap().keys.into());
        let caller = overlap.named("crm").unwrap();
        assert_eq!(overlap.caller(old), Some(caller.clone()));
        assert_eq!(overlap.caller(new), Some(caller.clone()));
        let retired = Keys(read(&env, &line).unwrap().keys.into());
        assert_eq!(retired.caller(old), None);
        assert_eq!(retired.caller(new), Some(caller));
    }

    #[test]
    fn ambiguous_credentials_and_malformed_scopes_fail_without_printing_secrets() {
        let env = with(&[("TELCO_API_KEYS_FILE", "keys")]);
        for (entry, reason) in [
            ("other read 0123456789abcdef-token", "already used"),
            (KEY, "already used"),
            ("desk read replacement-token-01234", "same role"),
            (
                "desk operator replacement-token-01234 contract",
                "event patterns",
            ),
            ("other read replacement-token-01234 ,", "not a type pattern"),
            (
                "other read replacement-token-01234 customer,",
                "not a type pattern",
            ),
            (
                "other read replacement-token-01234 bad@scope",
                "not a type pattern",
            ),
        ] {
            let findings = read(&env, entry).unwrap_err().join("\n");
            assert!(findings.contains(reason), "{findings}");
            assert!(!findings.contains(TOKEN));
            assert!(!findings.contains("replacement-token-01234"));
        }
    }

    #[test]
    fn a_partner_rotation_keeps_the_same_billing_account() {
        let env = with(&[("TELCO_API_KEYS_FILE", "keys")]);
        let account = "00000000-0000-0000-0000-000000000001";
        let first = format!("north bill-reader:{account} north-reader-token-01");
        let both = format!("{first}\nnorth bill-reader:{account} north-reader-token-02");
        assert!(read(&env, &both).is_ok());
        let different = format!(
            "{first}\nnorth bill-reader:{} north-reader-token-02",
            uuid::Uuid::nil()
        );
        assert!(
            read(&env, &different)
                .unwrap_err()
                .join("\n")
                .contains("same role")
        );
        assert!(read(&env, "north bill-reader:invalid north-reader-token-01").is_err());
    }

    #[test]
    fn secrets_and_passwords_never_appear_in_debug_output() {
        let c = read(
            &[
                ("TELCO_OPERATOR", "op.toml"),
                ("TELCO_DATABASE_URL", "postgres://billd_app:s3cret@db/telco"),
                ("TELCO_API_KEYS", KEY),
            ],
            "",
        )
        .unwrap();
        let debug = format!("{c:?}");
        assert!(
            !debug.contains(TOKEN) && !debug.contains("s3cret"),
            "{debug}"
        );
        assert!(debug.contains("billd_app:***@db/telco"));
    }

    #[test]
    fn keys_can_come_from_a_file() {
        let c = read(
            &[
                ("TELCO_OPERATOR", "op.toml"),
                ("TELCO_DATABASE_URL", "postgres://x"),
                ("TELCO_API_KEYS_FILE", "/run/secrets/keys"),
            ],
            &format!("# the Desk\n{KEY}\n\nbi read another-token-of-length\n"),
        )
        .unwrap();
        assert_eq!(c.keys.len(), 2);
    }

    #[test]
    fn plain_http_is_refused_outside_development_except_loopback() {
        let v = vars(&[
            ("A", "http://contractd:9401"),
            ("B", "https://contractd.example"),
            ("C", "http://127.0.0.1:9401"),
            ("D", "ftp://x"),
        ]);
        let mut r = Reader::new(&v, files(""));
        assert!(r.url("A", Environment::Production).is_none());
        assert!(r.url("B", Environment::Production).is_some());
        assert!(r.url("C", Environment::Production).is_some());
        assert!(r.url("A", Environment::Development).is_some());
        assert!(!r.check_url("peer", "http://localhost.example", Environment::Production));
        assert!(r.url("D", Environment::Development).is_none());
        assert!(r.url("E", Environment::Development).is_none());
        assert_eq!(r.findings.len(), 4, "{:?}", r.findings);
        assert!(r.findings.iter().all(|f| !f.contains("contractd:9401")));
    }

    #[test]
    fn short_secrets_stop_the_start_without_printing_them() {
        let v = vars(&[("TELCO_INBOX_SECRETS", "tooshort-geheim")]);
        let mut r = Reader::new(&v, files(""));
        assert!(r.secrets("TELCO_INBOX_SECRETS").is_empty());
        assert_eq!(r.findings.len(), 1);
        assert!(!r.findings[0].contains("geheim"), "{:?}", r.findings);
        let long = "x".repeat(40);
        let v = vars(&[(
            "TELCO_INBOX_SECRETS",
            &format!("{long}, whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"),
        )]);
        let mut r = Reader::new(&v, files(""));
        assert_eq!(r.secrets("TELCO_INBOX_SECRETS").len(), 2);
        assert!(r.findings.is_empty());
    }

    #[test]
    fn a_missing_or_incomplete_operator_stops_the_start() {
        let dev = [
            ("TELCO_DATABASE_URL", "postgres://x"),
            ("TELCO_ENVIRONMENT", "development"),
        ];
        let v = vars(&dev);
        let mut r = Reader::new(&v, |_: &str| Ok(String::new()));
        let c = r.common("billd", 9402);
        let f = r.finish(c).unwrap_err();
        assert!(
            f.iter().any(|m| m.contains("TELCO_OPERATOR is required")),
            "{f:?}"
        );
        let with_op: Vec<(&str, &str)> = dev
            .iter()
            .copied()
            .chain([("TELCO_OPERATOR", "op.toml")])
            .collect();
        let v = vars(&with_op);
        let no_phone = OPERATOR.replace("phone = \"0800 1234567\"", "phone = \"\"");
        let mut r = Reader::new(&v, |_: &str| Ok(no_phone.clone()));
        let c = r.common("billd", 9402);
        let f = r.finish(c).unwrap_err();
        assert!(
            f.iter()
                .any(|m| m.contains("phone is empty") && m.contains("DE-TKG-62-1-content")),
            "{f:?}"
        );
        let bad_iban = OPERATOR.replace("DE02120300000000202051", "DE00120300000000202051");
        let mut r = Reader::new(&v, |_: &str| Ok(bad_iban.clone()));
        let c = r.common("billd", 9402);
        assert!(
            r.finish(c)
                .unwrap_err()
                .iter()
                .any(|m| m.contains("iban is invalid"))
        );
        let mut r = Reader::new(&v, |_: &str| Ok(OPERATOR.to_owned()));
        let c = r.common("billd", 9402);
        assert_eq!(
            r.finish(c).unwrap().operator.name,
            "Stadtwerke Musterstadt GmbH"
        );
    }
}

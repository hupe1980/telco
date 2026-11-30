//! Billing tariffs, loaded at startup and indexed by `id@version`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use telco_core::{PriceBook, Prices};

/// Compiled price books by `id@version`.
#[derive(Debug, Default, Clone)]
pub struct Registry {
    by_ref: BTreeMap<String, Arc<PriceBook>>,
    pub(crate) investigation_books: Vec<String>,
    pub(crate) selfcare_origin: Option<String>,
    pub(crate) replay_sources: BTreeMap<String, Vec<(String, String)>>,
    pub(crate) published: Arc<BTreeMap<String, Arc<PriceBook>>>,
}

/// A loaded book, as listed by the API.
#[derive(Debug, Serialize)]
pub struct Listed {
    /// `id@version`, the value a plan assignment pins.
    pub reference: String,
    /// The book id.
    pub id: String,
    /// The version label.
    pub version: String,
    /// The content hash.
    pub hash: String,
    /// Gross or net.
    pub prices: Prices,
}

/// The reference a plan assignment pins: `id@version`.
pub fn reference(book: &PriceBook) -> String {
    format!("{}@{}", book.id(), book.version())
}

impl Registry {
    /// A registry of already compiled books; two books with one reference are refused.
    pub fn from_books(books: impl IntoIterator<Item = PriceBook>) -> Result<Self, String> {
        let mut by_ref = BTreeMap::new();
        for b in books {
            let r = reference(&b);
            if by_ref.insert(r.clone(), Arc::new(b)).is_some() {
                return Err(format!("two price books are both {r}"));
            }
        }
        Ok(Self {
            by_ref,
            ..Self::default()
        })
    }

    /// Loads every book directory below `dir` (each holding a `book.toml`).
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::load_for_replay(dir, "")
    }

    /// Only explicitly published complete tariff books can accompany a shared replay.
    pub fn load_for_replay(dir: &Path, allowed: &str) -> Result<Self, String> {
        let mut eligible: std::collections::BTreeSet<_> = allowed
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .collect();
        let mut books = Vec::new();
        let mut sources = BTreeMap::new();
        for path in telco_service::books::directories(dir)? {
            let files = telco_service::books::read_book(&path)?;
            let book =
                telco_core::compile(&files).map_err(|e| format!("{}: {e}", path.display()))?;
            let name = reference(&book);
            if eligible.remove(name.as_str()) {
                let mut public = Vec::new();
                for (path, bytes) in files {
                    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                    let mut data: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
                    data.remove("test");
                    if !data.is_empty() {
                        let filename = if path == "book.toml" {
                            path
                        } else {
                            format!("tariff-{}.toml", public.len())
                        };
                        public.push((filename, toml::to_string(&data).map_err(|e| e.to_string())?));
                    }
                }
                sources.insert(name, public);
            }
            books.push(book);
        }
        if !eligible.is_empty() {
            return Err("TELCO_PUBLIC_REPLAY_BOOKS names an unavailable price book".into());
        }
        let mut registry = Self::from_books(books)?;
        registry.replay_sources = sources;
        Ok(registry)
    }

    /// Pinned tariff versions eligible for the operator's investigation cohort.
    #[must_use]
    pub fn investigate(mut self, books: &str) -> Self {
        self.investigation_books = books
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect();
        self
    }

    /// Use only the configured customer origin in verification QR codes.
    pub fn selfcare_origin(mut self, origin: Option<&str>) -> Result<Self, String> {
        if let Some(value) = origin {
            let parsed = reqwest::Url::parse(value).map_err(|e| e.to_string())?;
            let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if !(parsed.scheme() == "https" || (local && parsed.scheme() == "http"))
                || parsed.path() != "/"
                || parsed.host_str().is_none()
                || parsed.fragment().is_some()
                || parsed.query().is_some()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(
                    "TELCO_SELFCARE_ORIGIN requires an HTTPS origin (HTTP on loopback)".into(),
                );
            }
            self.selfcare_origin = Some(parsed.origin().ascii_serialization());
        }
        Ok(self)
    }

    pub(crate) fn invoice_url(&self, id: uuid::Uuid) -> Option<String> {
        self.selfcare_origin
            .as_ref()
            .map(|origin| format!("{origin}/?bill={id}"))
    }

    /// A book by `id@version`.
    pub fn get(&self, reference: &str) -> Option<&PriceBook> {
        self.by_ref.get(reference).map(AsRef::as_ref)
    }

    /// Selects the exact plan references that the anonymous checker may rate.
    pub fn publish(mut self, plans: &str) -> Result<Self, String> {
        let mut published = BTreeMap::new();
        for entry in plans.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let reference = entry
                .parse::<telco_core::quote::PlanRef>()
                .map_err(|_| format!("invalid TELCO_PUBLIC_PLANS reference: {entry}"))?;
            let book = self
                .by_ref
                .get(&reference.book_reference())
                .filter(|book| book.plan(&reference.plan).is_some())
                .ok_or_else(|| {
                    format!("TELCO_PUBLIC_PLANS references an unloaded plan: {entry}")
                })?;
            published.insert(entry.to_owned(), Arc::clone(book));
        }
        self.published = Arc::new(published);
        Ok(self)
    }

    /// Every loaded book.
    pub fn list(&self) -> Vec<Listed> {
        self.by_ref
            .iter()
            .map(|(r, b)| Listed {
                reference: r.clone(),
                id: b.id().to_owned(),
                version: b.version().to_owned(),
                hash: b.hash().to_owned(),
                prices: b.prices(),
            })
            .collect()
    }
}

/// A plan as the Desk lists it: its regular monthly gross.
#[derive(Debug, Serialize)]
pub struct PlanView {
    /// The plan id.
    pub id: String,
    /// The tariff's name.
    pub name: String,
    /// Gross of a regular month (the seventh of a contract), when it rates.
    #[serde(with = "telco_core::money::opt_cents")]
    pub regular_month: Option<telco_core::Decimal>,
}

/// A golden test's result.
#[derive(Debug, Serialize)]
pub struct TestView {
    /// The test's name.
    pub name: String,
    /// Whether every line and total matched.
    pub passed: bool,
    /// One sentence per difference.
    pub diffs: Vec<String>,
}

/// A loaded book: its plans and its golden tests.
#[derive(Debug, Serialize)]
pub struct BookView {
    /// `id@version`.
    pub reference: String,
    /// Gross or net.
    pub prices: Prices,
    /// The content hash.
    pub hash: String,
    /// The plans.
    pub plans: Vec<PlanView>,
    /// The golden tests, run now.
    pub tests: Vec<TestView>,
}

/// What the Desk shows of one book: computed by the pure crate, as the CLI does.
pub fn view(book: &PriceBook) -> BookView {
    let same = telco_core::diff::books(book, book);
    let plans = book
        .plans()
        .map(|(id, p)| PlanView {
            id: id.to_owned(),
            name: p.name.clone(),
            regular_month: same
                .cases
                .iter()
                .find(|c| c.plan == id && c.name.ends_with("regulärer Monat"))
                .and_then(|c| match &c.new {
                    telco_core::diff::Outcome::Gross { amount } => Some(*amount),
                    _ => None,
                }),
        })
        .collect();
    let tests = telco_core::run_golden(book)
        .into_iter()
        .map(|r| TestView {
            name: r.name,
            passed: r.passed,
            diffs: r.diffs,
        })
        .collect();
    BookView {
        reference: reference(book),
        prices: book.prices(),
        hash: book.hash().to_owned(),
        plans,
        tests,
    }
}

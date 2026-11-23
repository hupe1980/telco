//! The price books telcod rates with, loaded at start and looked up by `id@version`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use telco::{Limits, PriceBook, Prices};

/// Compiled price books by `id@version`.
#[derive(Debug, Default, Clone)]
pub struct Registry {
    by_ref: BTreeMap<String, Arc<PriceBook>>,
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
        Ok(Self { by_ref })
    }

    /// Loads every book directory below `dir` (each holding a `book.toml`).
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut books = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("book.toml").is_file())
            .collect();
        entries.sort();
        for book_dir in entries {
            let files = read_book(&book_dir)?;
            books.push(telco::compile(&files).map_err(|r| format!("{}: {r}", book_dir.display()))?);
        }
        Self::from_books(books)
    }

    /// A book by `id@version`.
    pub fn get(&self, reference: &str) -> Option<&PriceBook> {
        self.by_ref.get(reference).map(AsRef::as_ref)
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

fn read_book(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let limits = Limits::default();
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)
            .map_err(|e| format!("cannot read {}: {e}", d.display()))?
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "toml") {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel.starts_with("usage") {
                    continue;
                }
                let len = entry.metadata().map_err(|e| e.to_string())?.len();
                if usize::try_from(len).unwrap_or(usize::MAX) > limits.file_bytes {
                    return Err(format!("{rel}: {len} bytes exceed the limit"));
                }
                out.push((rel, std::fs::read(&path).map_err(|e| e.to_string())?));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// A plan as the Desk lists it: its regular monthly gross.
#[derive(Debug, Serialize)]
pub struct PlanView {
    /// The plan id.
    pub id: String,
    /// The tariff's name.
    pub name: String,
    /// Gross of a regular month (the seventh of a contract), when it rates.
    #[serde(with = "telco::money::opt_cents")]
    pub regular_month: Option<telco::Decimal>,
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
    let same = telco::diff::books(book, book);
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
                    telco::diff::Outcome::Gross { amount } => Some(*amount),
                    _ => None,
                }),
        })
        .collect();
    let tests = telco::run_golden(book)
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

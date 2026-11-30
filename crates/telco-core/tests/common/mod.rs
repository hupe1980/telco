//! Shared helpers for the integration tests: reading the sample books.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use telco_core::PriceBook;

pub fn books_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks")
}

#[allow(
    clippy::disallowed_methods,
    reason = "tests read the sample books from disk; the library never does"
)]
pub fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "toml") {
                let rel = p
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if !rel.starts_with("usage") {
                    out.push((rel, std::fs::read(&p).unwrap()));
                }
            }
        }
    }
    out.sort();
    out
}

pub fn book(name: &str) -> PriceBook {
    telco_core::compile(&files(&books_dir().join(name))).unwrap()
}

pub fn all_books() -> Vec<PriceBook> {
    ["example-fibre", "example-mobile", "example-business"]
        .into_iter()
        .map(book)
        .collect()
}

/// A one-file book from TOML text.
pub fn inline(toml: &str) -> Result<PriceBook, telco_core::Refusal> {
    telco_core::compile(&[("book.toml".to_owned(), toml.as_bytes().to_vec())])
}

pub const HEADER: &str = r#"
[book]
id = "t"
version = "1"
prices = "gross"
currency = "EUR"

[tax.standard]
rates = [{ from = "2019-01-01", percent = "19" }]
"#;
pub mod sample;

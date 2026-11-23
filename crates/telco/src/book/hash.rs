//! The canonical content hash of a compiled book.

use sha2::{Digest, Sha256};
use std::fmt::Write as _;

use super::PriceBook;

/// `sha256:` + hex over the canonical JSON of the compiled book (tests excluded).
///
/// The compiled model has a fixed field order and ordered maps, and decimals are
/// normalized strings, so the hash depends on what the book prices — not on file
/// order, comments or formatting.
pub(crate) fn content_hash(book: &PriceBook) -> String {
    let canonical = serde_json::to_vec(book).unwrap_or_default();
    let digest = Sha256::digest(&canonical);
    let mut out = String::from("sha256:");
    for b in &digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

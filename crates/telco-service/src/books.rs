//! Load compiled price books from a deployment directory.
use std::path::Path;
use telco_core::{Limits, PriceBook};

/// Load one book from each book directory under the configured root.
pub fn load(dir: &Path) -> Result<Vec<PriceBook>, String> {
    let mut books = Vec::new();
    for path in directories(dir)? {
        let files = read_book(&path)?;
        books.push(telco_core::compile(&files).map_err(|r| format!("{}: {r}", path.display()))?);
    }
    Ok(books)
}

/// The price-book directories in deterministic order.
pub fn directories(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("book.toml").is_file())
        .collect();
    entries.sort();
    Ok(entries)
}

/// Read a single price book with compiler input size limits.
pub fn read_book(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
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

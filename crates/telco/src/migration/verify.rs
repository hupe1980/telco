//! Compare a saved review artifact to a fresh calculation from its source package.
use std::path::Path;

use serde_json::Value;

use super::{error, package_report, read_input};

pub(super) fn report(package: &Path, report: &Path) -> Result<Vec<u8>, Value> {
    let saved = read_input(report)?;
    let expected = package_report(package, true)?;
    // stdout redirection may append the terminal newline (LF or CRLF).
    let contents = saved
        .strip_suffix(b"\r\n")
        .or_else(|| saved.strip_suffix(b"\n"))
        .unwrap_or(&saved);
    if contents != expected {
        return Err(error(
            "migration.report-mismatch",
            "Der Bericht stimmt nicht mit der Neuberechnung aus diesem Paket überein.",
        ));
    }
    Ok(br#"{"verified":true}"#.to_vec())
}

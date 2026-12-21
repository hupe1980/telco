//! The sample letter and call list, with their SHA-256: what veraPDF validates and what every
//! machine must render byte for byte.
//!
//! ```text
//! cargo run -p telco-render --example samples -- samples          # write files and SHA256SUMS
//! cargo run -p telco-render --example samples -- --check samples  # compare with the committed sums
//! ```

#[path = "../../telco-core/tests/common/mod.rs"]
#[allow(unused_imports)]
mod common;

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

use common::sample;
use sha2::{Digest, Sha256};
use telco_core::contract::Salutation;
use telco_core::document::renewal_notice;
use telco_render::html;
use telco_render::pdf::{self, ItemisedCall};
use time::macros::date;

/// Every sample: its file name and its bytes. Fixed inputs only — no clock, no
/// environment — so the same build renders the same bytes anywhere.
fn samples() -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let e = |e: telco_render::RenderError| e.to_string();
    let letter = renewal_notice(
        &sample::operator(),
        &sample::consumer(Salutation::Sie),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .map_err(|e| e.message)?;
    let call =
        |answered_at: &str, destination: &str, seconds, billed_units, amount: &str| ItemisedCall {
            answered_at: answered_at.to_owned(),
            destination: destination.to_owned(),
            seconds,
            billed_units,
            amount: amount.to_owned(),
            lines: vec![0],
        };
    let calls = [
        call("05.10.2026 14:03", "0171 23456xx", 61, 120, "0.38"),
        call("12.10.2026 18:40", "0160 98765xx", 754, 780, "2.47"),
    ];
    Ok(vec![
        ("letter.html", html::letter(&letter).into_bytes()),
        ("letter.pdf", pdf::letter(&letter).map_err(e)?),
        (
            "itemisation.pdf",
            pdf::itemisation("UE-2026-000001", date!(2026 - 11 - 01), "gross", &calls)
                .map_err(e)?,
        ),
    ])
}

fn sums(files: &[(&str, Vec<u8>)]) -> String {
    let mut out = String::new();
    for (name, bytes) in files {
        for b in Sha256::digest(bytes) {
            let _ = write!(out, "{b:02x}");
        }
        let _ = writeln!(out, "  {name}");
    }
    out
}

#[allow(clippy::disallowed_methods, reason = "a tool that writes files")]
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (check, dir) = match args.as_slice() {
        [flag, dir] if flag == "--check" => (true, dir.clone()),
        [dir] => (false, dir.clone()),
        _ => {
            eprintln!("usage: samples [--check] DIR");
            return ExitCode::from(2);
        }
    };
    let files = match samples() {
        Ok(f) => f,
        Err(why) => {
            eprintln!("✗ a sample did not render: {why}");
            return ExitCode::FAILURE;
        }
    };
    let now = sums(&files);
    let dir = Path::new(&dir);
    if check {
        let committed = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap_or_default();
        if committed == now {
            println!("✓ {} samples, byte for byte as published", files.len());
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "✗ the samples differ from {}:",
            dir.join("SHA256SUMS").display()
        );
        for (want, got) in committed.lines().zip(now.lines()) {
            if want != got {
                eprintln!("  committed {want}\n  rendered  {got}");
            }
        }
        eprintln!("  a deliberate change: just samples, then commit samples/");
        return ExitCode::FAILURE;
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("✗ {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    for (name, bytes) in &files {
        if let Err(e) = std::fs::write(dir.join(name), bytes) {
            eprintln!("✗ {name}: {e}");
            return ExitCode::FAILURE;
        }
    }
    if let Err(e) = std::fs::write(dir.join("SHA256SUMS"), &now) {
        eprintln!("✗ SHA256SUMS: {e}");
        return ExitCode::FAILURE;
    }
    print!("{now}");
    println!("✓ {} samples in {}", files.len(), dir.display());
    ExitCode::SUCCESS
}

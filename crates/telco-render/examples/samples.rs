//! The sample bills, with their SHA-256: what the proof lanes validate and what every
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
use telco_core::document::PaymentMethod;
use telco_render::{einvoice, html};

/// Every sample: its file name and its bytes. Fixed inputs only — no clock, no
/// environment — so the same build renders the same bytes anywhere.
fn samples() -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    let e = |e: telco_render::RenderError| e.to_string();
    let consumer = sample::october(Salutation::Sie, PaymentMethod::Transfer);
    let zugferd = sample::business_bill(None);
    let xrechnung = sample::business_bill(Some("991-01234-56"));
    Ok(vec![
        ("consumer.html", html::bill(&consumer).into_bytes()),
        ("consumer.pdf", einvoice::pdf(&consumer).map_err(e)?),
        ("zugferd.pdf", einvoice::pdf(&zugferd).map_err(e)?),
        (
            "zugferd.cii.xml",
            einvoice::xml(&zugferd).map_err(e)?.into_bytes(),
        ),
        ("xrechnung.pdf", einvoice::pdf(&xrechnung).map_err(e)?),
        (
            "xrechnung.ubl.xml",
            einvoice::xml(&xrechnung).map_err(e)?.into_bytes(),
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
            println!("✓ {} sample bills, byte for byte as published", files.len());
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "✗ the sample bills differ from {}:",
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
    println!("✓ {} sample bills in {}", files.len(), dir.display());
    ExitCode::SUCCESS
}

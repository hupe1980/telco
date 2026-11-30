//! Prepare and independently verify an offline billing assurance pack.
mod bundle;
mod controls;
mod rating;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{Value, json};

const TARIFF_LIMIT: u64 = 64 * 1024;
const REVIEW_LIMIT: u64 = 1024 * 1024;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Recalculate synthetic tariff vectors and list their model fingerprints.
    TariffCheck { tariffs: PathBuf },
    /// Assess a review and its synthetic tariff checks, then publish an unsigned pack.
    Prepare {
        /// Typed operator scope, evidence references and period aggregates (JSON).
        review: PathBuf,
        /// Synthetic metered tariff recipes and expected prices (JSON).
        tariffs: PathBuf,
        /// New local directory for the manifest, German report and validated inputs.
        #[arg(long)]
        out: PathBuf,
    },
    /// Authenticate a signed pack and independently reconstruct its findings.
    Verify {
        /// Directory containing the signed manifest and its three artifacts.
        pack: PathBuf,
        /// Trusted binary `OpenPGP` public keyring supplied by the reviewer.
        #[arg(long)]
        keyring: PathBuf,
        /// Full primary-key fingerprint confirmed independently of the pack.
        #[arg(long)]
        fingerprint: String,
    },
}

struct Assessed {
    files: BTreeMap<String, Vec<u8>>,
    gaps: usize,
    cases: usize,
}

fn assess(review: &[u8], tariffs: &[u8]) -> Result<Assessed, String> {
    let rating = rating::evaluate(tariffs)?;
    let assessment = controls::assess(review, &rating.digests, &rating.passed)?;
    let files = BTreeMap::from([
        ("report.html".into(), assessment.report.into_bytes()),
        ("review.json".into(), assessment.review),
        ("tariffs.json".into(), rating.canonical),
    ]);
    Ok(Assessed {
        files,
        gaps: assessment.gaps,
        cases: rating.cases,
    })
}

fn execute(command: Command) -> Result<(Value, u8), String> {
    let (manifest, checked, integrity) = match command {
        Command::TariffCheck { tariffs } => {
            let rating = rating::evaluate(&bundle::read_file(&tariffs, TARIFF_LIMIT)?)?;
            let passed = rating.passed == rating.digests;
            return Ok((
                json!({"models":rating.checks, "tariff_cases":rating.cases}),
                u8::from(!passed),
            ));
        }
        Command::Prepare {
            review,
            tariffs,
            out,
        } => {
            let checked = assess(
                &bundle::read_file(&review, REVIEW_LIMIT)?,
                &bundle::read_file(&tariffs, TARIFF_LIMIT)?,
            )?;
            let manifest = bundle::prepare(&out, &checked.files)?;
            (manifest, checked, "unsigned")
        }
        Command::Verify {
            pack,
            keyring,
            fingerprint,
        } => {
            let (manifest, files) = bundle::verify(&pack, &keyring, &fingerprint)?;
            let input = |key: &str| {
                files
                    .get(key)
                    .ok_or_else(|| "Pflichtdatei fehlt.".to_owned())
            };
            let checked = assess(input("review.json")?, input("tariffs.json")?)?;
            if checked.files != files {
                return Err("Bericht oder Eingaben stimmen nicht mit der unabhängigen Neuberechnung überein.".into());
            }
            (manifest, checked, "verified")
        }
    };
    let complete = checked.gaps == 0;
    let result = json!({
        "integrity": integrity, "coverage": if complete { "complete" } else { "gaps" },
        "gaps": checked.gaps, "tariff_cases": checked.cases, "manifest_sha256": manifest,
    });
    Ok((result, u8::from(!complete)))
}

/// Print a bounded JSON outcome. A prepared or authenticated pack may have open gaps.
pub fn run(command: Command) -> ExitCode {
    let (code, integrity) = match &command {
        Command::TariffCheck { .. } => ("evidence.tariff-check", "unchecked"),
        Command::Prepare { .. } => ("evidence.prepare", "unchecked"),
        Command::Verify { .. } => ("evidence.verify", "invalid"),
    };
    let (result, status) = execute(command).unwrap_or_else(|message| {
        (
            json!({"code":code,"message":message,"coverage":"unknown",
                "integrity":integrity}),
            2,
        )
    });
    if writeln!(io::stdout().lock(), "{result}").is_err() {
        return ExitCode::from(2);
    }
    ExitCode::from(status)
}

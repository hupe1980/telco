//! Rehearse a legacy snapshot locally with the same composition used by billd.
mod package;
mod register;

pub use register::RegisterCheck;
mod shadow;
mod verify;

use crate::input::{MAX_BYTES, ReadError, read_bounded};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(clap::Subcommand)]
pub enum Command {
    /// Validate the snapshot and print its digest, tariff pins or diagnostics as JSON.
    Validate { package: PathBuf },
    /// Re-bill every imported account and cycle. Print a JSON report for the Desk.
    Shadow { package: PathBuf },
    /// Compare legacy invoice headers against an independent register. Exit 1 reports differences.
    Reconcile {
        package: PathBuf,
        register: PathBuf,
        /// Include affected opaque account and invoice IDs for local investigation.
        #[arg(long)]
        details: bool,
    },
    /// Verify a saved shadow report by recomputing it from the original snapshot.
    Verify { package: PathBuf, report: PathBuf },
}

fn error(code: &'static str, message: &'static str) -> Value {
    json!({"code":code,"message":message})
}

/// Read one regular local input through a single handle, bounded to 16 MiB.
pub fn read_input(path: &Path) -> Result<Vec<u8>, Value> {
    read_bounded(path).map_err(|reason| match reason {
        ReadError::Unreadable => error("migration.read", "Eingabedatei nicht lesbar."),
        ReadError::NotRegularOrTooLarge => error(
            "migration.file",
            "Reguläre Eingabedatei bis 16 MiB erforderlich.",
        ),
        ReadError::TooLarge => error("migration.file", "Eingabedatei überschreitet 16 MiB."),
    })
}

#[derive(serde::Serialize)]
struct ShadowReport<'a> {
    format: &'static str,
    snapshot_digest: String,
    tariffs: std::collections::BTreeMap<&'a String, &'a str>,
    invoices: Vec<shadow::Comparison<'a>>,
}

fn report_limit() -> Value {
    error(
        "migration.report-limit",
        "Bericht überschreitet 16 MiB. Weniger Konten je Paket auswählen.",
    )
}

/// Reserve one byte for the stdout newline. The same budget is used while measuring
/// invoices and while writing the final report with its outer envelope.
struct Budget<W> {
    output: W,
    remaining: usize,
}

impl<W: Write> Budget<W> {
    fn new(output: W) -> Self {
        Self {
            output,
            remaining: MAX_BYTES - 1,
        }
    }
}

impl<W: Write> Write for Budget<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(std::io::Error::other("report limit"));
        }
        let written = self.output.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

fn execute(command: Command) -> Result<(Vec<u8>, u8), Value> {
    match command {
        Command::Verify { package, report } => Ok((verify::report(&package, &report)?, 0)),
        Command::Validate { package } => Ok((package_report(&package, false)?, 0)),
        Command::Shadow { package } => Ok((package_report(&package, true)?, 0)),
        Command::Reconcile {
            package,
            register,
            details,
        } => {
            let bytes = read_input(&package)?;
            let (package, books) = parse(&bytes)?;
            let (report, report_digest) = fresh_shadow(&package, &books, digest(&bytes))?;
            let result = register::compare(
                &read_input(&register)?,
                &package.source,
                &package.snapshot,
                &package.periods,
                &report,
                &report_digest,
                details,
            )?;
            let body = if details {
                serde_json::to_vec(&result)
            } else {
                serde_json::to_vec_pretty(&result)
            }
            .map_err(|_| report_limit())?;
            Ok((body, u8::from(!result.complete)))
        }
    }
}

fn package_report(path: &Path, shadow: bool) -> Result<Vec<u8>, Value> {
    let bytes = read_input(path)?;
    let (package, books) = parse(&bytes)?;
    render(&package, &books, digest(&bytes), shadow)
}

fn fresh_shadow(
    package: &package::Package,
    books: &Books,
    snapshot_digest: String,
) -> Result<(Value, String), Value> {
    let output = render(package, books, snapshot_digest, true)?;
    let report = serde_json::from_slice(&output).map_err(|_| report_limit())?;
    Ok((report, digest(&output)))
}

type Books = std::collections::BTreeMap<String, telco_core::PriceBook>;

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut digest = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        write!(digest, "{byte:02x}").expect("writing to String is infallible");
    }
    digest
}

fn parse(bytes: &[u8]) -> Result<(package::Package, Books), Value> {
    let package = package::parse(bytes).map_err(|err| {
        if err.line() == 0 {
            error("migration.format", "Unbekanntes Feld im Migrationspaket.")
        } else {
            json!({"code":"migration.format","message":"Paketformat ungültig.","line":err.line(),"column":err.column()})
        }
    })?;
    let books = package
        .validate()
        .map_err(|issues| json!({"code":"migration.invalid","issues":issues}))?;
    Ok((package, books))
}

fn render(
    package: &package::Package,
    books: &Books,
    digest: String,
    run_shadow: bool,
) -> Result<Vec<u8>, Value> {
    let pins = books.iter().map(|(id, book)| (id, book.hash())).collect();
    let mut report = Budget::new(Vec::new());
    if run_shadow {
        serde_json::to_writer_pretty(
            &mut report,
            &ShadowReport {
                format: "telco.shadow-report.v1",
                snapshot_digest: digest,
                tariffs: pins,
                invoices: shadow::compare(package, books)?,
            },
        )
    } else {
        serde_json::to_writer_pretty(
            &mut report,
            &json!({"valid":true,"snapshot_digest":digest,"tariffs":pins}),
        )
    }
    .map_err(|_| report_limit())?;
    Ok(report.output)
}

/// Execute an offline migration command and print its JSON result.
pub fn run(command: Command) -> ExitCode {
    let (bytes, code) = match execute(command) {
        Ok((report, status)) => (report, ExitCode::from(status)),
        Err(problem) => (problem.to_string().into_bytes(), ExitCode::from(2)),
    };
    let mut stdout = std::io::stdout().lock();
    if stdout
        .write_all(&bytes)
        .and_then(|()| stdout.write_all(b"\n"))
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    code
}

/// Source bytes, tariff pins and fresh rating evidence for an explicitly authorized cutover.
pub struct Prepared {
    source: String,
    snapshot: String,
    periods: Vec<telco_core::Period>,
    package: Value,
    digest: String,
    report_digest: String,
    report: Value,
    previous: Vec<telco_core::bill::BillCharge>,
    cutover_on: time::Date,
}

// All facts and digests come from the same read. Keep them together during review,
// reconciliation and apply, including for embedders of the migration library.
impl Prepared {
    /// Validated input, including owner-specific live import data.
    pub fn package(&self) -> &Value {
        &self.package
    }
    /// Fingerprint of the exact input file.
    pub fn digest(&self) -> &str {
        &self.digest
    }
    /// Fingerprint of the original canonical report bytes.
    pub fn report_digest(&self) -> &str {
        &self.report_digest
    }
    /// Fresh comparisons used for source checks and variance decisions.
    pub fn report(&self) -> &Value {
        &self.report
    }
    /// Historical advances for the first live seal.
    pub fn previous(&self) -> &[telco_core::bill::BillCharge] {
        &self.previous
    }
    /// Effective business date declared in the snapshot.
    pub fn cutover_on(&self) -> time::Date {
        self.cutover_on
    }
}

/// Read the file once so the live data and the approval digest refer to the same bytes.
pub fn prepare_cutover(path: &Path) -> Result<Prepared, Value> {
    let bytes = read_input(path)?;
    let (package, books) = parse(&bytes)?;
    let snapshot_digest = digest(&bytes);
    let (report, report_digest) = fresh_shadow(&package, &books, snapshot_digest.clone())?;
    let history = package.cutover_history.ok_or_else(|| {
        error(
            "migration.history",
            "Für den Echtstart fehlen die Vormonatsdaten (cutover_history).",
        )
    })?;
    Ok(Prepared {
        cutover_on: package.cutover_on,
        digest: snapshot_digest,
        source: package.source,
        snapshot: package.snapshot,
        periods: package.periods,
        report_digest,
        previous: history.prior_charges,
        report,
        package: serde_json::from_slice(&bytes)
            .map_err(|_| error("migration.format", "Paketformat ungültig."))?,
    })
}

/// Compare an independently supplied register with the already re-rated cutover snapshot.
pub fn reconcile_register(run: &Prepared, path: &Path) -> Result<RegisterCheck, Value> {
    register::compare(
        &read_input(path)?,
        &run.source,
        &run.snapshot,
        &run.periods,
        &run.report,
        &run.report_digest,
        false,
    )
}

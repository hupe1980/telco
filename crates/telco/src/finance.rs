//! Discover issued accounting batches and reconcile their target-ledger turnover.
mod batches;
mod month;
mod receipt;

use crate::input::{self, MAX_BYTES};
pub use month::{MonthReview, review_month};
use receipt::Receipt;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use telco_core::Period;
use uuid::Uuid;

#[derive(clap::Subcommand)]
pub enum Command {
    /// List the original and supplementary DATEV batches for one fiscal client and month.
    Batches(batches::Selection),
    /// Review all issued DATEV batches for a month against independent target movements.
    ReviewMonth {
        /// Saved output from telco finance batches.
        register: PathBuf,
        /// Directory containing receipts/ and imports/ with files named BATCH-UUID.json.
        evidence_dir: PathBuf,
    },
    /// Compare an issued DATEV receipt with the imported batch's independent turnover.
    Reconcile {
        /// Original accountingd export receipt.
        receipt: PathBuf,
        /// Target-ledger movements for this batch in telco.datev-import.v1 format.
        imported: PathBuf,
    },
}

use crate::input::{Object, digest};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Turnover {
    debit_cents: String,
    credit_cents: String,
}

impl Turnover {
    fn amounts(&self) -> Option<(i128, i128)> {
        Some((cents(&self.debit_cents)?, cents(&self.credit_cents)?))
    }
}

// A target Generalumkehr can reduce the original side. Keep the signed value on that side.
fn cents(text: &str) -> Option<i128> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty()
        || digits.len() > 39
        || (text != "0" && digits.starts_with('0'))
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok()
}

fn number(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len())
        && !text.starts_with('0')
        && text.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    format: String,
    batch_id: Uuid,
    month: Period,
    adviser: String,
    client: String,
    controls: Vec<Object<ImportRow>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportRow {
    account: String,
    debit_cents: String,
    credit_cents: String,
}

type Accounts = BTreeMap<String, Turnover>;

impl Import {
    fn parse(bytes: &[u8]) -> Result<Self, Value> {
        let target: Self = parse(bytes, "import")?;
        if target.format != "telco.datev-import.v1" {
            return Err(
                json!({"code":"finance.format","input":"import","message":"Import im Format telco.datev-import.v1 angeben."}),
            );
        }
        Ok(target)
    }

    fn into_accounts(self) -> Result<Accounts, Value> {
        let mut controls = Accounts::new();
        for (index, Object(item)) in self.controls.into_iter().enumerate() {
            let turnover = Turnover {
                debit_cents: item.debit_cents,
                credit_cents: item.credit_cents,
            };
            if !number(&item.account, 1, 9) || turnover.amounts().is_none() {
                return Err(
                    json!({"code":"finance.import","message":"Kontonummer und Centbeträge der Importzeile prüfen.","row":index + 1}),
                );
            }
            match controls.entry(item.account) {
                Entry::Vacant(slot) => {
                    slot.insert(turnover);
                }
                Entry::Occupied(_) => {
                    return Err(
                        json!({"code":"finance.import","message":"Konto in der Importliste mehrfach enthalten.","row":index + 1}),
                    );
                }
            }
        }
        Ok(controls)
    }
}

/// Result for a single issued batch. Differences are ordered by numeric account.
#[derive(Debug, Serialize)]
pub struct Report {
    format: &'static str,
    /// Both sides contain the same accounts, debit cents and credit cents.
    pub matched: bool,
    receipt_sha256: String,
    import_sha256: String,
    receipt_accounts: usize,
    import_accounts: usize,
    differences: Vec<Difference>,
}

#[derive(Debug, Serialize)]
struct Difference {
    account: String,
    receipt: Option<Turnover>,
    imported: Option<Turnover>,
}

fn parse<T: DeserializeOwned>(bytes: &[u8], side: &'static str) -> Result<T, Value> {
    if bytes.len() > MAX_BYTES {
        return Err(
            json!({"code":"finance.file","input":side,"message":"Eingabedatei überschreitet 16 MiB."}),
        );
    }
    serde_json::from_slice::<Object<T>>(bytes).map(|object| object.0).map_err(|e| {
        json!({"code":"finance.format","input":side,"message":"JSON-Format prüfen.","line":e.line(),"column":e.column()})
    })
}

/// Compare the original bytes of a receipt and a target-system control extract.
/// A valid mismatch is a report. Invalid or unrelated inputs return a redacted diagnostic.
pub fn compare(receipt: &[u8], imported: &[u8]) -> Result<Report, Value> {
    let received = Receipt::parse(receipt)?;
    let target = Import::parse(imported)?;
    let fields: Vec<_> = [
        ("batch_id", received.id != target.batch_id),
        ("month", received.month != target.month),
        ("adviser", received.adviser != target.adviser),
        ("client", received.client != target.client),
    ]
    .into_iter()
    .filter_map(|(field, differs)| differs.then_some(field))
    .collect();
    if !fields.is_empty() {
        return Err(
            json!({"code":"finance.scope","fields":fields,"message":"Import und Quittung gehören zu unterschiedlichen Stapeln, Buchungsmonaten oder Mandanten. Gekennzeichnete Felder prüfen."}),
        );
    }
    let observed = target.into_accounts()?;
    let import_accounts = observed.len();
    let receipt_accounts = received.controls.len();
    let differences = differences(received.controls, observed);
    Ok(Report {
        format: "telco.datev-reconciliation.v1",
        matched: differences.is_empty(),
        receipt_sha256: digest(receipt),
        import_sha256: digest(imported),
        receipt_accounts,
        import_accounts,
        differences,
    })
}

fn differences(expected_accounts: Accounts, mut observed: Accounts) -> Vec<Difference> {
    let mut differences = Vec::new();
    for (account, expected) in expected_accounts {
        let actual = observed.remove(&account);
        if actual.as_ref() != Some(&expected) {
            differences.push(Difference {
                account,
                receipt: Some(expected),
                imported: actual,
            });
        }
    }
    differences.extend(observed.into_iter().map(|(account, turnover)| Difference {
        account,
        receipt: None,
        imported: Some(turnover),
    }));
    differences
        .sort_unstable_by(|a, b| (a.account.len(), &a.account).cmp(&(b.account.len(), &b.account)));
    differences
}

fn read(path: &Path, side: &'static str) -> Result<Vec<u8>, Value> {
    input::read_bounded(path).map_err(|_| {
        json!({"code":"finance.file","input":side,"message":"Lesbare reguläre Datei bis 16 MiB angeben."})
    })
}

/// Print the report as JSON. Exit statuses are 0 for agreement, 1 for discrepancies and 2 for refusals.
pub fn run(command: Command) -> ExitCode {
    match command {
        Command::Batches(selection) => match batches::read(&selection) {
            Ok(register) => print(&register, 0),
            Err(error) => print(&error, 2),
        },
        Command::ReviewMonth {
            register,
            evidence_dir,
        } => match review_month(&register, &evidence_dir) {
            Ok(report) => print(&report, report.exit_code()),
            Err(error) => print(&error, 2),
        },
        Command::Reconcile { receipt, imported } => {
            match (|| compare(&read(&receipt, "receipt")?, &read(&imported, "import")?))() {
                Ok(report) => print(&report, u8::from(!report.matched)),
                Err(error) => print(&error, 2),
            }
        }
    }
}

fn print(value: &impl Serialize, code: u8) -> ExitCode {
    let mut output = io::stdout().lock();
    if serde_json::to_writer(&mut output, value).is_err() || writeln!(output).is_err() {
        return ExitCode::from(2);
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests;

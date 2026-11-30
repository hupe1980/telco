//! Reconcile a complete billd seal month with the sender's independent extract.
use crate::input::{Object, read_bounded};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use telco_core::{Period, period::date_str};
use time::Date;
use uuid::Uuid;

/// Offline delivery evidence commands.
#[derive(clap::Subcommand)]
pub enum Command {
    /// Compare a billd snapshot and a sender extract. Exit 0 for matched, 1 for gaps, 2 for invalid input.
    #[command(
        after_help = "For gaps, give the bill ID and issue code to the listed owner. Refresh the evidence after correction. For a match, record both file digests with the reviewer and decision date."
    )]
    Review {
        /// Original seal-month snapshot from billd.
        snapshot: PathBuf,
        /// Independent transport extract for the same estate and month.
        sender: PathBuf,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    format: String,
    estate: Uuid,
    seal_month: Period,
    #[serde(with = "date_str")]
    from: Date,
    #[serde(with = "date_str")]
    until: Date,
    #[serde(with = "date_str")]
    captured_on: Date,
    eligible_count: usize,
    excluded_credit_count: u64,
    invoices: Vec<Object<Invoice>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invoice {
    bill: Uuid,
    kind: String,
    #[serde(with = "date_str")]
    sealed_on: Date,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    proof: Option<Object<Proof>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    #[serde(with = "date_str")]
    dispatched_on: Date,
    reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extract {
    format: String,
    estate: Uuid,
    seal_month: Period,
    #[serde(with = "date_str")]
    extracted_on: Date,
    rows: Vec<Object<Handoff>>,
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase", deny_unknown_fields)]
enum Handoff {
    Sent {
        bill: Uuid,
        #[serde(with = "date_str")]
        dispatched_on: Date,
        reference: String,
    },
    Pending {
        bill: Uuid,
    },
    Failed {
        bill: Uuid,
    },
}
impl Handoff {
    const fn bill(&self) -> Uuid {
        match self {
            Self::Sent { bill, .. } | Self::Pending { bill } | Self::Failed { bill } => *bill,
        }
    }
}

#[derive(Serialize)]
struct Issue {
    bill: Uuid,
    code: &'static str,
    owner: &'static str,
}

/// Private, reference-free result bound to the exact source files.
#[derive(Serialize)]
pub struct Review {
    format: &'static str,
    estate: Uuid,
    seal_month: Period,
    #[serde(with = "date_str")]
    captured_on: Date,
    #[serde(with = "date_str")]
    extracted_on: Date,
    snapshot_sha256: String,
    sender_sha256: String,
    eligible_count: usize,
    excluded_credit_count: u64,
    sender_rows: usize,
    matched_count: usize,
    status: &'static str,
    issues: Vec<Issue>,
}

fn valid_reference(reference: &str) -> bool {
    (1..=256).contains(&reference.len())
        && !reference.trim().is_empty()
        && !reference.chars().any(char::is_control)
}

fn load<T: DeserializeOwned>(
    path: &Path,
    invalid: &'static str,
) -> Result<(T, String), &'static str> {
    let bytes = read_bounded(path).map_err(|_| invalid)?;
    let Object(value) = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    Ok((value, crate::input::digest(&bytes)))
}

const BAD_SNAPSHOT: &str = "dispatch.invalid-snapshot";
const BAD_SENDER: &str = "dispatch.invalid-sender";

fn discrepancies(
    sealed: Option<&Invoice>,
    records: &[Handoff],
    captured_on: Date,
) -> BTreeSet<(&'static str, &'static str)> {
    let mut gaps = BTreeSet::new();
    if sealed.is_none() {
        gaps.insert(("extra", "sender"));
    }
    if sealed.is_some_and(|b| b.proof.is_none()) {
        gaps.insert(("missing-proof", "billing"));
    }
    if records.len() > 1 {
        gaps.insert(("duplicate", "sender"));
    }
    if records.is_empty() {
        gaps.insert(("missing-handoff", "sender"));
    }
    for record in records {
        match record {
            Handoff::Failed { .. } => {
                gaps.insert(("failed", "sender"));
            }
            Handoff::Pending { .. } => {
                gaps.insert(("pending", "sender"));
            }
            Handoff::Sent {
                dispatched_on,
                reference,
                ..
            } => {
                if sealed.is_some_and(|b| {
                    *dispatched_on < b.sealed_on
                        || *dispatched_on > captured_on
                        || b.proof.as_ref().is_some_and(|Object(p)| {
                            p.dispatched_on != *dispatched_on || p.reference != *reference
                        })
                }) {
                    gaps.insert(("conflict", "billing-and-sender"));
                }
            }
        }
    }
    gaps
}

/// Review bounded files. Malformed input produces a stable code without source values.
///
/// # Errors
/// Returns a redacted diagnostic when either input or the selected scope is invalid.
pub fn review(snapshot: &Path, sender: &Path) -> Result<Review, &'static str> {
    let (snapshot, snapshot_sha256) = load::<Snapshot>(snapshot, BAD_SNAPSHOT)?;
    let (sender, sender_sha256) = load::<Extract>(sender, BAD_SENDER)?;
    if snapshot.format != "telco.dispatch-snapshot.v1"
        || snapshot.estate.is_nil()
        || snapshot.from != snapshot.seal_month.first_day()
        || snapshot.until != snapshot.seal_month.next().first_day()
        || snapshot.until <= snapshot.from
        || snapshot.captured_on < snapshot.until
        || snapshot.invoices.len() > 10_000
        || snapshot.eligible_count != snapshot.invoices.len()
    {
        return Err(BAD_SNAPSHOT);
    }
    if sender.format != "telco.dispatch-sender.v1"
        || sender.rows.len() > 10_000
        || sender.extracted_on < sender.seal_month.next().first_day()
    {
        return Err(BAD_SENDER);
    }
    if sender.estate != snapshot.estate || sender.seal_month != snapshot.seal_month {
        return Err("dispatch.scope-mismatch");
    }
    let mut bills = BTreeMap::new();
    for Object(bill) in snapshot.invoices {
        if bill.bill.is_nil()
            || !matches!(bill.kind.as_str(), "invoice" | "final")
            || !snapshot.seal_month.contains(bill.sealed_on)
            || bill.proof.as_ref().is_some_and(|Object(p)| {
                !valid_reference(&p.reference)
                    || p.dispatched_on < bill.sealed_on
                    || p.dispatched_on > snapshot.captured_on
            })
            || bills.insert(bill.bill, bill).is_some()
        {
            return Err(BAD_SNAPSHOT);
        }
    }
    let sender_rows = sender.rows.len();
    let mut handoffs = BTreeMap::<Uuid, Vec<Handoff>>::new();
    for Object(row) in sender.rows {
        if row.bill().is_nil() {
            return Err(BAD_SENDER);
        }
        if let Handoff::Sent {
            dispatched_on,
            reference,
            ..
        } = &row
            && (!valid_reference(reference) || *dispatched_on > sender.extracted_on)
        {
            return Err(BAD_SENDER);
        }
        handoffs.entry(row.bill()).or_default().push(row);
    }
    let ids: BTreeSet<_> = bills.keys().chain(handoffs.keys()).copied().collect();
    let mut issues = Vec::new();
    let mut matched_count = 0;
    for bill in ids {
        let sealed = bills.get(&bill);
        let records = handoffs.get(&bill).map_or(&[][..], Vec::as_slice);
        let gaps = discrepancies(sealed, records, snapshot.captured_on);
        if gaps.is_empty() {
            matched_count += 1;
        }
        issues.extend(
            gaps.into_iter()
                .map(|(code, owner)| Issue { bill, code, owner }),
        );
    }
    let status = if !issues.is_empty() {
        "gaps"
    } else if bills.is_empty() {
        "empty"
    } else {
        "matched"
    };
    Ok(Review {
        format: "telco.dispatch-review.v1",
        estate: snapshot.estate,
        seal_month: snapshot.seal_month,
        captured_on: snapshot.captured_on,
        extracted_on: sender.extracted_on,
        snapshot_sha256,
        sender_sha256,
        eligible_count: bills.len(),
        excluded_credit_count: snapshot.excluded_credit_count,
        sender_rows,
        matched_count,
        status,
        issues,
    })
}

/// Run the command, writing a single complete report on valid input.
#[must_use]
pub fn run(command: Command) -> ExitCode {
    let Command::Review { snapshot, sender } = command;
    match review(&snapshot, &sender) {
        Ok(report) => {
            let mut out = io::stdout().lock();
            if serde_json::to_writer(&mut out, &report).is_err()
                || writeln!(out).is_err()
                || out.flush().is_err()
            {
                return ExitCode::from(2);
            }
            ExitCode::from(u8::from(report.status != "matched"))
        }
        Err(code) => {
            eprintln!("{code}");
            ExitCode::from(2)
        }
    }
}

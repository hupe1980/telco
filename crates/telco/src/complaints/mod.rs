//! Offline complaint coverage review and private publication draft.
mod html;
mod input;

use crate::input::{Object, digest, read_with_limit};
use input::{Measure, Registry, Return};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Inputs for a single reporting interval.
#[derive(clap::Args)]
pub struct Sources {
    /// Private JSON registry of required channels and case owners.
    registry: PathBuf,
    /// One JSON aggregate per authoritative case partition.
    returns: Vec<PathBuf>,
}

/// Prepare complaint-procedure statistics from aggregate owner reports.
#[derive(clap::Subcommand)]
pub enum Command {
    /// Write a private JSON review. Exit 1 for incomplete coverage, 2 for invalid data.
    Review {
        #[command(flatten)]
        sources: Sources,
    },
    /// Write a German HTML draft for the exact reviewed inputs.
    Draft {
        #[command(flatten)]
        sources: Sources,
        /// The `review_sha256` accepted by the operator after the coverage and privacy review.
        #[arg(long)]
        reviewed: String,
    },
}

const LIMIT: usize = 1024 * 1024;
const TOPICS: [&str; 4] = ["overall", "quality", "contract", "billing"];

fn load<T: DeserializeOwned>(
    path: &Path,
    remaining: &mut usize,
    invalid: &'static str,
) -> Result<(T, String), &'static str> {
    let bytes =
        read_with_limit(path, *remaining).map_err(|_| "complaints.input-unreadable-or-large")?;
    *remaining -= bytes.len();
    let Object(data) = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
    Ok((data, digest(&bytes)))
}

#[derive(Default)]
struct Totals {
    measures: [Measure; 4],
    open: u64,
}

impl Totals {
    fn add(&mut self, source: &Return) -> Result<(), &'static str> {
        fn sum(a: u64, b: u64) -> Result<u64, &'static str> {
            a.checked_add(b).ok_or("complaints.total-overflow")
        }
        self.open = sum(self.open, source.open_at_cutoff)?;
        for (total, part) in self.measures.iter_mut().zip(source.measures.0.ordered()) {
            total.closed_count = sum(total.closed_count, part.closed_count)?;
            total.elapsed_seconds_sum = sum(total.elapsed_seconds_sum, part.elapsed_seconds_sum)?;
        }
        Ok(())
    }
}

// Each tenth of an hour is 360 seconds. Round half up only after combining all owners.
fn hours(m: Measure) -> Option<String> {
    let divisor = u128::from(m.closed_count) * 360;
    let tenths = (u128::from(m.elapsed_seconds_sum) + divisor / 2).checked_div(divisor)?;
    Some(format!("{}.{}", tenths / 10, tenths % 10))
}

struct Review {
    registry: Registry,
    totals: Totals,
    issues: Vec<Value>,
    fingerprints: BTreeMap<String, String>,
    registry_sha256: String,
    fingerprint: String,
}

impl Review {
    fn json(&self) -> Value {
        let complete = self.issues.is_empty();
        let mut measures = serde_json::Map::new();
        for (topic, measure) in TOPICS.into_iter().zip(self.totals.measures) {
            measures.insert(
                topic.to_owned(),
                json!({
                    "closed_count": measure.closed_count,
                    "elapsed_seconds_sum": measure.elapsed_seconds_sum,
                    "mean_hours": hours(measure),
                }),
            );
        }
        json!({
            "format": "telco.complaints-review.v1",
            "scope": self.registry.scope,
            "status": if complete { "complete" } else { "gaps" },
            "issues": self.issues,
            "registry_sha256": self.registry_sha256,
            "returns_sha256": self.fingerprints,
            "review_sha256": self.fingerprint,
            "measures": complete.then_some(measures),
            "open_at_cutoff": complete.then_some(self.totals.open),
        })
    }
}

fn review(sources: &Sources) -> Result<Review, String> {
    if sources.returns.len() > 128 {
        return Err("complaints.too-many-returns".into());
    }
    let mut remaining = LIMIT;
    let (registry, registry_sha256) = load::<Registry>(
        &sources.registry,
        &mut remaining,
        "complaints.invalid-registry",
    )?;
    registry.validate()?;
    let mut returns = BTreeMap::new();
    let mut fingerprints = BTreeMap::new();
    for (index, path) in sources.returns.iter().enumerate() {
        let at_input = |code: &str| format!("{code} (Rückmeldung {})", index + 1);
        let (data, hash) =
            load::<Return>(path, &mut remaining, "complaints.invalid-return").map_err(at_input)?;
        data.validate().map_err(at_input)?;
        fingerprints.insert(data.partition.clone(), hash);
        if returns.insert(data.partition.clone(), data).is_some() {
            return Err(at_input("complaints.duplicate-return"));
        }
    }
    let mut matched = Vec::new();
    let mut issues = Vec::new();
    for Object(p) in &registry.partitions {
        let mut issue = |code| issues.push(json!({"partition":p.id,"owner":p.owner,"code":code}));
        let Some(data) = returns.remove(&p.id) else {
            issue("missing-return");
            continue;
        };
        if data.scope.0 != registry.scope.0 {
            issue("scope-mismatch");
        }
        if data.owner != p.owner {
            issue("owner-mismatch");
        }
        if data.population != p.population {
            issue("population-mismatch");
        }
        if !data.disjoint_final_cases {
            issue("ownership-unconfirmed");
        }
        let expected: BTreeSet<_> = p.channels.iter().collect();
        let actual: BTreeSet<_> = data.channels.iter().collect();
        for channel in expected.difference(&actual) {
            issues.push(json!({"partition":p.id,"owner":p.owner,"channel":channel,"code":"missing-channel"}));
        }
        for channel in actual.difference(&expected) {
            issues.push(json!({"partition":p.id,"owner":p.owner,"channel":channel,"code":"unexpected-channel"}));
        }
        matched.push(data);
    }
    for (partition, data) in returns {
        issues.push(json!({"partition":partition,"owner":data.owner,"code":"unexpected-return"}));
    }
    let mut totals = Totals::default();
    if issues.is_empty() {
        for data in matched {
            totals.add(&data)?;
        }
    }
    // A fixed-length digest per file in partition order binds the exact input bytes and registry.
    let mut binding = format!("telco.complaints-review.v1/{registry_sha256}");
    for hash in fingerprints.values() {
        binding.push_str(hash);
    }
    let fingerprint = digest(binding.as_bytes());
    Ok(Review {
        registry,
        totals,
        issues,
        fingerprints,
        registry_sha256,
        fingerprint,
    })
}

fn output(command: &Command) -> Result<(String, u8), String> {
    let sources = match command {
        Command::Review { sources } | Command::Draft { sources, .. } => sources,
    };
    let report = review(sources)?;
    let gaps = !report.issues.is_empty();
    match command {
        Command::Review { .. } => Ok((format!("{:#}", report.json()), u8::from(gaps))),
        Command::Draft { .. } if gaps => Ok((String::new(), 1)),
        Command::Draft { reviewed, .. } if *reviewed != report.fingerprint => {
            Err("complaints.review-mismatch".into())
        }
        Command::Draft { .. } => Ok((html::render(&report), 0)),
    }
}

/// Execute the command without network or service credentials.
#[must_use]
pub fn run(command: &Command) -> ExitCode {
    match output(command) {
        Ok((body, status)) => {
            if body.is_empty() {
                eprintln!("complaints.coverage-incomplete");
            } else {
                let mut stdout = io::stdout().lock();
                if writeln!(stdout, "{body}")
                    .and_then(|()| stdout.flush())
                    .is_err()
                {
                    return ExitCode::from(2);
                }
            }
            ExitCode::from(status)
        }
        Err(code) => {
            eprintln!("{code}");
            ExitCode::from(2)
        }
    }
}

//! A downloadable test uses the native book grammar and checks its own round trip.
use super::{File, MAX_FILES, MAX_REQUEST_BYTES, compiled};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use telco_core::{Period, PriceBook, Refusal, Subscription, Totals, UsageRecord, golden::run_one};

fn invalid(message: &str) -> Refusal {
    Refusal::new("candidate.invalid", message)
}

fn portable_name(name: &str) -> bool {
    let reserved = matches!(name, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        });
    !reserved
        && name.len() <= 48
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

#[derive(Serialize)]
struct Case<'a> {
    plan: &'a str,
    start: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<String>,
    period: Period,
    lines: Vec<(&'a str, String)>,
    totals: BTreeMap<&'static str, String>,
    usage: &'a [UsageRecord],
}

pub(super) fn export(
    mut files: Vec<File>,
    book: &PriceBook,
    name: &str,
    sub: &Subscription,
    period: Period,
    usage: &[UsageRecord],
    totals: &Totals,
) -> Result<Value, Refusal> {
    if !portable_name(name) {
        return Err(invalid(
            "Choose a portable name of 1–48 lowercase letters, digits or hyphens, starting with a letter.",
        ));
    }
    let filename = format!("{name}.toml");
    let path = format!("tests/{filename}");
    if files.iter().any(|f| f.name.eq_ignore_ascii_case(&path))
        || book.tests().iter().any(|t| t.name == name)
    {
        return Err(invalid(
            "That test name or filename already exists. Choose another name.",
        ));
    }
    if files.len() >= MAX_FILES {
        return Err(invalid("The book has no room for another test file."));
    }
    let case = Case {
        plan: &sub.plan,
        start: sub.start.to_string(),
        end: sub.end.map(|day| day.to_string()),
        period,
        lines: totals
            .lines
            .iter()
            .map(|line| (line.label.as_str(), format!("{:.2}", line.amount)))
            .collect(),
        totals: BTreeMap::from([
            ("net", format!("{:.2}", totals.net)),
            ("vat", format!("{:.2}", totals.vat)),
            ("gross", format!("{:.2}", totals.gross)),
        ]),
        usage,
    };
    let document = toml::to_string(&BTreeMap::from([("test", BTreeMap::from([(name, case)]))]))
        .map_err(|_| invalid("This scenario cannot be expressed as a golden test."))?;
    let text = format!("# Rated with {}\n{document}", book.hash());
    files.push(File {
        name: path,
        text: text.clone(),
    });
    let envelope_bytes = r#"{"op":"check","files":}"#.len();
    if serde_json::to_vec(&files).map_or(true, |v| v.len() + envelope_bytes > MAX_REQUEST_BYTES) {
        return Err(invalid(
            "The book and candidate exceed the playground’s 512 KiB limit.",
        ));
    }
    let combined = compiled(&files)?;
    let compiled_case = combined
        .tests()
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| invalid("The compiler did not recognize the candidate."))?;
    if combined.hash() != book.hash() || !run_one(&combined, compiled_case).passed {
        return Err(invalid("The candidate did not reproduce this invoice."));
    }
    Ok(json!({"ok": {"filename":filename, "text":text}}))
}

//! telco's own cases decide: every hand-written briefing in `samples/explain` must be
//! reproduced exactly, and the set must be able to fail.

mod common;

use std::path::Path;

use telco_core::PriceBook;
use telco_core::explain::{Briefing, Case, Fail, Verdict, grade};

#[allow(
    clippy::disallowed_methods,
    reason = "tests read the sample cases from disk; the library never does"
)]
fn cases() -> Vec<(String, Case)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/explain");
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            let case: Case = serde_json::from_slice(&std::fs::read(&p).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (p.file_stem().unwrap().to_string_lossy().into_owned(), case)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(out.len() >= 10, "the case set shrank");
    out
}

fn briefing(case: &Case, fibre: &PriceBook) -> Option<Briefing> {
    let books = |r: &str| (r == "example-fibre@2026-11").then_some(fibre);
    case.explain(&books).lines.into_iter().nth(case.line - 1)
}

#[test]
fn every_case_passes() {
    let fibre = common::book("example-fibre");
    for (name, case) in cases() {
        let got = briefing(&case, &fibre);
        assert_eq!(
            grade(&case.briefing, got.as_ref()),
            Ok(()),
            "{name}: {got:#?}"
        );
    }
}

#[test]
fn an_empty_briefing_fails_every_case() {
    let fibre = common::book("example-fibre");
    for (name, case) in cases() {
        let mut empty = briefing(&case, &fibre).unwrap();
        empty.claims.clear();
        empty.verdict = Verdict::Confirmed;
        assert!(grade(&case.briefing, Some(&empty)).is_err(), "{name}");
    }
}

#[test]
fn a_right_conclusion_without_its_evidence_fails() {
    let fibre = common::book("example-fibre");
    for (name, case) in cases() {
        let right = briefing(&case, &fibre).unwrap();
        for (i, claim) in right.claims.iter().enumerate() {
            for cite in &claim.cites {
                let mut bare = right.clone();
                bare.claims[i].cites.remove(cite);
                assert_eq!(
                    grade(&case.briefing, Some(&bare)),
                    Err(Fail::MissingEvidence { at: i + 1 }),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn every_claim_kind_and_unknown_reason_is_covered() {
    use std::collections::BTreeSet;
    let all = cases();
    let kinds: BTreeSet<_> = all
        .iter()
        .flat_map(|(_, c)| c.briefing.claims.iter().map(|c| c.kind))
        .collect();
    assert_eq!(kinds.len(), 7, "{kinds:?}");
    let reasons: BTreeSet<_> = all
        .iter()
        .filter_map(|(_, c)| match &c.briefing.verdict {
            Verdict::Unknown { missing } => {
                Some(serde_json::to_value(missing).unwrap()["reason"].clone())
            }
            Verdict::Confirmed => None,
        })
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        reasons,
        ["book", "fingerprint", "recomputation"]
            .map(str::to_owned)
            .into()
    );
}

#[test]
fn briefings_carry_no_dialled_number() {
    let fibre = common::book("example-fibre");
    for (name, case) in cases() {
        let Some(b) = briefing(&case, &fibre) else {
            continue;
        };
        // Fingerprints are hex and may hold long digit runs; a dialled number has 7+ digits.
        let text = serde_json::to_string(&b).unwrap().replace(fibre.hash(), "");
        let digits = text
            .split(|c: char| !c.is_ascii_digit())
            .map(str::len)
            .max()
            .unwrap_or(0);
        assert!(digits < 7, "{name}");
    }
}

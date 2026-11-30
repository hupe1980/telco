//! A new version of a book against the old one, before anyone pays it.

mod common;

use rust_decimal::Decimal;
use telco_core::diff::{Outcome, books};

fn fibre() -> Vec<(String, Vec<u8>)> {
    common::files(&common::books_dir().join("example-fibre"))
}

fn with(files: &[(String, Vec<u8>)], path: &str, from: &str, to: &str) -> Vec<(String, Vec<u8>)> {
    files
        .iter()
        .map(|(p, b)| {
            if p == path {
                let text = String::from_utf8(b.clone()).unwrap();
                assert!(text.contains(from), "{path} has no {from}");
                (p.clone(), text.replacen(from, to, 1).into_bytes())
            } else {
                (p.clone(), b.clone())
            }
        })
        .collect()
}

#[test]
fn the_same_book_changes_nothing() {
    let b = telco_core::compile(&fibre()).unwrap();
    let d = books(&b, &b);
    assert!(d.cases.iter().all(|c| c.delta == Some(Decimal::ZERO)));
    assert_eq!(d.summary(), "Keine Änderung an den Rechnungen.");
    assert!(
        d.cases.len() >= 4,
        "every plan and every golden test: {}",
        d.cases.len()
    );
}

#[test]
fn a_price_change_shows_its_exact_delta_largest_first() {
    let old_files = fibre();
    let old = telco_core::compile(&old_files).unwrap();
    // 49.99 → 52.99 on Glasfaser 1000; the golden tests of the new book expect the old
    // price, which the diff does not care about: it compares, it does not judge.
    let new_files = with(
        &old_files,
        "plans/glasfaser-1000.toml",
        "amount = \"49.99\"",
        "amount = \"52.99\"",
    );
    let new = telco_core::compile(&new_files).unwrap();
    let d = books(&old, &new);
    let regular = d
        .cases
        .iter()
        .find(|c| c.plan == "glasfaser-1000" && c.name.ends_with("regulärer Monat"))
        .unwrap();
    assert_eq!(regular.delta, Some(Decimal::new(300, 2)), "{regular:?}");
    let other = d
        .cases
        .iter()
        .find(|c| c.plan == "glasfaser-2000" && c.name.ends_with("regulärer Monat"))
        .unwrap();
    assert_eq!(other.delta, Some(Decimal::ZERO));
    // Largest change first.
    let sizes: Vec<Decimal> = d
        .cases
        .iter()
        .filter_map(|c| c.delta.map(|x| x.abs()))
        .collect();
    assert!(sizes.windows(2).all(|w| w[0] >= w[1]), "{sizes:?}");
    let (dearer, cheaper, open) = d.counts();
    assert!(dearer >= 1 && cheaper == 0 && open == 0, "{}", d.summary());
    assert!(d.summary().contains("teurer"));
    // As JSON, amounts are exact strings.
    let json = serde_json::to_value(&d).unwrap();
    assert!(json["cases"][0]["delta"].as_str().is_some());
}

#[test]
fn added_and_removed_plans_are_named() {
    let files = fibre();
    let old = telco_core::compile(&files).unwrap();
    let without: Vec<(String, Vec<u8>)> = files
        .iter()
        .filter(|(p, _)| !p.contains("glasfaser-2000"))
        .cloned()
        .collect();
    let new = telco_core::compile(&without).unwrap();
    let d = books(&old, &new);
    assert_eq!(d.plans_removed, ["glasfaser-2000"]);
    let gone = d.cases.iter().find(|c| c.plan == "glasfaser-2000").unwrap();
    assert!(matches!(gone.new, Outcome::Missing) && gone.delta.is_none());
    assert!(d.summary().contains("entfallen"));
    let back = books(&new, &old);
    assert_eq!(back.plans_added, ["glasfaser-2000"]);
}

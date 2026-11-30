//! Every golden test of every sample book passes, and a one-cent change fails.

mod common;

#[test]
fn every_sample_golden_test_passes() {
    for book in common::all_books() {
        assert!(!book.tests().is_empty(), "{} has no tests", book.id());
        for r in telco_core::run_golden(&book) {
            assert!(r.passed, "{} / {}: {:?}", book.id(), r.name, r.diffs);
        }
    }
}

#[test]
fn a_one_cent_change_fails_and_names_the_line() {
    let dir = common::books_dir().join("example-fibre");
    let mut files = common::files(&dir);
    for (path, bytes) in &mut files {
        if path.ends_with("glasfaser-1000.toml") && path.starts_with("tests") {
            let text = String::from_utf8(bytes.clone()).unwrap();
            *bytes = text
                .replace("(13 Min.)\", \"2.47\"", "(13 Min.)\", \"2.48\"")
                .into_bytes();
        }
    }
    let book = telco_core::compile(&files).unwrap();
    let failed: Vec<_> = telco_core::run_golden(&book)
        .into_iter()
        .filter(|r| !r.passed)
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].name, "second-month");
    assert!(
        failed[0].diffs[0].contains("line 5"),
        "{:?}",
        failed[0].diffs
    );
    assert!(failed[0].diffs[0].contains("2,48 €") && failed[0].diffs[0].contains("2,47 €"));
}

//! The book hash depends on what is priced, not on files or formatting.

mod common;

#[test]
fn hash_ignores_file_order_and_formatting() {
    let dir = common::books_dir().join("example-fibre");
    let files = common::files(&dir);
    let mut reversed = files.clone();
    reversed.reverse();
    let mut reformatted = files.clone();
    for (_, bytes) in &mut reformatted {
        let text = String::from_utf8(bytes.clone()).unwrap();
        *bytes = format!("# a comment\n\n{}\n\n", text.replace(" = ", "=")).into_bytes();
    }
    let a = telco_core::compile(&files).unwrap();
    let b = telco_core::compile(&reversed).unwrap();
    let c = telco_core::compile(&reformatted).unwrap();
    assert_eq!(a.hash(), b.hash());
    assert_eq!(a.hash(), c.hash());
}

#[test]
fn a_one_cent_price_change_changes_the_hash_and_every_charge_carries_it() {
    let dir = common::books_dir().join("example-fibre");
    let files = common::files(&dir);
    let mut changed = files.clone();
    for (path, bytes) in &mut changed {
        if path.starts_with("plans") {
            let text = String::from_utf8(bytes.clone()).unwrap();
            *bytes = text.replace("\"49.99\"", "\"50.00\"").into_bytes();
        }
    }
    let a = telco_core::compile(&files).unwrap();
    let b = telco_core::compile(&changed).unwrap();
    assert_ne!(a.hash(), b.hash());
    for t in b.tests() {
        let rated = telco_core::rate(
            &b,
            &t.subscription,
            &telco_core::PeriodState::new(t.period),
            &t.usage,
        )
        .unwrap();
        assert!(rated.charges.iter().all(|c| c.trace.book_hash == b.hash()));
    }
}

#[test]
fn golden_tests_do_not_change_the_hash() {
    let dir = common::books_dir().join("example-fibre");
    let files: Vec<_> = common::files(&dir)
        .into_iter()
        .filter(|(p, _)| !p.starts_with("tests"))
        .collect();
    assert_eq!(
        telco_core::compile(&files).unwrap().hash(),
        common::book("example-fibre").hash()
    );
}

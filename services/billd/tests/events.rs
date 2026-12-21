//! Every event type is spelled once, in `telco-events`; a type literal here is a type the
//! catalogue does not know. A prefix (ending in `.`) is not a type, and the role types
//! billd reads or hands over are shared contracts (a test in `inbox.rs` holds the one it
//! reads equal to contractd's).

/// The role type billd consumes, and the two its handovers carry: shared contracts that
/// never enter telco's feed.
const ROLES: [&str; 3] = [
    "de.telco.customer.erased",
    billd::handoff::CHARGE.0,
    billd::handoff::SECTION.0,
];

/// Literal `"de.telco.…"` type strings in `text`.
fn type_literals(text: &str) -> Vec<String> {
    text.match_indices("\"de.telco.")
        .filter_map(|(i, _)| {
            let rest = &text[i + 1..];
            let end = rest.find('"')?;
            let lit = &rest[..end];
            (!lit.ends_with('.') && !ROLES.contains(&lit)).then(|| lit.to_owned())
        })
        .collect()
}

#[test]
fn no_event_type_is_spelled_outside_the_catalogue() {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, found);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for lit in type_literals(&text) {
                    found.push(format!("{}: {lit}", p.display()));
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(
        found.is_empty(),
        "event types spelled as literals: {found:?}"
    );
}

#[test]
fn the_guard_sees_a_type_and_lets_a_prefix_pass() {
    assert_eq!(
        type_literals(r#"x("de.telco.bill.sealed") y("de.telco.bill.")"#),
        ["de.telco.bill.sealed"]
    );
}

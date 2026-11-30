#![cfg(not(feature = "verifier"))]
//! The parity lane's native half: the answers `call` gives for a fixed set of requests,
//! committed in `tests/parity/`. `scripts/wasm-parity.mjs` runs the WebAssembly module
//! over the same requests and must produce the same bytes.
//!
//! `UPDATE_PARITY=1 cargo test -p telco-wasm` rewrites the files after a deliberate change.

use serde_json::{Value, json};

fn sample(book: &str) -> Value {
    let answer: Value = serde_json::from_str(&telco_wasm::call(
        &json!({ "op": "sample", "book": book }).to_string(),
    ))
    .unwrap();
    answer["ok"]["files"].clone()
}

/// The requests: every sample book checked, ratings with usage, discounts and an end,
/// and the refusals a playground meets.
fn requests() -> Vec<String> {
    let fibre = sample("example-fibre");
    let mobile = sample("example-mobile");
    let business = sample("example-business");
    let mut broken = fibre.clone();
    broken[0]["text"] = "[book]\nid = \"x\"\nversion = ".into();
    let many: Vec<Value> = (0..65)
        .map(|i| json!({ "name": format!("f{i}.toml"), "text": "" }))
        .collect();
    [
        json!({ "op": "sample", "book": "example-fibre" }),
        json!({ "op": "sample", "book": "nope" }),
        json!({ "op": "check", "files": fibre }),
        json!({ "op": "check", "files": mobile }),
        json!({ "op": "check", "files": business }),
        json!({ "op": "check", "files": broken }),
        json!({ "op": "check", "files": many }),
        json!({ "op": "rate", "files": fibre, "plan": "glasfaser-1000", "start": "2026-10-16", "end": null, "period": "2026-10" }),
        json!({ "op": "rate", "files": fibre, "plan": "glasfaser-1000", "start": "2026-10-01", "end": null, "period": "2026-11",
                "usage": [{ "id": "c1", "kind": "calls-mobile", "date": "2026-11-12", "quantity": 754 }] }),
        json!({ "op": "rate", "files": fibre, "plan": "glasfaser-2000", "start": "2026-10-01", "end": "2027-01-15", "period": "2027-01" }),
        json!({ "op": "rate", "files": mobile, "plan": "smart-25", "start": "2026-10-01", "end": null, "period": "2026-11" }),
        json!({ "op": "rate", "files": fibre, "plan": "nope", "start": "2026-10-01", "end": null, "period": "2026-11" }),
        json!({ "op": "rate", "files": fibre, "plan": "glasfaser-1000", "start": "2026-13-01", "end": null, "period": "2026-11" }),
        json!({ "op": "explode" }),
        json!({ "op": "rate", "candidate":"mobile-over", "files":mobile, "plan":"smart-25", "period":"2026-11", "start":"2026-01-01",
                "usage":[{"id":"d1","kind":"data","date":"2026-11-03","quantity":26_500_000_000_u64}]}),
    ]
    .into_iter()
    .map(|mut request| { request.sort_all_objects(); request.to_string() })
    .collect()
}

#[test]
fn the_native_answers_are_the_committed_ones() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity");
    let requests = requests();
    let answers: Vec<String> = requests.iter().map(|r| telco_wasm::call(r)).collect();
    let (req_text, ans_text) = (requests.join("\n") + "\n", answers.join("\n") + "\n");
    if std::env::var_os("UPDATE_PARITY").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("requests.jsonl"), &req_text).unwrap();
        std::fs::write(dir.join("answers.jsonl"), &ans_text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(dir.join("requests.jsonl")).unwrap(),
        req_text,
        "UPDATE_PARITY=1 cargo test -p telco-wasm"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("answers.jsonl")).unwrap(),
        ans_text,
        "UPDATE_PARITY=1 cargo test -p telco-wasm"
    );
    // The refusals a playground meets, by code.
    for (i, code) in [
        (1, "input.invalid"),
        (6, "input.too-large"),
        (13, "input.invalid"),
    ] {
        assert!(
            answers[i].contains(&format!("\"code\":\"{code}\"")),
            "{}: {}",
            i,
            answers[i]
        );
    }
    assert!(
        answers[2].contains("\"passed\":true") && !answers[2].contains("\"passed\":false"),
        "the fibre book passes its golden tests"
    );
}

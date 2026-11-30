#![cfg(not(feature = "verifier"))]
//! Refusals and wire-format details specific to the downloadable golden test.
use serde_json::{Value, json};

fn call(request: &Value) -> Value {
    serde_json::from_str(&telco_wasm::call(&request.to_string())).unwrap()
}

fn mobile() -> Value {
    let sample = call(&json!({"op":"sample","book":"example-mobile"}));
    json!({"op":"rate","candidate":"reviewed","files":sample["ok"]["files"],"plan":"smart-25",
        "start":"2026-01-01","period":"2026-11","usage":[]})
}

#[test]
fn edited_labels_and_an_empty_final_month_round_trip() {
    let mut request = mobile();
    let edited = request["files"][1]["text"].as_str().unwrap().replace(
        "label  = \"Smart 25\"",
        r#"label  = 'München "Nord" \ Tarif'"#,
    );
    request["files"][1]["text"] = edited.into();
    request["usage"] =
        json!([{"id":"Anruf \"Süd\"","date":"2026-11-03","kind":"data","quantity":1}]);
    let answer = call(&request);
    assert!(answer.get("ok").is_some(), "{answer}");
    let text = answer["ok"]["text"].as_str().unwrap();
    let doc: toml::Table = toml::from_str(text).unwrap();
    let case = &doc["test"]["reviewed"];
    assert_eq!(
        case["lines"][0][0].as_str(),
        Some(r#"München "Nord" \ Tarif"#)
    );
    assert_eq!(case["usage"][0]["id"].as_str(), Some("Anruf \"Süd\""));
    assert!(case.get("end").is_none());
    request["usage"] = json!([]);
    request["end"] = json!("2026-10-31");
    let answer = call(&request);
    let doc: toml::Table = toml::from_str(answer["ok"]["text"].as_str().unwrap()).unwrap();
    let case = &doc["test"]["reviewed"];
    assert_eq!(case["end"].as_str(), Some("2026-10-31"));
    assert!(case["lines"].as_array().unwrap().is_empty());
    assert_eq!(case["totals"]["gross"].as_str(), Some("0.00"));
}

#[test]
fn names_paths_and_limits_refuse_without_returning_a_file() {
    let mut request = mobile();
    for name in [
        "../edited",
        "overage",
        "smart-25",
        "nul",
        "com1",
        "a.toml",
        "Ä",
    ] {
        request["candidate"] = json!(name);
        assert_eq!(
            call(&request)["refused"]["code"],
            "candidate.invalid",
            "{name}"
        );
    }
    request["candidate"] = json!("reviewed");
    let files = request["files"].as_array_mut().unwrap();
    while files.len() < telco_wasm::MAX_FILES {
        files.push(json!({"name":format!("tests/extra-{}.toml",files.len()),"text":"# empty"}));
    }
    assert_eq!(call(&request)["refused"]["code"], "candidate.invalid");
    let mut request = mobile();
    request["usage"] =
        json!([{"id":"d","date":"2026-11-03","kind":"data","quantity":9_007_199_254_740_993_u64}]);
    assert_eq!(call(&request)["refused"]["code"], "input.invalid");
}

#[test]
fn combined_book_and_candidate_must_fit_one_check_request() {
    let mut request = mobile();
    let mut padding = String::from("#");
    let size = telco_wasm::MAX_REQUEST_BYTES - request.to_string().len() - 130;
    padding.push_str(&"x".repeat(size));
    request["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"tests/padding.toml","text":padding}));
    assert!(request.to_string().len() < telco_wasm::MAX_REQUEST_BYTES);
    let answer = call(&request);
    assert_eq!(answer["refused"]["code"], "candidate.invalid");
    assert!(
        answer["refused"]["message"]
            .as_str()
            .unwrap()
            .contains("512 KiB")
    );
}

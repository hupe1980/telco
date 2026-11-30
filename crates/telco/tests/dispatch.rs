use serde_json::{Value, json};
use std::{fs, process::Command};

fn samples() -> (Value, Value) {
    (
        serde_json::from_str(include_str!("../../../samples/dispatch/snapshot.json")).unwrap(),
        serde_json::from_str(include_str!("../../../samples/dispatch/sender.json")).unwrap(),
    )
}

fn run(billing: &Value, sender: &Value, status: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("billing");
    let second = dir.path().join("sender");
    fs::write(&first, billing.to_string()).unwrap();
    fs::write(&second, sender.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_telco"))
        .args(["dispatch", "review"])
        .arg(first)
        .arg(second)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(status), "{stdout} {stderr}");
    assert!(!stdout.contains("sample-a") && !stderr.contains("sample-a"));
    if status == 2 {
        assert!(stdout.is_empty() && stderr.starts_with("dispatch."));
        Value::Null
    } else {
        assert!(stderr.is_empty());
        serde_json::from_str(&stdout).unwrap()
    }
}

#[test]
fn complete_and_count_preserving_substitution() {
    let (billing, mut sender) = samples();
    let good = run(&billing, &sender, 0);
    assert_eq!(good["matched_count"], 2);
    assert_eq!(good["excluded_credit_count"], 1);
    assert_eq!(good, run(&billing, &sender, 0));
    let new_id = json!("00000000-0000-4000-8000-000000000004");
    sender["rows"][0]["bill"] = new_id.clone();
    let changed = run(&billing, &sender, 1);
    assert_eq!(
        changed["issues"],
        json!([
        {"bill":billing["invoices"][0]["bill"],"code":"missing-handoff","owner":"sender"},
        {"bill":new_id,"code":"extra","owner":"sender"}])
    );
    assert_eq!(changed["matched_count"], 1);
    assert_eq!(good["snapshot_sha256"], changed["snapshot_sha256"]);
    assert_ne!(good["sender_sha256"], changed["sender_sha256"]);
}

#[test]
fn identify_pending_failed_duplicate_conflict_and_empty_scope() {
    let (mut billing, mut sender) = samples();
    for outcome in ["failed", "pending"] {
        let row = &mut sender["rows"][0];
        *row = json!({"bill":billing["invoices"][0]["bill"],"outcome":outcome});
        assert_eq!(run(&billing, &sender, 1)["issues"][0]["code"], outcome);
    }
    sender["rows"][0] = sender["rows"][1].clone();
    assert!(
        run(&billing, &sender, 1)["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "duplicate")
    );
    let (_, mut sender) = samples();
    sender["rows"][0]["reference"] = json!("changed");
    assert_eq!(run(&billing, &sender, 1)["issues"][0]["code"], "conflict");
    billing["invoices"][0]["proof"] = Value::Null;
    assert_eq!(
        run(&billing, &sender, 1)["issues"][0]["code"],
        "missing-proof"
    );
    billing["invoices"] = json!([]);
    billing["eligible_count"] = json!(0);
    let orphaned = run(&billing, &sender, 1);
    assert_eq!(orphaned["status"], "gaps");
    assert_eq!(orphaned["issues"][0]["code"], "extra");
    sender["rows"] = json!([]);
    assert_eq!(run(&billing, &sender, 1)["status"], "empty");
}

#[test]
fn malformed_or_unrelated_evidence_never_emits_a_partial_review() {
    let (billing, sender) = samples();
    let mut invalid = billing.clone();
    invalid["eligible_count"] = json!(1);
    run(&invalid, &sender, 2);
    let mut invalid = billing.clone();
    invalid["invoices"][1] = invalid["invoices"][0].clone();
    run(&invalid, &sender, 2);
    let mut invalid = sender.clone();
    invalid["estate"] = json!("11111111-2222-3333-4444-555555555555");
    run(&billing, &invalid, 2);
    let mut invalid = sender.clone();
    invalid["rows"][1]["dispatched_on"] = json!("2030-01-01");
    run(&billing, &invalid, 2);
    let mut invalid = sender.clone();
    invalid["rows"][1]["recipient"] = json!("sample-a");
    run(&billing, &invalid, 2);
    let mut invalid = sender.clone();
    invalid["rows"] = json!(vec![sender["rows"][0].clone(); 10_001]);
    run(&billing, &invalid, 2);
}

#[test]
fn invalid_files_report_only_the_source_and_never_a_partial_result() {
    let dir = tempfile::tempdir().unwrap();
    let (billing, sender) = samples();
    let snapshot = dir.path().join("billing-secret");
    let supplier = dir.path().join("delivery-secret");
    fs::write(&snapshot, billing.to_string()).unwrap();
    let expect_refusal = |file: &std::path::Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_telco"))
            .args(["dispatch", "review"])
            .arg(&snapshot)
            .arg(file)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"dispatch.invalid-sender\n");
    };
    // Exercise the parser with duplicate keys before a JSON value can normalize them.
    let duplicate = sender.to_string().replacen(
        r#""outcome":"sent""#,
        r#""outcome":"pending","outcome":"sent""#,
        1,
    );
    fs::write(&supplier, duplicate).unwrap();
    expect_refusal(&supplier);
    fs::File::create(&supplier)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    expect_refusal(&supplier);
    expect_refusal(dir.path());
}

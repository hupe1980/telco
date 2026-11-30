//! Run the preparer's offline reconciliation against the published training batch.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/finance")
}

fn reconcile(target: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_telco"))
        .args(["finance", "reconcile"])
        .arg(sample().join("receipt.json"))
        .arg(target)
        .env("TELCO_EDGE", "http://127.0.0.1:1")
        .env_remove("TELCO_TOKEN")
        .output()
        .unwrap()
}

fn digest(path: &Path) -> String {
    use std::fmt::Write as _;

    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(fs::read(path).unwrap()) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

fn change_import(edit: impl FnOnce(&mut Value)) -> Output {
    let mut imported =
        serde_json::from_slice(&fs::read(sample().join("imported.json")).unwrap()).unwrap();
    edit(&mut imported);
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("imported.json");
    fs::write(&file, serde_json::to_vec(&imported).unwrap()).unwrap();
    reconcile(&file)
}

#[test]
fn published_handoff_reconciles_offline() {
    let receipt_file = sample().join("receipt.json");
    let receipt: Value = serde_json::from_slice(&fs::read(&receipt_file).unwrap()).unwrap();
    assert_eq!(receipt["files"].as_array().unwrap().len(), 1);
    assert_eq!(
        receipt["files"][0]["sha256"],
        digest(&sample().join("EXTF_example.csv"))
    );
    let imported = sample().join("imported.json");
    let result = reconcile(&imported);
    assert_eq!(result.status.code(), Some(0), "{:?}", result.stderr);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["format"], "telco.datev-reconciliation.v1");
    assert_eq!(report["matched"], true);
    assert_eq!(report["receipt_sha256"], digest(&receipt_file));
    assert_eq!(report["import_sha256"], digest(&imported));
    assert_eq!(report["differences"], json!([]));
}

#[test]
fn offsetting_credit_differences_survive_a_balanced_grand_total() {
    let result = change_import(|target| {
        for row in target["controls"].as_array_mut().unwrap() {
            match row["account"].as_str().unwrap() {
                "1776" => row["credit_cents"] = json!("1899"),
                "8000" => row["credit_cents"] = json!("10001"),
                _ => {}
            }
        }
    });
    assert_eq!(result.status.code(), Some(1), "{:?}", result.stderr);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["matched"], false);
    let differences = report["differences"].as_array().unwrap();
    assert_eq!(differences.len(), 2);
    assert_eq!(differences[0]["account"], "1776");
    assert_eq!(differences[0]["receipt"]["credit_cents"], "1900");
    assert_eq!(differences[0]["imported"]["credit_cents"], "1899");
    assert_eq!(differences[1]["account"], "8000");
    assert_eq!(differences[1]["receipt"]["credit_cents"], "10000");
    assert_eq!(differences[1]["imported"]["credit_cents"], "10001");
}

#[test]
fn same_side_reversal_keeps_its_sign() {
    let result = change_import(|target| {
        let row = target["controls"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["account"] == "1776")
            .unwrap();
        row["credit_cents"] = json!("-1900");
    });
    assert_eq!(result.status.code(), Some(1), "{:?}", result.stderr);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["differences"][0]["imported"]["credit_cents"],
        "-1900"
    );
}

#[test]
fn supplemental_batch_identity_is_required() {
    let result = change_import(|target| {
        target["batch_id"] = json!("01999999-0000-7000-8000-000000000001");
    });
    assert_eq!(result.status.code(), Some(2));
    let refusal: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(refusal["code"], "finance.scope");
    assert_eq!(refusal["fields"], json!(["batch_id"]));
    assert!(refusal.get("matched").is_none());
}

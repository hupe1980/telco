//! Exercise independent population control through the operator's CLI.
use serde_json::{Value, json};
use std::path::Path;
use std::process::Command;

fn reconcile(package: &Path, register: &Path, details: bool) -> (i32, Vec<u8>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_telco"));
    command
        .args(["migration", "reconcile"])
        .arg(package)
        .arg(register);
    if details {
        command.arg("--details");
    }
    let result = command.output().unwrap();
    (result.status.code().unwrap(), result.stdout)
}

#[test]
fn published_control_matches_the_exact_shadow_and_register() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/migration");
    let (status, report) = reconcile(
        &root.join("package.json"),
        &root.join("register.json"),
        false,
    );
    assert_eq!(status, 0);
    assert_eq!(report, std::fs::read(root.join("control.json")).unwrap());
    let summary: Value = serde_json::from_slice(&report).unwrap();
    assert_eq!(summary["complete"], true);
    assert_eq!(summary["periods"][0]["register_totals"]["gross"], "30.35");
    assert_eq!(summary["periods"][1]["shadow_totals"]["gross"], "29.97");
    assert!(summary.get("findings").is_none());
}

#[test]
fn omitted_account_is_actionable_locally_and_absent_from_the_desk_summary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/migration");
    let tmp = tempfile::tempdir().unwrap();
    let register_path = tmp.path().join("register.json");
    let package_path = tmp.path().join("package.json");
    let mut snapshot: Value =
        serde_json::from_slice(&std::fs::read(root.join("package.json")).unwrap()).unwrap();
    // An offline trial works before the operator has prepared live cutover history.
    snapshot.as_object_mut().unwrap().remove("cutover_history");
    std::fs::write(&package_path, snapshot.to_string()).unwrap();
    let mut register: Value =
        serde_json::from_slice(&std::fs::read(root.join("register.json")).unwrap()).unwrap();
    register["invoices"].as_array_mut().unwrap().push(json!({
        "account":"missing-account", "period":"2026-12","invoice":"missing-document",
        "net":"0.00","vat":"0.00","gross":"0.00"
    }));
    std::fs::write(&register_path, register.to_string()).unwrap();
    let (status, report) = reconcile(&package_path, &register_path, false);
    assert_eq!(status, 1);
    let summary: Value = serde_json::from_slice(&report).unwrap();
    assert_eq!(summary["periods"][1]["missing"], 1);
    assert_eq!(
        summary["periods"][1]["register_totals"],
        summary["periods"][1]["shadow_totals"]
    );
    assert!(
        !String::from_utf8(report)
            .unwrap()
            .contains("missing-account")
    );
    let (status, report) = reconcile(&package_path, &register_path, true);
    assert_eq!(status, 1);
    let detailed: Value = serde_json::from_slice(&report).unwrap();
    assert_eq!(detailed["format"], "telco.register-findings.v1");
    assert_eq!(
        detailed["findings"][0]["register_invoice"],
        "missing-document"
    );
    assert_eq!(detailed["findings"][0]["account"], "missing-account");
    assert_eq!(detailed["register_digest"], summary["register_digest"]);

    register["invoices"][0]["contact"] = json!("private-marker");
    std::fs::write(&register_path, register.to_string()).unwrap();
    let (status, failure) = reconcile(&package_path, &register_path, true);
    assert_eq!(status, 2);
    assert!(
        !String::from_utf8(failure)
            .unwrap()
            .contains("private-marker")
    );
}

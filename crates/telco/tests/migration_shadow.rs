//! Source control totals, corrections and VAT are checked through the operator's CLI.
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn package() -> Value {
    serde_json::from_str(include_str!("../../../samples/migration/package.json")).unwrap()
}

fn run(snapshot: &Value) -> Value {
    let file = std::env::temp_dir().join(format!("telco-shadow-{}.json", uuid::Uuid::now_v7()));
    std::fs::write(&file, snapshot.to_string()).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_telco"))
        .args(["migration", "shadow"])
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn worked_report_rebills_both_cycles_and_accounts_for_offsetting_changes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/migration");
    let output = Command::new(env!("CARGO_BIN_EXE_telco"))
        .args(["migration", "shadow"])
        .arg(dir.join("package.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        output.stdout,
        std::fs::read(dir.join("report.json")).unwrap()
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let invoices = report["invoices"].as_array().unwrap();
    assert_eq!(invoices.len(), 2);
    assert_eq!(invoices[0]["delta"], "0.00");
    assert_eq!(invoices[0]["residual"], "0.00");
    assert_eq!(invoices[0]["lines"][0]["delta"], "3.00");
    assert_eq!(invoices[0]["lines"][1]["delta"], "-3.00");
    assert!(invoices[1]["lines"].as_array().unwrap().iter().any(|line| {
        line["key"]
            .as_str()
            .unwrap()
            .starts_with("telco/correction/")
            && line["delta"] == "3.00"
    }));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DEMO-MANDATE-017"));
}

#[test]
fn a_missing_invoice_stays_distinct_from_zero_and_unmapped_is_visible() {
    let mut snapshot = package();
    snapshot["invoices"].as_array_mut().unwrap().remove(1);
    let old = &mut snapshot["invoices"][0]["lines"][0];
    old.as_object_mut().unwrap().remove("item");
    old.as_object_mut().unwrap().remove("charge_id");
    let report = run(&snapshot);
    let missing = &report["invoices"][0];
    assert_eq!(missing["period"], "2026-12");
    for field in ["legacy", "delta", "residual", "invoice"] {
        assert!(missing[field].is_null());
    }
    assert!(
        report["invoices"][1]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["status"] == "unmapped")
    );
}

#[test]
fn bill_level_vat_rounding_allocates_a_cent_only_once() {
    let mut p = package();
    let text = r#"
[book]
id="net"
version="1"
prices="net"
currency="EUR"
[tax.standard]
rates=[{from="2007-01-01",percent="19"}]
[plan.net]
name="Netto"
tax="standard"
recurring.a={label="A", amount="0.03"}
recurring.b={label="B", amount="0.03"}
"#;
    let hash = telco_core::compile(&[("book.toml".into(), text.as_bytes().to_vec())])
        .unwrap()
        .hash()
        .to_owned();
    p.as_object_mut().unwrap().remove("cutover_history");
    p["periods"] = json!(["2026-11"]);
    p["tariffs"] = json!([{"id":"net","sha256":hash,"files":{"book.toml":text}}]);
    p["subscriptions"][0]["input"] = json!({"id":"demo-line","active_from":"2026-11-01","slices":[{"plan":"net","book_version":"net","from":"2026-11-01"}]});
    p["usage"] = json!([]);
    p["prior_charges"] = json!([]);
    p["invoices"] = json!([{"id":"legacy","account":"K-017","period":"2026-11","net":"0.06","vat":"0.01","gross":"0.07","lines":[
        {"id":"a","item":"a","rate":"19","gross":"0.04"},
        {"id":"b","item":"b","rate":"19","gross":"0.03"}
    ]}]);
    let report = run(&p);
    let invoice = &report["invoices"][0];
    assert_eq!(invoice["calculated"]["gross"], "0.07");
    assert_eq!(invoice["residual"], "0.00");
    assert!(
        invoice["lines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|line| line["delta"] == "0.00")
    );
}

#[test]
fn ambiguous_source_lines_remain_individually_reviewable() {
    let mut snapshot = package();
    let lines = snapshot["invoices"][0]["lines"].as_array_mut().unwrap();
    let idx = lines.iter().position(|l| l["item"] == "base").unwrap();
    let original = &mut lines[idx];
    original.as_object_mut().unwrap().remove("charge_id");
    original["gross"] = json!("26.99");
    lines.push(json!({"id":"surcharge","item":"base","rate":"19","gross":"20.00"}));

    let report = run(&snapshot);
    let rows = report["invoices"][0]["lines"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .filter(|l| l["status"] == "unmapped" && l["item"] == "base")
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|l| l["status"] == "added" && l["item"] == "base")
            .count(),
        1
    );
    assert_eq!(report["invoices"][0]["residual"], "0.00");
}

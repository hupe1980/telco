//! Exercise a complete issued population through the offline finance CLI.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;
use uuid::Uuid;

fn digest(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

fn save(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

struct Handoff {
    directory: TempDir,
    register: PathBuf,
    evidence: PathBuf,
}

impl Handoff {
    fn new(ids: &[u128]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let evidence = directory.path().join("evidence");
        fs::create_dir_all(evidence.join("receipts")).unwrap();
        fs::create_dir(evidence.join("imports")).unwrap();
        let handoff = Self {
            register: directory.path().join("register.json"),
            directory,
            evidence,
        };
        handoff.register(ids);
        handoff
    }

    fn register(&self, ids: &[u128]) {
        let batches: Vec<_> = ids.iter().map(|&n| json!({
            "id": Uuid::from_u128(n), "issued_on": "2026-12-01", "profile_revision": "training-1",
            "entries": 3, "rows": 5, "parts": if n == 20 { 2 } else { 1 },
        })).collect();
        save(
            &self.register,
            &json!({
                "format":"telco.datev-batches.v1", "month":"2026-11","journal":"telco.local/books",
                "adviser":"12345","client":"1234","batches":batches
            }),
        );
    }

    fn file(&self, side: &str, n: u128) -> PathBuf {
        self.evidence
            .join(side)
            .join(format!("{}.json", Uuid::from_u128(n)))
    }

    fn pair(&self, n: u128) {
        let mut receipt: Value =
            serde_json::from_str(include_str!("../../../samples/finance/receipt.json")).unwrap();
        let mut imported: Value =
            serde_json::from_str(include_str!("../../../samples/finance/imported.json")).unwrap();
        let id = Uuid::from_u128(n);
        receipt["id"] = json!(id);
        imported["batch_id"] = json!(id);
        if n == 20 {
            let mut final_part = receipt["files"][0].clone();
            final_part["part"] = json!(2);
            final_part["rows"] = json!(2);
            final_part["entries"] = json!(1);
            final_part["first_entry"] = final_part["last_entry"].clone();
            final_part["sha256"] = json!("3".repeat(64));
            receipt["files"][0]["rows"] = json!(3);
            receipt["files"][0]["entries"] = json!(2);
            receipt["files"][0]["last_entry"] = json!(Uuid::from_u128(123));
            receipt["files"].as_array_mut().unwrap().push(final_part);
            let mut preview = receipt.clone();
            for field in ["id", "issuer", "issued_on", "preview_digest"] {
                preview.as_object_mut().unwrap().remove(field);
            }
            preview.sort_all_objects();
            receipt["preview_digest"] = json!(digest(&serde_json::to_vec(&preview).unwrap()));
        }
        save(&self.file("receipts", n), &receipt);
        save(&self.file("imports", n), &imported);
    }

    fn run(&self, exit: i32) -> Vec<u8> {
        let output = Command::new(env!("CARGO_BIN_EXE_telco"))
            .args(["finance", "review-month"])
            .arg(&self.register)
            .arg(&self.evidence)
            .env("TELCO_ACCOUNTING_URL", "http://127.0.0.1:1")
            .env_remove("TELCO_FINANCE_TOKEN_FILE")
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        let line = output.stdout.strip_suffix(b"\n").unwrap();
        assert!(!line.contains(&b'\n'));
        output.stdout
    }

    fn report(&self, exit: i32) -> Value {
        serde_json::from_slice(&self.run(exit)).unwrap()
    }

    fn refuses(&self) -> Value {
        let bytes = self.run(2);
        let report: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(report["code"].as_str().unwrap().starts_with("finance."));
        assert!(report.get("items").is_none());
        assert!(
            !String::from_utf8(bytes)
                .unwrap()
                .contains("PRIVATE-SENTINEL")
        );
        report
    }
}

fn edit(path: &Path, change: impl FnOnce(&mut Value)) {
    let mut value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    change(&mut value);
    save(path, &value);
}

#[test]
fn published_month_handoff_matches_using_the_downloaded_bytes() {
    let handoff = Handoff::new(&[]);
    let register = include_bytes!("../../../samples/finance/register.json");
    let receipt = include_bytes!("../../../samples/finance/receipt.json");
    let imported = include_bytes!("../../../samples/finance/imported.json");
    let original: Value = serde_json::from_slice(receipt).unwrap();
    let id: Uuid = original["id"].as_str().unwrap().parse().unwrap();
    fs::write(&handoff.register, register).unwrap();
    fs::write(handoff.file("receipts", id.as_u128()), receipt).unwrap();
    fs::write(handoff.file("imports", id.as_u128()), imported).unwrap();

    let report = handoff.report(0);
    assert_eq!(report["outcome"], "ready_for_review");
    assert_eq!(report["registered"], 1);
    assert_eq!(report["matched"], 1);
    assert_eq!(report["register_sha256"], digest(register));
    assert_eq!(report["items"][0]["receipt_sha256"], digest(receipt));
    assert_eq!(report["items"][0]["import_sha256"], digest(imported));
}

#[test]
fn ready_review_binds_exact_bytes_and_includes_every_issue_in_register_order() {
    let handoff = Handoff::new(&[30, 10, 20]);
    for n in [20, 30, 10] {
        handoff.pair(n);
    }
    let bytes = handoff.run(0);
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["format"], "telco.datev-month-review.v1");
    assert_eq!(report["outcome"], "ready_for_review");
    assert_eq!(report["month"], "2026-11");
    assert_eq!(report["journal"], "telco.local/books");
    assert_eq!(report["adviser"], "12345");
    assert_eq!(report["client"], "1234");
    assert_eq!(
        report["register_sha256"],
        digest(&fs::read(&handoff.register).unwrap())
    );
    for count in ["registered", "compared", "matched"] {
        assert_eq!(report[count], 3);
    }
    let rows = report["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (item, n) in rows.iter().zip([30, 10, 20]) {
        assert_eq!(item["id"], json!(Uuid::from_u128(n)));
        assert_eq!(item["flags"], json!([]));
        assert_eq!(item["differing_accounts"], 0);
        let receipt = fs::read(handoff.file("receipts", n)).unwrap();
        let receipt_json: Value = serde_json::from_slice(&receipt).unwrap();
        assert_eq!(item["profile_sha256"], receipt_json["profile_sha256"]);
        assert_eq!(item["receipt_sha256"], digest(&receipt));
        assert_eq!(
            item["import_sha256"],
            digest(&fs::read(handoff.file("imports", n)).unwrap())
        );
    }
    for n in [10, 30, 20] {
        for directory in ["receipts", "imports"] {
            fs::remove_file(handoff.file(directory, n)).unwrap();
        }
        handoff.pair(n);
    }
    assert_eq!(handoff.run(0), bytes);
    let file = handoff.file("imports", 10);
    let mut equivalent = fs::read(&file).unwrap();
    equivalent.extend(b"\n ");
    fs::write(&file, &equivalent).unwrap();
    let new_bytes = handoff.run(0);
    let new_report: Value = serde_json::from_slice(&new_bytes).unwrap();
    assert_eq!(new_report["items"][1]["import_sha256"], digest(&equivalent));
    assert_ne!(digest(&bytes), digest(&new_bytes));
}

#[test]
fn refreshed_register_exposes_an_omitted_supplement_and_empty_requires_review() {
    let handoff = Handoff::new(&[]);
    let empty = handoff.report(1);
    assert_eq!(empty["outcome"], "empty_needs_review");
    assert_eq!(empty["items"], json!([]));

    handoff.pair(30);
    assert_eq!(handoff.report(1)["outcome"], "blocked");
    handoff.register(&[30]);
    let prior = handoff.run(0);
    handoff.register(&[30, 20]);
    let blocked = handoff.report(1);
    assert_eq!(blocked["outcome"], "blocked");
    assert_eq!(blocked["compared"], 1);
    assert_eq!(blocked["items"][1]["id"], json!(Uuid::from_u128(20)));
    assert_eq!(
        blocked["items"][1]["flags"],
        json!(["missing_receipt", "missing_import"])
    );
    assert_eq!(blocked["items"][1]["differing_accounts"], Value::Null);
    handoff.pair(20);
    assert_ne!(handoff.run(0), prior);
}

#[test]
fn offsetting_errors_across_batches_remain_visible_beside_missing_and_extra_evidence() {
    let handoff = Handoff::new(&[30, 20, 10]);
    for n in [40, 30, 20, 10, 5] {
        handoff.pair(n);
    }
    for (n, cents) in [(30, "1901"), (20, "1899")] {
        edit(&handoff.file("imports", n), |v| {
            v["controls"][1]["credit_cents"] = json!(cents);
        });
    }
    fs::remove_file(handoff.file("imports", 10)).unwrap();
    fs::remove_file(handoff.file("receipts", 40)).unwrap();
    let report = handoff.report(1);
    assert_eq!(report["registered"], 3);
    assert_eq!(report["compared"], 2);
    assert_eq!(report["matched"], 0);
    let rows = report["items"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    for row in &rows[..2] {
        assert_eq!(row["flags"], json!(["turnover_difference"]));
        assert_eq!(row["differing_accounts"], 1);
        assert!(row.get("differences").is_none());
    }
    assert_eq!(rows[2]["flags"], json!(["missing_import"]));
    assert_eq!(rows[3]["id"], json!(Uuid::from_u128(5)));
    assert_eq!(rows[3]["flags"], json!(["extra_receipt", "extra_import"]));
    assert_eq!(rows[4]["id"], json!(Uuid::from_u128(40)));
    assert_eq!(rows[4]["flags"], json!(["extra_import"]));
}

#[test]
fn malformed_evidence_refuses_even_when_extra_or_after_a_good_pair() {
    let handoff = Handoff::new(&[1, 2]);
    handoff.pair(1);
    handoff.pair(7);
    let extra = handoff.file("imports", 7);
    for (field, invalid) in [
        ("client", "1000"),
        ("month", "2026-12"),
        ("adviser", "12346"),
    ] {
        edit(&extra, |v| v[field] = json!(invalid));
        let refused = handoff.refuses();
        assert_eq!(refused["code"], "finance.scope");
        assert_eq!(refused["batch_id"], json!(Uuid::from_u128(7)));
        assert_eq!(refused["input"], "import");
        handoff.pair(7);
    }
    edit(&extra, |v| v["batch_id"] = json!(Uuid::from_u128(1)));
    handoff.refuses();
    handoff.pair(7);
    edit(&extra, |v| {
        v["controls"][1]["account"] = json!("PRIVATE-SENTINEL");
    });
    handoff.refuses();
    handoff.pair(7);
    let raw = fs::read_to_string(&extra).unwrap();
    let duplicate = raw.replacen(
        r#""account":"1200""#,
        r#""account":"1200","account":"1200""#,
        1,
    );
    assert_ne!(raw, duplicate);
    fs::write(&extra, duplicate).unwrap();
    handoff.refuses();
    handoff.pair(7);
    for dir in ["receipts", "imports"] {
        fs::remove_file(handoff.file(dir, 7)).unwrap();
    }
    edit(&handoff.register, |v| v["batches"][0]["parts"] = json!(2));
    handoff.refuses();
    handoff.register(&[1, 1]);
    handoff.refuses();
}

#[test]
fn stray_files_and_oversized_evidence_refuse_without_a_partial_report() {
    let handoff = Handoff::new(&[1]);
    handoff.pair(1);
    let stray = handoff.directory.path().join("evidence/PRIVATE-SENTINEL");
    fs::write(&stray, b"private").unwrap();
    handoff.refuses();
    fs::remove_file(stray).unwrap();
    fs::File::create(handoff.file("receipts", 42))
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    handoff.refuses();
}

#[cfg(unix)]
#[test]
fn linked_receipt_refuses_even_if_the_destination_contains_a_correct_receipt() {
    let handoff = Handoff::new(&[1]);
    handoff.pair(1);
    let receipt = handoff.file("receipts", 1);
    let private = handoff.directory.path().join("PRIVATE-SENTINEL");
    fs::rename(&receipt, &private).unwrap();
    std::os::unix::fs::symlink(&private, &receipt).unwrap();
    handoff.refuses();
}

//! A real operator command interrupted after the financial import resumes on the same target.
#[path = "../../../services/billd/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use time::macros::date;
use uuid::Uuid;

const PACKAGE: &str = "samples/migration/package.json";
const REGISTER: &str = "samples/migration/register.json";

fn tool() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_telco-cutover"));
    cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("TELCO_ENVIRONMENT", "test")
        .env("TELCO_CLOCK", "test:2027-01-01")
        .env_remove("TELCO_CUTOVER_CONTRACTD_URL")
        .env_remove("TELCO_CUTOVER_BILLD_URL")
        .env_remove("TELCO_CUTOVER_ACCOUNTINGD_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn connected(c: &common::Ctx) -> Command {
    let db = c.database();
    let mut cmd = tool();
    cmd.env("TELCO_CUTOVER_CONTRACTD_URL", db.url("contractd_app"))
        .env("TELCO_CUTOVER_BILLD_URL", db.url("billd_app"))
        .env("TELCO_CUTOVER_ACCOUNTINGD_URL", db.url("accountingd_app"));
    cmd
}

fn succeeded(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn review(c: &common::Ctx, register: &Path) -> Value {
    let result = connected(c)
        .args([
            "review",
            PACKAGE,
            "--target-database",
            &c.database().name,
            "--ledger-id",
            common::LEDGER,
            "--approved-by",
            "billd_app",
            "--register",
        ])
        .arg(register)
        .output()
        .unwrap();
    serde_json::from_slice(&succeeded(result)).unwrap()
}

fn status(c: &common::Ctx) -> Value {
    let result = connected(c)
        .args(["status", "--target-database", &c.database().name])
        .output()
        .unwrap();
    serde_json::from_slice(&succeeded(result)).unwrap()
}

struct JsonFile(PathBuf);

impl JsonFile {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("telco-cutover-{}.json", Uuid::now_v7())))
    }

    fn write(&self, v: &Value) {
        std::fs::write(&self.0, serde_json::to_vec(v).unwrap()).unwrap();
    }
}
impl Drop for JsonFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn apply(c: &common::Ctx, sheet: &JsonFile, register: &Path) -> Child {
    connected(c)
        .args(["apply", PACKAGE])
        .arg(&sheet.0)
        .args([
            "--operator",
            "deploy/operator.example.toml",
            "--books",
            "pricebooks",
            "--register",
        ])
        .arg(register)
        .spawn()
        .unwrap()
}

fn sample_register() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(REGISTER),
    )
    .unwrap()
}

#[test]
fn both_commands_refuse_an_incomplete_register_before_connecting() {
    let mut register: Value = serde_json::from_slice(&sample_register()).unwrap();
    register["invoices"].as_array_mut().unwrap().pop().unwrap();
    let incomplete = JsonFile::new();
    incomplete.write(&register);
    let review = [
        "review",
        PACKAGE,
        "--target-database",
        "telco",
        "--ledger-id",
        "local",
        "--approved-by",
        "operator",
    ];
    let apply = [
        "apply",
        PACKAGE,
        "absent-approval.json",
        "--operator",
        "absent.toml",
        "--books",
        "absent",
    ];
    for args in [review.as_slice(), apply.as_slice()] {
        let missing = tool().args(args).output().unwrap();
        assert!(!missing.status.success());
        assert!(String::from_utf8_lossy(&missing.stderr).contains("--register"));
        let refused = tool()
            .args(args)
            .arg("--register")
            .arg(&incomplete.0)
            .output()
            .unwrap();
        assert!(!refused.status.success());
        assert!(refused.stdout.is_empty());
        assert!(String::from_utf8_lossy(&refused.stderr).contains("Registerabgleich"));
    }
}

#[test]
fn an_oversized_approval_is_refused_before_connecting() {
    let sheet = JsonFile::new();
    std::fs::File::create_new(&sheet.0)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let refused = tool()
        .args(["apply", PACKAGE])
        .arg(&sheet.0)
        .args([
            "--register",
            REGISTER,
            "--operator",
            "absent.toml",
            "--books",
            "absent",
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("16 MiB"));
}

async fn interrupt_after_posting(c: &common::Ctx, mut process: Child) -> Uuid {
    let started = Instant::now();
    loop {
        if process.try_wait().unwrap().is_some() {
            let output = process.wait_with_output().unwrap();
            panic!(
                "cutover exited before interruption: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let installed: Option<Uuid> = sqlx::query_scalar("SELECT id FROM billing_accounts LIMIT 1")
            .fetch_optional(&c.contracts)
            .await
            .unwrap();
        if let Some(account) = installed
            && accountingd::ledger::balance(&c.ledger, account)
                .await
                .unwrap()
                == telco_core::Decimal::new(3035, 2)
        {
            process.kill().unwrap();
            process.wait().unwrap();
            return account;
        }
        assert!(
            started.elapsed() < Duration::from_secs(25),
            "missing financial opening entry"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn assert_register_pinned_after_interruption(c: &common::Ctx, sheet: &JsonFile, approval: &Value) {
    let held = status(c);
    assert_eq!(held["ready"], false);
    assert_eq!(held["register_digest"], approval["register_digest"]);
    let changed = JsonFile::new();
    let mut bytes = sample_register();
    bytes.push(b'\n');
    std::fs::write(&changed.0, &bytes).unwrap();
    let refused = apply(c, sheet, &changed.0).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Registerdatei"));
    let mut replacement = review(c, &changed.0);
    assert_ne!(approval["register_digest"], replacement["register_digest"]);
    replacement["variances"].clone_from(&approval["variances"]);
    sheet.write(&replacement);
    let refused = apply(c, sheet, &changed.0).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("anderen Freigabe"));
    assert_eq!(status(c), held);
    sheet.write(approval);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_snapshot_survives_process_loss_and_produces_its_first_invoice() {
    let Some(c) = common::ctx(date!(2027 - 01 - 01)).await else {
        return;
    };
    let sheet = JsonFile::new();
    let register = Path::new(REGISTER);
    let mut approval = review(&c, register);
    assert_eq!(approval["format"], "telco.cutover-approval.v2");
    assert!(
        approval["register_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    sheet.write(&approval);
    let refused = apply(&c, &sheet, register).wait_with_output().unwrap();
    assert!(!refused.status.success());
    let reasons = approval["variances"].as_array_mut().unwrap();
    assert!(!reasons.is_empty());
    for variance in reasons {
        variance["reason"] = "Mit der genehmigten Altabrechnung abgeglichen.".into();
    }
    let mut legacy = approval.clone();
    legacy["format"] = "telco.cutover-approval.v1".into();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("register_digest")
        .unwrap();
    sheet.write(&legacy);
    let refused = apply(&c, &sheet, register).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Ungültige Freigabedatei"));
    let mut other = approval.clone();
    other["approved_by"] = "another_operator".into();
    sheet.write(&other);
    let refused = apply(&c, &sheet, register).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Datenbankrolle"));
    let mut wrong_target = approval.clone();
    wrong_target["destination_id"] = Uuid::now_v7().to_string().into();
    sheet.write(&wrong_target);
    let refused = apply(&c, &sheet, register).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(status(&c).is_null());
    sheet.write(&approval);
    let account = interrupt_after_posting(&c, apply(&c, &sheet, register)).await;
    assert_register_pinned_after_interruption(&c, &sheet, &approval);
    let mut restarted = apply(&c, &sheet, register);
    let until = Instant::now() + Duration::from_secs(25);
    loop {
        c.drain().await;
        if restarted.try_wait().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < until, "cutover did not resume");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    succeeded(restarted.wait_with_output().unwrap());
    let accepted = status(&c);
    assert_eq!(accepted["ready"], true);
    assert_eq!(accepted["approved_by"], "billd_app");
    assert!(accepted["first_invoice"].is_null());
    succeeded(apply(&c, &sheet, register).wait_with_output().unwrap());
    assert_eq!(accepted, status(&c));
    assert_eq!(
        accountingd::ledger::balance(&c.ledger, account)
            .await
            .unwrap(),
        telco_core::Decimal::new(3035, 2)
    );
    let seal = billd::billing::seal(
        &c.pool,
        &c.billd_state.books,
        &c.billd_state.issuer,
        account,
        "2027-01".parse().unwrap(),
        date!(2027 - 01 - 01),
    )
    .await
    .unwrap();
    let billd::billing::Sealed::Bill { number, id, .. } = seal else {
        panic!("first live invoice missing")
    };
    assert_eq!(number, "RE-2027-000280");
    assert_eq!(
        billd::billing::bill(&c.pool, id).await.unwrap().gross,
        telco_core::Decimal::new(6035, 2)
    );
    let final_receipt = status(&c);
    assert_eq!(final_receipt["first_invoice"], number);
    assert!(
        final_receipt["seconds_to_first_invoice"]
            .as_i64()
            .is_some_and(|t| t >= 0)
    );
    c.finish().await;
}

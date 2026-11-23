//! The `telco` command end to end: exit codes, diffs, refusals, rate output.

use std::path::{Path, PathBuf};
use std::process::Command;

fn telco() -> Command {
    Command::new(env!("CARGO_BIN_EXE_telco"))
}

fn books() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks")
}

fn copy_book(name: &str) -> tempdir::Dir {
    let dir = tempdir::Dir::new();
    let src = books().join(name);
    for sub in ["", "plans", "tests"] {
        let from = src.join(sub);
        let to = dir.path().join(sub);
        std::fs::create_dir_all(&to).unwrap();
        for e in std::fs::read_dir(&from).unwrap().flatten() {
            if e.path().is_file() {
                std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
            }
        }
    }
    dir
}

mod tempdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "telco-cli-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn check_passes_every_sample_book() {
    for b in ["example-fibre", "example-mobile", "example-business"] {
        let out = telco()
            .args(["price", "check"])
            .arg(books().join(b))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{b}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("passed"));
    }
}

#[test]
fn a_broken_expectation_exits_1_and_shows_both_amounts() {
    let dir = copy_book("example-fibre");
    let golden_file = dir.path().join("tests/glasfaser-1000.toml");
    let text = std::fs::read_to_string(&golden_file)
        .unwrap()
        .replace("(13 Min.)\", \"2.47\"", "(13 Min.)\", \"2.48\"");
    std::fs::write(&golden_file, text).unwrap();
    let out = telco()
        .args(["price", "check"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("✗ second-month"), "{stdout}");
    assert!(
        stdout.contains("2,48 €") && stdout.contains("2,47 €"),
        "{stdout}"
    );
}

#[test]
fn a_syntax_error_exits_2_with_line_and_column() {
    let dir = copy_book("example-fibre");
    std::fs::write(dir.path().join("plans/broken.toml"), "[plan.x]\nname = \n").unwrap();
    let out = telco()
        .args(["price", "check"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error[book.parse]"), "{stderr}");
    assert!(stderr.contains("plans/broken.toml:2:"), "{stderr}");
}

#[test]
fn an_unknown_key_suggests_the_nearest() {
    let dir = copy_book("example-fibre");
    std::fs::write(
        dir.path().join("plans/typo.toml"),
        "[plan.x]\nname = \"x\"\ntax = \"standard\"\n[plan.x.recuring.base]\nlabel = \"a\"\namount = \"1\"\n",
    )
    .unwrap();
    let out = telco()
        .args(["price", "check"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("did you mean „recurring“?"));
}

#[test]
fn rate_prints_lines_explanations_and_totals() {
    let book = books().join("example-fibre");
    let out = telco()
        .args(["price", "rate"])
        .arg(&book)
        .args([
            "--plan",
            "glasfaser-1000",
            "--start",
            "2026-10-01",
            "--period",
            "2026-11",
            "--usage",
        ])
        .arg(book.join("usage-november.toml"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Anrufe in Mobilfunknetze (13 Min.)"));
    assert!(stdout.contains("im 60/60-Takt"));
    assert!(stdout.contains("sind im Tarif enthalten"));
    assert!(stdout.contains("Summe"));
}

#[test]
fn rate_json_is_one_document_without_destination_numbers() {
    let book = books().join("example-fibre");
    let out = telco()
        .args(["price", "rate"])
        .arg(&book)
        .args([
            "--plan",
            "glasfaser-1000",
            "--start",
            "2026-10-01",
            "--period",
            "2026-11",
            "--json",
            "--usage",
        ])
        .arg(book.join("usage-november.toml"))
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["totals"]["gross"], "32.82");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("+49"));
}

#[test]
fn a_usage_file_with_a_destination_number_is_refused() {
    let dir = tempdir::Dir::new();
    let f = dir.path().join("usage.toml");
    std::fs::write(
        &f,
        "usage = [{ id = \"c1\", kind = \"calls-mobile\", date = \"2026-11-12\", quantity = 60, destination = \"+491701234567\" }]\n",
    )
    .unwrap();
    let out = telco()
        .args(["price", "rate"])
        .arg(books().join("example-fibre"))
        .args([
            "--plan",
            "glasfaser-1000",
            "--start",
            "2026-10-01",
            "--period",
            "2026-11",
            "--usage",
        ])
        .arg(&f)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(all.contains("destination"));
    assert!(!all.contains("+491701234567"), "{all}");
}

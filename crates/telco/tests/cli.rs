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
    for b in [
        "example-api",
        "example-fibre",
        "example-mobile",
        "example-business",
    ] {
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

#[test]
fn invoice_fixture_runs_offline_and_reports_drift() {
    let book = books().join("example-fibre");
    let fixture = books().join("../samples/replay/fibre.json");
    let verify = |path: &Path| {
        telco()
            .args(["price", "test"])
            .arg(path)
            .arg("--book")
            .arg(&book)
            .output()
            .unwrap()
    };
    let out = verify(&fixture);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("UE-2026-000002"));
    let missing = telco()
        .args(["price", "test"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("example-fibre@2026-11"));
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(fixture).unwrap()).unwrap();
    let dir = tempdir::Dir::new();
    let path = dir.path().join("changed.json");
    for (pointer, value, reason) in [
        (
            "/facts/books/example-fibre@2026-11",
            "sha256:wrong",
            "Preisbuch",
        ),
        ("/expected/totals/gross", "0.00", "/totals/gross"),
        (
            "/expected/charges/0/charge/explanation",
            "geändert",
            "/charges/0/charge/explanation",
        ),
        ("/format", "unknown", "Ungültiger Prüffall"),
    ] {
        let mut changed = original.clone();
        *changed.pointer_mut(pointer).unwrap() = value.into();
        std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let out = verify(&path);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(reason));
    }
}

#[test]
fn export_commands_return_the_original_fixture_through_the_edge() {
    use std::io::{BufRead, BufReader, Write};
    let bytes = std::fs::read(books().join("../samples/replay/fibre.json")).unwrap();
    for args in [vec!["export"], vec!["price", "test", "--from-bill"]] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let body = bytes.clone();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
            assert_eq!(
                lines.next().unwrap(),
                "GET /api/billd/bill-replays/UE-2026-000002 HTTP/1.1"
            );
            for header in lines.take_while(|v| !v.is_empty()) {
                assert!(!header.to_lowercase().starts_with("authorization:"));
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        });
        let out = telco()
            .args(["--edge", &base])
            .args(args)
            .arg("UE-2026-000002")
            .env("TELCO_TOKEN", "local-test-token")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        worker.join().unwrap();
        assert_eq!(out.stdout, bytes);
    }
}

#[test]
fn saved_shadow_evidence_belongs_to_one_exact_snapshot() {
    let dir = tempdir::Dir::new();
    let source = books().join("../samples/migration/package.json");
    let package = dir.path().join("package.json");
    let report = dir.path().join("report.json");
    let original = std::fs::read(source).unwrap();
    std::fs::write(&package, &original).unwrap();
    let shadow = telco()
        .args(["migration", "shadow"])
        .arg(&package)
        .output()
        .unwrap();
    assert!(shadow.status.success(), "{:?}", shadow.stdout);
    let verify = || {
        telco()
            .args(["migration", "verify"])
            .args([&package, &report])
            .output()
            .unwrap()
    };
    for bytes in [
        shadow.stdout.as_slice(),
        shadow.stdout.strip_suffix(b"\n").unwrap(),
    ] {
        std::fs::write(&report, bytes).unwrap();
        assert!(verify().status.success());
    }

    // Reformatting the input preserves the rated amounts but changes the snapshot.
    let mut newer = original.clone();
    newer.push(b'\n');
    std::fs::write(&package, newer).unwrap();
    let changed = verify();
    assert_eq!(changed.status.code(), Some(2));
    let problem: serde_json::Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(problem["code"], "migration.report-mismatch");

    std::fs::write(&package, original).unwrap();
    let mut edited: serde_json::Value = serde_json::from_slice(&shadow.stdout).unwrap();
    edited["invoices"][0]["calculated"]["gross"] = "666.01".into();
    std::fs::write(&report, serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
    assert_eq!(verify().status.code(), Some(2));
}

#[test]
fn explanation_cases_are_graded_offline_and_bounded() {
    let cases = books().join("../samples/explain");
    let grade = |path: &Path| {
        telco()
            .args(["price", "explain"])
            .arg(path)
            .arg("--book")
            .arg(books().join("example-fibre"))
            .output()
            .unwrap()
    };
    let out = grade(&cases);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("14 von 14 Fällen bestanden"), "{text}");

    let dir = tempdir::Dir::new();
    let mut case: serde_json::Value =
        serde_json::from_slice(&std::fs::read(cases.join("first-month-base.json")).unwrap())
            .unwrap();
    case["briefing"]["claims"][1]["cites"] = serde_json::json!([]);
    let bare = dir.path().join("bare.json");
    std::fs::write(&bare, case.to_string()).unwrap();
    let out = grade(&bare);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Aussage 2"));

    let foreign = dir.path().join("foreign.json");
    std::fs::write(&foreign, r#"{"format":"something-else"}"#).unwrap();
    let out = grade(&foreign);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("kein Erklärungsfall"));

    let huge = dir.path().join("huge.json");
    std::fs::write(&huge, vec![b' '; 4 * 1024 * 1024 + 1]).unwrap();
    let out = grade(&huge);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("MiB"));
}

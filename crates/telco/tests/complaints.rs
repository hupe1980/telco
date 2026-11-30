//! The operator's normal command line, including refusal and stale-draft paths.
use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

struct Inputs(TempDir);

impl Inputs {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        for (name, text) in [
            (
                "registry",
                include_str!("../../../samples/complaints/registry.json"),
            ),
            ("crm", include_str!("../../../samples/complaints/crm.json")),
            (
                "portal",
                include_str!("../../../samples/complaints/portal.json"),
            ),
        ] {
            fs::write(dir.path().join(name), text).unwrap();
        }
        Self(dir)
    }

    fn edit(&self, name: &str, change: impl FnOnce(&mut Value)) {
        let path = self.0.path().join(name);
        let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    fn run(&self, names: &[&str], approved: Option<&str>, status: i32) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_telco"));
        cmd.current_dir(self.0.path())
            .args([
                "complaints",
                if approved.is_some() {
                    "draft"
                } else {
                    "review"
                },
                "registry",
            ])
            .args(names);
        if let Some(sha) = approved {
            cmd.args(["--reviewed", sha]);
        }
        let out = cmd.output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(status),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        if status == 2 || (status != 0 && approved.is_some()) {
            assert!(out.stdout.is_empty());
        }
        out
    }

    fn review(&self, names: &[&str], status: i32) -> Value {
        serde_json::from_slice(&self.run(names, None, status).stdout).unwrap()
    }
}

const BOTH: &[&str] = &["crm", "portal"];

#[test]
fn weighted_topics_and_private_evidence_use_the_actual_files() {
    let inputs = Inputs::new();
    inputs.edit("registry", |r| {
        r["procedure"] = json!("A & B <Haus> \"Nord\"");
    });
    let good = inputs.review(BOTH, 0);
    assert_eq!(good, inputs.review(&["portal", "crm"], 0));
    let measures = &good["measures"];
    for (key, mean) in [
        ("overall", json!("2.0")),
        ("quality", json!("3.2")),
        ("billing", json!("2.8")),
        ("contract", Value::Null),
    ] {
        assert_eq!(measures[key]["mean_hours"], mean);
    }
    assert_eq!(measures["overall"]["closed_count"], 11);
    assert_eq!(measures["overall"]["elapsed_seconds_sum"], 79_200);
    assert_eq!(good["open_at_cutoff"], 1);
    let sha = good["review_sha256"].as_str().unwrap();
    let html = String::from_utf8(inputs.run(BOTH, Some(sha), 0).stdout).unwrap();
    for value in [
        "A &amp; B &lt;Haus&gt; &quot;Nord&quot;",
        "2,0 Stunden",
        "Keine abgeschlossenen Beschwerden",
        "31.10.2026",
        "https://beispielnetz.example/beschwerde",
    ] {
        assert!(html.contains(value));
    }
    for private in [
        sha,
        "<script",
        "fachteam",
        "open_at_cutoff",
        "elapsed_seconds_sum",
    ] {
        assert!(!html.contains(private));
    }
    inputs.edit("portal", |r| r["open_at_cutoff"] = json!(1));
    assert!(
        String::from_utf8_lossy(&inputs.run(BOTH, Some(sha), 2).stderr).contains("review-mismatch")
    );
}

#[test]
fn incomplete_coverage_never_yields_averages_or_a_draft() {
    let inputs = Inputs::new();
    let incomplete = inputs.review(&["crm"], 1);
    assert_eq!(
        incomplete["issues"][0],
        json!({"partition":"portal","owner":"fachteam","code":"missing-return"})
    );
    assert!(incomplete["measures"].is_null() && incomplete["open_at_cutoff"].is_null());
    inputs.run(&["crm"], incomplete["review_sha256"].as_str(), 1);
    inputs.edit("crm", |r| {
        r["channels"] = json!(["brief", "fax"]);
        r["scope"]["until"] = json!("2026-10-31");
        r["owner"] = json!("anderer-owner");
        r["disjoint_final_cases"] = json!(false);
    });
    let issues = inputs.review(BOTH, 1)["issues"].as_array().unwrap().clone();
    for code in [
        "scope-mismatch",
        "owner-mismatch",
        "ownership-unconfirmed",
        "unexpected-channel",
        "missing-channel",
    ] {
        assert!(issues.iter().any(|i| i["code"] == code));
    }
    inputs.edit("portal", |r| r["partition"] = json!("unknown"));
    assert!(
        inputs.review(BOTH, 1)["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"] == "unexpected-return")
    );
    inputs.run(&["crm", "crm"], None, 2);
}

#[test]
fn invalid_aggregates_and_unapproved_contacts_refuse_cleanly() {
    for (field, value) in [
        ("closed_count", json!(0)),
        ("closed_count", json!(11)),
        ("closed_count", json!(-1)),
        ("closed_count", json!(1.5)),
        ("elapsed_seconds_sum", json!(36_001)),
        ("subscriber", json!("private-case-value")),
    ] {
        let inputs = Inputs::new();
        inputs.edit("crm", |r| r["measures"]["billing"][field] = value);
        let refused = inputs.run(BOTH, None, 2);
        assert!(!String::from_utf8_lossy(&refused.stderr).contains("private-case-value"));
    }
    let overlapping = Inputs::new();
    overlapping.edit("registry", |r| {
        r["partitions"][1]["population"] = json!("standard-cases");
    });
    overlapping.run(BOTH, None, 2);
    for url in [
        "http://beispielnetz.example/x",
        "https://fremd.example/x",
        "mailto:name@example.org",
        "https://name@beispielnetz.example/x",
    ] {
        let inputs = Inputs::new();
        inputs.edit("registry", |r| r["channels"][0]["url"] = json!(url));
        inputs.run(BOTH, None, 2);
    }
    let inputs = Inputs::new();
    inputs.edit("registry", |r| {
        r["partitions"][0]["channels"] = json!(["brief", "brief"]);
    });
    inputs.run(BOTH, None, 2);
}

#[test]
fn zero_rounding_and_overflow_are_explicit() {
    let inputs = Inputs::new();
    inputs.edit("crm", |r| {
        r["measures"]["contract"] = json!({"closed_count":1,"elapsed_seconds_sum":0});
        r["measures"]["quality"] = json!({"closed_count":1,"elapsed_seconds_sum":179});
    });
    inputs.edit("portal", |r| {
        r["measures"]["quality"] = json!({"closed_count":0,"elapsed_seconds_sum":0});
    });
    assert_eq!(
        inputs.review(BOTH, 0)["measures"]["contract"]["mean_hours"],
        "0.0"
    );
    assert_eq!(
        inputs.review(BOTH, 0)["measures"]["quality"]["mean_hours"],
        "0.0"
    );
    inputs.edit("crm", |r| {
        r["measures"]["quality"]["elapsed_seconds_sum"] = json!(180);
    });
    assert_eq!(
        inputs.review(BOTH, 0)["measures"]["quality"]["mean_hours"],
        "0.1"
    );
    inputs.edit("crm", |r| {
        r["measures"]["overall"]["elapsed_seconds_sum"] = json!(u64::MAX);
    });
    inputs.run(BOTH, None, 2);
}

#[test]
fn input_budget_applies_across_regular_files_and_schema_is_strict() {
    let inputs = Inputs::new();
    let path = inputs.0.path().join("crm");
    let mut text = fs::read_to_string(&path).unwrap();
    text = text.replacen(
        "\"open_at_cutoff\":",
        "\"open_at_cutoff\": 0, \"open_at_cutoff\":",
        1,
    );
    fs::write(&path, text).unwrap();
    inputs.run(BOTH, None, 2);
    fs::write(&path, " ".repeat(1024 * 1024)).unwrap();
    inputs.run(BOTH, None, 2);
    inputs.run(&["."], None, 2);
}

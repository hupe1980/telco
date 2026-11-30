use super::*;

fn stamp(receipt: &mut Value) {
    let mut preview = receipt.clone();
    let object = preview.as_object_mut().unwrap();
    for field in ["preview_digest", "issuer", "issued_on", "id"] {
        object.remove(field);
    }
    preview.sort_all_objects();
    receipt["preview_digest"] = json!(digest(&serde_json::to_vec(&preview).unwrap()));
}

fn pair() -> (Value, Value) {
    let mut receipt = json!({
        "id":"6d54c937-2361-4149-8e71-e2eb03469fc5", "issuer":"finance", "issued_on":"2026-12-02",
        "month":"2026-11", "journal":"pilot/books", "adviser":"12345", "client":"10001",
        "profile_revision":"test-1", "profile_sha256":"a".repeat(64),
        "journal_bound":42, "journal_root":"b".repeat(64), "rows":2, "entries":1,
        "controls":{
            "1200":{"debit_cents":"11900","credit_cents":"0"},
            "1776":{"debit_cents":"0","credit_cents":"1900"},
            "8400":{"debit_cents":"0","credit_cents":"10000"}
        },
        "files":[{"part":1,"first_entry":"95f10154-f516-4314-a0cf-89ca72aa67c7",
            "last_entry":"95f10154-f516-4314-a0cf-89ca72aa67c7","rows":2,"entries":1,
            "bytes":1400,"sha256":"c".repeat(64)}]
    });
    stamp(&mut receipt);
    let imported = json!({
        "format":"telco.datev-import.v1","batch_id":receipt["id"],
        "adviser":"12345","client":"10001","month":"2026-11",
        "controls":[{"account":"8400","debit_cents":"0","credit_cents":"10000"},
            {"account":"1200","debit_cents":"11900","credit_cents":"0"},
            {"account":"1776","debit_cents":"0","credit_cents":"1900"}]
    });
    (receipt, imported)
}

fn report(receipt: &Value, imported: &Value) -> Result<Report, Value> {
    compare(
        &serde_json::to_vec(receipt).unwrap(),
        &serde_json::to_vec(imported).unwrap(),
    )
}

#[test]
fn matches_unordered_import_and_fingerprints_both_original_byte_streams() {
    let (receipt, imported) = pair();
    let original = report(&receipt, &imported).unwrap();
    assert!(original.matched && original.differences.is_empty());
    assert_eq!(original.receipt_accounts, 3);
    assert_eq!(original.import_accounts, 3);
    let r = serde_json::to_vec(&receipt).unwrap();
    let i = serde_json::to_vec_pretty(&imported).unwrap();
    let restyled = compare(&r, &i).unwrap();
    assert!(restyled.matched);
    assert_eq!(restyled.receipt_sha256, original.receipt_sha256);
    assert_ne!(restyled.import_sha256, original.import_sha256);
    assert_eq!(restyled.import_sha256, digest(&i));
    assert_eq!(restyled.receipt_sha256, digest(&r));
    assert_eq!(
        serde_json::to_vec(&restyled).unwrap(),
        serde_json::to_vec(&compare(&r, &i).unwrap()).unwrap()
    );
    assert_ne!(
        compare(&serde_json::to_vec_pretty(&receipt).unwrap(), &i)
            .unwrap()
            .receipt_sha256,
        original.receipt_sha256
    );
}

#[test]
fn offsetting_turnover_and_account_membership_stay_visible() {
    let (receipt, mut imported) = pair();
    imported["controls"][0]["credit_cents"] = json!("10001");
    imported["controls"][2]["credit_cents"] = json!("1899");
    let result = report(&receipt, &imported).unwrap();
    assert!(!result.matched);
    assert_eq!(
        result
            .differences
            .iter()
            .map(|d| d.account.as_str())
            .collect::<Vec<_>>(),
        ["1776", "8400"]
    );
    assert_eq!(
        result.differences[1]
            .imported
            .as_ref()
            .unwrap()
            .credit_cents,
        "10001"
    );

    // The account's net remains the same when both columns move by the same amount.
    imported["controls"][0]["debit_cents"] = json!("1");
    imported["controls"].as_array_mut().unwrap().remove(2);
    imported["controls"]
        .as_array_mut()
        .unwrap()
        .push(json!({"account":"20","debit_cents":"0","credit_cents":"0"}));
    let result = report(&receipt, &imported).unwrap();
    let [extra, missing, different] = result.differences.as_slice() else {
        panic!("three differences expected")
    };
    assert_eq!(extra.account, "20");
    assert!(extra.receipt.is_none());
    assert!(missing.imported.is_none());
    assert_eq!(missing.account, "1776");
    assert_eq!(different.receipt.as_ref().unwrap().debit_cents, "0");
    assert_eq!(different.imported.as_ref().unwrap().debit_cents, "1");
    imported["controls"] = json!([]);
    assert_eq!(report(&receipt, &imported).unwrap().differences.len(), 3);
}

#[test]
fn same_month_supplement_and_other_clients_are_unrelated() {
    let (receipt, imported) = pair();
    let mut unrelated = imported.clone();
    for (key, wrong) in [
        ("batch_id", "1394630f-a1ab-499d-9eb3-ab8a82cd93fe"),
        ("adviser", "54321"),
        ("client", "10002"),
        ("month", "2026-12"),
    ] {
        unrelated[key] = json!(wrong);
        let mut other = imported.clone();
        other[key] = json!(wrong);
        let refusal = report(&receipt, &other).unwrap_err();
        assert_eq!(refusal["code"], "finance.scope");
        assert_eq!(refusal["fields"], json!([key]));
        assert!(!refusal.to_string().contains(wrong));
    }
    assert_eq!(
        report(&receipt, &unrelated).unwrap_err()["fields"],
        json!(["batch_id", "month", "adviser", "client"])
    );
}

#[test]
fn rejects_duplicate_fields_controls_and_malformed_money_without_echoing_source() {
    let (receipt, imported) = pair();
    let r = receipt.to_string();
    let i = imported.to_string();
    let duplicate_account = r.replacen(
        "\"1200\":",
        r#""1200":{"debit_cents":"0","credit_cents":"0"},"1200":"#,
        1,
    );
    assert_eq!(
        compare(duplicate_account.as_bytes(), i.as_bytes()).unwrap_err()["code"],
        "finance.format"
    );
    for (in_receipt, replacement) in [
        (
            true,
            r.replacen("\"issuer\":", r#""issuer":"private-person","issuer":"#, 1),
        ),
        (
            true,
            r.replacen("\"bytes\":", r#""bytes":1300,"bytes":"#, 1),
        ),
        (
            false,
            i.replacen("\"account\":", r#""account":"10","account":"#, 1),
        ),
        (
            false,
            i.replacen("\"batch_id\":", r#""private-person":"note","batch_id":"#, 1),
        ),
    ] {
        let result = if in_receipt {
            compare(replacement.as_bytes(), i.as_bytes())
        } else {
            compare(r.as_bytes(), replacement.as_bytes())
        };
        let refused = result.unwrap_err();
        assert_eq!(refused["code"], "finance.format");
        assert!(!refused.to_string().contains("private-person"));
    }
    let mut duplicate = imported.clone();
    duplicate["controls"]
        .as_array_mut()
        .unwrap()
        .push(imported["controls"][0].clone());
    let failure = report(&receipt, &duplicate).unwrap_err();
    assert_eq!(failure["row"], 4);
    for invalid in [
        json!("private-person"),
        json!("1.00"),
        json!("+1"),
        json!("-0"),
        json!("00"),
        json!("１"),
        json!(128),
        json!("9".repeat(40)),
    ] {
        let mut document = imported.clone();
        document["controls"][0]["debit_cents"] = invalid;
        let refused = report(&receipt, &document).unwrap_err();
        assert!(!refused.to_string().contains("private-person"));
        assert!(refused.get("differences").is_none());
    }
}

#[test]
fn validates_issued_evidence_and_parts_before_using_their_controls() {
    let (receipt, imported) = pair();
    let mut changed = receipt.clone();
    changed["profile_sha256"] = json!("f".repeat(64));
    assert_eq!(
        report(&changed, &imported).unwrap_err()["code"],
        "finance.receipt-digest"
    );
    for (path, replacement) in [
        ("/files/0/part", json!(2)),
        ("/files/0/rows", json!(1)),
        ("/files/0/bytes", json!(0)),
        ("/files/0/entries", json!(0)),
        ("/files/0/sha256", json!("nonsense")),
        ("/controls/1200/debit_cents", json!("1")),
        ("/files", json!([])),
    ] {
        let mut bad = receipt.clone();
        *bad.pointer_mut(path).unwrap() = replacement;
        stamp(&mut bad);
        assert_eq!(
            report(&bad, &imported).unwrap_err()["code"],
            "finance.receipt"
        );
    }
    let mut preview = receipt.clone();
    preview.as_object_mut().unwrap().remove("id");
    assert!(report(&preview, &imported).is_err());
}

#[test]
fn compares_a_cent_above_javascript_integer_precision() {
    let (mut receipt, mut imported) = pair();
    let big = "9007199254740993";
    receipt["controls"] = json!({"1200":{"debit_cents":big,"credit_cents":"0"},"8400":{"debit_cents":"0","credit_cents":big}});
    receipt["rows"] = json!(10_000);
    receipt["files"][0]["rows"] = json!(10_000);
    stamp(&mut receipt);
    imported["controls"] = json!([{"account":"8400","debit_cents":"0","credit_cents":big},{"account":"1200","debit_cents":big,"credit_cents":"0"}]);
    assert!(report(&receipt, &imported).unwrap().matched);
    imported["controls"][1]["debit_cents"] = json!("9007199254740992");
    assert!(!report(&receipt, &imported).unwrap().matched);
}

#[test]
fn positional_arrays_cannot_stand_in_for_named_evidence_fields() {
    let (mut receipt, mut imported) = pair();
    imported["controls"][0] = json!(["8400", "0", "10000"]);
    assert_eq!(
        report(&receipt, &imported).unwrap_err()["code"],
        "finance.format"
    );
    let (_, imported) = pair();
    receipt["controls"]["1200"] = json!(["11900", "0"]);
    assert_eq!(
        report(&receipt, &imported).unwrap_err()["code"],
        "finance.format"
    );
}

#[test]
fn signed_target_movements_stay_on_their_original_side() {
    let (mut receipt, mut imported) = pair();
    imported["controls"][0]["credit_cents"] = json!("-100");
    imported["controls"][1]["debit_cents"] = json!("-100");
    let report_value = report(&receipt, &imported).unwrap();
    assert!(!report_value.matched);
    let [debit, credit] = report_value.differences.as_slice() else {
        panic!("two affected accounts")
    };
    assert_eq!(debit.imported.as_ref().unwrap().debit_cents, "-100");
    assert_eq!(debit.imported.as_ref().unwrap().credit_cents, "0");
    assert_eq!(credit.imported.as_ref().unwrap().credit_cents, "-100");
    assert_eq!(credit.imported.as_ref().unwrap().debit_cents, "0");
    receipt["controls"]["1200"]["debit_cents"] = json!("-100");
    stamp(&mut receipt);
    assert!(report(&receipt, &imported).is_err());
}

#[test]
fn oversized_buffers_are_refused_on_either_side() {
    let (receipt, imported) = pair();
    let oversized = vec![b' '; MAX_BYTES + 1];
    assert_eq!(
        compare(&oversized, &serde_json::to_vec(&imported).unwrap()).unwrap_err()["input"],
        "receipt"
    );
    assert_eq!(
        compare(&serde_json::to_vec(&receipt).unwrap(), &oversized).unwrap_err()["input"],
        "import"
    );
}

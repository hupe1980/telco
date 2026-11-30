//! Finance reads actual billd controls and closes the accounting journal over HTTP.
mod common;

use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use time::macros::date;
use uuid::Uuid;

use common::PREPARER_TOKEN as FINANCE;

async fn ok(request: RequestBuilder) -> Response {
    let response = request.send().await.unwrap();
    assert!(
        response.status().is_success(),
        "finance request failed: {}",
        response.text().await.unwrap()
    );
    response
}

async fn preview(client: &Client, base: &str) -> Value {
    ok(client
        .get(format!("{base}/preview?month=2026-11"))
        .bearer_auth(FINANCE))
    .await
    .json()
    .await
    .unwrap()
}

async fn book(client: &Client, accounting: &str, account: Uuid, bill: Uuid) {
    let cmd = json!({"bill":bill,"account":account,"gross":"119.00","draft":{
        "key":"RE-2026-000001","reference":"RE-2026-000001","kind":"invoice",
        "date":"2026-11-01","sha256":"0".repeat(64),"postings":[
            {"account":telco_service::finance::receivable(account),"side":"debit","amount":"119.00"},
            {"account":"Income:Telecommunication","side":"credit","amount":"100.00"},
            {"account":"Liabilities:VAT:R19","side":"credit","amount":"19.00"}]}});
    ok(client
        .post(format!("{accounting}/bookings"))
        .bearer_auth("test-booking-token")
        .json(&cmd))
    .await;
}

// Read the monetary columns independently of the exporter. This fixture uses only
// numeric identifiers and no free-text fields before Gegenkonto.
fn turnover(bytes: &[u8]) -> BTreeMap<String, (i64, i64)> {
    let mut accounts = BTreeMap::<String, (i64, i64)>::new();
    let csv = String::from_utf8_lossy(bytes);
    let mut rows = csv.lines();
    assert!(
        rows.next()
            .unwrap()
            .starts_with("\"EXTF\";700;21;\"Buchungsstapel\";13;")
    );
    assert!(rows.next().unwrap().contains("Gegenkonto"));
    for row in rows {
        let fields: Vec<_> = row.split(';').map(|f| f.trim_matches('"')).collect();
        let cents = fields[0].replace(',', "").parse::<i64>().unwrap();
        assert!(cents > 0);
        let (debit, credit) = match fields[1] {
            "S" => (fields[6], fields[7]),
            "H" => (fields[7], fields[6]),
            value => panic!("invalid DATEV side {value}"),
        };
        accounts.entry(debit.to_owned()).or_default().0 += cents;
        accounts.entry(credit.to_owned()).or_default().1 += cents;
    }
    accounts
}

// Build destination observations from imported booking rows and the test client's identity.
fn imported_batch(id: Uuid, rows: &BTreeMap<String, (i64, i64)>) -> Vec<u8> {
    let controls: Vec<_> = rows.iter().map(|(account, (debit, credit))| json!({
        "account": account, "debit_cents": debit.to_string(), "credit_cents": credit.to_string(),
    })).collect();
    serde_json::to_vec(&json!({
        "format": "telco.datev-import.v1", "batch_id": id, "month": "2026-11",
        "adviser": "12345", "client": "1234", "controls": controls,
    }))
    .unwrap()
}

async fn retained_receipt(client: &Client, uri: &str) -> Vec<u8> {
    ok(client.get(uri).bearer_auth(FINANCE))
        .await
        .bytes()
        .await
        .unwrap()
        .to_vec()
}

fn file_digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        write!(hex, "{b:02x}").unwrap();
    }
    hex
}

async fn check_private_batch(client: &Client, uri: &str, request: &Value) {
    let file = format!("{uri}/files/1");
    for url in [uri, file.as_str()] {
        let response = client
            .get(url)
            .bearer_auth(common::TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
        assert!(!response.text().await.unwrap().contains("Buchungsstapel;"));
    }
    for (key, value) in [
        ("issuer", json!("another-preparer")),
        ("profile", json!({"client":"999"})),
    ] {
        let mut forged = request.clone();
        forged[key] = value;
        let response = client
            .put(uri)
            .bearer_auth(FINANCE)
            .json(&forged)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_client_error());
    }
}

async fn recover_handoff(client: &Client, base: &str, original: Uuid, supplement: Uuid) -> Value {
    let request = || {
        client.get(base).query(&[
            ("month", "2026-11"),
            ("journal", common::LEDGER),
            ("adviser", "12345"),
            ("client", "1234"),
            ("limit", "1"),
        ])
    };
    let newest = ok(request().bearer_auth(FINANCE)).await;
    assert!(
        newest.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let page: Value = newest.json().await.unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!(supplement));
    let cursor = page["next"].as_str().unwrap();
    let oldest: Value = ok(request().query(&[("cursor", cursor)]).bearer_auth(FINANCE))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(oldest["items"].as_array().unwrap().len(), 1);
    assert_eq!(oldest["items"][0]["id"], json!(original));
    assert_eq!(oldest["next"], Value::Null);
    for entry in [&oldest["items"][0], &page["items"][0]] {
        let uri = format!("{base}/{}", entry["id"].as_str().unwrap());
        let receipt: Value = serde_json::from_slice(&retained_receipt(client, &uri).await).unwrap();
        for field in ["id", "issued_on", "profile_revision", "entries", "rows"] {
            assert_eq!(entry[field], receipt[field], "{field}");
        }
        assert_eq!(entry["parts"], receipt["files"].as_array().unwrap().len());
    }
    json!({
        "format": "telco.datev-batches.v1", "month": page["month"], "journal": page["journal"],
        "adviser": page["adviser"], "client": page["client"],
        "batches": [oldest["items"][0], page["items"][0]],
    })
}

// The simulated target client supplies observed movements derived from each downloaded
// CSV. The source supplies its independent register and retained receipts.
fn review_handoff(
    register: &Value,
    original: (Uuid, &[u8], &[u8]),
    supplement: (Uuid, &[u8], &[u8]),
) {
    let dir = tempfile::tempdir().unwrap();
    let register_file = dir.path().join("register.json");
    std::fs::write(&register_file, serde_json::to_vec(register).unwrap()).unwrap();
    let evidence = dir.path().join("evidence");
    let receipts = evidence.join("receipts");
    let imports = evidence.join("imports");
    std::fs::create_dir_all(&receipts).unwrap();
    std::fs::create_dir(&imports).unwrap();
    let stage = |(id, receipt, target): (Uuid, &[u8], &[u8])| {
        std::fs::write(receipts.join(format!("{id}.json")), receipt).unwrap();
        std::fs::write(imports.join(format!("{id}.json")), target).unwrap();
    };
    stage(original);
    let review = || {
        let report = telco::finance::review_month(&register_file, &evidence).unwrap();
        (report.exit_code(), serde_json::to_value(&report).unwrap())
    };
    let (code, missing) = review();
    assert_eq!(code, 1);
    assert_eq!(missing["items"][1]["id"], json!(supplement.0));
    assert_eq!(
        missing["items"][1]["flags"],
        json!(["missing_receipt", "missing_import"])
    );
    stage(supplement);
    let (code, complete) = review();
    assert_eq!(code, 0);
    assert_eq!(complete["matched"], 2);
    assert_eq!(
        complete["items"][0]["receipt_sha256"],
        file_digest(original.1)
    );
    assert_eq!(
        complete["items"][1]["import_sha256"],
        file_digest(supplement.2)
    );
}

#[tokio::test]
async fn finance_closes_then_supplements_an_immutable_month() {
    let Some(c) = common::ctx(date!(2026 - 12 - 01)).await else {
        return;
    };
    let client = Client::new();
    let base = format!("{}/finance/exports", c.accounting_url);
    let bill = Uuid::now_v7();
    let account = Uuid::from_u128(1);
    book(&client, &c.accounting_url, account, bill).await;
    let p = preview(&client, &base).await;
    let id = Uuid::from_u128(20);
    let uri = format!("{base}/{id}");
    let body = json!({"month":"2026-11", "preview_digest":p["preview_digest"]});
    let issue = || client.put(&uri).bearer_auth(FINANCE).json(&body);
    let (first, again) = tokio::join!(ok(issue()), ok(issue()));
    let receipt: Value = first.json().await.unwrap();
    assert_eq!(receipt, again.json::<Value>().await.unwrap());
    assert_eq!(receipt["issuer"], "finance");
    check_private_batch(&client, &uri, &body).await;
    let download = || client.get(format!("{uri}/files/1")).bearer_auth(FINANCE);
    let file = ok(download()).await;
    assert!(
        file.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let bytes = file.bytes().await.unwrap();
    let expected = receipt["files"][0]["sha256"].as_str().unwrap();
    assert_eq!(file_digest(&bytes), expected);
    let mut damaged = bytes.to_vec();
    damaged[0] ^= 1;
    assert_ne!(file_digest(&damaged), expected);
    let rows = turnover(&bytes);
    let retained = retained_receipt(&client, &uri).await;
    let original_import = imported_batch(id, &rows);
    assert!(
        telco::finance::compare(&retained, &original_import)
            .unwrap()
            .matched
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows["10001"], (11900, 0));
    assert_eq!(rows["8000"], (0, 10000));
    assert_eq!(rows["1776"], (0, 1900));
    assert_eq!(preview(&client, &base).await["entries"], 0);
    let paid = include_str!("../../../samples/bank/payment-camt053.xml");
    ok(client
        .post(format!("{}/bank-imports", c.accounting_url))
        .bearer_auth(common::TOKEN)
        .header("content-type", "application/xml")
        .body(paid))
    .await;
    let p = preview(&client, &base).await;
    assert_eq!(p["entries"], 1);
    let extra_id = Uuid::from_u128(10);
    let extra = format!("{base}/{extra_id}");
    ok(client
        .put(&extra)
        .bearer_auth(FINANCE)
        .json(&json!({"month":"2026-11","preview_digest":p["preview_digest"]})))
    .await;
    let bytes2 = ok(client.get(format!("{extra}/files/1")).bearer_auth(FINANCE))
        .await
        .bytes()
        .await
        .unwrap();
    for raw in [
        FINANCE,
        "DEMO-BANK-001",
        "RF69RE2026000001",
        "DE02120300000000202051",
    ] {
        assert!(!String::from_utf8_lossy(&bytes2).contains(raw));
    }
    let rows = turnover(&bytes2);
    let imported = imported_batch(extra_id, &rows);
    let supplemental = retained_receipt(&client, &extra).await;
    assert!(
        telco::finance::compare(&supplemental, &imported)
            .unwrap()
            .matched
    );
    assert!(telco::finance::compare(&retained, &imported).is_err());
    assert_eq!(rows["1200"], (2000, 0));
    assert_eq!(rows["10001"], (0, 2000));
    let register = recover_handoff(&client, &base, id, extra_id).await;
    review_handoff(
        &register,
        (id, &retained, &original_import),
        (extra_id, &supplemental, &imported),
    );
    assert_eq!(ok(download()).await.bytes().await.unwrap(), bytes);
    assert_eq!(c.settlement(&bill.to_string()).await["open"], "99.00");
    c.finish().await;
}

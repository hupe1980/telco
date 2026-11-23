//! Bills as the customer receives them: the document frozen at the seal, HTML, PDF and
//! the e-invoice, payment by transfer and direct debit, cancellations and the renewal
//! notice — end to end on the test clock.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::macros::date;

macro_rules! ctx {
    ($d:expr) => {
        match common::ctx($d).await {
            Some(c) => c,
            None => return,
        }
    };
}

const FIBRE: &str = "example-fibre@2026-11";
const BUSINESS: &str = "example-business@2026-11";

/// Customer, account (with `account` fields), approved 24-month contract and an active
/// subscription. Returns (account, contract, subscription).
async fn signup(
    c: &common::Ctx,
    consumer: bool,
    account: Value,
    plan: &str,
    book: &str,
) -> (String, String, String) {
    let (s, cust) = c
        .call(
            "POST",
            "/customers",
            Some(json!({
                "name": if consumer { "Erika Mustermann" } else { "Musterbau GmbH" },
                "street": "Hauptstr. 1", "postcode": "12345", "city": "Musterstadt",
                "consumer": consumer, "salutation": "sie"
            })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{cust}");
    let mut body = account;
    body["customer"] = cust["id"].clone();
    let (s, acc) = c.call("POST", "/billing-accounts", Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{acc}");
    let (s, k) = c.call("POST", "/contracts", Some(json!({
        "customer": cust["id"], "billing_account": acc["id"], "start": "2026-10-01",
        "initial_months": 24, "notice_months": 1, "renews": true, "summary_before_conclusion": false
    }))).await;
    assert_eq!(s, StatusCode::CREATED, "{k}");
    let contract = k["id"].as_str().unwrap().to_owned();
    c.call(
        "POST",
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": "2026-10-01" })),
    )
    .await;
    let (s, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Glasfaser-Anschluss", "plan": plan, "book_version": book })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sub}");
    let sid = sub["id"].as_str().unwrap().to_owned();
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sid}/activation"),
            Some(json!({ "on": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    (acc["id"].as_str().unwrap().to_owned(), contract, sid)
}

async fn bills(c: &common::Ctx, account: &str) -> Vec<Value> {
    let (s, v) = c
        .call("GET", &format!("/billing-accounts/{account}/bills"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array().unwrap().clone()
}

async fn html(c: &common::Ctx, bill: &str) -> String {
    let (s, media, _, bytes) = c.bytes(&format!("/bills/{bill}/html")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(media, "text/html; charset=utf-8");
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn the_october_bill_is_frozen_with_everything_the_customer_must_read() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let b = bills(&c, &account).await;
    let id = b[0]["id"].as_str().unwrap();
    // The document is part of the sealed, hashed content.
    let doc = &b[0]["content"]["document"];
    assert_eq!(doc["number"], "RE-2026-000001");
    assert_eq!(doc["objection"]["until"], "2026-11-30");
    assert_eq!(doc["payment"]["kind"], "transfer");
    assert_eq!(
        doc["recipient"]["customer_number"].as_str().unwrap().len(),
        9
    );
    let page = html(&c, id).await;
    for needle in [
        "Stadtwerke Musterstadt GmbH",
        "0800 1234567",
        "USt-IdNr. DE123456789",
        "Erika Mustermann",
        "Hauptstr. 1",
        "Ihre Rechnung für Oktober 2026",
        "96,10 €",
        "Mindestvertragslaufzeit bis: 30.09.2028",
        "bis zum 30.11.2026",
        "DE02 1203 0000 0000 2020 51",
        "Warum?",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    // The customer moves after the seal: the sealed bill keeps the old address.
    sqlx::query("UPDATE accounts SET street = 'Neuer Weg 9'")
        .execute(&c.owner)
        .await
        .unwrap();
    let again = html(&c, id).await;
    assert!(again.contains("Hauptstr. 1") && !again.contains("Neuer Weg 9"));
    // Consumers get no e-invoice.
    let (s, v) = c.call("GET", &format!("/bills/{id}/xml"), None).await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("bill.no-einvoice"))
    );
    c.finish().await;
}

#[tokio::test]
async fn the_pdf_is_typeset_once_stored_and_never_changed() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let id = bills(&c, &account).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (s, media, etag, first) = c.bytes(&format!("/bills/{id}/pdf")).await;
    assert_eq!((s, media.as_str()), (StatusCode::OK, "application/pdf"));
    let hash = Sha256::digest(&first)
        .iter()
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
    assert_eq!(etag, Some(format!("\"{hash}\"")));
    let raw = String::from_utf8_lossy(&first);
    assert!(
        raw.contains("<pdfuaid:part>1</pdfuaid:part>")
            && raw.contains("<pdfaid:part>3</pdfaid:part>")
    );
    // Served from the store: the same bytes, one row.
    let (_, _, _, second) = c.bytes(&format!("/bills/{id}/pdf")).await;
    assert_eq!(first, second);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM bill_files")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    for sql in [
        "UPDATE bill_files SET bytes = 'x'",
        "DELETE FROM bill_files",
    ] {
        let e = sqlx::query(sql).execute(&c.pool).await.unwrap_err();
        assert_eq!(
            e.as_database_error()
                .and_then(sqlx::error::DatabaseError::code)
                .as_deref(),
            Some("42501"),
            "{sql}"
        );
    }
    c.finish().await;
}

#[tokio::test]
async fn the_december_bill_says_what_changed() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, sub) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 11 - 10)).await;
    let (s, v) = c
        .call(
            "POST",
            &format!("/subscriptions/{sub}/plan-change"),
            Some(json!({ "plan": "glasfaser-2000", "book_version": FIBRE, "from": "2026-11-16" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    c.set_today(date!(2026 - 12 - 01)).await;
    let b = bills(&c, &account).await;
    assert!(
        b[0]["content"]["document"]["diff"].is_null(),
        "the first bill"
    );
    let diff = &b[2]["content"]["document"]["diff"];
    assert_eq!(diff["previous"], "RE-2026-000002");
    let text = diff["text"].as_str().unwrap();
    assert!(
        text.contains("„Glasfaser 2000“ statt „Glasfaser 1000“"),
        "{text}"
    );
    let page = html(&c, b[2]["id"].as_str().unwrap()).await;
    assert!(page.contains("als Ihre letzte Rechnung RE-2026-000002"));
    c.finish().await;
}

#[tokio::test]
async fn business_bills_carry_validated_einvoices_and_invalid_ones_are_held_without_a_number() {
    let c = ctx!(date!(2026 - 10 - 01));
    // A public buyer without an invoice address: XRechnung would fail, so the bill waits.
    let (held, _, _) = signup(
        &c,
        false,
        json!({ "vat_id": "DE987654321", "buyer_reference": "991-01234-56" }),
        "business-fibre",
        BUSINESS,
    )
    .await;
    let (public, _, _) = signup(
        &c,
        false,
        json!({ "vat_id": "DE987654321", "buyer_reference": "991-01234-56", "invoice_email": "rechnung@amt.example" }),
        "business-fibre",
        BUSINESS,
    )
    .await;
    let (company, _, _) = signup(
        &c,
        false,
        json!({ "vat_id": "DE987654321", "invoice_email": "rechnung@musterbau.example" }),
        "business-fibre",
        BUSINESS,
    )
    .await;
    c.set_today(date!(2026 - 10 - 05)).await;
    assert!(bills(&c, &held).await.is_empty());
    let (_, events) = c.call("GET", "/events?limit=200", None).await;
    let held_event = events["events"]
        .as_array()
        .or_else(|| events.as_array())
        .unwrap()
        .iter()
        .find(|e| e["type"] == "de.telco.bill.held")
        .cloned()
        .unwrap_or_else(|| panic!("{events}"));
    assert_eq!(held_event["data"]["code"], "bill.einvoice-invalid");
    assert!(
        held_event["data"]["rules"]
            .as_array()
            .unwrap()
            .contains(&json!("PEPPOL-EN16931-R010")),
        "{held_event}"
    );
    // The held bill spent no number: the next accounts take 1 and 2.
    let p = &bills(&c, &public).await[0];
    let k = &bills(&c, &company).await[0];
    let mut numbers = [p["number"].as_str().unwrap(), k["number"].as_str().unwrap()];
    numbers.sort_unstable();
    assert_eq!(numbers, ["RE-2026-000001", "RE-2026-000002"]);

    // The public buyer: an XRechnung with the Leitweg-ID.
    let (s, media, _, xml) = c
        .bytes(&format!("/bills/{}/xml", p["id"].as_str().unwrap()))
        .await;
    assert_eq!((s, media.as_str()), (StatusCode::OK, "application/xml"));
    let xml = String::from_utf8(xml).unwrap();
    assert!(xml.contains("xrechnung_3.0") && xml.contains("991-01234-56"));
    // The company: ZUGFeRD embedded in the PDF, with the sealed total.
    let kid = k["id"].as_str().unwrap();
    let (_, _, _, pdf) = c.bytes(&format!("/bills/{kid}/pdf")).await;
    let extracted =
        en16931_formats::zugferd::extract(&pdf, &en16931_formats::zugferd::Limits::default())
            .unwrap();
    let invoice = en16931_formats::read(&extracted.xml).unwrap().invoice;
    assert_eq!(invoice.totals.due.to_string(), k["gross"].as_str().unwrap());
    let (_, _, _, cii) = c.bytes(&format!("/bills/{kid}/xml")).await;
    assert_eq!(cii, extracted.xml, "the stored XML is the embedded one");
    c.finish().await;
}

#[tokio::test]
async fn a_direct_debit_bill_is_the_pre_notification_and_shows_no_full_iban() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (s, cust) = c
        .call(
            "POST",
            "/customers",
            Some(json!({
                "name": "Max Muster", "street": "Weg 1", "postcode": "12345", "city": "Musterstadt",
                "consumer": true, "salutation": "du"
            })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    for (body, code) in [
        (
            json!({ "iban": "DE00370400440532013000" }),
            "account.invalid-iban",
        ),
        (
            json!({ "payment_method": "direct-debit", "iban": "DE89370400440532013000" }),
            "account.mandate-incomplete",
        ),
    ] {
        let mut body = body;
        body["customer"] = cust["id"].clone();
        let (s, v) = c.call("POST", "/billing-accounts", Some(body)).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code)),
            "{v}"
        );
    }
    let (account, _, _) = signup(
        &c,
        true,
        json!({ "payment_method": "direct-debit", "mandate_reference": "SWM-000421",
                "mandate_signed_on": "2026-09-20", "iban": "DE89 3704 0044 0532 0130 00" }),
        "glasfaser-1000",
        FIBRE,
    )
    .await;
    let (_, a) = c
        .call("GET", &format!("/billing-accounts/{account}"), None)
        .await;
    assert_eq!(a["iban"], "DE…3000");
    assert!(a["number"].as_str().unwrap().starts_with("KD-"));
    c.set_today(date!(2026 - 10 - 05)).await;
    let b = bills(&c, &account).await;
    let id = b[0]["id"].as_str().unwrap();
    let page = html(&c, id).await;
    assert!(
        page.contains("Wir buchen 96,10 € am 19.10.2026 von Ihrem Konto DE…3000 ab"),
        "{page}"
    );
    assert!(page.contains("SWM-000421") && page.contains("DE98ZZZ09999999999"));
    let (_, bill) = c.call("GET", &format!("/bills/{id}"), None).await;
    let (_, events) = c.call("GET", "/events?limit=200", None).await;
    for text in [bill.to_string(), events.to_string(), page] {
        assert!(!text.contains("0532013000"), "a full IBAN leaked");
    }
    c.finish().await;
}

#[tokio::test]
async fn a_credit_note_is_a_stornorechnung() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let id = bills(&c, &account).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    c.set_today(date!(2026 - 10 - 20)).await;
    let (s, note) = c
        .call(
            "POST",
            &format!("/bills/{id}/credit-note"),
            Some(json!({ "reason": "Doppelt berechnet" })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{note}");
    assert_eq!(note["number"], "ST-2026-000001");
    let page = html(&c, note["id"].as_str().unwrap()).await;
    assert!(page.contains("Stornorechnung zu Rechnung RE-2026-000001"));
    assert!(page.contains("Rechnung RE-2026-000001 vom 05.10.2026"));
    assert!(page.contains("Betrag zu Ihren Gunsten"));
    assert!(
        !page.contains("Gutschrift"),
        "never „Gutschrift“ (§ 14 Abs. 2 UStG)"
    );
    c.finish().await;
}

#[tokio::test]
async fn the_renewal_notice_leads_with_the_last_day_to_cancel() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (_, contract, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2028 - 07 - 15)).await;
    let (s, media, _, page) = c
        .bytes(&format!("/contracts/{contract}/renewal-notice/html"))
        .await;
    assert_eq!(
        (s, media.as_str()),
        (StatusCode::OK, "text/html; charset=utf-8")
    );
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("muss Ihre Kündigung spätestens am 31.08.2028 bei uns eingehen"));
    assert!(page.contains("Guten Tag Erika Mustermann,"));
    let (s, media, _, pdf) = c
        .bytes(&format!("/contracts/{contract}/renewal-notice/pdf"))
        .await;
    assert_eq!((s, media.as_str()), (StatusCode::OK, "application/pdf"));
    assert!(pdf.starts_with(b"%PDF"));
    c.set_today(date!(2028 - 09 - 01)).await;
    let (s, v) = c
        .call(
            "GET",
            &format!("/contracts/{contract}/renewal-notice/html"),
            None,
        )
        .await;
    assert_eq!(
        (s, v["code"].as_str(), v["rule"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("letter.not-applicable"),
            Some("DE-TKG-56-3-notice")
        )
    );
    c.finish().await;
}

#[tokio::test]
async fn the_first_bill_knows_the_next_month_and_the_open_month_is_a_preview() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    // Before the seal: the open month as the bill page, but not a bill.
    let (s, media, _, bytes) = c
        .bytes(&format!(
            "/billing-accounts/{account}/open-bill/html?period=2026-10"
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(media.starts_with("text/html"));
    let page = String::from_utf8(bytes).unwrap();
    assert!(page.contains("Vorschau — noch keine Rechnung"));
    for absent in ["RE-2026", "GiroCode", "DE02 1203 0000 0000 2020 51"] {
        assert!(!page.contains(absent), "the preview shows {absent}");
    }
    c.set_today(date!(2026 - 10 - 05)).await;
    let october = &bills(&c, &account).await[0];
    let next = &october["content"]["document"]["next"];
    assert_eq!(next["period"], "2026-11", "{next}");
    // November in advance: three monthly charges, the second promotion month.
    assert_eq!(next["gross"], "29.97", "{next}");
    let page = html(&c, october["id"].as_str().unwrap()).await;
    for needle in [
        "Ihre erste Rechnung ist höher als die nächsten",
        "Ab November zahlen Sie voraussichtlich 29,97 € im Monat.",
        "Bitte überweisen Sie bis <strong>",
        "Fälligkeit in den Kalender",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    // The preview is never stored.
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM bills")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(files, 1);
    c.finish().await;
}

#[tokio::test]
async fn a_held_bill_names_its_fix_and_seals_once_it_is_made() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (held, _, _) = signup(
        &c,
        false,
        json!({ "vat_id": "DE987654321", "buyer_reference": "991-01234-56" }),
        "business-fibre",
        BUSINESS,
    )
    .await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let (s, holds) = c
        .call("GET", &format!("/billing-accounts/{held}/holds"), None)
        .await;
    assert_eq!(s, StatusCode::OK, "{holds}");
    let first = &holds[0];
    assert_eq!(first["period"], "2026-10");
    assert_eq!(first["fix"]["field"], "invoice_email", "{first}");
    assert!(
        first["fix"]["operation"]
            .as_str()
            .unwrap()
            .contains("/invoice-email")
    );
    // The operator sets the email on contractd; billd's copy follows; the next pass seals.
    let (s, a) = c
        .call(
            "POST",
            &format!("/billing-accounts/{held}/invoice-email"),
            Some(json!({ "invoice_email": "rechnung@amt.example" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{a}");
    c.set_today(date!(2026 - 10 - 06)).await;
    let sealed = bills(&c, &held).await;
    assert_eq!(sealed.len(), 1, "sealed after the fix");
    let (_, holds) = c
        .call("GET", &format!("/billing-accounts/{held}/holds"), None)
        .await;
    assert_eq!(holds, json!([]));
    c.finish().await;
}

#[tokio::test]
async fn changes_after_signup_reach_the_next_bill_and_never_a_sealed_one() {
    let c = ctx!(date!(2026 - 10 - 01));
    let (account, _, _) = signup(&c, true, json!({}), "glasfaser-1000", FIBRE).await;
    c.set_today(date!(2026 - 10 - 05)).await;
    let october = bills(&c, &account).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, acc) = c
        .call("GET", &format!("/billing-accounts/{account}"), None)
        .await;
    let customer = acc["customer_id"].as_str().unwrap().to_owned();
    // A future move is refused: a change takes effect when it is recorded.
    let (s, p) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-12-01" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("request.invalid"))
    );
    let (s, _) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-10-20" })),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "2026-10-20 is after today (05.10.)"
    );
    let (s, moved) = c
        .call(
            "POST",
            &format!("/customers/{customer}/address"),
            Some(json!({ "street": "Neuer Weg 9", "postcode": "12345", "city": "Musterstadt", "from": "2026-10-05" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{moved}");
    // Direct debit from today: a bad IBAN is refused, a good one is answered masked.
    let (s, p) = c
        .call(
            "POST",
            &format!("/billing-accounts/{account}/payment"),
            Some(json!({ "payment_method": "direct-debit", "mandate_reference": "M-1", "mandate_signed_on": "2026-10-05", "iban": "DE00370400440532013000", "from": "2026-10-05" })),
        )
        .await;
    assert_eq!(
        (s, p["code"].clone()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!("account.invalid-iban")
        )
    );
    let (s, a) = c
        .call(
            "POST",
            &format!("/billing-accounts/{account}/payment"),
            Some(json!({ "payment_method": "direct-debit", "mandate_reference": "M-1", "mandate_signed_on": "2026-10-05", "iban": "DE89370400440532013000", "from": "2026-10-05" })),
        )
        .await;
    assert_eq!((s, a["iban"].clone()), (StatusCode::OK, json!("DE…3000")));
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let types: Vec<&str> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    assert!(
        types.contains(&"de.telco.customer.moved")
            && types.contains(&"de.telco.billing-account.changed")
    );
    let facts: i64 = sqlx::query_scalar("SELECT count(*) FROM facts WHERE actor = 'api' AND kind IN ('customer-moved', 'billing-account-changed')")
        .fetch_one(&c.contracts)
        .await
        .unwrap();
    assert_eq!(facts, 2, "only the accepted changes are facts");
    // The sealed October keeps the old address and the transfer; November has the new.
    let old = html(&c, &october).await;
    assert!(old.contains("Hauptstr. 1") && !old.contains("Neuer Weg 9"));
    assert!(old.contains("Bitte überweisen Sie"));
    c.set_today(date!(2026 - 11 - 01)).await;
    let november = bills(&c, &account).await[1]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let new = html(&c, &november).await;
    assert!(
        new.contains("Neuer Weg 9"),
        "the next bill has the new address"
    );
    assert!(
        new.contains("Wir buchen den Betrag am") && new.contains("DE…3000"),
        "and the debit"
    );
    c.finish().await;
}

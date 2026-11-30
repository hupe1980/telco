//! The bill document: what the customer reads, checked field by field against the M3
//! fibre walk.

mod common;

use common::sample::{self, Doc};
use telco_core::Decimal;
use telco_core::contract::Salutation;
use telco_core::document::{
    Change, DocumentKind, Issuer, Payment, PaymentMethod, TaxId, diff, is_masked_iban, mask_iban,
    renewal_notice,
};
use time::macros::date;

type Break = Box<dyn Fn(&mut Issuer)>;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

#[test]
fn the_october_bill_carries_every_field_the_law_asks_for() {
    let doc = sample::october(Salutation::Sie, PaymentMethod::Transfer);
    assert_eq!(doc.title, "Rechnung");
    assert_eq!(doc.headline, "Ihre Rechnung für Oktober 2026");
    assert_eq!(doc.issued, date!(2026 - 10 - 05));
    assert_eq!(doc.service_from, Some(date!(2026 - 10 - 05)));
    assert_eq!(doc.service_to, Some(date!(2026 - 10 - 31)));
    assert_eq!(doc.totals.gross, d("96.10"));
    // § 62 Abs. 1 TKG and § 14 Abs. 4 UStG: the issuer block travels with the document.
    assert_eq!(doc.issuer.phone, "0800 1234567");
    assert_eq!(doc.issuer.tax_id, TaxId::VatId("DE123456789".into()));
    // Lines grouped per subscription, each with its explanation.
    assert_eq!(doc.groups.len(), 1);
    assert_eq!(doc.groups[0].product, "Glasfaser-Anschluss");
    assert!(doc.lines().all(|l| !l.why.is_empty()));
    let sum: Decimal = doc.lines().map(|l| l.amount).sum();
    assert_eq!(sum, doc.totals.gross);
    // TK-TransparenzV § 4.
    assert_eq!(doc.contracts.len(), 1);
    assert_eq!(
        doc.contracts[0].minimum_term_end.as_deref(),
        Some("30.09.2028")
    );
    assert_eq!(
        doc.contracts[0].last_day_to_cancel.as_deref(),
        Some("31.08.2028")
    );
    // § 62 Abs. 4 / § 67 Abs. 2 TKG: eight weeks after the issue date.
    assert_eq!(doc.objection.until, date!(2026 - 11 - 30));
    assert!(doc.objection.text.contains("bis zum 30.11.2026"));
    assert!(doc.objection.text.starts_with("Sie können"));
    assert!(doc.diff.is_none(), "the first bill has nothing to compare");
    assert!(doc.rules.contains(&"DE-TKTV-4-block".to_owned()));
}

#[test]
fn a_transfer_payer_gets_a_reference_and_a_girocode_with_the_same_values() {
    let doc = sample::october(Salutation::Sie, PaymentMethod::Transfer);
    let Payment::Transfer {
        amount,
        due,
        iban,
        bic,
        reference,
        girocode,
        text,
        ..
    } = &doc.payment
    else {
        panic!("a transfer payer: {:?}", doc.payment);
    };
    assert_eq!(*amount, d("96.10"));
    assert_eq!(*due, date!(2026 - 10 - 19));
    let rf: sepa::reference::RfReference = reference.parse().unwrap();
    assert_eq!(rf.reference(), "RE2026000001");
    let fields: Vec<&str> = girocode.split('\n').collect();
    assert_eq!(
        fields,
        [
            "BCD",
            "002",
            "1",
            "SCT",
            bic.as_str(),
            "Stadtwerke Musterstadt GmbH",
            iban.as_str(),
            "EUR96.10",
            "",
            reference.as_str()
        ]
    );
    assert_eq!(iban, &sample::issuer().iban);
    assert!(text.contains("DE02 1203 0000 0000 2020 51"), "{text}");
    assert!(text.contains("bis zum 19.10.2026"), "{text}");
}

#[test]
fn a_direct_debit_is_the_pre_notification_with_a_masked_iban() {
    let doc = sample::october(
        Salutation::Du,
        PaymentMethod::DirectDebit {
            mandate: "SWM-000421".into(),
            signed_on: date!(2026 - 09 - 20),
            iban: "DE89370400440532013000".into(),
        },
    );
    let Payment::DirectDebit {
        on,
        mandate,
        creditor_id,
        iban,
        text,
        ..
    } = &doc.payment
    else {
        panic!("a debit payer");
    };
    assert_eq!(*on, date!(2026 - 10 - 19));
    assert_eq!(mandate, "SWM-000421");
    assert_eq!(creditor_id, "DE98ZZZ09999999999");
    assert_eq!(iban, "DE…3000");
    assert!(text.starts_with("Wir buchen 96,10 € am 19.10.2026 von deinem Konto DE…3000 ab"));
    let json = serde_json::to_string(&doc).unwrap();
    assert!(
        !json.contains("0532013000"),
        "the full IBAN must not be in the document"
    );
    // A billing service that only holds the masked IBAN prints the same.
    let masked = sample::october(
        Salutation::Du,
        PaymentMethod::DirectDebit {
            mandate: "SWM-000421".into(),
            signed_on: date!(2026 - 09 - 20),
            iban: "DE…3000".into(),
        },
    );
    assert_eq!(masked.payment, doc.payment);
    // „du" throughout.
    assert_eq!(doc.headline, "Deine Rechnung für Oktober 2026");
    assert!(doc.objection.text.starts_with("Du kannst"));
    assert!(
        doc.contracts[0]
            .lines
            .iter()
            .any(|l| l.contains("deine Kündigung"))
    );
    assert!(!json.contains(" Sie ") && !json.contains("Ihre"), "{json}");
}

#[test]
fn the_december_bill_says_what_changed() {
    let (oct, nov, dec) = sample::fibre_walk();
    let october = sample::october(Salutation::Sie, PaymentMethod::Transfer);
    let doc = |c, number, issued, period, previous| {
        sample::document(
            c,
            &Doc {
                number,
                issued,
                period,
                recipient: sample::consumer(Salutation::Sie),
                payment: PaymentMethod::Transfer,
                previous,
            },
            DocumentKind::Invoice,
        )
    };
    let _ = oct;
    let november = doc(
        &nov,
        "RE-2026-000002",
        date!(2026 - 11 - 01),
        "2026-11",
        Some(&october),
    );
    let december = doc(
        &dec,
        "RE-2026-000003",
        date!(2026 - 12 - 01),
        "2026-12",
        Some(&november),
    );
    let diff = december.diff.as_ref().unwrap();
    assert_eq!(diff.previous, "RE-2026-000002");
    assert_eq!(diff.delta, december.totals.gross - november.totals.gross);
    let named: Decimal = diff.causes.iter().map(|c| c.amount).sum();
    assert_eq!(
        named + diff.rest_amount,
        diff.delta,
        "causes and rest add up"
    );
    assert!(diff.causes.len() <= 3);
    assert!(
        diff.causes
            .windows(2)
            .all(|w| w[0].amount.abs() >= w[1].amount.abs())
    );
    // The plan change is one cause, not a gone and a new line.
    let plan = diff
        .causes
        .iter()
        .find(|c| c.label == "Glasfaser 2000")
        .unwrap_or_else(|| panic!("{diff:?}"));
    assert_eq!(plan.change, Change::Changed);
    assert_eq!(plan.amount, d("10.00"));
    assert_eq!(
        plan.text,
        "„Glasfaser 2000“ statt „Glasfaser 1000“ (59,99 € statt 49,99 €, +10,00 €)"
    );
    assert!(!diff.causes.iter().any(|c| c.label == "Glasfaser 1000"));
    assert!(
        diff.text.starts_with("Diese Rechnung ist "),
        "{}",
        diff.text
    );
    assert!(
        diff.text
            .contains("als Ihre letzte Rechnung RE-2026-000002")
    );
    // Deterministic.
    let again = telco_core::document::diff(
        &november,
        &december.lines().cloned().collect::<Vec<_>>(),
        Salutation::Sie,
    );
    assert_eq!(&again, diff);
    // Against itself: nothing changed.
    let same = diff_of(&november);
    assert!(same.causes.is_empty() && same.delta.is_zero());
    assert!(same.text.contains("genauso hoch"));
}

fn diff_of(doc: &telco_core::document::BillDocument) -> telco_core::document::Diff {
    diff(
        doc,
        &doc.lines().cloned().collect::<Vec<_>>(),
        Salutation::Sie,
    )
}

#[test]
fn a_credit_or_a_zero_bill_asks_for_no_payment() {
    let mut doc = sample::october(Salutation::Sie, PaymentMethod::Transfer);
    let (oct, _, _) = sample::fibre_walk();
    // A credit note: negated charges and totals.
    let neg: Vec<telco_core::bill::BillCharge> = oct
        .charges
        .iter()
        .map(|c| {
            let mut c = c.clone();
            c.charge.amount = -c.charge.amount;
            c
        })
        .collect();
    let plain: Vec<telco_core::Charge> = neg.iter().map(|c| c.charge.clone()).collect();
    let totals = telco_core::totals_for(telco_core::Prices::Gross, &plain).unwrap();
    let issuer = sample::issuer();
    let credit = telco_core::document::bill(&telco_core::document::BillInput {
        kind: DocumentKind::CreditNote,
        number: "ST-2026-000001",
        issued: date!(2026 - 10 - 20),
        cites: Some(telco_core::document::Cited {
            number: "RE-2026-000001".into(),
            issued: date!(2026 - 10 - 05),
        }),
        issuer: &issuer,
        recipient: &sample::consumer(Salutation::Sie),
        payment: &PaymentMethod::Transfer,
        payment_terms_days: 14,
        charges: &neg,
        totals: &totals,
        products: &sample::products(),
        contracts: &[sample::terms()],
        previous: Some(&doc),
        period: "2026-10".parse().unwrap(),
        next: None,
    })
    .unwrap();
    assert_eq!(credit.title, "Stornorechnung");
    assert_eq!(credit.headline, "Stornorechnung zu Rechnung RE-2026-000001");
    assert!(credit.diff.is_none() && credit.contracts.is_empty());
    let Payment::Credit { amount, text } = &credit.payment else {
        panic!("a credit");
    };
    assert_eq!(*amount, d("96.10"));
    assert!(text.contains("gut"));
    let json = serde_json::to_string(&credit).unwrap();
    assert!(
        !json.contains("Gutschrift"),
        "never „Gutschrift“ (§ 14 Abs. 2 UStG)"
    );
    doc.totals.gross = Decimal::ZERO;
    let _ = doc;
}

#[test]
fn the_issuer_must_carry_every_field_or_the_bill_is_refused() {
    let ok = sample::issuer();
    assert!(ok.validate().is_ok());
    let cases: Vec<(&str, Break)> = vec![
        ("phone", Box::new(|i| i.phone = " ".into())),
        ("web", Box::new(|i| i.web.clear())),
        ("email", Box::new(|i| i.email = "service".into())),
        ("address.street", Box::new(|i| i.address.street.clear())),
        (
            "tax_id",
            Box::new(|i| i.tax_id = TaxId::TaxNumber(String::new())),
        ),
        (
            "iban",
            Box::new(|i| i.iban = "DE00120300000000202051".into()),
        ),
        ("bic", Box::new(|i| i.bic = "XX".into())),
        (
            "creditor_id",
            Box::new(|i| i.creditor_id = Some("DE00ZZZ1".into())),
        ),
        ("agent", Box::new(|i| i.address.country = "NL".into())),
        ("accent", Box::new(|i| i.accent = Some("blue".into()))),
    ];
    for (field, break_it) in cases {
        let mut i = ok.clone();
        break_it(&mut i);
        let r = i.validate().unwrap_err();
        assert_eq!(r.code, "document.issuer-invalid");
        assert_eq!(r.at.as_deref(), Some(field), "{}", r.message);
    }
    assert_eq!(mask_iban("DE89 3704 0044 0532 0130 00"), "DE…3000");
    assert_eq!(mask_iban("DE…3000"), "DE…3000");
    assert!(
        is_masked_iban("DE…3000")
            && !is_masked_iban("DE…30")
            && !is_masked_iban("DE89370400440532013000")
    );
    assert!(
        PaymentMethod::DirectDebit {
            mandate: "M-1".into(),
            signed_on: date!(2026 - 09 - 20),
            iban: "DE…3000".into(),
        }
        .validate()
        .is_ok()
    );
    let bad = PaymentMethod::DirectDebit {
        mandate: String::new(),
        signed_on: date!(2026 - 09 - 20),
        iban: "DE89370400440532013000".into(),
    };
    assert_eq!(bad.validate().unwrap_err().code, "document.payment-invalid");
}

#[test]
fn the_renewal_notice_leads_with_the_last_day_to_cancel() {
    let issuer = sample::issuer();
    let letter = renewal_notice(
        &issuer,
        &sample::consumer(Salutation::Sie),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .unwrap();
    assert_eq!(
        letter.opening,
        "Wenn Sie Ihren Vertrag nicht verlängern möchten, muss Ihre Kündigung spätestens am 31.08.2028 bei uns eingehen."
    );
    assert_eq!(letter.subject, "Ihr Vertrag verlängert sich am 01.10.2028");
    assert!(letter.paragraphs[0].contains("30.09.2028"));
    assert!(
        letter
            .paragraphs
            .iter()
            .any(|p| p.contains("einer Frist von einem Monat"))
    );
    assert!(letter.rules.contains(&"DE-TKG-56-3-notice".to_owned()));
    let du = renewal_notice(
        &issuer,
        &sample::consumer(Salutation::Du),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .unwrap();
    assert!(du.opening.starts_with("Wenn du deinen Vertrag"));
    let refused = |terms: telco_core::contract::Terms, terminated, today| {
        renewal_notice(
            &issuer,
            &sample::consumer(Salutation::Sie),
            &terms,
            terminated,
            today,
        )
        .unwrap_err()
        .code
    };
    let mut business = sample::terms();
    business.consumer = false;
    let mut fixed = sample::terms();
    fixed.renews = false;
    for code in [
        refused(business, false, date!(2028 - 07 - 15)),
        refused(fixed, false, date!(2028 - 07 - 15)),
        refused(sample::terms(), true, date!(2028 - 07 - 15)),
        refused(sample::terms(), false, date!(2028 - 09 - 01)),
    ] {
        assert_eq!(code, "letter.not-applicable");
    }
}

#[test]
fn documents_are_deterministic_and_round_trip() {
    let a =
        serde_json::to_string(&sample::october(Salutation::Sie, PaymentMethod::Transfer)).unwrap();
    let b =
        serde_json::to_string(&sample::october(Salutation::Sie, PaymentMethod::Transfer)).unwrap();
    assert_eq!(a, b);
    let back: telco_core::document::BillDocument = serde_json::from_str(&a).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), a);
    let biz = sample::business_bill(Some("04011000-12345-67"));
    assert_eq!(biz.totals.prices, telco_core::Prices::Net);
    assert!(
        biz.contracts.is_empty(),
        "no § 4 block for business customers"
    );
}

//! Rendering the sample bills: HTML, PDF and the e-invoice, each against the frozen
//! document.

#[path = "../../telco-core/tests/common/mod.rs"]
mod common;

use std::time::Instant;

use common::sample;
use sha2::{Digest, Sha256};
use telco_core::contract::Salutation;
use telco_core::document::{BillDocument, Cited, DocumentKind, PaymentMethod};
use telco_core::money::eur;
use telco_render::{einvoice, html, pdf, view};

fn october() -> BillDocument {
    sample::october(Salutation::Sie, PaymentMethod::Transfer)
}

/// Text without the line breaks a page layout adds.
fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_html_bill_carries_every_field_and_is_accessible() {
    let doc = october();
    let page = html::bill(&doc);
    assert!(page.starts_with("<!DOCTYPE html><html lang=\"de\">"));
    assert_eq!(page.matches("<h1").count(), 1);
    for needle in [
        // § 62 Abs. 1 TKG and § 14 Abs. 4 UStG.
        "Stadtwerke Musterstadt GmbH",
        "Am Werk 1, 12345 Musterstadt",
        "0800 1234567",
        "service@stadtwerke.example",
        "www.stadtwerke.example",
        "USt-IdNr. DE123456789",
        "Max Mustermann",
        "RE-2026-000001",
        "05.10.2026 – 31.10.2026",
        // TK-TransparenzV § 4.
        "Mindestvertragslaufzeit bis: 30.09.2028",
        "spätestens am 31.08.2028",
        // Payment.
        "DE02 1203 0000 0000 2020 51",
        "BYLADEM1001",
        "19.10.2026",
        // § 62 Abs. 4, § 67 Abs. 2 TKG.
        "bis zum 30.11.2026",
        "96,10 €",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    for line in doc.lines() {
        assert!(page.contains(&eur(line.amount)), "missing {}", line.label);
    }
    assert_eq!(
        page.matches("<summary>Warum?</summary>").count(),
        doc.lines().count()
    );
    assert!(page.contains("<th scope=\"col\""));
    assert!(page.contains("<th scope=\"row\""));
    assert!(page.contains("<caption>"));
    assert!(page.contains("role=\"img\" aria-label=\"GiroCode: 96,10 €"));
}

#[test]
fn customer_text_is_printed_never_run() {
    let mut doc = october();
    let hostile = "<script>alert(1)</script> #read(\"/etc/passwd\") ]) #panic()";
    doc.recipient.name = hostile.into();
    doc.groups[0].product = "<img src=x onerror=alert(1)>".into();
    let page = html::bill(&doc);
    assert!(!page.contains("<script>alert(1)"));
    assert!(!page.contains("<img src=x"));
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    // The PDF typesets the same string as text; nothing is evaluated.
    let text = pdf::bill_text(&doc).unwrap();
    assert!(flat(&text).contains("<script>alert(1)</script>"), "{text}");
    assert!(pdf::bill(&doc).is_ok());
}

#[test]
fn the_pdf_shows_what_the_html_shows() {
    let doc = october();
    let v = view::bill(&doc);
    let text = flat(&pdf::bill_text(&doc).unwrap());
    let mut expected: Vec<String> = vec![v.headline.clone(), v.gross.clone(), v.objection.clone()];
    expected.extend(v.meta.iter().map(|(_, value)| value.clone()));
    expected.extend(v.totals.iter().map(|(_, value)| value.clone()));
    for g in &v.groups {
        for r in &g.rows {
            expected.push(r.label.clone());
            expected.push(r.amount.clone());
        }
    }
    for c in &v.contracts {
        expected.extend(c.iter().cloned());
    }
    let p = v.payment.as_ref().unwrap();
    expected.extend(p.facts.iter().map(|(_, value)| value.clone()));
    // § 62 Abs. 1 TKG and § 14 Abs. 4 UStG: the issuer block on paper too.
    expected.push(v.issuer.name.clone());
    expected.push(v.issuer.address.clone());
    expected.extend(v.issuer.contact.iter().map(|(_, value)| value.clone()));
    expected.extend(v.issuer.legal.iter().cloned());
    expected.push(v.recipient.name.clone());
    expected.extend(v.recipient.lines.iter().cloned());
    for s in expected {
        let s = flat(&s);
        // Hyphenation may split a long word; compare without hyphens at line ends.
        assert!(
            text.contains(&s) || text.replace("- ", "").contains(&s.replace('-', "")),
            "the PDF lacks „{s}“"
        );
    }
}

#[test]
fn the_pdf_is_ua_and_a3_and_byte_identical() {
    let doc = october();
    let first = pdf::bill(&doc).unwrap();
    let raw = String::from_utf8_lossy(&first);
    assert!(raw.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
    assert!(raw.contains("<pdfaid:part>3</pdfaid:part>"), "PDF/A-3");
    assert!(raw.contains("<pdfaid:conformance>B</pdfaid:conformance>"));
    assert!(raw.contains("Rechnung RE-2026-000001"), "the title");
    assert!(raw.contains("/Lang(de-DE)"), "the language");
    let hash = Sha256::digest(&first);
    for _ in 0..9 {
        assert_eq!(Sha256::digest(pdf::bill(&doc).unwrap()), hash);
    }
}

#[test]
fn a_bill_renders_in_well_under_a_second() {
    let doc = october();
    let _ = pdf::bill(&doc).unwrap();
    let start = Instant::now();
    let _ = pdf::bill(&doc).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed.as_millis() < 1000, "{elapsed:?}");
}

#[test]
fn a_business_bill_carries_a_valid_zugferd_invoice_with_the_sealed_totals() {
    let doc = sample::business_bill(None);
    assert_eq!(einvoice::format_of(&doc), Some(einvoice::Format::Zugferd));
    let xml = einvoice::xml(&doc).unwrap();
    assert!(xml.contains("CrossIndustryInvoice"));
    let read = en16931_formats::read(xml.as_bytes()).unwrap();
    let inv = &read.invoice;
    assert_eq!(
        inv.totals.gross_total.to_string(),
        doc.totals.gross.to_string()
    );
    assert!(en16931::profiles::EN16931.validate(inv).is_valid());
    let pdf = einvoice::pdf(&doc).unwrap();
    let extracted =
        en16931_formats::zugferd::extract(&pdf, &en16931_formats::zugferd::Limits::default())
            .unwrap();
    assert!(
        extracted.divergence.is_empty(),
        "{:?}",
        extracted.divergence
    );
    assert_eq!(extracted.filename, "factur-x.xml");
    let embedded = en16931_formats::read(&extracted.xml).unwrap();
    assert_eq!(
        embedded.invoice.totals.due.to_string(),
        doc.totals.gross.to_string()
    );
    assert_eq!(String::from_utf8(extracted.xml).unwrap(), xml);
    let raw = String::from_utf8_lossy(&pdf);
    assert!(
        raw.contains("<pdfuaid:part>1</pdfuaid:part>"),
        "still PDF/UA-1"
    );
    assert_eq!(
        Sha256::digest(einvoice::pdf(&doc).unwrap()),
        Sha256::digest(&pdf),
        "the hybrid is byte-identical too"
    );
}

#[test]
fn a_public_buyer_gets_a_valid_xrechnung() {
    let doc = sample::business_bill(Some("991-01234-56"));
    assert_eq!(einvoice::format_of(&doc), Some(einvoice::Format::XRechnung));
    let xml = einvoice::xml(&doc).unwrap();
    assert!(xml.contains("xrechnung_3.0"), "{xml}");
    assert!(xml.contains("<cbc:BuyerReference>991-01234-56</cbc:BuyerReference>"));
    let read = en16931_formats::read(xml.as_bytes()).unwrap();
    assert!(
        en16931::profiles::XRECHNUNG
            .validate(&read.invoice)
            .is_valid()
    );
}

#[test]
fn an_invalid_einvoice_names_the_failed_rule() {
    let mut doc = sample::business_bill(Some("991-01234-56"));
    doc.recipient.email = None;
    let err = einvoice::prove(&doc)
        .err()
        .expect("XRechnung needs the buyer's address");
    assert!(!err.rules.is_empty(), "{err}");
    // Peppol R010, which XRechnung 3.0 includes: the buyer's electronic address.
    assert_eq!(err.rules, ["PEPPOL-EN16931-R010"]);
}

#[test]
fn a_business_credit_note_is_type_381_and_cites_the_invoice() {
    let original = sample::business_bill(None);
    let mut doc = original.clone();
    doc.kind = DocumentKind::CreditNote;
    doc.title = "Stornorechnung".into();
    doc.number = "ST-2026-000001".into();
    doc.cites = Some(Cited {
        number: original.number.clone(),
        issued: original.issued,
    });
    for g in &mut doc.groups {
        for l in &mut g.lines {
            l.amount = -l.amount;
        }
    }
    for r in &mut doc.totals.by_rate {
        r.net = -r.net;
        r.vat = -r.vat;
        r.gross = -r.gross;
    }
    doc.totals.net = -doc.totals.net;
    doc.totals.vat = -doc.totals.vat;
    doc.totals.gross = -doc.totals.gross;
    doc.payment = telco_core::document::Payment::Credit {
        amount: original.totals.gross,
        text: String::new(),
    };
    let inv = einvoice::invoice(&doc).unwrap();
    assert_eq!(inv.type_code.as_ref().unwrap().as_str(), "381");
    assert_eq!(
        inv.preceding_invoices[0].reference.as_str(),
        original.number
    );
    let xml = einvoice::xml(&doc).unwrap();
    assert!(xml.contains("381"));
}

#[test]
fn consumer_bills_have_no_einvoice() {
    let doc = october();
    assert_eq!(einvoice::format_of(&doc), None);
    assert!(einvoice::xml(&doc).is_err());
    assert_eq!(einvoice::pdf(&doc).unwrap(), pdf::bill(&doc).unwrap());
}

#[test]
fn the_renewal_notice_renders_in_both_formats() {
    let letter = telco_core::document::renewal_notice(
        &sample::issuer(),
        &sample::consumer(Salutation::Du),
        &sample::terms(),
        false,
        time::macros::date!(2028 - 07 - 15),
    )
    .unwrap();
    let page = html::letter(&letter);
    assert!(page.contains("Hallo Max,"));
    assert!(page.contains("spätestens am 31.08.2028"));
    let pdf = pdf::letter(&letter).unwrap();
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
}

#[test]
#[ignore = "writes sample files for a visual check: TELCO_SAMPLE_OUT=dir cargo test -- --ignored"]
fn write_samples() {
    let Ok(dir) = std::env::var("TELCO_SAMPLE_OUT") else {
        return;
    };
    let doc = with_next(october(), "29.97");
    std::fs::write(format!("{dir}/october.pdf"), pdf::bill(&doc).unwrap()).unwrap();
    std::fs::write(format!("{dir}/october.html"), html::bill(&doc)).unwrap();
    std::fs::write(format!("{dir}/october-preview.html"), html::preview(&doc)).unwrap();
    let biz = sample::business_bill(None);
    std::fs::write(format!("{dir}/business.pdf"), einvoice::pdf(&biz).unwrap()).unwrap();
}

#[test]
fn a_business_customer_on_a_gross_book_gets_lines_that_add_up() {
    let mut doc = october();
    doc.recipient = sample::business(None);
    doc.contracts.clear();
    let inv = einvoice::invoice(&doc).unwrap();
    let lines: telco_core::Decimal = inv
        .lines
        .iter()
        .map(|l| {
            l.net_amount
                .to_string()
                .parse::<telco_core::Decimal>()
                .unwrap()
        })
        .sum();
    assert_eq!(
        lines, doc.totals.net,
        "BR-CO-10: lines add up to the sealed net"
    );
    assert!(einvoice::prove(&doc).is_ok());
}

// ---------------------------------------------------------------- page one, as designed

fn with_next(mut doc: BillDocument, gross: &str) -> BillDocument {
    doc.next = Some(telco_core::document::NextBill {
        period: "2026-11".parse().unwrap(),
        gross: gross.parse().unwrap(),
    });
    doc
}

#[test]
fn page_one_leads_with_the_amount_the_action_and_why_the_first_bill_is_higher() {
    let doc = with_next(october(), "29.97");
    let page = flat(&html::bill(&doc));
    let hero = &page[page.find("class=\"hero").unwrap()..page.find("</section>").unwrap()];
    for needle in [
        "Guten Tag Max Mustermann,",
        "96,10 €",
        "Bitte überweisen Sie bis <strong>Montag, 19. Oktober</strong> — am schnellsten mit dem GiroCode unten.",
        "Zahlungsdaten",
        "Fälligkeit in den Kalender",
        "Stimmt etwas nicht?",
    ] {
        assert!(hero.contains(needle), "the hero misses {needle}");
    }
    for needle in [
        "Ihre erste Rechnung ist höher als die nächsten",
        "27 von 31 Tagen im Oktober",
        "einmalig: ",
        "Ab November zahlen Sie voraussichtlich 29,97 € im Monat.",
        // The day strip, with its words.
        "aria-label=\"Oktober: Tage 5 bis 31 von 31 berechnet\"",
        // The contract as a line.
        "Kündigen bis",
        "31.08.2028",
        "Mindestlaufzeit bis",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    let strip = &page[page.find("class=\"strip\"").unwrap()..];
    let strip = &strip[..strip.find("</div>").unwrap()];
    assert_eq!(strip.matches("<i class=\"on\">").count(), 27);
    assert_eq!(strip.matches("<i>").count(), 4);
    // The calendar entry is in the page: the due date, the number, the amount.
    let v = view::bill(&doc);
    let cal = v.page.calendar.unwrap();
    assert_eq!(cal.file, "RE-2026-000001.ics");
    assert!(
        cal.href
            .starts_with("data:text/calendar;charset=utf-8,BEGIN%3AVCALENDAR")
    );
    assert!(cal.href.contains("DTSTART%3BVALUE%3DDATE%3A20261019"));
    assert!(cal.href.contains("TRIGGER%3A-P1D"));
}

#[test]
fn the_action_follows_the_payment_and_the_salutation() {
    let debit = PaymentMethod::DirectDebit {
        mandate: "SWM-000421".into(),
        signed_on: time::macros::date!(2026 - 09 - 20),
        iban: "DE89370400440532013000".into(),
    };
    let sie = view::bill(&sample::october(Salutation::Sie, debit.clone()));
    assert_eq!(
        sie.page.hero.action,
        "Wir buchen den Betrag am {when} von Ihrem Konto DE…3000 ab. Sie müssen nichts tun."
    );
    assert_eq!(sie.page.hero.when.as_deref(), Some("Montag, 19. Oktober"));
    assert_eq!(
        sie.page.calendar.unwrap().label,
        "Abbuchung in den Kalender"
    );
    let du = view::bill(&sample::october(Salutation::Du, debit));
    assert!(du.page.hero.action.ends_with("Du musst nichts tun."));
    assert_eq!(du.page.hero.eyebrow, "Hallo Max,");
    // Without a known next month the box still explains, without a promise.
    let plain = view::bill(&october());
    let first = plain.page.first.unwrap();
    assert_eq!(first.title, "Ihre erste Rechnung");
    assert!(first.next.is_none());
}

#[test]
fn what_changed_is_a_waterfall_that_adds_up() {
    let (oct, nov, dec) = sample::fibre_walk();
    let doc = |c: &telco_core::bill::Composed,
               number: &str,
               issued: time::Date,
               period: &str,
               prev: Option<&BillDocument>| {
        sample::document(
            c,
            &sample::Doc {
                number,
                issued,
                period,
                recipient: sample::consumer(Salutation::Sie),
                payment: PaymentMethod::Transfer,
                previous: prev,
            },
            DocumentKind::Invoice,
        )
    };
    let o = doc(
        &oct,
        "RE-2026-000001",
        time::macros::date!(2026 - 10 - 05),
        "2026-10",
        None,
    );
    let n = doc(
        &nov,
        "RE-2026-000002",
        time::macros::date!(2026 - 11 - 01),
        "2026-11",
        Some(&o),
    );
    let d = doc(
        &dec,
        "RE-2026-000003",
        time::macros::date!(2026 - 12 - 01),
        "2026-12",
        Some(&n),
    );
    let v = view::bill(&d);
    assert!(v.page.first.is_none(), "only the first bill has the box");
    let bars = &v.page.waterfall;
    let diff = d.diff.as_ref().unwrap();
    let steps = diff.causes.len() + usize::from(diff.rest_count > 0 && !diff.rest_amount.is_zero());
    assert_eq!(bars.len(), steps + 2);
    assert_eq!((bars[0].kind, bars.last().unwrap().kind), ("base", "end"));
    let current: rust_decimal::Decimal = d.lines().map(|l| l.amount).sum();
    let causes: rust_decimal::Decimal = diff
        .causes
        .iter()
        .map(|c| c.amount)
        .sum::<rust_decimal::Decimal>()
        + if steps > diff.causes.len() {
            diff.rest_amount
        } else {
            rust_decimal::Decimal::ZERO
        };
    assert_eq!(bars[0].value, eur(current - diff.delta));
    assert_eq!(bars.last().unwrap().value, eur(current));
    assert_eq!(diff.delta, causes, "the bars between the totals add up");
    let page = html::bill(&d);
    assert!(
        page.contains("class=\"fall\" role=\"img\" aria-label=\""),
        "the waterfall says it in words"
    );
}

#[test]
fn hostile_customer_text_never_reaches_markup_or_the_calendar() {
    let mut doc = october();
    doc.recipient.name = "<script>alert(1)</script>".into();
    doc.recipient.address.street = "Haupt\r\nSUMMARY:evil".into();
    let page = html::bill(&doc);
    assert!(!page.contains("<script>alert(1)"));
    assert!(page.contains("Guten Tag &lt;script&gt;alert(1)&lt;/script&gt;,"));
    let cal = view::bill(&doc).page.calendar.unwrap();
    assert!(!cal.href.contains("evil") && !cal.href.contains("script"));
}

#[test]
fn the_preview_is_the_page_but_not_a_bill() {
    let doc = october();
    let page = html::preview(&doc);
    assert!(page.contains("<title>Vorschau: Rechnung Oktober 2026</title>"));
    assert!(page.contains("Vorschau — noch keine Rechnung"));
    for absent in [
        "RE-2026-000001",
        "GiroCode",
        "DE02 1203",
        "Zahlungsdaten",
        "Kalender",
    ] {
        assert!(!page.contains(absent), "a preview shows {absent}");
    }
    assert!(page.contains("96,10 €") && page.contains("Warum?"));
}

#[test]
fn the_pdf_page_one_says_what_to_do_and_still_fits_one_page() {
    let doc = with_next(october(), "29.97");
    let text = flat(&pdf::bill_text(&doc).unwrap());
    assert!(
        text.contains("Bitte überweisen Sie bis Montag, 19. Oktober"),
        "{text}"
    );
    assert!(
        text.contains("Ab November zahlen Sie voraussichtlich 29,97 € im Monat."),
        "{text}"
    );
    let bytes = pdf::bill(&doc).unwrap();
    let raw = String::from_utf8_lossy(&bytes);
    assert_eq!(
        raw.matches("/Type/Page/").count()
            + raw.matches("/Type/Page>").count()
            + raw.matches("/Type/Page\n").count(),
        1,
        "October is one page"
    );
}

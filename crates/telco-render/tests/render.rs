//! The letters and the call itemisation, as HTML and PDF.

#[path = "../../telco-core/tests/common/mod.rs"]
mod common;

use common::sample;
use telco_core::contract::Salutation;
use telco_core::document::{Letter, renewal_notice};
use telco_render::pdf::ItemisedCall;
use telco_render::{html, pdf, view};
use time::macros::date;

fn notice(you: Salutation) -> Letter {
    renewal_notice(
        &sample::operator(),
        &sample::consumer(you),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .unwrap()
}

/// Text without the line breaks a page layout adds.
fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_html_letter_carries_the_sender_the_dates_and_one_heading() {
    let page = html::letter(&notice(Salutation::Sie));
    assert!(page.starts_with("<!DOCTYPE html><html lang=\"de\">"));
    assert_eq!(page.matches("<h1").count(), 1);
    for needle in [
        "Stadtwerke Musterstadt GmbH",
        "Am Werk 1, 12345 Musterstadt",
        "0800 1234567",
        "service@stadtwerke.example",
        "www.stadtwerke.example",
        "Guten Tag Max Mustermann,",
        "spätestens am 31.08.2028",
        "Musterstadt, 15.07.2028",
    ] {
        assert!(page.contains(needle), "missing {needle}");
    }
    assert!(html::letter(&notice(Salutation::Du)).contains("Hallo Max,"));
}

#[test]
fn the_pdf_shows_what_the_html_shows() {
    let letter = notice(Salutation::Sie);
    let v = view::letter(&letter);
    // A line may break inside a word or an address, with or without a hyphen.
    let bare = |s: &str| s.replace(|c: char| c.is_whitespace() || c == '-', "");
    let text = bare(&pdf::letter_text(&letter).unwrap());
    let mut expected = vec![
        v.subject,
        v.greeting,
        v.opening,
        v.date,
        v.closing,
        v.operator.name,
        v.operator.address,
        v.recipient.name,
    ];
    expected.extend(v.paragraphs);
    expected.extend(v.facts.into_iter().map(|(_, value)| value));
    expected.extend(v.operator.contact.into_iter().map(|(_, value)| value));
    expected.extend(v.operator.legal);
    expected.extend(v.recipient.lines);
    for s in expected {
        assert!(text.contains(&bare(&s)), "the PDF lacks „{s}“: {text}");
    }
}

#[test]
fn customer_text_is_printed_never_run() {
    let mut letter = notice(Salutation::Sie);
    letter.recipient.name = "<script>alert(1)</script> #read(\"/etc/passwd\") ]) #panic()".into();
    let page = html::letter(&letter);
    assert!(!page.contains("<script>alert(1)"));
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    // The PDF typesets the same string as text; nothing is evaluated.
    let text = pdf::letter_text(&letter).unwrap();
    assert!(flat(&text).contains("<script>alert(1)</script>"), "{text}");
}

#[test]
fn every_pdf_is_ua_and_a3_and_byte_identical() {
    let calls = [ItemisedCall {
        answered_at: "05.10.2026 14:03".into(),
        destination: "0171 23456xx".into(),
        seconds: 61,
        billed_units: 120,
        amount: "0.38".into(),
        lines: vec![0],
    }];
    let render = || {
        [
            pdf::letter(&notice(Salutation::Sie)).unwrap(),
            pdf::itemisation("UE-2026-000001", date!(2026 - 11 - 01), "gross", &calls).unwrap(),
        ]
    };
    let first = render();
    for bytes in &first {
        let raw = String::from_utf8_lossy(bytes);
        assert!(raw.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
        assert!(raw.contains("<pdfaid:part>3</pdfaid:part>"), "PDF/A-3");
        assert!(raw.contains("<pdfaid:conformance>B</pdfaid:conformance>"));
        assert!(raw.contains("/Lang(de-DE)"), "the language");
    }
    assert_eq!(first, render());
}

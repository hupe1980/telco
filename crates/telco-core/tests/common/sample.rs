//! Sample documents: the M3 fibre walk as the customer receives it, and a business bill.

use std::collections::BTreeMap;

use telco_core::PriceBook;
use telco_core::bill::{
    BillInput as ComposeInput, Composed, PlanSlice, SubscriptionInput, compose,
};
use telco_core::contract::{Salutation, Terms};
use telco_core::document::{
    Address, BillDocument, BillInput, DocumentKind, Issuer, PaymentMethod, Recipient, TaxId, bill,
};
use time::{Date, macros::date};

pub fn issuer() -> Issuer {
    Issuer {
        name: "Stadtwerke Musterstadt GmbH".into(),
        address: Address::de("Am Werk 1", "12345", "Musterstadt"),
        phone: "0800 1234567".into(),
        email: "service@stadtwerke.example".into(),
        web: "www.stadtwerke.example".into(),
        tax_id: TaxId::VatId("DE123456789".into()),
        agent: None,
        iban: "DE02120300000000202051".into(),
        bic: "BYLADEM1001".into(),
        creditor_id: Some("DE98ZZZ09999999999".into()),
        register: Some("Amtsgericht Musterstadt HRB 1234 · Geschäftsführung: Erika Muster".into()),
        accent: Some("#0a5c8a".into()),
    }
}

pub fn consumer(salutation: Salutation) -> Recipient {
    Recipient {
        name: "Max Mustermann".into(),
        address: Address::de("Hauptstraße 5", "12345", "Musterstadt"),
        consumer: true,
        salutation,
        customer_number: "KD-000001".into(),
        vat_id: None,
        buyer_reference: None,
        email: None,
    }
}

pub fn business(buyer_reference: Option<&str>) -> Recipient {
    Recipient {
        name: "Musterbau GmbH".into(),
        address: Address::de("Industriestraße 9", "12345", "Musterstadt"),
        consumer: false,
        salutation: Salutation::Sie,
        customer_number: "KD-000002".into(),
        vat_id: Some("DE987654321".into()),
        buyer_reference: buyer_reference.map(str::to_owned),
        email: Some("rechnung@musterbau.example".into()),
    }
}

pub fn terms() -> Terms {
    Terms {
        consumer: true,
        start: date!(2026 - 10 - 01),
        initial_months: 24,
        notice_months: 1,
        renews: true,
    }
}

fn slice(plan: &str, version: &str, from: Date, to: Option<Date>) -> PlanSlice {
    PlanSlice {
        plan: plan.into(),
        book_version: version.into(),
        from,
        to,
    }
}

fn composed(
    book: &PriceBook,
    period: &str,
    s: &SubscriptionInput,
    billed: &[telco_core::bill::BillCharge],
) -> Composed {
    let books = |v: &str| (v == book.version()).then_some(book);
    compose(
        &books,
        &ComposeInput {
            period: period.parse().unwrap(),
            subscriptions: std::slice::from_ref(s),
            usage: &[],
            billed_previous: billed,
        },
    )
    .unwrap()
}

pub fn products() -> BTreeMap<String, String> {
    BTreeMap::from([("s1".to_owned(), "Glasfaser-Anschluss".to_owned())])
}

pub struct Doc<'a> {
    pub number: &'a str,
    pub issued: Date,
    pub period: &'a str,
    pub recipient: Recipient,
    pub payment: PaymentMethod,
    pub previous: Option<&'a BillDocument>,
}

pub fn document(c: &Composed, d: &Doc<'_>, kind: DocumentKind) -> BillDocument {
    let issuer = issuer();
    bill(&BillInput {
        kind,
        number: d.number,
        issued: d.issued,
        cites: None,
        issuer: &issuer,
        recipient: &d.recipient,
        payment: &d.payment,
        payment_terms_days: 14,
        charges: &c.charges,
        totals: &c.totals,
        products: &products(),
        contracts: &[terms()],
        previous: d.previous,
        period: d.period.parse().unwrap(),
        next: None,
    })
    .unwrap()
}

/// October and November of the US1 fibre customer, and December after the plan change
/// on 16 November: (October, November, December) composed.
pub fn fibre_walk() -> (Composed, Composed, Composed) {
    let book = super::book("example-fibre");
    let v = book.version().to_owned();
    let before = SubscriptionInput {
        id: "s1".into(),
        active_from: Some(date!(2026 - 10 - 05)),
        ends_on: None,
        slices: vec![slice("glasfaser-1000", &v, date!(2026 - 10 - 05), None)],
    };
    let oct = composed(&book, "2026-10", &before, &[]);
    let nov = composed(&book, "2026-11", &before, &oct.charges);
    let after = SubscriptionInput {
        slices: vec![
            slice(
                "glasfaser-1000",
                &v,
                date!(2026 - 10 - 05),
                Some(date!(2026 - 11 - 16)),
            ),
            slice("glasfaser-2000", &v, date!(2026 - 11 - 16), None),
        ],
        ..before
    };
    let dec = composed(&book, "2026-12", &after, &nov.charges);
    (oct, nov, dec)
}

/// The October bill as sent: transfer payer, „Sie".
pub fn october(salutation: Salutation, payment: PaymentMethod) -> BillDocument {
    let (oct, _, _) = fibre_walk();
    document(
        &oct,
        &Doc {
            number: "RE-2026-000001",
            issued: date!(2026 - 10 - 05),
            period: "2026-10",
            recipient: consumer(salutation),
            payment,
            previous: None,
        },
        DocumentKind::Invoice,
    )
}

/// A business bill on the net book, for one month of business fibre.
pub fn business_bill(buyer_reference: Option<&str>) -> BillDocument {
    let book = super::book("example-business");
    let s = SubscriptionInput {
        id: "s1".into(),
        active_from: Some(date!(2026 - 11 - 01)),
        ends_on: None,
        slices: vec![slice(
            "business-fibre",
            book.version(),
            date!(2026 - 11 - 01),
            None,
        )],
    };
    let c = composed(&book, "2026-11", &s, &[]);
    let issuer = issuer();
    bill(&BillInput {
        kind: DocumentKind::Invoice,
        number: "RE-2026-000003",
        issued: date!(2026 - 11 - 01),
        cites: None,
        issuer: &issuer,
        recipient: &business(buyer_reference),
        payment: &PaymentMethod::Transfer,
        payment_terms_days: 30,
        charges: &c.charges,
        totals: &c.totals,
        products: &BTreeMap::from([("s1".to_owned(), "Business-Glasfaser".to_owned())]),
        contracts: &[],
        previous: None,
        period: "2026-11".parse().unwrap(),
        next: None,
    })
    .unwrap()
}

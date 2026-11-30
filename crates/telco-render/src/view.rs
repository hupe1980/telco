//! The print view: every string a renderer shows, formatted once.
//!
//! HTML and PDF both render this view, so they cannot disagree on a single character.
//! Renderers place strings; they never format a number or compute a date.

use serde::Serialize;
use telco_core::Prices;
use telco_core::document::{
    BillDocument, ContractBlock, Issuer, Letter, Payment, Recipient, percent,
};
use telco_core::money::eur;
use telco_core::period::german;

/// One printed line item.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// What.
    pub label: String,
    /// When: `05.10.2026 – 31.10.2026`.
    pub period: String,
    /// `19 %`.
    pub rate: String,
    /// `96,10 €`.
    pub amount: String,
    /// „Warum?".
    pub why: String,
    /// The billed days, for a line within part of one month.
    pub strip: Option<crate::page::Strip>,
}

/// The lines of one subscription.
#[derive(Debug, Clone, Serialize)]
pub struct GroupView {
    /// The product.
    pub product: String,
    /// The rows.
    pub rows: Vec<Row>,
}

/// The payment section.
#[derive(Debug, Clone, Serialize)]
pub struct PaymentView {
    /// The heading.
    pub title: String,
    /// The sentence.
    pub text: String,
    /// Label and value pairs (IBAN, BIC, reference, due date; or mandate, creditor id).
    pub facts: Vec<(String, String)>,
    /// The GiroCode payload, for transfers.
    pub girocode: Option<String>,
    /// What the GiroCode says, for screen readers.
    pub girocode_alt: Option<String>,
}

/// The sender block and footer.
#[derive(Debug, Clone, Serialize)]
pub struct IssuerView {
    /// Name.
    pub name: String,
    /// One line: street, postcode and city.
    pub address: String,
    /// Contact lines: phone, email, web.
    pub contact: Vec<(String, String)>,
    /// Footer lines: tax id, register, agent for service.
    pub legal: Vec<String>,
    /// Brand colour, validated `#rrggbb`.
    pub accent: String,
}

/// The recipient block.
#[derive(Debug, Clone, Serialize)]
pub struct RecipientView {
    /// Name.
    pub name: String,
    /// Address lines.
    pub lines: Vec<String>,
}

/// Everything a bill shows.
#[derive(Debug, Clone, Serialize)]
pub struct PrintView {
    /// „Rechnung RE-2026-000001", the document title.
    pub title: String,
    /// The headline.
    pub headline: String,
    /// The number.
    pub number: String,
    /// Sender.
    pub issuer: IssuerView,
    /// Recipient.
    pub recipient: RecipientView,
    /// Number, date, customer number, service period, cited bill.
    pub meta: Vec<(String, String)>,
    /// „Gesamtbetrag 96,10 €".
    pub lead: String,
    /// What changed.
    pub diff: Option<String>,
    /// Line items.
    pub groups: Vec<GroupView>,
    /// VAT rows.
    pub totals: Vec<(String, String)>,
    /// „Rechnungsbetrag", or „Betrag zu Ihren Gunsten" when negative.
    pub gross_label: String,
    /// The amount.
    pub gross: String,
    /// TK-TransparenzV § 4 blocks.
    pub contracts: Vec<Vec<String>>,
    /// Closing measured and agreed data volumes with their feed coverage.
    pub data_volumes: Vec<(String, String)>,
    /// How to pay.
    pub payment: Option<PaymentView>,
    /// The right to object.
    pub objection: String,
    /// The heading of the contract block.
    pub contract_title: String,
    /// Page one: hero, first-bill box, next bill, waterfall, contract line, calendar.
    pub page: crate::page::Page,
}

/// The accent colour, or the default, never anything but `#rrggbb`.
fn accent(issuer: &Issuer) -> String {
    issuer
        .accent
        .as_deref()
        .filter(|a| {
            a.len() == 7 && a.starts_with('#') && a[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .unwrap_or("#0a5c8a")
        .to_owned()
}

/// The sender as printed.
pub fn issuer(i: &Issuer) -> IssuerView {
    let (tax_label, tax) = i.tax_id.printed();
    let mut legal = vec![format!("{tax_label} {tax}")];
    if let Some(r) = &i.register {
        legal.push(r.clone());
    }
    if let Some(a) = &i.agent {
        legal.push(format!(
            "Zustellungsbevollmächtigter: {}, {}",
            a.name,
            a.address.lines().join(", ")
        ));
    }
    IssuerView {
        name: i.name.clone(),
        address: i.address.lines().join(", "),
        contact: vec![
            ("Telefon".to_owned(), i.phone.clone()),
            ("E-Mail".to_owned(), i.email.clone()),
            ("Web".to_owned(), i.web.clone()),
        ],
        legal,
        accent: accent(i),
    }
}

fn recipient(r: &Recipient) -> RecipientView {
    RecipientView {
        name: r.name.clone(),
        lines: r.address.lines(),
    }
}

fn bill_meta(doc: &BillDocument) -> Vec<(String, String)> {
    let mut meta = vec![
        (format!("{}snummer", doc.title), doc.number.clone()),
        ("Datum".to_owned(), german(doc.issued)),
        (
            "Kundennummer".to_owned(),
            doc.recipient.customer_number.clone(),
        ),
    ];
    if let (Some(from), Some(to)) = (doc.service_from, doc.service_to) {
        meta.push((
            "Leistungszeitraum".to_owned(),
            format!("{} – {}", german(from), german(to)),
        ));
    }
    if let Some(c) = &doc.cites {
        meta.push((
            "Storniert".to_owned(),
            format!("Rechnung {} vom {}", c.number, german(c.issued)),
        ));
    }
    if let Some(v) = &doc.recipient.vat_id {
        meta.push(("Ihre USt-IdNr.".to_owned(), v.clone()));
    }
    if let Some(b) = &doc.recipient.buyer_reference {
        meta.push(("Leitweg-ID".to_owned(), b.clone()));
    }
    meta
}

fn data_volumes(doc: &BillDocument) -> Vec<(String, String)> {
    doc.data_volumes
        .iter()
        .map(|volume| {
            let coverage = match volume.coverage_through {
                Some(day) if day >= volume.to => "Alle Nutzungstage bestätigt.".to_owned(),
                Some(day) => format!(
                    "Datenstand bis {} bestätigt. Weitere Meldungen ausstehend.",
                    german(day)
                ),
                None => "Datenstand bei Rechnungsstellung noch nicht bestätigt.".to_owned(),
            };
            (
                format!(
                    "{} · {} – {}",
                    volume.label,
                    german(volume.from),
                    german(volume.to)
                ),
                format!(
                    "{} von {} Byte verbraucht (Anschluss {}). {coverage}",
                    volume.used_bytes, volume.agreed_bytes, volume.subscription
                ),
            )
        })
        .collect()
}

/// The print view of a bill.
pub fn bill(doc: &BillDocument) -> PrintView {
    let you = doc.recipient.salutation;
    let meta = bill_meta(doc);
    let groups = doc
        .groups
        .iter()
        .map(|g| GroupView {
            product: g.product.clone(),
            rows: g
                .lines
                .iter()
                .map(|l| Row {
                    label: l.label.clone(),
                    period: if l.from == l.to {
                        german(l.from)
                    } else {
                        format!("{} – {}", german(l.from), german(l.to))
                    },
                    rate: percent(l.rate),
                    amount: eur(l.amount),
                    why: l.why.clone(),
                    strip: crate::page::strip(l),
                })
                .collect(),
        })
        .collect();
    let mut totals = Vec::new();
    for r in &doc.totals.by_rate {
        let rate = percent(r.rate);
        totals.push((format!("Nettobetrag {rate}"), eur(r.net)));
        let vat = if doc.totals.prices == Prices::Gross {
            format!("enthaltene Umsatzsteuer {rate}")
        } else {
            format!("Umsatzsteuer {rate}")
        };
        totals.push((vat, eur(r.vat)));
    }
    let gross_label = if doc.totals.gross.is_sign_negative() {
        you.pick("Betrag zu Ihren Gunsten", "Betrag zu deinen Gunsten")
            .to_owned()
    } else {
        "Rechnungsbetrag".to_owned()
    };
    PrintView {
        title: format!("{} {}", doc.title, doc.number),
        headline: doc.headline.clone(),
        number: doc.number.clone(),
        issuer: issuer(&doc.issuer),
        recipient: recipient(&doc.recipient),
        meta,
        lead: format!("{gross_label}: {}", eur(doc.totals.gross)),
        diff: doc.diff.as_ref().map(|d| d.text.clone()),
        groups,
        totals,
        gross: eur(doc.totals.gross),
        gross_label,
        contracts: doc
            .contracts
            .iter()
            .map(|c: &ContractBlock| c.lines.clone())
            .collect(),
        data_volumes: data_volumes(doc),
        payment: payment(&doc.payment, you),
        objection: doc.objection.text.clone(),
        contract_title: you.pick("Ihr Vertrag", "Dein Vertrag").to_owned(),
        page: crate::page::page(doc, false),
    }
}

/// The print view of the open month: the bill page, marked „Vorschau", without a
/// number, a payment request or a GiroCode — it is not a bill.
pub fn preview(doc: &BillDocument) -> PrintView {
    let mut v = bill(doc);
    let month = doc
        .service_from
        .map(|d| telco_core::Period::containing(d).german())
        .unwrap_or_default();
    v.title = format!("Vorschau: {} {month}", doc.title);
    v.headline = format!("Vorschau {month}");
    v.number = String::new();
    v.meta
        .retain(|(label, _)| !label.ends_with("snummer") && label != "Datum");
    v.payment = None;
    v.diff = None;
    v.page = crate::page::page(doc, true);
    v
}

fn payment(p: &Payment, you: telco_core::contract::Salutation) -> Option<PaymentView> {
    match p {
        Payment::Transfer {
            amount,
            due,
            holder,
            iban,
            bic,
            reference,
            girocode,
            text: _,
        } => Some(PaymentView {
            title: "Zahlung per Überweisung".to_owned(),
            text: {
                format!(
                    "Bitte {} {} bis zum {}. {} den GiroCode mit {} Banking-App oder {} diese Angaben:",
                    you.pick("überweisen Sie", "überweise"),
                    eur(*amount),
                    german(*due),
                    you.pick("Scannen Sie", "Scanne"),
                    you.pick("Ihrer", "deiner"),
                    you.pick("nutzen Sie", "nutze")
                )
            },
            facts: vec![
                ("Empfänger".to_owned(), holder.clone()),
                ("IBAN".to_owned(), telco_core::document::print_iban(iban)),
                ("BIC".to_owned(), bic.clone()),
                ("Betrag".to_owned(), eur(*amount)),
                ("Verwendungszweck".to_owned(), reference.clone()),
                ("Fällig am".to_owned(), german(*due)),
            ],
            girocode: Some(girocode.clone()),
            girocode_alt: Some(format!(
                "GiroCode: {} an {}, IBAN {}, Verwendungszweck {}. Mit der Banking-App scannen.",
                eur(*amount),
                holder,
                telco_core::document::print_iban(iban),
                reference
            )),
        }),
        Payment::DirectDebit {
            amount,
            on,
            mandate,
            creditor_id,
            iban,
            text,
        } => Some(PaymentView {
            title: "Zahlung per Lastschrift".to_owned(),
            text: text.clone(),
            facts: vec![
                ("Betrag".to_owned(), eur(*amount)),
                ("Abbuchung am".to_owned(), german(*on)),
                (you.pick("Ihr Konto", "Dein Konto").to_owned(), iban.clone()),
                ("Mandatsreferenz".to_owned(), mandate.clone()),
                ("Gläubiger-ID".to_owned(), creditor_id.clone()),
            ],
            girocode: None,
            girocode_alt: None,
        }),
        Payment::Credit { text, .. } => Some(PaymentView {
            title: "Verrechnung".to_owned(),
            text: text.clone(),
            facts: Vec::new(),
            girocode: None,
            girocode_alt: None,
        }),
        Payment::None => None,
    }
}

/// Everything a letter shows.
#[derive(Debug, Clone, Serialize)]
pub struct LetterView {
    /// Document title.
    pub title: String,
    /// Sender.
    pub issuer: IssuerView,
    /// Recipient.
    pub recipient: RecipientView,
    /// „Musterstadt, 15.07.2028".
    pub date: String,
    /// Subject.
    pub subject: String,
    /// Salutation line.
    pub greeting: String,
    /// The next action.
    pub opening: String,
    /// Key dates.
    pub facts: Vec<(String, String)>,
    /// Body.
    pub paragraphs: Vec<String>,
    /// Closing.
    pub closing: String,
}

/// The print view of a letter.
pub fn letter(l: &Letter) -> LetterView {
    let greeting = crate::page::greeting(
        &l.recipient.name,
        l.recipient.consumer,
        l.recipient.salutation,
    );
    LetterView {
        title: l.subject.clone(),
        issuer: issuer(&l.issuer),
        recipient: recipient(&l.recipient),
        date: format!("{}, {}", l.issuer.address.city, german(l.date)),
        subject: l.subject.clone(),
        greeting,
        opening: l.opening.clone(),
        facts: l.facts.clone(),
        paragraphs: l.paragraphs.clone(),
        closing: l.closing.clone(),
    }
}

//! The EN 16931 e-invoice of a business bill.
//!
//! A bill to a public buyer (an account with a Leitweg-ID) is an XRechnung, written as
//! UBL; every other business bill is a ZUGFeRD invoice of profile EN 16931, written as CII
//! and embedded in the PDF. Consumer bills carry none.
//!
//! The invoice states the sealed amounts: lines carry their net amount (for a gross book
//! the net per VAT rate is apportioned to its lines so they add up exactly), and the VAT
//! breakdown and totals are the sealed ones. A credit note is type 381 with positive
//! amounts and names the cancelled invoice (BT-25).

use std::time::{Duration, SystemTime};

use en16931::invoice::{Contact, Party, PaymentInstructions, PostalAddress, PrecedingInvoice};
use en16931::invoice::{DocumentTotals, VatBreakdown};
use en16931::validation::profile::Validated;
use en16931::{
    Date, DocumentReference, En16931, Identifier, Invoice, InvoiceAmount, InvoiceLine, Percentage,
    Quantity, XRechnung,
};
use en16931_formats::Syntax;
use en16931_formats::zugferd::{self, EmbedOptions};
use rust_decimal::Decimal;
use telco_core::Prices;
use telco_core::document::{BillDocument, DocLine, DocumentKind, Payment, TaxId};
use telco_core::money::round_line;

use crate::RenderError;

/// Which e-invoice a bill carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// XRechnung (UBL), for public buyers.
    XRechnung,
    /// ZUGFeRD, profile EN 16931 (CII), embedded in the PDF.
    Zugferd,
}

/// The e-invoice a bill carries, if any: none for consumers, XRechnung with a buyer
/// reference (Leitweg-ID), ZUGFeRD otherwise.
pub fn format_of(doc: &BillDocument) -> Option<Format> {
    if doc.recipient.consumer {
        None
    } else if doc
        .recipient
        .buyer_reference
        .as_deref()
        .is_some_and(|r| !r.trim().is_empty())
    {
        Some(Format::XRechnung)
    } else {
        Some(Format::Zugferd)
    }
}

/// A validated e-invoice.
pub enum Proof {
    /// Validated as XRechnung.
    XRechnung(Box<Validated<XRechnung>>),
    /// Validated as EN 16931.
    En16931(Box<Validated<En16931>>),
}

fn amount(d: Decimal) -> Result<InvoiceAmount, RenderError> {
    InvoiceAmount::parse(&round_line(d).to_string())
        .map_err(|e| RenderError::new(format!("amount {d}: {e}")))
}

fn date(d: time::Date) -> Result<Date, RenderError> {
    Date::new(d.year(), u8::from(d.month()), d.day())
        .map_err(|e| RenderError::new(format!("date {d}: {e}")))
}

fn address(a: &telco_core::document::Address) -> Result<PostalAddress, RenderError> {
    PostalAddress::new(&a.street, &a.city, &a.postcode, &a.country)
        .map_err(|e| RenderError::new(format!("address: {e}")))
}

fn email(e: &str) -> Result<Identifier, RenderError> {
    Identifier::eas(e, "EM").map_err(|e| RenderError::new(format!("electronic address: {e}")))
}

/// Net amount per line: for a net book the line amount; for a gross book the rate's net
/// total apportioned by largest remainder, so the lines add up to the sealed net.
fn line_nets(doc: &BillDocument, lines: &[&DocLine]) -> Vec<Decimal> {
    if doc.totals.prices == Prices::Net {
        return lines.iter().map(|l| l.amount).collect();
    }
    let mut nets = vec![Decimal::ZERO; lines.len()];
    for rate in &doc.totals.by_rate {
        let idx: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].rate == rate.rate)
            .collect();
        let mut sum = Decimal::ZERO;
        for &i in &idx {
            let share = if rate.gross.is_zero() {
                lines[i].amount / (Decimal::ONE + rate.rate / Decimal::ONE_HUNDRED)
            } else {
                lines[i].amount * rate.net / rate.gross
            };
            nets[i] = round_line(share);
            sum += nets[i];
        }
        // The residual cent goes to the largest line, so Σ lines = the rate's net.
        let residual = rate.net - sum;
        if let Some(&i) = idx
            .iter()
            .max_by_key(|&&i| (lines[i].amount.abs(), usize::MAX - i))
        {
            nets[i] += residual;
        }
    }
    nets
}

fn parties(doc: &BillDocument) -> Result<(Party, Party), RenderError> {
    let issuer = &doc.issuer;
    let mut seller = Party::new(&issuer.name, address(&issuer.address)?)
        .with_electronic_address(email(&issuer.email)?)
        .with_contact(Contact::new(&issuer.name, &issuer.phone, &issuer.email));
    match &issuer.tax_id {
        TaxId::VatId(v) => seller = seller.with_vat_identifier(v),
        TaxId::TaxNumber(n) => seller.tax_registration = Some(n.clone()),
    }
    let r = &doc.recipient;
    let mut buyer = Party::new(&r.name, address(&r.address)?);
    if let Some(v) = &r.vat_id {
        buyer = buyer.with_vat_identifier(v);
    }
    if let Some(e) = &r.email {
        buyer = buyer.with_electronic_address(email(e)?);
    }
    Ok((seller, buyer))
}

fn payment(doc: &BillDocument) -> (PaymentInstructions, Option<time::Date>) {
    match &doc.payment {
        Payment::Transfer {
            iban,
            bic,
            reference,
            due,
            ..
        } => {
            let mut p = PaymentInstructions::sepa_credit_transfer(iban, Some(bic));
            p.remittance_information = Some(reference.clone());
            (p, Some(*due))
        }
        // BR-DE-31 wants the debited account (BT-91); the bill holds it masked, as printed.
        Payment::DirectDebit {
            mandate,
            creditor_id,
            iban,
            on,
            ..
        } => (
            PaymentInstructions::sepa_direct_debit(mandate, creditor_id, iban),
            Some(*on),
        ),
        Payment::Credit { .. } | Payment::None => (
            PaymentInstructions {
                means_code: Some("1".into()),
                means_text: Some("Verrechnung mit dem Kundenkonto".to_owned()),
                ..PaymentInstructions::default()
            },
            None,
        ),
    }
}

fn invoice_lines(
    doc: &BillDocument,
    sign: Decimal,
) -> Result<(Vec<InvoiceLine>, Decimal), RenderError> {
    let mut out = Vec::new();
    let lines: Vec<&DocLine> = doc.lines().collect();
    let nets = line_nets(doc, &lines);
    let mut line_total = Decimal::ZERO;
    for (n, (line, net)) in lines.iter().zip(&nets).enumerate() {
        let net = *net * sign;
        line_total += net;
        // BR-27: the item price is never negative; a negative line has quantity −1.
        let qty = if net.is_sign_negative() {
            Decimal::NEGATIVE_ONE
        } else {
            Decimal::ONE
        };
        let category = if line.rate.is_zero() { "Z" } else { "S" };
        let mut l = InvoiceLine::new(
            (n + 1).to_string(),
            &line.label,
            Quantity::new(qty),
            "C62",
            amount(net)?,
            category,
            Some(Percentage::new(line.rate)),
        )
        .with_period(en16931::invoice::Period {
            start: Some(date(line.from)?),
            end: Some(date(line.to)?),
        });
        if !line.why.is_empty() {
            l = l.with_note(&line.why);
        }
        out.push(l);
    }
    Ok((out, line_total))
}

/// The EN 16931 model of a business bill.
pub fn invoice(doc: &BillDocument) -> Result<Invoice, RenderError> {
    let format =
        format_of(doc).ok_or_else(|| RenderError::new("a consumer bill has no e-invoice"))?;
    // A credit note states positive amounts; the type code carries the direction.
    let sign = if doc.kind == DocumentKind::CreditNote {
        Decimal::NEGATIVE_ONE
    } else {
        Decimal::ONE
    };
    let profile = match format {
        Format::XRechnung => &en16931::profiles::XRECHNUNG,
        Format::Zugferd => &en16931::profiles::EN16931,
    };
    let type_code = if doc.kind == DocumentKind::CreditNote {
        "381"
    } else {
        "380"
    };
    let (seller, buyer) = parties(doc)?;
    let r = &doc.recipient;
    // The profile sets BT-24 and, for XRechnung, the PEPPOL business process (BT-23).
    let mut b = Invoice::builder(profile, &doc.number, date(doc.issued)?, type_code, "EUR")
        .seller(seller)
        .buyer(buyer)
        .buyer_reference(
            r.buyer_reference
                .clone()
                .unwrap_or_else(|| r.customer_number.clone()),
        );
    if let (Some(from), Some(to)) = (doc.service_from, doc.service_to) {
        b = b.invoicing_period(en16931::invoice::Period {
            start: Some(date(from)?),
            end: Some(date(to)?),
        });
    }
    let (payment, due) = payment(doc);
    b = b.payment(payment);
    if let Some(due) = due {
        b = b.due_date(date(due)?);
    } else {
        b = b.payment_terms("Der Betrag wird dem Kundenkonto gutgeschrieben.");
    }
    if doc.kind == DocumentKind::CreditNote {
        b = b.credit_note();
    }
    let (lines, line_total) = invoice_lines(doc, sign)?;
    for l in lines {
        b = b.line(l);
    }
    for r in &doc.totals.by_rate {
        b = b.vat_breakdown(VatBreakdown {
            taxable_amount: amount(r.net * sign)?,
            tax_amount: amount(r.vat * sign)?,
            category: if r.rate.is_zero() { "Z" } else { "S" }.into(),
            rate: Some(Percentage::new(r.rate)),
            exemption_reason: None,
            exemption_reason_code: None,
        });
    }
    let gross = doc.totals.gross * sign;
    b = b.totals(DocumentTotals {
        line_total: amount(line_total)?,
        allowance_total: None,
        charge_total: None,
        taxable_total: amount(doc.totals.net * sign)?,
        vat_total: Some(amount(doc.totals.vat * sign)?),
        vat_total_accounting: None,
        gross_total: amount(gross)?,
        paid: None,
        rounding: None,
        due: amount(gross)?,
    });
    let mut inv = b.build();
    if let Some(c) = &doc.cites {
        inv.preceding_invoices = vec![PrecedingInvoice {
            reference: DocumentReference::new(&c.number),
            issue_date: Some(date(c.issued)?),
        }];
    }
    Ok(inv)
}

fn rejected(r: &en16931::validation::profile::Rejected) -> RenderError {
    let mut rules: Vec<String> = r.report().fatal().map(|f| f.rule.clone()).collect();
    rules.sort();
    rules.dedup();
    RenderError {
        message: format!("the e-invoice does not validate: {r}"),
        rules,
    }
}

/// Builds and validates the e-invoice. The error names the failed rules.
pub fn prove(doc: &BillDocument) -> Result<Proof, RenderError> {
    let inv = invoice(doc)?;
    match format_of(doc) {
        Some(Format::XRechnung) => Validated::<XRechnung>::new(inv)
            .map(|p| Proof::XRechnung(Box::new(p)))
            .map_err(|r| rejected(&r)),
        _ => Validated::<En16931>::new(inv)
            .map(|p| Proof::En16931(Box::new(p)))
            .map_err(|r| rejected(&r)),
    }
}

/// The e-invoice as XML: UBL for XRechnung, CII for ZUGFeRD.
pub fn xml(doc: &BillDocument) -> Result<String, RenderError> {
    Ok(match prove(doc)? {
        Proof::XRechnung(p) => en16931_formats::write(&*p, Syntax::Ubl).xml,
        Proof::En16931(p) => en16931_formats::write(&*p, Syntax::Cii).xml,
    })
}

/// The bill's PDF; for a business bill with the e-invoice embedded (ZUGFeRD), as an
/// incremental update that keeps the tagged PDF/UA-1 and PDF/A-3b document intact.
pub fn pdf(doc: &BillDocument) -> Result<Vec<u8>, RenderError> {
    pdf_with_portal(doc, None)
}

/// Include the operator's signed-in invoice URL as a tagged link and printable QR code.
pub fn pdf_with_portal(doc: &BillDocument, portal: Option<&str>) -> Result<Vec<u8>, RenderError> {
    let pdf = crate::pdf::bill_with_portal(doc, portal)?;
    if format_of(doc).is_none() {
        return Ok(pdf);
    }
    let options = EmbedOptions {
        modified: Some(midnight(doc.issued)),
        ..EmbedOptions::default()
    };
    let embedded = match prove(doc)? {
        Proof::XRechnung(p) => zugferd::embed(&pdf, &*p, &options),
        Proof::En16931(p) => zugferd::embed(&pdf, &*p, &options),
    };
    embedded.map_err(|e| RenderError::new(format!("embedding the e-invoice failed: {e}")))
}

fn midnight(d: time::Date) -> SystemTime {
    let secs = d.midnight().assume_utc().unix_timestamp();
    SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).unwrap_or(0))
}

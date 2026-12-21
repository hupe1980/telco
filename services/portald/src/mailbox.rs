//! Assemble issued documents from the account-bound owner projections, with an action for this exact version.
use serde::Serialize;
use serde_json::Value;
use telco_core::period::{Period, parse_date};
use telco_service::problem::Problem;
use uuid::Uuid;

use super::{PREFIX, unavailable};
#[derive(Serialize)]
pub(super) struct Document<'a> {
    #[serde(rename = "ref")]
    reference: String,
    kind: &'a str,
    data: &'a Value,
    issued: &'a str,
    title: String,
    sender: &'a str,
    read_path: String,
}
fn entries<'a>(data: &'a Value, key: &str) -> Result<&'a [Value], Problem> {
    data[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(unavailable)
}
fn field<'a>(data: &'a Value, key: &str) -> Result<&'a str, Problem> {
    data[key].as_str().ok_or_else(unavailable)
}
fn document<'a>(
    data: &'a Value,
    kind: &'a str,
    issued: &'a str,
    title: String,
    sender: &'a str,
    version: &str,
) -> Result<Document<'a>, Problem> {
    let id = field(data, "id")?
        .parse::<Uuid>()
        .map_err(|_| unavailable())?;
    let reference = format!("{kind}:{id}");
    let read_path = format!("{PREFIX}/mailbox/{reference}/read{version}");
    Ok(Document {
        reference,
        kind,
        data,
        issued,
        title,
        sender,
        read_path,
    })
}

/// The month names it: its number stands on no invoice the customer gets.
fn month_title(bill: &Value) -> Result<String, Problem> {
    let first = parse_date(field(bill, "period")?).map_err(|_| unavailable())?;
    let word = match field(bill, "kind")? {
        "final" => "Schlussabrechnung",
        _ => "Abrechnung",
    };
    Ok(format!("{word} {}", Period::containing(first).german()))
}

fn billing_documents(b: &Value) -> Result<Vec<Document<'_>>, Problem> {
    let mut result = Vec::new();
    for d in entries(b, "bills")? {
        result.push(document(
            d,
            "bill",
            field(d, "sealed_on")?,
            month_title(d)?,
            "Abrechnung",
            "?version=issued",
        )?);
    }
    for d in entries(b, "objections")? {
        let (date, version) = match field(d, "status")? {
            "answered" => ("answered_on", "?version=answered"),
            "received" => ("received_on", "?version=received"),
            _ => return Err(unavailable()),
        };
        let line = d["line"]
            .as_u64()
            .and_then(|n| n.checked_add(1))
            .ok_or_else(unavailable)?;
        result.push(document(
            d,
            "objection",
            field(d, date)?,
            format!("Einwand zur Position {line}"),
            "Abrechnung",
            version,
        )?);
    }
    Ok(result)
}
fn service_documents(s: &Value) -> Result<Vec<Document<'_>>, Problem> {
    let mut result = Vec::new();
    for d in entries(s, "receipts")? {
        let kind = field(d, "type")?;
        let version = match (kind, d["status"].as_str()) {
            ("block", Some("requested")) => "?version=requested",
            ("block", Some("confirmed")) => "?version=confirmed",
            ("block", _) => return Err(unavailable()),
            _ => "",
        };
        let title = match kind {
            "cancellation" => "Kündigungserklärung",
            "block" => "Sperrauftrag",
            "notice" => "Vertragsmitteilung",
            _ => return Err(unavailable()),
        };
        result.push(document(
            d,
            kind,
            field(d, "date")?,
            title.into(),
            d["sender"].as_str().unwrap_or("Vertragsservice"),
            version,
        )?);
    }
    Ok(result)
}

pub(super) fn documents<'a>(
    billing: Option<&'a Value>,
    service: Option<&'a Value>,
    unavailable_sources: &mut Vec<&'static str>,
) -> Result<Vec<Document<'a>>, Problem> {
    let mut result = Vec::new();
    for (section, batch) in [
        ("billing", billing.map(billing_documents)),
        ("service", service.map(service_documents)),
    ] {
        match batch {
            Some(Ok(mut docs)) => result.append(&mut docs),
            Some(Err(_)) => unavailable_sources.push(section),
            None => {}
        }
    }
    if unavailable_sources.len() == 2 {
        return Err(unavailable());
    }

    result.sort_by(|a, b| {
        b.issued
            .cmp(a.issued)
            .then_with(|| a.reference.cmp(&b.reference))
    });
    Ok(result)
}

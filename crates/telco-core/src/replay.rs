//! Frozen inputs for replaying the rating of an invoice with the original price books.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::Date;

use crate::Period;
use crate::bill::{BillCharge, BillInput, Books, Composed, SubscriptionInput, UsageInput, compose};
use crate::period::date_str;

/// Composition inputs and the compiled hashes of the books read during sealing.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatingFacts {
    /// Service month of the invoice.
    pub period: Period,
    /// Subscription states and dated plan assignments at sealing.
    pub subscriptions: Vec<SubscriptionInput>,
    /// Measured records presented to the engine, in their original order.
    pub usage: Vec<UsageInput>,
    /// Earlier charges used to calculate corrections.
    pub billed_previous: Vec<BillCharge>,
    /// Price-book reference to canonical hash.
    pub books: BTreeMap<String, String>,
}

impl RatingFacts {
    /// Borrow these facts as the common input to billing and verification.
    pub fn input(&self) -> BillInput<'_> {
        BillInput {
            period: self.period,
            subscriptions: &self.subscriptions,
            usage: &self.usage,
            billed_previous: &self.billed_previous,
        }
    }
}

/// Version of the portable fixture contract.
#[derive(Debug, Serialize, Deserialize)]
pub enum Format {
    /// Sealed rating inputs, pinned tariffs and the expected composition.
    #[serde(rename = "telco.bill-replay.v1")]
    V1,
}

/// An invoice regression case. Operational identifiers may be confidential.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BillReplay {
    /// File format identifier.
    pub format: Format,
    /// Human-readable invoice number.
    pub number: String,
    /// Issuance date on the service clock.
    #[serde(with = "date_str")]
    pub sealed_on: Date,
    /// Actual inputs used to rate the bill.
    pub facts: RatingFacts,
    /// Original composition as stored on the sealed invoice.
    pub expected: Value,
}

impl BillReplay {
    /// Recompose offline and compare every charge, explanation, line and total.
    pub fn verify(&self, books: &Books<'_>) -> Result<Composed, String> {
        let mut pinned = BTreeMap::new();
        for (reference, hash) in &self.facts.books {
            let book = books(reference).ok_or_else(|| format!("Preisbuch fehlt: {reference}"))?;
            if book.hash() != hash {
                return Err(format!(
                    "Preisbuch {reference}: erwartet {hash}, gefunden {}",
                    book.hash()
                ));
            }
            pinned.insert(reference.as_str(), book);
        }
        let rated = compose(
            &|reference| pinned.get(reference).copied(),
            &self.facts.input(),
        )
        .map_err(|e| e.to_string())?;
        let actual = serde_json::to_value(&rated).map_err(|e| e.to_string())?;
        if let Some(path) = first_difference(&actual, &self.expected) {
            let describe = |value: Option<&Value>| match value {
                None => "fehlt".to_owned(),
                Some(Value::Object(_)) => "Objekt".to_owned(),
                Some(Value::Array(a)) => format!("{} Einträge", a.len()),
                Some(v) => v.to_string(),
            };
            return Err(format!(
                "Abweichung bei {} {path}: erwartet {}, berechnet {}",
                self.number,
                describe(self.expected.pointer(&path)),
                describe(actual.pointer(&path))
            ));
        }
        Ok(rated)
    }
}

/// JSON Pointer to the first differing field or array element.
fn first_difference(actual: &Value, expected: &Value) -> Option<String> {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in a {
                let suffix = match b.get(k) {
                    Some(other) => first_difference(v, other),
                    None => Some(String::new()),
                };
                if let Some(suffix) = suffix {
                    return Some(format!(
                        "/{}{suffix}",
                        k.replace('~', "~0").replace('/', "~1")
                    ));
                }
            }
            b.keys()
                .find(|k| !a.contains_key(*k))
                .map(|k| format!("/{}", k.replace('~', "~0").replace('/', "~1")))
        }
        (Value::Array(a), Value::Array(b)) => {
            for (i, (v, other)) in a.iter().zip(b).enumerate() {
                if let Some(suffix) = first_difference(v, other) {
                    return Some(format!("/{i}{suffix}"));
                }
            }
            (a.len() != b.len()).then(|| format!("/{}", a.len().min(b.len())))
        }
        _ => (actual != expected).then(String::new),
    }
}

/// The financial comparison a customer can share with an adviser. Customer identifiers,
/// payment instructions and network record identifiers are omitted.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskedReplay {
    /// Supported portable format; an unfamiliar format is refused.
    pub format: String,
    /// Inputs with local, order-preserving subscription and usage aliases.
    pub facts: RatingFacts,
    /// Sealed line amounts, dates, tax rates and invoice totals.
    pub expected: Value,
}

impl BillReplay {
    /// Produce a financial replay whose identifiers have meaning only within this bill.
    pub fn masked(self) -> Result<MaskedReplay, String> {
        use std::collections::BTreeSet;
        let mut facts = self.facts;
        let ids: BTreeSet<_> = facts.subscriptions.iter().map(|s| s.id.clone()).collect();
        let aliases: BTreeMap<_, _> = ids
            .into_iter()
            .enumerate()
            .map(|(n, id)| (id, format!("s{n:010}")))
            .collect();
        let alias = |id: &str| {
            aliases
                .get(id)
                .cloned()
                .ok_or_else(|| "Unbekannter Anschluss im Prüffall.".to_owned())
        };
        for s in &mut facts.subscriptions {
            s.id = alias(&s.id)?;
        }
        let ids: BTreeSet<_> = facts.usage.iter().map(|u| u.record.id.clone()).collect();
        let usage: BTreeMap<_, _> = ids
            .into_iter()
            .enumerate()
            .map(|(n, id)| (id, format!("u{n:010}")))
            .collect();
        for u in &mut facts.usage {
            u.subscription = alias(&u.subscription)?;
            u.record.id = usage[&u.record.id].clone();
        }
        for (n, c) in facts.billed_previous.iter_mut().enumerate() {
            c.subscription = alias(&c.subscription)?;
            c.charge.id = format!("p{n:010}");
            c.charge.explanation.clear();
            c.charge.trace.usage.clear();
            c.charge.label.clone_from(&c.charge.item);
        }
        let expected = masked_totals(&self.expected["totals"]);
        Ok(MaskedReplay {
            format: "telco.masked-bill.v1".into(),
            facts,
            expected,
        })
    }
}
fn masked_totals(t: &Value) -> Value {
    let lines:Vec<_>=t["lines"].as_array().into_iter().flatten().map(|l|serde_json::json!({
        "item":l["item"],"kind":l["kind"],"from":l["from"],"to":l["to"],"rate":l["rate"],"amount":l["amount"]
    })).collect();
    serde_json::json!({"prices":t["prices"],"lines":lines,"net":t["net"],"vat":t["vat"],"gross":t["gross"],"by_rate":t["by_rate"]})
}

impl MaskedReplay {
    /// Recompose with independently compiled and hash-checked books; compare each sealed line.
    pub fn check(&self, books: &Books<'_>) -> Value {
        use serde_json::json;
        if self.format != "telco.masked-bill.v1" {
            return json!({"status":"unsupported"});
        }
        for (reference, hash) in &self.facts.books {
            match books(reference) {
                None => return json!({"status":"missing-book"}),
                Some(book) if book.hash() != hash => return json!({"status":"changed-book"}),
                Some(_) => {}
            }
        }
        let pinned = |reference: &str| {
            self.facts
                .books
                .contains_key(reference)
                .then(|| books(reference))
                .flatten()
        };
        let Ok(composed) = compose(&pinned, &self.facts.input()) else {
            return json!({"status":"unavailable"});
        };
        let actual = masked_totals(&serde_json::json!(composed.totals));
        let empty = Vec::new();
        let actual_lines = actual["lines"].as_array().unwrap_or(&empty);
        let expected_lines = self.expected["lines"].as_array().unwrap_or(&empty);
        let lines: Vec<_> = (0..actual_lines.len().max(expected_lines.len()))
            .map(|index| {
                let actual = actual_lines.get(index);
                let expected = expected_lines.get(index);
                json!({"line":index,"matches":actual==expected,"expected":expected,"actual":actual})
            })
            .collect();
        json!({"status": if actual==self.expected {"match"}else{"mismatch"},"lines":lines,"expected_gross":self.expected["gross"],"actual_gross":actual["gross"]})
    }
}

//! Offline synthetic checks for a gross EUR fixed-line voice tariff component.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use telco_core::{Period, PeriodState, PriceBook, Subscription, UsageRecord};

const MAX_MODELS: usize = 64;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Tariffs {
    format: Format,
    models: Vec<Model>,
}

#[derive(Deserialize, Serialize)]
enum Format {
    #[serde(rename = "telco.assurance.tariffs.v1")]
    V1,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Model {
    cents_per_minute: u16,
    pulse: Pulse,
    expected_cents: Cases,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Pulse {
    #[serde(rename = "1/1")]
    PerSecond,
    #[serde(rename = "60/1")]
    FirstMinute,
    #[serde(rename = "60/60")]
    PerMinute,
}

impl Pulse {
    fn ticks(self) -> &'static str {
        match self {
            Self::PerSecond => "1/1",
            Self::FirstMinute => "60/1",
            Self::PerMinute => "60/60",
        }
    }
}

/// Results for three individual synthetic calls rated independently.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Cases {
    one_second: u32,
    sixty_seconds: u32,
    sixty_one_seconds: u32,
}

#[derive(Serialize)]
pub(super) struct Check {
    model: usize,
    pub(super) model_sha256: String,
    cents_per_minute: u16,
    pulse: Pulse,
    expected_cents: Cases,
    actual_cents: Cases,
    billed_seconds: Cases,
    pub(super) passed: bool,
}

pub(super) struct Rating {
    pub(super) canonical: Vec<u8>,
    pub(super) digests: BTreeSet<String>,
    pub(super) passed: BTreeSet<String>,
    pub(super) cases: usize,
    pub(super) checks: Vec<Check>,
}

impl Model {
    fn compile(&self) -> Result<PriceBook, String> {
        // The corpus contains only bounded numeric prices and one of three pulses.
        // All names, synthetic event IDs and dates come from this fixed profile.
        let source = format!(
            r#"[book]
id = "assurance-voice"
version = "1"
prices = "gross"
currency = "EUR"

[tax.standard]
rates = [{{ from = "2021-01-01", percent = "19" }}]

[kind.voice]
label = "Prüfgespräch"
measure = "seconds"

[plan.voice]
name = "Prüftarif"
tax = "standard"

[plan.voice.usage.voice]
label = "Prüfgespräch"
price = "{}.{:02}"
per = "1 min"
round = "{}"
"#,
            self.cents_per_minute / 100,
            self.cents_per_minute % 100,
            self.pulse.ticks(),
        );
        telco_core::compile(&[("book.toml".to_owned(), source.into_bytes())])
            .map_err(|_| "Synthetisches Tarifmodell kann nicht übersetzt werden.".to_owned())
    }

    fn check(self, ordinal: usize) -> Result<Check, String> {
        let max_cents = u32::from(u16::MAX) * 2;
        if self.expected_cents.one_second > max_cents
            || self.expected_cents.sixty_seconds > max_cents
            || self.expected_cents.sixty_one_seconds > max_cents
        {
            return Err("Sollbetrag des Tarifprüffalls außerhalb des Wertebereichs.".to_owned());
        }
        let book = self.compile()?;
        let (one, minute, over) = (call(&book, 1)?, call(&book, 60)?, call(&book, 61)?);
        let actual = Cases {
            one_second: one.0,
            sixty_seconds: minute.0,
            sixty_one_seconds: over.0,
        };
        let billed = Cases {
            one_second: one.1,
            sixty_seconds: minute.1,
            sixty_one_seconds: over.1,
        };
        // An incorrect pulse can produce the same cent amount at a low unit price.
        let (first, last) = match self.pulse {
            Pulse::PerSecond => (1, 61),
            Pulse::FirstMinute => (60, 61),
            Pulse::PerMinute => (60, 120),
        };
        let passed = self.expected_cents == actual
            && billed
                == Cases {
                    one_second: first,
                    sixty_seconds: 60,
                    sixty_one_seconds: last,
                };
        Ok(Check {
            model: ordinal,
            model_sha256: book.hash().trim_start_matches("sha256:").to_owned(),
            cents_per_minute: self.cents_per_minute,
            pulse: self.pulse,
            expected_cents: self.expected_cents,
            actual_cents: actual,
            billed_seconds: billed,
            passed,
        })
    }
}

fn call(book: &PriceBook, seconds: u64) -> Result<(u32, u32), String> {
    let period = Period::new(2026, 1).expect("fixed synthetic month");
    let day = period.first_day();
    let sub = Subscription {
        plan: "voice".to_owned(),
        start: day,
        end: None,
        window: None,
    };
    let call = UsageRecord {
        id: "probe".to_owned(),
        kind: "voice".to_owned(),
        date: day,
        quantity: seconds,
    };
    let refused = || "Synthetischer Tarifprüffall nicht berechenbar.".to_owned();
    let rated =
        telco_core::rate(book, &sub, &PeriodState::new(period), &[call]).map_err(|_| refused())?;
    let [charge] = rated.charges.as_slice() else {
        return Err(refused());
    };
    let billed = charge
        .quantity
        .as_ref()
        .filter(|q| q.measure == telco_core::units::Measure::Seconds)
        .and_then(|q| u32::try_from(q.units).ok())
        .ok_or_else(refused)?;
    let total = telco_core::totals(book, &rated.charges).map_err(|_| refused())?;
    let cents = telco_core::money::minor_units(total.gross)
        .and_then(|c| u32::try_from(c).ok())
        .ok_or_else(|| "Centbetrag des Tarifprüffalls außerhalb des Wertebereichs.".to_owned())?;
    Ok((cents, billed))
}

pub(super) fn evaluate(raw: &[u8]) -> Result<Rating, String> {
    if raw.len() > MAX_BYTES {
        return Err("Tarifprüfdatei überschreitet 64 KiB.".to_owned());
    }
    let tariffs: Tariffs = serde_json::from_slice(raw)
        .map_err(|_| "Tarifprüfdatei entspricht nicht dem zulässigen Format.".to_owned())?;
    if !(1..=MAX_MODELS).contains(&tariffs.models.len()) {
        return Err("Eine Tarifprüfdatei benötigt 1 bis 64 Modelle.".to_owned());
    }
    let canonical = serde_json::to_vec(&tariffs)
        .map_err(|_| "Tarifprüfdatei kann nicht geschrieben werden.".to_owned())?;
    let mut digests = BTreeSet::new();
    let mut passed = BTreeSet::new();
    let mut checks = Vec::with_capacity(tariffs.models.len());
    for (index, model) in tariffs.models.into_iter().enumerate() {
        let check = model.check(index + 1)?;
        if !digests.insert(check.model_sha256.clone()) {
            return Err("Dasselbe Tarifmodell wurde mehrfach angegeben.".to_owned());
        }
        if check.passed {
            passed.insert(check.model_sha256.clone());
        }
        checks.push(check);
    }
    Ok(Rating {
        canonical,
        digests,
        passed,
        cases: checks.len() * 3,
        checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn model() -> Value {
        json!({"cents_per_minute":19, "pulse":"60/60", "expected_cents":{
            "one_second":19,"sixty_seconds":19,"sixty_one_seconds":38
        }})
    }

    fn run(models: &[Value]) -> Result<Rating, String> {
        let input = json!({"format":"telco.assurance.tariffs.v1","models":models});
        evaluate(&serde_json::to_vec(&input).unwrap())
    }

    #[test]
    fn checks_individual_cents_and_pulse_without_offsetting_errors() {
        let original = run(&[model()]).unwrap();
        assert_eq!(original.passed, original.digests);
        assert!(
            original
                .passed
                .contains("cfa7c38ca9d6e0e6698d171723b9ab4850965ab6c43cc561c76868f2a7ef827c")
        );
        assert_eq!(original.checks[0].billed_seconds.sixty_one_seconds, 120);
        let mut bad = model();
        bad["expected_cents"]["one_second"] = json!(20);
        bad["expected_cents"]["sixty_seconds"] = json!(18);
        let changed = run(&[bad]).unwrap();
        assert!(changed.passed.is_empty());
        assert_eq!(original.digests, changed.digests);
        assert_eq!(
            changed.canonical,
            evaluate(&changed.canonical).unwrap().canonical
        );
    }

    #[test]
    fn disallows_live_customer_records_unknown_fields_and_free_text() {
        for (key, value) in [
            ("records", json!([{"destination":"+4930123456"}])),
            ("label", json!("private tariff note")),
            ("pulse", json!("60/1\nprivate")),
            ("cents_per_minute", json!(49_151_123_456_u64)),
        ] {
            let mut input = model();
            input[key] = value;
            let err = run(&[input]).err().unwrap();
            assert!(!err.contains("private") && !err.contains("+49"));
        }
        let mut input = model();
        input["expected_cents"]["id"] = json!("opaque-subscriber");
        assert!(run(&[input]).is_err());
    }

    #[test]
    fn bounds_empty_duplicate_and_oversized_corpora() {
        assert!(run(&[]).is_err());
        assert!(run(&[model(), model()]).is_err());
        assert!(run(&vec![model(); MAX_MODELS + 1]).is_err());
        assert!(evaluate(&vec![b' '; MAX_BYTES + 1]).is_err());
        let mut bad = model();
        bad["expected_cents"]["one_second"] = json!(999_999_999u32);
        assert!(run(&[bad]).is_err());
    }
}

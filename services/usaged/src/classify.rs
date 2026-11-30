//! Classify outbound final call records without retaining their raw switch identifiers.
use mediation::{
    CdrTimestamp, Destination, DestinationClass, DialContext, GermanNumberingPlan, NumberRangeSet,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt::Write};
use telco_service::problem::Problem;
use uuid::Uuid;

#[derive(Clone)]
pub struct Plan {
    pub(crate) version: String,
    ranges: NumberRangeSet<String>,
    classes: BTreeMap<DestinationClass, String>,
}
impl Plan {
    /// Load a TOML plan with unique international prefixes and fixed voice tariff kinds.
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            version: String,
            #[serde(default)]
            prefixes: BTreeMap<String, String>,
            #[serde(default)]
            classes: BTreeMap<String, String>,
        }
        let file: File = toml::from_str(text).map_err(|_| "invalid numbering plan")?;
        if file.version.trim().is_empty()
            || file.version.len() > 64
            || (file.prefixes.is_empty() && file.classes.is_empty())
        {
            return Err("missing version or tariff mappings");
        }
        let valid_kind = |s: &str| {
            matches!(
                s,
                "calls-mobile" | "calls-landline" | "calls-eu" | "calls-premium"
            )
        };
        let mut classes = BTreeMap::new();
        for (code, kind) in file.classes {
            let class = code
                .parse::<DestinationClass>()
                .map_err(|_| "unknown destination class")?;
            if !valid_kind(&kind)
                || matches!(
                    class,
                    DestinationClass::Emergency | DestinationClass::Freephone
                )
            {
                return Err("invalid class tariff");
            }
            if classes.insert(class, kind).is_some() {
                return Err("duplicate destination class");
            }
        }
        let mut ranges = NumberRangeSet::new();
        for (prefix, kind) in file.prefixes {
            if !prefix.bytes().all(|b| b.is_ascii_digit())
                || prefix.starts_with('0')
                || !valid_kind(&kind)
            {
                return Err("invalid prefix or tariff kind");
            }
            ranges.insert(prefix.parse().map_err(|_| "invalid prefix")?, kind);
        }
        Ok(Self {
            version: file.version,
            ranges,
            classes,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    pub subscription: Uuid,
    pub call_id: String,
    pub destination: String,
    pub answered_at: String,
    pub seconds: u32,
    #[serde(default)]
    pub area_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Records {
    records: Vec<serde_json::Value>,
}

#[derive(Serialize)]
pub(crate) struct Classified {
    pub row: i32,
    pub subscription: Uuid,
    pub id: String,
    pub kind: String,
    #[serde(with = "telco_core::period::date_str")]
    pub date: time::Date,
    pub quantity: u32,
    #[serde(skip)]
    pub destination: Destination,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    pub row: i32,
    pub status: String,
    pub reason: String,
}
fn outcome(row: i32, status: &str, reason: &str) -> Outcome {
    Outcome {
        row,
        status: status.into(),
        reason: reason.into(),
    }
}
pub(crate) fn classify(
    record: &Record,
    plan: &Plan,
    source: &str,
    row: i32,
) -> Result<Classified, Outcome> {
    let invalid = || outcome(row, "rejected", "Ungültige Gesprächsdaten");
    let timestamp = record
        .answered_at
        .parse::<CdrTimestamp>()
        .map_err(|_| invalid())?;
    if record.call_id.is_empty()
        || record.call_id.len() > 128
        || !record.call_id.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(invalid());
    }
    if record.seconds == 0 {
        return Err(outcome(row, "suppressed", "Keine Gesprächszeit"));
    }
    let mut dial = DialContext::germany();
    if let Some(area) = record.area_code.as_deref() {
        dial = dial.with_area_code(area).map_err(|_| invalid())?;
    }
    let held = || outcome(row, "held", "Ziel im Nummernplan ungeklärt");
    let destination = dial.normalise(&record.destination).map_err(|_| held())?;
    let class = destination.class(&GermanNumberingPlan).ok_or_else(held)?;
    if matches!(
        class,
        DestinationClass::Emergency | DestinationClass::Freephone
    ) {
        return Err(outcome(row, "suppressed", "Entgeltfreie Verbindung"));
    }
    let kind = destination
        .as_number()
        .and_then(|n| plan.ranges.longest_match(n).map(|(_, kind)| kind))
        .or_else(|| plan.classes.get(&class))
        .ok_or_else(held)?;
    let digest = Sha256::new()
        .chain_update(source)
        .chain_update([0])
        .chain_update(&record.call_id)
        .finalize();
    let mut id = String::from("voice:");
    for byte in digest {
        write!(id, "{byte:02x}").expect("writing to String");
    }
    Ok(Classified {
        row,
        subscription: record.subscription,
        id,
        kind: kind.clone(),
        date: timestamp.local_date(),
        quantity: record.seconds,
        destination,
    })
}
fn invalid() -> Problem {
    Problem::invalid(
        "request.invalid",
        "Kopfzeile, Datenformat oder Anzahl der Datensätze ungültig.",
    )
}
pub(crate) fn parse(bytes: &[u8], json: bool) -> Result<Vec<Option<Record>>, Problem> {
    let rows = if json {
        serde_json::from_slice::<Records>(bytes)
            .map_err(|_| invalid())?
            .records
            .into_iter()
            .map(|v| serde_json::from_value(v).ok())
            .collect()
    } else {
        let mut reader = csv::Reader::from_reader(bytes);
        let header = reader.headers().map_err(|_| invalid())?;
        let required = [
            "subscription",
            "call_id",
            "destination",
            "answered_at",
            "seconds",
        ];
        if header.iter().take(5).ne(required)
            || !(header.len() == 5 || (header.len() == 6 && header.get(5) == Some("area_code")))
        {
            return Err(invalid());
        }
        reader
            .deserialize::<Record>()
            .take(1001)
            .map(Result::ok)
            .collect::<Vec<_>>()
    };
    if rows.is_empty() || rows.len() > 1000 {
        return Err(invalid());
    }
    Ok(rows)
}
pub(crate) fn malformed(row: i32) -> Outcome {
    outcome(row, "rejected", "Datensatz ungültig")
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEAD: &str = "subscription,call_id,destination,answered_at,seconds";
    const PLAN: &str = "version='unit'\n[prefixes]\n'49'='calls-landline'\n'49151'='calls-mobile'\n[classes]\nDIRECTORY='calls-premium'";
    fn call(destination: &str, area: Option<&str>) -> Record {
        Record {
            subscription: Uuid::nil(),
            call_id: "private-switch-id".into(),
            destination: destination.into(),
            answered_at: "2026-11-01T00:05:00+01:00".into(),
            seconds: 61,
            area_code: area.map(Into::into),
        }
    }
    #[test]
    fn numbers_short_codes_and_local_dialling_obey_the_versioned_plan() {
        let plan = Plan::parse(PLAN).unwrap();
        for (dest, area, kind) in [
            ("00491511234567", None, "calls-mobile"),
            ("11833", None, "calls-premium"),
            ("7654321", Some("030"), "calls-landline"),
        ] {
            let classified = classify(&call(dest, area), &plan, "east", 1).ok().unwrap();
            assert_eq!(classified.kind, kind);
            assert_eq!(classified.date.to_string(), "2026-11-01");
            assert!(!serde_json::to_string(&classified).unwrap().contains(dest));
        }
        for free in ["110", "112", "08001234567"] {
            assert_eq!(
                classify(&call(free, None), &plan, "east", 1)
                    .err()
                    .unwrap()
                    .status,
                "suppressed"
            );
        }
        for held in ["7654321", "+33123456789"] {
            assert_eq!(
                classify(&call(held, None), &plan, "east", 1)
                    .err()
                    .unwrap()
                    .status,
                "held"
            );
        }
        assert!(Plan::parse("version='x'\n[classes]\nEMERGENCY='calls-premium'").is_err());
    }
    #[test]
    fn csv_and_structured_records_bound_rows_and_reject_bad_types_without_raw_data() {
        let line = "00000000-0000-0000-0000-000000000001,called,+491511234567,2026-11-01T00:05:00+01:00,61";
        let csv = format!("{HEAD}\n{line}\n,broken\n");
        let rows = parse(csv.as_bytes(), false).unwrap();
        assert!(rows[0].is_some() && rows[1].is_none());
        assert_eq!(
            parse(format!("{HEAD},area_code\n{line},030\n").as_bytes(), false).unwrap()[0]
                .as_ref()
                .unwrap()
                .area_code
                .as_deref(),
            Some("030")
        );
        assert!(
            parse(
                format!("{HEAD}\n{}", "bad,row\n".repeat(1001)).as_bytes(),
                false
            )
            .is_err()
        );
        assert!(parse(br#"{"records":[]}"#, true).is_err());
        assert!(parse(br#"{"records":[{"unknown":"bad"}]}"#, true).unwrap()[0].is_none());
    }
}

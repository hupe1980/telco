//! Session-based subset of TS 32.291 v18.10.0, Annex A.
use crate::{Problem, invalid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub subscriber_identifier: String,
    pub charging_id: u32,
    pub nf_consumer_identification: Nf,
    #[serde(with = "time::serde::rfc3339")]
    pub invocation_time_stamp: OffsetDateTime,
    pub invocation_sequence_number: u32,
    #[serde(default, skip_serializing, rename = "retransmissionIndicator")]
    _retransmission: bool,
    pub multiple_unit_usage: Vec<UsageGroup>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Nf {
    pub node_functionality: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageGroup {
    pub rating_group: u32,
    pub requested_unit: Option<Units>,
    #[serde(default)]
    pub used_unit_container: Vec<Used>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Used {
    pub local_sequence_number: u32,
    pub total_volume: Option<u64>,
    pub service_specific_units: Option<u64>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Units {
    pub total_volume: Option<u64>,
    pub service_specific_units: Option<u64>,
}
fn quantity(unit: &str, bytes: Option<u64>, count: Option<u64>) -> Result<i64, Problem> {
    let (("bytes", Some(n), None) | ("count", None, Some(n))) = (unit, bytes, count) else {
        return Err(invalid());
    };
    i64::try_from(n)
        .ok()
        .filter(|v| *v <= 1_000_000_000_000_000)
        .ok_or_else(invalid)
}
impl Request {
    pub fn group(&self) -> Result<&UsageGroup, Problem> {
        if !matches!(
            self.nf_consumer_identification.node_functionality.as_str(),
            "SMF" | "NEF"
        ) || self.subscriber_identifier.is_empty()
            || self.subscriber_identifier.len() > 128
        {
            return Err(invalid());
        }
        let [g] = self.multiple_unit_usage.as_slice() else {
            return Err(invalid());
        };
        Ok(g)
    }
    pub fn amounts(&self, op: &str, unit: &str) -> Result<(i64, i64), Problem> {
        let g = self.group()?;
        let used = match g.used_unit_container.as_slice() {
            [] => 0,
            [u] if op != "create" && u.local_sequence_number == self.invocation_sequence_number => {
                quantity(unit, u.total_volume, u.service_specific_units)?
            }
            _ => return Err(invalid()),
        };
        let requested = match (&g.requested_unit, op) {
            (None, "release" | "update") => 0,
            (Some(u), "create" | "update") => {
                quantity(unit, u.total_volume, u.service_specific_units)?
            }
            _ => return Err(invalid()),
        };
        if op == "create" && requested == 0 {
            return Err(invalid());
        }
        Ok((used, requested))
    }
}
pub(crate) fn response(
    now: i64,
    seq: i64,
    group: i64,
    unit: &str,
    requested: i64,
    grant: i64,
    valid: i64,
) -> Result<Value, Problem> {
    let stamp = OffsetDateTime::from_unix_timestamp(now)
        .map_err(|_| invalid())?
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|_| invalid())?;
    let mut info = json!({"ratingGroup":group,"resultCode":if requested>0 && grant==0{"QUOTA_LIMIT_REACHED"}else{"SUCCESS"}});
    if grant > 0 {
        let key = if unit == "bytes" {
            "totalVolume"
        } else {
            "serviceSpecificUnits"
        };
        info["grantedUnit"] = json!({key:grant});
        info["validityTime"] = json!(valid);
    }
    if grant < requested {
        info["finalUnitIndication"] = json!({"finalUnitAction":"TERMINATE"});
    }
    Ok(
        json!({"invocationTimeStamp":stamp,"invocationSequenceNumber":seq,"multipleUnitInformation":[info]}),
    )
}

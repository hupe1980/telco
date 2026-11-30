//! Calculate the open-bundle volume floor and review permanent roaming from
//! independently evidenced presence and consumption. These are separate tests.
use axum::{Extension, Json, extract::State, http::StatusCode};
use mediation::{FairUseAlert, FairUseAssessment, ObservationWindow, Octets, VolumeAllowance};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde::Deserialize;
use serde_json::{Value, json};
use telco_core::period::date_str;
use telco_service::{auth::Caller, extract::Body, problem::Problem};
use time::{Date, macros::date};
use uuid::Uuid;

use crate::AppState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assessment {
    #[serde(with = "date_str")]
    as_of: Date,
    open_bundle: Option<OpenBundle>,
    observation: Option<Observation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenBundle {
    monthly_price_net_eur: String,
    domestic_limit_bytes: Option<u64>,
    roaming_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    #[serde(with = "date_str")]
    window_end: Date,
    presence_evidence: Uuid,
    consumption_evidence: Uuid,
    domestic_days: u32,
    roaming_days: u32,
    domestic_bytes: u64,
    roaming_bytes: u64,
    warning: Option<Warning>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Warning {
    delivery: Uuid,
    #[serde(with = "date_str")]
    issued_on: Date,
    // A fresh independent review after the response period. An old warning
    // alone says nothing about whether the customer changed their pattern.
    follow_up: Option<FollowUp>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowUp {
    evidence: Uuid,
    #[serde(with = "date_str")]
    reviewed_on: Date,
    pattern_persists: bool,
}

fn invalid() -> Problem {
    Problem::invalid(
        "request.invalid",
        "Die Angaben zur Roaming-Prüfung sind unvollständig oder widersprüchlich.",
    )
}

fn data_cap(day: Date) -> Option<u32> {
    match day {
        d if d < date!(2025 - 01 - 01) || d > date!(2032 - 06 - 30) => None,
        d if d.year() == 2025 => Some(130),
        d if d.year() == 2026 => Some(110),
        _ => Some(100),
    }
}

fn bundle_status(bundle: &OpenBundle, cap_cents: u32) -> Result<Value, Problem> {
    let price = Decimal::from_str_exact(&bundle.monthly_price_net_eur).map_err(|_| invalid())?;
    if price <= Decimal::ZERO || bundle.domestic_limit_bytes == Some(0) {
        return Err(invalid());
    }
    // 2 x the net retail price divided by the €/GB wholesale cap.
    // Round the minimum entitlement up to a whole byte and cap it at the
    // contracted domestic volume when applicable.
    let floor = price
        .checked_mul(Decimal::from(200_000_000_000_u64))
        .and_then(|n| n.checked_div(Decimal::from(cap_cents)))
        .and_then(|n| n.ceil().to_u64())
        .ok_or_else(invalid)?;
    let bytes = bundle.domestic_limit_bytes.map_or(floor, |b| b.min(floor));
    let allowance = VolumeAllowance::new(Octets::new(bytes)).ok_or_else(invalid)?;
    Ok(json!({
        "minimum_bytes":bytes.to_string(),
        "warning_at_bytes":allowance.alert_at().get().to_string(),
        "status":allowance.status(Octets::new(bundle.roaming_bytes)).as_str()
    }))
}

fn observation_status(obs: &Observation, as_of: Date) -> Result<&'static str, Problem> {
    if obs.window_end > as_of
        || obs.presence_evidence == obs.consumption_evidence
        || obs.presence_evidence.is_nil()
        || obs.consumption_evidence.is_nil()
    {
        return Err(invalid());
    }
    let start = ObservationWindow::minimum()
        .start(obs.window_end)
        .ok_or_else(invalid)?;
    let days = obs
        .domestic_days
        .checked_add(obs.roaming_days)
        .ok_or_else(invalid)?;
    let span = (obs.window_end - start).whole_days() + 1;
    if i64::from(days) > span {
        return Err(invalid());
    }
    let assessment = FairUseAssessment::from_counts(
        obs.domestic_days,
        obs.roaming_days,
        Octets::new(obs.domestic_bytes),
        Octets::new(obs.roaming_bytes),
        days,
        start,
    );
    // The operator supplies distinct registration days, home taking precedence
    // on a mixed day. Require coverage for the complete calendar window.
    if i64::from(days) < span || !assessment.window_sufficient() {
        return Ok("insufficient-evidence");
    }
    if !assessment.may_warn() {
        return Ok("domestic-safe-harbour");
    }
    let Some(warning) = &obs.warning else {
        return Ok("warn-first");
    };
    if warning.delivery.is_nil() || warning.issued_on < obs.window_end || warning.issued_on > as_of
    {
        return Err(invalid());
    }
    let alert = FairUseAlert::new(warning.issued_on);
    if !assessment.may_surcharge(Some(alert), as_of) {
        return Ok("response-period");
    }
    let Some(follow) = &warning.follow_up else {
        return Ok("follow-up-required");
    };
    if follow.evidence.is_nil()
        || follow.evidence == warning.delivery
        || !alert.has_elapsed(follow.reviewed_on)
        || follow.reviewed_on != as_of
    {
        return Err(invalid());
    }
    Ok(if follow.pattern_persists {
        "eligible-for-review"
    } else {
        "domestic-safe-harbour"
    })
}

pub(crate) async fn assess(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Body(a): Body<Assessment>,
) -> Result<Json<Value>, Problem> {
    if !caller.is_operator() {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Nur der Betreiber kann die Roaming-Prüfung ausführen.",
        ));
    }
    if a.as_of > s.today() {
        return Err(invalid());
    }
    let cap = data_cap(a.as_of).ok_or_else(invalid)?;
    let open = a
        .open_bundle
        .as_ref()
        .map(|b| bundle_status(b, cap))
        .transpose()?;
    let status = a
        .observation
        .as_ref()
        .map(|o| observation_status(o, a.as_of))
        .transpose()?;
    Ok(Json(json!({
        "as_of":a.as_of.to_string(), "data_cap_net_eur_per_gb":Decimal::new(i64::from(cap),2).to_string(),
        "voice_cap_net_eur_per_minute":"0.019", "sms_cap_net_eur_per_message":"0.003",
        "open_bundle":open, "permanent_roaming":status, "surcharge_applied":false,
        "rules":[telco_core::rules::EU_ROAMING_CAPS.id, telco_core::rules::EU_OPEN_BUNDLE.id, telco_core::rules::EU_ROAMING_ALERT.id]
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn net_open_bundle_floor_uses_the_event_year_and_rounds_up() {
        let mut b = OpenBundle {
            monthly_price_net_eur: "5.00".into(),
            domestic_limit_bytes: None,
            roaming_bytes: 0,
        };
        assert_eq!(
            bundle_status(&b, data_cap(date!(2026 - 12 - 31)).unwrap()).unwrap()["minimum_bytes"],
            "9090909091"
        );
        assert_eq!(
            bundle_status(&b, data_cap(date!(2027 - 01 - 01)).unwrap()).unwrap()["minimum_bytes"],
            "10000000000"
        );
        b.domestic_limit_bytes = Some(8_000_000_000);
        assert_eq!(
            bundle_status(&b, 110).unwrap()["minimum_bytes"],
            "8000000000"
        );
        assert!(data_cap(date!(2032 - 07 - 01)).is_none());
    }

    #[test]
    fn a_surcharge_review_needs_complete_observations_delivery_and_fresh_follow_up() {
        let mut obs = Observation {
            window_end: date!(2026 - 04 - 30),
            presence_evidence: Uuid::new_v4(),
            consumption_evidence: Uuid::new_v4(),
            domestic_days: 10,
            roaming_days: 20,
            domestic_bytes: 1,
            roaming_bytes: 9,
            warning: None,
        };
        let day = date!(2026 - 05 - 15);
        assert_eq!(
            observation_status(&obs, day).unwrap(),
            "insufficient-evidence"
        );
        obs.roaming_days = 110;
        assert_eq!(observation_status(&obs, day).unwrap(), "warn-first");
        obs.warning = Some(Warning {
            delivery: Uuid::new_v4(),
            issued_on: date!(2026 - 05 - 01),
            follow_up: None,
        });
        assert_eq!(
            observation_status(&obs, date!(2026 - 05 - 14)).unwrap(),
            "response-period"
        );
        assert_eq!(observation_status(&obs, day).unwrap(), "follow-up-required");
        obs.warning.as_mut().unwrap().follow_up = Some(FollowUp {
            evidence: Uuid::new_v4(),
            reviewed_on: day,
            pattern_persists: true,
        });
        assert_eq!(
            observation_status(&obs, day).unwrap(),
            "eligible-for-review"
        );
        obs.domestic_bytes = 9;
        assert_eq!(
            observation_status(&obs, day).unwrap(),
            "domestic-safe-harbour"
        );
    }
}

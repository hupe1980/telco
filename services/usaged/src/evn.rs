//! Opt-in itemisation of fixed-line calls. Only the elected presentation is persisted.
use std::collections::BTreeSet;

use axum::{
    Extension, Json, Router,
    extract::State,
    routing::{get, post, put},
};
use mediation::{
    CdrTimestamp, Destination, DialContext, Itemisation, ItemisedDestination, itemise_called,
};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use telco_service::{
    auth::Caller,
    extract::{Body, Id},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

use crate::App;

#[path = "evn_bills.rs"]
mod bills;
pub use bills::{purge_worker, run_purge};

pub fn router() -> Router<App> {
    Router::new()
        .route("/evn/preferences/{id}", put(set_preference))
        .route("/evn/bills/{id}", get(bills::read))
        .route("/evn/purge", post(bills::purge))
}

pub struct Protection {
    reviewed: Date,
    numbers: BTreeSet<Destination>,
    shortened: BTreeSet<String>,
}

impl Protection {
    pub fn parse(input: &str) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct File {
            reviewed_on: String,
            destinations: Vec<String>,
        }
        let file: File =
            toml::from_str(input).map_err(|_| "invalid protected destinations file")?;
        let reviewed =
            parse_date(&file.reviewed_on).map_err(|_| "invalid protected list review date")?;
        let dial = DialContext::germany();
        let numbers: BTreeSet<_> = file
            .destinations
            .iter()
            .map(|n| {
                dial.normalise(n)
                    .map_err(|_| "invalid protected destination")
            })
            .collect::<Result<_, _>>()?;
        if numbers.is_empty() {
            return Err("protected list is empty");
        }
        let shortened = numbers
            .iter()
            .filter_map(|n| match itemise_called(n, Itemisation::Shortened, &[]) {
                ItemisedDestination::Shortened(value) => Some(value.to_string()),
                _ => None,
            })
            .collect();
        Ok(Self {
            reviewed,
            numbers,
            shortened,
        })
    }

    fn current(&self, today: Date) -> bool {
        let quarters = |date: Date| date.year() * 4 + i32::from(u8::from(date.month()) - 1) / 3;
        self.reviewed <= today && quarters(self.reviewed) == quarters(today)
    }

    // A new protected number may share a visible prefix with an older shortened
    // record. Omit the whole ambiguous prefix; the hidden digits are unrecoverable.
    fn safe_to_show(&self, number: &str) -> bool {
        if number.ends_with("xxx") {
            return !self.shortened.contains(number);
        }
        DialContext::germany()
            .normalise(number)
            .is_ok_and(|n| !self.numbers.contains(&n))
    }
}

fn parse_date(text: &str) -> Result<Date, Problem> {
    Date::parse(
        text,
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| upstream())
}
fn upstream() -> Problem {
    Problem::new(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "evn.billing-unavailable",
        "Die Abrechnungsdaten sind vorübergehend nicht verfügbar.",
    )
}
fn protection(app: &App) -> Result<&Protection, Problem> {
    app.protected
        .as_deref()
        .filter(|p| p.current(app.today()))
        .ok_or_else(|| {
            Problem::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "evn.protection-unavailable",
                "Die aktuelle Schutzliste für den Einzelverbindungsnachweis fehlt.",
            )
        })
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Off,
    Shortened,
    Full,
}
impl Mode {
    fn code(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shortened => "shortened",
            Self::Full => "full",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Declaration {
    HouseholdInformed,
    WorkforceInformedAndRepresentativesInvolved,
}
impl Declaration {
    fn code(&self) -> &'static str {
        match self {
            Self::HouseholdInformed => "household_informed",
            Self::WorkforceInformedAndRepresentativesInvolved => {
                "workforce_informed_and_representatives_involved"
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preference {
    mode: Mode,
    #[serde(default)]
    include_bundled: bool,
    declaration: Option<Declaration>,
    evidence_ref: Option<Uuid>,
}

async fn set_preference(
    State(app): State<App>,
    Extension(caller): Extension<Caller>,
    Id(subscription): Id,
    Body(input): Body<Preference>,
) -> Result<Json<serde_json::Value>, Problem> {
    let today = app.today();
    let (effective, statement) = if input.mode == Mode::Off {
        if input.include_bundled || input.evidence_ref.is_some() || input.declaration.is_some() {
            return Err(Problem::invalid(
                "evn.preference",
                "Beim Abbestellen ist keine Erklärung erforderlich.",
            ));
        }
        (today, "withdrawn")
    } else {
        protection(&app)?;
        let statement = input
            .declaration
            .as_ref()
            .filter(|_| input.evidence_ref.is_some_and(|r| !r.is_nil()))
            .ok_or_else(|| {
                Problem::invalid(
                    "evn.preference",
                    "Bitte die Erklärung des Anschlussinhabers und deren Nachweis angeben.",
                )
            })?;
        let next_month = telco_core::Period::containing(today).next().first_day();
        (next_month, statement.code())
    };
    let mut tx = telco_service::provenance::begin(&app.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(subscription.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM evn_preferences WHERE subscription=$1 AND effective_on > $2 AND recorded_on <= $2")
        .bind(subscription).bind(today).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO evn_preferences(subscription,effective_on,recorded_on,mode,include_bundled,declaration,evidence_ref,recorded_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8)
        ON CONFLICT(subscription,effective_on) DO UPDATE SET recorded_on=excluded.recorded_on,mode=excluded.mode,include_bundled=excluded.include_bundled,declaration=excluded.declaration,evidence_ref=excluded.evidence_ref,recorded_by=excluded.recorded_by")
        .bind(subscription).bind(effective).bind(today).bind(input.mode.code()).bind(input.include_bundled)
        .bind(statement).bind(input.evidence_ref).bind(caller.name).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(
        serde_json::json!({"mode":input.mode, "effective_on": effective.to_string()}),
    ))
}

pub struct Candidate<'a> {
    pub subscription: Uuid,
    pub meter: &'a str,
    pub answered_at: &'a str,
    pub seconds: u32,
    pub raw_destination: &'a str,
}

/// Preserve erase ordering while a batch prepares its eligible rows. Independent
/// batches share this lock; the sweeper takes it exclusively after its peer call.
pub async fn begin_capture(tx: &mut Transaction<'_, Postgres>) -> Result<(), Problem> {
    sqlx::query("SELECT pg_advisory_xact_lock_shared(hashtextextended('usaged.evn.erasure',0))")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub async fn stage(
    tx: &mut Transaction<'_, Postgres>,
    app: &App,
    batch: Uuid,
    row: i32,
    call: Candidate<'_>,
) -> Result<(), Problem> {
    let timestamp: CdrTimestamp = call
        .answered_at
        .parse()
        .map_err(|_| Problem::invalid("evn.timestamp", "Ungültiger Gesprächsbeginn."))?;
    let pref: Option<(String, bool)> = sqlx::query_as("SELECT mode,include_bundled FROM evn_preferences WHERE subscription=$1 AND effective_on <= $2
         AND NOT EXISTS(SELECT FROM evn_erased WHERE meter=$3) AND NOT EXISTS(SELECT FROM evn_calls WHERE meter=$3 AND accepted)
         ORDER BY effective_on DESC LIMIT 1")
        .bind(call.subscription).bind(timestamp.local_date()).bind(call.meter).fetch_optional(&mut **tx).await?;
    let Some((mode, include_bundled)) = pref else {
        return Ok(());
    };
    let Ok(choice) = mode.parse::<Itemisation>() else {
        return Ok(());
    };
    let list = protection(app)?;
    let Ok(normalised) = DialContext::germany().normalise(call.raw_destination) else {
        return Ok(());
    };
    let shown = match itemise_called(&normalised, choice, &list.numbers) {
        ItemisedDestination::Full(d) => d.to_string(),
        ItemisedDestination::Shortened(d) => d.to_string(),
        ItemisedDestination::Omitted => return Ok(()),
    };
    sqlx::query("INSERT INTO evn_calls(batch,row_index,subscription,meter,answered_at,seconds,destination,include_bundled)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(batch,row_index) DO NOTHING")
        .bind(batch).bind(row).bind(call.subscription).bind(call.meter).bind(timestamp.to_string())
        .bind(i64::from(call.seconds)).bind(shown).bind(include_bundled).execute(&mut **tx).await?;
    Ok(())
}

pub async fn finish(
    tx: &mut Transaction<'_, Postgres>,
    batch: Uuid,
    accepted: &[i32],
) -> Result<(), Problem> {
    sqlx::query("DELETE FROM evn_calls WHERE batch=$1 AND NOT(row_index=ANY($2))")
        .bind(batch)
        .bind(accepted)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE evn_calls SET accepted=true WHERE batch=$1 AND NOT accepted")
        .bind(batch)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn a_refreshed_list_suppresses_recognisable_calls_even_when_the_last_digits_have_gone() {
        let list =
            Protection::parse("reviewed_on='2026-10-01'\ndestinations=['0800 1110111']").unwrap();
        assert!(list.current(date!(2026 - 12 - 31)));
        assert!(!list.current(date!(2027 - 01 - 01)));
        assert!(!list.current(date!(2026 - 09 - 30)));
        assert!(!list.safe_to_show("+498001110111"));
        assert!(!list.safe_to_show("+498001110xxx"));
        assert!(list.safe_to_show("+49301234567"));
        assert!(list.safe_to_show("+49301234xxx"));
        assert!(Protection::parse("reviewed_on='2026-10-01'\ndestinations=[]").is_err());
    }
}

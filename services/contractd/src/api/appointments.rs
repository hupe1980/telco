//! One case per field visit. Its binding, reports, responsibility decisions and award
//! are append-only. The case lock serializes new evidence with decisions and approval.
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json, extract::State, http::StatusCode};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, Postgres, Transaction};
use telco_core::{money, period, rules};
use telco_service::{
    auth::{Caller, Role},
    compensation::CompensationAward,
    facts::{Change, Payload, record},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

use super::{AppState, Body, Id, Params};

/// The `dataschema` of field evidence: the stack's `appointment@1` profile (TMF646).
pub use crate::profiles::APPOINTMENT as PROFILE;
/// The business zone every visit day is a day in.
const ZONE: &str = "Europe/Berlin";

// The stored kinds: what the case decides by, whatever the sender calls its events.
const AGREED: &str = "agreed";
const FAILED: &str = "failed";
const DONE: &str = "done";
const CALLED_OFF: &str = "called-off";

fn invalid() -> Problem {
    Problem::invalid(
        "appointment.invalid",
        "Termin, Tarifbeleg oder Besuchsmeldung ungültig.",
    )
}
fn conflict() -> Problem {
    Problem::conflict(
        "appointment.conflict",
        "Die Angaben widersprechen dem gespeicherten Fallstand.",
    )
}
fn missing() -> Problem {
    Problem::not_found("Terminfall")
}
fn bounded(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}
/// The profile's `Instant`: RFC 3339 in UTC, ending in `Z`.
fn instant(s: &str) -> bool {
    s.ends_with('Z')
        && time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).is_ok()
}
fn hhmm(s: &str) -> bool {
    s.len() == 5
        && s.as_bytes()[2] == b':'
        && s.as_bytes()[..2].iter().all(u8::is_ascii_digit)
        && s.as_bytes()[3..].iter().all(u8::is_ascii_digit)
        && &s[..2] < "24"
        && &s[3..] < "60"
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    id: Uuid,
    subscription: Uuid,
    sender: Option<String>,
    monthly_fee: String,
    tariff_reference: String,
}

#[derive(sqlx::FromRow, Serialize)]
pub(super) struct Case {
    id: Uuid,
    subscription: Uuid,
    account: Uuid,
    sender: String,
    #[serde(with = "money::cents")]
    monthly_fee: Decimal,
    tariff_reference: String,
    registered_by: String,
    #[serde(with = "period::date_str")]
    registered_on: Date,
    evidence: Value,
    decision: Option<Value>,
    #[serde(with = "period::opt_date_str")]
    approved_on: Option<Date>,
    approved_by: Option<String>,
    #[serde(skip)]
    approved_amount: Option<Decimal>,
    #[serde(skip)]
    approved_rule: Option<String>,
    #[sqlx(skip)]
    decision_dates: Vec<String>,
    #[sqlx(skip)]
    state: &'static str,
    #[sqlx(skip)]
    #[serde(with = "money::opt_cents")]
    amount: Option<Decimal>,
    #[sqlx(skip)]
    rule: Option<String>,
    /// Where an approved credit stands at the account system. Asked only for one case.
    #[sqlx(skip)]
    booking_status: Option<&'static str>,
    /// The name the account system knows the credit by.
    #[sqlx(skip)]
    reference: Option<String>,
}

fn dates_for(reports: &[Value], kind: &str) -> std::collections::BTreeSet<String> {
    reports
        .iter()
        .filter(|r| r["kind"] == kind)
        .filter_map(|r| r["data"]["on"].as_str().map(str::to_owned))
        .collect()
}

/// Whether the sender's order cannot be trusted: sequences are compared as text (`CloudEvents`
/// `sequence`), which is the numeric order only at equal length, and one sequence must not
/// carry two different reports.
fn ambiguous_order(reports: &[Value]) -> bool {
    let sequenced: Vec<(&str, &Value)> = reports
        .iter()
        .filter_map(|r| r["sequence"].as_str().map(|s| (s, r)))
        .collect();
    let lengths: std::collections::BTreeSet<usize> =
        sequenced.iter().map(|(s, _)| s.len()).collect();
    lengths.len() > 1
        || sequenced.windows(2).any(|w| {
            w[0].0 == w[1].0
                && (w[0].1["kind"] != w[1].1["kind"] || w[0].1["data"] != w[1].1["data"])
        })
}

/// A call-off decides alone: beside a failed or done visit, or told two ways, it needs a
/// finding. The day called off is the latest agreement's day, in the sender's order
/// (`sequence`, then the order recorded). The provider's side (the firm or its client) calling off that day missed the
/// appointment; the customer calling off is the customer's own doing; a call-off that does
/// not say who and when, or that falls on another day, needs a finding.
fn called_off(reports: &[Value], agreed_on: Option<&str>) -> (&'static str, Option<Date>) {
    let mut calloffs = reports.iter().filter(|r| r["kind"] == CALLED_OFF);
    let Some(first) = calloffs.next() else {
        return ("review", None);
    };
    let told = |r: &Value| (r["data"]["on"].clone(), r["data"]["by"].clone());
    if reports
        .iter()
        .any(|r| r["kind"] == FAILED || r["kind"] == DONE)
        || calloffs.any(|r| told(r) != told(first))
        || reports
            .iter()
            .any(|r| r["kind"] == CALLED_OFF && r["data"]["disputed"] == true)
        || first["data"]["cancelled_at"].as_str().is_none()
        || !matches!(first["data"]["responsible"], Value::Null)
            && first["data"]["responsible"] != first["data"]["by"]
    {
        return ("review", None);
    }
    match (first["data"]["by"].as_str(), agreed_on) {
        (Some("customer"), _) => ("closed", None),
        (Some("firm" | "client"), Some(day)) if first["data"]["on"].as_str() == Some(day) => {
            ("proposed", period::parse_date(day).ok())
        }
        _ => ("review", None),
    }
}

/// An incident date needs both an agreement and a failed visit, or a call-off of the agreed
/// day. The operator resolves conflicting dates or accounts before an award can use the
/// rule for a specific day.
fn assessment(
    reports: &[Value],
    decision: Option<&Value>,
) -> (&'static str, Option<Date>, Vec<String>) {
    // The sender's order: by `sequence`, reports without one after them as recorded.
    let mut ordered = reports.to_vec();
    ordered.sort_by(|a, b| {
        let key = |r: &Value| {
            (
                r["sequence"].is_null(),
                r["sequence"].as_str().map(str::to_owned),
            )
        };
        key(a).cmp(&key(b))
    });
    let reports = ordered.as_slice();
    let agreed = dates_for(reports, AGREED);
    let failed = dates_for(reports, FAILED);
    let agreed_on = reports
        .iter()
        .rev()
        .find(|r| r["kind"] == AGREED)
        .and_then(|r| r["data"]["on"].as_str());
    let calloff = reports.iter().any(|r| r["kind"] == CALLED_OFF);
    let mut candidates: std::collections::BTreeSet<String> =
        agreed.intersection(&failed).cloned().collect();
    if calloff {
        candidates.extend(agreed_on.map(str::to_owned));
    }
    let candidates: Vec<String> = candidates.into_iter().collect();
    let complete = reports.iter().any(|r| r["kind"] == DONE);
    if let Some(d) = decision {
        let date = d["incident_on"]
            .as_str()
            .and_then(|s| period::parse_date(s).ok());
        return (
            if d["provider_responsible"] == true {
                "proposed"
            } else {
                "closed"
            },
            date,
            candidates,
        );
    }
    if ambiguous_order(reports) {
        return ("review", None, candidates);
    }
    if calloff {
        let (state, incident) = called_off(reports, agreed_on);
        return (state, incident, candidates);
    }
    if failed.is_empty() || candidates.is_empty() {
        return (
            if !agreed.is_empty() && !failed.is_empty() {
                "review"
            } else if failed.is_empty() && complete {
                "closed"
            } else {
                "awaiting-evidence"
            },
            None,
            candidates,
        );
    }
    if complete || agreed.len() != 1 || failed.len() != 1 {
        return ("review", None, candidates);
    }
    let failures = reports.iter().filter(|r| r["kind"] == FAILED);
    let responsible = failures
        .clone()
        .next()
        .and_then(|r| r["data"]["responsible"].as_str());
    let conflict = failures
        .clone()
        .any(|r| r["data"]["disputed"] == true || r["data"]["responsible"].as_str() != responsible);
    let state = match (conflict, responsible) {
        (false, Some("firm" | "client" | "nobody")) => "proposed",
        (false, Some("customer")) => "closed",
        _ => "review",
    };
    (state, period::parse_date(&candidates[0]).ok(), candidates)
}

impl Case {
    fn reports(&self) -> &[Value] {
        self.evidence.as_array().map_or(&[], Vec::as_slice)
    }
    fn assessed(mut self) -> Self {
        let (state, incident, dates) = assessment(self.reports(), self.decision.as_ref());
        self.decision_dates = dates;
        if let Some(amount) = self.approved_amount {
            self.state = "approved";
            self.amount = Some(amount);
            self.rule = self.approved_rule.clone();
            return self;
        }
        self.state = state;
        if state == "proposed" {
            if let Some(amount) =
                incident.and_then(|on| rules::missed_appointment(on, self.monthly_fee))
            {
                self.amount = Some(amount);
                self.rule = Some(rules::TKG_58_4_APPOINTMENT.id.to_owned());
            } else {
                self.state = "review";
            }
        }
        self
    }
}

async fn locked(s: &AppState, id: Uuid) -> Result<Transaction<'_, Postgres>, Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 58))")
        .bind(id.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
async fn load(c: &mut PgConnection, id: Uuid) -> Result<Case, Problem> {
    Ok(
        sqlx::query_as::<_, Case>("SELECT * FROM appointment_details WHERE id=$1")
            .bind(id)
            .fetch_optional(c)
            .await?
            .ok_or_else(missing)?
            .assessed(),
    )
}

pub(super) async fn register(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Body(b): Body<Binding>,
) -> Result<Json<Case>, Problem> {
    let fee = money::parse_amount(&b.monthly_fee).map_err(|_| invalid())?;
    if fee.is_sign_negative()
        || fee.round_dp(2) != fee
        || !bounded(&b.tariff_reference, 200)
        || b.id.is_nil()
    {
        return Err(invalid());
    }
    let sender = b.sender.as_deref().unwrap_or(&c.name);
    if sender != c.name
        && !s
            .hub
            .keys
            .named(sender)
            .is_some_and(|k| matches!(k.role, Role::Integration | Role::Field))
    {
        return Err(invalid());
    }
    let mut tx = locked(&s, b.id).await?;
    let (account, consumer): (Uuid, bool) = sqlx::query_as(
        "SELECT c.billing_account_id, c.consumer FROM subscriptions s
         JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1",
    )
    .bind(b.subscription)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Problem::not_found("Anschluss"))?;
    if !consumer {
        return Err(Problem::invalid(
            "appointment.ineligible",
            "Dieser Ablauf unterstützt Verbraucherverträge mit gleichbleibendem Monatsentgelt.",
        ));
    }
    sqlx::query(
        "INSERT INTO appointment_cases
            (id,subscription,account,sender,monthly_fee,tariff_reference,registered_by,registered_on)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(id) DO NOTHING",
    )
        .bind(b.id)
        .bind(b.subscription)
        .bind(account)
        .bind(sender)
        .bind(fee)
        .bind(&b.tariff_reference)
        .bind(&c.name)
        .bind(s.today())
        .execute(&mut *tx).await?;
    let case = load(&mut tx, b.id).await?;
    if case.subscription != b.subscription
        || case.sender != sender
        || case.monthly_fee != fee
        || case.tariff_reference != b.tariff_reference
    {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(Json(case))
}
#[derive(Deserialize)]
pub(super) struct Page {
    before: Option<Uuid>,
}
pub(super) async fn list(
    State(s): State<AppState>,
    Params(p): Params<Page>,
) -> Result<Json<Vec<Case>>, Problem> {
    let rows = sqlx::query_as::<_, Case>(
        "SELECT * FROM appointment_details WHERE ($1::uuid IS NULL OR id<$1)
         ORDER BY id DESC LIMIT 50",
    )
    .bind(p.before)
    .fetch_all(&s.pool)
    .await?;
    Ok(Json(rows.into_iter().map(Case::assessed).collect()))
}
pub(super) async fn get(State(s): State<AppState>, Id(id): Id) -> Result<Json<Case>, Problem> {
    let mut case = load(&mut *s.pool.acquire().await?, id).await?;
    if case.approved_on.is_some() {
        let answer = match &s.billing {
            Some(peer) => peer.accepted(&awarded(&s, id).await?).await,
            None => Err(()),
        };
        (case.booking_status, case.reference) = match answer {
            Ok(Some(reference)) => (Some("posted"), Some(reference)),
            Ok(None) => (Some("pending"), None),
            Err(()) => (Some("unavailable"), None),
        };
    }
    Ok(Json(case))
}

/// A `CloudEvent` carrying field evidence. Routed by `dataschema`, never by `type`; other
/// extension attributes are ignored.
#[derive(Deserialize)]
pub(super) struct Evidence {
    specversion: String,
    id: String,
    source: String,
    #[serde(rename = "type")]
    kind: String,
    subject: Option<String>,
    dataschema: Option<String>,
    datacontenttype: Option<String>,
    /// The sender's order among the reports of one reference (`CloudEvents` `sequence`).
    sequence: Option<String>,
    data: Value,
}

/// `appointment@1`, member for member. Presence matters to the profile's conditions, so
/// every optional member stays an `Option`. A role contract is read tolerantly: a member the
/// profile gained after this reader is ignored and never stored.
#[derive(Deserialize)]
struct Visit {
    profile: String,
    client_reference: String,
    appointment: Option<VisitId>,
    status: Status,
    on: ZonedDate,
    from: Option<String>,
    until: Option<String>,
    half_day: Option<HalfDay>,
    performer: Option<String>,
    reason: Option<String>,
    cancelled_at: Option<String>,
    cancelled_by: Option<Canceller>,
    responsible: Option<Party>,
    disputed: Option<bool>,
    // Sender detail beyond the profile: checked for shape, never stored.
    extensions: Option<std::collections::BTreeMap<String, serde_json::Map<String, Value>>>,
}
#[derive(Deserialize)]
struct VisitId {
    id: String,
}
#[derive(Deserialize)]
struct ZonedDate {
    #[serde(with = "period::date_str")]
    date: Date,
    zone: String,
}
#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Status {
    Confirmed,
    Completed,
    Failed,
    Cancelled,
}
#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Party {
    Firm,
    Client,
    Customer,
    Nobody,
}
/// Who called a visit off: the firm that was to come, its client (the provider that ordered
/// the visit) or the customer.
#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Canceller {
    Firm,
    Client,
    Customer,
}
#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum HalfDay {
    Morning,
    Afternoon,
}

/// One accepted report as stored: the kind the case decides by and the profile's facts.
#[derive(Serialize)]
struct Report {
    #[serde(serialize_with = "period::date_str::serialize")]
    on: Date,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    half_day: Option<HalfDay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    performer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    /// Who called the visit off (`cancelled_by`); a call-off only.
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<Canceller>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancelled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    responsible: Option<Party>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    disputed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    appointment: Option<String>,
}

/// An extension name as the profile allows it: dotted lowercase labels (`de.fieldlink`).
fn extension_name(name: &str) -> bool {
    name.split('.').all(|label| {
        label.starts_with(|c: char| c.is_ascii_lowercase())
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    })
}

fn refused(code: &'static str, detail: &str, fix: &str, at: &str) -> Problem {
    Problem::invalid(code, detail).fix(fix).pointer(at)
}

impl Evidence {
    /// The stored kind and report, or the first refusal in the order a sender fixes them:
    /// the profile, its shape, the case, the zone, the status, then the profile's rules.
    fn accept(&self, case: Uuid, today: Date) -> Result<(&'static str, Report), Problem> {
        self.envelope()?;
        let a: Visit =
            telco_service::extract::typed(self.data.clone(), "/data", "appointment.invalid")?;
        let case = case.to_string();
        if a.client_reference != case || self.subject.as_deref() != Some(case.as_str()) {
            return Err(refused(
                "appointment.subject",
                "Der Nachweis nennt einen anderen Terminfall.",
                "subject und data.client_reference auf die Fall-ID aus dem Pfad setzen.",
                "/data/client_reference",
            ));
        }
        if a.on.zone != ZONE {
            return Err(refused(
                "appointment.zone",
                "Besuchstage werden in Europe/Berlin angegeben.",
                "on.zone auf Europe/Berlin setzen und den Tag dort bestimmen.",
                "/data/on/zone",
            ));
        }
        let kind = match a.status {
            Status::Confirmed => AGREED,
            Status::Completed => DONE,
            Status::Failed => FAILED,
            Status::Cancelled => CALLED_OFF,
        };
        let cancelled = a.status == Status::Cancelled;
        let visit = a.appointment.map(|v| v.id);
        let valid = a.profile == "appointment@1"
            && a.extensions
                .iter()
                .flatten()
                .all(|(k, _)| extension_name(k))
            && visit.as_ref().is_none_or(|v| bounded(v, 128))
            && a.performer.as_ref().is_none_or(|s| bounded(s, 120))
            && a.reason.as_ref().is_none_or(|s| bounded(s, 200))
            && a.from.as_deref().is_none_or(hhmm)
            && a.until.as_deref().is_none_or(hhmm)
            && !matches!((&a.from, &a.until), (Some(f), Some(u)) if f >= u)
            && (a.half_day.is_none() || a.from.is_none() && a.until.is_none())
            && a.cancelled_at.as_deref().is_none_or(instant)
            && (cancelled || a.cancelled_at.is_none() && a.cancelled_by.is_none())
            && match a.status {
                // The agreed day and slot; a call-off names the agreed day it calls off,
                // which may lie ahead, and may repeat the slot.
                Status::Confirmed => {
                    a.reason.is_none() && a.responsible.is_none() && a.disputed.is_none()
                }
                Status::Cancelled => a.responsible.is_none() && a.disputed.is_none(),
                // What happened on a visit day: no slot, never in the future.
                Status::Completed | Status::Failed => {
                    a.from.is_none()
                        && a.until.is_none()
                        && a.half_day.is_none()
                        && a.on.date <= today
                }
            };
        if !valid {
            return Err(invalid().pointer("/data"));
        }
        Ok((
            kind,
            Report {
                on: a.on.date,
                from: a.from,
                until: a.until,
                half_day: a.half_day,
                performer: a.performer,
                reason: a.reason,
                by: a.cancelled_by,
                cancelled_at: a.cancelled_at,
                responsible: a.responsible,
                disputed: a.disputed.unwrap_or(false),
                appointment: visit,
            },
        ))
    }

    /// The envelope: the profile, its shape and the sequence.
    fn envelope(&self) -> Result<(), Problem> {
        if self.dataschema.as_deref() != Some(PROFILE) {
            return Err(refused(
                "appointment.dataschema",
                "Terminnachweise werden nur im Profil appointment@1 angenommen.",
                "dataschema auf urn:open-utility-stack:appointment:1 setzen und data als appointment@1 senden.",
                "/dataschema",
            ));
        }
        if self.specversion != "1.0"
            || !bounded(&self.id, 200)
            || !bounded(&self.source, 255)
            || !bounded(&self.kind, 255)
            || self
                .datacontenttype
                .as_deref()
                .is_some_and(|t| t != "application/json")
        {
            return Err(invalid().pointer(""));
        }
        if self
            .sequence
            .as_deref()
            .is_some_and(|q| q.is_empty() || q.len() > 32 || !q.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(refused(
                "appointment.sequence",
                "Die Reihenfolge eines Nachweises (sequence) besteht aus 1 bis 32 Ziffern.",
                "sequence je client_reference fortlaufend und mit führenden Nullen gleich lang senden, z. B. 0001.",
                "/sequence",
            ));
        }
        Ok(())
    }
}
pub(super) async fn evidence(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(e): Body<Evidence>,
) -> Result<Response, Problem> {
    let (kind, report) = e.accept(id, s.today())?;
    let report = serde_json::to_value(report).map_err(|_| invalid())?;
    let mut tx = locked(&s, id).await?;
    let (sender, approved): (String, bool) = sqlx::query_as(
        "SELECT sender,EXISTS(SELECT FROM appointment_awards WHERE id=$1)
         FROM appointment_cases WHERE id=$1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(missing)?;
    if c.role != Role::Operator && c.name != sender {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "appointment.sender",
            "Für diesen Termin ist ein anderer Absender hinterlegt.",
        ));
    }
    let inserted = sqlx::query(
        "INSERT INTO appointment_evidence(case_id,actor,source,message_id,kind,event_type,data,recorded_on,sequence)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(actor,source,message_id) DO NOTHING",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&e.source)
    .bind(&e.id)
    .bind(kind)
    .bind(&e.kind)
    .bind(&report)
    .bind(s.today())
    .bind(&e.sequence)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        let same: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM appointment_evidence WHERE actor=$1 AND source=$2
             AND message_id=$3 AND case_id=$4 AND kind=$5 AND event_type=$6 AND data=$7
             AND sequence IS NOT DISTINCT FROM $8)",
        )
        .bind(&c.name)
        .bind(&e.source)
        .bind(&e.id)
        .bind(id)
        .bind(kind)
        .bind(&e.kind)
        .bind(&report)
        .bind(&e.sequence)
        .fetch_one(&mut *tx)
        .await?;
        if !same {
            return Err(conflict());
        }
    } else if approved {
        return Err(conflict());
    }
    let response = if c.role == Role::Operator {
        Json(load(&mut tx, id).await?).into_response()
    } else {
        Json(serde_json::json!({"id":id,"received":true})).into_response()
    };
    tx.commit().await?;
    Ok(response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    provider_responsible: bool,
    #[serde(default, with = "period::opt_date_str")]
    incident_on: Option<Date>,
    reason: String,
}
pub(super) async fn decide(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Body(d): Body<Decision>,
) -> Result<Json<Case>, Problem> {
    if !bounded(&d.reason, 500) {
        return Err(invalid());
    }
    let mut tx = locked(&s, id).await?;
    let previous = load(&mut tx, id).await?;
    let dates = &previous.decision_dates;
    let incident_on = match (d.incident_on, dates.as_slice(), d.provider_responsible) {
        (Some(date), _, _) if dates.contains(&period::iso(date)) => Some(date),
        (None, [only], true) => period::parse_date(only).ok(),
        (None, _, false)
            if !dates.is_empty()
                || matches!(previous.state, "review" | "closed")
                    && previous
                        .reports()
                        .iter()
                        .any(|r| r["kind"] == FAILED || r["kind"] == CALLED_OFF) =>
        {
            None
        }
        _ => return Err(conflict()),
    };
    if let Some(old) = &previous.decision {
        if old["provider_responsible"] == d.provider_responsible
            && old["reason"] == d.reason
            && old["incident_on"]
                .as_str()
                .and_then(|v| period::parse_date(v).ok())
                == incident_on
        {
            return Ok(Json(previous));
        }
        return Err(conflict());
    }
    if previous.approved_on.is_some() {
        return Err(conflict());
    }
    sqlx::query(
        "INSERT INTO appointment_decisions
            (case_id,through_seq,provider_responsible,reason,actor,decided_on,incident_on)
         SELECT $1,max(seq),$2,$3,$4,$5,$6 FROM appointment_evidence WHERE case_id=$1",
    )
    .bind(id)
    .bind(d.provider_responsible)
    .bind(d.reason)
    .bind(c.name)
    .bind(s.today())
    .bind(incident_on)
    .execute(&mut *tx)
    .await?;
    let case = load(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(case))
}
pub(super) async fn approve(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Json<Case>, Problem> {
    let mut tx = locked(&s, id).await?;
    let case = load(&mut tx, id).await?;
    if case.approved_on.is_some() {
        return Ok(Json(case));
    }
    let amount = case.amount.ok_or_else(conflict)?;
    let today = s.today();
    sqlx::query(
        "INSERT INTO appointment_awards (id,amount,rule,approved_on,approved_by)
         VALUES($1,$2,$3,$4,$5)",
    )
    .bind(id)
    .bind(amount)
    .bind(rules::TKG_58_4_APPOINTMENT.id)
    .bind(today)
    .bind(&c.name)
    .execute(&mut *tx)
    .await?;
    record(
        &mut tx,
        Change {
            subject: format!("subscription/{}", case.subscription),
            kind: "appointment-credit-approved",
            business_date: today,
            effective_on: None,
            actor: &c.name,
            dedup: Some(format!("appointment-credit:{id}")),
            event: Payload::of(&telco_events::subscription::AppointmentCreditApproved {
                id: case.subscription,
                case_id: id,
            }),
        },
    )
    .await?;
    let approved = load(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(approved))
}
pub(super) async fn award(
    State(s): State<AppState>,
    Id(id): Id,
) -> Result<Json<CompensationAward>, Problem> {
    Ok(Json(awarded(&s, id).await?))
}
async fn awarded(s: &AppState, id: Uuid) -> Result<CompensationAward, Problem> {
    let (subscription, account, amount, approved_on, rule): (Uuid, Uuid, Decimal, Date, String) =
        sqlx::query_as(
            "SELECT c.subscription,c.account,a.amount,a.approved_on,a.rule
         FROM appointment_awards a JOIN appointment_cases c ON c.id=a.id WHERE a.id=$1",
        )
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(missing)?;
    Ok(CompensationAward {
        id,
        subscription,
        account,
        amount,
        approved_on,
        rule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::date;

    fn report(kind: &str, party: &str, disputed: bool) -> Value {
        json!({"kind":kind,"data":{"on":"2026-11-04","responsible":party,"disputed":disputed}})
    }
    #[test]
    fn reported_facts_are_order_independent_and_conflicts_need_a_finding() {
        let agreement = report(AGREED, "", false);
        let failed = report(FAILED, "firm", false);
        let customer = report(FAILED, "customer", false);
        let disputed = report(FAILED, "firm", true);
        let resolved = json!({"provider_responsible":true,"incident_on":"2026-11-04"});
        let check = |rows: &[Value], decision: Option<&Value>| assessment(rows, decision).0;
        assert_eq!(
            check(std::slice::from_ref(&failed), None),
            "awaiting-evidence"
        );
        assert_eq!(
            check(&[failed.clone(), agreement.clone()], None),
            "proposed"
        );
        assert_eq!(
            check(&[agreement.clone(), customer.clone()], None),
            "closed"
        );
        assert_eq!(
            check(&[agreement.clone(), failed.clone(), customer], None),
            "review"
        );
        assert_eq!(
            check(&[agreement.clone(), disputed.clone()], None),
            "review"
        );
        assert_eq!(
            check(&[agreement.clone(), disputed], Some(&resolved)),
            "proposed"
        );
        assert_eq!(
            check(
                &[agreement.clone(), failed.clone(), report(DONE, "", false)],
                None
            ),
            "review"
        );
        assert_eq!(
            check(&[agreement.clone(), report(FAILED, "nobody", false)], None),
            "proposed"
        );
        assert_eq!(
            check(&[agreement.clone(), report(FAILED, "unknown", false)], None),
            "review"
        );
        assert_eq!(
            check(
                &[
                    agreement.clone(),
                    failed.clone(),
                    report(FAILED, "nobody", false)
                ],
                None
            ),
            "review"
        );
        let mut moved = agreement.clone();
        moved["data"]["on"] = json!("2026-11-05");
        assert_eq!(check(&[failed.clone(), moved.clone()], None), "review");
        let mut other = failed.clone();
        other["data"]["on"] = json!("2026-11-05");
        let reports = [failed, agreement, moved, other];
        assert_eq!(
            assessment(&reports, None),
            (
                "review",
                None,
                vec!["2026-11-04".into(), "2026-11-05".into()]
            )
        );
        assert_eq!(
            assessment(&reports, Some(&resolved)).1,
            Some(date!(2026 - 11 - 04))
        );
    }
    const CASE: &str = "7d1c2b9e-0a4f-4c55-8e3b-6f2a9d1e4b77";
    const TODAY: Date = date!(2026 - 11 - 04);

    fn event(data: Value) -> Evidence {
        Evidence {
            specversion: "1.0".into(),
            id: "message".into(),
            source: "urn:field".into(),
            kind: "de.fieldlink.visit.failed".into(),
            subject: Some(CASE.into()),
            dataschema: Some(PROFILE.into()),
            datacontenttype: None,
            sequence: None,
            data,
        }
    }
    fn code(e: &Evidence) -> &'static str {
        match e.accept(CASE.parse().unwrap(), TODAY) {
            Ok(_) => "accepted",
            Err(p) => p.code(),
        }
    }
    /// The stack's own example and invalid cases (`contracts/profiles/appointment@1.*`).
    fn example() -> Value {
        serde_json::from_str(include_str!(
            "../../../../schemas/profiles/appointment@1.example.json"
        ))
        .unwrap()
    }

    #[test]
    fn the_profile_example_is_accepted_and_every_invalid_case_refused() {
        let (kind, report) = event(example())
            .accept(CASE.parse().unwrap(), TODAY)
            .unwrap();
        assert_eq!(kind, FAILED);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-04","performer":"Elektro Muster GmbH","reason":"Niemand angetroffen.",
                   "responsible":"customer","appointment":"visit-3301"})
        );
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../schemas/profiles/appointment@1.invalid.json"
        ))
        .unwrap();
        // A member the profile does not know is refused by the schema but ignored by a
        // tolerant reader: those cases bind producers only.
        for case in cases.iter().filter(|c| c["for"] != "producer") {
            let mut data = example();
            for (k, v) in case["set"].as_object().into_iter().flatten() {
                data[k] = v.clone();
            }
            for k in case["drop"].as_array().into_iter().flatten() {
                data.as_object_mut().unwrap().remove(k.as_str().unwrap());
            }
            assert_ne!(code(&event(data)), "accepted", "{}", case["why"]);
        }
    }

    #[test]
    fn routes_by_dataschema_and_binds_the_case() {
        let mut esales = event(json!({"on":"2026-11-04","responsible":"firm"}));
        esales.kind = "de.esales.montage.gescheitert".into();
        esales.dataschema = None;
        assert_eq!(code(&esales), "appointment.dataschema");
        let mut other = event(example());
        other.dataschema = Some("urn:open-utility-stack:order:1".into());
        assert_eq!(code(&other), "appointment.dataschema");
        let mut subject = event(example());
        subject.subject = Some("appointment/7d1c2b9e-0a4f-4c55-8e3b-6f2a9d1e4b77".into());
        assert_eq!(code(&subject), "appointment.subject");
        subject.subject = None;
        assert_eq!(code(&subject), "appointment.subject");
        let mut foreign = example();
        foreign["client_reference"] = json!(Uuid::nil().to_string());
        let mut foreign = event(foreign);
        foreign.subject = Some(Uuid::nil().to_string());
        assert_eq!(code(&foreign), "appointment.subject");
        let mut zone = example();
        zone["on"]["zone"] = json!("Europe/Vienna");
        assert_eq!(code(&event(zone)), "appointment.zone");
        let mut bad = example();
        bad["performer"] = json!("x".repeat(121));
        let refusal = event(bad)
            .accept(CASE.parse().unwrap(), TODAY)
            .err()
            .unwrap();
        assert_eq!(refusal.code(), "appointment.invalid");
        assert_eq!(serde_json::to_value(&refusal).unwrap()["pointer"], "/data");
        let mut json = event(example());
        json.datacontenttype = Some("application/xml".into());
        assert_eq!(code(&json), "appointment.invalid");
    }

    #[test]
    fn unknown_members_are_ignored_and_never_stored() {
        let mut later = example();
        later["firm"] = json!("Alt");
        later["appointment"]["crew"] = json!("B-2");
        later["on"]["offset"] = json!("+01:00");
        let (kind, report) = event(later).accept(CASE.parse().unwrap(), TODAY).unwrap();
        assert_eq!(kind, FAILED);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-04","performer":"Elektro Muster GmbH","reason":"Niemand angetroffen.",
                   "responsible":"customer","appointment":"visit-3301"})
        );
    }

    fn visit(status: &str, on: &str, extra: &Value) -> Evidence {
        let mut d = json!({"profile":"appointment@1","client_reference":CASE,"status":status,
                           "on":{"date":on,"zone":"Europe/Berlin"}});
        d.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        event(d)
    }

    #[test]
    fn a_call_off_is_stored_with_who_and_when_and_the_profile_rules_hold() {
        let accept = |e: Evidence| e.accept(CASE.parse().unwrap(), TODAY);
        let (kind, report) = accept(visit(
            "cancelled",
            "2026-11-04",
            &json!({"cancelled_at":"2026-11-04T06:15:00Z","cancelled_by":"firm","reason":"Monteur erkrankt."}),
        ))
        .unwrap();
        assert_eq!(kind, CALLED_OFF);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-04","reason":"Monteur erkrankt.","by":"firm",
                   "cancelled_at":"2026-11-04T06:15:00Z"})
        );
        // Neither who nor when: accepted, stored as told, and left to a finding.
        let (kind, report) = accept(visit("cancelled", "2026-11-04", &json!({}))).unwrap();
        assert_eq!(kind, CALLED_OFF);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-04"})
        );
        let refused = |e: Evidence| accept(e).err().map(|p| p.code());
        for (status, extra) in [
            ("cancelled", json!({"cancelled_at":"gestern"})),
            (
                "cancelled",
                json!({"cancelled_at":"2026-11-04T07:15:00+01:00"}),
            ),
            ("cancelled", json!({"cancelled_by":"dso"})),
            ("cancelled", json!({"responsible":"firm"})),
            ("cancelled", json!({"disputed":true})),
            ("cancelled", json!({"half_day":"morning","from":"08:00"})),
            ("failed", json!({"cancelled_by":"firm"})),
            ("completed", json!({"cancelled_at":"2026-11-04T06:15:00Z"})),
            ("confirmed", json!({"cancelled_by":"customer"})),
            ("confirmed", json!({"half_day":"morning","from":"08:00"})),
            ("confirmed", json!({"half_day":"evening"})),
        ] {
            assert_eq!(
                refused(visit(status, "2026-11-04", &extra)),
                Some("appointment.invalid"),
                "{status} {extra}"
            );
        }
        // A call-off names the agreed day it calls off, which may lie ahead, and may
        // repeat the slot.
        let (kind, report) = accept(visit(
            "cancelled",
            "2026-11-05",
            &json!({"half_day":"morning","cancelled_at":"2026-11-04T06:15:00Z","cancelled_by":"firm"}),
        ))
        .unwrap();
        assert_eq!(kind, CALLED_OFF);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-05","half_day":"morning","by":"firm","cancelled_at":"2026-11-04T06:15:00Z"})
        );
        let (kind, report) = accept(visit(
            "confirmed",
            "2026-11-06",
            &json!({"half_day":"afternoon"}),
        ))
        .unwrap();
        assert_eq!(kind, AGREED);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-06","half_day":"afternoon"})
        );
    }

    #[test]
    fn a_moved_visit_is_read_in_the_senders_order_whatever_the_arrival() {
        let agreed = |seq: &str, on: &str| json!({"kind":AGREED,"sequence":seq,"data":{"on":on}});
        let off = json!({"kind":CALLED_OFF,"sequence":"0003","data":{"on":"2026-11-12","by":"firm","cancelled_at":"2026-11-11T06:15:00Z"}});
        let first = agreed("0001", "2026-11-10");
        let moved = agreed("0002", "2026-11-12");
        let orders = [
            [&first, &moved, &off],
            [&first, &off, &moved],
            [&moved, &first, &off],
            [&moved, &off, &first],
            [&off, &first, &moved],
            [&off, &moved, &first],
        ];
        for rows in orders {
            let rows: Vec<Value> = rows.into_iter().cloned().collect();
            let (state, incident, _) = assessment(&rows, None);
            assert_eq!((state, incident), ("proposed", Some(date!(2026 - 11 - 12))));
        }
        // Without sequences, the order recorded decides as before: the last agreement.
        let unsequenced = |r: &Value| {
            let mut r = r.clone();
            r.as_object_mut().unwrap().remove("sequence");
            r
        };
        let rows: Vec<Value> = [&moved, &first, &off]
            .into_iter()
            .map(unsequenced)
            .collect();
        assert_eq!(assessment(&rows, None).0, "review");
    }

    #[test]
    fn an_order_that_text_cannot_decide_goes_to_review() {
        let agreed = |seq: &str, on: &str| json!({"kind":AGREED,"sequence":seq,"data":{"on":on}});
        let off = |seq: &str| json!({"kind":CALLED_OFF,"sequence":seq,"data":{"on":"2026-11-10","by":"firm","cancelled_at":"2026-11-09T06:15:00Z"}});
        // "10" sorts before "9" as text: unequal lengths are not an order.
        let rows = [
            agreed("9", "2026-11-12"),
            agreed("10", "2026-11-10"),
            off("11"),
        ];
        assert_eq!(assessment(&rows, None).0, "review");
        // One sequence, two different reports.
        let rows = [
            agreed("01", "2026-11-12"),
            agreed("01", "2026-11-10"),
            off("02"),
        ];
        assert_eq!(assessment(&rows, None).0, "review");
        // The same report twice under one sequence is not a conflict.
        let rows = [
            agreed("01", "2026-11-10"),
            agreed("01", "2026-11-10"),
            off("02"),
        ];
        assert_eq!(assessment(&rows, None).0, "proposed");
    }

    #[test]
    fn a_sequence_is_one_to_thirty_two_digits() {
        let with = |q: &str| {
            let mut e = visit(
                "confirmed",
                "2026-11-10",
                &json!({"from":"08:00","until":"12:00"}),
            );
            e.sequence = Some(q.into());
            code(&e)
        };
        assert_eq!(with("0001"), "accepted");
        assert_eq!(with(&"9".repeat(32)), "accepted");
        for bad in ["", "1a", "-1", " 1", &"9".repeat(33)] {
            assert_eq!(with(bad), "appointment.sequence", "{bad:?}");
        }
    }

    #[test]
    fn a_provider_call_off_of_the_agreed_day_is_a_missed_appointment() {
        let agreed = |on: &str| json!({"kind":AGREED,"data":{"on":on}});
        let off = |on: &str, by: &str| json!({"kind":CALLED_OFF,"data":{"on":on,"by":by,"cancelled_at":"2026-11-04T06:15:00Z"}});
        let day = Some(date!(2026 - 11 - 04));
        let check = |rows: &[Value]| {
            let (state, incident, _) = assessment(rows, None);
            (state, incident)
        };
        for by in ["firm", "client"] {
            assert_eq!(
                check(&[agreed("2026-11-04"), off("2026-11-04", by)]),
                ("proposed", day)
            );
            // Out of order: the agreement arrives after the call-off.
            assert_eq!(
                check(&[off("2026-11-04", by), agreed("2026-11-04")]),
                ("proposed", day)
            );
        }
        assert_eq!(
            check(&[agreed("2026-11-04"), off("2026-11-04", "customer")]),
            ("closed", None)
        );
        // The day called off is the latest agreement's day.
        assert_eq!(
            check(&[
                agreed("2026-11-03"),
                agreed("2026-11-04"),
                off("2026-11-04", "firm")
            ]),
            ("proposed", day)
        );
        assert_eq!(
            check(&[
                agreed("2026-11-04"),
                agreed("2026-11-06"),
                off("2026-11-04", "firm")
            ]),
            ("review", None)
        );
        // No agreement, or another day: a finding decides.
        assert_eq!(check(&[off("2026-11-04", "firm")]), ("review", None));
        assert_eq!(
            check(&[agreed("2026-11-05"), off("2026-11-04", "firm")]),
            ("review", None)
        );
        // Who or when missing: review.
        let mut anonymous = off("2026-11-04", "firm");
        anonymous["data"].as_object_mut().unwrap().remove("by");
        assert_eq!(check(&[agreed("2026-11-04"), anonymous]), ("review", None));
        let mut timeless = off("2026-11-04", "firm");
        timeless["data"]
            .as_object_mut()
            .unwrap()
            .remove("cancelled_at");
        assert_eq!(check(&[agreed("2026-11-04"), timeless]), ("review", None));
        // Told two ways, disputed, or beside a visit result: review.
        assert_eq!(
            check(&[
                agreed("2026-11-04"),
                off("2026-11-04", "firm"),
                off("2026-11-04", "customer")
            ]),
            ("review", None)
        );
        let mut disputed = off("2026-11-04", "firm");
        disputed["data"]["disputed"] = json!(true);
        assert_eq!(check(&[agreed("2026-11-04"), disputed]), ("review", None));
        let mut blamed = off("2026-11-04", "firm");
        blamed["data"]["responsible"] = json!("customer");
        assert_eq!(check(&[agreed("2026-11-04"), blamed]), ("review", None));
        assert_eq!(
            check(&[
                agreed("2026-11-04"),
                off("2026-11-04", "firm"),
                report(FAILED, "firm", false)
            ]),
            ("review", None)
        );
        assert_eq!(
            check(&[
                agreed("2026-11-04"),
                off("2026-11-04", "firm"),
                report(DONE, "", false)
            ]),
            ("review", None)
        );
        // The latest agreement's day is the day a finding can name.
        let rows = [agreed("2026-11-04"), off("2026-11-05", "firm")];
        assert_eq!(assessment(&rows, None).2, vec!["2026-11-04".to_owned()]);
    }

    #[test]
    fn statuses_map_to_kinds_and_results_must_have_occurred() {
        let kind = |e: Evidence| e.accept(CASE.parse().unwrap(), TODAY).map(|(k, _)| k).ok();
        let slot = json!({"from":"09:30","until":"11:00"});
        assert_eq!(kind(visit("confirmed", "2026-11-05", &slot)), Some(AGREED));
        assert_eq!(
            kind(visit("completed", "2026-11-04", &json!({}))),
            Some(DONE)
        );
        assert_eq!(
            kind(visit(
                "failed",
                "2026-11-04",
                &json!({"responsible":"firm","disputed":true})
            )),
            Some(FAILED)
        );
        assert_eq!(kind(visit("failed", "2026-11-05", &json!({}))), None);
        assert_eq!(
            kind(visit(
                "confirmed",
                "2026-11-05",
                &json!({"from":"11:00","until":"09:30"})
            )),
            None
        );
        assert_eq!(
            kind(visit("confirmed", "2026-11-05", &json!({"disputed":false}))),
            None
        );
        let (_, report) = visit(
            "failed",
            "2026-11-04",
            &json!({"extensions":{"de.fieldlink":{"job":"J-1"}}}),
        )
        .accept(CASE.parse().unwrap(), TODAY)
        .unwrap();
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({"on":"2026-11-04"})
        );
        assert_eq!(
            kind(visit(
                "failed",
                "2026-11-04",
                &json!({"extensions":{"De.x":{}}})
            )),
            None
        );
        assert_eq!(
            kind(visit(
                "failed",
                "2026-11-04",
                &json!({"extensions":{"de.x":1}})
            )),
            None
        );
    }
}

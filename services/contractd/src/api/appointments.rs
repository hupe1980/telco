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
    facts::{Change, Payload, record},
    finance::CompensationAward,
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

use super::{AppState, Body, Id, Params};

/// The `dataschema` of field evidence: the stack's `appointment@1` profile (TMF646).
pub const PROFILE: &str = "urn:open-utility-stack:appointment:1";
/// The business zone every visit day is a day in.
const ZONE: &str = "Europe/Berlin";

// The stored kinds: what the case decides by, whatever the sender calls its events.
const AGREED: &str = "agreed";
const FAILED: &str = "failed";
const DONE: &str = "done";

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
}

fn dates_for(reports: &[Value], kind: &str) -> std::collections::BTreeSet<String> {
    reports
        .iter()
        .filter(|r| r["kind"] == kind)
        .filter_map(|r| r["data"]["on"].as_str().map(str::to_owned))
        .collect()
}

/// An incident date needs both an agreement and a failed visit. The operator resolves
/// conflicting dates or accounts before an award can use the rule for a specific day.
fn assessment(
    reports: &[Value],
    decision: Option<&Value>,
) -> (&'static str, Option<Date>, Vec<String>) {
    let agreed = dates_for(reports, AGREED);
    let failed = dates_for(reports, FAILED);
    let candidates: Vec<String> = agreed.intersection(&failed).cloned().collect();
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
    let mut tx = s.pool.begin().await?;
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
    let mut c = s.pool.acquire().await?;
    Ok(Json(load(&mut c, id).await?))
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
    data: Value,
}

/// `appointment@1`, member for member. Presence matters to the profile's conditions, so
/// every optional member stays an `Option`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Visit {
    profile: String,
    client_reference: String,
    appointment: Option<VisitId>,
    status: Status,
    on: ZonedDate,
    from: Option<String>,
    until: Option<String>,
    performer: Option<String>,
    reason: Option<String>,
    responsible: Option<Party>,
    disputed: Option<bool>,
    // Sender detail beyond the profile: checked for shape, never stored.
    extensions: Option<std::collections::BTreeMap<String, serde_json::Map<String, Value>>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VisitId {
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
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
    performer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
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
            Status::Cancelled => {
                return Err(refused(
                    "appointment.cancelled",
                    "Abgesagte Termine nimmt der Terminfall nicht an.",
                    "Ob eine Absage als versäumter Termin gilt, prüft der Kundenservice am Fall.",
                    "/data/status",
                ));
            }
        };
        let agreed = a.status == Status::Confirmed;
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
            && if agreed {
                a.reason.is_none() && a.responsible.is_none() && a.disputed.is_none()
            } else {
                a.from.is_none() && a.until.is_none() && a.on.date <= today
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
                performer: a.performer,
                reason: a.reason,
                responsible: a.responsible,
                disputed: a.disputed.unwrap_or(false),
                appointment: visit,
            },
        ))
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
        "INSERT INTO appointment_evidence(case_id,actor,source,message_id,kind,event_type,data,recorded_on)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(actor,source,message_id) DO NOTHING",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&e.source)
    .bind(&e.id)
    .bind(kind)
    .bind(&e.kind)
    .bind(&report)
    .bind(s.today())
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 0 {
        let same: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM appointment_evidence WHERE actor=$1 AND source=$2
             AND message_id=$3 AND case_id=$4 AND kind=$5 AND event_type=$6 AND data=$7)",
        )
        .bind(&c.name)
        .bind(&e.source)
        .bind(&e.id)
        .bind(id)
        .bind(kind)
        .bind(&e.kind)
        .bind(&report)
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
                    && previous.reports().iter().any(|r| r["kind"] == FAILED) =>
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
    let (subscription, account, amount, approved_on, rule): (Uuid, Uuid, Decimal, Date, String) =
        sqlx::query_as(
            "SELECT c.subscription,c.account,a.amount,a.approved_on,a.rule
         FROM appointment_awards a JOIN appointment_cases c ON c.id=a.id WHERE a.id=$1",
        )
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(missing)?;
    Ok(Json(CompensationAward {
        id,
        subscription,
        account,
        amount,
        approved_on,
        rule,
    }))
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
        for case in cases {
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
        let mut cancelled = example();
        cancelled["status"] = json!("cancelled");
        assert_eq!(code(&event(cancelled)), "appointment.cancelled");
        let mut unknown = example();
        unknown["firm"] = json!("Alt");
        let refusal = event(unknown)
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
    fn statuses_map_to_kinds_and_results_must_have_occurred() {
        let visit = |status: &str, on: &str, extra: Value| {
            let mut d = json!({"profile":"appointment@1","client_reference":CASE,"status":status,
                               "on":{"date":on,"zone":"Europe/Berlin"}});
            d.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            event(d)
        };
        let kind = |e: Evidence| e.accept(CASE.parse().unwrap(), TODAY).map(|(k, _)| k).ok();
        let slot = json!({"from":"09:30","until":"11:00"});
        assert_eq!(kind(visit("confirmed", "2026-11-05", slot)), Some(AGREED));
        assert_eq!(
            kind(visit("completed", "2026-11-04", json!({}))),
            Some(DONE)
        );
        assert_eq!(
            kind(visit(
                "failed",
                "2026-11-04",
                json!({"responsible":"firm","disputed":true})
            )),
            Some(FAILED)
        );
        assert_eq!(kind(visit("failed", "2026-11-05", json!({}))), None);
        assert_eq!(
            kind(visit(
                "confirmed",
                "2026-11-05",
                json!({"from":"11:00","until":"09:30"})
            )),
            None
        );
        assert_eq!(
            kind(visit("confirmed", "2026-11-05", json!({"disputed":false}))),
            None
        );
        let (_, report) = visit(
            "failed",
            "2026-11-04",
            json!({"extensions":{"de.fieldlink":{"job":"J-1"}}}),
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
                json!({"extensions":{"De.x":{}}})
            )),
            None
        );
        assert_eq!(
            kind(visit(
                "failed",
                "2026-11-04",
                json!({"extensions":{"de.x":1}})
            )),
            None
        );
    }
}

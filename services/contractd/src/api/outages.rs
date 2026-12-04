//! Residential fibre outage claims, evidence review and the frozen finance handoff.
use super::{AppState, Body, Params};
use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::PathRejection},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction};
use telco_core::{Decimal, period, rules};
use telco_service::{
    auth::{Caller, Role},
    facts::{Change, Payload, record},
    finance::{CompensationAward, CompensationReceipt},
    problem::Problem,
};
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/outage-cases", get(list))
        .route("/outage-claims/{request}", get(claim_lookup))
        .route("/outage-cases/{case}", get(operator_case))
        .route("/outage-cases/{case}/claims/{request}", put(operator_claim))
        .route("/outage-cases/{case}/reviews/{revision}", put(review))
        .route("/outage-cases/{case}/approval", post(approve))
        .route("/outage-cases/{case}/award", get(award))
        .route(
            "/selfcare/subscriptions/{id}/outages/{case}",
            get(customer_case),
        )
        .route(
            "/selfcare/subscriptions/{id}/outages/{case}/claims/{request}",
            get(customer_claim_receipt).put(customer_claim),
        )
}
type Route<T> = Result<Path<T>, PathRejection>;
fn missing() -> Problem {
    Problem::new(
        axum::http::StatusCode::NOT_FOUND,
        "not-found",
        "Störungsfall nicht gefunden.",
    )
}
fn conflict() -> Problem {
    Problem::conflict(
        "outage.conflict",
        "Die Eingabe widerspricht dem gespeicherten Fallstand. Bitte prüfen Sie die aktuelle Fassung.",
    )
}
fn invalid() -> Problem {
    Problem::invalid(
        "outage.invalid",
        "Bitte prüfen Sie die Zeitangaben, Beträge und Nachweise.",
    )
}
fn bounded(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
fn instant(s: &str) -> Result<OffsetDateTime, Problem> {
    OffsetDateTime::parse(s, &Rfc3339).map_err(|_| invalid())
}

pub(super) async fn validate_stamp(
    db: &mut PgConnection,
    stamp: &str,
    day: Date,
    now: OffsetDateTime,
) -> Result<(), Problem> {
    let at = instant(stamp)?;
    if at > now {
        return Err(invalid());
    }
    let date: Date =
        sqlx::query_scalar("SELECT ($1::timestamptz AT TIME ZONE 'Europe/Berlin')::date")
            .bind(at)
            .fetch_one(db)
            .await?;
    if date != day {
        return Err(invalid());
    }
    Ok(())
}
pub(super) async fn bind_fact(
    db: &mut PgConnection,
    sub: Uuid,
    id: Uuid,
    actor: &str,
    stamp: Option<&str>,
    assertion: bool,
) -> Result<(), Problem> {
    let account:Uuid=sqlx::query_scalar("SELECT c.billing_account_id FROM subscriptions s JOIN contracts c ON c.id=s.contract_id WHERE s.id=$1 FOR UPDATE OF s")
        .bind(sub).fetch_optional(&mut *db).await?.ok_or_else(missing)?;
    if stamp.is_some() {
        sqlx::query("INSERT INTO outage_cases(id,subscription,account,sender) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
        .bind(id).bind(sub).bind(account).bind(actor).execute(&mut *db).await?;
    }
    let binding: Option<(Uuid, String)> =
        sqlx::query_as("SELECT subscription,sender FROM outage_cases WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
    if let Some((bound, sender)) = binding {
        if bound != sub || sender != actor {
            return Err(conflict());
        }
        if assertion {
            return Err(Problem::invalid(
                "outage.asserted-money",
                "Finanzbeträge und Buchungsbelege werden im Entschädigungsfall ermittelt.",
            ));
        }
        if stamp.is_none() {
            return Err(invalid());
        }
    }
    Ok(())
}
#[derive(sqlx::FromRow)]
struct Case {
    id: Uuid,
    subscription: Uuid,
    account: Uuid,
    sender: String,
    reported_on: Date,
    repaired_on: Option<Date>,
    revision: i64,
    reviewed_revision: Option<i64>,
    review: Option<Value>,
    state: String,
    display_reported_on: Date,
    breakdown: Option<Value>,
    frozen_review: Option<Value>,
    external_resolution: Option<Value>,
    observations_log: Value,
    external_settled: bool,
    claims: Value,
    reviewed_by: Option<String>,
    reviewed_on: Option<Date>,
    approved_by: Option<String>,
    claim: Option<Value>,
    awarded_revision: Option<i64>,
    approved_cents: Option<i64>,
    approved_on: Option<Date>,
    rule: Option<String>,
}
impl Case {
    fn current(&self) -> bool {
        self.reviewed_revision == Some(self.revision)
    }
    fn next(&self) -> &str {
        if self.external_settled {
            return "Der frühere Ausgleich ist bestätigt. Bei Rückfragen nennen Sie dem Kundenservice bitte Ihre Fallnummer.";
        }
        if self.awarded_revision.is_some_and(|r| r != self.revision) {
            return "Zur freigegebenen Gutschrift liegen neue Nachweise vor. Der Kundenservice prüft eine mögliche Korrektur.";
        }
        match self.state.as_str() {
            "reported" => "Sie können eine Entschädigung beantragen.",
            "received" | "review" => {
                "Der Kundenservice prüft Ihren Antrag und die Störungsnachweise."
            }
            "external" => {
                "Der Kundenservice klärt Ihren Fall individuell. Bitte nennen Sie bei Rückfragen die Fallnummer."
            }
            "zero" => {
                "Es ergibt sich keine Gutschrift. Für eine Begründung oder einen Einwand wenden Sie sich an den Kundenservice."
            }
            "proposed" => "Die Prüfung ist abgeschlossen. Die Freigabe steht aus.",
            _ => "Die Gutschrift ist freigegeben. Der Buchungsbeleg folgt.",
        }
    }
    fn customer(&self, contact: &str) -> Value {
        let evidence = self.breakdown.as_ref().filter(|_| self.current());
        let frozen = self.frozen_review.as_ref().map(|r| &r["breakdown"]);
        let basis = frozen.or(evidence);
        let through = basis
            .and_then(|v| v.get("through"))
            .cloned()
            .unwrap_or_else(|| {
                json!(
                    self.repaired_on
                        .and_then(Date::previous_day)
                        .map(period::iso)
                )
            });
        let explanation = if self.external_settled {
            Some("Ein zuvor erfolgter Ausgleich ist belegt.")
        } else {
            basis.and_then(|v| v["decision_reason"].as_str())
        };
        json!({
            "id": self.id, "subscription": self.subscription, "revision":self.revision,
            "reported_on":period::iso(self.display_reported_on),
            "repaired_on":basis.and_then(|v|v["repaired_on"].as_str()).map(String::from).or_else(||self.repaired_on.map(period::iso)),
            "state":self.state,"claim":self.claim,"claims":self.claims,
            "estimate_cents":evidence.and_then(|v|v.get("estimate_cents")),
            "assessment_cents":basis.and_then(|v|v.get("net_cents")),
            "approved_cents":self.approved_cents,"booked_cents":Value::Null,"journal":Value::Null,
            "through":through,"rule":rules::TKG_58_3_OUTAGE.id,"next_step":self.next(),
            "external_settled":self.external_settled,"booking_status":self.approved_on.map(|_|"pending"),"contact":contact,"decision_reason":explanation
        })
    }
    fn operator(&self, contact: &str) -> Value {
        let mut data = self.customer(contact);
        data["frozen_review"] = json!(self.frozen_review);
        data["external_resolution"] = json!(self.external_resolution);
        data["observations"] = self.observations_log.clone();
        data["account"] = json!(self.account);
        data["sender"] = json!(self.sender);
        data["owner"] = json!(
            self.review
                .as_ref()
                .and_then(|r| r.get("owner"))
                .unwrap_or(&json!("Kundenservice"))
        );
        data["reason"] = json!(
            self.review
                .as_ref()
                .and_then(|r| r.get("reason"))
                .unwrap_or(&json!(self.next()))
        );
        data["review"] = json!(self.review);
        data["breakdown"] = json!(self.breakdown);
        data["reviewed_by"] = json!(self.reviewed_by);
        data["reviewed_on"] = json!(self.reviewed_on.map(period::iso));
        data["approved_by"] = json!(self.approved_by);
        data["approved_on"] = json!(self.approved_on.map(period::iso));
        data["correction_required"] = json!(
            self.awarded_revision
                .is_some_and(|version| version != self.revision)
        );
        data
    }
    fn award(&self) -> Option<CompensationAward> {
        Some(CompensationAward {
            id: self.id,
            subscription: self.subscription,
            account: self.account,
            amount: Decimal::new(self.approved_cents?, 2),
            approved_on: self.approved_on?,
            rule: self.rule.clone()?,
        })
    }
}
async fn load(db: &mut PgConnection, id: Uuid) -> Result<Case, Problem> {
    sqlx::query_as("SELECT * FROM outage_details WHERE id=$1")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(missing)
}
async fn lock(s: &AppState, id: Uuid) -> Result<Transaction<'_, Postgres>, Problem> {
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    sqlx::query("SELECT s.id FROM subscriptions s JOIN outage_cases c ON s.id=c.subscription WHERE c.id=$1 FOR UPDATE OF s")
      .bind(id).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
    Ok(tx)
}
fn owned(c: &Caller, sub: Uuid, case: &Case) -> Result<(), Problem> {
    if c.role != Role::Customer(case.account) || sub != case.subscription {
        return Err(missing());
    }
    Ok(())
}
async fn operator_case(
    State(s): State<AppState>,
    path: Route<Uuid>,
) -> Result<Json<Value>, Problem> {
    let case = load(
        &mut *s.pool.acquire().await?,
        path.map_err(|_| missing())?.0,
    )
    .await?;
    let mut view = case.operator(&s.issuer.email);
    apply_receipt(&s, &case, &mut view).await;
    Ok(Json(view))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<Uuid>,
}
#[derive(Serialize, sqlx::FromRow)]
struct QueueItem {
    id: Uuid,
    subscription: Uuid,
    #[serde(with = "period::date_str")]
    reported_on: Date,
    state: String,
    owner: String,
    reason: Option<String>,
    external_settled: bool,
}
#[derive(Serialize)]
struct Queue {
    cases: Vec<QueueItem>,
    next: Option<Uuid>,
}
async fn list(
    State(s): State<AppState>,
    Params(page): Params<Page>,
) -> Result<Json<Queue>, Problem> {
    let mut cases: Vec<QueueItem> = sqlx::query_as(
        "SELECT id,subscription,display_reported_on AS reported_on,state,
                COALESCE(review->>'owner','Kundenservice') AS owner,
                CASE WHEN reviewed_revision=revision THEN breakdown->>'decision_reason' END AS reason,
                external_settled FROM outage_case_facts
         WHERE ($1::uuid IS NULL OR id>$1) ORDER BY id LIMIT 51",
    )
    .bind(page.after)
    .fetch_all(&s.pool)
    .await?;
    let next = if cases.len() > 50 {
        cases.pop();
        cases.last().map(|c| c.id)
    } else {
        None
    };
    Ok(Json(Queue { cases, next }))
}

#[derive(Deserialize, Serialize)]
struct ClaimReceipt {
    id: Uuid,
    channel: String,
    #[serde(with = "period::date_str")]
    received_on: Date,
    received_at: String,
}
#[derive(Serialize, sqlx::FromRow)]
struct ClaimLookup {
    case_id: Uuid,
    #[sqlx(json)]
    claim: ClaimReceipt,
}
fn missing_receipt() -> Problem {
    Problem::new(
        axum::http::StatusCode::NOT_FOUND,
        "not-found",
        "Eingangsbeleg nicht gefunden.",
    )
}
async fn claim_lookup(
    State(s): State<AppState>,
    path: Route<Uuid>,
) -> Result<Json<ClaimLookup>, Problem> {
    let Path(id) = path.map_err(|_| missing_receipt())?;
    sqlx::query_as("SELECT case_id,receipt AS claim FROM outage_claim_receipts WHERE id=$1")
        .bind(id)
        .fetch_optional(&s.pool)
        .await?
        .map(Json)
        .ok_or_else(missing_receipt)
}
async fn customer_claim_receipt(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<(Uuid, Uuid, Uuid)>,
) -> Result<Json<ClaimReceipt>, Problem> {
    let Path((sub, case, request)) = path.map_err(|_| missing_receipt())?;
    let Role::Customer(account) = c.role else {
        return Err(missing_receipt());
    };
    let receipt: sqlx::types::Json<ClaimReceipt> = sqlx::query_scalar(
        "SELECT r.receipt FROM outage_claim_receipts r JOIN outage_cases c ON c.id=r.case_id
         WHERE r.id=$1 AND c.id=$2 AND c.subscription=$3 AND c.account=$4",
    )
    .bind(request)
    .bind(case)
    .bind(sub)
    .bind(account)
    .fetch_optional(&s.pool)
    .await?
    .ok_or_else(missing_receipt)?;
    Ok(Json(receipt.0))
}
async fn customer_case(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<(Uuid, Uuid)>,
) -> Result<Json<Value>, Problem> {
    let Path((sub, id)) = path.map_err(|_| missing())?;
    let case = load(&mut *s.pool.acquire().await?, id).await?;
    owned(&c, sub, &case)?;
    let mut view = case.customer(&s.issuer.email);
    apply_receipt(&s, &case, &mut view).await;
    Ok(Json(view))
}
async fn apply_receipt(s: &AppState, case: &Case, view: &mut Value) {
    let Some(award) = case.award() else { return };
    let receipt = if let Some(peer) = &s.accounting {
        confirmed(peer, &award).await
    } else {
        Err(())
    };
    match receipt {
        Ok(Some(reference)) => {
            view["booked_cents"] = json!(case.approved_cents);
            view["journal"] = json!(reference);
            view["state"] = json!("posted");
            view["booking_status"] = json!("posted");
            if case.awarded_revision == Some(case.revision) {
                view["next_step"] = json!("Die Gutschrift ist im Rechnungskonto gebucht.");
            }
        }
        Ok(None) => {
            view["booking_status"] = json!("pending");
        }
        Err(()) => {
            view["booking_status"] = json!("unavailable");
            view["next_step"] = json!(if case.awarded_revision == Some(case.revision) {
                "Die Gutschrift ist freigegeben. Der aktuelle Buchungsstatus ist vorübergehend nicht abrufbar."
            } else {
                "Der aktuelle Buchungsstatus ist nicht abrufbar. Der Kundenservice prüft die neuen Nachweise."
            });
        }
    }
}
async fn confirmed(
    peer: &crate::config::AccountingPeer,
    award: &CompensationAward,
) -> Result<Option<String>, ()> {
    let mut response = peer
        .client
        .get(format!(
            "{}/outage-credits/{}",
            peer.url.trim_end_matches('/'),
            award.id
        ))
        .bearer_auth(&peer.token)
        .send()
        .await
        .map_err(|_| ())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if chunk.len() > 8192 - body.len() {
            return Err(());
        }
        body.extend_from_slice(&chunk);
    }
    let receipt: CompensationReceipt = serde_json::from_slice(&body).map_err(|_| ())?;
    (receipt.award == *award
        && receipt.reference.len() == 32
        && receipt
            .reference
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')))
    .then_some(Some(receipt.reference))
    .ok_or(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intake {
    channel: String,
    received_at: String,
    reference: String,
}
async fn customer_claim(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<(Uuid, Uuid, Uuid)>,
    Body(_): Body<Empty>,
) -> Result<Json<Value>, Problem> {
    let Path((sub, id, key)) = path.map_err(|_| missing())?;
    let mut tx = lock(&s, id).await?;
    let case = load(&mut tx, id).await?;
    owned(&c, sub, &case)?;
    let receipt = claim(
        &mut tx,
        &case,
        key,
        &c,
        json!({"channel":"portal"}),
        Some(s.clock.instant()),
    )
    .await?;
    let mut response = load(&mut tx, id).await?.customer(&s.issuer.email);
    response["claim"] = receipt;
    tx.commit().await?;
    Ok(Json(response))
}
async fn operator_claim(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<(Uuid, Uuid)>,
    Body(cmd): Body<Intake>,
) -> Result<Json<Value>, Problem> {
    let Path((id, key)) = path.map_err(|_| missing())?;
    let received_at = instant(&cmd.received_at).ok().filter(|at| {
        *at <= s.clock.instant()
            && matches!(cmd.channel.as_str(), "phone" | "mail" | "desk")
            && bounded(&cmd.reference, 160)
    });
    let mut tx = lock(&s, id).await?;
    let case = load(&mut tx, id).await?;
    let receipt = claim(&mut tx, &case, key, &c, json!(cmd), received_at).await?;
    let mut data = load(&mut tx, id).await?.operator(&s.issuer.email);
    data["claim"] = receipt;
    tx.commit().await?;
    Ok(Json(data))
}
async fn claim(
    db: &mut PgConnection,
    case: &Case,
    key: Uuid,
    c: &Caller,
    cmd: Value,
    received_at: Option<OffsetDateTime>,
) -> Result<Value, Problem> {
    if let Some(at) = received_at {
        sqlx::query(
            "INSERT INTO outage_claims(id,case_id,actor,command,received_at,received_on)
             SELECT $1,$2,$3,$4,$5,day
             FROM (SELECT ($5::timestamptz AT TIME ZONE 'Europe/Berlin')::date AS day) intake
             WHERE day >= $6 ON CONFLICT (id) DO NOTHING",
        )
        .bind(key)
        .bind(case.id)
        .bind(&c.name)
        .bind(&cmd)
        .bind(at)
        .bind(case.reported_on)
        .execute(&mut *db)
        .await?;
    }
    // Admission dates govern new rows. An occupied key still binds the original command.
    sqlx::query_scalar::<_, Option<Value>>(
        "SELECT CASE WHEN case_id=$2 AND actor=$3 AND command=$4 THEN receipt END
         FROM outage_claim_receipts WHERE id=$1",
    )
    .bind(key)
    .bind(case.id)
    .bind(&c.name)
    .bind(&cmd)
    .fetch_optional(db)
    .await?
    .ok_or_else(invalid)?
    .ok_or_else(conflict)
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Finding {
    Yes,
    No,
    Unknown,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    total_loss: Finding,
    replacement: Finding,
    customer_responsible: Finding,
    statutory_exclusion: Finding,
    force_majeure: Finding,
    consumer: Finding,
    fixed_fibre_fee: Finding,
    prior_settlement: Finding,
    offsets_resolved: Finding,
    settlement_consent: Finding,
    monthly_fee_cents: Option<i64>,
    reduction_cents: Option<i64>,
    fee_reference: String,
    evidence_reference: String,
    reason: String,
    owner: String,
    // When the fault desk reconciles contradictory observations it must identify both source receipts.
    resolved_report: Option<Uuid>,
    resolved_repair: Option<Uuid>,
    #[serde(default)]
    settlement_complete: bool,
    settlement_reference: Option<String>,
    settlement_cents: Option<i64>,
}
impl Review {
    fn exclusion(&self) -> Option<&'static str> {
        use Finding::{No, Yes};
        if self.total_loss == No {
            Some("Ein vollständiger Dienstausfall ist ausgeschlossen.")
        } else if self.customer_responsible == Yes {
            Some("Für den Ausfall wurde die Verantwortlichkeit des Kunden festgestellt.")
        } else if self.statutory_exclusion == Yes {
            Some("Eine gesetzliche Ausnahme wurde festgestellt.")
        } else if self.force_majeure == Yes {
            Some("Der Ausfall beruht nach Prüfung auf höherer Gewalt.")
        } else {
            None
        }
    }

    fn validate(&self) -> Result<(), Problem> {
        if !bounded(&self.reason, 500)
            || !bounded(&self.owner, 120)
            || !bounded(&self.evidence_reference, 160)
            || self.fee_reference.len() > 160
            || self.fee_reference.chars().any(char::is_control)
            || (self.monthly_fee_cents.is_some() && !bounded(&self.fee_reference, 160))
            || [self.monthly_fee_cents, self.reduction_cents]
                .into_iter()
                .flatten()
                .any(|n| !(0..=99_999_999_999).contains(&n))
            || self.settlement_complete && self.settlement_reference.is_none()
            || self.settlement_reference.is_some() != self.settlement_cents.is_some()
            || self
                .settlement_reference
                .as_ref()
                .is_some_and(|v| !bounded(v, 160) || self.prior_settlement != Finding::Yes)
            || self
                .settlement_cents
                .is_some_and(|n| !(1..=99_999_999_999).contains(&n))
            || self.resolved_report.is_some() != self.resolved_repair.is_some()
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(sqlx::FromRow)]
struct Eligibility {
    report: Option<Date>,
    repair: Option<Date>,
    midnight: bool,
    exception: Option<String>,
    conflict: bool,
}
async fn eligibility(
    db: &mut PgConnection,
    case: &Case,
    cmd: &Review,
    as_of: Date,
) -> Result<Eligibility, Problem> {
    let e: Eligibility = sqlx::query_as(include_str!("outage-eligibility.sql"))
        .bind(case.id)
        .bind(cmd.resolved_report)
        .bind(cmd.resolved_repair)
        .bind(as_of)
        .fetch_one(db)
        .await?;
    if cmd.resolved_report.is_some() && (e.report.is_none() || e.repair.is_none()) {
        return Err(invalid());
    }
    Ok(e)
}
fn assessment(e: &Eligibility, r: &Review, as_of: Date) -> (&'static str, Option<Value>) {
    use Finding::{No, Yes};
    let exception = if e.exception.as_deref() == Some("overlap") {
        Some("Mehrere Störungsmeldungen überschneiden sich.")
    } else if e.exception.as_deref() == Some("prior") || r.prior_settlement != No {
        Some("Ein möglicher früherer Ausgleich wird im Kundenservice abgeglichen.")
    } else if e.exception.as_deref() == Some("contract")
        || r.consumer != Yes
        || r.fixed_fibre_fee != Yes
    {
        Some("Der Vertrags- oder Tarifnachweis erfordert eine individuelle Prüfung.")
    } else if r.settlement_consent != Yes {
        Some("Der gewünschte Zahlungsweg wird individuell vereinbart.")
    } else if r.replacement == Yes {
        Some("Der Zeitraum einer Ersatzversorgung wird individuell geprüft.")
    } else {
        None
    };
    if let Some(reason) = exception {
        return ("external", Some(json!({"decision_reason":reason})));
    }
    let unresolved = if e.conflict {
        Some("Die gemeldeten Störungszeiten widersprechen sich.")
    } else if r.offsets_resolved != Yes {
        Some("Minderung und weitere Ansprüche müssen abgeglichen werden.")
    } else {
        None
    };
    if let Some(reason) = unresolved {
        return ("review", Some(json!({"decision_reason":reason})));
    }
    if let Some(reason) = r.exclusion() {
        return (
            "zero",
            Some(json!({"net_cents":0,"decision_reason":reason})),
        );
    }
    if (e.repair.is_some() && !e.midnight)
        || r.total_loss != Yes
        || r.replacement != No
        || r.customer_responsible != No
        || r.statutory_exclusion != No
        || r.force_majeure != No
    {
        return (
            "review",
            Some(
                json!({"decision_reason":"Dauer oder Voraussetzungen des vollständigen Ausfalls sind noch zu klären."}),
            ),
        );
    }
    rate_verified_days(e, r, as_of)
}
fn rate_verified_days(e: &Eligibility, r: &Review, as_of: Date) -> (&'static str, Option<Value>) {
    let end = e.repair.unwrap_or(as_of);
    let Some(start) = e.report else {
        return (
            "review",
            Some(
                json!({"decision_reason":"Der ursprüngliche Eingang der Störungsmeldung muss belegt werden."}),
            ),
        );
    };
    let Some((fee, reduction)) = r.monthly_fee_cents.zip(r.reduction_cents) else {
        return (
            "review",
            Some(
                json!({"decision_reason":"Zum Monatsentgelt oder zur Minderung fehlen Nachweise."}),
            ),
        );
    };
    let Some(amount) = rules::outage_compensation(
        start,
        end.previous_day().unwrap_or(start).max(start),
        fee,
        reduction,
    ) else {
        return (
            "review",
            Some(
                json!({"decision_reason":"Die Beträge oder der maßgebliche Rechtsstand müssen individuell geprüft werden."}),
            ),
        );
    };
    if e.repair.is_none() {
        return (
            "review",
            Some(json!({"estimate_cents":amount.net_cents,
        "through":end.previous_day().map(period::iso),"decision_reason":"Schätzung bis zum letzten vollständig geprüften Tag. Die Wiederherstellung steht aus."})),
        );
    }
    let mut breakdown = json!(amount);
    breakdown["repaired_on"] = json!(period::iso(end));
    breakdown["decision_reason"] = json!(if amount.net_cents > 0 {
        "Die bestätigten Ausfalltage ergeben nach Verrechnung eine Entschädigung."
    } else if amount.gross_cents > 0 {
        "Die nachgewiesene Minderung deckt die Entschädigung vollständig."
    } else {
        "Es lagen keine entschädigungspflichtigen vollständigen Ausfalltage vor."
    });
    breakdown["reported_on"] = json!(period::iso(start));
    breakdown["through"] = json!(end.previous_day().map(period::iso));
    (
        if amount.net_cents > 0 {
            "proposed"
        } else {
            "zero"
        },
        Some(breakdown),
    )
}
async fn review(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<(Uuid, i64)>,
    Body(cmd): Body<Review>,
) -> Result<Json<Value>, Problem> {
    let Path((id, expected)) = path.map_err(|_| invalid())?;
    cmd.validate()?;
    let mut tx = lock(&s, id).await?;
    let case = load(&mut tx, id).await?;
    let next = expected.checked_add(1).ok_or_else(invalid)?;
    let previous: Option<bool> = sqlx::query_scalar(
        "SELECT actor=$3 AND command=$4 FROM outage_reviews WHERE case_id=$1 AND revision=$2",
    )
    .bind(id)
    .bind(next)
    .bind(&c.name)
    .bind(json!(cmd))
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(same) = previous {
        return if same {
            Ok(Json(case.operator(&s.issuer.email)))
        } else {
            Err(conflict())
        };
    }
    if case.revision != expected
        || case.claim.is_none()
        || cmd.settlement_reference.is_some()
            && (case.external_settled || case.awarded_revision.is_some())
    {
        return Err(conflict());
    }
    let evidence = eligibility(&mut tx, &case, &cmd, s.today()).await?;
    let (outcome, breakdown) = if case.awarded_revision.is_some() || case.external_settled {
        (
            "external",
            Some(
                json!({"decision_reason":"Eine Korrektur des bereits entschiedenen Falls wird individuell geprüft."}),
            ),
        )
    } else {
        assessment(&evidence, &cmd, s.today())
    };
    sqlx::query("INSERT INTO outage_reviews(case_id,revision,actor,reviewed_on,command,outcome,breakdown) VALUES($1,$2,$3,$4,$5,$6,$7)")
   .bind(id).bind(next).bind(c.name).bind(s.today()).bind(json!(cmd)).bind(outcome).bind(breakdown).execute(&mut *tx).await?;
    let response = load(&mut tx, id).await?.operator(&s.issuer.email);
    tx.commit().await?;
    Ok(Json(response))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    expected_revision: i64,
}
async fn approve(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    path: Route<Uuid>,
    Body(cmd): Body<Approval>,
) -> Result<Json<Value>, Problem> {
    let id = path.map_err(|_| missing())?.0;
    let mut tx = lock(&s, id).await?;
    let case = load(&mut tx, id).await?;
    if case.revision != cmd.expected_revision || !case.current() {
        return Err(conflict());
    }
    if case.awarded_revision == Some(cmd.expected_revision) {
        return Ok(Json(case.operator(&s.issuer.email)));
    }
    if case.awarded_revision.is_some()
        || case.external_settled
        || case.state != "proposed"
        || case.claim.is_none()
    {
        return Err(conflict());
    }
    let evidence: Review = serde_json::from_value(case.review.clone().ok_or_else(conflict)?)
        .map_err(|_| conflict())?;
    let fresh = eligibility(&mut tx, &case, &evidence, s.today()).await?;
    let (outcome, amount) = assessment(&fresh, &evidence, s.today());
    if outcome != "proposed" || case.breakdown != amount {
        return Err(conflict());
    }
    let cents = amount
        .and_then(|v| v["net_cents"].as_i64())
        .ok_or_else(conflict)?;
    let today = s.today();
    sqlx::query("INSERT INTO outage_awards(id,revision,cents,approved_on,approved_by,rule) VALUES($1,$2,$3,$4,$5,$6)")
 .bind(id).bind(case.revision).bind(cents).bind(today).bind(&c.name).bind(rules::TKG_58_3_OUTAGE.id).execute(&mut *tx).await?;
    record(
        &mut tx,
        Change {
            subject: format!("subscription/{}", case.subscription),
            kind: "outage-credit-approved",
            business_date: today,
            effective_on: None,
            actor: &c.name,
            dedup: Some(format!("outage-credit:{id}")),
            event: Payload::of(&telco_events::subscription::OutageCreditApproved {
                id: case.subscription,
                case_id: id,
            }),
        },
    )
    .await?;
    let response = load(&mut tx, id).await?.operator(&s.issuer.email);
    tx.commit().await?;
    Ok(Json(response))
}
async fn award(
    State(s): State<AppState>,
    path: Route<Uuid>,
) -> Result<Json<CompensationAward>, Problem> {
    let id = path.map_err(|_| missing())?.0;
    load(&mut *s.pool.acquire().await?, id)
        .await?
        .award()
        .map(Json)
        .ok_or_else(missing)
}

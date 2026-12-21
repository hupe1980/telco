//! Anonymous declarations and their authenticated, atomic review.
use super::{AppState, Body, Id, Params};
use crate::{problem::Problem, store};
use axum::{
    Form, Json, Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
mod form;

pub fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/kuendigen", get(form::show).post(submit))
        .route("/kuendigen/bestaetigen", get(form::show))
        .layer(axum::extract::DefaultBodyLimit::max(32768))
        .layer(axum::middleware::map_response(public_response))
}

async fn public_response(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(concat!(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; ",
            "base-uri 'none'; frame-ancestors 'none'"
        )),
    );
    response
}
pub fn review_routes() -> Router<AppState> {
    Router::new()
        .route("/selfcare/cancellations", get(pending))
        .route("/selfcare/cancellations/{id}/decision", post(decide))
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Declaration {
    id: Uuid,
    name: String,
    contract: String,
    email: String,
    kind: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    requested_on: String,
}
impl Declaration {
    fn error(&self) -> Option<(&'static str, &'static str)> {
        fn valid(v: &str, max: usize) -> bool {
            !v.trim().is_empty() && v.chars().count() <= max && !v.chars().any(char::is_control)
        }
        if !valid(&self.name, 160) {
            return Some(("name", "Bitte geben Sie Ihren vollständigen Namen an."));
        }
        if !valid(&self.contract, 160) {
            return Some(("contract", "Bitte bezeichnen Sie den Vertrag eindeutig."));
        }
        if !valid(&self.email, 254)
            || self.email.split_once('@').is_none_or(|(a, b)| {
                a.is_empty()
                    || !b.contains('.')
                    || b.starts_with('.')
                    || b.ends_with('.')
                    || b.contains('@')
            })
            || self.email.contains(char::is_whitespace)
        {
            return Some(("email", "Bitte geben Sie eine gültige E-Mail-Adresse an."));
        }
        if !matches!(self.kind.as_str(), "ordinary" | "extraordinary") {
            return Some(("kind", "Bitte wählen Sie die Kündigungsart."));
        }
        if self.reason.chars().count() > 1600
            || (self.kind == "extraordinary" && self.reason.trim().is_empty())
            || self
                .reason
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Some((
                "reason",
                "Bitte beschreiben Sie den Grund in höchstens 1.600 Zeichen.",
            ));
        }
        if !self.requested_on.is_empty()
            && telco_core::period::parse_date(&self.requested_on).is_err()
        {
            return Some(("requested_on", "Bitte geben Sie ein gültiges Datum an."));
        }
        None
    }
    fn receipt(&self, stamp: &str, operator: &str) -> String {
        let kind = if self.kind == "ordinary" {
            "Ordentliche Kündigung"
        } else {
            "Außerordentliche Kündigung"
        };
        let end = if self.requested_on.is_empty() {
            "zum frühestmöglichen Zeitpunkt"
        } else {
            &self.requested_on
        };
        format!(
            "{operator}\nEingangsbestätigung der Kündigung\n\nÜber „Jetzt kündigen“ abgegeben und eingegangen: {stamp}\nBeleg: {}\nName: {}\nVertrag: {}\nArt: {kind}\nGewünschtes Vertragsende: {end}\nGrund: {}\nBestätigungsadresse: {}\n\nWir prüfen die Zuordnung und das wirksame Vertragsende. Bitte speichern Sie diesen Beleg.\n",
            self.id, self.name, self.contract, self.reason, self.email
        )
    }
}
async fn limit_intake(
    conn: &mut sqlx::PgConnection,
    peer: &str,
    email: &str,
) -> Result<(), Problem> {
    use sha2::{Digest, Sha256};
    // Do not trust forwarded headers. At a shared proxy the broad peer ceiling protects
    // the service; the proxy can additionally enforce a limit per authenticated connection.
    let bucket = telco_service::clock::unix_seconds() / 600;
    for (key, limit) in [
        (format!("peer:{peer}"), 256),
        (format!("to:{}", email.to_lowercase()), 8),
    ] {
        let accepted:Option<i32>=sqlx::query_scalar("INSERT INTO declaration_intake_limits AS q(bucket,key,count)
            VALUES($1,$2,1) ON CONFLICT(bucket,key) DO UPDATE SET count=q.count+1 WHERE q.count<$3 RETURNING count")
            .bind(bucket).bind(Sha256::digest(key.as_bytes()).to_vec()).bind(limit).fetch_optional(&mut *conn).await?;
        if accepted.is_none() {
            return Err(Problem::new(
                StatusCode::TOO_MANY_REQUESTS,
                "selfcare.intake-limit",
                "Zu viele neue Erklärungen. Bitte versuchen Sie es in zehn Minuten erneut.",
            ));
        }
    }
    sqlx::query("DELETE FROM declaration_intake_limits WHERE bucket<$1")
        .bind(bucket - 1)
        .execute(conn)
        .await?;
    Ok(())
}
async fn submit(
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    State(s): State<AppState>,
    headers: HeaderMap,
    declaration: Result<Form<Declaration>, axum::extract::rejection::FormRejection>,
) -> Result<Response, Problem> {
    let Form(d) = declaration.map_err(|_| {
        Problem::invalid(
            "selfcare.invalid",
            "Bitte verwenden Sie das Kündigungsformular und füllen Sie die Pflichtfelder aus.",
        )
    })?;
    if let Some(error) = d.error() {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            Html(form::render(&d, Some(error))),
        )
            .into_response());
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let stamp: OffsetDateTime = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let receipt = d.receipt(
        &stamp.format(&Rfc3339).expect("database timestamp"),
        &s.operator.name,
    );
    let created=sqlx::query("INSERT INTO cancellation_declarations(id,declaration,received_at,received_on,receipt) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
        .bind(d.id).bind(json!(d)).bind(stamp).bind(s.today()).bind(receipt).execute(&mut *tx).await?;
    if created.rows_affected() == 1 {
        let ip = peer.map_or_else(
            || "local".to_owned(),
            |axum::Extension(p)| p.0.ip().to_string(),
        );
        limit_intake(&mut tx, &ip, &d.email).await?;
    }
    let saved: Option<String> = sqlx::query_scalar(
        "SELECT receipt FROM cancellation_declarations WHERE id=$1 AND declaration=$2",
    )
    .bind(d.id)
    .bind(json!(d))
    .fetch_optional(&mut *tx)
    .await?;
    let receipt = saved.ok_or_else(conflict)?;
    tx.commit().await?;
    if headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|accept| {
            accept
                .split(',')
                .any(|v| v.split(';').next().unwrap_or("").trim() == "text/html")
        })
    {
        return Ok(Html(form::confirmation(&receipt)).into_response());
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "inline; filename=kuendigungsbeleg.txt",
            ),
        ],
        receipt,
    )
        .into_response())
}
fn conflict() -> Problem {
    Problem::conflict(
        "selfcare.conflict",
        "Die Belegnummer gehört zu einer anderen Eingabe oder Entscheidung.",
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<Uuid>,
}
async fn pending(
    State(s): State<AppState>,
    Params(q): Params<Page>,
) -> Result<Json<Value>, Problem> {
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'declaration',declaration,'received_on',received_on,'received_at',received_at,'delivery_reference',delivery_reference) FROM cancellation_declarations WHERE decision IS NULL AND ($1::uuid IS NULL OR id>$1) ORDER BY id LIMIT 101")
        .bind(q.after).fetch_all(&s.pool).await?;
    let next = (rows.len() > 100).then(|| rows[99]["id"].clone());
    Ok(Json(
        json!({"declarations":rows.into_iter().take(100).collect::<Vec<_>>(),"next":next}),
    ))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    contract: Option<Uuid>,
    accepted: bool,
    verification: String,
    #[serde(default, with = "telco_core::period::opt_date_str")]
    effective_on: Option<Date>,
}
async fn decide(
    axum::Extension(caller): axum::Extension<telco_service::auth::Caller>,
    State(s): State<AppState>,
    Id(id): Id,
    Body(cmd): Body<Decision>,
) -> Result<Json<Value>, Problem> {
    if cmd.verification.trim().is_empty() || cmd.verification.len() > 500 {
        return Err(Problem::invalid(
            "selfcare.invalid",
            "Bitte dokumentieren Sie die Prüfung der Identität und des Vertrags.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let (d,on,old):(Value,Date,Option<Value>)=sqlx::query_as("SELECT declaration,received_on,decision FROM cancellation_declarations WHERE id=$1 FOR UPDATE")
        .bind(id).fetch_optional(&mut *tx).await?.ok_or_else(||Problem::not_found("Kündigung"))?;
    if let Some(stored) = old {
        if stored["command"] != json!(cmd) {
            return Err(conflict());
        }
        return Ok(Json(stored));
    }
    let requested_on = d["requested_on"]
        .as_str()
        .and_then(|v| telco_core::period::parse_date(v).ok());
    let extraordinary = d["kind"] == "extraordinary";
    if (cmd.accepted && extraordinary) != cmd.effective_on.is_some()
        || cmd.effective_on.is_some_and(|v| v < on)
    {
        return Err(Problem::invalid(
            "selfcare.invalid",
            "Für eine bestätigte außerordentliche Kündigung ist das geprüfte Enddatum ab Eingang erforderlich.",
        ));
    }
    let result = if cmd.accepted {
        Some(
            store::terminate_in(
                &mut tx,
                s.today(),
                cmd.contract.ok_or_else(|| {
                    Problem::invalid(
                        "selfcare.invalid",
                        "Bitte ordnen Sie der bestätigten Erklärung einen Vertrag zu.",
                    )
                })?,
                store::NewTermination {
                    received_on: on,
                    requested_on,
                },
                cmd.effective_on,
            )
            .await?,
        )
    } else {
        None
    };
    let decision = json!({"command":cmd,"result":result,"reviewer":caller.name});
    sqlx::query(
        "UPDATE cancellation_declarations SET decision=$2,contract_id=$3,decided_on=$4 WHERE id=$1",
    )
    .bind(id)
    .bind(&decision)
    .bind(cmd.contract)
    .bind(s.today())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(decision))
}

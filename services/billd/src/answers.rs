//! Narration is assembled from checked claims. Every sentence retains its source field.
use axum::{
    Extension, Json, Router,
    extract::{Path, State, rejection::PathRejection},
    http::{StatusCode, header::CACHE_CONTROL},
    middleware::map_response,
    response::Response,
    routing::{get, post},
};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json as DbJson};
use telco_core::period::{german, iso, parse_date};
use telco_service::{
    auth::{Caller, Role},
    extract::{Body, Id},
    problem::Problem,
};
use time::Date;
use uuid::Uuid;

use crate::AppState;

const DISCLOSURE: &str =
    "KI-gestützte Antwort. Die Angaben wurden anhand des zitierten Belegs geprüft.";

pub(crate) fn unavailable() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "ledger.unavailable",
        "Der Kontobeleg ist derzeit nicht verfügbar.",
    )
}

pub(crate) fn missing() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "not-found",
        "Kein passender Beleg vorhanden.",
    )
}

fn invalid() -> Problem {
    Problem::invalid(
        "request.invalid",
        "Die Angabe ist für dieses Feld durch den Beleg nicht nachgewiesen.",
    )
}

fn scope(caller: &Caller, account: Uuid) -> Result<(), Problem> {
    match caller.role {
        Role::Read | Role::Operator => Ok(()),
        Role::Customer(id) | Role::Proposer(id) if id == account => Ok(()),
        _ => Err(missing()),
    }
}

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/billing-accounts/{id}/agent-evidence", post(capture))
        .route("/billing-accounts/{id}/agent-answers", post(check))
        .route("/billing-accounts/{id}/agent-answers/{answer}", get(view))
        .route_layer(map_response(async |mut response: Response| {
            response.headers_mut().insert(
                CACHE_CONTROL,
                axum::http::HeaderValue::from_static("private, no-store"),
            );
            response
        }))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Source {
    Bill { bill: Uuid },
    Wallet {},
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Unit {
    Eur,
    Date,
    Month,
    Identifier,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Field {
    Available,
    Spent,
    LastTopup,
    LastTopupDate,
    AsOf,
    Period,
    Net,
    Tax,
    Total,
    Number,
    SealedOn,
}

impl Field {
    fn sentence(self, value: &str) -> String {
        match self {
            Self::Available => format!("Ihr verfügbares Guthaben betrug {value}."),
            Self::Spent => format!("Im Bezugsmonat wurden Ihrem Guthaben {value} belastet."),
            Self::LastTopup => format!("Die letzte gebuchte Aufladung betrug {value}."),
            Self::LastTopupDate => format!("Die letzte Aufladung wurde am {value} gebucht."),
            Self::AsOf => format!("Der Kontostand stammt vom {value}."),
            Self::Period => format!("Der Bezugsmonat ist {value}."),
            Self::Net => format!("Der Nettobetrag beträgt {value}."),
            Self::Tax => format!("Die ausgewiesene Umsatzsteuer beträgt {value}."),
            Self::Total => format!("Der Bruttobetrag beträgt {value}."),
            Self::Number => format!("Der Beleg trägt die Nummer {value}."),
            Self::SealedOn => format!("Der Beleg wurde am {value} ausgestellt."),
        }
    }

    const fn unit(self) -> Unit {
        match self {
            Self::AsOf | Self::LastTopupDate | Self::SealedOn => Unit::Date,
            Self::Period => Unit::Month,
            Self::Number => Unit::Identifier,
            _ => Unit::Eur,
        }
    }

    fn fact(self, value: String) -> Claim {
        Claim {
            field: self,
            value,
            unit: self.unit(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Claim {
    field: Field,
    value: String,
    unit: Unit,
}

#[derive(Serialize, Deserialize)]
struct Evidence {
    id: Uuid,
    account: Uuid,
    source: Value,
    facts: Vec<Claim>,
}

#[derive(Deserialize)]
pub(crate) struct Wallet {
    pub(crate) account: Uuid,
    #[serde(with = "telco_core::period::date_str")]
    as_of: Date,
    available_cents: u64,
    spent_cents: u64,
    last_topup_cents: Option<u64>,
    last_topup_date: Option<String>,
}

fn cents(value: u64) -> String {
    format!("{}.{:02}", value / 100, value % 100)
}

impl Wallet {
    fn evidence(self, id: Uuid) -> Result<Evidence, Problem> {
        let date = iso(self.as_of);
        let mut facts = vec![
            Field::Available.fact(cents(self.available_cents)),
            Field::Spent.fact(cents(self.spent_cents)),
            Field::AsOf.fact(date.clone()),
            Field::Period.fact(date[..7].to_owned()),
        ];
        match (self.last_topup_cents, self.last_topup_date) {
            (Some(n), Some(d)) => {
                let d = parse_date(&d).map_err(|_| unavailable())?;
                facts.push(Field::LastTopup.fact(cents(n)));
                facts.push(Field::LastTopupDate.fact(iso(d)));
            }
            (None, None) => (),
            _ => return Err(unavailable()),
        }
        Ok(Evidence {
            id,
            account: self.account,
            source: json!({"kind":"wallet","as_of":date,"system":"accountingd"}),
            facts,
        })
    }
}

#[derive(sqlx::FromRow)]
struct Bill {
    number: String,
    period: Date,
    sealed_on: Date,
    gross: Decimal,
    net: Decimal,
    vat: Decimal,
    sha256: String,
}

async fn capture(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Id(account): Id,
    Body(source): Body<Source>,
) -> Result<(StatusCode, Json<Evidence>), Problem> {
    scope(&caller, account)?;
    let id = Uuid::now_v7();
    let result = match source {
        Source::Wallet {} => {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT FROM accounts WHERE id=$1)")
                    .bind(account)
                    .fetch_one(&s.pool)
                    .await?;
            if !exists {
                return Err(missing());
            }
            crate::ledger::wallet_evidence(s.ledger.as_deref().ok_or_else(unavailable)?, account)
                .await?
                .evidence(id)?
        }
        Source::Bill { bill } => {
            let b:Bill=sqlx::query_as("SELECT number,period,sealed_on,gross,net,vat,sha256 FROM bills WHERE id=$1 AND billing_account_id=$2")
                .bind(bill).bind(account).fetch_optional(&s.pool).await?.ok_or_else(missing)?;
            Evidence {
                id,
                account,
                source: json!({"kind":"bill","bill":bill,"sha256":b.sha256,"number":b.number,"system":"billd"}),
                facts: vec![
                    Field::Number.fact(b.number),
                    Field::Period.fact(iso(b.period)[..7].to_owned()),
                    Field::SealedOn.fact(iso(b.sealed_on)),
                    Field::Total.fact(format!("{:.2}", b.gross)),
                    Field::Net.fact(format!("{:.2}", b.net)),
                    Field::Tax.fact(format!("{:.2}", b.vat)),
                ],
            }
        }
    };
    sqlx::query("INSERT INTO agent_evidence(id,account,body) VALUES($1,$2,$3)")
        .bind(id)
        .bind(account)
        .bind(DbJson(&result))
        .execute(&s.pool)
        .await?;
    Ok((StatusCode::CREATED, Json(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Narration {
    contact_id: Uuid,
    evidence: Uuid,
    claims: Vec<Claim>,
}

/// German grouped amounts require a comma decimal separator, so a wire decimal stays unambiguous.
fn money(raw: &str) -> Option<Decimal> {
    let (sign, n) = raw.strip_prefix('-').map_or(("", raw), |n| ("-", n));
    let german = n.contains(',');
    let (integer, fraction) = n
        .split_once(if german { ',' } else { '.' })
        .map_or((n, None), |(a, b)| (a, Some(b)));
    let groups: Vec<_> = integer.split('.').collect();
    if groups
        .iter()
        .any(|g| g.is_empty() || !g.bytes().all(|c| c.is_ascii_digit()))
        || (groups.len() > 1
            && (!german || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3)))
    {
        return None;
    }
    if fraction
        .is_some_and(|f| f.is_empty() || f.len() > 2 || !f.bytes().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    Decimal::from_str_exact(&format!(
        "{sign}{}.{}",
        groups.concat(),
        fraction.unwrap_or("00")
    ))
    .ok()
}

fn equivalent(claim: &Claim, fact: &Claim) -> bool {
    if claim.field != fact.field || claim.unit != fact.unit || claim.value.len() > 80 {
        return false;
    }
    let v = &claim.value;
    match claim.unit {
        Unit::Eur => {
            v.starts_with('-') == fact.value.starts_with('-')
                && money(v).is_some_and(|n| Some(n) == money(&fact.value))
        }
        Unit::Identifier => v == &fact.value,
        Unit::Date => parse_date(&fact.value).is_ok_and(|d| v == &fact.value || *v == german(d)),
        Unit::Month => fact
            .value
            .split_once('-')
            .is_some_and(|(year, month)| v == &fact.value || *v == format!("{month}.{year}")),
    }
}

fn render(e: &Evidence, claims: &[Claim]) -> Result<(String, Vec<Value>), Problem> {
    if claims.is_empty() || claims.len() > e.facts.len() {
        return Err(invalid());
    }
    let mut sentences = Vec::new();
    let mut lines = Vec::new();
    for (i, claim) in claims.iter().enumerate() {
        if claims[..i].iter().any(|c| c.field == claim.field) {
            return Err(invalid());
        }
        let fact = e
            .facts
            .iter()
            .find(|f| equivalent(claim, f))
            .ok_or_else(invalid)?;
        let value = match fact.unit {
            Unit::Eur => format!("{} €", fact.value.replace('.', ",")),
            Unit::Date => german(parse_date(&fact.value).map_err(|_| invalid())?),
            Unit::Month => {
                let (y, m) = fact.value.split_once('-').ok_or_else(invalid)?;
                format!("{m}.{y}")
            }
            Unit::Identifier => fact.value.clone(),
        };
        let text = fact.field.sentence(&value);
        sentences.push(json!({"text":text,"fact":fact,"evidence":e.id}));
        lines.push(text);
    }
    let reference = if let Some(date) = e.source["as_of"].as_str() {
        format!(
            "Prepaid-Konto am {}",
            german(parse_date(date).map_err(|_| invalid())?)
        )
    } else {
        format!("Beleg {}", e.source["number"].as_str().ok_or_else(invalid)?)
    };
    Ok((
        format!("{DISCLOSURE}\n{reference}\n{}", lines.join("\n")),
        sentences,
    ))
}

async fn check(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    Id(account): Id,
    Body(input): Body<Narration>,
) -> Result<(StatusCode, Json<Value>), Problem> {
    scope(&caller, account)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    crate::contacts::bind(&mut tx, input.contact_id, account).await?;
    let DbJson(e): DbJson<Evidence> =
        sqlx::query_scalar("SELECT body FROM agent_evidence WHERE id=$1 AND account=$2")
            .bind(input.evidence)
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(missing)?;
    let (text, sentences) = render(&e, &input.claims)?;
    let id = Uuid::now_v7();
    let body = json!({"id":id,"account":account,"contact_id":input.contact_id,"evidence":e.id,"source":e.source,
        "text":text,"sentences":sentences,"disclosure":DISCLOSURE,"provenance":{"origin":"ai-assisted","verification":"field-bound","rendering":"deterministic","language":"de"}});
    sqlx::query(
        "INSERT INTO agent_answers(id,account,evidence,contact_id,body) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(id)
    .bind(account)
    .bind(e.id)
    .bind(input.contact_id)
    .bind(&body)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(body)))
}

pub(crate) async fn reply_evidence(
    conn: &mut PgConnection,
    id: Uuid,
    account: Uuid,
) -> Result<Value, Problem> {
    sqlx::query_scalar("SELECT body FROM agent_answers WHERE id=$1 AND account=$2")
        .bind(id)
        .bind(account)
        .fetch_optional(conn)
        .await?
        .ok_or_else(missing)
}

async fn view(
    State(s): State<AppState>,
    Extension(caller): Extension<Caller>,
    path: Result<Path<(Uuid, Uuid)>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let Path((account, id)) = path.map_err(|_| missing())?;
    scope(&caller, account)?;
    let mut conn = s.pool.acquire().await?;
    Ok(Json(reply_evidence(&mut conn, id, account).await?))
}

/// A retained wallet answer can be displayed as historical evidence. A new dispatch
/// must still agree with the accounting service at the time of review.
pub(crate) async fn reply_evidence_current(
    s: &AppState,
    conn: &mut PgConnection,
    id: Uuid,
    account: Uuid,
) -> Result<Value, Problem> {
    let (answer,DbJson(e)):(Value,DbJson<Evidence>)=sqlx::query_as(
        "SELECT a.body,e.body FROM agent_answers a JOIN agent_evidence e ON (a.account,a.evidence)=(e.account,e.id)
         WHERE a.id=$1 AND a.account=$2").bind(id).bind(account).fetch_optional(conn).await?.ok_or_else(missing)?;
    if e.source["kind"] == "wallet" {
        let fresh =
            crate::ledger::wallet_evidence(s.ledger.as_deref().ok_or_else(unavailable)?, account)
                .await?
                .evidence(e.id)?;
        if fresh.facts != e.facts || fresh.source != e.source {
            return Err(Problem::conflict(
                "agent.evidence-stale",
                "Der Kontobeleg hat sich geändert. Bitte erstellen Sie eine neue Antwort.",
            ));
        }
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantitative_claims_bind_field_unit_sign_and_identity() {
        let fact = Field::Total.fact("1234.50".into());
        for valid in ["1.234,50", "1234,5", "1234.50"] {
            assert!(equivalent(&Field::Total.fact(valid.into()), &fact));
        }
        for invalid in [
            "123.450",
            "12.34,50",
            "-1234,50",
            "1.234,50 EUR",
            "2e2",
            "1234.500",
        ] {
            assert!(!equivalent(&Field::Total.fact(invalid.into()), &fact));
        }
        assert!(!equivalent(&Field::Tax.fact("1234.50".into()), &fact));
        assert!(!equivalent(
            &Claim {
                unit: Unit::Identifier,
                ..fact.clone()
            },
            &fact
        ));
        let date = Field::SealedOn.fact("2026-02-01".into());
        assert!(equivalent(
            &Field::SealedOn.fact("01.02.2026".into()),
            &date
        ));
        assert!(!equivalent(
            &Field::SealedOn.fact("02.01.2026".into()),
            &date
        ));
        assert!(equivalent(
            &Field::Period.fact("11.2026".into()),
            &Field::Period.fact("2026-11".into())
        ));
        assert!(!equivalent(
            &Field::Number.fact("001".into()),
            &Field::Number.fact("1".into())
        ));
    }
}

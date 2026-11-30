//! Account-scoped bill explanations, retained objections and shared rating proofs.
use crate::AppState;
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};
use telco_core::Period;
use telco_service::{
    auth::{Caller, Role},
    extract::{Id, Params},
    problem::Problem,
};
use uuid::Uuid;
mod objections;
mod preview;
mod proof;
pub(crate) use proof::public_routes;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/selfcare/billing", get(dashboard))
        .route("/selfcare/bills/{id}", get(sealed))
        .route("/selfcare/bills/{id}/original", get(original))
        .route("/selfcare/mailbox/{id}/read", put(objections::read))
        .route(
            "/selfcare/bills/{id}/objections/{case_id}",
            put(objections::submit),
        )
        .route("/selfcare/preview", get(preview::quote))
        .route(
            "/selfcare/bills/{id}/verification",
            post(proof::issue).delete(proof::revoke),
        )
        .route("/billing-objections", get(objections::queue))
        .route("/billing-objections/{id}/decision", put(objections::answer))
        .route(
            "/billing-objections/{id}/resolution",
            put(objections::resolve),
        )
        .layer(middleware::map_response(private))
}

async fn private(mut res: Response) -> Response {
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    res.headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    res
}

fn account(c: &Caller) -> Result<Uuid, Problem> {
    match c.role {
        Role::Customer(a) => Ok(a),
        _ => Err(Problem::new(
            StatusCode::FORBIDDEN,
            "auth.forbidden",
            "Nur im Kundenkonto verfügbar.",
        )),
    }
}
fn missing() -> Problem {
    Problem::not_found("Dokument")
}
fn invalid() -> Problem {
    Problem::invalid(
        "selfcare.invalid",
        "Bitte Eingabe und gewählte Position prüfen.",
    )
}
async fn owned(s: &AppState, id: Uuid, account: Uuid) -> Result<(), Problem> {
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM bills WHERE id=$1 AND billing_account_id=$2")
        .bind(id)
        .bind(account)
        .fetch_optional(&s.pool)
        .await?
        .ok_or_else(missing)?;
    Ok(())
}

#[derive(Clone, Copy, Default, Deserialize)]
enum Language {
    #[default]
    #[serde(rename = "de")]
    German,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "de-easy")]
    Easy,
}
#[derive(Default, Deserialize)]
pub(super) struct Reading {
    #[serde(default)]
    lang: Language,
}

fn explanation(lang: Language, line: &Value, charges: &[&Value]) -> String {
    let date = |field: &str| {
        let iso = line[field].as_str().unwrap_or_default();
        if matches!(lang, Language::Easy)
            && let Ok(date) = telco_core::period::parse_date(iso)
        {
            return telco_core::period::german(date);
        }
        iso.to_owned()
    };
    let (date_from, date_to) = (date("from"), date("to"));
    if matches!(lang, Language::German) {
        return charges
            .iter()
            .filter_map(|c| c["charge"]["explanation"].as_str())
            .collect::<Vec<_>>()
            .join(" ");
    }
    let kind = if charges.iter().any(|c| c["kind"] == "correction") {
        "correction"
    } else {
        line["kind"].as_str().unwrap_or("")
    };
    let label = match (lang, kind) {
        (Language::English, "recurring") => "Monthly charge",
        (Language::English, "one-off") => "One-time charge",
        (Language::English, "discount") => "Discount",
        (Language::English, "correction") => "Adjustment to an earlier bill",
        (Language::English, _) => "Usage charge",
        (_, "recurring") => "Das ist der Preis für den Monat.",
        (_, "one-off") => "Das bezahlen Sie einmal.",
        (_, "discount") => "Sie bekommen einen Rabatt.",
        (_, "correction") => "Wir haben eine frühere Rechnung neu berechnet.",
        _ => "Sie haben Ihren Anschluss benutzt.",
    };
    let amount = line["amount"].as_str().unwrap_or_default();
    let mut text = match lang {
        Language::English => {
            format!("{label} from {date_from} to {date_to}. Amount: EUR {amount}.")
        }
        _ => format!(
            "{label} Zeitraum: {date_from} bis {date_to}. Betrag: {} Euro.",
            amount.replace('.', ",")
        ),
    };
    if let Some(days) = charges
        .iter()
        .find_map(|c| c.pointer("/charge/trace/days").filter(|d| d.is_object()))
    {
        let (active, of) = (&days["active"], &days["of"]);
        if active != of {
            match lang {
                Language::English => {
                    let _ = write!(text, " The charge covers {active} of {of} days.");
                }
                _ => {
                    let _ = write!(text, " Sie bezahlen für {active} von {of} Tagen.");
                }
            }
        }
    }
    for c in charges {
        let trace = &c["charge"]["trace"];
        if let (Some(raw), Some(rounded)) =
            (trace["units_raw"].as_u64(), trace["units_rounded"].as_u64())
        {
            let covered = trace
                .pointer("/allowance/units")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            match lang {
                Language::English => {
                    let _ = write!(
                        text,
                        " Measured units: {raw}. After tariff rounding: {rounded}. Covered by your allowance: {covered}."
                    );
                }
                _ => {
                    let _ = write!(
                        text,
                        " Sie haben {raw} Einheiten genutzt. Ihr Tarif rundet auf {rounded} Einheiten. Davon sind {covered} Einheiten im Tarif enthalten."
                    );
                }
            }
        }
        if let (Some(n), Some(of)) = (
            trace.pointer("/discount_month/n").and_then(Value::as_u64),
            trace.pointer("/discount_month/of").and_then(Value::as_u64),
        ) {
            match lang {
                Language::English => {
                    let _ = write!(text, " This is month {n} of your {of}-month discount.");
                }
                _ => {
                    let _ = write!(text, " Der Rabatt gilt für {of} Monate. Das ist Monat {n}.");
                }
            }
        }
    }
    text
}

fn reading(content: &Value, lang: Language) -> Value {
    let totals = &content["totals"];
    let mut by_id = BTreeMap::<&str, Vec<&Value>>::new();
    for c in content["charges"].as_array().into_iter().flatten() {
        if let Some(id) = c.pointer("/charge/id").and_then(Value::as_str) {
            by_id.entry(id).or_default().push(c);
        }
    }
    let lines=totals["lines"].as_array().into_iter().flatten().enumerate().map(|(index,line)| {
        let ids: BTreeSet<_> = line["charges"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let charges = ids.into_iter().filter_map(|id| by_id.get(id)).flatten().copied().collect::<Vec<_>>();
        json!({"line":index,"label":line["label"],"kind":line["kind"],"item":line["item"],"from":line["from"],"to":line["to"],
            "amount":line["amount"],"why":explanation(lang,line,&charges)})
    }).collect::<Vec<_>>();
    let has_usage = content["charges"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|c| {
            c.pointer("/charge/trace/usage")
                .and_then(Value::as_array)
                .is_some_and(|records| !records.is_empty())
        });
    let usage_state = if totals["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|line| line["kind"] == "usage" && line["amount"] != "0.00")
    {
        "charged"
    } else if has_usage {
        "included"
    } else {
        "no-records"
    };
    json!({"period":content["period"],"usage_state":usage_state,"gross":totals["gross"],"net":totals["net"],"vat":totals["vat"],"lines":lines,"prices":totals["prices"]})
}
async fn sealed(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Params(q): Params<Reading>,
) -> Result<Json<Value>, Problem> {
    owned(&s, id, account(&c)?).await?;
    let row = crate::billing::bill(&s.pool, id).await?;
    let mut result = reading(&row.content, q.lang);
    let lang = match q.lang {
        Language::English => "en",
        Language::Easy => "de-easy",
        Language::German => "de",
    };
    result["lang"] = json!(lang);
    result["id"] = json!(id);
    result["number"] = json!(row.number);
    result["kind"] = json!(row.kind);
    result["sealed_on"] = json!(row.sealed_on.to_string());
    let payment = &row.content["document"]["payment"];
    result["due_on"] = payment
        .get("due")
        .or_else(|| payment.get("on"))
        .cloned()
        .unwrap_or_default();
    Ok(Json(result))
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum DocumentFormat {
    #[default]
    Html,
    Pdf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OriginalQuery {
    #[serde(default)]
    format: DocumentFormat,
}

async fn original(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
    Params(q): Params<OriginalQuery>,
) -> Result<Response, Problem> {
    owned(&s, id, account(&c)?).await?;
    if matches!(q.format, DocumentFormat::Pdf) {
        return crate::api::bill_pdf(State(s), Id(id)).await;
    }
    let mut document = crate::documents::html(&s.pool, id).await?;
    if let Some(url) = s.books.invoice_url(id)
        && let Some(svg) = telco_render::qr::svg(&url)
    {
        let link = maud::html! {section aria-label="Nachrechnen"{h2{"Rechnung nachrechnen"}a href=(url){"Rechnung im Kundenkonto prüfen"} div style="width:8em" aria-hidden="true"{(maud::PreEscaped(svg))}}};
        document = document.replacen("</body>", &format!("{}</body>", link.into_string()), 1);
    }
    Ok(Html(document).into_response())
}

async fn dashboard(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Params(q): Params<Reading>,
) -> Result<Json<Value>, Problem> {
    let account = account(&c)?;
    let bills:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',b.id,'number',b.number,'kind',b.kind,'period',b.period,'gross',b.gross::text,'sealed_on',b.sealed_on,'read_on',r.read_on)
        FROM bills b LEFT JOIN bill_mail_reads r ON r.account=b.billing_account_id AND r.document=b.id AND r.version='issued'
        WHERE b.billing_account_id=$1 ORDER BY b.sealed_on DESC,b.number DESC").bind(account).fetch_all(&s.pool).await?;
    let subscriptions:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',s.id,'plan',p.plan,'book',p.book_version)
        FROM subscriptions s JOIN contracts c ON c.id=s.contract_id JOIN plan_slices p ON p.subscription_id=s.id
        WHERE c.billing_account_id=$1 AND p.valid @> $2::date AND s.state='active' AND c.state='effective' ORDER BY s.id")
        .bind(account).bind(s.today()).fetch_all(&s.pool).await?;
    let books = subscriptions
        .iter()
        .filter_map(|s| s["book"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let plans = books
        .iter()
        .filter_map(|reference| s.books.get(reference).map(|b| (reference, b)))
        .flat_map(|(r, b)| {
            b.plans()
                .map(move |(id, p)| json!({"reference":format!("{r}/{id}"),"name":p.name}))
        })
        .collect::<Vec<_>>();
    let period = Period::containing(s.today()).next();
    let estimate = crate::billing::open_bill(&s.pool, &s.books, account, period).await;
    let (open, error) = match estimate {
        Ok(open) => (reading(&json!(open), q.lang), None),
        Err(e) => (Value::Null, Some(e.code())),
    };
    Ok(Json(
        json!({"account":account,"as_of":s.today().to_string(),"open":open,"open_error":error,"bills":bills,"subscriptions":subscriptions,"plans":plans,"objections":objections::list(&s,Some(account)).await?}),
    ))
}

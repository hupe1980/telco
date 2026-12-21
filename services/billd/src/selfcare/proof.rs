//! Only a digest is stored for a shared proof. It has a finite lifetime and read budget.
use super::{account, missing, owned};
use crate::AppState;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use maud::{DOCTYPE, html};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use telco_core::replay::{BillReplay, MaskedReplay};
use telco_service::{auth::Caller, extract::Id, problem::Problem};
use uuid::Uuid;

const READS: i32 = 60;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

pub(crate) fn public_routes() -> Router<AppState> {
    Router::new()
        .route("/nachrechnen/{token}", get(page))
        .route("/nachrechnen/{token}/bundle", get(bundle))
        .route("/nachrechnen/{token}/qr.svg", get(qr))
        .route(
            "/nachrechnen/verify.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("verify.js"),
                )
            }),
        )
        .layer(middleware::map_response(super::private))
}
async fn lock(tx: &mut sqlx::PgConnection, id: Uuid) -> Result<(), Problem> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,10))")
        .bind(id.to_string())
        .execute(tx)
        .await?;
    Ok(())
}

pub(super) async fn issue(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<Json<Value>, Problem> {
    owned(&s, id, account(&c)?).await?;
    let token = Uuid::new_v4().simple().to_string();
    let path = format!("/nachrechnen/{token}");
    let until = s
        .today()
        .checked_add(time::Duration::days(7))
        .ok_or_else(super::invalid)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    lock(&mut tx, id).await?;
    sqlx::query("DELETE FROM bill_verification_links WHERE bill=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(
        "INSERT INTO bill_verification_links(digest,bill,expires_on,remaining)
        SELECT $1,bill_id,$3,$4 FROM available_bill_replays WHERE bill_id=$2",
    )
    .bind(Sha256::digest(token.as_bytes()).as_slice())
    .bind(id)
    .bind(until)
    .bind(READS)
    .execute(&mut *tx)
    .await?;
    if row.rows_affected() == 0 {
        if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM bill_replays WHERE bill_id=$1 AND facts ? 'voice_retention')")
            .bind(id).fetch_one(&mut *tx).await? { return Err(crate::api::expired_replay()); }
        return Err(missing());
    }
    tx.commit().await?;
    Ok(Json(
        json!({"path":path,"expires_on":until.to_string(),"qr_path":s.books.selfcare_origin.as_ref().map(|_|format!("{path}/qr.svg"))}),
    ))
}
pub(super) async fn revoke(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    owned(&s, id, account(&c)?).await?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    lock(&mut tx, id).await?;
    sqlx::query("DELETE FROM bill_verification_links WHERE bill=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
fn slots() -> Result<tokio::sync::SemaphorePermit<'static>, Problem> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static WINDOW: Mutex<Option<(Instant, usize)>> = Mutex::new(None);
    let mut window = WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (start, count) = window.get_or_insert_with(|| (Instant::now(), 0));
    if start.elapsed() >= Duration::from_secs(60) {
        *start = Instant::now();
        *count = 0;
    }
    if *count >= 240 {
        return Err(Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "selfcare.busy",
            "Bitte die Prüfung in einer Minute wiederholen.",
        ));
    }
    *count += 1;
    drop(window);
    SLOTS.try_acquire().map_err(|_| {
        Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "selfcare.busy",
            "Die Rechnungsprüfung ist ausgelastet. Bitte erneut versuchen.",
        )
    })
}
async fn consume(s: &AppState, token: &str) -> Result<Uuid, Problem> {
    if token.len() != 32 || !token.bytes().all(|v| v.is_ascii_hexdigit()) {
        return Err(missing());
    }
    sqlx::query_scalar("UPDATE bill_verification_links SET remaining=remaining-1 WHERE digest=$1 AND expires_on>$2 AND remaining>0 RETURNING bill")
        .bind(Sha256::digest(token.as_bytes()).as_slice()).bind(s.today()).fetch_optional(&s.pool).await?.ok_or_else(missing)
}
async fn proof(s: &AppState, id: Uuid) -> Result<MaskedReplay, Problem> {
    let (day,facts,expected):(time::Date,Value,Value)=sqlx::query_as("SELECT b.sealed_on,r.facts,jsonb_build_object('totals',b.content->'totals') FROM bills b JOIN available_bill_replays r ON r.bill_id=b.id WHERE b.id=$1")
        .bind(id).fetch_optional(&s.pool).await?.ok_or_else(missing)?;
    let unsupported = || {
        Problem::invalid(
            "selfcare.replay-format",
            "Dieses Prüfformat wird noch nicht unterstützt.",
        )
    };
    BillReplay {
        format: telco_core::replay::Format::V1,
        number: String::new(),
        sealed_on: day,
        facts: serde_json::from_value(facts).map_err(|_| unsupported())?,
        expected,
    }
    .masked()
    .map_err(|_| unsupported())
}
async fn bundle(
    State(s): State<AppState>,
    Path(token): Path<String>,
) -> Result<Json<Value>, Problem> {
    let _permit = slots()?;
    let replay = proof(&s, consume(&s, &token).await?).await?;
    let mut books = BTreeMap::new();
    for key in replay.facts.books.keys() {
        let files = s
            .books
            .replay_sources
            .get(key)
            .ok_or_else(|| Problem::not_found("Freigegebenes Preisbuch"))?;
        books.insert(
            key.clone(),
            files
                .iter()
                .map(|(name, text)| json!({"name":name,"text":text}))
                .collect::<Vec<_>>(),
        );
    }
    Ok(Json(json!({"op":"verify","replay":replay,"books":books})))
}
async fn qr(State(s): State<AppState>, Path(token): Path<String>) -> Result<Response, Problem> {
    let _permit = slots()?;
    let origin = s.books.selfcare_origin.as_ref().ok_or_else(missing)?;
    consume(&s, &token).await?;
    let svg = telco_render::qr::svg(&format!("{origin}/nachrechnen/{token}"))
        .ok_or_else(super::invalid)?;
    Ok(([(header::CONTENT_TYPE, "image/svg+xml")], svg).into_response())
}

fn amount(v: &Value) -> String {
    v.as_str()
        .map_or_else(|| "—".into(), |n| format!("{} €", n.replace('.', ",")))
}
fn markup(content: &maud::Markup) -> String {
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8"; meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex,nofollow"; meta name="referrer" content="no-referrer"; title { "Abrechnung nachrechnen" }
                link rel="stylesheet" href="/selfcare.css";
            }
            body class="sc-page" {
                main class="sc-wrap" { h1 { "Abrechnung nachrechnen" } section class="sc-card" { (content) } }
            }
        }
    }
    .into_string()
}
fn document(status: StatusCode, content: &maud::Markup) -> Response {
    (status,[(header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'"),(header::X_CONTENT_TYPE_OPTIONS,"nosniff")],Html(markup(content))).into_response()
}
fn gone() -> maud::Markup {
    html! {
        h2 { "Dieser Prüflink ist nicht mehr verfügbar." }
        p { "Bitten Sie die Person, die die Abrechnung geteilt hat, um einen neuen Link." }
    }
}
async fn page(State(s): State<AppState>, Path(token): Path<String>) -> Result<Response, Problem> {
    let _permit = slots()?;
    let id = match consume(&s, &token).await {
        Ok(id) => id,
        Err(e) if e.status() == StatusCode::NOT_FOUND => {
            return Ok(document(e.status(), &gone()));
        }
        Err(e) => return Err(e),
    };
    let replay = match proof(&s, id).await {
        Ok(replay) => replay,
        Err(e) if e.code() == "selfcare.replay-format" => {
            return Ok(document(
                e.status(),
                &html! { h2 { "Dieses Prüfformat wird nicht unterstützt." } },
            ));
        }
        Err(e) => return Err(e),
    };
    let local = replay
        .facts
        .books
        .keys()
        .all(|r| s.books.replay_sources.contains_key(r));
    let report = replay.check(&|key| s.books.get(key));
    let title = match report["status"].as_str() {
        Some("match") => "Alle Positionen stimmen überein.",
        Some("mismatch") => "Die Abrechnung weicht von der Berechnung ab.",
        Some("missing-book") => "Das ursprüngliche Preisbuch fehlt.",
        Some("changed-book") => "Der Preisbuch-Hash weicht ab.",
        _ => "Die Abrechnung kann derzeit nicht geprüft werden.",
    };
    let content = html! {
        h2 { (title) }
        p { "Abrechnungsmonat " (replay.facts.period.to_string()) ". Verglichen werden Positionen, Leistungszeiträume, Steuersätze und Summen." }
        @if let Some(lines) = report["lines"].as_array() {
            p { strong { "Gesamt " (amount(&report["expected_gross"])) } " · Nachgerechnet " (amount(&report["actual_gross"])) }
            h3 { "Rechnungspositionen" }
            ol class="sc-stack" {
                @for line in lines {
                    li {
                        @let expected = &line["expected"];
                        @let actual = &line["actual"];
                        strong { (amount(&expected["amount"])) }
                        " · " (if line["matches"] == true { "Stimmt überein" } else { "Abweichung" })
                        @if expected.is_null() {
                            p { "Zusätzliche berechnete Position: " (amount(&actual["amount"])) }
                        } @else if actual.is_null() {
                            p { "Diese Position fehlt in der Nachrechnung." }
                        } @else {
                            @for (key, label) in [("amount","Betrag"),("from","Von"),("to","Bis"),("rate","Steuersatz"),("item","Tarifposition"),("kind","Art")] {
                                @if actual[key] != expected[key] {
                                    p { (label) " laut Abrechnung: " (expected[key].as_str().unwrap_or("—")) ". Nachgerechnet: " (actual[key].as_str().unwrap_or("—")) "." }
                                }
                            }
                        }
                    }
                }
            }
        }
        @if local {
            button class="sc-button" id="verify" type="button" hidden {}
            p id="local" role="status" {}
            script src="/nachrechnen/verify.js" defer {}
        } @else {
            p { "Eine lokale Prüfung ist für dieses Preisbuch nicht freigegeben." }
        }
    };
    Ok(document(StatusCode::OK, &content))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser suite of the self-care kit checks this page in light, dark and at 320 px.
    #[test]
    fn the_page_the_browser_checks_is_the_page_we_serve() {
        let page = markup(&gone());
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/selfcare/tests/pages/proof.html"
        );
        if std::env::var_os("UPDATE_PAGES").is_some() {
            std::fs::write(path, &page).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            page,
            "UPDATE_PAGES=1 rewrites it"
        );
    }
}

//! The customer's page of the balance. The JSON and HTML routes share the ownership check.
use axum::{
    Extension, Json,
    extract::State,
    http::header::CACHE_CONTROL,
    response::{Html, IntoResponse, Response},
};
use maud::{DOCTYPE, Markup, PreEscaped, html};
use serde_json::Value;
use telco_service::{auth::Caller, extract::Id, problem::Problem};

use super::get;
use crate::App;

/// The shared design and the look of a consumer page; the document stays self-contained.
const STYLE: &str = concat!(
    include_str!("../../../../web/selfcare/public/stack.css"),
    include_str!("../../../../web/selfcare/public/page.css")
);

fn euros(value: &Value) -> String {
    value.as_i64().map_or_else(
        || "ausstehend".into(),
        |n| {
            let v = n.unsigned_abs();
            let sign = if n < 0 { "−" } else { "" };
            format!("{sign}{},{:02} €", v / 100, v % 100)
        },
    )
}

fn label(value: &Value) -> &str {
    match value.as_str() {
        Some("restrict") => "Einschränkung",
        Some("release") => "Freigabe",
        Some("pending") => "Bestätigung ausstehend",
        Some("failed") => "Übermittlung fehlgeschlagen",
        Some("confirmed") => "Bestätigt",
        Some("empty") => "Guthaben aufgebraucht",
        Some("shortfall") => "Zahlung in Klärung",
        Some("cap") => "Monatslimit erreicht",
        Some("cleared") => "Voraussetzungen für Freigabe erfüllt",
        Some("resolution") => "Prüfung abgeschlossen",
        Some("fund") => "Aufladung",

        Some("online") => "Online-Abrechnung",
        Some("charge") => "Nutzung",
        Some("reversal") => "Rückbuchung",
        _ => "Keine Angabe",
    }
}

fn timestamp(value: &Value) -> Markup {
    use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
    let stamp = value
        .as_str()
        .and_then(|raw| OffsetDateTime::parse(raw, &Rfc3339).ok());
    html! {
        @if let Some(stamp) = stamp {
            @let utc = stamp.to_offset(UtcOffset::UTC);
            time datetime=(value.as_str().unwrap_or_default()) {
                (telco_core::period::german(utc.date())) ", " (format!("{:02}:{:02} UTC", utc.hour(), utc.minute()))
            }
        } @else { "noch kein Zeitpunkt" }
    }
}

fn statement(w: &Value) -> Markup {
    let control = &w["restriction"];
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Mein Prepaid-Guthaben" }
                style { (PreEscaped(STYLE)) }
            }
            body { main {
                h1 { "Mein Prepaid-Guthaben" }
                section {
                    h2 { "Verfügbares Guthaben" }
                    p class="amount" { (euros(&w["available_cents"])) }
                    @if w["reserved_cents"].as_i64().is_some_and(|cents| cents>0) {
                        p { "Für laufende Sitzungen reserviert: " strong { (euros(&w["reserved_cents"])) }
                            ". Gebuchtes Guthaben: " (euros(&w["balance_cents"])) "." }
                    }
                    p { "Diesen Monat verbraucht: " strong { (euros(&w["spent_cents"])) }
                        " von " (euros(&w["cap_cents"])) "." }
                    @if let Some(rf) = w["rf"].as_str() {
                        p { "Verwendungszweck für Ihre Aufladung: " strong { (rf) }
                            ". Das Guthaben steigt, sobald Ihre Überweisung eingegangen ist." }
                    }
                    p { "Eine Aufladung erhöht das Guthaben. Das Monatslimit bleibt bestehen." }
                }
                section {
                    h2 { "Netzstatus" }
                    @if control.is_object() {
                        dl {
                            dt { "Auftrag" } dd { (label(&control["action"])) " · " (label(&control["reason"])) }
                            dt { "Entschieden am" } dd { (timestamp(&control["ready_at"])) }
                            dt { "Übermittlung" } dd { (label(&control["status"])) }
                            dt { "Zuletzt vom Netz bestätigt" }
                            dd { @if control["last_confirmed_action"].is_string() {
                                (label(&control["last_confirmed_action"])) " · " (timestamp(&control["last_confirmed_at"]))
                            } @else { "Noch keine Bestätigung" } }
                        }
                    } @else { p { "Kein Netzauftrag vorhanden." } }
                    p { "Aktualisierungen können einige Minuten dauern. Notrufe bleiben möglich." }
                    p { "Letzte Kontobuchung: " (timestamp(&w["last_processed_at"])) }
                    p { "Letzte Nutzungsbewertung: " (timestamp(&w["last_rated_at"])) }
                }
                section {
                    h2 { "Letzte Buchungen" }
                    @if let Some(rows) = w["movements"].as_array().filter(|rows| !rows.is_empty()) {
                        ul { @for row in rows { li {
                            span { @if row["kind"] == "cap" { "Limitänderung" } @else { (label(&row["kind"])) } " · " (row["date"].as_str().unwrap_or("Datum ausstehend")) }
                            strong { (euros(&row["delta_cents"])) }
                            @if let Some(month) = row["service_month"].as_str().and_then(|date| date.get(..7)) {
                                small { "Leistungsmonat " (month) }
                            }
                            @if let Some(reason) = row["reason"].as_str() {
                                small { (reason) }
                            }
                            @if row["exposure_cents"].as_i64().is_some_and(|cents| cents > 0) {
                                small { "Vom Betreiber übernommen: " (euros(&row["exposure_cents"])) }
                            }

                        } } }
                    } @else { p { "Noch keine Buchungen." } }
                }
            } }
        }
    }
}

pub(super) async fn page(
    state: State<App>,
    caller: Extension<Caller>,
    id: Id,
) -> Result<Response, Problem> {
    let Json(wallet) = get(state, caller, id).await?;
    Ok((
        [(CACHE_CONTROL, "private, no-store")],
        Html(statement(&wallet).into_string()),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The browser suite of the self-care kit checks this page in light, dark and at 320 px.
    #[test]
    fn the_page_the_browser_checks_is_the_page_we_serve() {
        let page = statement(&json!({
            "available_cents":1500, "reserved_cents":200, "balance_cents":1700,
            "spent_cents":500, "cap_cents":2500, "rf":"RF18539007547034",
            "restriction":{"action":"release","status":"confirmed","reason":"cleared",
                "ready_at":"2026-11-04T11:30:00Z",
                "last_confirmed_action":"release","last_confirmed_at":"2026-11-04T11:37:24Z"},
            "movements":[
                {"date":"2026-11-06","kind":"reversal","delta_cents":-500,"exposure_cents":0,
                    "reason":"Von der Bank zurückgebucht: Verdacht auf Betrug (FRAD)"},
                {"date":"2026-11-04","kind":"fund","delta_cents":2000,"exposure_cents":0},
                {"date":"2026-11-03","kind":"charge","delta_cents":-180,"exposure_cents":60,"service_month":"2026-11-01"}],
            "last_processed_at":"2026-11-04T11:37:24Z", "last_rated_at":"2026-11-04T11:00:00Z"
        }))
        .into_string();
        let page = page.replace(STYLE, "");
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/selfcare/tests/pages/wallet.html"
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

    #[test]
    fn wallet_statement_separates_requested_release_and_confirmed_restriction() {
        let page = statement(&json!({
            "available_cents":1500, "spent_cents":500, "cap_cents":500,
            "restriction":{"action":"release","status":"pending","reason":"cleared","last_confirmed_action":"restrict"},
            "movements":[{"date":"<test>","kind":"charge","delta_cents":-180,"exposure_cents":60,"service_month":"2026-11-01","actor":"private-finance","input":{"reference":"secret"}},
                {"date":"2026-11-06","kind":"reversal","delta_cents":-500,"reason":"<b>Rückgabe</b>"}],
            "last_processed_at":"2026-11-04T11:37:24Z"
        })).into_string();
        for visible in [
            "15,00 €",
            "5,00 €",
            "−1,80 €",
            "Freigabe",
            "Bestätigung ausstehend",
            "Einschränkung",
            "&lt;test&gt;",
            "11:37 UTC",
            "0,60 €",
            "Leistungsmonat 2026-11",
            "Rückbuchung",
            "&lt;b&gt;Rückgabe&lt;/b&gt;",
        ] {
            assert!(page.contains(visible), "{visible}");
        }
        for private in ["private-finance", "secret", "<test>", "<b>"] {
            assert!(!page.contains(private));
        }
    }
}

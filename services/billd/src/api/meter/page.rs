//! Accessible customer view. Only the fixed styles and script are trusted markup.
use maud::{DOCTYPE, Markup, PreEscaped, html};
use telco_core::period::german;
use telco_render::view::data_volume;

use super::Meter;

/// The shared design and the look of a consumer page; the document stays self-contained.
const STYLE: &str = concat!(
    include_str!("../../../../../web/selfcare/public/stack.css"),
    include_str!("../../../../../web/selfcare/public/page.css")
);

pub(super) fn render(m: &Meter, editable: bool) -> Markup {
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Datenverbrauch · " (m.period.german()) }
                style { (PreEscaped(STYLE)) }
            }
            body { main {
                header {
                    h1 { "Datenverbrauch" }
                    form method="get" {
                        label for="period" { "Abrechnungsmonat" }
                        div { input id="period" name="period" type="month" value=(m.period); " "
                            button type="submit" { "Anzeigen" } }
                    }
                }
                @if m.volumes.is_empty() {
                    p { "Für diesen Zeitraum liegt kein begrenztes Datenvolumen vor." }
                }
                @for v in &m.volumes {
                    article {
                        h2 { (v.label) }
                        p { (german(v.from)) " – " (german(v.to)) }
                        p class="amount" { (v.percent.replace('.',",")) " %" }
                        meter min="0" max=(v.agreed_bytes) value=(v.used_bytes) aria-label=(v.label) {}
                        p { strong { (data_volume(&v.used_bytes)) } " von " (data_volume(&v.agreed_bytes)) " verbraucht." }
                    }
                }
                section {
                    h2 { "Datenstand" }
                    @if m.closed { p { "Abgeschlossener Monat · Werte bei Rechnungsstellung." } }
                    dl {
                        dt { "Bestätigt bis" } dd { (m.coverage_through.as_deref().unwrap_or("noch nicht bestätigt")) }
                        dt { "Letzte Nutzung" } dd { (m.last_usage_on.as_deref().unwrap_or("keine Meldung")) }
                        dt { "Letzter Dateneingang" } dd { (m.last_received_on.as_deref().unwrap_or("keine Meldung")) }
                    }
                    @if m.feed_state!="complete" {
                        p { "Für diesen Zeitraum fehlen noch Bestätigungen oder es liegen ungeklärte Meldungen vor." }
                    }
                }
                @if !m.notices.is_empty() {
                    section {
                        h2 { "Hinweise zum Verbrauch" }
                        @for notice in &m.notices {
                            p { time datetime=(notice.decided_on) {(notice.decided_on)} " · " (notice.message) }
                        }
                    }
                }
                section {
                    h2 { "80-%-Hinweis" }
                    p id="setting" role="status" {
                        @if m.notice_enabled {"Aktiviert."} @else {"Abbestellt."}
                    }
                    @if editable {
                        button id="toggle" type="button" data-enabled=(!m.notice_enabled) {
                            @if m.notice_enabled {"Kostenlos abbestellen"} @else {"Kostenlos bestellen"}
                        }
                    }
                }
                footer { "Anschluss " (m.subscription) }
            }
            @if editable { script { (PreEscaped(include_str!("preference.js"))) } }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The browser suite of the self-care kit checks this page in light, dark and at 320 px.
    #[test]
    fn the_page_the_browser_checks_is_the_page_we_serve() {
        let volume = json!({
            "subscription":"00000000-0000-7000-8000-000000000001","allowance":"data",
            "label":"Datenvolumen 20 GB","from":"2026-11-01","to":"2026-11-30",
            "agreed_bytes":"20000000000","used_bytes":"16400000000","percent":"82.0"
        });
        let page = render(
            &Meter {
                subscription: uuid::Uuid::from_u128(1),
                period: "2026-11".parse().unwrap(),
                closed: false,
                volumes: vec![serde_json::from_value(volume).unwrap()],
                notices: Vec::new(),
                notice_enabled: true,
                last_usage_on: Some("2026-11-20".into()),
                last_received_on: Some("2026-11-21".into()),
                coverage_through: Some("2026-11-20".into()),
                feed_state: "complete",
            },
            true,
        )
        .into_string();
        let page = page.replace(STYLE, "");
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/selfcare/tests/pages/meter.html"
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

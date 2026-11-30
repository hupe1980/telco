//! Accessible customer view. Only the fixed styles and script are trusted markup.
use maud::{DOCTYPE, Markup, PreEscaped, html};
use telco_core::period::german;

use super::Meter;

fn grouped(digits: &str) -> String {
    let mut output = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            output.push('.');
        }
        output.push(ch);
    }
    output
}

pub(super) fn render(m: &Meter, editable: bool) -> Markup {
    html! {
        (DOCTYPE)
        html lang="de" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "Datenverbrauch · " (m.period.german()) }
                style { (PreEscaped(include_str!("page.css"))) }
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
                        p class="share" { (v.percent.replace('.',",")) " %" }
                        meter min="0" max=(v.agreed_bytes) value=(v.used_bytes) aria-label=(v.label) {}
                        p { strong { (grouped(&v.used_bytes)) " Byte" } " von " (grouped(&v.agreed_bytes)) " Byte verbraucht." }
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

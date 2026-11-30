//! Only the explicitly public procedure, filing routes and four means reach the draft.
use super::{Review, hours};
use crate::input::Object;
use std::fmt::Write as _;
use telco_core::period::german;

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(super) fn render(report: &Review) -> String {
    let registry = &report.registry;
    let scope = &registry.scope.0;
    let provider = esc(&scope.provider);
    let mut page = format!(
        r#"<!doctype html>
<html lang="de"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<title>Beschwerdeverfahren bei {provider}</title><style>{}</style></head>
<body><main><header><p class="provider">{provider}</p><h1>Beschwerdeverfahren</h1><p>{}</p></header>
<section aria-labelledby="kontakt"><h2 id="kontakt">Beschwerde einreichen</h2><ul class="channels">"#,
        include_str!("draft.css"),
        esc(&registry.procedure)
    );
    for Object(channel) in &registry.channels {
        let label = esc(&channel.label);
        let _ = write!(
            page,
            "<li><h3>{label}</h3><p>{}</p>",
            esc(&channel.instructions)
        );
        if let Some(url) = &channel.url {
            let _ = write!(
                page,
                r#"<a href="{}">Beschwerde einreichen · {label}</a>"#,
                esc(url)
            );
        }
        page.push_str("</li>");
    }
    let last = scope.until.previous_day().unwrap_or(scope.from);
    let _ = write!(
        page,
        r#"</ul></section><section aria-labelledby="dauer"><h2 id="dauer">Bearbeitungsdauer</h2>
<table><caption>Abgeschlossene Beschwerden vom {} bis einschließlich {} (Ortszeit Berlin)</caption>
<thead><tr><th scope="col">Thema</th><th scope="col">Durchschnittliche Dauer</th></tr></thead><tbody>"#,
        german(scope.from),
        german(last)
    );
    for (label, measure) in [
        "Alle Beschwerden",
        "Qualität der Dienstleistungen",
        "Vertragsdurchführung",
        "Abrechnung",
    ]
    .iter()
    .zip(report.totals.measures)
    {
        let display = hours(measure).map_or_else(
            || "Keine abgeschlossenen Beschwerden".to_owned(),
            |h| format!("{} Stunden", h.replace('.', ",")),
        );
        let _ = write!(
            page,
            r#"<tr><th scope="row">{label}</th><td>{display}</td></tr>"#
        );
    }
    page.push_str("</tbody></table><p>Die Dauer läuft vom ersten Eingang bis zum endgültigen Abschluss und umfasst Nächte und Wochenenden. Wiedereröffnete Beschwerden zählen einmal beim endgültigen Abschluss. Offene Fälle sind ausgenommen.</p><p>Der Gesamtdurchschnitt umfasst alle Themen. Eine Beschwerde kann mehrere Themen betreffen. Pro Zeile teilen wir die gesamte Bearbeitungszeit durch die Zahl der abgeschlossenen Beschwerden und runden auf eine Nachkommastelle.</p></section></main></body></html>");
    page
}

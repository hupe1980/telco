use super::{Declaration, Html, Uuid};

/// The shared design and the look of a consumer page; the document stays self-contained.
const STYLE: &str = concat!(
    include_str!("../../../../../web/selfcare/public/stack.css"),
    include_str!("../../../../../web/selfcare/public/page.css")
);
/// The icons of a refusal and of a settled matter, from the shared set.
const WARN: &str = r#"<svg aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10 3 17.5 16.5h-15Zm0 5v3.5m0 2.5v.5"/></svg>"#;
const CHECK: &str = r#"<svg aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 10.5 8 14l7.5-8"/></svg>"#;

pub async fn show() -> Html<String> {
    Html(render(
        &Declaration {
            id: Uuid::now_v7(),
            kind: "ordinary".into(),
            ..Declaration::default()
        },
        None,
    ))
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub(super) fn confirmation(receipt: &str) -> String {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(receipt);
    format!(
        r#"<!doctype html><html lang="de"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Kündigung eingegangen</title><style>{STYLE}</style>
<main><h1>Kündigung eingegangen</h1><p data-status="done">{CHECK}<span>Ihre Kündigung ist eingegangen. Speichern Sie den Beleg.</span></p><p><a class="button" download="kuendigungsbeleg.txt" href="data:text/plain;charset=utf-8;base64,{encoded}">Beleg als Text speichern</a></p><section><pre>{}</pre></section></main></html>"#,
        escape(receipt)
    )
}

pub(super) fn render(d: &Declaration, error: Option<(&str, &str)>) -> String {
    let mark = |id| {
        if error.is_some_and(|(field, _)| field == id) {
            " aria-invalid=\"true\" aria-describedby=\"error\""
        } else {
            ""
        }
    };
    let message = error.map_or_else(String::new, |(field, text)| {
        format!(r##"<p id="error" role="alert" data-status="critical">{WARN}<a href="#{field}">{text}</a></p>"##)
    });
    let ordinary = if d.kind == "ordinary" { "selected" } else { "" };
    let extraordinary = if d.kind == "extraordinary" {
        "selected"
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html lang="de"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Vertrag kündigen</title><style>{STYLE}</style>
<main><h1>Vertrag kündigen</h1><p>Sie können hier ohne Anmeldung kündigen. Nach dem Absenden erhalten Sie einen speicherbaren Beleg. Wir schicken die Eingangsbestätigung auch an die angegebene E-Mail-Adresse.</p>{message}
<form action="/kuendigen" method="post"><input type="hidden" name="id" value="{}">
<label for="name">Vor- und Nachname</label><input id="name" name="name" autocomplete="name" required maxlength="160" value="{}"{}>
<label for="contract">Vertragsnummer oder eindeutige Vertragsbezeichnung</label><input id="contract" name="contract" required maxlength="160" value="{}"{}>
<label for="email">E-Mail für die Bestätigung</label><input id="email" name="email" type="email" autocomplete="email" required maxlength="254" value="{}"{}>
<label for="kind">Art der Kündigung</label><select id="kind" name="kind"{}><option value="ordinary" {ordinary}>Ordentliche Kündigung</option><option value="extraordinary" {extraordinary}>Außerordentliche Kündigung</option></select>
<label for="reason">Grund (bei außerordentlicher Kündigung erforderlich)</label><textarea id="reason" name="reason" maxlength="1600"{}>{}</textarea>
<label for="requested_on">Gewünschtes Vertragsende (optional)</label><p id="date-help">Ohne Datum kündigen Sie zum frühestmöglichen Zeitpunkt.</p><input id="requested_on" name="requested_on" type="date" value="{}" {}>
<button type="submit">Jetzt kündigen</button></form></main></html>"#,
        d.id,
        escape(&d.name),
        mark("name"),
        escape(&d.contract),
        mark("contract"),
        escape(&d.email),
        mark("email"),
        mark("kind"),
        mark("reason"),
        escape(&d.reason),
        escape(&d.requested_on),
        if error.is_some_and(|(field, _)| field == "requested_on") {
            "aria-invalid=\"true\" aria-describedby=\"date-help error\""
        } else {
            "aria-describedby=\"date-help\""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn golden(name: &str, page: &str) {
        let page = page.replace(STYLE, "");
        let path = format!(
            "{}/../../web/selfcare/tests/pages/{name}.html",
            env!("CARGO_MANIFEST_DIR")
        );
        if std::env::var_os("UPDATE_PAGES").is_some() {
            std::fs::write(&path, &page).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            page,
            "UPDATE_PAGES=1 rewrites it"
        );
    }

    /// The browser suite of the self-care kit checks these pages in light, dark and at 320 px.
    #[test]
    fn the_pages_the_browser_checks_are_the_pages_we_serve() {
        let declaration = Declaration {
            id: Uuid::from_u128(1),
            kind: "ordinary".into(),
            name: "Erika Beispiel".into(),
            ..Declaration::default()
        };
        golden(
            "cancellation",
            &render(
                &declaration,
                Some(("contract", "Bitte nennen Sie den Vertrag.")),
            ),
        );
        golden(
            "cancellation-receipt",
            &confirmation("Kündigung\nVertrag: KD-000001\nEingang: 05.11.2026, 10:15 Uhr"),
        );
    }
}

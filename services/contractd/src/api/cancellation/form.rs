use super::{Declaration, Html, Uuid};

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
<title>Kündigung eingegangen</title><style>
:root{{color-scheme:light dark;font:100%/1.55 system-ui}}main{{max-width:38rem;margin:auto;padding:1.25rem}}pre{{font:inherit;white-space:pre-wrap;overflow-wrap:anywhere}}a{{display:inline-block;padding:.55rem 0}}:focus-visible{{outline:3px solid currentColor;outline-offset:3px}}</style>
<main><h1>Kündigung eingegangen</h1><a download="kuendigungsbeleg.txt" href="data:text/plain;charset=utf-8;base64,{encoded}">Beleg als Text speichern</a><pre>{}</pre></main></html>"#,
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
        format!(r##"<p id="error" role="alert"><a href="#{field}">{text}</a></p>"##)
    });
    let ordinary = if d.kind == "ordinary" { "selected" } else { "" };
    let extraordinary = if d.kind == "extraordinary" {
        "selected"
    } else {
        ""
    };
    format!(
        r#"<!doctype html><html lang="de"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Vertrag kündigen</title><style>
:root{{color-scheme:light dark;font:100%/1.55 system-ui}}body{{max-width:38rem;margin:auto;padding:1.25rem}}h1{{line-height:1.2}}label{{display:block;margin-top:1rem;font-weight:650}}input,select,textarea,button{{font:inherit;padding:.65rem;box-sizing:border-box;width:100%}}textarea{{min-height:5rem}}button{{margin-top:1.5rem;font-weight:bold}}:focus-visible{{outline:3px solid currentColor;outline-offset:3px}}</style>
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

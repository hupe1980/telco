//! `telco why`: why each line of a sealed bill costs what it costs, from billd's rules.

use telco_core::explain::{Briefing, Cite, ContractEvent, Explanation, Verdict};

/// Reads bill `id`'s explanation from billd.
///
/// # Errors
/// A German sentence when billd is unreachable or refuses.
pub async fn explanation(billd: &str, token: &str, id: &str) -> Result<Explanation, String> {
    let url = format!(
        "{}/bills/{}/explanation",
        billd.trim_end_matches('/'),
        id.trim()
    );
    let res = reqwest::Client::new()
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| format!("billd antwortet nicht unter {billd}"))?;
    let status = res.status();
    if !status.is_success() {
        let v: serde_json::Value = res.json().await.unwrap_or_default();
        return Err(format!(
            "Abrechnung {id}: {} {}",
            status.as_u16(),
            v["code"].as_str().unwrap_or_default()
        ));
    }
    res.json()
        .await
        .map_err(|e| format!("Unerwartete Antwort von billd: {e}"))
}

/// A citation in a few words for the terminal.
#[must_use]
pub fn cite(c: &Cite) -> String {
    match c {
        Cite::Rule { book, rule, .. } => format!("Tarif {book} · {rule}"),
        Cite::Contract { event, date, .. } => {
            let what = match event {
                ContractEvent::Start => "Vertragsbeginn",
                ContractEvent::End => "Vertragsende",
                ContractEvent::PlanChange => "Tarifwechsel",
            };
            let day = telco_core::period::parse_date(date)
                .map_or_else(|_| date.clone(), telco_core::period::german);
            format!("{what} {day}")
        }
        Cite::Usage { records } if records.len() == 1 => "1 Nutzungsdatensatz".into(),
        Cite::Usage { records } => format!("{} Nutzungsdatensätze", records.len()),
        Cite::Previous { month, charges } => {
            format!("{} berechnete Position(en) für {month}", charges.len())
        }
    }
}

/// The verdict in a few German words.
#[must_use]
pub fn verdict(b: &Briefing) -> String {
    match &b.verdict {
        Verdict::Confirmed => "nachgerechnet".into(),
        Verdict::Unknown { missing } => format!("nicht bestätigt: {}", missing.german()),
    }
}

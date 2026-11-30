//! Download a sealed rating case without exposing the bearer credential.
use telco_core::replay::BillReplay;

/// Retrieve the same JSON fixture the Desk downloads. Keep its original bytes.
pub async fn export(base: &str, reference: &str, token: Option<&str>) -> Result<Vec<u8>, String> {
    let mut url = reqwest::Url::parse(base).map_err(|_| "Ungültige billd-Adresse")?;
    url.path_segments_mut()
        .map_err(|()| "Ungültige billd-Adresse")?
        .pop_if_empty()
        .push("bill-replays")
        .push(reference);
    let mut request = reqwest::Client::new().get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .await
        .map_err(|_| "billd ist nicht erreichbar")?;
    let status = response.status();
    if !status.is_success() {
        let problem = response
            .json::<serde_json::Value>()
            .await
            .unwrap_or_default();
        return Err(format!(
            "billd HTTP {}: {}",
            status.as_u16(),
            problem["code"].as_str().unwrap_or("Fehler")
        ));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| "Unvollständiger Prüffall")?;
    serde_json::from_slice::<BillReplay>(&bytes).map_err(|_| "Ungültiger Prüffall von billd")?;
    Ok(bytes.to_vec())
}

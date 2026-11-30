//! `telco why`: a sealed bill's lines and their „Warum?", from billd.

use serde_json::Value;

/// One explained line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explained {
    /// 1-based position on the bill.
    pub n: usize,
    /// The product the line belongs to.
    pub product: String,
    /// The label.
    pub label: String,
    /// `05.10.2026 – 31.10.2026`.
    pub period: String,
    /// `43,54 €`.
    pub amount: String,
    /// The explanation.
    pub why: String,
}

/// Reads bill `id` from billd and returns its lines, or line `n` only.
pub async fn lines(
    billd: &str,
    token: &str,
    id: &str,
    n: Option<usize>,
) -> Result<(String, Vec<Explained>), String> {
    let url = format!("{}/bills/{}", billd.trim_end_matches('/'), id.trim());
    let res = reqwest::Client::new()
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| format!("billd antwortet nicht unter {billd}"))?;
    let status = res.status();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(format!(
            "Rechnung {id}: {} {}",
            status.as_u16(),
            v["code"].as_str().unwrap_or_default()
        ));
    }
    let doc = &v["content"]["document"];
    let mut out = Vec::new();
    for g in doc["groups"].as_array().into_iter().flatten() {
        for l in g["lines"].as_array().into_iter().flatten() {
            let date = |k: &str| {
                l[k].as_str()
                    .and_then(|d| telco_core::period::parse_date(d).ok())
                    .map(telco_core::period::german)
                    .unwrap_or_default()
            };
            let (from, to) = (date("from"), date("to"));
            out.push(Explained {
                n: out.len() + 1,
                product: g["product"].as_str().unwrap_or_default().to_owned(),
                label: l["label"].as_str().unwrap_or_default().to_owned(),
                period: if from == to {
                    from
                } else {
                    format!("{from} – {to}")
                },
                amount: l["amount"]
                    .as_str()
                    .and_then(|a| a.parse().ok())
                    .map(telco_core::money::eur)
                    .unwrap_or_default(),
                why: l["why"].as_str().unwrap_or_default().to_owned(),
            });
        }
    }
    if let Some(n) = n {
        out.retain(|l| l.n == n);
        if out.is_empty() {
            return Err(format!("Rechnung {id} hat keine Zeile {n}"));
        }
    }
    Ok((doc["number"].as_str().unwrap_or_default().to_owned(), out))
}

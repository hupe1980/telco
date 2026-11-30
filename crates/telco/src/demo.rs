//! `telco demo`: a year through the services' public APIs, then the proof that it
//! adds up.
//!
//! Three customers sign up on contractd; one changes plan, one has usage, one ends its
//! contract, one bill is cancelled with a Stornorechnung. Each month contractd's clock
//! moves first (it delivers that day's facts to billd before it answers), then billd's.
//! Afterwards every bill and account is checked: lines sum to the bill, numbers are
//! unique and rise per account, a Stornorechnung negates exactly its bill, the ledger's
//! receivable equals the sum of the bills, no month is billed twice. It refuses to run
//! against a service that is not on a test clock — before its first write.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::{Date, Month};

/// Where the services are and the token.
#[derive(Debug, Clone)]
pub struct Target {
    /// contractd's base URL.
    pub contractd: String,
    /// billd's base URL.
    pub billd: String,
    /// accountingd's base URL.
    pub accountingd: String,
    /// chargingd’s base URL.
    pub chargingd: String,
    /// The reference usage service, when the estate runs it.
    pub usaged: Option<String>,
    /// The API token.
    pub token: String,
}

/// What the demo did and found.
#[derive(Debug, Default, Clone)]
pub struct Outcome {
    /// Months played.
    pub months: u32,
    /// Bills sealed (invoices and final bills).
    pub bills: usize,
    /// Stornorechnungen.
    pub credit_notes: usize,
    /// Months that wait for a person (the public authority without an invoice e-mail).
    pub held: usize,
    /// The sum of every difference found, in euros (0 when it adds up).
    pub difference: Decimal,
    /// Broken invariants, one sentence each.
    pub findings: Vec<String>,
}

impl Outcome {
    /// The closing sentence.
    pub fn sentence(&self) -> String {
        let waiting = match self.held {
            0 => String::new(),
            1 => " 1 Rechnung wartet auf eine E-Mail-Adresse — im Desk unter Eingang.".to_owned(),
            n => format!(" {n} Rechnungen warten — im Desk unter Eingang."),
        };
        format!(
            "{} Monate, {} Rechnungen, {} Storno, {} Differenz.{waiting}",
            self.months,
            self.bills,
            self.credit_notes,
            if self.difference.is_zero() {
                "0 Cent".to_owned()
            } else {
                telco_core::money::eur(self.difference)
            }
        )
    }
}

struct Api {
    client: reqwest::Client,
    t: Target,
}

impl Api {
    async fn call(
        &self,
        method: reqwest::Method,
        url: String,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let mut req = self
            .client
            .request(method.clone(), &url)
            .bearer_auth(&self.t.token);
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req
            .send()
            .await
            .map_err(|_| format!("{method} {}: keine Antwort", strip_host(&url)))?;
        let status = res.status();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            Ok(v)
        } else {
            Err(format!(
                "{method} {} → {} {}",
                strip_host(&url),
                status.as_u16(),
                v["code"].as_str().unwrap_or_default()
            ))
        }
    }

    async fn c(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.call(
            method,
            format!("{}{path}", self.t.contractd.trim_end_matches('/')),
            body.as_ref(),
        )
        .await
    }

    async fn b(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.call(
            method,
            format!("{}{path}", self.t.billd.trim_end_matches('/')),
            body.as_ref(),
        )
        .await
    }
}

fn strip_host(url: &str) -> &str {
    url.find("://")
        .and_then(|i| url[i + 3..].find('/').map(|j| &url[i + 3 + j..]))
        .unwrap_or(url)
}

fn id(v: &Value) -> Result<String, String> {
    v["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "an answer without id".to_owned())
}

fn first_of(d: Date) -> Date {
    d.replace_day(1).unwrap_or(d)
}

fn add_months(d: Date, n: i32) -> Date {
    let total = d.year() * 12 + i32::from(u8::from(d.month())) - 1 + n;
    let month = Month::try_from(u8::try_from(total.rem_euclid(12) + 1).unwrap_or(1))
        .unwrap_or(Month::January);
    Date::from_calendar_date(total.div_euclid(12), month, 1).unwrap_or(d)
}

fn iso(d: Date) -> String {
    telco_core::period::iso(d)
}

fn dec(v: &Value) -> Decimal {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .unwrap_or(Decimal::ZERO)
}

#[allow(
    clippy::too_many_arguments,
    reason = "one argument per fact of a signup, read at the call"
)]
/// Signs a customer up with an approved contract starting `start` and an active
/// subscription from `active`. Returns (account, contract, subscription).
async fn signup(
    api: &Api,
    name: &str,
    salutation: &str,
    plan: &str,
    book: &str,
    start: Date,
    active: Date,
    debit: bool,
) -> Result<(String, String, String), String> {
    use reqwest::Method as M;
    let customer = id(&api
        .c(
            M::POST,
            "/customers",
            Some(json!({
                "name": name, "street": "Demoweg 1", "postcode": "12345", "city": "Musterstadt",
                "consumer": true, "salutation": salutation
            })),
        )
        .await?)?;
    let mut account = json!({ "customer": customer });
    if debit {
        account = json!({
            "customer": customer, "payment_method": "direct-debit",
            "mandate_reference": format!("DEMO-{}", &customer[..8]),
            "mandate_signed_on": iso(start), "iban": "DE89370400440532013000"
        });
    }
    let account = id(&api.c(M::POST, "/billing-accounts", Some(account)).await?)?;
    let contract = id(&api
        .c(
            M::POST,
            "/contracts",
            Some(json!({
                "customer": customer, "billing_account": account, "start": iso(start),
                "initial_months": 24, "notice_months": 1, "renews": true,
                "summary_before_conclusion": false
            })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": iso(start) })),
    )
    .await?;
    let sub = id(&api
        .c(
            M::POST,
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({
                "product": "Glasfaser", "plan": plan, "book_version": book
            })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/subscriptions/{sub}/activation"),
        Some(json!({ "on": iso(active) })),
    )
    .await?;
    Ok((account, contract, sub))
}

async fn set_clocks(api: &Api, d: Date) -> Result<(), String> {
    let body = json!({ "today": iso(d) });
    let c = api
        .c(reqwest::Method::PUT, "/clock", Some(body.clone()))
        .await?;
    if c["behind"].as_array().is_some_and(|b| !b.is_empty()) {
        return Err(format!("contractd konnte nicht an {} liefern", c["behind"]));
    }
    for url in [&api.t.accountingd, &api.t.chargingd] {
        api.call(
            reqwest::Method::PUT,
            format!("{}/clock", url.trim_end_matches('/')),
            Some(&body),
        )
        .await?;
    }
    api.b(reqwest::Method::PUT, "/clock", Some(body.clone()))
        .await?;
    if let Some(url) = &api.t.usaged {
        api.call(
            reqwest::Method::PUT,
            format!("{}/clock", url.trim_end_matches('/')),
            Some(&body),
        )
        .await?;
    }
    Ok(())
}

/// Plays a year and checks it. `Err` when the demo could not run at all.
#[allow(
    clippy::too_many_lines,
    reason = "the scripted year, read top to bottom"
)]
pub async fn run(target: Target) -> Result<Outcome, String> {
    use reqwest::Method as M;
    let api = Api {
        client: reqwest::Client::new(),
        t: target,
    };
    for (name, url) in std::iter::once(("chargingd", &api.t.chargingd))
        .chain(api.t.usaged.as_ref().map(|url| ("usaged", url)))
    {
        let clock = api
            .call(M::GET, format!("{}/clock", url.trim_end_matches('/')), None)
            .await?;
        if clock["kind"] != "test" {
            return Err(format!("{name} läuft mit der Systemuhr"));
        }
    }
    for (name, url) in [
        ("contractd", &api.t.contractd),
        ("billd", &api.t.billd),
        ("accountingd", &api.t.accountingd),
    ] {
        let h = api
            .call(
                M::GET,
                format!("{}/health", url.trim_end_matches('/')),
                None,
            )
            .await
            .map_err(|_| format!("{name} antwortet nicht unter {url}"))?;
        if h["clock"] != "test" {
            return Err(format!(
                "{name} läuft mit der Systemuhr — die Demo schreibt nur in Systeme mit Testuhr"
            ));
        }
    }
    let today = api.c(M::GET, "/clock", None).await?;
    let today = telco_core::period::parse_date(today["today"].as_str().unwrap_or_default())
        .map_err(|_| "contractd nennt kein Datum".to_owned())?;
    let books = api.b(M::GET, "/price-books", None).await?;
    let book = books
        .as_array()
        .and_then(|b| b.iter().find(|x| x["id"] == "example-fibre"))
        .and_then(|b| b["version"].as_str().map(|v| format!("example-fibre@{v}")))
        .ok_or("billd hat das Preisbuch example-fibre nicht geladen")?;
    let start = first_of(today);
    let anna = signup(
        &api,
        "Anna Demo",
        "sie",
        "glasfaser-1000",
        &book,
        start,
        start.saturating_add(time::Duration::days(4)),
        false,
    )
    .await?;
    let ben = signup(
        &api,
        "Ben Demo",
        "du",
        "glasfaser-1000",
        &book,
        start,
        start,
        true,
    )
    .await?;
    // Clara's minimum term ends in the second month: she terminates and gets a final bill.
    let clara_start = add_months(start, -22);
    let clara = signup(
        &api,
        "Clara Demo",
        "sie",
        "glasfaser-2000",
        &book,
        clara_start,
        start,
        false,
    )
    .await?;
    let accounts = [&anna.0, &ben.0, &clara.0];
    let mut credited = 0;
    let mut authority = None;
    for m in 0..12 {
        let first = add_months(start, m);
        match m {
            0 => {
                api.c(
                    M::POST,
                    &format!("/contracts/{}/termination", clara.1),
                    Some(json!({ "received_on": iso(start) })),
                )
                .await?;
            }
            1 => {
                api.c(M::POST, &format!("/subscriptions/{}/plan-change", ben.2), Some(json!({
                    "plan": "glasfaser-2000", "book_version": book, "from": iso(first.saturating_add(time::Duration::days(14)))
                })))
                .await?;
            }
            2 => {
                let records: Vec<Value> = (0..5)
                    .map(|i| json!({
                        "subscription": anna.2, "id": format!("demo-call-{i}"), "kind": "calls-mobile",
                        "date": iso(first.saturating_add(time::Duration::days(i + 2))), "quantity": 300 + i * 61
                    }))
                    .collect();
                api.b(M::POST, "/usage", Some(json!({ "records": records })))
                    .await?;
            }
            _ => {}
        }
        if m == 10 {
            authority = Some(public_authority(&api, first).await?);
        }
        set_clocks(&api, first.saturating_add(time::Duration::days(1))).await?;
        if m == 3 {
            let bills = api
                .b(M::GET, &format!("/billing-accounts/{}/bills", anna.0), None)
                .await?;
            if let Some(b) = bills.as_array().and_then(|b| b.first()) {
                api.b(
                    M::POST,
                    &format!("/bills/{}/credit-note", id(b)?),
                    Some(json!({ "reason": "Demo: Kulanz" })),
                )
                .await?;
                credited += 1;
            }
        }
    }
    let mut out = Outcome {
        months: 12,
        credit_notes: credited,
        ..Outcome::default()
    };
    for account in accounts {
        check_account(&api, account, &mut out).await?;
    }
    if let Some(account) = authority {
        let holds = api
            .b(M::GET, &format!("/billing-accounts/{account}/holds"), None)
            .await?;
        out.held = holds.as_array().map_or(0, Vec::len);
    }
    Ok(out)
}

/// A public authority buying business fibre: an XRechnung buyer (Leitweg-ID) without an
/// invoice e-mail, so its first bill waits — and the Desk's Eingang shows it with its fix.
async fn public_authority(api: &Api, start: Date) -> Result<String, String> {
    use reqwest::Method as M;
    let books = api.b(M::GET, "/price-books", None).await?;
    let book = books
        .as_array()
        .and_then(|b| b.iter().find(|x| x["id"] == "example-business"))
        .and_then(|b| {
            b["version"]
                .as_str()
                .map(|v| format!("example-business@{v}"))
        })
        .ok_or("billd hat das Preisbuch example-business nicht geladen")?;
    let customer = id(&api
        .c(
            M::POST,
            "/customers",
            Some(json!({
                "name": "Stadtverwaltung Musterstadt", "street": "Rathausplatz 1", "postcode": "12345",
                "city": "Musterstadt", "consumer": false, "salutation": "sie"
            })),
        )
        .await?)?;
    let account = id(&api
        .c(
            M::POST,
            "/billing-accounts",
            Some(json!({ "customer": customer, "vat_id": "DE987654321", "buyer_reference": "991-01234-56" })),
        )
        .await?)?;
    let contract = id(&api
        .c(
            M::POST,
            "/contracts",
            Some(json!({
                "customer": customer, "billing_account": account, "start": iso(start),
                "initial_months": 24, "notice_months": 3, "renews": true, "summary_before_conclusion": false
            })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": iso(start) })),
    )
    .await?;
    let sub = id(&api
        .c(
            M::POST,
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": "Business Glasfaser", "plan": "business-fibre", "book_version": book })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/subscriptions/{sub}/activation"),
        Some(json!({ "on": iso(start) })),
    )
    .await?;
    Ok(account)
}

async fn check_account(api: &Api, account: &str, out: &mut Outcome) -> Result<(), String> {
    use reqwest::Method as M;
    let bills = api
        .b(M::GET, &format!("/billing-accounts/{account}/bills"), None)
        .await?;
    let balance = api
        .b(
            M::GET,
            &format!("/billing-accounts/{account}/balance"),
            None,
        )
        .await?;
    check(
        account,
        &bills.as_array().cloned().unwrap_or_default(),
        dec(&balance["receivable"]),
        out,
    );
    Ok(())
}

/// The invariants of one account's bills and its ledger receivable.
pub fn check(account: &str, bills: &[Value], receivable: Decimal, out: &mut Outcome) {
    let mut sum = Decimal::ZERO;
    let mut months = BTreeSet::new();
    let mut last_number: Option<String> = None;
    for b in bills {
        let number = b["number"].as_str().unwrap_or_default().to_owned();
        let gross = dec(&b["gross"]);
        sum += gross;
        let kind = b["kind"].as_str().unwrap_or_default();
        if kind == "credit-note" {
            let cited = bills.iter().find(|x| x["id"] == b["cites"]);
            match cited {
                Some(c) if dec(&c["gross"]) == -gross => {}
                _ => out
                    .findings
                    .push(format!("{number}: storniert nicht genau eine Rechnung")),
            }
        } else {
            out.bills += 1;
            if !months.insert(b["period"].as_str().unwrap_or_default().to_owned()) {
                out.findings.push(format!(
                    "{number}: der Monat {} ist zweimal berechnet",
                    b["period"]
                ));
            }
        }
        let doc = &b["content"]["document"];
        let lines: Decimal = doc["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|g| g["lines"].as_array().cloned().unwrap_or_default())
            .map(|l| dec(&l["amount"]))
            .sum();
        let basis = if b["prices"] == "net" {
            dec(&b["net"])
        } else {
            gross
        };
        if lines != basis {
            out.difference += (lines - basis).abs();
            out.findings.push(format!(
                "{number}: die Positionen ergeben {lines}, die Rechnung {basis}"
            ));
        }
        if let Some(prev) = &last_number
            && prev.split('-').next() == number.split('-').next()
            && *prev >= number
        {
            out.findings
                .push(format!("{number}: Nummer nicht nach {prev}"));
        }
        last_number = Some(number);
    }
    if receivable != sum {
        out.difference += (receivable - sum).abs();
        out.findings.push(format!(
            "Konto {}: das Hauptbuch sagt {receivable}, die Rechnungen ergeben {sum}",
            &account[..8.min(account.len())]
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bill(id: &str, number: &str, period: &str, gross: &str, lines: &[&str]) -> Value {
        json!({
            "id": id, "number": number, "kind": "invoice", "period": period, "prices": "gross",
            "gross": gross, "net": "0",
            "content": { "document": { "groups": [{ "lines": lines.iter().map(|a| json!({ "amount": a })).collect::<Vec<_>>() }] } }
        })
    }

    #[test]
    fn a_planted_break_is_named_and_counted() {
        let good = [bill(
            "a",
            "RE-2026-000001",
            "2026-10",
            "10.00",
            &["6.00", "4.00"],
        )];
        let mut out = Outcome::default();
        check("acct-0001", &good, "10.00".parse().unwrap(), &mut out);
        assert!(out.findings.is_empty() && out.difference.is_zero());
        let bad = [
            bill("a", "RE-2026-000003", "2026-10", "10.00", &["6.00", "4.01"]),
            bill("b", "RE-2026-000002", "2026-10", "5.00", &["5.00"]),
        ];
        let mut out = Outcome::default();
        check("acct-0001", &bad, "14.00".parse().unwrap(), &mut out);
        let text = out.findings.join("\n");
        assert!(text.contains("die Positionen ergeben 10.01"), "{text}");
        assert!(text.contains("zweimal berechnet"), "{text}");
        assert!(text.contains("Nummer nicht nach"), "{text}");
        assert!(text.contains("das Hauptbuch sagt 14.00"), "{text}");
        assert!(!out.sentence().ends_with("0 Cent Differenz."));
    }
}

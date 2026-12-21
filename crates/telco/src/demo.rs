//! `telco demo`: a year through the services' public APIs, then the proof that it
//! adds up.
//!
//! Three customers sign up on contractd; one changes plan, one has usage, one ends its
//! contract, and a public authority joins late. Each month contractd's clock moves first
//! (it delivers that day's facts to billd before it answers), then billd's. Afterwards
//! every closed month is checked: its lines sum to its total, no month is closed twice,
//! numbers rise, and what was handed to the account system is that total to within a cent
//! of rounding. It refuses to run against a service that is not on a test clock — before
//! its first write.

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
    /// Months closed.
    pub bills: usize,
    /// Closed months the account system has not accepted yet.
    pub waiting: usize,
    /// The sum of every difference found, in euros (0 when it adds up).
    pub difference: Decimal,
    /// Broken invariants, one sentence each.
    pub findings: Vec<String>,
}

impl Outcome {
    /// The closing sentence.
    pub fn sentence(&self) -> String {
        let waiting = match self.waiting {
            0 => String::new(),
            1 => " 1 Übergabe wartet auf das Kontosystem.".to_owned(),
            n => format!(" {n} Übergaben warten auf das Kontosystem."),
        };
        format!(
            "{} Monate, {} Abrechnungen, {} Differenz.{waiting}",
            self.months,
            self.bills,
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

/// Who signs up, for what, and from when.
struct Signup<'a> {
    customer: Value,
    account: Value,
    product: &'a str,
    plan: &'a str,
    book: &'a str,
    start: Date,
    active: Date,
}

impl<'a> Signup<'a> {
    /// A consumer's fibre line.
    fn fibre(name: &str, salutation: &str, plan: &'a str, book: &'a str, start: Date) -> Self {
        Self {
            customer: json!({
                "name": name, "street": "Demoweg 1", "postcode": "12345", "city": "Musterstadt",
                "consumer": true, "salutation": salutation
            }),
            account: json!({}),
            product: "Glasfaser",
            plan,
            book,
            start,
            active: start,
        }
    }
}

/// Signs a customer up with an approved contract and an active subscription. Returns
/// (account, contract, subscription).
async fn signup(api: &Api, s: Signup<'_>) -> Result<(String, String, String), String> {
    use reqwest::Method as M;
    let customer = id(&api.c(M::POST, "/customers", Some(s.customer)).await?)?;
    let mut account = s.account;
    account["customer"] = json!(customer);
    let account = id(&api.c(M::POST, "/billing-accounts", Some(account)).await?)?;
    let contract = id(&api
        .c(
            M::POST,
            "/contracts",
            Some(json!({
                "customer": customer, "billing_account": account, "start": iso(s.start),
                "initial_months": 24, "notice_months": 1, "renews": true,
                "summary_before_conclusion": false
            })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/contracts/{contract}/approval"),
        Some(json!({ "approved_on": iso(s.start) })),
    )
    .await?;
    let sub = id(&api
        .c(
            M::POST,
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({ "product": s.product, "plan": s.plan, "book_version": s.book })),
        )
        .await?)?;
    api.c(
        M::POST,
        &format!("/subscriptions/{sub}/activation"),
        Some(json!({ "on": iso(s.active) })),
    )
    .await?;
    Ok((account, contract, sub))
}

/// The newest loaded version of price book `id`.
async fn book(api: &Api, id: &str) -> Result<String, String> {
    let books = api.b(reqwest::Method::GET, "/price-books", None).await?;
    books
        .as_array()
        .and_then(|b| b.iter().find(|x| x["id"] == id))
        .and_then(|b| b["version"].as_str().map(|v| format!("{id}@{v}")))
        .ok_or_else(|| format!("billd hat das Preisbuch {id} nicht geladen"))
}

async fn set_clocks(api: &Api, d: Date) -> Result<(), String> {
    let body = json!({ "today": iso(d) });
    let c = api
        .c(reqwest::Method::PUT, "/clock", Some(body.clone()))
        .await?;
    if c["behind"].as_array().is_some_and(|b| !b.is_empty()) {
        return Err(format!("contractd konnte nicht an {} liefern", c["behind"]));
    }
    api.call(
        reqwest::Method::PUT,
        format!("{}/clock", api.t.chargingd.trim_end_matches('/')),
        Some(&body),
    )
    .await?;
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
    // `/clock` exists only on a test clock.
    for (name, url) in [
        ("contractd", &api.t.contractd),
        ("billd", &api.t.billd),
        ("chargingd", &api.t.chargingd),
    ]
    .into_iter()
    .chain(api.t.usaged.as_ref().map(|url| ("usaged", url)))
    {
        let clock = api
            .call(M::GET, format!("{}/clock", url.trim_end_matches('/')), None)
            .await
            .map_err(|_| {
                format!(
                    "{name} antwortet unter {url} nicht mit einer Testuhr — die Demo schreibt nur in Systeme mit Testuhr"
                )
            })?;
        if clock["kind"] != "test" {
            return Err(format!("{name} läuft mit der Systemuhr"));
        }
    }
    let today = api.c(M::GET, "/clock", None).await?;
    let today = telco_core::period::parse_date(today["today"].as_str().unwrap_or_default())
        .map_err(|_| "contractd nennt kein Datum".to_owned())?;
    let fibre = book(&api, "example-fibre").await?;
    let start = first_of(today);
    let mut anna = Signup::fibre("Anna Demo", "sie", "glasfaser-1000", &fibre, start);
    anna.active = start.saturating_add(time::Duration::days(4));
    let anna = signup(&api, anna).await?;
    let ben = Signup::fibre("Ben Demo", "du", "glasfaser-1000", &fibre, start);
    let ben = signup(&api, ben).await?;
    // Clara's minimum term ends in the second month: she terminates and gets a final bill.
    let clara = Signup::fibre(
        "Clara Demo",
        "sie",
        "glasfaser-2000",
        &fibre,
        add_months(start, -22),
    );
    let clara = signup(
        &api,
        Signup {
            active: start,
            ..clara
        },
    )
    .await?;
    let mut accounts = vec![anna.0, ben.0, clara.0];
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
                    "plan": "glasfaser-2000", "book_version": fibre, "from": iso(first.saturating_add(time::Duration::days(14)))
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
            accounts.push(public_authority(&api, first).await?);
        }
        set_clocks(&api, first.saturating_add(time::Duration::days(1))).await?;
    }
    let mut out = Outcome {
        months: 12,
        ..Outcome::default()
    };
    for account in &accounts {
        check_account(&api, account, &mut out).await?;
    }
    Ok(out)
}

/// A public authority buying business fibre: net prices and a Leitweg-ID.
async fn public_authority(api: &Api, start: Date) -> Result<String, String> {
    let business = book(api, "example-business").await?;
    let (account, _, _) = signup(
        api,
        Signup {
            customer: json!({
                "name": "Stadtverwaltung Musterstadt", "street": "Rathausplatz 1",
                "postcode": "12345", "city": "Musterstadt", "consumer": false, "salutation": "sie"
            }),
            account: json!({
                "vat_id": "DE987654321", "buyer_reference": "991-01234-56",
                "invoice_email": "rechnung@stadt.example"
            }),
            product: "Business Glasfaser",
            plan: "business-fibre",
            book: &business,
            start,
            active: start,
        },
    )
    .await?;
    Ok(account)
}

async fn check_account(api: &Api, account: &str, out: &mut Outcome) -> Result<(), String> {
    use reqwest::Method as M;
    let bills = api
        .b(M::GET, &format!("/billing-accounts/{account}/bills"), None)
        .await?;
    let bills = bills.as_array().cloned().unwrap_or_default();
    let mut handed = Vec::new();
    for b in &bills {
        let path = format!("/bills/{}/handoff", id(b)?);
        handed.push(api.b(M::GET, &path, None).await?);
    }
    check(&bills, &handed, out);
    let holds = api
        .b(M::GET, &format!("/billing-accounts/{account}/holds"), None)
        .await?;
    for h in holds.as_array().into_iter().flatten() {
        out.findings.push(format!(
            "Der Monat {} wartet: {}",
            h["period"].as_str().unwrap_or_default(),
            h["code"].as_str().unwrap_or_default()
        ));
    }
    Ok(())
}

/// The invariants of one account's closed months and their handovers, in the same order.
pub fn check(bills: &[Value], handed: &[Value], out: &mut Outcome) {
    let mut months = BTreeSet::new();
    let mut last_number = String::new();
    for (b, h) in bills.iter().zip(handed) {
        let number = b["number"].as_str().unwrap_or_default().to_owned();
        let gross = dec(&b["gross"]);
        out.bills += 1;
        if !months.insert(b["period"].as_str().unwrap_or_default().to_owned()) {
            out.findings.push(format!(
                "{number}: der Monat {} ist zweimal abgerechnet",
                b["period"]
            ));
        }
        let lines: Decimal = b["content"]["totals"]["lines"]
            .as_array()
            .into_iter()
            .flatten()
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
                "{number}: die Positionen ergeben {lines}, die Abrechnung {basis}"
            ));
        }
        if last_number >= number {
            out.findings
                .push(format!("{number}: Nummer nicht nach {last_number}"));
        }
        last_number.clone_from(&number);
        let off = (dec(&h["gross"]) - gross).abs();
        if !off.is_zero() {
            out.difference += off;
            out.findings.push(format!(
                "{number}: übergeben sind {}, abgerechnet {gross}",
                dec(&h["gross"])
            ));
        }
        if h["state"] != "accepted" {
            out.waiting += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bill(number: &str, period: &str, gross: &str, lines: &[&str]) -> Value {
        let lines: Vec<_> = lines.iter().map(|a| json!({ "amount": a })).collect();
        json!({
            "number": number, "period": period, "prices": "gross", "gross": gross, "net": "0",
            "content": { "totals": { "lines": lines } }
        })
    }

    fn handed(gross: &str, state: &str) -> Value {
        json!({ "gross": gross, "state": state })
    }

    #[test]
    fn a_planted_break_is_named_and_counted() {
        let good = [
            bill("UE-2026-000001", "2026-10", "10.00", &["6.00", "4.00"]),
            bill("UE-2026-000002", "2026-11", "23.89", &["23.89"]),
        ];
        let sent = [handed("10.00", "accepted"), handed("23.89", "waiting")];
        let mut out = Outcome::default();
        check(&good, &sent, &mut out);
        assert!(out.findings.is_empty() && out.difference.is_zero());
        assert_eq!((out.bills, out.waiting), (2, 1));
        let bad = [
            bill("UE-2026-000003", "2026-10", "10.00", &["6.00", "4.01"]),
            bill("UE-2026-000002", "2026-10", "5.00", &["5.00"]),
        ];
        let sent = [handed("10.00", "accepted"), handed("5.02", "accepted")];
        let mut out = Outcome::default();
        check(&bad, &sent, &mut out);
        let text = out.findings.join("\n");
        assert!(text.contains("die Positionen ergeben 10.01"), "{text}");
        assert!(text.contains("zweimal abgerechnet"), "{text}");
        assert!(text.contains("Nummer nicht nach"), "{text}");
        assert!(
            text.contains("übergeben sind 5.02, abgerechnet 5.00"),
            "{text}"
        );
        assert_eq!(out.difference, Decimal::new(3, 2));
        assert!(!out.sentence().contains("0 Cent Differenz"));
    }
}

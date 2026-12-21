//! What telco hands over to the system that issues the invoices and keeps the accounts.
//!
//! One queue carries who an account's bills go to (`holder`), a month's lines
//! (`rated-charge@1`) with the texts telecommunications law requires on the invoice
//! (`bill-section@1`), the reference a prepaid balance is topped up under (`reference`),
//! use that balance has paid (`prepaid`), a reviewed credit on one line (`credit`) and a
//! statutory compensation. Each is written in the transaction that causes it and sent
//! until it is answered.
//!
//! A line states its price the way the price book does: with VAT for consumers, without for
//! businesses. The receiver takes the VAT out of, or adds it to, the sum per rate, so the
//! customer pays exactly what telco explained.
//!
//! Handovers of one account are sent in order: the recipient before the first bill, and a
//! line before what corrects it.

pub(crate) mod alone;
pub(crate) mod holder;
pub mod payments;

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use telco_core::bill::{BillCharge, Composed, LineKind};
use telco_core::contract::Salutation;
use telco_core::document::{VolumeStatement, objection_right};
use telco_core::money::{gross_line_nets, vat_on_net};
use telco_core::period::{Period, date_str, german, iso, opt_date_str};
use telco_core::{Prices, Refusal};
use telco_events::envelope::{Envelope, Required};
use telco_service::problem::Problem;
use telco_service::webhook::{self, Secret};
use time::Date;
use uuid::Uuid;

use crate::projection::Contract;

/// One rated line: a `rated-charge@1` under telco's own type.
pub const CHARGE: (&str, &str) = (
    "de.telco.charge.rated",
    "urn:open-utility-stack:rated-charge:1",
);
/// One contract's texts: a `bill-section@1` under telco's own type.
pub const SECTION: (&str, &str) = (
    "de.telco.bill-section.stated",
    "urn:open-utility-stack:bill-section:1",
);

/// The most events one batch carries, as receivers accept them.
const BATCH_LIMIT: usize = 1_000;
/// The most characters kept of a receiver's reason.
const REASON_LIMIT: usize = 500;
const ZONE: &str = "Europe/Berlin";

/// The system that issues the invoices and keeps the accounts.
pub struct Receiver {
    /// Its base address: `/events` and `/accounts/{account}/holder` follow.
    base: String,
    /// Signs event batches.
    secret: Secret,
    /// Authorises the other requests.
    token: String,
    http: reqwest::Client,
}

impl Receiver {
    /// A receiver at the base address `url`: batches are signed with `secret`, the other
    /// requests carry `token`.
    #[must_use]
    pub fn new(url: &str, secret: Secret, token: String) -> Self {
        Self {
            base: url.trim_end_matches('/').to_owned(),
            secret,
            token,
            http: telco_service::delivery::client(),
        }
    }
}

/// What a handover carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub(crate) enum Kind {
    /// Who the account's bills go to.
    Holder,
    /// A closed month's lines.
    Month,
    /// The payment reference of a prepaid balance.
    Reference,
    /// What the prepaid balance paid for a month.
    Prepaid,
    /// A reviewed credit on one line.
    Credit,
    /// A statutory compensation.
    Compensation,
}

/// A line as handed over: what a correction of the month must cancel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Its identity at the receiver: `UE-2026-000001/03`.
    pub reference: String,
    /// The line it corrects.
    pub corrects: Option<String>,
    /// The subscription.
    pub subscription: String,
    /// `advance`, `correction` or `usage`.
    pub kind: LineKind,
    /// What corrections compare.
    pub key: String,
    /// The text.
    pub label: String,
    /// First day of service.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last day of service.
    #[serde(with = "date_str")]
    pub to: Date,
    /// The VAT rate in percent.
    #[serde(with = "telco_core::money::dec_str")]
    pub rate: Decimal,
    /// Whether the amount includes VAT.
    pub prices: Prices,
    /// The amount, as telco prices it and as it is handed over.
    #[serde(with = "telco_core::money::cents")]
    pub amount: Decimal,
}

/// A handover ready to store.
#[derive(Debug)]
pub struct Handover {
    /// The lines.
    pub lines: Vec<Line>,
    /// The batch as it is sent.
    pub batch: Vec<Value>,
    /// The net total at the receiver.
    pub net: Decimal,
    /// The VAT there.
    pub vat: Decimal,
    /// What the customer pays there.
    pub gross: Decimal,
}

/// What a closed month's handover is made from.
pub(crate) struct Month<'a> {
    /// The event source, as in billd's own feed.
    pub source: &'a str,
    pub number: &'a str,
    pub account: Uuid,
    pub composed: &'a Composed,
    pub today: Date,
    /// SHA-256 of the closed month's content.
    pub evidence: &'a str,
    pub volumes: &'a [VolumeStatement],
    /// The lines of the month before.
    pub before: &'a [Before],
    pub sections: &'a Sections,
}

/// A line of the month before as it stands now.
pub(crate) struct Before {
    /// The line, less what was credited on it since.
    pub line: Line,
    /// What was credited on it since, as telco prices it.
    pub credited: Decimal,
}

/// Each contract of an account with its section key and texts' inputs.
pub(crate) struct Sections {
    you: Salutation,
    consumer: bool,
    contracts: Vec<Contract>,
    /// Subscription to position in `contracts`.
    of: BTreeMap<String, usize>,
}

impl Sections {
    pub(crate) async fn load(conn: &mut PgConnection, account: Uuid) -> Result<Self, Problem> {
        let holder: crate::projection::Account =
            sqlx::query_as("SELECT * FROM accounts WHERE id = $1")
                .bind(account)
                .fetch_one(&mut *conn)
                .await?;
        // By id, which never changes: a key stays with its contract, and contract ids grow
        // with time, so a new contract takes the next key.
        let contracts: Vec<Contract> =
            sqlx::query_as("SELECT * FROM contracts WHERE billing_account_id = $1 ORDER BY id")
                .bind(account)
                .fetch_all(&mut *conn)
                .await?;
        let subscriptions: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT s.id, s.contract_id FROM subscriptions s
             JOIN contracts c ON c.id = s.contract_id WHERE c.billing_account_id = $1",
        )
        .bind(account)
        .fetch_all(&mut *conn)
        .await?;
        let of = subscriptions
            .into_iter()
            .filter_map(|(s, c)| {
                let at = contracts.iter().position(|x| x.id == c)?;
                Some((s.to_string(), at))
            })
            .collect();
        Ok(Self {
            you: Salutation::parse(&holder.salutation).unwrap_or_default(),
            consumer: holder.consumer,
            contracts,
            of,
        })
    }

    /// The `bill-section@1` of the account's prepaid balance. It is a section of its own, so
    /// that a top-up pays the use of the balance and nothing else.
    fn of_balance(&self, account: Uuid) -> Value {
        const OBJECTION: &str = "§ 67 TKG";
        json!({
            "profile": "bill-section@1",
            "key": BALANCE_KEY,
            "producer": "telco",
            "contract": balance(account),
            "ordinal": 99,
            "title": "Prepaid-Guthaben",
            "legal_basis": [OBJECTION],
            "blocks": [{
                "id": "einwendungen",
                "text": format!("{}.", objection_right(self.you)),
                "basis": OBJECTION,
            }],
        })
    }

    fn at(&self, subscription: &str) -> Result<usize, Refusal> {
        self.of.get(subscription).copied().ok_or_else(|| {
            Refusal::new("handoff.incomplete", "Der Anschluss hat keinen Vertrag.")
                .at(subscription.to_owned())
        })
    }

    fn key(at: usize) -> String {
        if at == 0 {
            "telekom".to_owned()
        } else {
            format!("telekom-{}", at + 1)
        }
    }

    fn contract(&self, at: usize) -> String {
        format!("telco:contract/{}", self.contracts[at].id)
    }

    /// The `bill-section@1` of one contract, as of `today`.
    fn document(&self, at: usize, today: Date, volumes: &[VolumeStatement]) -> Value {
        const CONTRACT: &str = "§ 4 TKTransparenzV";
        const VOLUME: &str = "§ 9 TKTransparenzV";
        const OBJECTION: &str = "§ 67 TKG";
        let terms = self.contracts[at].terms();
        let mut basis = vec!["§ 62 TKG", OBJECTION];
        let mut facts = Vec::new();
        let mut blocks = Vec::new();
        if self.consumer
            && terms.consumer
            && let Some(block) = telco_core::contract::transparency(&terms, today, self.you)
        {
            basis.push(CONTRACT);
            // The receiver prints facts and texts: say each thing once.
            let mut lines = block.lines.clone();
            for (id, label, value) in [
                (
                    "vertragsbeginn",
                    "Vertragsbeginn",
                    Some(german(block.start)),
                ),
                (
                    "mindestlaufzeit",
                    "Mindestvertragslaufzeit bis",
                    block.minimum_term_end.clone(),
                ),
                (
                    "kuendigungsfrist",
                    "Kündigungsfrist",
                    Some(block.notice.clone()),
                ),
            ] {
                let Some(value) = value else { continue };
                let printed = format!("{label}: {value}");
                lines.retain(|l| *l != printed);
                facts.push(json!({"id": id, "label": label, "value": value, "basis": CONTRACT}));
            }
            blocks.push(json!({
                "id": "vertrag",
                "text": lines.join("\n"),
                "basis": CONTRACT,
            }));
        }
        let own: Vec<&VolumeStatement> = volumes
            .iter()
            .filter(|v| self.of.get(&v.subscription) == Some(&at))
            .collect();
        if !own.is_empty() {
            basis.push(VOLUME);
        }
        let several = own.iter().any(|v| v.subscription != own[0].subscription);
        for (i, volume) in own.into_iter().enumerate() {
            let (mut what, how_much) = telco_render::view::volume(volume);
            // The end of the id, as the Desk shows it: only where one is not like the other.
            if several {
                let from = volume.subscription.len().saturating_sub(6);
                what = format!("{what}, Anschluss …{}", &volume.subscription[from..]);
            }
            blocks.push(json!({
                "id": format!("datenvolumen-{}", i + 1),
                "text": format!("{what}: {how_much}"),
                "basis": VOLUME,
            }));
        }
        blocks.push(json!({
            "id": "einwendungen",
            "text": format!("{}.", objection_right(self.you)),
            "basis": OBJECTION,
        }));
        json!({
            "profile": "bill-section@1",
            "key": Self::key(at),
            "producer": "telco",
            "contract": self.contract(at),
            "ordinal": (at + 1).min(99),
            "title": "Telekommunikation",
            "legal_basis": basis,
            "facts": facts,
            "blocks": blocks,
        })
    }
}

/// The section of a prepaid balance.
const BALANCE_KEY: &str = "guthaben";

/// What a prepaid balance is called at the receiver: top-ups and the use they pay for.
fn balance(account: Uuid) -> String {
    format!("telco:prepaid/{account}")
}

/// Net and VAT of `sum` at `rate` percent, as the receiver works them out.
fn taxed(prices: Prices, sum: Decimal, rate: Decimal) -> Option<(Decimal, Decimal)> {
    match prices {
        Prices::Net => Some((sum, vat_on_net(sum, rate)?)),
        Prices::Gross => {
            let net = *gross_line_nets(&[sum], rate)?.first()?;
            Some((net, sum - net))
        }
    }
}

fn overflow() -> Refusal {
    Refusal::new(
        telco_core::refusal::codes::RATE_OVERFLOW,
        "Ein Betrag liegt außerhalb des zulässigen Bereichs.",
    )
}

fn number(value: Decimal) -> Value {
    let mut v = value;
    v.rescale(2);
    // A decimal keeps the sign of zero; the contract does not.
    let v = if v.is_zero() { Decimal::new(0, 2) } else { v };
    json!({"currency": "EUR", "value": v.to_string(), "scale": 2})
}

struct Charge<'a> {
    line: &'a Line,
    account: Uuid,
    contract: &'a str,
    section: &'a str,
    product: &'a str,
    /// Why the line is outside the scope of VAT, if it is.
    untaxed: Option<&'a str>,
    evidence: &'a str,
}

impl Charge<'_> {
    /// The `rated-charge@1`, as an amount without quantity and unit price. The account
    /// system keeps a line with a quantity at one price, so it would refuse a credit on a
    /// part of it.
    fn document(&self) -> Value {
        let l = self.line;
        let amount = match l.prices {
            Prices::Gross => "gross_amount",
            Prices::Net => "net_amount",
        };
        let mut d = json!({
            "profile": "rated-charge@1",
            "client_reference": l.reference,
            "source_reference": self.contract,
            "account": self.account,
            "product": self.product,
            "section": self.section,
            "service_period": {"from": iso(l.from), "to": iso(l.to), "zone": ZONE},
            "description": l.label,
            "rating_evidence_digest": format!("sha256:{}", self.evidence),
        });
        d[amount] = number(l.amount);
        if let Some(why) = self.untaxed {
            d["tax_category"] = json!("O");
            d["tax_exemption"] = json!({"text": why, "code": "VATEX-EU-O"});
        } else {
            d["tax_category"] = json!("S");
            d["tax_rate"] = json!((l.rate / Decimal::ONE_HUNDRED).normalize().to_string());
        }
        if let Some(corrects) = &l.corrects {
            d["corrects"] = json!(corrects);
        }
        d
    }
}

fn event(
    source: &str,
    (kind, dataschema): (&str, &str),
    id: &str,
    subject: &str,
    contract: &str,
    today: Date,
    data: &Value,
) -> Result<Value, Refusal> {
    let malformed = |e: String| {
        Refusal::new(
            "handoff.incomplete",
            format!("Die Übergabe konnte nicht gebildet werden: {e}"),
        )
    };
    let event = Envelope::declared(
        kind,
        dataschema,
        data,
        Some(subject),
        Some(contract),
        Required {
            source,
            id,
            time: time::OffsetDateTime::now_utc(),
            business_date: today,
            correlation: None,
            actor: None,
        },
    )
    .build()
    .map_err(|e| malformed(e.to_string()))?;
    serde_json::from_slice(&cloudevents_kit::json::to_vec(&event))
        .map_err(|e| malformed(e.to_string()))
}

/// A line of the month with what its document says beside it.
struct Draft {
    line: Line,
    product: String,
    /// The exact cancellation of an earlier line.
    cancels: bool,
}

/// The lines of the month: each as telco prices it, a correction of a handed-over line as
/// its cancellation and the new amount. What a credit has already given back, a correction
/// does not give back again.
fn drafts(m: &Month<'_>) -> Vec<Draft> {
    let charges: BTreeMap<&str, &BillCharge> = m
        .composed
        .charges
        .iter()
        .map(|c| (c.charge.id.as_str(), c))
        .collect();
    let mut out = Vec::new();
    for (i, l) in m.composed.totals.lines.iter().enumerate() {
        let Some(behind) = l.charges.iter().find_map(|id| charges.get(id.as_str())) else {
            continue;
        };
        let reference = format!("{}/{:02}", m.number, i + 1);
        let line = Line {
            reference: reference.clone(),
            corrects: None,
            subscription: behind.subscription.clone(),
            kind: behind.kind,
            key: behind.key.clone(),
            label: l.label.clone(),
            from: l.from,
            to: l.to,
            rate: l.rate,
            prices: m.composed.prices,
            amount: l.amount,
        };
        let plain = |line: Line| Draft {
            line,
            product: behind.plan.clone(),
            cancels: false,
        };
        let standing: Vec<&Before> = if behind.kind == LineKind::Correction {
            m.before
                .iter()
                .filter(|b| {
                    b.line.kind == LineKind::Advance
                        && b.line.subscription == behind.subscription
                        && b.line.key == behind.key
                        && !(b.line.amount.is_zero() && b.credited.is_zero())
                })
                .collect()
        } else {
            Vec::new()
        };
        let Some(first) = standing.first() else {
            out.push(plain(line));
            continue;
        };
        let left = standing.iter().filter(|b| !b.line.amount.is_zero());
        for (j, b) in left.enumerate() {
            let b = &b.line;
            out.push(Draft {
                line: Line {
                    reference: format!("{reference}/storno/{}", j + 1),
                    corrects: Some(b.reference.clone()),
                    label: format!("Storno: {}", b.label),
                    from: b.from,
                    to: b.to,
                    amount: -b.amount,
                    ..line.clone()
                },
                product: behind.plan.clone(),
                cancels: true,
            });
        }
        let billed: Decimal = standing.iter().map(|b| b.line.amount).sum();
        let credited: Decimal = standing.iter().map(|b| b.credited).sum();
        let mut amount = billed + l.amount;
        if !credited.is_zero() && amount.is_sign_negative() {
            amount = Decimal::ZERO;
        }
        if amount.is_zero() {
            continue;
        }
        // A line never turns into its opposite; then the new amount stands on its own.
        let original = first.line.amount + first.credited;
        let same_way = amount.is_sign_negative() == original.is_sign_negative();
        out.push(plain(Line {
            corrects: same_way.then(|| first.line.reference.clone()),
            amount,
            ..line
        }));
    }
    out
}

/// Composes the handover of a closed month.
///
/// # Errors
///
/// `handoff.vat-unsupported` for a line without VAT, for which telco knows no reason to
/// state; `handoff.too-large` above 1,000 events; `handoff.incomplete` for a line whose
/// subscription has no contract.
pub(crate) fn month(m: &Month<'_>) -> Result<Handover, Refusal> {
    let drafts = drafts(m);
    let mut sums: BTreeMap<Decimal, Decimal> = BTreeMap::new();
    for d in &drafts {
        if d.line.rate.is_zero() {
            return Err(Refusal::new(
                "handoff.vat-unsupported",
                "Eine Position ohne Umsatzsteuer kann nicht übergeben werden.",
            )
            .at(d.line.label.clone()));
        }
        *sums.entry(d.line.rate.normalize()).or_default() += d.line.amount;
    }
    let (mut net, mut vat, mut gross) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for (rate, sum) in sums {
        let taxed = taxed(m.composed.prices, sum, rate).ok_or_else(overflow)?;
        net += taxed.0;
        vat += taxed.1;
        gross += taxed.0 + taxed.1;
    }
    // Nothing is left of a cancelled line to give evidence for.
    let nothing = "0".repeat(64);
    let mut batch = Vec::new();
    let mut charges = Vec::new();
    let mut named: BTreeSet<usize> = BTreeSet::new();
    for d in &drafts {
        let l = &d.line;
        let at = m.sections.at(&l.subscription)?;
        let contract = m.sections.contract(at);
        if named.insert(at) {
            batch.push(event(
                m.source,
                SECTION,
                &format!("{}/section/{}", m.number, Sections::key(at)),
                &contract,
                &contract,
                m.today,
                &m.sections.document(at, m.today, m.volumes),
            )?);
        }
        charges.push(event(
            m.source,
            CHARGE,
            &l.reference,
            &l.reference,
            &contract,
            m.today,
            &Charge {
                line: l,
                account: m.account,
                contract: &contract,
                section: &Sections::key(at),
                product: &d.product,
                untaxed: None,
                evidence: if d.cancels { &nothing } else { m.evidence },
            }
            .document(),
        )?);
    }
    batch.append(&mut charges);
    if batch.len() > BATCH_LIMIT {
        return Err(Refusal::new(
            "handoff.too-large",
            "Der Monat hat mehr Positionen, als eine Übergabe trägt.",
        ));
    }
    Ok(Handover {
        lines: drafts.into_iter().map(|d| d.line).collect(),
        batch,
        net,
        vat,
        gross,
    })
}

/// Every line handed over for an account, the oldest first, with its handover's kind.
async fn all_lines(conn: &mut PgConnection, account: Uuid) -> Result<Vec<(Kind, Line)>, Problem> {
    let stored: Vec<(Kind, sqlx::types::Json<Vec<Line>>)> = sqlx::query_as(
        "SELECT kind, lines FROM handoffs WHERE billing_account_id = $1 AND kind <> 'holder' ORDER BY seq",
    )
    .bind(account)
    .fetch_all(conn)
    .await?;
    Ok(stored
        .into_iter()
        .flat_map(|(kind, lines)| lines.0.into_iter().map(move |l| (kind, l)))
        .collect())
}

/// The lines of `period` as they stand after the credits given since.
pub(crate) async fn lines_of(
    conn: &mut PgConnection,
    account: Uuid,
    period: Period,
) -> Result<Vec<Before>, Problem> {
    let month: Option<sqlx::types::Json<Vec<Line>>> = sqlx::query_scalar(
        "SELECT h.lines FROM handoffs h JOIN bills b ON b.id = h.bill_id
         WHERE b.billing_account_id = $1 AND b.period = $2",
    )
    .bind(account)
    .bind(period.first_day())
    .fetch_optional(&mut *conn)
    .await?;
    let Some(sqlx::types::Json(month)) = month else {
        return Ok(Vec::new());
    };
    let credits: Vec<Line> = all_lines(conn, account)
        .await?
        .into_iter()
        .filter_map(|(kind, l)| (kind == Kind::Credit).then_some(l))
        .collect();
    Ok(month
        .into_iter()
        .map(|mut line| {
            let mut credited = Decimal::ZERO;
            for c in &credits {
                if c.corrects.as_ref() == Some(&line.reference) {
                    line.amount += c.amount;
                    credited -= c.amount;
                }
            }
            Before { line, credited }
        })
        .collect())
}

/// Queues a handover in the caller's transaction. The same `reference` is queued once.
pub(crate) async fn stage(
    conn: &mut PgConnection,
    account: Uuid,
    kind: Kind,
    reference: &str,
    bill: Option<Uuid>,
    h: &Handover,
    today: Date,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO handoffs (id, billing_account_id, kind, reference, bill_id, lines, batch, net, vat, gross, created_on)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) ON CONFLICT (reference) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(account)
    .bind(kind)
    .bind(reference)
    .bind(bill)
    .bind(json!(h.lines))
    .bind(json!(h.batch))
    .bind(h.net)
    .bind(h.vat)
    .bind(h.gross)
    .bind(today)
    .execute(conn)
    .await?;
    Ok(())
}

/// How the receiver answered.
enum Answer {
    Accepted,
    /// Not now, for this handover: try again.
    Later(String),
    /// Not now, for any: stop this pass.
    Down(String),
    /// Not like this: a clerk decides.
    Refused(String),
}

/// The receiver's own words, bounded and without control characters. About a recipient only
/// the problem's title is kept: its detail may repeat the name.
fn reason(status: reqwest::StatusCode, kind: Kind, body: &[u8]) -> String {
    let problem: Option<Value> = serde_json::from_slice(body).ok();
    let fields: &[&str] = if kind == Kind::Holder {
        &["title"]
    } else {
        &["detail", "title"]
    };
    let words = problem
        .as_ref()
        .and_then(|p| {
            fields
                .iter()
                .filter_map(|k| p[*k].as_str())
                .find(|t| !t.trim().is_empty())
        })
        .unwrap_or_default();
    let clean: String = words
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = if clean.trim().is_empty() {
        format!("Antwort {}", status.as_u16())
    } else {
        format!("Antwort {}: {}", status.as_u16(), clean.trim())
    };
    text.chars().take(REASON_LIMIT).collect()
}

/// A handover that is due.
#[derive(FromRow)]
struct Due {
    id: Uuid,
    billing_account_id: Uuid,
    kind: Kind,
    reference: String,
    batch: Value,
    created_on: Date,
}

/// The request that carries a handover, or `None` when it has nothing left to say.
async fn request(
    pool: &PgPool,
    receiver: &Receiver,
    due: &Due,
) -> Result<Option<reqwest::RequestBuilder>, Problem> {
    let at = |path: &str| format!("{}/{path}", receiver.base);
    Ok(match due.kind {
        Kind::Month | Kind::Prepaid | Kind::Credit | Kind::Compensation => {
            let body = serde_json::to_vec(&due.batch).unwrap_or_default();
            let now = webhook::now_unix();
            let signature = webhook::sign(&receiver.secret, &due.reference, now, &body);
            Some(
                receiver
                    .http
                    .post(at("events"))
                    .header("content-type", "application/cloudevents-batch+json")
                    .header(webhook::ID, &due.reference)
                    .header(webhook::TIMESTAMP, now.to_string())
                    .header(webhook::SIGNATURE, signature)
                    .body(body),
            )
        }
        Kind::Holder => {
            let mut conn = pool.acquire().await?;
            let account = due.billing_account_id;
            holder::document(
                &mut conn,
                account,
                &due.reference,
                &due.batch,
                due.created_on,
            )
            .await?
            .map(|d| {
                receiver
                    .http
                    .post(at(&format!("accounts/{account}/holder")))
                    .bearer_auth(&receiver.token)
                    .header("idempotency-key", &due.reference)
                    .json(&d)
            })
        }
        Kind::Reference => {
            let rf = due.batch[0]["rf"].as_str().unwrap_or_default();
            Some(
                receiver
                    .http
                    .put(at(&format!("payment-references/{rf}")))
                    .bearer_auth(&receiver.token)
                    .header("idempotency-key", &due.reference)
                    .json(&json!({
                        "account": due.billing_account_id,
                        "contract": balance(due.billing_account_id),
                    })),
            )
        }
    })
}

async fn send(kind: Kind, request: reqwest::RequestBuilder) -> Answer {
    let Ok(mut response) = request.send().await else {
        return Answer::Down("Das Kontosystem antwortet nicht.".to_owned());
    };
    let status = response.status();
    if status.is_success() {
        return Answer::Accepted;
    }
    // The receiver says of a conflict whether it passes by itself.
    let passes = response.headers().contains_key("retry-after");
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if body.len() + chunk.len() > 16 * 1024 {
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let why = reason(status, kind, &body);
    match status.as_u16() {
        // The key or the load concerns every handover, not this one.
        401 | 403 | 429 | 502..=504 => Answer::Down(why),
        409 if passes => Answer::Later(why),
        408 | 425 | 500.. => Answer::Later(why),
        _ => Answer::Refused(why),
    }
}

/// What a delivery pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Delivered {
    /// Accepted.
    pub accepted: u32,
    /// Refused; a clerk decides.
    pub refused: u32,
}

/// Sends every waiting handover whose account has no earlier one open. The caller holds the
/// pass's lock. The least tried go first, so that one the receiver never answers holds back
/// its own account only.
pub(crate) async fn deliver(
    pool: &PgPool,
    receiver: &Receiver,
    today: Date,
) -> Result<Delivered, Problem> {
    let mut done = Delivered::default();
    let mut tried: Vec<Uuid> = Vec::new();
    loop {
        let batch: Vec<Due> = sqlx::query_as(
            "SELECT h.id, h.billing_account_id, h.kind, h.reference, h.batch, h.created_on FROM handoffs h
             WHERE h.state = 'waiting' AND h.id <> ALL($1) AND NOT EXISTS (
                 SELECT FROM handoffs e WHERE e.billing_account_id = h.billing_account_id
                 AND e.seq < h.seq AND e.state <> 'accepted')
             ORDER BY h.attempts, h.seq LIMIT 100",
        )
        .bind(&tried)
        .fetch_all(pool)
        .await?;
        if batch.is_empty() {
            return Ok(done);
        }
        for due in batch {
            tried.push(due.id);
            let answer = match request(pool, receiver, &due).await? {
                Some(request) => send(due.kind, request).await,
                None => Answer::Accepted,
            };
            let (state, why, accepted) = match &answer {
                Answer::Accepted => ("accepted", None, Some(today)),
                Answer::Later(why) | Answer::Down(why) => ("waiting", Some(why), None),
                Answer::Refused(why) => ("refused", Some(why), None),
            };
            sqlx::query(
                "UPDATE handoffs SET state = $2, reason = $3, accepted_on = $4, attempts = attempts + 1
                 WHERE id = $1 AND state = 'waiting'",
            )
            .bind(due.id)
            .bind(state)
            .bind(why)
            .bind(accepted)
            .execute(pool)
            .await?;
            match answer {
                // Only what is invoiced is counted.
                Answer::Accepted => {
                    done.accepted += u32::from(!matches!(due.kind, Kind::Holder | Kind::Reference));
                }
                Answer::Refused(_) => done.refused += 1,
                Answer::Later(_) => {}
                Answer::Down(why) => {
                    tracing::warn!(reason = %why, "handovers wait: the receiver is not available");
                    return Ok(done);
                }
            }
        }
    }
}

/// A handover as the Desk reads it, without the batch.
#[derive(Debug, Serialize, FromRow)]
pub struct View {
    /// The handover.
    pub id: Uuid,
    /// The account.
    pub billing_account: Uuid,
    /// Its customer number.
    pub customer_number: String,
    /// `holder`, `month`, `reference`, `prepaid`, `credit` or `compensation`.
    pub kind: String,
    /// Its name at the receiver: the month's number, `entschaedigung/<case>`,
    /// `gutschrift/<proposal>`, `guthaben/<account>/<month>/<n>`, `aufladung/<account>`
    /// or `empfaenger/<account>/<version>`.
    pub reference: String,
    /// The closed month, if it is one.
    pub bill: Option<Uuid>,
    /// `waiting`, `accepted` or `refused`.
    pub state: String,
    /// Whether an earlier handover of the account must be accepted first.
    pub blocked: bool,
    /// Deliveries tried.
    pub attempts: i32,
    /// Why the last one was not accepted.
    pub reason: Option<String>,
    /// The day it was written.
    #[serde(with = "date_str")]
    pub created_on: Date,
    /// The day it was accepted.
    #[serde(with = "opt_date_str")]
    pub accepted_on: Option<Date>,
    /// The net total at the receiver.
    #[serde(with = "telco_core::money::cents")]
    pub net: Decimal,
    /// The VAT there.
    #[serde(with = "telco_core::money::cents")]
    pub vat: Decimal,
    /// What the customer pays there.
    #[serde(with = "telco_core::money::cents")]
    pub gross: Decimal,
    /// The closed month minus that total: not zero only where a credit had already given
    /// back what a correction would.
    #[serde(with = "telco_core::money::cents")]
    pub difference: Decimal,
    /// The lines handed over.
    pub lines: Value,
    #[serde(skip)]
    pub(crate) seq: i64,
}

const VIEW: &str = "SELECT h.seq, h.id, h.billing_account_id AS billing_account, a.customer_number,
        h.kind, h.reference, h.bill_id AS bill, h.state, h.attempts, h.reason, h.created_on, h.accepted_on,
        h.net, h.vat, h.gross, COALESCE(b.gross, h.gross) - h.gross AS difference, h.lines,
        h.state <> 'accepted' AND EXISTS (
            SELECT FROM handoffs e WHERE e.billing_account_id = h.billing_account_id
            AND e.seq < h.seq AND e.state <> 'accepted') AS blocked
     FROM handoffs h JOIN accounts a ON a.id = h.billing_account_id
     LEFT JOIN bills b ON b.id = h.bill_id ";

/// Up to 50 handovers that are not accepted, the oldest first, after `after`.
pub(crate) async fn open(
    pool: &PgPool,
    after: i64,
) -> Result<telco_service::page::Page<View>, Problem> {
    const LIMIT: u16 = 50;
    let rows = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{VIEW} WHERE h.state <> 'accepted' AND h.seq > $1 ORDER BY h.seq LIMIT $2"
    )))
    .bind(after)
    .bind(i64::from(LIMIT) + 1)
    .fetch_all(pool)
    .await?;
    Ok(telco_service::page::Page::from_rows(
        rows,
        usize::from(LIMIT),
        |v: &View| v.seq.to_string(),
    ))
}

/// The handover of a closed month.
pub(crate) async fn of_bill(pool: &PgPool, bill: Uuid) -> Result<View, Problem> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{VIEW} WHERE h.bill_id = $1")))
        .bind(bill)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| Problem::not_found("Übergabe"))
}

/// Puts a refused handover back in line. A waiting one stays.
pub(crate) async fn requeue(pool: &PgPool, id: Uuid) -> Result<(), Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    let state: String = sqlx::query_scalar("SELECT state FROM handoffs WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Problem::not_found("Übergabe"))?;
    if state == "accepted" {
        return Err(Problem::conflict(
            "handoff.accepted",
            "Das Kontosystem hat diese Übergabe bereits angenommen.",
        ));
    }
    sqlx::query("UPDATE handoffs SET state = 'waiting' WHERE id = $1 AND state = 'refused'")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The handover `id` now.
pub(crate) async fn one(pool: &PgPool, id: Uuid) -> Result<View, Problem> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{VIEW} WHERE h.id = $1")))
        .bind(id)
        .fetch_one(pool)
        .await
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receivers_reason_is_bounded_and_plain() {
        let status = reqwest::StatusCode::UNPROCESSABLE_ENTITY;
        let long = json!({"detail": format!("<b>Zeile\n{}", "x".repeat(2_000))}).to_string();
        let r = reason(status, Kind::Month, long.as_bytes());
        assert_eq!(r.chars().count(), REASON_LIMIT);
        assert!(r.starts_with("Antwort 422: <b>Zeile x"), "{r}");
        assert_eq!(reason(status, Kind::Month, b"<html>"), "Antwort 422");
        assert_eq!(
            reason(
                status,
                Kind::Month,
                br#"{"title":"Empf\u00e4nger fehlt","detail":" "}"#
            ),
            "Antwort 422: Empfänger fehlt"
        );
        let named = r#"{"title":"Unzulässiger Text","detail":"„Erika\tMustermann“"}"#;
        assert_eq!(
            reason(status, Kind::Holder, named.as_bytes()),
            "Antwort 422: Unzulässiger Text",
            "a kept reason never repeats a name"
        );
    }

    #[test]
    fn a_zero_has_no_sign() {
        assert_eq!(number(-Decimal::new(0, 2))["value"], "0.00");
        assert_eq!(number(Decimal::new(-5, 1))["value"], "-0.50");
    }
}

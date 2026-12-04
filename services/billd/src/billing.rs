//! Sealing bills, credit notes, the open bill and usage intake.
//!
//! A seal is one transaction per billing account and month. It locks the account,
//! composes the bill from the facts, allocates the next number of a gapless series
//! (after composition, so a refusal returns nothing), writes the bill and its charges,
//! marks the usage it billed, stages the booking draft and records the event.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection, PgPool};
use telco_core::bill::{
    BillCharge, Composed, LineKind, PlanSlice, SubscriptionInput, UsageInput, compose,
};
use telco_core::document::{Cited, DocumentKind, Issuer};
use telco_core::period::{Period, date_str, iso};
use telco_core::replay::RatingFacts;
use telco_core::{Prices, Totals, UsageRecord, totals_for};
use time::Date;
use uuid::Uuid;

use crate::books::Registry;
use crate::documents::{self, Sealing};
use crate::ledger::{self, Draft, Leg, Posting};
use crate::problem::Problem;
use telco_service::facts::{Change, Payload, record};

/// What sealing an account's month did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sealed {
    /// A bill was sealed.
    Bill {
        id: Uuid,
        number: String,
        last: bool,
    },
    /// The month has nothing to bill.
    Empty,
    /// The month is already billed.
    AlreadyBilled,
    /// The account's final bill was sealed earlier.
    AfterFinal,
    /// Composition was refused; the reason is recorded as a fact.
    Held(&'static str),
}

#[derive(FromRow)]
struct SubRow {
    id: Uuid,
    active_from: Option<Date>,
    ends_on: Option<Date>,
}

#[derive(FromRow)]
struct SliceRow {
    subscription_id: Uuid,
    plan: String,
    book_version: String,
    from_on: Date,
    to_on: Option<Date>,
}

#[derive(FromRow)]
struct UsageRow {
    subscription_id: Uuid,
    usage_id: String,
    kind: String,
    used_on: Date,
    quantity: i64,
}

/// Loads what composition needs and composes `period` for `account`.
async fn composed(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    period: Period,
) -> Result<(Result<Composed, telco_core::Refusal>, RatingFacts), Problem> {
    composed_for(conn, books, account, period, None).await
}

/// Select either the payable invoice inputs or all measured records for one prepaid line.
pub(crate) async fn composed_for(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    period: Period,
    prepaid_subscription: Option<Uuid>,
) -> Result<(Result<Composed, telco_core::Refusal>, RatingFacts), Problem> {
    let subs: Vec<SubRow> = sqlx::query_as(
        "SELECT s.id, s.active_from, s.ends_on FROM subscriptions s
         JOIN contracts c ON c.id = s.contract_id
         WHERE c.billing_account_id = $1 AND s.state <> 'voided' AND ($2::uuid IS NULL OR s.id=$2) ORDER BY s.id",
    )
    .bind(account)
    .bind(prepaid_subscription)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<Uuid> = subs.iter().map(|s| s.id).collect();
    let slices: Vec<SliceRow> = sqlx::query_as(
        "SELECT subscription_id, plan, book_version, lower(valid) AS from_on, upper(valid) AS to_on
         FROM plan_slices WHERE subscription_id = ANY($1)
           AND ($2::uuid IS NULL OR valid && daterange($3,$4,'[)')) ORDER BY subscription_id, lower(valid)",
    )
    .bind(&ids)
    .bind(prepaid_subscription)
    .bind(period.previous().first_day())
    .bind(period.first_day())
    .fetch_all(&mut *conn)
    .await?;
    let previous = period.previous();
    let usage: Vec<UsageRow> = sqlx::query_as(
        "SELECT subscription_id, usage_id, kind, used_on, quantity FROM usage
         WHERE subscription_id = ANY($1) AND used_on BETWEEN $2 AND $3 AND ($4::uuid IS NOT NULL OR
           (bill_id IS NULL AND NOT EXISTS (SELECT FROM prepaid_subscriptions p
             WHERE p.subscription=usage.subscription_id AND p.first_month <= used_on)))
         ORDER BY subscription_id, used_on, usage_id COLLATE \"C\"",
    )
    .bind(&ids)
    .bind(previous.first_day())
    .bind(previous.last_day())
    .bind(prepaid_subscription)
    .fetch_all(&mut *conn)
    .await?;
    let billed = if prepaid_subscription.is_some() {
        Vec::new()
    } else {
        previous_charges(conn, &ids, previous).await?
    };
    let mut by_sub: BTreeMap<Uuid, Vec<PlanSlice>> = BTreeMap::new();
    for s in slices {
        by_sub
            .entry(s.subscription_id)
            .or_default()
            .push(PlanSlice {
                plan: s.plan,
                book_version: s.book_version,
                from: s.from_on,
                to: s.to_on,
            });
    }
    let inputs: Vec<SubscriptionInput> = subs
        .iter()
        .map(|s| SubscriptionInput {
            id: s.id.to_string(),
            active_from: s.active_from,
            ends_on: s.ends_on,
            slices: by_sub.remove(&s.id).unwrap_or_default(),
        })
        .collect();
    let usage: Vec<UsageInput> = usage
        .into_iter()
        .map(|u| UsageInput {
            subscription: u.subscription_id.to_string(),
            record: UsageRecord {
                id: u.usage_id,
                kind: u.kind,
                date: u.used_on,
                quantity: u64::try_from(u.quantity).unwrap_or(0),
            },
        })
        .collect();
    let facts = RatingFacts {
        period,
        subscriptions: inputs,
        usage,
        billed_previous: billed,
        books: BTreeMap::new(),
    };
    price_from_facts(conn, books, account, facts, prepaid_subscription.is_some()).await
}

async fn previous_charges(
    conn: &mut PgConnection,
    ids: &[Uuid],
    previous: Period,
) -> Result<Vec<BillCharge>, Problem> {
    let billed: Vec<Value> = sqlx::query_scalar(
        "SELECT charge FROM (
             SELECT bc.charge, b.number, bc.key FROM bill_charges bc JOIN bills b ON b.id = bc.bill_id
             WHERE bc.subscription_id = ANY($1) AND bc.month = $2 AND bc.kind <> 'usage' AND b.kind <> 'credit-note'
             UNION ALL
             SELECT charge, '', source_id FROM migration_charges WHERE subscription = ANY($1) AND month = $2
         ) previous ORDER BY number, key",
    )
    .bind(ids)
    .bind(previous.first_day())
    .fetch_all(&mut *conn)
    .await?;
    billed
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<_, _>>()
        .map_err(|e| {
            Problem::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                format!("a stored charge does not decode: {e}"),
            )
        })
}

async fn price_from_facts(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    mut facts: RatingFacts,
    usage_only: bool,
) -> Result<(Result<Composed, telco_core::Refusal>, RatingFacts), Problem> {
    let approved: BTreeMap<String, String> = sqlx::query_as(
        "SELECT reference,sha256 FROM migration_tariffs WHERE EXISTS
         (SELECT FROM migration_accounts WHERE account=$1)",
    )
    .bind(account)
    .fetch_all(conn)
    .await?
    .into_iter()
    .collect();
    for c in &facts.billed_previous {
        if let Some(hash) = approved.get(&c.book_version) {
            if books
                .get(&c.book_version)
                .is_none_or(|book| book.hash() != hash)
            {
                let refusal = telco_core::Refusal::new(
                    telco_core::refusal::codes::BILL_UNKNOWN_BOOK,
                    "Freigegebene Tarifversion für die Vormonatsgebühr fehlt.",
                )
                .at(c.book_version.clone());
                return Ok((Err(refusal), facts));
            }
            facts.books.insert(c.book_version.clone(), hash.clone());
        }
    }
    let pins = std::cell::RefCell::new(std::mem::take(&mut facts.books));
    let lookup = |reference: &str| {
        let book = books.get(reference)?;
        if approved
            .get(reference)
            .is_some_and(|hash| hash != book.hash())
        {
            return None;
        }
        pins.borrow_mut()
            .entry(reference.to_owned())
            .or_insert_with(|| book.hash().to_owned());
        Some(book)
    };
    let result = if usage_only {
        telco_core::bill::compose_usage(&lookup, &facts.input())
    } else {
        compose(&lookup, &facts.input())
    };
    facts.books = pins.into_inner();
    Ok((result, facts))
}

/// The bill the next seal of `period` would produce.
pub async fn open_bill(
    pool: &PgPool,
    books: &Registry,
    account: Uuid,
    period: Period,
) -> Result<Composed, Problem> {
    let mut conn = pool.acquire().await?;
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    if exists.is_none() {
        return Err(Problem::not_found("billing account"));
    }
    let (result, _) = composed(&mut conn, books, account, period).await?;
    Ok(result?)
}

/// The sealed content: what the hash covers.
struct Content<'a> {
    number: &'a str,
    kind: &'a str,
    account: Uuid,
    period: Period,
    cites: Option<&'a str>,
    prices: Prices,
    charges: &'a [BillCharge],
    totals: &'a Totals,
    document: &'a telco_core::document::BillDocument,
}

impl Content<'_> {
    fn json(&self) -> Value {
        json!({
            "number": self.number,
            "kind": self.kind,
            "billing_account": self.account,
            "period": self.period.to_string(),
            "cites": self.cites,
            "prices": self.prices,
            "charges": self.charges,
            "totals": self.totals,
            "document": self.document,
        })
    }
}

/// Writes a sealed document — its row with the content hash and its booking draft.
async fn write_sealed(
    conn: &mut PgConnection,
    id: Uuid,
    c: &Content<'_>,
    cites: Option<Uuid>,
    reason: Option<&str>,
    today: Date,
) -> Result<(), Problem> {
    let mut content = c.json();
    content.sort_all_objects();
    let sha256 = sha256_hex(&content);
    insert_bill(
        conn, id, c.account, c.period, c.number, c.kind, cites, reason, today, c.prices, c.totals,
        &content, &sha256,
    )
    .await?;
    let draft_kind = if c.kind == "credit-note" {
        "credit-note"
    } else {
        "invoice"
    };
    stage(
        conn,
        id,
        &draft(c.account, c.number, draft_kind, today, &sha256, c.totals),
        today,
    )
    .await?;
    Ok(())
}

pub(crate) fn sha256_hex(content: &Value) -> String {
    sha256_bytes(&serde_json::to_vec(content).unwrap_or_default())
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    digest.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn two(d: Decimal) -> String {
    let mut x = d.abs();
    x.rescale(2);
    x.to_string()
}

/// The ledger entry of a document: receivable gross against revenue net and VAT per rate.
/// A negative document (a credit note) books the reverse.
fn draft(
    account: Uuid,
    number: &str,
    kind: &str,
    date: Date,
    sha256: &str,
    totals: &Totals,
) -> Draft {
    let positive = !totals.gross.is_sign_negative();
    let (dr, cr) = if positive {
        (Leg::Debit, Leg::Credit)
    } else {
        (Leg::Credit, Leg::Debit)
    };
    let mut postings = vec![Posting {
        account: ledger::receivable(account),
        side: dr,
        amount: two(totals.gross),
    }];
    if !totals.net.is_zero() {
        postings.push(Posting {
            account: ledger::REVENUE.to_owned(),
            side: cr,
            amount: two(totals.net),
        });
    }
    for r in &totals.by_rate {
        if !r.vat.is_zero() {
            postings.push(Posting {
                account: ledger::vat(r.rate),
                side: cr,
                amount: two(r.vat),
            });
        }
    }
    Draft {
        key: number.to_owned(),
        date,
        kind: kind.to_owned(),
        reference: number.to_owned(),
        sha256: sha256.to_owned(),
        postings,
    }
}

async fn next_number(
    conn: &mut PgConnection,
    prefix: &str,
    year: i32,
) -> Result<String, sqlx::Error> {
    let series = format!("{prefix}-{year:04}");
    let n: i64 = sqlx::query_scalar(
        "INSERT INTO number_series (series, last) VALUES ($1, 1)
         ON CONFLICT (series) DO UPDATE SET last = number_series.last + 1
         RETURNING last",
    )
    .bind(&series)
    .fetch_one(&mut *conn)
    .await?;
    Ok(format!("{series}-{n:06}"))
}

fn prices_str(p: Prices) -> &'static str {
    match p {
        Prices::Gross => "gross",
        Prices::Net => "net",
    }
}

fn kind_str(k: LineKind) -> &'static str {
    match k {
        LineKind::Advance => "advance",
        LineKind::Correction => "correction",
        LineKind::Usage => "usage",
    }
}

/// Stores a bill's charges: what next month's corrections compare against.
async fn insert_charges(
    conn: &mut PgConnection,
    id: Uuid,
    charges: &[BillCharge],
) -> Result<(), Problem> {
    for c in charges {
        let sub = Uuid::parse_str(&c.subscription)
            .map_err(|_| Problem::invalid("request.invalid", "a subscription id does not parse"))?;
        sqlx::query(
            "INSERT INTO bill_charges (bill_id, subscription_id, month, kind, key, amount, charge)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(sub)
        .bind(c.month.first_day())
        .bind(kind_str(c.kind))
        .bind(&c.key)
        .bind(c.charge.amount)
        .bind(serde_json::to_value(c).unwrap_or(Value::Null))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Store both sides of the rating and assign the month's usage to its invoice.
async fn record_rating(
    conn: &mut PgConnection,
    id: Uuid,
    charges: &[BillCharge],
    facts: &RatingFacts,
    voice: bool,
) -> Result<(), Problem> {
    insert_charges(conn, id, charges).await?;
    if voice {
        sqlx::query(
            "INSERT INTO bill_replays(bill_id,facts) VALUES($1,'{\"voice_retention\":true}')",
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    let insert = if voice {
        "INSERT INTO voice_replays(bill_id,facts) VALUES($1,$2)"
    } else {
        "INSERT INTO bill_replays(bill_id,facts) VALUES($1,$2)"
    };
    sqlx::query(insert)
        .bind(id)
        .bind(sqlx::types::Json(facts))
        .execute(&mut *conn)
        .await?;
    let subs: Vec<Uuid> = facts
        .subscriptions
        .iter()
        .filter_map(|s| Uuid::parse_str(&s.id).ok())
        .collect();
    let previous = facts.period.previous();
    sqlx::query(
        "UPDATE usage SET bill_id = $1
         WHERE subscription_id = ANY($2) AND used_on BETWEEN $3 AND $4 AND bill_id IS NULL
         AND NOT EXISTS (SELECT FROM prepaid_subscriptions p
           WHERE p.subscription=usage.subscription_id AND p.first_month <= used_on)",
    )
    .bind(id)
    .bind(&subs)
    .bind(previous.first_day())
    .bind(previous.last_day())
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// What the month after `period` will probably cost: its advance charges as composed
/// today (its corrections and usage are unknown until then). `None` when it cannot be
/// composed or has nothing to bill.
async fn next_month(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    period: Period,
) -> Result<Option<telco_core::document::NextBill>, Problem> {
    let next = period.next();
    let (result, _) = composed(conn, books, account, next).await?;
    let Ok(c) = result else {
        return Ok(None);
    };
    let advance: Vec<telco_core::Charge> = c
        .charges
        .iter()
        .filter(|b| b.kind == LineKind::Advance)
        .map(|b| b.charge.clone())
        .collect();
    if advance.is_empty() {
        return Ok(None);
    }
    Ok(totals_for(c.prices, &advance)
        .ok()
        .map(|t| telco_core::document::NextBill {
            period: next,
            gross: t.gross,
        }))
}

/// The one field to fix and the operation that fixes it, for the causes telco knows.
pub fn fix_for(account: Uuid, code: &str, rules: &[String]) -> Option<telco_events::bill::Fix> {
    let rule = |id: &str| rules.iter().any(|r| r == id);
    let (field, operation) = if rule("PEPPOL-EN16931-R010") || rule("BR-DE-7") {
        (
            "invoice_email",
            format!("POST /billing-accounts/{account}/invoice-email (contractd)"),
        )
    } else if rule("BR-DE-15") {
        (
            "buyer_reference",
            "the buyer's Leitweg-ID: record it on the billing account (contractd)".to_owned(),
        )
    } else if code == "prepaid.pending" {
        (
            "usage",
            "Ausstehende Guthabenbuchungen prüfen: GET /prepaid/rating-metrics".to_owned(),
        )
    } else if code == "mobile.usage-held" {
        (
            "usage",
            "Ungeklärte Mobilfunknutzung prüfen: GET /mobile-holds?scope=open".to_owned(),
        )
    } else if code == "bill.unknown-book" {
        (
            "book_version",
            "load the price-book version the subscription pins (TELCO_PRICEBOOKS)".to_owned(),
        )
    } else if code == "document.payment-invalid" {
        (
            "payment_method",
            format!("POST /billing-accounts/{account}/payment (contractd)"),
        )
    } else {
        return None;
    };
    Some(telco_events::bill::Fix {
        field: field.to_owned(),
        operation,
    })
}

/// One month that is waiting: why, and what fixes it.
#[derive(Debug, Serialize, FromRow)]
pub struct Hold {
    pub period: String,
    pub code: String,
    pub rules: Value,
    pub fix: Value,
    #[serde(with = "date_str")]
    pub since: Date,
}

/// An open hold across all accounts, for the Desk's Eingang.
#[derive(Debug, Serialize, FromRow)]
pub struct OpenHold {
    #[serde(skip)]
    seq: i64,
    pub billing_account: Uuid,
    pub customer_number: String,
    pub name: String,
    pub period: String,
    pub code: String,
    pub rules: Value,
    pub fix: Value,
    #[serde(with = "date_str")]
    pub since: Date,
}

/// Open account-months ordered by the date and sequence of their latest hold.
pub async fn open_holds(
    pool: &PgPool,
    after: Option<i64>,
) -> Result<telco_service::page::Page<OpenHold>, Problem> {
    const LIMIT: u16 = 50;
    let rows = sqlx::query_as(
        "SELECT * FROM (
           SELECT DISTINCT ON (a.id, f.data->>'period') f.seq, a.id AS billing_account, a.customer_number, a.name,
                  f.data->>'period' AS period, f.data->>'code' AS code,
                  COALESCE(f.data->'rules', '[]') AS rules, COALESCE(f.data->'fix', 'null') AS fix,
                  f.business_date AS since
           FROM facts f JOIN accounts a ON f.subject = 'billing-account/' || a.id::text
           WHERE f.kind = 'bill-held'
             AND NOT EXISTS (SELECT 1 FROM bills b WHERE b.billing_account_id = a.id AND b.kind <> 'credit-note'
                             AND to_char(b.period, 'YYYY-MM') = f.data->>'period')
           ORDER BY a.id, f.data->>'period', f.seq DESC) h
         WHERE ($1::bigint IS NULL OR (since, seq) > (SELECT business_date, seq FROM facts WHERE seq = $1 AND kind = 'bill-held'))
         ORDER BY since, seq LIMIT $2",
    ).bind(after).bind(i64::from(LIMIT) + 1)
    .fetch_all(pool)
    .await?;
    Ok(telco_service::page::Page::from_rows(
        rows,
        usize::from(LIMIT),
        |h: &OpenHold| h.seq.to_string(),
    ))
}

/// The months of `account` held and not sealed since.
pub async fn holds(pool: &PgPool, account: Uuid) -> Result<Vec<Hold>, Problem> {
    let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_optional(pool)
        .await?;
    if exists.is_none() {
        return Err(Problem::not_found("billing account"));
    }
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (f.data->>'period') f.data->>'period' AS period, f.data->>'code' AS code,
                COALESCE(f.data->'rules', '[]') AS rules, COALESCE(f.data->'fix', 'null') AS fix,
                f.business_date AS since
         FROM facts f
         WHERE f.kind = 'bill-held' AND f.subject = $1
           AND NOT EXISTS (SELECT 1 FROM bills b WHERE b.billing_account_id = $2 AND b.kind <> 'credit-note'
                           AND to_char(b.period, 'YYYY-MM') = f.data->>'period')
         ORDER BY f.data->>'period', f.seq DESC",
    )
    .bind(format!("billing-account/{account}"))
    .bind(account)
    .fetch_all(pool)
    .await?)
}

async fn hold(
    conn: &mut PgConnection,
    account: Uuid,
    period: Period,
    today: Date,
    code: &'static str,
    rules: &[String],
) -> Result<(), sqlx::Error> {
    let change = Change {
        subject: format!("billing-account/{account}"),
        kind: "bill-held",
        event: Payload::of(&telco_events::bill::Held {
            billing_account: account,
            period: period.to_string(),
            code: code.to_owned(),
            rules: rules.to_vec(),
            fix: fix_for(account, code, rules),
        }),
        business_date: today,
        effective_on: Some(period.first_day()),
        actor: "pass:seal",
        dedup: Some(format!("held:{account}:{period}:{code}")),
    };
    record(conn, change).await?;
    Ok(())
}

async fn existing_or_held(
    conn: &mut PgConnection,
    account: Uuid,
    period: Period,
) -> Result<Option<Sealed>, Problem> {
    if !crate::migration::may_seal(conn, account, period).await? {
        return Ok(Some(Sealed::Held("migration.seal-held")));
    }
    sqlx::query("SELECT id FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(account)
        .execute(&mut *conn)
        .await?;
    let final_sealed: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM bills WHERE billing_account_id = $1 AND kind = 'final'")
            .bind(account)
            .fetch_optional(&mut *conn)
            .await?;
    if final_sealed.is_some() {
        return Ok(Some(Sealed::AfterFinal));
    }
    let billed: Option<Uuid> = sqlx::query_scalar("SELECT id FROM bills WHERE billing_account_id = $1 AND period = $2 AND kind <> 'credit-note'")
        .bind(account)
        .bind(period.first_day())
        .fetch_optional(&mut *conn)
        .await?;
    if billed.is_some() {
        return Ok(Some(Sealed::AlreadyBilled));
    }
    Ok(None)
}

async fn unresolved_mobile_usage(
    conn: &mut PgConnection,
    account: Uuid,
    period: Period,
) -> Result<bool, Problem> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM mobile_usage m JOIN subscriptions s ON s.id=m.subscription_id
         JOIN contracts c ON c.id=s.contract_id WHERE c.billing_account_id=$1 AND m.status='held'
         AND m.used_on BETWEEN $2 AND $3)",
    )
    .bind(account)
    .bind(period.first_day())
    .bind(period.last_day())
    .fetch_one(conn)
    .await?)
}

/// A source hold applies only to the account whose evidence is incomplete.
async fn closing_hold(
    conn: &mut PgConnection,
    books: &Registry,
    account: Uuid,
    month: Period,
    today: Date,
) -> Result<Option<&'static str>, Problem> {
    if unresolved_mobile_usage(conn, account, month).await? {
        return Ok(Some("mobile.usage-held"));
    }
    match crate::prepaid::reconcile(conn, books, account, month, today).await {
        Ok(true) => Ok(None),
        Ok(false) => Ok(Some("prepaid.pending")),
        Err(e) if e.code() != "internal" => Ok(Some(e.code())),
        Err(e) => Err(e),
    }
}

/// Seals `period` for `account` in one transaction.
pub async fn seal(
    pool: &PgPool,
    books: &Registry,
    issuer: &Issuer,
    account: Uuid,
    period: Period,
    today: Date,
) -> Result<Sealed, Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    if let Some(outcome) = existing_or_held(&mut tx, account, period).await? {
        return Ok(outcome);
    }
    if let Some(code) = closing_hold(&mut tx, books, account, period.previous(), today).await? {
        hold(&mut tx, account, period, today, code, &[]).await?;
        tx.commit().await?;
        return Ok(Sealed::Held(code));
    }
    let (result, mut facts) = composed(&mut tx, books, account, period).await?;
    let mut composed = match result {
        Ok(c) => c,
        Err(refusal) => {
            hold(&mut tx, account, period, today, refusal.code, &[]).await?;
            tx.commit().await?;
            return Ok(Sealed::Held(refusal.code));
        }
    };
    if composed.is_empty() {
        return Ok(Sealed::Empty);
    }
    let last = !facts.subscriptions.is_empty()
        && facts
            .subscriptions
            .iter()
            .all(|s| s.ends_on.is_some_and(|e| e < period.first_day()));
    let voice = crate::api::voice_facts::alias_calls(&mut facts, &mut composed);
    let kind = if last { "final" } else { "invoice" };
    let next = if last {
        None
    } else {
        next_month(&mut tx, books, account, period).await?
    };
    let ctx = documents::context(&mut tx, account).await?;
    let sealing = |number| Sealing {
        kind: if last {
            DocumentKind::Final
        } else {
            DocumentKind::Invoice
        },
        number,
        issued: today,
        period,
        cites: None,
        charges: &composed.charges,
        totals: &composed.totals,
        next: next.clone(),
    };
    // A provisional document proves the document and the e-invoice before a number is
    // spent: a business bill that would not validate is held, not numbered.
    let provisional = format!("RE-{}-000000", today.year());
    if let Some((code, rules)) = documents::hold_reason(issuer, &ctx, &sealing(&provisional)) {
        hold(&mut tx, account, period, today, code, &rules).await?;
        tx.commit().await?;
        return Ok(Sealed::Held(code));
    }
    let number = next_number(&mut tx, "RE", today.year()).await?;
    let mut document = documents::build(issuer, &ctx, &sealing(&number))?;
    document.data_volumes =
        crate::api::meter::closing(&mut tx, books, account, period.previous()).await?;
    if !document.data_volumes.is_empty() {
        document
            .rules
            .push(telco_core::rules::TKTV_9_VOLUME.id.to_owned());
    }
    let id = Uuid::now_v7();
    let content = Content {
        number: &number,
        kind,
        account,
        period,
        cites: None,
        prices: composed.prices,
        charges: &composed.charges,
        totals: &composed.totals,
        document: &document,
    };
    write_sealed(&mut tx, id, &content, None, None, today).await?;
    record_rating(&mut tx, id, &composed.charges, &facts, voice).await?;
    crate::api::voice_facts::store_shares(&mut tx, id, &composed).await?;
    let change = Change {
        subject: format!("bill/{id}"),
        kind: "bill-sealed",
        event: Payload::of(&telco_events::bill::Sealed {
            id,
            number: number.clone(),
            kind: kind.to_owned(),
            billing_account: account,
        }),
        business_date: today,
        effective_on: Some(period.first_day()),
        actor: "pass:seal",
        dedup: Some(format!("sealed:{account}:{period}")),
    };
    record(&mut tx, change).await?;
    tx.commit().await?;
    Ok(Sealed::Bill { id, number, last })
}

#[allow(
    clippy::too_many_arguments,
    reason = "one argument per column of the bill"
)]
async fn insert_bill(
    conn: &mut PgConnection,
    id: Uuid,
    account: Uuid,
    period: Period,
    number: &str,
    kind: &str,
    cites: Option<Uuid>,
    reason: Option<&str>,
    today: Date,
    prices: Prices,
    totals: &Totals,
    content: &Value,
    sha256: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO bills (id, billing_account_id, period, number, kind, cites, reason, sealed_on, prices, net, vat, gross, content, sha256)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(account)
    .bind(period.first_day())
    .bind(number)
    .bind(kind)
    .bind(cites)
    .bind(reason)
    .bind(today)
    .bind(prices_str(prices))
    .bind(totals.net)
    .bind(totals.vat)
    .bind(totals.gross)
    .bind(content)
    .bind(sha256)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn stage(
    conn: &mut PgConnection,
    bill: Uuid,
    d: &Draft,
    today: Date,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO booking_drafts (id, bill_id, entry, created_on) VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::now_v7())
    .bind(bill)
    .bind(serde_json::to_value(d).unwrap_or(Value::Null))
    .bind(today)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A sealed document as the API returns it.
#[derive(Debug, Serialize, FromRow)]
pub struct BillRow {
    pub id: Uuid,
    pub billing_account_id: Uuid,
    #[serde(with = "date_str")]
    pub period: Date,
    pub number: String,
    pub kind: String,
    pub cites: Option<Uuid>,
    pub reason: Option<String>,
    #[serde(with = "date_str")]
    pub sealed_on: Date,
    pub prices: String,
    #[serde(with = "telco_core::money::cents")]
    pub net: Decimal,
    #[serde(with = "telco_core::money::cents")]
    pub vat: Decimal,
    #[serde(with = "telco_core::money::cents")]
    pub gross: Decimal,
    pub content: Value,
    pub sha256: String,
}

impl BillRow {
    // PostgreSQL jsonb has its own key order. Emit the exact object order used at the seal.
    fn canonical_content(mut self) -> Self {
        self.content.sort_all_objects();
        self
    }
}

pub async fn bill(pool: &PgPool, id: Uuid) -> Result<BillRow, Problem> {
    sqlx::query_as("SELECT * FROM bills WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .map(BillRow::canonical_content)
        .ok_or_else(|| Problem::not_found("bill"))
}

pub async fn bills_of(pool: &PgPool, account: Uuid) -> Result<Vec<BillRow>, Problem> {
    let rows = sqlx::query_as("SELECT * FROM bills WHERE billing_account_id = $1 ORDER BY number")
        .bind(account)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(BillRow::canonical_content).collect())
}

/// Why a credit note is issued.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreditNoteRequest {
    pub reason: String,
}

/// A bill's charges negated for its credit note, with their totals.
fn negate(original: &BillRow) -> Result<(Vec<BillCharge>, Prices, Totals), Problem> {
    let charges: Vec<BillCharge> = serde_json::from_value(original.content["charges"].clone())
        .map_err(|e| {
            Problem::new(
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                format!("stored charges do not decode: {e}"),
            )
        })?;
    let negated: Vec<BillCharge> = charges
        .into_iter()
        .map(|mut c| {
            c.charge.amount = -c.charge.amount;
            c.charge.label = format!("Storno zu {}: {}", original.number, c.charge.label);
            c.charge.id = format!("credit/{}", c.charge.id);
            c
        })
        .collect();
    let prices = if original.prices == "net" {
        Prices::Net
    } else {
        Prices::Gross
    };
    let plain: Vec<telco_core::Charge> = negated.iter().map(|c| c.charge.clone()).collect();
    let totals = totals_for(prices, &plain)?;
    Ok((negated, prices, totals))
}

/// Issues a credit note reversing a whole bill.
pub async fn credit_note(
    pool: &PgPool,
    issuer: &Issuer,
    today: Date,
    bill_id: Uuid,
    req: CreditNoteRequest,
) -> Result<BillRow, Problem> {
    if req.reason.trim().is_empty() {
        return Err(Problem::invalid(
            "request.invalid",
            "a credit note needs a reason",
        ));
    }
    let mut tx = telco_service::provenance::begin(pool).await?;
    // One credit note at a time per bill. Bills are history: the runtime role may not
    // lock their rows (that needs UPDATE), so the lock is advisory; the unique `cites`
    // still refuses a second note.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('credit:' || $1::text))")
        .bind(bill_id)
        .execute(&mut *tx)
        .await?;
    let original: BillRow = sqlx::query_as("SELECT * FROM bills WHERE id = $1")
        .bind(bill_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| Problem::not_found("bill"))?;
    if original.kind == "credit-note" {
        return Err(Problem::conflict(
            "bill.not-creditable",
            "a credit note cannot itself be credited",
        ));
    }
    let credited: Option<Uuid> = sqlx::query_scalar("SELECT id FROM bills WHERE cites = $1")
        .bind(bill_id)
        .fetch_optional(&mut *tx)
        .await?;
    if credited.is_some() {
        return Err(Problem::conflict(
            "bill.already-credited",
            "this bill already has a credit note",
        ));
    }
    let (negated, prices, totals) = negate(&original)?;
    let period = Period::containing(original.period);
    let ctx = documents::context(&mut tx, original.billing_account_id).await?;
    let sealing = |number| Sealing {
        kind: DocumentKind::CreditNote,
        number,
        issued: today,
        period,
        cites: Some(Cited {
            number: original.number.clone(),
            issued: original.sealed_on,
        }),
        charges: &negated,
        totals: &totals,
        next: None,
    };
    let provisional = format!("ST-{}-000000", today.year());
    if let Some((code, rules)) = documents::hold_reason(issuer, &ctx, &sealing(&provisional)) {
        return Err(Problem::invalid(
            code,
            format!("the credit note cannot be issued: {}", rules.join(", ")),
        ));
    }
    // A cancellation invoice, never „Gutschrift" (§ 14 Abs. 2 Satz 5 UStG).
    let number = next_number(&mut tx, "ST", today.year()).await?;
    let document = documents::build(issuer, &ctx, &sealing(&number))?;
    let id = Uuid::now_v7();
    let content = Content {
        number: &number,
        kind: "credit-note",
        account: original.billing_account_id,
        period,
        cites: Some(&original.number),
        prices,
        charges: &negated,
        totals: &totals,
        document: &document,
    };
    write_sealed(
        &mut tx,
        id,
        &content,
        Some(bill_id),
        Some(req.reason.trim()),
        today,
    )
    .await?;
    let change = Change {
        subject: format!("bill/{id}"),
        kind: "bill-credited",
        event: Payload::of(&telco_events::bill::Credited {
            id,
            number: number.clone(),
            cites: original.number.clone(),
        }),
        business_date: today,
        effective_on: None,
        actor: "api",
        dedup: None,
    };
    record(&mut tx, change).await?;
    tx.commit().await?;
    bill(pool, id).await
}

/// One usage record as posted.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageIn {
    /// CHF invocation UUID supplied by a secondary usage source.
    #[serde(default)]
    pub online_report: Option<Uuid>,
    pub subscription: Uuid,
    pub id: String,
    pub kind: String,
    #[serde(with = "date_str")]
    pub date: Date,
    pub quantity: u64,
}

/// A batch of usage.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageBatch {
    pub records: Vec<UsageIn>,
}

/// What a batch did.
#[derive(Debug, Serialize)]
pub struct UsageReceipt {
    pub accepted: usize,
    pub duplicates: usize,
    /// Copies retained for online settlement reconciliation.
    pub reconciliation: usize,
}

/// The most records one request may carry.
pub const USAGE_BATCH_LIMIT: usize = 1_000;

/// Stores a batch of usage, all or nothing.
pub async fn record_usage(
    pool: &PgPool,
    books: &Registry,
    today: Date,
    batch: UsageBatch,
    source: &str,
) -> Result<UsageReceipt, Problem> {
    if batch.records.len() > USAGE_BATCH_LIMIT {
        return Err(Problem::invalid(
            "request.invalid",
            format!("at most {USAGE_BATCH_LIMIT} records per request"),
        ));
    }
    if batch.records.iter().any(|r| {
        r.id.starts_with("voice:") || r.id.starts_with("mobile:") || r.id.starts_with("online:")
    }) {
        return Err(Problem::invalid(
            "request.invalid",
            "Die Präfixe voice:, mobile: und online: sind reserviert.",
        ));
    }
    let mut tx = telco_service::provenance::begin(pool).await?;
    let known = lock_usage_accounts(&mut tx, batch.records.iter().map(|r| r.subscription)).await?;
    let mut receipt = UsageReceipt {
        accepted: 0,
        duplicates: 0,
        reconciliation: 0,
    };
    let mut observed = BTreeSet::new();
    for record in &batch.records {
        if !known.contains(&record.subscription) {
            return Err(Problem::invalid(
                "usage.unknown-subscription",
                "Anschluss unbekannt.",
            ));
        }
        if let Some(inserted) = crate::online::copy(&mut tx, books, source, today, record).await? {
            if inserted {
                receipt.reconciliation += 1;
            } else {
                receipt.duplicates += 1;
            }
        } else if store_call(&mut tx, today, record).await? {
            observed.insert((
                record.subscription,
                telco_core::Period::containing(record.date).first_day(),
            ));
            receipt.accepted += 1;
        } else {
            receipt.duplicates += 1;
        }
    }
    for (subscription, day) in observed {
        crate::api::meter::observe(&mut tx, books, subscription, day, today).await?;
    }
    tx.commit().await?;
    Ok(receipt)
}

/// Lock the accounts in seal order before recording any rows from a batch.
pub(crate) async fn lock_usage_accounts(
    conn: &mut sqlx::PgConnection,
    subscriptions: impl Iterator<Item = Uuid>,
) -> Result<BTreeSet<Uuid>, Problem> {
    let subs: Vec<Uuid> = subscriptions.collect();
    let known: Vec<Uuid> = sqlx::query_scalar(
        "SELECT s.id FROM accounts a JOIN contracts c ON c.billing_account_id = a.id
         JOIN subscriptions s ON s.contract_id = c.id WHERE s.id = ANY($1)
         ORDER BY a.id, s.id FOR UPDATE OF a",
    )
    .bind(subs)
    .fetch_all(conn)
    .await?;
    Ok(known.into_iter().collect())
}

/// Insert one call under the account lock. The caller rolls back on refusal.
pub(crate) async fn store_call(
    conn: &mut sqlx::PgConnection,
    today: Date,
    r: &UsageIn,
) -> Result<bool, Problem> {
    let quantity = i64::try_from(r.quantity)
        .map_err(|_| Problem::invalid("request.invalid", "a quantity is out of range"))?;
    let inserted: Option<i32> = sqlx::query_scalar(
        "INSERT INTO usage (subscription_id, usage_id, kind, used_on, quantity, received_on)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING RETURNING 1",
    )
    .bind(r.subscription)
    .bind(&r.id)
    .bind(&r.kind)
    .bind(r.date)
    .bind(quantity)
    .bind(today)
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_some() {
        let month = Period::containing(r.date).first_day();
        let closed: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM bills b
             JOIN contracts c ON c.billing_account_id = b.billing_account_id
             JOIN subscriptions s ON s.contract_id = c.id
             WHERE s.id = $1 AND NOT EXISTS (SELECT FROM prepaid_subscriptions p
                 WHERE p.subscription=s.id AND p.first_month <= $2) AND (b.kind = 'final' OR (b.kind = 'invoice' AND b.period > $2)) LIMIT 1",
        )
        .bind(r.subscription)
        .bind(month)
        .fetch_optional(&mut *conn)
        .await?;
        if closed.is_some() {
            return Err(Problem::conflict(
                "usage.period-closed",
                "Für diesen Zeitraum ist die Abrechnung abgeschlossen.",
            ));
        }
        return Ok(true);
    }
    let same: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM usage WHERE subscription_id = $1 AND usage_id = $2 AND kind = $3 AND used_on = $4 AND quantity = $5",
        )
        .bind(r.subscription)
        .bind(&r.id)
        .bind(&r.kind)
        .bind(r.date)
        .bind(quantity)
        .fetch_optional(&mut *conn)
        .await?;
    if same.is_none() {
        return Err(Problem::conflict(
            "usage.conflict",
            format!("record {} was received before with other content", r.id),
        ));
    }
    Ok(false)
}

/// The latest month billed for an account, and its first billable month.
pub async fn due_periods(
    pool: &PgPool,
    account: Uuid,
    today: Date,
) -> Result<Vec<Period>, sqlx::Error> {
    let last: Option<Date> = sqlx::query_scalar(
        "SELECT max(period) FROM bills WHERE billing_account_id = $1 AND kind <> 'credit-note'",
    )
    .bind(account)
    .fetch_one(pool)
    .await?;
    let first_active: Option<Date> = sqlx::query_scalar(
        "SELECT min(s.active_from) FROM subscriptions s JOIN contracts c ON c.id = s.contract_id
         WHERE c.billing_account_id = $1 AND s.active_from IS NOT NULL",
    )
    .bind(account)
    .fetch_one(pool)
    .await?;
    let start = match (last, first_active) {
        (Some(l), _) => Period::containing(l).next(),
        (None, Some(f)) => Period::containing(f),
        (None, None) => return Ok(Vec::new()),
    };
    let floor: Option<Date> =
        sqlx::query_scalar("SELECT first_live FROM migration_accounts WHERE account=$1")
            .bind(account)
            .fetch_optional(pool)
            .await?;
    let start = floor.map_or(start, |day| start.max(Period::containing(day)));
    let end = Period::containing(today);
    let mut out = Vec::new();
    let mut p = start;
    while p <= end {
        out.push(p);
        p = p.next();
    }
    Ok(out)
}

/// The account's receivable from the ledger.
#[derive(Debug, Serialize)]
pub struct Balance {
    #[serde(with = "telco_core::money::cents")]
    pub receivable: Decimal,
    pub as_of: String,
}

pub async fn balance(
    ledger: &ledger::Handle,
    account: Uuid,
    today: Date,
) -> Result<Balance, Problem> {
    let receivable = ledger::balance(ledger, account).await.map_err(|e| {
        Problem::new(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "ledger.unavailable",
            e.message,
        )
    })?;
    Ok(Balance {
        receivable,
        as_of: iso(today),
    })
}

/// What `plan` (`book@version/plan`) will cost from `start`: the first bill, the next
/// one and each later price step — the composition a seal will run. Starts nothing.
///
/// # Errors
/// `input.invalid` for a malformed reference, `not-found` for a book that is not
/// loaded, `rate.unknown-plan` for a plan the book lacks.
pub fn quote(
    books: &Registry,
    plan: &str,
    start: Date,
) -> Result<telco_core::quote::Quote, Problem> {
    let r: telco_core::quote::PlanRef = plan.parse()?;
    let book = books.get(&r.book_reference()).ok_or_else(|| {
        Problem::not_found("price book").fix("GET /price-books lists the loaded books")
    })?;
    Ok(telco_core::quote::quote(book, &r.plan, start)?)
}

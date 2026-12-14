//! Why a sealed line costs what it costs, with the evidence for every claim.
//!
//! Rules first: [`explain`] recomposes the bill from its retained rating facts with the
//! pinned, hash-checked price books. A line is [`Verdict::Confirmed`] only when the
//! recomputed line and every charge behind it equal the sealed ones; its claims then come
//! from the recomputed charges' traces and the contract facts. Anything short of that is
//! [`Verdict::Unknown`] with the missing evidence named, and carries no claims.
//!
//! [`grade`] compares a briefing with a hand-written expected one, so a case set can
//! prove the explainer right without trusting it. [`check_draft`] holds a reworded
//! briefing (a model's reply draft) to the values the briefing contains.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::Date;

use crate::bill::{BillCharge, Books, LineKind, compose};
use crate::money::eur;
use crate::period::{Period, german, iso};
use crate::rate::ChargeKind;
use crate::replay::RatingFacts;
use crate::units::human;

/// Every line of one sealed bill, explained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explanation {
    /// The bill number.
    pub number: String,
    /// One briefing per sealed line, in bill order.
    pub lines: Vec<Briefing>,
}

/// One line's explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Briefing {
    /// The line's position on the bill, from 1.
    pub line: usize,
    /// The price-book item.
    pub item: String,
    /// The charge kind (`recurring`, `discount`, …).
    pub kind: String,
    /// The line's label as sealed.
    pub label: String,
    /// The sealed amount, a decimal string.
    pub amount: String,
    /// First day covered (ISO date).
    pub from: String,
    /// Last day covered (ISO date).
    pub to: String,
    /// Whether the claims are proven.
    pub verdict: Verdict,
    /// The claims, in rating order; empty unless confirmed.
    pub claims: Vec<Claim>,
}

/// Whether a briefing is proven by recomputation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum Verdict {
    /// Recomputing the sealed facts reproduces the line and every charge behind it.
    Confirmed,
    /// The line cannot be confirmed.
    Unknown {
        /// What is missing.
        missing: Missing,
    },
}

/// The evidence an unknown line lacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
pub enum Missing {
    /// The rating record is no longer retained.
    Record,
    /// A pinned price book is not loaded.
    Book {
        /// The book reference (`book@version`).
        reference: String,
    },
    /// A loaded price book's fingerprint differs from the pinned one.
    Fingerprint {
        /// The book reference.
        reference: String,
    },
    /// Recomputation fails or differs from the sealed line.
    Recomputation,
    /// A prorated charge's boundary matches no contract start, end or plan change.
    ContractDate,
}

impl Missing {
    /// The reason in one German sentence.
    #[must_use]
    pub fn german(&self) -> String {
        match self {
            Self::Record => "Der Prüffall ist nicht mehr aufbewahrt.".into(),
            Self::Book { reference } => format!("Das Preisbuch {reference} ist nicht geladen."),
            Self::Fingerprint { reference } => {
                format!("Das Preisbuch {reference} weicht vom versiegelten Stand ab.")
            }
            Self::Recomputation => "Die Nachberechnung ergibt nicht diese Zeile.".into(),
            Self::ContractDate => "Kein Vertragsdatum erklärt den anteiligen Zeitraum.".into(),
        }
    }
}

/// What a claim states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClaimKind {
    /// A recurring price from the tariff.
    Price,
    /// Days charged out of the month, and the contract date that shortened it.
    Proration,
    /// A discount, month `n` of `months` from the contract start.
    Discount,
    /// The discount's last month: next month it no longer applies.
    LastDiscountMonth,
    /// A one-off charge at the contract start or end.
    OneOff,
    /// Usage: records, rounding, allowance and tier.
    Usage,
    /// The previous month re-rated against what was billed for it.
    Correction,
}

/// One fact about a line, with the values it states and the evidence that proves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// What the claim states.
    pub kind: ClaimKind,
    /// The stated values (decimal strings, ISO dates, counts).
    pub values: BTreeMap<String, String>,
    /// The evidence.
    pub cites: BTreeSet<Cite>,
    /// The claim in one German sentence. Not graded.
    #[serde(default)]
    pub text: String,
}

/// A pointer to evidence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Cite {
    /// The price-book rule that priced the charge.
    Rule {
        /// The book reference (`book@version`).
        book: String,
        /// The book's content hash.
        fingerprint: String,
        /// The rule path, e.g. `plan.glasfaser-1000.recurring.base`.
        rule: String,
    },
    /// A contract date.
    Contract {
        /// The subscription id.
        subscription: String,
        /// `start`, `end` or `plan-change`.
        event: ContractEvent,
        /// The ISO date.
        date: String,
    },
    /// The usage records the charge consumed.
    Usage {
        /// The record ids, in rating order.
        records: Vec<String>,
    },
    /// The charges billed earlier for a corrected month.
    Previous {
        /// The corrected month (`YYYY-MM`).
        month: String,
        /// The billed charge ids.
        charges: Vec<String>,
    },
}

/// A contract event that bounds a charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ContractEvent {
    /// The subscription's first active day.
    Start,
    /// The subscription's last day.
    End,
    /// The first day of another plan.
    PlanChange,
}

/// Explains every line of a sealed bill.
///
/// `sealed` is the bill's composition as stored (`charges` and `totals`); `facts` are its
/// retained rating facts, `None` once retention removed them.
#[must_use]
pub fn explain(
    number: &str,
    sealed: &Value,
    facts: Option<&RatingFacts>,
    books: &Books<'_>,
) -> Explanation {
    let empty = Vec::new();
    let lines = sealed["totals"]["lines"].as_array().unwrap_or(&empty);
    let unknown_all = |missing: Missing| Explanation {
        number: number.to_owned(),
        lines: lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                shell(
                    i,
                    l,
                    Verdict::Unknown {
                        missing: missing.clone(),
                    },
                )
            })
            .collect(),
    };
    let Some(facts) = facts else {
        return unknown_all(Missing::Record);
    };
    for (reference, hash) in &facts.books {
        match books(reference) {
            None => {
                return unknown_all(Missing::Book {
                    reference: reference.clone(),
                });
            }
            Some(book) if book.hash() != hash => {
                return unknown_all(Missing::Fingerprint {
                    reference: reference.clone(),
                });
            }
            Some(_) => {}
        }
    }
    let pinned = |reference: &str| {
        facts
            .books
            .contains_key(reference)
            .then(|| books(reference))
            .flatten()
    };
    let Ok(rated) = compose(&pinned, &facts.input()) else {
        return unknown_all(Missing::Recomputation);
    };
    let sealed_charges: BTreeMap<&str, &Value> = sealed["charges"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|c| Some((c["charge"]["id"].as_str()?, c)))
        .collect();
    let briefings = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let recomputed = rated.totals.lines.get(i);
            let same_line = recomputed
                .and_then(|l| serde_json::to_value(l).ok())
                .is_some_and(|l| &l == line);
            let charges: Option<Vec<&BillCharge>> = recomputed.and_then(|l| {
                l.charges
                    .iter()
                    .map(|id| {
                        let c = rated.charges.iter().find(|c| &c.charge.id == id)?;
                        let stored = serde_json::to_value(c).ok()?;
                        (sealed_charges.get(id.as_str()) == Some(&&stored)).then_some(c)
                    })
                    .collect()
            });
            match (same_line, charges) {
                (true, Some(charges)) => match claims(&charges, facts) {
                    Ok(claims) => Briefing {
                        claims,
                        ..shell(i, line, Verdict::Confirmed)
                    },
                    Err(missing) => shell(i, line, Verdict::Unknown { missing }),
                },
                _ => shell(
                    i,
                    line,
                    Verdict::Unknown {
                        missing: Missing::Recomputation,
                    },
                ),
            }
        })
        .collect();
    Explanation {
        number: number.to_owned(),
        lines: briefings,
    }
}

fn shell(i: usize, line: &Value, verdict: Verdict) -> Briefing {
    let text = |k: &str| line[k].as_str().unwrap_or_default().to_owned();
    Briefing {
        line: i + 1,
        item: text("item"),
        kind: text("kind"),
        label: text("label"),
        amount: text("amount"),
        from: text("from"),
        to: text("to"),
        verdict,
        claims: Vec::new(),
    }
}

/// An amount as a person reads it: rounded once to the cent, two decimals.
fn dec(d: rust_decimal::Decimal) -> String {
    let mut cents = crate::money::round_line(d);
    cents.rescale(2);
    cents.to_string()
}

fn values<const N: usize>(pairs: [(&str, String); N]) -> BTreeMap<String, String> {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn claims(charges: &[&BillCharge], facts: &RatingFacts) -> Result<Vec<Claim>, Missing> {
    let mut out = Vec::new();
    for c in charges {
        out.extend(charge_claims(c, facts)?);
    }
    Ok(out)
}

/// One charge with the evidence its claims cite.
struct Evidence<'a> {
    c: &'a BillCharge,
    sub: &'a crate::bill::SubscriptionInput,
    rule: Cite,
}

impl Evidence<'_> {
    fn contract(&self, event: ContractEvent, date: Date) -> Cite {
        Cite::Contract {
            subscription: self.sub.id.clone(),
            event,
            date: iso(date),
        }
    }
}

fn charge_claims(c: &BillCharge, facts: &RatingFacts) -> Result<Vec<Claim>, Missing> {
    let sub = facts
        .subscriptions
        .iter()
        .find(|s| s.id == c.subscription)
        .ok_or(Missing::Recomputation)?;
    let trace = &c.charge.trace;
    let e = Evidence {
        c,
        sub,
        rule: Cite::Rule {
            book: c.book_version.clone(),
            fingerprint: trace.book_hash.clone(),
            rule: trace.rule.clone(),
        },
    };
    if c.kind == LineKind::Correction {
        return Ok(vec![correction_claim(&e, facts)]);
    }
    let mut out = match c.charge.kind {
        ChargeKind::Recurring => vec![price_claim(&e)],
        ChargeKind::Discount => discount_claims(&e)?,
        ChargeKind::OneOff => vec![one_off_claim(&e)?],
        ChargeKind::Usage | ChargeKind::Included => vec![usage_claim(&e)],
    };
    if let Some(claim) = proration_claim(&e)? {
        out.push(claim);
    }
    Ok(out)
}

fn correction_claim(e: &Evidence<'_>, facts: &RatingFacts) -> Claim {
    let c = e.c;
    let billed: Vec<&BillCharge> = facts
        .billed_previous
        .iter()
        .filter(|b| b.subscription == c.subscription && b.key == c.key && b.month == c.month)
        .collect();
    let old: rust_decimal::Decimal = billed.iter().map(|b| b.charge.amount).sum();
    let rerated = c.charge.amount + old;
    Claim {
        kind: ClaimKind::Correction,
        text: format!(
            "{} neu berechnet: {} statt bisher {}, Differenz {}.",
            c.month.german(),
            eur(rerated),
            eur(old),
            eur(c.charge.amount)
        ),
        values: values([
            ("month", c.month.to_string()),
            ("billed", dec(old)),
            ("rerated", dec(rerated)),
            ("amount", dec(c.charge.amount)),
        ]),
        cites: [
            e.rule.clone(),
            Cite::Previous {
                month: c.month.to_string(),
                charges: billed.iter().map(|b| b.charge.id.clone()).collect(),
            },
        ]
        .into(),
    }
}

fn price_claim(e: &Evidence<'_>) -> Claim {
    let charge = &e.c.charge;
    Claim {
        kind: ClaimKind::Price,
        text: format!(
            "„{}“ kostet {} laut Preisbuch {}.",
            charge.label,
            eur(charge.amount),
            e.c.book_version
        ),
        values: values([("amount", dec(charge.amount))]),
        cites: [e.rule.clone()].into(),
    }
}

fn discount_claims(e: &Evidence<'_>) -> Result<Vec<Claim>, Missing> {
    let charge = &e.c.charge;
    let month = charge.trace.discount_month.ok_or(Missing::Recomputation)?;
    let start = e.sub.active_from.ok_or(Missing::ContractDate)?;
    let cites: BTreeSet<Cite> = [e.rule.clone(), e.contract(ContractEvent::Start, start)].into();
    let mut out = vec![Claim {
        kind: ClaimKind::Discount,
        text: format!(
            "„{}“ im {}. von {} Monaten ab Vertragsbeginn am {}: {}.",
            charge.label,
            month.n,
            month.of,
            german(start),
            eur(charge.amount)
        ),
        values: values([
            ("amount", dec(charge.amount)),
            ("n", month.n.to_string()),
            ("months", month.of.to_string()),
        ]),
        cites: cites.clone(),
    }];
    if month.n == month.of {
        out.push(Claim {
            kind: ClaimKind::LastDiscountMonth,
            text: format!(
                "Letzter Rabattmonat: ab dem Folgemonat entfällt „{}“.",
                charge.label
            ),
            values: values([("n", month.n.to_string()), ("months", month.of.to_string())]),
            cites,
        });
    }
    Ok(out)
}

fn one_off_claim(e: &Evidence<'_>) -> Result<Claim, Missing> {
    let charge = &e.c.charge;
    let date = charge.from;
    let (event, when, word) = if e.sub.active_from == Some(date) {
        (ContractEvent::Start, "start", "zum Vertragsbeginn")
    } else if e.sub.ends_on == Some(date) {
        (ContractEvent::End, "end", "zum Vertragsende")
    } else {
        return Err(Missing::ContractDate);
    };
    Ok(Claim {
        kind: ClaimKind::OneOff,
        text: format!(
            "Einmalig „{}“ {word} am {}: {}.",
            charge.label,
            german(date),
            eur(charge.amount)
        ),
        values: values([
            ("amount", dec(charge.amount)),
            ("when", when.into()),
            ("date", iso(date)),
        ]),
        cites: [e.rule.clone(), e.contract(event, date)].into(),
    })
}

fn proration_claim(e: &Evidence<'_>) -> Result<Option<Claim>, Missing> {
    let charge = &e.c.charge;
    let Some(days) = charge.trace.days.filter(|d| d.active != d.of) else {
        return Ok(None);
    };
    let month = Period::containing(charge.from);
    let mut cites = BTreeSet::new();
    let mut why = Vec::new();
    if charge.from > month.first_day() {
        let event = boundary_start(e.sub, charge.from).ok_or(Missing::ContractDate)?;
        why.push(reason(event, charge.from));
        cites.insert(e.contract(event, charge.from));
    }
    if charge.to < month.last_day() {
        let (event, date) = boundary_end(e.sub, charge.to).ok_or(Missing::ContractDate)?;
        why.push(reason(event, date));
        cites.insert(e.contract(event, date));
    }
    if cites.is_empty() {
        return Err(Missing::ContractDate);
    }
    Ok(Some(Claim {
        kind: ClaimKind::Proration,
        text: format!(
            "Anteilig für {} von {} Tagen ({}–{}), weil {}.",
            days.active,
            days.of,
            german(charge.from),
            german(charge.to),
            why.join(" und ")
        ),
        values: values([
            ("active", days.active.to_string()),
            ("of", days.of.to_string()),
            ("from", iso(charge.from)),
            ("to", iso(charge.to)),
        ]),
        cites,
    }))
}

fn boundary_start(sub: &crate::bill::SubscriptionInput, from: Date) -> Option<ContractEvent> {
    if sub.active_from == Some(from) {
        Some(ContractEvent::Start)
    } else if sub.slices.iter().any(|s| s.to == Some(from)) {
        // Another plan ended the day before: a change, not a late first plan.
        Some(ContractEvent::PlanChange)
    } else {
        None
    }
}

/// The event that ends a charge on `to`, and the date it is recorded under.
fn boundary_end(sub: &crate::bill::SubscriptionInput, to: Date) -> Option<(ContractEvent, Date)> {
    if sub.ends_on == Some(to) {
        return Some((ContractEvent::End, to));
    }
    let next = to.next_day()?;
    sub.slices
        .iter()
        .any(|s| s.from == next)
        .then_some((ContractEvent::PlanChange, next))
}

fn reason(event: ContractEvent, date: Date) -> String {
    match event {
        ContractEvent::Start => format!("der Vertrag am {} beginnt", german(date)),
        ContractEvent::End => format!("der Vertrag am {} endet", german(date)),
        ContractEvent::PlanChange => format!("am {} der Tarif wechselt", german(date)),
    }
}

fn usage_claim(e: &Evidence<'_>) -> Claim {
    let c = e.c;
    let charge = &c.charge;
    let rule = e.rule.clone();
    let amount = dec(charge.amount);
    let trace = &charge.trace;
    let mut v = BTreeMap::new();
    v.insert("amount".to_owned(), amount);
    v.insert("records".to_owned(), trace.usage.len().to_string());
    let measure = charge.quantity.as_ref().map(|q| q.measure);
    let mut parts = vec![if trace.usage.len() == 1 {
        "1 Vorgang".to_owned()
    } else {
        format!("{} Vorgänge", trace.usage.len())
    }];
    let show = |q: u64| measure.map_or_else(|| q.to_string(), |m| human(q, m));
    if let Some(raw) = trace.units_raw {
        v.insert("measured".into(), raw.to_string());
        parts.push(format!("gemessen {}", show(raw)));
    }
    if let Some(rounded) = trace.units_rounded
        && Some(rounded) != trace.units_raw
    {
        v.insert("rounded".into(), rounded.to_string());
        parts.push(format!("gerundet {}", show(rounded)));
    }
    if let Some(a) = &trace.allowance
        && a.units > 0
    {
        v.insert("allowance".into(), a.item.clone());
        v.insert("drawn".into(), a.units.to_string());
        parts.push(format!("davon {} aus dem Inklusivvolumen", show(a.units)));
    }
    if let Some(q) = &charge.quantity {
        v.insert("billable".into(), q.units.to_string());
        parts.push(format!("berechnet {}", show(q.units)));
    }
    if let Some(t) = trace.tier {
        v.insert("tier".into(), (t + 1).to_string());
        parts.push(format!("Stufe {}", t + 1));
    }
    Claim {
        kind: ClaimKind::Usage,
        text: format!(
            "„{}“: {}; zusammen {} laut Preisbuch {}.",
            charge.label,
            parts.join(", "),
            eur(charge.amount),
            c.book_version
        ),
        values: v,
        cites: [
            rule,
            Cite::Usage {
                records: trace.usage.clone(),
            },
        ]
        .into(),
    }
}

/// Why a position changed between two consecutive bills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The previous month was a discount's last month.
    DiscountEnded,
    /// One of the two months is prorated by a contract date.
    Prorated,
    /// Usage differs.
    UsageChanged,
    /// The current bill corrects the previous month.
    Corrected,
    /// The tariff priced the item differently.
    PriceChanged,
    /// A one-off charge appears on one side.
    OneOff,
    /// No rule explains the change, or a side is unconfirmed.
    Open,
}

impl Cause {
    /// The cause in one German sentence.
    #[must_use]
    pub fn german(self) -> &'static str {
        match self {
            Self::DiscountEnded => "Der Rabatt ist nach seinem letzten Monat ausgelaufen.",
            Self::Prorated => "Ein Monat ist wegen eines Vertragsdatums nur anteilig berechnet.",
            Self::UsageChanged => "Die Nutzung hat sich geändert.",
            Self::Corrected => "Der Vormonat wurde neu berechnet und korrigiert.",
            Self::PriceChanged => "Der Tarif berechnet die Position anders.",
            Self::OneOff => "Eine einmalige Position ist hinzugekommen oder entfallen.",
            Self::Open => "Die Ursache ist offen und braucht eine manuelle Prüfung.",
        }
    }
}

/// The cause of a changed position from the briefings of its lines on both bills.
///
/// Every briefing must be confirmed; otherwise the cause is [`Cause::Open`].
#[must_use]
pub fn cause(previous: &[&Briefing], current: &[&Briefing]) -> Cause {
    if previous
        .iter()
        .chain(current)
        .any(|b| b.verdict != Verdict::Confirmed)
    {
        return Cause::Open;
    }
    let has =
        |side: &[&Briefing], kind| side.iter().any(|b| b.claims.iter().any(|c| c.kind == kind));
    let both = [previous, current];
    if has(current, ClaimKind::Correction) {
        Cause::Corrected
    } else if has(previous, ClaimKind::LastDiscountMonth) && current.is_empty() {
        Cause::DiscountEnded
    } else if both.iter().any(|s| has(s, ClaimKind::Proration)) {
        Cause::Prorated
    } else if both.iter().any(|s| has(s, ClaimKind::Usage)) {
        Cause::UsageChanged
    } else if both.iter().any(|s| has(s, ClaimKind::OneOff)) {
        Cause::OneOff
    } else if both.iter().all(|s| has(s, ClaimKind::Price)) {
        Cause::PriceChanged
    } else {
        Cause::Open
    }
}

/// A hand-written case: a bill replay, a line and the briefing a careful colleague gives.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// The replay format, `telco.bill-replay.v1`.
    pub format: crate::replay::Format,
    /// The bill number.
    pub number: String,
    /// The sealing date.
    #[serde(with = "crate::period::date_str")]
    pub sealed_on: Date,
    /// The rating facts.
    pub facts: RatingFacts,
    /// The sealed composition.
    pub expected: Value,
    /// What the case is about, in one sentence.
    #[serde(default)]
    pub about: String,
    /// The line, from 1.
    pub line: usize,
    /// The expected briefing.
    pub briefing: Expected,
}

/// The expected part of a briefing: verdict and claims without their texts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    /// The verdict.
    pub verdict: Verdict,
    /// The claims, in order.
    #[serde(default)]
    pub claims: Vec<ExpectedClaim>,
}

/// An expected claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedClaim {
    /// The kind.
    pub kind: ClaimKind,
    /// Every stated value.
    pub values: BTreeMap<String, String>,
    /// Every citation.
    pub cites: BTreeSet<Cite>,
}

impl From<&Briefing> for Expected {
    fn from(b: &Briefing) -> Self {
        Self {
            verdict: b.verdict.clone(),
            claims: b
                .claims
                .iter()
                .map(|c| ExpectedClaim {
                    kind: c.kind,
                    values: c.values.clone(),
                    cites: c.cites.clone(),
                })
                .collect(),
        }
    }
}

impl Case {
    /// Explains the case's bill with `books`.
    #[must_use]
    pub fn explain(&self, books: &Books<'_>) -> Explanation {
        explain(&self.number, &self.expected, Some(&self.facts), books)
    }
}

/// Why a briefing fails its case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
pub enum Fail {
    /// The bill has no such line.
    NoLine,
    /// The verdict differs.
    Verdict,
    /// An expected claim is absent or out of order.
    MissingClaim {
        /// Position in the expected claims, from 1.
        at: usize,
        /// Its kind.
        kind: ClaimKind,
    },
    /// The briefing states a claim the case does not.
    InventedClaim {
        /// Position, from 1.
        at: usize,
        /// Its kind.
        kind: ClaimKind,
    },
    /// A stated value differs.
    Value {
        /// Claim position, from 1.
        at: usize,
        /// The value's name.
        name: String,
    },
    /// An expected citation is absent.
    MissingEvidence {
        /// Claim position, from 1.
        at: usize,
    },
    /// The briefing cites evidence the case does not.
    InventedEvidence {
        /// Claim position, from 1.
        at: usize,
    },
}

/// Grades `actual` against the expected briefing; the first difference fails.
///
/// # Errors
/// The first [`Fail`].
pub fn grade(expected: &Expected, actual: Option<&Briefing>) -> Result<(), Fail> {
    let actual = actual.ok_or(Fail::NoLine)?;
    if actual.verdict != expected.verdict {
        return Err(Fail::Verdict);
    }
    for (i, want) in expected.claims.iter().enumerate() {
        let at = i + 1;
        let got =
            actual
                .claims
                .get(i)
                .filter(|c| c.kind == want.kind)
                .ok_or(Fail::MissingClaim {
                    at,
                    kind: want.kind,
                })?;
        let names: BTreeSet<&String> = want.values.keys().chain(got.values.keys()).collect();
        if let Some(name) = names
            .into_iter()
            .find(|n| want.values.get(*n) != got.values.get(*n))
        {
            return Err(Fail::Value {
                at,
                name: name.clone(),
            });
        }
        if !want.cites.is_subset(&got.cites) {
            return Err(Fail::MissingEvidence { at });
        }
        if !got.cites.is_subset(&want.cites) {
            return Err(Fail::InventedEvidence { at });
        }
    }
    if let Some((i, extra)) = actual.claims.iter().enumerate().nth(expected.claims.len()) {
        return Err(Fail::InventedClaim {
            at: i + 1,
            kind: extra.kind,
        });
    }
    Ok(())
}

impl Fail {
    /// The failure in one German sentence.
    #[must_use]
    pub fn german(&self) -> String {
        match self {
            Self::NoLine => "Die Rechnung hat diese Zeile nicht.".into(),
            Self::Verdict => "Falsches Urteil.".into(),
            Self::MissingClaim { at, kind } => format!("Aussage {at} ({kind:?}) fehlt."),
            Self::InventedClaim { at, kind } => format!("Aussage {at} ({kind:?}) ist erfunden."),
            Self::Value { at, name } => format!("Aussage {at}: Wert „{name}“ stimmt nicht."),
            Self::MissingEvidence { at } => format!("Aussage {at}: Beleg fehlt."),
            Self::InventedEvidence { at } => format!("Aussage {at}: Beleg ist erfunden."),
        }
    }
}

/// Checks a reworded briefing: every number in `draft` must occur in `briefing`.
///
/// Numbers are maximal runs of digits joined by `.`, `,`, `:`, `/` or `-` (amounts, dates,
/// counts, versions). They are compared with the briefing's own values and texts, its line
/// number, amount and dates, in both ISO and German form.
///
/// # Errors
/// The first number the briefing does not contain.
pub fn check_draft(briefing: &Briefing, draft: &str) -> Result<(), String> {
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    let mut add = |text: &str| allowed.extend(numbers(text));
    add(&briefing.line.to_string());
    add(&briefing.amount);
    add(&briefing.label);
    add(&briefing.from);
    add(&briefing.to);
    if let Ok(amount) = briefing.amount.parse::<rust_decimal::Decimal>() {
        add(&eur(amount));
    }
    for d in [&briefing.from, &briefing.to] {
        if let Ok(date) = crate::period::parse_date(d) {
            add(&german(date));
        }
    }
    for claim in &briefing.claims {
        add(&claim.text);
        for v in claim.values.values() {
            add(v);
        }
    }
    numbers(draft)
        .into_iter()
        .find(|n| !allowed.contains(n))
        .map_or(Ok(()), Err)
}

fn numbers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let joins = matches!(ch, '.' | ',' | ':' | '/' | '-')
            && !current.is_empty()
            && chars.peek().is_some_and(char::is_ascii_digit);
        if ch.is_ascii_digit() || joins {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn briefing() -> Briefing {
        Briefing {
            line: 1,
            item: "base".into(),
            kind: "recurring".into(),
            label: "Glasfaser 1000".into(),
            amount: "43.54".into(),
            from: "2026-10-05".into(),
            to: "2026-10-31".into(),
            verdict: Verdict::Confirmed,
            claims: vec![Claim {
                kind: ClaimKind::Proration,
                values: values([("active", "27".into()), ("of", "31".into())]),
                cites: BTreeSet::new(),
                text: "Anteilig für 27 von 31 Tagen (05.10.2026–31.10.2026).".into(),
            }],
        }
    }

    #[test]
    fn numbers_keep_amounts_and_dates_whole() {
        assert_eq!(
            numbers("Am 05.10.2026 kostet es 43,54 €, Tarif 2026-11. Ende."),
            ["05.10.2026", "43,54", "2026-11"]
        );
    }

    #[test]
    fn a_draft_may_only_repeat_the_briefing() {
        let b = briefing();
        assert_eq!(
            check_draft(&b, "Sie zahlen 43,54 € für 27 von 31 Tagen ab 05.10.2026."),
            Ok(())
        );
        assert_eq!(
            check_draft(&b, "Sie zahlen 43,54 € für 28 von 31 Tagen."),
            Err("28".into())
        );
        assert_eq!(
            check_draft(&b, "Erstattet werden 5,00 €."),
            Err("5,00".into())
        );
    }

    #[test]
    fn grading_needs_the_verdict_every_claim_and_every_citation() {
        let mut b = briefing();
        let rule = Cite::Rule {
            book: "b@1".into(),
            fingerprint: "sha256:x".into(),
            rule: "plan.p.recurring.base".into(),
        };
        b.claims[0].cites.insert(rule.clone());
        let expected = Expected::from(&b);
        assert_eq!(grade(&expected, Some(&b)), Ok(()));
        assert_eq!(grade(&expected, None), Err(Fail::NoLine));
        let mut empty = b.clone();
        empty.claims.clear();
        assert!(matches!(
            grade(&expected, Some(&empty)),
            Err(Fail::MissingClaim { .. })
        ));
        let mut bare = b.clone();
        bare.claims[0].cites.clear();
        assert_eq!(
            grade(&expected, Some(&bare)),
            Err(Fail::MissingEvidence { at: 1 })
        );
        let mut wrong = b.clone();
        wrong.claims[0].values.insert("active".into(), "28".into());
        assert!(matches!(
            grade(&expected, Some(&wrong)),
            Err(Fail::Value { .. })
        ));
        let mut extra = b.clone();
        extra.claims.push(b.claims[0].clone());
        assert!(matches!(
            grade(&expected, Some(&extra)),
            Err(Fail::InventedClaim { at: 2, .. })
        ));
        let mut unknown = b;
        unknown.verdict = Verdict::Unknown {
            missing: Missing::Recomputation,
        };
        assert_eq!(grade(&expected, Some(&unknown)), Err(Fail::Verdict));
    }

    fn first_month() -> Case {
        serde_json::from_str(include_str!(
            "../../../samples/explain/first-month-base.json"
        ))
        .unwrap()
    }

    #[test]
    fn an_expired_record_leaves_every_line_unknown() {
        let case = first_month();
        let none = |_: &str| None;
        let e = explain("R-1", &case.expected, None, &none);
        assert_eq!(e.lines.len(), 5);
        assert!(e.lines.iter().all(|l| l.claims.is_empty()
            && l.verdict
                == Verdict::Unknown {
                    missing: Missing::Record
                }));
    }

    #[test]
    fn a_proration_no_contract_date_explains_is_unknown() {
        let mut case = first_month();
        let charge: BillCharge =
            serde_json::from_value(case.expected["charges"][0].clone()).unwrap();
        case.facts.subscriptions[0].active_from =
            time::Date::from_calendar_date(2026, time::Month::October, 4).ok();
        assert_eq!(
            charge_claims(&charge, &case.facts),
            Err(Missing::ContractDate)
        );
    }

    #[test]
    fn an_unconfirmed_side_leaves_the_cause_open() {
        let b = briefing();
        let mut u = b.clone();
        u.verdict = Verdict::Unknown {
            missing: Missing::Record,
        };
        assert_eq!(cause(&[&b], &[&b]), Cause::Prorated);
        assert_eq!(cause(&[&u], &[&b]), Cause::Open);
    }
}

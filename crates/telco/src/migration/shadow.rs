//! Match unambiguous legacy lines to the live engine's charges and keep all differences.
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use telco_core::bill::{BillInput, Composed, compose};
use telco_core::{Period, PriceBook, Prices, money};

use super::package::{Invoice, LegacyLine, Package};

#[derive(Serialize)]
pub(super) struct Comparison<'a> {
    account: &'a str,
    period: Period,
    invoice: Option<&'a str>,
    legacy: Option<Totals>,
    calculated: Totals,
    #[serde(with = "money::opt_cents")]
    delta: Option<Decimal>,
    #[serde(with = "money::opt_cents")]
    residual: Option<Decimal>,
    lines: Vec<Difference>,
}

#[derive(Serialize)]
struct Totals {
    #[serde(with = "money::cents")]
    net: Decimal,
    #[serde(with = "money::cents")]
    vat: Decimal,
    #[serde(with = "money::cents")]
    gross: Decimal,
}

#[derive(Serialize)]
struct Difference {
    key: String,
    status: &'static str,
    item: Option<String>,
    #[serde(with = "money::dec_str")]
    rate: Decimal,
    charge_id: Option<String>,
    #[serde(with = "money::opt_cents")]
    legacy: Option<Decimal>,
    #[serde(with = "money::opt_cents")]
    calculated: Option<Decimal>,
    #[serde(with = "money::cents")]
    delta: Decimal,
    evidence: Vec<String>,
}

struct RatedLine<'a> {
    id: &'a str,
    gross: Decimal,
    rule: &'a str,
    item: &'a str,
    rate: Decimal,
}

type Group<'a> = (&'a str, Decimal);

/// For net prices the engine rounds VAT once per rate. Allocate it to lines by the
/// change in rounded cumulative VAT, in the engine's canonical line order.
fn rated_lines(bill: &Composed) -> BTreeMap<Group<'_>, Vec<RatedLine<'_>>> {
    let mut result: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut net_by_rate: BTreeMap<Decimal, Decimal> = BTreeMap::new();
    let rules: BTreeMap<_, _> = bill
        .charges
        .iter()
        .map(|c| (c.charge.id.as_str(), c.charge.trace.rule.as_str()))
        .collect();
    for line in &bill.totals.lines {
        let id = line.charges[0].as_str();
        let mut gross = line.amount;
        if bill.prices == Prices::Net {
            let sum = net_by_rate.entry(line.rate).or_default();
            // The engine took the same VAT on the rate's whole sum, so a prefix is in range.
            let tax = |net: Decimal| {
                money::vat_on_net(net, line.rate).expect("the composed bill's VAT is in range")
            };
            let old = tax(*sum);
            *sum += line.amount;
            gross += tax(*sum) - old;
        }
        result
            .entry((line.item.as_str(), line.rate))
            .or_default()
            .push(RatedLine {
                id,
                gross,
                rule: rules[id],
                item: &line.item,
                rate: line.rate,
            });
    }
    result
}

fn difference(
    status: &'static str,
    key: String,
    old: Option<&LegacyLine>,
    new: Option<&RatedLine<'_>>,
) -> Difference {
    Difference {
        key,
        status,
        item: new
            .map(|l| l.item.to_owned())
            .or_else(|| old.and_then(|l| l.item.clone())),
        rate: new.map_or_else(|| old.map_or(Decimal::ZERO, |l| l.rate), |l| l.rate),
        charge_id: new.map(|l| l.id.to_owned()),
        legacy: old.map(|l| l.gross),
        calculated: new.map(|l| l.gross),
        delta: new.map_or(Decimal::ZERO, |l| l.gross) - old.map_or(Decimal::ZERO, |l| l.gross),
        evidence: new.iter().map(|l| l.rule.to_owned()).collect(),
    }
}

fn match_group(old: Vec<&LegacyLine>, rated: Vec<RatedLine<'_>>, lines: &mut Vec<Difference>) {
    let mut remaining: BTreeMap<_, _> = rated.into_iter().map(|l| (l.id, l)).collect();
    let mut implicit = Vec::new();
    for line in old {
        if let Some(target) = &line.charge_id {
            let new = remaining.remove(target.as_str());
            let status = if new.is_some() { "matched" } else { "unmapped" };
            lines.push(difference(
                status,
                format!("legacy/{}", line.id),
                Some(line),
                new.as_ref(),
            ));
        } else {
            implicit.push(line);
        }
    }
    if let ([old], 1) = (implicit.as_slice(), remaining.len()) {
        let (_, new) = remaining.pop_first().expect("one remaining charge");
        lines.push(difference(
            "matched",
            format!("legacy/{}", old.id),
            Some(*old),
            Some(&new),
        ));
        return;
    }
    for line in implicit {
        let status = if remaining.is_empty() {
            "removed"
        } else {
            "unmapped"
        };
        lines.push(difference(
            status,
            format!("legacy/{}", line.id),
            Some(line),
            None,
        ));
    }
    for new in remaining.values() {
        lines.push(difference(
            "added",
            format!("telco/{}", new.id),
            None,
            Some(new),
        ));
    }
}

fn invoice<'a>(account: &'a str, bill: &Composed, old: Option<&'a Invoice>) -> Comparison<'a> {
    let mut rated = rated_lines(bill);
    let mut groups: BTreeMap<Group<'_>, Vec<&LegacyLine>> = BTreeMap::new();
    let mut lines = Vec::new();
    for line in old.into_iter().flat_map(|invoice| &invoice.lines) {
        if let Some(item) = &line.item {
            groups.entry((item, line.rate)).or_default().push(line);
        } else {
            lines.push(difference(
                "unmapped",
                format!("legacy/{}", line.id),
                Some(line),
                None,
            ));
        }
    }
    for (key, group) in groups {
        match_group(group, rated.remove(&key).unwrap_or_default(), &mut lines);
    }
    for group in rated.into_values() {
        match_group(Vec::new(), group, &mut lines);
    }
    lines.sort_by(|a, b| b.delta.abs().cmp(&a.delta.abs()).then(a.key.cmp(&b.key)));
    let delta = old.map(|o| bill.totals.gross - o.gross);
    let residual = delta.map(|d| d - lines.iter().map(|l| l.delta).sum::<Decimal>());
    Comparison {
        account,
        period: bill.period,
        invoice: old.map(|o| o.id.as_str()),
        legacy: old.map(|o| Totals {
            net: o.net,
            vat: o.vat,
            gross: o.gross,
        }),
        calculated: Totals {
            net: bill.totals.net,
            vat: bill.totals.vat,
            gross: bill.totals.gross,
        },
        delta,
        residual,
        lines,
    }
}

pub(super) fn compare<'a>(
    package: &'a Package,
    books: &BTreeMap<String, PriceBook>,
) -> Result<Vec<Comparison<'a>>, Value> {
    let contracts: BTreeMap<_, _> = package
        .contracts
        .iter()
        .map(|c| (&c.id, c.account.as_str()))
        .collect();
    let mut subscriptions: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut owners = BTreeMap::new();
    for sub in &package.subscriptions {
        let account = contracts[&sub.contract];
        owners.insert(&sub.input.id, account);
        subscriptions
            .entry(account)
            .or_default()
            .push(sub.input.clone());
    }
    let mut usage: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for record in &package.usage {
        usage
            .entry((
                owners[&record.subscription],
                Period::containing(record.record.date),
            ))
            .or_default()
            .push(record.clone());
    }
    let mut prior: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for charge in &package.prior_charges {
        prior
            .entry((owners[&charge.subscription], charge.month))
            .or_default()
            .push(charge.clone());
    }
    let invoices: BTreeMap<_, _> = package
        .invoices
        .iter()
        .map(|i| ((i.account.as_str(), i.period), i))
        .collect();
    let mut comparisons = Vec::new();
    let mut budget = super::Budget::new(std::io::sink());
    for account in &package.accounts {
        for &period in &package.periods {
            let key = (account.id.as_str(), period.previous());
            let input = BillInput {
                period,
                subscriptions: subscriptions
                    .get(account.id.as_str())
                    .map_or(&[], Vec::as_slice),
                usage: usage.get(&key).map_or(&[], Vec::as_slice),
                billed_previous: prior.get(&key).map_or(&[], Vec::as_slice),
            };
            let bill = compose(&|name| books.get(name), &input).map_err(|err| {
                json!({"code":err.code, "message":"Abrechnungszeitraum konnte nicht berechnet werden.",
                    "account":account.id, "period":period})
            })?;
            let comparison = invoice(
                &account.id,
                &bill,
                invoices.get(&(account.id.as_str(), period)).copied(),
            );
            serde_json::to_writer_pretty(&mut budget, &comparison)
                .map_err(|_| super::report_limit())?;
            comparisons.push(comparison);
        }
    }
    comparisons.sort_by(|a, b| {
        match (a.delta, b.delta) {
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (a, b) => b.map(|x| x.abs()).cmp(&a.map(|x| x.abs())),
        }
        .then_with(|| (a.account, a.period).cmp(&(b.account, b.period)))
    });
    Ok(comparisons)
}

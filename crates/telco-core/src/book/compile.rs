//! Compiling book files into a validated [`PriceBook`].

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;

use super::format::{FileDto, HeaderDto, PlanDto, TestDto};
use super::hash::content_hash;
use super::model::{
    Allowance, Discount, DiscountScope, DiscountValue, Eu, OneOff, Plan, PriceBook, Prices,
    Recurring, TaxRate, TaxSchedule, Tier, UsageCharge, UsageKind,
};
use crate::golden::{ExpectedLine, ExpectedTotals, GoldenTest};
use crate::money::parse_amount;
use crate::period::parse_date;
use crate::rate::{Subscription, UsageRecord};
use crate::refusal::{Refusal, codes};
use crate::rules;
use crate::units::{Measure, UnitRounding, parse_quantity};

/// Size limits a book must stay within, checked before anything is allocated for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most files in a book.
    pub files: usize,
    /// Most bytes in one file.
    pub file_bytes: usize,
    /// Most plans in a book.
    pub plans: usize,
    /// Most tiers in one usage charge.
    pub tiers: usize,
    /// Most golden tests in a book.
    pub tests: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            files: 256,
            file_bytes: 1 << 20,
            plans: 1_000,
            tiers: 64,
            tests: 10_000,
        }
    }
}

/// Compiles a book from its files: `(path relative to the book root, bytes)`.
///
/// `book.toml` must be among them. File order does not matter.
///
/// ```
/// let book = telco_core::compile(&[(
///     "book.toml".to_owned(),
///     br#"
/// [book]
/// id = "demo"
/// version = "1"
/// prices = "gross"
/// currency = "EUR"
///
/// [tax.standard]
/// rates = [{ from = "2021-01-01", percent = "19" }]
///
/// [plan.basic]
/// name = "Basic"
/// tax = "standard"
/// recurring.base = { label = "Grundpreis", amount = "9.99" }
/// "#
///     .to_vec(),
/// )])?;
/// assert!(book.hash().starts_with("sha256:"));
/// # Ok::<(), telco_core::Refusal>(())
/// ```
pub fn compile(files: &[(String, Vec<u8>)]) -> Result<PriceBook, Refusal> {
    compile_with_limits(files, Limits::default())
}

/// [`compile`] with explicit [`Limits`].
pub fn compile_with_limits(
    files: &[(String, Vec<u8>)],
    limits: Limits,
) -> Result<PriceBook, Refusal> {
    if files.len() > limits.files {
        return Err(Refusal::new(
            codes::BOOK_LIMIT,
            format!("{} files exceed the limit of {}", files.len(), limits.files),
        ));
    }
    let mut ordered: Vec<&(String, Vec<u8>)> = files.iter().collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0));

    let mut header: Option<(HeaderDto, String)> = None;
    let mut acc = Accumulated::default();
    for (path, bytes) in ordered {
        if bytes.len() > limits.file_bytes {
            return Err(Refusal::new(
                codes::BOOK_LIMIT,
                format!(
                    "{} bytes exceed the limit of {}",
                    bytes.len(),
                    limits.file_bytes
                ),
            )
            .at(path.clone()));
        }
        let text = std::str::from_utf8(bytes).map_err(|e| {
            Refusal::new(codes::BOOK_PARSE, format!("not UTF-8: {e}")).at(path.clone())
        })?;
        let mut file: FileDto = toml::from_str(text).map_err(|e| toml_refusal(path, text, &e))?;
        if let Some(h) = file.book.take() {
            if path != "book.toml" {
                return Err(Refusal::new(
                    codes::BOOK_INVALID_VALUE,
                    "the [book] header belongs in book.toml",
                )
                .at(path.clone()));
            }
            header = Some((h, path.clone()));
        }
        acc.merge(path, file)?;
    }
    let (header, _) = header.ok_or_else(|| {
        Refusal::new(
            codes::BOOK_MISSING,
            "book.toml with a [book] header is missing",
        )
        .fix("add book.toml with [book] id, version, prices and currency")
    })?;
    if acc.plans.len() > limits.plans {
        return Err(Refusal::new(
            codes::BOOK_LIMIT,
            format!(
                "{} plans exceed the limit of {}",
                acc.plans.len(),
                limits.plans
            ),
        ));
    }
    if acc.tests.len() > limits.tests {
        return Err(Refusal::new(
            codes::BOOK_LIMIT,
            format!(
                "{} tests exceed the limit of {}",
                acc.tests.len(),
                limits.tests
            ),
        ));
    }
    build(header, acc, limits)
}

#[derive(Default)]
struct Accumulated {
    taxes: BTreeMap<String, (String, super::format::TaxDto)>,
    kinds: BTreeMap<String, (String, super::format::KindDto)>,
    plans: BTreeMap<String, (String, PlanDto)>,
    tests: BTreeMap<String, (String, TestDto)>,
}

impl Accumulated {
    fn merge(&mut self, path: &str, file: FileDto) -> Result<(), Refusal> {
        insert_all(&mut self.taxes, path, "tax", file.tax)?;
        insert_all(&mut self.kinds, path, "kind", file.kind)?;
        insert_all(&mut self.plans, path, "plan", file.plan)?;
        insert_all(&mut self.tests, path, "test", file.test)?;
        Ok(())
    }
}

fn insert_all<T>(
    into: &mut BTreeMap<String, (String, T)>,
    path: &str,
    what: &str,
    items: BTreeMap<String, T>,
) -> Result<(), Refusal> {
    for (id, item) in items {
        if let Some((first, _)) = into.get(&id) {
            return Err(Refusal::new(
                codes::BOOK_DUPLICATE,
                format!("{what} „{id}“ is defined twice"),
            )
            .at(format!("{path} and {first}"))
            .fix(format!("keep one definition of {what}.{id}, or rename one")));
        }
        into.insert(id, (path.to_owned(), item));
    }
    Ok(())
}

fn toml_refusal(path: &str, text: &str, e: &toml::de::Error) -> Refusal {
    let at = match e.span() {
        Some(span) => {
            let (line, col) = line_col(text, span.start);
            format!("{path}:{line}:{col}")
        }
        None => path.to_owned(),
    };
    let msg = e.message().trim().to_owned();
    if let Some(rest) = msg.strip_prefix("unknown field `") {
        let unknown = rest.split('`').next().unwrap_or_default().to_owned();
        let expected: Vec<String> = rest
            .split("expected ")
            .nth(1)
            .unwrap_or_default()
            .split('`')
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .map(|(_, s)| s.to_owned())
            .collect();
        let mut r =
            Refusal::new(codes::BOOK_UNKNOWN_KEY, format!("unknown key „{unknown}“")).at(at);
        if let Some(best) = nearest(&unknown, &expected) {
            r = r.fix(format!("did you mean „{best}“?"));
        } else if !expected.is_empty() {
            r = r.fix(format!("valid keys: {}", expected.join(", ")));
        }
        return r;
    }
    if msg.starts_with("missing field") {
        return Refusal::new(codes::BOOK_MISSING, msg).at(at);
    }
    if msg.starts_with("unknown variant") || msg.starts_with("invalid type") {
        return Refusal::new(codes::BOOK_INVALID_VALUE, msg).at(at);
    }
    Refusal::new(codes::BOOK_PARSE, msg).at(at)
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn nearest<'a>(word: &str, candidates: &'a [String]) -> Option<&'a str> {
    candidates
        .iter()
        .map(|c| (levenshtein(word, c), c))
        .filter(|(d, c)| *d <= 2.max(c.len() / 3))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c.as_str())
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn invalid(at: impl Into<String>, msg: impl Into<String>) -> Refusal {
    Refusal::new(codes::BOOK_INVALID_VALUE, msg).at(at)
}

fn reference(at: impl Into<String>, msg: impl Into<String>) -> Refusal {
    Refusal::new(codes::BOOK_REFERENCE, msg)
        .at(at)
        .fix("define it in the book, or correct the name to one that is defined")
}

fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn amount(at: &str, s: &str) -> Result<Decimal, Refusal> {
    parse_amount(s).map_err(|m| {
        if m.contains("10¹²") {
            Refusal::new(codes::BOOK_LIMIT, m).at(at.to_owned())
        } else {
            invalid(at, m)
        }
    })
}

fn non_negative(at: &str, s: &str) -> Result<Decimal, Refusal> {
    let d = amount(at, s)?;
    if d.is_sign_negative() && !d.is_zero() {
        return Err(Refusal::new(
            codes::BOOK_NEGATIVE_PRICE,
            format!("„{s}“ is negative; only discounts may be negative"),
        )
        .at(at.to_owned())
        .fix("express a reduction as a [plan.<id>.discount.<id>]"));
    }
    Ok(d)
}

#[allow(clippy::too_many_lines)]
fn build(header: HeaderDto, acc: Accumulated, limits: Limits) -> Result<PriceBook, Refusal> {
    if !is_id(&header.id) {
        return Err(invalid(
            "book.toml: book.id",
            format!("„{}“ is not an id (a–z, 0–9, -)", header.id),
        ));
    }
    if header.version.trim().is_empty() {
        return Err(invalid("book.toml: book.version", "the version is empty"));
    }
    if header.currency != "EUR" {
        return Err(invalid(
            "book.toml: book.currency",
            format!("currency „{}“ is not supported; only EUR", header.currency),
        ));
    }

    let mut taxes = BTreeMap::new();
    for (id, (path, dto)) in acc.taxes {
        let at = format!("{path}: tax.{id}");
        if dto.rates.is_empty() {
            return Err(Refusal::new(codes::BOOK_MISSING, "a tax schedule without rates").at(at));
        }
        let mut rates = Vec::new();
        for r in dto.rates {
            let from = parse_date(&r.from).map_err(|e| invalid(&at, e.message))?;
            let percent = non_negative(&at, &r.percent)?;
            if percent > Decimal::ONE_HUNDRED {
                return Err(invalid(&at, format!("{percent} % is above 100 %")));
            }
            rates.push(TaxRate { from, percent });
        }
        rates.sort_by_key(|r| r.from);
        if rates.windows(2).any(|w| w[0].from == w[1].from) {
            return Err(
                Refusal::new(codes::BOOK_DUPLICATE, "two rates from the same date")
                    .at(at)
                    .fix("keep one rate per `from` date"),
            );
        }
        taxes.insert(id, TaxSchedule { rates });
    }

    let mut kinds = BTreeMap::new();
    for (id, (path, dto)) in acc.kinds {
        let at = format!("{path}: kind.{id}");
        if !is_id(&id) {
            return Err(invalid(&at, format!("„{id}“ is not an id (a–z, 0–9, -)")));
        }
        match (dto.eu, dto.measure) {
            (Some(Eu::Call), Measure::Seconds) | (Some(Eu::Sms), Measure::Count) | (None, _) => {}
            (Some(_), m) => {
                return Err(invalid(
                    &at,
                    format!("eu = call needs seconds and eu = sms needs count, not {m:?}"),
                ));
            }
        }
        kinds.insert(
            id,
            UsageKind {
                label: dto.label,
                measure: dto.measure,
                eu: dto.eu,
            },
        );
    }

    let mut plans = BTreeMap::new();
    for (id, (path, dto)) in acc.plans {
        let plan = build_plan(&id, &path, dto, &taxes, &kinds, limits)?;
        plans.insert(id, plan);
    }

    let mut book = PriceBook {
        id: header.id,
        version: header.version,
        prices: header.prices,
        currency: header.currency,
        taxes,
        kinds,
        plans,
        tests: Vec::new(),
        hash: String::new(),
    };
    check_eu_cap(&book)?;
    book.hash = content_hash(&book);

    let mut tests = Vec::new();
    for (name, (path, dto)) in acc.tests {
        tests.push(build_test(&name, &path, dto, &book)?);
    }
    book.tests = tests;
    Ok(book)
}

#[allow(clippy::too_many_lines)]
fn build_plan(
    id: &str,
    path: &str,
    dto: PlanDto,
    taxes: &BTreeMap<String, TaxSchedule>,
    kinds: &BTreeMap<String, UsageKind>,
    limits: Limits,
) -> Result<Plan, Refusal> {
    let at = format!("{path}: plan.{id}");
    if !is_id(id) {
        return Err(invalid(&at, format!("„{id}“ is not an id (a–z, 0–9, -)")));
    }
    if !taxes.contains_key(&dto.tax) {
        return Err(reference(
            format!("{at}.tax"),
            format!("tax schedule „{}“ is not defined", dto.tax),
        ));
    }
    let kind = |k: &str, where_: &str| -> Result<&UsageKind, Refusal> {
        kinds.get(k).ok_or_else(|| {
            reference(
                where_.to_owned(),
                format!("usage kind „{k}“ is not defined"),
            )
        })
    };

    let mut included = BTreeSet::new();
    for k in dto.included {
        kind(&k, &format!("{at}.included"))?;
        included.insert(k);
    }

    let mut recurring = BTreeMap::new();
    for (item, r) in dto.recurring {
        let a = format!("{at}.recurring.{item}");
        recurring.insert(
            item,
            Recurring {
                label: r.label,
                amount: non_negative(&a, &r.amount)?,
            },
        );
    }

    let mut one_off = BTreeMap::new();
    for (item, o) in dto.one_off {
        let a = format!("{at}.one-off.{item}");
        one_off.insert(
            item,
            OneOff {
                label: o.label,
                amount: non_negative(&a, &o.amount)?,
                on: o.on,
            },
        );
    }

    let mut usage = BTreeMap::new();
    let mut priced: BTreeMap<String, String> = BTreeMap::new();
    for (item, u) in dto.usage {
        let a = format!("{at}.usage.{item}");
        let ks: BTreeSet<String> = u
            .kinds
            .unwrap_or_else(|| vec![item.clone()])
            .into_iter()
            .collect();
        let measure = common_measure(&ks, &a, &kind)?;
        for k in &ks {
            if included.contains(k) {
                return Err(invalid(
                    &a,
                    format!("kind „{k}“ is both included and priced"),
                ));
            }
            if let Some(other) = priced.insert(k.clone(), item.clone()) {
                return Err(Refusal::new(
                    codes::BOOK_DUPLICATE,
                    format!("kind „{k}“ is priced by both „{other}“ and „{item}“"),
                )
                .at(a.clone())
                .fix("price each kind in exactly one usage charge of the plan"));
            }
        }
        let per = parse_quantity(&u.per, measure).map_err(|m| invalid(format!("{a}.per"), m))?;
        if per == 0 {
            return Err(invalid(format!("{a}.per"), "a price per zero units"));
        }
        let round =
            UnitRounding::parse(&u.round, measure).map_err(|m| invalid(format!("{a}.round"), m))?;
        let tiers = match (u.price, u.tiers.is_empty()) {
            (Some(p), true) => vec![Tier {
                up_to: None,
                price: non_negative(&format!("{a}.price"), &p)?,
            }],
            (None, false) => {
                if u.tiers.len() > limits.tiers {
                    return Err(Refusal::new(
                        codes::BOOK_LIMIT,
                        format!(
                            "{} tiers exceed the limit of {}",
                            u.tiers.len(),
                            limits.tiers
                        ),
                    )
                    .at(a));
                }
                let mut tiers = Vec::new();
                let last = u.tiers.len() - 1;
                let mut bound = 0;
                for (i, t) in u.tiers.into_iter().enumerate() {
                    let ta = format!("{a}.tiers[{i}]");
                    let up_to = match (t.up_to, i == last) {
                        (None, true) => None,
                        (Some(q), false) => {
                            let q = parse_quantity(&q, measure).map_err(|m| invalid(&ta, m))?;
                            if q <= bound {
                                return Err(invalid(&ta, "tier bounds must strictly increase"));
                            }
                            bound = q;
                            Some(q)
                        }
                        (Some(_), true) => {
                            return Err(invalid(&ta, "the last tier is open-ended: drop up_to"));
                        }
                        (None, false) => {
                            return Err(invalid(&ta, "only the last tier may omit up_to"));
                        }
                    };
                    tiers.push(Tier {
                        up_to,
                        price: non_negative(&ta, &t.price)?,
                    });
                }
                tiers
            }
            (Some(_), false) => return Err(invalid(&a, "give either price or tiers, not both")),
            (None, true) => {
                return Err(Refusal::new(
                    codes::BOOK_MISSING,
                    "a usage charge needs a price or tiers",
                )
                .at(a));
            }
        };
        usage.insert(
            item,
            UsageCharge {
                label: u.label,
                kinds: ks,
                measure,
                tiers,
                per,
                round,
            },
        );
    }

    let mut allowances = BTreeMap::new();
    let mut covered: BTreeSet<String> = BTreeSet::new();
    for (item, al) in dto.allowance {
        let a = format!("{at}.allowance.{item}");
        let ks: BTreeSet<String> = al.kinds.into_iter().collect();
        if ks.is_empty() {
            return Err(Refusal::new(codes::BOOK_MISSING, "an allowance without kinds").at(a));
        }
        let measure = common_measure(&ks, &a, &kind)?;
        for k in &ks {
            if !priced.contains_key(k) {
                return Err(reference(
                    &a,
                    format!("kind „{k}“ has an allowance but no usage charge prices it"),
                ));
            }
            if !covered.insert(k.clone()) {
                return Err(Refusal::new(
                    codes::BOOK_DUPLICATE,
                    format!("kind „{k}“ draws on two allowances"),
                )
                .at(a.clone())
                .fix("list each kind in at most one allowance"));
            }
        }
        let units =
            parse_quantity(&al.units, measure).map_err(|m| invalid(format!("{a}.units"), m))?;
        allowances.insert(
            item,
            Allowance {
                label: al.label,
                kinds: ks,
                units,
            },
        );
    }

    let mut discounts = BTreeMap::new();
    for (item, d) in dto.discount {
        let a = format!("{at}.discount.{item}");
        let value = match (d.amount, d.percent) {
            (Some(s), None) => {
                let v = amount(&a, &s)?;
                if !v.is_sign_negative() || v.is_zero() {
                    return Err(invalid(
                        &a,
                        "a discount amount is negative, e.g. \"-30.00\"",
                    ));
                }
                DiscountValue::Amount(v)
            }
            (None, Some(s)) => {
                let v = amount(&a, &s)?;
                if v <= Decimal::ZERO || v > Decimal::ONE_HUNDRED {
                    return Err(invalid(&a, "a discount percent is in (0, 100]"));
                }
                DiscountValue::Percent(v)
            }
            _ => return Err(invalid(&a, "give either amount or percent")),
        };
        let scope = if d.scope == "recurring" {
            DiscountScope::Recurring
        } else if recurring.contains_key(&d.scope) {
            DiscountScope::Item(d.scope)
        } else {
            return Err(reference(
                format!("{a}.scope"),
                format!(
                    "„{}“ is neither \"recurring\" nor a recurring item",
                    d.scope
                ),
            ));
        };
        if d.months == 0 {
            return Err(invalid(&a, "a discount for zero months"));
        }
        discounts.insert(
            item,
            Discount {
                label: d.label,
                value,
                scope,
                months: d.months,
            },
        );
    }

    Ok(Plan {
        name: dto.name,
        tax: dto.tax,
        included,
        recurring,
        one_off,
        usage,
        allowances,
        discounts,
    })
}

fn common_measure<'k>(
    ks: &BTreeSet<String>,
    at: &str,
    kind: &dyn Fn(&str, &str) -> Result<&'k UsageKind, Refusal>,
) -> Result<Measure, Refusal> {
    let mut measure = None;
    for k in ks {
        let m = kind(k, at)?.measure;
        match measure {
            None => measure = Some(m),
            Some(prev) if prev != m => {
                return Err(Refusal::new(
                    codes::BOOK_MEASURE_MISMATCH,
                    format!("kinds of different measures ({prev:?}, {m:?}) in one charge"),
                )
                .at(at.to_owned())
                .fix("split it into one charge or allowance per measure"));
            }
            Some(_) => {}
        }
    }
    measure.ok_or_else(|| Refusal::new(codes::BOOK_MISSING, "no kinds").at(at.to_owned()))
}

fn check_eu_cap(book: &PriceBook) -> Result<(), Refusal> {
    for (plan_id, plan) in &book.plans {
        for (item, charge) in &plan.usage {
            let eu = charge
                .kinds
                .iter()
                .find_map(|k| book.kinds.get(k).and_then(|kind| kind.eu));
            let Some(eu) = eu else { continue };
            let divisor = match book.prices {
                Prices::Net => Decimal::ONE,
                Prices::Gross => {
                    let latest = book
                        .taxes
                        .get(&plan.tax)
                        .and_then(|t| t.rates.last())
                        .map_or(Decimal::ZERO, |r| r.percent);
                    Decimal::ONE + latest / Decimal::ONE_HUNDRED
                }
            };
            for tier in &charge.tiers {
                let net = tier.price / divisor;
                let (unit_price, cap, what) = match eu {
                    Eu::Call => (
                        net * Decimal::from(60) / Decimal::from(charge.per),
                        rules::EU_CAP_CALL_PER_MINUTE,
                        "per minute",
                    ),
                    Eu::Sms => (
                        net / Decimal::from(charge.per),
                        rules::EU_CAP_SMS,
                        "per SMS",
                    ),
                };
                if unit_price.round_dp(6) > cap {
                    return Err(Refusal::new(
                        codes::BOOK_EU_CAP,
                        format!(
                            "{} {what} excluding VAT exceeds the intra-EU cap of {cap} ({})",
                            unit_price.round_dp(4).normalize(),
                            rules::EU_INTRA_EU_CAP.id
                        ),
                    )
                    .at(format!("plan.{plan_id}.usage.{item}"))
                    .fix(format!("price at most {cap} € {what} excluding VAT")));
                }
            }
        }
    }
    Ok(())
}

fn build_test(
    name: &str,
    path: &str,
    dto: TestDto,
    book: &PriceBook,
) -> Result<GoldenTest, Refusal> {
    let at = format!("{path}: test.{name}");
    if !book.plans.contains_key(&dto.plan) {
        return Err(reference(
            format!("{at}.plan"),
            format!("plan „{}“ is not defined", dto.plan),
        ));
    }
    let start = parse_date(&dto.start).map_err(|e| invalid(format!("{at}.start"), e.message))?;
    let end = dto
        .end
        .map(|e| parse_date(&e).map_err(|r| invalid(format!("{at}.end"), r.message)))
        .transpose()?;
    let period = dto
        .period
        .parse()
        .map_err(|e: Refusal| invalid(format!("{at}.period"), e.message))?;
    let mut usage = Vec::new();
    for u in dto.usage {
        usage.push(UsageRecord {
            date: parse_date(&u.date).map_err(|e| invalid(format!("{at}.usage"), e.message))?,
            id: u.id,
            kind: u.kind,
            quantity: u.quantity,
        });
    }
    let mut lines = Vec::new();
    for (label, a) in dto.lines {
        lines.push(ExpectedLine {
            label,
            amount: amount(&format!("{at}.lines"), &a)?,
        });
    }
    let totals = dto
        .totals
        .map(|t| -> Result<ExpectedTotals, Refusal> {
            let ta = format!("{at}.totals");
            Ok(ExpectedTotals {
                gross: amount(&ta, &t.gross)?,
                vat: amount(&ta, &t.vat)?,
                net: amount(&ta, &t.net)?,
            })
        })
        .transpose()?;
    Ok(GoldenTest {
        name: name.to_owned(),
        subscription: Subscription {
            window: None,
            plan: dto.plan,
            start,
            end,
        },
        period,
        usage,
        lines,
        totals,
    })
}

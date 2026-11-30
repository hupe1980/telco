//! The offline snapshot. References are source identifiers in one estate; all dates
//! are local business dates. Validation compiles tariff text without filesystem access.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use telco_core::{
    Decimal, Period, PriceBook,
    bill::{BillCharge, SubscriptionInput, UsageInput},
    money::{MAX_AMOUNT, dec_str},
    period::{date_str, opt_date_str},
};
use time::Date;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub format: String,
    pub source: String,
    pub snapshot: String,
    #[serde(with = "date_str")]
    pub cutover_on: Date,
    pub periods: Vec<Period>,
    pub customers: Vec<Customer>,
    pub accounts: Vec<Account>,
    pub contracts: Vec<Contract>,
    pub subscriptions: Vec<Subscription>,
    pub tariffs: Vec<Tariff>,
    pub usage: Vec<UsageInput>,
    #[serde(deserialize_with = "prior_charges")]
    pub prior_charges: Vec<BillCharge>,
    pub invoices: Vec<Invoice>,
    pub cutover_history: Option<CutoverHistory>,
    pub open_items: Vec<OpenItem>,
    pub mandates: Vec<Mandate>,
    pub opening_balances: Vec<OpeningBalance>,
    pub number_series: Vec<NumberSeries>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CutoverHistory {
    #[serde(deserialize_with = "prior_charges")]
    pub prior_charges: Vec<BillCharge>,
    pub usage: Vec<UsageInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Customer {
    #[serde(default, rename = "live")]
    _live: Option<serde_json::Map<String, serde_json::Value>>,
    pub id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    #[serde(default, rename = "live")]
    _live: Option<serde_json::Map<String, serde_json::Value>>,
    pub id: String,
    pub customer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    #[serde(default, rename = "live")]
    _live: Option<serde_json::Map<String, serde_json::Value>>,
    pub id: String,
    pub account: String,
    #[serde(with = "date_str")]
    pub starts_on: Date,
    #[serde(default, with = "opt_date_str")]
    pub ends_on: Option<Date>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subscription {
    #[serde(default, rename = "live")]
    _live: Option<serde_json::Map<String, serde_json::Value>>,
    pub contract: String,
    pub input: SubscriptionInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tariff {
    pub id: String,
    pub sha256: String,
    #[serde(deserialize_with = "unique_files")]
    pub files: BTreeMap<String, String>,
}

// Nested rating types are also used by other wire protocols. Detect ignored fields
// at the import boundary so a misspelled optional date cannot change a shadow bill.
pub(super) fn parse(bytes: &[u8]) -> serde_json::Result<Package> {
    use serde::de::Error as _;
    let mut reader = serde_json::Deserializer::from_slice(bytes);
    let mut unknown = false;
    let package = serde_ignored::deserialize(&mut reader, |_| unknown = true)?;
    reader.end()?;
    if unknown {
        return Err(serde_json::Error::custom("unknown migration field"));
    }
    Ok(package)
}

fn unique_files<'de, D>(d: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Files;
    impl<'de> serde::de::Visitor<'de> for Files {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with one entry per tariff file")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            use serde::de::Error as _;
            let mut files = BTreeMap::new();
            while let Some((name, text)) = map.next_entry()? {
                if files.insert(name, text).is_some() {
                    return Err(A::Error::custom("duplicate tariff file"));
                }
            }
            Ok(files)
        }
    }
    d.deserialize_map(Files)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriorCharge {
    id: String,
    subscription: String,
    month: Period,
    plan: String,
    book_version: String,
    kind: PriorKind,
    item: String,
    #[serde(with = "dec_str")]
    rate: Decimal,
    #[serde(with = "dec_str")]
    amount: Decimal,
    #[serde(with = "date_str")]
    from: Date,
    #[serde(with = "date_str")]
    to: Date,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PriorKind {
    Recurring,
    OneOff,
    Discount,
}

// Composition compares the previous advances by kind, item and rate. Its
// previous-charge input also carries a trace: mark that provenance as legacy
// without asserting that telco priced the original line or observed its usage.
impl From<PriorCharge> for BillCharge {
    fn from(p: PriorCharge) -> Self {
        use telco_core::{Charge, ChargeKind, Trace, bill::LineKind};
        let (kind, wire) = match p.kind {
            PriorKind::Recurring => (ChargeKind::Recurring, "recurring"),
            PriorKind::OneOff => (ChargeKind::OneOff, "one-off"),
            PriorKind::Discount => (ChargeKind::Discount, "discount"),
        };
        Self {
            subscription: p.subscription,
            month: p.month,
            kind: LineKind::Advance,
            key: format!("{wire}/{}/{}", p.item, p.rate.normalize()),
            plan: p.plan,
            book_version: p.book_version.clone(),
            charge: Charge {
                trace: Trace {
                    rule: format!("legacy.prior-charge.{}", p.id),
                    book_version: p.book_version,
                    book_hash: String::new(),
                    days: None,
                    units_raw: None,
                    units_rounded: None,
                    allowance: None,
                    tier: None,
                    usage: vec![],
                    call_shares: telco_core::trace::CallShares::default(),
                    discount_month: None,
                },
                explanation: String::new(),
                label: p.item.clone(),
                id: p.id,
                kind,
                item: p.item,
                amount: p.amount,
                rate: p.rate,
                tax: String::new(),
                from: p.from,
                to: p.to,
                quantity: None,
            },
        }
    }
}

fn prior_charges<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<BillCharge>, D::Error> {
    Ok(Vec::<PriorCharge>::deserialize(d)?
        .into_iter()
        .map(BillCharge::from)
        .collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invoice {
    pub id: String,
    pub account: String,
    pub period: Period,
    #[serde(with = "dec_str")]
    pub net: Decimal,
    #[serde(with = "dec_str")]
    pub vat: Decimal,
    #[serde(with = "dec_str")]
    pub gross: Decimal,
    pub lines: Vec<LegacyLine>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegacyLine {
    pub id: String,
    pub item: Option<String>,
    pub charge_id: Option<String>,
    #[serde(with = "dec_str")]
    pub rate: Decimal,
    #[serde(with = "dec_str")]
    pub gross: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenItem {
    pub id: String,
    pub account: String,
    #[serde(with = "dec_str")]
    pub amount: Decimal,
    pub dunning_level: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mandate {
    pub id: String,
    pub account: String,
    pub reference: String,
    #[serde(with = "date_str")]
    pub signed_on: Date,
    pub sequence: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningBalance {
    pub account: String,
    #[serde(with = "dec_str")]
    pub amount: Decimal,
    #[serde(with = "dec_str")]
    pub residual: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberSeries {
    pub series: String,
    pub next: i64,
}

#[derive(Debug, Serialize)]
pub struct Issue {
    pub record: &'static str,
    pub source_id: String,
    pub field: &'static str,
    pub code: &'static str,
}

fn tariff_id(id: &str) -> bool {
    identifier(id)
        || id.len() <= 128
            && id
                .split_once('@')
                .is_some_and(|(name, version)| identifier(name) && identifier(version))
}

pub(super) fn identifier(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

#[derive(Default)]
struct Checks {
    issues: Vec<Issue>,
}

impl Checks {
    fn reject(&mut self, record: &'static str, id: &str, field: &'static str, code: &'static str) {
        if self.issues.len() >= 257 {
            return;
        }
        if self.issues.len() == 256 {
            self.issues.push(Issue {
                record: "package",
                source_id: String::new(),
                field: "issues",
                code: "additional-errors",
            });
            return;
        }
        self.issues.push(Issue {
            record,
            source_id: if identifier(id) || record == "tariff" && tariff_id(id) {
                id.to_owned()
            } else {
                String::new()
            },
            field,
            code,
        });
    }

    fn ids<'a>(
        &mut self,
        kind: &'static str,
        ids: impl Iterator<Item = &'a String>,
    ) -> BTreeSet<&'a str> {
        let mut seen = BTreeSet::new();
        for id in ids {
            if !(identifier(id) || kind == "tariff" && tariff_id(id)) {
                self.reject(kind, id, "id", "invalid-id");
            }
            if !seen.insert(id.as_str()) {
                self.reject(kind, id, "id", "duplicate");
            }
        }
        seen
    }

    fn reference(&mut self, kind: &'static str, id: &str, field: &'static str, found: bool) {
        if !found {
            self.reject(kind, id, field, "unknown-reference");
        }
    }

    fn money(&mut self, kind: &'static str, id: &str, field: &'static str, value: Decimal) -> bool {
        if value.abs() > MAX_AMOUNT || value.scale() > 2 {
            self.reject(kind, id, field, "invalid-eur");
            return false;
        }
        true
    }
}

type Books = BTreeMap<String, PriceBook>;

impl Package {
    pub fn validate(&self) -> Result<Books, Vec<Issue>> {
        let mut checks = Checks::default();
        if self.exceeds_limits() {
            checks.reject("package", "", "records", "limit");
            return Err(checks.issues);
        }
        if self.format != "telco.migration.v1" {
            checks.reject("package", "", "format", "unsupported");
        }
        for (field, value) in [("source", &self.source), ("snapshot", &self.snapshot)] {
            if !identifier(value) {
                checks.reject("package", "", field, "invalid-id");
            }
        }
        if !(1..=2).contains(&self.periods.len())
            || self
                .periods
                .windows(2)
                .any(|p| p[0].next() != p[1] || p[0] >= p[1])
            || self.periods.iter().any(|p| p.last_day() >= self.cutover_on)
        {
            checks.reject("package", "", "periods", "invalid-closed-cycles");
        }
        let customers = checks.ids("customer", self.customers.iter().map(|c| &c.id));
        let accounts = checks.ids("account", self.accounts.iter().map(|a| &a.id));
        if accounts.is_empty() {
            checks.reject("package", "", "accounts", "empty");
        }
        for a in &self.accounts {
            checks.reference(
                "account",
                &a.id,
                "customer",
                customers.contains(a.customer.as_str()),
            );
        }
        let books = self.books(&mut checks);
        self.agreements(&accounts, &books, &mut checks);
        self.documents(&accounts, &mut checks);
        self.finance(&accounts, &mut checks);
        if checks.issues.is_empty() {
            Ok(books)
        } else {
            Err(checks.issues)
        }
    }

    fn exceeds_limits(&self) -> bool {
        let records = self.customers.len()
            + self.accounts.len()
            + self.contracts.len()
            + self.subscriptions.len()
            + self.invoices.len()
            + self.usage.len()
            + self.prior_charges.len()
            + self.open_items.len()
            + self.mandates.len()
            + self.opening_balances.len()
            + self.number_series.len()
            + self.invoices.iter().map(|i| i.lines.len()).sum::<usize>()
            + self
                .subscriptions
                .iter()
                .map(|s| s.input.slices.len())
                .sum::<usize>();
        self.tariffs.len() > 64
            || records
                + self
                    .cutover_history
                    .as_ref()
                    .map_or(0, |h| h.prior_charges.len() + h.usage.len())
                > 50_000
    }

    fn books(&self, checks: &mut Checks) -> Books {
        let mut books = Books::new();
        checks.ids("tariff", self.tariffs.iter().map(|t| &t.id));
        for t in &self.tariffs {
            let limits = telco_core::Limits::default();
            if t.files.len() > limits.files
                || t.files.iter().any(|(name, text)| {
                    text.len() > limits.file_bytes
                        || name.len() > 200
                        || std::path::Path::new(name)
                            .extension()
                            .is_none_or(|ext| !ext.eq_ignore_ascii_case("toml"))
                        || !name.split('/').all(|part| {
                            !matches!(part, "" | "." | "..")
                                && part
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
                        })
                })
            {
                checks.reject("tariff", &t.id, "files", "invalid-book-files");
                continue;
            }
            let files: Vec<_> = t
                .files
                .iter()
                .map(|(k, v)| (k.clone(), v.as_bytes().to_vec()))
                .collect();
            match telco_core::compile(&files) {
                Ok(book) => {
                    if book.hash() != t.sha256 {
                        checks.reject("tariff", &t.id, "sha256", "hash-mismatch");
                    }
                    books.insert(t.id.clone(), book);
                }
                Err(_) => checks.reject("tariff", &t.id, "files", "invalid-tariff"),
            }
        }
        books
    }

    fn agreements(&self, accounts: &BTreeSet<&str>, books: &Books, checks: &mut Checks) {
        checks.ids("contract", self.contracts.iter().map(|c| &c.id));
        let contracts: BTreeMap<_, _> = self.contracts.iter().map(|c| (c.id.as_str(), c)).collect();
        for c in &self.contracts {
            checks.reference(
                "contract",
                &c.id,
                "account",
                accounts.contains(c.account.as_str()),
            );
            if c.ends_on.is_some_and(|end| end < c.starts_on) {
                checks.reject("contract", &c.id, "ends_on", "invalid-interval");
            }
        }
        let subscriptions = checks.ids(
            "subscription",
            self.subscriptions.iter().map(|s| &s.input.id),
        );
        for s in &self.subscriptions {
            let input = &s.input;
            let contract = contracts.get(s.contract.as_str());
            checks.reference("subscription", &input.id, "contract", contract.is_some());
            if input
                .active_from
                .zip(input.ends_on)
                .is_some_and(|(a, b)| b < a)
                || contract.is_some_and(|c| {
                    input.active_from.is_some_and(|a| a < c.starts_on)
                        || c.ends_on.zip(input.ends_on).is_some_and(|(c, s)| s > c)
                })
            {
                checks.reject("subscription", &input.id, "active_from", "invalid-interval");
            }
            let mut slices: Vec<_> = input.slices.iter().collect();
            slices.sort_by_key(|p| p.from);
            if slices
                .windows(2)
                .any(|pair| pair[0].to.is_none_or(|to| to > pair[1].from))
            {
                checks.reject("subscription", &input.id, "slices", "overlap");
            }
            for p in slices {
                let b = books.get(&p.book_version);
                checks.reference("subscription", &input.id, "book_version", b.is_some());
                if b.is_some_and(|book| book.plan(&p.plan).is_none()) {
                    checks.reject("subscription", &input.id, "plan", "unknown-reference");
                }
                if p.to.is_some_and(|end| end <= p.from) {
                    checks.reject("subscription", &input.id, "slices", "invalid-interval");
                }
            }
            if let Some(start) = input.active_from {
                let end = input
                    .ends_on
                    .unwrap_or(self.cutover_on)
                    .min(self.cutover_on);
                if start <= end && !covers(input, start, end) {
                    checks.reject(
                        "subscription",
                        &input.id,
                        "slices",
                        "uncovered-active-period",
                    );
                }
            }
        }
        self.histories(&subscriptions, books, checks);
    }

    fn histories(&self, subscriptions: &BTreeSet<&str>, books: &Books, checks: &mut Checks) {
        let live_usage = self.cutover_history.iter().flat_map(|h| &h.usage);
        checks.ids(
            "usage",
            self.usage.iter().chain(live_usage).map(|u| &u.record.id),
        );
        let live_charges = self.cutover_history.iter().flat_map(|h| &h.prior_charges);
        checks.ids(
            "prior-charge",
            self.prior_charges
                .iter()
                .chain(live_charges)
                .map(|c| &c.charge.id),
        );
        self.usage_records(&self.periods, &self.usage, books, checks);
        Self::previous_charges(
            &self.periods,
            &self.prior_charges,
            subscriptions,
            books,
            checks,
        );
        if let Some(history) = &self.cutover_history {
            let live = [Period::containing(self.cutover_on)];
            self.usage_records(&live, &history.usage, books, checks);
            Self::previous_charges(&live, &history.prior_charges, subscriptions, books, checks);
        }
    }

    fn usage_records(
        &self,
        periods: &[Period],
        usage: &[UsageInput],
        books: &Books,
        checks: &mut Checks,
    ) {
        let subs: BTreeMap<_, _> = self
            .subscriptions
            .iter()
            .map(|s| {
                let slices: BTreeMap<_, _> = s.input.slices.iter().map(|p| (p.from, p)).collect();
                (s.input.id.as_str(), (&s.input, slices))
            })
            .collect();
        for u in usage {
            let id = &u.record.id;
            let day = u.record.date;
            let sub = subs.get(u.subscription.as_str());
            checks.reference("usage", id, "subscription", sub.is_some());
            if !periods.iter().any(|p| p.previous().contains(day)) {
                checks.reject("usage", id, "date", "outside-cycles");
            }
            if let Some((sub, slices)) = sub {
                if sub.active_from.is_none_or(|a| day < a) || sub.ends_on.is_some_and(|e| day > e) {
                    checks.reject("usage", id, "date", "inactive-subscription");
                }
                let tariff = slices
                    .range(..=day)
                    .next_back()
                    .map(|(_, s)| *s)
                    .filter(|slice| slice.to.is_none_or(|end| day < end))
                    .and_then(|slice| books.get(&slice.book_version));
                if tariff.is_none_or(|b| b.kind(&u.record.kind).is_none()) {
                    checks.reject("usage", id, "kind", "unknown-at-date");
                }
            }
        }
    }

    fn previous_charges(
        periods: &[Period],
        charges: &[BillCharge],
        subscriptions: &BTreeSet<&str>,
        books: &Books,
        checks: &mut Checks,
    ) {
        for charge in charges {
            let id = &charge.charge.id;
            checks.reference(
                "prior-charge",
                id,
                "subscription",
                subscriptions.contains(charge.subscription.as_str()),
            );
            let book = books.get(&charge.book_version);
            if book.is_none_or(|b| b.plan(&charge.plan).is_none()) {
                checks.reject("prior-charge", id, "book_version", "unknown-tariff-or-plan");
            }
            if !periods.iter().any(|p| p.previous() == charge.month)
                || !identifier(id)
                || !identifier(&charge.charge.item)
                || charge.charge.amount.abs() > MAX_AMOUNT
                || charge.charge.amount.scale() > 10
                || charge.charge.rate < Decimal::ZERO
                || charge.charge.rate > Decimal::ONE_HUNDRED
                || charge.charge.rate.scale() > 4
                || charge.charge.to < charge.charge.from
                || !charge.month.contains(charge.charge.from)
                || !charge.month.contains(charge.charge.to)
            {
                checks.reject("prior-charge", id, "charge", "outside-bounds");
            }
        }
    }

    fn documents(&self, accounts: &BTreeSet<&str>, checks: &mut Checks) {
        checks.ids("invoice", self.invoices.iter().map(|i| &i.id));
        let mut cycles = BTreeSet::new();
        for i in &self.invoices {
            checks.reference(
                "invoice",
                &i.id,
                "account",
                accounts.contains(i.account.as_str()),
            );
            if !self.periods.contains(&i.period) || !cycles.insert((&i.account, i.period)) {
                checks.reject("invoice", &i.id, "period", "unexpected-or-duplicate-cycle");
            }
            let mut valid_header = true;
            for (field, value) in [("gross", i.gross), ("net", i.net), ("vat", i.vat)] {
                valid_header &= checks.money("invoice", &i.id, field, value);
            }
            if valid_header && i.net + i.vat != i.gross {
                checks.reject("invoice", &i.id, "gross", "net-vat-mismatch");
            }
            let mut total = Decimal::ZERO;
            checks.ids("invoice-line", i.lines.iter().map(|l| &l.id));
            let mut mapped = BTreeSet::new();
            for l in &i.lines {
                if checks.money("invoice-line", &l.id, "gross", l.gross) {
                    total += l.gross;
                }
                if l.rate < Decimal::ZERO || l.rate > Decimal::ONE_HUNDRED || l.rate.scale() > 4 {
                    checks.reject("invoice-line", &l.id, "rate", "invalid-rate");
                }
                if l.item.as_ref().is_some_and(|s| !identifier(s)) {
                    checks.reject("invoice-line", &l.id, "item", "invalid-id");
                }
                if let Some(k) = &l.charge_id
                    && (l.item.is_none()
                        || k.is_empty()
                        || k.len() > 512
                        || !k.bytes().all(|b| b.is_ascii_graphic())
                        || !mapped.insert(k))
                {
                    checks.reject("invoice-line", &l.id, "charge_id", "invalid-mapping");
                }
            }
            if total != i.gross {
                checks.reject("invoice", &i.id, "lines", "line-control-mismatch");
            }
        }
    }

    fn finance(&self, accounts: &BTreeSet<&str>, checks: &mut Checks) {
        checks.ids("open-item", self.open_items.iter().map(|i| &i.id));
        let mut balances = BTreeMap::<&str, Decimal>::new();
        for i in &self.open_items {
            checks.reference(
                "open-item",
                &i.id,
                "account",
                accounts.contains(i.account.as_str()),
            );
            if checks.money("open-item", &i.id, "amount", i.amount) {
                *balances.entry(&i.account).or_default() += i.amount;
            }
            if i.dunning_level > 0 && i.amount <= Decimal::ZERO {
                checks.reject(
                    "open-item",
                    &i.id,
                    "dunning_level",
                    "nonpositive-dunned-item",
                );
            }
        }
        let submitted = checks.ids(
            "opening-balance",
            self.opening_balances.iter().map(|b| &b.account),
        );
        for b in &self.opening_balances {
            checks.reference(
                "opening-balance",
                &b.account,
                "account",
                accounts.contains(b.account.as_str()),
            );
            let amount_ok = checks.money("opening-balance", &b.account, "amount", b.amount);
            let residual_ok = checks.money("opening-balance", &b.account, "residual", b.residual);
            if amount_ok
                && residual_ok
                && balances
                    .get(b.account.as_str())
                    .copied()
                    .unwrap_or_default()
                    + b.residual
                    != b.amount
            {
                checks.reject(
                    "opening-balance",
                    &b.account,
                    "amount",
                    "open-item-control-mismatch",
                );
            }
        }
        for missing in accounts.difference(&submitted) {
            checks.reject("opening-balance", missing, "account", "missing");
        }
        checks.ids("mandate", self.mandates.iter().map(|m| &m.id));
        let mut references = BTreeSet::new();
        for m in &self.mandates {
            checks.reference(
                "mandate",
                &m.id,
                "account",
                accounts.contains(m.account.as_str()),
            );
            if m.reference.trim().is_empty()
                || m.reference.chars().count() > 35
                || m.reference.chars().any(char::is_control)
                || !references.insert(&m.reference)
            {
                checks.reject("mandate", &m.id, "reference", "invalid-or-duplicate");
            }
            if m.signed_on > self.cutover_on {
                checks.reject("mandate", &m.id, "signed_on", "after-cutover");
            }
            if !matches!(m.sequence.as_str(), "FRST" | "RCUR" | "FNAL" | "OOFF") {
                checks.reject("mandate", &m.id, "sequence", "invalid-sequence");
            }
        }
        self.numbers(checks);
    }

    fn numbers(&self, checks: &mut Checks) {
        let series = checks.ids(
            "number-series",
            self.number_series.iter().map(|s| &s.series),
        );
        if !series.contains(format!("RE-{}", self.cutover_on.year()).as_str()) {
            checks.reject("package", "", "number_series", "missing-invoice-series");
        }
        let mut used = BTreeMap::new();
        for invoice in &self.invoices {
            if let Some((series, sequence)) = invoice.id.rsplit_once('-')
                && sequence.bytes().all(|b| b.is_ascii_digit())
                && let Ok(n) = sequence.parse::<i64>()
            {
                let max = used.entry(series).or_insert(0_i64);
                *max = (*max).max(n);
            }
        }
        for s in &self.number_series {
            if !s.series.split_once('-').is_some_and(|(kind, year)| {
                matches!(kind, "RE" | "ST")
                    && year.len() == 4
                    && year.bytes().all(|c| c.is_ascii_digit())
            }) {
                checks.reject("number-series", &s.series, "series", "invalid-series");
            }
            if s.next <= used.get(s.series.as_str()).copied().unwrap_or_default()
                || s.next == i64::MAX
            {
                checks.reject("number-series", &s.series, "next", "invalid-continuation");
            }
        }
    }
}

// Sweep half-open assignments once in effective-date order. Dates after cutover
// need no assignment yet.
fn covers(input: &SubscriptionInput, start: Date, end: Date) -> bool {
    let mut cursor = start;
    let mut slices: Vec<_> = input.slices.iter().collect();
    slices.sort_by_key(|s| s.from);
    for s in slices {
        if s.from > cursor {
            return false;
        }
        match s.to {
            None => return true,
            Some(to) if to > end => return true,
            Some(to) => cursor = cursor.max(to),
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::Package;
    use serde_json::{Value, json};

    fn sample() -> Value {
        serde_json::from_str(include_str!("../../../../samples/migration/package.json")).unwrap()
    }

    fn problems(snapshot: Value) -> Value {
        let parsed: Package = serde_json::from_value(snapshot).unwrap();
        serde_json::to_value(parsed.validate().unwrap_err()).unwrap()
    }

    #[test]
    fn unknown_nested_fields_duplicate_files_and_trailing_data_are_refused() {
        let mut snapshot = sample();
        snapshot["subscriptions"][0]["input"]["active_form"] = json!("2026-10-01");
        assert!(super::parse(&serde_json::to_vec(&snapshot).unwrap()).is_err());
        let snapshot = serde_json::to_string(&sample()).unwrap();
        let duplicate =
            snapshot.replacen("\"files\":{", "\"files\":{\"book.toml\":\"ignored\",", 1);
        assert!(super::parse(duplicate.as_bytes()).is_err());
        assert!(super::parse(format!("{snapshot} json").as_bytes()).is_err());
    }

    #[test]
    fn synthetic_snapshot_validates_and_keeps_the_tariff_pin() {
        let parsed: Package = serde_json::from_value(sample()).unwrap();
        let books = parsed.validate().unwrap();
        assert_eq!(
            books[&parsed.tariffs[0].id].hash(),
            parsed.tariffs[0].sha256
        );
    }

    #[test]
    fn independent_controls_report_safe_record_keys_together() {
        let mut s = sample();
        s["contracts"][0]["account"] = json!("missing-account");
        s["subscriptions"][0]["input"]["slices"][0]["book_version"] = json!("missing-book");
        s["opening_balances"][0]["amount"] = json!("30.36");
        s["mandates"][0]["reference"] = json!("PRIVATE MANDATE VALUE".repeat(4));
        let found = problems(s);
        let issues = found.as_array().unwrap();
        for (record, field) in [
            ("contract", "account"),
            ("subscription", "book_version"),
            ("opening-balance", "amount"),
            ("mandate", "reference"),
        ] {
            assert!(
                issues
                    .iter()
                    .any(|i| i["record"] == record && i["field"] == field),
                "{found}"
            );
        }
        assert!(!found.to_string().contains("PRIVATE"));
        assert!(!found.to_string().contains("missing-account"));
    }

    #[test]
    fn reusing_a_record_identity_in_the_live_carryover_is_refused() {
        let mut s = sample();
        s["cutover_history"]["usage"][0]["record"]["id"] = s["usage"][0]["record"]["id"].clone();
        s["cutover_history"]["prior_charges"][0]["id"] = s["prior_charges"][0]["id"].clone();
        let errors = problems(s);
        for kind in ["usage", "prior-charge"] {
            assert!(
                errors
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["record"] == kind && e["code"] == "duplicate")
            );
        }
    }

    #[test]
    fn subcent_money_and_reused_continuations_are_refused() {
        let mut s = sample();
        s["invoices"][0]["id"] = json!("RE-2027-000280");
        s["open_items"][0]["amount"] = json!("30.351");
        s["invoices"][0]["net"] = json!("79228162514264337593543950335");
        let issues = problems(s);
        assert!(issues.to_string().contains("invalid-continuation"));
        assert!(issues.to_string().contains("invalid-eur"));
    }

    #[test]
    fn source_tariff_and_coverage_changes_are_detected() {
        let mut s = sample();
        s["tariffs"][0]["sha256"] = json!("changed");
        let mut slice = s["subscriptions"][0]["input"]["slices"][0].clone();
        slice["from"] = json!("2026-11-02");
        slice["to"] = json!("2026-11-03");
        s["subscriptions"][0]["input"]["slices"][0]["to"] = json!("2026-11-03");
        s["subscriptions"][0]["input"]["slices"]
            .as_array_mut()
            .unwrap()
            .push(slice);
        let issues = problems(s);
        for code in ["hash-mismatch", "overlap", "uncovered-active-period"] {
            assert!(issues.to_string().contains(code), "{issues}");
        }
    }
}

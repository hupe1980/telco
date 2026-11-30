//! Re-rate the service-period events as a whole. Each session is one event, so
//! reporting the same use in smaller chunks preserves the tariff's unit rounding.
use crate::{App, Problem, invalid};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use telco_core::{Period, PeriodState, PriceBook, Subscription, UsageRecord, Window};
use time::Date;
use uuid::Uuid;
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Tariff {
    pub account: Uuid,
    pub subscription: Uuid,
    pub book: String,
    pub book_hash: String,
    pub plan: String,
    #[serde(with = "telco_core::period::date_str")]
    pub from: Date,
    #[serde(with = "telco_core::period::date_str")]
    pub through: Date,
    #[serde(with = "telco_core::period::date_str")]
    pub start: Date,
}
#[derive(Clone, sqlx::FromRow)]
pub(crate) struct Event {
    pub id: Uuid,
    pub kind: String,
    pub day: Date,
    pub used_units: i64,
    pub reported_units: i64,
    pub granted_units: i64,
}
pub(crate) struct Rating<'a> {
    book: &'a PriceBook,
    tariff: &'a Tariff,
    events: Vec<Event>,
    session: Uuid,
    day: Date,
}
impl<'a> Rating<'a> {
    pub fn new(
        app: &'a App,
        tariff: &'a Tariff,
        unit: &str,
        kind: &str,
        events: Vec<Event>,
        session: Uuid,
        day: Date,
    ) -> Result<Self, Problem> {
        let book = app
            .books
            .get(&tariff.book)
            .filter(|b| b.hash() == tariff.book_hash)
            .ok_or_else(|| {
                Problem::conflict(
                    "charging.tariff",
                    "Die angeforderte Tarifversion ist nicht verfügbar.",
                )
            })?;
        let measure = match unit {
            "bytes" => telco_core::units::Measure::Bytes,
            "count" => telco_core::units::Measure::Count,
            _ => return Err(invalid()),
        };
        if book.kind(kind).is_none_or(|k| k.measure != measure)
            || book.plan(&tariff.plan).is_none_or(|p| {
                p.usage_for(kind).is_none()
                    && !p.included.contains(kind)
                    && p.allowance_for(kind).is_none()
            })
        {
            return Err(invalid());
        }
        Ok(Self {
            book,
            tariff,
            events,
            session,
            day,
        })
    }
    pub fn total(&self, used: i64, other_grants: bool, grant: i64) -> Result<i64, Problem> {
        self.value(used, other_grants, grant, false)
    }
    fn value(
        &self,
        used: i64,
        other_grants: bool,
        grant: i64,
        actual: bool,
    ) -> Result<i64, Problem> {
        let mut records = Vec::new();
        for e in &self.events {
            let extra = if e.id == self.session {
                used.checked_add(grant).ok_or_else(invalid)?
            } else if other_grants {
                e.granted_units
            } else {
                0
            };
            let baseline = if actual {
                e.reported_units
            } else {
                e.used_units
            };
            let n = baseline.checked_add(extra).ok_or_else(invalid)?;
            if n > 0 {
                records.push(UsageRecord {
                    id: e.id.to_string(),
                    kind: e.kind.clone(),
                    date: e.day,
                    quantity: u64::try_from(n).map_err(|_| invalid())?,
                });
            }
        }
        if records.is_empty() {
            return Ok(0);
        }
        records.sort_by(|a, b| (a.date, &a.id).cmp(&(b.date, &b.id)));
        let sub = Subscription {
            plan: self.tariff.plan.clone(),
            start: self.tariff.start,
            end: None,
            window: Some(Window {
                from: self.tariff.from,
                to: self.tariff.through,
            }),
        };
        let mut state = PeriodState::new(Period::containing(self.day));
        state.fixed_emitted = true;
        let rated = telco_core::rate(self.book, &sub, &state, &records)?;
        let gross = telco_core::totals(self.book, &rated.charges)?.gross;
        (gross * telco_core::Decimal::ONE_HUNDRED)
            .try_into()
            .map_err(|_| invalid())
    }
    /// Value the complete delivered history, including consumption beyond a grant.
    pub fn delivered(&self, reported: i64) -> Result<i64, Problem> {
        self.value(reported, false, 0, true)?
            .checked_sub(self.value(0, false, 0, true)?)
            .filter(|v| *v >= 0)
            .ok_or_else(invalid)
    }
    pub fn settlement(&self, used: i64) -> Result<i64, Problem> {
        self.total(used, false, 0)?
            .checked_sub(self.total(0, false, 0)?)
            .filter(|v| *v >= 0)
            .ok_or_else(invalid)
    }
    pub fn entitlement_holds(&self, used: i64, grant: i64) -> Result<Vec<(Uuid, i64)>, Problem> {
        let mut copy = Self {
            book: self.book,
            tariff: self.tariff,
            events: self.events.clone(),
            session: self.session,
            day: self.day,
        };
        let mut grants = Vec::new();
        for e in &mut copy.events {
            grants.push((
                e.id,
                if e.id == self.session {
                    grant
                } else {
                    e.granted_units
                },
            ));
            e.granted_units = 0;
            if e.id == self.session {
                e.used_units = e.used_units.checked_add(used).ok_or_else(invalid)?;
            }
        }
        let mut prior = copy.total(0, false, 0)?;
        let mut holds = Vec::new();
        for (index, (id, n)) in grants.into_iter().enumerate() {
            copy.events[index].granted_units = n;
            if n == 0 {
                if id == self.session {
                    holds.push((id, 0));
                }
                continue;
            }
            let next = copy.aggregate()?;
            holds.push((
                id,
                next.checked_sub(prior)
                    .filter(|v| *v >= 0)
                    .ok_or_else(invalid)?,
            ));
            prior = next;
        }
        Ok(holds)
    }
    fn aggregate(&self) -> Result<i64, Problem> {
        let here = self
            .events
            .iter()
            .find(|e| e.id == self.session)
            .ok_or_else(invalid)?;
        self.total(0, true, here.granted_units)
    }
    pub fn affordable(
        &self,
        used: i64,
        requested: i64,
        budget: i64,
    ) -> Result<(i64, i64), Problem> {
        let base = self.total(used, true, 0)?;
        let charge = |grant| {
            self.total(used, true, grant)?
                .checked_sub(base)
                .filter(|v| *v >= 0)
                .ok_or_else(invalid)
        };
        let full = charge(requested)?;
        if full <= budget {
            return Ok((requested, full));
        }
        let (mut low, mut high) = (0, requested);
        while low < high {
            let mid = low + (high - low + 1) / 2;
            if charge(mid)? <= budget {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        Ok((low, charge(low)?))
    }
}
pub fn load_books(dir: &std::path::Path) -> Result<BTreeMap<String, PriceBook>, String> {
    let mut books = BTreeMap::new();
    for b in telco_service::books::load(dir)? {
        let key = format!("{}@{}", b.id(), b.version());
        if books.insert(key, b).is_some() {
            return Err("duplicate tariff reference".into());
        }
    }
    Ok(books)
}

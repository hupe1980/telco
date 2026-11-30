//! The operational contract records supplied alongside the rehearsal data.
use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use telco_core::{
    Period,
    bill::SubscriptionInput,
    contract,
    period::{date_str, opt_date_str},
};
use time::Date;

use super::Error;
use crate::store::{NewCustomer, NewPaymentMethod};

#[derive(Deserialize)]
pub(super) struct Source {
    format: String,
    #[serde(rename = "source")]
    pub estate: String,
    pub snapshot: String,
    #[serde(with = "date_str")]
    pub cutover_on: Date,
    periods: Vec<Period>,
    cutover_history: Option<History>,
    pub customers: Vec<Customer>,
    pub accounts: Vec<Account>,
    pub contracts: Vec<Contract>,
    pub subscriptions: Vec<Subscription>,
    pub mandates: Vec<Mandate>,
}

#[derive(Deserialize)]
struct History {
    #[serde(rename = "prior_charges")]
    _prior_charges: Vec<serde::de::IgnoredAny>,
    #[serde(rename = "usage")]
    _usage: Vec<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
pub(super) struct Customer {
    pub id: String,
    pub live: NewCustomer,
}
#[derive(Deserialize)]
pub(super) struct Account {
    pub id: String,
    pub customer: String,
    pub live: AccountData,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccountData {
    pub payment_terms_days: i32,
    pub payment_method: NewPaymentMethod,
    pub mandate: Option<String>,
    pub iban: Option<String>,
    pub invoice_email: Option<String>,
    pub vat_id: Option<String>,
    pub buyer_reference: Option<String>,
    pub peppol_id: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Contract {
    pub id: String,
    pub account: String,
    #[serde(with = "date_str")]
    pub starts_on: Date,
    #[serde(default, with = "opt_date_str")]
    pub ends_on: Option<Date>,
    pub live: ContractData,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContractData {
    pub state: String,
    #[serde(default, with = "opt_date_str")]
    pub voided_on: Option<Date>,
    pub initial_months: u16,
    pub notice_months: u16,
    pub renews: bool,
    pub summary_before_conclusion: bool,
    pub bundle_code: Option<String>,
    #[serde(default, with = "opt_date_str")]
    pub approved_on: Option<Date>,
    #[serde(default, with = "opt_date_str")]
    pub termination_received_on: Option<Date>,
    pub termination_basis: Option<contract::Basis>,
    pub termination_rule: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Subscription {
    pub contract: String,
    pub input: SubscriptionInput,
    pub live: SubscriptionData,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SubscriptionData {
    pub product: String,
    pub state: String,
    #[serde(default, with = "opt_date_str")]
    pub state_on: Option<Date>,
    pub term_months: Option<u16>,
}
#[derive(Deserialize)]
pub(super) struct Mandate {
    pub id: String,
    pub account: String,
    pub reference: String,
    pub sequence: String,
    #[serde(with = "date_str")]
    pub signed_on: Date,
}

impl Source {
    pub fn parse(value: &serde_json::Value) -> Result<Self, Error> {
        let source = Self::deserialize(value)
            .map_err(|_| "Vertragsdaten für die Übernahme fehlen oder sind ungültig.")?;
        source.check()?;
        Ok(source)
    }

    fn check(&self) -> Result<(), Error> {
        let date = self.cutover_on;
        if self.format != "telco.migration.v1"
            || date.day() != 1
            || self.periods.last() != Some(&Period::containing(date).previous())
            || self.cutover_history.is_none()
        {
            return Err("Die Übernahme benötigt einen Monatsbeginn, den direkt vorangehenden Schattenmonat und dessen Abschlussdaten.".into());
        }
        self.check_ids()?;
        let customers: BTreeMap<_, _> = self.customers.iter().map(|c| (&c.id, &c.live)).collect();
        let accounts: BTreeMap<_, _> = self.accounts.iter().map(|a| (&a.id, &a.customer)).collect();
        let mandates: BTreeMap<_, _> = self.mandates.iter().map(|m| (&m.id, m)).collect();
        for c in customers.values() {
            if [&c.name, &c.street, &c.postcode, &c.city]
                .iter()
                .any(|s| !text(s))
                || c.country
                    .as_ref()
                    .is_none_or(|s| s.len() != 2 || !s.bytes().all(|b| b.is_ascii_uppercase()))
                || !matches!(c.salutation.as_str(), "du" | "sie")
            {
                return Err(
                    "Name, vollständige Anschrift, Land und Anrede des Kunden sind erforderlich."
                        .into(),
                );
            }
        }
        for a in &self.accounts {
            if !customers.contains_key(&a.customer)
                || !(0..=90).contains(&a.live.payment_terms_days)
            {
                return Err("Kontoinhaber oder Zahlungsfrist ungültig.".into());
            }
            match a.live.payment_method {
                NewPaymentMethod::Transfer if a.live.mandate.is_none() && a.live.iban.is_none() => {
                }
                NewPaymentMethod::DirectDebit
                    if a.live
                        .mandate
                        .as_ref()
                        .and_then(|id| mandates.get(id))
                        .is_some_and(|m| m.account == a.id)
                        && a.live
                            .iban
                            .as_ref()
                            .is_some_and(|iban| telco_core::document::check_iban(iban).is_ok()) => {
                }
                _ => return Err("Zahlungsart, Mandatszuordnung oder IBAN ungültig.".into()),
            }
        }
        let mut refs = BTreeSet::new();
        if self.mandates.iter().any(|m| {
            !accounts.contains_key(&m.account)
                || !text(&m.reference)
                || m.reference.chars().count() > 35
                || !refs.insert(&m.reference)
                || m.signed_on > date
                || !matches!(m.sequence.as_str(), "FRST" | "RCUR" | "FNAL" | "OOFF")
        }) {
            return Err("Mandat für die Übernahme ungültig.".into());
        }
        for c in &self.contracts {
            let customer = accounts
                .get(&c.account)
                .and_then(|id| customers.get(id))
                .ok_or("Vertragskonto fehlt.")?;
            c.check(date, customer.consumer)?;
        }
        let contracts: BTreeMap<_, _> = self.contracts.iter().map(|c| (&c.id, c)).collect();
        for s in &self.subscriptions {
            s.check(date, contracts.get(&s.contract).ok_or("Vertrag fehlt.")?)?;
        }
        Ok(())
    }

    fn check_ids(&self) -> Result<(), Error> {
        let ids = |values: Vec<&String>| {
            let unique: BTreeSet<_> = values.iter().collect();
            unique.len() == values.len()
                && values.iter().all(|id| {
                    (1..=128).contains(&id.len())
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
                })
        };
        if !ids(vec![&self.estate])
            || !ids(vec![&self.snapshot])
            || self.accounts.is_empty()
            || !ids(self.accounts.iter().map(|x| &x.id).collect())
            || !ids(self.customers.iter().map(|x| &x.id).collect())
            || !ids(self.contracts.iter().map(|x| &x.id).collect())
            || !ids(self.subscriptions.iter().map(|x| &x.input.id).collect())
            || !ids(self.mandates.iter().map(|x| &x.id).collect())
        {
            return Err("Quellkennungen fehlen, sind ungültig oder doppelt.".into());
        }
        Ok(())
    }
}

fn text(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 256 && !s.chars().any(char::is_control)
}

impl Contract {
    fn check(&self, date: Date, consumer: bool) -> Result<(), Error> {
        let d = &self.live;
        let terms = contract::Terms {
            consumer,
            start: self.starts_on,
            initial_months: d.initial_months,
            notice_months: d.notice_months,
            renews: d.renews,
        };
        contract::validate(&terms)
            .map_err(|_| "Vertragslaufzeit oder Kündigungsfrist ungültig.")?;
        if (d.state == "voided") != d.voided_on.is_some()
            || d.voided_on.is_some_and(|d| d > date)
            || self.ends_on.is_some_and(|v| v < self.starts_on)
            || d.approved_on
                .is_some_and(|v| v > date || d.summary_before_conclusion)
            || d.termination_received_on
                .is_some_and(|v| v > date || self.ends_on.is_none_or(|end| v > end))
            || d.termination_received_on.is_some() != d.termination_basis.is_some()
            || d.termination_rule.as_ref().is_some_and(|r| {
                d.termination_basis.is_none()
                    || !telco_core::rules::ALL.iter().any(|rule| rule.id == r)
            })
        {
            return Err("Vertragsdaten oder Kündigungsnachweis widersprechen einander.".into());
        }
        let effective = d.summary_before_conclusion || d.approved_on.is_some();
        let ended = self.ends_on.is_some_and(|end| end < date);
        let natural = (!d.renews)
            .then(|| contract::initial_term_end(&terms))
            .flatten();
        if self.ends_on.is_some() && self.ends_on != natural && d.termination_received_on.is_none()
        {
            return Err("Für das Vertragsende fehlt der Kündigungsnachweis.".into());
        }
        let valid = match d.state.as_str() {
            "effective" => {
                effective
                    && !ended
                    && natural.is_none_or(|n| n >= date || d.termination_received_on.is_some())
            }
            "ended" => effective && ended,
            "awaiting_approval" | "voided" => !effective && self.ends_on.is_none(),
            _ => false,
        };
        if !valid {
            return Err("Vertragsstatus und nachgewiesene Daten widersprechen einander.".into());
        }
        Ok(())
    }
}

impl Subscription {
    fn check(&self, date: Date, c: &Contract) -> Result<(), Error> {
        let input = &self.input;
        if !text(&self.live.product)
            || self
                .live
                .term_months
                .is_some_and(|v| !(1..=120).contains(&v))
            || input.slices.is_empty()
            || input.active_from.is_some_and(|v| {
                v < c.starts_on || v > date || input.ends_on.is_some_and(|end| end < v)
            })
            || c.ends_on
                .is_some_and(|end| input.ends_on.is_none_or(|v| v > end))
        {
            return Err("Anschlussdaten sind unvollständig oder widersprechen dem Vertrag.".into());
        }
        if let Some(on) = input.active_from
            && c.live.approved_on.is_some_and(|approved| approved > on)
        {
            return Err("Aktivierung vor Vertragsfreigabe.".into());
        }
        let mut slices: Vec<_> = input.slices.iter().collect();
        slices.sort_by_key(|p| p.from);
        if slices.iter().any(|p| {
            p.plan.trim().is_empty()
                || p.book_version.trim().is_empty()
                || p.to.is_some_and(|t| t <= p.from)
        }) || slices
            .windows(2)
            .any(|p| p[0].to.is_none_or(|t| t > p[1].from))
        {
            return Err("Tarifzuordnungen überlappen oder sind ungültig.".into());
        }
        let needs_state_date = matches!(self.live.state.as_str(), "restricted" | "voided");
        if needs_state_date != self.live.state_on.is_some()
            || self
                .live
                .state_on
                .is_some_and(|on| on > date || input.active_from.is_some_and(|active| on < active))
            || (c.live.state == "voided" && self.live.state != "voided")
        {
            return Err("Datum des Anschlussstatus fehlt oder ist widersprüchlich.".into());
        }
        let active = input.active_from.is_some();
        if active && !matches!(c.live.state.as_str(), "effective" | "ended") {
            return Err("Für die Aktivierung fehlt ein wirksamer Vertrag.".into());
        }
        let valid = match self.live.state.as_str() {
            "ordered" | "voided" => !active && input.ends_on.is_none(),
            "active" | "restricted" => {
                active && c.live.state == "effective" && input.ends_on.is_none()
            }
            "terminating" => {
                active
                    && input
                        .ends_on
                        .is_some_and(|end| end >= date && Some(end) == c.ends_on)
            }
            "ended" => active && input.ends_on.is_some_and(|end| end < date),
            _ => false,
        };
        if !valid {
            return Err(
                "Anschlussstatus und Aktivierungs- oder Enddatum widersprechen einander.".into(),
            );
        }
        Ok(())
    }
}

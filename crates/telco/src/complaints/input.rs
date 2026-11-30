//! The registry declares the expected population independently of owner returns.
use crate::input::Object;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use telco_core::period::date_str;
use time::Date;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    pub provider: String,
    #[serde(with = "date_str")]
    pub from: Date,
    #[serde(with = "date_str")]
    pub until: Date,
    pub timezone: String,
    pub ownership_policy: String,
    pub unit: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registry {
    pub format: String,
    pub scope: Object<Scope>,
    pub procedure: String,
    pub contact_origin: Option<String>,
    pub channels: Vec<Object<Channel>>,
    pub partitions: Vec<Object<Partition>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Channel {
    pub id: String,
    pub label: String,
    pub instructions: String,
    pub url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Partition {
    pub id: String,
    pub owner: String,
    pub population: String,
    pub channels: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Return {
    pub format: String,
    pub scope: Object<Scope>,
    pub partition: String,
    pub owner: String,
    pub population: String,
    pub channels: Vec<String>,
    pub disjoint_final_cases: bool,
    pub open_at_cutoff: u64,
    pub measures: Object<Measures>,
}

#[derive(Default, Copy, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Measure {
    pub closed_count: u64,
    pub elapsed_seconds_sum: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Measures {
    overall: Object<Measure>,
    quality: Object<Measure>,
    contract: Object<Measure>,
    billing: Object<Measure>,
}

impl Measures {
    pub fn ordered(&self) -> [Measure; 4] {
        [
            self.overall.0,
            self.quality.0,
            self.contract.0,
            self.billing.0,
        ]
    }

    fn valid(&self) -> bool {
        let overall = self.overall.0;
        self.ordered().iter().all(|m| {
            (m.closed_count > 0 || m.elapsed_seconds_sum == 0)
                && m.closed_count <= overall.closed_count
                && m.elapsed_seconds_sum <= overall.elapsed_seconds_sum
                && (m.closed_count != overall.closed_count
                    || m.elapsed_seconds_sum == overall.elapsed_seconds_sum)
        })
    }
}

fn text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn channel_ids(channels: &[String]) -> bool {
    (1..=128).contains(&channels.len())
        && channels.iter().all(|c| id(c))
        && channels.iter().collect::<BTreeSet<_>>().len() == channels.len()
}

fn https(value: &str) -> Result<Url, &'static str> {
    const BAD: &str = "complaints.contact-url";
    if !value.starts_with("https://") || !text(value, 2048) || value.contains(['\\', ' ']) {
        return Err(BAD);
    }
    let url = Url::parse(value).map_err(|_| BAD)?;
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
    {
        return Err(BAD);
    }
    Ok(url)
}

impl Registry {
    pub fn validate(&self) -> Result<(), &'static str> {
        let scope = &self.scope.0;
        if self.format != "telco.complaints-registry.v1"
            || !text(&scope.provider, 160)
            || !id(&scope.ownership_policy)
            || scope.from >= scope.until
            || scope.timezone != "Europe/Berlin"
            || scope.unit != "elapsed_seconds"
            || !text(&self.procedure, 4096)
            || !(1..=128).contains(&self.partitions.len())
            || !(1..=128).contains(&self.channels.len())
        {
            return Err("complaints.invalid-registry");
        }
        let origin = self.contact_origin.as_deref().map(https).transpose()?;
        if origin
            .as_ref()
            .is_some_and(|u| u.path() != "/" || u.fragment().is_some())
        {
            return Err("complaints.contact-origin");
        }
        let mut offered = BTreeSet::new();
        for Object(c) in &self.channels {
            if !id(&c.id)
                || !offered.insert(&c.id)
                || !text(&c.label, 100)
                || !text(&c.instructions, 2048)
            {
                return Err("complaints.invalid-channel");
            }
            if let Some(link) = &c.url {
                let url = https(link)?;
                if !origin
                    .as_ref()
                    .is_some_and(|site| site.origin() == url.origin())
                {
                    return Err("complaints.contact-origin");
                }
            }
        }
        let mut partitions = BTreeSet::new();
        let mut covered = BTreeSet::new();
        let mut populations = BTreeSet::new();
        for Object(p) in &self.partitions {
            if !id(&p.id) || !id(&p.owner) || !partitions.insert(&p.id) || !channel_ids(&p.channels)
            {
                return Err("complaints.invalid-partition");
            }
            if !id(&p.population) || !populations.insert(&p.population) {
                return Err("complaints.population-overlap");
            }
            covered.extend(&p.channels);
        }
        if covered != offered {
            return Err("complaints.channel-registry-mismatch");
        }
        Ok(())
    }
}

impl Return {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.format != "telco.complaints-return.v1"
            || !id(&self.partition)
            || !id(&self.population)
            || !id(&self.owner)
            || !channel_ids(&self.channels)
        {
            return Err("complaints.invalid-return");
        }
        if !self.measures.0.valid() {
            return Err("complaints.inconsistent-measures");
        }
        Ok(())
    }
}

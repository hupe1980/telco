//! Rating decisions for a German home subscription and ordinary outbound mobile service.
//! Network spend control is witnessed separately from retrospective billing.
use serde::{Deserialize, Serialize};
use time::Date;

mod assessment;
mod spending;

pub(crate) use assessment::assess;
pub(crate) use spending::{control, provision};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NetworkContext {
    serving_country: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    communication: Option<Communication>,
    access: Access,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination_country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spend_control: Option<spending::Receipt>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Communication {
    OrdinaryOutbound,
    ValueAdded,
    Incoming,
    Unknown,
}

impl NetworkContext {
    pub(crate) fn valid_codes(&self) -> bool {
        country_code(&self.serving_country)
            && self.destination_country.as_deref().is_none_or(country_code)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Access {
    Terrestrial,
    NonTerrestrial,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Classification {
    pub zone: &'static str,
    pub revision: &'static str,
    pub kind: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PolicyHold(&'static str);

impl PolicyHold {
    pub(crate) fn code(self) -> &'static str {
        self.0
    }
}

fn eu(country: &str) -> bool {
    matches!(
        country,
        "AT" | "BE"
            | "BG"
            | "HR"
            | "CY"
            | "CZ"
            | "DK"
            | "EE"
            | "FI"
            | "FR"
            | "DE"
            | "GR"
            | "HU"
            | "IE"
            | "IT"
            | "LV"
            | "LT"
            | "LU"
            | "MT"
            | "NL"
            | "PL"
            | "PT"
            | "RO"
            | "SK"
            | "SI"
            | "ES"
            | "SE"
    )
}

fn eea(country: &str) -> bool {
    eu(country) || matches!(country, "IS" | "LI" | "NO")
}

// The EU agreements with Ukraine and Moldova are bilateral. In particular an
// EU subscriber visiting Ukraine and calling Moldova cannot assume RLAH.
fn bilateral(day: Date, country: &str) -> bool {
    day.year() >= 2026 && matches!(country, "UA" | "MD")
}

fn country_code(value: &str) -> bool {
    value.len() == 2 && value.bytes().all(|c| c.is_ascii_uppercase())
}

pub(crate) fn classify(
    day: Date,
    network: &NetworkContext,
    unit: &str,
) -> Result<Classification, PolicyHold> {
    let revision = match day.year() {
        2025 => "mobile-de-2025",
        2026 => "mobile-de-2026",
        2027..=2028 => "mobile-de-2027",
        _ => return Err(PolicyHold("policy.date")),
    };
    match network.access {
        Access::NonTerrestrial => return Err(PolicyHold("network.outside-profile")),
        Access::Unknown => return Err(PolicyHold("network.unresolved")),
        Access::Terrestrial => {}
    }
    let serving = network.serving_country.as_str();
    if !country_code(serving) {
        return Err(PolicyHold("network.unresolved"));
    }
    if !eea(serving) && !bilateral(day, serving) {
        return Err(PolicyHold("network.outside-profile"));
    }
    let data = unit == "bytes";
    match (data, network.communication) {
        (true, None) | (false, Some(Communication::OrdinaryOutbound)) => {}
        (false, Some(Communication::ValueAdded | Communication::Incoming)) => {
            return Err(PolicyHold("destination.outside-profile"));
        }
        _ => return Err(PolicyHold("communication.unresolved")),
    }
    let destination = network.destination_country.as_deref();
    if !data && !destination.is_some_and(country_code) {
        return Err(PolicyHold("destination.unresolved"));
    }
    if data && destination.is_some() {
        return Err(PolicyHold("destination.unexpected"));
    }
    let zone = if serving == "DE" {
        match destination {
            None | Some("DE") => "domestic",
            Some(country) if eea(country) => "intra-eu",
            _ => return Err(PolicyHold("destination.outside-profile")),
        }
    } else {
        let covered = destination.is_none_or(|country| {
            (eea(serving) && eea(country))
                || (eu(serving) && bilateral(day, country))
                || (bilateral(day, serving) && (eu(country) || country == serving))
        });
        if !covered {
            return Err(PolicyHold("destination.outside-profile"));
        }
        "regulated-roaming"
    };
    let kind = match (unit, zone) {
        ("bytes", _) => None,
        ("seconds", "intra-eu") => Some("calls-eu"),
        ("messages", "intra-eu") => Some("sms-eu"),
        ("seconds", _) => Some("calls-de"),
        ("messages", _) => Some("sms"),
        _ => return Err(PolicyHold("unit.unknown")),
    };
    Ok(Classification {
        zone,
        revision,
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::date;

    fn network(serving: &str, destination: &str) -> NetworkContext {
        serde_json::from_value(json!({"access":"terrestrial","communication":"ordinary-outbound","serving_country":serving,"destination_country":destination})).unwrap()
    }

    #[test]
    fn visited_network_and_event_date_determine_the_tariff() {
        let day = date!(2026 - 01 - 01);
        assert_eq!(
            classify(day, &network("DE", "FR"), "seconds").unwrap().kind,
            Some("calls-eu")
        );
        assert_eq!(
            classify(day, &network("FR", "FR"), "seconds").unwrap().kind,
            Some("calls-de")
        );
        assert_eq!(
            classify(day, &network("DE", "NO"), "messages")
                .unwrap()
                .kind,
            Some("sms-eu")
        );
        assert!(classify(date!(2025 - 12 - 31), &network("UA", "DE"), "seconds").is_err());
        assert_eq!(
            classify(day, &network("UA", "DE"), "seconds").unwrap().zone,
            "regulated-roaming"
        );
        assert!(classify(day, &network("UA", "MD"), "seconds").is_err());
        assert!(classify(day, &network("DE", "MD"), "seconds").is_err());
        let mut unknown = network("FR", "DE");
        unknown.communication = None;
        assert_eq!(
            classify(day, &unknown, "seconds").unwrap_err().code(),
            "communication.unresolved"
        );
        unknown.communication = Some(Communication::ValueAdded);
        assert_eq!(
            classify(day, &unknown, "seconds").unwrap_err().code(),
            "destination.outside-profile"
        );
        let mut satellite = network("FR", "DE");
        satellite.access = Access::NonTerrestrial;
        assert!(classify(day, &satellite, "seconds").is_err());
        assert!(classify(date!(2029 - 01 - 01), &network("DE", "FR"), "seconds").is_err());
    }
}

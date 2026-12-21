//! The operator, the customer letters and the sentences the account system prints.
//!
//! telco issues no invoice: the account system does. telco words its own letters
//! ([`renewal_notice`]) and the texts a bill must carry about its contracts, such as
//! [`objection_right`]. Every German sentence is written here; renderers only print.
//!
//! ```
//! use telco_core::document::{Address, Operator};
//!
//! let operator = Operator {
//!     name: "Stadtwerke Musterstadt GmbH".into(),
//!     address: Address::de("Am Werk 1", "12345", "Musterstadt"),
//!     phone: "0800 1234567".into(),
//!     email: "service@stadtwerke.example".into(),
//!     web: "www.stadtwerke.example".into(),
//!     agent: None,
//!     register: None,
//!     accent: None,
//! };
//! assert!(operator.validate().is_ok());
//!
//! let mut abroad = operator.clone();
//! abroad.address.country = "AT".into();
//! // An operator abroad must name a domestic agent for service (§ 62 Abs. 1 Nr. 3 TKG).
//! assert_eq!(abroad.validate().unwrap_err().at.as_deref(), Some("agent"));
//! ```

use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use crate::contract::{self, Salutation, Terms};
use crate::period::{date_str, german, opt_date_str};
use crate::refusal::{Refusal, codes};
use crate::rules;

/// A postal address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    /// Street and number.
    pub street: String,
    /// Postcode.
    pub postcode: String,
    /// City.
    pub city: String,
    /// ISO 3166 alpha-2 country code.
    #[serde(default = "de")]
    pub country: String,
}

fn de() -> String {
    "DE".to_owned()
}

impl Address {
    /// A German address.
    pub fn de(street: &str, postcode: &str, city: &str) -> Self {
        Self {
            street: street.to_owned(),
            postcode: postcode.to_owned(),
            city: city.to_owned(),
            country: de(),
        }
    }

    /// The address as lines: street, then postcode and city, then the country if not DE.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            self.street.clone(),
            format!("{} {}", self.postcode, self.city),
        ];
        if self.country != "DE" {
            lines.push(self.country.clone());
        }
        lines
    }

    fn check(&self, at: &str) -> Result<(), Refusal> {
        for (field, value) in [
            ("street", &self.street),
            ("postcode", &self.postcode),
            ("city", &self.city),
        ] {
            if value.trim().is_empty() {
                return Err(operator_refusal(&format!("{at}.{field}"), "is empty"));
            }
        }
        if self.country.len() != 2 || !self.country.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(operator_refusal(
                &format!("{at}.country"),
                "is not an ISO 3166 alpha-2 code",
            ));
        }
        Ok(())
    }
}

/// A domestic agent for service, for an operator abroad (§ 62 Abs. 1 Nr. 3 TKG).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Name.
    pub name: String,
    /// Address in Germany.
    pub address: Address,
}

/// The operator as its letters name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operator {
    /// Legal name.
    pub name: String,
    /// The summonable address.
    pub address: Address,
    /// A national landline number or a free hotline.
    pub phone: String,
    /// Email address.
    pub email: String,
    /// Website.
    pub web: String,
    /// Agent for service, required when the address is abroad.
    #[serde(default)]
    pub agent: Option<Agent>,
    /// Commercial register and managing directors, as one line.
    #[serde(default)]
    pub register: Option<String>,
    /// The brand colour as `#rrggbb`.
    #[serde(default)]
    pub accent: Option<String>,
}

fn operator_refusal(at: &str, what: &str) -> Refusal {
    Refusal::new(codes::OPERATOR, format!("the operator's {at} {what}"))
        .at(at)
        .rule(rules::TKG_62_1_CONTENT.id)
}

impl Operator {
    /// Checks what a customer must be able to read: name, summonable address, phone, email,
    /// website, and an agent for service when abroad (§ 62 Abs. 1 TKG).
    pub fn validate(&self) -> Result<(), Refusal> {
        for (field, value) in [
            ("name", &self.name),
            ("phone", &self.phone),
            ("web", &self.web),
        ] {
            if value.trim().is_empty() {
                return Err(operator_refusal(field, "is empty"));
            }
        }
        if !plausible_email(&self.email) {
            return Err(operator_refusal("email", "is not an email address"));
        }
        self.address.check("address")?;
        match &self.agent {
            None if self.address.country != "DE" => {
                return Err(operator_refusal(
                    "agent",
                    "is missing: an operator abroad must name an agent for service in Germany",
                ));
            }
            Some(agent) => {
                if agent.name.trim().is_empty() {
                    return Err(operator_refusal("agent.name", "is empty"));
                }
                agent.address.check("agent.address")?;
                if agent.address.country != "DE" {
                    return Err(operator_refusal("agent.address.country", "is not DE"));
                }
            }
            None => {}
        }
        if let Some(accent) = &self.accent {
            let hex = accent.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(operator_refusal("accent", "is not a colour like #0a5c8a"));
            }
        }
        Ok(())
    }
}

fn plausible_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !s.chars().any(char::is_whitespace)
}

/// Who receives a letter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    /// Name as on the contract.
    pub name: String,
    /// Postal address.
    pub address: Address,
    /// Whether the customer is a consumer.
    pub consumer: bool,
    /// „Sie" or „du".
    pub salutation: Salutation,
    /// The customer number.
    pub customer_number: String,
}

/// Measured consumption and the agreed volume of one dated tariff allowance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeStatement {
    /// Subscription reference.
    pub subscription: String,
    /// Allowance identifier in the tariff.
    pub allowance: String,
    /// Customer-facing tariff label.
    pub label: String,
    /// First applicable day within the month.
    #[serde(with = "date_str")]
    pub from: Date,
    /// Last applicable day within the month.
    #[serde(with = "date_str")]
    pub to: Date,
    /// Consumed share in percent, rounded down to tenths.
    pub percent: String,
    /// Last contiguous day for which all feeds were confirmed when measured.
    #[serde(default, with = "opt_date_str")]
    pub coverage_through: Option<Date>,
    /// Actual bytes, in exact decimal notation.
    pub used_bytes: String,
    /// Contractual bytes, in exact decimal notation.
    pub agreed_bytes: String,
}

/// The right to object that every bill states. It has no date: the account system sets the
/// day of issue.
pub fn objection_right(you: Salutation) -> String {
    format!(
        "{} gegen einzelne Forderungen dieser Rechnung begründete Einwendungen erheben (§ 62 Abs. 4 TKG), und zwar innerhalb von acht Wochen nach Zugang (§ 67 Abs. 2 TKG)",
        you.pick("Sie können", "Du kannst")
    )
}

/// A letter to a customer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Letter {
    /// What letter.
    pub kind: String,
    /// Its date.
    #[serde(with = "date_str")]
    pub date: Date,
    /// The sender.
    pub operator: Operator,
    /// The recipient.
    pub recipient: Recipient,
    /// Subject line.
    pub subject: String,
    /// The one next action, first.
    pub opening: String,
    /// Key dates as label and value.
    pub facts: Vec<(String, String)>,
    /// The body.
    pub paragraphs: Vec<String>,
    /// Greeting at the end.
    pub closing: String,
    /// The rules the letter fulfils.
    pub rules: Vec<String>,
}

/// The renewal notice of § 56 Abs. 3 Satz 2 TKG for a consumer contract that renews
/// tacitly: the renewal, how to prevent it, and the right to cancel afterwards.
///
/// Refused for business contracts, contracts that do not renew, terminated contracts and
/// once the last day to cancel has passed.
pub fn renewal_notice(
    operator: &Operator,
    recipient: &Recipient,
    terms: &Terms,
    terminated: bool,
    today: Date,
) -> Result<Letter, Refusal> {
    operator.validate()?;
    let refuse = |why: &str| {
        Refusal::new(codes::LETTER_NOT_APPLICABLE, why.to_owned()).rule(rules::TKG_56_3_NOTICE.id)
    };
    if !terms.consumer {
        return Err(refuse(
            "the renewal notice is owed to consumers; this is a business contract",
        ));
    }
    if !terms.renews || terms.initial_months == 0 {
        return Err(refuse(
            "the contract does not renew tacitly, so there is nothing to notify",
        ));
    }
    if terminated {
        return Err(refuse("the contract is terminated; it will not renew"));
    }
    let (Some(end), Some(last)) = (
        contract::initial_term_end(terms),
        contract::last_day_to_cancel(terms),
    ) else {
        return Err(refuse("the contract has no initial term end"));
    };
    if today > last {
        return Err(refuse(
            "the last day to cancel has passed; the contract renews",
        ));
    }
    let you = recipient.salutation;
    let opening = format!(
        "{} {} Vertrag nicht verlängern {}, muss {} Kündigung spätestens am {} bei uns eingehen.",
        you.pick("Wenn Sie", "Wenn du"),
        you.pick("Ihren", "deinen"),
        you.pick("möchten", "möchtest"),
        you.pick("Ihre", "deine"),
        german(last)
    );
    let paragraphs = vec![
        format!(
            "{} Mindestvertragslaufzeit endet am {}. Ohne Kündigung verlängert sich der Vertrag danach stillschweigend auf unbestimmte Zeit.",
            you.pick("Ihre", "Deine"),
            german(end)
        ),
        format!(
            "{} die Verlängerung verhindern, indem {} rechtzeitig {}. Die Kündigung kostet nichts.",
            you.pick("Sie können", "Du kannst"),
            you.pick("Sie", "du"),
            you.pick("kündigen", "kündigst")
        ),
        format!(
            "Nach der Verlängerung {} den Vertrag jederzeit mit einer Frist von einem Monat kündigen, ebenfalls ohne Kosten.",
            you.pick("können Sie", "kannst du")
        ),
        format!(
            "Fragen? {} {} unter {}, per E-Mail an {} oder auf {}.",
            you.pick("Sie erreichen", "Du erreichst"),
            "uns",
            operator.phone,
            operator.email,
            operator.web
        ),
    ];
    let notice = if terms.notice_months == 1 {
        "1 Monat".to_owned()
    } else {
        format!("{} Monate", terms.notice_months)
    };
    Ok(Letter {
        kind: "renewal-notice".to_owned(),
        date: today,
        operator: operator.clone(),
        recipient: recipient.clone(),
        subject: format!(
            "{} Vertrag verlängert sich am {}",
            you.pick("Ihr", "Dein"),
            german(end + Duration::days(1))
        ),
        opening,
        facts: vec![
            ("Vertragsbeginn".to_owned(), german(terms.start)),
            ("Mindestvertragslaufzeit bis".to_owned(), german(end)),
            ("Kündigungsfrist".to_owned(), notice),
            ("Kündigung muss eingehen bis".to_owned(), german(last)),
            (
                "Danach".to_owned(),
                "unbefristet, jederzeit mit 1 Monat kündbar".to_owned(),
            ),
        ],
        paragraphs,
        closing: "Freundliche Grüße".to_owned(),
        rules: vec![
            rules::TKG_56_3_NOTICE.id.to_owned(),
            rules::TKG_56_3_RENEWED.id.to_owned(),
        ],
    })
}

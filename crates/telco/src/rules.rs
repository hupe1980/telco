//! The catalogue of legal rules the rating core enforces, each with its source.
//!
//! Every rule id that appears in this crate is listed here; the repository's
//! citation check fails the build otherwise.

use rust_decimal::Decimal;
use serde::Serialize;

/// A rule that exists because a law or regulation says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rule {
    /// Stable id naming the instrument and article.
    pub id: &'static str,
    /// What the rule says, in one line.
    pub title: &'static str,
    /// The primary source.
    pub source: &'static str,
}

/// Regulation (EU) 2015/2120 Art. 5a: retail prices for regulated intra-EU
/// communications may not exceed €0.19 per minute and €0.06 per SMS, excluding VAT.
pub const EU_INTRA_EU_CAP: Rule = Rule {
    id: "EU-2015-2120-5a-cap",
    title: "Intra-EU calls at most 0.19 EUR/min and SMS at most 0.06 EUR, excluding VAT",
    source: "https://eur-lex.europa.eu/eli/reg/2015/2120/oj/eng",
};

/// The intra-EU call cap per minute, excluding VAT.
pub const EU_CAP_CALL_PER_MINUTE: Decimal = Decimal::from_parts(19, 0, 0, false, 2);

/// The intra-EU SMS cap per message, excluding VAT.
pub const EU_CAP_SMS: Decimal = Decimal::from_parts(6, 0, 0, false, 2);

const TKG_54: &str = "https://www.gesetze-im-internet.de/tkg_2021/__54.html";
const TKG_56: &str = "https://www.gesetze-im-internet.de/tkg_2021/__56.html";
const TKG_66: &str = "https://www.gesetze-im-internet.de/tkg_2021/__66.html";
const BGB_188: &str = "https://www.gesetze-im-internet.de/bgb/__188.html";
const BGB_309: &str = "https://www.gesetze-im-internet.de/bgb/__309.html";
const TKTV_4: &str = "https://www.gesetze-im-internet.de/tktransparenzv/__4.html";
const TKG_62: &str = "https://www.gesetze-im-internet.de/tkg_2021/__62.html";
const TKG_67: &str = "https://www.gesetze-im-internet.de/tkg_2021/__67.html";
const USTG_14: &str = "https://www.gesetze-im-internet.de/ustg_1980/__14.html";

/// § 56 Abs. 1 TKG: a consumer contract's initial term is at most 24 months.
pub const TKG_56_1_TERM: Rule = Rule {
    id: "DE-TKG-56-1-term",
    title: "Consumer initial term at most 24 months",
    source: TKG_56,
};

/// § 56 Abs. 3 TKG: after tacit renewal, terminable any time with one month's notice.
pub const TKG_56_3_RENEWED: Rule = Rule {
    id: "DE-TKG-56-3-renewed",
    title: "After tacit renewal, terminable at any time with one month's notice",
    source: TKG_56,
};

/// § 309 Nr. 9 lit. c BGB: notice before the end of the initial term at most one month.
pub const BGB_309_9_C_NOTICE: Rule = Rule {
    id: "DE-BGB-309-9-c-notice",
    title: "Consumer notice before the end of the initial term at most one month",
    source: BGB_309,
};

/// § 309 Nr. 9 lit. b BGB: tacit renewal only into an indefinite contract.
pub const BGB_309_9_B_RENEWAL: Rule = Rule {
    id: "DE-BGB-309-9-b-renewal",
    title: "Tacit renewal only into an indefinite contract with at most one month's notice",
    source: BGB_309,
};

/// §§ 187, 188 BGB: how periods in months are counted.
pub const BGB_188_MONTHS: Rule = Rule {
    id: "DE-BGB-188-months",
    title: "Periods in months end on the corresponding day, or the last day of the month",
    source: BGB_188,
};

/// § 54 Abs. 3 TKG: a summary after conclusion makes the contract effective only on
/// approval in text form.
pub const TKG_54_3_APPROVAL: Rule = Rule {
    id: "DE-TKG-54-3-approval",
    title: "Contract effective only after text-form approval of a late contract summary",
    source: TKG_54,
};

/// § 66 Abs. 3 TKG: an add-on must not extend the bundle's term without consent.
pub const TKG_66_3_ADDON: Rule = Rule {
    id: "DE-TKG-66-3-addon",
    title: "Add-ons do not extend the term without the customer's express consent",
    source: TKG_66,
};

/// TK-TransparenzV § 4: contract dates on every consumer bill.
pub const TKTV_4_BLOCK: Rule = Rule {
    id: "DE-TKTV-4-block",
    title: "Bills show contract start, minimum-term end, notice period and last day to cancel",
    source: TKTV_4,
};

/// § 62 Abs. 1 TKG: a bill names the services, the provider's name and summonable
/// address, a landline or free hotline, email and website.
pub const TKG_62_1_CONTENT: Rule = Rule {
    id: "DE-TKG-62-1-content",
    title: "Bills name the services and the provider's address, phone, email and website",
    source: TKG_62,
};

/// § 62 Abs. 4 TKG: a bill states the right to raise reasoned objections to single items.
pub const TKG_62_4_OBJECTION: Rule = Rule {
    id: "DE-TKG-62-4-objection",
    title: "Bills state the right to object to individual items",
    source: TKG_62,
};

/// § 67 Abs. 2 TKG: a bill may be objected to within eight weeks of receipt.
pub const TKG_67_2_EIGHT_WEEKS: Rule = Rule {
    id: "DE-TKG-67-2-eight-weeks",
    title: "Objections within eight weeks of receiving the bill",
    source: TKG_67,
};

/// § 56 Abs. 3 Satz 2 TKG: before a tacit renewal the provider points out, on a durable
/// medium, the renewal, how to prevent it and the right to cancel afterwards.
pub const TKG_56_3_NOTICE: Rule = Rule {
    id: "DE-TKG-56-3-notice",
    title: "A renewal notice on a durable medium before a tacit renewal",
    source: TKG_56,
};

/// § 14 Abs. 4 UStG: the mandatory content of an invoice (names and addresses, tax number,
/// date, sequential number, service and its time, amounts per rate).
pub const USTG_14_4_FIELDS: Rule = Rule {
    id: "DE-USTG-14-4-fields",
    title: "Invoices carry the mandatory fields of § 14 Abs. 4 UStG",
    source: USTG_14,
};

/// Every rule, for documentation and the citation check.
pub const ALL: &[Rule] = &[
    EU_INTRA_EU_CAP,
    TKG_56_1_TERM,
    TKG_56_3_RENEWED,
    BGB_309_9_C_NOTICE,
    BGB_309_9_B_RENEWAL,
    BGB_188_MONTHS,
    TKG_54_3_APPROVAL,
    TKG_66_3_ADDON,
    TKTV_4_BLOCK,
    TKG_62_1_CONTENT,
    TKG_62_4_OBJECTION,
    TKG_67_2_EIGHT_WEEKS,
    TKG_56_3_NOTICE,
    USTG_14_4_FIELDS,
];

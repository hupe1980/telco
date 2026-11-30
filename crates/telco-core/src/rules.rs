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

/// Roaming data spending safeguards and the consumer's decision to continue.
pub const EU_ROAMING_SPEND: Rule = Rule {
    id: "EU-2022-612-14-data-spend",
    title: "Data roaming has a spending limit, warnings and explicit continuation",
    source: "https://eur-lex.europa.eu/eli/reg/2022/612/oj/eng/pdf",
};

/// Minimum data entitlement for an open bundle using the dated wholesale cap.
pub const EU_OPEN_BUNDLE: Rule = Rule {
    id: "EU-2016-2286-4-open-bundle",
    title: "An open bundle has a minimum roaming volume at the domestic retail price",
    source: "https://eur-lex.europa.eu/eli/reg_impl/2016/2286/2019-03-13/eng/pdf",
};

/// Warning and response period before any permanent-roaming surcharge.
pub const EU_ROAMING_ALERT: Rule = Rule {
    id: "EU-2016-2286-5-fair-use-alert",
    title: "A permanent-roaming review requires evidence, warning and a response period",
    source: "https://eur-lex.europa.eu/eli/reg_impl/2016/2286/2019-03-13/eng/pdf",
};

/// Unit ceilings applied to the roaming fair-use calculation.
pub const EU_ROAMING_CAPS: Rule = Rule {
    id: "EU-2022-612-8-surcharge-caps",
    title: "Roaming surcharge ceilings use the applicable wholesale rates",
    source: "https://eur-lex.europa.eu/eli/reg/2022/612/oj/eng/pdf",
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

/// § 9 `TKTransparenzV`: measured share, closing figures and the optional 80% notice.
pub const TKTV_9_VOLUME: Rule = Rule {
    id: "DE-TKTV-9-volume",
    title: "Limited-volume consumers receive usage information and the optional 80% notice",
    source: "https://www.gesetze-im-internet.de/tktransparenzv/__9.html",
};

/// § 10 Abs. 1 `TKTransparenzV`: free warnings of abnormal or excessive usage.
pub const TKTV_10_WARNING: Rule = Rule {
    id: "DE-TKTV-10-warning",
    title: "Consumers receive free warnings of abnormal or excessive consumption",
    source: "https://www.gesetze-im-internet.de/tktransparenzv/__10.html",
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

/// Compensation for each full day of an eligible complete service outage.
pub const TKG_58_3_OUTAGE: Rule = Rule {
    id: "DE-TKG-58-3-outage",
    title: "Compensation for a complete outage after two calendar days",
    source: "https://www.gesetze-im-internet.de/tkg_2021/__58.html",
};

/// Section 58(3) schedule in force for reports received from this date.
pub const TKG_58_3_EFFECTIVE: time::Date = time::macros::date!(2021 - 12 - 01);

/// Award for verified complete days at a constant gross monthly fee, in euro cents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutageCompensation {
    /// Complete days at the greater of €5 or 10% (days three and four).
    pub first_band_days: i64,
    /// Complete days at the greater of €10 or 20% (day five onwards).
    pub later_band_days: i64,
    /// Award before the same-outage reduction, rounded once.
    pub gross_cents: i64,
    /// Amount of the verified reduction offset against this award.
    pub reduction_applied_cents: i64,
    /// Remaining entitlement after the offset.
    pub net_cents: i64,
}

/// Value a continuous complete outage through the inclusive last completed civil date.
/// The provider's receipt date is day zero. The caller establishes eligibility.
#[must_use]
pub fn outage_compensation(
    reported: time::Date,
    through: time::Date,
    monthly_fee: i64,
    reduction: i64,
) -> Option<OutageCompensation> {
    if reported < TKG_58_3_EFFECTIVE || through < reported || monthly_fee < 0 || reduction < 0 {
        return None;
    }
    let days = (through - reported).whole_days();
    let first_band_days = (days - 2).clamp(0, 2);
    let later_band_days = (days - 4).max(0);
    // One tenth of a cent represents both percentage bands exactly.
    let first_rate = i128::from(monthly_fee).max(5_000);
    let tenths = (i128::from(first_band_days) + 2 * i128::from(later_band_days)) * first_rate;
    let gross_cents = i64::try_from((tenths + 5) / 10).ok()?;
    let reduction_applied_cents = reduction.min(gross_cents);
    Some(OutageCompensation {
        first_band_days,
        later_band_days,
        gross_cents,
        reduction_applied_cents,
        net_cents: gross_cents - reduction_applied_cents,
    })
}

/// Running estimate using the same schedule as the reviewed award.
#[must_use]
pub fn outage_estimate_cents(
    reported: time::Date,
    through: time::Date,
    monthly_fee: i64,
    reduction: i64,
) -> Option<i64> {
    outage_compensation(reported, through, monthly_fee, reduction).map(|award| award.net_cents)
}

/// The missed service or installation appointment rule effective with the 2021 TKG.
pub const TKG_58_4_APPOINTMENT: Rule = Rule {
    id: "DE-TKG-58-4-appointment",
    title: "Compensation for an agreed service or installation appointment missed by the provider",
    source: "https://www.gesetze-im-internet.de/tkg_2021/__58.html",
};

/// First incident date covered by the 2021 missed-appointment rule.
pub const TKG_58_4_EFFECTIVE: time::Date = time::macros::date!(2021 - 12 - 01);

/// Compensation for one eligible missed appointment with a verified fixed monthly fee.
/// The incident date selects the law. Round once, after comparing the two amounts.
#[must_use]
pub fn missed_appointment(on: time::Date, monthly_fee: Decimal) -> Option<Decimal> {
    if on < TKG_58_4_EFFECTIVE
        || monthly_fee.is_sign_negative()
        || monthly_fee > crate::money::MAX_AMOUNT
        || monthly_fee.round_dp(2) != monthly_fee
    {
        return None;
    }
    Some(crate::money::round_line(
        (monthly_fee / Decimal::from(5)).max(Decimal::TEN),
    ))
}

/// Every rule, for documentation and the citation check.
pub const ALL: &[Rule] = &[
    TKG_58_3_OUTAGE,
    TKG_58_4_APPOINTMENT,
    EU_INTRA_EU_CAP,
    EU_ROAMING_SPEND,
    EU_OPEN_BUNDLE,
    EU_ROAMING_ALERT,
    EU_ROAMING_CAPS,
    TKG_56_1_TERM,
    TKG_56_3_RENEWED,
    BGB_309_9_C_NOTICE,
    BGB_309_9_B_RENEWAL,
    BGB_188_MONTHS,
    TKG_54_3_APPROVAL,
    TKG_66_3_ADDON,
    TKTV_4_BLOCK,
    TKTV_9_VOLUME,
    TKTV_10_WARNING,
    TKG_62_1_CONTENT,
    TKG_62_4_OBJECTION,
    TKG_67_2_EIGHT_WEEKS,
    TKG_56_3_NOTICE,
    USTG_14_4_FIELDS,
];

#[cfg(test)]
mod appointment_tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn the_incident_date_selects_the_floor_or_fixed_fee_percentage() {
        let on = date!(2021 - 12 - 01);
        for (fee, award) in [
            (0, 1000),
            (4999, 1000),
            (5000, 1000),
            (6000, 1200),
            (6003, 1201),
        ] {
            assert_eq!(
                missed_appointment(on, Decimal::new(fee, 2)),
                Some(Decimal::new(award, 2))
            );
        }
        assert!(missed_appointment(date!(2021 - 11 - 30), Decimal::TEN).is_none());
        assert!(missed_appointment(on, -Decimal::ONE).is_none());
    }
}

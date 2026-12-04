//! Money: exact decimals, one rounding per bill line, German formatting.

use rust_decimal::{Decimal, RoundingStrategy};

/// The largest absolute amount a book may state: 10¹² €.
pub const MAX_AMOUNT: Decimal = Decimal::from_parts(0xD4A5_1000, 0xE8, 0, false, 0);

/// Parses an amount string such as `"49.99"` or `"-30.00"` exactly.
///
/// Refuses exponents, more than ten decimal places and magnitudes above
/// [`MAX_AMOUNT`].
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::parse_amount;
///
/// assert_eq!(parse_amount("49.99"), Ok(Decimal::new(4999, 2)));
/// assert!(parse_amount("1e3").is_err());
/// assert!(parse_amount("49,99").is_err());
/// ```
pub fn parse_amount(s: &str) -> Result<Decimal, String> {
    let s = s.trim();
    if s.contains(['e', 'E']) {
        return Err(format!("„{s}“ uses an exponent; write the digits"));
    }
    if s.contains(',') {
        return Err(format!(
            "„{s}“ uses a comma; write the decimal point, e.g. 49.99"
        ));
    }
    let d = Decimal::from_str_exact(s).map_err(|_| format!("„{s}“ is not an amount"))?;
    if d.scale() > 10 {
        return Err(format!("„{s}“ has more than ten decimal places"));
    }
    if d.abs() > MAX_AMOUNT {
        return Err(format!("„{s}“ exceeds 10¹²"));
    }
    Ok(d)
}

/// Rounds a line amount once to the cent, half away from zero (kaufmännisch).
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::round_line;
///
/// assert_eq!(round_line(Decimal::new(24995, 3)), Decimal::new(2500, 2));
/// assert_eq!(round_line(Decimal::new(-24995, 3)), Decimal::new(-2500, 2));
/// ```
pub fn round_line(amount: Decimal) -> Decimal {
    let mut r = amount.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    r.rescale(2);
    r
}

/// An amount as whole cents, exactly, for a payment, a wallet or a ledger that counts
/// minor units. `None` when the amount has a non-zero digit past the cent or is out of
/// range: a fraction of a cent is refused, never truncated.
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::minor_units;
///
/// assert_eq!(minor_units(Decimal::new(-1230, 2)), Some(-1230));
/// assert_eq!(minor_units(Decimal::new(5, 0)), Some(500));
/// assert_eq!(minor_units(Decimal::new(10005, 3)), None);
/// ```
pub fn minor_units(amount: Decimal) -> Option<i64> {
    let exact = billing::Amount::<5>::from_decimal(amount).ok()?;
    billing::AmountScale::EN16931.minor_units(exact).ok()
}

/// VAT on a net sum at `rate` percent: `round(net × rate / 100)` to the cent, half away
/// from zero, exactly once. `None` when the net or the rate is out of range.
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::vat_on_net;
///
/// assert_eq!(vat_on_net(Decimal::new(5039, 2), Decimal::new(19, 0)), Some(Decimal::new(957, 2)));
/// assert_eq!(vat_on_net(Decimal::new(-5039, 2), Decimal::new(19, 0)), Some(Decimal::new(-957, 2)));
/// assert_eq!(vat_on_net(Decimal::new(5039, 2), Decimal::ZERO), Some(Decimal::new(0, 2)));
/// ```
pub fn vat_on_net(net: Decimal, rate: Decimal) -> Option<Decimal> {
    let scale = billing::AmountScale::EN16931;
    if rate.is_zero() {
        return scale.round(Decimal::ZERO).ok();
    }
    let base = billing::Amount::<5>::from_decimal(net).ok()?;
    let vat = billing::Vat::standard(billing::Percent::new(rate)).ok()?;
    scale.decimal(vat.tax(base, scale).ok()?).ok()
}

/// The net of each gross line of one VAT rate, to the cent: together they are exactly
/// the net that extracting VAT from the lines' sum leaves, each within a cent of its own
/// exact share (largest remainder). Lines may be negative, as a discount is. `None` when
/// a line has a fraction of a cent or the rate is out of range.
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::gross_line_nets;
///
/// let gross = [Decimal::new(4999, 2), Decimal::new(499, 2), Decimal::new(-500, 2)];
/// let nets = gross_line_nets(&gross, Decimal::new(19, 0)).unwrap();
/// assert_eq!(nets, [Decimal::new(4201, 2), Decimal::new(419, 2), Decimal::new(-420, 2)]);
/// ```
pub fn gross_line_nets(gross: &[Decimal], rate: Decimal) -> Option<Vec<Decimal>> {
    let scale = billing::AmountScale::EN16931;
    if rate.is_zero() {
        return gross.iter().map(|g| scale.round(*g).ok()).collect();
    }
    let vat = billing::Vat::standard(billing::Percent::new(rate)).ok()?;
    let (nets, _) = billing::split_gross_lines(gross, &vat, scale).ok()?;
    nets.into_iter().map(|n| scale.decimal(n).ok()).collect()
}

/// German money: `1.234,56 €`, `−30,00 €`.
///
/// ```
/// use rust_decimal::Decimal;
/// use telco_core::money::eur;
///
/// assert_eq!(eur(Decimal::new(123456, 2)), "1.234,56 €");
/// assert_eq!(eur(Decimal::new(-3000, 2)), "−30,00 €");
/// ```
pub fn eur(amount: Decimal) -> String {
    format!("{} €", german_number(round_line(amount), 2))
}

/// A price per unit in German, with as many decimals as it has (at least two):
/// `0,19 €`, `0,0119 €`.
pub fn eur_price(amount: Decimal) -> String {
    let dp = amount.normalize().scale().max(2);
    format!("{} €", german_number(amount, dp))
}

/// A decimal in German notation with `dp` places and thousands separators.
pub fn german_number(value: Decimal, dp: u32) -> String {
    let mut v = value.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero);
    v.rescale(dp);
    let s = v.abs().to_string();
    let (int, frac) = s.split_once('.').map_or((s.as_str(), ""), |(a, b)| (a, b));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(c);
    }
    let sign = if v.is_sign_negative() && !v.is_zero() {
        "−"
    } else {
        ""
    };
    if frac.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped},{frac}")
    }
}

/// Serde for a money amount on a bill as a string with exactly two decimals (`"5.00"`),
/// the form a bill, an e-invoice and a ledger use.
pub mod cents {
    use rust_decimal::Decimal;
    use serde::{Deserializer, Serializer};

    /// Serializes with two decimals.
    pub fn serialize<S: Serializer>(d: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&super::round_line(*d))
    }

    /// Deserializes exactly.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        super::dec_str::deserialize(d)
    }
}

/// Serializes an optional money amount with two decimals, or `null`.
pub mod opt_cents {
    use rust_decimal::Decimal;
    use serde::Serializer;

    /// Serializes with two decimals, or `null`.
    #[allow(clippy::ref_option, reason = "serde's `with` passes a reference")]
    pub fn serialize<S: Serializer>(d: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
        match d {
            Some(d) => s.collect_str(&super::round_line(*d)),
            None => s.serialize_none(),
        }
    }
}

/// Serde for `Decimal` as a normalized string, so serialized output never passes
/// through a float.
pub mod dec_str {
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    /// Serializes as a string.
    pub fn serialize<S: Serializer>(d: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&d.normalize())
    }

    /// Deserializes from a string, exactly and at full precision (stored charges carry
    /// unrounded amounts); price books parse their amounts with [`super::parse_amount`].
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let s = String::deserialize(d)?;
        if s.contains(['e', 'E']) {
            return Err(serde::de::Error::custom("an amount with an exponent"));
        }
        Decimal::from_str_exact(&s).map_err(serde::de::Error::custom)
    }
}

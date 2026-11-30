//! Check the figures shown on the operator edge before admitting inference.
use rust_decimal::Decimal;
use serde_json::Value;

fn cents(value: &Value) -> Option<i128> {
    let n = Decimal::from_str_exact(value.as_str()?).ok()?.normalize();
    let shift = 2_u32.checked_sub(n.scale())?;
    n.mantissa().checked_mul(10_i128.pow(shift))
}

pub(super) fn verify(evidence: &Value, totals: &Value, rows: &[Value]) -> Option<i128> {
    let movement = rows.iter().try_fold(0_i128, |sum, row| {
        let delta = cents(&row["after"])?.checked_sub(cents(&row["before"])?)?;
        if delta != cents(&row["delta"])? || delta == 0 {
            return None;
        }
        sum.checked_add(delta)
    })?;
    let tax = match (
        evidence["prices"].as_str()?,
        totals.get("additional_vat_delta")?,
    ) {
        ("gross", Value::Null) => 0_i128,
        ("net", value) => cents(value)?,
        _ => return None,
    };
    let difference =
        cents(&totals["current_gross"])?.checked_sub(cents(&totals["previous_gross"])?)?;
    (movement == cents(&totals["position_delta"])?
        && movement.checked_add(tax)? == difference
        && difference == cents(&evidence["gross_delta"])?)
    .then_some(difference)
}

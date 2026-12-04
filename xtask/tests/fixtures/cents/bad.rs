// Must fail `check-cents`: each function makes cents by hand.
// A comment that mentions * Decimal::ONE_HUNDRED is ignored.

fn split_across_lines(total: Decimal) -> Option<i64> {
    (total
        * Decimal::ONE_HUNDRED)
        .to_i64()
}

fn checked(total: Decimal) -> Option<i64> {
    total.checked_mul(100.into()).and_then(|v| v.to_i64())
}

fn fine(rate: Decimal) -> Decimal {
    rate / Decimal::ONE_HUNDRED
}

//! Where a business's invoice can go electronically.
//!
//! In Germany a business receives its invoice as an e-invoice (§ 14 UStG): over PEPPOL, or
//! by e-mail. A buyer reference shaped like a Leitweg-ID names the PEPPOL participant of a
//! public authority (scheme `0204`).

/// The PEPPOL participant: the account's own id, else one derived from a Leitweg-ID.
#[must_use]
pub fn peppol_participant(
    peppol_id: Option<&str>,
    buyer_reference: Option<&str>,
) -> Option<String> {
    peppol_id.map(str::to_owned).or_else(|| {
        buyer_reference
            .filter(|r| is_leitweg_id(r))
            .map(|r| format!("0204:{r}"))
    })
}

/// Whether a business can receive its invoice electronically: a PEPPOL participant or an
/// e-mail address.
#[must_use]
pub fn has_einvoice_route(
    peppol_id: Option<&str>,
    buyer_reference: Option<&str>,
    invoice_email: Option<&str>,
) -> bool {
    invoice_email.is_some() || peppol_participant(peppol_id, buyer_reference).is_some()
}

/// Whether a buyer reference has the form of a Leitweg-ID: `991-12345-67`.
#[must_use]
pub fn is_leitweg_id(reference: &str) -> bool {
    let digits =
        |s: &str, from, to| (from..=to).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = reference.split('-').collect();
    match parts[..] {
        [coarse, check] => digits(coarse, 2, 12) && digits(check, 2, 2),
        [coarse, fine, check] => {
            digits(coarse, 2, 12)
                && (1..=30).contains(&fine.len())
                && fine.bytes().all(|b| b.is_ascii_alphanumeric())
                && digits(check, 2, 2)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leitweg_id_is_told_from_an_order_number() {
        assert!(is_leitweg_id("991-12345-67"));
        assert!(is_leitweg_id("04011000-12345-34"));
        assert!(!is_leitweg_id("Bestellung 4711"));
        assert!(!is_leitweg_id("4711"));
        assert!(!is_leitweg_id("991-12345-6"));
    }

    #[test]
    fn a_business_needs_peppol_or_an_email() {
        assert_eq!(
            peppol_participant(None, Some("991-12345-67")).as_deref(),
            Some("0204:991-12345-67")
        );
        assert_eq!(
            peppol_participant(Some("9930:de123"), Some("991-12345-67")).as_deref(),
            Some("9930:de123")
        );
        assert!(has_einvoice_route(
            None,
            None,
            Some("rechnung@firma.example")
        ));
        assert!(has_einvoice_route(None, Some("991-12345-67"), None));
        assert!(!has_einvoice_route(None, Some("Bestellung 4711"), None));
        assert!(!has_einvoice_route(None, None, None));
    }
}

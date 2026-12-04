//! The `source` of a service's events. Without `TELCO_SOURCE` it is the catalogue's
//! `urn:telco:<service>`; with it (an absolute URI naming the tenant, such as
//! `https://estate.example/tenants/swm/telco`) it is `<TELCO_SOURCE>/<service>`.

/// Whether `base` may prefix the sources: an absolute URI without a trailing slash,
/// query or fragment.
pub fn is_valid(base: &str) -> bool {
    !base.ends_with('/')
        && !base.contains(['?', '#'])
        && !base.chars().any(char::is_whitespace)
        && reqwest::Url::parse(base).is_ok()
}

/// The source of the service whose catalogue source is `catalogue` (`urn:telco:billd`),
/// under `base` when one is configured.
pub fn of(base: Option<&str>, catalogue: &str) -> String {
    match base {
        Some(base) => format!(
            "{base}/{}",
            catalogue.strip_prefix("urn:telco:").unwrap_or(catalogue)
        ),
        None => catalogue.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tenant_prefixes_the_service() {
        let base = "https://estate.example/tenants/swm/telco";
        assert!(is_valid(base));
        assert_eq!(
            of(Some(base), telco_events::sources::CONTRACTD),
            "https://estate.example/tenants/swm/telco/contractd"
        );
        assert_eq!(of(None, telco_events::sources::BILLD), "urn:telco:billd");
        for bad in [
            "https://estate.example/tenants/swm/",
            "tenants/swm",
            "",
            "https://x.example/a b",
            "https://x.example/a?b",
        ] {
            assert!(!is_valid(bad), "{bad}");
        }
        assert!(is_valid("urn:example:swm"));
    }
}

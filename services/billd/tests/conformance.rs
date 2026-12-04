//! The reference services pass what a replacement is asked to pass.

mod common;

use telco_conformance::Target;
use time::macros::date;

#[tokio::test]
async fn the_reference_services_pass_the_conformance_kit() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let report = telco_conformance::contractd(
        Target {
            base: c.contractd_url.clone(),
            token: common::TOKEN.into(),
            source: None,
        },
        None,
    )
    .await;
    assert!(report.passed(), "contractd:\n{report}");
    assert!(report.checks.len() >= 15, "{report}");
    let report = telco_conformance::billd(
        Target {
            base: c.billd_url.clone(),
            token: common::TOKEN.into(),
            source: None,
        },
        common::SECRET,
    )
    .await;
    assert!(report.passed(), "billd:\n{report}");
    c.finish().await;
}

/// With `TELCO_SOURCE` set, both services emit under the tenant and still pass.
#[tokio::test]
async fn the_kit_passes_under_a_tenants_source() {
    const TENANT: &str = "https://estate.example/tenants/swm/telco";
    let Some(c) = common::ctx_at(date!(2026 - 10 - 01), Some(TENANT)).await else {
        return;
    };
    let target = |base: &str| Target {
        base: base.to_owned(),
        token: common::TOKEN.into(),
        source: Some(TENANT.into()),
    };
    let report = telco_conformance::contractd(target(&c.contractd_url), None).await;
    assert!(report.passed(), "contractd:\n{report}");
    let (_, feed) = c.call("GET", "/events?limit=500", None).await;
    let events = feed["events"].as_array().unwrap();
    assert!(!events.is_empty());
    for e in events {
        let source = e["source"].as_str().unwrap();
        assert!(
            [format!("{TENANT}/contractd"), format!("{TENANT}/billd")].contains(&source.to_owned()),
            "{source}"
        );
    }
    let report = telco_conformance::billd(target(&c.billd_url), common::SECRET).await;
    assert!(report.passed(), "billd:\n{report}");
    // The kit under the catalogue's source does not hold the tenant's deployment.
    let report = telco_conformance::contractd(
        Target {
            source: None,
            ..target(&c.contractd_url)
        },
        None,
    )
    .await;
    assert!(!report.passed());
    c.finish().await;
}

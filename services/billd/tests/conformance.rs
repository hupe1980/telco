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
        },
        common::SECRET,
    )
    .await;
    assert!(report.passed(), "billd:\n{report}");
    c.finish().await;
}

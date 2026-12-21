//! What telco words itself: the operator block, the letters and the right to object.

mod common;

use common::sample;
use telco_core::contract::Salutation;
use telco_core::document::{Operator, objection_right, renewal_notice};
use time::macros::date;

type Break = Box<dyn Fn(&mut Operator)>;

#[test]
fn the_operator_must_carry_every_field_or_no_letter_is_written() {
    let ok = sample::operator();
    assert!(ok.validate().is_ok());
    let cases: Vec<(&str, Break)> = vec![
        ("phone", Box::new(|o| o.phone = " ".into())),
        ("web", Box::new(|o| o.web.clear())),
        ("email", Box::new(|o| o.email = "service".into())),
        ("address.street", Box::new(|o| o.address.street.clear())),
        ("agent", Box::new(|o| o.address.country = "NL".into())),
        ("accent", Box::new(|o| o.accent = Some("blue".into()))),
    ];
    for (field, break_it) in cases {
        let mut operator = ok.clone();
        break_it(&mut operator);
        let r = operator.validate().unwrap_err();
        assert_eq!(r.code, "operator.invalid");
        assert_eq!(r.at.as_deref(), Some(field), "{}", r.message);
    }
}

#[test]
fn the_right_to_object_names_its_weeks_and_no_date() {
    let sie = objection_right(Salutation::Sie);
    assert!(sie.starts_with("Sie können") && sie.contains("acht Wochen nach Zugang"));
    assert!(objection_right(Salutation::Du).starts_with("Du kannst"));
}

#[test]
fn the_renewal_notice_leads_with_the_last_day_to_cancel() {
    let operator = sample::operator();
    let letter = renewal_notice(
        &operator,
        &sample::consumer(Salutation::Sie),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .unwrap();
    assert_eq!(
        letter.opening,
        "Wenn Sie Ihren Vertrag nicht verlängern möchten, muss Ihre Kündigung spätestens am 31.08.2028 bei uns eingehen."
    );
    assert_eq!(letter.subject, "Ihr Vertrag verlängert sich am 01.10.2028");
    assert!(letter.paragraphs[0].contains("30.09.2028"));
    assert!(
        letter
            .paragraphs
            .iter()
            .any(|p| p.contains("einer Frist von einem Monat"))
    );
    assert!(letter.rules.contains(&"DE-TKG-56-3-notice".to_owned()));
    let du = renewal_notice(
        &operator,
        &sample::consumer(Salutation::Du),
        &sample::terms(),
        false,
        date!(2028 - 07 - 15),
    )
    .unwrap();
    assert!(du.opening.starts_with("Wenn du deinen Vertrag"));
    let refused = |terms: telco_core::contract::Terms, terminated, today| {
        renewal_notice(
            &operator,
            &sample::consumer(Salutation::Sie),
            &terms,
            terminated,
            today,
        )
        .unwrap_err()
        .code
    };
    let mut business = sample::terms();
    business.consumer = false;
    let mut fixed = sample::terms();
    fixed.renews = false;
    for code in [
        refused(business, false, date!(2028 - 07 - 15)),
        refused(fixed, false, date!(2028 - 07 - 15)),
        refused(sample::terms(), true, date!(2028 - 07 - 15)),
        refused(sample::terms(), false, date!(2028 - 09 - 01)),
    ] {
        assert_eq!(code, "letter.not-applicable");
    }
}

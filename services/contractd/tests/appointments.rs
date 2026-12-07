//! Evidence stays attributable, case-bound and immutable across decisions and retries.
mod common;
use axum::http::StatusCode;
use serde_json::{Value, json};
use telco_service::testing::CRM_TOKEN;
use time::macros::date;
use uuid::Uuid;

async fn binding(c: &common::Ctx, sender: Option<&str>) -> Uuid {
    let (_, _, contract) = c.signup().await;
    let (_, sub) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/subscriptions"),
            Some(json!({"product":"Telefon","plan":"basic","book_version":"2026-11"})),
        )
        .await;
    let id = Uuid::now_v7();
    let (status,case)=c.call("POST","/appointment-cases",Some(json!({"id":id,"subscription":sub["id"],"monthly_fee":"60.00","tariff_reference":"Angebot 42","sender":sender}))).await;
    assert_eq!(status, StatusCode::OK, "{case}");
    id
}
/// An `appointment@1` event about `case`, under the sender's own type.
fn event(case: Uuid, id: &str, status: &str, facts: &Value) -> Value {
    let mut data = json!({"profile":"appointment@1","client_reference":case,"status":status});
    for (k, v) in facts.as_object().unwrap() {
        data[k] = if k == "on" {
            json!({"date":v,"zone":"Europe/Berlin"})
        } else {
            v.clone()
        };
    }
    json!({"specversion":"1.0","id":id,"source":"urn:visit-source","type":format!("de.fieldlink.visit.{status}"),
        "subject":case,"dataschema":"urn:open-utility-stack:appointment:1","data":data})
}
#[tokio::test]
async fn scoped_receipts_disputes_and_immutable_approval() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let id = binding(&c, Some("crm")).await;
    let other = binding(&c, None).await;
    let base = format!("/appointment-cases/{id}");
    let endpoint = format!("{base}/evidence");
    let agreement = event(id, "1", "confirmed", &json!({"on":"2026-11-04"}));
    let send = |path: String, body: Value| {
        let ctx = &c;
        async move {
            ctx.raw("POST", &path, Some(body.to_string()), Some(CRM_TOKEN))
                .await
        }
    };
    assert_eq!(
        send(
            format!("/appointment-cases/{other}/evidence"),
            event(other, "1", "confirmed", &json!({"on":"2026-11-04"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, receipt) = send(endpoint.clone(), agreement.clone()).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt, json!({"id":id,"received":true}));
    assert_eq!(send(endpoint.clone(), agreement.clone()).await.1, receipt);
    let disputed = event(
        id,
        "2",
        "failed",
        &json!({"on":"2026-11-04","responsible":"firm","disputed":true}),
    );
    assert_eq!(
        send(endpoint.clone(), disputed.clone()).await.0,
        StatusCode::OK
    );
    assert_eq!(c.call("GET", &base, None).await.1["state"], "review");
    let approval = format!("{base}/approval");
    assert_eq!(
        c.call("POST", &approval, None).await.0,
        StatusCode::CONFLICT
    );
    let decision = format!("{base}/decision");
    let finding =
        json!({"provider_responsible":true,"reason":"Absage durch den Anbieter bestätigt"});
    assert_eq!(
        c.call("POST", &decision, Some(finding.clone())).await.1["amount"],
        "12.00"
    );
    let new_evidence = event(
        id,
        "3",
        "failed",
        &json!({"on":"2026-11-04","responsible":"customer"}),
    );
    assert_eq!(
        send(endpoint.clone(), new_evidence.clone()).await.0,
        StatusCode::OK
    );
    let review = c.call("GET", &base, None).await.1;
    assert_eq!(review["state"], "review");
    assert!(review["decision"].is_null());
    assert_eq!(
        c.call("POST", &decision, Some(finding)).await.1["state"],
        "proposed"
    );
    let (first, again) = tokio::join!(
        c.call("POST", &approval, None),
        c.call("POST", &approval, None)
    );
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(first, again);
    assert_eq!(first.1["approved_by"], "operator");
    assert_eq!(send(endpoint.clone(), new_evidence).await.0, StatusCode::OK);
    assert_eq!(
        send(
            endpoint,
            event(id, "3", "completed", &json!({"on":"2026-11-04"}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        c.call("GET", &format!("{base}/award"), None).await.1["amount"]
            .as_str()
            .unwrap()
            .parse::<telco_core::Decimal>()
            .unwrap(),
        telco_core::Decimal::new(12, 0)
    );
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM facts WHERE kind='appointment-credit-approved'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    c.finish().await;
}

#[tokio::test]
async fn a_date_conflict_can_be_closed_without_creating_an_award() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let id = binding(&c, None).await;
    let base = format!("/appointment-cases/{id}");
    let decide = format!("{base}/decision");
    let finding = json!({"provider_responsible":false,"reason":"Kein vereinbarter Termin am gemeldeten Besuchstag"});
    assert_eq!(
        c.call("POST", &decide, Some(finding.clone())).await.0,
        StatusCode::CONFLICT
    );
    let endpoint = format!("{base}/evidence");
    let reports = [
        event(id, "1", "confirmed", &json!({"on":"2026-11-03"})),
        event(
            id,
            "2",
            "failed",
            &json!({"on":"2026-11-04","responsible":"firm"}),
        ),
    ];
    for report in reports {
        assert_eq!(
            c.call("POST", &endpoint, Some(report)).await.0,
            StatusCode::OK
        );
    }
    let review = c.call("GET", &base, None).await.1;
    assert_eq!(review["state"], "review");
    assert_eq!(review["decision_dates"], json!([]));
    assert_eq!(
        c.call(
            "POST",
            &decide,
            Some(json!({"provider_responsible":true,"reason":"Geprüft"}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        c.call("POST", &decide, Some(finding.clone())).await.1["state"],
        "closed"
    );
    assert_eq!(
        c.call("POST", &decide, Some(finding)).await.1["state"],
        "closed"
    );
    assert_eq!(
        c.call("POST", &format!("{base}/approval"), None).await.0,
        StatusCode::CONFLICT
    );
    c.finish().await;
}

/// A fieldlink failed visit in the shared profile decides like any other report, and every
/// refusal leaves the case as it was.
#[tokio::test]
async fn a_profiled_failed_visit_proposes_the_award_and_foreign_envelopes_are_refused() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let id = binding(&c, None).await;
    let base = format!("/appointment-cases/{id}");
    let endpoint = format!("{base}/evidence");
    let post = |body: Value| c.call("POST", &endpoint, Some(body));
    let problem = |(status, body): (StatusCode, Value)| {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        body["code"].as_str().unwrap().to_owned()
    };

    let mut montage = event(id, "m", "failed", &json!({"on":"2026-11-04"}));
    montage["type"] = json!("de.esales.montage.gescheitert");
    montage.as_object_mut().unwrap().remove("dataschema");
    assert_eq!(problem(post(montage).await), "appointment.dataschema");
    let legacy = json!({"specversion":"1.0","id":"l","source":"urn:visit-source",
        "type":"de.esales.montage.gescheitert","data":{"on":"2026-11-04","responsible":"firm"}});
    assert_eq!(problem(post(legacy).await), "appointment.dataschema");
    let mut other = event(id, "o", "failed", &json!({"on":"2026-11-04"}));
    other["dataschema"] = json!("urn:example:visit:1");
    assert_eq!(problem(post(other).await), "appointment.dataschema");
    let mut subject = event(id, "s", "failed", &json!({"on":"2026-11-04"}));
    subject["subject"] = json!(format!("appointment/{id}"));
    assert_eq!(problem(post(subject).await), "appointment.subject");
    let foreign = Uuid::now_v7();
    assert_eq!(
        problem(post(event(foreign, "f", "failed", &json!({"on":"2026-11-04"}))).await),
        "appointment.subject"
    );
    let late = post(event(id, "l", "failed", &json!({"on":"2026-11-05"}))).await;
    assert_eq!(problem(late), "appointment.invalid");
    assert_eq!(c.call("GET", &base, None).await.1["evidence"], json!([]));

    let confirmed = event(
        id,
        "visit-1/agreed",
        "confirmed",
        &json!({"on":"2026-11-04","from":"08:00","until":"12:00","appointment":{"id":"visit-1"}}),
    );
    let failed = event(
        id,
        "visit-1/failed",
        "failed",
        &json!({"on":"2026-11-04","responsible":"firm","performer":"Glasbau Nord GmbH",
                "appointment":{"id":"visit-1"},"extensions":{"de.fieldlink":{"job":"J-17"}}}),
    );
    assert_eq!(post(failed).await.0, StatusCode::OK);
    assert_eq!(post(confirmed).await.0, StatusCode::OK);
    let case = c.call("GET", &base, None).await.1;
    assert_eq!(case["state"], "proposed", "{case}");
    assert_eq!(case["amount"], "12.00");
    assert_eq!(case["rule"], "DE-TKG-58-4-appointment");
    assert_eq!(case["decision_dates"], json!(["2026-11-04"]));
    assert_eq!(
        case["evidence"][0]["data"],
        json!({"on":"2026-11-04","performer":"Glasbau Nord GmbH","responsible":"firm","appointment":"visit-1"})
    );
    assert_eq!(case["evidence"][0]["kind"], "failed");
    assert_eq!(case["evidence"][0]["type"], "de.fieldlink.visit.failed");
    assert_eq!(case["evidence"][1]["kind"], "agreed");
    c.finish().await;
}

/// fieldlink moves a visit and the webhooks arrive out of order: the sender's `sequence`
/// decides which agreement holds, never the order of arrival.
#[tokio::test]
async fn a_moved_visit_is_read_in_the_senders_sequence() {
    let Some(c) = common::ctx(date!(2026 - 11 - 12)).await else {
        return;
    };
    let id = binding(&c, None).await;
    let endpoint = format!("/appointment-cases/{id}/evidence");
    let sequenced = |name: &str, status: &str, facts: Value, seq: &str| {
        let mut e = event(id, name, status, &facts);
        e["sequence"] = json!(seq);
        e
    };
    let first = sequenced(
        "agreed-10",
        "confirmed",
        json!({"on":"2026-11-10","half_day":"morning"}),
        "0001",
    );
    let moved = sequenced(
        "agreed-12",
        "confirmed",
        json!({"on":"2026-11-12","half_day":"morning"}),
        "0002",
    );
    let off = sequenced(
        "off-12",
        "cancelled",
        json!({"on":"2026-11-12","cancelled_at":"2026-11-12T06:15:00Z","cancelled_by":"firm"}),
        "0003",
    );
    let mut malformed = off.clone();
    malformed["id"] = json!("off-bad");
    malformed["sequence"] = json!("9".repeat(33));
    let (status, problem) = c.call("POST", &endpoint, Some(malformed)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{problem}");
    assert_eq!(problem["code"], "appointment.sequence");
    for body in [moved, first, off] {
        let (status, body) = c.call("POST", &endpoint, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let case = c
        .call("GET", &format!("/appointment-cases/{id}"), None)
        .await
        .1;
    assert_eq!(case["state"], "proposed", "{case}");
    assert_eq!(case["decision_dates"], json!(["2026-11-12"]));
    let order: Vec<&str> = case["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["sequence"].as_str().unwrap())
        .collect();
    assert_eq!(order, ["0001", "0002", "0003"]);
    c.finish().await;
}

/// A case with a visit agreed for 2026-11-04 and then called off as `facts` tell it.
async fn called_off(c: &common::Ctx, facts: &Value) -> (Uuid, Value) {
    let id = binding(c, None).await;
    let endpoint = format!("/appointment-cases/{id}/evidence");
    let agreed = &json!({"on":"2026-11-04","half_day":"morning"});
    for body in [
        event(id, &format!("{id}/agreed"), "confirmed", agreed),
        event(id, &format!("{id}/off"), "cancelled", facts),
    ] {
        let (status, body) = c.call("POST", &endpoint, Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let case = c
        .call("GET", &format!("/appointment-cases/{id}"), None)
        .await
        .1;
    (id, case)
}

/// A call-off of the agreed day by the provider's side is a missed appointment; by the
/// customer it is nothing to compensate; without who called it off, a finding decides.
#[tokio::test]
async fn a_call_off_of_the_agreed_day_is_assessed_by_who_called_it_off() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let (provider, proposed) = called_off(
        &c,
        &json!({"on":"2026-11-04","cancelled_at":"2026-11-04T06:15:00Z","cancelled_by":"firm",
                "reason":"Monteur erkrankt.","assigned_crew":"B-2"}),
    )
    .await;
    assert_eq!(proposed["state"], "proposed", "{proposed}");
    assert_eq!(proposed["amount"], "12.00");
    assert_eq!(proposed["rule"], "DE-TKG-58-4-appointment");
    assert_eq!(proposed["decision_dates"], json!(["2026-11-04"]));
    assert_eq!(proposed["evidence"][1]["kind"], "called-off");
    assert_eq!(
        proposed["evidence"][1]["data"],
        json!({"on":"2026-11-04","reason":"Monteur erkrankt.","by":"firm",
               "cancelled_at":"2026-11-04T06:15:00Z"}),
        "an unknown member is not stored"
    );
    let approval = format!("/appointment-cases/{provider}/approval");
    assert_eq!(c.call("POST", &approval, None).await.0, StatusCode::OK);
    let (_, award) = c
        .call("GET", &format!("/appointment-cases/{provider}/award"), None)
        .await;
    assert_eq!(award["amount"], "12.00");
    assert_eq!(award["approved_on"], "2026-11-04");

    let (customer, closed) = called_off(
        &c,
        &json!({"on":"2026-11-03","cancelled_at":"2026-11-03T17:00:00Z","cancelled_by":"customer"}),
    )
    .await;
    assert_eq!(closed["state"], "closed", "{closed}");
    assert_eq!(closed["amount"], Value::Null);
    let approval = format!("/appointment-cases/{customer}/approval");
    assert_eq!(
        c.call("POST", &approval, None).await.0,
        StatusCode::CONFLICT
    );

    let (unknown, review) = called_off(
        &c,
        &json!({"on":"2026-11-04","cancelled_at":"2026-11-04T06:15:00Z"}),
    )
    .await;
    assert_eq!(review["state"], "review", "{review}");
    assert_eq!(review["amount"], Value::Null);
    assert_eq!(review["decision_dates"], json!(["2026-11-04"]));
    let (status, decided) = c
        .call(
            "POST",
            &format!("/appointment-cases/{unknown}/decision"),
            Some(json!({"provider_responsible":true,"reason":"Absage durch die Firma am Besuchstag belegt."})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(decided["state"], "proposed");
    assert_eq!(decided["amount"], "12.00");
    c.finish().await;
}

#[tokio::test]
async fn the_catalogue_lists_the_profile() {
    let Some(c) = common::ctx(date!(2026 - 11 - 04)).await else {
        return;
    };
    let (status, types) = c.call("GET", "/event-types", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        types["consumes"][0],
        json!({"name":"appointment@1","dataschema":"urn:open-utility-stack:appointment:1",
            "meaning":contractd::profiles::CONTRACTD[0].meaning,"route":"POST /appointment-cases/{id}/evidence"})
    );
    assert_eq!(
        (
            types["consumes"][1]["name"].clone(),
            types["consumes"][1]["route"].clone()
        ),
        (json!("erasure@1"), json!("POST /inbox"))
    );
    c.finish().await;
}

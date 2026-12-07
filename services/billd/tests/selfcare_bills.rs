//! A fibre customer opens the sealed bill, checks its masked evidence and keeps an objection receipt.
mod common;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use telco_service::auth::{Key, Keys, Role};
use telco_service::clock::Clock;
use time::macros::date;
use tower::ServiceExt;
use uuid::Uuid;

struct Customer {
    app: Router,
}
impl Customer {
    fn new(s: &billd::AppState, account: Uuid) -> Self {
        let key = Key {
            name: "portal".into(),
            role: Role::Customer(account),
            secret: "customer-key".into(),
            scope: telco_service::filter::Scope::ALL,
        };
        Self {
            app: billd::router(s.clone(), Keys(Arc::new(vec![key])), None),
        }
    }
    async fn response(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> axum::response::Response {
        self.app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("authorization", "Bearer customer-key")
                    .header("content-type", "application/json")
                    .body(Body::from(body.map_or_else(String::new, Value::to_string)))
                    .unwrap(),
            )
            .await
            .unwrap()
    }
    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (StatusCode, String) {
        let res = self.response(method, path, body).await;
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }
    async fn get(&self, path: &str) -> Value {
        let (code, body) = self.call("GET", path, None).await;
        assert_eq!(code, 200, "{path}: {body}");
        serde_json::from_str(&body).unwrap()
    }
}

#[tokio::test]
async fn account_reads_and_objections_are_scoped_and_replayable() {
    let Some(c) = common::ctx(date!(2026 - 10 - 01)).await else {
        return;
    };
    let (_, account, contract) = c.signup().await;
    let (code, _) = c
        .call(
            "POST",
            &format!("/contracts/{contract}/approval"),
            Some(json!({"approved_on":"2026-10-01"})),
        )
        .await;
    assert!(code.is_success());
    let (_,sub)=c.call("POST",&format!("/contracts/{contract}/subscriptions"),Some(json!({"product":"Glasfaser","plan":"glasfaser-1000","book_version":"example-fibre@2026-11"}))).await;
    let subscription = sub["id"].as_str().unwrap();
    let (code, _) = c
        .call(
            "POST",
            &format!("/subscriptions/{subscription}/activation"),
            Some(json!({"on":"2026-10-05"})),
        )
        .await;
    assert!(code.is_success());
    c.set_today(date!(2026 - 10 - 05)).await;
    let (_,usage)=c.call("POST","/usage",Some(json!({"records":[{"subscription":subscription,"id":"source-private-call-17","kind":"calls-mobile","date":"2026-10-12","quantity":754}]}))).await;
    assert!(usage.get("code").is_none(), "{usage}");
    c.set_today(date!(2026 - 11 - 01)).await;
    let mut state = c.billd_state.clone();
    state.books = Arc::new(
        billd::books::Registry::load_for_replay(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks"),
            "example-fibre@2026-11",
        )
        .unwrap()
        .selfcare_origin(Some("https://kunde.example"))
        .unwrap(),
    );
    let customer = Customer::new(&state, account.parse().unwrap());
    let foreign = Customer::new(&state, Uuid::new_v4());
    let dash = customer.get("/selfcare/billing").await;
    assert_eq!(dash["open"]["period"], "2026-12");
    let doc = &dash["bills"][0];
    let id = doc["id"].as_str().unwrap();
    let path = format!("/selfcare/bills/{id}");
    let de = customer.get(&path).await;
    let en = customer.get(&format!("{path}?lang=en")).await;
    let easy = customer.get(&format!("{path}?lang=de-easy")).await;
    for variant in [en, easy] {
        assert_eq!(variant["gross"], de["gross"]);
        assert_eq!(variant["due_on"], de["due_on"]);
        assert!(de["due_on"].is_string());
        assert_eq!(variant["lines"][0]["amount"], de["lines"][0]["amount"]);
        assert_ne!(variant["lines"][0]["why"], de["lines"][0]["why"]);
    }
    for p in [&path, &format!("{path}/original")] {
        assert_eq!(foreign.call("GET", p, None).await.0, 404);
    }
    let (status, original) = customer
        .call("GET", &format!("{path}/original"), None)
        .await;
    assert_eq!(status, 200);
    assert!(
        original.contains("https://kunde.example/?bill="),
        "{original}"
    );
    verify_pdf(&c, &customer, &foreign, id).await;
    verify_objection(&c, &customer, &foreign, id, &path).await;
    verify_plan(&customer, &foreign, subscription).await;
    verify_proof(&customer, &foreign, &path, id, &account, subscription).await;
    let issue = format!("{path}/verification");
    let new_link = || async {
        let (_, body) = customer.call("POST", &issue, None).await;
        serde_json::from_str::<Value>(&body).unwrap()["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let rotated = new_link().await;
    let expires = new_link().await;
    assert_eq!(foreign.call("GET", &rotated, None).await.0, 404);
    let unpublished = Customer::new(&c.billd_state, Uuid::new_v4());
    let (_, page) = unpublished.call("GET", &expires, None).await;
    assert!(page.contains("nicht freigegeben"));
    assert_eq!(
        unpublished
            .call("GET", &format!("{expires}/bundle"), None)
            .await
            .0,
        404
    );
    assert!(c.clock.set(date!(2026 - 11 - 08)));
    assert_eq!(foreign.call("GET", &expires, None).await.0, 404);
    c.finish().await;
}
async fn verify_plan(customer: &Customer, foreign: &Customer, sub: &str) {
    let path = format!(
        "/selfcare/preview?subscription={sub}&plan=example-fibre%402026-11%2Fglasfaser-2000&from=2026-11-15"
    );
    assert_eq!(foreign.call("GET", &path, None).await.0, 404);
    let quote = customer.get(&path).await;
    assert_ne!(quote["current"]["first"], quote["proposed"]["first"]);
    assert!(
        !quote["proposed"]["first_lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["kind"] == "one-off")
    );
    assert_eq!(
        customer.get("/selfcare/billing").await["subscriptions"][0]["plan"],
        "glasfaser-1000"
    );
}
async fn verify_proof(
    customer: &Customer,
    foreign: &Customer,
    path: &str,
    bill: &str,
    account: &str,
    sub: &str,
) {
    let issue = format!("{path}/verification");
    assert_eq!(foreign.call("POST", &issue, None).await.0, 404);
    let (status, issued) = customer.call("POST", &issue, None).await;
    assert_eq!(status, 200, "{issued}");
    let share: Value = serde_json::from_str(&issued).unwrap();
    let link = share["path"].as_str().unwrap();
    let (code, html) = foreign.call("GET", link, None).await;
    assert_eq!(code, 200, "{html}");
    assert!(html.contains("Alle Positionen stimmen überein."), "{html}");
    let (status, raw) = foreign.call("GET", &format!("{link}/bundle"), None).await;
    assert_eq!(status, 200, "{raw}");
    for secret in [
        bill,
        account,
        sub,
        "source-private-call-17",
        "Mustermann",
        "RE-2026",
        "#:schema",
    ] {
        assert!(!raw.contains(secret), "masked evidence contained {secret}");
        assert!(!html.contains(secret));
    }
    let bundle: Value = serde_json::from_str(&raw).unwrap();
    let replay: telco_core::replay::MaskedReplay =
        serde_json::from_value(bundle["replay"].clone()).unwrap();
    let source = bundle["books"]["example-fibre@2026-11"].as_array().unwrap();
    let files: Vec<_> = source
        .iter()
        .map(|f| {
            (
                f["name"].as_str().unwrap().to_owned(),
                f["text"].as_str().unwrap().as_bytes().to_vec(),
            )
        })
        .collect();
    let b = telco_core::compile(&files).unwrap();
    assert_eq!(replay.check(&|_| Some(&b))["status"], "match");
    assert_eq!(replay.check(&|_| None)["status"], "missing-book");
    assert_eq!(customer.call("DELETE", &issue, None).await.0, 204);
    assert_eq!(foreign.call("GET", link, None).await.0, 404);
}

async fn verify_objection(
    c: &common::Ctx,
    customer: &Customer,
    foreign: &Customer,
    id: &str,
    path: &str,
) {
    let marked = format!("/selfcare/mailbox/{id}/read");
    assert_eq!(foreign.call("PUT", &marked, None).await.0, 404);
    assert_eq!(customer.call("PUT", &marked, None).await.0, 204);
    let case = Uuid::new_v4();
    let case_path = format!("{path}/objections/{case}");
    let reason = json!({"line":0,"reason":"Bitte den Leistungszeitraum prüfen."});
    assert_eq!(foreign.call("PUT", &case_path, Some(&reason)).await.0, 404);
    let (status, receipt) = customer.call("PUT", &case_path, Some(&reason)).await;
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(
        customer.call("PUT", &case_path, Some(&reason)).await.1,
        receipt
    );
    assert_eq!(
        customer
            .call(
                "PUT",
                &case_path,
                Some(&json!({"line":1,"reason":"Andere Position"}))
            )
            .await
            .0,
        409
    );
    let mark_case = format!("/selfcare/mailbox/{case}/read");
    assert_eq!(
        customer
            .call("PUT", &format!("{mark_case}?version=received"), None)
            .await
            .0,
        204
    );
    let answer_path = format!("/billing-objections/{case}/decision");
    let answer = json!({"answer":"Der Zeitraum enthält die Tage ab Aktivierung."});
    assert_eq!(
        customer.call("PUT", &answer_path, Some(&answer)).await.0,
        403
    );
    let (code, _) = c
        .call(
            "PUT",
            &answer_path,
            Some(json!({"answer":"Prüfung","remedy_bill":id})),
        )
        .await;
    assert_eq!(code, 422);
    let (code, note) = c
        .call(
            "POST",
            &format!("/bills/{id}/credit-note"),
            Some(json!({"reason":"Beanstandete Rechnung storniert"})),
        )
        .await;
    assert_eq!(code, 201, "{note}");
    let answer = json!({"answer":"Die Stornorechnung liegt im Postfach.","remedy_bill":note["id"]});
    let (code, v) = c.call("PUT", &answer_path, Some(answer)).await;
    assert_eq!(code, 204, "{v}");
    let after = customer.get("/selfcare/billing").await;
    assert!(
        after["bills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == id && b["read_on"].is_string())
    );
    assert_eq!(after["objections"][0]["remedy_bill"], note["id"]);
    assert_eq!(after["objections"][0]["status"], "answered");
    assert!(after["objections"][0]["read_on"].is_null());
    assert!(after["objections"][0]["amount"].is_string());
}

async fn verify_pdf(c: &common::Ctx, customer: &Customer, foreign: &Customer, id: &str) {
    let original = format!("/selfcare/bills/{id}/original?format=pdf");
    assert_eq!(foreign.call("GET", &original, None).await.0, 404);
    let saved = customer.response("GET", &original, None).await;
    let (status, _, etag, archived) = c.bytes(&format!("/bills/{id}/pdf")).await;
    assert_eq!(status, 200);
    assert!(archived.starts_with(b"%PDF-"));
    let link = format!("https://kunde.example/?bill={id}");
    assert!(
        archived
            .windows(link.len())
            .any(|bytes| bytes == link.as_bytes())
    );
    assert_eq!(saved.status(), 200);
    assert_eq!(saved.headers()["content-type"], "application/pdf");
    assert_eq!(saved.headers()["etag"].to_str().unwrap(), etag.unwrap());
    assert_eq!(
        saved
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        archived.as_slice()
    );
}

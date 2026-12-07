//! `telco listen --webhook`: a signed delivery is shown, a forged one is refused with 401
//! and shows nothing.

use std::sync::{Arc, Mutex};

use standardwebhooks::{
    HEADER_WEBHOOK_ID as ID, HEADER_WEBHOOK_SIGNATURE as SIGNATURE,
    HEADER_WEBHOOK_TIMESTAMP as TIMESTAMP, Webhook,
};
use telco::listen::{Received, receiver};

const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const NOW: i64 = 1_800_000_000;

fn now() -> i64 {
    NOW
}

#[tokio::test]
async fn a_forged_delivery_is_refused_and_a_signed_one_is_read() {
    let got: Arc<Mutex<Vec<Received>>> = Arc::default();
    let sink = got.clone();
    let app = receiver(vec![Webhook::new(SECRET).unwrap()], now, move |r| {
        sink.lock().unwrap().push(r);
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let event = cloudevents_kit::Event::builder(
        "1",
        telco_events::sources::BILLD,
        telco_events::bill::SEALED,
    )
    .subject("bill/x")
    .data(cloudevents_kit::Data::json(&serde_json::json!({ "number": "RE-2027-000001" })).unwrap())
    .build()
    .unwrap();
    let body = cloudevents_kit::json::to_vec(&event);
    let client = reqwest::Client::new();
    let send = |signature: String| {
        client
            .post(&url)
            .header(ID, "msg_1")
            .header(TIMESTAMP, NOW.to_string())
            .header(SIGNATURE, signature)
            .body(body.clone())
            .send()
    };

    let forged = send("v1,AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into())
        .await
        .unwrap();
    assert_eq!(forged.status(), 401);
    assert!(
        matches!(got.lock().unwrap().as_slice(), [Received::Refused(_)]),
        "a forged delivery shows no event"
    );

    let signed = Webhook::new(SECRET)
        .unwrap()
        .sign("msg_1", NOW, &body)
        .unwrap();
    let ok = send(signed).await.unwrap();
    assert_eq!(ok.status(), 204);
    match got.lock().unwrap().last() {
        Some(Received::Event(e)) => assert_eq!(e.ty(), telco_events::bill::SEALED),
        other => panic!("{other:?}"),
    }
}

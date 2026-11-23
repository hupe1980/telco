//! `telco listen --webhook`: a signed delivery is shown, a forged one is refused with 401
//! and shows nothing.

use std::sync::{Arc, Mutex};

use telco_cli::listen::{Received, receiver};
use telco_events::webhook::{self, Secret};

const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const NOW: i64 = 1_800_000_000;

fn now() -> i64 {
    NOW
}

#[tokio::test]
async fn a_forged_delivery_is_refused_and_a_signed_one_is_read() {
    let got: Arc<Mutex<Vec<Received>>> = Arc::default();
    let sink = got.clone();
    let app = receiver(vec![Secret::parse(SECRET).unwrap()], now, move |r| {
        sink.lock().unwrap().push(r);
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let body = serde_json::to_vec(&telco_events::envelope(
        telco_events::sources::BILLD,
        1,
        uuid::Uuid::nil(),
        telco_events::bill::SEALED.into(),
        "bill/x".into(),
        time::OffsetDateTime::UNIX_EPOCH,
        time::macros::date!(2027 - 11 - 02),
        serde_json::json!({ "number": "RE-2027-000001" }),
    ))
    .unwrap();
    let client = reqwest::Client::new();
    let send = |signature: String| {
        client
            .post(&url)
            .header(webhook::ID, "msg_1")
            .header(webhook::TIMESTAMP, NOW.to_string())
            .header(webhook::SIGNATURE, signature)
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

    let signed = webhook::sign(&Secret::parse(SECRET).unwrap(), "msg_1", NOW, &body);
    let ok = send(signed).await.unwrap();
    assert_eq!(ok.status(), 204);
    match got.lock().unwrap().last() {
        Some(Received::Event(e)) => assert_eq!(e.kind, telco_events::bill::SEALED),
        other => panic!("{other:?}"),
    }
}

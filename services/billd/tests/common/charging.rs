use crate::common::{Ctx, TOKEN};
use reqwest::Client;
use std::{path::Path, sync::Arc};

pub async fn start(c: &Ctx) -> (String, chargingd::App, tokio::task::JoinHandle<()>) {
    let (_, pool) = c.database().service(&chargingd::SCHEMA).await;
    let books =
        chargingd::load_books(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks"))
            .unwrap();
    let app = chargingd::App {
        pool,
        clock: c.clock.clone(),
        books: Arc::new(books),
        client: Client::new(),
        accounting_url: c.accounting_url.clone(),
        billd_url: c.billd_url.clone(),
        token: "test-charging-service-token".into(),
        instant: Arc::new(|| 12 * 3600),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = chargingd::router(app.clone(), telco_service::testing::keys(TOKEN));
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (url, app, server)
}

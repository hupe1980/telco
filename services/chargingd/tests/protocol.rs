//! Real PostgreSQL, the wire router and a billing service that can be out of reach.
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use chargingd::{App, BASE, SCHEMA};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Instant,
};
use telco_service::{
    clock::TestClock,
    testing::{TestDb, database, keys},
};
use time::macros::date;
use uuid::Uuid;

#[test]
fn route_inventory_matches_the_wire_profile() {
    let mut path = "";
    let mut routes = BTreeSet::new();
    for line in chargingd::OPENAPI.split_once("paths:\n").unwrap().1.lines() {
        if line.starts_with("  /") {
            path = line.trim().trim_end_matches(':');
        } else if let Some(method) = line.strip_prefix("    ").and_then(|v| v.strip_suffix(':'))
            && matches!(method, "get" | "put" | "post")
        {
            routes.insert((method.to_uppercase(), path));
        }
    }
    assert_eq!(
        routes,
        chargingd::ROUTES
            .iter()
            .map(|(m, p)| ((*m).to_string(), *p))
            .collect()
    );
}
fn network_keys() -> telco_service::auth::Keys {
    use telco_service::auth::{Key, Role};
    let mut keys = keys("test-operator-key");
    Arc::make_mut(&mut keys.0).push(Key {
        name: "foreign-network".into(),
        role: Role::ChargingClient,
        secret: "foreign-charging-client".into(),
        scope: telco_service::filter::Scope::ALL,
    });
    keys
}
#[derive(Clone)]
struct Peer {
    tariff: Arc<std::sync::Mutex<Value>>,
    down: Arc<AtomicBool>,
}
async fn entitlement(State(peer): State<Peer>) -> Response {
    if peer.down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(peer.tariff.lock().unwrap().clone()).into_response()
}
async fn serve(r: Router) -> (String, tokio::task::JoinHandle<()>) {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    (
        format!("http://{}", socket.local_addr().unwrap()),
        tokio::spawn(async move {
            axum::serve(socket, r).await.unwrap();
        }),
    )
}
/// A balance of 100 €, which every test may use.
async fn enroll(url: &str, account: Uuid, sub: Uuid) {
    let client = Client::new();
    for (path, key, body) in [
        (
            "wallets",
            "test-booking-token",
            json!({"account":account,"subscriptions":[sub],"cap_cents":10000,"date":"2026-11-04"}),
        ),
        (
            "top-ups",
            "test-operator-key",
            json!({"account":account,"payment":"payment-1","amount_cents":10000,"date":"2026-11-04"}),
        ),
    ] {
        client
            .post(format!("{url}/prepaid/{path}"))
            .bearer_auth(key)
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
}
struct Estate {
    app: App,
    db: TestDb,
    peer: Peer,
    time: Arc<AtomicI64>,
    url: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
}
impl Estate {
    async fn new() -> Option<Self> {
        let db = database().await?;
        let (_, pool) = db.service(&SCHEMA).await;
        let account = Uuid::now_v7();
        let sub = Uuid::now_v7();
        let books =
            chargingd::load_books(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks"))
                .unwrap();
        let book = "example-api@2026-11";
        let peer = Peer {
            tariff: Arc::new(std::sync::Mutex::new(
                json!({"account":account,"subscription":sub,"book":book,"book_hash":books[book].hash(),"plan":"prepaid-api","from":"2026-11-01","through":"2026-11-30","start":"2026-11-01"}),
            )),
            down: Arc::default(),
        };
        let links=Router::new().route("/online-charging/entitlements",post(entitlement))
            .route("/online-charging/reports/{id}",put(||async{StatusCode::NO_CONTENT}))
            .route("/online-charging/reconciliation",get(||async{let channel=json!({"unmatched":0,"conflicting":0,"pending_reports":0,"missing_copies":0});Json(json!({"channels":{"data":channel,"api":channel}}))})).with_state(peer.clone());
        let (peer_url, upstream) = serve(links).await;
        let time = Arc::new(AtomicI64::new(3600));
        let app = App {
            pool,
            clock: Arc::new(TestClock::new(date!(2026 - 11 - 04))),
            books: Arc::new(books),
            client: Client::new(),
            billd_url: peer_url,
            token: "service-credential".into(),
            instant: Arc::new({
                let t = time.clone();
                move || t.load(Ordering::SeqCst)
            }),
        };
        let (url, chf) = serve(chargingd::router(app.clone(), network_keys())).await;
        Client::new().put(format!("{url}/charging-bindings/{sub}")).bearer_auth("test-operator-key").json(&json!({"account":account,"consumer":"network","subscriber":"imsi-262010000000001","rating_group":7,"kind":"api-call","unit":"count"})).send().await.unwrap().error_for_status().unwrap();
        enroll(&url, account, sub).await;
        Some(Self {
            app,
            db,
            peer,
            time,
            url,
            servers: vec![upstream, chf],
        })
    }
    async fn finish(self) {
        for task in self.servers {
            task.abort();
        }
        drop(self.app);
        self.db.drop().await;
    }
}
fn req(id: u32, seq: u32, used: u32, want: u32) -> Value {
    let mut group = json!({"ratingGroup":7});
    if used > 0 {
        group["usedUnitContainer"] =
            json!([{"localSequenceNumber":seq,"serviceSpecificUnits":used}]);
    }
    if want > 0 {
        group["requestedUnit"] = json!({"serviceSpecificUnits":want});
    }
    json!({"subscriberIdentifier":"imsi-262010000000001","chargingId":id,"nfConsumerIdentification":{"nodeFunctionality":"NEF"},"invocationTimeStamp":"2026-11-04T01:00:00Z","invocationSequenceNumber":seq,"multipleUnitUsage":[group]})
}
async fn send(client: &Client, url: &str, v: &Value) -> reqwest::Response {
    client
        .post(url)
        .bearer_auth("test-charging-client-token")
        .json(v)
        .send()
        .await
        .unwrap()
}
#[tokio::test]
#[allow(clippy::too_many_lines, reason = "one session, read top to bottom")]
async fn a_repeated_request_holds_once_and_a_late_report_stays_visible() {
    let Some(mut ctx) = Estate::new().await else {
        return;
    };
    let client = Client::new();
    let base = format!("{}{BASE}", ctx.url);
    ctx.peer.down.store(true, Ordering::SeqCst);
    let mut initial = req(7, 0, 0, 110);
    assert_eq!(send(&client, &base, &initial).await.status(), 503);
    ctx.peer.down.store(false, Ordering::SeqCst);
    assert_eq!(send(&client, &base, &initial).await.status(), 201);
    // The answer was lost. The network asks a restarted service again.
    ctx.servers.pop().unwrap().abort();
    let (new_url, new_server) = serve(chargingd::router(ctx.app.clone(), network_keys())).await;
    ctx.url = new_url;
    ctx.servers.push(new_server);
    let base = format!("{}{BASE}", ctx.url);
    initial["retransmissionIndicator"] = json!(true);
    let replay = send(&client, &base, &initial).await;
    assert_eq!(replay.status(), 201);
    let location = replay.headers()["location"].to_str().unwrap().to_owned();
    let holds: (i64, i64) =
        sqlx::query_as("SELECT count(*),sum(held_cents)::bigint FROM prepaid_online_positions")
            .fetch_one(&ctx.app.pool)
            .await
            .unwrap();
    assert_eq!(holds, (1, 100));
    assert_eq!(send(&client, &base, &req(7, 0, 0, 111)).await.status(), 409);
    let resource = format!("{}{}", ctx.url, location);
    let detail = format!(
        "{}/charging-sessions/{}",
        ctx.url,
        location.rsplit('/').next().unwrap()
    );
    verify_foreign_client(&client, &base, &resource).await;
    let wrong = send(&client, &format!("{resource}/update"), &req(8, 1, 0, 1)).await;
    assert_eq!(wrong.status(), 404);
    assert_eq!(
        send(&client, &format!("{resource}/update"), &req(7, 2, 0, 1))
            .await
            .status(),
        409
    );
    ctx.time.fetch_add(301, Ordering::SeqCst);
    let view: Value = client
        .get(&detail)
        .bearer_auth("test-operator-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(view["status"], "grace");
    assert_eq!(view["held_cents"], 100);
    ctx.time.fetch_add(3600, Ordering::SeqCst);
    chargingd::sweep(&ctx.app).await.unwrap();
    chargingd::sweep(&ctx.app).await.unwrap();
    let expired: Value = client
        .get(&detail)
        .bearer_auth("test-operator-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(expired["status"], "expired");
    assert_eq!(expired["held_cents"], 0);
    let last = req(7, 1, 110, 0);
    for _ in 0..2 {
        assert_eq!(
            send(&client, &format!("{resource}/release"), &last)
                .await
                .status(),
            204
        );
    }
    let settled: Value = client
        .get(&detail)
        .bearer_auth("test-operator-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(settled["reported_units"], 110);
    assert_eq!(settled["history"][0]["excess_cents"], 100);
    verify_quota_refusal(&client, &base).await;
    let metrics: Value = client
        .get(format!("{}/charging-metrics", ctx.url))
        .bearer_auth("test-operator-key")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        metrics["channels"][1]["refusals"].as_i64().unwrap() >= 3,
        "{metrics}"
    );
    ctx.finish().await;
}
async fn verify_quota_refusal(client: &Client, base: &str) {
    for _ in 0..2 {
        let refusal = send(client, base, &req(8, 0, 0, 10)).await;
        assert_eq!(refusal.status(), 403);
        assert_eq!(
            refusal.headers()["content-type"],
            "application/problem+json"
        );
        let problem: Value = refusal.json().await.unwrap();
        assert_eq!(problem["cause"], "QUOTA_LIMIT_REACHED");
        assert_eq!(problem["code"], "charging.quota");
    }
}

async fn verify_foreign_client(client: &Client, base: &str, resource: &str) {
    for (url, input) in [
        (base.into(), req(7, 0, 0, 110)),
        (format!("{resource}/update"), req(7, 1, 0, 1)),
    ] {
        let res = client
            .post(url)
            .bearer_auth("foreign-charging-client")
            .json(&input)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 404);
    }
}

#[tokio::test]
async fn two_late_units_reports_share_the_single_included_tier() {
    let Some(ctx) = Estate::new().await else {
        return;
    };
    let client = Client::new();
    let base = format!("{}{BASE}", ctx.url);
    let res = send(&client, &base, &req(1, 0, 0, 50)).await;
    assert_eq!(res.status(), 201);
    let resource = format!("{}{}", ctx.url, res.headers()["location"].to_str().unwrap());
    ctx.time.fetch_add(3901, Ordering::SeqCst);
    chargingd::sweep(&ctx.app).await.unwrap();
    assert_eq!(
        send(&client, &format!("{resource}/update"), &req(1, 1, 60, 0))
            .await
            .status(),
        200
    );
    assert_eq!(
        send(&client, &format!("{resource}/release"), &req(1, 2, 60, 0))
            .await
            .status(),
        204
    );
    let (gross,covered,funded):(i64,i64,i64)=sqlx::query_as("SELECT sum(settled_cents)::bigint,sum(excess_cents)::bigint,sum(funded_cents)::bigint FROM invocations").fetch_one(&ctx.app.pool).await.unwrap();
    assert_eq!((gross, covered, funded), (200, 200, 0));
    ctx.finish().await;
}

#[tokio::test]
async fn local_shared_wallet_decision_latency() {
    let Some(ctx) = Estate::new().await else {
        return;
    };
    let base = format!("{}{BASE}", ctx.url);
    let mut create_ms = Vec::new();
    let mut update_ms = Vec::new();
    for wave in 0..4 {
        let mut jobs = tokio::task::JoinSet::new();
        for lane in 0..4 {
            let origin = ctx.url.clone();
            let url = base.clone();
            jobs.spawn(async move {
                let id = wave * 4 + lane;
                let client = Client::new();
                let at = Instant::now();
                let res = send(&client, &url, &req(id, 0, 0, 1)).await;
                assert_eq!(res.status(), 201);
                let create = at.elapsed().as_millis();
                let link = format!("{}{}", origin, res.headers()["location"].to_str().unwrap());
                let at = Instant::now();
                let reply = send(&client, &format!("{link}/update"), &req(id, 1, 1, 1)).await;
                assert_eq!(reply.status(), 200);
                (create, at.elapsed().as_millis())
            });
        }
        while let Some(r) = jobs.join_next().await {
            let (c, u) = r.unwrap();
            create_ms.push(c);
            update_ms.push(u);
        }
    }
    for (operation, mut times) in [("Create", create_ms), ("Update", update_ms)] {
        times.sort_unstable();
        eprintln!(
            "{operation} local wire latency: 16 calls, 4 concurrent clients on one wallet, p50={} ms p95={} ms p99={} ms",
            times[7], times[15], times[15]
        );
    }
    ctx.finish().await;
}

#[tokio::test]
async fn a_revised_window_cannot_reprice_existing_grants() {
    let Some(ctx) = Estate::new().await else {
        return;
    };
    let client = Client::new();
    let base = format!("{}{BASE}", ctx.url);
    let first = send(&client, &base, &req(17, 0, 0, 110)).await;
    assert_eq!(first.status(), 201);
    let resource = format!(
        "{}{}",
        ctx.url,
        first.headers()["location"].to_str().unwrap()
    );
    ctx.peer.tariff.lock().unwrap()["through"] = json!("2026-11-25");
    let second = send(&client, &base, &req(18, 0, 0, 1)).await;
    assert_eq!(second.status(), 409);
    assert_eq!(
        second.json::<Value>().await.unwrap()["code"],
        "charging.tariff"
    );
    assert_eq!(
        send(&client, &format!("{resource}/release"), &req(17, 1, 110, 0))
            .await
            .status(),
        204
    );
    ctx.finish().await;
}

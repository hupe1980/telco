//! The `contractd` binary: configuration, schema, router, passes, delivery, shutdown.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;

use contractd::{AppState, SCHEMA, config, passes, router};
use sqlx::postgres::PgConnectOptions;
use telco_service::auth::Keys;
use telco_service::clock::{Clock, SystemClock, TestClock};
use telco_service::config::ClockConfig;
use telco_service::db;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("TELCO_LOG")
                .unwrap_or_else(|_| EnvFilter::new("info,sqlx::postgres::notice=warn")),
        )
        .init();
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    // The image's health check: no shell, no curl, so the binary asks itself.
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let listen = vars
            .get("TELCO_LISTEN")
            .map_or("127.0.0.1:9401", String::as_str);
        return telco_service::health::probe(
            listen,
            vars.get("TELCO_OPS_LISTEN").map(String::as_str),
        )
        .await;
    }
    let cfg = match config::from_vars(&vars, |p| std::fs::read_to_string(p)) {
        Ok(c) => c,
        Err(findings) => {
            for f in findings {
                eprintln!("config: {f}");
            }
            return ExitCode::from(2);
        }
    };
    tracing::info!(config = ?cfg, "starting contractd");
    if cfg.common.keys.is_empty() {
        tracing::warn!("no API key configured: authentication is disabled (development only)");
    }
    match run(cfg).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "contractd stopped");
            ExitCode::FAILURE
        }
    }
}

async fn run(cfg: config::Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let c = &cfg.common;
    if let Some(url) = &c.migration_url {
        let owner = db::connect_plain(PgConnectOptions::from_str(url)?).await?;
        db::migrate(&owner, &SCHEMA, &c.runtime_role).await?;
        owner.close().await;
        tracing::info!("schema applied");
    }
    let pool = db::connect(PgConnectOptions::from_str(&c.database_url)?, SCHEMA.name).await?;
    let clock: Arc<dyn Clock> = match c.clock {
        ClockConfig::System => Arc::new(SystemClock),
        ClockConfig::Test(d) => Arc::new(TestClock::new(d)),
    };
    let keys = Keys(Arc::new(c.keys.clone()));
    let hub = Arc::new(
        telco_service::webhooks::Hub::new(
            contractd::api::SOURCE,
            cfg.subscribers.clone(),
            c.webhook_key.clone(),
            keys.clone(),
            c.environment != telco_service::config::Environment::Production,
        )
        .with_source(c.source.as_deref()),
    );
    let state = AppState {
        accounting: cfg.accounting.clone(),
        inbox: Arc::new(cfg.inbox.clone()),
        pool: pool.clone(),
        clock: clock.clone(),
        lead_days: cfg.renewal_lead_days,
        issuer: Arc::new(c.operator.clone()),
        hub: hub.clone(),
    };
    let shutdown = CancellationToken::new();
    let mcp = c.mcp.then(|| {
        let s = state.clone();
        telco_service::mcp::router(
            move || contractd::mcp::Handler::new(s.clone()),
            shutdown.clone(),
        )
    });
    let app = router(state.clone(), keys, mcp);

    tokio::spawn(telco_service::delivery::run(
        pool.clone(),
        hub.clone(),
        "contractd_events",
    ));
    if let Some(adapter) = cfg.confirmation {
        let mail_pool = pool.clone();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
            loop {
                tick.tick().await;
                if let Err(e) =
                    contractd::mail::dispatch(&mail_pool, &client, &adapter.url, &adapter.token)
                        .await
                {
                    tracing::error!(code = e.code(), "confirmation delivery unavailable");
                }
            }
        });
    } else {
        tracing::warn!(
            "cancellation receipts remain queued until TELCO_CONFIRMATION_URL is configured"
        );
    }
    telco_service::ops::spawn(c.ops_listen, "contractd", Some(pool.clone())).await?;
    let interval = c.pass_interval;
    let lead_days = cfg.renewal_lead_days;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(interval);
        loop {
            tick.tick().await;
            match passes::run_all(&pool, clock.today(), lead_days).await {
                Ok(r) => tracing::info!(?r, "passes ran"),
                Err(e) => tracing::error!(error = %e, "passes failed"),
            }
        }
    });

    let listener = tokio::net::TcpListener::bind(c.listen).await?;
    tracing::info!(listen = %c.listen, mcp = c.mcp, "listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = tokio::signal::ctrl_c().await;
        shutdown.cancel();
    })
    .await?;
    Ok(())
}

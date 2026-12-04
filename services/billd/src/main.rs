//! The `billd` binary: configuration, schema and ledger, router, passes, shutdown.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;

use billd::books::Registry;
use billd::source::Source;
use billd::{AppState, SCHEMA, config, ledger, passes, router};
use sqlx::postgres::PgConnectOptions;
use telco_service::auth::Keys;
use telco_service::clock::{Clock, SystemClock, TestClock};
use telco_service::config::ClockConfig;
use telco_service::db;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::{EnvFilter, filter::filter_fn, prelude::*};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_env("TELCO_LOG")
                .unwrap_or_else(|_| EnvFilter::new("info,sqlx::postgres::notice=warn")),
        )
        // The MCP SDK traces raw request parameters, including caller-supplied receipts.
        .with(
            tracing_subscriber::fmt::layer().with_filter(filter_fn(|metadata| {
                !metadata.target().starts_with("rmcp::")
            })),
        )
        .init();
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    // The image's health check: no shell, no curl, so the binary asks itself.
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let listen = vars
            .get("TELCO_LISTEN")
            .map_or("127.0.0.1:9402", String::as_str);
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
    tracing::info!(config = ?cfg, "starting billd");
    if cfg.common.keys.is_empty() {
        tracing::warn!("no API key configured: authentication is disabled (development only)");
    }
    match run(cfg).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "billd stopped");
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

        tracing::info!("schema and ledger applied");
    }
    let pool = db::connect(PgConnectOptions::from_str(&c.database_url)?, SCHEMA.name).await?;
    let clock: Arc<dyn Clock> = match c.clock {
        ClockConfig::System => Arc::new(SystemClock),
        ClockConfig::Test(d) => Arc::new(TestClock::new(d)),
    };
    let books = match &cfg.pricebooks {
        Some(dir) => Registry::load_for_replay(std::path::Path::new(dir), &cfg.replay_books)?,
        None => Registry::default(),
    }
    .investigate(&cfg.investigation_books)
    .selfcare_origin(cfg.selfcare_origin.as_deref())?
    .publish(&cfg.public_plans)?;
    tracing::info!(books = books.list().len(), "price books loaded");
    let journal = ledger::Handle::new(&cfg.accounting_url, cfg.booking_token.clone());
    let keys = Keys(Arc::new(c.keys.clone()));
    let hub = Arc::new(
        telco_service::webhooks::Hub::new(
            billd::api::SOURCE,
            Vec::new(),
            c.webhook_key.clone(),
            keys.clone(),
            c.environment != telco_service::config::Environment::Production,
        )
        .with_source(c.source.as_deref()),
    );
    tokio::spawn(telco_service::delivery::run(
        pool.clone(),
        hub.clone(),
        "billd_events",
    ));
    let state = AppState {
        pool: pool.clone(),
        clock: clock.clone(),
        books: Arc::new(books),
        ledger: Some(Arc::new(journal)),
        issuer: Arc::new(c.operator.clone()),
        source: Arc::new(Source::new(&cfg.source_url, cfg.source_token.clone())),
        inbox_secrets: Arc::new(cfg.inbox_secrets.clone()),
        hub,
    };
    let shutdown = CancellationToken::new();
    let mcp = c.mcp.then(|| {
        let s = state.clone();
        telco_service::mcp::router(
            move || billd::mcp::Handler::new(s.clone()),
            shutdown.clone(),
        )
    });
    let app = router(state.clone(), keys, mcp);

    tokio::spawn(retention_worker(state.clone()));
    let prepaid_state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if let Err(error) = billd::proposals::deliver(&prepaid_state).await {
                tracing::error!(code = error.code(), "proposal delivery failed");
            }
            if let Some(ledger) = &prepaid_state.ledger
                && let Err(error) = billd::prepaid::deliver(&prepaid_state.pool, ledger).await
            {
                tracing::error!(code = error.code(), "prepaid delivery failed");
            }
        }
    });
    let interval = c.pass_interval;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(interval);
        loop {
            tick.tick().await;
            match passes::run_all(&state, clock.today()).await {
                Ok(r) => tracing::info!(?r, "passes ran"),
                Err(e) => tracing::error!(code = e.code(), "passes failed"),
            }
        }
    });

    telco_service::ops::spawn(c.ops_listen, "billd", Some(pool.clone())).await?;
    let listener = tokio::net::TcpListener::bind(c.listen).await?;
    tracing::info!(listen = %c.listen, mcp = c.mcp, "listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        })
        .await?;
    Ok(())
}

async fn retention_worker(state: AppState) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        if let Err(error) = billd::purge_voice_evidence(&state).await {
            tracing::error!(code = error.code(), "voice retention sweep failed");
        }
    }
}

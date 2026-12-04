//! Start fixed-line mediation, billing retries and itemisation maintenance.
use sqlx::postgres::PgConnectOptions;
use std::{collections::BTreeMap, str::FromStr, sync::Arc, time::Duration};
use telco_service::{auth::Keys, config::Reader, db};
use usaged::{App, Plan, SCHEMA, evn};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing_subscriber::fmt().init();
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        let code = telco_service::health::probe(
            vars.get("TELCO_LISTEN")
                .map_or("127.0.0.1:9403", String::as_str),
            vars.get("TELCO_OPS_LISTEN").map(String::as_str),
        )
        .await;
        return if code == std::process::ExitCode::SUCCESS {
            Ok(())
        } else {
            Err("health check failed".into())
        };
    }
    let read = |p: &str| std::fs::read_to_string(p);
    let mut reader = Reader::new(&vars, &read);
    let cfg = reader.common("usaged", 9403);
    let token = reader
        .secret("TELCO_MEDIATION_TOKEN")
        .filter(|v| v.len() >= 16)
        .ok_or("TELCO_MEDIATION_TOKEN requires a private service credential")?;
    let c = reader.finish(cfg).map_err(|e| e.join(", "))?;
    if c.keys.is_empty() {
        return Err("TELCO_API_KEYS requires named switch clients".into());
    }
    if let Some(url) = &c.migration_url {
        let owner = db::connect_plain(PgConnectOptions::from_str(url)?).await?;
        db::migrate(&owner, &SCHEMA, &c.runtime_role).await?;
        owner.close().await;
    }
    let s = App {
        source: telco_service::source::of(c.source.as_deref(), telco_events::sources::USAGED),
        pool: db::connect(PgConnectOptions::from_str(&c.database_url)?, SCHEMA.name).await?,
        clock: match c.clock {
            telco_service::config::ClockConfig::System => {
                Arc::new(telco_service::clock::SystemClock)
            }
            telco_service::config::ClockConfig::Test(d) => {
                Arc::new(telco_service::clock::TestClock::new(d))
            }
        },
        plan: Arc::new(Plan::parse(&std::fs::read_to_string(
            vars.get("TELCO_VOICE_PLAN")
                .ok_or("TELCO_VOICE_PLAN requires a versioned numbering file")?,
        )?)?),
        protected: vars
            .get("TELCO_EVN_PROTECTED_FILE")
            .map(
                |path| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                    Ok(Arc::new(evn::Protection::parse(&std::fs::read_to_string(
                        path,
                    )?)?))
                },
            )
            .transpose()?,
        billd_url: peer(
            &vars,
            "TELCO_BILLD_URL",
            "http://127.0.0.1:9402",
            c.environment,
        )?,
        token,
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    };
    tokio::spawn(evn::purge_worker(s.clone()));
    let worker = s.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            interval.tick().await;
            if let Err(e) = usaged::retry_one(&worker).await {
                tracing::warn!(code = e.code(), "voice handoff pending");
            }
        }
    });
    telco_service::ops::spawn(c.ops_listen, "usaged", Some(s.pool.clone())).await?;
    axum::serve(
        tokio::net::TcpListener::bind(c.listen).await?,
        usaged::router(s, Keys(Arc::new(c.keys))),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

fn peer(
    vars: &BTreeMap<String, String>,
    name: &str,
    default: &str,
    environment: telco_service::config::Environment,
) -> Result<String, String> {
    let url = reqwest::Url::parse(vars.get(name).map_or(default, String::as_str))
        .map_err(|_| format!("{name} must be an HTTP origin"))?;
    let host = url
        .host_str()
        .ok_or_else(|| format!("{name} requires a hostname"))?;
    let local = host == "localhost"
        || host
            .trim_matches(&['[', ']'][..])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !(url.scheme() == "https"
        || (url.scheme() == "http"
            && (local || environment != telco_service::config::Environment::Production)))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(format!(
            "{name} requires a trusted HTTP origin with TLS outside loopback in production"
        ));
    }
    Ok(url.as_str().trim_end_matches('/').into())
}

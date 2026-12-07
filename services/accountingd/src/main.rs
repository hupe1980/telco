//! Reference accounts-receivable service.
use accountingd::{App, SCHEMA, datev::ClosePeer, datev_format::Profile, ledger};
use sqlx::postgres::PgConnectOptions;
use std::{collections::BTreeMap, str::FromStr, sync::Arc};
use telco_service::{auth::Keys, config::Reader, db};

type StartupError = Box<dyn std::error::Error + Send + Sync>;

fn close_peer(
    origin: &str,
    token: String,
    keys: &[telco_service::auth::Key],
) -> Result<ClosePeer, StartupError> {
    let url = reqwest::Url::parse(origin)?;
    if url.query().is_some() || url.path() != "/" {
        return Err("TELCO_BILLD_URL must be a service origin".into());
    }
    if !keys
        .iter()
        .any(|key| key.role == telco_service::auth::Role::Finance)
    {
        return Err("TELCO_DATEV_PROFILE requires a named finance credential".into());
    }
    if keys.iter().any(|key| key.secret == token) {
        return Err("TELCO_CLOSE_TOKEN must be distinct from accountingd credentials".into());
    }
    Ok(ClosePeer {
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()?,
        origin: origin.trim_end_matches('/').to_owned(),
        token,
    })
}

/// The journal's read-only recovery queries, as doubleentry writes them for this schema: a
/// restore check runs them with nothing but `SELECT`.
fn recovery_sql() -> Result<String, StartupError> {
    use doubleentry::store::Postgres;
    Ok(serde_json::json!({
        "turnover": Postgres::turnover_query(ledger::SCHEMA)?,
        "balance_check": Postgres::balance_check_query(ledger::SCHEMA)?,
    })
    .to_string())
}

/// `healthcheck` probes the running service; `recovery-sql` prints the journal's recovery queries.
async fn subcommand(command: &str, vars: &BTreeMap<String, String>) -> Result<(), StartupError> {
    match command {
        "healthcheck" => {
            let listen = vars
                .get("TELCO_LISTEN")
                .map_or("127.0.0.1:9404", String::as_str);
            let ops = vars.get("TELCO_OPS_LISTEN").map(String::as_str);
            if telco_service::health::probe(listen, ops).await == std::process::ExitCode::SUCCESS {
                Ok(())
            } else {
                Err("health check failed".into())
            }
        }
        "recovery-sql" => {
            println!("{}", recovery_sql()?);
            Ok(())
        }
        _ => Err(format!("unknown command {command}").into()),
    }
}

#[tokio::main]
async fn main() -> Result<(), StartupError> {
    telco_service::telemetry::init();
    let vars: BTreeMap<String, String> = std::env::vars().collect();
    if let Some(command) = std::env::args().nth(1) {
        return subcommand(&command, &vars).await;
    }
    let read = |p: &str| std::fs::read_to_string(p);
    let mut reader = Reader::new(&vars, &read);
    let common = reader.common("accountingd", 9404);
    let profile_path = reader.get("TELCO_DATEV_PROFILE");
    let close_token = reader.secret("TELCO_CLOSE_TOKEN");
    let environment = common
        .as_ref()
        .map_or(telco_service::config::Environment::Production, |c| {
            c.environment
        });
    let close_url = profile_path
        .as_ref()
        .and_then(|_| reader.url("TELCO_BILLD_URL", environment));
    let c = reader.finish(common).map_err(|e| e.join(", "))?;
    if !c
        .keys
        .iter()
        .any(|key| key.role == telco_service::auth::Role::Booking)
    {
        return Err("TELCO_API_KEYS requires a named booking credential".into());
    }
    let (datev, close_peer) = match (profile_path, close_url, close_token) {
        (None, None, None) => (None, None),
        (Some(path), Some(origin), Some(token)) if token.len() >= 16 => {
            let profile: Profile = serde_json::from_slice(&std::fs::read(path)?)?;
            profile.validate()?;
            (
                Some(Arc::new(profile)),
                Some(Arc::new(close_peer(&origin, token, &c.keys)?)),
            )
        }
        _ => {
            return Err(
                "DATEV export requires a profile, a billd origin and a private close credential"
                    .into(),
            );
        }
    };
    let ledger_id = vars
        .get("TELCO_LEDGER_ID")
        .map_or("telco.local/books", String::as_str);
    if let Some(url) = &c.migration_url {
        let owner = db::connect_plain(PgConnectOptions::from_str(url)?).await?;
        db::migrate(&owner, &SCHEMA, &c.runtime_role).await?;
        ledger::setup(url, &c.runtime_role, ledger_id).await?;
        owner.close().await;
    }
    let pool = db::connect(PgConnectOptions::from_str(&c.database_url)?, SCHEMA.name).await?;
    let app = App {
        datev,
        close_peer,
        pool,
        clock: match c.clock {
            telco_service::config::ClockConfig::System => {
                Arc::new(telco_service::clock::SystemClock)
            }
            telco_service::config::ClockConfig::Test(date) => {
                Arc::new(telco_service::clock::TestClock::new(date))
            }
        },
        journal: Arc::new(ledger::open(&c.database_url, ledger_id).await?),
        iban: c.operator.iban.replace(' ', ""),
    };
    let worker = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(c.pass_interval);
        loop {
            tick.tick().await;
            if let Err(e) = accountingd::prepaid_control::rollover(&worker).await {
                tracing::error!(code = e.code(), "prepaid month rollover pending");
            }
            if let Err(e) = accountingd::flush(&worker).await {
                tracing::error!(code = e.code(), "journal posting pending");
            }
        }
    });
    telco_service::ops::spawn(c.ops_listen, "accountingd", Some(app.pool.clone())).await?;
    axum::serve(
        tokio::net::TcpListener::bind(c.listen).await?,
        accountingd::router(app, Keys(Arc::new(c.keys))),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use telco_service::auth::{Key, Role};

    #[test]
    fn close_peer_requires_a_service_origin_and_its_own_credential() {
        let keys = [Key {
            name: "preparer".into(),
            role: Role::Finance,
            secret: "example-preparer-key".into(),
            scope: telco_service::filter::Scope::ALL,
        }];
        let origin = "https://billd.example/";
        let private = "example-private-close-reader";
        assert!(close_peer(origin, private.into(), &keys).is_ok());
        assert!(close_peer(origin, keys[0].secret.clone(), &keys).is_err());
        assert!(close_peer(origin, private.into(), &[]).is_err());
        assert!(close_peer("https://billd.example/other", private.into(), &keys).is_err());
    }

    #[test]
    fn recovery_sql_names_the_ledger_schema() {
        let sql: serde_json::Value = serde_json::from_str(&recovery_sql().unwrap()).unwrap();
        for key in ["turnover", "balance_check"] {
            assert!(sql[key].as_str().unwrap().contains("\"ledger\".postings"));
        }
    }
}

//! Apply an approved snapshot using each service's own schema and runtime credential.
mod approval;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use approval::Approval;
use clap::{Parser, Subcommand};
use sqlx::PgPool;
use sqlx::postgres::PgConnectOptions;
use telco::migration::{Prepared, prepare_cutover, read_input, reconcile_register};
use telco_service::clock::{Clock, SystemClock};
use telco_service::config::{ClockConfig, Environment};

type Failure = Box<dyn std::error::Error + Send + Sync>;

#[derive(Parser)]
#[command(
    version,
    about = "Abgenommenen Schattenlauf in einen neuen Abrechnungsbestand übernehmen"
)]
struct Options {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate a review sheet. Enter a reason for every variance before applying it.
    Review {
        package: PathBuf,
        /// Independent legacy invoice register for the rehearsed periods.
        #[arg(long)]
        register: PathBuf,
        #[arg(long)]
        target_database: String,
        #[arg(long)]
        ledger_id: String,
        /// Authenticated PostgreSQL login for the billing import.
        #[arg(long)]
        approved_by: String,
    },
    /// Show progress and elapsed time to the first live invoice.
    Status {
        #[arg(long)]
        target_database: String,
    },
    /// Start or resume the approved cutover against an isolated target.
    Apply {
        package: PathBuf,
        approval: PathBuf,
        /// Exact register used to prepare the approval.
        #[arg(long)]
        register: PathBuf,
        /// Issuer configuration used by contractd.
        #[arg(long)]
        operator: PathBuf,
        /// Tariff directory used by the running billd instance.
        #[arg(long)]
        books: PathBuf,
    },
}

fn prepared(file: &Path, register: &Path) -> Result<(Prepared, String), Failure> {
    let run = prepare_cutover(file).map_err(|problem| problem.to_string())?;
    contractd::migration::validate_live(run.package())?;
    let check = reconcile_register(&run, register).map_err(|problem| problem.to_string())?;
    if !check.complete {
        return Err("Das unabhängige Rechnungsregister stimmt nicht mit den Altrechnungen im Paket überein. Registerabgleich mit 'telco migration reconcile' prüfen.".into());
    }
    Ok((run, check.register_digest))
}

fn approval(path: &Path) -> Result<Approval, Failure> {
    let contents = read_input(path)
        .map_err(|_| "Die Freigabedatei muss lesbar, regulär und höchstens 16 MiB groß sein.")?;
    serde_json::from_slice(&contents).map_err(|_| "Ungültige Freigabedatei.".into())
}

async fn connect(schema: &str, variable: &str, target: &str) -> Result<(PgPool, String), Failure> {
    let url = std::env::var(variable).map_err(|_| format!("{variable} fehlt."))?;
    let options = PgConnectOptions::from_str(&url).map_err(|_| format!("{variable} ungültig."))?;
    let pool = telco_service::db::connect_sized(options, schema, 3)
        .await
        .map_err(|_| format!("Verbindung zu {schema} fehlgeschlagen."))?;
    let (database, role, selected): (String, String, String) = sqlx::query_as(
        "SELECT current_database()::text, session_user::text, current_schema()::text",
    )
    .fetch_one(&pool)
    .await?;
    if database != target || selected != schema {
        return Err(format!("Falsches Ziel für {schema}.").into());
    }
    Ok((pool, role))
}

/// Identically named databases on different clusters have independent lock spaces.
async fn same_destination(billing: &PgPool, others: [&PgPool; 2]) -> Result<(), Failure> {
    let mut tx = billing.begin().await?;
    let key = sqlx::query_scalar::<_, i32>("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(8236741,$1)")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    for pool in others {
        let available: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(8236741,$1)")
            .bind(key)
            .fetch_one(pool)
            .await?;
        if available {
            return Err("Dienstzugänge gehören zu verschiedenen Zieldatenbanken.".into());
        }
    }
    tx.rollback().await?;
    Ok(())
}

async fn apply(
    run: &Prepared,
    register_digest: &str,
    review: &Approval,
    operator: &Path,
    books: &Path,
) -> Result<(), Failure> {
    review.validate(run, register_digest)?;
    let environment = match std::env::var("TELCO_ENVIRONMENT").as_deref() {
        Ok("development") => Environment::Development,
        Ok("test") => Environment::Test,
        Ok("production") | Err(std::env::VarError::NotPresent) => Environment::Production,
        _ => return Err("TELCO_ENVIRONMENT ungültig.".into()),
    };
    let clock = std::env::var("TELCO_CLOCK").ok();
    let today = match ClockConfig::from_setting(clock.as_deref(), environment)? {
        ClockConfig::System => SystemClock.today(),
        ClockConfig::Test(date) => date,
    };
    if today < run.cutover_on() {
        return Err("Der Stichtag ist noch nicht erreicht.".into());
    }
    let issuer: telco_core::document::Issuer = toml::from_str(&std::fs::read_to_string(operator)?)
        .map_err(|_| "Betreiberkonfiguration ungültig.")?;
    issuer
        .validate()
        .map_err(|_| "Betreiberkonfiguration ungültig.")?;
    let registry = billd::books::Registry::load(books).map_err(|_| "Preisbücher ungültig.")?;
    let db = &review.target_database;
    let (billing, reviewer) = connect("billd", "TELCO_CUTOVER_BILLD_URL", db).await?;
    if billd::migration::status::destination(&billing).await? != review.destination_id {
        return Err("Die Freigabe gehört zu einer anderen Zielinstallation.".into());
    }
    if reviewer != review.approved_by {
        return Err("Freigebender und angemeldete Datenbankrolle stimmen nicht überein.".into());
    }
    let (contracts, _) = connect("contractd", "TELCO_CUTOVER_CONTRACTD_URL", db).await?;
    let (finance, _) = connect("accountingd", "TELCO_CUTOVER_ACCOUNTINGD_URL", db).await?;
    same_destination(&billing, [&contracts, &finance]).await?;
    let finance_url = std::env::var("TELCO_CUTOVER_ACCOUNTINGD_URL")?;
    let journal = accountingd::ledger::open(&finance_url, &review.ledger_id)
        .await
        .map_err(|_| "Buchhaltung nicht erreichbar.")?;
    contractd::migration::preflight(&contracts, &issuer, today, run.package(), run.digest())
        .await?;
    accountingd::migration::preflight(&finance, &journal, run.digest()).await?;
    let approval = serde_json::to_value(review)?;
    billd::migration::begin(&billing, &registry, run.package(), run.digest(), &approval).await?;
    let map = contractd::migration::apply(&contracts, &issuer, today, run.package(), run.digest())
        .await?;
    accountingd::migration::apply(
        &finance,
        &journal,
        run.package(),
        &map.accounts,
        run.digest(),
    )
    .await?;
    let started = Instant::now();
    loop {
        if billd::migration::finish(
            &billing,
            run.package(),
            run.digest(),
            &map.accounts,
            &map.contracts,
            &map.subscriptions,
            run.previous(),
        )
        .await?
        {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_secs(30) {
            return Err("Vertragsdaten noch nicht vollständig in billd. Zustellung prüfen und mit derselben Freigabe fortsetzen. Abrechnung bleibt gesperrt.".into());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match command(Options::parse().command).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            if let Some(db) = err.downcast_ref::<sqlx::Error>() {
                // Database errors may contain the rejected customer or payment value.
                let code = db
                    .as_database_error()
                    .and_then(sqlx::error::DatabaseError::code);
                eprintln!(
                    "Echtstart: Datenbankanforderung abgelehnt ({}).",
                    code.as_deref().unwrap_or("Verbindung")
                );
            } else {
                eprintln!("Echtstart: {err}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

async fn command(command: Command) -> Result<(), Failure> {
    match command {
        Command::Review {
            package,
            register,
            target_database,
            ledger_id,
            approved_by,
        } => {
            let (run, register_digest) = prepared(&package, &register)?;
            let (pool, _) = connect("billd", "TELCO_CUTOVER_BILLD_URL", &target_database).await?;
            let destination = billd::migration::status::destination(&pool).await?;
            let draft = Approval::draft(
                &run,
                &register_digest,
                target_database,
                destination,
                ledger_id,
                approved_by,
            )?;
            println!("{}", serde_json::to_string_pretty(&draft)?);
        }
        Command::Status { target_database } => {
            let (pool, _) = connect("billd", "TELCO_CUTOVER_BILLD_URL", &target_database).await?;
            let receipt = billd::migration::status::read(&pool).await?;
            println!("{}", serde_json::to_string_pretty(&receipt)?);
        }
        Command::Apply {
            package,
            approval: path,
            register,
            operator,
            books,
        } => {
            let (run, register_digest) = prepared(&package, &register)?;
            let review = approval(&path)?;
            apply(&run, &register_digest, &review, &operator, &books).await?;
            println!("Echtstart abgeschlossen: {}", run.digest());
        }
    }
    Ok(())
}

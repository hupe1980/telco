//! Start the stateless customer API.
use portald::{App, router};
use std::{env, process::ExitCode};
use telco_service::config::Environment;

#[tokio::main]
async fn main() -> Result<ExitCode, Box<dyn std::error::Error + Send + Sync>> {
    telco_service::telemetry::init();
    let listen = env::var("TELCO_LISTEN").unwrap_or_else(|_| "127.0.0.1:9406".into());
    let ops = env::var("TELCO_OPS_LISTEN").ok();
    if env::args().nth(1).as_deref() == Some("healthcheck") {
        return Ok(telco_service::health::probe(&listen, ops.as_deref()).await);
    }
    let ops = telco_service::ops::address(listen.parse()?, ops.as_deref())?;
    let environment = match env::var("TELCO_ENVIRONMENT").as_deref() {
        Ok("development") => Environment::Development,
        Ok("test") => Environment::Test,
        Ok("production") | Err(env::VarError::NotPresent) => Environment::Production,
        _ => return Err("TELCO_ENVIRONMENT must be development, test or production".into()),
    };
    let app = App::new(
        &env::var("TELCO_BILLD_URL").unwrap_or_else(|_| "http://127.0.0.1:9402".into()),
        &env::var("TELCO_CONTRACTD_URL").unwrap_or_else(|_| "http://127.0.0.1:9401".into()),
        &env::var("TELCO_USAGED_URL").unwrap_or_else(|_| "http://127.0.0.1:9403".into()),
        environment,
    )?;
    telco_service::ops::spawn(ops, "portald", None).await?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(ExitCode::SUCCESS)
}

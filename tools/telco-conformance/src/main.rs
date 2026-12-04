//! `telco-conformance contractd|billd <url> --token … [--secret …] [--ids …]`

use std::process::ExitCode;

use clap::{Parser, ValueEnum};
use telco_conformance::Target;

#[derive(Clone, Copy, ValueEnum)]
enum Service {
    Contractd,
    Billd,
}

/// Holds a running service to telco's boundary.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Which boundary.
    service: Service,
    /// The service's base URL, e.g. `http://127.0.0.1:9401`.
    url: String,
    /// The API token.
    #[arg(long, env = "TELCO_TOKEN")]
    token: String,
    /// The deployment's `TELCO_SOURCE`, when it sets one.
    #[arg(long, env = "TELCO_SOURCE")]
    source: Option<String>,
    /// billd: an accepted inbox secret, to sign deliveries.
    #[arg(long, env = "TELCO_INBOX_SECRET")]
    secret: Option<String>,
    /// contractd: existing customer,account,contract,subscription ids when the target
    /// takes no creations.
    #[arg(long, value_delimiter = ',', num_args = 4)]
    ids: Option<Vec<String>>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();
    let target = Target {
        base: args.url,
        token: args.token,
        source: args.source,
    };
    let report = match args.service {
        Service::Contractd => {
            let ids = args.ids.and_then(|v| <[String; 4]>::try_from(v).ok());
            telco_conformance::contractd(target, ids).await
        }
        Service::Billd => {
            let Some(secret) = args.secret else {
                eprintln!("billd needs --secret: one of its accepted inbox secrets");
                return ExitCode::from(2);
            };
            telco_conformance::billd(target, &secret).await
        }
    };
    println!("{report}");
    if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

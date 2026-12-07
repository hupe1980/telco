//! Logs to stderr, configured as every service of the stack is: `RUST_LOG` selects what
//! (default `info,sqlx::postgres::notice=warn`), `LOG_FORMAT` how (`text`, the default,
//! or `json`, one object per line, which the image sets).
//!
//! The MCP SDK's own traces are dropped: they carry raw request parameters.

use tracing_subscriber::filter::{EnvFilter, filter_fn};
use tracing_subscriber::prelude::*;

/// The filter when `RUST_LOG` is unset.
pub const DEFAULT: &str = "info,sqlx::postgres::notice=warn";

/// How log lines are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// For a terminal.
    Text,
    /// One JSON object per line, for a collector.
    Json,
}

impl Format {
    /// Reads `LOG_FORMAT`; unset is [`Format::Text`].
    ///
    /// # Errors
    /// A sentence naming the variable and its values.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.map(str::trim) {
            None | Some("" | "text") => Ok(Self::Text),
            Some("json") => Ok(Self::Json),
            Some(_) => Err("LOG_FORMAT must be json or text".to_owned()),
        }
    }
}

/// Installs the subscriber from `RUST_LOG` and `LOG_FORMAT`. An invalid `LOG_FORMAT`
/// ends the process with exit code 2, naming the variable.
pub fn init() {
    let format = match Format::parse(std::env::var("LOG_FORMAT").ok().as_deref()) {
        Ok(f) => f,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(2);
        }
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT));
    let quiet_mcp = filter_fn(|m| !m.target().starts_with("rmcp::"));
    let registry = tracing_subscriber::registry().with(filter);
    let fmt = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    match format {
        Format::Json => registry
            .with(fmt.json().flatten_event(true).with_filter(quiet_mcp))
            .init(),
        Format::Text => registry.with(fmt.with_filter(quiet_mcp)).init(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_format_is_json_or_text() {
        assert_eq!(Format::parse(None), Ok(Format::Text));
        assert_eq!(Format::parse(Some("json")), Ok(Format::Json));
        assert!(
            Format::parse(Some("logfmt"))
                .unwrap_err()
                .contains("LOG_FORMAT")
        );
    }
}

//! The database: one schema per service. The owner applies it; the runtime role reads and
//! writes rows in that schema only, never changes history, and finds its tables on its
//! `search_path`.

use std::fmt::Write as _;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor};

/// Whether `s` is a plain lower-case SQL identifier (no quoting needed, no injection).
pub fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A service's schema: its name, its DDL, and its history tables beyond `facts` and
/// `events` (no UPDATE or DELETE for the runtime role). [`SHARED_SQL`] runs first.
#[derive(Debug, Clone, Copy)]
pub struct Schema {
    /// The schema name, which is also the service's name.
    pub name: &'static str,
    /// The DDL parts in order, written without a schema prefix: they run with
    /// `search_path` = `name`.
    pub sql: &'static [&'static str],
    /// Tables the runtime role may insert into and read, never change.
    pub history: &'static [&'static str],
}

fn checked(what: &str, s: &str) -> Result<(), sqlx::Error> {
    if is_identifier(s) {
        Ok(())
    } else {
        Err(sqlx::Error::Configuration(
            format!("{what} is not a lower-case identifier").into(),
        ))
    }
}

/// Applies `schema` as the owner (`owner` is connected as the owner role) and grants
/// `runtime_role` DML on that schema alone, history excepted. The runtime pool finds
/// the tables through [`connect`], which sets the connection's `search_path`.
pub async fn migrate(
    owner: &PgPool,
    schema: &Schema,
    runtime_role: &str,
) -> Result<(), sqlx::Error> {
    checked("the schema", schema.name)?;
    checked("the runtime role", runtime_role)?;
    for t in schema.history {
        checked("a history table", t)?;
    }
    let s = schema.name;
    let r = runtime_role;
    // Identifiers are the only interpolated SQL in the services; each is checked above to
    // be a plain lower-case identifier.
    let mut conn = owner.acquire().await?;
    conn.execute(sqlx::raw_sql(AssertSqlSafe(format!(
        "CREATE SCHEMA IF NOT EXISTS {s}; SET search_path = {s}, public;"
    ))))
    .await?;
    conn.execute(sqlx::raw_sql(SHARED_SQL)).await?;
    for part in schema.sql {
        conn.execute(sqlx::raw_sql(AssertSqlSafe(*part))).await?;
    }
    let mut grants = format!(
        "REVOKE ALL ON SCHEMA {s} FROM PUBLIC;
         GRANT USAGE ON SCHEMA {s} TO {r};
         GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {s} TO {r};
         GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {s} TO {r};"
    );
    for t in ["facts", "events"].iter().chain(schema.history) {
        let _ = write!(
            grants,
            "REVOKE UPDATE, DELETE, TRUNCATE ON {s}.{t} FROM {r};"
        );
    }
    conn.execute(sqlx::raw_sql(AssertSqlSafe(grants))).await?;
    conn.execute("RESET search_path").await?;
    Ok(())
}

/// A pool for `schema`: every connection finds the schema's tables first.
pub async fn connect(options: PgConnectOptions, schema: &str) -> Result<PgPool, sqlx::Error> {
    connect_sized(options, schema, 10).await
}

/// [`connect`] with at most `max` connections.
pub async fn connect_sized(
    options: PgConnectOptions,
    schema: &str,
    max: u32,
) -> Result<PgPool, sqlx::Error> {
    checked("the schema", schema)?;
    let options = options.options([("search_path", format!("{schema},public"))]);
    PgPoolOptions::new()
        .max_connections(max)
        .connect_with(options)
        .await
}

/// A pool without a schema, for administration.
pub async fn connect_plain(options: PgConnectOptions) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
}

/// The shared history tables every service has (facts and events).
pub const SHARED_SQL: &str = r"
CREATE TABLE IF NOT EXISTS facts (
    seq           bigserial PRIMARY KEY,
    subject       text NOT NULL,
    kind          text NOT NULL,
    business_date date NOT NULL,
    effective_on  date,
    data          jsonb NOT NULL DEFAULT '{}',
    actor         text NOT NULL,
    dedup_key     text UNIQUE,
    recorded_at   timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE IF NOT EXISTS events (
    seq           bigserial PRIMARY KEY,
    id            uuid NOT NULL UNIQUE,
    type          text NOT NULL,
    -- telco's own events always name their aggregate; a type outside the catalogue
    -- sets subject and partition key by its own rules, and may leave them out.
    subject       text,
    partitionkey  text,
    business_date date NOT NULL,
    data          jsonb NOT NULL DEFAULT '{}',
    -- The seller's order reference the event belongs to (CloudEvents extension
    -- `orderref`); a service that keeps orders fills it, the others leave it empty.
    orderref      text,
    -- The schema URI of a type outside the catalogue, which the daemon that emits it
    -- declares; telco's own schema for the type when empty.
    dataschema    text,
    -- Provenance: the chain, the direct cause and who acted, from the writing
    -- transaction's settings (`provenance::begin`); empty when it set none (a pass).
    correlationid text DEFAULT NULLIF(current_setting('telco.correlationid', true), ''),
    causationid   text DEFAULT NULLIF(current_setting('telco.causationid', true), ''),
    authtype      text DEFAULT NULLIF(current_setting('telco.authtype', true), ''),
    authid        text DEFAULT NULLIF(current_setting('telco.authid', true), ''),
    recorded_at   timestamptz NOT NULL DEFAULT clock_timestamp()
);
-- The history of one object, in feed order.
CREATE INDEX IF NOT EXISTS events_subject ON events (subject, seq);

-- History: no role may change or remove a row.
CREATE OR REPLACE FUNCTION append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '%.%: rows are append-only', TG_TABLE_SCHEMA, TG_TABLE_NAME
        USING ERRCODE = 'insufficient_privilege';
END;
$$;

DROP TRIGGER IF EXISTS facts_append_only ON facts;
CREATE TRIGGER facts_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON facts
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
DROP TRIGGER IF EXISTS events_append_only ON events;
CREATE TRIGGER events_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON events
    FOR EACH STATEMENT EXECUTE FUNCTION append_only();
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_plain() {
        assert!(is_identifier("billd_app"));
        assert!(!is_identifier("billd; drop"));
        assert!(!is_identifier("Billd"));
        assert!(!is_identifier(""));
    }
}

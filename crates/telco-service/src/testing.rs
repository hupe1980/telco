//! Test support: one fresh database per test, every service's role pair (created if the
//! cluster predates them), each schema applied by its owner and served by its runtime
//! role — exactly as in production. Every function panics when the test database
//! misbehaves: a test cannot go on without it.
#![allow(
    clippy::missing_panics_doc,
    reason = "test support: a broken test database fails the test"
)]

use std::str::FromStr;

use sqlx::postgres::{PgConnectOptions, PgPool};
use sqlx::{AssertSqlSafe, Executor};

use crate::db::{self, Schema};

/// The role pairs of every service (development passwords equal the role names).
pub const ROLES: &[&str] = &[
    "contractd_owner",
    "contractd_app",
    "billd_owner",
    "billd_app",
];

/// A fresh database on the test cluster.
pub struct TestDb {
    admin: PgPool,
    options: PgConnectOptions,
    /// The database's name.
    pub name: String,
}

/// A fresh database, or `None` (and a message) when no test database is configured
/// (`TELCO_TEST_DATABASE_URL`, an administrator's URL).
pub async fn database() -> Option<TestDb> {
    let Ok(url) = std::env::var("TELCO_TEST_DATABASE_URL") else {
        eprintln!("skipped: set TELCO_TEST_DATABASE_URL (just test-db) to run the database tests");
        return None;
    };
    let options = PgConnectOptions::from_str(&url).expect("TELCO_TEST_DATABASE_URL");
    let admin = db::connect_plain(options.clone())
        .await
        .expect("admin connection");
    let name = format!("telco_t_{}", uuid::Uuid::now_v7().simple());
    // Roles are cluster-wide; create the ones an older cluster does not have.
    for r in ROLES {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
                .bind(r)
                .fetch_one(&admin)
                .await
                .expect("roles");
        if !exists {
            let _ = admin
                .execute(sqlx::raw_sql(AssertSqlSafe(format!(
                    "CREATE ROLE {r} LOGIN PASSWORD '{r}' NOSUPERUSER NOCREATEDB NOCREATEROLE"
                ))))
                .await;
        }
    }
    admin
        .execute(sqlx::raw_sql(AssertSqlSafe(format!(
            "CREATE DATABASE {name}"
        ))))
        .await
        .expect("create database");
    admin
        .execute(sqlx::raw_sql(AssertSqlSafe(format!(
            "GRANT CREATE ON DATABASE {name} TO contractd_owner, billd_owner"
        ))))
        .await
        .expect("grant create");
    let in_db = db::connect_plain(options.clone().database(&name))
        .await
        .expect("connect");
    in_db
        .execute("CREATE EXTENSION IF NOT EXISTS btree_gist")
        .await
        .expect("btree_gist");
    in_db.close().await;
    Some(TestDb {
        admin,
        options,
        name,
    })
}

impl TestDb {
    /// Connection options for `role` (password = role name) on this database.
    pub fn options(&self, role: &str) -> PgConnectOptions {
        self.options
            .clone()
            .database(&self.name)
            .username(role)
            .password(role)
    }

    /// The URL of `role` on this database.
    pub fn url(&self, role: &str) -> String {
        format!(
            "postgres://{role}:{role}@{}:{}/{}",
            self.options.get_host(),
            self.options.get_port(),
            self.name
        )
    }

    /// Applies `schema` as `<service>_owner` and returns the owner pool and a runtime
    /// pool as `<service>_app`.
    pub async fn service(&self, schema: &Schema) -> (PgPool, PgPool) {
        let owner_role = format!("{}_owner", schema.name);
        let app_role = format!("{}_app", schema.name);
        // Small pools: a test needs few, and many estates run at once.
        let owner = db::connect_sized(self.options(&owner_role), schema.name, 2)
            .await
            .expect("owner connection");
        db::migrate(&owner, schema, &app_role)
            .await
            .expect("migrate");
        let app = db::connect_sized(self.options(&app_role), schema.name, 5)
            .await
            .expect("runtime connection");
        (owner, app)
    }

    /// Drops the database.
    pub async fn drop(self) {
        let _ = self
            .admin
            .execute(sqlx::raw_sql(AssertSqlSafe(format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                self.name
            ))))
            .await;
        self.admin.close().await;
    }
}

/// Every event in the pool's schema reads back strictly as its payload type: the proof
/// that what a service emitted is what its published schema says. Test harnesses call it
/// when a test finishes, so every event every test emits is checked.
///
/// # Panics
/// Naming each event whose data does not fit its type.
pub async fn assert_events_are_typed(pool: &sqlx::PgPool) {
    let rows: Vec<(i64, String, serde_json::Value)> =
        sqlx::query_as("SELECT seq, type, data FROM events ORDER BY seq")
            .fetch_all(pool)
            .await
            .expect("the events table");
    let bad: Vec<String> = rows
        .iter()
        .filter_map(|(seq, kind, data)| {
            telco_events::validate(kind, data)
                .err()
                .map(|e| format!("event {seq}: {e}"))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "events that do not fit their type:\n{}",
        bad.join("\n")
    );
}

/// The webhook master key the test harnesses use.
pub const WEBHOOK_KEY: &str = "test-webhook-key-0123456789-abcdef";

/// A delivery hub for a test estate: `configured` subscribers, the test webhook key, the
/// operator key the harnesses use (`Keys::operator`, named `operator`), private
/// addresses allowed (receivers listen on loopback).
pub fn hub(
    source: &'static str,
    configured: Vec<crate::delivery::Subscriber>,
) -> std::sync::Arc<crate::webhooks::Hub> {
    std::sync::Arc::new(crate::webhooks::Hub::new(
        source,
        configured,
        crate::webhooks::WebhookKey::parse(WEBHOOK_KEY).ok(),
        keys("unused-the-hub-matches-by-name"),
        true,
    ))
}

/// The integration key of the test estate: `crm`, events `de.telco.contract.*` only.
pub const CRM_TOKEN: &str = "crm-token-0123456789";
/// The read key of the test estate: `bi`.
pub const BI_TOKEN: &str = "bi-token-01234567890";

/// The keys of a test estate: `operator` (the harness's token), `crm` (integration,
/// contracts only) and `bi` (read).
pub fn keys(operator_token: &str) -> crate::auth::Keys {
    use crate::auth::{Key, Keys, Role};
    Keys(std::sync::Arc::new(vec![
        Key {
            name: "operator".into(),
            role: Role::Operator,
            secret: operator_token.into(),
            patterns: vec![],
        },
        Key {
            name: "crm".into(),
            role: Role::Integration,
            secret: CRM_TOKEN.into(),
            patterns: vec!["de.telco.contract.*".into()],
        },
        Key {
            name: "bi".into(),
            role: Role::Read,
            secret: BI_TOKEN.into(),
            patterns: vec![],
        },
    ]))
}

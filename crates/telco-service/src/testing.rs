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
    "usaged_owner",
    "usaged_app",
    "contractd_owner",
    "contractd_app",
    "accountingd_owner",
    "accountingd_app",
    "chargingd_owner",
    "chargingd_app",
    "billd_owner",
    "billd_app",
    "notice_owner",
    "notice_app",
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
            "GRANT CREATE ON DATABASE {name} TO usaged_owner, contractd_owner, billd_owner, accountingd_owner, chargingd_owner, notice_owner"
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
    in_db
        .execute("CREATE EXTENSION IF NOT EXISTS pg_trgm")
        .await
        .expect("pg_trgm");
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
/// when a test finishes, so every event every test emits is checked. Events of a type
/// outside the catalogue (their own `dataschema`) are checked by the daemon that declares them.
///
/// # Panics
/// Naming each event whose data does not fit its type.
pub async fn assert_events_are_typed(pool: &sqlx::PgPool) {
    let rows: Vec<(i64, String, serde_json::Value)> =
        sqlx::query_as("SELECT seq, type, data FROM events WHERE dataschema IS NULL ORDER BY seq")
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
    hub_at(source, configured, None)
}

/// [`hub`] under a tenant's `TELCO_SOURCE`.
pub fn hub_at(
    source: &'static str,
    configured: Vec<crate::delivery::Subscriber>,
    tenant: Option<&str>,
) -> std::sync::Arc<crate::webhooks::Hub> {
    std::sync::Arc::new(
        crate::webhooks::Hub::new(
            source,
            configured,
            crate::webhooks::WebhookKey::parse(WEBHOOK_KEY).ok(),
            keys("unused-the-hub-matches-by-name"),
            true,
        )
        .with_source(tenant),
    )
}

/// The integration key of the test estate: `crm`, events `de.telco.contract.*` only.
pub const CRM_TOKEN: &str = "crm-token-0123456789";
/// The second credential for the same test integration during rotation.
pub const CRM_REPLACEMENT_TOKEN: &str = "crm-replacement-0123456789";

/// The read key of the test estate: `bi`.
pub const BI_TOKEN: &str = "bi-token-01234567890";

/// Named service, customer-facing integration and operator credentials for the test estate.
pub fn keys(operator_token: &str) -> crate::auth::Keys {
    use crate::auth::{Key, Keys, Role};
    let credentials = [
        ("fault-desk", Role::FaultDesk, "test-fault-desk-token"),
        (
            "billing-source",
            Role::BillingSource,
            "test-billing-source-token",
        ),
        (
            "outage-receipts",
            Role::OutageReceipt,
            "test-outage-receipt-token",
        ),
        ("finance", Role::Finance, "test-finance-token"),
        ("usaged", Role::Mediation, "test-mediation-service-token"),
        ("chargingd", Role::Charging, "test-charging-service-token"),
        (
            "network",
            Role::ChargingClient,
            "test-charging-client-token",
        ),
        ("reviewer", Role::Reviewer, "test-reviewer-0123456789"),
        (
            "courier",
            Role::ReplyDelivery,
            "test-reply-delivery-0123456789",
        ),
        ("field-east", Role::Field, "field-east-test-token"),
        ("posting", Role::Booking, "test-booking-token"),
        ("switch-east", Role::Switch, "east-switch-test-token"),
        ("switch-west", Role::Switch, "west-switch-test-token"),
        ("north", Role::Carrier, "north-gateway-test-token"),
        ("south", Role::Carrier, "south-gateway-test-token"),
        ("operator", Role::Operator, operator_token),
        ("crm", Role::Integration, CRM_TOKEN),
        ("crm", Role::Integration, CRM_REPLACEMENT_TOKEN),
        ("bi", Role::Read, BI_TOKEN),
    ];
    Keys(std::sync::Arc::new(
        credentials
            .into_iter()
            .map(|(name, role, secret)| Key {
                name: name.into(),
                role,
                secret: secret.into(),
                scope: if role == Role::Integration {
                    crate::filter::Scope::of(&["de.telco.contract."])
                } else {
                    crate::filter::Scope::ALL
                },
            })
            .collect(),
    ))
}

/// `filter=<list>` for a feed URL, the list percent-encoded:
/// `format!("/events?{}", filter(r#"[{"exact":{"type":"de.telco.bill.sealed"}}]"#))`.
#[must_use]
pub fn filter(list: &str) -> String {
    let mut out = String::from("filter=");
    for b in list.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    out
}

/// [`filter`] for events of one exact `type`.
#[must_use]
pub fn of_type(kind: &str) -> String {
    filter(&format!(r#"[{{"exact":{{"type":"{kind}"}}}}]"#))
}

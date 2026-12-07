//! Who and what caused an event: the chain (`correlationid`), the direct cause
//! (`causationid`) and the actor (`authtype`, `authid`).
//!
//! The values are set where events are written, not by each emitter: [`begin`] opens a
//! transaction and stores the current request's provenance as transaction-local settings
//! (`telco.correlationid`, …), and the outbox columns default from them, so every event
//! that transaction writes is stamped — and nothing written later on the same pooled
//! connection is. A request gets its provenance from [`layer`] (the chain and the request
//! id) and [`crate::auth::require_key`] (the key's name); an inbox delivery from
//! [`Provenance::delivery`]. A scheduled pass runs outside any request and sets nothing.

use std::cell::RefCell;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue};
use axum::middleware::Next;
use axum::response::Response;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use telco_events::envelope::CloudEvent;
use uuid::Uuid;

/// The request header a caller names its chain with, echoed on the response.
pub const HEADER: &str = "correlation-id";

/// An event's provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    /// The chain.
    pub correlationid: String,
    /// The direct cause: a request id or an event's `id`.
    pub causationid: String,
    /// `api_key` or `service_account`; none for an anonymous request.
    pub authtype: Option<&'static str>,
    /// The key's or the sender's name.
    pub authid: Option<String>,
}

/// Whether `value` may be stored as a chain id: 1 to 128 visible ASCII characters.
pub fn is_valid(value: &str) -> bool {
    (1..=128).contains(&value.len()) && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

impl Provenance {
    /// A request's provenance: its `Correlation-Id` when valid, otherwise a new chain; a
    /// new request id as the cause; no actor yet.
    pub fn request(headers: &HeaderMap) -> Self {
        let correlationid = headers
            .get(HEADER)
            .and_then(|v| v.to_str().ok())
            .filter(|v| is_valid(v))
            .map_or_else(|| Uuid::now_v7().to_string(), str::to_owned);
        Self {
            correlationid,
            causationid: Uuid::now_v7().to_string(),
            authtype: None,
            authid: None,
        }
    }

    /// An inbound event's provenance: its chain (its `id` when it names none or an
    /// invalid one), the event as the cause, the sender as the actor.
    pub fn delivery(event: &CloudEvent, sender: &str) -> Self {
        let correlationid = event
            .correlation()
            .and_then(|c| c.correlationid)
            .filter(|c| is_valid(c))
            .unwrap_or(event.id())
            .to_owned();
        Self {
            correlationid,
            causationid: event.id().to_owned(),
            authtype: Some("service_account"),
            authid: Some(sender.to_owned()),
        }
    }

    /// Stores the provenance in `conn`'s current transaction (and only there).
    pub async fn apply(&self, conn: &mut PgConnection) -> Result<(), sqlx::Error> {
        sqlx::query(
            "SELECT set_config('telco.correlationid', $1, true),
                    set_config('telco.causationid', $2, true),
                    set_config('telco.authtype', $3, true),
                    set_config('telco.authid', $4, true)",
        )
        .bind(&self.correlationid)
        .bind(&self.causationid)
        .bind(self.authtype.unwrap_or_default())
        .bind(self.authid.as_deref().unwrap_or_default())
        .execute(conn)
        .await?;
        Ok(())
    }

    /// A transaction whose events carry this provenance.
    pub async fn begin(
        &self,
        pool: &PgPool,
    ) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let mut tx = pool.begin().await?;
        self.apply(&mut tx).await?;
        Ok(tx)
    }
}

tokio::task_local! {
    static CURRENT: RefCell<Provenance>;
}

/// The provenance of the request being served, if any.
pub fn current() -> Option<Provenance> {
    CURRENT.try_with(|p| p.borrow().clone()).ok()
}

/// Names the authenticated key as the request's actor (called by the key check).
pub fn authenticate(key: &str) {
    let _ = CURRENT.try_with(|p| {
        let mut p = p.borrow_mut();
        p.authtype = Some("api_key");
        p.authid = Some(key.to_owned());
    });
}

/// A transaction that carries the current request's provenance; outside a request (a
/// scheduled pass) a plain transaction, so its events carry none.
pub async fn begin(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    match current() {
        Some(p) => p.begin(pool).await,
        None => pool.begin().await,
    }
}

/// Middleware (outermost): gives the request its provenance for the handler's duration
/// and echoes the chain as `Correlation-Id`.
pub async fn layer(req: Request, next: Next) -> Response {
    let provenance = Provenance::request(req.headers());
    let chain = HeaderValue::from_str(&provenance.correlationid).ok();
    let mut res = CURRENT.scope(RefCell::new(provenance), next.run(req)).await;
    if let Some(chain) = chain {
        res.headers_mut().insert(HEADER, chain);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert(HEADER, v);
        }
        h
    }

    fn is_v7(s: &str) -> bool {
        Uuid::parse_str(s).is_ok_and(|u| u.get_version_num() == 7)
    }

    #[test]
    fn a_valid_chain_is_kept_and_anything_else_starts_a_new_one() {
        assert_eq!(
            Provenance::request(&with("order-4711")).correlationid,
            "order-4711"
        );
        let long = "a".repeat(129);
        for bad in [long.as_str(), "with space", "ä", ""] {
            let p = Provenance::request(&with(bad));
            assert!(is_v7(&p.correlationid), "{bad}: {}", p.correlationid);
        }
        assert!(!is_valid("line\nfeed"));
        assert!(is_valid(&"a".repeat(128)));
        let p = Provenance::request(&HeaderMap::new());
        assert!(is_v7(&p.correlationid) && is_v7(&p.causationid));
        assert_ne!(p.correlationid, p.causationid);
        assert_eq!((p.authtype, p.authid), (None, None));
    }

    #[test]
    fn a_delivery_continues_the_senders_chain() {
        let event = |correlationid: Option<&str>| {
            let mut b = CloudEvent::builder(
                "0193a4e2-7c1a-7000-8000-000000000001",
                telco_events::sources::CONTRACTD,
                "de.telco.subscription.activated",
            );
            if let Some(c) = correlationid {
                b = b.extension("correlationid", c);
            }
            b.build().unwrap()
        };
        let e = event(None);
        let p = Provenance::delivery(&e, "contractd");
        assert_eq!(p.correlationid, e.id());
        assert_eq!(p.causationid, e.id());
        assert_eq!(p.authtype, Some("service_account"));
        assert_eq!(p.authid.as_deref(), Some("contractd"));
        assert_eq!(
            Provenance::delivery(&event(Some("order-4711")), "x").correlationid,
            "order-4711"
        );
        assert_eq!(
            Provenance::delivery(&event(Some(&"a".repeat(129))), "x").correlationid,
            e.id()
        );
    }

    #[tokio::test]
    async fn the_actor_is_set_only_inside_a_request() {
        authenticate("support");
        assert!(current().is_none());
        let p = CURRENT
            .scope(
                RefCell::new(Provenance::request(&HeaderMap::new())),
                async {
                    authenticate("support");
                    current()
                },
            )
            .await
            .unwrap();
        assert_eq!(p.authtype, Some("api_key"));
        assert_eq!(p.authid.as_deref(), Some("support"));
    }
}

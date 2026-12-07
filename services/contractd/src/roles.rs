//! Role contracts: events whose `data` is a shared open-utility-stack profile
//! (`erasure@1`, `order@1`, `product-lifecycle@1`), under telco's own type, with the
//! profile's URN as `dataschema`. contractd is the only emitter, so they live here; the
//! published crates know only telco's own types and schemas.
//!
//! One event per fact: where a profile covers a fact, telco emits it once, through
//! [`emit`], into the same outbox the feed and the deliveries read.
//!
//! `subject` and `partitionkey` follow the stack's envelope table (contracts README,
//! "Identity and versions"): `order@1` the `client_reference` for both (telco has no
//! order id apart from it), `product-lifecycle@1` the `product.id` for both, `erasure@1`
//! the `client_reference` when set and no partition key, its confirmation the erasure
//! event's id and no partition key.

use serde_json::Value;
use sqlx::PgConnection;
use telco_service::feed::Declared;
use time::Date;
use uuid::Uuid;

/// A customer was erased: `erasure@1`.
pub const CUSTOMER_ERASED: &str = "de.telco.customer.erased";
/// telco's answer to another role's erasure: `erasure@1` confirmation.
pub const ERASURE_CONFIRMED: &str = "de.telco.erasure.confirmed";
/// A signup hand-over's state: `order@1`.
pub const ORDER_CHANGED: &str = "de.telco.order.changed";
/// A contract's state: `product-lifecycle@1`.
pub const PRODUCT_CHANGED: &str = "de.telco.product.changed";

/// The `erasure@1` profile.
pub const ERASURE: &str = "urn:open-utility-stack:erasure:1";
/// Its confirmation document.
pub const ERASURE_CONFIRMATION: &str = "urn:open-utility-stack:erasure:1:confirmation";
/// The `order@1` profile.
pub const ORDER: &str = "urn:open-utility-stack:order:1";
/// The `product-lifecycle@1` profile.
pub const PRODUCT_LIFECYCLE: &str = "urn:open-utility-stack:product-lifecycle:1";

/// One role-contract type a service emits: a [`Declared`] with no route.
pub type Role = Declared;

/// `de.telco.customer.erased`, an `erasure@1`.
pub const ERASED: Role = Role {
    name: CUSTOMER_ERASED,
    dataschema: ERASURE,
    meaning: "A customer's personal data was erased; consumers erase or anonymise their copies.",
    route: "",
};

/// `de.telco.erasure.confirmed`, an `erasure@1` confirmation.
pub const CONFIRMED: Role = Role {
    name: ERASURE_CONFIRMED,
    dataschema: ERASURE_CONFIRMATION,
    meaning: "telco's answer to another role's erasure: erased, retained, pending or none-held.",
    route: "",
};

/// `de.telco.order.changed`, an `order@1`.
pub const ORDER_STATE: Role = Role {
    name: ORDER_CHANGED,
    dataschema: ORDER,
    meaning: "A signup hand-over was acknowledged, is in progress, completed, partly done, failed or cancelled.",
    route: "",
};

/// `de.telco.product.changed`, a `product-lifecycle@1`.
pub const PRODUCT_STATE: Role = Role {
    name: PRODUCT_CHANGED,
    dataschema: PRODUCT_LIFECYCLE,
    meaning: "A contract was created, became active, is terminating, ended or was voided.",
    route: "",
};

/// Every role-contract type telco emits, all from contractd.
pub const EMITTED: &[Role] = &[ERASED, CONFIRMED, ORDER_STATE, PRODUCT_STATE];

/// One role-contract event.
#[derive(Debug, Clone)]
pub struct RoleEvent {
    /// One of [`EMITTED`].
    pub role: Role,
    /// The envelope's `subject`, as the profile's envelope table says; `None` leaves
    /// it out.
    pub subject: Option<String>,
    /// The envelope's `partitionkey`, as the profile's envelope table says; `None`
    /// leaves it out.
    pub partitionkey: Option<String>,
    /// The profile document.
    pub data: Value,
    /// The clock date.
    pub business_date: Date,
}

/// Writes the event into the caller's outbox, in the caller's transaction, and returns
/// its id.
pub async fn emit(conn: &mut PgConnection, e: RoleEvent) -> Result<Uuid, sqlx::Error> {
    telco_service::facts::emit(
        conn,
        telco_service::facts::Emitted {
            declared: &e.role,
            subject: e.subject,
            partitionkey: e.partitionkey,
            data: &e.data,
            business_date: e.business_date,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_types_are_telcos_and_each_names_one_profile() {
        let mut seen = std::collections::BTreeSet::new();
        for r in EMITTED {
            assert!(r.name.starts_with("de.telco."), "{}", r.name);
            assert!(
                telco_events::find(r.name).is_none(),
                "{} is a role type",
                r.name
            );
            assert!(r.dataschema.starts_with("urn:open-utility-stack:"));
            assert!(seen.insert(r.name));
        }
    }
}

//! S/PRI gateway receipts. Only the carrier key identifies the sending gateway.
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{State, rejection::BytesRejection},
    http::{HeaderMap, StatusCode, header},
};
use serde::{Deserialize, Serialize};
use spri::{Aenderungskennzeichen as Change, Meldungscode as Code, Meldungsinhalt as Message};
use sqlx::FromRow;
use telco_core::{
    contract::Transition,
    period::{date_str, opt_date_str, parse_date},
};
use telco_service::auth::{Caller, Role};
use time::Date;
use uuid::Uuid;

use super::{AppState, Body};
use crate::{problem::Problem, store};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    subscription: Uuid,
    carrier: String,
    customer_number: String,
    reference: String,
    #[serde(with = "date_str")]
    requested_for: Date,
}

#[derive(Serialize, FromRow)]
pub(super) struct Order {
    subscription: Uuid,
    carrier: String,
    customer_number: String,
    reference: String,
    #[serde(with = "date_str")]
    requested_for: Date,
    acknowledged: bool,
    #[serde(with = "opt_date_str")]
    confirmed_for: Option<Date>,
    #[serde(with = "opt_date_str")]
    completed_on: Option<Date>,
    #[serde(with = "opt_date_str")]
    cancelled_on: Option<Date>,
}

fn conflict() -> Problem {
    Problem::conflict(
        "carrier.conflict",
        "Der Auftrag ist bereits anders gebunden oder die Meldung passt nicht zum Auftragsstand.",
    )
}

pub(super) async fn register(
    State(s): State<AppState>,
    Body(b): Body<Binding>,
) -> Result<Json<Order>, Problem> {
    if !s
        .hub
        .keys
        .named(&b.carrier)
        .is_some_and(|c| c.role == Role::Carrier)
        || spri::Auftraggebernummer::new(&b.customer_number).is_err()
        || spri::ExterneAuftragsnummer::new(&b.reference).is_err()
    {
        return Err(Problem::invalid(
            "carrier.binding",
            "Carrier-Schlüssel oder Auftragskennungen sind ungültig.",
        ));
    }
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let (state, consumer, start): (String, bool, Date) = sqlx::query_as(
        "SELECT s.state, c.consumer, c.start_on FROM subscriptions s
         JOIN contracts c ON c.id = s.contract_id WHERE s.id = $1 FOR UPDATE OF s",
    )
    .bind(b.subscription)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Problem::not_found("subscription"))?;
    if let Some(order) =
        sqlx::query_as::<_, Order>("SELECT * FROM carrier_orders WHERE subscription=$1")
            .bind(b.subscription)
            .fetch_optional(&mut *tx)
            .await?
    {
        if order.carrier == b.carrier
            && order.customer_number == b.customer_number
            && order.reference == b.reference
            && order.requested_for == b.requested_for
        {
            return Ok(Json(order));
        }
        return Err(conflict());
    }
    if consumer || state != "ordered" || b.requested_for < start {
        return Err(conflict());
    }
    let order = sqlx::query_as(
        "INSERT INTO carrier_orders (subscription, carrier, customer_number, reference, requested_for)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING RETURNING *"
    )
        .bind(b.subscription).bind(b.carrier).bind(b.customer_number).bind(b.reference).bind(b.requested_for).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
    tx.commit().await?;
    Ok(Json(order))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    before: Option<Uuid>,
}

pub(super) async fn list(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    super::Params(page): super::Params<Page>,
) -> Result<Json<Vec<Order>>, Problem> {
    Ok(Json(
        sqlx::query_as(
            "SELECT * FROM carrier_orders WHERE ($1 OR carrier = $2)
         AND ($3::uuid IS NULL OR subscription < $3) ORDER BY subscription DESC LIMIT 50",
        )
        .bind(c.is_operator())
        .bind(c.name)
        .bind(page.before)
        .fetch_all(&s.pool)
        .await?,
    ))
}

enum Receipt {
    Acknowledged,
    Confirmed(Date),
    Completed(Date),
    Cancelled(Date),
}

fn invalid() -> Problem {
    Problem::invalid(
        "carrier.message",
        "Erwartet wird eine gültige S/PRI-Meldung für die Neubestellung.",
    )
}

fn decode(bytes: &[u8]) -> Result<(String, String, Receipt), Problem> {
    let spri::Payload::MeldungRequest { control, meldung } =
        spri::Payload::from_xml(bytes).map_err(|_| invalid())?
    else {
        return Err(invalid());
    };
    let change = meldung.auftragstyp.aenderungskennzeichen;
    if control.release.major != 4
        || meldung.auftragstyp.geschaeftsfall != spri::GeschaeftsfallCode::Neu
        || meldung.auftragstyp.geschaeftsfallart != spri::GeschaeftsfallArt::Bereitstellung
        || meldung
            .issues()
            .iter()
            .any(|i| i.severity == spri::Severity::Error)
    {
        return Err(invalid());
    }
    let codes = meldung.codes();
    let Some(&code) = codes.first() else {
        return Err(invalid());
    };
    if !codes.iter().all(|c| *c == code) {
        return Err(invalid());
    }
    let (customer, reference, receipt) = match (&meldung.inhalt, code, change) {
        (Message::Qeb(m), Code::C0000, Change::Standard) => (
            &m.auftraggebernummer,
            &m.externe_auftragsnummer,
            Receipt::Acknowledged,
        ),
        (Message::Abm(m), Code::C0000, Change::Standard) => (
            &m.auftraggebernummer,
            &m.externe_auftragsnummer,
            Receipt::Confirmed(parse_date(&m.verbindlicher_liefertermin.datum.to_string())?),
        ),
        (Message::Erlm(m), Code::C0010, Change::Standard) => (
            &m.auftraggebernummer,
            &m.externe_auftragsnummer,
            Receipt::Completed(parse_date(&m.erledigungstermin.to_string())?),
        ),
        (Message::Erlm(m), Code::C0012, Change::Standard | Change::Storno) => (
            &m.auftraggebernummer,
            &m.externe_auftragsnummer,
            Receipt::Cancelled(parse_date(&m.erledigungstermin.to_string())?),
        ),
        _ => return Err(invalid()),
    };
    Ok((customer.as_str().into(), reference.as_str().into(), receipt))
}

pub(super) async fn receive(
    State(s): State<AppState>,
    Extension(c): Extension<Caller>,
    headers: HeaderMap,
    bytes: Result<Bytes, BytesRejection>,
) -> Result<Json<Order>, Problem> {
    if !headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/xml"))
        })
    {
        return Err(Problem::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "carrier.message",
            "Bitte application/xml senden.",
        ));
    }
    let bytes = bytes.map_err(|e| {
        Problem::new(
            e.status(),
            "request.invalid",
            "Der Meldungstext konnte nicht gelesen werden.",
        )
    })?;
    let (customer, reference, receipt) = decode(&bytes)?;
    let mut tx = telco_service::provenance::begin(&s.pool).await?;
    let mut order: Order = sqlx::query_as(
        "SELECT * FROM carrier_orders
         WHERE carrier = $1 AND customer_number = $2 AND reference = $3 FOR UPDATE",
    )
    .bind(c.name)
    .bind(customer)
    .bind(reference)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Problem::not_found("Netzauftrag"))?;
    let open = order.completed_on.is_none() && order.cancelled_on.is_none();
    let today = s.today();
    match receipt {
        Receipt::Acknowledged if order.acknowledged => return Ok(Json(order)),
        Receipt::Confirmed(on) if order.confirmed_for == Some(on) => return Ok(Json(order)),
        Receipt::Completed(on) if order.completed_on == Some(on) => return Ok(Json(order)),
        Receipt::Cancelled(on) if order.cancelled_on == Some(on) => return Ok(Json(order)),
        Receipt::Acknowledged if open => order.acknowledged = true,
        Receipt::Confirmed(on) if open && order.acknowledged && order.confirmed_for.is_none() => {
            order.confirmed_for = Some(on);
        }
        Receipt::Completed(on) if open && order.confirmed_for.is_some() && on <= today => {
            store::step_in(
                &mut tx,
                today,
                order.subscription,
                Transition::Activate,
                on,
                "spri",
            )
            .await?;
            order.completed_on = Some(on);
        }
        Receipt::Cancelled(on) if open && on <= today => {
            store::step_in(
                &mut tx,
                today,
                order.subscription,
                Transition::Void,
                on,
                "spri",
            )
            .await?;
            order.cancelled_on = Some(on);
        }
        _ => return Err(conflict()),
    }
    sqlx::query(
        "UPDATE carrier_orders SET acknowledged = $2, confirmed_for = $3,
         completed_on = $4, cancelled_on = $5 WHERE subscription = $1",
    )
    .bind(order.subscription)
    .bind(order.acknowledged)
    .bind(order.confirmed_for)
    .bind(order.completed_on)
    .bind(order.cancelled_on)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(order))
}

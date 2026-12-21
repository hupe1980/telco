//! A sample operator, customer and contract.

use telco_core::contract::{Salutation, Terms};
use telco_core::document::{Address, Operator, Recipient};
use time::macros::date;

pub fn operator() -> Operator {
    Operator {
        name: "Stadtwerke Musterstadt GmbH".into(),
        address: Address::de("Am Werk 1", "12345", "Musterstadt"),
        phone: "0800 1234567".into(),
        email: "service@stadtwerke.example".into(),
        web: "www.stadtwerke.example".into(),
        agent: None,
        register: Some("Amtsgericht Musterstadt HRB 1234 · Geschäftsführung: Erika Muster".into()),
        accent: Some("#0a5c8a".into()),
    }
}

pub fn consumer(salutation: Salutation) -> Recipient {
    Recipient {
        name: "Max Mustermann".into(),
        address: Address::de("Hauptstraße 5", "12345", "Musterstadt"),
        consumer: true,
        salutation,
        customer_number: "KD-000001".into(),
    }
}

pub fn terms() -> Terms {
    Terms {
        consumer: true,
        start: date!(2026 - 10 - 01),
        initial_months: 24,
        notice_months: 1,
        renews: true,
    }
}

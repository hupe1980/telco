//! The shared profiles contractd takes under any event type, routed by their
//! `dataschema`: a sender's own `type` is provenance only.

use telco_service::feed::Declared;

/// The `appointment@1` profile's URN.
pub const APPOINTMENT: &str = "urn:open-utility-stack:appointment:1";

/// What contractd takes.
pub const CONTRACTD: &[Declared] = &[
    Declared {
        name: "appointment@1",
        dataschema: APPOINTMENT,
        meaning: "A field visit was agreed (confirmed), done (completed), failed or called off (cancelled): evidence for the § 58 Abs. 4 TKG case it names in client_reference, read in the sender's sequence order. Members the profile gained later are ignored.",
        route: "POST /appointment-cases/{id}/evidence",
    },
    Declared {
        name: "erasure@1",
        dataschema: crate::roles::ERASURE,
        meaning: "Another role erased a person: the customers whose hand-over that sender made are erased, and the answer is a de.telco.erasure.confirmed (erased, retained, pending until the last contract ends, or none-held).",
        route: "POST /inbox",
    },
];

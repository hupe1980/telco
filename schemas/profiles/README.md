# Shared profiles

The open-utility-stack contracts telco consumes or emits, copied unchanged from the stack's
`contracts/` so they can be read and checked offline. `just profiles` refreshes them from a
sibling checkout.

| Profile | `dataschema` | Consumed or emitted by |
|---|---|---|
| [account-holder@1](account-holder@1.schema.json) | `urn:open-utility-stack:account-holder:1` | billd states it for each account before its first handover, when another system keeps the accounts |
| [appointment@1](appointment@1.schema.json) | `urn:open-utility-stack:appointment:1` | contractd, `POST /appointment-cases/{id}/evidence` |
| [erasure@1](erasure@1.schema.json) | `urn:open-utility-stack:erasure:1` (and `#/$defs/Confirmation`) | contractd, `POST /inbox`; contractd emits both |
| [order@1](order@1.schema.json) | `urn:open-utility-stack:order:1` | contractd emits it (`de.telco.order.changed`) for each signup hand-over |
| [product-lifecycle@1](product-lifecycle@1.schema.json) | `urn:open-utility-stack:product-lifecycle:1` | contractd emits it (`de.telco.product.changed`) for each contract |
| [rated-charge@1](rated-charge@1.schema.json) | `urn:open-utility-stack:rated-charge:1` | billd hands it over (`de.telco.charge.rated`) for each line when another system issues the invoice, and for each compensation |
| [payment-outcome@1](payment-outcome@1.schema.json) | `urn:open-utility-stack:payment-outcome:1` | billd reads it from the account system's feed: a `booked` payment for a prepaid balance tops it up, a `returned` one takes it back |
| [bill-section@1](bill-section@1.schema.json) | `urn:open-utility-stack:bill-section:1` | billd hands it over (`de.telco.bill-section.stated`) for each contract with those lines |

Each profile comes with the stack's conforming `*.example.json` and refused
`*.invalid.json` cases. contractd's unit tests hold its `appointment@1` parser to both (except
a case marked `"for": "producer"`, which a tolerant reader ignores) and parse the
`erasure@1` example; billd's `tests/handoff.rs` validates every handover it sends against the
`account-holder@1`, `rated-charge@1` and `bill-section@1` schemas, and its stand-in account system states only `payment-outcome@1` documents the schema accepts. The three `common-*` schemas are the definitions the profiles reference by
URN.

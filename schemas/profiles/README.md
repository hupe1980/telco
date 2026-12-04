# Shared profiles

The open-utility-stack contracts telco consumes or emits, copied unchanged from the stack's
`contracts/` so they can be read and checked offline. `just profiles` refreshes them from a
sibling checkout.

| Profile | `dataschema` | Consumed or emitted by |
|---|---|---|
| [appointment@1](appointment@1.schema.json) | `urn:open-utility-stack:appointment:1` | contractd, `POST /appointment-cases/{id}/evidence` |
| [erasure@1](erasure@1.schema.json) | `urn:open-utility-stack:erasure:1` (and `#/$defs/Confirmation`) | contractd, `POST /inbox`; contractd emits both |
| [order@1](order@1.schema.json) | `urn:open-utility-stack:order:1` | contractd emits it (`de.telco.order.changed`) for each signup hand-over |
| [product-lifecycle@1](product-lifecycle@1.schema.json) | `urn:open-utility-stack:product-lifecycle:1` | contractd emits it (`de.telco.product.changed`) for each contract |

Each profile comes with the stack's conforming `*.example.json` and refused
`*.invalid.json` cases. contractd's unit tests hold its `appointment@1` parser to both (except
a case marked `"for": "producer"`, which a tolerant reader ignores) and parse the
`erasure@1` example. The two `common-*` schemas are the definitions the profiles reference by
URN.

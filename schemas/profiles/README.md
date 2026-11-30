# Shared profiles

The open-utility-stack contracts telco consumes, copied unchanged from the stack's
`contracts/` so they can be read and checked offline. `just profiles` refreshes them from a
sibling checkout.

| Profile | `dataschema` | Consumed by |
|---|---|---|
| [appointment@1](appointment@1.schema.json) | `urn:open-utility-stack:appointment:1` | contractd, `POST /appointment-cases/{id}/evidence` |

`appointment@1.example.json` is the stack's conforming example and
`appointment@1.invalid.json` its refused cases (the example with `set` applied and `drop`
removed); contractd's unit tests hold its parser to both. The two `common-*` schemas are the
definitions the profile references by URN.

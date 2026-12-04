+++
title = "Erase a customer"
description = "Erase a former customer's personal data on request, answer another system's erasure, and see what the law makes telco keep."
weight = 98

[extra]
topic = "Operate the services"
+++

Erase a former customer on request (Art. 17 GDPR): in the Desk, open the account, choose
**Kunde löschen**, enter the request's reference and confirm. telco removes the name,
address and contact, keeps bills and ledger as long as the law requires, and tells every
system that received the data to erase its copies (Art. 19 GDPR).

## Erase a customer

A customer can be erased once all of its contracts have ended or were voided. While a
contract is awaiting approval or in effect, contractd refuses with
`409 erasure.contract-active` and names the earliest day to try again.

```sh
curl -X POST http://localhost:9401/customers/$CUSTOMER/erasure \
  -H "Authorization: Bearer $OPERATOR_TOKEN" -H 'content-type: application/json' \
  -d '{"reference": "DSAR-2026-0173", "basis": "request"}'
```

- `reference` is the request as you file it: 1 to 128 printable ASCII characters.
- `basis` is one of `request` (the person asked), `consent-withdrawn`, `objection`,
  `retention-ended`, `order` (a court or an authority) and `other`.

Only an operator key may erase. The answer is the erasure record (`201`). Erasing the same
customer again answers the first record with `200` and changes nothing.

### What goes

In one transaction, contractd clears:

| Where | What |
|---|---|
| The customer | name, street, postcode and city (`erased_on` records the day) |
| Its billing accounts | invoice email, IBAN, mandate reference and signature date (the account pays by transfer from then on) |
| A migrated mandate | its reference |
| The signup hand-over | the digest of the seller's request |
| Cancellation declarations | name, email, contract description and reason, in the declaration and in its receipt |
| Appointment evidence | the field system's `performer` and `reason` |
| Replayable answers | any answer kept for an `Idempotency-Key` retry that names the customer |

What stays: the customer's id, country and form of address, and the ids, dates and terms
of its accounts and contracts.

billd follows the event and empties its copy of the name, address, invoice email and
masked IBAN; sealed bills, their files and the ledger are unchanged. accountingd (bank
references and amounts only) and portald (stateless) hold nothing to erase.

**Erase after the final bill.** A bill sealed after the erasure has no name or address to
print. Wait until the last bill for the ended contracts is sealed.

### What stays, and until when

Bills and journal entries must be kept (Art. 17(3)(b) GDPR). The periods run from the end
of the calendar year a record was made; telco counts from the erasure's year:

| Category | Norm | Kept until |
|---|---|---|
| `invoices` | § 14b UStG, § 147 AO | 31 December of the erasure's year + 8 |
| `ledger` | § 147 AO, § 257 HGB | 31 December of the erasure's year + 10 |

A customer that never had a contract in effect was never billed: nothing is retained.

## The event

Each erasure emits one `de.telco.customer.erased`: `subject` the request's
`client_reference` (never the person), no `partitionkey`, `dataschema`
`urn:open-utility-stack:erasure:1`, and an
[`erasure@1`](../../schemas/profiles/erasure@1.schema.json) document as data:

```json
{
  "profile": "erasure@1",
  "client_reference": "DSAR-2026-0173",
  "subject": { "kind": "party", "id": "0193a1b2-…", "scheme": "telco" },
  "also_known_as": [
    { "kind": "account", "id": "0193a1b3-…", "scheme": "telco" },
    { "kind": "contract", "id": "0193a1b4-…", "scheme": "telco" },
    { "kind": "other", "id": "SHOP-2026-0042", "scheme": "esales" }
  ],
  "basis": "request",
  "erased_at": "2028-12-01T09:30:00Z",
  "retained": [
    { "category": "invoices", "basis": "Art. 17(3)(b) GDPR with § 14b UStG, § 147 AO", "until": "2036-12-31" },
    { "category": "ledger", "basis": "Art. 17(3)(b) GDPR with § 147 AO, § 257 HGB", "until": "2038-12-31" }
  ]
}
```

It names the customer only by references consumers already hold: the customer, its
billing accounts and contracts, and each signup's order reference under the scheme of the
key that handed it over.

## Another system's erasure

A system that handed customers to telco through `POST /signups` (a shop, a CRM) can ask
contractd to erase them by sending its own `erasure@1` to contractd's `POST /inbox`,
signed with [Standard Webhooks](@/docs/webhooks.md). Configure one secret per sender:

```sh
TELCO_CONTRACTD_INBOX_ESALES=whsec_…   # comma-separated during a rotation, or …_FILE
```

The sender's name (`esales`) is the name of the API key it signs up customers with. A
delivery that verifies with no configured secret is `401 inbox.unauthenticated`.
contractd reads the document tolerantly (unknown members are ignored) and finds the
customers by the order references in `subject` and `also_known_as` among the signups
**that sender** handed over. Each event is taken once per sender; the same `source` and
`id` from another sender is `409 inbox.conflict`.

contractd answers on its feed with a `de.telco.erasure.confirmed`: `dataschema`
`urn:open-utility-stack:erasure:1#/$defs/Confirmation`, `subject` the id of the erasure
event it answers, no `partitionkey`; its data names the sender's subject and event
(`erasure`):

| `outcome` | When |
|---|---|
| `none-held` | No signup of that sender carries the references |
| `retained` | Erased; the bills and the ledger stay (`retained` says until when) |
| `erased` | Erased; the customer was never billed |
| `pending` | A contract still runs; `expected_by` is the day after it ends |

A `pending` request completes when the last running contract ends (the endings pass, or
voiding a contract awaiting approval): the customer is erased, `de.telco.customer.erased`
is emitted and the final answer follows. The request does not end a contract; one that
renews stays pending until it is terminated.

## The record

contractd keeps every erasure in the append-only `erasures` table: customer, reference,
basis, actor (the operator key's name, or `inbox:<sender>`), day and instant, the
references named and what was retained. Inbound requests and answers are kept the same
way (`erasure_requests`, `erasure_answers`).

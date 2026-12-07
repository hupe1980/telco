+++
title = "Resolve a missed appointment"
description = "Record field evidence, resolve responsibility, approve compensation and trace the credit to the account journal."
weight = 97

[extra]
topic = "Operate the services"
+++

A customer pays a fixed €60 per month. The installation firm confirms it missed an agreed visit. In **Terminfälle**, support can see the agreement and the failed visit, review the €12 proposal and follow the approved credit into the account journal.

## Open and review a case

From the consumer’s subscription in **Konto**, choose **Terminfall eröffnen**. Use one stable visit ID per appointment and select the reporting credential. Enter the fixed monthly charge agreed for the incident date and the reference to the contract or tariff document that establishes it. A bill total can include setup charges, usage and prorated days.

Record the agreed visit date and the outcome: done, failed, or called off and by whom. A report can arrive before the agreement. A proposal requires evidence linking the failure to an agreed visit day. Resolve disputed responsibility under **Verantwortung klären** with a reason; when reports disagree on the date, select a day supported by both an agreement and a failure report. New evidence before approval reopens an earlier decision.

For an eligible missed appointment, the rule compares €10 with 20% of the fixed contractual monthly charge and takes the higher amount, rounded once to cents. It covers agreed installation and service appointments on consumer contracts with an evidenced fixed monthly fee; other damages and customer groups need separate assessment. [§ 58 Abs. 4 TKG](https://www.gesetze-im-internet.de/tkg_2021/__58.html)

## From approval to the account

Approval freezes the amount, rule, business date and approving principal. contractd emits a signed event containing the subscription and case IDs. billd reads the immutable award from the configured contract source and submits it to accountingd. The case shows the journal reference once posted; an interrupted delivery retries with the same identity.

For the €60 example, the account receivable decreases by €12 and compensation expense increases by €12. The original invoice retains its charges, VAT and document number. If the account has no receivable yet, the entry produces a credit balance. No funds are transferred by this workflow.

## Connect a field system

Any field-service system reports a visit in the stack's shared profile [`appointment@1`](../../schemas/profiles/appointment@1.schema.json), a profile of TMF646 Appointment. contractd routes by `dataschema`, never by the event type, so each sender keeps its own type names.

Assign a named `field` credential in contractd and bind that name to the visit. In the local demo, the name is `fieldlink`. Use one name per sender and keep it when the credential rotates. Send CloudEvents 1.0 JSON to `POST /appointment-cases/{id}/evidence`:

| Envelope | Value |
|---|---|
| `type` | Your own, for example `de.fieldlink.visit.failed`. It is kept as provenance. |
| `subject` | The case ID from the path. |
| `dataschema` | `urn:open-utility-stack:appointment:1` |
| `sequence` | Your order of the reports for one case: 1 to 32 digits, zero-padded to one width (`0001`, `0002`). Recommended; reports are read in this order, not in arrival order. |
| `data` | `appointment@1`, with `client_reference` set to the case ID |

| `data.status` | Recorded as | Rules |
|---|---|---|
| `confirmed` | Termin vereinbart | `on.date` is the agreed day. Add `from` and `until` (local `HH:MM`) when a slot exists, or `half_day` (`morning` or `afternoon`) when only the half of the day was agreed, never both. No `reason`, `responsible` or `disputed`. |
| `failed` | Besuch ausgefallen | The day the visit failed, not after today. Name the side it fell on in `responsible`: `customer`, `firm`, `client` or `nobody` (for example severe weather). Set `disputed` when the two sides tell it differently. |
| `completed` | Arbeit erledigt | The day the work was done. Job acceptance or an agreed appointment alone does not establish completion. |
| `cancelled` | Termin abgesagt | `on.date` is the agreed day being called off; it may lie ahead, and `from`, `until` or `half_day` may repeat the slot. No `responsible` or `disputed`. Send `cancelled_at`, the instant it was called off (RFC 3339 in UTC, ending in `Z`), and `cancelled_by`: `firm` (the firm that was to come), `client` (the provider that ordered the visit) or `customer`. Only on `cancelled`. |

`on.zone` is `Europe/Berlin`. `performer` names the firm, and `appointment.id` your own ID for the visit; both appear on the case. `extensions` and members contractd does not know are accepted and not stored, so a minor addition to `appointment@1` does not break the sender.

### A call-off

The agreed day is the one in the latest `confirmed` report, in the sender's `sequence` (reports without one come after, in arrival order). Sequences of different widths, or two reports with one sequence and different content, send the case to **Verantwortung klären**: text order would be ambiguous. contractd assesses a call-off like this:

- Called off by `firm` or `client` on that agreed day: the provider missed the appointment. The case proposes the same award as a failed visit with `responsible` `firm`: for €60 a month, €12.
- Called off by `customer`: the customer caused it, and the case closes without an award.
- Without `cancelled_by` or `cancelled_at`, on another day than the latest agreed one, with no agreed visit, disputed, or beside a failed or completed visit: the case goes to **Verantwortung klären**, and support decides on the evidence. A call-off the day before may still count as missed; `cancelled_at` tells support how late it came.

Every award still needs an operator's approval. In the Desk, **Termin abgesagt** shows who called it off and when, and support can record a call-off by hand.

```json
{
  "specversion": "1.0",
  "id": "dispatch-5190",
  "source": "urn:fieldlink:regional-office",
  "type": "de.fieldlink.visit.cancelled",
  "subject": "019aa810-0000-7000-8000-000000000001",
  "sequence": "0002",
  "dataschema": "urn:open-utility-stack:appointment:1",
  "data": {
    "profile": "appointment@1",
    "client_reference": "019aa810-0000-7000-8000-000000000001",
    "status": "cancelled",
    "on": { "date": "2026-11-20", "zone": "Europe/Berlin" },
    "cancelled_at": "2026-11-20T06:15:00Z",
    "cancelled_by": "firm",
    "reason": "Monteur erkrankt."
  }
}
```

### A failed visit

```json
{
  "specversion": "1.0",
  "id": "dispatch-5182",
  "source": "urn:fieldlink:regional-office",
  "type": "de.fieldlink.visit.failed",
  "subject": "019aa810-0000-7000-8000-000000000001",
  "dataschema": "urn:open-utility-stack:appointment:1",
  "data": {
    "profile": "appointment@1",
    "client_reference": "019aa810-0000-7000-8000-000000000001",
    "appointment": { "id": "visit-3301" },
    "status": "failed",
    "on": { "date": "2026-11-20", "zone": "Europe/Berlin" },
    "performer": "Glasbau Nord GmbH",
    "responsible": "firm",
    "disputed": true,
    "reason": "Kunde und Disposition schildern den Termin unterschiedlich."
  }
}
```

Keep the same `source` and `id` on retry. An identical retry returns the same receipt. Changed content under the same identity returns HTTP 409 `appointment.conflict`. A field credential receives an acknowledgement and has no access to the case list or approval. Each refusal is an RFC 9457 problem with a `pointer` to the member and a `fix`:

| `code` | Meaning |
|---|---|
| `appointment.dataschema` | `dataschema` is missing or names another profile. |
| `appointment.subject` | `subject`, `data.client_reference` and the case in the path differ. |
| `appointment.zone` | `on.zone` is not `Europe/Berlin`. |
| `appointment.sequence` | `sequence` is not 1 to 32 digits. |
| `appointment.sender` | HTTP 403: the case is bound to another `field` credential. |
| `appointment.invalid` | Anything else the profile forbids, or a visit result dated after today. |

`GET /event-types` lists the profile under `consumes`. The profile, its [example](../../schemas/profiles/appointment@1.example.json) and its referenced definitions are published with these docs; validate with any JSON Schema 2020-12 validator or the stack's `contracts/check.py appointment@1 visit.json`.

## Replace a service

The contract source must expose the approved award at `GET /appointment-cases/{id}/award` to billd’s dedicated `billing-source` credential. The accounting interface accepts `POST /appointment-credits` with the private booking key. A retry of the same award has one financial effect. A different award under the same ID returns a conflict. A posted credit can be read at `GET /appointment-credits/{id}`. [Contract API](../../schemas/contract.openapi.yaml) · [Accounting API](../../schemas/accounting.openapi.yaml)

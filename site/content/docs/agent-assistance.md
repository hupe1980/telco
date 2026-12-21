+++
title = "Explain bill changes and review proposals"
description = "Explain bill changes by rule, check an AI assistant's answers against retained evidence, and review the credits, plan switches and replies it proposes."
weight = 97

[extra]
topic = "Operate the services"
+++

billd explains each bill change by rule, checks every figure an assistant states against retained evidence, and lets a named reviewer decide each remedy it proposes. Connect any assistant over MCP or REST. Example: a customer asks where a €20 top-up went; the assistant cites €5 spent and €15 available, proposes a credit when the customer disputes a charge, and the approved credit goes to the account system.

## Explain a bill change

On **Abrechnung**, **Änderung zum Vormonat** shows how the previous gross total becomes the current one. For net tariffs, the calculation adds the change in VAT. Equal and opposite position changes stay visible even when the total is unchanged.

Each changed position carries a cause decided by rules, such as „Der Rabatt ist nach seinem letzten Monat ausgelaufen.“, or **Ursache offen** when the evidence does not settle it. No model is involved. [How causes are decided](@/docs/explanations.md#compare-with-the-previous-month)

To answer the customer, expand the line under **Positionen** and choose **Antwort entwerfen (KI)**. The optional [reply drafter](https://github.com/hupe1980/telco/tree/main/services/agentd) rewords the line's briefing as a short German reply. Every number in the draft must appear in the briefing. Otherwise the Desk withholds the draft and names the number. Copy the draft only after reading it. [Draft API](../../schemas/agent.openapi.yaml)

## Explain a charge

1. Open a contact with an idempotent `PUT /agent/contacts/{id}` on billd. Send the billing account in `{"account":"<uuid>"}`. Reuse the same contact throughout the conversation.
2. Capture evidence with `POST /billing-accounts/{id}/agent-evidence`. Supply `{"kind":"wallet"}` or `{"kind":"bill","bill":"<uuid>"}`. The service returns the observation and typed facts.
3. Send the evidence ID, contact ID and selected claims to `POST /billing-accounts/{id}/agent-answers`. For a balance claim, use a field such as `{"field":"available","value":"15,00","unit":"eur"}`. The service checks the field, value and unit together. Each published sentence carries its evidence reference. Copy the disclosure and provenance along with the text when forwarding a draft.
4. Retrieve the retained answer with `GET /billing-accounts/{id}/agent-answers/{answer}`. When the evidence cannot support a claim, capture the relevant source or hand the contact to support.

## Decide and verify a remedy

1. Open **Vorschläge → Offen** and select a proposal. Its URL takes another authorized reviewer to the same record.
2. Check the requested effect against its source. For a dispute reply, **Quellen und geprüfte Angaben** shows the field, value and unit behind each sentence. Follow the link to the month or check the date of the wallet snapshot.
3. Enter a decision reason. A tariff-switch approval also needs the reference to the customer’s consent.

| Remedy | Review before approval | Evidence of completion |
|---|---|---|
| Credit | Month, cited line, requested EUR amount and what is left of the line | `gutschrift/<proposal>`, accepted by [the account system](@/docs/account-system.md) |
| Plan switch | Current tariff, target quote, subscription, effective date and reference to the customer’s consent | contractd change receipt |
| Dispute reply | Exact disclosed text, contact, cited observations and recipient | Delivery adapter’s acknowledgement and reference |

Keep the proposal open after approval to follow execution, or reopen it under **Alle**. A changed or expired proposal requires fresh evidence and review. A failed delivery retains its recorded outcome.

### Connect a proposing assistant

Use `POST /agent/proposals` or the scoped MCP tools at `/agent/mcp`. Supply a unique proposal ID, account, contact, reason and action. Reuse the ID on retry. Link reviewers to `/vorschlaege/{id}` on their Desk.

Delivery adapters poll `GET /agent/dispatches` and send the approved message. Deduplicate at the delivery provider by proposal ID. Acknowledge the recipient, outcome and delivery reference with `PUT /agent/dispatches/{id}/ack`.

## Configure reviewer identities

Assign one named `reviewer` key per authorized person. The Desk edge uses the operator credential for ordinary work. For a decision, Caddy calls the deployment’s `DESK_REVIEW_AUTH` at `/review-session`. The adapter authenticates the signed-in session and supplies `X-Telco-Reviewer-Authorization: Bearer <personal reviewer key>` on success. Deny unrecognized sessions. Keep the adapter and billd on trusted transport, expose only the Desk to the browser and protect the whole Desk with operator sign-in. For a single-user loopback development Desk, set `TELCO_DESK_REVIEWER_TOKEN` to that developer’s named reviewer credential. A `proposer:<account-uuid>` credential can prepare remedies for one billing account. Assign a separate `reply-delivery` credential to the delivery adapter.

An answer that reaches the customer opens with „KI-gestützte Antwort. …“, repeats that sentence in `disclosure` and marks it in `provenance`: `{"origin": "ai-assisted", "verification": "field-bound", "rendering": "deterministic", "language": "de"}`. `GET /agent/dispatches` hands that body to the delivery adapter unchanged; deliver the text verbatim and keep the marking with it (a message header or metadata). A model behind the reply drafter brings its own provider and deployer obligations. [EU AI Act, Article 50](https://ai-act-service-desk.ec.europa.eu/en/ai-act/article-50)

## Measure confirmed resolutions

A customer confirms a retained answer with `PUT /agent/contacts/{id}/outcome` and `{"outcome":"confirmed","account":"<uuid>","answer":"<uuid>"}`; `handoff` or `reopened` record escalation, and every proposal records a handoff. The Desk reports by the month the contact opened: seven calendar days after confirmation, a contact without handoff, human decision or reopening counts as self-service. Reopening revises the original cohort, outcome counts overlap, and the percentage (rounded down) uses all distinct eligible contacts.

For a tariff comparison or a customer-supplied calculation, use the anonymous checks. [Public tariff receipts](@/docs/public-checks.md)

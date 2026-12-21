+++
title = "Operator Desk"
description = "Use the operator Desk to find accounts, explain every line, follow handovers to the account system, review proposals and claims, and deploy it safely."
weight = 98

[extra]
topic = "Operate the services"
+++

The Desk is telco's operator web app: look up an account, explain a line, see why a month is waiting and decide claims and proposals. On a phone, **Bereiche** opens the same workspaces as the desktop sidebar.

[![Eingang: what is waiting, and what to do about it](../../screenshots/desk-eingang.thumb.png)](../../screenshots/desk-eingang.png)
[![An account: the contract as a line, every closed month, one timeline](../../screenshots/desk-konto.thumb.png)](../../screenshots/desk-konto.png)
[![A closed month: its lines, what was handed over and in which state](../../screenshots/desk-rechnung.thumb.png)](../../screenshots/desk-rechnung.png)
[![Positionen: every line recomputed, one opened with Warum? to its claims and evidence](../../screenshots/desk-warum-light.thumb.png)](../../screenshots/desk-warum-light.png)
[![The same explanation in dark](../../screenshots/desk-warum-dark.thumb.png)](../../screenshots/desk-warum-dark.png)
[![A fibre price book with its plans and golden tests](../../screenshots/desk-preisbuch.thumb.png)](../../screenshots/desk-preisbuch.png)
[![The test clock with +1 Tag and +1 Monat](../../screenshots/desk-zeitreise.thumb.png)](../../screenshots/desk-zeitreise.png)
[![Neukunde: the form beside the quote as it will be billed](../../screenshots/desk-neukunde.thumb.png)](../../screenshots/desk-neukunde.png)
[![Webhooks per service: who receives what, whether it arrives, test, log, replay](../../screenshots/desk-webhooks.thumb.png)](../../screenshots/desk-webhooks.png)

On **Abrechnung**, **Positionen** shows each line as confirmed or not, and **Warum?** lists its claims and evidence. **Änderung zum Vormonat** names the cause of each change. [Charge explanations](@/docs/explanations.md)

**Netz** shows each carrier order’s requested and confirmed dates, completion and cancellation. [Open-access provisioning](@/docs/open-access.md)

Open **Online-Abrechnung** to trace a grant from the network request to the wallet and its mediation copy. [Operate online charging](@/docs/online-charging.md)

On **Konto**, open **Prepaid-Guthaben** to enroll subscriptions, record a top-up, change a monthly limit or view the customer statement. [Prepaid accounts](@/docs/prepaid.md)

On the same page, **Tarifprüffall (JSON)** downloads its rating inputs and expected result. [Replay a closed month](@/docs/golden-tests.md)

## Work from the keyboard

| Keys | Does |
|---|---|
| Ctrl+K, ⌘K on macOS | Opens the palette: type an area or a customer, press Enter |
| `/` | Goes to the customer search |
| `g`, then a letter | Goes to an area; the letter stands beside it in the palette |
| `?` | Lists every key |

Single keys do nothing while you type or a dialog is open. If they disturb a screen reader or speech input, switch them off in the key list; the browser remembers it.

The Desk follows the system's light or dark setting, more contrast and reduced motion. A state is always a word with an icon and a tint: refused or failed, a deadline is near, settled, waiting on someone.

## Find the account behind a call

Press `/`, enter a name or the printed customer number, and press Enter. Open the result directly when it has one account. For a customer with several accounts, ask for the customer number on the invoice. **Weitere Treffer laden** continues the same search. Select a month, then use **Zum Konto** beside its billing period to return.

In **Eingang**, **Weitere Sperren laden** continues the list of held months. A count labelled **angezeigt** describes the rows loaded so far. **Stand aktualisieren** refreshes the list after another employee corrects a hold.

The `GET /customers?q=…` and `GET /holds` APIs return `items` and `next`. Send the value of `next` as `after` to continue. A null value marks the end. Customer pages contain up to 20 matches and hold pages up to 50 account-months.

## The views

| View | Shows | Changes |
|---|---|---|
| **Eingang** | Held months, handovers [the account system](@/docs/account-system.md) has not accepted (what waits behind one is folded under it), and contract event deliveries, each with its own status | Open **Nachweis zur Sperre**, send a refused handover again or follow a delivery backlog to **Webhooks** |
| **Konten** | Search by name or customer number as you type (from two characters) | „Neukunde" |
| **Neukunde** | The first month and later price steps for the selected plan and start date | Review the quote and submit the signup |
| **Konto** | Address, invoice delivery, contract dates, closed months and account history | Record a move, change the invoice email, or erase a former customer (**Kunde löschen**, [Erase a customer](@/docs/erasure.md)) |
| **Störungsfälle** | Outage claims, receipt numbers and supporting evidence | Record a claim, recover its receipt and approve compensation |
| **Vorschläge** | Pending credits, tariff switches and dispute replies | Inspect the evidence, record a decision or reopen its receipt from **Alle**. [Proposal review](@/docs/agent-assistance.md) |
| **Terminfälle** | Visit evidence, responsibility, proposed amount and reference at the account system | Register a visit, record evidence, resolve a disputed report and approve compensation |
| **Umstieg** | Migration shadow run and billing differences | Open a local JSON report |
| **Netz** | Carrier orders, appointments and completion | Inspect the date that triggers wholesale billing |
| **Gesprächsimporte** | The latest switch batches and their accepted, held or rejected records | Expand a receipt to match an outcome to its source row |
| **Mobilfunk** | Held records by source, receipt day and unit | Map a rating group, retry a container or record a documented exclusion. [Mobile usage](@/docs/mobile-usage.md) |
| **Anschlussnutzung** | Monthly source records with exact quantities and the months that billed them | Open from a contract or a sealed usage charge, select a month and follow its records. [Monthly billing](@/docs/billing.md) |
| **Abrechnung** | A closed month: number, net, VAT, gross and hash, each line with „Warum?“, the change since the previous month, and what was handed to [the account system](@/docs/account-system.md), and its state | Send a refused handover again |
| **Zeitreise** | All four service clocks | „+1 Tag", „+1 Monat", a date: contractd first (it delivers the day's facts), then chargingd, billd and usaged; lists what the passes did |
| **Preisbuch** | The loaded books; a book's plans at their regular monthly price and its golden tests; two versions compared case by case, largest change first | — |
| **Webhooks** | Subscribers, event filters, delivery status and recent attempts | Register, test, replay or delete a webhook |

Neukunde takes its business date from contractd. Changing the tariff or start requests a fresh quote; changing the tariff, start, customer type or minimum term clears the summary confirmation. Submit is available once billd returns the quote and the address is complete. Tick the approval only when the customer has confirmed the contract summary. If the connection drops, „Denselben Auftrag erneut senden“ resends the same payload and order reference.

A refusal shows the service, its `detail`, its `code` and the fix when it names one. An
unreachable service is named; the rest of the screen stays.

## Run it

```sh
just demo     # Docker Compose: everything, seeded, the Desk on http://localhost:9400
# or, to work on it:
just dev      # local services and the Desk on http://127.0.0.1:5179
just seed     # a year of bills to look at
```

Under `just dev` the Desk runs on Vite; under `just demo` it is the built app behind
Caddy. The page calls `/api/contractd/*`, `/api/billd/*`, `/api/usaged/*`
and `/api/chargingd/*` on its own origin; the dev server or edge
forwards them and adds `Authorization`. The browser never sees the token.

## Deploy it behind an edge

The Desk is static files. An edge serves them and forwards the API paths with the token;
`web/desk/Caddyfile` is that edge:

```sh
cd web/desk && npm ci && npm run build
TELCO_TOKEN=… CONTRACTD_URL=http://contractd:9401 BILLD_URL=http://billd:9402 USAGED_URL=http://usaged:9403 CHARGINGD_URL=http://chargingd:9405 caddy run
```

What the edge guarantees, and `npm run guards` checks:

- **The bundle holds no token.** It is built with a token in the environment and
  searched for it.
- **Only operator API routes are forwarded**, with `Authorization` replaced by the
  edge's token; cookies are dropped. `/inbox` (signed deliveries) and `/mcp` (agents)
  are never routed.
- **A strict content security policy**: `script-src 'self'`, `connect-src 'self'`,
  `frame-ancestors 'none'`. Letters and the prepaid statement render in an `<iframe sandbox="">`, without
  scripts and without access to the Desk's origin.
- **The dev edge listens on 127.0.0.1 only.**

Put your sign-in in front of the edge (an identity-aware proxy, `forward_auth`). The edge supplies the operator token for routine requests. Proposal decisions require a personal reviewer credential. [Configure reviewer authentication](@/docs/agent-assistance.md)

## Gesprächsimporte

Open **Gesprächsimporte** to reconcile a switch export. Match its UUID to the receipt, then expand the batch for the source record numbers and German reasons for held or rejected calls. [Switch import workflow](@/docs/voice-imports.md)

## Review an outage claim

In **Störungsfälle**, enter the **Eingangsbeleg** UUID to find the original receipt and open its case. For a phone, written or in-person claim, open the case and enter the time on the source record in **Berlin time**. When the clocks go back, use the source record to choose the UTC offset. A time in the skipped spring hour needs correction.

If the reply is lost, retry the same submission with the displayed request number. After confirmation, give the claimant the receipt UUID; a separate claim needs a new intake. Review the fee and eligibility findings before approving the current revision. [Outage calculation and receipt](@/docs/service-status.md#resolve-a-total-fibre-outage)

Production writes require the sign-in adapter configured with `DESK_OPERATOR_AUTH`. Its `/operator-session` endpoint returns the signed-in operator’s credential in `X-Telco-Operator-Authorization`. The edge forwards the credential directly to contractd.

## Resolve a missed appointment

On a consumer’s **Konto**, select **Terminfall eröffnen** beside the subscription. Record the agreed monthly fee and its tariff reference. Reuse the visit UUID and named field or integration key when an external system will report evidence. For manual entry, the Desk supplies a visit UUID.

Open **Terminfälle** to follow a case. Each report keeps its event ID, source, submitting key, event type and visit ID; a report recorded by hand uses the same `appointment@1` profile as a field system. Record a disputed responsibility under **Verantwortung klären**, and choose between conflicting visit dates under **Belegter Besuchstag**. contractd calculates the proposal; approval submits the credit, and the case shows its reference once the account system has it. [Appointment evidence and compensation](@/docs/appointments.md)

## Review a migration shadow run

Open **Umstieg** and choose the JSON report from `telco migration shadow`; it stays in the browser tab’s memory. Search by account, invoice or month and select **Nur zu prüfen** for differences. An invoice shows net, VAT and gross and the changed positions with their tariff rules; offsetting line changes stay visible when gross totals agree. **Ungeklärter Rest** is the gross difference the listed lines leave unexplained.

Add the summary from `telco migration reconcile` to see the register count, turnover and discrepancies per month; the Desk checks its fingerprints against the report. The Desk checks structure and cent arithmetic only: `telco migration verify package.json report.json` recomputes the report from the snapshot. [Run a migration rehearsal](@/docs/migration.md)

## Built with

React 19, Vite, Tailwind 4, React Aria Components, TanStack Router and Query, with clients
typed from the services’ OpenAPI documents (`npm run gen:api`). `just desk-check`
typechecks, lints, tests, builds and runs the guards, including a 300 KB gzip budget.

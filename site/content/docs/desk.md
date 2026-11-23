+++
title = "The Desk"
description = "The operator's work surface over contractd and billd: Eingang, Konten, Rechnung, Zeitreise, Preisbuch — how to run it, and how to deploy it behind an edge that holds the token."
weight = 98
+++

The Desk is where a person looks at what telco does. It answers „why is my bill
higher?", releases a held bill and checks a new price book, all on one screen, with
the same answers the API gives.

*The Desk shows; the services decide.* Every figure comes from a service's answer, and
every change is a service's operation. The Desk computes nothing that decides, so
replacing a service never means rewriting it.

[![Eingang: a held bill with its fix and an E-Mail eintragen button](../../screenshots/desk-eingang.thumb.png)](../../screenshots/desk-eingang.png)
[![An account: payment, the contract as a line, every bill, one timeline](../../screenshots/desk-konto.thumb.png)](../../screenshots/desk-konto.png)
[![A bill as the customer sees it, beside its facts](../../screenshots/desk-rechnung.thumb.png)](../../screenshots/desk-rechnung.png)
[![A price book compared with its previous version, case by case](../../screenshots/desk-preisbuch.thumb.png)](../../screenshots/desk-preisbuch.png)
[![The test clock with +1 Tag and +1 Monat](../../screenshots/desk-zeitreise.thumb.png)](../../screenshots/desk-zeitreise.png)
[![Neukunde: the form beside the quote as it will be billed](../../screenshots/desk-neukunde.thumb.png)](../../screenshots/desk-neukunde.png)
[![Webhooks per service: who receives what, whether it arrives, test, log, replay](../../screenshots/desk-webhooks.thumb.png)](../../screenshots/desk-webhooks.png)

## The views

| View | Shows | Changes |
|---|---|---|
| **Eingang** | Every month that waits, with its account, why, and the one field that fixes it; whether contractd's deliveries are behind. Empty, it says so in one sentence. | The missing invoice email, in place |
| **Konten** | Search by name or customer number as you type (from two characters; ⌘K or `/` anywhere) | „Neukunde" |
| **Neukunde** | The customer, the plan (gross books first for a consumer, net for a business) and the start; beside them the quote as it will be billed — the sentence, the first bill's lines with their „Warum?", the price steps — updating as they change | „Vertrag anlegen": one signup call; a press repeated after a lost answer replays, never signs twice |
| **Konto** | Customer, address, payment (IBAN masked), each contract as a line from start to the end of the minimum term with the last day to cancel, every bill, and one timeline of both services' events | A move, the invoice email — contractd's dated changes |
| **Rechnung** | The bill page exactly as billd serves it, in a sandboxed frame, beside number, net, VAT, gross and hash; PDF and e-invoice | „Stornieren" with a reason creates the Stornorechnung |
| **Zeitreise** | Both test clocks | „+1 Tag", „+1 Monat", a date: contractd first (it delivers the day's facts), then billd; lists what the passes did |
| **Preisbuch** | The loaded books; a book's plans at their regular monthly price and its golden tests; two versions compared case by case, largest change first | — |
| **Webhooks** | Per service, every webhook: its URL, its types, who owns it, and one word for whether it arrives (nichts offen, unterwegs, Fehler, pausiert); the last delivery attempts with answer and duration | „Webhook anlegen" (the secret shown once, with Kopieren), „Testen", „Alles erneut zustellen", „Löschen" — the last two ask once more |

A refusal is shown as the service said it: its `detail`, its `code`, which service, and
the fix when it named one. An unreachable service is named; the rest of the screen
stays.

## Run it

```sh
just demo     # Docker only: everything, seeded, the Desk on http://localhost:9400
# or, to work on it:
just dev      # contractd 9401, billd 9402 and the Desk on http://127.0.0.1:5179, one log
just seed     # a year of bills to look at
```

Under `just dev` the Desk runs on Vite with the token in its environment; under
`just demo` it is the built app behind Caddy. The page calls
`/api/contractd/*` and `/api/billd/*` on its own origin; the dev server forwards them
and adds `Authorization`. The browser never sees the token.

## Deploy it behind an edge

The Desk is static files. In a deployment, an edge serves them and forwards the API
paths with the token. `web/desk/Caddyfile` is that edge:

```sh
cd web/desk && npm ci && npm run build
TELCO_TOKEN=… CONTRACTD_URL=http://contractd:9401 BILLD_URL=http://billd:9402 caddy run
```

What the edge guarantees, and `npm run guards` checks:

- **The bundle holds no token.** It is built with a token in the environment, then
  searched for it.
- **Only the two API prefixes are forwarded**, with `Authorization` replaced by the
  edge's token; cookies are dropped. `/inbox` (signed deliveries) and `/mcp` (agents)
  are never routed.
- **A strict content security policy**: `script-src 'self'`, `connect-src 'self'`,
  `frame-ancestors 'none'`. Bill pages render in an `<iframe sandbox="">`, without
  scripts and without access to the Desk's origin.
- **The dev edge listens on 127.0.0.1 only.**

Put your sign-in in front of the edge (an identity-aware proxy, `forward_auth`). One
operator token serves the whole Desk; roles per key come with M18.

## Built with

React 19, Vite, Tailwind 4, React Aria Components, TanStack Router and Query, and a
client typed from both services' OpenAPI documents (`npm run gen:api`; the check fails
when they are stale). `just desk-check` typechecks, lints, tests and builds it, and runs
the guards; CI does the same. The production bundle is about 145 KB gzipped.

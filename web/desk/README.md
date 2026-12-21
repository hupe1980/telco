# 🖥️ The Desk

The operator console (React) over contractd, billd, usaged, chargingd and the optional agentd. Each service calculates its own figures and authorizes writes.

The sidebar groups work into **Arbeitsplatz**, **Abrechnung** and **Betrieb**; on phones, open **Bereiche**. Ctrl+K (⌘K on macOS) opens every area and customer by name, `/` searches, `g` and a letter goes to an area, `?` lists the keys.

| View | Route |
|---|---|
| Eingang — held bills, evidence, corrections and contract event delivery status | `/` |
| Konten — search by name or `KD-…` | `/konten?q=` |
| Neukunde — select a tariff, review its quote and record summary approval | `/neukunde` |
| Gesprächsimporte — switch receipts and outcomes by source row | `/nutzung` |
| Vorschläge — pending decisions, history and a direct link to each proposal and receipt | `/vorschlaege`, `/vorschlaege?ansicht=alle`, `/vorschlaege/$id` |
| Online-Abrechnung — quota sessions and settlement | `/online-abrechnung` |
| Mobilfunk — [held rating groups, tariff mappings and documented exclusions](../../site/content/docs/mobile-usage.md) | `/mobilfunk` |
| Störungsfälle — record the original receipt in Berlin time, recover a claim by its **Eingangsbeleg**, and review or approve the credit | `/stoerungen`, `/stoerungen/$id` |
| Terminfälle — appointment evidence, responsibility, approval and reference at the account system | `/terminfaelle`, `/terminfaelle/neu`, `/terminfaelle/$id` |
| Umstieg — review a shadow run and compare its legacy invoices with an independent register | `/umstieg` |
| Netz — carrier reference, confirmed appointment and billing start | `/netz` |
| Webhooks — subscriptions, delivery attempts and replay | `/webhooks` |
| Konto — customer, contracts, closed months, timeline, [prepaid wallet](../../site/content/docs/prepaid.md) and **Kunde löschen** ([erasure](../../site/content/docs/erasure.md)) | `/konten/$account` |
| Anschlussnutzung — measured units by source record and month, with links to the months | `/anschluesse/$subscription/nutzung?monat=YYYY-MM` |
| Abrechnung — a closed month: each line with **Warum?**, the change since the previous one, what was handed to the account system, **Tarifprüffall (JSON)**, and an optional [reply draft](../../services/agentd) | `/abrechnungen/$bill` |
| Zeitreise — service test clocks in delivery and billing order | `/zeitreise` |
| Bausteine — every shared component in every state, on invented data | `/dev/gallery` |
| Preisbuch — books, plans, golden tests, two versions compared | `/preisbuch`, `/preisbuch/$ref?gegen=` |

## Run

```sh
just dev    # local services and the Desk on http://127.0.0.1:5179
just demo   # or all of it in Docker, the built Desk behind Caddy on http://localhost:9400
```

The page calls `/api/<service>/*` on its own origin. The edge — the Vite server here, the [Caddyfile](Caddyfile) in a deployment — forwards those calls and adds the token from `TELCO_TOKEN`. `/inbox` and `/mcp` are never routed.

## Deploy

```sh
npm ci && npm run build
TELCO_TOKEN=… CONTRACTD_URL=http://contractd:9401 BILLD_URL=http://billd:9402 USAGED_URL=http://usaged:9403 \
  CHARGINGD_URL=http://chargingd:9405 caddy run
```

Put your sign-in in front of Caddy. For reply drafts, also set `AGENTD_URL` and `AGENTD_TOKEN`.

## Check

```sh
npm run check         # fresh API types, tsc, Biome, Vitest, build, guards
npm run check:layout  # run against just dev with Chrome or Chromium
```

`check:layout` opens every workspace and the gallery at phone and desktop widths, runs axe in light, dark and more contrast and exercises keyboard navigation; add `-- --seeded` after `just seed` to follow the mobile journey. Set `TELCO_DESK` for another Desk URL or `CHROME_PATH` for a browser. `npm run guards` fails if a token reaches the bundle, if the two edges disagree on content security policy or routes, if the dev edge leaves 127.0.0.1, or if the bundle exceeds 300 KB gzipped. `npm run gen:api` regenerates `src/api/*.gen.ts` from `services/*/openapi.yaml`.

| Path | What |
|---|---|
| `src/api/` | The typed clients, the problem type, what the Desk reads |
| `src/design/` | `stack.css` and `Icon.tsx`, copied unchanged from the Open Utility Stack (`just design`); `tokens.css`, the Desk's own additions |
| `src/ui/` | Shell (navigation, business date, search), palette and keys, areas, accessible names, bits, dialogs |
| `src/views/` | Views and their forms |
| `src/test/` | Vitest with Testing Library, against a stubbed edge |

## Named reviewers and operators

Proposal decisions need a reviewer identity adapter in `DESK_REVIEW_AUTH`; outage receipt lookup, intake, review and approval need a named operator through `DESK_OPERATOR_AUTH`, whose `/operator-session` endpoint authenticates the Desk session and returns the operator key in `X-Telco-Operator-Authorization: Bearer <key>`. For single-user loopback development, set `TELCO_DESK_REVIEWER_TOKEN` and `TELCO_DESK_OPERATOR_TOKEN` instead. [Review workflow](../../site/content/docs/agent-assistance.md) · [Desk guide](../../site/content/docs/desk.md)

+++
title = "Charge explanations"
description = "Find out why a bill line costs what it costs: telco recomputes each closed line and cites the tariff rule, contract date or usage records behind it."
weight = 50

[extra]
topic = "Understand the billing core"
+++

telco explains every line of a closed month: it recomputes the line from its retained facts, then states claims that each cite their evidence, or says what is missing. Example: a first fibre month shows 43,54 € instead of the monthly price because the contract began on 5 October, so 27 of 31 days were charged.

## Ask why a line costs what it costs

In the Desk, open a closed month (**Abrechnung**) and expand a line under **Positionen**. From a terminal, run [`telco why`](@/docs/cli.md#why):

```text
$ telco why 01a1f7c8-… 1
Abrechnung UE-2026-000001

   1  Glasfaser 1000                                   43,54 €  ✓ nachgerechnet
      „Glasfaser 1000“ kostet 43,54 € laut Preisbuch 2026-11.
      ↳ Tarif example-fibre@2026-11 · plan.glasfaser-1000.recurring.base
      Anteilig für 27 von 31 Tagen (05.10.2026–31.10.2026), weil der Vertrag am 05.10.2026 beginnt.
      ↳ Vertragsbeginn 05.10.2026
```

[![Positionen in the Desk: one line opened with Warum?, its claims and their evidence](../../screenshots/desk-warum-light.thumb.png)](../../screenshots/desk-warum-light.png)
[![The same view in dark](../../screenshots/desk-warum-dark.thumb.png)](../../screenshots/desk-warum-dark.png)

billd serves the same explanation at `GET /bills/{id}/explanation`. It reads the sealed bill and changes nothing.

## How a line is confirmed

billd loads the rating facts retained with the sealed bill and the price book version the bill pins. It checks the book's fingerprint and recomputes the bill. A line is **nachgerechnet** (confirmed) only when the recomputed line and every charge behind it equal the sealed ones.

Rules then state what the line consists of. Each claim comes from a closed set and cites its evidence:

| Claim | Says | Cites |
|---|---|---|
| `price` | The tariff price of the position | Price book, fingerprint and rule |
| `proration` | Active days of the month | The contract start, end or plan change that caused them |
| `discount`, `last-discount-month` | Discount month n of m, and that the next bill no longer has it | Rule |
| `one-off` | A setup or termination charge | Rule and contract date |
| `usage` | Events, measured and rounded units, included allowance, tier | Rule and usage record ids |
| `correction` | A previous month recomputed: new amount, old amount, difference | The previous month's charges |

## When a line stays unconfirmed

A line is **nicht bestätigt** when telco cannot prove it. The verdict names the reason, and the line has no claims:

| Reason | Meaning |
|---|---|
| `record` | The rating facts have expired or were never retained |
| `book` | The pinned price book version is not loaded |
| `fingerprint` | The loaded book differs from the sealed one |
| `recomputation` | Recomputing gives a different line |
| `contract-date` | No contract date explains the proration |

## Compare with the previous month

The **Änderung zum Vormonat** card compares a month with the preceding one on the same billing account (`GET /bills/{id}/comparison`). The gross difference is split into position changes, and each change gets a cause from the two explanations: `discount-ended`, `prorated`, `usage-changed`, `corrected`, `price-changed`, `one-off`, or `open` when the rules cannot tell. A cause is never inferred from amounts alone. [Explain a bill change](@/docs/agent-assistance.md#explain-a-bill-change)

## Test the explanations with your own cases

A case is a JSON file holding a sealed bill, its rating facts, one line number and the expected briefing: verdict, claims, values and citations. The grader is strict. A missing claim, a wrong value, a missing citation or an invented one fails the case. telco ships 14 cases in [`samples/explain`](https://github.com/hupe1980/telco/tree/main/samples/explain) and checks in CI that an empty briefing fails every case.

```text
$ telco price explain samples/explain --book pricebooks/example-fibre
✓ first-month-base  A line that starts on the 5th pays 27 of 31 days of the monthly price.
…
14 von 14 Fällen bestanden.
```

## The trace on every charge

Every `Charge` carries the trace that explanations draw on:

| Field | Example |
|---|---|
| `trace.rule` | `plan.glasfaser-1000.usage.calls-mobile` |
| `trace.book_version`, `trace.book_hash` | `2026-11`, `sha256:fe9f…` |
| `trace.days` | 16 of 31 (prorated) |
| `trace.units_raw`, `trace.units_rounded` | 754 → 780 seconds |
| `trace.allowance` | 25 GB from `data` |
| `trace.tier` | tier 2 |
| `trace.usage` | the usage record ids |
| `trace.discount_month` | month 2 of 3 |
| `explanation` | „Anrufe in Mobilfunknetze“: 1 Vorgang, gemessen 12:34 Min., im 60/60-Takt gerundet auf 13 Min.; berechnet 13 Min. zu 0,19 € je Minute. Preisbuch 2026-11. |

The book hash changes when any priced value changes, not with file order, comments or formatting.

**No destination numbers.** A usage record has an id, a kind, a date and a quantity, and no field for a phone number; a record that carries one is refused when deserialized. The itemised bill is built by usaged from its own call records ([Fixed-line itemisation](@/docs/voice-itemisation.md)).

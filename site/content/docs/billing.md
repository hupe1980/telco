+++
title = "Monthly billing"
description = "How billd composes advance charges, usage and corrections, closes each month once, hands it to the account system and answers line objections."
weight = 88

[extra]
topic = "Operate the services"
+++

billd closes each billing account's month once: it **composes** the lines from contracts, price books and usage, seals them and hands them to [the account system](@/docs/account-system.md), which issues the invoice. A closed month is never edited; a later change is settled on the next month.

The month M carries, per subscription:

| Lines | What | Example |
|---|---|---|
| **Advance** | M's monthly charges, one-offs and discounts, for the days the subscription is active under each plan assignment | „Glasfaser 1000 49,99 €" |
| **Corrections** | Month M−1 re-rated with today's facts, minus what M−1's bill charged | „Korrektur November 2026: Glasfaser 2000 5,00 €" |
| **Usage** | The usage dated in M−1, in arrears | „Anrufe in Mobilfunknetze (13 Min.) 2,47 €" |

A plan change, termination or late activation settles on the next bill without a
manual correction. Corrections compare per item and VAT rate: a plan change shows the
net change of the base fee as one line, unchanged items stay off the bill.

```rust
use telco_core::bill::{BillInput, PlanSlice, SubscriptionInput, compose};
use time::macros::date;

# let book = telco_core::compile(&[("book.toml".to_owned(), br#"
# [book]
# id = "fibre"
# version = "2026-11"
# prices = "gross"
# currency = "EUR"
# [tax.standard]
# rates = [{ from = "2021-01-01", percent = "19" }]
# [plan.g1000]
# name = "Glasfaser 1000"
# tax = "standard"
# recurring.base = { label = "Glasfaser 1000", amount = "49.99" }
# "#.to_vec())])?;
let books = |reference: &str| (reference == "fibre@2026-11").then_some(&book);
let running = SubscriptionInput {
    id: "s1".into(),
    active_from: Some(date!(2026 - 01 - 01)),
    ends_on: None,
    slices: vec![PlanSlice { plan: "g1000".into(), book_version: "fibre@2026-11".into(), from: date!(2026 - 01 - 01), to: None }],
};
// December is billed in advance on 1 December…
let dec = compose(&books, &BillInput { period: "2026-12".parse()?, subscriptions: std::slice::from_ref(&running), usage: &[], billed_previous: &[] })?;
// …the contract then ends on 15 December: January credits the rest.
let ended = SubscriptionInput { ends_on: Some(date!(2026 - 12 - 15)), ..running };
let jan = compose(&books, &BillInput { period: "2027-01".parse()?, subscriptions: &[ended], usage: &[], billed_previous: &dec.charges })?;
assert_eq!(jan.totals.lines[0].label, "Korrektur Dezember 2026: Glasfaser 1000");
assert_eq!(jan.totals.lines[0].amount.to_string(), "-25.80"); // 16 of 31 days
# Ok::<(), telco_core::Refusal>(())
```

## The open bill

"Your bill so far" is the same composition, run for the next month without sealing
(`GET /billing-accounts/{id}/open-bill`). When nothing changes in between, the sealed
bill equals the preview.

## Closing a month

billd closes each billing account's month once, from the first of the month (or from
the first activation). Missed months are caught up in order. Each is one transaction:

1. lock the account;
2. compose;
3. allocate the next number of a gapless series (`UE-2026-000001`), after composition,
   so a refused month returns its number;
4. store the lines with a SHA-256 of their canonical JSON (compact UTF-8, object keys sorted recursively);
5. mark the usage as billed;
6. queue the handover: each line's amount (with VAT for consumers, without for business), its evidence and what it corrects;
7. emit `de.telco.bill.sealed`.

A closed month cannot be updated or deleted by any role. The number is not an invoice
number: the account system gives the invoice its own.

- **Held:** if a subscription pins a price-book version that is not loaded, the
  account's month is held, recorded once as `de.telco.bill.held`, and other accounts
  carry on.
- **Final:** when every subscription ended before the month, it is marked `final`, and
  nothing is closed after it.
- **Corrections:** a fact that changes later is settled line by line in the next month.
  Only the month before is recomputed. If a change reaches further back, give the older
  months back as credits.
  A reviewed [credit](@/docs/agent-assistance.md) reduces one line. There is no way to
  cancel a whole month: the account system cancels its own invoices.

## Investigate a subscription’s usage

In the Desk, open **Konten**, choose the account, then select the usage link under **Verträge**. Choose the month the service was **used**. Each row shows the source record ID, usage kind, exact base-unit quantity (a call billed as two minutes may show 61 seconds) and receipt date. **Offen** means the month is not closed yet; **Abrechnung öffnen** opens the month that consumed it. From there, **Verbrauchsnachweise** opens the subscription and month of a usage charge.

For the same lookup in billd, send

```http
GET /subscriptions/{id}/usage?period=2026-10&limit=50
```

Omit `period` for the month on the service clock. Records are sorted by source ID. To continue, send the returned `period` and `next` (URL-encoded) as `after`; a null `next` marks the last page. An unknown subscription returns 404.

## Customer readings and line objections

With an account-scoped customer credential, `GET /selfcare/billing` returns the estimate for the running month, its calculation date and the account's closed months. Read one at `GET /selfcare/bills/{id}?lang=de-easy` or use `de` or `en`. Readings keep the number, line positions, service dates, tax basis and totals.

A customer submits a reason and a zero-based line position to `PUT /selfcare/bills/{id}/objections/{case_id}` with a client-generated UUID. Reuse that UUID and body after an interrupted response. The receipt records the amount on that line and whether it includes VAT. Operators read the queue at `GET /billing-objections` and answer once at `PUT /billing-objections/{id}/decision`. An answer keeps the evidence hold; record the final decision or withdrawal at `PUT /billing-objections/{id}/resolution`. An objection changes no amount. For arrears review, count each contested line once by bill and line.

The mailbox records opening a month, an objection receipt and its answer separately. [Embed the customer kit](@/docs/selfcare.md)

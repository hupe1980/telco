+++
title = "Documentation"
description = "How telco prices a month: the price book, rating, unit rounding, allowances, discounts, VAT, explanations, golden tests, refusals and the CLI."
sort_by = "weight"
template = "docs/section.html"
page_template = "docs/page.html"
+++

These pages are written for the two people who meet telco first: the **tariff
author** who writes a price book and has to be sure it bills what the product team
decided, and the **developer** who embeds the rating core.

**Every Rust block on this site is compiled and run as a doctest** by the crate's
own test suite, so what you read is what the current release does.

## Where to start

- Writing tariffs: [The price book](@/docs/pricebook.md), then
  [Golden tests](@/docs/golden-tests.md) and [The CLI](@/docs/cli.md).
- Embedding the crate: [Getting started](@/docs/getting-started.md), then
  [Rating a month](@/docs/rating.md) and [Lines, totals and VAT](@/docs/totals.md).
- Something bills wrong: [Explanations and traces](@/docs/explanations.md) shows
  where every cent came from; [Refusals](@/docs/refusals.md) lists every error code.

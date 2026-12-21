+++
title = "Design principles"
description = "Why telco's rating core is pure, exact and deterministic, and which service owns contracts, usage, closed months and prepaid balances."
weight = 90

[extra]
topic = "Understand the billing core"
+++

telco-core rates without side effects; the services around it own state, time and I/O.

- **Pure.** No clock, file, environment, network or randomness in the library; the
  CLI reads files and hands bytes in. Enforced by `just purity` and clippy's
  disallowed types and methods.
- **Exact.** `Decimal` money, integer quantities, no floats. Rounding happens once per bill line.
- **Deterministic.** Ordered collections only; usage is sorted by data, not by
  arrival.
- **Conserving.** Every usage record ends up in exactly one charge's trace or causes a
  refusal.
- **Explained.** Every charge carries a trace and a sentence.
- **Refusing.** Unknown keys, unknown kinds, out-of-period usage, a missing VAT rate —
  each is a refusal with a stable code, never a default.

## Service boundaries

The core models German tariffs in EUR and calendar months. contractd owns contract state. usaged classifies switch calls and serves itemised statements. billd persists classified usage and closed months and hands them to [the account system](@/docs/account-system.md), which issues the invoices. chargingd reserves network quota and keeps prepaid balances. [Service architecture](@/docs/services.md)

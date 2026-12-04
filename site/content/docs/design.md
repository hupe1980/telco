+++
title = "Design principles"
description = "The rating core is pure, exact and deterministic; the services own state, time and I/O."
weight = 90

[extra]
topic = "Understand the billing core"
+++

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

The core models German tariffs in EUR and calendar months. contractd owns contract state. usaged classifies switch calls and serves itemised statements. billd persists classified usage and sealed invoices, sends booking commands to accountingd and serves documents produced by telco-render. [Service architecture](@/docs/services.md)

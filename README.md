# telco

Open-source telecom billing for operators in Germany. telco keeps contracts, rates usage against versioned price books, explains every line in German and hands each closed month to the account system, which issues the invoice, keeps the account and collects payments. Run the reference services together or embed the Rust rating engine in your own system.

[Documentation](https://hupe1980.github.io/telco/docs/) · [Deutsch](https://hupe1980.github.io/telco/de/) · [Sample documents](samples) · [Changelog](CHANGELOG.md)

> **Experimental, pre-1.0.** APIs can change between minor versions. Test with your counterparties before production use.

## Run the operator demo

With Docker Compose and `just` installed, from a checkout:

```sh
just demo
```

Open [the Desk](http://localhost:9400). The demo plays a year of activity through the APIs. Search for “Demo”, open a closed month and ask any line **Warum?**. The demo also starts [konto](https://github.com/hupe1980/konto), which issues the invoices, and prints a link to each customer’s. It ends with a prepaid top-up that the bank returns as fraud: the balance goes back to zero and says why.

[![Every line recomputed, one opened with Warum? to its evidence](site/static/screenshots/desk-warum-light.thumb.png)](site/static/screenshots/desk-warum-light.png)
[![A closed month in the Desk, with what was handed over](site/static/screenshots/desk-rechnung.thumb.png)](site/static/screenshots/desk-rechnung.png)

## How billing works

[contractd](services/contractd) owns the customer, contract and subscription and sends signed events to [billd](services/billd). billd reads the contract facts, applies the assigned price book, closes the month and hands its lines to [the account system](site/content/docs/account-system.md), which issues the invoice, keeps the account, books payments and reports prepaid top-ups back. [konto](https://github.com/hupe1980/konto) is that system; another one that accepts the same signed handover works too. [usaged](services/usaged) imports fixed-line calls, [chargingd](services/chargingd) reserves online quota and keeps prepaid balances, and [portald](services/portald) serves the customer API. Electricity, water and internet can then share one invoice. A CRM can supply the same events and reads; the [conformance kit](tools/telco-conformance) checks the boundary.

| To | Start here |
|---|---|
| Review metered billing across a tariff or supplier change | [Billing assurance](site/content/docs/billing-assurance.md) |
| Issue invoices, or replace konto | [Connect the account system](site/content/docs/account-system.md) |
| Prepare complaint handling times across intake channels | [Complaint procedure](site/content/docs/complaint-procedure.md) |
| Find missing invoice dispatch receipts for a closed month | [Dispatch reconciliation](site/content/docs/invoice-dispatch.md) |
| Import switch calls and reconcile the month | [Voice imports](site/content/docs/voice-imports.md) · [Itemisation and retention](site/content/docs/voice-itemisation.md) |
| Charge mobile or prepaid usage | [Mobile usage](site/content/docs/mobile-usage.md) · [Prepaid](site/content/docs/prepaid.md) · [Online charging](site/content/docs/online-charging.md) |
| Compensate a fibre outage and follow the credit | [Service status and compensation](site/content/docs/service-status.md#resolve-a-total-fibre-outage) |
| Explain why a bill line costs what it costs, and draft a checked reply | [Charge explanations](site/content/docs/explanations.md) · [Reply drafter](services/agentd) |
| Review an assistant’s proposed credit, tariff change or dispute reply | [Review proposals](site/content/docs/agent-assistance.md) |
| Integrate a customer portal | [Customer API](site/content/docs/portal-api.md) · [Reference web components](site/content/docs/selfcare.md) |
| Erase a former customer on request, or answer another system's erasure | [Erase a customer](site/content/docs/erasure.md) |
| Verify a restore before reopening billing | [Recovery rehearsal](site/content/docs/recovery.md) |
| Rehearse a billing cutover from a legacy system | [Shadow billing](site/content/docs/migration.md) · [Cutover](site/content/docs/cutover.md) |

## Use the libraries and the CLI

| Crate | What |
|---|---|
| [telco-core](crates/telco-core) | Price books, exact rating with an explanation per charge, German contract dates |
| [telco-events](crates/telco-events) | The CloudEvents contract with one typed payload per event type |
| [telco-render](crates/telco-render) | Letters and itemisations as HTML and PDF/UA-1 + PDF/A-3b |
| [telco](crates/telco) | The `telco` command: tariff tests, billing replay and migration checks |
| [telco-service](crates/telco-service) | Build your own service: keys, problems, an outbox with a filtered CloudEvents feed, Standard Webhooks, probes ([guide](site/content/docs/build-a-service.md)) |

```sh
cargo install telco
telco price check pricebooks/example-fibre
```

The versioned [price books](pricebooks) cover fibre, mobile, business and counted API tariffs, each with expected billing cases. Try them in the [tariff playground](CONTRIBUTING.md#documentation). Release binaries and the service images (`ghcr.io/hupe1980/telco`, `telco-desk`, `telco-selfcare`) are attested; see [Security](SECURITY.md#releases-you-can-verify).

## Development

Use Rust 1.94 or later. `just doctor` checks local prerequisites.

| Command | Purpose |
|---|---|
| `just dev` | Start PostgreSQL, konto, the reference services and the development Desk |
| `just ci` | Run everything CI runs |
| `just test-db` | Run the service and conformance tests against PostgreSQL |
| `just desk-check` | Check the Desk |
| `just site-serve` | Preview the documentation site |

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Document validation](site/content/docs/proof.md)

## Part of the Open Utility Stack

telco is the telecom platform of the [Open Utility Stack](https://hupe1980.github.io/open-utility-stack/),
open source for energy, e-mobility and telco. It speaks the stack's role contracts
(`product-lifecycle@1`, `order@1`, `appointment@1`, `erasure@1`, `rated-charge@1`,
`bill-section@1`, `account-holder@1`, `payment-outcome@1`), so any system that speaks them can work beside a telco service or replace it.
See the [platforms](https://hupe1980.github.io/open-utility-stack/docs/platforms/) and the
[contracts](https://hupe1980.github.io/open-utility-stack/docs/contracts/).

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your option.

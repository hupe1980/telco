# billd

The billing service on port 9402. It reads contract facts from contractd or a CRM, rates usage against versioned price books and seals each invoice with its number, lines and documents. It sends bookings and credit notes to accountingd or a compatible ERP under a dedicated booking credential.

Run `just dev` from the repository root, then check the local billing API:

```sh
just conformance billd http://127.0.0.1:9402 --secret dev-inbox-secret-0123456789-abcdef
```

| Task | Guide |
|---|---|
| Inspect a held bill, usage line or customer objection | [Monthly billing](../../site/content/docs/billing.md) |
| Import fixed-line calls or record invoice dispatch | [Switch intake](../../site/content/docs/voice-imports.md) · [Itemisation and expiry](../../site/content/docs/voice-itemisation.md) |
| Reconcile a closed seal month with the sender (`GET /invoice-dispatches?seal_month=YYYY-MM`) | [Dispatch reconciliation](../../site/content/docs/invoice-dispatch.md) |
| Trace mobile usage or a wallet charge | [Mobile mediation](../../site/content/docs/mobile-usage.md) · [Prepaid settlement](../../site/content/docs/prepaid.md) |
| Retrieve a partner invoice or reproduce its charges | [TMF678](../../site/content/docs/tmf-bills.md) · [Rating case export](../../site/content/docs/golden-tests.md) |
| Publish a tariff or review a proposed adjustment | [Public checks](../../site/content/docs/public-checks.md) · [Agent proposals](../../site/content/docs/agent-assistance.md) |
| Check accounting acknowledgements before a finance close (`GET /finance-close/{period}`) | [DATEV export](../../site/content/docs/finance-export.md) |
| Book an approved outage credit | [Outage workflow](../../site/content/docs/service-status.md#resolve-a-total-fibre-outage) |
| Explain each line of a sealed bill (`GET /bills/{id}/explanation`) or its change since the previous one (`GET /bills/{id}/comparison`) | [Charge explanations](../../site/content/docs/explanations.md) |
| Issue the first invoice after a legacy import | [Cutover](../../site/content/docs/cutover.md) |

[Configuration](../../site/content/docs/services.md) · [HTTP contract](openapi.yaml) · [Invoice formats](../../site/content/docs/documents.md)

+++
title = "Rehearse a billing migration"
description = "Validate a legacy billing export, re-bill its closed months offline, reconcile the invoice register and trace each difference in the Desk."
weight = 104

[extra]
topic = "Operate the services"
+++

A migration rehearsal (shadow run) re-bills closed legacy months with telco and compares them with the legacy invoices line by line, without touching a live system. In the worked November invoice, €3 moves between the base charge and the router while the gross total stays at €30.35.

## Run the example

Run these commands from a checkout with the telco CLI installed. The example covers one account and two closed cycles, with a pinned fibre tariff, usage, prior charges and the legacy invoices.

```sh
telco migration validate samples/migration/package.json
telco migration shadow samples/migration/package.json > shadow.json
telco migration verify samples/migration/package.json shadow.json
telco migration reconcile samples/migration/package.json samples/migration/register.json > control.json
```

Open **Umstieg** in the Desk and select `shadow.json`; it is processed in the browser. An account and period show old and calculated net, VAT and gross and the individual lines. A missing legacy invoice has its own status; a missing mapping needs investigation even when the total agrees. [Desk: review a shadow run](@/docs/desk.md#review-a-migration-shadow-run)

## Check the invoice population

Get the legacy issued-invoice register for the snapshot's cutoff, cohort and months from finance, exported separately from the package so it cannot repeat the package's omissions. [Register format](@/docs/migration-format.md#independent-invoice-register)

Open `control.json` alongside `shadow.json` in **Umstieg**. November’s source register has one invoice for €30.35 and December’s has one for €29.97. Both headers agree with the snapshot. The €3 November line differences still need their own review. [Sample shadow report](../../examples/migration-report.json) · [Sample register](../../examples/migration-register.json) · [Sample control](../../examples/migration-control.json)

| Exit | Result |
|---:|---|
| 0 | Every expected account and period has matching legacy invoice identity, net, VAT and gross. |
| 1 | The result identifies affected months and counts. Use `telco migration reconcile package.json register.json --details > findings.json` in the restricted working directory to locate the account and invoice keys. |
| 2 | The input was refused. Check its format, source, snapshot, periods and duplicate identifiers. |

Reconciliation checks each account-period, so offsetting errors do not cancel. A zero invoice needs an issued document with zero amounts. An account both exports omit can only be found by the source owner.

## Prepare an operator export

Use opaque source IDs for customers, accounts and subscriptions. Include the original dated tariff assignments, the usage billed in arrears and the charges already billed in advance (used for corrections). Keep the exact input bytes, including tariff files, in a restricted working directory; the report holds account references and financial data. [Package format](@/docs/migration-format.md) · [Synthetic package](../../examples/migration-package.json)

`validate` checks cross-record references, date ranges, monetary controls and tariff hashes, and on failure exits nonzero with JSON diagnostics naming record type, source ID and field (or line and column for malformed JSON).

## Review the differences

- **Amounts** are in EUR. A positive line delta means telco calculates a higher gross charge. Inspect net and VAT even when gross agrees.
- **Mapping** connects the legacy item and VAT rate to a rated line. Supply a specific charge ID where multiple lines share that pair. Keep unmatched and ambiguous items visible until the operator has evidence for a mapping.
- **Corrections** depend on what was already billed. A second cycle can expose a wrong prior charge even when the current plan price agrees.
- **Residual** is the invoice gross difference less the sum of reported line differences. Investigate a nonzero residual before relying on the comparison.

The report carries the snapshot’s SHA-256 and the compiled tariff hashes. `verify` recalculates the comparison from the package and checks the saved report against it; keep review notes separate from the original report. Verification proves reproducibility, not the provenance of the export.

## From rehearsal to cutover

A rehearsal runs offline and hands nothing over. After review, the deployment tool takes a separate approval for a named destination. [Cut over to the first live month](@/docs/cutover.md)

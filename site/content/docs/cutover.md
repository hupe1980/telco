+++
title = "Cut over to the first live month"
description = "Move from a legacy billing system to telco: approve the rehearsed snapshot, import contracts and history once, resume after a stop and check the first month."
weight = 105

[extra]
topic = "Operate the services"
+++

Use `telco-cutover` for the first import into an isolated, freshly initialized telco estate. The source snapshot must cover the month before cutover, including its actual advance charges and unbilled usage. Cutover starts on the first of the following month. The worked package starts on 1 January 2027. Open items, bank accounts and mandates go from the legacy system straight to [the account system](@/docs/account-system.md), never through telco. [Rehearse the snapshot](@/docs/migration.md) · [Prepare live fields and history](@/docs/migration-format.md)

## Prepare the destination

1. Start contractd and billd with their normal schemas. Keep external customer traffic and unrelated operator writes closed until the receipt is ready. Internal delivery from contractd to billd must work. Install the exact tariff versions used in rehearsal.
2. Build the deployment tool with `cargo build --release -p telco-cutover` and put the binary on the operator’s path.
3. Supply `TELCO_CUTOVER_CONTRACTD_URL` and `TELCO_CUTOVER_BILLD_URL` from your deployment secret store. Each PostgreSQL login needs the corresponding service’s runtime grants. Both connections must reach the same database. Use an individually assigned billing login for the approving operator. The tool records the authenticated session role. Use authenticated TLS for remote database connections.
4. Retain the validated snapshot, separately extracted legacy invoice register, shadow report and review sheet under restricted access. They contain financial evidence. The live package also carries customer details.

## Record the decision

```sh
telco-cutover review package.json --register register.json \
  --target-database telco \
  --approved-by migration_operator > approval.json
```

Review reconciles the register against the recomputed shadow report, then reads the target billing installation’s identity. A missing or extra invoice, a different invoice ID, a difference in net, VAT or gross, an unmapped line or an unexplained residual blocks approval. Enter a reason for each listed variance in `approval.json`, including offsetting ones, and keep the list and fingerprints. The sheet names the package, register, report, destination and billing login; keep it under operator control until apply records it.

## Apply or resume

```sh
telco-cutover apply package.json approval.json --register register.json \
  --books pricebooks
telco-cutover status --target-database telco
```

Supply the price-book directory used by the target services. The production business date comes from the Europe/Berlin clock. Development or test estates can use the services’ `TELCO_ENVIRONMENT` and `TELCO_CLOCK` settings.

Billing checks the tariff pins and holds sealing. Contractd installs original agreements and service dates and retains source-to-target identifiers. Billd waits for its ordinary contract projection, installs the previous cycle’s advances and usage, then opens sealing at the first live period.

If the process stops, rerun **the same apply command with the same files**; service receipts skip completed work. If billing waits for contract data, restore delivery from contractd to billd and rerun. A conflicting approval, another snapshot or an occupied destination needs reconciliation first; keep traffic isolated meanwhile.

## Check the first seal

`status` returns JSON: `null` before a run, `ready: false` during import. Once ready, the normal billing pass closes the first month. The receipt holds the accepted register digest and, once it exists, the first month’s number and time. `seconds_to_acceptance` measures from the retained review sheet’s validation timestamp to the accepted import. `seconds_to_first_month` measures from acceptance to sealing. Keep the review workstation and database clocks synchronized for cross-host timing.

In the worked estate, January closes as **UE-2027-000001**, including €0.38 of unbilled December calls. It is handed over like any other month. The account system continues the legacy invoice numbers. Replaying the import changes nothing.

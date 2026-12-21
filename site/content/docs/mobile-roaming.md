+++
title = "Rate roaming and verify spending controls"
description = "How billd rates EU roaming and intra-EU calls under Roam Like at Home, checks roaming fair use and verifies the network’s data spending limit."
weight = 96

[extra]
topic = "Connect systems"
+++

billd classifies each mobile record on its service date as domestic, regulated intra-EU communication or roaming, from where it was used and where it went. A German subscriber calling an ordinary French number from Germany uses the regulated intra-EU call tariff. The same subscriber calling that number from France uses the domestic call tariff under Roam Like at Home. For ordinary outbound voice and SMS, send `communication: "ordinary-outbound"`, the serving territory and the called territory. Unknown, incoming and value-added traffic goes to review. For data, send the serving territory and the rated containers.

| Mobile record | billd decision |
|---|---|
| German terrestrial network, German destination | Domestic call or SMS |
| German terrestrial network, French destination | Capped intra-EU call or SMS |
| French terrestrial network, French destination | Domestic call or SMS under regulated roaming |
| Ukrainian terrestrial network, German destination | Regulated roaming from 1 January 2026 |
| Swiss or non-terrestrial access | Held for a supported tariff and network classification |

The German consumer profile covers service dates in 2025–2028. EU and EEA routes are included; Ukraine and Moldova have bilateral EU roaming arrangements from 2026. A Ukrainian network and Moldovan destination do not form an eligible bilateral pair. Send normalized service territories. For satellite access, set `access` to `non-terrestrial`. A network operator’s licence country alone cannot establish the subscriber’s jurisdiction. [EU roaming coverage](https://digital-strategy.ec.europa.eu/en/policies/roaming) · [Intra-EU retail prices, Article 5a](https://eur-lex.europa.eu/eli/reg/2015/2120/2024-05-15/eng)

## Commission the serving network

The serving network must enforce its monthly data-spending limit during use. Before admitting regulated roaming data, exercise its 80% warning, cutoff and explicit customer continuation against the same plan, price-book contents and calendar billing month used by billd. Keep the three test receipts in the network evidence store. Use `GET /price-books` to obtain the loaded book reference and hash.

Send an operator-authenticated `POST /mobile/roaming-controls` with the following fields. Replace the example UUIDs with the actual test references and use the full book hash. The start date must be today or later. Supply the same body when retrying an approval.

```json
{
  "id": "b02df000-3e2b-41c6-b5e7-843279abda40",
  "source": "mobile-west",
  "book": "example-mobile@2026-11",
  "book_hash": "sha256:<hash from GET /price-books>",
  "plan": "smart-25",
  "valid_from": "2027-01-01",
  "valid_through": "2027-03-31",
  "tests": {
    "alert": "a2420ad4-e157-494f-b0dd-8300bfbb9049",
    "cutoff": "cbbaf65d-0e03-4cbf-83d9-5e92203d3aa3",
    "continuation": "da27ed06-9c59-46e1-adbe-a99c1bdd23b5"
  }
}
```

Each regulated roaming **data** record then carries a `network.spend_control` object from the commissioned source. Its `id` identifies one final source record, `control_id` identifies the approval and `spent_net_cents` is accumulated calendar-month roaming spend excluding VAT, rounded up to whole cents. All containers in that record share the receipt. An expired approval, a different source or tariff, or reuse of a receipt for another record holds the usage.

| Monthly spend on the supported default €50 limit, excluding VAT | Additional evidence |
|---|---|
| From €40 | Delivered 80% notice UUID in `warning` |
| From €50 | Limit notice UUID in `cutoff_notice` |
| Above €50 | Customer instruction UUID in `continuation.receipt` and authorized total in `continuation.through_net_cents` |
| Above €100 | Additional delivered notice UUID in `additional_notice` |

Keep the corresponding notifications, cutoff and consent evidence with the serving network. The authenticated source attests the cumulative spend and those receipts; billd checks them when importing completed records. The live stop and the decision to resume service occur on the serving network. This profile accepts the default euro spending control. For data outside the supported tariff area, retain evidence of how the external provider handled the applicable spending protections before recording external settlement. [Roaming Regulation, Article 14](https://eur-lex.europa.eu/eli/reg/2022/612/oj/eng/pdf)

## Assess fair use

Operators can request the open-bundle entitlement and a permanent-roaming assessment separately through `POST /mobile/roaming-assessments`. For example, submit the full mobile bundle’s monthly price excluding VAT and the consumed roaming bytes.

```json
{
  "as_of": "2026-11-01",
  "open_bundle": {
    "monthly_price_net_eur": "5.00",
    "domestic_limit_bytes": 25000000000,
    "roaming_bytes": 8000000000
  }
}
```

On that date the data wholesale cap is €1.10/GB. Twice the €5.00 price divided by that cap yields a minimum of **9,090,909,091 bytes** after rounding up. A smaller domestic allowance limits the entitlement. The response gives both the minimum and its warning threshold in whole bytes. The amount changes with the service date. [Fair-use rules, Article 4(2)](https://eur-lex.europa.eu/eli/reg_impl/2016/2286/2019-03-13/eng/pdf) · [Wholesale caps, Articles 9–11](https://eur-lex.europa.eu/eli/reg/2022/612/oj/eng/pdf)

For an `observation`, submit separate evidence references for registration days and byte consumption over four calendar months. Count a mixed day as domestic. Incomplete evidence produces `insufficient-evidence`; prevailing domestic presence **or** consumption gives a safe harbour. Where both indicators support a warning, retain its delivery and wait at least two weeks. A dated follow-up must substantiate a continuing pattern before the result can become `eligible-for-review`. The assessment itself posts no surcharge. See billd’s OpenAPI document for the request and response fields. [Fair-use rules, Articles 4–5](https://eur-lex.europa.eu/eli/reg_impl/2016/2286/2019-03-13/eng/pdf)

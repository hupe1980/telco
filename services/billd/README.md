# billd

The billing service. It bills from its own copy of the contract facts: they arrive at
`POST /inbox` as signed CloudEvents, and billd reads what each resource is *now* from
its source — contractd or your CRM — so order and repetition do not matter. It keeps
usage, the open bill and sealed bills with gapless numbers, Stornorechnungen, and books
every bill into a double-entry ledger.

Each bill's document is frozen at the seal and served as accessible HTML, as one PDF
that is PDF/UA-1 and PDF/A-3b (typeset once and stored), and for business customers as
an XRechnung or an embedded ZUGFeRD invoice, validated before a number is spent. billd
never holds a full IBAN: it keeps and prints the masked form.

```bash
just dev            # contractd on 9401 and billd on 9402, one test clock
just conformance billd http://127.0.0.1:9402 --secret dev-inbox-secret-0123456789-abcdef
just test-db        # its tests, the walk across both services, the conformance kit
```

See [the services](https://hupe1980.github.io/telco/docs/services/) and
[Bills](https://hupe1980.github.io/telco/docs/billing/).

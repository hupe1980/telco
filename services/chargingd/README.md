# chargingd

The online charging service on port 9405. It grants bytes or counted events to a named network client and settles actual consumption through accountingd. billd supplies the subscription's effective tariff and receives correlation receipts for offline reports. All sessions on a subscription's tariff slice share allowance and monetary coverage.

The API is the session-based subset of 3GPP TS 32.291 V18.10.0, Annex A.2 (Nchf v3.2.2): one rating group and one unit type per session; Notify, Diameter and one-time event charging are out of scope. An operator binds the authenticated gateway name, subscriber, subscription and rating group before Create. The gateway sends the same charging ID and subscriber on each message, starts at sequence zero and advances by one per invocation; a retry keeps the original timestamp, only the retransmission flag may change. [Pinned protocol](https://www.etsi.org/deliver/etsi_ts/132200_132299/132291/18.10.00_60/ts_132291v181000p.pdf)

Deploy the Nchf route behind an HTTP/2 TLS gateway that authenticates each network function and maps it to a dedicated private charging-client key; bindings and session reads use a separate operator connection. Besides the common database, operator and authentication settings, configure:

| Setting | Purpose |
|---|---|
| `TELCO_PRICEBOOKS` | The immutable book directory; keep pinned books available through settlement and late reporting |
| `TELCO_BILLD_URL` | billd origin |
| `TELCO_ACCOUNTING_URL` | accountingd origin |
| `TELCO_CHARGING_TOKEN` | The charging credential both peers recognise |

Quota is valid for up to five minutes and ends by the next Berlin business day; treat the response timestamp plus validity as the absolute grant deadline. A one-hour final-report grace period lets a delayed report settle consumption delivered during validity; later reports and overruns are valued separately and assigned to operator coverage. A discrepancy suspends new grants for the affected tariff pool. After a timeout, repeat the original message.

[Provision a gateway, send a session and reconcile the result](../../site/content/docs/online-charging.md) · [Service contract](openapi.yaml)

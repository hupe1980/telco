# accountingd

The finance service on port 9404: invoice receivables, bank receipts, prepaid wallets and the double-entry journal. billd hands off immutable invoice and credit-note bookings; operators reconcile booked EUR transfers in the Desk.

Run the estate with `just dev`. The operator file supplies the receiving IBAN. Use separate database roles `accountingd_owner` and `accountingd_app`, and set `TELCO_LEDGER_ID` to select the journal (default `telco.local/books`). After a schema change, `just db-reset`, restart the services and `just seed`.

[Payment reconciliation](../../site/content/docs/payments.md) · [HTTP contract](openapi.yaml) · [Example bank files](../../samples/bank)

| Task | Guide |
|---|---|
| Issue monthly DATEV Buchungsstapel and reconcile them with the adviser (`telco finance batches`, `review-month`, `reconcile`) | [DATEV export](../../site/content/docs/finance-export.md) |
| Fund prepaid wallets, record funded usage and settle online reservations (`POST /prepaid/online-budget`, `/prepaid/online-postings`) | [Prepaid operations](../../site/content/docs/prepaid.md) · [Online charging](../../site/content/docs/online-charging.md) |
| Post approved appointment credits (`POST /appointment-credits`) and outage credits (`POST /outage-credits`) under the booking credential | [Appointments](../../site/content/docs/appointments.md) · [Outage workflow](../../site/content/docs/service-status.md#resolve-a-total-fibre-outage) |
| Book a reviewed goodwill credit bound to its proposal, invoice line and receivable | [Review workflow](../../site/content/docs/agent-assistance.md) |
| Import opening receivables at cutover | [Migration workflow](../../site/content/docs/migration.md) |

Compensation credits debit the expense account and credit the customer receivable; `GET /appointment-credits/{id}` and `GET /outage-credits/{id}` (the latter with an `outage-receipt` credential) return the journal reference. A duplicate delivery leaves the balance unchanged.

## Opening receivables at cutover

Owner bootstrap pins the database to its configured `TELCO_LEDGER_ID`. A cutover checks that identity, EUR precision and the empty journal, checks per account that signed open items plus the declared residual equal the opening balance, and posts the control total once against `Equity:OpeningBalances`. Re-run an interrupted cutover with the same approval and account mapping. Imported items keep their source ID and dunning level; find the settlement and its assigned RF reference with read access to the schema:

```sql
SELECT i.source_id, i.dunning_level, d.id, d.rf
FROM accountingd.migration_open_items i
JOIN accountingd.documents d ON d.id = i.document
WHERE i.source_id = 'OP-017';
```

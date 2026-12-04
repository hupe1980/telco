# telco-conformance

Holds a running service to telco's boundary — the reference contractd and billd, or
what you put in their place.

```bash
just conformance contractd http://127.0.0.1:9401                 # creates a customer chain itself
just conformance contractd https://crm.example --ids C,A,K,S       # a CRM that takes no creations
just conformance billd http://127.0.0.1:9402 --secret "$TELCO_INBOX_SECRET"
just conformance contractd http://127.0.0.1:9401 --source https://estate.example/tenants/swm/telco
```

For contractd (or a CRM): the four reads with the fields billd reads and the IBAN
masked, the feed as CloudEvents 1.0 in feed order with a working type filter,
every event's and `/event-types`' `source` (`urn:telco:<service>`, or
`<TELCO_SOURCE>/<service>` with `--source` or `TELCO_SOURCE`), `/openapi.yaml`, no
probe on the public port, authentication and RFC 9457 problems. For billd: a
forged delivery refused, an unknown type taken without effect, a redelivery answered as
a duplicate. Every check prints `✓` or `✗` with what was expected; the exit code is 1
when one fails. The reference services pass the same kit in `just test-db`.

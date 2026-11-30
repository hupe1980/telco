# telco-cutover

Deployment operators use this tool to apply an accepted migration snapshot to a fresh PostgreSQL estate. The three services own their import transactions. Use the ordinary `telco migration` commands for offline rehearsal and the Desk’s **Umstieg** view for invoice review.

Build with `cargo build --release -p telco-cutover`. The binary supports `review`, `apply` and `status`. Both review and apply require `--register register.json` from the legacy finance system. The version 2 approval pins its exact bytes. Keep the register, snapshot and approval sheet in the restricted deployment directory. The [cutover guide](../../site/content/docs/cutover.md) covers target preparation, the three runtime connections, recovery and the first live bill.

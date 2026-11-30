# Billing investigator (agentd)

The optional investigator on port 9408 answers one Desk question: which tariff positions changed since the preceding fibre bill? billd selects two consecutive sealed invoices on the same account and reconciles their totals; the model picks a position and inspects categorical observations, and findings cite the sealed positions. Net-priced positions show a separate VAT movement; a tax-only change completes without inference. Unsupported findings go to an operator.

## Try the fibre demo

With a local model already installed in Ollama, run `AGENTD_MODEL=qwen3:8b just dev` and then `just seed` in another terminal. Open two consecutive invoices in the Desk and choose **Abweichung untersuchen** on the later one. The development launcher supplies separate loopback credentials and selects the sample fibre tariff.

## Run

Use one agentd process and one persistent journal per operator estate. Configure a dedicated billd **investigator** credential and a separate random Desk credential of at least 16 characters. For example, add `bill-investigator investigator <secret>` to billd’s `TELCO_API_KEYS` and supply that secret as `AGENTD_BILLD_TOKEN`. Keep the journal in a directory accessible only to the service account. Place the Desk behind the operator sign-in. On billd, set `TELCO_INVESTIGATION_BOOKS` to the comma-separated pinned fibre tariff versions in the pilot, for example `example-fibre@2026-11`. Both bills must use only those versions.

```sh
install -d -m 700 "$HOME/.local/state/telco-agentd"
export AGENTD_JOURNAL="$HOME/.local/state/telco-agentd/runs.redb"
export AGENTD_MODEL_URL=http://127.0.0.1:11434/v1
export AGENTD_MODEL=qwen3:8b
# Supply AGENTD_TOKEN and AGENTD_BILLD_TOKEN from the service environment.
cargo run --locked -p agentd
```

The provider must support native JSON Schema responses on the chat completions API. Set `AGENTD_MODEL_TOKEN` when it requires a bearer. The skill has two inference steps, capped at 1,024 output tokens per request. After a crash the runtime can repeat a provider request whose response was lost. Two provider calls may run concurrently. Invoice numbers, prices, tariff labels and customer text stay with the billing service and Desk.

agentd listens on `127.0.0.1:9408` and contacts billd at `http://127.0.0.1:9402`. Override these with `AGENTD_LISTEN` and `AGENTD_BILLD_URL`. Use HTTPS for upstreams outside loopback. On the Desk edge, set the same `AGENTD_TOKEN` and the service origin in `AGENTD_URL`. Restart the edge after changing its environment.

## Operate

`PUT /investigations/{bill}` admits one investigation for the sealed comparison. `GET` returns its state and available evidence. `DELETE` requests a stop. Reopening a completed investigation reads its journal and checks billing evidence again. A failed or unconfirmed finding goes to manual review. Back up the journal and preserve the configured provider origin when moving the service. Each run retains the model selected at admission. [HTTP contract](openapi.yaml)

Run the synthetic HTTP checks, including concurrent admission, rejected claims, cancellation, restart and evidence withdrawal:

```sh
cargo build --locked -p agentd
python3 -B services/agentd/check.py target/debug/agentd
python3 -B services/agentd/check.py target/debug/agentd --live-url http://127.0.0.1:11434/v1 --model qwen3:8b
```

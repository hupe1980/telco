# Reply drafter (agentd)

The optional drafter on port 9408 turns one explained bill line into a German reply that a person can copy into a customer message. Rules decide what the line means: billd explains it from the sealed rating facts and the pinned price book ([Charge explanations](../../site/content/docs/explanations.md)). The model only rewords that briefing. It never sees an invoice number, an id or a citation, and it chooses nothing.

Each figure in the draft is checked against the briefing on every read. An amount, date, day count or other number that the briefing does not contain withholds the draft, and the Desk shows the rules version with the number that failed. A line that billd could not confirm gets no draft and no model call.

## Try it

With a model installed in Ollama, run `AGENTD_MODEL=qwen3:8b just dev` and then `just seed` in another terminal. Open an invoice in the Desk, expand a line under **Positionen** and choose **Antwort entwerfen (KI)**. The development launcher supplies separate loopback credentials.

## Run

Use one agentd process and one persistent journal per operator estate. Give agentd a dedicated billd **drafter** credential: add `agentd drafter <secret>` to billd’s `TELCO_API_KEYS` and supply the secret as `AGENTD_BILLD_TOKEN`. That role reads bill explanations and nothing else. Set a separate random Desk credential of at least 16 characters as `AGENTD_TOKEN`. Keep the journal in a directory only the service account can read, and put the Desk behind the operator sign-in.

```sh
install -d -m 700 "$HOME/.local/state/telco-agentd"
export AGENTD_JOURNAL="$HOME/.local/state/telco-agentd/runs.redb"
export AGENTD_MODEL_URL=http://127.0.0.1:11434/v1
export AGENTD_MODEL=qwen3:8b
# Supply AGENTD_TOKEN and AGENTD_BILLD_TOKEN from the service environment.
cargo run --locked -p agentd
```

| Variable | Default | Meaning |
|---|---|---|
| `AGENTD_MODEL_URL`, `AGENTD_MODEL` | — | An OpenAI-compatible chat completions endpoint with JSON Schema responses, and its model |
| `AGENTD_MODEL_TOKEN` | — | Bearer for the provider, when it needs one |
| `AGENTD_JOURNAL` | — | The run journal (redb) |
| `AGENTD_BILLD_URL` | `http://127.0.0.1:9402` | billd; use HTTPS outside loopback |
| `AGENTD_LISTEN` | `127.0.0.1:9408` | Listen address |

Each draft takes one provider call of at most 1,024 output tokens, with a 90-second timeout; two calls run at a time. After a crash, the runtime can repeat a call whose response was lost. On the Desk edge, set the same `AGENTD_TOKEN` and the service origin in `AGENTD_URL`, then restart the edge.

## Operate

`PUT /drafts/{bill}/{line}` starts a draft, `GET` returns its state and the briefing, and `DELETE` asks a running draft to stop. A draft is keyed by the bill, the line, the briefing and the model, so a second request joins the first, and a new model or a changed briefing starts afresh. Back up the journal with the service. [HTTP contract](openapi.yaml)

The synthetic checks cover a shown draft, a withheld number, an unconfirmed line, concurrent requests, stopping, a model change and a restart mid-run:

```sh
just draft-check
python3 -B services/agentd/check.py target/debug/agentd --live-url http://127.0.0.1:11434/v1 --model qwen3:8b
```

A model that writes customer-facing text brings its own provider and deployer obligations; the Desk labels every draft as AI-generated. [EU AI Act, Article 50](https://ai-act-service-desk.ec.europa.eu/en/ai-act/article-50)

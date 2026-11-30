//! The event contract from the terminal: the catalogue, and each type's JSON Schema as
//! committed in `schemas/events/`.

use std::path::Path;

/// The schema of `kind` as the committed file holds it: pretty JSON and a final newline.
#[must_use]
pub fn schema_text(kind: &str) -> Option<String> {
    let schema = telco_events::schema(kind)?;
    serde_json::to_string_pretty(&schema).ok().map(|s| s + "\n")
}

/// Writes every type's schema to `dir/<type>.json` and removes files of types that no
/// longer exist. Returns how many it wrote.
///
/// # Errors
/// An I/O error, with the path.
pub fn write_schemas(dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
    {
        let p = entry.path();
        let stale = p.file_stem().and_then(|s| s.to_str()).is_some_and(|k| {
            p.extension().is_some_and(|x| x == "json") && !telco_events::ALL.contains(&k)
        });
        if stale {
            std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    for kind in telco_events::ALL {
        let path = dir.join(format!("{kind}.json"));
        let text = schema_text(kind).ok_or_else(|| format!("{kind}: no schema"))?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(telco_events::ALL.len())
}

fn message(t: &telco_events::Type, webhook: bool) -> serde_json::Value {
    use serde_json::json;
    let source = if t.source == telco_events::sources::ANY {
        json!({ "type": "string", "pattern": "^urn:telco:[a-z]+$" })
    } else {
        json!({ "const": t.source })
    };
    let mut message = serde_json::json!({
                "name": t.name,
                "title": t.name,
                "summary": t.meaning,
                "contentType": "application/cloudevents+json",
                "payload": {
                    "allOf": [
                        { "$ref": "#/components/schemas/envelope" },
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": t.name },
                                "source": source,
                                "dataschema": { "const": telco_events::dataschema(t.name) },
                                "data": { "$ref": telco_events::dataschema(t.name) }
                            }
                        }
                    ]
                }
    });
    if webhook {
        message["headers"] = json!({"$ref":"#/components/schemas/webhook-headers"});
    }
    message
}

/// The published event contract, including webhook deliveries and the usage cursor feed.
#[must_use]
pub fn asyncapi() -> serde_json::Value {
    use serde_json::{Map, Value, json};
    let mut messages = Map::new();
    let mut refs = Vec::new();
    let mut usage_messages = Map::new();
    let mut usage_refs = Vec::new();
    for t in telco_events::CATALOGUE {
        let key = t
            .name
            .strip_prefix("de.telco.")
            .unwrap_or(t.name)
            .replace('.', "-");
        if t.source == telco_events::sources::USAGED {
            usage_refs.push(json!({"$ref":format!("#/channels/usage-feed/messages/{key}")}));
            usage_messages.insert(key, message(t, false));
        } else {
            refs.push(json!({"$ref":format!("#/channels/webhook/messages/{key}")}));
            messages.insert(key, message(t, true));
        }
    }
    let str_ = json!({ "type": "string" });
    json!({
        "asyncapi": "3.0.0",
        "info": {
            "title": "telco events",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "CloudEvents from contractd and billd reach signed webhooks and their event feeds. usaged publishes batch completion on its authenticated usage feed.",
            "license": { "name": "MIT OR Apache-2.0" },
            "externalDocs": { "url": "https://hupe1980.github.io/telco/docs/webhooks/" }
        },
        "defaultContentType": "application/cloudevents+json",
        "channels": {
            "webhook": {
                "address": null,
                "title": "A subscriber's webhook",
                "description": "The URL given when the webhook was created (POST /webhooks) or configured (TELCO_SUBSCRIBERS).",
                "messages": Value::Object(messages)
            },
            "usage-feed": {
                "address": "/usage/events",
                "title": "Completed voice batches",
                "description": "GET pages of events with an operator or read credential. Use next as the after cursor.",
                "messages": Value::Object(usage_messages)
            }
        },
        "operations": {
            "deliver": {
                "action": "send",
                "channel": { "$ref": "#/channels/webhook" },
                "summary": "Deliver each event, in order, until the subscriber answers 2xx.",
                "messages": refs
            },
            "publish-usage-receipt": {
                "action": "send",
                "channel": {"$ref":"#/channels/usage-feed"},
                "summary": "Publish a completed voice batch to the cursor feed.",
                "messages": usage_refs
            }
        },
        "components": {
            "schemas": {
                "envelope": {
                    "type": "object",
                    "required": ["specversion", "id", "source", "type", "subject", "time", "datacontenttype", "sequence", "businessdate", "data"],
                    "properties": {
                        "specversion": { "const": "1.0" },
                        "id": { "type": "string", "format": "uuid", "description": "What a subscriber de-duplicates on." },
                        "source": str_,
                        "type": str_,
                        "subject": { "type": "string", "description": "The aggregate: contract/{id}, bill/{id}, …" },
                        "time": { "type": "string", "format": "date-time" },
                        "datacontenttype": { "const": "application/json" },
                        "dataschema": { "type": "string", "format": "uri" },
                        "sequence": { "type": "string", "description": "The position in the feed." },
                        "businessdate": { "type": "string", "format": "date", "description": "The business day (the clock's today)." },
                        "orderref": { "type": "string", "description": "The seller's order reference, on every event of a contract that came through POST /signups." },
                        "data": { "type": "object" }
                    }
                },
                "webhook-headers": {
                    "type": "object",
                    "required": ["webhook-id", "webhook-timestamp", "webhook-signature"],
                    "properties": {
                        "webhook-id": { "type": "string", "description": "The event id." },
                        "webhook-timestamp": { "type": "string", "description": "Unix seconds." },
                        "webhook-signature": { "type": "string", "description": "v1,<base64 HMAC-SHA256 over id.timestamp.body>; several, space-separated, during a rotation." }
                    }
                }
            }
        }
    })
}

/// [`asyncapi`] as the committed file holds it: pretty JSON and a final newline.
#[must_use]
pub fn asyncapi_text() -> String {
    let mut document = asyncapi();
    document.sort_all_objects();
    serde_json::to_string_pretty(&document).unwrap_or_default() + "\n"
}

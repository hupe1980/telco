//! The event contract from the terminal: the catalogue, and each type's JSON Schema as
//! committed in `schemas/events/v1/`.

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

/// The role-contract types telco emits, all from contractd: type, the shared profile's
/// URN (the event's `dataschema`), meaning. `telco-service`'s tests hold it equal to the
/// list the services emit.
pub const ROLES: &[(&str, &str, &str)] = &[
    (
        "de.telco.customer.erased",
        "urn:open-utility-stack:erasure:1",
        "A customer's personal data was erased; consumers erase or anonymise their copies.",
    ),
    (
        "de.telco.erasure.confirmed",
        "urn:open-utility-stack:erasure:1#/$defs/Confirmation",
        "telco's answer to another role's erasure: erased, retained, pending or none-held.",
    ),
    (
        "de.telco.order.changed",
        "urn:open-utility-stack:order:1",
        "A signup hand-over was acknowledged, is in progress, completed, partly done, failed or cancelled.",
    ),
    (
        "de.telco.product.changed",
        "urn:open-utility-stack:product-lifecycle:1",
        "A contract was created, became active, is terminating, ended or was voided.",
    ),
];

/// The `source` a service's events may carry: the catalogue's URN, or the service under
/// the deployment's `TELCO_SOURCE`.
fn source_schema(catalogue: &str) -> serde_json::Value {
    use serde_json::json;
    if catalogue == telco_events::sources::ANY {
        json!({ "anyOf": [
            { "type": "string", "pattern": "^urn:telco:[a-z]+$" },
            { "type": "string", "format": "uri", "pattern": "/[a-z]+$" }
        ] })
    } else {
        let service = catalogue.strip_prefix("urn:telco:").unwrap_or(catalogue);
        json!({ "anyOf": [
            { "const": catalogue },
            { "type": "string", "format": "uri", "pattern": format!("/{service}$") }
        ] })
    }
}

fn envelope_message(
    name: &str,
    meaning: &str,
    source: &str,
    dataschema: &str,
    data: &serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
                "name": name,
                "title": name,
                "summary": meaning,
                "contentType": "application/cloudevents+json",
                "payload": {
                    "allOf": [
                        { "$ref": "#/components/schemas/envelope" },
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": name },
                                "source": source_schema(source),
                                "dataschema": { "const": dataschema },
                                "data": data
                            }
                        }
                    ]
                }
    })
}

fn message(t: &telco_events::Type, webhook: bool) -> serde_json::Value {
    use serde_json::json;
    let mut message = envelope_message(
        t.name,
        t.meaning,
        t.source,
        &telco_events::dataschema(t.name),
        &json!({ "$ref": telco_events::dataschema(t.name) }),
    );
    if webhook {
        message["headers"] = json!({"$ref":"#/components/schemas/webhook-headers"});
    }
    message
}

/// The published event contract, including webhook deliveries and the usage cursor feed.
#[must_use]
#[allow(
    clippy::too_many_lines,
    reason = "one JSON document, read top to bottom"
)]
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
    for (name, urn, meaning) in ROLES {
        let key = name
            .strip_prefix("de.telco.")
            .unwrap_or(name)
            .replace('.', "-");
        refs.push(json!({"$ref":format!("#/channels/webhook/messages/{key}")}));
        let mut message = envelope_message(
            name,
            meaning,
            telco_events::sources::CONTRACTD,
            urn,
            &json!({ "type": "object", "description": "The shared profile's document; see open-utility-stack contracts." }),
        );
        message["headers"] = json!({"$ref":"#/components/schemas/webhook-headers"});
        messages.insert(key, message);
    }
    let str_ = json!({ "type": "string" });
    json!({
        "asyncapi": "3.0.0",
        "info": {
            "title": "telco events",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "CloudEvents from contractd and billd reach signed webhooks and their event feeds. usaged publishes batch completion on its authenticated usage feed. Each service's source is urn:telco:<service>, or <TELCO_SOURCE>/<service> when the deployment names its tenant. contractd also emits the open-utility-stack role contracts erasure@1, order@1 and product-lifecycle@1, each with its profile's URN as dataschema.",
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
                    "required": ["specversion", "id", "source", "type", "time", "datacontenttype", "dataschema", "dataclassification", "dataregulation", "datacategory", "businessdate", "data"],
                    "properties": {
                        "specversion": { "const": "1.0" },
                        "id": { "type": "string", "maxLength": 256, "description": "With source, what a subscriber de-duplicates on; telco writes a UUID." },
                        "source": str_,
                        "type": str_,
                        "subject": { "type": "string", "description": "On telco's own types always the aggregate: contract/{id}, bill/{id}, …. A role contract follows the open-utility-stack envelope table: product.id (product-lifecycle@1), client_reference (order@1, erasure@1 when set; never the person), the erasure's id (erasure@1 confirmation)." },
                        "time": { "type": "string", "format": "date-time" },
                        "datacontenttype": { "const": "application/json" },
                        "dataschema": { "type": "string", "format": "uri", "description": "telco's schema with its major (…/schemas/events/v1/<type>.json), or a role contract's URN." },
                        "partitionkey": { "type": "string", "description": "Events with one key are in order. On telco's own types always equal to subject; a role contract follows the open-utility-stack envelope table (product.id, the order's client_reference), and erasure@1 has none." },
                        "dataclassification": { "enum": ["public", "internal", "confidential", "restricted"] },
                        "dataregulation": { "const": "GDPR" },
                        "datacategory": { "enum": ["standard", "sensitive", "special-category"] },
                        "businessdate": { "type": "string", "format": "date", "description": "The business day (the clock's today)." },
                        "orderref": { "type": "string", "description": "The seller's order reference, on every event of a contract that came through POST /signups." },
                        "correlationid": { "type": "string", "maxLength": 128, "description": "The chain: the command's Correlation-Id (1 to 128 visible ASCII characters) or a new UUIDv7 per request, or the causing event's correlationid (its id when it has none). Absent on events of a scheduled pass." },
                        "causationid": { "type": "string", "maxLength": 256, "description": "The direct cause: the request's id, or the id of the event that caused this one." },
                        "authtype": { "enum": ["api_key", "service_account"], "description": "Who acted: an API key's holder (a person or a partner's system), or a sending service. Absent on events of a scheduled pass." },
                        "authid": { "type": "string", "description": "The key's or the sender's configured name, never a person's name." },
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

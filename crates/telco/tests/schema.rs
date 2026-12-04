//! The published schema is the generated one, and every sample book file names it.

#[test]
fn the_committed_schema_is_the_generated_one() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks");
    let committed = std::fs::read_to_string(root.join("schema.json")).unwrap();
    let generated = serde_json::to_string_pretty(&telco_core::schema::json_schema()).unwrap();
    assert_eq!(
        committed.trim_end(),
        generated,
        "pricebooks/schema.json is stale: cargo run -p telco -- price schema > pricebooks/schema.json"
    );
    let mut stack = vec![root.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "toml")
                && !p
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("usage")
            {
                let first = std::fs::read_to_string(&p).unwrap();
                assert!(
                    first.starts_with("#:schema ")
                        && first.lines().next().unwrap().ends_with("schema.json"),
                    "{} names no schema",
                    p.display()
                );
            }
        }
    }
}

#[test]
fn the_committed_event_schemas_are_the_generated_ones() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/events/v1");
    let mut committed: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    committed.sort();
    let mut expected: Vec<String> = telco_events::ALL
        .iter()
        .map(|k| format!("{k}.json"))
        .collect();
    expected.sort();
    assert_eq!(
        committed, expected,
        "schemas/events/v1 is not the catalogue: telco events schema --out schemas/events/v1"
    );
    for kind in telco_events::ALL {
        let text = std::fs::read_to_string(dir.join(format!("{kind}.json"))).unwrap();
        assert_eq!(
            Some(text),
            telco::events::schema_text(kind),
            "schemas/events/v1/{kind}.json is stale: telco events schema --out schemas/events/v1"
        );
    }
}

#[test]
fn the_committed_asyncapi_is_the_generated_one() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/asyncapi.json");
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        committed,
        telco::events::asyncapi_text(),
        "schemas/asyncapi.json is stale: just schemas"
    );
    let doc = telco::events::asyncapi();
    let messages = doc["channels"]["webhook"]["messages"].as_object().unwrap();
    assert_eq!(
        messages.len()
            + doc["channels"]["usage-feed"]["messages"]
                .as_object()
                .unwrap()
                .len(),
        telco_events::CATALOGUE.len() + telco::events::ROLES.len(),
        "one message per type and role contract"
    );
    for (name, urn, _) in telco::events::ROLES {
        let key = name.strip_prefix("de.telco.").unwrap().replace('.', "-");
        let payload = &messages[&key]["payload"]["allOf"][1]["properties"];
        assert_eq!(payload["dataschema"]["const"], *urn, "{name}");
    }
}

#[test]
fn the_events_page_lists_every_type() {
    let page = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site/content/docs/events.md"),
    )
    .unwrap();
    for kind in telco_events::ALL {
        assert!(
            page.contains(&format!("| `{kind}` |")),
            "site/content/docs/events.md lacks {kind}"
        );
    }
}

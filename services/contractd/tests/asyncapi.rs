//! `schemas/asyncapi.json`: telco's own types and the role contracts contractd emits.
//! `UPDATE_SCHEMAS=1` writes it (`just schemas`); otherwise a stale file fails.

#[test]
fn the_committed_asyncapi_is_the_generated_one() {
    let declared: Vec<telco::events::Declared<'_>> = contractd::roles::EMITTED
        .iter()
        .map(|r| telco::events::Declared {
            name: r.name,
            dataschema: r.dataschema,
            meaning: r.meaning,
            source: telco_events::sources::CONTRACTD,
        })
        .collect();
    let text = telco::events::asyncapi_text(&declared);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/asyncapi.json");
    if std::env::var_os("UPDATE_SCHEMAS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        text,
        "schemas/asyncapi.json is stale: just schemas"
    );
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let messages = doc["channels"]["webhook"]["messages"].as_object().unwrap();
    for r in contractd::roles::EMITTED {
        let key = r.name.strip_prefix("de.telco.").unwrap().replace('.', "-");
        let payload = &messages[&key]["payload"]["allOf"][1]["properties"];
        assert_eq!(payload["dataschema"]["const"], r.dataschema, "{}", r.name);
    }
}

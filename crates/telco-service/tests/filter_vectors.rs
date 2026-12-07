//! The cloudevents-kit filter vectors (Knative, the CESQL TCK and its own), vendored
//! under `tests/vectors/filters/`, run through `telco_service::filter`.

use telco_service::filter::from_value;

/// The library's own filter vectors (Knative, the CESQL TCK and its own), run
/// through this module: what it accepts, refuses and matches is theirs.
#[test]
fn the_cloudevents_kit_filter_vectors_hold() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/filters");
    let mut cases = 0;
    for entry in std::fs::read_dir(dir).expect("vectors are vendored") {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for case in doc["cases"].as_array().unwrap() {
            let name = format!("{}: {}", path.display(), case["name"]);
            if case.get("limits").is_some_and(|l| !l.is_null()) {
                continue; // vectors with their own limits test the library's knobs
            }
            let parsed = from_value(&case["filters"]);
            match case["expect"].as_str().unwrap() {
                "invalid" => assert!(parsed.is_err(), "{name}"),
                expect => {
                    let filters = parsed.unwrap_or_else(|e| panic!("{name}: {e}"));
                    let event =
                        cloudevents_kit::json::from_slice(case["event"].to_string().as_bytes())
                            .unwrap_or_else(|e| panic!("{name}: {e}"));
                    assert_eq!(filters.matches(&event), expect == "match", "{name}");
                }
            }
            cases += 1;
        }
    }
    assert!(cases > 100, "only {cases} vectors ran");
}

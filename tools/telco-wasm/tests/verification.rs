//! The masked invoice used in both the native and WebAssembly verification lanes.
use serde_json::{Value, json};
use telco_core::replay::BillReplay;

fn source() -> Vec<Value> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pricebooks/example-fibre");
    [
        "book.toml",
        "plans/glasfaser-1000.toml",
        "plans/glasfaser-2000.toml",
    ]
    .iter()
    .map(|name| {
        json!({
            "name":name,"text":std::fs::read_to_string(root.join(name)).unwrap()
        })
    })
    .collect()
}
#[test]
fn sealed_lines_rerate_locally_and_detect_changes_even_when_the_total_matches() {
    let original: BillReplay =
        serde_json::from_str(include_str!("../../../samples/replay/fibre.json")).unwrap();
    let replay = original.masked().unwrap();
    let mut request =
        json!({"op":"verify","books":{"example-fibre@2026-11":source()},"replay":replay});
    let run =
        |v: &Value| serde_json::from_str::<Value>(&telco_wasm::verify(&v.to_string())).unwrap();
    let golden = run(&request);
    assert_eq!(golden["ok"]["status"], "match", "{golden}");
    let fixture = json!({"replay":request["replay"],"answer":golden});
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity/verification.json");
    if std::env::var_os("UPDATE_PARITY").is_some() {
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&fixture).unwrap() + "\n",
        )
        .unwrap();
    }
    assert_eq!(
        serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap()).unwrap(),
        fixture
    );
    request["replay"]["expected"]["lines"][0]["amount"] = json!("0.01");
    let changed = run(&request);
    assert_eq!(changed["ok"]["status"], "mismatch");
    assert_eq!(changed["ok"]["lines"][0]["matches"], false);
    assert_eq!(
        changed["ok"]["actual_gross"],
        changed["ok"]["expected_gross"]
    );
    request["replay"]["facts"]["books"]["example-fibre@2026-11"] = json!("sha256:other");
    assert_eq!(run(&request)["ok"]["status"], "changed-book");
    request["books"] = json!({});
    assert_eq!(run(&request)["ok"]["status"], "missing-book");
    request["replay"]["format"] = json!("future");
    assert_eq!(run(&request)["ok"]["status"], "unsupported");
}

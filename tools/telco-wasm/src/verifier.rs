//! Client-side replay with independently compiled, pinned tariffs.
use super::{File, MAX_REQUEST_BYTES, compiled, wire_json};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use telco_core::replay::MaskedReplay;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Verify {
        replay: Box<MaskedReplay>,
        books: BTreeMap<String, Vec<File>>,
    },
}

/// Verify the rendered lines using the same financial comparison as the script-free page.
pub fn verify(input: &str) -> String {
    if input.len() > MAX_REQUEST_BYTES {
        return wire_json(json!({"ok":{"status":"too-large"}}));
    }
    let Ok(Request::Verify { replay, books }) = serde_json::from_str(input) else {
        return wire_json(json!({"ok":{"status":"unsupported"}}));
    };
    let checked = books
        .into_iter()
        .map(|(key, files)| compiled(&files).map(|b| (key, b)))
        .collect::<Result<BTreeMap<_, _>, _>>();
    let report = match checked {
        Ok(books) => replay.check(&|r| books.get(r)),
        Err(_) => json!({"status":"changed-book"}),
    };
    wire_json(json!({"ok":report}))
}

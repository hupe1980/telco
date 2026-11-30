//! The JSON Schema of a price-book file (`book.toml`, `plans/*.toml`, `tests/*.toml`),
//! derived from the very types that parse them, so it cannot drift.
//!
//! Editors with a TOML language server (Taplo, Tombi — VS Code, Zed, Helix, `JetBrains`)
//! read it from a file's first line, `#:schema ../schema.json`, and give completion,
//! hover text and red underlines for unknown keys.

/// Where the schema is published.
pub const ID: &str = "https://hupe1980.github.io/telco/pricebook.schema.json";

/// The schema, draft 2020-12.
#[must_use]
pub fn json_schema() -> schemars::Schema {
    let mut s = schemars::schema_for!(crate::book::format::FileDto);
    s.insert("$id".into(), ID.into());
    s.insert("title".into(), "telco price book file".into());
    s.insert(
        "description".into(),
        "One file of a telco price book: the header (book.toml), plans, usage kinds, tax schedules and golden tests. Amounts are decimal strings."
            .into(),
    );
    let object = s.ensure_object();
    object.sort_keys();
    for value in object.values_mut() {
        value.sort_all_objects();
    }
    s
}

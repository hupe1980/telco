//! Which events a subscriber gets: `CloudEvents` Subscriptions API filters, evaluated by
//! `cloudevents-kit` against the whole envelope, and a key's scope.
//!
//! A filter is parsed once, when it is configured or posted, and refused if it is
//! invalid, too deep or too large; one that cannot be evaluated is never skipped, since
//! it would match more than it asked for. A key's scope applies in addition to any
//! filter, so a filter (even a `not`) only narrows what the key may read.

pub use cloudevents_kit::Event;
pub use cloudevents_kit::filter::{Filter, Filters};
use cloudevents_kit::{Limits, Refusal};

use crate::problem::Problem;

/// At most this many filters in one list.
pub const MAX: usize = 20;

/// Why a filter list was refused: a JSON Pointer into the list, the library's code and
/// its sentence (which never quotes event data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    /// Where: `/1/any/0`, empty for the list itself.
    pub pointer: String,
    /// `invalid-filter`, `invalid-expression`, `unsupported-dialect`, `too-large`.
    pub code: &'static str,
    /// One line naming the rule.
    pub reason: String,
}

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.pointer.is_empty() {
            write!(f, "{} ({})", self.reason, self.code)
        } else {
            write!(f, "at {}: {} ({})", self.pointer, self.reason, self.code)
        }
    }
}

impl Invalid {
    /// As a `422` problem under `code`, located below `at` (`/filters`).
    pub fn problem(&self, code: &'static str, at: &str) -> Problem {
        Problem::invalid(
            code,
            format!(
                "Der Filter ist ungültig: {} ({}).",
                self.reason, self.code
            ),
        )
        .fix("Filter nach der CloudEvents Subscriptions API angeben, z. B. [{\"prefix\": {\"type\": \"de.telco.bill.\"}}].")
        .pointer(&format!("{at}{}", self.pointer))
    }
}

fn invalid(refusal: &Refusal) -> Invalid {
    let (pointer, cause) = match refusal {
        Refusal::InFilter { path, refusal } => (path.to_string(), refusal.cause()),
        other => (String::new(), other.cause()),
    };
    Invalid {
        pointer,
        code: cause.code(),
        reason: cause.to_string(),
    }
}

/// Parses a JSON filter list: at most [`MAX`] entries, within [`Limits::DEFAULT`].
///
/// # Errors
/// [`Invalid`], naming where and why.
pub fn parse(json: &str) -> Result<Filters, Invalid> {
    let filters = Filters::parse_with(&Limits::DEFAULT, json).map_err(|r| invalid(&r))?;
    check_len(&filters)?;
    Ok(filters)
}

/// [`parse`] for a list already read as JSON.
///
/// # Errors
/// [`Invalid`].
pub fn from_value(value: &serde_json::Value) -> Result<Filters, Invalid> {
    parse(&value.to_string())
}

fn check_len(filters: &Filters) -> Result<(), Invalid> {
    if filters.len() > MAX {
        return Err(Invalid {
            pointer: String::new(),
            code: "too-large",
            reason: format!("at most {MAX} filters, got {}", filters.len()),
        });
    }
    Ok(())
}

/// A filter list in its canonical JSON form (what is stored and shown).
#[must_use]
pub fn canonical(filters: &Filters) -> serde_json::Value {
    serde_json::from_str(&filters.to_string()).unwrap_or_else(|_| serde_json::json!([]))
}

/// A key's scope: the event types it may read. Each entry is a full type
/// (`de.telco.contract.ended`) or a prefix ending in `.` (`de.telco.bill.`); empty means
/// every type.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct Scope(Vec<String>);

impl Scope {
    /// Every type.
    pub const ALL: Self = Self(Vec::new());

    /// Parses `de.telco.bill.,de.telco.contract.ended`; the error names the rule, and for
    /// an old `*` pattern its replacement.
    ///
    /// # Errors
    /// Which entry breaks which rule.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut entries = Vec::new();
        for entry in raw.split(',').map(str::trim) {
            if let Some(stem) = entry.strip_suffix('*') {
                return Err(format!(
                    "`{entry}`: `*` is not a scope; write the prefix `{stem}` instead"
                ));
            }
            let well_formed = entry.len() <= 200
                && entry.contains('.')
                && !entry.starts_with('.')
                && entry
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
            if !well_formed {
                return Err(format!(
                    "`{entry}` is neither a full type (de.telco.contract.ended) nor a prefix ending in `.` (de.telco.bill.)"
                ));
            }
            entries.push(entry.to_owned());
        }
        entries.sort_unstable();
        entries.dedup();
        Ok(Self(entries))
    }

    /// A scope from entries already checked (tests and tools).
    #[must_use]
    pub fn of(entries: &[&str]) -> Self {
        Self(entries.iter().map(|e| (*e).to_owned()).collect())
    }

    /// Whether a type is within the scope.
    #[must_use]
    pub fn allows(&self, kind: &str) -> bool {
        self.0.is_empty()
            || self.0.iter().any(|e| {
                if e.ends_with('.') {
                    kind.starts_with(e.as_str())
                } else {
                    kind == e
                }
            })
    }

    /// The entries, sorted.
    #[must_use]
    pub fn entries(&self) -> &[String] {
        &self.0
    }

    /// Whether every type is allowed.
    #[must_use]
    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }
}

/// Whether `event` is within `scope` and matches every filter.
#[must_use]
pub fn wants(scope: &Scope, filters: &Filters, event: &Event) -> bool {
    scope.allows(event.ty()) && filters.matches(event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(ty: &str) -> Event {
        Event::builder("1", "urn:telco:billd", ty)
            .subject("bill/1")
            .build()
            .unwrap()
    }

    #[test]
    fn a_filter_narrows_and_never_widens_a_scope() {
        let scope = Scope::parse("de.telco.bill.").unwrap();
        let not_held = parse(r#"[{"not": {"exact": {"type": "de.telco.bill.held"}}}]"#).unwrap();
        assert!(wants(&scope, &not_held, &event("de.telco.bill.sealed")));
        assert!(!wants(&scope, &not_held, &event("de.telco.bill.held")));
        assert!(
            !wants(&scope, &not_held, &event("de.telco.contract.ended")),
            "a not filter cannot reach outside the key's scope"
        );
        assert!(wants(
            &Scope::ALL,
            &Filters::default(),
            &event("anything.at.all")
        ));
    }

    #[test]
    fn an_invalid_filter_is_refused_with_its_place() {
        let e = parse(r#"[{"exact": {"type": "a"}}, {"any": [{"sql": "type ="}]}]"#).unwrap_err();
        assert_eq!(
            (e.pointer.as_str(), e.code),
            ("/1/any/0/sql", "invalid-expression")
        );
        let e = parse(r#"[{"regex": {"type": "a"}}]"#).unwrap_err();
        assert_eq!(e.code, "unsupported-dialect");
        let many = format!("[{}]", vec![r#"{"exact":{"type":"a"}}"#; MAX + 1].join(","));
        assert_eq!(parse(&many).unwrap_err().code, "too-large");
        assert_eq!(parse("{}").unwrap_err().code, "invalid-filter");
        let p = parse(r#"[{"any": [{"sql": "type ="}]}]"#)
            .unwrap_err()
            .problem("webhook.filters", "/filters");
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["pointer"], "/filters/0/any/0/sql");
        assert_eq!(v["code"], "webhook.filters");
    }

    #[test]
    fn filters_are_stored_in_canonical_form() {
        let f = parse(r#"[{"cesql": "type LIKE 'de.telco.bill.%'"}]"#).unwrap();
        assert_eq!(
            canonical(&f),
            serde_json::json!([{"sql": "type LIKE 'de.telco.bill.%'"}])
        );
    }

    #[test]
    fn a_scope_takes_full_types_and_prefixes_and_refuses_stars() {
        let s = Scope::parse("de.telco.contract.ended, de.telco.bill.").unwrap();
        assert_eq!(s.entries(), ["de.telco.bill.", "de.telco.contract.ended"]);
        assert!(s.allows("de.telco.bill.sealed"));
        assert!(s.allows("de.telco.contract.ended"));
        assert!(!s.allows("de.telco.contract.ended.late"));
        assert!(!s.allows("de.telco.contract.created"));
        let e = Scope::parse("de.telco.bill.*").unwrap_err();
        assert!(e.contains("de.telco.bill."), "{e}");
        assert!(Scope::parse("bill").is_err());
        assert!(Scope::parse("").is_err());
        assert!(Scope::parse("de.telco.Bill.").is_err());
    }
}

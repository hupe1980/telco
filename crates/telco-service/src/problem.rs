//! RFC 9457 problems: every refusal has a stable `code`, the `rule` when a law refused,
//! and a `fix` where one exists. Problems never echo personal data from the request.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use telco_core::Refusal;

/// An RFC 9457 problem. Its `type` URL is derived from the code when it is written.
#[derive(Debug, Clone)]
pub struct Problem {
    title: &'static str,
    status: StatusCode,
    code: &'static str,
    detail: String,
    rule: Option<&'static str>,
    fix: Option<String>,
    // Boxed: a problem stays small enough to return by value everywhere.
    pointer: Option<Box<str>>,
}

impl Serialize for Problem {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry(
            "type",
            &format!(
                "https://hupe1980.github.io/telco/docs/services/#{}",
                self.code
            ),
        )?;
        m.serialize_entry("title", self.title)?;
        m.serialize_entry("status", &self.status.as_u16())?;
        m.serialize_entry("code", self.code)?;
        m.serialize_entry("detail", &self.detail)?;
        if let Some(rule) = self.rule {
            m.serialize_entry("rule", rule)?;
        }
        if let Some(fix) = &self.fix {
            m.serialize_entry("fix", fix)?;
        }
        if let Some(pointer) = &self.pointer {
            m.serialize_entry("pointer", &**pointer)?;
        }
        m.end()
    }
}

impl Problem {
    /// A problem with a status, a stable code and a detail sentence.
    pub fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            title: status.canonical_reason().unwrap_or("Error"),
            status,
            code,
            detail: detail.into(),
            rule: None,
            fix: None,
            pointer: None,
        }
    }

    /// Adds the legal rule that refused.
    #[must_use]
    pub fn rule(mut self, rule: Option<&'static str>) -> Self {
        self.rule = rule;
        self
    }

    /// Adds a fix sentence.
    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }

    /// Names the part of the request it is about, as a JSON pointer (`/account/iban`);
    /// a pointer already set is kept and prefixed, so a nested refusal reads in full.
    #[must_use]
    pub fn pointer(mut self, prefix: &str) -> Self {
        let rest = self.pointer.take().unwrap_or_default();
        self.pointer = Some(format!("{prefix}{rest}").into_boxed_str());
        self
    }

    /// HTTP status carried by this problem.
    pub const fn status(&self) -> StatusCode {
        self.status
    }

    /// The stable code.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// 404 for a resource that does not exist.
    pub fn not_found(what: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not-found",
            format!("no {what} with this id"),
        )
    }

    /// 409 for a request that conflicts with the current state.
    pub fn conflict(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, detail)
    }

    /// 422 for an invalid request.
    pub fn invalid(code: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail)
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = self.status;
        let mut res = (status, Json(self)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        res
    }
}

impl From<Refusal> for Problem {
    fn from(r: Refusal) -> Self {
        let status = match r.code {
            "contract.addon-extends-term" | "subscription.transition" | "letter.not-applicable" => {
                StatusCode::CONFLICT
            }
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        let mut p = Self::new(status, r.code, r.message).rule(r.rule);
        if let Some(fix) = r.fix {
            p = p.fix(fix);
        }
        p
    }
}

impl From<JsonRejection> for Problem {
    fn from(r: JsonRejection) -> Self {
        if r.status() == StatusCode::PAYLOAD_TOO_LARGE {
            return Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request.too-large",
                "Der Inhalt überschreitet 64 KiB.",
            )
            .pointer("");
        }
        // Field names in unknown-field errors and offending values can be personal data.
        // Only expose a typed location for data errors, never the deserializer's message.
        let mut source = match &r {
            JsonRejection::JsonDataError(_) => std::error::Error::source(&r),
            _ => None,
        };
        while let Some(error) = source {
            if let Some(error) =
                error.downcast_ref::<serde_path_to_error::Error<serde_json::Error>>()
            {
                return Self::data_error(error, "request.invalid");
            }
            source = error.source();
        }
        Self::invalid(
            "request.invalid",
            "Der JSON-Inhalt hat ein ungültiges Format.",
        )
        .pointer("")
    }
}

impl Problem {
    /// A typed data error as a problem under `code`, located by a JSON pointer. Field names
    /// in unknown-field errors and offending values can be personal data: the message is
    /// never echoed.
    pub(crate) fn data_error(
        error: &serde_path_to_error::Error<serde_json::Error>,
        code: &'static str,
    ) -> Self {
        if error.inner().to_string().starts_with("unknown field") {
            return Self::invalid(code, "Die Anfrage enthält ein unbekanntes Feld.").pointer("");
        }
        let mut pointer = String::new();
        for segment in error.path() {
            use serde_path_to_error::Segment;
            match segment {
                Segment::Map { key } => {
                    pointer.push('/');
                    pointer.push_str(&key.replace('~', "~0").replace('/', "~1"));
                }
                Segment::Seq { index } => {
                    pointer.push('/');
                    pointer.push_str(&index.to_string());
                }
                _ => break,
            }
        }
        Self::invalid(code, "Das Feld fehlt oder hat ein ungültiges Format.").pointer(&pointer)
    }
}

impl From<sqlx::Error> for Problem {
    fn from(e: sqlx::Error) -> Self {
        if let Some(db) = e.as_database_error() {
            match db.code().as_deref() {
                Some("23P01") => {
                    let identifier = db
                        .constraint()
                        .is_some_and(|c| c.starts_with("identifiers"));
                    return if identifier {
                        Self::conflict(
                            "identifier.taken",
                            "this identifier belongs to another subscription in that period",
                        )
                    } else {
                        Self::conflict(
                            "subscription.plan-overlap",
                            "plan assignments of a subscription may not overlap",
                        )
                    };
                }
                Some("23503") => {
                    return Self::invalid("request.invalid", "a referenced record does not exist");
                }
                Some("23514") => {
                    return Self::invalid("request.invalid", "a value is out of the allowed range");
                }
                _ => {}
            }
        }
        tracing::error!(error = %e, "database error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the request could not be completed",
        )
    }
}

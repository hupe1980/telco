//! `telco-core` behind three C ABI exports, for the playground on the docs site.
//!
//! | Export | Takes | Returns |
//! |---|---|---|
//! | `tw_alloc(len)` | a number of bytes | a buffer's pointer; null if memory is exhausted |
//! | `tw_free(ptr, len)` | a buffer from `tw_alloc` or `tw_call` | nothing |
//! | `tw_call(ptr, len)` | a UTF-8 JSON request | the JSON answer, packed |
//!
//! A packed answer holds its pointer in the high 32 bits and its length in the low 32;
//! the host reads it and frees both buffers. No `wasm-bindgen`: the parity test calls
//! [`call`] natively and the browser gets exactly those bytes.
//!
//! Requests (`op`): `sample` — a sample book's files; `check` — compile and run the
//! golden tests; `rate` — one plan for one month, with lines, explanations and totals.
//! A rate request with a candidate name returns a checked golden-test file.
//! Every answer is `{"ok": …}` or `{"refused": {code, message, at, fix, rule}}`.

// Also in the manifest; stated here so a reader of the crate sees it. The three C ABI
// exports allow it one by one.
#![deny(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use telco_core::{Limits, PriceBook, Refusal, compile_with_limits, refusal::codes};
#[cfg(not(feature = "verifier"))]
use telco_core::{
    PeriodState, Subscription, UsageRecord, period::parse_date, rate, run_golden, totals,
};

/// The most a request may carry: a playground holds a book, not an archive.
pub const MAX_REQUEST_BYTES: usize = 512 * 1024;
/// The most files in a book from a share link.
pub const MAX_FILES: usize = 64;
/// The most usage records in one rating.
pub const MAX_USAGE: usize = 10_000;

/// One file of a book, as the editor holds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    /// The path relative to the book root (`book.toml`, `plans/x.toml`).
    pub name: String,
    /// Its text.
    pub text: String,
}

#[cfg(not(feature = "verifier"))]
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Sample {
        book: String,
    },
    Check {
        files: Vec<File>,
    },
    Rate {
        files: Vec<File>,
        candidate: Option<String>,
        plan: String,
        start: String,
        end: Option<String>,
        period: String,
        #[serde(default)]
        usage: Vec<UsageRecord>,
    },
}

#[cfg(not(feature = "verifier"))]
macro_rules! book {
    ($dir:literal: $($file:literal),+ $(,)?) => {
        &[$(($file, include_str!(concat!("../../../pricebooks/", $dir, "/", $file)))),+]
    };
}

/// The sample books, compiled in: what the playground opens with.
#[cfg(not(feature = "verifier"))]
const SAMPLES: &[(&str, &[(&str, &str)])] = &[
    (
        "example-fibre",
        book!("example-fibre": "book.toml", "plans/glasfaser-1000.toml", "plans/glasfaser-2000.toml",
              "tests/glasfaser-1000.toml", "tests/glasfaser-2000.toml"),
    ),
    (
        "example-mobile",
        book!("example-mobile": "book.toml", "plans/smart-25.toml", "plans/daten-flex.toml",
              "tests/smart-25.toml", "tests/daten-flex.toml"),
    ),
    (
        "example-business",
        book!("example-business": "book.toml", "plans/business-fibre.toml", "plans/bitstrom.toml",
              "tests/business-fibre.toml", "tests/bitstrom.toml"),
    ),
];

fn wire_json(mut value: Value) -> String {
    value.sort_all_objects();
    value.to_string()
}

fn refused(r: &Refusal) -> Value {
    json!({ "refused": { "code": r.code, "message": r.message, "at": r.at, "fix": r.fix, "rule": r.rule } })
}

#[cfg(not(feature = "verifier"))]
fn too_large(what: &str) -> Value {
    refused(&Refusal::new(
        "input.too-large",
        format!("the playground takes at most {what}"),
    ))
}

fn compiled(files: &[File]) -> Result<PriceBook, Refusal> {
    let files: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|f| (f.name.clone(), f.text.as_bytes().to_vec()))
        .collect();
    compile_with_limits(
        &files,
        Limits {
            files: MAX_FILES,
            ..Limits::default()
        },
    )
}

#[cfg(not(feature = "verifier"))]
fn book_view(book: &PriceBook) -> Value {
    json!({
        "id": book.id(),
        "version": book.version(),
        "hash": book.hash(),
        "plans": book.plans().map(|(id, p)| json!({ "id": id, "name": p.name })).collect::<Vec<_>>(),
    })
}

/// Answers one request. Pure: the same request gives the same bytes, here and in the
/// browser.
#[cfg(not(feature = "verifier"))]
#[must_use]
pub fn call(request: &str) -> String {
    if request.len() > MAX_REQUEST_BYTES {
        return wire_json(too_large("512 KB per request"));
    }
    let answer = match serde_json::from_str::<Request>(request) {
        Err(e) => refused(&Refusal::new(codes::INPUT_INVALID, e.to_string())),
        Ok(Request::Sample { book }) => match SAMPLES.iter().find(|(id, _)| *id == book) {
            Some((_, files)) => json!({ "ok": {
                "books": SAMPLES.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                "files": files.iter().map(|(n, t)| File { name: (*n).to_owned(), text: (*t).to_owned() }).collect::<Vec<_>>(),
            }}),
            None => refused(&Refusal::new(
                codes::INPUT_INVALID,
                format!("no sample book {book}"),
            )),
        },
        Ok(Request::Check { files }) if files.len() > MAX_FILES => too_large("64 files"),
        Ok(Request::Check { files }) => match compiled(&files) {
            Err(r) => refused(&r),
            Ok(book) => json!({ "ok": { "book": book_view(&book), "tests": run_golden(&book) } }),
        },
        Ok(Request::Rate { files, .. }) if files.len() > MAX_FILES => too_large("64 files"),
        Ok(Request::Rate { usage, .. }) if usage.len() > MAX_USAGE => {
            too_large("10 000 usage records")
        }
        Ok(Request::Rate {
            files,
            candidate,
            plan,
            start,
            end,
            period,
            usage,
        }) => {
            let run = || -> Result<Value, Refusal> {
                let book = compiled(&files)?;
                let sub = Subscription {
                    window: None,
                    plan,
                    start: parse_date(&start)?,
                    end: end
                        .as_deref()
                        .filter(|e| !e.is_empty())
                        .map(parse_date)
                        .transpose()?,
                };
                if usage.iter().any(|row| row.quantity > (1 << 53) - 1) {
                    return Err(Refusal::new(
                        codes::INPUT_INVALID,
                        "Use a quantity within the browser’s exact integer range.",
                    ));
                }
                let period = period.parse()?;
                let rated = rate(&book, &sub, &PeriodState::new(period), &usage)?;
                let t = totals(&book, &rated.charges)?;
                if let Some(name) = candidate {
                    return candidate::export(files, &book, &name, &sub, period, &usage, &t);
                }
                Ok(
                    json!({ "ok": { "book": book_view(&book), "charges": rated.charges, "totals": t } }),
                )
            };
            run().unwrap_or_else(|r| refused(&r))
        }
    };
    wire_json(answer)
}

#[cfg(not(feature = "verifier"))]
mod candidate;

#[cfg(any(feature = "verifier", not(target_arch = "wasm32")))]
mod verifier;
#[cfg(any(feature = "verifier", not(target_arch = "wasm32")))]
pub use verifier::verify;
#[cfg(feature = "verifier")]
pub use verifier::verify as call;

// ------------------------------------------------------------------ the C ABI

/// A buffer of `len` bytes for the host to write a request into.
#[allow(unsafe_code, reason = "a C ABI export")]
#[unsafe(no_mangle)]
pub extern "C" fn tw_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::new();
    if buf.try_reserve_exact(len).is_err() {
        return std::ptr::null_mut();
    }
    buf.resize(len, 0);
    let mut buf = std::mem::ManuallyDrop::new(buf.into_boxed_slice());
    buf.as_mut_ptr()
}

/// Frees a buffer from [`tw_alloc`] or [`tw_call`].
///
/// # Safety
/// `ptr` and `len` must be a buffer this module handed out, freed once.
#[allow(unsafe_code, reason = "a C ABI export")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tw_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        // SAFETY: the caller hands back a boxed slice this module leaked, with its length.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)) });
    }
}

/// Answers the UTF-8 JSON request at `ptr`, `len`; the answer packed as
/// `pointer << 32 | length`, 0 when memory is exhausted.
///
/// # Safety
/// `ptr`, `len` must be a buffer from [`tw_alloc`] holding the request.
#[allow(unsafe_code, reason = "a C ABI export")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tw_call(ptr: *const u8, len: usize) -> u64 {
    // SAFETY: the caller passes a buffer from `tw_alloc` it wrote `len` bytes into.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let answer = match std::str::from_utf8(bytes) {
        Ok(text) => call(text),
        Err(_) => wire_json(refused(&Refusal::new(
            codes::INPUT_INVALID,
            "the request is not UTF-8",
        ))),
    };
    let out = answer.into_bytes().into_boxed_slice();
    let n = out.len();
    let p = std::mem::ManuallyDrop::new(out).as_mut_ptr();
    // wasm32 pointers and lengths are 32 bits.
    match (u32::try_from(p as usize), u32::try_from(n)) {
        (Ok(p), Ok(n)) => (u64::from(p) << 32) | u64::from(n),
        _ => 0,
    }
}

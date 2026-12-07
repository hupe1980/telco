//! Standard Webhooks (<https://www.standardwebhooks.com>) through the `standardwebhooks`
//! crate: HMAC-SHA256 over `{id}.{timestamp}.{body}`, base64, in
//! `webhook-signature: v1,<sig>`; a timestamp more than 300 seconds off is refused.
//!
//! The receiver passes its clock to [`verify`]. A [`Secret`] never prints: its `Debug`
//! and `Display` say `[redacted]`. During a rotation a receiver holds two secrets, and a
//! delivery signed with either is accepted.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use standardwebhooks::{Webhook, WebhookError};

/// The message id header (the event id).
pub const ID: &str = standardwebhooks::HEADER_WEBHOOK_ID;
/// The Unix-seconds timestamp header.
pub const TIMESTAMP: &str = standardwebhooks::HEADER_WEBHOOK_TIMESTAMP;
/// The signature header: one or more `v1,<base64>` separated by spaces.
pub const SIGNATURE: &str = standardwebhooks::HEADER_WEBHOOK_SIGNATURE;
/// How far a timestamp may be from the receiver's clock, in seconds (fixed by the
/// `standardwebhooks` crate).
pub const TOLERANCE_SECS: i64 = 300;

/// A signing key: `whsec_` + base64 of at least 24 bytes (the Standard Webhooks form),
/// or a raw string of at least 32 bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Vec<u8>);

impl Secret {
    /// The secret in the Standard Webhooks form (`whsec_` + base64), to hand to a
    /// subscriber once — never to log.
    #[must_use]
    pub fn reveal(&self) -> String {
        format!("whsec_{}", STANDARD.encode(&self.0))
    }

    /// A secret from key bytes (a derived per-webhook key).
    #[must_use]
    pub fn from_bytes(key: Vec<u8>) -> Self {
        Self(key)
    }

    /// Parses a configured secret; the error names the rule, never the value.
    ///
    /// # Errors
    /// Which rule the value breaks.
    pub fn parse(s: &str) -> Result<Self, String> {
        if let Some(b64) = s.strip_prefix("whsec_") {
            let key = STANDARD
                .decode(b64)
                .map_err(|_| "a whsec_ secret must be base64 after the prefix".to_owned())?;
            if key.len() < 24 {
                return Err("a whsec_ secret must hold at least 24 bytes".to_owned());
            }
            return Ok(Self(key));
        }
        if s.len() < 32 {
            return Err("a secret must be at least 32 bytes (or whsec_ + base64)".to_owned());
        }
        Ok(Self(s.as_bytes().to_vec()))
    }

    fn webhook(&self) -> Webhook {
        Webhook::from_bytes(self.0.clone()).expect("a parsed secret is never empty")
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// The `webhook-signature` value for a delivery, made when the attempt is sent.
///
/// # Panics
/// Never: a [`Secret`] is never empty, and HMAC takes a key of any length.
#[must_use]
pub fn sign(secret: &Secret, id: &str, timestamp: i64, body: &[u8]) -> String {
    secret
        .webhook()
        .sign(id, timestamp, body)
        .expect("signing with a valid key cannot fail")
}

/// Why a delivery was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A header is missing or not text.
    MissingHeader(&'static str),
    /// The timestamp is not a number or is outside the tolerance.
    Timestamp,
    /// No `v1` signature matches any accepted secret.
    Signature,
    /// No secret is configured, so nothing can be accepted.
    NoSecret,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHeader(h) => write!(f, "the {h} header is missing"),
            Self::Timestamp => {
                f.write_str("the timestamp is invalid or more than five minutes off")
            }
            Self::Signature => f.write_str("the signature does not verify"),
            Self::NoSecret => f.write_str("no inbox secret is configured"),
        }
    }
}

impl std::error::Error for Refused {}

/// Verifies a delivery: all three headers, a timestamp within [`TOLERANCE_SECS`] of
/// `now_unix`, and a `v1` signature matching one of `secrets` (constant-time). Returns
/// the message id.
///
/// # Errors
/// [`Refused`], naming the first thing that failed.
pub fn verify(
    secrets: &[Secret],
    header: impl Fn(&'static str) -> Option<String>,
    body: &[u8],
    now_unix: i64,
) -> Result<String, Refused> {
    if secrets.is_empty() {
        return Err(Refused::NoSecret);
    }
    let mut headers = http::HeaderMap::new();
    for name in [ID, TIMESTAMP, SIGNATURE] {
        let value = header(name).ok_or(Refused::MissingHeader(name))?;
        let value =
            http::HeaderValue::from_str(&value).map_err(|_| Refused::MissingHeader(name))?;
        headers.insert(name, value);
    }
    let mut refused = Refused::Signature;
    for secret in secrets {
        match secret
            .webhook()
            .verify_with_timestamp(body, &headers, now_unix)
        {
            Ok(()) => {
                return Ok(header(ID).unwrap_or_default());
            }
            Err(WebhookError::InvalidSignature) => {}
            Err(WebhookError::MissingHeader(h) | WebhookError::InvalidHeader(h)) => {
                return Err(Refused::MissingHeader(h));
            }
            Err(_) => refused = Refused::Timestamp,
        }
        if refused == Refused::Timestamp {
            break;
        }
    }
    Err(refused)
}

/// The wall clock in Unix seconds: a transport timestamp, never a business date.
pub fn now_unix() -> i64 {
    crate::clock::unix_seconds()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000;

    fn secret(s: &str) -> Secret {
        Secret::parse(s).unwrap()
    }

    fn headers(id: &str, ts: i64, sig: &str) -> impl Fn(&'static str) -> Option<String> {
        let (id, ts, sig) = (id.to_owned(), ts.to_string(), sig.to_owned());
        move |h| match h {
            ID => Some(id.clone()),
            TIMESTAMP => Some(ts.clone()),
            SIGNATURE => Some(sig.clone()),
            _ => None,
        }
    }

    #[test]
    fn the_spec_test_vector_verifies() {
        // From the Standard Webhooks specification.
        let s = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        let body = br#"{"test": 2432232314}"#;
        let sig = sign(&s, "msg_p5jXN8AQM9LWM0D4loKWxJek", 1_614_265_330, body);
        assert_eq!(sig, "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
        let h = headers("msg_p5jXN8AQM9LWM0D4loKWxJek", 1_614_265_330, &sig);
        assert_eq!(
            verify(&[s], h, body, 1_614_265_330).as_deref(),
            Ok("msg_p5jXN8AQM9LWM0D4loKWxJek")
        );
    }

    #[test]
    fn a_stale_timestamp_a_changed_body_and_a_foreign_secret_are_refused() {
        let s = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        let body = br#"{"a":1}"#;
        let sig = sign(&s, "msg_1", NOW - 301, body);
        assert_eq!(
            verify(
                std::slice::from_ref(&s),
                headers("msg_1", NOW - 301, &sig),
                body,
                NOW
            ),
            Err(Refused::Timestamp)
        );
        let sig = sign(&s, "msg_1", NOW + 301, body);
        assert_eq!(
            verify(
                std::slice::from_ref(&s),
                headers("msg_1", NOW + 301, &sig),
                body,
                NOW
            ),
            Err(Refused::Timestamp)
        );
        let sig = sign(&s, "msg_1", NOW, body);
        // One byte inserted before the end changes the length, not only a bit.
        assert_eq!(
            verify(
                std::slice::from_ref(&s),
                headers("msg_1", NOW, &sig),
                br#"{"a":1 }"#,
                NOW
            ),
            Err(Refused::Signature)
        );
        let other = secret("an-entirely-different-raw-secret-value");
        assert_eq!(
            verify(&[other], headers("msg_1", NOW, &sig), body, NOW),
            Err(Refused::Signature)
        );
        assert_eq!(
            verify(&[], headers("msg_1", NOW, &sig), body, NOW),
            Err(Refused::NoSecret)
        );
        let missing = |h: &'static str| (h != SIGNATURE).then(|| "1".to_owned());
        assert_eq!(
            verify(&[s], missing, body, NOW),
            Err(Refused::MissingHeader(SIGNATURE))
        );
    }

    #[test]
    fn during_a_rotation_either_secret_is_accepted() {
        let old = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        let new = secret("a-fresh-raw-secret-of-at-least-32-bytes");
        let body = b"{}";
        for signer in [&old, &new] {
            let sig = sign(signer, "msg_2", NOW, body);
            assert_eq!(
                verify(
                    &[old.clone(), new.clone()],
                    headers("msg_2", NOW, &sig),
                    body,
                    NOW
                )
                .as_deref(),
                Ok("msg_2")
            );
        }
    }

    #[test]
    fn secrets_never_print_and_short_ones_are_refused() {
        let s = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        assert_eq!(format!("{s:?} {s}"), "Secret([redacted]) [redacted]");
        assert!(Secret::parse("too-short").is_err());
        assert!(Secret::parse("whsec_AAAA").is_err());
        assert_eq!(Secret::parse(&s.reveal()).unwrap(), s);
    }
}

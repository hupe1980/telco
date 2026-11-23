//! Standard Webhooks (<https://www.standardwebhooks.com>): HMAC-SHA256 over
//! `{id}.{timestamp}.{body}`, base64, in `webhook-signature: v1,<sig>`.
//!
//! Pure: the receiver passes its clock to [`verify`]. A [`Secret`] never prints: its `Debug` and `Display` say `[redacted]`.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// The message id header (the event id).
pub const ID: &str = "webhook-id";
/// The Unix-seconds timestamp header.
pub const TIMESTAMP: &str = "webhook-timestamp";
/// The signature header: one or more `v1,<base64>` separated by spaces.
pub const SIGNATURE: &str = "webhook-signature";
/// How far a timestamp may be from the receiver's clock, in seconds.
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

    /// Parses a configured secret; the error names the rule, never the value.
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

    fn mac(&self, id: &str, timestamp: i64, body: &[u8]) -> [u8; 32] {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0)
            .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
        mac.update(id.as_bytes());
        mac.update(b".");
        mac.update(timestamp.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        mac.finalize().into_bytes().into()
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

/// The `webhook-signature` value for a delivery.
pub fn sign(secret: &Secret, id: &str, timestamp: i64, body: &[u8]) -> String {
    format!("v1,{}", STANDARD.encode(secret.mac(id, timestamp, body)))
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

/// Verifies a delivery: all three headers, a timestamp within [`TOLERANCE_SECS`] of
/// `now_unix`, and a `v1` signature matching one of `secrets` (constant-time).
pub fn verify(
    secrets: &[Secret],
    header: impl Fn(&'static str) -> Option<String>,
    body: &[u8],
    now_unix: i64,
) -> Result<String, Refused> {
    if secrets.is_empty() {
        return Err(Refused::NoSecret);
    }
    let id = header(ID).ok_or(Refused::MissingHeader(ID))?;
    let ts = header(TIMESTAMP).ok_or(Refused::MissingHeader(TIMESTAMP))?;
    let signatures = header(SIGNATURE).ok_or(Refused::MissingHeader(SIGNATURE))?;
    let ts: i64 = ts.trim().parse().map_err(|_| Refused::Timestamp)?;
    if (now_unix - ts).abs() > TOLERANCE_SECS {
        return Err(Refused::Timestamp);
    }
    let presented: Vec<Vec<u8>> = signatures
        .split(' ')
        .filter_map(|s| s.strip_prefix("v1,"))
        .filter_map(|s| STANDARD.decode(s).ok())
        .collect();
    let mut ok = subtle::Choice::from(0);
    for secret in secrets {
        let expected = secret.mac(&id, ts, body);
        for p in &presented {
            ok |= expected.as_slice().ct_eq(p.as_slice());
        }
    }
    if bool::from(ok) {
        Ok(id)
    } else {
        Err(Refused::Signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The example of the Standard Webhooks specification.
    const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    const MSG: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
    const TS: i64 = 1_614_265_330;
    const BODY: &[u8] = br#"{"test": 2432232314}"#;
    const SIG: &str = "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=";

    fn headers<'a>(
        id: &'a str,
        ts: &'a str,
        sig: &'a str,
    ) -> impl Fn(&'static str) -> Option<String> + 'a {
        move |h| match h {
            ID => Some(id.to_owned()),
            TIMESTAMP => Some(ts.to_owned()),
            SIGNATURE => Some(sig.to_owned()),
            _ => None,
        }
    }

    #[test]
    fn signs_the_reference_example() {
        let s = Secret::parse(SECRET).unwrap();
        assert_eq!(sign(&s, MSG, TS, BODY), SIG);
    }

    #[test]
    fn verifies_with_any_accepted_secret_and_refuses_the_rest() {
        let right = Secret::parse(SECRET).unwrap();
        let other = Secret::parse(&"x".repeat(32)).unwrap();
        let ts = TS.to_string();
        assert_eq!(
            verify(
                &[other.clone(), right.clone()],
                headers(MSG, &ts, SIG),
                BODY,
                TS + 10
            ),
            Ok(MSG.to_owned())
        );
        // Several signatures, one of them right (rotation on the sender's side).
        let both = format!("v1,AAAA {SIG}");
        assert!(
            verify(
                std::slice::from_ref(&right),
                headers(MSG, &ts, &both),
                BODY,
                TS
            )
            .is_ok()
        );
        assert_eq!(
            verify(&[other], headers(MSG, &ts, SIG), BODY, TS),
            Err(Refused::Signature)
        );
        assert_eq!(
            verify(
                std::slice::from_ref(&right),
                headers(MSG, &ts, SIG),
                b"{}",
                TS
            ),
            Err(Refused::Signature)
        );
        assert_eq!(
            verify(
                std::slice::from_ref(&right),
                headers(MSG, &ts, SIG),
                BODY,
                TS + 600
            ),
            Err(Refused::Timestamp)
        );
        let missing = |h: &'static str| {
            (h != SIGNATURE).then(|| if h == ID { MSG.to_owned() } else { ts.clone() })
        };
        assert_eq!(
            verify(std::slice::from_ref(&right), missing, BODY, TS),
            Err(Refused::MissingHeader(SIGNATURE))
        );
        assert_eq!(
            verify(&[], headers(MSG, &ts, SIG), BODY, TS),
            Err(Refused::NoSecret)
        );
    }

    #[test]
    fn short_secrets_are_refused_and_no_secret_prints() {
        assert!(Secret::parse("short").is_err());
        assert!(Secret::parse("whsec_AAAA").is_err());
        let s = Secret::parse(&"geheim".repeat(8)).unwrap();
        assert!(!format!("{s:?} {s}").contains("geheim"));
    }
}

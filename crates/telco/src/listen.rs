//! `telco listen`: what happens, as it happens.
//!
//! Follows the contract, billing and usage feeds (no subscription to configure: the feed is a cursor),
//! or with `--webhook` receives pushed deliveries and verifies their signature, so a
//! subscriber's endpoint can be rehearsed. One line per event; `--json` prints the
//! envelopes for a pipe.

use std::time::Duration;

use cloudevents_kit::Event as CloudEvent;
use cloudevents_kit::filter::{Filter, Filters};
use standardwebhooks::Webhook;

/// How often the feeds are asked.
pub const POLL: Duration = Duration::from_millis(500);

/// One `--type` as a filter on `type`: `bill` (or `bill.*`) is the prefix
/// `de.telco.bill.`, `contract.ended` the exact `de.telco.contract.ended`; a full type
/// (`de.…`) is exact, or a prefix when it ends in `.` or `.*`.
///
/// # Errors
/// A type that is not one.
pub fn type_filter(t: &str) -> Result<Filter, String> {
    let t = t.trim();
    let full = if t.starts_with("de.") {
        t.to_owned()
    } else {
        format!("de.telco.{t}")
    };
    let (value, prefix) = match full.strip_suffix(".*").or_else(|| full.strip_suffix('.')) {
        Some(stem) => (format!("{stem}."), true),
        None if !t.contains('.') => (format!("{full}."), true),
        None => (full, false),
    };
    // `*` or `de.telco.` would be every event: leave `--type` out for that.
    let ok = !t.is_empty()
        && value != "de.telco."
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
    if !ok {
        return Err(format!(
            "`{t}` is not a type such as bill or contract.ended"
        ));
    }
    if prefix {
        Filter::prefix("type", &value)
    } else {
        Filter::exact("type", &value)
    }
    .map_err(|e| format!("`{t}`: {e}"))
}

/// `--type` and `--filter` as one filter list: any of the types, and every filter.
///
/// # Errors
/// What is wrong with a type or the filter, in one sentence.
pub fn filters(types: &[String], filter: Option<&str>) -> Result<Filters, String> {
    let mut all: Vec<Filter> = match filter {
        Some(json) => Filters::parse(json)
            .map_err(|e| format!("--filter: {e}"))?
            .iter()
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    if !types.is_empty() {
        let any = types
            .iter()
            .map(|t| type_filter(t))
            .collect::<Result<Vec<_>, _>>()?;
        let mut any = any.into_iter();
        all.push(match (any.next(), any.len()) {
            (Some(one), 0) => one,
            (first, _) => Filter::any(first.into_iter().chain(any)).map_err(|e| e.to_string())?,
        });
    }
    Ok(Filters::new(all))
}

/// Text from an event, safe for a terminal: control characters are shown escaped, so a
/// forged event cannot move the cursor, clear the screen or set a title.
#[must_use]
pub fn escape(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// The last eight characters of a UUID-shaped value: telco's ids are `UUIDv7`, whose first
/// characters are the time and the same for everything created together.
fn short(v: &str) -> String {
    let looks_like_uuid =
        v.is_ascii() && v.len() == 36 && v.chars().filter(|c| *c == '-').count() == 4;
    if looks_like_uuid {
        format!("…{}", &v[28..])
    } else {
        v.to_owned()
    }
}

/// The colour of an aggregate: the same everywhere a type is printed.
fn colour(aggregate: &str) -> &'static str {
    match aggregate {
        "bill" => "33",            // yellow
        "contract" => "36",        // cyan
        "subscription" => "32",    // green
        "customer" => "35",        // magenta
        "billing-account" => "34", // blue
        _ => "37",
    }
}

/// One line: wall time, business date, type, subject, data in short.
///
/// `14:02:11 02.11.2027  bill.sealed   bill/…de6ba4c9   kind=invoice number=RE-2027-000023`
#[must_use]
pub fn line(e: &CloudEvent, colour_on: bool) -> String {
    let kind = escape(e.ty().strip_prefix("de.telco.").unwrap_or(e.ty()));
    let aggregate = kind.split('.').next().unwrap_or_default().to_owned();
    let time = e.time().map(|t| t.as_str().to_owned()).unwrap_or_default();
    let clock = time.get(11..19).unwrap_or(&time);
    let businessdate = e
        .extension("businessdate")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let day = match businessdate.split('-').collect::<Vec<_>>()[..] {
        [y, m, d] => format!("{d}.{m}.{y}"),
        _ => businessdate.to_owned(),
    };
    let subject = e.subject().unwrap_or("—");
    let subject = match subject.split_once('/') {
        Some((a, id)) => format!("{a}/{}", short(id)),
        None => subject.to_owned(),
    };
    let mut ordered = e
        .data_as::<serde_json::Value>()
        .unwrap_or(serde_json::Value::Null);
    ordered.sort_all_objects();
    let data = match &ordered {
        serde_json::Value::Object(m) => m
            .iter()
            .filter(|(k, _)| k.as_str() != "id")
            .map(|(k, v)| {
                let v = match v {
                    serde_json::Value::String(s) => short(s),
                    serde_json::Value::Null => "—".to_owned(),
                    // A held bill's fix reads as the field to set.
                    serde_json::Value::Object(o) if o.contains_key("field") => {
                        o["field"].as_str().unwrap_or_default().to_owned()
                    }
                    serde_json::Value::Array(a) => a
                        .iter()
                        .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
                        .collect::<Vec<_>>()
                        .join(","),
                    other => other.to_string(),
                };
                format!("{k}={v}")
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string(),
    };
    let (subject, data) = (escape(&subject), escape(&data));
    if colour_on {
        format!(
            "\x1b[2m{} {}\x1b[0m  \x1b[{}m{kind:<34}\x1b[0m {subject:<29} \x1b[2m{data}\x1b[0m",
            escape(clock),
            escape(&day),
            colour(&aggregate)
        )
    } else {
        format!(
            "{} {}  {kind:<34} {subject:<29} {data}",
            escape(clock),
            escape(&day)
        )
    }
}

/// One service's feed and where it stands.
pub struct Feed {
    /// Service name for diagnostics.
    pub name: &'static str,
    /// The full cursor resource URL.
    pub url: String,
    /// The last feed position seen.
    pub after: i64,
    /// Whether it answered last time (to say "waiting" once, not every poll).
    pub up: bool,
}

/// Asks one feed for everything after its cursor, following `next` until a page is
/// short. Moves the cursor.
///
/// # Errors
/// The service did not answer or refused, as one sentence.
pub async fn poll(
    client: &reqwest::Client,
    feed: &mut Feed,
    token: &str,
    filters: &Filters,
) -> Result<Vec<CloudEvent>, String> {
    let mut out = Vec::new();
    loop {
        let mut url = reqwest::Url::parse(&feed.url)
            .map_err(|_| format!("Invalid feed URL for {}", feed.name))?;
        url.query_pairs_mut()
            .append_pair("after", &feed.after.to_string())
            .append_pair("limit", "500");
        if !filters.is_empty() {
            url.query_pairs_mut()
                .append_pair("filter", &filters.to_string());
        }
        let res = client
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| format!("{} does not answer at {}", feed.name, feed.url))?;
        if !res.status().is_success() {
            let status = res.status();
            let body: serde_json::Value = res.json().await.unwrap_or_default();
            return Err(format!(
                "{} refused: {} ({})",
                feed.name,
                body["detail"].as_str().unwrap_or(status.as_str()),
                body["code"].as_str().unwrap_or("-")
            ));
        }
        let page: serde_json::Value = res
            .json()
            .await
            .map_err(|e| format!("{}: {e}", feed.name))?;
        let events: Vec<CloudEvent> = serde_json::from_value(page["events"].clone())
            .map_err(|e| format!("{}: {e}", feed.name))?;
        let before = feed.after;
        if let Some(next) = page["next"].as_i64() {
            feed.after = next;
        }
        out.extend(events);
        // A filtered page may be empty while the feed moves on: ask until it stops.
        if feed.after == before {
            return Ok(out);
        }
    }
}

/// Merges feed pages into one order: by time; the sort is stable, so events of one feed
/// with the same time keep their feed order.
pub fn merge(mut events: Vec<CloudEvent>) -> Vec<CloudEvent> {
    events.sort_by_key(|e| e.time().map(|t| (t.unix_seconds(), t.subsec_nanos())));
    events
}

/// What the receiver did with one delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Received {
    /// Verified and read.
    Event(Box<CloudEvent>),
    /// Refused: why, in a few words.
    Refused(String),
}

/// The webhook receiver: verifies each delivery's Standard Webhooks signature against
/// `secrets` (any one may sign, as during a rotation) and `now`, answers 204 for a good
/// one and 401 otherwise, and hands every outcome to `sink`.
pub fn receiver<F>(secrets: Vec<Webhook>, now: fn() -> i64, sink: F) -> axum::Router
where
    F: Fn(Received) + Clone + Send + Sync + 'static,
{
    use axum::http::{HeaderMap, StatusCode};
    axum::Router::new().fallback(axum::routing::post(
        move |headers: HeaderMap, body: axum::body::Bytes| {
            let (secrets, sink) = (secrets.clone(), sink.clone());
            async move {
                let mut why = String::from("no secret");
                let verified = secrets.iter().any(|w| {
                    w.verify_with_timestamp(&body, &headers, now())
                        .map_err(|e| why = e.to_string())
                        .is_ok()
                });
                if !verified {
                    sink(Received::Refused(why));
                    return StatusCode::UNAUTHORIZED;
                }
                match cloudevents_kit::json::from_slice(&body) {
                    Ok(e) => {
                        sink(Received::Event(Box::new(e)));
                        StatusCode::NO_CONTENT
                    }
                    Err(e) => {
                        sink(Received::Refused(format!("not a CloudEvent: {e}")));
                        StatusCode::BAD_REQUEST
                    }
                }
            }
        },
    ))
}

/// The wall clock in Unix seconds, for the signature's timestamp tolerance.
#[must_use]
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, subject: &str, data: &serde_json::Value) -> CloudEvent {
        CloudEvent::builder("1", telco_events::sources::BILLD, kind)
            .subject(subject)
            .time(time::OffsetDateTime::UNIX_EPOCH)
            .datacontenttype("application/json")
            .extension("businessdate", "2027-11-02")
            .data(cloudevents_kit::Data::json(data).unwrap())
            .build()
            .unwrap()
    }

    #[test]
    fn a_line_is_short_and_readable() {
        let e = event(
            "de.telco.bill.sealed",
            "bill/01a1f89d-c28a-70d1-8045-3741de6ba4c9",
            &serde_json::json!({ "id": "01a1f89d-c28a-70d1-8045-3741de6ba4c9", "number": "RE-2027-000023", "kind": "invoice", "billing_account": "01a1f89d-c298-7497-9d0a-00c91ac72f0f" }),
        );
        assert_eq!(
            line(&e, false),
            "00:00:00 02.11.2027  bill.sealed                        bill/…de6ba4c9                billing_account=…1ac72f0f kind=invoice number=RE-2027-000023"
        );
        assert!(line(&e, true).contains("\x1b[33mbill.sealed"));
    }

    #[test]
    fn control_characters_from_an_event_are_shown_escaped() {
        let e = event(
            "de.telco.bill.sealed",
            "bill/1",
            &serde_json::json!({ "number": "\x1b[2J", "kind": "\x1b]0;owned\x07" }),
        );
        let l = line(&e, false);
        assert!(!l.chars().any(char::is_control), "{l:?}");
        assert!(l.contains("\\u{1b}[2J"), "{l}");
    }

    #[test]
    fn short_types_are_telco_filters() {
        let f = |t: &str| type_filter(t).unwrap().to_string();
        assert_eq!(f("bill"), r#"{"prefix":{"type":"de.telco.bill."}}"#);
        assert_eq!(f("bill.*"), r#"{"prefix":{"type":"de.telco.bill."}}"#);
        assert_eq!(
            f("billing-account"),
            r#"{"prefix":{"type":"de.telco.billing-account."}}"#
        );
        assert_eq!(
            f("contract.ended"),
            r#"{"exact":{"type":"de.telco.contract.ended"}}"#
        );
        assert_eq!(
            f("de.telco.contract.ended"),
            r#"{"exact":{"type":"de.telco.contract.ended"}}"#
        );
        assert!(type_filter("*").is_err());
        let both = filters(
            &["bill".into(), "contract.ended".into()],
            Some(r#"[{"exact":{"subject":"bill/1"}}]"#),
        )
        .unwrap();
        assert_eq!(both.len(), 2);
        let e = event("de.telco.bill.sealed", "bill/1", &serde_json::json!({}));
        assert!(both.matches(&e));
        assert!(filters(&[], Some("[{")).is_err());
    }
}

/// A webhook `--subscribe` registered, to remove when listening ends.
#[derive(Debug, Clone)]
pub struct Registered {
    /// The service (`contractd`, `billd`).
    pub service: &'static str,
    /// Its base URL.
    pub base: String,
    /// The webhook's name.
    pub name: String,
}

/// A webhook name of this run: `listen-` and 8 random hex digits.
#[must_use]
pub fn webhook_name() -> String {
    let id = uuid::Uuid::now_v7().simple().to_string();
    format!("listen-{}", &id[id.len() - 8..])
}

/// Registers the webhook `name` on the service at `base`, delivering to `url`, and
/// returns its signing secret (shown once).
///
/// # Errors
/// What the service refused, with its problem code, or that it did not answer.
pub async fn subscribe(
    client: &reqwest::Client,
    service: &'static str,
    base: &str,
    token: &str,
    name: &str,
    url: &str,
    filters: &Filters,
) -> Result<(Registered, Webhook), String> {
    let res = client
        .post(format!("{}/webhooks", base.trim_end_matches('/')))
        .bearer_auth(token)
        .json(&serde_json::json!({
            "name": name,
            "url": url,
            "filters": serde_json::from_str::<serde_json::Value>(&filters.to_string())
                .unwrap_or_default(),
        }))
        .send()
        .await
        .map_err(|_| format!("{service} does not answer at {base}"))?;
    let status = res.status();
    let body: serde_json::Value = res.json().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "{service} refused the webhook: {} — {}",
            body["code"].as_str().unwrap_or(status.as_str()),
            body["detail"].as_str().unwrap_or("")
        ));
    }
    let secret = body["secret"]
        .as_str()
        .ok_or_else(|| format!("{service} answered no secret"))
        .and_then(|s| Webhook::new(s).map_err(|e| format!("{service}: {e}")))?;
    Ok((
        Registered {
            service,
            base: base.to_owned(),
            name: name.to_owned(),
        },
        secret,
    ))
}

/// Removes a webhook [`subscribe`] registered.
///
/// # Errors
/// That the service did not answer or refused.
pub async fn unsubscribe(
    client: &reqwest::Client,
    r: &Registered,
    token: &str,
) -> Result<(), String> {
    let res = client
        .delete(format!(
            "{}/webhooks/{}",
            r.base.trim_end_matches('/'),
            r.name
        ))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| format!("{} does not answer at {}", r.service, r.base))?;
    if res.status().is_success() || res.status() == reqwest::StatusCode::NOT_FOUND {
        Ok(())
    } else {
        Err(format!(
            "{} refused to remove {}: {}",
            r.service,
            r.name,
            res.status()
        ))
    }
}

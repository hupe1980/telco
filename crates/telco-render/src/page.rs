//! Page one, as designed: what the customer must know in five seconds — the amount, the
//! one thing to do and why it is this much — formatted once for every renderer.
//!
//! Everything is derived from the frozen document. Graphics (the day strip, the
//! waterfall, the contract line) carry their geometry as percentages and a sentence
//! that says the same in words. The calendar entry is built here, from the date, the
//! number and fixed text only, so opening it sends nothing anywhere.

use std::fmt::Write as _;

use rust_decimal::Decimal;
use serde::Serialize;
use telco_core::contract::Salutation;
use telco_core::document::{BillDocument, ContractBlock, DocLine, DocumentKind, Payment};
use telco_core::money::eur;
use telco_core::period::german;
use telco_core::rate::ChargeKind;
use time::{Date, Month, Weekday};

/// The hero: greeting, amount, action.
#[derive(Debug, Clone, Serialize)]
pub struct Hero {
    /// „Guten Tag Erika Mustermann," or „Vorschau — noch keine Rechnung".
    pub eyebrow: String,
    /// „96,10 €".
    pub amount: String,
    /// The one thing to do, or that nothing is to be done.
    pub action: String,
    /// The emphasised part of the action (a date), if any.
    pub when: Option<String>,
}

/// Why the first bill differs from the ones after it.
#[derive(Debug, Clone, Serialize)]
pub struct FirstBox {
    /// The heading.
    pub title: String,
    /// The reasons, short.
    pub chips: Vec<String>,
    /// „Ab November zahlen Sie voraussichtlich 29,97 € im Monat."
    pub next: Option<String>,
}

/// One bar of the waterfall.
#[derive(Debug, Clone, Serialize)]
pub struct Bar {
    /// What it stands for.
    pub label: String,
    /// The amount as printed, signed for changes.
    pub value: String,
    /// `base`, `up`, `down` or `end`.
    pub kind: &'static str,
    /// Where the bar starts, percent of the track.
    pub left: String,
    /// How wide it is, percent of the track.
    pub width: String,
}

/// The billed days of one month.
#[derive(Debug, Clone, Serialize)]
pub struct Strip {
    /// One flag per day of the month: billed or not.
    pub days: Vec<bool>,
    /// The same in words.
    pub label: String,
    /// Captions: first day, the change, last day.
    pub caps: [String; 3],
}

/// One point on the contract line.
#[derive(Debug, Clone, Serialize)]
pub struct Point {
    /// „Beginn".
    pub label: String,
    /// „01.10.2026".
    pub date: String,
    /// The point that asks for action (the last day to cancel).
    pub key: bool,
    /// Position, percent of the line.
    pub at: String,
    /// Past the middle: its label reads leftwards from the point.
    pub late: bool,
}

/// The contract as a line from start to the end of the minimum term.
#[derive(Debug, Clone, Serialize)]
pub struct Timeline {
    /// The points in order.
    pub points: Vec<Point>,
    /// How far the contract has run, percent.
    pub done: String,
    /// The same in words.
    pub label: String,
}

/// A calendar entry offered as a download.
#[derive(Debug, Clone, Serialize)]
pub struct Calendar {
    /// The link text.
    pub label: String,
    /// The file name.
    pub file: String,
    /// `data:text/calendar;…`, the entry itself.
    pub href: String,
}

/// Everything page one adds to the legal content.
#[derive(Debug, Clone, Serialize)]
pub struct Page {
    /// Whether this is the open month, not a bill.
    pub preview: bool,
    /// The hero.
    pub hero: Hero,
    /// The first-bill box.
    pub first: Option<FirstBox>,
    /// „Ihre nächste Rechnung (Dezember): voraussichtlich 59,97 €."
    pub next: Option<String>,
    /// The waterfall, previous total to this total; empty when nothing changed.
    pub waterfall: Vec<Bar>,
    /// One timeline per consumer contract with a running minimum term.
    pub timelines: Vec<Timeline>,
    /// The due or debit date for the calendar.
    pub calendar: Option<Calendar>,
}

const MONTHS: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];

fn month_name(m: Month) -> &'static str {
    MONTHS[usize::from(u8::from(m)) - 1]
}

fn short_month(m: Month) -> String {
    let name = month_name(m);
    if name.chars().count() <= 4 {
        name.to_owned()
    } else {
        format!("{}.", name.chars().take(3).collect::<String>())
    }
}

/// „Montag, 19. Oktober".
pub fn long_date(d: Date) -> String {
    let day = match d.weekday() {
        Weekday::Monday => "Montag",
        Weekday::Tuesday => "Dienstag",
        Weekday::Wednesday => "Mittwoch",
        Weekday::Thursday => "Donnerstag",
        Weekday::Friday => "Freitag",
        Weekday::Saturday => "Samstag",
        Weekday::Sunday => "Sonntag",
    };
    format!("{day}, {}. {}", d.day(), month_name(d.month()))
}

fn pct(part: Decimal, whole: Decimal) -> String {
    if whole.is_zero() {
        return "0%".to_owned();
    }
    let p = (part * Decimal::from(100) / whole).round_dp(1);
    format!("{}%", p.normalize())
}

fn signed(d: Decimal) -> String {
    if d.is_sign_negative() {
        eur(d).replace('-', "−")
    } else {
        format!("+{}", eur(d))
    }
}

/// The greeting a letter or a bill opens with.
pub fn greeting(name: &str, consumer: bool, you: Salutation) -> String {
    match you {
        Salutation::Sie if consumer => format!("Guten Tag {name},"),
        Salutation::Sie => "Sehr geehrte Damen und Herren,".to_owned(),
        Salutation::Du => format!("Hallo {},", name.split_whitespace().next().unwrap_or(name)),
    }
}

fn hero(doc: &BillDocument, preview: bool) -> Hero {
    let you = doc.recipient.salutation;
    let amount = eur(doc.totals.gross.abs());
    if preview {
        return Hero {
            eyebrow: "Vorschau — noch keine Rechnung".to_owned(),
            amount,
            action: format!(
                "So sieht {} nächste Rechnung nach heutigem Stand aus. Sie kann sich bis zum Abschluss noch ändern.",
                you.pick("Ihre", "deine")
            ),
            when: None,
        };
    }
    let eyebrow = greeting(&doc.recipient.name, doc.recipient.consumer, you);
    let (action, when) = match &doc.payment {
        Payment::Transfer { due, .. } => (
            format!(
                "Bitte {} bis {{when}} — am schnellsten mit dem GiroCode unten.",
                you.pick("überweisen Sie", "überweise")
            ),
            Some(long_date(*due)),
        ),
        Payment::DirectDebit { on, iban, .. } => (
            format!(
                "Wir buchen den Betrag am {{when}} von {} Konto {iban} ab. {}",
                you.pick("Ihrem", "deinem"),
                you.pick("Sie müssen nichts tun.", "Du musst nichts tun.")
            ),
            Some(long_date(*on)),
        ),
        Payment::Credit { text, .. } => (text.clone(), None),
        Payment::None => (
            you.pick("Sie müssen nichts tun.", "Du musst nichts tun.")
                .to_owned(),
            None,
        ),
    };
    Hero {
        eyebrow,
        amount: if doc.totals.gross.is_sign_negative() {
            format!(
                "{amount} zu {}",
                you.pick("Ihren Gunsten", "deinen Gunsten")
            )
        } else {
            amount
        },
        action,
        when,
    }
}

fn partial_month(l: &DocLine) -> Option<(u8, u8, u8, Month)> {
    let same_month = l.from.year() == l.to.year() && l.from.month() == l.to.month();
    let days = l.from.month().length(l.from.year());
    let billed = l.to.day() - l.from.day() + 1;
    (same_month && l.from != l.to && billed < days).then_some((
        l.from.day(),
        l.to.day(),
        days,
        l.from.month(),
    ))
}

fn first_box(doc: &BillDocument, preview: bool) -> Option<FirstBox> {
    if preview || doc.kind != DocumentKind::Invoice || doc.diff.is_some() {
        return None;
    }
    let you = doc.recipient.salutation;
    let mut chips: Vec<String> = Vec::new();
    for l in doc.lines() {
        let chip = match l.kind {
            ChargeKind::Recurring => partial_month(l)
                .map(|(a, b, n, m)| format!("{} von {n} Tagen im {}", b - a + 1, month_name(m))),
            ChargeKind::OneOff => Some(format!("einmalig: {} {}", l.label, eur(l.amount))),
            ChargeKind::Discount => Some(l.label.clone()),
            _ => None,
        };
        if let Some(c) = chip
            && !chips.contains(&c)
        {
            chips.push(c);
        }
    }
    let next = doc.next.as_ref().map(|n| {
        format!(
            "Ab {} {} voraussichtlich {} im Monat.",
            month_name(n.period.first_day().month()),
            you.pick("zahlen Sie", "zahlst du"),
            eur(n.gross)
        )
    });
    if chips.is_empty() && next.is_none() {
        return None;
    }
    let higher = doc
        .next
        .as_ref()
        .is_some_and(|n| n.gross < doc.totals.gross);
    let title = if higher {
        you.pick(
            "Ihre erste Rechnung ist höher als die nächsten",
            "Deine erste Rechnung ist höher als die nächsten",
        )
    } else {
        you.pick("Ihre erste Rechnung", "Deine erste Rechnung")
    };
    Some(FirstBox {
        title: title.to_owned(),
        chips,
        next,
    })
}

fn waterfall(doc: &BillDocument) -> Vec<Bar> {
    let Some(d) = &doc.diff else {
        return Vec::new();
    };
    if d.delta.is_zero() {
        return Vec::new();
    }
    let current: Decimal = doc.lines().map(|l| l.amount).sum();
    let previous = current - d.delta;
    let mut steps: Vec<(String, Decimal)> = d
        .causes
        .iter()
        .map(|c| (c.label.clone(), c.amount))
        .collect();
    if d.rest_count > 0 && !d.rest_amount.is_zero() {
        steps.push((format!("{} weitere", d.rest_count), d.rest_amount));
    }
    let mut running = previous;
    let mut peak = previous.max(current).max(Decimal::ZERO);
    for (_, a) in &steps {
        running += *a;
        peak = peak.max(running);
    }
    let floor = Decimal::ZERO;
    let mut bars = vec![Bar {
        label: format!("Rechnung {}", d.previous),
        value: eur(previous),
        kind: "base",
        left: "0%".to_owned(),
        width: pct((previous - floor).max(Decimal::ZERO), peak),
    }];
    let mut running = previous;
    for (label, a) in steps {
        let start = running.min(running + a);
        bars.push(Bar {
            label,
            value: signed(a),
            kind: if a.is_sign_negative() { "down" } else { "up" },
            left: pct(start.max(Decimal::ZERO), peak),
            width: pct(a.abs(), peak),
        });
        running += a;
    }
    bars.push(Bar {
        label: "Diese Rechnung".to_owned(),
        value: eur(current),
        kind: "end",
        left: "0%".to_owned(),
        width: pct(current.max(Decimal::ZERO), peak),
    });
    bars
}

fn timeline(block: &ContractBlock, today: Date) -> Option<Timeline> {
    let end = block.minimum_term_end_on?;
    let span = Decimal::from((end - block.start).whole_days().max(1));
    let at = |d: Date| {
        pct(
            Decimal::from((d - block.start).whole_days().clamp(0, i64::MAX)),
            span,
        )
    };
    let mut points = vec![Point {
        label: "Beginn".to_owned(),
        date: german(block.start),
        key: false,
        at: "0%".to_owned(),
        late: false,
    }];
    if let Some(last) = block.last_day_to_cancel_on {
        points.push(Point {
            label: "Kündigen bis".to_owned(),
            date: german(last),
            key: true,
            at: at(last),
            late: (last - block.start).whole_days() * 2 > (end - block.start).whole_days(),
        });
    }
    points.push(Point {
        label: "Mindestlaufzeit bis".to_owned(),
        date: german(end),
        key: false,
        at: "100%".to_owned(),
        late: true,
    });
    let label = block.lines.join(" ");
    Some(Timeline {
        points,
        done: at(today.min(end)),
        label,
    })
}

/// Escapes text for an iCalendar property value (RFC 5545 §3.3.11).
pub fn ics_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn ymd(d: Date) -> String {
    format!("{:04}{:02}{:02}", d.year(), u8::from(d.month()), d.day())
}

fn calendar(doc: &BillDocument) -> Option<Calendar> {
    let (date, what, label) = match &doc.payment {
        Payment::Transfer { due, amount, .. } => (
            *due,
            format!("Rechnung {} fällig: {}", doc.number, eur(*amount)),
            "Fälligkeit in den Kalender",
        ),
        Payment::DirectDebit { on, amount, .. } => (
            *on,
            format!("Abbuchung Rechnung {}: {}", doc.number, eur(*amount)),
            "Abbuchung in den Kalender",
        ),
        _ => return None,
    };
    let summary = ics_text(&what);
    let uid = ics_text(&format!("{}-{}@telco", doc.number, ymd(date)));
    let ics = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//telco//Rechnung//DE\r\nBEGIN:VEVENT\r\n\
         UID:{uid}\r\nDTSTAMP:{}T000000Z\r\nDTSTART;VALUE=DATE:{}\r\nSUMMARY:{summary}\r\n\
         BEGIN:VALARM\r\nTRIGGER:-P1D\r\nACTION:DISPLAY\r\nDESCRIPTION:{summary}\r\nEND:VALARM\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n",
        ymd(doc.issued),
        ymd(date)
    );
    Some(Calendar {
        label: label.to_owned(),
        file: format!(
            "{}.ics",
            doc.number
                .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "")
        ),
        href: format!("data:text/calendar;charset=utf-8,{}", percent_encode(&ics)),
    })
}

/// The day strip of a line within one month, if it covers part of it.
pub fn strip(l: &DocLine) -> Option<Strip> {
    let (from, to, length, month) = partial_month(l)?;
    let days = (1..=length).map(|d| d >= from && d <= to).collect();
    let short = short_month(month);
    let middle = if from > 1 {
        format!("ab {from}. {short}")
    } else {
        format!("bis {to}. {short}")
    };
    Some(Strip {
        days,
        label: format!(
            "{}: Tage {from} bis {to} von {length} berechnet",
            month_name(month)
        ),
        caps: [format!("1. {short}"), middle, format!("{length}. {short}")],
    })
}

/// Page one of a bill, or of the open month with `preview`.
pub fn page(doc: &BillDocument, preview: bool) -> Page {
    let you = doc.recipient.salutation;
    let first = first_box(doc, preview);
    let next = if first.is_some() || preview {
        None
    } else {
        doc.next.as_ref().map(|n| {
            format!(
                "{} nächste Rechnung ({}): voraussichtlich {}.",
                you.pick("Ihre", "Deine"),
                month_name(n.period.first_day().month()),
                eur(n.gross)
            )
        })
    };
    Page {
        preview,
        hero: hero(doc, preview),
        first,
        next,
        waterfall: if preview { Vec::new() } else { waterfall(doc) },
        timelines: doc
            .contracts
            .iter()
            .filter_map(|c| timeline(c, doc.issued))
            .collect(),
        calendar: if preview { None } else { calendar(doc) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_text_is_escaped_and_dates_are_long() {
        assert_eq!(
            ics_text("a;b,c\\d\r\nSUMMARY:x"),
            "a\\;b\\,c\\\\d\\nSUMMARY:x"
        );
        assert_eq!(
            long_date(time::macros::date!(2026 - 10 - 19)),
            "Montag, 19. Oktober"
        );
        assert_eq!(percent_encode("a b\r\n"), "a%20b%0D%0A");
    }
}

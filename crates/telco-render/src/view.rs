//! The print view: every string a renderer shows, formatted once.
//!
//! HTML and PDF both render this view, so they cannot disagree on a single character.
//! Renderers place strings; they never format a number or compute a date.

use serde::Serialize;
use telco_core::contract::Salutation;
use telco_core::document::{Letter, Operator, Recipient, VolumeStatement};
use telco_core::period::german;

/// The sender block and footer.
#[derive(Debug, Clone, Serialize)]
pub struct OperatorView {
    /// Name.
    pub name: String,
    /// One line: street, postcode and city.
    pub address: String,
    /// Contact lines: phone, email, web.
    pub contact: Vec<(String, String)>,
    /// Footer lines: register, agent for service.
    pub legal: Vec<String>,
    /// Brand colour, validated `#rrggbb`.
    pub accent: String,
    /// The brand colour on the dark page, light enough to read.
    pub accent_dark: String,
}

/// The recipient block.
#[derive(Debug, Clone, Serialize)]
pub struct RecipientView {
    /// Name.
    pub name: String,
    /// Address lines.
    pub lines: Vec<String>,
}

/// The grounds of the page that accent text stands on: light, and dark (`html::CSS`).
const LIGHT_GROUND: [u8; 3] = [0xf4, 0xf6, 0xf8];
const DARK_GROUND: [u8; 3] = [0x1d, 0x23, 0x29];

/// WCAG relative luminance.
fn luminance(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.0722f64.mul_add(b, 0.2126f64.mul_add(r, 0.7152 * g))
}

/// WCAG contrast ratio.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a) + 0.05, luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// The colour, moved towards `end` in steps of 5 % until it reads on `ground`: 5:1, so
/// the 4.5:1 of WCAG AA also holds on the tinted boxes.
fn readable(colour: [u8; 3], ground: [u8; 3], end: u8) -> String {
    let mix = |step: u16| {
        colour.map(|c| {
            let mixed = (u16::from(c) * (20 - step) + u16::from(end) * step) / 20;
            u8::try_from(mixed).unwrap_or(end)
        })
    };
    let [r, g, b] = (0..=20)
        .map(mix)
        .find(|c| contrast(*c, ground) >= 5.0)
        .unwrap_or([end; 3]);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The accent colour, or the default, for the light and the dark page: never anything
/// but `#rrggbb`, and always readable, whatever the brand's colour is.
fn accents(operator: &Operator) -> (String, String) {
    let hex = operator
        .accent
        .as_deref()
        .filter(|a| {
            a.len() == 7 && a.starts_with('#') && a[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .unwrap_or("#0a5c8a");
    let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
    let colour = [part(1), part(3), part(5)];
    (
        readable(colour, LIGHT_GROUND, 0),
        readable(colour, DARK_GROUND, 0xff),
    )
}

/// The sender as printed.
pub fn operator(i: &Operator) -> OperatorView {
    let (accent, accent_dark) = accents(i);
    let mut legal = Vec::new();
    if let Some(r) = &i.register {
        legal.push(r.clone());
    }
    if let Some(a) = &i.agent {
        legal.push(format!(
            "Zustellungsbevollmächtigter: {}, {}",
            a.name,
            a.address.lines().join(", ")
        ));
    }
    OperatorView {
        name: i.name.clone(),
        address: i.address.lines().join(", "),
        contact: vec![
            ("Telefon".to_owned(), i.phone.clone()),
            ("E-Mail".to_owned(), i.email.clone()),
            ("Web".to_owned(), i.web.clone()),
        ],
        legal,
        accent,
        accent_dark,
    }
}

fn recipient(r: &Recipient) -> RecipientView {
    RecipientView {
        name: r.name.clone(),
        lines: r.address.lines(),
    }
}

/// A data volume as a customer reads it: „26,6 GB", rounded down to two places. A gigabyte
/// is 1,000,000,000 bytes, as in the tariffs.
///
/// ```
/// use telco_render::view::data_volume;
/// assert_eq!(data_volume("26600000000"), "26,6 GB");
/// assert_eq!(data_volume("25000000000"), "25 GB");
/// assert_eq!(data_volume("999999999"), "999,99 MB");
/// assert_eq!(data_volume("1700"), "1,7 kB");
/// assert_eq!(data_volume("0"), "0 Byte");
/// ```
pub fn data_volume(bytes: &str) -> String {
    let Ok(n) = bytes.parse::<u128>() else {
        return format!("{bytes} Byte");
    };
    let Some((size, unit)) = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "kB")]
        .into_iter()
        .find(|(size, _)| n >= *size)
    else {
        return format!("{n} Byte");
    };
    let places = format!("{:02}", n % size * 100 / size);
    let places = places.trim_end_matches('0');
    let comma = if places.is_empty() { "" } else { "," };
    format!("{}{comma}{places} {unit}", n / size)
}

/// A closing volume statement in words: what and when, then how much and how certain.
pub fn volume(volume: &VolumeStatement) -> (String, String) {
    let coverage = match volume.coverage_through {
        Some(day) if day >= volume.to => "Alle Nutzungstage bestätigt.".to_owned(),
        Some(day) => format!(
            "Datenstand bis {} bestätigt. Weitere Meldungen ausstehend.",
            german(day)
        ),
        None => "Datenstand bei Rechnungsstellung noch nicht bestätigt.".to_owned(),
    };
    (
        format!(
            "{} · {} – {}",
            volume.label,
            german(volume.from),
            german(volume.to)
        ),
        format!(
            "{} von {} verbraucht. {coverage}",
            data_volume(&volume.used_bytes),
            data_volume(&volume.agreed_bytes)
        ),
    )
}

/// Everything a letter shows.
#[derive(Debug, Clone, Serialize)]
pub struct LetterView {
    /// Document title.
    pub title: String,
    /// Sender.
    pub operator: OperatorView,
    /// Recipient.
    pub recipient: RecipientView,
    /// „Musterstadt, 15.07.2028".
    pub date: String,
    /// Subject.
    pub subject: String,
    /// Salutation line.
    pub greeting: String,
    /// The next action.
    pub opening: String,
    /// Key dates.
    pub facts: Vec<(String, String)>,
    /// Body.
    pub paragraphs: Vec<String>,
    /// Closing.
    pub closing: String,
}

/// The greeting a letter opens with.
fn greeting(name: &str, consumer: bool, you: Salutation) -> String {
    match you {
        Salutation::Sie if consumer => format!("Guten Tag {name},"),
        Salutation::Sie => "Sehr geehrte Damen und Herren,".to_owned(),
        Salutation::Du => format!("Hallo {},", name.split_whitespace().next().unwrap_or(name)),
    }
}

/// The print view of a letter.
pub fn letter(l: &Letter) -> LetterView {
    let greeting = greeting(
        &l.recipient.name,
        l.recipient.consumer,
        l.recipient.salutation,
    );
    LetterView {
        title: l.subject.clone(),
        operator: operator(&l.operator),
        recipient: recipient(&l.recipient),
        date: format!("{}, {}", l.operator.address.city, german(l.date)),
        subject: l.subject.clone(),
        greeting,
        opening: l.opening.clone(),
        facts: l.facts.clone(),
        paragraphs: l.paragraphs.clone(),
        closing: l.closing.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_brand_colour_reads_in_light_and_dark() {
        let parse = |h: &str| [1, 3, 5].map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap());
        for brand in [
            [0x0a, 0x5c, 0x8a],
            [0xff, 0xe6, 0],
            [0; 3],
            [0xff; 3],
            [0xe2, 0, 0x74],
        ] {
            let light = parse(&readable(brand, LIGHT_GROUND, 0));
            let dark = parse(&readable(brand, DARK_GROUND, 0xff));
            assert!(contrast(light, LIGHT_GROUND) >= 5.0, "{brand:?}");
            assert!(contrast(dark, DARK_GROUND) >= 5.0, "{brand:?}");
        }
        // A colour that already reads stays the brand's own.
        assert_eq!(readable([0x0a, 0x5c, 0x8a], LIGHT_GROUND, 0), "#0a5c8a");
    }
}

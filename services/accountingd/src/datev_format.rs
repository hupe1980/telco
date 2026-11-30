//! Monthly DATEV EXTF 700 booking batches (category 21, format 13).
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};
use time::Date;
use uuid::Uuid;

const MAX_ROWS: usize = 99_999;
const MAX_CENTS: i128 = 999_999_999_999;

/// Approved by the adviser for one target client. The explicit VAT posting
/// profile requires all mapped accounts to be free of automatic tax functions.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub revision: String,
    pub adviser: String,
    pub client: String,
    pub fiscal_year_start_month: u8,
    pub account_length: u8,
    pub confirms_manual_tax: bool,
    #[serde(default)]
    pub approves_gross_prepaid: bool,
    #[serde(deserialize_with = "unique_accounts")]
    pub accounts: BTreeMap<String, String>,
}

fn unique_accounts<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct Unique;
    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("eindeutige Kontenzuordnungen")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut result = BTreeMap::new();
            while let Some((path, account)) = map.next_entry()? {
                if result.insert(path, account).is_some() {
                    return Err(serde::de::Error::custom("Sachkonto mehrfach zugeordnet"));
                }
            }
            Ok(result)
        }
    }
    deserializer.deserialize_map(Unique)
}

fn number(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len())
        && !text.starts_with('0')
        && text.bytes().all(|c| c.is_ascii_digit())
}

pub(super) fn valid_client(adviser: &str, client: &str) -> bool {
    number(adviser, 4, 7) && adviser != "1000" && number(client, 1, 5)
}

#[derive(Debug)]
pub struct FormatError {
    pub code: &'static str,
    pub detail: String,
}

impl FormatError {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        if self.revision.is_empty()
            || self.revision.len() > 64
            || !self
                .revision
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err("Profilrevision als kurzes Kennzeichen angeben.".into());
        }
        if !valid_client(&self.adviser, &self.client) {
            return Err("Beraternummer oder Mandantennummer prüfen.".into());
        }
        if !(1..=12).contains(&self.fiscal_year_start_month)
            || !(4..=8).contains(&self.account_length)
        {
            return Err("Wirtschaftsjahresbeginn und Sachkontenlänge prüfen.".into());
        }
        if !self.confirms_manual_tax {
            return Err(
                "Die Steuerkanzlei muss die Kontierung mit expliziten Steuerbuchungen bestätigen."
                    .into(),
            );
        }
        let width = usize::from(self.account_length);
        let mut assigned = BTreeSet::new();
        if self.accounts.is_empty() {
            return Err("Die Kontenzuordnung ist leer.".into());
        }
        for (path, account) in &self.accounts {
            if path.is_empty()
                || path.len() > 256
                || path.chars().any(char::is_control)
                || !number(account, 1, width + 1)
                || !assigned.insert(account)
            {
                return Err("Kontenzuordnung auf ungültige oder mehrdeutige Konten prüfen.".into());
            }
        }
        Ok(())
    }

    fn account(&self, path: &str, entry: Uuid) -> Result<&str, FormatError> {
        if path == "Income:PrepaidUsage" && !self.approves_gross_prepaid {
            return Err(FormatError::new(
                "datev.tax",
                format!("Bruttokontierung der Prepaid-Nutzung für Buchung {entry} bestätigen."),
            ));
        }
        self.accounts.get(path).map(String::as_str).ok_or_else(|| {
            FormatError::new(
                "datev.mapping",
                format!("Kontenzuordnung für Journalbuchung {entry} vervollständigen."),
            )
        })
    }
}

pub struct Leg {
    pub path: String,
    pub debit: bool,
    pub cents: i128,
}

pub struct Pair {
    pub debit: String,
    pub credit: String,
    pub cents: i128,
}

pub struct Entry {
    pub id: Uuid,
    pub date: Date,
    pub postings: Vec<Leg>,
    pub pairs: Vec<Pair>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Turnover {
    #[serde(serialize_with = "cents_as_string")]
    pub debit_cents: i128,
    #[serde(serialize_with = "cents_as_string")]
    pub credit_cents: i128,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde serializer accepts a reference"
)]
fn cents_as_string<S: serde::Serializer>(value: &i128, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

fn count(
    accounts: &mut BTreeMap<String, Turnover>,
    account: &str,
    debit: bool,
    cents: i128,
) -> Result<(), FormatError> {
    let turnover = accounts.entry(account.into()).or_default();
    let side = if debit {
        &mut turnover.debit_cents
    } else {
        &mut turnover.credit_cents
    };
    *side = side.checked_add(cents).ok_or_else(|| {
        FormatError::new(
            "datev.control",
            "Kontoumsatz überschreitet den Zahlenbereich.",
        )
    })?;
    Ok(())
}

#[derive(Debug)]
pub struct EncodedFile {
    pub bytes: Vec<u8>,
    pub first_entry: Uuid,
    pub last_entry: Uuid,
    pub entries: usize,
    pub rows: usize,
}

#[derive(Debug)]
pub struct Encoded {
    pub files: Vec<EncodedFile>,
    pub controls: BTreeMap<String, Turnover>,
    pub rows: usize,
}

// Column names follow the DATEV version 13 sample. The fixed heading is
// Windows-1252; all operator-supplied data written to the file is ASCII.
fn headings() -> Vec<u8> {
    let mut h = String::from(
        "Umsatz (ohne Soll/Haben-Kz);Soll/Haben-Kennzeichen;WKZ Umsatz;Kurs;Basis-Umsatz;WKZ Basis-Umsatz;Konto;Gegenkonto (ohne BU-Schlüssel);BU-Schlüssel;Belegdatum;Belegfeld 1;Belegfeld 2;Skonto;Buchungstext;Postensperre;Diverse Adressnummer;Geschäftspartnerbank;Sachverhalt;Zinssperre;Beleglink",
    );
    for n in 1..=8 {
        write!(h, ";Beleginfo - Art {n};Beleginfo - Inhalt {n}").unwrap();
    }
    h.push_str(";KOST1 - Kostenstelle;KOST2 - Kostenstelle;Kost-Menge;EU-Land u. UStID (Bestimmung);EU-Steuersatz (Bestimmung);Abw. Versteuerungsart;Sachverhalt L+L;Funktionsergänzung L+L;BU 49 Hauptfunktionstyp;BU 49 Hauptfunktionsnummer;BU 49 Funktionsergänzung");
    for n in 1..=20 {
        write!(
            h,
            ";Zusatzinformation - Art {n};Zusatzinformation- Inhalt {n}"
        )
        .unwrap();
    }
    h.push_str(";Stück;Gewicht;Zahlweise;Forderungsart;Veranlagungsjahr;Zugeordnete Fälligkeit;Skontotyp;Auftragsnummer;Buchungstyp;USt-Schlüssel (Anzahlungen);EU-Land (Anzahlungen);Sachverhalt L+L (Anzahlungen);EU-Steuersatz (Anzahlungen);Erlöskonto (Anzahlungen);Herkunft-Kz;Buchungs GUID;KOST-Datum;SEPA-Mandatsreferenz;Skontosperre;Gesellschaftername;Beteiligtennummer;Identifikationsnummer;Zeichnernummer;Postensperre bis;Bezeichnung SoBil-Sachverhalt;Kennzeichen SoBil-Buchung;Festschreibung;Leistungsdatum;Datum Zuord. Steuerperiode;Fälligkeit;Generalumkehr (GU);Steuersatz;Land;Abrechnungsreferenz;BVV-Position;EU-Land u. UStID (Ursprung);EU-Steuersatz (Ursprung);Abw. Skontokonto\r\n");
    h.chars()
        .map(|c| u8::try_from(c).expect("Latin-1 heading"))
        .collect()
}

fn header(p: &Profile, period: Date, created: Date) -> Result<Vec<u8>, String> {
    let month = u8::from(period.month());
    let fiscal_year = period.year() - i32::from(month < p.fiscal_year_start_month);
    if period.day() != 1
        || !(2000..=2099).contains(&fiscal_year)
        || !(2000..=2099).contains(&period.year())
        || !(2000..=2099).contains(&created.year())
    {
        return Err("Buchungsmonat oder Wirtschaftsjahr liegt außerhalb des DATEV-Formats.".into());
    }
    let first = format!("{:04}{month:02}01", period.year());
    let last = format!(
        "{:04}{month:02}{:02}",
        period.year(),
        period.month().length(period.year())
    );
    let stamp = format!(
        "{:04}{:02}{:02}000000000",
        created.year(),
        u8::from(created.month()),
        created.day()
    );
    let mut bytes = format!(
        concat!(
            r#""EXTF";700;21;"Buchungsstapel";13;{};;"RE";"telco";"";"#,
            "{};{};{:04}{:02}01;{};{};{};",
            r#""telco {:04}-{:02}";"";1;0;1;"EUR";;"";;;"";;;"";"""#,
            "\r\n"
        ),
        stamp,
        p.adviser,
        p.client,
        fiscal_year,
        p.fiscal_year_start_month,
        p.account_length,
        first,
        last,
        period.year(),
        month,
    )
    .into_bytes();
    bytes.extend(headings());
    Ok(bytes)
}

pub fn encode(
    profile: &Profile,
    period_start: Date,
    created: Date,
    entries: &[Entry],
) -> Result<Encoded, FormatError> {
    encode_with_limit(profile, period_start, created, entries, MAX_ROWS)
}

fn encode_with_limit(
    p: &Profile,
    period: Date,
    created: Date,
    entries: &[Entry],
    limit: usize,
) -> Result<Encoded, FormatError> {
    p.validate()
        .map_err(|e| FormatError::new("datev.mapping", e))?;
    let preamble = header(p, period, created).map_err(|e| FormatError::new("datev.format", e))?;
    let mut files = Vec::new();
    let mut current: Option<EncodedFile> = None;
    let mut rows = 0;
    let mut controls = BTreeMap::new();
    for entry in entries {
        if entry.date.year() != period.year() || entry.date.month() != period.month() {
            return Err(FormatError::new(
                "datev.format",
                format!("Buchung {} liegt außerhalb des Monats.", entry.id),
            ));
        }
        let size = entry.pairs.len();
        if size == 0 || size > limit {
            return Err(FormatError::new(
                "datev.format",
                format!("Unzulässige Anzahl Buchungszeilen für {}.", entry.id),
            ));
        }
        if current.as_ref().is_some_and(|f| f.rows + size > limit) {
            files.extend(current.take());
        }
        let file = current.get_or_insert_with(|| EncodedFile {
            bytes: preamble.clone(),
            first_entry: entry.id,
            last_entry: entry.id,
            entries: 0,
            rows: 0,
        });
        let mut posted = BTreeMap::new();
        for leg in &entry.postings {
            if leg.cents <= 0 {
                return Err(FormatError::new(
                    "datev.control",
                    format!("Ungültiger Kontoumsatz für Buchung {}.", entry.id),
                ));
            }
            count(
                &mut posted,
                p.account(&leg.path, entry.id)?,
                leg.debit,
                leg.cents,
            )?;
        }
        let mut paired = BTreeMap::new();
        for pair in &entry.pairs {
            if !(1..=MAX_CENTS).contains(&pair.cents) {
                return Err(FormatError::new(
                    "datev.format",
                    format!(
                        "Betrag der Buchung {} überschreitet das DATEV-Format.",
                        entry.id
                    ),
                ));
            }
            let debit = p.account(&pair.debit, entry.id)?;
            let credit = p.account(&pair.credit, entry.id)?;
            count(&mut paired, debit, true, pair.cents)?;
            count(&mut paired, credit, false, pair.cents)?;
            let row = format!(
                "{},{:02};\"S\";\"EUR\";;;;{debit};{credit};;{:02}{:02};\"{}\"",
                pair.cents / 100,
                pair.cents % 100,
                entry.date.day(),
                u8::from(entry.date.month()),
                entry.id.simple()
            );
            file.bytes.extend_from_slice(row.as_bytes());
            // Fields 12–125 are intentionally blank.
            file.bytes.extend(std::iter::repeat_n(b';', 114));
            file.bytes.extend_from_slice(b"\r\n");
        }
        if paired != posted {
            return Err(FormatError::new(
                "datev.control",
                format!(
                    "Soll oder Haben stimmt für Buchung {} nicht mit dem Journal überein.",
                    entry.id
                ),
            ));
        }
        for (account, total) in posted {
            count(&mut controls, &account, true, total.debit_cents)?;
            count(&mut controls, &account, false, total.credit_cents)?;
        }
        file.rows += size;
        file.entries += 1;
        file.last_entry = entry.id;
        rows += size;
    }
    files.extend(current);
    Ok(Encoded {
        files,
        controls,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const FEB: Date = date!(2028 - 02 - 01);
    const DAY: Date = date!(2028 - 02 - 29);

    fn profile() -> Profile {
        Profile {
            adviser: "1001".into(),
            client: "23".into(),
            revision: "r1".into(),
            fiscal_year_start_month: 4,
            account_length: 4,
            confirms_manual_tax: true,
            approves_gross_prepaid: false,
            accounts: BTreeMap::from([
                ("Assets:Bank".into(), "1200".into()),
                ("Income:Revenue".into(), "8000".into()),
                ("Liabilities:VAT".into(), "1776".into()),
            ]),
        }
    }

    fn entry(n: u128, reverse: bool) -> Entry {
        let postings = [
            ("Assets:Bank", true, 11900),
            ("Income:Revenue", false, 10000),
            ("Liabilities:VAT", false, 1900),
        ]
        .into_iter()
        .map(|(p, debit, cents)| Leg {
            path: p.into(),
            debit: debit ^ reverse,
            cents,
        })
        .collect();
        let pairs = [("Income:Revenue", 10000), ("Liabilities:VAT", 1900)]
            .into_iter()
            .map(|(other, cents)| {
                let (debit, credit) = if reverse {
                    (other, "Assets:Bank")
                } else {
                    ("Assets:Bank", other)
                };
                Pair {
                    debit: debit.into(),
                    credit: credit.into(),
                    cents,
                }
            })
            .collect();
        Entry {
            id: Uuid::from_u128(n),
            date: DAY,
            postings,
            pairs,
        }
    }

    #[test]
    fn rows_match_independent_debit_credit_totals_including_a_reversal() {
        let result = encode(&profile(), FEB, DAY, &[entry(1, false), entry(2, true)]).unwrap();
        let [file] = result.files.as_slice() else {
            panic!("expected one file")
        };
        assert!(file.bytes.ends_with(b"\r\n"));
        let text: String = file.bytes.iter().map(|b| char::from(*b)).collect();
        let mut lines = text.split_terminator("\r\n");
        let header: Vec<_> = lines.next().unwrap().split(';').collect();
        assert_eq!(
            &header[..6],
            &[
                "\"EXTF\"",
                "700",
                "21",
                "\"Buchungsstapel\"",
                "13",
                "20280229000000000"
            ]
        );
        assert_eq!(
            &header[10..16],
            &["1001", "23", "20270401", "4", "20280201", "20280229"]
        );
        assert_eq!(header.len(), 31);
        let names: Vec<_> = lines.next().unwrap().split(';').collect();
        assert_eq!(names.len(), 125);
        assert_eq!(names[124], "Abw. Skontokonto");
        let mut imported = BTreeMap::<&str, (i128, i128)>::new();
        for line in lines {
            let r: Vec<_> = line.split(';').collect();
            assert_eq!(r.len(), 125);
            assert_eq!(r[1], "\"S\"");
            assert_eq!(r[8], "");
            assert_eq!(r[9], "2902");
            assert_eq!(r[10].trim_matches('"').len(), 32);
            let cents = r[0].replace(',', "").parse::<i128>().unwrap();
            imported.entry(r[6]).or_default().0 += cents;
            imported.entry(r[7]).or_default().1 += cents;
        }
        assert_eq!(
            imported,
            BTreeMap::from([
                ("1200", (11900, 11900)),
                ("1776", (1900, 1900)),
                ("8000", (10000, 10000))
            ])
        );
        assert_eq!(result.rows, 4);
        for (account, (debit, credit)) in imported {
            assert_eq!(
                result.controls[account],
                Turnover {
                    debit_cents: debit,
                    credit_cents: credit
                }
            );
        }
        assert_eq!(
            serde_json::to_value(result.controls).unwrap()["1776"]["credit_cents"],
            "1900"
        );
    }

    #[test]
    fn checks_profiles_source_amounts_and_tax_before_release() {
        let mut p = profile();
        p.accounts.remove("Income:Revenue");
        assert_eq!(
            encode(&p, FEB, DAY, &[entry(1, false)]).unwrap_err().code,
            "datev.mapping"
        );
        let p = profile();
        let mut e = entry(1, false);
        e.postings[0].cents -= 1;
        assert_eq!(
            encode(&p, FEB, DAY, &[e]).unwrap_err().code,
            "datev.control"
        );
        let mut e = entry(1, false);
        e.pairs[0].cents = MAX_CENTS + 1;
        assert_eq!(encode(&p, FEB, DAY, &[e]).unwrap_err().code, "datev.format");
        let mut e = entry(1, false);
        e.postings[1].path = "Income:PrepaidUsage".into();
        assert_eq!(encode(&p, FEB, DAY, &[e]).unwrap_err().code, "datev.tax");
        let mut p = profile();
        p.accounts.insert("Other".into(), "1200".into());
        assert!(p.validate().is_err());
        let mut p = profile();
        p.adviser = "1000".into();
        assert!(p.validate().is_err());
        let mut p = profile();
        p.accounts.insert("Other".into(), "23;\n".into());
        assert!(p.validate().is_err());
        let mut p = profile();
        p.confirms_manual_tax = false;
        assert!(p.validate().is_err());
        assert!(encode(&profile(), date!(2000 - 02 - 01), DAY, &[]).is_err());
    }

    #[test]
    fn a_profile_cannot_override_an_account_with_a_duplicate_json_key() {
        let source = serde_json::to_string(&profile()).unwrap();
        let duplicate = source.replace(
            r#""Assets:Bank":"1200""#,
            r#""Assets:Bank":"1300","Assets:Bank":"1200""#,
        );
        assert_ne!(duplicate, source);
        assert!(serde_json::from_str::<Profile>(&duplicate).is_err());
    }

    #[test]
    fn split_keeps_each_entry_whole_and_repeats_file_header() {
        let p = profile();
        let r = encode_with_limit(&p, FEB, DAY, &[entry(1, false), entry(2, false)], 3).unwrap();
        assert_eq!(r.files.len(), 2);
        for (file, id) in r.files.iter().zip([1, 2]) {
            assert_eq!(file.first_entry, Uuid::from_u128(id));
            assert_eq!(file.last_entry, file.first_entry);
            assert_eq!((file.entries, file.rows), (1, 2));
            assert_eq!(String::from_utf8_lossy(&file.bytes).lines().count(), 4);
        }
        assert!(encode_with_limit(&p, FEB, DAY, &[entry(1, false)], 1).is_err());
        assert!(encode(&p, FEB, DAY, &[]).unwrap().files.is_empty());
    }
}

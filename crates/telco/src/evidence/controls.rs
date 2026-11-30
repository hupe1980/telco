//! Dated custody, applicability and aggregate controls for a retail review.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use telco_core::period::date_str;
use time::Date;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Interval {
    #[serde(with = "date_str")]
    from: Date,
    #[serde(with = "date_str")]
    until: Date,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Route {
    QualitySystem,
    ExpertReview,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Service {
    FixedVoice,
    InternetAccess,
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum TimeBasis {
    TimePriced,
    TimeIndependent,
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum ZoneBasis {
    ZonePriced,
    ZoneIndependent,
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum VolumeBasis {
    VolumePriced,
    VolumeIndependent,
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "kebab-case")]
enum Control {
    TimeStandard,
    DistanceZones,
    VolumeMeasurement,
    PriceReview,
}

impl Control {
    fn label(self) -> &'static str {
        match self {
            Self::TimeStandard => "Zeitmessung und amtliches Zeitnormal",
            Self::DistanceZones => "Tarifrelevante Entfernungszonen",
            Self::VolumeMeasurement => "Volumenmessung",
            Self::PriceReview => "Vertragspreis und Abrechnungsgenauigkeit",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Owners {
    measurement: u16,
    transfer: u16,
    rating: u16,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Unit {
    Seconds,
    Bytes,
    Connections,
}

impl Unit {
    fn label(self) -> &'static str {
        match self {
            Self::Seconds => "Sekunden",
            Self::Bytes => "Byte",
            Self::Connections => "Verbindungen",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    posted_cents: i64,
    absolute_variance_cents: u64,
    entries_sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Aggregate {
    unit: Unit,
    measurement_sha256: Option<String>,
    transfer_sha256: Option<String>,
    measured: u64,
    forwarded: u64,
    received: u64,
    rated_input: u64,
    held_transfer: u64,
    held_rating: u64,
    absolute_unit_variance: u64,
    expected_cents: i64,
    billed_cents: i64,
    absolute_price_variance_cents: u64,
    billed_lines_sha256: String,
    journal: Option<Journal>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    chain: u16,
    period: Interval,
    source: u16,
    owners: Owners,
    tariff_sha256: String,
    model_sha256: String,
    time_basis: TimeBasis,
    zone_basis: ZoneBasis,
    volume_basis: VolumeBasis,
    aggregates: Vec<Aggregate>,
}

impl Segment {
    fn inapplicable(&self, control: Control) -> Option<&'static str> {
        match control {
            Control::TimeStandard if self.time_basis == TimeBasis::TimeIndependent => {
                Some("Tarif unabhängig von der Verbindungsdauer.")
            }
            Control::DistanceZones if self.zone_basis == ZoneBasis::ZoneIndependent => {
                Some("Tarif unabhängig von der Entfernungszone.")
            }
            Control::VolumeMeasurement if self.volume_basis == VolumeBasis::VolumeIndependent => {
                Some("Tarif unabhängig vom übertragenen Volumen.")
            }
            _ => None,
        }
    }

    fn units(&self) -> BTreeSet<Unit> {
        let mut units = BTreeSet::new();
        if self.time_basis == TimeBasis::TimePriced {
            units.insert(Unit::Seconds);
        }
        if self.volume_basis == VolumeBasis::VolumePriced {
            units.insert(Unit::Bytes);
        }
        if units.is_empty() {
            units.insert(Unit::Connections);
        }
        units
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    criterion: Control,
    source: u16,
    owner: u16,
    issuer: u16,
    period: Interval,
    #[serde(with = "date_str")]
    issued_on: Date,
    original_sha256: String,
    tariff_sha256: Option<String>,
    model_sha256: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Review {
    format: String,
    operator: u16,
    service: Service,
    route: Route,
    period: Interval,
    #[serde(with = "date_str")]
    as_of: Date,
    previous_manifest_sha256: Option<String>,
    segments: Vec<Segment>,
    references: Vec<Reference>,
}

const fn alias(n: u16) -> bool {
    n > 0 && n <= 9999
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_dates(p: Interval) -> bool {
    p.from < p.until && p.from.year() > 0 && p.until.year() <= 9999
}

fn validate_segment(s: &Segment) -> bool {
    let owners = &s.owners;
    let units = s.units();
    let mut seen = BTreeSet::new();
    valid_dates(s.period)
        && [
            s.chain,
            s.source,
            owners.measurement,
            owners.transfer,
            owners.rating,
        ]
        .into_iter()
        .all(alias)
        && digest(&s.tariff_sha256)
        && digest(&s.model_sha256)
        && s.aggregates.iter().all(|a| {
            seen.insert(a.unit)
                && units.contains(&a.unit)
                && a.measurement_sha256.as_deref().is_none_or(digest)
                && a.transfer_sha256.as_deref().is_none_or(digest)
                && digest(&a.billed_lines_sha256)
                && a.journal.as_ref().is_none_or(|j| digest(&j.entries_sha256))
        })
}

fn validate_reference(r: &Reference) -> bool {
    valid_dates(r.period)
        && [r.source, r.owner, r.issuer].into_iter().all(alias)
        && digest(&r.original_sha256)
        && if r.criterion == Control::PriceReview {
            r.tariff_sha256.as_deref().is_some_and(digest)
                && r.model_sha256.as_deref().is_some_and(digest)
        } else {
            r.tariff_sha256.is_none() && r.model_sha256.is_none()
        }
}

fn validate(review: &Review, models: &BTreeSet<String>) -> Result<(), String> {
    if review.format != "telco.assurance.review.v1"
        || !alias(review.operator)
        || !valid_dates(review.period)
        || review.as_of
            < review
                .period
                .until
                .previous_day()
                .unwrap_or(review.period.until)
        || review
            .previous_manifest_sha256
            .as_deref()
            .is_some_and(|s| !digest(s))
        || !(1..=48).contains(&review.segments.len())
        || review.references.len() > 256
        || !review.references.iter().all(validate_reference)
    {
        return Err("Prüfrahmen, Fristen, Nachweisverweise und Größenlimits prüfen.".into());
    }
    let mut ends = BTreeMap::new();
    for s in &review.segments {
        let previous_end = ends
            .insert(s.chain, s.period.until)
            .unwrap_or(review.period.from);
        if s.period.from != previous_end || !validate_segment(s) {
            return Err("Prüfabschnitte lückenlos und überschneidungsfrei angeben. Zuordnungen, Einheiten und Prüfsummen prüfen.".into());
        }
    }
    if ends.values().any(|until| *until != review.period.until) {
        return Err("Der letzte Abschnitt muss am Ende des Prüfzeitraums enden.".into());
    }
    let declared = review
        .segments
        .iter()
        .map(|s| s.model_sha256.clone())
        .collect::<BTreeSet<_>>();
    if &declared != models {
        return Err(
            "Die Tarifmodelle müssen genau den im Prüfumfang benannten Revisionen entsprechen."
                .into(),
        );
    }
    Ok(())
}

pub(super) struct Assessment {
    pub review: Vec<u8>,
    pub report: String,
    pub gaps: usize,
}

#[derive(Default)]
struct Rows {
    html: String,
    open: String,
    source: u16,
    gaps: usize,
}

// All strings in the report are fixed German labels, numeric fields, ISO dates or
// validated lowercase SHA-256. No caller-supplied free text enters the document.
impl Rows {
    fn add(&mut self, criterion: &str, period: Interval, owner: u16, status: &str, detail: &str) {
        let id = if status == "Offen" {
            self.gaps += 1;
            write!(
                self.open,
                "<li><a href=\"#befund-{}\">{criterion} · Quelle {} · Org. {} · {} – {}</a></li>",
                self.gaps, self.source, owner, period.from, period.until
            )
            .unwrap();
            format!(" id=\"befund-{}\"", self.gaps)
        } else {
            String::new()
        };
        write!(self.html, "<tr{id}><th scope=\"row\">{criterion}</th><td>{} – {}</td><td>Org. {owner}</td><td><strong>{status}</strong></td><td>{detail}</td></tr>", period.from, period.until).unwrap();
    }
}

fn references(rows: &mut Rows, s: &Segment, review: &Review, control: Control) {
    let owner = if control == Control::PriceReview {
        s.owners.rating
    } else {
        s.owners.measurement
    };
    let label = control.label();
    if let Some(reason) = s.inapplicable(control) {
        rows.add(label, s.period, owner, "Entfällt", reason);
        return;
    }
    let relevant: Vec<_> = review
        .references
        .iter()
        .filter(|r| {
            r.criterion == control
                && r.source == s.source
                && r.owner == owner
                && r.issued_on <= review.as_of
                && r.period.from < s.period.until
                && r.period.until > s.period.from
                && (control != Control::PriceReview
                    || (r.tariff_sha256.as_ref() == Some(&s.tariff_sha256)
                        && r.model_sha256.as_ref() == Some(&s.model_sha256)))
        })
        .collect();
    let mut boundaries = BTreeSet::from([s.period.from, s.period.until]);
    for r in &relevant {
        boundaries.insert(r.period.from.max(s.period.from));
        boundaries.insert(r.period.until.min(s.period.until));
    }
    let boundaries: Vec<_> = boundaries.into_iter().collect();
    for w in boundaries.windows(2) {
        let period = Interval {
            from: w[0],
            until: w[1],
        };
        let covering: Vec<_> = relevant
            .iter()
            .filter(|r| r.period.from <= period.from && r.period.until >= period.until)
            .collect();
        match covering.as_slice() {
            [] => rows.add(
                label,
                period,
                owner,
                "Offen",
                "Für diesen Abschnitt fehlt ein passender datierter Nachweis.",
            ),
            [r] => rows.add(
                label,
                period,
                owner,
                "Belegt",
                &format!(
                    "Aussteller Org. {}, ausgestellt am {}. Original <code>{}</code>.",
                    r.issuer, r.issued_on, r.original_sha256
                ),
            ),
            _ => rows.add(
                label,
                period,
                owner,
                "Offen",
                "Mehrere Nachweise decken denselben Kontrollabschnitt. Zuordnung klären.",
            ),
        }
    }
}

fn reconcile(rows: &mut Rows, s: &Segment, a: &Aggregate) {
    let unit = a.unit.label();
    for (label, owner, summary) in [
        ("Messprotokoll", s.owners.measurement, &a.measurement_sha256),
        ("Übergabeprotokoll", s.owners.transfer, &a.transfer_sha256),
    ] {
        match summary {
            Some(hash) => rows.add(
                label,
                s.period,
                owner,
                "Belegt",
                &format!("Summennachweis für {unit} <code>{hash}</code>."),
            ),
            None => rows.add(
                label,
                s.period,
                owner,
                "Offen",
                &format!("Für {unit} fehlt das Summenprotokoll des Verantwortlichen."),
            ),
        }
    }
    let transfer = i128::from(a.measured) - i128::from(a.forwarded) - i128::from(a.held_transfer);
    let handoff = i128::from(a.forwarded) - i128::from(a.received);
    let rating = i128::from(a.received) - i128::from(a.rated_input) - i128::from(a.held_rating);
    let status = |ok| if ok { "Belegt" } else { "Offen" };
    rows.add("Messung und Übergabe", s.period, s.owners.transfer,
        status(transfer == 0 && handoff == 0 && a.held_transfer == 0),
        &format!("{} {unit} gemessen, {} weitergegeben, {} empfangen. {} zurückgehalten. Abweichung bei Weitergabe {transfer:+}, bei Empfang {handoff:+}.",a.measured,a.forwarded,a.received,a.held_transfer));
    rows.add("Bewertete Originalmenge", s.period, s.owners.rating,
        status(rating == 0 && a.held_rating == 0 && a.absolute_unit_variance == 0),
        &format!("{} {unit} vor Rundung bewertet, {} zurückgehalten. Differenz {rating:+}. Absolute Einzelabweichungen zusammen {}.", a.rated_input,a.held_rating,a.absolute_unit_variance));
    let diff = i128::from(a.billed_cents) - i128::from(a.expected_cents);
    rows.add("Rechnungspositionen", s.period, s.owners.rating,
        status(diff == 0 && a.absolute_price_variance_cents == 0),
        &format!("Für {unit} {} Cent erwartet, {} Cent berechnet. Differenz {diff:+} Cent. Absolute Einzelabweichungen zusammen {} Cent. Positionsnachweis <code>{}</code>.",a.expected_cents,a.billed_cents,a.absolute_price_variance_cents,a.billed_lines_sha256));
    if let Some(j) = &a.journal {
        let diff = i128::from(j.posted_cents) - i128::from(a.billed_cents);
        rows.add("Journalabgleich", s.period, s.owners.rating,
            status(diff == 0 && j.absolute_variance_cents == 0),
            &format!("Für {unit} {} Cent gebucht. Differenz zu Rechnungspositionen {diff:+} Cent. Absolute Einzelabweichungen zusammen {} Cent. Journalnachweis <code>{}</code>.",j.posted_cents,j.absolute_variance_cents,j.entries_sha256));
    } else {
        rows.add(
            "Journalabgleich",
            s.period,
            s.owners.rating,
            "Offen",
            "Gebuchter Vergleichsbetrag und Journalnachweis fehlen.",
        );
    }
}

fn segment(rows: &mut Rows, review: &Review, s: &Segment, passed: &BTreeSet<String>) {
    let heading = format!("kette-{}-{}", s.chain, s.period.from);
    write!(
        rows.html,
        "<section><h2 id=\"{heading}\">Verarbeitungskette {} · Quelle {} · {} – {}</h2>",
        s.chain, s.source, s.period.from, s.period.until
    )
    .unwrap();
    if let Some(previous) = review
        .segments
        .iter()
        .find(|p| p.chain == s.chain && p.period.until == s.period.from)
    {
        if previous.source != s.source {
            write!(
                rows.html,
                "<p>Quellenwechsel am {} von Quelle {} auf Quelle {}.</p>",
                s.period.from, previous.source, s.source
            )
            .unwrap();
        }
        if previous.tariff_sha256 != s.tariff_sha256 {
            write!(rows.html, "<p>Tarifwechsel am {}.</p>", s.period.from).unwrap();
        }
    }
    write!(rows.html, "<p>Messstelle Org. {} · Übergabe durch Org. {} · Bewertung durch Org. {}.</p><dl><dt>Eingesetzte Tarifrevision</dt><dd><code>{}</code></dd><dt>Synthetisches Tarifmodell</dt><dd><code>{}</code></dd></dl><div class=\"table-scroll\" role=\"region\" aria-labelledby=\"{heading}\" tabindex=\"0\"><table><thead><tr><th>Kontrolle</th><th>Zeitraum</th><th>Verantwortlich</th><th>Stand</th><th>Befund</th></tr></thead><tbody>", s.owners.measurement, s.owners.transfer, s.owners.rating, s.tariff_sha256, s.model_sha256).unwrap();
    for control in [
        Control::TimeStandard,
        Control::DistanceZones,
        Control::VolumeMeasurement,
        Control::PriceReview,
    ] {
        references(rows, s, review, control);
    }
    let passed = passed.contains(&s.model_sha256);
    rows.add(
        "Synthetische Tarifprüfung",
        s.period,
        s.owners.rating,
        if passed { "Belegt" } else { "Offen" },
        if passed {
            "Sollbeträge und erwartete Taktung stimmen in allen Testfällen überein."
        } else {
            "Mindestens ein Sollbetrag oder die erwartete Taktung wird verfehlt."
        },
    );
    if matches!(review.service, Service::InternetAccess)
        || s.volume_basis == VolumeBasis::VolumePriced
        || s.zone_basis == ZoneBasis::ZonePriced
        || s.time_basis == TimeBasis::TimeIndependent
    {
        rows.add("Prüfumfang Tarifmodell",s.period,s.owners.rating,"Offen","Für diese Tarifbasis werden weitere Preisprüfungen benötigt. Das mitgelieferte Modell prüft zeitbasierte Festnetztelefonie.");
    }
    for unit in s.units() {
        if let Some(a) = s.aggregates.iter().find(|a| a.unit == unit) {
            reconcile(rows, s, a);
        } else {
            rows.add("Mengen- und Betragsabgleich",s.period,s.owners.rating,"Offen",&format!("Aggregat für {} fehlt. Bestandsnachweise bei Messung, Übergabe und Bewertung anfordern.",unit.label()));
        }
    }
    rows.html.push_str("</tbody></table></div></section>");
}

fn render(review: &Review, passed: &BTreeSet<String>) -> (String, usize) {
    let mut rows = Rows::default();
    for s in &review.segments {
        rows.source = s.source;
        segment(&mut rows, review, s, passed);
    }
    let route = match review.route {
        Route::QualitySystem => "Qualitätssicherungssystem",
        Route::ExpertReview => "Sachverständigenprüfung",
    };
    let service = match review.service {
        Service::FixedVoice => "Festnetztelefonie",
        Service::InternetAccess => "Internetzugang",
    };
    let coverage = if rows.gaps == 0 {
        "Interne Nachweise vollständig".to_owned()
    } else {
        format!("Offene Befunde: {}", rows.gaps)
    };
    let open = if rows.gaps > 0 {
        format!(
            "<nav aria-label=\"Offene Befunde\"><ul>{}</ul></nav>",
            rows.open
        )
    } else {
        String::new()
    };
    let mut filed = String::new();
    write!(
        filed,
        "<details><summary>Eingereichte Nachweisverweise ({})</summary><ul>",
        review.references.len()
    )
    .unwrap();
    for r in &review.references {
        write!(filed, "<li>{} · Quelle {} · verantwortlich Org. {} · Aussteller Org. {} · {} – {} · ausgestellt am {} · <code>{}</code></li>", r.criterion.label(), r.source, r.owner, r.issuer, r.period.from, r.period.until, r.issued_on, r.original_sha256).unwrap();
    }
    filed.push_str("</ul></details>");
    let report = format!(
        r#"<!doctype html><html lang="de"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Prüfbericht zur Entgeltberechnung</title><style>body{{font:1rem/1.55 system-ui,sans-serif;max-width:78rem;margin:2rem auto;padding:0 1rem;color:#142231}}h1,h2{{line-height:1.2}}h2{{margin-top:2rem}}dd{{margin:0}}code{{overflow-wrap:anywhere}}table{{border-collapse:collapse;width:100%}}th,td{{border-bottom:1px solid #a3afba;padding:.5rem;text-align:left;vertical-align:top}}thead{{background:#e3edf5}}.table-scroll{{overflow-x:auto}}:focus-visible{{outline:3px solid #005994;outline-offset:2px}}tr:target{{background:#fff0b4}}tr:target th{{box-shadow:inset .25rem 0 #865700}}@media print{{.table-scroll{{overflow:visible}}tr{{break-inside:avoid}}}}</style><main><h1>Prüfbericht zur Entgeltberechnung</h1><p><strong>{coverage}</strong></p><p>Organisation {} · {service} · {route}</p><p>Prüfzeitraum {} bis {} (Enddatum jeweils ausgeschlossen). Wissensstand {}.</p>{open}{}{filed}<p>Dieser Bericht dokumentiert den internen Nachweisstand. Externe Prüfbescheinigung, Gutachten und Einreichung liegen bei den zuständigen Stellen.</p></main></html>
"#,
        review.operator, review.period.from, review.period.until, review.as_of, rows.html
    );
    (report, rows.gaps)
}

pub(super) fn assess(
    bytes: &[u8],
    models: &BTreeSet<String>,
    passed: &BTreeSet<String>,
) -> Result<Assessment, String> {
    let review: Review = serde_json::from_slice(bytes).map_err(|_| {
        "Prüfangaben entsprechen nicht dem freigegebenen Aggregatformat.".to_owned()
    })?;
    validate(&review, models)?;
    let (report, gaps) = render(&review, passed);
    Ok(Assessment {
        review: serde_json::to_vec_pretty(&review)
            .map_err(|_| "Prüfangaben nicht darstellbar.".to_owned())?,
        report,
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> (Value, BTreeSet<String>) {
        let review: Value =
            serde_json::from_str(include_str!("../../../../samples/assurance/review.json"))
                .unwrap();
        let models = review["segments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["model_sha256"].as_str().unwrap().to_owned())
            .collect();
        (review, models)
    }

    fn assess_value(review: &Value, models: &BTreeSet<String>) -> Result<Assessment, String> {
        assess(&serde_json::to_vec(review).unwrap(), models, models)
    }

    fn clock_reference() -> Value {
        json!({"criterion":"time-standard","source":11,"owner":2,"issuer":8,
            "period":{"from":"2026-01-01","until":"2026-10-01"},"issued_on":"2026-11-02",
            "original_sha256":"c".repeat(64)})
    }

    #[test]
    fn cutover_lists_the_legacy_clock_and_requires_a_matching_external_reference() {
        let (mut review, models) = fixture();
        let open = assess_value(&review, &models).unwrap();
        assert_eq!(open.gaps, 1);
        assert!(open.report.contains(
            "Zeitmessung und amtliches Zeitnormal · Quelle 11 · Org. 2 · 2026-01-01 – 2026-10-01"
        ));
        for segment in review["segments"].as_array().unwrap() {
            let heading = format!(
                "kette-{}-{}",
                segment["chain"],
                segment["period"]["from"].as_str().unwrap()
            );
            assert_eq!(open.report.matches(&format!("id=\"{heading}\"")).count(), 1);
            assert!(open.report.contains(&format!(
                "role=\"region\" aria-labelledby=\"{heading}\" tabindex=\"0\"><table>"
            )));
        }
        assert!(open.report.contains("Quellenwechsel am 2026-10-01"));
        assert!(open.report.contains("Tarifwechsel am 2026-10-01"));
        for (field, value) in [
            ("owner", json!(3)),
            ("source", json!(12)),
            ("issued_on", json!("2026-11-25")),
            ("period", json!({"from":"2026-10-01","until":"2026-11-01"})),
        ] {
            let mut changed = review.clone();
            let mut wrong = clock_reference();
            wrong[field] = value;
            changed["references"].as_array_mut().unwrap().push(wrong);
            assert_eq!(assess_value(&changed, &models).unwrap().gaps, 1);
        }
        review["references"]
            .as_array_mut()
            .unwrap()
            .push(clock_reference());
        let solved = assess_value(&review, &models).unwrap();
        assert_eq!(solved.gaps, 0);
        let replayed = assess(&solved.review, &models, &models).unwrap();
        assert_eq!(solved.review, replayed.review);
        assert_eq!(solved.report, replayed.report);
    }

    #[test]
    fn partial_and_overlapping_receipts_expose_the_exact_unresolved_period() {
        let (mut review, models) = fixture();
        let mut receipt = clock_reference();
        receipt["period"]["until"] = json!("2026-05-01");
        review["references"].as_array_mut().unwrap().push(receipt);
        let result = assess_value(&review, &models).unwrap();
        assert_eq!(result.gaps, 1);
        assert!(
            result
                .report
                .contains("Quelle 11 · Org. 2 · 2026-05-01 – 2026-10-01")
        );
        review["references"]
            .as_array_mut()
            .unwrap()
            .push(clock_reference());
        let overlap = assess_value(&review, &models).unwrap();
        assert_eq!(overlap.gaps, 1);
        assert!(
            overlap
                .report
                .contains("Quelle 11 · Org. 2 · 2026-01-01 – 2026-05-01")
        );
    }

    #[test]
    fn controls_distinguish_holds_unit_conservation_and_offsetting_price_differences() {
        let (mut review, models) = fixture();
        let a = &mut review["segments"][0]["aggregates"][0];
        a["measured"] = json!(123);
        a["held_transfer"] = json!(1);
        a["absolute_price_variance_cents"] = json!(2);
        a["journal"]["posted_cents"] = json!(75);
        a["rated_input"] = json!(123);
        let result = assess_value(&review, &models).unwrap();
        assert_eq!(result.gaps, 5);
        assert!(result.report.contains("Differenz -1."));
        assert!(
            result
                .report
                .contains("Differenz +0 Cent. Absolute Einzelabweichungen zusammen 2 Cent.")
        );
        assert!(
            result
                .report
                .contains("Differenz zu Rechnungspositionen -1 Cent.")
        );
    }

    #[test]
    fn a_source_with_erased_detail_can_declare_the_missing_aggregate() {
        let (mut review, models) = fixture();
        review["segments"][0]["aggregates"] = json!([]);
        let result = assess_value(&review, &models).unwrap();
        assert_eq!(result.gaps, 2);
        assert!(result.report.contains("Aggregat für Sekunden fehlt"));
        review["segments"][0]["volume_basis"] = json!("volume-priced");
        let result = assess_value(&review, &models).unwrap();
        assert!(result.report.contains("Aggregat für Byte fehlt"));
        assert!(result.report.contains("weitere Preisprüfungen"));
    }

    #[test]
    fn voice_vectors_do_not_cover_an_internet_service_or_missing_owner_observations() {
        let (mut review, models) = fixture();
        review["service"] = json!("internet-access");
        let mut result = assess_value(&review, &models).unwrap();
        assert_eq!(result.gaps, 5);
        assert!(result.report.contains("zeitbasierte Festnetztelefonie"));
        review["segments"][0]["aggregates"][0]["transfer_sha256"] = Value::Null;
        result = assess_value(&review, &models).unwrap();
        assert_eq!(result.gaps, 6);
        assert!(
            result
                .report
                .contains("Übergabeprotokoll · Quelle 11 · Org. 5")
        );
    }

    #[test]
    fn private_inputs_aliases_and_ambiguous_scopes_are_refused() {
        let (review, models) = fixture();
        for pointer in [
            "/segments/0/owners",
            "/segments/0/aggregates/0",
            "/references/0",
            "",
        ] {
            let mut changed = review.clone();
            changed.pointer_mut(pointer).unwrap()["dialled_number"] = json!("+4912345678");
            let err = assess_value(&changed, &models).err().unwrap();
            assert!(!err.contains("4912345678"));
        }
        for (pointer, invalid) in [
            ("/operator", json!("a name")),
            ("/segments/0/owners/measurement", json!(1_234_567)),
            ("/segments/1/period/from", json!("2026-09-27")),
            ("/segments/0/period/from", json!("2026-02-30")),
            ("/segments/0/aggregates/0/unit", json!("bytes")),
            (
                "/references/0/original_sha256",
                json!("DE02120300000000202051"),
            ),
        ] {
            let mut changed = review.clone();
            *changed.pointer_mut(pointer).unwrap() = invalid;
            assert!(assess_value(&changed, &models).is_err(), "{pointer}");
        }
        assert!(assess_value(&review, &BTreeSet::new()).is_err());
    }

    #[test]
    fn a_price_receipt_is_bound_to_the_model_as_well_as_the_deployed_revision() {
        let (mut review, models) = fixture();
        let receipt = review["references"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["criterion"] == "price-review")
            .unwrap();
        receipt["model_sha256"] = json!("f".repeat(64));
        assert_eq!(assess_value(&review, &models).unwrap().gaps, 2);
        let mut passing = models.clone();
        passing.remove(review["segments"][1]["model_sha256"].as_str().unwrap());
        let result = assess(&serde_json::to_vec(&review).unwrap(), &models, &passing).unwrap();
        assert_eq!(result.gaps, 4);
    }
}

//! Reconcile each legacy invoice header with a separately supplied register.
use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use telco_core::{Period, money};

use super::{MAX_BYTES, digest, error, package::identifier};

const MAX_INVOICES: usize = 50_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    format: String,
    source: String,
    snapshot: String,
    periods: Vec<Period>,
    invoices: Vec<RegisterInvoice>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterInvoice {
    account: String,
    period: Period,
    invoice: String,
    #[serde(deserialize_with = "amount")]
    net: Decimal,
    #[serde(deserialize_with = "amount")]
    vat: Decimal,
    #[serde(deserialize_with = "amount")]
    gross: Decimal,
}

fn amount<'de, D: Deserializer<'de>>(input: D) -> Result<Decimal, D::Error> {
    let s = String::deserialize(input)?;
    let unsigned = s.strip_prefix('-').unwrap_or(&s);
    let (whole, fraction) = unsigned
        .split_once('.')
        .map_or((unsigned, None), |(w, f)| (w, Some(f)));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit());
    let invalid = || serde::de::Error::custom("Ungültiger Eurobetrag.");
    if !digits(whole) || fraction.is_some_and(|part| part.len() > 2 || !digits(part)) {
        return Err(invalid());
    }
    Decimal::from_str_exact(&s)
        .ok()
        .filter(|v| v.abs() <= money::MAX_AMOUNT)
        .ok_or_else(invalid)
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Totals {
    #[serde(
        serialize_with = "money::cents::serialize",
        deserialize_with = "amount"
    )]
    net: Decimal,
    #[serde(
        serialize_with = "money::cents::serialize",
        deserialize_with = "amount"
    )]
    vat: Decimal,
    #[serde(
        serialize_with = "money::cents::serialize",
        deserialize_with = "amount"
    )]
    gross: Decimal,
}

impl Totals {
    fn add(&mut self, header: Self) {
        // Each side contains at most 50,000 validated headers of at most 10¹² EUR.
        self.net += header.net;
        self.vat += header.vat;
        self.gross += header.gross;
    }
}

impl RegisterInvoice {
    fn totals(&self) -> Totals {
        Totals {
            net: self.net,
            vat: self.vat,
            gross: self.gross,
        }
    }
}

// Only selected fields of a freshly reconstructed shadow row are consumed. Retain the
// distinction between a real zero invoice and a comparison that lacks a legacy bill.
#[derive(Deserialize)]
struct ShadowHeader<'a> {
    account: &'a str,
    period: Period,
    invoice: Option<&'a str>,
    legacy: Option<Totals>,
}

#[derive(Serialize)]
struct Cycle {
    period: Period,
    register_count: usize,
    shadow_count: usize,
    missing: usize,
    unexpected: usize,
    absent_both: usize,
    identity_mismatches: usize,
    amount_mismatches: usize,
    register_totals: Totals,
    shadow_totals: Totals,
}

impl Cycle {
    fn new(period: Period) -> Self {
        Self {
            period,
            register_count: 0,
            shadow_count: 0,
            missing: 0,
            unexpected: 0,
            absent_both: 0,
            identity_mismatches: 0,
            amount_mismatches: 0,
            register_totals: Totals::default(),
            shadow_totals: Totals::default(),
        }
    }

    fn complete(&self) -> bool {
        self.missing
            + self.unexpected
            + self.absent_both
            + self.identity_mismatches
            + self.amount_mismatches
            == 0
    }

    fn compare(
        &mut self,
        account: &str,
        shadow: Option<(&str, Totals)>,
        independent: Option<&RegisterInvoice>,
        findings: &mut Option<Vec<Finding>>,
    ) {
        let mut issues = Vec::new();
        let mut flag = |count: &mut usize, category| {
            *count += 1;
            if findings.is_some() {
                issues.push(category);
            }
        };
        if let Some((_, totals)) = shadow {
            self.shadow_count += 1;
            self.shadow_totals.add(totals);
        }
        match (shadow, independent) {
            (Some((id, header)), Some(row)) => {
                if row.invoice != id {
                    flag(&mut self.identity_mismatches, "identity_mismatch");
                }
                if row.totals() != header {
                    flag(&mut self.amount_mismatches, "amount_mismatch");
                }
            }
            (Some(_), None) => flag(&mut self.unexpected, "unexpected"),
            (None, Some(_)) => flag(&mut self.missing, "missing"),
            (None, None) => flag(&mut self.absent_both, "absent_both"),
        }
        if let Some(findings) = findings
            && !issues.is_empty()
        {
            findings.push(Finding {
                account: account.to_owned(),
                period: self.period,
                register_invoice: independent.map(|r| r.invoice.clone()),
                shadow_invoice: shadow.map(|(id, _)| id.to_owned()),
                issues,
            });
        }
    }
}

#[derive(Serialize)]
struct Finding {
    account: String,
    period: Period,
    register_invoice: Option<String>,
    shadow_invoice: Option<String>,
    issues: Vec<&'static str>,
}

/// Local control result. Explicitly requested findings include account and invoice references.
#[derive(Serialize)]
pub struct RegisterCheck {
    format: &'static str,
    snapshot_digest: String,
    report_digest: String,
    /// SHA-256 of the exact register bytes reviewed.
    pub register_digest: String,
    /// Every expected account and period had one matching invoice on both sides.
    pub complete: bool,
    periods: Vec<Cycle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    findings: Option<Vec<Finding>>,
}

fn report_error() -> Value {
    error(
        "migration.register-report",
        "Der neu berechnete Schattenbericht enthält ungültige Kopfdaten.",
    )
}

impl Register {
    fn from_bytes(
        bytes: &[u8],
        source: &str,
        snapshot: &str,
        periods: &[Period],
    ) -> Result<Self, Value> {
        if bytes.len() > MAX_BYTES {
            return Err(error(
                "migration.register-limit",
                "Rechnungsregister überschreitet 16 MiB.",
            ));
        }
        let register: Register = serde_json::from_slice(bytes).map_err(|err| {
            let mut problem = error(
                "migration.register-format",
                "Registerformat ungültig. Felder, IDs, Monate und Eurobeträge prüfen.",
            );
            problem["line"] = err.line().into();
            problem["column"] = err.column().into();
            problem
        })?;
        if register.format != "telco.invoice-register.v1" {
            return Err(error(
                "migration.register-format",
                "Registerformat wird nicht unterstützt.",
            ));
        }
        if register.source != source || register.snapshot != snapshot || register.periods != periods
        {
            return Err(error(
                "migration.register-scope",
                "Quelle, Datenstand und Monate müssen mit dem Paket übereinstimmen.",
            ));
        }
        if register.invoices.len() > MAX_INVOICES {
            return Err(error(
                "migration.register-limit",
                "Ein Register kann höchstens 50.000 Rechnungen enthalten.",
            ));
        }
        Ok(register)
    }
}

pub(super) fn compare(
    bytes: &[u8],
    source: &str,
    snapshot: &str,
    periods: &[Period],
    report: &Value,
    report_digest: &str,
    include_findings: bool,
) -> Result<RegisterCheck, Value> {
    let register = Register::from_bytes(bytes, source, snapshot, periods)?;
    let mut cycles: BTreeMap<_, _> = periods
        .iter()
        .map(|&period| (period, Cycle::new(period)))
        .collect();
    let mut index = BTreeMap::new();
    let mut ids = BTreeSet::new();
    for (position, row) in register.invoices.iter().enumerate() {
        let row_error = |code, message| {
            let mut problem = error(code, message);
            problem["row"] = (position + 1).into();
            problem
        };
        let cycle = cycles.get_mut(&row.period).ok_or_else(|| {
            row_error(
                "migration.register-period",
                "Rechnung außerhalb der deklarierten Monate.",
            )
        })?;
        if !identifier(&row.account) || !identifier(&row.invoice) || row.net + row.vat != row.gross
        {
            return Err(row_error(
                "migration.register-header",
                "Der Rechnungskopf benötigt gültige IDs und einen Bruttobetrag in Höhe von Netto plus Umsatzsteuer.",
            ));
        }
        if !ids.insert(row.invoice.as_str())
            || index
                .insert((row.period, row.account.as_str()), row)
                .is_some()
        {
            return Err(row_error(
                "migration.register-duplicate",
                "Rechnungs-ID oder Kombination aus Konto und Monat ist doppelt.",
            ));
        }
        cycle.register_count += 1;
        cycle.register_totals.add(row.totals());
    }
    let mut findings = include_findings.then(Vec::new);
    let shadow = report["invoices"].as_array().ok_or_else(report_error)?;
    for raw in shadow {
        let header = ShadowHeader::deserialize(raw).map_err(|_| report_error())?;
        let cycle = cycles.get_mut(&header.period).ok_or_else(report_error)?;
        let row = index.remove(&(header.period, header.account));
        let legacy = match (header.invoice, header.legacy) {
            (Some(id), Some(totals)) => Some((id, totals)),
            (None, None) => None,
            _ => return Err(report_error()),
        };
        cycle.compare(header.account, legacy, row, &mut findings);
    }
    // The remaining register rows cover accounts omitted entirely from the package.
    for ((period, account), row) in index {
        let cycle = cycles.get_mut(&period).ok_or_else(report_error)?;
        cycle.compare(account, None, Some(row), &mut findings);
    }
    if let Some(findings) = &mut findings {
        findings.sort_unstable_by(|a, b| (a.period, &a.account).cmp(&(b.period, &b.account)));
    }
    Ok(RegisterCheck {
        format: if include_findings {
            "telco.register-findings.v1"
        } else {
            "telco.register-control.v1"
        },
        findings,
        snapshot_digest: report["snapshot_digest"]
            .as_str()
            .ok_or_else(report_error)?
            .to_owned(),
        report_digest: report_digest.to_owned(),
        register_digest: digest(bytes),
        complete: cycles.values().all(Cycle::complete),
        periods: cycles.into_values().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn invoice(account: &str, id: &str, net: &str, vat: &str, gross: &str) -> Value {
        json!({"account":account,"period":"2026-12","invoice":id,"net":net,"vat":vat,"gross":gross})
    }

    fn register(invoices: &[Value]) -> Value {
        json!({"format":"telco.invoice-register.v1","source":"estate","snapshot":"secret-snapshot","periods":["2026-12"],"invoices":invoices})
    }

    fn shadow(invoices: &[Value]) -> Value {
        let rows = invoices
            .iter()
            .map(|row| {
                json!({
                    "account":row["account"],"period":row["period"],"invoice":row["invoice"],
                    "legacy":{"net":row["net"],"vat":row["vat"],"gross":row["gross"]},
                    "calculated":{"net":"0.00","vat":"0.00","gross":"0.00"}
                })
            })
            .collect::<Vec<_>>();
        json!({"snapshot_digest":digest(b"snapshot"),"invoices":rows})
    }

    fn check(bytes: &[u8], report: &Value) -> Result<Value, Value> {
        compare(
            bytes,
            "estate",
            "secret-snapshot",
            &["2026-12".parse().unwrap()],
            report,
            &digest(b"report"),
            false,
        )
        .map(|result| serde_json::to_value(result).unwrap())
    }

    fn run(export: &Value, report: &Value) -> Result<Value, Value> {
        check(&serde_json::to_vec(export).unwrap(), report)
    }

    #[test]
    fn exact_legacy_headers_close_even_when_rating_differs_and_credits_exceed_one_header_limit() {
        let bills = [
            invoice(
                "secret-account",
                "secret-invoice",
                "-999999999999.99",
                "-0.01",
                "-1000000000000",
            ),
            invoice("B", "other", "-999999999999.99", "-0.01", "-1000000000000"),
        ];
        let report = shadow(&bills);
        let export = register(&bills);
        let compact = serde_json::to_vec(&export).unwrap();
        let pretty = serde_json::to_vec_pretty(&export).unwrap();
        let summary = check(&compact, &report).unwrap();
        assert_eq!(summary["complete"], true);
        assert_eq!(summary["snapshot_digest"], report["snapshot_digest"]);
        assert_eq!(summary["report_digest"], digest(b"report"));
        assert_eq!(summary["register_digest"], digest(&compact));
        assert_ne!(
            check(&pretty, &report).unwrap()["register_digest"],
            summary["register_digest"]
        );
        assert!(!summary.to_string().contains("secret"));
        let cycle = &summary["periods"][0];
        assert_eq!(cycle["register_count"], 2);
        assert_eq!(cycle["shadow_count"], 2);
        assert_eq!(
            cycle["register_totals"],
            json!({"net":"-1999999999999.98","vat":"-0.02","gross":"-2000000000000.00"})
        );
        assert_eq!(cycle["shadow_totals"], cycle["register_totals"]);
    }

    #[test]
    fn swapping_tax_headers_and_invoice_ids_blocks_even_when_all_sums_and_counts_match() {
        let left = invoice("A", "A-12", "1.00", "0.19", "1.19");
        let right = invoice("B", "B-12", "1.19", "0", "1.19");
        let report = shadow(&[left.clone(), right.clone()]);
        let mut export = register(&[right, left]);
        export["invoices"][0]["account"] = json!("A");
        export["invoices"][1]["account"] = json!("B");
        let summary = run(&export, &report).unwrap();
        let cycle = &summary["periods"][0];
        assert_eq!(summary["complete"], false);
        assert_eq!(cycle["register_totals"], cycle["shadow_totals"]);
        assert_eq!(cycle["amount_mismatches"], 2);
        assert_eq!(cycle["identity_mismatches"], 2);
    }

    #[test]
    fn a_missing_zero_invoice_and_an_omitted_account_remain_visible() {
        let header = |account, id| invoice(account, id, "0", "0", "0");
        let empty =
            |account| json!({"account":account,"period":"2026-12","invoice":null,"legacy":null});
        let mut report = shadow(&[header("present", "match"), header("extra", "unexpected")]);
        let rows = report["invoices"].as_array_mut().unwrap();
        rows.push(empty("both-absent"));
        rows.push(empty("no-header"));
        let export = register(&[
            header("present", "match"),
            header("omitted-account", "missing"),
            header("no-header", "source-only"),
        ]);
        let summary = run(&export, &report).unwrap();
        let cycle = &summary["periods"][0];
        assert_eq!(cycle["register_totals"], cycle["shadow_totals"]);
        assert_eq!(cycle["register_totals"]["gross"], "0.00");
        assert_eq!(cycle["register_count"], 3);
        assert_eq!(cycle["shadow_count"], 2);
        assert_eq!(cycle["missing"], 2);
        assert_eq!(cycle["unexpected"], 1);
        assert_eq!(cycle["absent_both"], 1);
        assert_eq!(summary["complete"], false);
    }

    #[test]
    fn an_unknown_field_duplicate_scope_or_invalid_header_fails_privately() {
        let header = invoice("secret-account", "secret-invoice", "1", "0.19", "1.19");
        let report = shadow(std::slice::from_ref(&header));
        let base = register(std::slice::from_ref(&header));
        let reject = |export: &Value, code: &str| {
            let problem = run(export, &report).unwrap_err();
            assert_eq!(problem["code"], code);
            assert!(!problem.to_string().contains("secret"));
        };
        for (field, value) in [
            ("source", json!("secret-wrong")),
            ("snapshot", json!("secret-wrong")),
            ("periods", json!(["2026-11"])),
            ("periods", json!(["2026-12", "2026-12"])),
        ] {
            let mut export = base.clone();
            export[field] = value;
            reject(&export, "migration.register-scope");
        }
        for (field, value, code) in [
            (
                "extra_secret",
                json!("secret-content"),
                "migration.register-format",
            ),
            ("net", json!(1.0), "migration.register-format"),
            ("net", json!("1.000"), "migration.register-format"),
            ("net", json!("1e0"), "migration.register-format"),
            ("net", json!("1_0"), "migration.register-format"),
            (
                "net",
                json!("1000000000000.01"),
                "migration.register-format",
            ),
            ("vat", json!("0.20"), "migration.register-header"),
            ("account", json!("name secret"), "migration.register-header"),
            ("period", json!("2026-13"), "migration.register-format"),
            ("period", json!("2026-11"), "migration.register-period"),
        ] {
            let mut export = base.clone();
            export["invoices"][0][field] = value;
            reject(&export, code);
        }
        let mut extra = base.clone();
        extra["secret-data"] = json!("secret");
        reject(&extra, "migration.register-format");
        for (field, value) in [("account", "B"), ("invoice", "other")] {
            let mut duplicate = header.clone();
            duplicate[field] = json!(value);
            reject(
                &register(&[header.clone(), duplicate]),
                "migration.register-duplicate",
            );
        }
        let raw = serde_json::to_string(&base)
            .unwrap()
            .replace("\"net\":\"1\"", "\"net\":\"1\",\"net\":\"1\"");
        assert_eq!(
            check(raw.as_bytes(), &report).unwrap_err()["code"],
            "migration.register-format"
        );
    }

    #[test]
    fn refusal_locates_the_input_without_echoing_record_identifiers() {
        let report = shadow(&[]);
        let bad = check(b"{\n  \"private-field\":true\n}", &report).unwrap_err();
        assert_eq!(bad["line"], 2);
        assert!(bad["column"].as_u64().unwrap() > 0);
        assert!(!bad.to_string().contains("private-field"));
        let first = invoice("A", "private-first", "0", "0", "0");
        let second = invoice("B", "private-second", "0", "0", "0");
        for (field, value, code) in [
            ("account", "A", "migration.register-duplicate"),
            ("period", "2026-11", "migration.register-period"),
            ("gross", "1", "migration.register-header"),
        ] {
            let mut export = register(&[first.clone(), second.clone()]);
            export["invoices"][1][field] = json!(value);
            let problem = run(&export, &report).unwrap_err();
            assert_eq!(problem["code"], code);
            assert_eq!(problem["row"], 2);
            assert!(!problem.to_string().contains("private"));
        }
    }

    #[test]
    fn restricted_findings_locate_all_affected_keys_while_the_summary_hides_them() {
        let mut bills = vec![
            invoice("B", "secret-b", "1", "0", "1"),
            invoice("A", "secret-a", "1", "0", "1"),
        ];
        let report = shadow(&bills);
        bills[0] = invoice("B", "corrected-id", "2", "0", "2");
        bills[1] = invoice("C", "omitted", "1", "0", "1");
        let raw = serde_json::to_vec(&register(&bills)).unwrap();
        let result = compare(
            &raw,
            "estate",
            "secret-snapshot",
            &["2026-12".parse().unwrap()],
            &report,
            &digest(b"report"),
            true,
        )
        .unwrap();
        let detail = serde_json::to_value(result).unwrap();
        assert_eq!(detail["format"], "telco.register-findings.v1");
        assert_eq!(
            detail["findings"],
            json!([
                {"account":"A","period":"2026-12","register_invoice":null,"shadow_invoice":"secret-a","issues":["unexpected"]},
                {"account":"B","period":"2026-12","register_invoice":"corrected-id","shadow_invoice":"secret-b","issues":["identity_mismatch","amount_mismatch"]},
                {"account":"C","period":"2026-12","register_invoice":"omitted","shadow_invoice":null,"issues":["missing"]}
            ])
        );
        let summary = check(&raw, &report).unwrap();
        assert!(summary.get("findings").is_none());
        assert!(!summary.to_string().contains("secret-b"));
        assert_eq!(summary["periods"], detail["periods"]);
    }

    #[test]
    fn oversized_inputs_are_refused() {
        let report = shadow(&[]);
        assert_eq!(
            check(&vec![b' '; MAX_BYTES + 1], &report).unwrap_err()["code"],
            "migration.register-limit"
        );
        let row = invoice("A", "ID", "0", "0", "0").to_string();
        let population = std::iter::repeat_n(row.as_str(), MAX_INVOICES + 1)
            .collect::<Vec<_>>()
            .join(",");
        let bytes = register(&[])
            .to_string()
            .replace("\"invoices\":[]", &format!("\"invoices\":[{population}]"));
        assert_eq!(
            check(bytes.as_bytes(), &report).unwrap_err()["code"],
            "migration.register-limit"
        );
    }
}

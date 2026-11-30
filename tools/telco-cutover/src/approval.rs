//! A review binds every accepted variance to a digest, destination and authenticated operator.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use telco::migration::Prepared;

use crate::Failure;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    format: String,
    snapshot_digest: String,
    report_digest: String,
    register_digest: String,
    validated_at_epoch: i64,
    pub target_database: String,
    pub destination_id: String,
    pub ledger_id: String,
    pub approved_by: String,
    variances: Vec<Variance>,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Variance {
    account: String,
    period: String,
    key: String,
    reason: String,
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, Failure> {
    v[k].as_str()
        .ok_or_else(|| "Ungültiges Berichtsfeld.".into())
}

impl Approval {
    pub fn draft(
        run: &Prepared,
        register_digest: &str,
        target_database: String,
        destination_id: String,
        ledger_id: String,
        approved_by: String,
    ) -> Result<Self, Failure> {
        if [&target_database, &ledger_id, &approved_by]
            .into_iter()
            .any(|v| v.trim().is_empty() || v.len() > 200 || v.chars().any(char::is_control))
        {
            return Err("Zieldatenbank, Buch und Freigebender sind erforderlich.".into());
        }
        let mut variances = Vec::new();
        for invoice in run.report()["invoices"]
            .as_array()
            .ok_or("Vergleiche fehlen.")?
        {
            if invoice["legacy"].is_null() || invoice["residual"] != "0.00" {
                return Err("Altrechnung fehlt oder Restbetrag ungeklärt.".into());
            }
            let account = text(invoice, "account")?;
            let period = text(invoice, "period")?;
            let mut require = |key: &str| {
                variances.push(Variance {
                    account: account.to_owned(),
                    period: period.to_owned(),
                    key: key.to_owned(),
                    reason: String::new(),
                });
            };
            for line in invoice["lines"]
                .as_array()
                .ok_or("Rechnungspositionen fehlen.")?
            {
                if line["status"] == "unmapped" {
                    return Err("Vor dem Echtstart müssen alle Positionen zugeordnet sein.".into());
                }
                if line["delta"] != "0.00" || line["status"] != "matched" {
                    require(text(line, "key")?);
                }
            }
            if invoice["legacy"]["vat"] != invoice["calculated"]["vat"] {
                require("invoice/vat");
            }
        }
        Ok(Self {
            format: "telco.cutover-approval.v2".to_owned(),
            snapshot_digest: run.digest().to_owned(),
            report_digest: run.report_digest().to_owned(),
            register_digest: register_digest.to_owned(),
            validated_at_epoch: telco_service::clock::unix_seconds(),
            target_database,
            destination_id,
            ledger_id,
            approved_by,
            variances,
        })
    }

    pub fn validate(&self, run: &Prepared, register_digest: &str) -> Result<(), Failure> {
        if self.register_digest != register_digest {
            return Err("Die Freigabe gehört zu einer anderen Registerdatei.".into());
        }
        let mut expected = Self::draft(
            run,
            register_digest,
            self.target_database.clone(),
            self.destination_id.clone(),
            self.ledger_id.clone(),
            self.approved_by.clone(),
        )?;
        if self.validated_at_epoch <= 0 || self.validated_at_epoch > expected.validated_at_epoch {
            return Err("Validierungszeitpunkt liegt außerhalb des Prüfzeitraums.".into());
        }
        expected.validated_at_epoch = self.validated_at_epoch;
        for (entry, supplied) in expected.variances.iter_mut().zip(&self.variances) {
            if supplied.reason.trim().is_empty()
                || supplied.reason.chars().count() > 500
                || supplied.reason.chars().any(char::is_control)
            {
                return Err("Jede Abweichung braucht eine kurze begründete Freigabe.".into());
            }
            entry.reason.clone_from(&supplied.reason);
        }
        if &expected != self {
            return Err(
                "Freigabe passt nicht zum Paket oder zur vollständigen Liste der Abweichungen."
                    .into(),
            );
        }
        Ok(())
    }
}

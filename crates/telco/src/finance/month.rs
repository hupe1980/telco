//! Offline reconciliation of the full issued population captured by a finance preparer.
mod inventory;

use super::{
    Accounts, Import, Object, Period, Receipt,
    batches::{Batch, Register},
    differences, digest,
};
use inventory::Inventory;
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

/// Reproducible comparison of the saved register and the supplied source and target evidence.
#[derive(Debug, Serialize)]
pub struct MonthReview {
    format: &'static str,
    outcome: Outcome,
    month: String,
    journal: String,
    adviser: String,
    client: String,
    register_sha256: String,
    registered: usize,
    compared: usize,
    matched: usize,
    items: Vec<Item>,
}

impl MonthReview {
    /// A complete match exits successfully. A valid review requiring action exits with one.
    pub fn exit_code(&self) -> u8 {
        u8::from(!matches!(self.outcome, Outcome::ReadyForReview))
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    ReadyForReview,
    Blocked,
    EmptyNeedsReview,
}

#[derive(Debug, Serialize)]
struct Item {
    id: Uuid,
    flags: Vec<Flag>,
    receipt_sha256: Option<String>,
    import_sha256: Option<String>,
    profile_sha256: Option<String>,
    differing_accounts: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Flag {
    MissingReceipt,
    MissingImport,
    ExtraReceipt,
    ExtraImport,
    TurnoverDifference,
}

fn input_error(_: &'static str) -> Value {
    json!({"code":"finance.month-input","message":"Monatsregister und unveränderten Belegordner mit regulären Dateien innerhalb der Größenlimits angeben."})
}

fn identify_file(mut refusal: Value, id: Uuid, side: &'static str) -> Value {
    refusal["batch_id"] = json!(id);
    refusal["input"] = json!(side);
    refusal
}

fn check_identity(filename_id: Uuid, body_id: Uuid) -> Result<(), Value> {
    if filename_id == body_id {
        Ok(())
    } else {
        Err(
            json!({"code":"finance.batch-id","message":"Stapelkennung in Beleg und Dateinamen muss übereinstimmen."}),
        )
    }
}

fn check_scope(
    register: &Register,
    month: Period,
    adviser: &str,
    client: &str,
    journal: Option<&str>,
) -> Result<(), Value> {
    if register.month == month.to_string()
        && register.adviser == adviser
        && register.client == client
        && journal.is_none_or(|name| name == register.journal)
    {
        Ok(())
    } else {
        Err(
            json!({"code":"finance.scope","message":"Buchungsmonat, Journal, Beraternummer und Mandant aller Belege mit dem Monatsregister abgleichen."}),
        )
    }
}

impl Item {
    fn read(
        inventory: &Inventory,
        register: &Register,
        id: Uuid,
        batch: Option<&Batch>,
    ) -> Result<Self, Value> {
        let mut item = Self {
            id,
            flags: Vec::new(),
            receipt_sha256: None,
            import_sha256: None,
            profile_sha256: None,
            differing_accounts: None,
        };
        let received = item
            .read_receipt(inventory, register, batch)
            .map_err(|refusal| identify_file(refusal, id, "receipt"))?;
        let imported = item
            .read_import(inventory, register)
            .map_err(|refusal| identify_file(refusal, id, "import"))?;
        item.assess(batch.is_some(), received, imported);
        Ok(item)
    }

    fn read_receipt(
        &mut self,
        inventory: &Inventory,
        register: &Register,
        batch: Option<&Batch>,
    ) -> Result<Option<Accounts>, Value> {
        let Some(bytes) = inventory.receipt(self.id).map_err(input_error)? else {
            return Ok(None);
        };
        let receipt = Receipt::parse(&bytes)?;
        check_identity(self.id, receipt.id)?;
        check_scope(
            register,
            receipt.month,
            &receipt.adviser,
            &receipt.client,
            Some(&receipt.journal),
        )?;
        if batch.is_some_and(|issue| !receipt.matches_issue(issue)) {
            return Err(
                json!({"code":"finance.batch-metadata","message":"Stapelübersicht und Originalquittung stimmen nicht überein. Originale erneut abrufen."}),
            );
        }
        self.receipt_sha256 = Some(digest(&bytes));
        self.profile_sha256 = Some(receipt.profile_sha256);
        Ok(Some(receipt.controls))
    }

    fn read_import(
        &mut self,
        inventory: &Inventory,
        register: &Register,
    ) -> Result<Option<Accounts>, Value> {
        let Some(bytes) = inventory.import(self.id).map_err(input_error)? else {
            return Ok(None);
        };
        let target = Import::parse(&bytes)?;
        check_identity(self.id, target.batch_id)?;
        check_scope(
            register,
            target.month,
            &target.adviser,
            &target.client,
            None,
        )?;
        self.import_sha256 = Some(digest(&bytes));
        Ok(Some(target.into_accounts()?))
    }

    fn assess(&mut self, registered: bool, received: Option<Accounts>, imported: Option<Accounts>) {
        if !registered {
            if received.is_some() {
                self.flags.push(Flag::ExtraReceipt);
            }
            if imported.is_some() {
                self.flags.push(Flag::ExtraImport);
            }
            return;
        }
        if received.is_none() {
            self.flags.push(Flag::MissingReceipt);
        }
        if imported.is_none() {
            self.flags.push(Flag::MissingImport);
        }
        if let (Some(received), Some(imported)) = (received, imported) {
            let count = differences(received, imported).len();
            self.differing_accounts = Some(count);
            if count != 0 {
                self.flags.push(Flag::TurnoverDifference);
            }
        }
    }
}

/// Review one captured register with its original receipts and independent target movements.
/// Invalid inputs refuse the entire review. Financial discrepancies remain visible per issue.
pub fn review_month(register: &Path, evidence_dir: &Path) -> Result<MonthReview, Value> {
    let inventory = Inventory::capture(register, evidence_dir).map_err(input_error)?;
    let bytes = inventory.register().map_err(input_error)?;
    let register_sha256 = digest(&bytes);
    let register = Register::parse(&bytes)?;
    drop(bytes);
    let mut extra = inventory.ids();
    let mut items = Vec::with_capacity(register.batches.len());
    for Object(batch) in &register.batches {
        extra.remove(&batch.id);
        items.push(Item::read(&inventory, &register, batch.id, Some(batch))?);
    }
    for id in extra {
        items.push(Item::read(&inventory, &register, id, None)?);
    }
    inventory.verify().map_err(input_error)?;

    let outcome = if items.is_empty() {
        Outcome::EmptyNeedsReview
    } else if items.iter().all(|item| item.flags.is_empty()) {
        Outcome::ReadyForReview
    } else {
        Outcome::Blocked
    };
    Ok(MonthReview {
        format: "telco.datev-month-review.v1",
        outcome,
        month: register.month,
        journal: register.journal,
        adviser: register.adviser,
        client: register.client,
        register_sha256,
        registered: register.batches.len(),
        compared: items
            .iter()
            .filter(|item| item.differing_accounts.is_some())
            .count(),
        matched: items
            .iter()
            .filter(|item| item.differing_accounts == Some(0))
            .count(),
        items,
    })
}

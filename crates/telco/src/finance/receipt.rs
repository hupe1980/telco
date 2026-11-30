use super::{Accounts, Object, Turnover, batches::Batch, digest, number, parse};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Value, json};
use std::{collections::btree_map::Entry, fmt};
use telco_core::Period;
use uuid::Uuid;

// The four issue-only fields are absent from accountingd's canonical preview digest.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    #[serde(skip_serializing)]
    pub(super) id: Uuid,
    #[serde(skip_serializing)]
    issuer: String,
    #[serde(skip_serializing)]
    issued_on: String,
    #[serde(skip_serializing)]
    preview_digest: String,
    pub(super) month: Period,
    pub(super) journal: String,
    pub(super) adviser: String,
    pub(super) client: String,
    profile_revision: String,
    pub(super) profile_sha256: String,
    journal_bound: u64,
    journal_root: String,
    entries: u64,
    rows: u64,
    #[serde(deserialize_with = "unique_accounts")]
    pub(super) controls: Accounts,
    files: Vec<Object<BookingFile>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BookingFile {
    part: usize,
    first_entry: String,
    last_entry: String,
    rows: u64,
    entries: u64,
    bytes: u64,
    sha256: String,
}

fn unique_accounts<'de, D: Deserializer<'de>>(de: D) -> Result<Accounts, D::Error> {
    struct AccountMap;
    impl<'de> de::Visitor<'de> for AccountMap {
        type Value = Accounts;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("eindeutige Kontonummern")
        }
        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Accounts, M::Error> {
            let mut result = Accounts::new();
            while let Some((key, Object(turnover))) =
                map.next_entry::<String, Object<Turnover>>()?
            {
                match result.entry(key) {
                    Entry::Vacant(slot) => {
                        slot.insert(turnover);
                    }
                    Entry::Occupied(_) => return Err(de::Error::custom("doppeltes Konto")),
                }
            }
            Ok(result)
        }
    }
    de.deserialize_map(AccountMap)
}

fn sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Receipt {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, Value> {
        let receipt: Self = parse(bytes, "receipt")?;
        receipt.validate()?;
        Ok(receipt)
    }

    pub(super) fn matches_issue(&self, batch: &Batch) -> bool {
        self.issued_on == batch.issued_on
            && self.profile_revision == batch.profile_revision
            && self.entries == batch.entries
            && self.rows == batch.rows
            && self.files.len() as u64 == batch.parts
    }

    fn validate(&self) -> Result<(), Value> {
        let invalid = || json!({"code":"finance.receipt","message":"Eine vollständige ausgestellte Buchungsquittung von accountingd angeben."});
        if !number(&self.adviser, 4, 7)
            || self.adviser == "1000"
            || !number(&self.client, 1, 5)
            || !(2000..=2099).contains(&self.month.year())
            || self.journal.is_empty()
            || self.issuer.is_empty()
            || telco_core::period::parse_date(&self.issued_on).is_err()
            || self.profile_revision.is_empty()
            || self.profile_revision.len() > 64
            || !self
                .profile_revision
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || self.journal_bound == 0
            || !sha256(&self.journal_root)
            || !sha256(&self.profile_sha256)
            || !sha256(&self.preview_digest)
        {
            return Err(invalid());
        }
        if !self.valid_parts() || !self.balanced_controls() {
            return Err(invalid());
        }
        let mut preview = serde_json::to_value(self).map_err(|_| invalid())?;
        preview.sort_all_objects();
        if digest(&serde_json::to_vec(&preview).map_err(|_| invalid())?) != self.preview_digest {
            return Err(
                json!({"code":"finance.receipt-digest","message":"Prüfsumme der Buchungsquittung stimmt nicht. Originalquittung erneut abrufen."}),
            );
        }
        Ok(())
    }

    fn valid_parts(&self) -> bool {
        let totals = self.files.iter().enumerate().try_fold(
            (0_u64, 0_u64),
            |(rows, entries), (index, Object(part))| {
                if part.part != index + 1
                    || part.bytes == 0
                    || !sha256(&part.sha256)
                    || !(1..=99_999).contains(&part.rows)
                    || !(1..=part.rows).contains(&part.entries)
                    || Uuid::parse_str(&part.first_entry).is_err()
                    || Uuid::parse_str(&part.last_entry).is_err()
                {
                    return None;
                }
                Some((
                    rows.checked_add(part.rows)?,
                    entries.checked_add(part.entries)?,
                ))
            },
        );
        !self.files.is_empty() && totals == Some((self.rows, self.entries))
    }

    fn balanced_controls(&self) -> bool {
        let totals =
            self.controls
                .iter()
                .try_fold((0_i128, 0_i128), |(dr, cr), (account, turnover)| {
                    let (debit, credit) = turnover.amounts()?;
                    if !number(account, 1, 9)
                        || debit < 0
                        || credit < 0
                        || (debit == 0 && credit == 0)
                    {
                        return None;
                    }
                    Some((dr.checked_add(debit)?, cr.checked_add(credit)?))
                });
        totals.is_some_and(|(debit, credit)| debit > 0 && debit == credit)
    }
}

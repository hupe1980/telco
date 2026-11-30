//! Admission of individual booked EUR transfers for the operator's receiving account.
use roxmltree::Node;
use rust_decimal::Decimal;
use telco_service::problem::Problem;
use time::Date;

pub struct Credit {
    pub bank_ref: String,
    pub amount: Decimal,
    pub day: Date,
    pub rf: Option<String>,
}

fn invalid() -> Problem {
    Problem::invalid(
        "bank.invalid",
        "Bankdatei oder Buchungsdaten ungültig. Erwartet werden einzelne EUR-Gutschriften mit Bankreferenz und Buchungstag.",
    )
}

fn children<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

fn at<'a, 'i>(mut node: Node<'a, 'i>, path: &[&'static str]) -> Option<Node<'a, 'i>> {
    for name in path {
        let mut matches = children(node, name);
        node = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
    }
    Some(node)
}

fn creditor_reference(node: Node<'_, '_>) -> Option<String> {
    let info = at(
        node,
        &["NtryDtls", "TxDtls", "RmtInf", "Strd", "CdtrRefInf"],
    )?;
    if children(info, "Tp").next().is_some()
        && at(info, &["Tp", "CdOrPrtry", "Cd"]).and_then(|n| n.text()) != Some("SCOR")
    {
        return None;
    }
    at(info, &["Ref"])?
        .text()?
        .parse::<sepa::RfReference>()
        .ok()
        .map(|reference| reference.as_str().to_owned())
}

pub fn read(xml: &str, iban: &str) -> Result<(Vec<Credit>, usize), Problem> {
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let root = doc.root_element();
    let ns = root.tag_name().namespace();
    if !root.has_tag_name((ns.unwrap_or(""), "Document"))
        || root
            .descendants()
            .any(|n| n.is_element() && n.tag_name().namespace() != ns)
    {
        return Err(invalid());
    }
    let (body, group, entries): (_, _, Vec<Vec<sepa::CashEntry>>) = match ns {
        Some("urn:iso:std:iso:20022:tech:xsd:camt.053.001.08") => (
            "BkToCstmrStmt",
            "Stmt",
            sepa::parse_camt053(xml)
                .map_err(|_| invalid())?
                .statements
                .into_iter()
                .map(|s| s.entries)
                .collect(),
        ),
        Some("urn:iso:std:iso:20022:tech:xsd:camt.054.001.08") => (
            "BkToCstmrDbtCdtNtfctn",
            "Ntfctn",
            sepa::parse_camt054(xml)
                .map_err(|_| invalid())?
                .notifications
                .into_iter()
                .map(|s| s.entries)
                .collect(),
        ),
        _ => return Err(invalid()),
    };
    let groups: Vec<_> = children(at(root, &[body]).ok_or_else(invalid)?, group).collect();
    if groups.is_empty() || groups.len() != entries.len() {
        return Err(invalid());
    }
    let mut credits = Vec::new();
    let mut skipped = 0;
    for (group, entries) in groups.into_iter().zip(entries) {
        if at(group, &["Acct", "Id", "IBAN"]).and_then(|n| n.text()) != Some(iban) {
            return Err(Problem::invalid(
                "bank.account",
                "Das Empfängerkonto stimmt nicht mit dem Betreiberkonto überein.",
            ));
        }
        let nodes: Vec<_> = children(group, "Ntry").collect();
        if nodes.len() != entries.len() {
            return Err(invalid());
        }
        for (node, entry) in nodes.into_iter().zip(entries) {
            if entry.status != sepa::camt::EntryStatus::Booked {
                skipped += 1;
                continue;
            }
            let amount = entry.signed_ct().ok_or_else(invalid)?;
            if amount <= 0
                || entry.is_return()
                || children(node, "RvslInd")
                    .any(|n| n.text() != Some("false") && n.text() != Some("0"))
            {
                skipped += 1;
                continue;
            }
            if !entry.amount.is_currency(Some("EUR"))
                || !entry.details_reconcile()
                || entry.batch_booked
                || entry.details.len() > 1
            {
                return Err(invalid());
            }
            let bank_ref = at(node, &["AcctSvcrRef"])
                .and_then(|n| n.text())
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty() && s.len() <= 140 && !matches!(*s, "NOTPROVIDED" | "NONREF")
                })
                .ok_or_else(invalid)?
                .to_owned();
            let day = entry
                .booking_date()
                .and_then(|d| telco_core::period::parse_date(&d.to_string()).ok())
                .ok_or_else(invalid)?;
            if day.year() < 2000 {
                return Err(invalid());
            }
            let rf = creditor_reference(node);
            credits.push(Credit {
                bank_ref,
                amount: Decimal::new(amount, 2),
                day,
                rf,
            });
        }
    }
    Ok((credits, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    const FILE: &str = include_str!("../../../samples/bank/payment-camt054.xml");
    const IBAN: &str = "DE02120300000000202051";

    #[test]
    fn bank_records_preserve_direction_status_currency_and_reference_semantics() {
        assert!(read(FILE, "wrong-account").is_err());
        for xml in [
            FILE.replace("EUR", "USD"),
            FILE.replace("<TxDtls>", "<TxDtls><Amt Ccy=\"EUR\">19.00</Amt>"),
        ] {
            assert!(read(&xml, IBAN).is_err());
        }
        for xml in [
            FILE.replace("BOOK", "PDNG"),
            FILE.replace("CRDT", "DBIT"),
            FILE.replace("<Sts>", "<RvslInd>true</RvslInd><Sts>"),
        ] {
            let (rows, skipped) = read(&xml, IBAN).unwrap();
            assert!(rows.is_empty());
            assert_eq!(skipped, 1);
        }
        assert!(
            read(&FILE.replace("SCOR", "CINV"), IBAN).unwrap().0[0]
                .rf
                .is_none()
        );
    }
}

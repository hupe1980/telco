//! Lines handed over outside a month's bill: use the prepaid balance has paid, a reviewed
//! credit and a statutory compensation.

use rust_decimal::Decimal;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use telco_core::Prices;
use telco_core::bill::LineKind;
use telco_core::money::{minor_units, round_line, vat_on_net};
use telco_core::period::Period;
use telco_service::compensation::{CompensationAward, CompensationReceipt};
use telco_service::problem::Problem;
use time::Date;
use uuid::Uuid;

use super::{
    BALANCE_KEY, CHARGE, Charge, Handover, Kind, Line, SECTION, Sections, all_lines, balance,
    event, holder, overflow, stage, taxed,
};

/// Lines of one contract that go out together.
struct Alone<'a> {
    source: &'a str,
    account: Uuid,
    kind: Kind,
    reference: &'a str,
    product: &'a str,
    /// Why the lines are outside the scope of VAT, if they are.
    untaxed: Option<&'a str>,
    /// SHA-256 of what they were decided on.
    evidence: &'a str,
    lines: Vec<Line>,
}

/// Queues the lines, with the contract's texts if no earlier handover stated them. The
/// caller holds the account's lock.
async fn queue(conn: &mut PgConnection, a: Alone<'_>, today: Date) -> Result<(), Problem> {
    let Some(first) = a.lines.first() else {
        return Ok(());
    };
    holder::state(conn, today, Some(a.account)).await?;
    let sections = Sections::load(conn, a.account).await?;
    let (contract, key, section) = if a.kind == Kind::Prepaid {
        let section = sections.of_balance(a.account);
        (balance(a.account), BALANCE_KEY.to_owned(), section)
    } else {
        let at = sections.at(&first.subscription)?;
        let section = sections.document(at, today, &[]);
        (sections.contract(at), Sections::key(at), section)
    };
    // A month's section says more than this one could; never replace it.
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM handoffs WHERE billing_account_id = $1 AND batch @> $2)",
    )
    .bind(a.account)
    .bind(json!([{"dataschema": SECTION.1, "subject": contract}]))
    .fetch_one(&mut *conn)
    .await?;
    let mut batch = Vec::new();
    if !known {
        batch.push(event(
            a.source,
            SECTION,
            &format!("{}/section/{key}", a.reference),
            &contract,
            &contract,
            today,
            &section,
        )?);
    }
    for line in &a.lines {
        batch.push(event(
            a.source,
            CHARGE,
            &line.reference,
            &line.reference,
            &contract,
            today,
            &Charge {
                line,
                account: a.account,
                contract: &contract,
                section: &key,
                product: a.product,
                untaxed: a.untaxed,
                evidence: a.evidence,
            }
            .document(),
        )?);
    }
    let sum = a.lines.iter().map(|l| l.amount).sum();
    let (net, vat) = taxed(first.prices, sum, first.rate).ok_or_else(overflow)?;
    let handover = Handover {
        batch,
        net,
        vat,
        gross: net + vat,
        lines: a.lines,
    };
    stage(conn, a.account, a.kind, a.reference, None, &handover, today).await?;
    Ok(())
}

/// Hands over an approved statutory compensation: a credit outside the scope of VAT.
pub(crate) async fn compensation(
    pool: &PgPool,
    source: &str,
    award: &CompensationAward,
    label: &str,
    today: Date,
) -> Result<(), Problem> {
    let mut tx = telco_service::provenance::begin(pool).await?;
    lock(&mut tx, award.account).await?;
    let reference = format!("entschaedigung/{}", award.id);
    let line = Line {
        reference: reference.clone(),
        corrects: None,
        subscription: award.subscription.to_string(),
        kind: LineKind::Correction,
        key: "entschaedigung".to_owned(),
        label: label.to_owned(),
        from: award.approved_on,
        to: award.approved_on,
        rate: Decimal::ZERO,
        prices: Prices::Net,
        amount: -award.amount,
    };
    queue(
        &mut tx,
        Alone {
            source,
            account: award.account,
            kind: Kind::Compensation,
            reference: &reference,
            product: "entschaedigung",
            untaxed: Some("Nicht steuerbar: gesetzliche Entschädigung"),
            evidence: &crate::billing::sha256_hex(&json!(award)),
            lines: vec![line],
        },
        today,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The receipt of the compensation of case `id` once it was accepted.
pub(crate) async fn receipt(pool: &PgPool, id: Uuid) -> Result<CompensationReceipt, Problem> {
    let (account, net, reference, accepted_on): (Uuid, Decimal, String, Date) = sqlx::query_as(
        "SELECT billing_account_id, net, reference, accepted_on FROM handoffs
         WHERE reference = $1 AND state = 'accepted'",
    )
    .bind(format!("entschaedigung/{id}"))
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| Problem::not_found("Entschädigung"))?;
    Ok(CompensationReceipt {
        id,
        account,
        amount: -net,
        reference,
        accepted_on,
    })
}

/// The lock of everything that hands lines of one account over.
pub(crate) async fn lock(conn: &mut PgConnection, account: Uuid) -> Result<(), Problem> {
    sqlx::query("SELECT FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(account)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| Problem::not_found("Abrechnungskonto"))?;
    Ok(())
}

/// A handed-over line that can still be credited.
pub(crate) struct Creditable {
    /// The line at the start of its corrections.
    root: Line,
    /// What is left of it, as telco prices it.
    amount: Decimal,
}

impl Creditable {
    /// What is left of it with VAT, in cents.
    pub(crate) fn cents(&self) -> Option<i64> {
        minor_units(match self.root.prices {
            Prices::Gross => self.amount,
            Prices::Net => with_vat(self.amount, self.root.rate)?,
        })
    }

    /// The credit worth `gross` with VAT, as the line states its price. A net price may not
    /// reach it to the cent; then it is the next above: a customer never gets less than was
    /// promised.
    fn credit(&self, gross: Decimal) -> Option<Decimal> {
        if self.root.prices == Prices::Gross {
            return Some(gross);
        }
        let divisor = Decimal::ONE + self.root.rate / Decimal::ONE_HUNDRED;
        let mut net = round_line(gross.checked_div(divisor)?);
        if with_vat(net, self.root.rate)? < gross {
            net += Decimal::new(1, 2);
        }
        Some(net.min(self.amount))
    }
}

fn with_vat(net: Decimal, rate: Decimal) -> Option<Decimal> {
    net.checked_add(vat_on_net(net, rate)?)
}

/// What is left of position `line` (from zero) of a closed month, or `None` when nothing
/// is owed for it.
pub(crate) async fn creditable(
    conn: &mut PgConnection,
    account: Uuid,
    bill: Uuid,
    line: i32,
) -> Result<Option<Creditable>, Problem> {
    let sealed: Option<String> =
        sqlx::query_scalar("SELECT number FROM bills WHERE id = $1 AND billing_account_id = $2")
            .bind(bill)
            .bind(account)
            .fetch_optional(&mut *conn)
            .await?;
    let number = sealed.ok_or_else(|| Problem::not_found("Rechnungsposition"))?;
    let lines = all_lines(conn, account).await?;
    let reference = format!("{number}/{:02}", i64::from(line) + 1);
    let Some((_, named)) = lines.iter().find(|(_, l)| l.reference == reference) else {
        return Ok(None);
    };
    let root = named.corrects.as_ref().unwrap_or(&named.reference);
    let Some((_, first)) = lines.iter().find(|(_, l)| l.reference == *root) else {
        return Ok(None);
    };
    let left = Creditable {
        root: first.clone(),
        amount: lines
            .iter()
            .map(|(_, l)| l)
            .filter(|l| l.reference == *root || l.corrects.as_ref() == Some(root))
            .map(|l| l.amount)
            .sum(),
    };
    Ok((left.amount > Decimal::ZERO).then_some(left))
}

/// A credit somebody has approved.
pub(crate) struct Credit<'a> {
    /// The proposal.
    pub id: Uuid,
    pub account: Uuid,
    /// With VAT.
    pub cents: i64,
    /// SHA-256 of what it was decided on.
    pub evidence: &'a str,
}

/// Queues an approved credit on what is left of a line. Returns its reference.
pub(crate) async fn credit(
    conn: &mut PgConnection,
    source: &str,
    c: &Credit<'_>,
    on: &Creditable,
    today: Date,
) -> Result<String, Problem> {
    let amount = if on.cents() == Some(c.cents) {
        on.amount
    } else {
        on.credit(Decimal::new(c.cents, 2)).ok_or_else(overflow)?
    };
    let reference = format!("gutschrift/{}", c.id);
    let line = Line {
        reference: reference.clone(),
        corrects: Some(on.root.reference.clone()),
        kind: LineKind::Correction,
        label: format!("Gutschrift: {}", on.root.label),
        amount: -amount,
        ..on.root.clone()
    };
    queue(
        conn,
        Alone {
            source,
            account: c.account,
            kind: Kind::Credit,
            reference: &reference,
            product: "gutschrift",
            untaxed: None,
            evidence: c.evidence,
            lines: vec![line],
        },
        today,
    )
    .await?;
    Ok(reference)
}

/// What the prepaid balance paid for a month, in all.
pub(crate) struct Paid {
    pub account: Uuid,
    pub month: Period,
    pub cents: i64,
    /// The subscription whose contract carries the line.
    pub subscription: Uuid,
    /// The VAT rate in percent.
    pub rate: Decimal,
}

/// Queues the difference to what was handed over for the month before. A decrease corrects
/// the latest lines first.
pub(crate) async fn prepaid(
    conn: &mut PgConnection,
    source: &str,
    paid: &Paid,
    today: Date,
) -> Result<(), Problem> {
    let prior: Vec<Line> = all_lines(conn, paid.account)
        .await?
        .into_iter()
        .filter(|(kind, l)| *kind == Kind::Prepaid && l.from == paid.month.first_day())
        .map(|(_, l)| l)
        .collect();
    let mut amount = Decimal::new(paid.cents, 2) - prior.iter().map(|l| l.amount).sum::<Decimal>();
    if amount.is_zero() {
        return Ok(());
    }
    let turn = 1 + prior
        .iter()
        .filter_map(|l| l.reference.split('/').nth(3)?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    let reference = format!("guthaben/{}/{}/{turn}", paid.account, paid.month);
    let month = paid.month.german();
    let line = |reference, corrects, label, amount| Line {
        reference,
        corrects,
        subscription: paid.subscription.to_string(),
        kind: LineKind::Usage,
        key: "guthaben".to_owned(),
        label,
        from: paid.month.first_day(),
        to: paid.month.last_day(),
        rate: paid.rate,
        prices: Prices::Gross,
        amount,
    };
    let mut lines = Vec::new();
    if amount > Decimal::ZERO {
        let label = format!("Prepaid-Verbrauch {month}");
        lines.push(line(reference.clone(), None, label, amount));
    } else {
        let roots = prior.iter().rev().filter(|l| l.corrects.is_none());
        for (i, root) in roots.enumerate() {
            let left: Decimal = prior
                .iter()
                .filter(|l| {
                    l.reference == root.reference || l.corrects.as_ref() == Some(&root.reference)
                })
                .map(|l| l.amount)
                .sum();
            let part = amount.max(-left);
            if part.is_zero() {
                continue;
            }
            amount -= part;
            lines.push(line(
                format!("{reference}/{}", i + 1),
                Some(root.reference.clone()),
                format!("Korrektur: Prepaid-Verbrauch {month}"),
                part,
            ));
        }
    }
    let evidence = crate::billing::sha256_hex(&json!({
        "account": paid.account, "month": paid.month, "cents": paid.cents,
    }));
    queue(
        conn,
        Alone {
            source,
            account: paid.account,
            kind: Kind::Prepaid,
            reference: &reference,
            product: "guthaben",
            untaxed: None,
            evidence: &evidence,
            lines,
        },
        today,
    )
    .await
}

/// Queues the payment reference a new balance is topped up under. The caller's transaction
/// also records that the balance exists.
pub(crate) async fn reference(
    conn: &mut PgConnection,
    account: Uuid,
    rf: &str,
    today: Date,
) -> Result<(), Problem> {
    lock(conn, account).await?;
    holder::state(conn, today, Some(account)).await?;
    let nothing = Handover {
        lines: Vec::new(),
        batch: vec![json!({"rf": rf})],
        net: Decimal::ZERO,
        vat: Decimal::ZERO,
        gross: Decimal::ZERO,
    };
    let name = format!("aufladung/{account}");
    stage(conn, account, Kind::Reference, &name, None, &nothing, today).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn left(amount: i64, prices: Prices) -> Creditable {
        let amount = Decimal::new(amount, 2);
        Creditable {
            root: Line {
                reference: "UE-2026-000001/01".into(),
                corrects: None,
                subscription: String::new(),
                kind: LineKind::Advance,
                key: String::new(),
                label: String::new(),
                from: date!(2026 - 11 - 01),
                to: date!(2026 - 11 - 30),
                rate: Decimal::from(19),
                prices,
                amount,
            },
            amount,
        }
    }

    #[test]
    fn a_credit_is_never_less_than_promised_and_never_more_than_is_left() {
        let consumer = left(3999, Prices::Gross);
        assert_eq!(consumer.cents(), Some(3999));
        let business = left(3361, Prices::Net);
        assert_eq!(business.cents(), Some(4000));
        for cents in 1..3999 {
            let gross = Decimal::new(cents, 2);
            assert_eq!(consumer.credit(gross), Some(gross), "to the cent");
            let given = with_vat(business.credit(gross).unwrap(), Decimal::from(19)).unwrap();
            assert!(
                given >= gross && given - gross <= Decimal::new(1, 2),
                "{cents}"
            );
        }
    }

    #[test]
    fn a_consumer_pays_the_price_in_the_contract() {
        let price = Decimal::new(3999, 2);
        let (net, vat) = taxed(Prices::Gross, price, Decimal::from(19)).unwrap();
        assert_eq!((net, vat), (Decimal::new(3361, 2), Decimal::new(638, 2)));
        let business = taxed(Prices::Net, price, Decimal::from(19)).unwrap();
        assert_eq!(business, (price, Decimal::new(760, 2)));
    }
}

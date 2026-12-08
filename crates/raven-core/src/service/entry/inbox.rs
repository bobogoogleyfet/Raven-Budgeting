//! The checkout-line path and the inbox it feeds: a total filed as
//! Uncategorized now, divided into categories later.

use chrono::NaiveDate;

use crate::db::Db;
use crate::domain::reconcile::Amounts;
use crate::domain::splits::{SplitDraft, plan_splits};
use crate::error::{CoreError, Result};
use crate::ids::TxnId;
use crate::money::Money;
use crate::repo::transactions::{self, DetailLevel, NewTransaction, SplitRecord, Txn, TxnFilter};
use crate::repo::{categories, merchants};

use super::save::split_records;

/// The checkout-line path: a total, and nothing else.
///
/// Files the whole amount under Uncategorized and flags it for review, so the
/// decision happens later from the inbox instead of in front of a queue.
///
/// Tax is **zero and not estimated**. That looks odd next to a rate-bearing
/// location, and it is deliberate: nothing here claimed a tax figure, so
/// flagging one as an estimate would be inventing a claim in order to label it
/// uncertain. The whole amount is the subtotal until someone says otherwise.
///
/// This must not fail for lack of a category, which is why Uncategorized is a
/// system category that cannot be deleted or archived.
pub fn quick_add(
    db: &Db,
    txn_date: NaiveDate,
    total: Money,
    merchant: Option<&str>,
    now: &str,
) -> Result<TxnId> {
    let uncategorized = categories::uncategorized(db)?;
    // A blank name is treated as absent rather than as an error: this path
    // exists to be impossible to fail.
    let merchant = match merchant.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => Some(merchants::get_or_create(db, name)?),
        None => None,
    };

    let new = NewTransaction {
        id: None,
        txn_date,
        merchant_id: merchant.as_ref().map(|m| m.id),
        location_id: None,
        amounts: Amounts {
            subtotal: total,
            tax: Money::ZERO,
            total,
            tax_is_estimated: false,
        },
        tax_rate_ppm: None,
        detail_level: DetailLevel::Grouped,
        needs_review: true,
        notes: None,
        splits: vec![SplitRecord {
            id: None,
            uuid: None,
            category_id: uncategorized.id,
            subtotal: total,
            tax: Money::ZERO,
            amount: total,
            sort_order: 0,
            notes: None,
            line_items: Vec::new(),
        }],
    };

    let id = transactions::save(db, &new)?;
    if let Some(merchant) = merchant {
        merchants::touch(db, merchant.id, now)?;
    }
    Ok(id)
}

/// The needs-categorizing inbox, newest first.
pub fn needs_categorizing(db: &Db, limit: Option<usize>) -> Result<Vec<Txn>> {
    transactions::list(db, &TxnFilter::needs_review(limit))
}

/// Assign categories to an existing transaction and clear its review flag.
///
/// The amounts are the ones already stored, `tax_is_estimated` included: this
/// re-divides money that has already been recorded, and re-deriving the tax
/// from a rate here would silently overwrite a figure the user may have typed
/// off the receipt.
pub fn categorize(db: &Db, id: TxnId, splits: &[SplitDraft]) -> Result<()> {
    let txn = transactions::get(db, id)?;
    let amounts = txn.amounts();
    let plan = plan_splits(&amounts, splits)?;

    if !plan.unassigned.is_zero() {
        return Err(CoreError::Invalid(format!(
            "{} of {} is unassigned; add a split or make one of them `remainder`",
            plan.unassigned.to_display_string(),
            amounts.total.to_display_string()
        )));
    }
    if plan.rows.is_empty() {
        return Err(CoreError::Invalid(
            "no splits were given, so the money would belong to no category".to_string(),
        ));
    }
    for (index, row) in plan.rows.iter().enumerate() {
        if row.category_id.is_none() {
            return Err(CoreError::Invalid(format!(
                "split {} has no category",
                index + 1
            )));
        }
    }

    let new = NewTransaction {
        id: Some(txn.id),
        txn_date: txn.txn_date,
        merchant_id: txn.merchant_id,
        location_id: txn.location_id,
        amounts,
        tax_rate_ppm: txn.tax_rate_ppm,
        detail_level: txn.detail_level,
        // The point of the exercise: this is how the inbox empties.
        needs_review: false,
        notes: txn.notes.clone(),
        splits: split_records(&plan, splits)?,
    };
    transactions::save(db, &new)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::splits::SplitAmount;
    use crate::repo::locations;
    use crate::service::entry::test_support::{NOW, date, m, seeded, split_for};

    #[test]
    fn quick_add_never_needs_a_category_and_lands_in_the_inbox() {
        let db = seeded();
        let id = quick_add(&db, date("2026-08-12"), m(1240), Some("Corner Store"), NOW).unwrap();

        let saved = transactions::get(&db, id).unwrap();
        assert!(saved.needs_review);
        assert_eq!(saved.total, m(1240));
        assert_eq!(saved.subtotal, m(1240));
        assert_eq!(saved.tax, Money::ZERO);
        assert!(
            !saved.tax_is_estimated,
            "no tax was claimed, so nothing was estimated"
        );
        assert_eq!(saved.tax_rate_ppm, None);
        assert_eq!(saved.splits.len(), 1);
        assert_eq!(saved.splits[0].category_name, "Uncategorized");

        let inbox = needs_categorizing(&db, None).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].id, id);

        // Even with a rate-bearing home location and no merchant at all.
        let home = locations::home(&db).unwrap().unwrap();
        locations::set_rate(&db, home.id, 83_750).unwrap();
        let bare = quick_add(&db, date("2026-08-12"), m(500), None, NOW).unwrap();
        assert_eq!(transactions::get(&db, bare).unwrap().tax, Money::ZERO);
    }

    #[test]
    fn categorize_empties_the_inbox_without_touching_the_amounts() {
        let db = seeded();
        let id = quick_add(&db, date("2026-08-12"), m(1240), None, NOW).unwrap();
        let before = transactions::get(&db, id).unwrap();

        categorize(
            &db,
            id,
            &[
                split_for(&db, "Groceries", SplitAmount::Fixed(m(1000))),
                split_for(&db, "Household", SplitAmount::Remainder),
            ],
        )
        .unwrap();

        let after = transactions::get(&db, id).unwrap();
        assert!(!after.needs_review);
        assert_eq!(after.total, before.total);
        assert_eq!(after.tax, before.tax);
        assert_eq!(after.tax_is_estimated, before.tax_is_estimated);
        assert_eq!(after.uuid, before.uuid);
        assert_eq!(after.splits.len(), 2);
        assert_eq!(after.splits[0].amount, m(1000));
        assert_eq!(after.splits[1].amount, m(240));
        assert!(needs_categorizing(&db, None).unwrap().is_empty());
    }

    #[test]
    fn categorize_refuses_a_partial_assignment() {
        let db = seeded();
        let id = quick_add(&db, date("2026-08-12"), m(1240), None, NOW).unwrap();
        let err = categorize(
            &db,
            id,
            &[split_for(&db, "Groceries", SplitAmount::Fixed(m(1000)))],
        )
        .unwrap_err();
        assert!(err.to_string().contains("$2.40"), "{err}");
        assert!(transactions::get(&db, id).unwrap().needs_review);
    }
}

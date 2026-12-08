//! "The same again": a draft built from a merchant's last receipt.

use chrono::NaiveDate;

use crate::db::Db;
use crate::domain::reconcile::AmountEntry;
use crate::domain::splits::{SplitAmount, SplitDraft};
use crate::error::{CoreError, Result};
use crate::repo::{merchants, transactions};

use super::TransactionDraft;

/// Build a draft from the merchant's last receipt.
///
/// # This returns a draft. It does not save anything.
///
/// Read that twice before changing this function. Silently duplicating a
/// receipt is the worst bug this feature can have — it is invisible (the
/// numbers look right), it inflates every report, and the user only discovers
/// it when reconciling against a bank statement weeks later. The returned
/// draft has `id: None` and is not written until the caller passes it to
/// [`save_transaction`](super::save_transaction), which is a second, explicit
/// act.
///
/// Carried over: the merchant, the location, the split categories and their
/// amounts (as [`SplitAmount::Fixed`]), and the detail level. Not carried
/// over: line items and notes, which describe one specific shopping trip
/// rather than a habit.
pub fn repeat_last(db: &Db, merchant_name: &str, txn_date: NaiveDate) -> Result<TransactionDraft> {
    let merchant = merchants::find_by_name(db, merchant_name)?
        .ok_or_else(|| CoreError::NotFound(format!("merchant `{merchant_name}`")))?;
    let last = transactions::last_for_merchant(db, merchant.id)?
        .ok_or_else(|| CoreError::NotFound(format!("any transaction for `{}`", merchant.name)))?;

    // If the previous tax was an estimate, re-enter only the total and let it
    // be estimated again — at today's rate, and flagged as an estimate.
    // Copying the old subtotal *and* tax would launder last month's guess into
    // a figure that claims to have been read off a receipt.
    let entry = if last.tax_is_estimated {
        AmountEntry::total_only(last.total)
    } else {
        AmountEntry {
            subtotal: Some(last.subtotal),
            tax: Some(last.tax),
            total: Some(last.total),
            last_edited: None,
        }
    };

    let splits = last
        .splits
        .iter()
        .map(|s| SplitDraft {
            // None: these are new rows on a new receipt, not edits of the old
            // one's.
            id: None,
            category_id: Some(s.category_id),
            amount: SplitAmount::Fixed(s.amount),
            note: s.notes.clone(),
            line_items: Vec::new(),
        })
        .collect();

    Ok(TransactionDraft {
        id: None,
        txn_date,
        merchant: Some(merchant.name),
        location: last.location_name,
        entry,
        splits,
        detail_level: Some(last.detail_level),
        notes: None,
        needs_review: false,
        remember_defaults: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::locations;
    use crate::repo::transactions::TxnFilter;
    use crate::service::entry::test_support::{NOW, date, draft, m, seeded, split_for};
    use crate::service::entry::{preview_transaction, save_transaction};

    #[test]
    fn repeat_last_returns_a_draft_and_saves_nothing() {
        let db = seeded();
        let mut d = draft(5000);
        d.merchant = Some("H-E-B".to_string());
        d.location = Some("Home".to_string());
        d.splits = vec![
            split_for(&db, "Groceries", SplitAmount::Fixed(m(3000))),
            split_for(&db, "Household", SplitAmount::Remainder),
        ];
        save_transaction(&db, &d, NOW).unwrap();
        let before = transactions::count(&db, &TxnFilter::default()).unwrap();

        let repeated = repeat_last(&db, "h-e-b", date("2026-09-01")).unwrap();
        assert_eq!(
            transactions::count(&db, &TxnFilter::default()).unwrap(),
            before,
            "repeat_last must not write"
        );
        assert_eq!(repeated.id, None, "a repeat is a new receipt, not an edit");
        assert_eq!(repeated.txn_date, date("2026-09-01"));
        assert_eq!(repeated.merchant.as_deref(), Some("H-E-B"));
        assert_eq!(repeated.location.as_deref(), Some("Home"));
        assert_eq!(repeated.splits.len(), 2);
        assert_eq!(repeated.splits[0].amount, SplitAmount::Fixed(m(3000)));
        assert!(repeated.splits.iter().all(|s| s.id.is_none()));

        // …and it saves as a second, independent transaction.
        let id = save_transaction(&db, &repeated, NOW).unwrap();
        assert_eq!(
            transactions::count(&db, &TxnFilter::default()).unwrap(),
            before + 1
        );
        assert_eq!(transactions::get(&db, id).unwrap().total, m(5000));
    }

    #[test]
    fn repeating_an_estimate_re_estimates_rather_than_claiming_a_fact() {
        let db = seeded();
        let home = locations::home(&db).unwrap().unwrap();
        locations::set_rate(&db, home.id, 83_750).unwrap();
        let mut d = draft(5432);
        d.merchant = Some("H-E-B".to_string());
        save_transaction(&db, &d, NOW).unwrap();

        let repeated = repeat_last(&db, "H-E-B", date("2026-09-01")).unwrap();
        assert_eq!(repeated.entry.tax, None);
        assert_eq!(repeated.entry.total, Some(m(5432)));
        let preview = preview_transaction(&db, &repeated).unwrap();
        assert!(
            preview.amounts.tax_is_estimated,
            "an estimate must not be laundered into a fact by repeating it"
        );
    }

    #[test]
    fn repeat_last_is_not_found_without_a_history() {
        let db = seeded();
        assert!(matches!(
            repeat_last(&db, "Nowhere", date("2026-09-01")),
            Err(CoreError::NotFound(_))
        ));

        merchants::get_or_create(&db, "Nowhere").unwrap();
        assert!(matches!(
            repeat_last(&db, "Nowhere", date("2026-09-01")),
            Err(CoreError::NotFound(_))
        ));
    }
}

//! A total-first draft persisted: the preview's numbers, written verbatim,
//! and the merchant's memory updated.

use crate::db::Db;
use crate::domain::splits::{SplitDraft, SplitPlan};
use crate::domain::tax::distribute_tax;
use crate::error::{CoreError, Result};
use crate::ids::TxnId;
use crate::money::Money;
use crate::repo::merchants;
use crate::repo::transactions::{self, LineItemRecord, NewTransaction, SplitRecord};

use super::preview::effective_splits;
use super::{TransactionDraft, preview_transaction_with_rate};

/// Persist a draft, creating the merchant and updating its memory.
///
/// `now` is an ISO-8601 UTC timestamp supplied by the caller (the CLI formats
/// `chrono::Utc::now()` as `%Y-%m-%dT%H:%M:%S%.3fZ`, matching the schema's own
/// default). Core does not read the clock.
pub fn save_transaction(db: &Db, draft: &TransactionDraft, now: &str) -> Result<TxnId> {
    save_transaction_with_rate(db, draft, None, now)
}

/// [`save_transaction`] with the tax rate overridden, as in
/// [`preview_transaction_with_rate`].
pub fn save_transaction_with_rate(
    db: &Db,
    draft: &TransactionDraft,
    rate_ppm: Option<u32>,
    now: &str,
) -> Result<TxnId> {
    let preview = preview_transaction_with_rate(db, draft, rate_ppm)?;
    if !preview.can_save() {
        return Err(CoreError::Invalid(format!(
            "this transaction cannot be saved: {}",
            preview.blockers.join("; ")
        )));
    }

    // Created here rather than during preview: a merchant row for a receipt
    // the user abandoned is debris that shows up in their picker forever.
    let merchant = match draft.merchant.as_deref() {
        Some(name) => Some(merchants::get_or_create(db, name)?),
        None => None,
    };
    let location_id = preview.context.location.as_ref().map(|l| l.id);

    let splits = effective_splits(db, draft, &preview.context)?;
    let new = NewTransaction {
        id: draft.id,
        txn_date: draft.txn_date,
        merchant_id: merchant.as_ref().map(|m| m.id),
        location_id,
        amounts: preview.amounts,
        // Recorded only when something actually determined a rate. Storing a
        // bare 0 for a transaction that never had a tax context would claim
        // "the rate here is 0%", which is a different statement from "no rate
        // was involved" and would be exported as one.
        tax_rate_ppm: (location_id.is_some() || preview.tax_rate_ppm != 0)
            .then_some(preview.tax_rate_ppm),
        detail_level: preview.detail_level,
        needs_review: draft.needs_review,
        notes: draft.notes.clone(),
        splits: split_records(&preview.plan, &splits)?,
    };

    let id = transactions::save(db, &new)?;

    if let Some(merchant) = merchant {
        if draft.remember_defaults {
            // Only a single-split receipt has a meaningful default category: a
            // three-way split has no one category to remember, and picking the
            // largest would prefill the wrong one on the next visit.
            let category = match preview.plan.rows.as_slice() {
                [only] => only.category_id,
                _ => None,
            };
            // The *requested* level, not the stored one. These differ when a
            // draft asks to itemize and carries no line items: the transaction
            // is stored as grouped, because that is what its data is, but the
            // merchant's memory is a preference — "I itemize at this store" —
            // and one grouped receipt is not a reason to forget it. Remembering
            // the downgraded level instead would silently clear the preference
            // the first time the user was in a hurry.
            let remembered = draft.detail_level.unwrap_or(preview.context.detail_level);
            merchants::remember(db, merchant.id, category, location_id, remembered)?;
        }
        // Unconditional: `last_used_at` orders the recent-store chips, which
        // are about where you shopped, not about whether you asked us to
        // remember anything.
        merchants::touch(db, merchant.id, now)?;
    }

    Ok(id)
}

/// Turn a resolved plan into rows for the write path.
///
/// `drafts` runs in lockstep with `plan.rows` —
/// [`plan_splits`](crate::domain::splits::plan_splits) emits one row per draft,
/// in order — and is needed only for the per-split note, which the resolved
/// row does not carry.
pub(super) fn split_records(plan: &SplitPlan, drafts: &[SplitDraft]) -> Result<Vec<SplitRecord>> {
    plan.rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let category_id = row.category_id.ok_or_else(|| {
                CoreError::Invalid(format!("split {} has no category", index + 1))
            })?;
            let draft = drafts.get(index);
            Ok(SplitRecord {
                id: None,
                uuid: None,
                category_id,
                subtotal: row.subtotal,
                tax: row.tax,
                amount: row.amount,
                // 0 asks the write path for the sparse default.
                sort_order: 0,
                notes: draft.and_then(|d| d.note.clone()),
                line_items: line_item_records(row.tax, &row.line_items),
            })
        })
        .collect()
}

/// Split one split's tax across its line items.
///
/// Apportioned with [`distribute_tax`] rather than computed per item: rounding
/// each item's tax independently drifts up to half a cent per line, so a
/// twenty-line grocery receipt would miss its own split by a dime and the
/// aggregate would stop balancing. The apportionment is sum-preserving by
/// construction, so the items always add back up to exactly the split.
fn line_item_records(
    split_tax: Money,
    items: &[crate::domain::splits::LineItemDraft],
) -> Vec<LineItemRecord> {
    let amounts: Vec<Money> = items.iter().map(|li| li.amount).collect();
    let taxes = distribute_tax(split_tax, &amounts);

    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let tax = taxes.get(index).copied().unwrap_or(Money::ZERO);
            LineItemRecord {
                id: None,
                uuid: None,
                description: item.description.clone(),
                quantity_milli: item.quantity_milli,
                unit_price: item.unit_price,
                subtotal: item.amount.saturating_sub(tax),
                tax,
                amount: item.amount,
                category_id: None,
                is_taxable: true,
                sort_order: 0,
                notes: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::reconcile::AmountEntry;
    use crate::domain::splits::{LineItemDraft, SplitAmount};
    use crate::repo::transactions::{DetailLevel, TxnFilter};
    use crate::repo::{categories, locations};
    use crate::service::entry::test_support::{NOW, draft, m, seeded, split_for};
    use crate::service::entry::{entry_context, preview_transaction};

    #[test]
    fn an_empty_draft_is_categorised_to_uncategorized_and_saves() {
        let db = seeded();
        let preview = preview_transaction(&db, &draft(5432)).unwrap();
        assert!(preview.can_save(), "{:?}", preview.blockers);
        assert_eq!(preview.plan.rows.len(), 1);
        assert_eq!(preview.plan.rows[0].amount, m(5432));
        assert_eq!(preview.plan.unassigned, Money::ZERO);
        assert_eq!(
            preview.plan.rows[0].category_id,
            Some(categories::uncategorized(&db).unwrap().id)
        );

        // A preview writes nothing.
        assert_eq!(
            transactions::count(&db, &TxnFilter::default()).unwrap(),
            0,
            "preview must not write"
        );

        let id = save_transaction(&db, &draft(5432), NOW).unwrap();
        assert_eq!(transactions::get(&db, id).unwrap().total, m(5432));
    }

    #[test]
    fn the_merchants_memory_prefills_the_next_receipt() {
        let db = seeded();
        let mut d = draft(5000);
        d.merchant = Some("H-E-B".to_string());
        d.location = Some("Home".to_string());
        d.splits = vec![split_for(&db, "Groceries", SplitAmount::Remainder)];
        d.detail_level = Some(DetailLevel::Itemized);
        d.remember_defaults = true;

        // The merchant does not exist yet: previewing must not create it.
        assert!(
            preview_transaction(&db, &d)
                .unwrap()
                .context
                .merchant
                .is_none()
        );
        assert!(merchants::find_by_name(&db, "H-E-B").unwrap().is_none());

        save_transaction(&db, &d, NOW).unwrap();

        let ctx = entry_context(&db, Some("H-E-B")).unwrap();
        let merchant = ctx.merchant.expect("created on save");
        assert_eq!(merchant.last_used_at.as_deref(), Some(NOW));
        assert_eq!(
            ctx.default_category.map(|c| c.name).as_deref(),
            Some("Groceries")
        );
        assert_eq!(ctx.location.map(|l| l.name).as_deref(), Some("Home"));
        assert_eq!(ctx.detail_level, DetailLevel::Itemized);
        assert!(ctx.recent_merchants.iter().any(|m| m.id == merchant.id));
    }

    #[test]
    fn a_multi_way_split_teaches_the_merchant_nothing_about_categories() {
        let db = seeded();
        let mut d = draft(10_000);
        d.merchant = Some("Target".to_string());
        d.remember_defaults = true;
        d.splits = vec![
            split_for(&db, "Groceries", SplitAmount::Percent(5_000)),
            split_for(&db, "Household", SplitAmount::Remainder),
        ];
        save_transaction(&db, &d, NOW).unwrap();

        let merchant = merchants::find_by_name(&db, "Target").unwrap().unwrap();
        assert_eq!(
            merchant.default_category_id, None,
            "a 3-way split has no meaningful default category"
        );
        assert!(merchant.last_used_at.is_some());
    }

    #[test]
    fn an_entered_tax_is_never_relabelled_as_an_estimate() {
        let db = seeded();
        let home = locations::home(&db).unwrap().unwrap();
        locations::set_rate(&db, home.id, 83_750).unwrap();

        let mut d = draft(0);
        d.entry = AmountEntry {
            subtotal: Some(m(5000)),
            tax: Some(m(400)),
            total: None,
            last_edited: None,
        };
        let id = save_transaction(&db, &d, NOW).unwrap();
        let saved = transactions::get(&db, id).unwrap();
        assert!(!saved.tax_is_estimated);
        // The rate stored is the context's, but the tax is the user's figure —
        // not the 8.375% one.
        assert_eq!(saved.tax, m(400));
        assert_eq!(saved.total, m(5400));
    }

    #[test]
    fn a_rate_override_estimates_at_that_rate_and_still_says_so() {
        let db = seeded();
        let preview = preview_transaction_with_rate(&db, &draft(5432), Some(83_750)).unwrap();
        assert_eq!(preview.tax_rate_ppm, 83_750);
        assert!(preview.amounts.tax_is_estimated);

        let id = save_transaction_with_rate(&db, &draft(5432), Some(83_750), NOW).unwrap();
        let saved = transactions::get(&db, id).unwrap();
        assert_eq!(saved.tax, m(5432).extract_ppm(83_750));
        assert!(saved.tax_is_estimated, "an estimate must stay an estimate");
        assert_eq!(saved.tax_rate_ppm, Some(83_750));
    }

    #[test]
    fn line_items_are_stored_with_their_share_of_the_split_tax() {
        let db = seeded();
        let home = locations::home(&db).unwrap().unwrap();
        locations::set_rate(&db, home.id, 83_750).unwrap();

        let mut split = split_for(&db, "Groceries", SplitAmount::Remainder);
        split.line_items = vec![
            LineItemDraft {
                description: "Milk".to_string(),
                quantity_milli: 1_000,
                unit_price: Some(m(3_000)),
                amount: m(3_000),
            },
            LineItemDraft {
                description: "Bread".to_string(),
                quantity_milli: 2_000,
                unit_price: Some(m(1_216)),
                amount: m(2_432),
            },
        ];
        let mut d = draft(5432);
        d.splits = vec![split];
        d.detail_level = Some(DetailLevel::Itemized);

        let id = save_transaction(&db, &d, NOW).unwrap();
        let saved = transactions::get(&db, id).unwrap();
        assert_eq!(saved.detail_level, DetailLevel::Itemized);
        let items = &saved.splits[0].line_items;
        assert_eq!(items.len(), 2);
        // Sum-preserving: no penny is created or destroyed by the split.
        assert_eq!(
            items.iter().map(|i| i.tax).sum::<Money>(),
            saved.splits[0].tax
        );
        assert_eq!(
            items.iter().map(|i| i.amount).sum::<Money>(),
            saved.splits[0].amount
        );
        for item in items {
            assert_eq!(item.subtotal + item.tax, item.amount);
        }
        assert_eq!(items[1].quantity_milli, 2_000);
    }

    #[test]
    fn editing_a_transaction_replaces_it_rather_than_duplicating_it() {
        let db = seeded();
        let mut d = draft(5000);
        d.splits = vec![split_for(&db, "Groceries", SplitAmount::Remainder)];
        let id = save_transaction(&db, &d, NOW).unwrap();

        d.id = Some(id);
        d.entry = AmountEntry::total_only(m(6000));
        d.splits = vec![
            split_for(&db, "Groceries", SplitAmount::Fixed(m(4000))),
            split_for(&db, "Gas", SplitAmount::Remainder),
        ];
        assert_eq!(save_transaction(&db, &d, NOW).unwrap(), id);

        assert_eq!(transactions::count(&db, &TxnFilter::default()).unwrap(), 1);
        let saved = transactions::get(&db, id).unwrap();
        assert_eq!(saved.total, m(6000));
        assert_eq!(saved.splits.len(), 2);
    }

    #[test]
    fn split_notes_survive_the_round_trip() {
        let db = seeded();
        let mut split = split_for(&db, "Groceries", SplitAmount::Remainder);
        split.note = Some("the good olive oil".to_string());
        let mut d = draft(2000);
        d.splits = vec![split];
        d.notes = Some("weekly shop".to_string());

        let id = save_transaction(&db, &d, NOW).unwrap();
        let saved = transactions::get(&db, id).unwrap();
        assert_eq!(saved.notes.as_deref(), Some("weekly shop"));
        assert_eq!(saved.splits[0].notes.as_deref(), Some("the good olive oil"));
    }
}

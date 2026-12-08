//! A total-first draft resolved into the numbers that would be written, and
//! the reasons they might not be.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::domain::reconcile::{AmountEntry, Amounts, reconcile};
use crate::domain::splits::{SplitAmount, SplitDraft, SplitPlan, plan_splits};
use crate::domain::tax::{RateClass, category_rate};
use crate::error::Result;
use crate::ids::TxnId;
use crate::repo::categories;
use crate::repo::transactions::DetailLevel;

use super::EntryContext;
use super::context::resolve_context;

/// A transaction as the user is describing it, before anything is resolved.
///
/// Names, not ids: this is what a text field or a URL query holds, and the
/// resolution rules (which merchant is "heb", which category is "groc") are
/// the service's business rather than every frontend's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionDraft {
    /// `Some` edits that transaction in place.
    pub id: Option<TxnId>,
    pub txn_date: NaiveDate,
    /// Merchant name. Created on save, never on preview.
    pub merchant: Option<String>,
    /// Location name. Must already exist — see [`preview_transaction`].
    pub location: Option<String>,
    pub entry: AmountEntry,
    /// Empty means "one split for everything", which is synthesised during
    /// preview so the user never has to say it.
    pub splits: Vec<SplitDraft>,
    /// `None` inherits the merchant's remembered preference.
    pub detail_level: Option<DetailLevel>,
    pub notes: Option<String>,
    pub needs_review: bool,
    /// Update the merchant's memory (category, location, detail level) on
    /// save.
    pub remember_defaults: bool,
}

/// The complete result of resolving a draft: the numbers that would be
/// written, and why they might not be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionPreview {
    pub amounts: Amounts,
    pub plan: SplitPlan,
    pub context: EntryContext,
    pub detail_level: DetailLevel,
    /// The location's general rate — what this place charges on most things.
    ///
    /// Not necessarily what this receipt was taxed at, and never the number to
    /// label a tax figure with. See [`TransactionPreview::applied_rate_ppm`].
    pub tax_rate_ppm: u32,
    /// The rate every taxed row actually used, when they all used one.
    ///
    /// `None` when the receipt straddles two rates — groceries at 3% and
    /// shampoo at 7.45% in the same Walmart run — because then there is no
    /// single rate and any one figure a UI printed would be wrong for part of
    /// the receipt.
    ///
    /// This exists because the obvious thing to display is
    /// [`TransactionPreview::tax_rate_ppm`], and on a grocery receipt that
    /// reads "Tax (7.45%) $0.22" — a label contradicting the number beside it,
    /// which makes correct arithmetic look like a bug.
    pub applied_rate_ppm: Option<u32>,
    /// Things the user should see but that do not stop a save.
    pub warnings: Vec<String>,
    /// Reasons the save is impossible.
    pub blockers: Vec<String>,
}

impl TransactionPreview {
    /// Whether [`save_transaction`](super::save_transaction) would accept this
    /// draft.
    #[must_use]
    pub fn can_save(&self) -> bool {
        self.blockers.is_empty()
    }
}

/// Resolve a draft into numbers, **without writing anything**.
///
/// This is what a UI calls on every keystroke, so it must be free of side
/// effects: a merchant named here is looked up, never created, and an
/// abandoned entry leaves the database exactly as it found it.
///
/// # A missing merchant is fine; a missing location is not
///
/// A merchant name that does not exist yet is the normal first-visit case. A
/// *location* name that does not exist is a typo, and falling back to "no
/// location" would silently switch the tax rate to 0% and produce a plausible,
/// wrong number — the single worst kind of bug this app can have. So it is
/// [`CoreError::NotFound`](crate::error::CoreError::NotFound).
pub fn preview_transaction(db: &Db, draft: &TransactionDraft) -> Result<TransactionPreview> {
    preview_transaction_with_rate(db, draft, None)
}

/// [`preview_transaction`], with the location's tax rate overridden.
///
/// The rate normally comes from the location, because that is where a sales
/// tax rate actually lives. This exists for the one-off — `raven add --rate
/// 8.375` at a store the user is not going to record — and it is threaded
/// through rather than pre-computed by the caller for one reason:
/// `tax_is_estimated`. A frontend that reconciled the amounts itself and
/// handed us a subtotal and a tax would produce a row claiming the tax was
/// read off the receipt. Passing the *rate* keeps the estimate flagged as an
/// estimate all the way into storage and the export.
pub fn preview_transaction_with_rate(
    db: &Db,
    draft: &TransactionDraft,
    rate_ppm: Option<u32>,
) -> Result<TransactionPreview> {
    // Without an explicit rate, take it from the categories being filed
    // against rather than from the location alone: a grocery receipt is taxed
    // at Utah's 3% food rate, not the 7.25% general one, and estimating it
    // high by 140% is worse than not estimating at all.
    let effective = match rate_ppm {
        Some(explicit) => Some(explicit),
        None => single_rate_for(
            db,
            draft.merchant.as_deref(),
            draft.location.as_deref(),
            draft,
        )?,
    };
    let context = resolve_context(
        db,
        draft.merchant.as_deref(),
        draft.location.as_deref(),
        effective,
    )?;

    let amounts = reconcile(&draft.entry, &context.tax)?;
    let splits = effective_splits(db, draft, &context)?;
    let plan = plan_splits(&amounts, &splits)?;
    let requested_detail = draft.detail_level.unwrap_or(context.detail_level);
    let has_items = plan.rows.iter().any(|r| !r.line_items.is_empty());

    // "Itemized" is a claim about the data, not a preference, so it is derived
    // from the data rather than trusted. A draft can ask for it and carry no
    // line items -- `repeat_last` does exactly that, since it reuses a receipt's
    // categories but not the groceries you bought last time -- and storing the
    // claim anyway leaves a row that `check_all` reports as DetailLevelMismatch
    // forever. That is the failure mode `raven doctor` is least able to survive:
    // a warning count that ordinary use makes permanently non-zero is a warning
    // count nobody reads. Downgrading here also keeps the preview honest, which
    // is the entire contract of a preview -- it must be what gets written.
    let detail_level = if requested_detail == DetailLevel::Itemized && !has_items {
        DetailLevel::Grouped
    } else {
        requested_detail
    };

    let mut warnings = Vec::new();
    let mut blockers = Vec::new();

    if plan.rows.is_empty() {
        blockers.push("there are no splits, so the money belongs to no category".to_string());
    }
    if !plan.unassigned.is_zero() {
        blockers.push(format!(
            "{} is unassigned; add a split or make one of them `remainder`",
            plan.unassigned.to_display_string()
        ));
    }
    for (index, row) in plan.rows.iter().enumerate() {
        if row.category_id.is_none() {
            blockers.push(format!("split {} has no category", index + 1));
        }
        if row.amount.is_negative() {
            warnings.push(format!(
                "split {} is negative ({}), which records a refund",
                index + 1,
                row.amount.to_display_string()
            ));
        }
    }
    if amounts.tax_is_estimated {
        // Three cases, and only two of them are worth saying anything about.
        //
        // The effective rate is zero for two very different reasons: nobody
        // ever configured a rate, or the categories on this receipt are not
        // sales-taxed. The first is a setup mistake that silently untaxes
        // everything and is exactly what this warning is for. The second is
        // rent, or a tank of fuel, behaving correctly — and blaming the
        // location for it ("this location has no tax rate set", at a location
        // charging 7.45%) sends the user off to fix something that is not
        // broken.
        let location_rate = context.location.as_ref().map_or(0, |l| l.tax_rate_ppm);
        if location_rate == 0 {
            warnings.push("no tax was applied: this location has no tax rate set".to_string());
        } else if context.tax.rate_ppm != 0 {
            // At a 0% *effective* rate the generic sentence would read "tax of
            // $0.00 was estimated at 0%", which tells the user nothing.
            warnings.push(format!(
                "tax of {} was estimated at {}, not read off the receipt",
                amounts.tax.to_display_string(),
                format_rate(context.tax.rate_ppm)
            ));
        }
    }
    if requested_detail == DetailLevel::Itemized && !has_items {
        warnings.push(
            "marked itemized but no split has line items; storing as grouped detail".to_string(),
        );
    }

    Ok(TransactionPreview {
        amounts,
        plan,
        // This path reconciles against one rate for the whole receipt — it is
        // handed a total, not per-category subtotals, so it cannot split one
        // across two rates. `single_rate_for` already chose the food rate when
        // every category filed against uses it, so the rate applied is simply
        // the rate in force.
        applied_rate_ppm: Some(context.tax.rate_ppm),
        tax_rate_ppm: context.tax.rate_ppm,
        context,
        detail_level,
        warnings,
        blockers,
    })
}

/// The one rate that applies to every category in `draft`, if there is one.
///
/// Returns `None` when the draft's categories straddle two rates — a receipt
/// with groceries *and* shampoo on it. That case cannot be estimated from a
/// total at all: splitting one total across two rates needs the per-category
/// subtotals, which is exactly what [`preview_subtotals`](super::preview_subtotals)
/// takes and this entry mode does not have. Falling back to the location's
/// general rate and saying so beats inventing a blended number.
fn single_rate_for(
    db: &Db,
    merchant: Option<&str>,
    location: Option<&str>,
    draft: &TransactionDraft,
) -> Result<Option<u32>> {
    let base = resolve_context(db, merchant, location, None)?;
    let food = base.location.as_ref().and_then(|l| l.food_rate_ppm);
    let restaurant = base.location.as_ref().and_then(|l| l.restaurant_rate_ppm);

    let known = categories::list_all(db)?;
    let mut rates = draft.splits.iter().map(|split| {
        let category = split
            .category_id
            .and_then(|id| known.iter().find(|c| c.id == id));
        category_rate(
            base.tax.rate_ppm,
            food,
            restaurant,
            RateClass::from_flags(
                category.is_some_and(|c| c.uses_food_rate),
                category.is_some_and(|c| c.uses_restaurant_rate),
            ),
            category.is_none_or(|c| c.taxable),
        )
    });

    let Some(first) = rates.next() else {
        return Ok(None);
    };
    Ok(rates.all(|r| r == first).then_some(first))
}

/// The drafts actually planned: the user's, or one synthesised row that takes
/// everything.
///
/// Synthesising here rather than making the caller do it is what lets
/// `raven quick-add` and a one-field mobile form exist at all — and it means
/// preview and save synthesise *identically*, because they call this.
pub(super) fn effective_splits(
    db: &Db,
    draft: &TransactionDraft,
    context: &EntryContext,
) -> Result<Vec<SplitDraft>> {
    if !draft.splits.is_empty() {
        return Ok(draft.splits.clone());
    }
    let category = match context.default_category.as_ref() {
        Some(c) => c.id,
        None => categories::uncategorized(db)?.id,
    };
    Ok(vec![SplitDraft {
        id: None,
        category_id: Some(category),
        amount: SplitAmount::Remainder,
        note: None,
        line_items: Vec::new(),
    }])
}

/// `83_750 -> "8.375%"`, without touching a float.
fn format_rate(ppm: u32) -> String {
    let whole = ppm / 10_000;
    let mut decimals = format!("{:04}", ppm % 10_000);
    while decimals.ends_with('0') {
        decimals.pop();
    }
    if decimals.is_empty() {
        format!("{whole}%")
    } else {
        format!("{whole}.{decimals}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CoreError;
    use crate::repo::locations;
    use crate::repo::transactions::{self, TxnFilter};
    use crate::service::entry::save_transaction;
    use crate::service::entry::test_support::{NOW, draft, m, seeded, split_for};

    #[test]
    fn unassigned_money_blocks_the_save() {
        let db = seeded();
        let mut d = draft(10_000);
        d.splits = vec![split_for(&db, "Groceries", SplitAmount::Percent(2_500))];

        let preview = preview_transaction(&db, &d).unwrap();
        assert!(!preview.can_save());
        assert!(
            preview.blockers[0].contains("$75.00"),
            "{:?}",
            preview.blockers
        );

        let err = save_transaction(&db, &d, NOW).unwrap_err();
        assert!(matches!(err, CoreError::Invalid(_)));
        assert_eq!(transactions::count(&db, &TxnFilter::default()).unwrap(), 0);
    }

    #[test]
    fn a_split_without_a_category_blocks_the_save() {
        let db = seeded();
        let mut d = draft(1000);
        d.splits = vec![SplitDraft::new(SplitAmount::Remainder)];
        let preview = preview_transaction(&db, &d).unwrap();
        assert!(!preview.can_save());
        assert!(preview.blockers.iter().any(|b| b.contains("no category")));
    }

    #[test]
    fn an_estimated_tax_warns_but_still_saves() {
        let db = seeded();
        let home = locations::home(&db).unwrap().unwrap();
        locations::set_rate(&db, home.id, 83_750).unwrap();

        let preview = preview_transaction(&db, &draft(5432)).unwrap();
        assert!(preview.amounts.tax_is_estimated);
        assert_eq!(preview.amounts.tax, m(5432).extract_ppm(83_750));
        assert!(preview.can_save());
        assert!(
            preview.warnings.iter().any(|w| w.contains("8.375%")),
            "{:?}",
            preview.warnings
        );

        let id = save_transaction(&db, &draft(5432), NOW).unwrap();
        let saved = transactions::get(&db, id).unwrap();
        assert!(saved.tax_is_estimated);
        assert_eq!(saved.tax_rate_ppm, Some(83_750));
    }

    #[test]
    fn itemized_without_items_warns_and_saves() {
        let db = seeded();
        let mut d = draft(1000);
        d.detail_level = Some(DetailLevel::Itemized);
        let preview = preview_transaction(&db, &d).unwrap();
        assert!(preview.can_save());
        assert!(
            preview.warnings.iter().any(|w| w.contains("itemized")),
            "{:?}",
            preview.warnings
        );
        save_transaction(&db, &d, NOW).unwrap();
    }

    #[test]
    fn rates_format_without_floats() {
        assert_eq!(format_rate(83_750), "8.375%");
        assert_eq!(format_rate(0), "0%");
        assert_eq!(format_rate(100_000), "10%");
    }
}

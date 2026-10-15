//! A receipt entered the way it is read: a subtotal per category, taxed per
//! rate bucket the way a register does it.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::domain::reconcile::Amounts;
use crate::domain::splits::{ResolvedSplit, SplitPlan};
use crate::domain::tax::{RateClass, category_rate, distribute_tax};
use crate::error::{CoreError, Result};
use crate::ids::{CategoryId, TxnId};
use crate::money::Money;
use crate::repo::categories::{self, Category};
use crate::repo::merchants;
use crate::repo::transactions::{self, DetailLevel, NewTransaction, SplitRecord};

use super::TransactionPreview;
use super::context::resolve_context;

/// One category's subtotal, as copied off a receipt.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SubtotalRow {
    pub category_id: Option<CategoryId>,
    pub subtotal: Money,
    /// The tax on this row, when the user has said what it is.
    ///
    /// `None` — the normal case — means "work it out from the rate". `Some`
    /// means somebody read a figure off the paper and it wins: a published
    /// rate is an estimate, a receipt is evidence, and the app's standing rule
    /// is that the receipt is right.
    ///
    /// A row carrying one is left out of the rate buckets entirely rather than
    /// being computed and then overwritten, because the bucket exists to
    /// apportion a rounded total across the rows that share a rate — and a row
    /// whose tax is already known is not sharing anything.
    pub tax: Option<Money>,
    pub note: Option<String>,
}

/// A receipt entered the way it is read: a subtotal per category, no total.
///
/// The other draft type starts from a total and divides it, which suits a
/// till receipt you are copying wholesale. This one suits the common case —
/// you have the category subtotals in front of you, and asking for the total
/// as well means typing a number the app can work out and can then disagree
/// with.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SubtotalDraft {
    pub id: Option<TxnId>,
    pub txn_date: NaiveDate,
    pub merchant: Option<String>,
    /// `None` uses the merchant's remembered location, else home.
    pub location: Option<String>,
    pub rows: Vec<SubtotalRow>,
    pub notes: Option<String>,
    pub needs_review: bool,
    pub remember_defaults: bool,
}

/// Assemble rows whose per-row tax has already been worked out.
///
/// Separate from `plan_by_subtotal` because the tax here is not one figure to
/// apportion — each row carries its own, computed at its own rate.
fn plan_from_rows(rows: &[(Option<CategoryId>, Money, Money)]) -> Result<SplitPlan> {
    let mut resolved = Vec::with_capacity(rows.len());
    for (category_id, subtotal, tax) in rows {
        resolved.push(ResolvedSplit {
            category_id: *category_id,
            subtotal: *subtotal,
            tax: *tax,
            amount: subtotal
                .checked_add(*tax)
                .ok_or_else(|| CoreError::Invalid("a row overflowed".to_string()))?,
            line_items: Vec::new(),
        });
    }
    Ok(SplitPlan {
        // Zero by construction: the rows *are* the transaction here, rather
        // than claims against a total entered separately.
        rows: resolved,
        unassigned: Money::ZERO,
    })
}

/// Reconcile and plan a subtotal-entered receipt. Writes nothing.
///
/// Tax comes from the location's rate and is never asked for: that is the
/// whole point of recording where the store is. It is flagged estimated,
/// because it was computed rather than read off the paper.
pub fn preview_subtotals(db: &Db, draft: &SubtotalDraft) -> Result<TransactionPreview> {
    let context = resolve_context(
        db,
        draft.merchant.as_deref(),
        draft.location.as_deref(),
        None,
    )?;

    let subtotal = draft
        .rows
        .iter()
        .try_fold(Money::ZERO, |acc, r| acc.checked_add(r.subtotal))
        .ok_or_else(|| CoreError::Invalid("the subtotals overflowed".to_string()))?;

    // Rows are taxed per *rate bucket*, the way a register does it: taxable
    // subtotals are accumulated by rate, the rate is applied to each bucket's
    // total, and that bucket's tax is then apportioned across its own rows.
    //
    // Not per row independently — rounding each line separately drifts from
    // the till. Three rows of $33.33 at 7.75% round to $2.58 each, totalling
    // $7.74, where the register charges 7.75% of $99.99 = $7.75.
    //
    // Not one rate for the receipt either: Utah taxes unprepared food at 3%,
    // prepared food at about 8.45% where the county levies its restaurant tax,
    // and everything else at about 7.45%. A $7.28 grocery subtotal owes $0.22
    // rather than $0.53, and a Walmart run needs more than one of them applied.
    let food_rate = context.location.as_ref().and_then(|l| l.food_rate_ppm);
    let restaurant_rate = context
        .location
        .as_ref()
        .and_then(|l| l.restaurant_rate_ppm);
    let known: Vec<Category> = categories::list_all(db)?;
    let rate_for = |id: Option<CategoryId>| -> u32 {
        let category = id.and_then(|id| known.iter().find(|c| c.id == id));
        // The same function the entry form labels its rows with, so the rate
        // on screen is the rate that was charged rather than a second opinion.
        category_rate(
            context.tax.rate_ppm,
            food_rate,
            restaurant_rate,
            RateClass::from_flags(
                category.is_some_and(|c| c.uses_food_rate),
                category.is_some_and(|c| c.uses_restaurant_rate),
            ),
            // A row with no category yet is treated as taxable; it is blocked
            // from saving anyway, and showing 0% would look like an answer.
            category.is_none_or(|c| c.taxable),
        )
    };

    // Buckets keyed by rate, each holding the indices of its rows. A BTreeMap
    // so the iteration order is the rate, not the hash — the apportionment
    // below must be reproducible.
    let mut buckets: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    let mut taxes = vec![Money::ZERO; draft.rows.len()];
    for (index, row) in draft.rows.iter().enumerate() {
        // A row that was told its tax skips the buckets. Computing it and then
        // overwriting would round the *other* rows against a bucket total that
        // includes money this row is not contributing to.
        if let Some(given) = row.tax {
            taxes[index] = given;
            continue;
        }
        buckets
            .entry(rate_for(row.category_id))
            .or_default()
            .push(index);
    }
    let mut tax = draft
        .rows
        .iter()
        .filter_map(|r| r.tax)
        .try_fold(Money::ZERO, |acc, t| acc.checked_add(t))
        .ok_or_else(|| CoreError::Invalid("the tax overflowed".to_string()))?;
    // The rates that actually bore on money. A bucket holding only empty rows
    // is not a second rate — a half-filled form would otherwise report itself
    // as a mixed-rate receipt while the user was still typing the first line.
    let mut rates_used: Vec<u32> = Vec::new();
    for (rate, indices) in &buckets {
        let subtotals: Vec<Money> = indices.iter().map(|i| draft.rows[*i].subtotal).collect();
        let bucket_subtotal = subtotals
            .iter()
            .try_fold(Money::ZERO, |acc, m| acc.checked_add(*m))
            .ok_or_else(|| CoreError::Invalid("the subtotals overflowed".to_string()))?;
        if bucket_subtotal != Money::ZERO {
            rates_used.push(*rate);
        }
        let bucket_tax = bucket_subtotal.mul_ppm(*rate);

        // Money::allocate, so the parts sum to the bucket's tax exactly.
        for (slot, share) in distribute_tax(bucket_tax, &subtotals)
            .into_iter()
            .enumerate()
        {
            if let Some(index) = indices.get(slot) {
                taxes[*index] = share;
            }
        }
        tax = tax
            .checked_add(bucket_tax)
            .ok_or_else(|| CoreError::Invalid("the tax overflowed".to_string()))?;
    }

    let resolved: Vec<(Option<CategoryId>, Money, Money)> = draft
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row.category_id, row.subtotal, taxes[i]))
        .collect();

    let amounts = Amounts {
        subtotal,
        tax,
        total: subtotal
            .checked_add(tax)
            .ok_or_else(|| CoreError::Invalid("the total overflowed".to_string()))?,
        // Estimated only where the app did the arithmetic. A receipt whose
        // every row was given its tax was read off the paper, and calling that
        // an estimate would put a ≈ on the one figure that is certain.
        tax_is_estimated: draft.rows.iter().any(|r| r.tax.is_none()),
    };
    let plan = plan_from_rows(&resolved)?;

    let mut warnings = Vec::new();
    let mut blockers = Vec::new();

    if plan.rows.is_empty() {
        blockers.push("nothing entered yet: add a category and what it came to".to_string());
    }
    let mut seen: BTreeMap<CategoryId, usize> = BTreeMap::new();
    for (index, row) in plan.rows.iter().enumerate() {
        if row.category_id.is_none() {
            blockers.push(format!("row {} has no category", index + 1));
        }
        // One category, one row. Two rows against the same category are not a
        // receipt with two lines — they are one line entered twice, and every
        // report would add them back together anyway. Saying so here, with the
        // name, beats a user finding two identical rows in the split list
        // later and wondering which is real.
        if let Some(id) = row.category_id
            && let Some(first) = seen.insert(id, index + 1)
        {
            let name = known
                .iter()
                .find(|c| c.id == id)
                .map_or("that category", |c| c.name.as_str());
            blockers.push(format!(
                "{name} is on rows {first} and {}; put the whole amount on one",
                index + 1
            ));
        }
        if row.amount.is_negative() {
            warnings.push(format!(
                "row {} is negative ({}), which records a refund",
                index + 1,
                row.amount.to_display_string()
            ));
        }
    }
    // Only when a rate would have changed the answer. A receipt of nothing but
    // rent, or fuel, is untaxed whether or not the location has a rate, and
    // saying "no sales-tax rate set" there sends the user to fix a setting that
    // is not the reason. Likewise a row whose tax was read off the paper does
    // not need a rate to have been configured.
    let a_rate_would_have_applied = draft.rows.iter().any(|row| {
        row.tax.is_none()
            && row
                .category_id
                .and_then(|id| known.iter().find(|c| c.id == id))
                .is_some_and(|c| c.taxable)
    });
    if context.tax.rate_ppm == 0 && a_rate_would_have_applied {
        warnings.push(format!(
            "no tax was added: {} has no sales-tax rate set",
            context
                .location
                .as_ref()
                .map_or("this receipt", |l| l.name.as_str())
        ));
    }

    Ok(TransactionPreview {
        amounts,
        plan,
        // One rate bore on this receipt, or several did. An empty receipt
        // reports the rate in force rather than nothing, so the form reads
        // "Tax (7.45%) $0.00" before anything is typed rather than going
        // briefly vague.
        applied_rate_ppm: match rates_used.as_slice() {
            [] => Some(context.tax.rate_ppm),
            [only] => Some(*only),
            _ => None,
        },
        tax_rate_ppm: context.tax.rate_ppm,
        context,
        detail_level: DetailLevel::Grouped,
        warnings,
        blockers,
    })
}

/// Persist a subtotal-entered receipt.
pub fn save_subtotals(db: &Db, draft: &SubtotalDraft, now: &str) -> Result<TxnId> {
    let preview = preview_subtotals(db, draft)?;
    if !preview.can_save() {
        return Err(CoreError::Invalid(format!(
            "this transaction cannot be saved: {}",
            preview.blockers.join("; ")
        )));
    }

    let merchant = match draft.merchant.as_deref() {
        Some(name) => Some(merchants::get_or_create(db, name)?),
        None => None,
    };
    let location_id = preview.context.location.as_ref().map(|l| l.id);

    let splits: Vec<SplitRecord> = preview
        .plan
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let category_id = row
                .category_id
                .ok_or_else(|| CoreError::Invalid(format!("row {} has no category", index + 1)))?;
            Ok(SplitRecord {
                id: None,
                uuid: None,
                category_id,
                subtotal: row.subtotal,
                tax: row.tax,
                amount: row.amount,
                sort_order: 0,
                notes: draft.rows.get(index).and_then(|r| r.note.clone()),
                line_items: Vec::new(),
            })
        })
        .collect::<Result<_>>()?;

    let new = NewTransaction {
        id: draft.id,
        txn_date: draft.txn_date,
        merchant_id: merchant.as_ref().map(|m| m.id),
        location_id,
        amounts: preview.amounts,
        tax_rate_ppm: (location_id.is_some() || preview.tax_rate_ppm != 0)
            .then_some(preview.tax_rate_ppm),
        detail_level: DetailLevel::Grouped,
        needs_review: draft.needs_review,
        notes: draft.notes.clone(),
        splits,
    };

    let id = transactions::save(db, &new)?;

    if let Some(merchant) = merchant {
        if draft.remember_defaults {
            let category = match preview.plan.rows.as_slice() {
                [only] => only.category_id,
                _ => None,
            };
            merchants::remember(db, merchant.id, category, location_id, DetailLevel::Grouped)?;
        }
        merchants::touch(db, merchant.id, now)?;
    }

    Ok(id)
}

//! What the entry screen knows before anything is typed: the merchant, where
//! it is, the tax rate there, and what was remembered about it.

use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::domain::reconcile::TaxContext;
use crate::domain::tax::{RateClass, category_rate};
use crate::error::{CoreError, Result};
use crate::ids::CategoryId;
use crate::repo::categories::{self, Category};
use crate::repo::locations::{self, Location};
use crate::repo::merchants::{self, Merchant};
use crate::repo::transactions::DetailLevel;

/// How many recent merchants an entry screen offers as one-tap chips.
///
/// Eight because that is about what fits on a phone without scrolling; the
/// point of the chips is to remove a decision, and a list long enough to need
/// reading puts the decision back.
const RECENT_MERCHANTS: usize = 8;

/// Everything the entry screen needs to prefill itself before the user has
/// typed an amount.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryContext {
    /// The named merchant, if it already exists. A new name is not an error
    /// here and is not created — the merchant row appears on save, so that
    /// abandoning a half-typed entry leaves no debris.
    pub merchant: Option<Merchant>,
    /// The merchant's remembered location, else the home location.
    pub location: Option<Location>,
    /// Built from that location. Rate 0 and tax-exclusive when there is none —
    /// which is honest: nothing has told us what the rate is.
    pub tax: TaxContext,
    pub default_category: Option<Category>,
    pub detail_level: DetailLevel,
    pub recent_merchants: Vec<Merchant>,
}

/// What the entry screen should show before the user types anything.
///
/// The location is the merchant's remembered one, else home. That single rule
/// is most of the store-memory feature: the second receipt from a store needs
/// no location, no category and no detail-level decision.
pub fn entry_context(db: &Db, merchant_name: Option<&str>) -> Result<EntryContext> {
    resolve_context(db, merchant_name, None, None)
}

/// One category and the rate it is taxed at here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryRate {
    pub category_id: CategoryId,
    pub rate_ppm: u32,
}

/// What each category is taxed at, at this context's location.
///
/// # Why the entry screen needs this
///
/// The rate is a property of the category, not of the store: at one till,
/// groceries are 3% and shampoo is 7.45%. A single rate shown against the shop
/// is therefore wrong for at least one line of a mixed receipt, and on a
/// grocery run it is wrong for all of them.
///
/// Answered here rather than in the frontend even though it is only a choice
/// between two numbers. The choosing is the rule, the rule already exists in
/// [`category_rate`], and a copy of it in Dart would be a second
/// implementation that drifts — the day another class of goods gets its own
/// rate, the screen would still be showing the old two.
///
/// Available before an amount is typed, which is the point: picking a category
/// should say what it will be taxed at, not wait for a number.
pub fn category_rates(db: &Db, context: &EntryContext) -> Result<Vec<CategoryRate>> {
    let food_rate = context.location.as_ref().and_then(|l| l.food_rate_ppm);
    let restaurant_rate = context
        .location
        .as_ref()
        .and_then(|l| l.restaurant_rate_ppm);
    Ok(categories::list_all(db)?
        .into_iter()
        .map(|c| CategoryRate {
            category_id: c.id,
            rate_ppm: category_rate(
                context.tax.rate_ppm,
                food_rate,
                restaurant_rate,
                RateClass::from_flags(c.uses_food_rate, c.uses_restaurant_rate),
                c.taxable,
            ),
        })
        .collect())
}

/// Resolve merchant, location, tax context and defaults.
pub(super) fn resolve_context(
    db: &Db,
    merchant_name: Option<&str>,
    location_name: Option<&str>,
    rate_ppm: Option<u32>,
) -> Result<EntryContext> {
    let merchant = match merchant_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => merchants::find_by_name(db, name)?,
        None => None,
    };

    let location = match location_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => Some(
            locations::find_by_name(db, name)?
                .ok_or_else(|| CoreError::NotFound(format!("location `{name}`")))?,
        ),
        None => match merchant.as_ref().and_then(|m| m.default_location_id) {
            Some(id) => Some(locations::get(db, id)?),
            None => locations::home(db)?,
        },
    };

    let tax = TaxContext {
        rate_ppm: rate_ppm.unwrap_or_else(|| location.as_ref().map_or(0, |l| l.tax_rate_ppm)),
        prices_include_tax: location.as_ref().is_some_and(|l| l.prices_include_tax),
    };

    let default_category = match merchant.as_ref().and_then(|m| m.default_category_id) {
        Some(id) => Some(categories::get(db, id)?),
        None => None,
    };
    let detail_level = merchant
        .as_ref()
        .map_or(DetailLevel::Grouped, |m| m.default_detail_level);

    Ok(EntryContext {
        merchant,
        location,
        tax,
        default_category,
        detail_level,
        recent_merchants: merchants::recent(db, RECENT_MERCHANTS)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::entry::preview_transaction;
    use crate::service::entry::test_support::{draft, seeded};

    #[test]
    fn a_mistyped_location_is_an_error_rather_than_a_zero_percent_fallback() {
        let db = seeded();
        let mut d = draft(5432);
        d.location = Some("Hoem".to_string());
        assert!(matches!(
            preview_transaction(&db, &d),
            Err(CoreError::NotFound(_))
        ));
    }
}

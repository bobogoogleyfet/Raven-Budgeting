//! The aggregate's types: what [`save`](super::save) is handed, and what
//! [`get`](super::get) and [`list`](super::list) hand back.

use std::fmt;
use std::str::FromStr;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::domain::reconcile::Amounts;
use crate::error::{CoreError, Result};
use crate::ids::{CategoryId, LineItemId, LocationId, MerchantId, SplitId, TxnId};
use crate::money::Money;

/// How much detail a transaction records.
///
/// Stored as the lowercase text the schema's `CHECK (… IN ('grouped',
/// 'itemized'))` accepts, so the database and the enum cannot drift apart.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DetailLevel {
    /// One row per category. The default, and what most receipts deserve.
    #[default]
    Grouped,
    /// Every line of the receipt, inside its split.
    Itemized,
}

impl DetailLevel {
    /// The exact text stored in the database.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            DetailLevel::Grouped => "grouped",
            DetailLevel::Itemized => "itemized",
        }
    }
}

impl fmt::Display for DetailLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DetailLevel {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self> {
        let t = s.trim();
        if t.eq_ignore_ascii_case("grouped") {
            Ok(DetailLevel::Grouped)
        } else if t.eq_ignore_ascii_case("itemized") {
            Ok(DetailLevel::Itemized)
        } else {
            Err(CoreError::Invalid(format!(
                "`{s}` is not a detail level (expected `grouped` or `itemized`)"
            )))
        }
    }
}

/// One line of a receipt, as handed to [`save`](super::save).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineItemRecord {
    /// Ignored on write — see [`SplitRecord::id`].
    pub id: Option<LineItemId>,
    /// Reused when `Some`, so a round-tripped item keeps its cross-device
    /// identity through an edit.
    pub uuid: Option<String>,
    pub description: String,
    /// Thousandths of a unit, so 1.5 lb of apples is `1_500`. Integer,
    /// because a `REAL` quantity times a price is how you get `$3.9299999`.
    pub quantity_milli: i64,
    pub unit_price: Option<Money>,
    pub subtotal: Money,
    pub tax: Money,
    /// `subtotal + tax`.
    pub amount: Money,
    /// Per-item category override; `None` means "same as the split".
    pub category_id: Option<CategoryId>,
    pub is_taxable: bool,
    /// `0` asks [`save`](super::save) for the sparse default (100, 200,
    /// 300 …).
    pub sort_order: i64,
    pub notes: Option<String>,
}

/// One category's share of a transaction, as handed to [`save`](super::save).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitRecord {
    /// Accepted and **ignored**: [`save`](super::save) replaces the whole
    /// aggregate, so splits always get fresh rowids. The field exists so a
    /// loaded transaction can round-trip through these types without the
    /// caller having to strip it. Stable identity is the `uuid`; a rowid is
    /// local to one database file anyway.
    pub id: Option<SplitId>,
    /// Reused when `Some`, minted otherwise.
    pub uuid: Option<String>,
    pub category_id: CategoryId,
    pub subtotal: Money,
    pub tax: Money,
    /// `subtotal + tax`.
    pub amount: Money,
    /// `0` asks [`save`](super::save) for the sparse default (100, 200,
    /// 300 …).
    pub sort_order: i64,
    pub notes: Option<String>,
    pub line_items: Vec<LineItemRecord>,
}

/// A whole transaction aggregate, ready to be written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTransaction {
    /// `None` inserts. `Some(id)` **replaces** that transaction's aggregate in
    /// place, keeping its uuid and `created_at`.
    pub id: Option<TxnId>,
    pub txn_date: NaiveDate,
    pub merchant_id: Option<MerchantId>,
    pub location_id: Option<LocationId>,
    pub amounts: Amounts,
    /// The rate actually used at entry time, kept per row: the location's rate
    /// changes, and last year's receipt must not change with it.
    pub tax_rate_ppm: Option<u32>,
    pub detail_level: DetailLevel,
    pub needs_review: bool,
    pub notes: Option<String>,
    pub splits: Vec<SplitRecord>,
}

/// A line item as loaded from the database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedLineItem {
    pub id: LineItemId,
    pub uuid: String,
    pub description: String,
    pub quantity_milli: i64,
    pub unit_price: Option<Money>,
    pub subtotal: Money,
    pub tax: Money,
    pub amount: Money,
    pub category_id: Option<CategoryId>,
    /// `None` when the item has no category override of its own.
    pub category_name: Option<String>,
    pub is_taxable: bool,
    pub sort_order: i64,
    pub notes: Option<String>,
}

/// A split as loaded from the database, with its category names joined in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedSplit {
    pub id: SplitId,
    pub uuid: String,
    pub category_id: CategoryId,
    pub category_name: String,
    pub group_name: String,
    pub subtotal: Money,
    pub tax: Money,
    pub amount: Money,
    pub sort_order: i64,
    pub notes: Option<String>,
    pub line_items: Vec<LoadedLineItem>,
}

/// A whole transaction aggregate as loaded from the database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Txn {
    pub id: TxnId,
    pub uuid: String,
    pub txn_date: NaiveDate,
    pub merchant_id: Option<MerchantId>,
    pub merchant_name: Option<String>,
    pub location_id: Option<LocationId>,
    pub location_name: Option<String>,
    pub subtotal: Money,
    pub tax: Money,
    pub total: Money,
    /// True only when the tax was computed rather than read off the receipt.
    /// Surfaced in the UI and exported, because an estimate that silently
    /// looks like a fact is worse than no estimate.
    pub tax_is_estimated: bool,
    pub tax_rate_ppm: Option<u32>,
    pub detail_level: DetailLevel,
    pub needs_review: bool,
    pub notes: Option<String>,
    pub archived: bool,
    pub splits: Vec<LoadedSplit>,
}

impl Txn {
    /// The amounts of this transaction, in the shape the domain calculations
    /// take. Used to re-plan splits over an existing receipt without ever
    /// recomputing its tax.
    #[must_use]
    pub fn amounts(&self) -> Amounts {
        Amounts {
            subtotal: self.subtotal,
            tax: self.tax,
            total: self.total,
            tax_is_estimated: self.tax_is_estimated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_level_round_trips_through_text_and_sql() {
        assert_eq!(DetailLevel::default(), DetailLevel::Grouped);
        assert_eq!(DetailLevel::Grouped.to_string(), "grouped");
        assert_eq!(DetailLevel::Itemized.to_string(), "itemized");
        assert_eq!(
            "ITEMIZED".parse::<DetailLevel>().unwrap(),
            DetailLevel::Itemized
        );
        assert_eq!(
            " grouped ".parse::<DetailLevel>().unwrap(),
            DetailLevel::Grouped
        );
        assert!(matches!(
            "loose".parse::<DetailLevel>(),
            Err(CoreError::Invalid(_))
        ));
    }
}

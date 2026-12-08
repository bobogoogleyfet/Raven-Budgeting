//! The transaction aggregate: `txn` → `txn_split` → `line_item`.
//!
//! # One model at two detail levels, not two modes
//!
//! "Grouped" is a split with no line items; "itemized" is a split expanded
//! into them. Every report reads `txn_split` and is indifferent to which the
//! user chose, so adding itemization later never became a second code path.
//!
//! # This module owns every write to those three tables
//!
//! [`save`] is the only function in the workspace that inserts, updates or
//! deletes a `txn`, `txn_split` or `line_item` row. See the module docs of
//! [`crate::repo`] for why that is load-bearing rather than tidy.
//!
//! # Layout
//!
//! The aggregate's types live in `model`, the filter and its SQL in `filter`,
//! row mapping and hydration in `rows`, every read in `query`, and the write
//! path in `write`. Callers see none of that: everything public is re-exported
//! here, so `repo::transactions::save` is the only name there is.

mod filter;
mod model;
mod query;
mod rows;
#[cfg(test)]
mod test_support;
mod write;

pub use filter::{TxnFilter, TxnSort};
pub use model::{
    DetailLevel, LineItemRecord, LoadedLineItem, LoadedSplit, NewTransaction, SplitRecord, Txn,
};
pub use query::{
    FilterValue, FilterValues, TxnTotals, count, filter_values, get, last_for_merchant, list,
    spend_by_category_month, totals,
};
pub use write::{archive, delete, save};

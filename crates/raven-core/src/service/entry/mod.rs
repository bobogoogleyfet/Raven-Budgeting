//! Transaction entry: draft → preview → saved aggregate.
//!
//! # Preview and save run the same code
//!
//! [`save_transaction`] is [`preview_transaction`] plus a write. Not "roughly
//! the same logic" — literally the same call, with the preview's numbers
//! persisted verbatim. A UI that shows one set of numbers and stores another
//! is the failure mode this arrangement makes impossible, and it is the reason
//! the preview carries `blockers` rather than the save re-deriving them.
//!
//! # Nothing here reads the clock
//!
//! `txn_date` arrives in the draft and `now` arrives as an ISO-8601 string,
//! because a frontend knows the user's timezone and the core does not — and
//! because a function that reads the clock cannot be tested without mocking
//! one.
//!
//! # Layout
//!
//! What the entry screen prefills from lives in `context`; the total-first
//! draft is resolved in `preview` and persisted in `save`; the receipt entered
//! as per-category subtotals has `subtotals` to itself; the checkout-line path
//! and the inbox it feeds are `inbox`; and `repeat` builds a draft from the
//! last receipt. Everything public is re-exported here, so callers name
//! `service::entry::save_transaction` and never the file it is in.

mod context;
mod inbox;
mod preview;
mod repeat;
mod save;
mod subtotals;
#[cfg(test)]
mod test_support;

pub use context::{CategoryRate, EntryContext, category_rates, entry_context};
pub use inbox::{categorize, needs_categorizing, quick_add};
pub use preview::{
    TransactionDraft, TransactionPreview, preview_transaction, preview_transaction_with_rate,
};
pub use repeat::repeat_last;
pub use save::{save_transaction, save_transaction_with_rate};
pub use subtotals::{SubtotalDraft, SubtotalRow, preview_subtotals, save_subtotals};

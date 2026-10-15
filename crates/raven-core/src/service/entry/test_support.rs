//! Builders shared by the unit tests of every submodule.

use chrono::NaiveDate;

use crate::db::{Db, seed_defaults};
use crate::domain::reconcile::AmountEntry;
use crate::domain::splits::{SplitAmount, SplitDraft};
use crate::money::Money;
use crate::repo::categories;

use super::TransactionDraft;

pub(super) const NOW: &str = "2026-08-12T18:30:00.000Z";

pub(super) fn m(cents: i64) -> Money {
    Money::from_cents(cents)
}

pub(super) fn date(s: &str) -> NaiveDate {
    s.parse().expect("valid date")
}

pub(super) fn seeded() -> Db {
    let db = Db::open_in_memory().expect("in-memory db");
    seed_defaults(&db).expect("seed");
    db
}

pub(super) fn draft(total: i64) -> TransactionDraft {
    TransactionDraft {
        id: None,
        txn_date: date("2026-08-12"),
        merchant: None,
        location: None,
        entry: AmountEntry::total_only(m(total)),
        splits: Vec::new(),
        detail_level: None,
        notes: None,
        needs_review: false,
        remember_defaults: false,
    }
}

pub(super) fn split_for(db: &Db, category: &str, amount: SplitAmount) -> SplitDraft {
    SplitDraft {
        id: None,
        category_id: Some(categories::resolve(db, category).expect("category").id),
        amount,
        note: None,
        line_items: Vec::new(),
    }
}

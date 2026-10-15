//! Builders shared by the unit tests of every submodule.

use chrono::NaiveDate;

use crate::db::{Db, seed_defaults};
use crate::domain::reconcile::Amounts;
use crate::ids::CategoryId;
use crate::money::Money;

use super::{DetailLevel, LineItemRecord, NewTransaction, SplitRecord};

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

pub(super) fn split(category: CategoryId, subtotal: i64, tax: i64) -> SplitRecord {
    SplitRecord {
        id: None,
        uuid: None,
        category_id: category,
        subtotal: m(subtotal),
        tax: m(tax),
        amount: m(subtotal + tax),
        sort_order: 0,
        notes: None,
        line_items: Vec::new(),
    }
}

pub(super) fn item(description: &str, subtotal: i64, tax: i64) -> LineItemRecord {
    LineItemRecord {
        id: None,
        uuid: None,
        description: description.to_string(),
        quantity_milli: 1_000,
        unit_price: Some(m(subtotal)),
        subtotal: m(subtotal),
        tax: m(tax),
        amount: m(subtotal + tax),
        category_id: None,
        is_taxable: true,
        sort_order: 0,
        notes: None,
    }
}

pub(super) fn draft(splits: Vec<SplitRecord>) -> NewTransaction {
    let subtotal: Money = splits.iter().map(|s| s.subtotal).sum();
    let tax: Money = splits.iter().map(|s| s.tax).sum();
    NewTransaction {
        id: None,
        txn_date: date("2026-08-12"),
        merchant_id: None,
        location_id: None,
        amounts: Amounts {
            subtotal,
            tax,
            total: subtotal + tax,
            tax_is_estimated: false,
        },
        tax_rate_ppm: None,
        detail_level: DetailLevel::Grouped,
        needs_review: false,
        notes: None,
        splits,
    }
}

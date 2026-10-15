//! Row mapping and hydration: `txn`, `txn_split` and `line_item` rows back
//! into one [`Txn`] per receipt.

use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{Row, params_from_iter};

use crate::db::Db;
use crate::error::Result;
use crate::ids::{SplitId, TxnId};
use crate::repo::placeholders;

use super::{LoadedLineItem, LoadedSplit, Txn};

pub(super) const SELECT_TXN: &str = "SELECT t.id, t.uuid, t.txn_date, t.merchant_id, m.name,
                                 t.location_id, l.name, t.subtotal_cents, t.tax_cents,
                                 t.total_cents, t.tax_is_estimated, t.tax_rate_ppm,
                                 t.detail_level, t.needs_review, t.notes,
                                 t.archived_at IS NOT NULL
                            FROM txn t
                            LEFT JOIN merchant m ON m.id = t.merchant_id
                            LEFT JOIN location l ON l.id = t.location_id";

const SELECT_SPLIT: &str = "SELECT s.id, s.uuid, s.txn_id, s.category_id, c.name, g.name,
                                   s.subtotal_cents, s.tax_cents, s.amount_cents,
                                   s.sort_order, s.notes
                              FROM txn_split s
                              JOIN category c ON c.id = s.category_id
                              JOIN category_group g ON g.id = c.group_id";

const SELECT_ITEM: &str = "SELECT li.id, li.uuid, li.split_id, li.description, li.quantity_milli,
                                  li.unit_price_cents, li.subtotal_cents, li.tax_cents,
                                  li.amount_cents, li.category_id, c.name, li.is_taxable,
                                  li.sort_order, li.notes
                             FROM line_item li
                             LEFT JOIN category c ON c.id = li.category_id";

pub(super) fn map_txn(row: &Row<'_>) -> rusqlite::Result<Txn> {
    Ok(Txn {
        id: row.get(0)?,
        uuid: row.get(1)?,
        txn_date: row.get(2)?,
        merchant_id: row.get(3)?,
        merchant_name: row.get(4)?,
        location_id: row.get(5)?,
        location_name: row.get(6)?,
        subtotal: row.get(7)?,
        tax: row.get(8)?,
        total: row.get(9)?,
        tax_is_estimated: row.get(10)?,
        tax_rate_ppm: row.get(11)?,
        detail_level: row.get(12)?,
        needs_review: row.get(13)?,
        notes: row.get(14)?,
        archived: row.get(15)?,
        splits: Vec::new(),
    })
}

/// Returns the owning `txn_id` alongside the split, so the caller can group
/// without a second query.
fn map_split(row: &Row<'_>) -> rusqlite::Result<(TxnId, LoadedSplit)> {
    Ok((
        row.get(2)?,
        LoadedSplit {
            id: row.get(0)?,
            uuid: row.get(1)?,
            category_id: row.get(3)?,
            category_name: row.get(4)?,
            group_name: row.get(5)?,
            subtotal: row.get(6)?,
            tax: row.get(7)?,
            amount: row.get(8)?,
            sort_order: row.get(9)?,
            notes: row.get(10)?,
            line_items: Vec::new(),
        },
    ))
}

fn map_item(row: &Row<'_>) -> rusqlite::Result<(SplitId, LoadedLineItem)> {
    Ok((
        row.get(2)?,
        LoadedLineItem {
            id: row.get(0)?,
            uuid: row.get(1)?,
            description: row.get(3)?,
            quantity_milli: row.get(4)?,
            unit_price: row.get(5)?,
            subtotal: row.get(6)?,
            tax: row.get(7)?,
            amount: row.get(8)?,
            category_id: row.get(9)?,
            category_name: row.get(10)?,
            is_taxable: row.get(11)?,
            sort_order: row.get(12)?,
            notes: row.get(13)?,
        },
    ))
}

/// Attach splits and line items to already-loaded transactions.
///
/// **Three queries total, whatever the row count**: one for the transactions,
/// one for all of their splits, one for all of those splits' line items,
/// joined in memory. The obvious alternative — a query per transaction — makes
/// `raven list` over a year of receipts issue a thousand round trips and fall
/// off a cliff exactly when the data becomes worth looking at.
pub(super) fn hydrate(db: &Db, txns: &mut [Txn]) -> Result<()> {
    if txns.is_empty() {
        return Ok(());
    }

    let txn_ids: Vec<Value> = txns.iter().map(|t| Value::Integer(t.id.get())).collect();
    let sql = format!(
        "{SELECT_SPLIT} WHERE s.txn_id IN ({}) ORDER BY s.txn_id, s.sort_order, s.id",
        placeholders(txn_ids.len())
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let split_rows = stmt
        .query_map(params_from_iter(txn_ids.iter()), map_split)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    // Insertion order per key is the ORDER BY order, so splits stay sorted.
    let mut by_txn: HashMap<i64, Vec<LoadedSplit>> = HashMap::new();
    let mut split_ids: Vec<Value> = Vec::with_capacity(split_rows.len());
    for (txn_id, split) in split_rows {
        split_ids.push(Value::Integer(split.id.get()));
        by_txn.entry(txn_id.get()).or_default().push(split);
    }

    if !split_ids.is_empty() {
        let sql = format!(
            "{SELECT_ITEM} WHERE li.split_id IN ({}) ORDER BY li.split_id, li.sort_order, li.id",
            placeholders(split_ids.len())
        );
        let mut stmt = db.conn().prepare(&sql)?;
        let item_rows = stmt
            .query_map(params_from_iter(split_ids.iter()), map_item)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        let mut by_split: HashMap<i64, Vec<LoadedLineItem>> = HashMap::new();
        for (split_id, item) in item_rows {
            by_split.entry(split_id.get()).or_default().push(item);
        }
        for split in by_txn.values_mut().flatten() {
            if let Some(items) = by_split.remove(&split.id.get()) {
                split.line_items = items;
            }
        }
    }

    for txn in txns.iter_mut() {
        txn.splits = by_txn.remove(&txn.id.get()).unwrap_or_default();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::money::Money;
    use crate::repo::categories;
    use crate::repo::transactions::test_support::{date, draft, item, seeded, split};
    use crate::repo::transactions::{DetailLevel, TxnFilter, list, save};

    #[test]
    fn many_transactions_load_their_children_in_one_pass() {
        // `hydrate` fetches every split and every line item of the whole page
        // in one query each, then joins in memory — the N+1 alternative makes
        // `raven list` over a year of receipts issue a thousand round trips.
        // What is asserted here is that the in-memory join lands each child on
        // the right parent, which is the part a bulk fetch can get wrong.
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let fuel = categories::resolve(&db, "Gas").unwrap();

        for day in 1..=10 {
            let mut s = split(groceries.id, 1000 * i64::from(day), 0);
            s.line_items = vec![item(&format!("day {day}"), 1000 * i64::from(day), 0)];
            let mut new = draft(vec![s, split(fuel.id, 500, 0)]);
            new.detail_level = DetailLevel::Itemized;
            new.txn_date = date(&format!("2026-08-{day:02}"));
            save(&db, &new).unwrap();
        }

        let all = list(&db, &TxnFilter::default()).unwrap();
        assert_eq!(all.len(), 10);
        for txn in &all {
            assert_eq!(txn.splits.len(), 2);
            let day = txn.txn_date.format("%-d").to_string();
            assert_eq!(txn.splits[0].line_items.len(), 1);
            assert_eq!(
                txn.splits[0].line_items[0].description,
                format!("day {day}")
            );
            assert_eq!(txn.splits[0].line_items[0].amount, txn.splits[0].amount);
            // The second split has no items, and must not inherit any.
            assert!(txn.splits[1].line_items.is_empty());
            assert_eq!(
                txn.splits.iter().map(|s| s.amount).sum::<Money>(),
                txn.total
            );
        }
    }
}

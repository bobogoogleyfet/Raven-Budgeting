//! The single write path, and the two ways a receipt leaves the list.

use rusqlite::{Transaction, params};

use crate::db::{Db, new_uuid};
use crate::error::{CoreError, Result};
use crate::ids::{SplitId, TxnId};
use crate::money::Money;
use crate::repo::sparse;

use super::{NewTransaction, SplitRecord};

/// Write a whole transaction aggregate, inserting or replacing it.
///
/// # Why this deletes and re-inserts instead of diffing
///
/// A diffing write path updates the splits that changed, inserts the new ones
/// and deletes the removed ones — and between any two of those statements the
/// aggregate is *half replaced*: the splits no longer sum to the total. Inside
/// one SQLite transaction no other connection can observe that, but the
/// deferred consequence is worse: nothing in the database can prove the diff
/// was complete. The two aggregate invariants
/// (`SUM(txn_split.amount_cents) = txn.total_cents`,
/// `SUM(line_item.amount_cents) = txn_split.amount_cents`) cannot be CHECK
/// constraints, because CHECK is evaluated per row and cannot aggregate; and a
/// trigger that re-sums fires after the *first* split of a two-split receipt
/// and rejects a legal edit, since SQLite has no deferred triggers. So the
/// invariants are held by construction: this function computes the complete
/// new set of children and swaps it in atomically. A partial write is not
/// something we detect — it is something that cannot be expressed.
///
/// Everything that can be checked is checked **before** the transaction opens,
/// so a rejected receipt never costs a rollback and the error names the
/// arithmetic rather than a constraint name.
///
/// # Ordering
///
/// A split's `sort_order` is used when non-zero, and otherwise assigned
/// sparsely (100, 200, 300 …) from its position, matching the schema's
/// convention so a later drag-reorder rewrites one row. Line items work the
/// same way.
pub fn save(db: &Db, new: &NewTransaction) -> Result<TxnId> {
    validate(new)?;

    let id = db.with_tx(|tx| {
        let id = match new.id {
            Some(id) => {
                update_header(tx, id, new)?;
                // Line items cascade with their splits (ON DELETE CASCADE), so
                // this one statement clears the entire child set.
                tx.execute("DELETE FROM txn_split WHERE txn_id = ?1", params![id])?;
                id
            }
            None => insert_header(tx, new)?,
        };

        for (index, split) in new.splits.iter().enumerate() {
            insert_split(tx, id, index, split)?;
        }
        Ok(id)
    })?;

    #[cfg(debug_assertions)]
    {
        // The audit that turns "single write path" from a comment into a
        // checkable claim: if this function ever writes an aggregate that does
        // not add up, the very next debug run of any test that saves will say
        // so, naming the violation.
        //
        // Debug only, and errors only. It is O(table), so it must not run in a
        // release build; and the warning-severity findings (a split on a
        // category the user has since archived, an itemized transaction the
        // user has not itemized yet) are legitimate states that `save` is
        // required to allow, so asserting on them would turn documented
        // behaviour into a panic.
        let broken: Vec<String> = crate::db::check_all(db)?
            .into_iter()
            .filter(|v| v.severity() == crate::db::Severity::Error)
            .map(|v| v.to_string())
            .collect();
        debug_assert!(
            broken.is_empty(),
            "save left the database inconsistent: {}",
            broken.join("; ")
        );
    }

    Ok(id)
}

/// Everything checkable, checked before a single row is written.
///
/// The three sums are verified **separately**. Checking only the total would
/// admit a split that overstates its subtotal by exactly what it understates
/// its tax: every row-local CHECK still passes, the transaction still
/// balances, and per-category tax in the export is silently wrong. That is
/// precisely the damage [`crate::db::integrity::check_all`] reports as
/// `SplitTaxSumMismatch`, and `save` exists to make it unreachable.
fn validate(new: &NewTransaction) -> Result<()> {
    if new.splits.is_empty() {
        return Err(CoreError::Invalid(format!(
            "a transaction for {} has no splits; every amount must belong to a category",
            new.amounts.total.to_display_string()
        )));
    }
    if !new.amounts.is_consistent() {
        return Err(CoreError::Invalid(format!(
            "amounts do not balance: subtotal {} + tax {} is {}, but the total is {}",
            new.amounts.subtotal.to_display_string(),
            new.amounts.tax.to_display_string(),
            new.amounts
                .subtotal
                .checked_add(new.amounts.tax)
                .map_or_else(|| "an overflow".to_string(), Money::to_display_string),
            new.amounts.total.to_display_string()
        )));
    }

    let subtotal = sum(new.splits.iter().map(|s| s.subtotal), "split subtotals")?;
    let tax = sum(new.splits.iter().map(|s| s.tax), "split taxes")?;
    let amount = sum(new.splits.iter().map(|s| s.amount), "split amounts")?;
    check_equal("split subtotals", new.amounts.subtotal, subtotal)?;
    check_equal("split taxes", new.amounts.tax, tax)?;
    check_equal("split amounts", new.amounts.total, amount)?;

    for (index, split) in new.splits.iter().enumerate() {
        let n = index + 1;
        check_equal(
            &format!("split {n} (subtotal + tax)"),
            split.amount,
            split
                .subtotal
                .checked_add(split.tax)
                .ok_or_else(|| CoreError::Invalid(format!("split {n} overflowed")))?,
        )?;

        if split.line_items.is_empty() {
            continue;
        }
        let items = sum(
            split.line_items.iter().map(|li| li.amount),
            &format!("split {n} line items"),
        )?;
        check_equal(&format!("split {n} line items"), split.amount, items)?;

        for (item_index, item) in split.line_items.iter().enumerate() {
            let li = item_index + 1;
            check_equal(
                &format!("split {n} item {li} (subtotal + tax)"),
                item.amount,
                item.subtotal
                    .checked_add(item.tax)
                    .ok_or_else(|| CoreError::Invalid(format!("split {n} item {li} overflowed")))?,
            )?;
            if item.quantity_milli <= 0 {
                return Err(CoreError::Invalid(format!(
                    "split {n} item {li} has quantity {}; quantities are thousandths of a unit \
                     and must be positive",
                    item.quantity_milli
                )));
            }
            if item.description.trim().is_empty() {
                return Err(CoreError::Invalid(format!(
                    "split {n} item {li} has no description"
                )));
            }
        }
    }

    if let Some(ppm) = new.tax_rate_ppm
        && ppm > 1_000_000
    {
        return Err(CoreError::Invalid(format!(
            "tax rate {ppm} ppm is above 100% (1000000 ppm)"
        )));
    }

    Ok(())
}

fn sum(mut values: impl Iterator<Item = Money>, what: &str) -> Result<Money> {
    values.try_fold(Money::ZERO, |acc, m| {
        acc.checked_add(m)
            .ok_or_else(|| CoreError::Invalid(format!("{what} overflowed")))
    })
}

fn check_equal(what: &str, expected: Money, actual: Money) -> Result<()> {
    if expected == actual {
        return Ok(());
    }
    Err(CoreError::Invalid(format!(
        "{what} come to {}, but {} was expected (off by {})",
        actual.to_display_string(),
        expected.to_display_string(),
        actual.saturating_sub(expected).to_display_string()
    )))
}

fn insert_header(tx: &Transaction<'_>, new: &NewTransaction) -> Result<TxnId> {
    tx.execute(
        "INSERT INTO txn (uuid, txn_date, merchant_id, location_id,
                          subtotal_cents, tax_cents, total_cents,
                          tax_is_estimated, tax_rate_ppm, detail_level,
                          needs_review, notes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            new_uuid(),
            new.txn_date,
            new.merchant_id,
            new.location_id,
            new.amounts.subtotal,
            new.amounts.tax,
            new.amounts.total,
            new.amounts.tax_is_estimated,
            new.tax_rate_ppm,
            new.detail_level,
            new.needs_review,
            new.notes,
        ],
    )?;
    Ok(TxnId::new(tx.last_insert_rowid()))
}

/// `uuid` and `created_at` are deliberately absent from the SET list: the
/// aggregate is being replaced, but it is still the same receipt, and its
/// cross-device identity and creation time must survive an edit.
fn update_header(tx: &Transaction<'_>, id: TxnId, new: &NewTransaction) -> Result<()> {
    let changed = tx.execute(
        "UPDATE txn
            SET txn_date         = ?2,
                merchant_id      = ?3,
                location_id      = ?4,
                subtotal_cents   = ?5,
                tax_cents        = ?6,
                total_cents      = ?7,
                tax_is_estimated = ?8,
                tax_rate_ppm     = ?9,
                detail_level     = ?10,
                needs_review     = ?11,
                notes            = ?12,
                updated_at       = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?1",
        params![
            id,
            new.txn_date,
            new.merchant_id,
            new.location_id,
            new.amounts.subtotal,
            new.amounts.tax,
            new.amounts.total,
            new.amounts.tax_is_estimated,
            new.tax_rate_ppm,
            new.detail_level,
            new.needs_review,
            new.notes,
        ],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound(format!("transaction {id}")));
    }
    Ok(())
}

fn insert_split(
    tx: &Transaction<'_>,
    txn_id: TxnId,
    index: usize,
    split: &SplitRecord,
) -> Result<()> {
    let uuid = split.uuid.clone().unwrap_or_else(new_uuid);
    let sort_order = if split.sort_order == 0 {
        sparse(index)
    } else {
        split.sort_order
    };

    tx.execute(
        "INSERT INTO txn_split (uuid, txn_id, category_id, subtotal_cents,
                                tax_cents, amount_cents, sort_order, notes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            uuid,
            txn_id,
            split.category_id,
            split.subtotal,
            split.tax,
            split.amount,
            sort_order,
            split.notes,
        ],
    )?;
    let split_id = SplitId::new(tx.last_insert_rowid());

    for (item_index, item) in split.line_items.iter().enumerate() {
        let item_uuid = item.uuid.clone().unwrap_or_else(new_uuid);
        let item_sort = if item.sort_order == 0 {
            sparse(item_index)
        } else {
            item.sort_order
        };
        tx.execute(
            "INSERT INTO line_item (uuid, split_id, description, quantity_milli,
                                    unit_price_cents, subtotal_cents, tax_cents,
                                    amount_cents, category_id, is_taxable,
                                    sort_order, notes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                item_uuid,
                split_id,
                item.description.trim(),
                item.quantity_milli,
                item.unit_price,
                item.subtotal,
                item.tax,
                item.amount,
                item.category_id,
                item.is_taxable,
                item_sort,
                item.notes,
            ],
        )?;
    }
    Ok(())
}

/// Delete a transaction: gone from every list, total and report, on this
/// device and, through sync, on every other.
///
/// # Why this archives rather than removing the row
///
/// It used to be a real `DELETE`, splits and line items with it. Locally that
/// was indistinguishable from this, since everything that reads transactions
/// leaves archived ones out. But sync sends rows, and a row that no longer
/// exists has nothing to send: the other devices never heard of the delete and
/// kept the receipt — a transfer deleted on the phone stayed in the browser,
/// counted in every total there. Archiving is an ordinary update, so it is
/// logged and sent like any other edit, and the receipt disappears everywhere.
///
/// The receipt is still the history, so the reason to delete one has not
/// changed — a duplicate, a typo saved twice, a test entry — and neither has
/// the outcome the user sees: it is no longer anywhere they look.
///
/// Deleting something already gone is [`CoreError::NotFound`] rather than a
/// silent success: two windows open on one database is a normal thing, and
/// "that receipt is no longer there" is worth saying.
pub fn delete(db: &Db, id: TxnId) -> Result<()> {
    let removed = db.conn().execute(
        "UPDATE txn
            SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                updated_at  = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?1 AND archived_at IS NULL",
        params![id],
    )?;
    if removed == 0 {
        return Err(CoreError::NotFound(format!("transaction {id}")));
    }
    Ok(())
}

/// Soft-delete a transaction. Idempotent, and the original archive time
/// survives a second call — "when was this deleted" must not drift every time
/// someone re-runs a script.
pub fn archive(db: &Db, id: TxnId) -> Result<()> {
    db.conn().execute(
        "UPDATE txn
            SET archived_at = COALESCE(archived_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
                updated_at  = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::reconcile::Amounts;
    use crate::repo::transactions::test_support::{date, draft, item, m, seeded, split};
    use crate::repo::transactions::{DetailLevel, TxnFilter, count, get, list};
    use crate::repo::{categories, locations, merchants};

    #[test]
    fn a_saved_transaction_loads_back_identically() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let household = categories::resolve(&db, "Household").unwrap();
        let store = merchants::get_or_create(&db, "H-E-B").unwrap();
        let home = locations::home(&db).unwrap().unwrap();

        let mut new = draft(vec![
            split(groceries.id, 3000, 0),
            split(household.id, 2000, 419),
        ]);
        new.merchant_id = Some(store.id);
        new.location_id = Some(home.id);
        new.tax_rate_ppm = Some(83_750);
        new.notes = Some("weekly shop".to_string());

        let id = save(&db, &new).unwrap();
        let got = get(&db, id).unwrap();

        assert_eq!(got.txn_date, date("2026-08-12"));
        assert_eq!(got.merchant_name.as_deref(), Some("H-E-B"));
        assert_eq!(got.location_name.as_deref(), Some("Home"));
        assert_eq!(got.total, m(5419));
        assert_eq!(got.tax, m(419));
        assert!(!got.tax_is_estimated);
        assert_eq!(got.tax_rate_ppm, Some(83_750));
        assert_eq!(got.notes.as_deref(), Some("weekly shop"));
        assert!(!got.archived);

        assert_eq!(got.splits.len(), 2);
        assert_eq!(got.splits[0].category_name, "Groceries");
        assert_eq!(got.splits[0].group_name, "Frequent");
        // Sparse ordering, assigned from position.
        assert_eq!(got.splits[0].sort_order, 100);
        assert_eq!(got.splits[1].sort_order, 200);
        assert_eq!(
            got.splits.iter().map(|s| s.amount).sum::<Money>(),
            got.total
        );
    }

    #[test]
    fn saving_over_a_transaction_replaces_its_children_wholesale() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let fuel = categories::resolve(&db, "Gas").unwrap();

        let id = save(&db, &draft(vec![split(groceries.id, 5000, 0)])).unwrap();
        let first = get(&db, id).unwrap();

        let mut edited = draft(vec![split(fuel.id, 2500, 0), split(groceries.id, 2500, 0)]);
        edited.id = Some(id);
        assert_eq!(save(&db, &edited).unwrap(), id);

        let after = get(&db, id).unwrap();
        assert_eq!(after.uuid, first.uuid, "identity survives an edit");
        assert_eq!(after.splits.len(), 2);
        assert_eq!(after.splits[0].category_name, "Gas");
        // The old split row is gone rather than orphaned.
        let rows: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM txn_split", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 2);
        assert!(crate::db::check_all(&db).unwrap().is_empty());
    }

    #[test]
    fn line_items_are_stored_and_cascade_with_their_split() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let mut s = split(groceries.id, 1000, 0);
        s.line_items = vec![item("Milk", 349, 0), item("Bread", 651, 0)];
        let mut new = draft(vec![s]);
        new.detail_level = DetailLevel::Itemized;

        let id = save(&db, &new).unwrap();
        let got = get(&db, id).unwrap();
        assert_eq!(got.detail_level, DetailLevel::Itemized);
        assert_eq!(got.splits[0].line_items.len(), 2);
        assert_eq!(got.splits[0].line_items[0].description, "Milk");
        assert_eq!(got.splits[0].line_items[0].sort_order, 100);
        assert_eq!(got.splits[0].line_items[1].sort_order, 200);

        // Replacing the aggregate drops the items with their split.
        let mut edited = draft(vec![split(groceries.id, 1000, 0)]);
        edited.id = Some(id);
        save(&db, &edited).unwrap();
        let items: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM line_item", [], |r| r.get(0))
            .unwrap();
        assert_eq!(items, 0);
    }

    #[test]
    fn a_split_that_moves_money_between_subtotal_and_tax_is_refused() {
        // The blind spot a total-only check would have: the amounts still sum
        // to the total, but per-category tax would be wrong in the export.
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let mut new = draft(vec![split(groceries.id, 5000, 419)]);
        new.splits[0].subtotal = m(5419);
        new.splits[0].tax = Money::ZERO;

        let err = save(&db, &new).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("split subtotals"), "{msg}");
        assert!(msg.contains("$54.19") && msg.contains("$50.00"), "{msg}");
        assert!(matches!(err, CoreError::Invalid(_)));
        // Nothing was written.
        assert_eq!(count(&db, &TxnFilter::default()).unwrap(), 0);
    }

    #[test]
    fn the_other_refusals_all_name_their_numbers() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();

        // No splits at all.
        let mut empty = draft(vec![]);
        empty.amounts = Amounts {
            subtotal: m(100),
            tax: Money::ZERO,
            total: m(100),
            tax_is_estimated: false,
        };
        assert!(save(&db, &empty).unwrap_err().to_string().contains("$1.00"));

        // Splits that do not add up to the total.
        let mut short = draft(vec![split(groceries.id, 1000, 0)]);
        short.amounts.total = m(2000);
        short.amounts.subtotal = m(2000);
        let msg = save(&db, &short).unwrap_err().to_string();
        assert!(msg.contains("$10.00") && msg.contains("$20.00"), "{msg}");

        // Two splits whose errors cancel in every total but which do not
        // balance row by row. The schema CHECK would refuse this too; the
        // point of catching it here is that "split 1" beats "CHECK constraint
        // failed" by a mile.
        let mut bad = draft(vec![
            split(groceries.id, 600, 0),
            split(groceries.id, 400, 0),
        ]);
        bad.splits[0].amount = m(700);
        bad.splits[1].amount = m(300);
        let msg = save(&db, &bad).unwrap_err().to_string();
        assert!(msg.contains("split 1") && msg.contains("$7.00"), "{msg}");

        // Line items that do not add up to their split.
        let mut items = draft(vec![split(groceries.id, 1000, 0)]);
        items.splits[0].line_items = vec![item("Milk", 349, 0)];
        assert!(
            save(&db, &items)
                .unwrap_err()
                .to_string()
                .contains("line items")
        );

        // Nonsense line items.
        let mut zero_qty = draft(vec![split(groceries.id, 1000, 0)]);
        zero_qty.splits[0].line_items = vec![item("Milk", 1000, 0)];
        zero_qty.splits[0].line_items[0].quantity_milli = 0;
        assert!(
            save(&db, &zero_qty)
                .unwrap_err()
                .to_string()
                .contains("quantity")
        );

        let mut blank = draft(vec![split(groceries.id, 1000, 0)]);
        blank.splits[0].line_items = vec![item("   ", 1000, 0)];
        assert!(
            save(&db, &blank)
                .unwrap_err()
                .to_string()
                .contains("description")
        );

        // An impossible rate.
        let mut rate = draft(vec![split(groceries.id, 1000, 0)]);
        rate.tax_rate_ppm = Some(1_000_001);
        assert!(save(&db, &rate).unwrap_err().to_string().contains("100%"));

        assert_eq!(count(&db, &TxnFilter::default()).unwrap(), 0);
    }

    #[test]
    fn updating_a_transaction_that_does_not_exist_is_not_found() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let mut new = draft(vec![split(groceries.id, 1000, 0)]);
        new.id = Some(TxnId::new(999));
        assert!(matches!(save(&db, &new), Err(CoreError::NotFound(_))));
        assert!(matches!(
            get(&db, TxnId::new(999)),
            Err(CoreError::NotFound(_))
        ));
    }

    #[test]
    fn archiving_hides_a_transaction_without_deleting_it() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let id = save(&db, &draft(vec![split(groceries.id, 1000, 0)])).unwrap();

        archive(&db, id).unwrap();
        let archived_at: String = db
            .conn()
            .query_row(
                "SELECT archived_at FROM txn WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        // Idempotent, and the first archive time survives.
        archive(&db, id).unwrap();
        let again: String = db
            .conn()
            .query_row(
                "SELECT archived_at FROM txn WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived_at, again);

        assert!(list(&db, &TxnFilter::default()).unwrap().is_empty());
        assert_eq!(
            list(
                &db,
                &TxnFilter {
                    include_archived: true,
                    ..TxnFilter::default()
                }
            )
            .unwrap()
            .len(),
            1
        );
        assert!(get(&db, id).is_ok());
        // Archiving something that is not there is not an error worth raising.
        archive(&db, TxnId::new(999)).unwrap();
    }

    #[test]
    fn a_reused_split_uuid_survives_the_replacement() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let id = save(&db, &draft(vec![split(groceries.id, 1000, 0)])).unwrap();
        let loaded = get(&db, id).unwrap();
        let uuid = loaded.splits[0].uuid.clone();

        let mut edited = draft(vec![split(groceries.id, 2000, 0)]);
        edited.id = Some(id);
        edited.splits[0].uuid = Some(uuid.clone());
        save(&db, &edited).unwrap();

        assert_eq!(get(&db, id).unwrap().splits[0].uuid, uuid);
    }

    #[test]
    fn explicit_sort_orders_are_honoured() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let fuel = categories::resolve(&db, "Gas").unwrap();
        let mut new = draft(vec![split(groceries.id, 1000, 0), split(fuel.id, 1000, 0)]);
        new.splits[0].sort_order = 500;
        new.splits[1].sort_order = 250;

        let id = save(&db, &new).unwrap();
        let got = get(&db, id).unwrap();
        assert_eq!(got.splits[0].category_name, "Gas");
        assert_eq!(got.splits[0].sort_order, 250);
        assert_eq!(got.splits[1].sort_order, 500);
    }
}

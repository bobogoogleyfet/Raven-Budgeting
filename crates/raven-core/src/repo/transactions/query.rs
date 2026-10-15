//! Every read of the aggregate: one receipt, a filtered page, its count and
//! its total, the values a filter menu offers, and spending by category and
//! month.

use std::collections::BTreeMap;

use rusqlite::{params, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::error::{CoreError, Result};
use crate::ids::{CategoryId, MerchantId, TxnId};
use crate::money::Money;
use crate::time::{MonthRange, YearMonth};

use super::filter::{date_value, push_window};
use super::rows::{SELECT_TXN, hydrate, map_txn};
use super::{Txn, TxnFilter};

/// One transaction, splits and line items included.
pub fn get(db: &Db, id: TxnId) -> Result<Txn> {
    let sql = format!("{SELECT_TXN} WHERE t.id = ?1");
    let mut stmt = db.conn().prepare(&sql)?;
    let mut txns = stmt
        .query_map(params![id], map_txn)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    if txns.is_empty() {
        return Err(CoreError::NotFound(format!("transaction {id}")));
    }
    hydrate(db, &mut txns)?;
    txns.pop()
        .ok_or_else(|| CoreError::NotFound(format!("transaction {id}")))
}

/// Matching transactions, newest first, splits and line items included.
///
/// Ties on `txn_date` break by id descending, so "the most recent" is
/// well-defined for the several receipts a day a real user enters.
pub fn list(db: &Db, filter: &TxnFilter) -> Result<Vec<Txn>> {
    let (where_sql, mut values) = filter.where_clause();
    let mut sql = format!(
        "{SELECT_TXN} WHERE {where_sql} ORDER BY {}",
        filter.sort.order_by()
    );
    push_window(&mut sql, &mut values, filter);

    let mut stmt = db.conn().prepare(&sql)?;
    let mut txns = stmt
        .query_map(params_from_iter(values.iter()), map_txn)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    hydrate(db, &mut txns)?;
    Ok(txns)
}

/// How many transactions [`list`] would return — **including** the effect of
/// `limit` and `offset`, so the two never disagree about the size of a page.
///
/// This is the size of one page, not the size of the filter. For the latter,
/// and for the money that goes with it, see [`totals`].
pub fn count(db: &Db, filter: &TxnFilter) -> Result<usize> {
    let (where_sql, mut values) = filter.where_clause();
    let mut inner = format!("SELECT t.id FROM txn t WHERE {where_sql}");
    push_window(&mut inner, &mut values, filter);

    let n: i64 = db.conn().query_row(
        &format!("SELECT count(*) FROM ({inner})"),
        params_from_iter(values.iter()),
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(0))
}

/// What a filtered set of transactions comes to, and how many there are.
///
/// The money columns of the expense list, added up. Never a page: see
/// [`totals`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxnTotals {
    pub subtotal: Money,
    pub tax: Money,
    pub total: Money,
    /// Transactions in the sum, so a total can be checked against the count of
    /// the thing it totals.
    pub rows: usize,
}

/// Add up every transaction the filter matches.
///
/// # Why `limit` and `offset` are ignored
///
/// Because the useful number is "everything matching this filter", and it must
/// not change as the user pages. A per-page total would move under a reader who
/// only pressed Next, which looks exactly like a bug — and it answers a
/// question nobody asked, since "what did the fifty receipts I happen to be
/// looking at come to" is an artefact of the page size.
///
/// # Why in SQL
///
/// Adding money is arithmetic, so it belongs to the core rather than to each
/// frontend, and doing it here rather than over the rows [`list`] returns means
/// the sum covers rows no page ever loads. It runs off the same
/// `where_clause` [`count`] uses, so the total and the count can never
/// describe different sets.
pub fn totals(db: &Db, filter: &TxnFilter) -> Result<TxnTotals> {
    let (where_sql, values) = filter.where_clause();
    // `coalesce` because `sum()` over no rows is NULL, and an empty filter is
    // an ordinary thing to ask about — it totals zero, it does not fail.
    let sql = format!(
        "SELECT coalesce(sum(t.subtotal_cents), 0),
                coalesce(sum(t.tax_cents), 0),
                coalesce(sum(t.total_cents), 0),
                count(*)
           FROM txn t
          WHERE {where_sql}"
    );

    let (subtotal, tax, total, rows): (i64, i64, i64, i64) =
        db.conn()
            .query_row(&sql, params_from_iter(values.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;

    Ok(TxnTotals {
        subtotal: Money::from_cents(subtotal),
        tax: Money::from_cents(tax),
        total: Money::from_cents(total),
        rows: usize::try_from(rows).unwrap_or(0),
    })
}

/// One value a column actually holds, for a filter menu to offer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterValue {
    pub id: i64,
    pub name: String,
}

/// What the Store and Categories columns actually contain.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FilterValues {
    pub merchants: Vec<FilterValue>,
    pub categories: Vec<FilterValue>,
    /// Whether any expense has no store — what `quick_add` leaves behind.
    pub any_without_merchant: bool,
}

/// The distinct values present in the list's filterable columns.
///
/// # Why not just list every store and category
///
/// Because a filter menu is a description of the data in front of you. The
/// seed installs two dozen suggested shops and as many categories, and a menu
/// built from those is mostly rows that match nothing — you scroll past
/// Walgreens to reach Costco, having never been to Walgreens. Worse, ticking
/// one off does nothing visible, which reads as a broken control.
///
/// Deliberately unfiltered by the list's own filters: hiding Costco must not
/// remove Costco from the menu that is hiding it, or there would be no way to
/// put it back.
pub fn filter_values(db: &Db) -> Result<FilterValues> {
    let conn = db.conn();

    let mut stmt = conn.prepare(
        "SELECT DISTINCT m.id, m.name
           FROM txn t
           JOIN merchant m ON m.id = t.merchant_id
          WHERE t.archived_at IS NULL
          ORDER BY m.name",
    )?;
    let merchants = stmt
        .query_map([], |row| {
            Ok(FilterValue {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut stmt = conn.prepare(
        "SELECT DISTINCT c.id, c.name
           FROM txn_split s
           JOIN txn t ON t.id = s.txn_id
           JOIN category c ON c.id = s.category_id
          WHERE t.archived_at IS NULL
          ORDER BY c.name",
    )?;
    let categories = stmt
        .query_map([], |row| {
            Ok(FilterValue {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let any_without_merchant: bool = conn.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM txn WHERE merchant_id IS NULL AND archived_at IS NULL
         )",
        [],
        |r| r.get(0),
    )?;

    Ok(FilterValues {
        merchants,
        categories,
        any_without_merchant,
    })
}

/// The merchant's most recent live transaction — the basis of "repeat last
/// receipt".
///
/// A query against `ix_txn_merchant_date`, not a `merchant.last_txn_id`
/// column: SQLite cannot `ALTER TABLE ADD CONSTRAINT`, so a merchant → txn →
/// merchant FK cycle would be a table-creation-order problem forever, and a
/// cached pointer can go stale where an index cannot.
pub fn last_for_merchant(db: &Db, merchant_id: MerchantId) -> Result<Option<Txn>> {
    let filter = TxnFilter {
        merchant_ids: vec![merchant_id],
        limit: Some(1),
        ..TxnFilter::default()
    };
    Ok(list(db, &filter)?.into_iter().next())
}

/// Live spending per category per month, over an inclusive month range.
///
/// The actuals every budget and every report are built from. Three properties
/// are load-bearing:
///
/// * **Aggregated in SQL.** One `GROUP BY` instead of loading a year of
///   receipts and summing them in Rust. A year is thousands of splits and the
///   answer is a few dozen numbers.
/// * **Cash-flow dated, always.** A split is counted in the month its
///   *transaction* falls in, in every reporting basis. Amortization is a
///   presentation transform applied on top of this by
///   [`crate::service::reports`]; nothing rewrites when the money moved.
/// * **Archived transactions are excluded.** `txn_split` has no archived flag
///   of its own — a split has no life apart from its transaction — so the test
///   is on `txn.archived_at`.
///
/// `only` narrows to a single category; `None` returns every category that has
/// any spending in the range. The date bounds are bound as full `YYYY-MM-DD`
/// strings rather than compared with `substr`, so the query still uses
/// `ix_txn_date` instead of scanning the table.
pub fn spend_by_category_month(
    db: &Db,
    range: MonthRange,
    only: Option<CategoryId>,
) -> Result<BTreeMap<CategoryId, BTreeMap<YearMonth, Money>>> {
    if range.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut stmt = db.conn().prepare(
        "SELECT s.category_id, substr(t.txn_date, 1, 7), SUM(s.amount_cents)
           FROM txn_split s
           JOIN txn t ON t.id = s.txn_id
          WHERE t.archived_at IS NULL
            AND t.txn_date >= ?1 AND t.txn_date <= ?2
            AND (?3 IS NULL OR s.category_id = ?3)
          GROUP BY s.category_id, substr(t.txn_date, 1, 7)",
    )?;
    let rows = stmt
        .query_map(
            params![
                date_value(range.start.first_day()),
                date_value(range.end.last_day()),
                only
            ],
            |r| {
                Ok((
                    r.get::<_, CategoryId>(0)?,
                    r.get::<_, YearMonth>(1)?,
                    r.get::<_, Money>(2)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut out: BTreeMap<CategoryId, BTreeMap<YearMonth, Money>> = BTreeMap::new();
    for (category_id, ym, amount) in rows {
        out.entry(category_id).or_default().insert(ym, amount);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::transactions::test_support::{date, draft, m, seeded, split};
    use crate::repo::transactions::{SplitRecord, archive, save};
    use crate::repo::{categories, merchants};

    #[test]
    fn list_filters_and_orders_newest_first() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let fuel = categories::resolve(&db, "Gas").unwrap();
        let heb = merchants::get_or_create(&db, "H-E-B").unwrap();

        let mut a = draft(vec![split(groceries.id, 1000, 0)]);
        a.txn_date = date("2026-08-01");
        a.merchant_id = Some(heb.id);
        let a_id = save(&db, &a).unwrap();

        let mut b = draft(vec![split(fuel.id, 4000, 0)]);
        b.txn_date = date("2026-08-20");
        b.needs_review = true;
        let b_id = save(&db, &b).unwrap();

        let ids = |f: &TxnFilter| -> Vec<TxnId> {
            list(&db, f).unwrap().into_iter().map(|t| t.id).collect()
        };

        assert_eq!(ids(&TxnFilter::default()), vec![b_id, a_id]);
        assert_eq!(
            ids(&TxnFilter {
                from: Some(date("2026-08-10")),
                ..TxnFilter::default()
            }),
            vec![b_id]
        );
        assert_eq!(
            ids(&TxnFilter {
                to: Some(date("2026-08-01")),
                ..TxnFilter::default()
            }),
            vec![a_id],
            "`to` is inclusive"
        );
        assert_eq!(
            ids(&TxnFilter {
                merchant_ids: vec![heb.id],
                ..TxnFilter::default()
            }),
            vec![a_id]
        );
        assert_eq!(
            ids(&TxnFilter {
                category_ids: vec![fuel.id],
                ..TxnFilter::default()
            }),
            vec![b_id]
        );
        assert_eq!(ids(&TxnFilter::needs_review(None)), vec![b_id]);
        assert_eq!(
            ids(&TxnFilter {
                limit: Some(1),
                ..TxnFilter::default()
            }),
            vec![b_id]
        );
        assert_eq!(count(&db, &TxnFilter::default()).unwrap(), 2);
    }

    #[test]
    fn a_category_matched_by_two_splits_yields_one_transaction() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let id = save(
            &db,
            &draft(vec![
                split(groceries.id, 1000, 0),
                split(groceries.id, 2000, 0),
            ]),
        )
        .unwrap();

        let found = list(
            &db,
            &TxnFilter {
                category_ids: vec![groceries.id],
                ..TxnFilter::default()
            },
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, id);
        assert_eq!(found[0].splits.len(), 2);
    }

    #[test]
    fn last_for_merchant_is_the_newest_live_one() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let heb = merchants::get_or_create(&db, "H-E-B").unwrap();
        assert_eq!(last_for_merchant(&db, heb.id).unwrap(), None);

        let mut older = draft(vec![split(groceries.id, 1000, 0)]);
        older.txn_date = date("2026-07-01");
        older.merchant_id = Some(heb.id);
        save(&db, &older).unwrap();

        let mut newer = draft(vec![split(groceries.id, 2000, 0)]);
        newer.txn_date = date("2026-08-01");
        newer.merchant_id = Some(heb.id);
        let newer_id = save(&db, &newer).unwrap();

        assert_eq!(
            last_for_merchant(&db, heb.id).unwrap().unwrap().id,
            newer_id
        );

        archive(&db, newer_id).unwrap();
        assert_eq!(
            last_for_merchant(&db, heb.id).unwrap().unwrap().total,
            m(1000),
            "an archived receipt is not the one to repeat"
        );
    }

    #[test]
    fn spend_groups_by_category_and_month_and_ignores_archived() {
        let db = seeded();
        let groceries = categories::resolve(&db, "Groceries").unwrap();
        let fuel = categories::resolve(&db, "Gas").unwrap();

        let save_on = |date_str: &str, splits: Vec<SplitRecord>| {
            let mut new = draft(splits);
            new.txn_date = date(date_str);
            save(&db, &new).unwrap()
        };
        save_on("2026-03-01", vec![split(groceries.id, 1000, 0)]);
        save_on("2026-03-28", vec![split(groceries.id, 2000, 0)]);
        save_on("2026-04-02", vec![split(fuel.id, 4000, 0)]);
        let archived = save_on("2026-03-15", vec![split(groceries.id, 9999, 0)]);
        archive(&db, archived).unwrap();

        let year = MonthRange::new(
            YearMonth::new(2026, 1).unwrap(),
            YearMonth::new(2026, 12).unwrap(),
        );
        let all = spend_by_category_month(&db, year, None).unwrap();
        assert_eq!(
            all[&groceries.id][&YearMonth::new(2026, 3).unwrap()],
            m(3000)
        );
        assert_eq!(all[&fuel.id][&YearMonth::new(2026, 4).unwrap()], m(4000));
        assert_eq!(all[&groceries.id].len(), 1, "one month, two receipts");

        // The month boundaries are inclusive of the whole first and last day.
        let march = MonthRange::single(YearMonth::new(2026, 3).unwrap());
        let only_march = spend_by_category_month(&db, march, None).unwrap();
        assert_eq!(only_march.len(), 1);
        assert_eq!(
            only_march[&groceries.id][&YearMonth::new(2026, 3).unwrap()],
            m(3000)
        );

        let one = spend_by_category_month(&db, year, Some(fuel.id)).unwrap();
        assert_eq!(one.len(), 1);
        assert!(one.contains_key(&fuel.id));

        let backwards = MonthRange::new(
            YearMonth::new(2026, 12).unwrap(),
            YearMonth::new(2026, 1).unwrap(),
        );
        assert!(
            spend_by_category_month(&db, backwards, None)
                .unwrap()
                .is_empty()
        );
    }
}

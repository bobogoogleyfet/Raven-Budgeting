//! Which transactions a query returns and in what order, and the SQL that
//! says so.

use chrono::NaiveDate;
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};

use crate::ids::{CategoryId, MerchantId};

/// Which transactions [`list`](super::list) and [`count`](super::count)
/// should return.
///
/// Every field is additive: an all-default filter matches every live
/// transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxnFilter {
    /// The order rows come back in.
    pub sort: TxnSort,
    /// Inclusive lower bound on `txn_date`.
    pub from: Option<NaiveDate>,
    /// Inclusive upper bound on `txn_date`.
    pub to: Option<NaiveDate>,
    /// Show only these stores. Empty means every store.
    ///
    /// A set rather than one id because the list's filter is a column of
    /// checkboxes: "these four shops" is an ordinary thing to ask for, and
    /// running the query once per shop would paginate and sort each answer
    /// separately.
    pub merchant_ids: Vec<MerchantId>,
    /// Also show expenses with no store at all.
    ///
    /// Consulted only when `merchant_ids` narrows anything. Quick-added
    /// expenses have no merchant, so without this they would silently vanish
    /// the moment a user touched the store filter — the one kind of expense
    /// most in need of being found again.
    pub include_no_merchant: bool,
    /// Matches a transaction if **any** of its splits is in **any** of these
    /// categories. Empty means every category.
    pub category_ids: Vec<CategoryId>,
    pub needs_review: Option<bool>,
    pub include_archived: bool,
    pub limit: Option<usize>,
    /// How many matching rows to skip before the first one returned.
    ///
    /// Paired with `limit` this is one page: page 3 of 50 is
    /// `limit: 50, offset: 100`. Meaningless without the total order
    /// [`TxnSort`] guarantees — an offset into a partly-decided order would
    /// repeat some rows across pages and skip others, which is why every sort
    /// variant ends with `id DESC`.
    pub offset: Option<usize>,
}

/// How a list of transactions is ordered.
///
/// Every variant ends with `id DESC` so the order is total, not merely mostly
/// decided: several expenses a day is normal, and two of them for the same
/// amount on the same date must not swap places between one query and the
/// next. A list that reshuffles under a user looks like data changing.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum TxnSort {
    /// Newest first — what a list of expenses is normally read as.
    #[default]
    DateDesc,
    DateAsc,
    /// Largest first, which is how "where did the money go" is asked.
    TotalDesc,
    TotalAsc,
}

impl TxnSort {
    /// The `ORDER BY` body. No user input reaches this — it is a fixed string
    /// per variant, which is why it can be interpolated where a filter value
    /// never could be.
    pub(super) const fn order_by(self) -> &'static str {
        match self {
            TxnSort::DateDesc => "t.txn_date DESC, t.id DESC",
            TxnSort::DateAsc => "t.txn_date ASC, t.id DESC",
            TxnSort::TotalDesc => "t.total_cents DESC, t.txn_date DESC, t.id DESC",
            TxnSort::TotalAsc => "t.total_cents ASC, t.txn_date DESC, t.id DESC",
        }
    }
}

impl TxnFilter {
    /// A filter for the needs-categorizing inbox.
    #[must_use]
    pub fn needs_review(limit: Option<usize>) -> Self {
        TxnFilter {
            needs_review: Some(true),
            limit,
            ..TxnFilter::default()
        }
    }

    /// The `WHERE` body and its bound values, numbered from `?1`.
    ///
    /// Values are always bound, never interpolated: a merchant name is user
    /// input and a date is user input, and the only difference between a
    /// filter and an injection is who wrote the string.
    pub(super) fn where_clause(&self) -> (String, Vec<Value>) {
        let mut clauses: Vec<String> = Vec::new();
        let mut values: Vec<Value> = Vec::new();

        if !self.include_archived {
            clauses.push("t.archived_at IS NULL".to_string());
        }
        if let Some(from) = self.from {
            values.push(date_value(from));
            clauses.push(format!("t.txn_date >= ?{}", values.len()));
        }
        if let Some(to) = self.to {
            values.push(date_value(to));
            clauses.push(format!("t.txn_date <= ?{}", values.len()));
        }
        if !self.merchant_ids.is_empty() {
            let first = values.len() + 1;
            for id in &self.merchant_ids {
                values.push(Value::Integer(id.get()));
            }
            let list = numbered(first, self.merchant_ids.len());
            clauses.push(if self.include_no_merchant {
                format!("(t.merchant_id IN ({list}) OR t.merchant_id IS NULL)")
            } else {
                format!("t.merchant_id IN ({list})")
            });
        } else if !self.include_no_merchant && self.merchant_ids.is_empty() {
            // Nothing: an empty set is "every store", not "no stores". A
            // filter that hid everything until something was ticked would make
            // the list look empty the moment it was opened.
        }
        if !self.category_ids.is_empty() {
            let first = values.len() + 1;
            for id in &self.category_ids {
                values.push(Value::Integer(id.get()));
            }
            // EXISTS rather than a JOIN: a three-way split that touches two of
            // the chosen categories must still yield one transaction, not two.
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM txn_split s WHERE s.txn_id = t.id AND s.category_id IN ({}))",
                numbered(first, self.category_ids.len())
            ));
        }
        if let Some(needs) = self.needs_review {
            values.push(Value::Integer(i64::from(needs)));
            clauses.push(format!("t.needs_review = ?{}", values.len()));
        }

        if clauses.is_empty() {
            clauses.push("1 = 1".to_string());
        }
        (clauses.join(" AND "), values)
    }
}

/// Append `LIMIT`/`OFFSET` for one page, binding both as values.
///
/// Shared by [`list`](super::list) and [`count`](super::count) so a page and
/// its count can never be cut at different places.
///
/// SQLite has no bare `OFFSET`: it is only ever a suffix of `LIMIT`, so an
/// offset with no limit has to say `LIMIT -1`, which means "no limit" rather
/// than "minus one row". Writing the offset alone parses as a syntax error, so
/// this is not a nicety.
pub(super) fn push_window(sql: &mut String, values: &mut Vec<Value>, filter: &TxnFilter) {
    let cap = |n: usize| Value::Integer(i64::try_from(n).unwrap_or(i64::MAX));
    match (filter.limit, filter.offset) {
        (Some(limit), None) => {
            values.push(cap(limit));
            sql.push_str(&format!(" LIMIT ?{}", values.len()));
        }
        (limit, Some(offset)) => {
            match limit {
                Some(limit) => {
                    values.push(cap(limit));
                    sql.push_str(&format!(" LIMIT ?{}", values.len()));
                }
                None => sql.push_str(" LIMIT -1"),
            }
            values.push(cap(offset));
            sql.push_str(&format!(" OFFSET ?{}", values.len()));
        }
        (None, None) => {}
    }
}

/// `?3,?4,?5` — `n` bind markers starting at `first`.
///
/// The numbers are generated, never the values: an id list is user input, and
/// the only difference between a filter and an injection is who wrote the
/// string.
fn numbered(first: usize, n: usize) -> String {
    (first..first + n)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// `txn_date` is TEXT `'YYYY-MM-DD'` in the schema, which compares
/// chronologically as a string — that is the whole reason for the format.
pub(super) fn date_value(d: NaiveDate) -> Value {
    Value::Text(d.format("%Y-%m-%d").to_string())
}

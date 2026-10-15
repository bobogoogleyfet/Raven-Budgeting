//! Reading and removing recorded transactions: `raven list`, `show` and
//! `delete`.

use std::path::Path;

use anyhow::Context;
use chrono::NaiveDate;
use clap::Args;
use raven_core::repo::transactions::{Txn, TxnFilter, TxnSort};
use raven_core::repo::{categories, merchants, transactions};
use raven_core::{TxnId, YearMonth};

use crate::database::open_existing;
use crate::render::{Table, print_txn};

#[derive(Args)]
pub(crate) struct ListArgs {
    /// Earliest date, inclusive.
    #[arg(long, value_name = "YYYY-MM-DD")]
    from: Option<NaiveDate>,

    /// Latest date, inclusive.
    #[arg(long, value_name = "YYYY-MM-DD")]
    to: Option<NaiveDate>,

    /// One calendar month. Sugar for `--from` its first day and `--to` its
    /// last.
    #[arg(long, value_name = "YYYY-MM", conflicts_with_all = ["from", "to"])]
    month: Option<YearMonth>,

    /// Only this merchant.
    #[arg(long, value_name = "NAME")]
    merchant: Option<String>,

    /// Only transactions with a split in this category.
    #[arg(long, value_name = "NAME")]
    category: Option<String>,

    /// Only transactions awaiting categorization.
    #[arg(long)]
    needs_review: bool,

    /// Maximum rows; `0` for no limit.
    #[arg(long, default_value_t = 20)]
    limit: usize,

    /// Include archived transactions.
    #[arg(long)]
    all: bool,
}

#[derive(Args)]
pub(crate) struct ShowArgs {
    /// Transaction id, as printed by `raven list`.
    pub(crate) id: i64,
}

pub(crate) fn run_list(path: &Path, args: &ListArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;

    let (from, to) = match args.month {
        Some(month) => (Some(month.first_day()), Some(month.last_day())),
        None => (args.from, args.to),
    };
    let merchant_id = match &args.merchant {
        Some(name) => Some(
            merchants::find_by_name(&db, name)?
                .with_context(|| format!("no merchant named `{name}`"))?
                .id,
        ),
        None => None,
    };
    let category_id = match &args.category {
        Some(name) => Some(categories::resolve(&db, name)?.id),
        None => None,
    };

    let filter = TxnFilter {
        from,
        to,
        merchant_ids: merchant_id.into_iter().collect(),
        include_no_merchant: false,
        category_ids: category_id.into_iter().collect(),
        // `--needs-review` is a switch, not a tri-state: absent means "do not
        // filter", never "only the reviewed ones".
        needs_review: args.needs_review.then_some(true),
        include_archived: args.all,
        // Newest first, which is what `raven list` has always shown and what a
        // terminal reader wants at the top.
        sort: TxnSort::default(),
        limit: (args.limit > 0).then_some(args.limit),
        // The terminal reads from the top: `--limit` is "show me the newest
        // few", not a page in a sequence, so there is nothing to skip past.
        offset: None,
    };

    let txns = transactions::list(&db, &filter)?;
    if txns.is_empty() {
        outln!("no transactions matched");
        return Ok(());
    }

    let mut table = Table::new(
        &["id", "date", "merchant", "categories", "total", ""],
        &[true, false, false, false, true, false],
    );
    for txn in &txns {
        table.push(vec![
            txn.id.to_string(),
            txn.txn_date.to_string(),
            txn.merchant_name.clone().unwrap_or_else(|| "—".to_string()),
            split_summary(txn),
            txn.total.to_display_string(),
            flags(txn),
        ]);
    }
    table.print("");

    outln!();
    outln!("{} transactions", txns.len());
    if txns.iter().any(|t| t.tax_is_estimated || t.needs_review) {
        outln!("~ tax estimated   ! needs review");
    }
    Ok(())
}

pub(crate) fn run_show(path: &Path, id: i64) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let txn = transactions::get(&db, TxnId::new(id))?;
    print_txn(&txn);
    Ok(())
}

pub(crate) fn run_delete(path: &Path, id: i64) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    // Loaded before it is destroyed so the confirmation can describe what went
    // — "deleted 12" is not something a user can check against their memory,
    // and there is nothing left to look up afterwards.
    let txn = transactions::get(&db, TxnId::new(id))?;
    let describe = format!(
        "{} {} {}",
        txn.txn_date,
        txn.merchant_name.as_deref().unwrap_or("—"),
        txn.total.to_display_string()
    );
    transactions::delete(&db, TxnId::new(id))?;
    outln!("deleted {id}: {describe}");
    Ok(())
}

/// `"Groceries $30.00, Gas $24.19"` — what the money in this transaction
/// was for, which is the column a list is actually read for.
fn split_summary(txn: &Txn) -> String {
    txn.splits
        .iter()
        .map(|s| format!("{} {}", s.category_name, s.amount.to_display_string()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn flags(txn: &Txn) -> String {
    let mut out = String::new();
    if txn.tax_is_estimated {
        out.push('~');
    }
    if txn.needs_review {
        out.push('!');
    }
    if txn.archived {
        out.push('x');
    }
    out
}

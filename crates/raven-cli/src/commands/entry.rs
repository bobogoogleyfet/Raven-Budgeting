//! Transaction entry: `raven add`, `quick-add`, `inbox`, `categorize` and
//! `repeat`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use chrono::{Local, NaiveDate};
use clap::Args;
use raven_core::db::Db;
use raven_core::domain::reconcile::AmountEntry;
use raven_core::domain::splits::{LineItemDraft, SplitAmount, SplitDraft};
use raven_core::repo::{categories, transactions};
use raven_core::service::entry::{
    TransactionDraft, TransactionPreview, categorize, needs_categorizing,
    preview_transaction_with_rate, quick_add, repeat_last, save_transaction_with_rate,
};
use raven_core::{DetailLevel, Money, TxnId};

use crate::Cli;
use crate::clock::now_iso;
use crate::database::open_existing;
use crate::parse::{parse_money, parse_percent_ppm, parse_split};
use crate::render::{Table, format_ppm, print_amounts, print_txn};

#[derive(Args)]
pub(crate) struct AddArgs {
    /// Transaction date, `YYYY-MM-DD`. Defaults to today.
    ///
    /// The default is resolved *here*, not in the core: a frontend knows the
    /// user's timezone and may read the clock, the core may not.
    #[arg(long, value_name = "YYYY-MM-DD", default_value_t = Local::now().date_naive())]
    date: NaiveDate,

    /// Store name. Created if new, and taught this receipt's category,
    /// location and detail level so the next one prefills.
    #[arg(long, value_name = "NAME")]
    merchant: Option<String>,

    /// Store location, which is what determines the sales-tax rate. A new one
    /// is created only if `--rate` says what its rate is, so a typo cannot
    /// silently become a 0% location.
    #[arg(long, value_name = "NAME")]
    location: Option<String>,

    /// Amount charged, tax included.
    #[arg(long, value_parser = parse_money)]
    total: Option<Money>,

    /// Pre-tax amount.
    #[arg(long, value_parser = parse_money)]
    subtotal: Option<Money>,

    /// Tax as printed on the receipt. Given here, it is a fact and is never
    /// recomputed.
    #[arg(long, value_parser = parse_money)]
    tax: Option<Money>,

    /// Sales-tax rate as a percentage, e.g. `8.375`. Overrides the location's
    /// rate for this receipt only — and supplies the rate when `--location`
    /// names a new one. Tax derived from it is flagged as an estimate.
    #[arg(long, value_parser = parse_percent_ppm)]
    rate: Option<u32>,

    /// Put the whole transaction in one category. Sugar for
    /// `--split "NAME=remainder"`.
    #[arg(long, value_name = "NAME", conflicts_with = "splits")]
    category: Option<String>,

    /// A split, repeatable: `Groceries=45.00`, `Groceries=25%`, or
    /// `Groceries=remainder`.
    #[arg(long = "split", value_name = "SPEC", value_parser = parse_split_spec)]
    splits: Vec<SplitSpec>,

    /// A line item, repeatable: `[SPLIT#:]DESCRIPTION=AMOUNT`, e.g.
    /// `"1:Milk=3.49"`. The split number is 1-based and defaults to 1.
    /// Implies --itemized.
    #[arg(long = "item", value_name = "SPEC", value_parser = parse_item_spec)]
    items: Vec<ItemSpec>,

    /// Free-text note on the transaction.
    #[arg(long, value_name = "TEXT")]
    note: Option<String>,

    /// Record this as an itemized receipt.
    #[arg(long)]
    itemized: bool,

    /// Flag for review, so it shows up in `raven inbox`.
    #[arg(long)]
    needs_review: bool,

    /// Print the preview and write nothing.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args)]
pub(crate) struct QuickAddArgs {
    /// Amount charged, tax included.
    #[arg(value_parser = parse_money)]
    total: Money,

    /// Store name, if you know it.
    #[arg(long, value_name = "NAME")]
    merchant: Option<String>,

    /// Transaction date, `YYYY-MM-DD`. Defaults to today.
    #[arg(long, value_name = "YYYY-MM-DD", default_value_t = Local::now().date_naive())]
    date: NaiveDate,
}

#[derive(Args)]
pub(crate) struct InboxArgs {
    /// Maximum rows; `0` for no limit.
    #[arg(long, default_value_t = 20)]
    limit: usize,
}

#[derive(Args)]
pub(crate) struct CategorizeArgs {
    /// Transaction id, as printed by `raven inbox`.
    id: i64,

    /// A split, repeatable. Same syntax as `raven add --split`.
    #[arg(long = "split", value_name = "SPEC", required = true, value_parser = parse_split_spec)]
    splits: Vec<SplitSpec>,
}

#[derive(Args)]
pub(crate) struct RepeatArgs {
    /// Store name.
    merchant: String,

    /// Date for the new transaction, `YYYY-MM-DD`. Defaults to today.
    #[arg(long, value_name = "YYYY-MM-DD", default_value_t = Local::now().date_naive())]
    date: NaiveDate,

    /// A different total. The last split absorbs the difference.
    #[arg(long, value_parser = parse_money)]
    total: Option<Money>,

    /// Print the draft and write nothing.
    #[arg(long)]
    dry_run: bool,
}

/// `Groceries=45.00`, before the category name has been resolved.
///
/// Resolution needs a database, and clap parses before one is open — so the
/// value parser's job stops at the syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SplitSpec {
    category: String,
    amount: SplitAmount,
}

/// `[SPLIT#:]DESCRIPTION=AMOUNT`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ItemSpec {
    /// 1-based, as typed.
    split: usize,
    description: String,
    amount: Money,
}

pub(crate) fn run_add(path: &Path, args: &AddArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;

    let splits = resolve_splits(&db, &split_specs(args))?;
    let splits = attach_items(splits, &args.items)?;
    let location = resolve_location(&db, args)?;

    let draft = TransactionDraft {
        id: None,
        txn_date: args.date,
        merchant: args.merchant.clone(),
        location,
        entry: AmountEntry {
            subtotal: args.subtotal,
            tax: args.tax,
            total: args.total,
            last_edited: None,
        },
        splits,
        // Passing --item means the receipt is itemized; saying so twice is
        // noise, and storing line items under a 'grouped' transaction is a
        // state `raven doctor` reports as a mismatch.
        detail_level: (args.itemized || !args.items.is_empty()).then_some(DetailLevel::Itemized),
        notes: args.note.clone(),
        needs_review: args.needs_review,
        // Naming a store is what teaches us about it. `remember` never clears
        // a stored default, so a sparse entry can only add to the memory.
        remember_defaults: args.merchant.is_some(),
    };

    let preview = preview_transaction_with_rate(&db, &draft, args.rate)
        .context("could not resolve the transaction")?;
    print_preview(&db, &preview)?;

    if args.dry_run {
        outln!();
        outln!("dry run — nothing was written");
        return Ok(());
    }
    anyhow::ensure!(
        preview.can_save(),
        "not saved: {}",
        preview.blockers.join("; ")
    );

    let id = save_transaction_with_rate(&db, &draft, args.rate, &now_iso())
        .context("could not save the transaction")?;
    outln!();
    outln!("saved transaction {id}");
    Ok(())
}

pub(crate) fn run_quick_add(path: &Path, args: &QuickAddArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let id = quick_add(
        &db,
        args.date,
        args.total,
        args.merchant.as_deref(),
        &now_iso(),
    )
    .context("could not save the transaction")?;

    outln!(
        "saved transaction {id}: {} on {} — Uncategorized, flagged for review",
        args.total.to_display_string(),
        args.date
    );
    outln!("categorize it with: raven categorize {id} --split \"NAME=remainder\"");
    Ok(())
}

pub(crate) fn run_inbox(cli: &Cli, args: &InboxArgs) -> anyhow::Result<()> {
    let db = open_existing(&cli.db_path()?)?;
    let txns = needs_categorizing(&db, (args.limit > 0).then_some(args.limit))?;
    if txns.is_empty() {
        outln!("nothing to categorize");
        return Ok(());
    }

    // The command is printed with the same --db the user passed, so it is
    // genuinely copy-pasteable rather than "the right command for some other
    // database".
    let prefix = match &cli.db {
        Some(p) => format!("raven --db {} ", p.display()),
        None => "raven ".to_string(),
    };

    let merchant_width = txns
        .iter()
        .map(|t| t.merchant_name.as_deref().unwrap_or("—").chars().count())
        .max()
        .unwrap_or(0);
    let total_width = txns
        .iter()
        .map(|t| t.total.to_display_string().len())
        .max()
        .unwrap_or(0);

    outln!("{} awaiting categorization", txns.len());
    for txn in &txns {
        outln!();
        outln!(
            "  {:>4}  {}  {:<merchant_width$}  {:>total_width$}",
            txn.id.to_string(),
            txn.txn_date,
            txn.merchant_name.as_deref().unwrap_or("—"),
            txn.total.to_display_string(),
        );
        outln!(
            "        {prefix}categorize {} --split \"NAME=remainder\"",
            txn.id
        );
    }
    Ok(())
}

pub(crate) fn run_categorize(path: &Path, args: &CategorizeArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let id = TxnId::new(args.id);
    let splits = resolve_splits(&db, &args.splits)?;

    categorize(&db, id, &splits).context("could not categorize the transaction")?;
    outln!("categorized transaction {id}");
    outln!();
    print_txn(&transactions::get(&db, id)?);
    Ok(())
}

pub(crate) fn run_repeat(path: &Path, args: &RepeatArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let mut draft = repeat_last(&db, &args.merchant, args.date)?;

    if let Some(total) = args.total {
        // The copied splits are fixed amounts from the old receipt, so a new
        // total would leave money unassigned and block the save. The last
        // split absorbs the difference — stated in --total's help, and visible
        // in the preview before anything is written.
        draft.entry = AmountEntry::total_only(total);
        if let Some(last) = draft.splits.last_mut() {
            last.amount = SplitAmount::Remainder;
        }
    }

    let preview =
        preview_transaction_with_rate(&db, &draft, None).context("could not resolve the draft")?;
    outln!(
        "draft from {}'s last receipt, dated {}",
        args.merchant,
        draft.txn_date
    );
    outln!();
    print_preview(&db, &preview)?;

    if args.dry_run {
        outln!();
        outln!("dry run — nothing was written");
        return Ok(());
    }
    anyhow::ensure!(
        preview.can_save(),
        "not saved: {}",
        preview.blockers.join("; ")
    );

    let id = save_transaction_with_rate(&db, &draft, None, &now_iso())
        .context("could not save the transaction")?;
    outln!();
    outln!("saved transaction {id}");
    Ok(())
}

// ---------------------------------------------------------------------------
// draft assembly
// ---------------------------------------------------------------------------

/// `--category X` is exactly `--split "X=remainder"`; clap already refuses
/// both at once.
fn split_specs(args: &AddArgs) -> Vec<SplitSpec> {
    match &args.category {
        Some(name) => vec![SplitSpec {
            category: name.clone(),
            amount: SplitAmount::Remainder,
        }],
        None => args.splits.clone(),
    }
}

/// Resolve `--location`, creating it when `--rate` says what its tax rate is.
///
/// # Why an unknown location is not created silently
///
/// The tax rate lives on the location, so an auto-created one would default to
/// 0% — and then a typo (`--location Hoem`) would quietly produce a receipt
/// with no tax and a second, permanent location in the picker. Requiring
/// `--rate` to create one makes the first visit to a store an explicit
/// statement of its rate, and every later visit a bare `--location`.
///
/// `--rate` alone (no `--location`) writes nothing at all: it is a per-receipt
/// override, threaded into the service as a rate so the tax it produces stays
/// flagged as an estimate.
fn resolve_location(db: &Db, args: &AddArgs) -> anyhow::Result<Option<String>> {
    let Some(name) = args.location.as_deref() else {
        return Ok(None);
    };
    if raven_core::repo::locations::find_by_name(db, name)?.is_some() {
        return Ok(Some(name.to_string()));
    }

    let rate = args.rate.with_context(|| {
        format!(
            "no location named `{name}`; add it by giving its tax rate too, \
             e.g. --location \"{name}\" --rate 8.375"
        )
    })?;

    if args.dry_run {
        // A dry run writes nothing, location included. The preview still uses
        // the rate, so the numbers shown are the numbers that would be saved.
        outln!("would create location `{name}` at {}", format_ppm(rate));
        outln!();
        return Ok(None);
    }

    let created = raven_core::repo::locations::get_or_create(db, name, rate)?;
    outln!(
        "created location `{}` at {}",
        created.name,
        format_ppm(rate)
    );
    outln!();
    Ok(Some(created.name))
}

fn resolve_splits(db: &Db, specs: &[SplitSpec]) -> anyhow::Result<Vec<SplitDraft>> {
    specs
        .iter()
        .map(|spec| {
            let category = categories::resolve(db, &spec.category)?;
            Ok(SplitDraft {
                id: None,
                category_id: Some(category.id),
                amount: spec.amount,
                note: None,
                line_items: Vec::new(),
            })
        })
        .collect()
}

fn attach_items(
    mut splits: Vec<SplitDraft>,
    items: &[ItemSpec],
) -> anyhow::Result<Vec<SplitDraft>> {
    for item in items {
        anyhow::ensure!(
            item.split >= 1 && item.split <= splits.len(),
            "--item refers to split {} but there {}; splits are numbered from 1",
            item.split,
            match splits.len() {
                0 => "are none".to_string(),
                1 => "is only 1".to_string(),
                n => format!("are only {n}"),
            }
        );
        splits[item.split - 1].line_items.push(LineItemDraft {
            description: item.description.clone(),
            // One unit unless a future flag says otherwise. Thousandths, so
            // 1.5 lb is 1500 and never a float.
            quantity_milli: 1_000,
            unit_price: Some(item.amount),
            amount: item.amount,
        });
    }
    Ok(splits)
}

// ---------------------------------------------------------------------------
// rendering
// ---------------------------------------------------------------------------

fn print_preview(db: &Db, preview: &TransactionPreview) -> anyhow::Result<()> {
    print_amounts(&preview.amounts, &preview.context.tax);

    let names = CategoryNames::load(db)?;
    let mut table = Table::new(
        &["#", "category", "amount", "subtotal", "tax"],
        &[false, false, true, true, true],
    );
    for (index, row) in preview.plan.rows.iter().enumerate() {
        table.push(vec![
            (index + 1).to_string(),
            row.category_id
                .map_or_else(|| "(none)".to_string(), |id| names.get(id)),
            row.amount.to_display_string(),
            row.subtotal.to_display_string(),
            row.tax.to_display_string(),
        ]);
    }
    outln!();
    outln!("splits");
    table.print("  ");
    outln!(
        "  unassigned {}",
        preview.plan.unassigned.to_display_string()
    );
    outln!("  detail     {}", preview.detail_level);

    print_list("warnings", &preview.warnings);
    print_list("blockers", &preview.blockers);
    Ok(())
}

fn print_list(label: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    outln!();
    outln!("{label}");
    for line in lines {
        outln!("  - {line}");
    }
}

/// Category id → `Group/Name`, loaded once.
///
/// One query rather than one per split: the same N+1 that `hydrate` avoids in
/// the core would reappear here, in the printing loop, if each row looked its
/// own name up.
struct CategoryNames(HashMap<i64, String>);

impl CategoryNames {
    fn load(db: &Db) -> anyhow::Result<Self> {
        Ok(CategoryNames(
            categories::list(db)?
                .into_iter()
                .map(|c| (c.id.get(), c.qualified_name()))
                .collect(),
        ))
    }

    fn get(&self, id: raven_core::CategoryId) -> String {
        self.0
            .get(&id.get())
            .cloned()
            // Archived categories are excluded from `list` but a historical
            // split may still point at one.
            .unwrap_or_else(|| format!("category {id}"))
    }
}

// ---------------------------------------------------------------------------
// argument parsers
// ---------------------------------------------------------------------------

/// `Groceries=45.00`, `Groceries=25%`, `Groceries=remainder`.
///
/// Split on the **last** `=`, so a category name may contain one; an amount
/// never can.
fn parse_split_spec(s: &str) -> Result<SplitSpec, String> {
    let (category, amount) = s.rsplit_once('=').ok_or_else(|| {
        format!("`{s}` is not a split; expected NAME=AMOUNT, NAME=PERCENT% or NAME=remainder")
    })?;
    let category = category.trim();
    if category.is_empty() {
        return Err(format!("`{s}` has no category name"));
    }
    Ok(SplitSpec {
        category: category.to_string(),
        amount: parse_split(amount)?,
    })
}

/// `[SPLIT#:]DESCRIPTION=AMOUNT`, e.g. `1:Milk=3.49` or `Milk=3.49`.
///
/// The split number is optional and defaults to 1, because the overwhelmingly
/// common receipt has exactly one split and typing `1:` on every line of a
/// grocery run is the kind of friction that gets an app abandoned.
fn parse_item_spec(s: &str) -> Result<ItemSpec, String> {
    let (left, amount) = s
        .rsplit_once('=')
        .ok_or_else(|| format!("`{s}` is not an item; expected [SPLIT#:]DESCRIPTION=AMOUNT"))?;

    // Only a *numeric* prefix is a split number. "Milk: 2% =3.49" keeps its
    // colon and stays one description.
    let (split, description) = match left.split_once(':') {
        Some((prefix, rest)) => match prefix.trim().parse::<usize>() {
            Ok(n) => (n, rest),
            Err(_) => (1, left),
        },
        None => (1, left),
    };
    let description = description.trim();
    if description.is_empty() {
        return Err(format!("`{s}` has no description"));
    }
    if split == 0 {
        return Err(format!("`{s}` targets split 0; splits are numbered from 1"));
    }

    Ok(ItemSpec {
        split,
        description: description.to_string(),
        amount: parse_money(amount)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_specs_carry_a_category_and_an_amount() {
        assert_eq!(
            parse_split_spec("Groceries=45.00").unwrap(),
            SplitSpec {
                category: "Groceries".to_string(),
                amount: SplitAmount::Fixed(Money::from_cents(4500)),
            }
        );
        assert_eq!(
            parse_split_spec(" Frequent/Groceries = 25% ")
                .unwrap()
                .amount,
            SplitAmount::Percent(2_500)
        );
        assert_eq!(
            parse_split_spec("Groceries=remainder").unwrap().amount,
            SplitAmount::Remainder
        );
        // A category name containing '=' is not a thing, but a name
        // containing '/' very much is — the seed ships Rent.
        assert_eq!(parse_split_spec("Rent=1200.00").unwrap().category, "Rent");

        assert!(parse_split_spec("Groceries").is_err());
        assert!(parse_split_spec("=45.00").is_err());
        assert!(parse_split_spec("Groceries=banana").is_err());
    }

    #[test]
    fn item_specs_default_to_the_first_split() {
        assert_eq!(
            parse_item_spec("Milk=3.49").unwrap(),
            ItemSpec {
                split: 1,
                description: "Milk".to_string(),
                amount: Money::from_cents(349),
            }
        );
        assert_eq!(parse_item_spec("2:Bread=4.00").unwrap().split, 2);
        // A colon that is not a split number stays in the description.
        assert_eq!(
            parse_item_spec("Milk: whole=3.49").unwrap().description,
            "Milk: whole"
        );
        assert_eq!(parse_item_spec("Milk: whole=3.49").unwrap().split, 1);

        assert!(parse_item_spec("Milk").is_err());
        assert!(parse_item_spec("1:=3.49").is_err());
        assert!(parse_item_spec("0:Milk=3.49").is_err());
    }
}

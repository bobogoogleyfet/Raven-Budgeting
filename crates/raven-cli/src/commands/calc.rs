//! `raven calc`: the amount arithmetic, without a database.

use anyhow::Context;
use clap::{Args, ValueEnum};
use raven_core::Money;
use raven_core::domain::reconcile::{AmountEntry, AmountField, TaxContext, reconcile};
use raven_core::domain::splits::{SplitAmount, SplitDraft, SplitPlan, plan_splits};

use crate::parse::{parse_money, parse_percent_ppm, parse_split};
use crate::render::print_amounts;

#[derive(Args)]
pub(crate) struct CalcArgs {
    /// Pre-tax amount, e.g. `50.12` or `$1,234.5`.
    #[arg(long, value_parser = parse_money)]
    subtotal: Option<Money>,

    /// Tax amount.
    #[arg(long, value_parser = parse_money)]
    tax: Option<Money>,

    /// Amount charged, tax included.
    #[arg(long, value_parser = parse_money)]
    total: Option<Money>,

    /// Sales-tax rate as a percentage, e.g. `8.375` (converted to 83750 ppm).
    #[arg(long, value_parser = parse_percent_ppm, default_value = "0")]
    rate: u32,

    /// Merchant quotes prices with tax already included.
    #[arg(long)]
    prices_include_tax: bool,

    /// Which amount the user typed last; decides which field yields when all
    /// three are given and they disagree.
    #[arg(long, value_enum)]
    last_edited: Option<EditedField>,

    /// A split, repeatable: an amount (`33.33`), a percentage (`33.33%`), or
    /// `remainder`.
    #[arg(long = "split", value_parser = parse_split)]
    splits: Vec<SplitAmount>,
}

#[derive(Copy, Clone, ValueEnum)]
enum EditedField {
    Subtotal,
    Tax,
    Total,
}

impl From<EditedField> for AmountField {
    fn from(f: EditedField) -> AmountField {
        match f {
            EditedField::Subtotal => AmountField::Subtotal,
            EditedField::Tax => AmountField::Tax,
            EditedField::Total => AmountField::Total,
        }
    }
}

pub(crate) fn run_calc(args: &CalcArgs) -> anyhow::Result<()> {
    let entry = AmountEntry {
        subtotal: args.subtotal,
        tax: args.tax,
        total: args.total,
        last_edited: args.last_edited.map(AmountField::from),
    };
    let ctx = TaxContext {
        rate_ppm: args.rate,
        prices_include_tax: args.prices_include_tax,
    };

    let amounts = reconcile(&entry, &ctx).context("could not reconcile the amounts")?;
    print_amounts(&amounts, &ctx);

    if !args.splits.is_empty() {
        let drafts: Vec<SplitDraft> = args.splits.iter().copied().map(SplitDraft::new).collect();
        let plan = plan_splits(&amounts, &drafts).context("could not resolve the splits")?;
        outln!();
        print_plan(&plan);
    }

    Ok(())
}

fn print_plan(plan: &SplitPlan) {
    let cells: Vec<[String; 4]> = plan
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            [
                format!("{}", i + 1),
                row.amount.to_display_string(),
                row.subtotal.to_display_string(),
                row.tax.to_display_string(),
            ]
        })
        .collect();

    let footer = [
        ("sum", plan.assigned().to_display_string()),
        ("left", plan.unassigned.to_display_string()),
    ];

    let headers = ["#", "amount", "subtotal", "tax"];
    let mut widths = headers.map(str::len);
    for row in &cells {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.len());
        }
    }
    // The first two columns also carry the footer.
    for (label, value) in &footer {
        widths[0] = widths[0].max(label.len());
        widths[1] = widths[1].max(value.len());
    }

    outln!("splits");
    outln!(
        "  {:<w0$}  {:>w1$}  {:>w2$}  {:>w3$}",
        headers[0],
        headers[1],
        headers[2],
        headers[3],
        w0 = widths[0],
        w1 = widths[1],
        w2 = widths[2],
        w3 = widths[3],
    );
    for row in &cells {
        outln!(
            "  {:<w0$}  {:>w1$}  {:>w2$}  {:>w3$}",
            row[0],
            row[1],
            row[2],
            row[3],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
        );
    }

    for (label, value) in &footer {
        outln!(
            "  {:<w0$}  {:>w1$}",
            label,
            value,
            w0 = widths[0],
            w1 = widths[1]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_examples_work() {
        // raven calc --total 54.32 --rate 8.375
        let a = reconcile(
            &AmountEntry {
                total: Some(Money::from_cents(5432)),
                ..Default::default()
            },
            &TaxContext {
                rate_ppm: parse_percent_ppm("8.375").unwrap(),
                prices_include_tax: false,
            },
        )
        .unwrap();
        assert!(a.tax_is_estimated);
        assert_eq!(a.subtotal + a.tax, a.total);

        // raven calc --total 100.00 --split 33.33 --split 33.33 --split remainder
        let a = reconcile(
            &AmountEntry {
                total: Some(Money::from_cents(10_000)),
                ..Default::default()
            },
            &TaxContext::exclusive(0),
        )
        .unwrap();
        let drafts: Vec<SplitDraft> = ["33.33", "33.33", "remainder"]
            .iter()
            .map(|s| SplitDraft::new(parse_split(s).unwrap()))
            .collect();
        let plan = plan_splits(&a, &drafts).unwrap();
        assert_eq!(plan.rows.len(), 3);
        assert_eq!(plan.assigned(), Money::from_cents(10_000));
        assert!(plan.unassigned.is_zero());
    }
}

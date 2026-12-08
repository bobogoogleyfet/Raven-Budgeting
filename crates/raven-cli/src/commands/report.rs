//! `raven report`: budgeted vs actual, categories down and months across.

use std::path::Path;

use anyhow::Context;
use clap::{Args, ValueEnum};
use raven_core::service::reports::{MonthlyMatrix, ReportBasis, monthly_matrix};
use raven_core::time::{MonthRange, month_short_name};
use raven_core::{Money, YearMonth};

use crate::clock::current_month;
use crate::database::open_existing;
use crate::render::{Table, plural};

#[derive(Args)]
pub(crate) struct ReportArgs {
    /// First month, inclusive. Defaults to January of this year; given alone,
    /// the window runs twelve months from here.
    #[arg(long, value_name = "YYYY-MM")]
    from: Option<YearMonth>,

    /// Last month, inclusive. Defaults to December of this year; given alone,
    /// the window runs twelve months back from here.
    #[arg(long, value_name = "YYYY-MM")]
    to: Option<YearMonth>,

    /// One calendar year. Sugar for `--from YYYY-01 --to YYYY-12`.
    #[arg(long, value_name = "YYYY", conflicts_with_all = ["from", "to"])]
    year: Option<i32>,

    /// A single month.
    #[arg(long, value_name = "YYYY-MM", conflicts_with_all = ["from", "to", "year"])]
    month: Option<YearMonth>,

    /// Which set of actuals to show. `amortized` spreads a budget cycle's
    /// spending across that cycle's months; `cashflow` shows what left the
    /// account each month. Money is stored cash-flow dated either way.
    #[arg(long, value_enum, default_value_t = BasisArg::Amortized)]
    basis: BasisArg,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, ValueEnum)]
enum BasisArg {
    #[value(name = "amortized", alias = "amortised")]
    Amortized,
    #[value(name = "cashflow", alias = "cash-flow")]
    CashFlow,
}

impl From<BasisArg> for ReportBasis {
    fn from(b: BasisArg) -> ReportBasis {
        match b {
            BasisArg::Amortized => ReportBasis::Amortized,
            BasisArg::CashFlow => ReportBasis::CashFlow,
        }
    }
}

pub(crate) fn run_report(path: &Path, args: &ReportArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let matrix = monthly_matrix(&db, args.range()?, args.basis.into())?;
    print_matrix(&matrix);
    Ok(())
}

impl ReportArgs {
    /// `--month`, else `--year`, else `--from`/`--to`, else this calendar year.
    ///
    /// One bound given alone opens a twelve-month window rather than running to
    /// the end of the year, so `--from 2026-09` is nine months of report rather
    /// than four.
    fn range(&self) -> anyhow::Result<MonthRange> {
        if let Some(month) = self.month {
            return Ok(MonthRange::single(month));
        }
        if let Some(year) = self.year {
            let january =
                YearMonth::new(year, 1).with_context(|| format!("{year} is not a year"))?;
            return Ok(MonthRange::new(january, january.add_months(11)));
        }

        let range = match (self.from, self.to) {
            (Some(from), Some(to)) => MonthRange::new(from, to),
            (Some(from), None) => MonthRange::new(from, from.add_months(11)),
            (None, Some(to)) => MonthRange::new(to.add_months(-11), to),
            (None, None) => {
                let year = current_month().year;
                let january =
                    YearMonth::new(year, 1).with_context(|| format!("{year} is not a year"))?;
                MonthRange::new(january, january.add_months(11))
            }
        };
        anyhow::ensure!(
            !range.is_empty(),
            "--from {} is after --to {}",
            range.start,
            range.end
        );
        Ok(range)
    }
}

/// The grid: two lines per category, budgeted over actual.
///
/// Two lines rather than one cell holding both, because a twelve-month grid of
/// `$100.00/$1,200.00` cells is unreadable, and because the two rows are what a
/// reader actually compares — along a row, not across a cell.
fn print_matrix(matrix: &MonthlyMatrix) {
    let Some(first) = matrix.months.first().copied() else {
        outln!("that range covers no months");
        return;
    };
    let last = matrix.months.last().copied().unwrap_or(first);

    outln!("report {first}..{last} — {} basis", matrix.basis);
    outln!("  {}", matrix.basis.describe());
    outln!("  amounts are stored cash-flow dated; the basis is a view, never a rewrite");
    outln!();

    if matrix.rows.is_empty() {
        outln!("nothing budgeted or spent in this window");
        return;
    }

    // Bare month names when the window sits inside one year, `YYYY-MM` when it
    // spans two — otherwise a two-year report shows "Jan" twice.
    let one_year = matrix.months.iter().all(|m| m.year == first.year);
    let mut headers = vec!["category".to_string(), String::new()];
    headers.extend(matrix.months.iter().map(|m| {
        if one_year {
            month_short_name(m.month).to_string()
        } else {
            m.to_string()
        }
    }));
    headers.push("total".to_string());

    let mut right = vec![false, false];
    right.extend(std::iter::repeat_n(true, matrix.months.len() + 1));

    let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
    let mut table = Table::new(&refs, &right);

    for row in &matrix.rows {
        let mut budgeted = vec![row.qualified_name(), "budget".to_string()];
        let mut actual = vec![String::new(), "actual".to_string()];
        for cell in &row.cells {
            budgeted.push(amount_cell(cell.budgeted));
            actual.push(amount_cell(cell.actual));
        }
        budgeted.push(amount_cell(row.total.budgeted));
        actual.push(amount_cell(row.total.actual));
        table.push(budgeted);
        table.push(actual);
    }

    let mut budgeted = vec!["TOTAL".to_string(), "budget".to_string()];
    let mut actual = vec![String::new(), "actual".to_string()];
    for cell in &matrix.totals {
        budgeted.push(amount_cell(cell.budgeted));
        actual.push(amount_cell(cell.actual));
    }
    budgeted.push(amount_cell(matrix.grand_total.budgeted));
    actual.push(amount_cell(matrix.grand_total.actual));
    table.push(budgeted);
    table.push(actual);
    table.print("  ");

    outln!();
    outln!(
        "{} over {} — budgeted {}, actual {}, difference {}",
        plural(matrix.rows.len(), "category", "categories"),
        plural(matrix.months.len(), "month", "months"),
        matrix.grand_total.budgeted.to_display_string(),
        matrix.grand_total.actual.to_display_string(),
        matrix.grand_total.variance().to_display_string(),
    );
    if matrix.basis == ReportBasis::Amortized {
        outln!(
            "  a window that does not cover whole budget cycles will not total the same as\n  \
             --basis cashflow. That is arithmetic, not a discrepancy."
        );
    }
}

/// `$0.00` twelve times across is noise; a dash is a reading aid.
fn amount_cell(amount: Money) -> String {
    if amount.is_zero() {
        "—".to_string()
    } else {
        amount.to_display_string()
    }
}

//! `raven budget`: setting budgets, and seeing how they are funded and spent.

use std::path::Path;

use anyhow::Context;
use chrono::NaiveDate;
use clap::{Args, Subcommand, ValueEnum};
use raven_core::domain::budget_calc::{OnTrack, Period, monthly_contribution};
use raven_core::repo::budgets::{self, BudgetLineRecord, StoredBudgetLine};
use raven_core::repo::categories;
use raven_core::service::budgets as budget_service;
use raven_core::{CategoryBudgetStatus, Money, YearMonth};

use crate::clock::current_month;
use crate::database::open_existing;
use crate::parse::parse_money;
use crate::render::{Table, plural, yes_no};

#[derive(Args)]
pub(crate) struct BudgetArgs {
    #[command(subcommand)]
    command: BudgetCommand,
}

#[derive(Subcommand)]
enum BudgetCommand {
    /// Create or replace a category's budget.
    Set(BudgetSetArgs),
    /// The budget lines in force in a month.
    List(BudgetMonthArgs),
    /// Funding and spending for every budgeted category.
    Status(BudgetMonthArgs),
    /// Move money into or out of one month's envelope.
    ///
    /// A positive amount funds the envelope — "the annual premium was paid out
    /// of this sinking fund, so stop calling it a shortfall". A negative one
    /// takes money out, e.g. to move it to another envelope.
    #[command(verbatim_doc_comment)]
    Adjust(BudgetAdjustArgs),
    /// Record what was actually set aside for a sinking fund in a month.
    ///
    /// A non-monthly line is funded by what this records and by nothing else,
    /// so a month nobody records is a month nothing was saved. Given no
    /// `--amount` it records the month's planned contribution, because saving
    /// exactly the plan is the ordinary case and a tight month is the one worth
    /// typing a number for.
    ///
    /// Not a transaction: moving $100 into savings for a yearly premium is not
    /// spending $100, and filing it as spending would count it against the
    /// category's budget now and again when the premium is finally paid.
    #[command(verbatim_doc_comment)]
    Contribute(BudgetContributeArgs),
}

#[derive(Args)]
struct BudgetSetArgs {
    /// Category name, a unique prefix, or Group/Name.
    #[arg(long, value_name = "NAME")]
    category: String,

    /// The target amount for one *period*, not per month: a yearly budget of
    /// 1200 contributes about $100.00 a month.
    #[arg(long, value_parser = parse_money)]
    amount: Money,

    /// How often the amount comes due.
    #[arg(long, value_enum, default_value_t = PeriodArg::Monthly)]
    period: PeriodArg,

    /// Cycle length in months, for `--period every-n`. 2 to 120.
    #[arg(long, value_name = "N")]
    every: Option<u32>,

    /// The day the bill is due, for `--period by-date`.
    #[arg(long, value_name = "YYYY-MM-DD")]
    due: Option<NaiveDate>,

    /// First month the budget applies. Defaults to this month.
    ///
    /// Resolved here rather than in the core: a frontend is allowed to know
    /// what month it is, and `raven-core` is not.
    #[arg(long, value_name = "YYYY-MM")]
    start: Option<YearMonth>,

    /// Last month the budget applies. Omit for "until further notice".
    #[arg(long, value_name = "YYYY-MM")]
    end: Option<YearMonth>,

    /// Carry an unspent balance into the next month. Defaults to the
    /// category's own setting — on for the sinking-fund categories, where a
    /// budget without carry-over cannot work at all.
    #[arg(long, conflicts_with = "no_rollover")]
    rollover: bool,

    /// Spend it or lose it: reset the envelope every cycle.
    #[arg(long)]
    no_rollover: bool,

    /// Free-text note on the budget line.
    #[arg(long, value_name = "TEXT")]
    note: Option<String>,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, ValueEnum)]
enum PeriodArg {
    /// The amount, every month.
    Monthly,
    /// The amount once a year, saved for in twelve parts.
    Yearly,
    /// The amount every `--every N` months.
    #[value(name = "every-n")]
    EveryN,
    /// The amount once, on `--due`, saved for from `--start` until then.
    #[value(name = "by-date")]
    ByDate,
}

#[derive(Args)]
struct BudgetMonthArgs {
    /// The month to report on. Defaults to this month.
    #[arg(long, value_name = "YYYY-MM")]
    month: Option<YearMonth>,
}

#[derive(Args)]
struct BudgetAdjustArgs {
    /// Category name, a unique prefix, or Group/Name.
    #[arg(long, value_name = "NAME")]
    category: String,

    /// The month whose envelope moves.
    #[arg(long, value_name = "YYYY-MM")]
    month: YearMonth,

    /// How much to add. Negative takes money out: `--amount -50`.
    #[arg(long, value_parser = parse_money, allow_hyphen_values = true)]
    amount: Money,

    /// Why. Worth writing: an unexplained adjustment is indistinguishable from
    /// a mistake six months later.
    #[arg(long, value_name = "TEXT")]
    reason: Option<String>,
}

#[derive(Args)]
struct BudgetContributeArgs {
    /// Category name, a unique prefix, or Group/Name.
    #[arg(long, value_name = "NAME")]
    category: String,

    /// The month the money was set aside in.
    #[arg(long, value_name = "YYYY-MM")]
    month: YearMonth,

    /// How much went in. Defaults to what the schedule asks for that month, so
    /// a bare `contribute` means "saved exactly the plan". A short month is
    /// said out loud: `--amount 40`.
    #[arg(long, value_parser = parse_money, allow_hyphen_values = true)]
    amount: Option<Money>,

    /// Forget the month's contribution instead of recording one, returning it
    /// to nothing-recorded — which a sinking fund reads as nothing saved, not
    /// as a recorded zero.
    #[arg(long, conflicts_with = "amount")]
    clear: bool,
}

pub(crate) fn run_budget(path: &Path, args: &BudgetArgs) -> anyhow::Result<()> {
    match &args.command {
        BudgetCommand::Set(args) => run_budget_set(path, args),
        BudgetCommand::List(args) => run_budget_list(path, args),
        BudgetCommand::Status(args) => run_budget_status(path, args),
        BudgetCommand::Adjust(args) => run_budget_adjust(path, args),
        BudgetCommand::Contribute(args) => run_budget_contribute(path, args),
    }
}

/// Set a category's budget from `--start` onward.
///
/// # Three cases, because a budget is a historical record
///
/// * Nothing is in force yet → a new line.
/// * A line already **starts** in that month → it is restated in place. This is
///   the "I typed the wrong number" case, and rewriting history is what the
///   user asked for.
/// * A line covers that month but started earlier → the old line is **closed**
///   the month before and a new one opens. This is the "groceries are dearer
///   now" case, and quietly editing the old line would rewrite every report
///   back to January, which is the whole reason `period_start`/`period_end`
///   exist.
///
/// All three happen inside one transaction in
/// [`raven_core::repo::budgets::supersede`], so a refusal — a bad `--every`,
/// or a collision with a line further out — changes nothing at all. Doing the
/// close and the insert as two calls from here would leave the failing case with
/// the old budget closed and no new one, which is worse than either outcome the
/// user was choosing between.
fn run_budget_set(path: &Path, args: &BudgetSetArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let category = categories::resolve(&db, &args.category)?;
    let start = args.start.unwrap_or_else(current_month);

    let rec = BudgetLineRecord {
        id: None,
        category_id: category.id,
        period: args.resolved_period()?,
        period_start: start,
        period_end: args.end,
        amount: args.amount,
        // The category's own default, because the sinking-fund categories are
        // unusable without carry-over: a $1,200 annual premium budgeted at $100
        // a month never reaches $1,200 if the envelope empties every month.
        rollover: match (args.rollover, args.no_rollover) {
            (true, _) => true,
            (_, true) => false,
            _ => category.default_rollover,
        },
        notes: args.note.clone(),
    };
    let outcome = budget_service::set_budget(&db, &rec)?;

    if outcome.restated {
        outln!(
            "restated the {} budget that starts {start}",
            category.qualified_name()
        );
    }
    if let Some((closed, last)) = outcome.closed {
        let previous = budgets::get(&db, closed)?;
        outln!(
            "closed the previous {} budget of {} at {last}, so earlier reports keep their \
             own numbers",
            category.qualified_name(),
            previous.line.amount.to_display_string()
        );
    }

    outln!();
    print_budget_line(&budgets::get(&db, outcome.id)?, start);
    Ok(())
}

impl BudgetSetArgs {
    /// `--period`, plus the flag it needs.
    ///
    /// `--every` and `--due` also *imply* their period, so that
    /// `--every 3` alone cannot silently produce a monthly budget — the kind of
    /// typo that is invisible until the quarterly bill arrives.
    fn resolved_period(&self) -> anyhow::Result<Period> {
        anyhow::ensure!(
            self.every.is_none() || self.due.is_none(),
            "--every and --due describe two different cadences; pass one"
        );
        let period = match (self.period, self.every, self.due) {
            (PeriodArg::Monthly, Some(_), None) => PeriodArg::EveryN,
            (PeriodArg::Monthly, None, Some(_)) => PeriodArg::ByDate,
            (period, _, _) => period,
        };

        match period {
            PeriodArg::Monthly => Ok(Period::Monthly),
            PeriodArg::Yearly => Ok(Period::Yearly),
            PeriodArg::EveryN => Ok(Period::EveryNMonths(self.every.context(
                "--period every-n needs --every N, e.g. `--every 3` for a quarterly bill",
            )?)),
            PeriodArg::ByDate => Ok(Period::ByDate {
                due: self.due.context(
                    "--period by-date needs --due YYYY-MM-DD, the day the bill actually lands",
                )?,
            }),
        }
    }
}

fn run_budget_list(path: &Path, args: &BudgetMonthArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let month = args.month.unwrap_or_else(current_month);
    let lines = budgets::list(&db, Some(month))?;

    if lines.is_empty() {
        outln!("no budgets in force in {month}");
        outln!("  set one with: raven budget set --category NAME --amount N");
        return Ok(());
    }

    let mut table = Table::new(
        &[
            "id",
            "category",
            "amount",
            "period",
            "per month",
            "months",
            "rollover",
            "note",
        ],
        &[true, false, true, false, true, false, false, false],
    );
    for stored in &lines {
        table.push(vec![
            stored.line.id.to_string(),
            stored.qualified_name(),
            stored.line.amount.to_display_string(),
            format_period(stored.line.period),
            monthly_contribution(&stored.line, month).to_display_string(),
            format_months(stored.line.period_start, stored.line.period_end),
            yes_no(stored.line.rollover),
            stored.notes.clone().unwrap_or_default(),
        ]);
    }
    outln!("budgets in force {month}");
    table.print("  ");

    outln!();
    outln!(
        "{}, {} a month in total",
        plural(lines.len(), "line", "lines"),
        lines
            .iter()
            .map(|s| monthly_contribution(&s.line, month))
            .sum::<Money>()
            .to_display_string()
    );
    outln!("  `amount` is per period; `per month` is what it sets aside in {month}.");
    Ok(())
}

/// The budget screen.
///
/// # Funding and overspending get their own columns
///
/// They answer different questions and disagree in ordinary use, and what
/// makes them disagree depends on the cadence. **Funding** asks whether the
/// money will be there when the bill lands: for rent it is what is still
/// unpaid, so an untouched $900 line reads `behind $900.00` while the same line
/// settled in full reads `on track`; for a yearly premium it is whether the
/// month's money was really set aside, so a fund nobody has paid into reads
/// `behind` however faithfully the schedule was written. **Spending** asks only
/// whether more has gone out than this cycle's budget. Collapsing them into one
/// "status" column, or labelling `behind` as "over budget", turns the bill
/// nobody has paid yet into an overspending alarm — the opposite complaint.
fn run_budget_status(path: &Path, args: &BudgetMonthArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let month = args.month.unwrap_or_else(current_month);
    let rows = budget_service::budget_status(&db, month)?;

    let (budgeted, unbudgeted): (Vec<_>, Vec<_>) = rows.iter().partition(|r| r.status.is_some());

    outln!("budget status {month}");
    if budgeted.is_empty() {
        outln!("  nothing is budgeted yet");
    } else {
        let mut table = Table::new(
            &[
                "category",
                "per month",
                "funded",
                "contributed",
                "target",
                "left",
                "funding",
                "spent (cycle)",
                "remaining",
                "over",
            ],
            &[false, true, true, true, true, true, false, true, true, true],
        );
        for row in &budgeted {
            let Some(status) = &row.status else { continue };
            table.push(vec![
                row.qualified_name(),
                status.monthly_contribution.to_display_string(),
                status.funded_balance.to_display_string(),
                status.contributed_to_date.to_display_string(),
                status.target.to_display_string(),
                format!("{} mo", status.months_remaining),
                format_funding(status.on_track),
                status.spend.spent.to_display_string(),
                status.spend.remaining.to_display_string(),
                if status.spend.overspent_by.is_zero() {
                    "—".to_string()
                } else {
                    status.spend.overspent_by.to_display_string()
                },
            ]);
        }
        table.print("  ");
    }

    if !unbudgeted.is_empty() {
        // The ones with money moving through them are the ones worth budgeting,
        // so they get a line each; the rest get a count. Twenty rows of "$0.00
        // spent" is a list nobody reads, which defeats the point of offering.
        let (spending, idle): (Vec<&CategoryBudgetStatus>, Vec<&CategoryBudgetStatus>) = unbudgeted
            .iter()
            .copied()
            .partition(|r| !r.spent_this_month.is_zero());
        let width = spending
            .iter()
            .map(|r| r.qualified_name().chars().count())
            .max()
            .unwrap_or(0);

        outln!();
        outln!(
            "no budget set ({})",
            plural(unbudgeted.len(), "category", "categories")
        );
        for row in &spending {
            outln!(
                "  {:<width$}  {} spent in {month}",
                row.qualified_name(),
                row.spent_this_month.to_display_string()
            );
        }
        if !idle.is_empty() {
            outln!("  {} more with nothing spent in {month}", idle.len());
        }
        outln!("  set one with: raven budget set --category NAME --amount N");
    }

    outln!();
    outln!(
        "funding asks whether the money will be there when the bill lands; over asks whether\n\
         more has been spent than this cycle's budget. They are different questions, and\n\
         funding asks a monthly line what is still unpaid — rent settled in full is on track,\n\
         untouched it is behind by the whole month — while a sinking fund is behind until the\n\
         money is recorded as set aside: raven budget contribute --category NAME --month YYYY-MM."
    );
    Ok(())
}

fn run_budget_adjust(path: &Path, args: &BudgetAdjustArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let category = categories::resolve(&db, &args.category)?;
    budgets::add_adjustment(
        &db,
        category.id,
        args.month,
        args.amount,
        args.reason.as_deref(),
    )?;

    outln!(
        "adjusted {} for {} by {}",
        category.qualified_name(),
        args.month,
        args.amount.to_display_string()
    );

    // Reported as of the later of the adjusted month and today, because what
    // the user wants to know is where the envelope stands *now*.
    let as_of = args.month.max(current_month());
    let status = budget_service::budget_status_for(&db, category.id, as_of)?;
    match &status.status {
        Some(funded) => outln!(
            "  {as_of}  funded {}  ({})",
            funded.funded_balance.to_display_string(),
            format_funding(funded.on_track)
        ),
        None => outln!("  {} has no budget line in {as_of}", category.name),
    }
    Ok(())
}

/// Record what really went into a sinking fund in one month.
///
/// # Why the amount is optional
///
/// A non-monthly line is funded by recorded contributions and by nothing else,
/// so every month on plan has to be *said*, and the overwhelming majority of
/// those months are exactly the plan. Making the user retype $100.00 eleven
/// times a year to mean "yes, as scheduled" is the kind of friction that ends
/// with nobody recording anything and every fund reading `behind` forever.
/// Defaulting to [`monthly_contribution`] turns the ordinary case into
/// `raven budget contribute --category "Car Insurance" --month 2026-08` and
/// leaves `--amount` for the month that was short — which is the month worth
/// spending keystrokes on.
///
/// Without a line in force there is no schedule to default to, so the amount
/// stops being optional and the refusal says which of the two is missing.
fn run_budget_contribute(path: &Path, args: &BudgetContributeArgs) -> anyhow::Result<()> {
    let db = open_existing(path)?;
    let category = categories::resolve(&db, &args.category)?;

    if args.clear {
        budget_service::forget_contribution(&db, category.id, args.month)?;
        outln!(
            "cleared the contribution for {} in {}",
            category.qualified_name(),
            args.month
        );
    } else {
        let amount = match args.amount {
            Some(amount) => amount,
            None => {
                let stored = budgets::for_category(&db, category.id, args.month)?;
                let Some(stored) = stored else {
                    anyhow::bail!(
                        "{} has no budget line in {}, so there is no planned amount to \
                         default to — give --amount, or set a budget first",
                        category.qualified_name(),
                        args.month
                    );
                };
                monthly_contribution(&stored.line, args.month)
            }
        };
        budget_service::record_contribution(&db, category.id, args.month, amount)?;
        outln!(
            "set aside {} for {} in {}",
            amount.to_display_string(),
            category.qualified_name(),
            args.month
        );
    }

    // Reported as of the later of the recorded month and today, because what
    // the user wants to know is where the fund stands *now*.
    let as_of = args.month.max(current_month());
    let status = budget_service::budget_status_for(&db, category.id, as_of)?;
    match &status.status {
        Some(funded) => outln!(
            "  {as_of}  funded {}  ({})",
            funded.funded_balance.to_display_string(),
            format_funding(funded.on_track)
        ),
        None => outln!("  {} has no budget line in {as_of}", category.name),
    }
    Ok(())
}

fn print_budget_line(stored: &StoredBudgetLine, as_of: YearMonth) {
    outln!("budget {} — {}", stored.line.id, stored.qualified_name());
    let rows: Vec<(&str, String)> = vec![
        (
            "amount",
            format!(
                "{} {}",
                stored.line.amount.to_display_string(),
                format_period(stored.line.period)
            ),
        ),
        (
            "per month",
            format!(
                "{} (in {as_of})",
                monthly_contribution(&stored.line, as_of).to_display_string()
            ),
        ),
        (
            "months",
            format_months(stored.line.period_start, stored.line.period_end),
        ),
        ("rollover", yes_no(stored.line.rollover)),
        (
            "note",
            stored.notes.clone().unwrap_or_else(|| "—".to_string()),
        ),
    ];
    for (label, value) in rows {
        outln!("  {label:<10} {value}");
    }
}

fn format_period(period: Period) -> String {
    match period {
        Period::Monthly => "monthly".to_string(),
        Period::Yearly => "yearly".to_string(),
        Period::EveryNMonths(n) => format!("every {n} months"),
        Period::ByDate { due } => format!("by {due}"),
    }
}

fn format_months(start: YearMonth, end: Option<YearMonth>) -> String {
    match end {
        Some(end) => format!("{start}..{end}"),
        None => format!("{start} onward"),
    }
}

/// Never the words "over budget": this is a funding measure, and
/// [`OnTrack::Behind`] fires on the bill nobody has paid yet and on the fund
/// nobody has paid into — neither of which is money going out the door.
fn format_funding(on_track: OnTrack) -> String {
    match on_track {
        OnTrack::Ahead(by) => format!("ahead {}", by.to_display_string()),
        OnTrack::OnTrack => "on track".to_string(),
        OnTrack::Behind(by) => format!("behind {}", by.to_display_string()),
    }
}

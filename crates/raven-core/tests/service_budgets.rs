//! The budget service: stored lines and stored spending, met.
//!
//! Everything below this layer is either pure arithmetic (`budget_calc`) or a
//! single table (`repo::budgets`). The service is where they meet, and three
//! things can only go wrong here:
//!
//! * **Spending has to be attributed to the month it was dated in**, from the
//!   transaction rather than from the split, and archived receipts must not
//!   count. A budget drawn against money that is not really spent is worse than
//!   no budget.
//! * **Every budgeted category has to appear**, including the ones with no
//!   budget line at all. That absence is what lets a UI offer "set a budget"
//!   for them; a status list built by joining *from* `budget_line` silently
//!   hides every category the user has not budgeted yet — which is exactly the
//!   set they most need to see.
//! * **Funding and overspending must stay separate.** `OnTrack` answers "will
//!   the money be there when the bill lands?"; `SpendStatus` answers "have I
//!   spent more than I budgeted?". They disagree in normal use, and conflating
//!   them makes every non-rollover monthly envelope read as over budget.

mod common;

use common::{
    amounts, assert_clean, cat, day, m, months, save, seeded_db, spend_on, split, txn, ym,
};
use raven_core::domain::budget_calc::{BudgetLine, OnTrack, Period, monthly_contribution};
use raven_core::repo::budgets::{self, BudgetLineRecord};
use raven_core::repo::{categories, transactions};
use raven_core::service::budgets as service;
use raven_core::service::budgets::CategoryBudgetStatus;
use raven_core::{CategoryId, Db, Money, MonthRange, YearMonth};

// ---------------------------------------------------------------------------
// Builders
// ---------------------------------------------------------------------------

fn record(
    category_id: CategoryId,
    period: Period,
    start: (i32, u32),
    cents: i64,
) -> BudgetLineRecord {
    BudgetLineRecord {
        id: None,
        category_id,
        period,
        period_start: ym(start.0, start.1),
        period_end: None,
        amount: m(cents),
        rollover: true,
        notes: None,
    }
}

#[track_caller]
fn set_line(db: &Db, rec: &BudgetLineRecord) {
    service::upsert_budget_line(db, rec).unwrap_or_else(|e| panic!("upsert_budget_line: {e}"));
}

/// Set aside, for real, every month the schedule asks for from the line's
/// start through `through`.
///
/// A stored budget line is a *plan*; `budget_contribution` is what was actually
/// banked, and that is what a sinking fund's balance is now built from. A test
/// about cycle or rollover arithmetic has to state the fact as well as the
/// plan, or it stops asking what the arithmetic does with the money and starts
/// asking whether anyone ever transferred any — a real question, but a
/// different one, pinned by `only_recorded_contributions_fund_a_sinking_fund`.
#[track_caller]
fn fund_on_plan(db: &Db, category_id: CategoryId, through: YearMonth) {
    let stored = budgets::for_category(db, category_id, through)
        .unwrap_or_else(|e| panic!("for_category {category_id}: {e}"))
        .unwrap_or_else(|| panic!("{category_id} must have a budget line to fund"));
    for month in MonthRange::new(stored.line.period_start, through).iter() {
        budgets::set_contribution(
            db,
            category_id,
            month,
            monthly_contribution(&stored.line, month),
        )
        .unwrap_or_else(|e| panic!("set_contribution {month}: {e}"));
    }
}

#[track_caller]
fn status_for(db: &Db, category_id: CategoryId, as_of: YearMonth) -> CategoryBudgetStatus {
    service::budget_status_for(db, category_id, as_of)
        .unwrap_or_else(|e| panic!("budget_status_for {category_id} at {as_of}: {e}"))
}

#[track_caller]
fn row<'a>(rows: &'a [CategoryBudgetStatus], name: &str) -> &'a CategoryBudgetStatus {
    rows.iter()
        .find(|r| r.category_name == name)
        .unwrap_or_else(|| {
            let present: Vec<&str> = rows.iter().map(|r| r.category_name.as_str()).collect();
            panic!("no status row for `{name}`; the list held {present:?}")
        })
}

#[track_caller]
fn line_of(status: &CategoryBudgetStatus) -> &BudgetLine {
    status
        .line
        .as_ref()
        .unwrap_or_else(|| panic!("`{}` must have a budget line", status.category_name))
}

// ---------------------------------------------------------------------------
// spend_by_month
// ---------------------------------------------------------------------------

#[test]
fn spend_by_month_files_each_transaction_under_the_month_it_is_dated() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let restaurants = cat(&db, "Restaurants");

    spend_on(&db, "2026-01-31", groceries, 10_000);
    spend_on(&db, "2026-02-01", groceries, 25_000);
    spend_on(&db, "2026-02-28", groceries, 5_000);
    // Another category's money, and a month outside the range asked for.
    spend_on(&db, "2026-02-14", restaurants, 8_000);
    spend_on(&db, "2026-05-04", groceries, 99_900);

    let by_month = service::spend_by_month(&db, groceries, months((2026, 1), (2026, 3)))
        .expect("spend_by_month");

    assert_eq!(by_month.get(&ym(2026, 1)).copied(), Some(m(10_000)));
    // $250.00 on the 1st plus $50.00 on the 28th.
    assert_eq!(by_month.get(&ym(2026, 2)).copied(), Some(m(30_000)));
    assert_eq!(
        by_month.get(&ym(2026, 5)).copied(),
        None,
        "May is outside the range"
    );
    assert_eq!(
        by_month.values().copied().sum::<Money>(),
        m(40_000),
        "Restaurants' $80.00 must not be counted against Groceries"
    );
    assert_clean(&db);
}

#[test]
fn spend_by_month_sums_several_splits_landing_in_the_same_month() {
    // Two receipts, one of which is split across categories: the category's
    // share of a mixed receipt counts, and the rest of it does not.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let household = cat(&db, "Household");

    save(
        &db,
        &txn(
            day("2026-04-02"),
            amounts(5_000, 0),
            vec![split(groceries, 3_000, 0), split(household, 2_000, 0)],
        ),
    );
    spend_on(&db, "2026-04-20", groceries, 4_550);

    let by_month =
        service::spend_by_month(&db, groceries, months((2026, 4), (2026, 4))).expect("spend");

    // $30.00 of the split receipt plus $45.50 on its own = $75.50.
    assert_eq!(by_month.get(&ym(2026, 4)).copied(), Some(m(7_550)));
    assert_clean(&db);
}

#[test]
fn spend_by_month_ignores_archived_transactions() {
    // An archived receipt is one the user has taken back. Counting it holds an
    // envelope down against money that was never really spent, and no report
    // shows the receipt that is doing it.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");

    spend_on(&db, "2026-03-05", groceries, 6_000);
    let mistake = spend_on(&db, "2026-03-06", groceries, 40_000);
    transactions::archive(&db, mistake).expect("archive");

    let by_month =
        service::spend_by_month(&db, groceries, months((2026, 3), (2026, 3))).expect("spend");
    assert_eq!(
        by_month.get(&ym(2026, 3)).copied().unwrap_or(Money::ZERO),
        m(6_000),
        "only the receipt that still stands may count"
    );
    assert_clean(&db);
}

// ---------------------------------------------------------------------------
// budget_status
// ---------------------------------------------------------------------------

#[test]
fn budget_status_covers_budgeted_categories_that_have_no_line_yet() {
    // The list is the budget *screen*, not a list of budgets. A category with
    // no line is exactly the row a UI turns into "set a budget", so it must be
    // present, and it must be recognisable as unbudgeted rather than as a $0
    // budget.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let travel = cat(&db, "Travel");
    set_line(&db, &record(travel, Period::Yearly, (2026, 1), 120_000));
    spend_on(&db, "2026-08-03", groceries, 7_500);

    let rows = service::budget_status(&db, ym(2026, 8)).expect("budget_status");

    let unbudgeted = row(&rows, "Groceries");
    assert!(
        unbudgeted.line.is_none(),
        "Groceries has no budget line; got {:?}",
        unbudgeted.line
    );
    assert!(
        unbudgeted.status.is_none(),
        "with no line there is no funded balance to report"
    );
    assert_eq!(
        unbudgeted.spent_this_month,
        m(7_500),
        "spending is still reported for an unbudgeted category"
    );
    assert_eq!(unbudgeted.group_name, "Frequent");

    let budgeted = row(&rows, "Travel");
    assert!(budgeted.line.is_some());
    assert!(budgeted.status.is_some());

    // The system categories are `is_budgeted = 0`: budgeting "Transfer" is
    // meaningless and budgeting "Uncategorized" rewards leaving things there.
    for hidden in ["Uncategorized", "Transfer", "Reimbursable"] {
        assert!(
            !rows.iter().any(|r| r.category_name == hidden),
            "`{hidden}` is not a budgeted category and must not be on the screen"
        );
    }
    assert_clean(&db);
}

#[test]
fn budget_status_drops_a_category_once_it_is_archived() {
    let db = seeded_db();
    let hobbies = cat(&db, "Hobbies");
    assert!(
        service::budget_status(&db, ym(2026, 8))
            .expect("budget_status")
            .iter()
            .any(|r| r.category_name == "Hobbies")
    );

    categories::archive(&db, hobbies).expect("archive");
    assert!(
        !service::budget_status(&db, ym(2026, 8))
            .expect("budget_status")
            .iter()
            .any(|r| r.category_name == "Hobbies"),
        "a retired category must leave the budget screen"
    );
}

#[test]
fn funding_and_overspending_are_reported_separately_and_disagree() {
    // A monthly bill is paid, not saved for, so its `on_track` asks what is
    // still outstanding this month and `spend` asks whether more went out than
    // was budgeted. A $400 envelope with exactly $400 spent satisfies both, so
    // that case no longer separates them; the overspend does. Nothing has gone
    // unpaid, so funding stays `OnTrack` while `spend.overspent_by` — the only
    // measure a UI may ever render as "over budget" — reports the excess.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let mut line = record(groceries, Period::Monthly, (2026, 8), 40_000);
    line.rollover = false;
    set_line(&db, &line);
    spend_on(&db, "2026-08-12", groceries, 40_000);

    let status = status_for(&db, groceries, ym(2026, 8));
    let funded = status.status.as_ref().expect("a line means a status");

    assert_eq!(funded.on_track, OnTrack::OnTrack, "the bill is settled");
    assert_eq!(
        funded.funded_balance,
        Money::ZERO,
        "the envelope is empty, which is what paying a monthly bill looks like"
    );
    assert_eq!(funded.spend.budgeted, m(40_000));
    assert_eq!(funded.spend.spent, m(40_000));
    assert_eq!(funded.spend.remaining, Money::ZERO);
    assert_eq!(
        funded.spend.overspent_by,
        Money::ZERO,
        "spending exactly to plan is not overspending"
    );
    assert_eq!(status.spent_this_month, m(40_000));

    // Another $150.00 out the door: still nothing outstanding, and now over
    // budget. The two measures part company here, and only here.
    spend_on(&db, "2026-08-20", groceries, 15_000);
    let over = status_for(&db, groceries, ym(2026, 8));
    let over = over.status.as_ref().expect("a line means a status");
    assert_eq!(
        over.on_track,
        OnTrack::OnTrack,
        "an overspend is not a funding surplus, so this stops at on track"
    );
    assert_eq!(over.spend.overspent_by, m(15_000));
    assert_clean(&db);
}

#[test]
fn an_unpaid_monthly_bill_is_the_case_that_reads_behind() {
    // The other half of the rule, and the reading that makes `Behind` worth
    // showing: with nothing paid, the whole month's budget is outstanding.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let mut line = record(groceries, Period::Monthly, (2026, 8), 40_000);
    line.rollover = false;
    set_line(&db, &line);

    let status = status_for(&db, groceries, ym(2026, 8));
    let funded = status.status.as_ref().expect("a line means a status");
    assert_eq!(funded.on_track, OnTrack::Behind(m(40_000)));
    assert_eq!(
        funded.spend.overspent_by,
        Money::ZERO,
        "an unpaid bill is not an overspend either"
    );
    assert_clean(&db);
}

#[test]
fn overspending_shows_up_only_in_the_spend_status() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let mut line = record(groceries, Period::Monthly, (2026, 8), 40_000);
    line.rollover = false;
    set_line(&db, &line);
    spend_on(&db, "2026-08-12", groceries, 52_500);

    let status = status_for(&db, groceries, ym(2026, 8));
    let funded = status.status.as_ref().expect("status");
    // $400.00 budgeted, $525.00 spent: $125.00 over.
    assert_eq!(funded.spend.remaining, m(-12_500));
    assert_eq!(funded.spend.overspent_by, m(12_500));
    assert_clean(&db);
}

#[test]
fn a_twelve_hundred_a_year_line_is_a_hundred_a_month_and_eight_hundred_funded_by_august() {
    // The milestone's acceptance criterion, end to end through storage:
    // $1200/yr from 2026-01, funded as scheduled and with nothing spent, reads
    // in August as $100.00 this month, 8 x $100.00 = $800.00 contributed, and
    // exactly on schedule. The eight deposits have to be recorded, because the
    // balance is built from money that was set aside and not from the plan.
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    fund_on_plan(&db, insurance, ym(2026, 8));

    let status = status_for(&db, insurance, ym(2026, 8));
    let funded = status.status.as_ref().expect("status");

    assert_eq!(funded.monthly_contribution, m(10_000));
    assert_eq!(funded.contributed_to_date, m(80_000));
    assert_eq!(funded.spent_to_date, Money::ZERO);
    assert_eq!(funded.funded_balance, m(80_000));
    assert_eq!(funded.target, m(120_000));
    assert_eq!(funded.on_track, OnTrack::OnTrack);
    assert_eq!(status.spent_this_month, Money::ZERO);

    // …and the same row read through the whole-screen call agrees.
    let rows = service::budget_status(&db, ym(2026, 8)).expect("budget_status");
    let listed = row(&rows, "Car Repair");
    assert_eq!(
        listed.status.as_ref().map(|s| s.funded_balance),
        Some(m(80_000))
    );
    assert_eq!(listed.line.as_ref().map(|l| l.amount), Some(m(120_000)));
    assert_clean(&db);
}

#[test]
fn only_recorded_contributions_fund_a_sinking_fund() {
    // The plan is not the fact. A $1200/yr line nobody has transferred a cent
    // into has nothing banked, however faithfully its schedule says $100 a
    // month. Funding it from the schedule answered "will the $1200 be there in
    // December" out of the plan itself, which is the one question that must be
    // answered from what actually happened.
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));

    let unfunded = status_for(&db, insurance, ym(2026, 8));
    let unfunded = unfunded.status.as_ref().expect("status");
    assert_eq!(unfunded.contributed_to_date, Money::ZERO);
    assert_eq!(unfunded.funded_balance, Money::ZERO);
    assert_eq!(unfunded.on_track, OnTrack::Behind(m(80_000)));
    assert_eq!(
        unfunded.monthly_contribution,
        m(10_000),
        "the schedule still says what it always said; only the balance stopped believing it"
    );

    // Two months genuinely set aside close two months of the gap.
    budgets::set_contribution(&db, insurance, ym(2026, 2), m(10_000)).expect("set_contribution");
    budgets::set_contribution(&db, insurance, ym(2026, 3), m(10_000)).expect("set_contribution");
    let partly = status_for(&db, insurance, ym(2026, 8));
    let partly = partly.status.as_ref().expect("status");
    assert_eq!(partly.funded_balance, m(20_000));
    assert_eq!(partly.on_track, OnTrack::Behind(m(60_000)));

    // A second figure for a month already recorded is a correction to it, not
    // a second deposit; adding would inflate the very number this table exists
    // to make trustworthy.
    budgets::set_contribution(&db, insurance, ym(2026, 3), m(15_000)).expect("set_contribution");
    let corrected = status_for(&db, insurance, ym(2026, 8));
    assert_eq!(corrected.status.expect("status").funded_balance, m(25_000));
    assert_clean(&db);
}

#[test]
fn an_adjustment_moves_the_funded_balance_by_exactly_its_amount() {
    // The "I threw an extra $50 at it" lever, and the "write this overspend
    // off so it stops propagating through every later rollover" lever, are the
    // same lever.
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    // Kept on plan, so the `Ahead` below is the adjustment's doing and not an
    // artefact of a fund nobody has paid into.
    fund_on_plan(&db, insurance, ym(2026, 8));

    let before = status_for(&db, insurance, ym(2026, 8));
    let before_balance = before.status.as_ref().expect("status").funded_balance;

    budgets::add_adjustment(&db, insurance, ym(2026, 5), m(5_000), Some("tax refund"))
        .expect("add_adjustment");

    let after = status_for(&db, insurance, ym(2026, 8));
    let after_status = after.status.as_ref().expect("status");
    assert_eq!(
        after_status.funded_balance - before_balance,
        m(5_000),
        "an adjustment moves the balance by its own amount and nothing else"
    );
    assert_eq!(
        after_status.contributed_to_date,
        before.status.as_ref().expect("status").contributed_to_date,
        "an adjustment is not a contribution; the schedule is unchanged"
    );
    assert_eq!(after_status.on_track, OnTrack::Ahead(m(5_000)));
    assert_clean(&db);
}

#[test]
fn spending_shows_up_against_the_line_it_belongs_to() {
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    fund_on_plan(&db, insurance, ym(2026, 8));
    spend_on(&db, "2026-03-14", insurance, 120_000);

    let status = status_for(&db, insurance, ym(2026, 8));
    let funded = status.status.as_ref().expect("status");
    // Eight contributions of $100.00 with the whole $1200.00 bill already paid
    // leaves the fund $400.00 short of its schedule.
    assert_eq!(funded.spent_to_date, m(120_000));
    assert_eq!(funded.funded_balance, m(80_000 - 120_000));
    assert_eq!(funded.on_track, OnTrack::Behind(m(120_000)));
    assert_eq!(
        status.spent_this_month,
        Money::ZERO,
        "the bill was paid in March, not in August"
    );
    assert_clean(&db);
}

// ---------------------------------------------------------------------------
// Rollover
// ---------------------------------------------------------------------------

#[test]
fn a_non_rollover_monthly_envelope_starts_each_month_from_zero() {
    // Groceries: overspending in one month is that month's problem and must not
    // follow the user into the next.
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let mut line = record(groceries, Period::Monthly, (2026, 1), 20_000);
    line.rollover = false;
    set_line(&db, &line);
    spend_on(&db, "2026-01-15", groceries, 5_000);

    // January: $200.00 budgeted less $50.00 spent.
    let january = status_for(&db, groceries, ym(2026, 1));
    assert_eq!(
        january.status.as_ref().expect("status").funded_balance,
        m(15_000)
    );

    // February starts fresh at the month's full $200.00 — January's leftover
    // $150.00 does not come with it.
    let february = status_for(&db, groceries, ym(2026, 2));
    assert_eq!(
        february.status.as_ref().expect("status").funded_balance,
        m(20_000)
    );
    assert_clean(&db);
}

#[test]
fn a_non_rollover_yearly_line_still_accumulates_inside_its_year() {
    // "No rollover" resets at the *cycle* boundary, not every month. A yearly
    // line that reset monthly could never reach its own target, which would
    // make the yearly period useless.
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    let mut line = record(insurance, Period::Yearly, (2026, 1), 120_000);
    line.rollover = false;
    set_line(&db, &line);
    fund_on_plan(&db, insurance, ym(2027, 1));

    // Eight months of $100.00 have accumulated toward the bill.
    assert_eq!(
        status_for(&db, insurance, ym(2026, 8))
            .status
            .expect("status")
            .funded_balance,
        m(80_000)
    );
    assert_eq!(
        status_for(&db, insurance, ym(2026, 12))
            .status
            .expect("status")
            .funded_balance,
        m(120_000),
        "the whole target is funded by the last month of the cycle"
    );
    // The anniversary starts the next cycle from zero, so January is one
    // contribution and not thirteen.
    assert_eq!(
        status_for(&db, insurance, ym(2027, 1))
            .status
            .expect("status")
            .funded_balance,
        m(10_000)
    );
    assert_clean(&db);
}

// ---------------------------------------------------------------------------
// The whole screen
// ---------------------------------------------------------------------------

#[test]
fn budget_status_stays_correct_across_a_full_chart_of_accounts() {
    // Thirty-odd categories, some budgeted and some not, some spent against and
    // some not. The interesting failure at this size is not slowness but a
    // per-category query that quietly pairs a line with the wrong row, or a
    // join that drops the categories with no line — both of which look fine on
    // a two-category fixture.
    let db = seeded_db();
    let groups = categories::list_groups(&db).expect("list_groups");
    let quality = groups
        .iter()
        .find(|g| g.name == "Quality of Life")
        .expect("the seed ships a Quality of Life group");
    for i in 0..10 {
        categories::create(&db, quality.id, &format!("Extra {i}")).expect("create category");
    }

    let as_of = ym(2026, 8);
    let budgeted: Vec<_> = categories::list(&db)
        .expect("list")
        .into_iter()
        .filter(|c| c.is_budgeted)
        .collect();
    assert!(
        budgeted.len() >= 30,
        "this test needs a chart of accounts worth the name; got {}",
        budgeted.len()
    );

    // Every third category gets a line, every fifth gets some spending, so the
    // four combinations of (line, spend) all occur.
    let mut expected_lines: Vec<CategoryId> = Vec::new();
    let mut expected_spend: Vec<(CategoryId, Money)> = Vec::new();
    for (i, category) in budgeted.iter().enumerate() {
        if i % 3 == 0 {
            let cents = 10_000 + i64::try_from(i).expect("small index") * 100;
            set_line(&db, &record(category.id, Period::Monthly, (2026, 1), cents));
            expected_lines.push(category.id);
        }
        if i % 5 == 0 {
            let cents = 2_500 + i64::try_from(i).expect("small index") * 10;
            spend_on(&db, "2026-08-09", category.id, cents);
            expected_spend.push((category.id, m(cents)));
        }
    }

    let rows = service::budget_status(&db, as_of).expect("budget_status");

    let mut got: Vec<CategoryId> = rows.iter().map(|r| r.category_id).collect();
    let mut want: Vec<CategoryId> = budgeted.iter().map(|c| c.id).collect();
    got.sort_unstable();
    want.sort_unstable();
    assert_eq!(
        got, want,
        "every budgeted, live category appears exactly once"
    );

    for r in &rows {
        match (&r.line, &r.status) {
            (Some(line), Some(status)) => {
                assert_eq!(
                    line.category_id, r.category_id,
                    "`{}` was paired with another category's line",
                    r.category_name
                );
                assert_eq!(status.category_id, r.category_id);
                assert_eq!(
                    status.monthly_contribution,
                    monthly_contribution(line, as_of),
                    "`{}`'s contribution must be its own line's",
                    r.category_name
                );
                assert!(expected_lines.contains(&r.category_id));
            }
            (None, None) => assert!(!expected_lines.contains(&r.category_id)),
            (line, status) => panic!(
                "`{}` has a line without a status or the reverse: {line:?} / {status:?}",
                r.category_name
            ),
        }

        let want_spend = expected_spend
            .iter()
            .find(|(id, _)| *id == r.category_id)
            .map_or(Money::ZERO, |(_, amount)| *amount);
        assert_eq!(
            r.spent_this_month, want_spend,
            "`{}`'s August spending",
            r.category_name
        );
    }

    // And the single-category call agrees with the screen, row for row.
    for r in &rows {
        let single = status_for(&db, r.category_id, as_of);
        assert_eq!(single.category_id, r.category_id);
        assert_eq!(single.spent_this_month, r.spent_this_month);
        assert_eq!(
            single.line.as_ref().map(|l| l.id),
            r.line.as_ref().map(|l| l.id),
            "`{}` reads differently one at a time than in the list",
            r.category_name
        );
    }

    assert_clean(&db);
}

#[test]
fn a_lines_own_contribution_schedule_is_what_the_status_reports() {
    // Guards the join, not the arithmetic: two categories with different
    // cadences must not be handed each other's schedule.
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    let travel = cat(&db, "Travel");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    set_line(
        &db,
        &record(travel, Period::EveryNMonths(3), (2026, 1), 30_000),
    );

    let rows = service::budget_status(&db, ym(2026, 8)).expect("budget_status");
    for name in ["Car Repair", "Travel"] {
        let r = row(&rows, name);
        let line = line_of(r);
        assert_eq!(
            r.status.as_ref().expect("status").monthly_contribution,
            monthly_contribution(line, ym(2026, 8)),
            "{name}"
        );
    }

    // $1200/yr is $100/month; $300/quarter is also $100/month, and they must
    // arrive at it through their own cadence rather than by coincidence.
    assert_eq!(line_of(row(&rows, "Car Repair")).period, Period::Yearly);
    assert_eq!(
        line_of(row(&rows, "Travel")).period,
        Period::EveryNMonths(3)
    );
    assert_clean(&db);
}

#[test]
fn a_month_before_the_line_starts_reports_no_contribution_yet() {
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));

    // The status is *as of* a month, and in December 2025 the line is not in
    // force: it is reported as unbudgeted, exactly like a category that has no
    // line at all. Reporting next year's line here would show December a
    // contribution it never made.
    let status = status_for(&db, insurance, ym(2025, 12));
    assert!(
        status.line.is_none(),
        "a line that has not started yet is not in force; got {:?}",
        status.line
    );
    assert!(
        status.status.is_none(),
        "no line in force means no funded status"
    );
    assert_eq!(status.spent_this_month, Money::ZERO);

    // …and it appears the moment it starts.
    let january = status_for(&db, insurance, ym(2026, 1));
    assert_eq!(
        january
            .status
            .as_ref()
            .expect("status")
            .monthly_contribution,
        m(10_000)
    );
    assert_clean(&db);
}

// ---------------------------------------------------------------------------
// month_totals
// ---------------------------------------------------------------------------

#[test]
fn month_totals_add_up_the_month_rather_than_the_cycle() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let gas = cat(&db, "Gas");

    set_line(&db, &record(groceries, Period::Monthly, (2026, 1), 20_000));
    set_line(&db, &record(gas, Period::Monthly, (2026, 1), 30_000));

    spend_on(&db, "2026-08-04", groceries, 7_550);
    spend_on(&db, "2026-08-19", gas, 4_200);
    // Another month's money, which this month's total must not claim.
    spend_on(&db, "2026-07-30", groceries, 99_900);

    let totals = service::month_totals(&db, ym(2026, 8)).expect("month_totals");

    assert_eq!(totals.budgeted, m(50_000), "$200.00 plus $300.00");
    assert_eq!(totals.spent, m(11_750), "$75.50 plus $42.00");
    assert_clean(&db);
}

#[test]
fn a_yearly_line_contributes_its_monthly_share_to_the_total() {
    let db = seeded_db();
    let insurance = cat(&db, "Car Repair");
    let groceries = cat(&db, "Groceries");

    // $780.00 a year is $65.00 a month. Putting the whole bill into a month's
    // budget total would swamp every other envelope and answer a question
    // nobody asked.
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 78_000));
    set_line(&db, &record(groceries, Period::Monthly, (2026, 1), 20_000));

    let totals = service::month_totals(&db, ym(2026, 8)).expect("month_totals");

    assert_eq!(totals.budgeted, m(26_500), "$65.00 plus $200.00");
    assert_clean(&db);
}

#[test]
fn spending_with_no_budget_still_counts_as_spent() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let hobbies = cat(&db, "Hobbies");

    set_line(&db, &record(groceries, Period::Monthly, (2026, 1), 20_000));
    // Nobody budgeted for this, but the money still left the account. Hiding
    // it would make the total disagree with the expense list.
    spend_on(&db, "2026-08-11", hobbies, 3_000);

    let totals = service::month_totals(&db, ym(2026, 8)).expect("month_totals");

    assert_eq!(totals.budgeted, m(20_000));
    assert_eq!(totals.spent, m(3_000));
    assert_clean(&db);
}

#[test]
fn a_month_with_nothing_budgeted_totals_zero_rather_than_failing() {
    let db = seeded_db();

    let totals = service::month_totals(&db, ym(2026, 8)).expect("month_totals");

    assert_eq!(totals.budgeted, Money::ZERO);
    assert_eq!(totals.spent, Money::ZERO);
    assert_clean(&db);
}

// ---------------------------------------------------------------------------
// Changing a budget that turned out wrong
// ---------------------------------------------------------------------------

/// The amount in force for `category` in `month`, and whether it rolls over.
fn amount_in(db: &Db, category: CategoryId, month: YearMonth) -> Option<(i64, bool)> {
    budgets::for_category(db, category, month)
        .expect("for_category")
        .map(|l| (l.line.amount.cents(), l.line.rollover))
}

#[test]
fn one_month_changes_that_month_and_leaves_both_sides_as_they_were() {
    let db = seeded_db();
    let gifts = cat(&db, "Gifts");
    let mut line = record(gifts, Period::Monthly, (2026, 1), 4_000);
    line.rollover = false;
    set_line(&db, &line);

    // A birthday in August.
    service::set_budget_for_month(&db, gifts, ym(2026, 8), m(15_000)).expect("set");

    assert_eq!(amount_in(&db, gifts, ym(2026, 7)), Some((4_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 8)), Some((15_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 9)), Some((4_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2027, 6)), Some((4_000, false)));

    // Again in the same month restates it rather than splitting further.
    service::set_budget_for_month(&db, gifts, ym(2026, 8), m(12_000)).expect("again");
    assert_eq!(amount_in(&db, gifts, ym(2026, 8)), Some((12_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 9)), Some((4_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 7)), Some((4_000, false)));
    assert_clean(&db);
}

#[test]
fn one_month_on_a_line_that_ended_leaves_no_budget_after_it() {
    let db = seeded_db();
    let gifts = cat(&db, "Gifts");
    let mut line = record(gifts, Period::Monthly, (2026, 1), 4_000);
    line.period_end = Some(ym(2026, 8));
    set_line(&db, &line);

    service::set_budget_for_month(&db, gifts, ym(2026, 8), m(9_000)).expect("set");
    assert_eq!(amount_in(&db, gifts, ym(2026, 8)), Some((9_000, true)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 9)), None);
}

#[test]
fn one_month_with_no_budget_is_a_budget_for_that_month_only() {
    let db = seeded_db();
    let gifts = cat(&db, "Gifts");
    service::set_budget_for_month(&db, gifts, ym(2026, 8), m(5_000)).expect("set");
    assert_eq!(amount_in(&db, gifts, ym(2026, 7)), None);
    assert_eq!(amount_in(&db, gifts, ym(2026, 8)), Some((5_000, false)));
    assert_eq!(amount_in(&db, gifts, ym(2026, 9)), None);
}

#[test]
fn one_month_of_a_yearly_budget_is_refused_and_changes_nothing() {
    let db = seeded_db();
    let travel = cat(&db, "Travel");
    set_line(&db, &record(travel, Period::Yearly, (2026, 1), 120_000));

    let refused = service::set_budget_for_month(&db, travel, ym(2026, 8), m(30_000));
    assert!(refused.is_err());
    assert_eq!(amount_in(&db, travel, ym(2026, 8)), Some((120_000, true)));
}

#[test]
fn from_now_on_changes_the_amount_and_keeps_the_rest() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    set_line(&db, &record(groceries, Period::Monthly, (2026, 1), 60_000));

    service::change_budget_amount(&db, groceries, ym(2026, 8), m(70_000)).expect("change");

    // The months before keep their figure; carry-over is untouched.
    assert_eq!(amount_in(&db, groceries, ym(2026, 7)), Some((60_000, true)));
    assert_eq!(amount_in(&db, groceries, ym(2026, 8)), Some((70_000, true)));
    assert_eq!(amount_in(&db, groceries, ym(2027, 3)), Some((70_000, true)));

    // And spending is measured against the new figure in the month itself.
    spend_on(&db, "2026-08-10", groceries, 65_000);
    let status = service::budget_status(&db, ym(2026, 8)).expect("status");
    let row = status
        .iter()
        .find(|r| r.category_id == groceries)
        .expect("row");
    let spend = row.status.as_ref().expect("budgeted").spend;
    assert_eq!(spend.budgeted.cents(), 70_000);
    assert_eq!(spend.overspent_by, Money::ZERO);
}

/// Tithing, budgeted from October, and December's budget already changed —
/// the state in which November could not be corrected at all.
fn changed_again_in_december(db: &Db) -> CategoryId {
    let tithing = cat(db, "Gifts");
    set_line(db, &record(tithing, Period::Monthly, (2026, 10), 50_000));
    service::change_budget_amount(db, tithing, ym(2026, 12), m(60_000)).expect("december on");
    tithing
}

#[test]
fn an_earlier_month_can_be_changed_alone_after_a_later_one_was() {
    let db = seeded_db();
    let tithing = changed_again_in_december(&db);

    service::set_budget_for_month(&db, tithing, ym(2026, 11), m(55_000)).expect("november");

    assert_eq!(
        amount_in(&db, tithing, ym(2026, 10)).map(|a| a.0),
        Some(50_000)
    );
    assert_eq!(
        amount_in(&db, tithing, ym(2026, 11)).map(|a| a.0),
        Some(55_000)
    );
    assert_eq!(
        amount_in(&db, tithing, ym(2026, 12)).map(|a| a.0),
        Some(60_000)
    );
}

#[test]
fn from_an_earlier_month_on_replaces_the_later_change_rather_than_refusing() {
    // "November and future months" used to collide with December's line and
    // refuse the whole change. December is a future month; it takes the figure.
    let db = seeded_db();
    let tithing = changed_again_in_december(&db);

    service::change_budget_amount(&db, tithing, ym(2026, 11), m(55_000)).expect("november on");

    assert_eq!(
        amount_in(&db, tithing, ym(2026, 10)).map(|a| a.0),
        Some(50_000)
    );
    assert_eq!(
        amount_in(&db, tithing, ym(2026, 11)).map(|a| a.0),
        Some(55_000)
    );
    assert_eq!(
        amount_in(&db, tithing, ym(2027, 3)).map(|a| a.0),
        Some(55_000)
    );
}

#[test]
fn the_budget_editor_from_an_earlier_month_on_replaces_the_later_change_too() {
    let db = seeded_db();
    let tithing = changed_again_in_december(&db);
    // A one-month figure further out is a later line as well.
    service::set_budget_for_month(&db, tithing, ym(2027, 2), m(90_000)).expect("february");

    let mut rec = record(tithing, Period::Monthly, (2026, 11), 55_000);
    rec.rollover = false;
    service::set_budget(&db, &rec).expect("november on");

    assert_eq!(
        amount_in(&db, tithing, ym(2026, 10)).map(|a| a.0),
        Some(50_000)
    );
    for month in [ym(2026, 11), ym(2026, 12), ym(2027, 2), ym(2027, 6)] {
        assert_eq!(
            amount_in(&db, tithing, month).map(|a| a.0),
            Some(55_000),
            "{month}"
        );
    }
}

// ---------------------------------------------------------------------------
// A yearly bill, paid a month at a time
// ---------------------------------------------------------------------------

/// The status of `category` in `month`, from the screen's own query.
fn status_in(db: &Db, category: CategoryId, month: YearMonth) -> CategoryBudgetStatus {
    service::budget_status(db, month)
        .expect("status")
        .into_iter()
        .find(|r| r.category_id == category)
        .expect("row")
}

#[test]
fn a_yearly_bill_is_funded_by_the_expenses_filed_under_it() {
    // $1,200 a year of car insurance, in Bills. Each month's $100 is set aside
    // as an expense — a bank transfer filed under the bill — and nothing is
    // recorded anywhere else.
    let db = seeded_db();
    let insurance = cat(&db, "Car Insurance");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    for month in 1..=5 {
        spend_on(&db, &format!("2026-{month:02}-05"), insurance, 10_000);
    }

    // August: five months put aside, eight asked for.
    let row = status_in(&db, insurance, ym(2026, 8));
    let status = row.status.expect("budgeted");
    assert_eq!(status.funded_balance, m(50_000));
    assert_eq!(status.target, m(120_000));
    assert_eq!(status.on_track, OnTrack::Behind(m(30_000)));
    // It weighs on the month like a monthly bill: $100 asked of August.
    assert_eq!(status.monthly_contribution, m(10_000));

    // May, the last month paid: exactly on schedule.
    let may = status_in(&db, insurance, ym(2026, 5))
        .status
        .expect("budgeted");
    assert_eq!(may.on_track, OnTrack::OnTrack);

    // The month's set-aside is that month's spending.
    assert_eq!(
        status_in(&db, insurance, ym(2026, 3)).spent_this_month,
        m(10_000)
    );
}

#[test]
fn a_yearly_bill_paid_ahead_reads_ahead() {
    let db = seeded_db();
    let insurance = cat(&db, "Car Insurance");
    set_line(&db, &record(insurance, Period::Yearly, (2026, 1), 120_000));
    spend_on(&db, "2026-01-05", insurance, 30_000);

    let status = status_in(&db, insurance, ym(2026, 2))
        .status
        .expect("budgeted");
    assert_eq!(status.funded_balance, m(30_000));
    assert_eq!(status.on_track, OnTrack::Ahead(m(10_000)));
}

#[test]
fn a_yearly_sinking_fund_outside_bills_is_still_funded_by_what_is_saved() {
    // Travel is not a bill: spending on it draws the fund down, and only what
    // is recorded as set aside fills it.
    let db = seeded_db();
    let travel = cat(&db, "Travel");
    set_line(&db, &record(travel, Period::Yearly, (2026, 1), 120_000));
    spend_on(&db, "2026-01-05", travel, 10_000);

    let status = status_in(&db, travel, ym(2026, 1))
        .status
        .expect("budgeted");
    assert_eq!(status.funded_balance, m(-10_000));
    assert_eq!(status.on_track, OnTrack::Behind(m(20_000)));
}

// ---------------------------------------------------------------------------
// Limit, bill or fund
// ---------------------------------------------------------------------------

use raven_core::repo::categories::BudgetKind;

fn kind_of(db: &Db, name: &str) -> BudgetKind {
    categories::resolve(db, name).expect("resolve").kind
}

#[test]
fn a_category_nobody_has_classified_keeps_the_kind_it_always_had() {
    let db = seeded_db();
    // Owed through its group, else a limit. Never a fund: a sinking fund kept
    // the old way is funded by its contributions, not by what is filed there.
    assert_eq!(kind_of(&db, "Rent"), BudgetKind::Bill);
    assert_eq!(kind_of(&db, "Car Repair"), BudgetKind::Limit);
    assert_eq!(kind_of(&db, "Groceries"), BudgetKind::Limit);
}

#[test]
fn a_chosen_kind_outranks_the_group() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    let rent = cat(&db, "Rent");
    categories::set_kind(&db, groceries, BudgetKind::Bill).expect("bill");
    categories::set_kind(&db, rent, BudgetKind::Limit).expect("limit");

    assert_eq!(kind_of(&db, "Groceries"), BudgetKind::Bill);
    assert_eq!(kind_of(&db, "Rent"), BudgetKind::Limit);
    let groceries_row = categories::resolve(&db, "Groceries").expect("resolve");
    assert!(groceries_row.group_is_obligation, "a bill is owed");
    let rent_row = categories::resolve(&db, "Rent").expect("resolve");
    assert!(!rent_row.group_is_obligation, "a limit is not");
}

#[test]
fn a_fund_is_funded_by_what_is_filed_under_it_and_says_how_far_behind_it_is() {
    let db = seeded_db();
    let vacation = cat(&db, "Gifts");
    categories::set_kind(&db, vacation, BudgetKind::Fund).expect("fund");
    // $1,200 by the end of July next year: $100 a month from August.
    let mut goal = record(
        vacation,
        Period::ByDate {
            due: day("2027-07-31"),
        },
        (2026, 8),
        120_000,
    );
    goal.rollover = false;
    service::set_budget(&db, &goal).expect("goal");

    spend_on(&db, "2026-08-05", vacation, 10_000);
    spend_on(&db, "2026-09-12", vacation, 5_000);

    let september = status_for(&db, vacation, ym(2026, 9));
    let status = september.status.expect("budgeted");
    // Put in: everything filed under it so far, not a balance drawn down by it.
    assert_eq!(status.funded_balance, m(15_000));
    // Two months in, $200 should be there; $150 is.
    assert_eq!(status.on_track, OnTrack::Behind(m(5_000)));
    assert_eq!(september.spent_this_month, m(5_000));
    assert_eq!(september.kind, BudgetKind::Fund);
}

#[test]
fn choosing_the_kind_a_category_already_has_is_not_an_edit() {
    let db = seeded_db();
    let groceries = cat(&db, "Groceries");
    categories::set_kind(&db, groceries, BudgetKind::Limit).expect("first");
    let logged = |db: &Db| -> i64 {
        db.conn()
            .query_row(
                "SELECT count(*) FROM sync_change WHERE entity = 'category'",
                [],
                |r| r.get(0),
            )
            .expect("count")
    };
    let hlc = |db: &Db| -> String {
        db.conn()
            .query_row(
                "SELECT hlc FROM sync_change WHERE entity = 'category'
                  AND entity_uuid = (SELECT uuid FROM category WHERE id = ?1)",
                [groceries.get()],
                |r| r.get(0),
            )
            .expect("hlc")
    };
    let (count, before) = (logged(&db), hlc(&db));
    categories::set_kind(&db, groceries, BudgetKind::Limit).expect("again");
    assert_eq!(logged(&db), count);
    assert_eq!(hlc(&db), before, "not stamped again");
}

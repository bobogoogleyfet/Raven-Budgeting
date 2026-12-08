import 'package:flutter/material.dart';

import '../api.dart';
import '../breakpoints.dart';
import '../fab.dart';
import '../dates.dart';
import '../money.dart';
import '../widgets/budget_ring.dart';
import '../widgets/chart_palette.dart';
import '../widgets/money_text.dart';
import '../widgets/section.dart';
import 'adjust_budget_dialog.dart';

/// How many recent expenses the overview shows. Three is what fits under the
/// ring on a phone, and the whole list is one tap away.
const int _recentCount = 3;

typedef BudgetLoader = Future<List<BudgetRow>> Function(String month);
typedef TotalsLoader = Future<MonthTotals> Function(String month);
typedef RecentLoader = Future<List<TxnSummary>> Function(int limit);

/// The budget at a glance, and what was spent most recently.
class HomeScreen extends StatefulWidget {
  const HomeScreen({
    super.key,
    this.onSetBudget,
    this.onOpenBudgets,
    this.loadBudget = budgetStatus,
    this.loadTotals = monthTotals,
    this.loadRecent = _recent,
    this.setForMonth = setBudgetForMonth,
    this.changeFromMonth = changeBudgetAmount,
    this.month,
  });

  /// Offered where a new user first notices there is no budget.
  final VoidCallback? onSetBudget;

  /// Where the full list of budgets lives.
  final VoidCallback? onOpenBudgets;

  final BudgetLoader loadBudget;
  final TotalsLoader loadTotals;
  final RecentLoader loadRecent;

  /// Correct a category's budget for one month, or from a month on — from the
  /// dialog a category that went over opens.
  final BudgetChange setForMonth;
  final BudgetChange changeFromMonth;

  /// The month to report on, as `YYYY-MM`. Defaults to this one, read from the
  /// local clock — the core is not allowed to read it.
  final String? month;

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

Future<List<TxnSummary>> _recent(int limit) =>
    listTransactions(TxnQuery(limit: limit));

class _HomeScreenState extends State<HomeScreen> {
  late Future<(List<BudgetRow>, MonthTotals, List<TxnSummary>)> _overview;
  late String _month;

  @override
  void initState() {
    super.initState();
    _month = widget.month ?? thisMonth();
    _load();
  }

  void _load() {
    _overview = (
      widget.loadBudget(_month),
      widget.loadTotals(_month),
      widget.loadRecent(_recentCount),
    ).wait;
  }

  void _reload() => setState(_load);

  /// A category that went over, tapped: the dialog to correct its budget, and
  /// the overview again if it was.
  Future<void> _adjust(BudgetRow row) async {
    final saved = await showAdjustBudgetDialog(
      context: context,
      row: row,
      month: _month,
      forMonth: widget.setForMonth,
      fromMonth: widget.changeFromMonth,
    );
    if (saved == true && mounted) _reload();
  }

  /// Step the month, the same control the Budget and Expenses screens have.
  void _step(int months) => setState(() {
        _month = addMonths(_month, months);
        _load();
      });

  @override
  Widget build(BuildContext context) {
    return FutureBuilder<(List<BudgetRow>, MonthTotals, List<TxnSummary>)>(
      future: _overview,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return _Failed(message: '${snapshot.error}', onRetry: _reload);
        }
        if (!snapshot.hasData) {
          return const Center(child: CircularProgressIndicator());
        }
        final (budget, totals, recent) = snapshot.requireData;
        return _Overview(
          // A new month is a new overview: a category tapped in August has no
          // business staying selected in July.
          key: ValueKey(_month),
          month: _month,
          onStep: _step,
          budget: budget.where((r) => r.isBudgeted).toList(),
          unbudgeted: budget.where((r) => !r.isBudgeted).toList(),
          totals: totals,
          recent: recent,
          onSetBudget: widget.onSetBudget,
          onOpenBudgets: widget.onOpenBudgets,
          onAdjust: _adjust,
        );
      },
    );
  }
}

class _Overview extends StatefulWidget {
  const _Overview({
    super.key,
    required this.month,
    required this.onStep,
    required this.budget,
    required this.unbudgeted,
    required this.totals,
    required this.recent,
    required this.onSetBudget,
    required this.onOpenBudgets,
    required this.onAdjust,
  });

  /// Correct the budget of a category that went over.
  final void Function(BudgetRow row) onAdjust;

  /// Set a budget, from the state where there are none.
  final VoidCallback? onSetBudget;

  /// Go to the screen that lists every budget there is.
  final VoidCallback? onOpenBudgets;

  final String month;

  /// Move [month] by this many months.
  final void Function(int months) onStep;

  final List<BudgetRow> budget;
  /// Categories with no budget line this month. Kept as rows rather than a
  /// count because the ones that have been *spent* on belong on the ring.
  final List<BudgetRow> unbudgeted;
  final MonthTotals totals;
  final List<TxnSummary> recent;

  @override
  State<_Overview> createState() => _OverviewState();
}

class _OverviewState extends State<_Overview> {
  /// The categories with an arc of their own, biggest budget first, then any
  /// spent on with no budget at all.
  ///
  /// Seven within budget get a hue each; seven is the palette's ceiling, and
  /// past it a hue is indistinguishable from one already in use. Anything over
  /// budget always gets an arc as well, however small its budget: it is drawn
  /// red rather than in a hue, so it takes none of the seven, and folding it
  /// into "Other" would hide the one thing the ring is there to show.
  List<BudgetRow> get _rows {
    final named = {
      ..._byBudget.where((r) => r.isOver),
      ..._byBudget.where((r) => !r.isOver).take(ChartPalette.slots),
    };
    return [
      for (final row in _byBudget)
        if (named.contains(row)) row,
      for (final row in widget.unbudgeted)
        if (row.spentThisMonth.value > 0) row,
    ];
  }

  /// The rest of the budgeted categories, which share one grey arc so the
  /// ring still adds up to the month. Never one that is over.
  List<BudgetRow> get _folded {
    final rows = _rows;
    return [
      for (final row in _byBudget)
        if (!rows.contains(row)) row,
    ];
  }

  List<BudgetRow> get _byBudget => [...widget.budget]..sort(
      (a, b) => (b.perMonth?.value ?? 0).compareTo(a.perMonth?.value ?? 0),
    );

  /// The colour a category's arc and its legend swatch share.
  Color _colourFor(BuildContext context, int index) {
    final rows = _rows;
    final row = rows[index];
    // Over budget, or spent on with nothing budgeted for it, which is the
    // same news.
    if (row.isOver || !row.isBudgeted) return Theme.of(context).colorScheme.error;
    final hue = rows.take(index).where((r) => r.isBudgeted && !r.isOver).length;
    return ChartPalette.of(context)[hue];
  }

  List<RingSegment> _segments(BuildContext context) {
    final rows = _rows;
    final folded = _folded;
    return [
      for (int i = 0; i < rows.length; i++)
        if (rows[i].isBudgeted)
          RingSegment(
            label: rows[i].categoryName,
            budgeted: rows[i].perMonth?.value ?? 0,
            spent: rows[i].spentThisMonth.value,
            isOver: rows[i].isOver,
            colour: _colourFor(context, i),
          )
        else
          RingSegment(
            label: rows[i].categoryName,
            // Sized by what was spent, because there is no budget to size it
            // by. Equal to `spent` so the arc fills completely: money spent
            // against no budget is entirely over, not partly.
            budgeted: rows[i].spentThisMonth.value,
            spent: rows[i].spentThisMonth.value,
            isOver: true,
            colour: _colourFor(context, i),
          ),
      if (folded.isNotEmpty)
        RingSegment(
          // One left over is not a group. Calling a single category "Other"
          // hides a name the legend is showing three lines below.
          label: folded.length == 1 ? folded.single.categoryName : 'Other',
          budgeted: folded.fold(0, (sum, r) => sum + (r.perMonth?.value ?? 0)),
          spent: folded.fold(0, (sum, r) => sum + r.spentThisMonth.value),
          // Nothing over is ever folded, so the grey arc is never red.
          isOver: false,
          colour: ChartPalette.other(context),
        ),
    ];
  }

  /// Which segment the user tapped, if any. Ring and legend share indexes;
  /// one past the last row is the folded arc.
  int? _selected;

  BudgetRow? get _selectedRow {
    final index = _selected;
    final rows = _rows;
    if (index == null || index >= rows.length) return null;
    return rows[index];
  }

  @override
  Widget build(BuildContext context) {
    final sizeClass = WindowSizeClass.of(MediaQuery.sizeOf(context).width);
    final bool wide = sizeClass != WindowSizeClass.compact;

    // The same control as the Budget and Expenses screens', in the same words.
    final monthStepper = Padding(
      padding: const EdgeInsets.fromLTRB(16, 0, 16, 0),
      child: Row(
        children: [
          IconButton(
            onPressed: () => widget.onStep(-1),
            icon: const Icon(Icons.chevron_left),
            tooltip: 'Previous month',
          ),
          Expanded(
            child: Text(
              monthLabel(widget.month),
              textAlign: TextAlign.center,
              style: Theme.of(context).textTheme.titleMedium,
            ),
          ),
          IconButton(
            onPressed: () => widget.onStep(1),
            icon: const Icon(Icons.chevron_right),
            tooltip: 'Next month',
          ),
        ],
      ),
    );

    final budgetSection = Section(
      title: 'Budget',
      child: widget.budget.isEmpty
          ? Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const EmptyNote('Nothing is budgeted yet.'),
                  FilledButton.tonalIcon(
                    onPressed: widget.onSetBudget,
                    icon: const Icon(Icons.add),
                    label: const Text('Set a budget'),
                  ),
                ],
              ),
            )
          : Column(
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
                  child: SizedBox(
                    // Big enough to read a figure inside, small enough that the
                    // legend under it is still on screen on a phone.
                    height: wide ? 280 : 240,
                    child: BudgetRing(
                      segments: _segments(context),
                      selected: _selected,
                      onSelect: (index) => setState(() => _selected = index),
                      thickness: wide ? 24 : 20,
                      centre: _Centre(
                        totals: widget.totals,
                        selected: _selectedRow,
                        folded: _selected != null && _selected! >= _rows.length
                            ? _folded
                            : const [],
                      ),
                    ),
                  ),
                ),
                _Legend(
                  rows: _rows,
                  folded: _folded,
                  colourOf: (index) => _colourFor(context, index),
                  otherColour: ChartPalette.other(context),
                  selected: _selected,
                  onSelect: (index) => setState(
                    () => _selected = _selected == index ? null : index,
                  ),
                  onAdjust: widget.onAdjust,
                  onSeeAll: widget.onOpenBudgets,
                  columns: wide ? 2 : 1,
                ),
                if (widget.unbudgeted.isNotEmpty)
                  EmptyNote(
                    '${widget.unbudgeted.length} '
                    '${widget.unbudgeted.length == 1 ? 'category has' : 'categories have'}'
                    ' no budget.',
                  ),
              ],
            ),
    );

    final recentSection = Section(
      title: 'Recent',
      subtitle: widget.recent.isEmpty ? null : 'Last $_recentCount',
      child: widget.recent.isEmpty
          ? const EmptyNote('No expenses yet.')
          : Column(
              children: [
                for (final txn in widget.recent)
                  RecentExpenseTile(txn: txn, detailed: wide),
              ],
            ),
    );

    // Space for the shell's floating button, sized to whichever button this
    // width actually gets — and nothing at medium, where it is in the rail.
    final double reserve = fabReserve(sizeClass);

    if (sizeClass == WindowSizeClass.compact ||
        sizeClass == WindowSizeClass.medium) {
      return ListView(
        padding: EdgeInsets.fromLTRB(0, 8, 0, reserve),
        children: [monthStepper, budgetSection, recentSection],
      );
    }
    return ListView(
      padding: EdgeInsets.fromLTRB(0, 8, 0, reserve),
      children: [
        monthStepper,
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(flex: 3, child: budgetSection),
            Expanded(flex: 2, child: recentSection),
          ],
        ),
      ],
    );
  }
}

/// The figure in the hole.
///
/// The one number the screen leads with, so it is the only thing at this size.
/// Proportional figures, not tabular: tabular gives every digit the width of a
/// zero, which makes a large standalone number look loose.
class _Centre extends StatelessWidget {
  const _Centre({
    required this.totals,
    required this.selected,
    this.folded = const [],
  });

  final MonthTotals totals;

  /// A tapped category, whose own figures replace the total until it is
  /// tapped again.
  final BudgetRow? selected;

  /// The categories the tapped arc stands for, when the tapped arc is the
  /// folded one.
  final List<BudgetRow> folded;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final row = selected;
    final bool over = row != null && (row.isOver || !row.isBudgeted);

    final String headline = formatMoney(row?.spentThisMonth ?? totals.spent);
    final String against = row == null
        ? 'of ${formatMoney(totals.budgeted)}'
        : row.perMonth == null
            ? 'with no budget'
            : 'of ${formatMoney(row.perMonth!)}';

    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          row?.categoryName ??
              switch (folded.length) {
                0 => 'Spent',
                1 => folded.single.categoryName,
                final n => '$n categories',
              },
          style: theme.textTheme.labelMedium
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
          textAlign: TextAlign.center,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
        ),
        const SizedBox(height: 2),
        FittedBox(
          fit: BoxFit.scaleDown,
          child: Text(
            headline,
            style: theme.textTheme.headlineMedium?.copyWith(
              fontWeight: FontWeight.w600,
              color: over ? theme.colorScheme.error : theme.colorScheme.onSurface,
            ),
            maxLines: 1,
          ),
        ),
        FittedBox(
          fit: BoxFit.scaleDown,
          child: Text(
            against,
            style: theme.textTheme.bodyMedium
                ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            maxLines: 1,
          ),
        ),
      ],
    );
  }
}

/// Which arc is which: one row per arc, in the ring's order.
///
/// The folded arc is one row saying how many it stands for. Listing every
/// budget here would make the overview a worse copy of the Budget screen, and
/// turn a summary into a page you scroll; the way to see them all is to go
/// where they are.
///
/// Over budget is named in words and carries an icon as well as the colour —
/// a state told by hue alone is a state some readers are not told at all.
class _Legend extends StatelessWidget {
  const _Legend({
    required this.rows,
    required this.folded,
    required this.colourOf,
    required this.otherColour,
    required this.selected,
    required this.onSelect,
    required this.onSeeAll,
    required this.onAdjust,
    required this.columns,
  });

  /// Open the dialog to correct a category that went over.
  final void Function(BudgetRow row) onAdjust;

  final List<BudgetRow> rows;
  final List<BudgetRow> folded;
  final Color Function(int index) colourOf;
  final Color otherColour;
  final int? selected;
  final void Function(int index) onSelect;
  final VoidCallback? onSeeAll;

  /// Two columns where there is width for them: a long legend is taller than
  /// the ring it explains, and the pair read as one block.
  final int columns;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    final entries = <Widget>[
      for (int i = 0; i < rows.length; i++)
        _LegendRow(
          label: rows[i].categoryName,
          amount: _figure(rows[i]).$1,
          word: _figure(rows[i]).$2,
          total: _yearlyBill(rows[i]) ? rows[i].budgeted : null,
          behind: _behindLine(rows[i]),
          over: _wentOver(rows[i]),
          note: rows[i].isBudgeted ? _noteFor(rows[i]) : 'No budget',
          colour: colourOf(i),
          selected: selected == i,
          // A category that went over opens the dialog to correct its budget,
          // and is picked out on the ring behind it as well.
          onTap: () {
            onSelect(i);
            if (_wentOver(rows[i])) onAdjust(rows[i]);
          },
          theme: theme,
        ),
      if (folded.isNotEmpty)
        _LegendRow(
          label: folded.length == 1
              ? folded.single.categoryName
              : '${folded.length} more categories',
          // One category still has a figure worth showing. Several do not: a
          // sum of what is left across them is a number nobody asked for, and
          // they are all on the Budget screen. None of them is ever over.
          amount: folded.length == 1 ? _figure(folded.single).$1 : null,
          word: folded.length == 1 ? _figure(folded.single).$2 : null,
          total: folded.length == 1 && _yearlyBill(folded.single)
              ? folded.single.budgeted
              : null,
          behind: folded.length == 1 ? _behindLine(folded.single) : null,
          over: false,
          note: null,
          colour: otherColour,
          selected: selected == rows.length,
          onTap: () => onSelect(rows.length),
          theme: theme,
        ),
    ];

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (columns == 1)
          ...entries
        else
          for (int i = 0; i < entries.length; i += 2)
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(child: entries[i]),
                Expanded(
                  child: i + 1 < entries.length
                      ? entries[i + 1]
                      : const SizedBox.shrink(),
                ),
              ],
            ),
        if (onSeeAll != null)
          Align(
            alignment: Alignment.centerLeft,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
              child: TextButton(
                onPressed: onSeeAll,
                child: const Text('See all budgets'),
              ),
            ),
          ),
      ],
    );
  }

  /// Spent past its budget, or spent on with no budget at all — the same news.
  static bool _wentOver(BudgetRow row) => row.isOver || !row.isBudgeted;

  /// A bill: money owed, from a group the core marks as owed (Bills), rather
  /// than money to spend from — so what matters is how much has been paid and
  /// how much is still owed, not how much "remains". Only a bill or a fund
  /// ever says "behind" here.
  static bool _isBill(BudgetRow row) => row.isBudgeted && row.groupIsObligation;

  /// A bill that comes due once a cycle — a yearly premium — and is paid a
  /// month at a time, each month's share filed as an expense under it.
  static bool _yearlyBill(BudgetRow row) =>
      _isBill(row) && row.isMultiMonth && !row.isOver;

  /// The figure beside a category, and the word after it.
  ///
  /// Over budget says by how much. A monthly bill says what has been paid this
  /// month, and a yearly bill what has been paid toward the year, out of the
  /// whole (see [_LegendRow.total]); what either still owes is on a line of
  /// its own ([_behindLine]). A fund says what was put in this month.
  /// Anything else says what remains of its budget.
  static (Cents?, String?) _figure(BudgetRow row) {
    // With no budget, everything spent is over.
    if (!row.isBudgeted) return (row.spentThisMonth, 'over');
    // A fund: what was put into it this month, filed under it.
    if (row.isFund) return (row.spentThisMonth, 'funded');
    if (row.isOver) return (row.overspentBy!, 'over');
    // A bill says what has been paid; what is still owed goes under its name.
    if (_yearlyBill(row)) return (row.funded ?? zero, 'paid');
    if (_isBill(row)) return (row.spentThisMonth, 'paid');
    return (row.remaining!, 'remaining');
  }

  /// A bill short of its schedule says by how much, on a line of its own and
  /// at every width: it is the one thing about the bill that needs
  /// doing something about.
  ///
  /// A fund says the same about its goal: how far short it is of where it
  /// should be by now to get there by the goal date.
  static String? _behindLine(BudgetRow row) =>
      (_isBill(row) || row.isFund) && row.funding == 'behind'
          ? '${formatMoney(row.fundingBy)} behind'
          : null;

  /// The small print a wider window has room for.
  String? _noteFor(BudgetRow row) {
    // A fund says only what was put in and how far behind its goal it is.
    if (columns < 2 || row.isFund) return null;
    final parts = [
      // No cycle length: "9 mo cycle" is a line about how a budget is
      // scheduled, not about the money, and the home page has no room for it.
      // Nothing here says "behind" unless it is a bill, and a bill says it in
      // its figure or a line of its own, not small print.
      if (row.funding == 'ahead') 'ahead ${formatMoney(row.fundingBy)}',
    ];
    return parts.isEmpty ? null : parts.join(' · ');
  }
}

class _LegendRow extends StatelessWidget {
  const _LegendRow({
    required this.label,
    required this.amount,
    required this.word,
    required this.total,
    required this.behind,
    required this.over,
    required this.note,
    required this.colour,
    required this.selected,
    required this.onTap,
    required this.theme,
  });

  final String label;

  /// Null on the folded row: a sum of what is left across several categories
  /// is a number nobody asked for, and the ones it hides are on the Budget
  /// screen.
  final Cents? amount;

  /// After the figure: "remaining", "over", "paid" or "funded".
  final String? word;

  /// What [amount] is out of, shown as `amount / total`: a yearly bill's
  /// whole year, against what has been put aside of it.
  final Cents? total;

  /// How far a bill or a fund is behind its schedule, in words, under its
  /// name.
  final String? behind;

  final bool over;
  final String? note;
  final Color colour;
  final bool selected;
  final VoidCallback onTap;
  final ThemeData theme;

  @override
  Widget build(BuildContext context) {
    final Color amountColour =
        over ? theme.colorScheme.error : theme.colorScheme.onSurface;

    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(8),
      child: Container(
        decoration: BoxDecoration(
          color: selected
              ? theme.colorScheme.primaryContainer.withValues(alpha: 0.45)
              : null,
          borderRadius: BorderRadius.circular(8),
        ),
        margin: const EdgeInsets.symmetric(horizontal: 8, vertical: 1),
        padding: const EdgeInsets.fromLTRB(8, 8, 8, 8),
        child: Row(
          children: [
            // The swatch is what makes this a legend rather than a list: it is
            // the same colour the arc is drawn in, including the red an
            // over-budget category takes.
            Container(
              width: 12,
              height: 12,
              decoration: BoxDecoration(
                color: over ? theme.colorScheme.error : colour,
                borderRadius: BorderRadius.circular(3),
              ),
            ),
            const SizedBox(width: 10),
            if (over) ...[
              Icon(Icons.error_outline, size: 16, color: theme.colorScheme.error),
              const SizedBox(width: 4),
            ],
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    label,
                    style: theme.textTheme.bodyLarge,
                    overflow: TextOverflow.ellipsis,
                  ),
                  if (behind case final behind?)
                    Text(
                      behind,
                      style: theme.textTheme.bodySmall
                          ?.copyWith(color: theme.colorScheme.onSurface),
                      overflow: TextOverflow.ellipsis,
                    ),
                  // Never a third line: what is behind matters more than the
                  // small print, so the small print gives way to it.
                  if (note != null && behind == null)
                    Text(
                      note!,
                      style: theme.textTheme.bodySmall
                          ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
                      overflow: TextOverflow.ellipsis,
                    ),
                ],
              ),
            ),
            if (amount case final amount?) ...[
              const SizedBox(width: 8),
              // The whole a yearly bill is out of sits under what has been
              // put aside, as "$800.00 / $1,200.00" read down: on one line
              // the pair is wider than a legend column has room for.
              Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  MoneyText(
                    amount,
                    textAlign: TextAlign.right,
                    style:
                        theme.textTheme.titleMedium?.copyWith(color: amountColour),
                  ),
                  if (total case final total?)
                    Text(
                      '/ ${formatMoney(total)}',
                      textAlign: TextAlign.right,
                      style: theme.textTheme.bodySmall
                          ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
                    ),
                ],
              ),
            ],
            if (word case final word?) ...[
              const SizedBox(width: 4),
              SizedBox(
                // Wide enough for "remaining", so the words line up down the
                // legend whichever each row says.
                width: 72,
                child: Text(
                  word,
                  style: theme.textTheme.labelMedium?.copyWith(color: amountColour),
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// One of the most recent expenses.
class RecentExpenseTile extends StatelessWidget {
  const RecentExpenseTile({
    super.key,
    required this.txn,
    required this.detailed,
  });

  final TxnSummary txn;
  final bool detailed;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ListTile(
      contentPadding: const EdgeInsets.symmetric(horizontal: 16),
      title: Text(txn.merchantName ?? 'No store'),
      subtitle: Text(
        detailed && txn.categories.isNotEmpty
            ? '${txn.txnDate} · ${txn.categories.join(', ')}'
            : txn.txnDate,
        overflow: TextOverflow.ellipsis,
      ),
      trailing: MoneyText(txn.total, style: theme.textTheme.titleMedium),
    );
  }
}

class _Failed extends StatelessWidget {
  const _Failed({required this.message, required this.onRetry});

  final String message;
  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(Icons.error_outline, color: theme.colorScheme.error),
            const SizedBox(height: 12),
            Text(message, textAlign: TextAlign.center),
            const SizedBox(height: 16),
            FilledButton.tonal(onPressed: onRetry, child: const Text('Retry')),
          ],
        ),
      ),
    );
  }
}

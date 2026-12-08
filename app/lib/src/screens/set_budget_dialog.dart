import 'package:flutter/material.dart';

import '../api.dart';
import '../dates.dart';
import '../money.dart';
import '../widgets/cents_field.dart';
import 'adjust_budget_dialog.dart' show BudgetChange;
import 'new_category_dialog.dart';

typedef BudgetSetter = Future<Superseded> Function({
  required int categoryId,
  required Cents amount,
  required BudgetPeriod period,
  required String month,
  bool rollover,
  String? dueDate,
});

/// Records what a category's budget is: `limit`, `bill` or `fund`.
typedef KindSetter = Future<void> Function(int categoryId, String kind);

/// What a budget is. Stored on the category; see `012_category_kind.sql`.
enum BudgetKind {
  limit('limit', 'Limit'),
  bill('bill', 'Bill'),
  fund('fund', 'Fund');

  const BudgetKind(this.wire, this.label);

  final String wire;
  final String label;

  static BudgetKind of(String wire) =>
      values.firstWhere((k) => k.wire == wire, orElse: () => limit);
}

/// How far a limit or a bill reaches. A fund has neither: it has a goal and a
/// date, and putting more in each month only gets there sooner.
enum BudgetScope {
  justThisMonth('Just this month'),
  everyMonth('Every month');

  const BudgetScope(this.label);

  final String label;
}

/// The value of the "Add new…" entry at the top of the category list.
const int _addNew = -1;

/// The value of the rule under it. Never selectable.
const int _rule = -2;

/// Set a category's budget, top to bottom: the category, what kind of budget
/// it is, the amount, then either how far it reaches or, for a fund, the date
/// of its goal.
///
/// # A budget is a historical record, not a setting
///
/// Changing one does not rewrite what last year was budgeted at: the core
/// closes the line that was in force and opens a new one from this month, and
/// the result says what it did.
class SetBudgetDialog extends StatefulWidget {
  const SetBudgetDialog({
    super.key,
    required this.categories,
    required this.month,
    this.save = setBudget,
    this.saveForMonth = setBudgetForMonth,
    this.saveKind = setCategoryKind,
    this.initialCategoryId,
    this.canAddCategory = true,
    this.current = const {},
  });

  /// What each category is budgeted for [month] already, by category id, so
  /// picking one shows what it is set to rather than an empty form.
  final Map<int, BudgetRow> current;

  final List<CategoryDto> categories;

  /// The month the line starts from, as `YYYY-MM`.
  final String month;

  final BudgetSetter save;

  /// Sets a monthly budget for [month] alone, for "Just this month".
  final BudgetChange saveForMonth;

  final KindSetter saveKind;

  final int? initialCategoryId;

  /// Whether the category list offers "Add new…". Off in tests that are about
  /// budgets rather than about categories.
  final bool canAddCategory;

  @override
  State<SetBudgetDialog> createState() => _SetBudgetDialogState();
}

class _SetBudgetDialogState extends State<SetBudgetDialog> {
  final TextEditingController _amount = TextEditingController();
  late int? _categoryId = widget.initialCategoryId;
  late List<CategoryDto> _categories = widget.categories;
  late BudgetKind _kind = _kindOf(_categoryId);
  BudgetScope _scope = BudgetScope.everyMonth;
  /// The month a fund's goal is to be reached by, `YYYY-MM`: saved toward
  /// every month from [SetBudgetDialog.month] up to, not including, this one.
  String? _goalMonth;

  /// Bumped to rebuild the category field after "Add new…" is picked and
  /// then cancelled, so it shows the category it had rather than the entry.
  int _pickerGeneration = 0;

  bool _saving = false;
  String? _problem;

  /// The amount last filled in from [SetBudgetDialog.current], so picking a
  /// category with no budget clears it, but not an amount someone typed.
  String? _filled;

  @override
  void initState() {
    super.initState();
    _prefill(_categoryId);
    // The month-by-month figure under the goal follows the amount.
    _amount.addListener(_amountChanged);
  }

  void _amountChanged() {
    if (_kind == BudgetKind.fund && mounted) setState(() {});
  }

  /// Show what [id] is budgeted for this month: its amount, and a fund's goal
  /// date. Its kind comes from the category.
  void _prefill(int? id) {
    final BudgetRow? row = id == null ? null : widget.current[id];
    if (row == null || !row.isBudgeted) {
      if (_filled != null && _amount.text == _filled) _amount.clear();
      _filled = null;
      _goalMonth = null;
      return;
    }
    // A fund's figure is its goal; anything else is what a month gets.
    final Cents? amount = row.isFund ? row.budgeted : row.perMonth;
    _filled = amount == null ? '' : formatCents(amount);
    _amount.text = _filled!;
    // Stored as the last day of the final month saved in; the goal is the
    // month after it.
    final String? due = row.dueDate;
    final String? goal = due == null ? null : addMonths(due.substring(0, 7), 1);
    // A goal already reached by now is not one to show as still ahead.
    _goalMonth = goal != null && _monthsUntil(goal) > 0 ? goal : null;
  }

  @override
  void dispose() {
    _amount.dispose();
    super.dispose();
  }

  BudgetKind _kindOf(int? id) {
    for (final c in _categories) {
      if (c.id == id) return BudgetKind.of(c.kind);
    }
    return BudgetKind.limit;
  }

  /// A category's name, alone unless another category shares it, when its
  /// group is what tells them apart.
  String _nameOf(CategoryDto category) {
    final shared = _categories.where((c) => c.name == category.name).length > 1;
    return shared ? '${category.name} (${category.groupName})' : category.name;
  }

  Future<void> _pick(int? id) async {
    if (id == _addNew) {
      final created = await showDialog<CategoryDto>(
        context: context,
        builder: (context) => const NewCategoryDialog(),
      );
      if (!mounted) return;
      setState(() {
        _pickerGeneration++;
        if (created != null) {
          _categories = [..._categories, created];
          _categoryId = created.id;
          _kind = BudgetKind.of(created.kind);
          _prefill(created.id);
          _problem = null;
        }
      });
      return;
    }
    setState(() {
      _categoryId = id;
      _kind = _kindOf(id);
      _prefill(id);
      _problem = null;
    });
  }

  /// The months from this one up to the goal: what the amount is split over.
  int _monthsUntil(String goal) {
    int index(String ym) =>
        int.parse(ym.substring(0, 4)) * 12 + int.parse(ym.substring(5, 7));
    return index(goal) - index(widget.month);
  }

  /// The last day of the month before [goal], `YYYY-MM-DD`: the core counts
  /// the due date's own month as one to save in, and "by February" means the
  /// money is there when February starts.
  static String _dueFor(String goal) {
    final DateTime last = DateTime(
      int.parse(goal.substring(0, 4)),
      int.parse(goal.substring(5, 7)),
      0,
    );
    return '${last.year.toString().padLeft(4, '0')}-'
        '${last.month.toString().padLeft(2, '0')}-'
        '${last.day.toString().padLeft(2, '0')}';
  }

  /// What to put in each month to reach the goal on time.
  String? _perMonthNote() {
    final String? goal = _goalMonth;
    final Cents? amount = amountValue(_amount.text);
    if (goal == null || amount == null) return null;
    final int months = _monthsUntil(goal);
    final int each = (amount.value + months - 1) ~/ months;
    final String last = monthLabel(addMonths(goal, -1));
    return months == 1
        ? '${formatMoney(fromCore(each))} this month.'
        : '${formatMoney(fromCore(each))} a month, ${monthLabel(widget.month)} '
            'through $last.';
  }

  Future<void> _save() async {
    final int? categoryId = _categoryId;
    final Cents? amount = amountValue(_amount.text);
    if (categoryId == null) {
      setState(() => _problem = 'Pick a category to budget for.');
      return;
    }
    if (amount == null) {
      // Not zero: an unparseable amount is a half-typed one, and a $0.00
      // budget is a claim that this category should have nothing.
      setState(() => _problem = 'Enter an amount.');
      return;
    }
    if (_kind == BudgetKind.fund && _goalMonth == null) {
      setState(() => _problem = 'Choose the month of the goal.');
      return;
    }

    setState(() {
      _saving = true;
      _problem = null;
    });
    try {
      if (_kind != _kindOf(categoryId)) {
        await widget.saveKind(categoryId, _kind.wire);
      }
      final Superseded result;
      if (_kind == BudgetKind.fund) {
        result = await widget.save(
          categoryId: categoryId,
          amount: amount,
          period: BudgetPeriod.byDate,
          month: widget.month,
          dueDate: _dueFor(_goalMonth!),
        );
      } else if (_scope == BudgetScope.justThisMonth) {
        await widget.saveForMonth(categoryId, amount, widget.month);
        result = Superseded(
          restated: false,
          closedAfter: null,
          onlyMonth: widget.month,
        );
      } else {
        result = await widget.save(
          categoryId: categoryId,
          amount: amount,
          period: BudgetPeriod.monthly,
          month: widget.month,
        );
      }
      if (mounted) Navigator.of(context).pop(result);
    } catch (error) {
      if (mounted) {
        setState(() {
          _problem = '$error';
          _saving = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final bool fund = _kind == BudgetKind.fund;

    return AlertDialog(
      title: const Text('Set a Budget'),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              DropdownButtonFormField<int>(
                key: ValueKey('budget-category-$_pickerGeneration'),
                initialValue: _categoryId,
                isExpanded: true,
                decoration: const InputDecoration(
                  labelText: 'Category',
                  border: OutlineInputBorder(),
                ),
                hint: const Text('Choose a category…'),
                items: [
                  if (widget.canAddCategory) ...[
                    DropdownMenuItem<int>(
                      value: _addNew,
                      child: Row(
                        children: [
                          Icon(Icons.add, size: 20, color: theme.colorScheme.primary),
                          const SizedBox(width: 8),
                          Text(
                            'Add new…',
                            style: TextStyle(color: theme.colorScheme.primary),
                          ),
                        ],
                      ),
                    ),
                    // Sets "Add new…" apart from the categories under it.
                    const DropdownMenuItem<int>(
                      value: _rule,
                      enabled: false,
                      child: Divider(height: 1),
                    ),
                  ],
                  for (final category in _categories)
                    DropdownMenuItem<int>(
                      value: category.id,
                      child: Text(_nameOf(category)),
                    ),
                ],
                onChanged: _pick,
              ),
              const SizedBox(height: 16),
              SegmentedButton<BudgetKind>(
                key: const ValueKey('budget-kind'),
                showSelectedIcon: false,
                segments: [
                  for (final kind in BudgetKind.values)
                    ButtonSegment<BudgetKind>(value: kind, label: Text(kind.label)),
                ],
                selected: {_kind},
                onSelectionChanged: (chosen) => setState(() {
                  _kind = chosen.first;
                  _problem = null;
                }),
              ),
              const SizedBox(height: 16),
              CentsField(
                controller: _amount,
                autofocus: true,
                label: 'Amount',
                onSubmitted: (_) => _save(),
              ),
              const SizedBox(height: 16),
              if (fund)
                DropdownButtonFormField<String>(
                  key: const ValueKey('budget-goal-month'),
                  initialValue: _goalMonth,
                  isExpanded: true,
                  menuMaxHeight: 360,
                  decoration: InputDecoration(
                    labelText: 'Goal month',
                    border: const OutlineInputBorder(),
                    helperText: _perMonthNote(),
                  ),
                  hint: const Text('Funded by…'),
                  items: [
                    // From next month: a goal this month leaves no month to
                    // save in. Ten years out is far enough for a house.
                    for (int i = 1; i <= 120; i++)
                      DropdownMenuItem<String>(
                        value: addMonths(widget.month, i),
                        child: Text(monthLabel(addMonths(widget.month, i))),
                      ),
                  ],
                  onChanged: (goal) => setState(() {
                    _goalMonth = goal;
                    _problem = null;
                  }),
                )
              else
                SegmentedButton<BudgetScope>(
                  key: const ValueKey('budget-scope'),
                  showSelectedIcon: false,
                  segments: [
                    for (final scope in BudgetScope.values)
                      ButtonSegment<BudgetScope>(
                        value: scope,
                        label: Text(scope.label),
                      ),
                  ],
                  selected: {_scope},
                  onSelectionChanged: (chosen) =>
                      setState(() => _scope = chosen.first),
                ),
              if (_problem != null) ...[
                const SizedBox(height: 12),
                Text(
                  _problem!,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: theme.colorScheme.error,
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _saving ? null : () => _save(),
          child: const Text('Save Budget'),
        ),
      ],
    );
  }
}

/// What to say after a budget is set.
String budgetOutcome(Superseded result, String category) {
  if (result.onlyMonth case final month?) {
    return 'Budgeted $category for ${monthLabel(month)} only.';
  }
  if (result.restated) return 'Updated the budget for $category.';
  final closed = result.closedAfter;
  return closed == null
      ? 'Budgeted $category.'
      // Naming the month the old line now ends in, because that is the part a
      // user cannot see and might not expect.
      : 'Budgeted $category. The previous budget now ends ${monthLabel(closed)}.';
}

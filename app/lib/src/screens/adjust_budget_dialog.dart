import 'package:flutter/material.dart';

import '../api.dart' show BudgetRow;
import '../dates.dart';
import '../money.dart';
import '../widgets/cents_field.dart';

/// What saving a corrected budget calls: the category, the new amount, and
/// the month it is for.
typedef BudgetChange = Future<void> Function(
  int categoryId,
  Cents amount,
  String month,
);

/// Correct the budget of a category that went over.
///
/// Some categories are not predictable — a month with a birthday in it, a car
/// that needed tyres — and the honest fix is the budget, either for that month
/// alone or from then on. So the dialog says what the budget was and how far
/// past it the month went, takes the new figure, asks which of the two it is,
/// and asks once more before it saves: a budget is history, and changing one
/// should never be a slip of the Enter key.
///
/// Returns `true` when a change was saved.
Future<bool?> showAdjustBudgetDialog({
  required BuildContext context,
  required BudgetRow row,
  required String month,
  required BudgetChange forMonth,
  required BudgetChange fromMonth,
}) =>
    showDialog<bool>(
      context: context,
      builder: (context) => _AdjustBudgetDialog(
        row: row,
        month: month,
        forMonth: forMonth,
        fromMonth: fromMonth,
      ),
    );

enum _Scope { thisMonth, fromNowOn }

class _AdjustBudgetDialog extends StatefulWidget {
  const _AdjustBudgetDialog({
    required this.row,
    required this.month,
    required this.forMonth,
    required this.fromMonth,
  });

  final BudgetRow row;
  final String month;
  final BudgetChange forMonth;
  final BudgetChange fromMonth;

  @override
  State<_AdjustBudgetDialog> createState() => _AdjustBudgetDialogState();
}

class _AdjustBudgetDialogState extends State<_AdjustBudgetDialog> {
  late final TextEditingController _amount = TextEditingController(
    text: widget.row.budgeted == null ? '' : formatCents(widget.row.budgeted!),
  );

  /// Just this month by default: the category is here because a month went
  /// differently, which is the case the one-month change is for.
  late _Scope _scope =
      _oneMonthPossible ? _Scope.thisMonth : _Scope.fromNowOn;
  bool _saving = false;
  String? _problem;

  /// A yearly or every-few-months budget is one target for its whole cycle;
  /// a single month of it has no budget of its own to change.
  bool get _oneMonthPossible => !widget.row.isMultiMonth;

  @override
  void dispose() {
    _amount.dispose();
    super.dispose();
  }

  Cents? get _typed => amountValue(_amount.text);

  Future<void> _save() async {
    final amount = _typed;
    if (amount == null || _saving) return;
    final name = widget.row.categoryName;
    final when = monthLabel(widget.month);
    final bool sure = await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: const Text('Are you sure?'),
            content: Text(
              _scope == _Scope.thisMonth
                  ? '$name’s budget will be ${formatMoney(amount)} for $when '
                      'only. Other months keep theirs.'
                  : '$name’s budget will be ${formatMoney(amount)} from $when '
                      'on. Earlier months keep theirs.',
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.of(context).pop(false),
                child: const Text('Cancel'),
              ),
              FilledButton(
                // Selected when the question opens, so Enter answers yes and
                // the whole change can be made from the keyboard.
                autofocus: true,
                onPressed: () => Navigator.of(context).pop(true),
                child: const Text('Yes, change it'),
              ),
            ],
          ),
        ) ??
        false;
    if (!sure || !mounted) return;

    setState(() {
      _saving = true;
      _problem = null;
    });
    try {
      final change =
          _scope == _Scope.thisMonth ? widget.forMonth : widget.fromMonth;
      await change(widget.row.categoryId, amount, widget.month);
      if (mounted) Navigator.of(context).pop(true);
    } catch (error) {
      if (mounted) {
        setState(() {
          _saving = false;
          _problem = '$error';
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final row = widget.row;
    final when = monthLabel(widget.month);
    final muted =
        theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.onSurfaceVariant);
    // With no budget at all, everything spent is over.
    final Cents over = row.isBudgeted ? row.overspentBy! : row.spentThisMonth;

    Widget figure(String label, String value, {bool alarm = false}) => Padding(
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Row(
            children: [
              Expanded(child: Text(label, style: theme.textTheme.bodyLarge)),
              Text(
                value,
                style: theme.textTheme.bodyLarge?.copyWith(
                  color: alarm ? theme.colorScheme.error : null,
                  fontWeight: alarm ? FontWeight.w600 : null,
                ),
              ),
            ],
          ),
        );

    return AlertDialog(
      title: Text('${row.categoryName} went over'),
      content: SizedBox(
        width: 360,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            figure(
              row.isMultiMonth ? 'Budget this cycle' : 'Budget',
              row.budgeted == null ? 'None' : formatMoney(row.budgeted!),
            ),
            figure('Over by', formatMoney(over), alarm: true),
            const SizedBox(height: 16),
            CentsField(
              key: const ValueKey('adjust-amount'),
              controller: _amount,
              label: row.isMultiMonth ? 'New budget for the cycle' : 'New budget',
              autofocus: true,
              onChanged: (_) => setState(() {}),
              onSubmitted: (_) => _save(),
            ),
            const SizedBox(height: 12),
            RadioGroup<_Scope>(
              groupValue: _scope,
              onChanged: (value) {
                if (value != null) setState(() => _scope = value);
              },
              child: Column(
                children: [
                  RadioListTile<_Scope>(
                    value: _Scope.thisMonth,
                    enabled: _oneMonthPossible,
                    contentPadding: EdgeInsets.zero,
                    title: Text('Just $when'),
                    subtitle: _oneMonthPossible
                        ? null
                        : Text(
                            'Not for a budget that runs over several months.',
                            style: muted,
                          ),
                  ),
                  RadioListTile<_Scope>(
                    value: _Scope.fromNowOn,
                    contentPadding: EdgeInsets.zero,
                    title: Text('$when and future months'),
                  ),
                ],
              ),
            ),
            if (_problem case final problem?)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  problem,
                  style: theme.textTheme.bodyMedium
                      ?.copyWith(color: theme.colorScheme.error),
                ),
              ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: _saving ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _saving || _typed == null ? null : _save,
          child: const Text('Save'),
        ),
      ],
    );
  }
}

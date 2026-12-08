import 'package:flutter/material.dart';

import '../api.dart';
import '../dates.dart';
import '../money.dart';
import '../widgets/cents_field.dart';
import 'adjust_budget_dialog.dart' show BudgetChange;

/// Correct a past month's budget.
///
/// A month that is over is a record of what was planned for it, and the only
/// thing left to change about it is that one figure: whether it should carry
/// on into the months after was decided when they came round. So there is
/// nothing to choose here but the amount, and saving sets that month alone.
/// Returns `true` when it saved.
Future<bool?> showEditBudgetDialog({
  required BuildContext context,
  required BudgetRow row,
  required String month,
  BudgetChange save = setBudgetForMonth,
}) =>
    showDialog<bool>(
      context: context,
      builder: (context) =>
          EditBudgetDialog(row: row, month: month, save: save),
    );

class EditBudgetDialog extends StatefulWidget {
  const EditBudgetDialog({
    super.key,
    required this.row,
    required this.month,
    this.save = setBudgetForMonth,
  });

  final BudgetRow row;

  /// The month being corrected, as `YYYY-MM`.
  final String month;

  final BudgetChange save;

  @override
  State<EditBudgetDialog> createState() => _EditBudgetDialogState();
}

class _EditBudgetDialogState extends State<EditBudgetDialog> {
  late final TextEditingController _amount = TextEditingController(
    text: widget.row.budgeted == null ? '' : formatCents(widget.row.budgeted!),
  );
  bool _saving = false;
  String? _problem;

  @override
  void dispose() {
    _amount.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    if (_saving) return;
    final Cents? amount = amountValue(_amount.text);
    if (amount == null) {
      setState(() => _problem = 'Enter an amount.');
      return;
    }
    setState(() {
      _saving = true;
      _problem = null;
    });
    try {
      await widget.save(widget.row.categoryId, amount, widget.month);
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
    return AlertDialog(
      title: const Text('Edit budget'),
      content: SizedBox(
        width: 360,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              '${widget.row.categoryName}, ${monthLabel(widget.month)}',
              style: theme.textTheme.bodyMedium
                  ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
            ),
            const SizedBox(height: 16),
            CentsField(
              key: const ValueKey('edit-budget-amount'),
              controller: _amount,
              autofocus: true,
              label: 'Amount',
              onSubmitted: (_) => _save(),
            ),
            if (_problem case final problem?) ...[
              const SizedBox(height: 12),
              Text(
                problem,
                style: theme.textTheme.bodyMedium
                    ?.copyWith(color: theme.colorScheme.error),
              ),
            ],
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: _saving ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _saving ? null : _save,
          child: const Text('Save'),
        ),
      ],
    );
  }
}

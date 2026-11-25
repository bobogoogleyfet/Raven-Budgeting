/// The rules of the receipt form's categories, kept apart from the screen so
/// they can be tested as rules.
///
/// # How a receipt is typed
///
/// One **main category** gets everything not said otherwise. With the
/// receipt's **subtotal** typed, it gets the rest of it: whatever the other
/// categories do not take. So a long grocery run with one prescription in it
/// is the subtotal and the prescription, however many groceries there were.
///
/// Each **other category** is picked from the same list as the main one, and
/// has a box per line of the receipt for its price before tax. A Costco rebate
/// is a line of its own on the receipt, so it is a box of its own, holding a
/// minus — the core takes it away. Nobody adds or subtracts anything in their
/// head.
library;

import 'api.dart' as api;
import 'api.dart' show CategoryDto, DraftRow;
import 'money.dart';
import 'widgets/cents_field.dart';

/// How the rest of a subtotal is worked out — the core's, as with [addUp],
/// and a variable for the same reason: widget tests run without the library.
Cents Function(Cents subtotal, List<Cents> others) restOf = api.remainderOf;

/// One other category as entered: which it is, and its prices so far (null
/// for a box still empty).
class GroupText {
  const GroupText(this.category, this.prices);

  final CategoryDto? category;
  final List<Cents?> prices;
}

/// The whole receipt as the form understood it: why each group cannot be
/// filed (null when it can), the rows to send to the core, and what stops
/// them being sent.
class ReceiptPlan {
  const ReceiptPlan({
    required this.problems,
    required this.rows,
    this.problem,
  });

  /// One per group, in order.
  final List<String?> problems;

  /// One per category, the main category first. Empty while there is nothing
  /// to file, and while [problem] is set.
  final List<DraftRow> rows;

  /// The first thing stopping the receipt, in a sentence.
  final String? problem;
}

/// Work out what a receipt comes to, per category.
///
/// [subtotal] is the receipt's, when typed; [main] the category getting the
/// rest of it. [taxIncluded] marks figures off a bank statement, whose tax
/// is already inside them.
ReceiptPlan planReceipt({
  required Cents? subtotal,
  required CategoryDto? main,
  required List<GroupText> groups,
  required bool taxIncluded,
}) {
  final problems = <String?>[];
  String? problem;

  // Each category's prices, in the order the categories first appear, the
  // main one ahead of the rest.
  final byCategory = <int, List<Cents>>{};
  if (main != null) byCategory[main.id] = [];

  for (final group in groups) {
    final typed = [for (final p in group.prices) ?p];
    final category = group.category;
    final String? why = category == null && typed.isNotEmpty
        ? 'Choose a category for these prices.'
        : null;
    problem ??= why;
    problems.add(why);
    if (category != null) {
      byCategory.putIfAbsent(category.id, () => []).addAll(typed);
    }
  }

  Cents sum(List<Cents> parts) => parts.length == 1 ? parts.single : addUp(parts);
  final Cents? tax = taxIncluded ? zero : null;
  final rows = <DraftRow>[];

  if (subtotal != null) {
    if (main == null) {
      problem ??= 'Choose the main category: it gets the rest of the subtotal.';
    } else if (problem == null) {
      // Anything entered under the main category is already inside the
      // subtotal, so only the others are taken away from it.
      final others = [
        for (final entry in byCategory.entries)
          if (entry.key != main.id) ...entry.value,
      ];
      try {
        final rest = restOf(subtotal, others);
        // Nothing left is not a $0.00 row: a zero row would claim the user
        // meant to file nothing under that category.
        if (rest.value != 0) {
          rows.add(DraftRow(categoryId: main.id, subtotal: rest, tax: tax));
        }
      } catch (error) {
        problem = '$error';
      }
    }
  }

  if (problem != null) {
    return ReceiptPlan(problems: problems, rows: const [], problem: problem);
  }
  for (final entry in byCategory.entries) {
    if (entry.value.isEmpty) continue;
    if (subtotal != null && entry.key == main?.id) continue;
    rows.add(DraftRow(categoryId: entry.key, subtotal: sum(entry.value), tax: tax));
  }
  return ReceiptPlan(problems: problems, rows: rows);
}

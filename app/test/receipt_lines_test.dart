import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/receipt_lines.dart';
import 'package:flutter_test/flutter_test.dart';

CategoryDto category(int id, String name) =>
    CategoryDto(id: id, name: name, groupName: 'Frequent', isBudgeted: true, kind: 'limit');

final groceries = category(1, 'Groceries');
final household = category(3, 'Household');

Map<int?, int> rows(ReceiptPlan plan) => {
      for (final row in plan.rows) row.categoryId: row.subtotal.value,
    };

void main() {
  group('a receipt', () {
    Cents c(int cents) => fromCore(cents);

    ReceiptPlan plan({
      int? subtotal,
      CategoryDto? main,
      List<GroupText> groups = const [],
    }) =>
        planReceipt(
          subtotal: subtotal == null ? null : c(subtotal),
          main: main,
          groups: groups,
          taxIncluded: false,
        );

    test('with a subtotal and nothing else, is all the main category', () {
      expect(rows(plan(subtotal: 5240, main: groceries)), {1: 5240});
    });

    test('gives the main category the rest of the subtotal', () {
      final p = plan(
        subtotal: 5240,
        main: groceries,
        groups: [GroupText(household, [c(899), c(250)])],
      );
      expect(p.problem, isNull);
      expect(rows(p), {1: 4091, 3: 1149});
    });

    test('counts a rebate box against its own category', () {
      final p = plan(
        subtotal: 10000,
        main: groceries,
        groups: [GroupText(household, [c(2499), c(-500)])],
      );
      expect(rows(p), {1: 8001, 3: 1999});
    });

    test('leaves boxes still empty out', () {
      final p = plan(
        subtotal: 5000,
        main: groceries,
        groups: [GroupText(household, [c(1000), null, null])],
      );
      expect(rows(p), {1: 4000, 3: 1000});
    });

    test('keeps a main-category group inside the subtotal', () {
      final p = plan(
        subtotal: 5000,
        main: groceries,
        groups: [GroupText(groceries, [c(300)]), GroupText(household, [c(1000)])],
      );
      expect(rows(p), {1: 4000, 3: 1000});
    });

    test('without a subtotal, adds each category up from its items', () {
      final p = plan(
        groups: [GroupText(groceries, [c(300), c(450)]), GroupText(household, [c(1000)])],
      );
      expect(rows(p), {1: 750, 3: 1000});
    });

    test('files nothing to a category nothing was left for', () {
      final p = plan(
        subtotal: 899,
        main: groceries,
        groups: [GroupText(household, [c(899)])],
      );
      expect(rows(p), {3: 899});
    });

    test('says why it cannot be filed, and files nothing', () {
      expect(
        plan(subtotal: 500, groups: [GroupText(household, [c(100)])]).problem,
        contains('main category'),
      );
      final unnamed = plan(main: groceries, groups: [GroupText(null, [c(500)])]);
      expect(unnamed.problem, contains('Choose a category'));
      expect(unnamed.problems, [isNotNull]);
      expect(unnamed.rows, isEmpty);
      expect(
        plan(subtotal: 500, main: groceries, groups: [GroupText(household, [c(899)])])
            .problem,
        contains('more than'),
      );
    });

    test('a blank group is no problem: it is where the next one goes', () {
      final p = plan(subtotal: 500, main: groceries, groups: [const GroupText(null, [])]);
      expect(p.problem, isNull);
      expect(rows(p), {1: 500});
    });
  });
}

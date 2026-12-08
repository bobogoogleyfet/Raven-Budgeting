import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/screens/set_budget_dialog.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

CategoryDto category(
  int id,
  String name, {
  String kind = 'limit',
  String group = 'Frequent',
}) =>
    CategoryDto(
      id: id,
      name: name,
      groupName: group,
      isBudgeted: true,
      kind: kind,
    );

class Sent {
  Sent(this.categoryId, this.amount, this.period, this.month, [this.dueDate]);

  final int categoryId;
  final Cents amount;
  final BudgetPeriod period;
  final String month;
  final String? dueDate;
}

/// Everything the dialog sent, by where it went.
class Outbox {
  final budgets = <Sent>[];
  final oneMonth = <Sent>[];
  final kinds = <(int, String)>[];
}

final List<CategoryDto> standard = [
  category(1, 'Groceries'),
  category(2, 'Rent', kind: 'bill', group: 'Bills'),
  category(3, 'Vacation', kind: 'fund', group: 'Occasional'),
];

Future<Outbox> pump(
  WidgetTester tester, {
  List<CategoryDto>? categories,
  Superseded result = const Superseded(restated: false, closedAfter: null),
  Object? error,
  bool canAddCategory = false,
  Size size = const Size(900, 1000),
  Map<int, BudgetRow> current = const {},
  int? initialCategoryId,
  String month = '2026-08',
}) async {
  final out = Outbox();
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);

  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: SetBudgetDialog(
          month: month,
          canAddCategory: canAddCategory,
          current: current,
          initialCategoryId: initialCategoryId,
          categories: categories ?? standard,
          save: ({
            required int categoryId,
            required Cents amount,
            required BudgetPeriod period,
            required String month,
            bool rollover = false,
            String? dueDate,
          }) async {
            if (error != null) throw error;
            out.budgets.add(Sent(categoryId, amount, period, month, dueDate));
            return result;
          },
          saveForMonth: (categoryId, amount, month) async {
            out.oneMonth.add(
              Sent(categoryId, amount, BudgetPeriod.monthly, month),
            );
          },
          saveKind: (categoryId, kind) async => out.kinds.add((categoryId, kind)),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return out;
}

Future<void> choose(WidgetTester tester, String name) async {
  await tester.tap(find.byType(DropdownButtonFormField<int>));
  await tester.pumpAndSettle();
  await tester.tap(find.text(name).last);
  await tester.pumpAndSettle();
}

Future<void> save(WidgetTester tester) async {
  await tester.tap(find.widgetWithText(FilledButton, 'Save Budget'));
  await tester.pumpAndSettle();
}

BudgetKind kindShown(WidgetTester tester) => tester
    .widget<SegmentedButton<BudgetKind>>(find.byType(SegmentedButton<BudgetKind>))
    .selected
    .single;

BudgetRow row(int id, String name, int cents,
        {String kind = 'limit', String? dueDate}) =>
    BudgetRow(
      categoryId: id,
      categoryName: name,
      groupName: 'Frequent',
      budgeted: fromCore(cents),
      perMonth: fromCore(kind == 'fund' ? 10000 : cents),
      funded: null,
      spentCycle: fromCore(0),
      remaining: fromCore(cents),
      overspentBy: fromCore(0),
      spentThisMonth: fromCore(0),
      groupIsObligation: kind == 'bill',
      contributedThisMonth: null,
      isSinkingFund: false,
      funding: 'on track',
      fundingBy: fromCore(0),
      monthsRemaining: 1,
      kind: kind,
      dueDate: dueDate,
    );

final Map<int, BudgetRow> thisMonth = {
  1: row(1, 'Groceries', 60000),
  3: row(3, 'Vacation', 200000, kind: 'fund', dueDate: '2027-06-30'),
};

void main() {
  testWidgets('a category opened from its row shows what it is set to',
      (tester) async {
    await pump(tester, current: thisMonth, initialCategoryId: 1);
    expect(find.widgetWithText(TextField, '600.00'), findsOneWidget);
  });

  testWidgets('picking a category fills in its budget, and a fund its goal',
      (tester) async {
    await pump(tester, current: thisMonth);

    await choose(tester, 'Groceries');
    expect(find.widgetWithText(TextField, '600.00'), findsOneWidget);

    await choose(tester, 'Vacation');
    // The goal, not the $100 a month it works out to.
    expect(find.widgetWithText(TextField, '2,000.00'), findsOneWidget);
    // Saved through the end of June: the goal is July.
    expect(find.text('July 2027'), findsOneWidget);

    // Rent has no budget yet: the form is empty again, not still Vacation's.
    await choose(tester, 'Rent');
    expect(find.widgetWithText(TextField, '2,000.00'), findsNothing);
    expect(tester.widget<TextField>(find.byType(TextField)).controller!.text,
        isEmpty);
  });

  testWidgets('an amount someone typed is kept when the category changes',
      (tester) async {
    await pump(tester, current: thisMonth);
    await tester.enterText(find.byType(TextField), '12345');
    await choose(tester, 'Rent');
    expect(find.widgetWithText(TextField, '123.45'), findsOneWidget);
  });

  testWidgets('titled Set a Budget, with Cancel and Save Budget',
      (tester) async {
    await pump(tester);

    expect(find.text('Set a Budget'), findsOneWidget);
    expect(find.widgetWithText(TextButton, 'Cancel'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Save Budget'), findsOneWidget);
    // The plus button beside the category is gone; adding is in the list.
    expect(find.byTooltip('New category'), findsNothing);
  });

  testWidgets('top to bottom: category, kind, amount, then how far',
      (tester) async {
    await pump(tester);
    double top(Finder f) => tester.getTopLeft(f).dy;

    final category = top(find.byType(DropdownButtonFormField<int>));
    final kind = top(find.byType(SegmentedButton<BudgetKind>));
    final amount = top(find.byType(TextField));
    final scope = top(find.byType(SegmentedButton<BudgetScope>));
    expect(category, lessThan(kind));
    expect(kind, lessThan(amount));
    expect(amount, lessThan(scope));
  });

  testWidgets('categories are listed by name alone', (tester) async {
    await pump(tester);
    await tester.tap(find.byType(DropdownButtonFormField<int>));
    await tester.pumpAndSettle();

    expect(find.text('Rent'), findsWidgets);
    expect(find.textContaining('Bills'), findsNothing);
    expect(find.textContaining(' / '), findsNothing);
  });

  testWidgets('two categories with one name are told apart by their group',
      (tester) async {
    await pump(
      tester,
      categories: [
        category(1, 'Insurance', group: 'Bills'),
        category(2, 'Insurance', group: 'Occasional'),
      ],
    );
    await tester.tap(find.byType(DropdownButtonFormField<int>));
    await tester.pumpAndSettle();

    expect(find.text('Insurance (Bills)'), findsWidgets);
    expect(find.text('Insurance (Occasional)'), findsWidgets);
  });

  testWidgets('Add new is first in the list, ruled off from the categories',
      (tester) async {
    await pump(tester, canAddCategory: true);
    await tester.tap(find.byType(DropdownButtonFormField<int>));
    await tester.pumpAndSettle();

    final addNew = find.text('Add new…').last;
    final rule = find.byType(Divider).last;
    final first = find.text('Groceries').last;
    expect(tester.getTopLeft(addNew).dy, lessThan(tester.getTopLeft(rule).dy));
    expect(tester.getTopLeft(rule).dy, lessThan(tester.getTopLeft(first).dy));
  });

  testWidgets('the kinds are Limit, Bill and Fund, and follow the category',
      (tester) async {
    await pump(tester);
    final segments = tester
        .widget<SegmentedButton<BudgetKind>>(
          find.byType(SegmentedButton<BudgetKind>),
        )
        .segments
        .map((s) => s.value);
    expect(segments, [BudgetKind.limit, BudgetKind.bill, BudgetKind.fund]);

    await choose(tester, 'Rent');
    expect(kindShown(tester), BudgetKind.bill);
    await choose(tester, 'Groceries');
    expect(kindShown(tester), BudgetKind.limit);
  });

  testWidgets('every month is the default, and sends a monthly budget',
      (tester) async {
    final out = await pump(tester);
    final scope = tester.widget<SegmentedButton<BudgetScope>>(
      find.byType(SegmentedButton<BudgetScope>),
    );
    expect(scope.segments.map((s) => s.value),
        [BudgetScope.justThisMonth, BudgetScope.everyMonth]);
    expect(scope.selected.single, BudgetScope.everyMonth);

    await choose(tester, 'Groceries');
    await tester.enterText(find.byType(TextField), '25000');
    await tester.pumpAndSettle();
    // Typed as digits, shown as an amount, and what is shown is what is sent.
    expect(find.widgetWithText(TextField, '250.00'), findsOneWidget);
    await save(tester);

    expect(out.budgets.single.categoryId, 1);
    expect(out.budgets.single.amount.value, 25000);
    expect(out.budgets.single.period, BudgetPeriod.monthly);
    expect(out.budgets.single.month, '2026-08');
    expect(out.oneMonth, isEmpty);
    expect(out.kinds, isEmpty, reason: 'the kind did not change');
  });

  testWidgets('just this month sets that month alone', (tester) async {
    final out = await pump(tester);
    await choose(tester, 'Groceries');
    await tester.enterText(find.byType(TextField), '25000');
    await tester.tap(find.text('Just this month'));
    await tester.pumpAndSettle();
    await save(tester);

    expect(out.budgets, isEmpty);
    expect(out.oneMonth.single.categoryId, 1);
    expect(out.oneMonth.single.month, '2026-08');
  });

  testWidgets('a changed kind is saved with the budget', (tester) async {
    final out = await pump(tester);
    await choose(tester, 'Groceries');
    await tester.tap(find.text('Bill'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), '25000');
    await save(tester);

    expect(out.kinds, [(1, 'bill')]);
    expect(out.budgets, hasLength(1));
  });

  Future<void> chooseGoal(WidgetTester tester, String month) async {
    await tester.tap(find.byKey(const ValueKey('budget-goal-month')));
    await tester.pumpAndSettle();
    await tester.tap(find.text(month).last);
    await tester.pumpAndSettle();
  }

  testWidgets('a fund asks for a goal month instead of how far it reaches',
      (tester) async {
    final out = await pump(tester);
    await choose(tester, 'Vacation');

    expect(find.byType(SegmentedButton<BudgetScope>), findsNothing);
    expect(find.text('Goal month'), findsOneWidget);
    expect(
      tester.getTopLeft(find.byType(TextField)).dy,
      lessThan(tester.getTopLeft(find.text('Goal month')).dy),
      reason: 'the goal is below the amount',
    );

    await tester.enterText(find.byType(TextField), '200000');
    await save(tester);
    expect(out.budgets, isEmpty);
    expect(find.textContaining('month of the goal'), findsOneWidget);

    await chooseGoal(tester, 'October 2026');
    expect(
      find.text(r'$1,000.00 a month, August 2026 through September 2026.'),
      findsOneWidget,
    );
    await save(tester);

    expect(out.budgets.single.period, BudgetPeriod.byDate);
    // The last month saved in is September; the money is there by October.
    expect(out.budgets.single.dueDate, '2026-09-30');
    expect(out.budgets.single.amount.value, 200000);
  });

  testWidgets(r'$100 by February, set in December, is $50 in each month before',
      (tester) async {
    final out = await pump(tester, month: '2026-12');
    await choose(tester, 'Vacation');
    await tester.enterText(find.byType(TextField), '10000');
    await chooseGoal(tester, 'February 2027');

    expect(
      find.text(r'$50.00 a month, December 2026 through January 2027.'),
      findsOneWidget,
    );
    await save(tester);
    expect(out.budgets.single.dueDate, '2027-01-31');
  });

  testWidgets('the earliest goal is next month, saved for this month alone',
      (tester) async {
    await pump(tester, month: '2026-12');
    await choose(tester, 'Vacation');
    await tester.enterText(find.byType(TextField), '10000');
    await tester.tap(find.byKey(const ValueKey('budget-goal-month')));
    await tester.pumpAndSettle();
    expect(find.text('December 2026'), findsNothing);
    await tester.tap(find.text('January 2027').last);
    await tester.pumpAndSettle();

    expect(find.text(r'$100.00 this month.'), findsOneWidget);
  });

  testWidgets('an unparseable amount is refused, not read as zero',
      (tester) async {
    final out = await pump(tester);
    await choose(tester, 'Groceries');
    await tester.enterText(find.byType(TextField), 'lots');
    await save(tester);

    expect(out.budgets, isEmpty);
    expect(find.textContaining('Enter an amount'), findsOneWidget);
  });

  testWidgets('no category is refused', (tester) async {
    final out = await pump(tester);
    await tester.enterText(find.byType(TextField), '250');
    await save(tester);

    expect(out.budgets, isEmpty);
    expect(find.textContaining('Pick a category'), findsOneWidget);
  });

  testWidgets('a refused save says why and stays open', (tester) async {
    final out = await pump(
      tester,
      error: Exception('there is already one covering 2026-01..2026-06'),
    );
    await choose(tester, 'Groceries');
    await tester.enterText(find.byType(TextField), '250');
    await save(tester);

    expect(out.budgets, isEmpty);
    expect(find.textContaining('already one covering'), findsOneWidget);
    expect(find.text('Set a Budget'), findsOneWidget);
  });

  testWidgets('it all fits on a phone', (tester) async {
    await pump(tester, size: const Size(360, 740));
    expect(tester.takeException(), isNull);
    await choose(tester, 'Vacation');
    expect(tester.takeException(), isNull);
  });

  test('what it did is said in words', () {
    expect(
      budgetOutcome(const Superseded(restated: true, closedAfter: null), 'Gas'),
      'Updated the budget for Gas.',
    );
    expect(
      budgetOutcome(const Superseded(restated: false, closedAfter: null), 'Gas'),
      'Budgeted Gas.',
    );
    expect(
      budgetOutcome(
        const Superseded(restated: false, closedAfter: '2026-07'),
        'Gas',
      ),
      'Budgeted Gas. The previous budget now ends July 2026.',
    );
    expect(
      budgetOutcome(
        const Superseded(
          restated: false,
          closedAfter: null,
          onlyMonth: '2026-11',
        ),
        'Tithing',
      ),
      'Budgeted Tithing for November 2026 only.',
    );
  });
}

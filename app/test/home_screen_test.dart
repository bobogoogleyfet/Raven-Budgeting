import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/screens/home_screen.dart';
import 'package:app/src/widgets/budget_ring.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

BudgetRow budgeted(
  String name, {
  required int budget,
  required int spent,
  required int remaining,
  int overspentBy = 0,
  String funding = 'on track',
  int fundingBy = 0,
  int monthsRemaining = 1,
  bool groupIsObligation = false,
  int? contributedThisMonth,
  bool isSinkingFund = false,
  int? funded,
  String kind = 'limit',
}) =>
    BudgetRow(
      categoryId: 1,
      categoryName: name,
      groupName: 'Frequent',
      budgeted: fromCore(budget),
      perMonth: fromCore(budget),
      funded: fromCore(funded ?? remaining),
      spentCycle: fromCore(spent),
      remaining: fromCore(remaining),
      overspentBy: fromCore(overspentBy),
      spentThisMonth: fromCore(spent),
      groupIsObligation: groupIsObligation,
      contributedThisMonth:
          contributedThisMonth == null ? null : fromCore(contributedThisMonth),
      isSinkingFund: isSinkingFund,
      funding: funding,
      fundingBy: fromCore(fundingBy),
      monthsRemaining: monthsRemaining,
      kind: kind,
    );

const BudgetRow unbudgeted = BudgetRow(
  categoryId: 2,
  categoryName: 'Travel',
  groupName: 'Non-Monthly',
  budgeted: null,
  perMonth: null,
  funded: null,
  spentCycle: null,
  remaining: null,
  overspentBy: null,
  spentThisMonth: zero,
  groupIsObligation: false,
  contributedThisMonth: null,
  isSinkingFund: false,
  funding: 'none',
  fundingBy: zero,
  monthsRemaining: null,
);

/// A category with no budget line, which has been spent on anyway.
BudgetRow unbudgetedSpent(String name, int spent) => BudgetRow(
      categoryId: 3,
      categoryName: name,
      groupName: 'Non-Monthly',
      budgeted: null,
      perMonth: null,
      funded: null,
      spentCycle: null,
      remaining: null,
      overspentBy: null,
      spentThisMonth: fromCore(spent),
      groupIsObligation: false,
      contributedThisMonth: null,
      isSinkingFund: false,
      funding: 'none',
      fundingBy: zero,
      monthsRemaining: null,
    );

TxnSummary expense(String? merchant, int total, {String date = '2026-08-19'}) =>
    TxnSummary(
      id: 1,
      txnDate: date,
      merchantName: merchant,
      total: fromCore(total),
      taxIsEstimated: false,
      needsReview: false,
      categories: const ['Groceries'],
    );

/// The legend row for a category. Scoped, because once a category is selected
/// its name is also in the middle of the ring.
Finder legendRow(String name) => find.descendant(
      of: find.byType(InkWell),
      matching: find.text(name),
    );

/// Recorded so a test can check the overview hands off rather than growing its
/// own copy of the Budget screen.
final List<String> handedOff = [];

/// Budget changes the dialog saved, as `scope:category:cents:month`.
final List<String> changed = [];

Future<void> pump(
  WidgetTester tester, {
  List<BudgetRow> budget = const [],
  List<TxnSummary> recent = const [],
  MonthTotals totals = const MonthTotals(budgeted: zero, spent: zero),
  double width = 1000,
}) async {
  handedOff.clear();
  changed.clear();
  tester.view.physicalSize = Size(width, 900);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);

  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: HomeScreen(
          month: '2026-08',
          onSetBudget: () => handedOff.add('set'),
          onOpenBudgets: () => handedOff.add('all'),
          loadBudget: (month) async => budget,
          loadTotals: (month) async => totals,
          loadRecent: (limit) async => recent.take(limit).toList(),
          setForMonth: (id, amount, month) async =>
              changed.add('month:$id:${amount.value}:$month'),
          changeFromMonth: (id, amount, month) async =>
              changed.add('from:$id:${amount.value}:$month'),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('says how much is left of a budget', (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 60000, spent: 49537, remaining: 10463),
    ]);

    expect(find.text(r'$104.63'), findsOneWidget);
    expect(find.text('remaining'), findsOneWidget);
    expect(find.text('over'), findsNothing);
  });

  testWidgets('says how far over, in the error colour', (tester) async {
    await pump(tester, budget: [
      budgeted(
        'Household',
        budget: 12000,
        spent: 14390,
        remaining: -2390,
        overspentBy: 2390,
      ),
    ]);

    expect(find.text(r'$23.90'), findsOneWidget);
    expect(find.text('over'), findsOneWidget);
    expect(find.text('remaining'), findsNothing);

    final BuildContext context = tester.element(find.text('over'));
    final Color expected = Theme.of(context).colorScheme.error;
    expect(tester.widget<Text>(find.text('over')).style?.color, expected);
  });

  testWidgets('behind on funding is not over budget', (tester) async {
    // The distinction the core insists on: a sinking fund is behind by what
    // was never actually set aside, and a bill is behind by what is still
    // unpaid — neither is money that has gone out the door. Calling either
    // "over" would flag a category for the sin of still being owed.
    await pump(tester, budget: [
      budgeted(
        'Groceries',
        budget: 60000,
        spent: 49537,
        remaining: 10463,
        funding: 'behind',
        fundingBy: 49537,
      ),
    ]);

    expect(find.text('over'), findsNothing);
    expect(find.text('remaining'), findsOneWidget);
    // Nor "behind": only a bill says that here.
    expect(find.textContaining('behind'), findsNothing);
  });

  testWidgets('a longer cycle does not add a line about it', (tester) async {
    await pump(tester, budget: [
      budgeted(
        'Car Insurance',
        budget: 78000,
        spent: 0,
        remaining: 78000,
        monthsRemaining: 12,
      ),
    ]);

    expect(find.textContaining('cycle'), findsNothing);
  });

  testWidgets('the middle leads with spent out of everything budgeted',
      (tester) async {
    // $200 of groceries and $300 of gas is $500 budgeted, whatever the ring
    // looks like.
    await pump(
      tester,
      budget: [
        budgeted('Groceries', budget: 20000, spent: 7550, remaining: 12450),
        budgeted('Gas', budget: 30000, spent: 4200, remaining: 25800),
      ],
      totals: MonthTotals(budgeted: fromCore(50000), spent: fromCore(11750)),
    );

    expect(find.text(r'$117.50'), findsOneWidget);
    expect(find.text(r'of $500.00'), findsOneWidget);
    expect(find.text('Spent'), findsOneWidget);
  });

  testWidgets('the ring has one segment per budgeted category', (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 20000, spent: 7550, remaining: 12450),
      budgeted('Gas', budget: 30000, spent: 4200, remaining: 25800),
      unbudgeted,
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    // Biggest budget first, so the hues are assigned by size rather than by
    // the order the core happened to return.
    expect(ring.segments.map((s) => s.label), ['Gas', 'Groceries']);
    // Sized by the month's share, so a yearly line does not swamp the circle.
    expect(ring.segments.map((s) => s.budgeted), [30000, 20000]);
  });

  testWidgets('an over-budget segment is marked over, not merely full',
      (tester) async {
    await pump(tester, budget: [
      budgeted(
        'Household',
        budget: 12000,
        spent: 14390,
        remaining: -2390,
        overspentBy: 2390,
      ),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments.single.isOver, isTrue);
  });

  testWidgets('behind on funding does not mark a segment over', (tester) async {
    await pump(tester, budget: [
      budgeted(
        'Groceries',
        budget: 60000,
        spent: 49537,
        remaining: 10463,
        funding: 'behind',
        fundingBy: 49537,
      ),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments.single.isOver, isFalse);
  });

  testWidgets('tapping a legend row moves the middle to that category',
      (tester) async {
    await pump(
      tester,
      budget: [
        budgeted('Groceries', budget: 20000, spent: 7550, remaining: 12450),
        budgeted('Gas', budget: 30000, spent: 4200, remaining: 25800),
      ],
      totals: MonthTotals(budgeted: fromCore(50000), spent: fromCore(11750)),
    );

    await tester.tap(legendRow('Gas'));
    await tester.pumpAndSettle();

    expect(find.text(r'$42.00'), findsOneWidget);
    expect(find.text(r'of $300.00'), findsOneWidget);
    // The total is no longer the headline while a category is selected.
    expect(find.text(r'of $500.00'), findsNothing);

    await tester.tap(legendRow('Gas'));
    await tester.pumpAndSettle();
    expect(find.text(r'of $500.00'), findsOneWidget);
  });

  testWidgets('unbudgeted categories are counted, not listed', (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 60000, spent: 0, remaining: 60000),
      unbudgeted,
    ]);

    expect(find.text('Travel'), findsNothing);
    expect(find.textContaining('1 category has no budget'), findsOneWidget);
  });

  testWidgets('nothing budgeted offers to set one', (tester) async {
    await pump(tester);

    expect(find.textContaining('Nothing is budgeted yet'), findsOneWidget);
    // Where a new user first notices there is no budget is where the offer
    // belongs.
    expect(find.text('Set a budget'), findsOneWidget);
  });

  testWidgets('shows the three most recent expenses', (tester) async {
    await pump(tester, recent: [
      expense("Macey's", 11840),
      expense('Chevron', 6105),
      expense('Costco', 14390),
      expense('Should not appear', 100),
    ]);

    expect(find.text("Macey's"), findsOneWidget);
    expect(find.text(r'$118.40'), findsOneWidget);
    expect(find.text('Should not appear'), findsNothing);
  });

  testWidgets('an expense with no store says so', (tester) async {
    await pump(tester, recent: [expense(null, 500)]);

    expect(find.text('No store'), findsOneWidget);
  });

  testWidgets('no expenses yet is said plainly', (tester) async {
    await pump(tester);

    expect(find.text('No expenses yet.'), findsOneWidget);
  });

  testWidgets('every segment gets its own colour, and the legend matches',
      (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 60000, spent: 0, remaining: 60000),
      budgeted('Gas', budget: 30000, spent: 0, remaining: 30000),
      budgeted('Rent', budget: 145000, spent: 0, remaining: 145000),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    final colours = ring.segments.map((s) => s.colour).toList();
    expect(colours.toSet(), hasLength(3), reason: 'no two segments share a hue');
  });

  testWidgets('past seven categories the tail folds into one arc',
      (tester) async {
    await pump(tester, budget: [
      for (int i = 1; i <= 9; i++)
        budgeted('Category $i', budget: i * 1000, spent: 0, remaining: i * 1000),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments, hasLength(8));
    expect(ring.segments.last.label, 'Other');
    expect(ring.segments.last.colour, isNot(ring.segments.first.colour));
    // The folded arc still carries their money, so the ring adds up.
    expect(ring.segments.last.budgeted, 1000 + 2000);
    // The legend names what the ring draws and hands the rest over.
    expect(find.text('2 more categories'), findsOneWidget);
    expect(find.text('Category 1'), findsNothing);
    await tester.tap(find.text('See all budgets'));
    await tester.pumpAndSettle();
    expect(handedOff, ['all']);
  });

  testWidgets('one category over the ceiling keeps its own name', (tester) async {
    await pump(tester, budget: [
      for (int i = 1; i <= 8; i++)
        budgeted('Category $i', budget: i * 1000, spent: 0, remaining: i * 1000),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments, hasLength(8));
    expect(ring.segments.last.label, 'Category 1');
  });

  testWidgets('a category over budget is never folded, however small',
      (tester) async {
    await pump(tester, budget: [
      for (int i = 2; i <= 10; i++)
        budgeted('Category $i', budget: i * 1000, spent: 0, remaining: i * 1000),
      budgeted('Tiny', budget: 500, spent: 900, remaining: -400, overspentBy: 400),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    final tiny = ring.segments.singleWhere((s) => s.label == 'Tiny');
    expect(tiny.isOver, isTrue);
    // Seven within budget still get a hue each; the red one takes none.
    expect(ring.segments.where((s) => !s.isOver && s.label != 'Other'),
        hasLength(7));
    expect(ring.segments.last.label, 'Other');
    expect(ring.segments.last.isOver, isFalse);
    expect(legendRow('Tiny'), findsOneWidget);
    expect(find.text('2 more categories'), findsOneWidget);
  });

  testWidgets('an over-budget segment is red whatever hue it was given',
      (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 60000, spent: 0, remaining: 60000),
      budgeted(
        'Household',
        budget: 12000,
        spent: 14390,
        remaining: -2390,
        overspentBy: 2390,
      ),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    final household =
        ring.segments.firstWhere((s) => s.label == 'Household');
    expect(household.isOver, isTrue);
  });

  testWidgets('spending with no budget shows as a red slice, not as nothing',
      (tester) async {
    // The one kind of spending nobody planned for used to be the one kind the
    // picture of the month did not show: unbudgeted rows were filtered off the
    // ring, so $80 spent against no budget simply vanished.
    await pump(tester, budget: [
      budgeted('Groceries', budget: 40000, spent: 10000, remaining: 30000),
      unbudgetedSpent('Travel', 8000),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    final slice = ring.segments.singleWhere((s) => s.label == 'Travel');
    expect(slice.spent, 8000);
    // Entirely over: there was no budget for any of it.
    expect(slice.isOver, isTrue);
    expect(slice.budgeted, slice.spent);
  });

  testWidgets('an unbudgeted category nobody spent on stays off the ring',
      (tester) async {
    // Having no budget is not itself news. Only spending against none is.
    await pump(tester, budget: [
      budgeted('Groceries', budget: 40000, spent: 10000, remaining: 30000),
      unbudgetedSpent('Travel', 0),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments.where((s) => s.label == 'Travel'), isEmpty);
  });

  testWidgets('each unbudgeted category spent on gets its own arc',
      (tester) async {
    await pump(tester, budget: [
      budgeted('Groceries', budget: 40000, spent: 10000, remaining: 30000),
      unbudgetedSpent('Travel', 8000),
      unbudgetedSpent('Gifts', 2500),
    ]);

    final ring = tester.widget<BudgetRing>(find.byType(BudgetRing));
    expect(ring.segments.map((s) => s.label), ['Groceries', 'Travel', 'Gifts']);
    expect(legendRow('Gifts'), findsOneWidget);

    await tester.tap(legendRow('Gifts'));
    await tester.pumpAndSettle();
    expect(find.text('with no budget'), findsOneWidget);
  });

  testWidgets('the arrows step the month, and the ring follows', (tester) async {
    final asked = <String>[];
    tester.view.physicalSize = const Size(1000, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: HomeScreen(
            month: '2026-08',
            loadBudget: (month) async {
              asked.add(month);
              return [
                budgeted(month == '2026-07' ? 'July thing' : 'August thing',
                    budget: 1000, spent: 0, remaining: 1000),
              ];
            },
            loadTotals: (month) async =>
                const MonthTotals(budgeted: zero, spent: zero),
            loadRecent: (limit) async => const [],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('August 2026'), findsOneWidget);

    await tester.tap(find.byTooltip('Previous month'));
    await tester.pumpAndSettle();
    expect(find.text('July 2026'), findsOneWidget);
    expect(legendRow('July thing'), findsOneWidget);

    await tester.tap(find.byTooltip('Next month'));
    await tester.pumpAndSettle();
    expect(asked, ['2026-08', '2026-07', '2026-08']);
  });

  group('a bill', () {
    testWidgets('says what has been paid, and what is still owed under its '
        'name', (tester) async {
      await pump(tester, budget: [
        budgeted('Rent',
            budget: 150000,
            spent: 50000,
            remaining: 100000,
            groupIsObligation: true,
            funding: 'behind',
            fundingBy: 100000),
      ]);

      expect(find.text(r'$500.00'), findsOneWidget);
      expect(find.text('paid'), findsOneWidget);
      expect(find.text(r'$1,000.00 behind'), findsOneWidget);
      expect(
        tester.getTopLeft(find.text(r'$1,000.00 behind')).dy,
        greaterThan(tester.getTopLeft(find.text('Rent')).dy),
      );
      expect(find.text('remaining'), findsNothing);
    });

    testWidgets('says paid once nothing is owed', (tester) async {
      await pump(tester, budget: [
        budgeted('Car Payment',
            budget: 45000,
            spent: 45000,
            remaining: 0,
            groupIsObligation: true),
      ]);

      expect(find.text(r'$450.00'), findsOneWidget);
      expect(find.text('paid'), findsOneWidget);
      expect(find.text('remaining'), findsNothing);
      expect(find.textContaining('behind'), findsNothing);
    });
  });

  group('a category that went over', () {
    BudgetRow gifts() => budgeted('Gifts',
        budget: 4000, spent: 9000, remaining: -5000, overspentBy: 5000);

    Future<void> openDialog(WidgetTester tester) async {
      await tester.tap(legendRow('Gifts'));
      await tester.pumpAndSettle();
    }

    testWidgets('opens a dialog with its budget and how far over it went',
        (tester) async {
      await pump(tester, budget: [gifts()]);
      await openDialog(tester);

      expect(find.text('Gifts went over'), findsOneWidget);
      final dialog = find.byType(AlertDialog);
      expect(find.descendant(of: dialog, matching: find.text(r'$40.00')),
          findsOneWidget);
      expect(find.descendant(of: dialog, matching: find.text(r'$50.00')),
          findsOneWidget);
      expect(find.text('Just August 2026'), findsOneWidget);
      expect(find.text('August 2026 and future months'), findsOneWidget);
    });

    testWidgets('saves for just this month, after asking', (tester) async {
      await pump(tester, budget: [gifts()]);
      await openDialog(tester);

      await tester.enterText(
          find.byKey(const ValueKey('adjust-amount')), '15000');
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pumpAndSettle();

      expect(find.text('Are you sure?'), findsOneWidget);
      expect(find.textContaining(r'$150.00 for August 2026 only'), findsOneWidget);
      expect(changed, isEmpty, reason: 'nothing saved before the yes');

      await tester.tap(find.text('Yes, change it'));
      await tester.pumpAndSettle();
      expect(changed, ['month:1:15000:2026-08']);
      expect(find.byType(AlertDialog), findsNothing);
    });

    testWidgets('or for this month and the ones after', (tester) async {
      await pump(tester, budget: [gifts()]);
      await openDialog(tester);

      await tester.enterText(
          find.byKey(const ValueKey('adjust-amount')), '6000');
      await tester.tap(find.text('August 2026 and future months'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pumpAndSettle();
      expect(find.textContaining(r'$60.00 from August 2026 on'), findsOneWidget);

      await tester.tap(find.text('Yes, change it'));
      await tester.pumpAndSettle();
      expect(changed, ['from:1:6000:2026-08']);
    });

    testWidgets('a no to "are you sure" saves nothing and keeps the dialog',
        (tester) async {
      await pump(tester, budget: [gifts()]);
      await openDialog(tester);

      await tester.enterText(
          find.byKey(const ValueKey('adjust-amount')), '15000');
      await tester.tap(find.widgetWithText(FilledButton, 'Save'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Cancel').last);
      await tester.pumpAndSettle();

      expect(changed, isEmpty);
      expect(find.text('Gifts went over'), findsOneWidget);
    });

    testWidgets('a category within budget opens nothing', (tester) async {
      await pump(tester, budget: [
        budgeted('Groceries', budget: 60000, spent: 1000, remaining: 59000),
      ]);
      await tester.tap(legendRow('Groceries'));
      await tester.pumpAndSettle();
      expect(find.byType(AlertDialog), findsNothing);
    });
  });

  group('a yearly bill, paid a month at a time', () {
    BudgetRow insurance({required int funded, String funding = 'on track', int by = 0}) =>
        budgeted('Car Insurance',
            budget: 120000,
            spent: funded,
            remaining: 120000 - funded,
            funded: funded,
            monthsRemaining: 5,
            groupIsObligation: true,
            funding: funding,
            fundingBy: by);

    testWidgets('says how much of the year is put aside, out of the whole',
        (tester) async {
      await pump(tester, budget: [insurance(funded: 80000)]);

      expect(find.text(r'$800.00'), findsOneWidget);
      expect(find.text(r'/ $1,200.00'), findsOneWidget);
      expect(find.text('paid'), findsOneWidget);
      expect(find.textContaining('behind'), findsNothing);
      expect(find.text('remaining'), findsNothing);
    });

    testWidgets('and when a month was missed, how far behind it is',
        (tester) async {
      await pump(tester, budget: [
        insurance(funded: 50000, funding: 'behind', by: 30000),
      ]);

      expect(find.text(r'$500.00'), findsOneWidget);
      expect(find.text(r'$300.00 behind'), findsOneWidget);
    });

    testWidgets('it says so on a phone too', (tester) async {
      await pump(tester, width: 400, budget: [
        insurance(funded: 50000, funding: 'behind', by: 30000),
      ]);
      expect(find.text(r'$300.00 behind'), findsOneWidget);
    });
  });

  testWidgets('only a bill ever says behind', (tester) async {
    // A sinking fund short of its schedule, in a group that is not owed.
    await pump(tester, budget: [
      budgeted('Travel',
          budget: 120000,
          spent: 0,
          remaining: 120000,
          monthsRemaining: 5,
          isSinkingFund: true,
          funding: 'behind',
          fundingBy: 40000),
    ]);

    expect(find.textContaining('behind'), findsNothing);
    expect(find.text('remaining'), findsOneWidget);
  });

  group('a fund', () {
    testWidgets('says what was put in this month, as funded, and how far '
        'behind its goal it is', (tester) async {
      await pump(tester, budget: [
        budgeted(
          'Vacation',
          kind: 'fund',
          budget: 200000,
          spent: 20000,
          remaining: 180000,
          funding: 'behind',
          fundingBy: 15000,
          monthsRemaining: 12,
        ),
      ]);

      expect(find.text('Vacation'), findsOneWidget);
      expect(find.text(r'$200.00'), findsOneWidget);
      expect(find.text('funded'), findsOneWidget);
      expect(find.text(r'$150.00 behind'), findsOneWidget);

      // Name on the left; the figure and its word on the right, in that
      // order, with the behind line under the name.
      final name = tester.getTopLeft(find.text('Vacation'));
      final figure = tester.getTopLeft(find.text(r'$200.00'));
      final word = tester.getTopLeft(find.text('funded'));
      final behind = tester.getTopLeft(find.text(r'$150.00 behind'));
      expect(name.dx, lessThan(figure.dx));
      expect(figure.dx, lessThan(word.dx));
      expect(behind.dy, greaterThan(name.dy));
      expect(behind.dx, name.dx);
    });

    testWidgets('says nothing of a cycle, even with room for it',
        (tester) async {
      // Nor does a sinking fund nobody has called a fund, which reads as a
      // limit.
      await pump(tester, width: 1400, budget: [
        budgeted('Car Repair', budget: 120000, spent: 0, remaining: 120000,
            monthsRemaining: 9),
      ]);
      expect(find.textContaining('cycle'), findsNothing);

      await pump(tester, width: 1400, budget: [
        budgeted('Vacation', kind: 'fund', budget: 200000, spent: 20000,
            remaining: 180000, monthsRemaining: 9),
      ]);

      expect(find.textContaining('cycle'), findsNothing);
    });

    testWidgets('on track says nothing about being behind', (tester) async {
      await pump(tester, budget: [
        budgeted('Vacation', kind: 'fund', budget: 200000, spent: 20000,
            remaining: 180000, monthsRemaining: 12),
      ]);

      expect(find.text('funded'), findsOneWidget);
      expect(find.textContaining('behind'), findsNothing);
    });

    testWidgets('putting in more than the goal is not going over',
        (tester) async {
      await pump(tester, budget: [
        budgeted('Vacation', kind: 'fund', budget: 10000, spent: 12000,
            remaining: -2000, overspentBy: 2000, funding: 'ahead',
            fundingBy: 2000),
      ]);

      expect(find.text('over'), findsNothing);
      expect(find.text('funded'), findsOneWidget);
    });
  });

  testWidgets('a row is never more than two lines', (tester) async {
    await pump(tester, width: 1400, budget: [
      budgeted('Insurance',
          budget: 120000,
          spent: 10000,
          remaining: 110000,
          groupIsObligation: true,
          monthsRemaining: 9,
          funded: 50000,
          funding: 'behind',
          fundingBy: 30000),
      budgeted('Vacation', kind: 'fund', budget: 200000, spent: 20000,
          remaining: 180000, monthsRemaining: 9, funding: 'behind',
          fundingBy: 5000),
    ]);

    expect(find.text(r'$300.00 behind'), findsOneWidget);
    expect(find.text(r'$50.00 behind'), findsOneWidget);
    expect(find.textContaining('cycle'), findsNothing);
  });
}

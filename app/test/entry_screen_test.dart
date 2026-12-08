import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/screens/entry_screen.dart';
import 'package:app/src/widgets/shift_arrow_navigation.dart';
import 'package:app/src/rust/api/entry.dart'
    show
        AreaDto,
        CategoryRateDto,
        CategoryUsageDto,
        ContextDto,
        LocationDto,
        MerchantDto;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

CategoryDto category(int id, String name) =>
    CategoryDto(id: id, name: name, groupName: 'Frequent', isBudgeted: true, kind: 'limit');

Preview preview({
  List<PreviewRow> rows = const [],
  List<String> blockers = const [],
  List<String> warnings = const [],
  int subtotal = 0,
  int tax = 0,
  int total = 0,
}) =>
    Preview(
      subtotal: fromCore(subtotal),
      tax: fromCore(tax),
      total: fromCore(total),
      taxIsEstimated: true,
      taxRatePpm: 74500,
      appliedRatePpm: 74500,
      rows: rows,
      warnings: warnings,
      blockers: blockers,
    );

PreviewRow row(int id, String name, int subtotal, int tax) => PreviewRow(
      categoryId: id,
      categoryName: name,
      subtotal: fromCore(subtotal),
      tax: fromCore(tax),
      amount: fromCore(subtotal + tax),
    );

/// Stands in for the core.
class Fake {
  Fake({this.previewResult, this.saveId = 7});

  final List<SubtotalDraft> previews = [];
  final List<SubtotalDraft> saves = [];
  final List<String?> contexts = [];
  final List<String> ensured = [];

  Preview Function(SubtotalDraft draft)? previewResult;

  /// Receipts per category, as the core would count them for [merchant].
  List<CategoryUsageDto> Function(String? merchant) usage = (_) => const [];
  int saveId;
  Object? previewError;
  Object? saveError;

  EntryApi get api => EntryApi(
        listCategories: () async => [
          category(1, 'Groceries'),
          category(2, 'Gas'),
          category(3, 'Household'),
          category(4, 'Car Payment'),
          category(5, 'Tithing'),
        ],
        listMerchants: () async =>
            [MerchantDto(id: 1, name: "Macey's", defaultCategoryId: null)],
        listLocations: () async =>
            [LocationDto(id: 1, name: 'Provo', taxRatePpm: 74500, isHome: true)],
        listAreas: () async => [
          AreaDto(
            code: '25-090',
            name: 'Orem',
            taxRatePpm: 72500,
            foodRatePpm: 30000,
          ),
        ],
        entryContext: (merchant) async {
          contexts.add(merchant);
          return ContextDto(
            merchantName: merchant,
            locationName: 'Provo',
            taxRatePpm: 74500,
            foodRatePpm: 30000,
            categoryRates: [
              CategoryRateDto(categoryId: 1, ratePpm: 30000),
              CategoryRateDto(categoryId: 2, ratePpm: 0),
              CategoryRateDto(categoryId: 3, ratePpm: 74500),
            ],
            defaultCategoryId: 1,
            detailLevel: 'grouped',
            recentMerchants: const ["Macey's", 'Chevron'],
            categoryUsage: usage(merchant),
          );
        },
        ensureLocation: (name) async {
          ensured.add(name);
          return LocationDto(
              id: 2, name: name, taxRatePpm: 72500, isHome: false);
        },
        previewSubtotals: (draft) async {
          previews.add(draft);
          if (previewError != null) throw previewError!;
          return previewResult?.call(draft) ?? preview();
        },
        saveSubtotals: (draft) async {
          saves.add(draft);
          if (saveError != null) throw saveError!;
          return saveId;
        },
      );
}

Future<void> pump(WidgetTester tester, Fake fake) async {
  tester.view.physicalSize = const Size(900, 1600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);

  await tester.pumpWidget(
    MaterialApp(home: Scaffold(body: EntryScreen(core: fake.api))),
  );
  await tester.pumpAndSettle();
}

/// The receipt's subtotal, its main category, and the parts of its [i]th
/// other category: letters, item count, and item [j].
final subtotalField = find.byKey(const ValueKey('entry-subtotal'));
final mainField = find.byKey(const ValueKey('entry-main'));
Finder groupField(int i) => find.descendant(
      of: find.byKey(ValueKey('entry-group-$i')),
      matching: find.byType(TextField),
    );
Finder countField(int i) => find.byKey(ValueKey('entry-count-$i'));
Finder priceField(int i, int j) => find.byKey(ValueKey('entry-price-$i-$j'));

/// Put an amount on the receipt: one Groceries item.
Future<void> enterAmount(WidgetTester tester, String digits) async {
  await enterGroup(tester, 0, 'Gro', [digits]);
}

/// Fill in other category [i]: pick it by typing the start of its name and
/// Enter, as a person does, then its count and its items.
Future<void> enterGroup(
  WidgetTester tester,
  int i,
  String name,
  List<String> prices,
) async {
  await pickGroup(tester, i, name);
  await tester.enterText(countField(i), '${prices.length}');
  await tester.pumpAndSettle();
  for (int j = 0; j < prices.length; j++) {
    await tester.enterText(priceField(i, j), prices[j]);
  }
  await settle(tester);
}

/// Choose other category [i] from its list: the start of a name, and Enter.
Future<void> pickGroup(WidgetTester tester, int i, String name) async {
  await tester.tap(groupField(i));
  await tester.pumpAndSettle();
  await tester.enterText(groupField(i), name);
  await tester.pumpAndSettle();
  await tester.testTextInput.receiveAction(TextInputAction.done);
  await tester.pumpAndSettle();
}

/// Let the preview run.
Future<void> settle(WidgetTester tester) async {
  // Past the debounce: the preview waits 150ms so typing "154.32" is one round
  // trip rather than six.
  await tester.pump(const Duration(milliseconds: 200));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('opens with today, one row, and the store chips', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    expect(find.text('Store'), findsOneWidget);
    expect(find.text('Receipt subtotal'), findsOneWidget);
    expect(find.text('Main category'), findsOneWidget);
    expect(find.text('Other categories'), findsOneWidget);
    // One blank category to start, and no way to remove the only one.
    expect(groupField(0), findsOneWidget);
    expect(groupField(1), findsNothing);
    expect(find.byTooltip('Remove this category'), findsNothing);
    expect(find.text("Macey's"), findsWidgets);
    expect(fake.contexts, [null]);
  });

  testWidgets('a row still being typed is left out, not sent as zero',
      (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    await enterAmount(tester, 'not a number');

    // No preview at all: there is nothing to ask about. A $0.00 row would
    // claim the user meant to file nothing under that category.
    expect(fake.previews, isEmpty);
  });

  testWidgets('a parseable amount is sent as cents', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    await enterAmount(tester, '7.28');

    expect(fake.previews, isNotEmpty);
    expect(fake.previews.last.rows.single.subtotal.value, 728);
    // The form never sends a tax of its own; that is the rate's job.
    expect(fake.previews.last.rows.single.tax, isNull);
  });

  testWidgets('the date goes as YYYY-MM-DD', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    await enterAmount(tester, '10.00');

    expect(fake.previews.last.txnDate, matches(RegExp(r'^\d{4}-\d{2}-\d{2}$')));
  });

  testWidgets('blockers show and block the save', (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(blockers: const ['row 1 has no category']);
    await pump(tester, fake);

    await enterAmount(tester, '7.28');

    expect(find.text('row 1 has no category'), findsOneWidget);
    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Save expense'),
    );
    expect(button.onPressed, isNull);
  });

  testWidgets('warnings show but do not block', (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            warnings: const ['row 1 is negative (-\$5.00), which records a refund'],
          );
    await pump(tester, fake);

    await enterAmount(tester, '7.28');

    expect(find.textContaining('records a refund'), findsOneWidget);
    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Save expense'),
    );
    expect(button.onPressed, isNotNull);
  });

  testWidgets('an empty form cannot be saved', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    final button = tester.widget<FilledButton>(
      find.widgetWithText(FilledButton, 'Save expense'),
    );
    expect(button.onPressed, isNull);
  });

  testWidgets('saving asks first, and writes what was approved',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');

    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();

    // $7.28 of groceries owes $0.22, not $0.53 — the reduced rate on
    // unprepared food, worked out by the core.
    expect(find.text('Does this match your receipt?'), findsOneWidget);
    // In the check itself; the form's own totals behind it say the same.
    expect(
      find.descendant(
        of: find.byType(AlertDialog),
        matching: find.text(r'$7.50'),
      ),
      findsOneWidget,
    );
    expect(fake.saves, isEmpty);

    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();

    expect(fake.saves, hasLength(1));
    // Untouched, so the tax goes as null — "work it out from the rate". Were
    // it sent back, every save would claim to have been read off the paper and
    // `taxIsEstimated` would stop meaning anything.
    expect(fake.saves.single.rows.single.tax, isNull);
    expect(find.text('Saved expense #7.'), findsOneWidget);
  });

  testWidgets('an untouched tax is sent as null, a corrected one as cents',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');

    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();

    // The tax box is the second amount field in the dialog's row.
    final taxField = find.byType(TextField).last;
    await tester.enterText(taxField, '0.25');
    await tester.pumpAndSettle();

    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();

    // Only a figure the user actually touched is sent as an override, or every
    // save would claim to have been read off the receipt.
    expect(fake.saves.single.rows.single.tax?.value, 25);
  });

  testWidgets('backing out of the dialog writes nothing and keeps the form',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');

    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Back'));
    await tester.pumpAndSettle();

    expect(fake.saves, isEmpty);
    // Nothing cleared: the receipt is intact for another go.
    expect(find.widgetWithText(TextField, '7.28'), findsOneWidget);
  });

  testWidgets('a saved form is blank, not a re-run of the last one',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();

    // Leaving the amounts on screen invites a second click that files the same
    // expense twice.
    expect(find.widgetWithText(TextField, '7.28'), findsNothing);
    expect(find.widgetWithText(TextField, '0.00'), findsOneWidget);
    // And the context is re-read, because this store was just shopped at.
    expect(fake.contexts.length, greaterThan(1));
  });

  testWidgets('the dialog offers both destinations, and neither is "OK"',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();

    // Somebody working through a pile of receipts and somebody entering the one
    // in their pocket want opposite things, and the dialog is where that is
    // already being decided.
    expect(find.widgetWithText(TextButton, 'Save & Home'), findsOneWidget);
    expect(find.widgetWithText(FilledButton, 'Save & New'), findsOneWidget);
    expect(find.widgetWithText(TextButton, 'Back'), findsOneWidget);
    // Short because they are read at a glance. Not to keep them on one row:
    // below ~400px the OverflowBar stacks all three whatever their length,
    // which is M3's own fallback and is fine.
    for (final label in ['Save & Home', 'Save & New']) {
      expect(label.length, lessThanOrEqualTo(12), reason: '"$label" is a button');
    }
  });

  testWidgets('Save & New leaves the date focused, ready for the next receipt',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();

    // A cleared form with the cursor nowhere makes the next receipt start with
    // a hunt for the first field. `autofocus` cannot do this: it fires when the
    // field appears, and the form is cleared in place rather than rebuilt.
    final EditableText month = tester.widget(
      find.byType(EditableText).first,
    );
    expect(month.focusNode.hasFocus, isTrue,
        reason: 'the date should be focused again after saving');
    // Focusing a segment selects it whole, so the date is typed over rather
    // than appended to.
    expect(month.controller.selection.baseOffset, 0);
    expect(
      month.controller.selection.extentOffset,
      month.controller.text.length,
    );
  });

  testWidgets('Save & Home closes the form and asks to go home',
      (tester) async {
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    tester.view.physicalSize = const Size(900, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);

    // Pushed the way the app pushes it: a full-screen dialog over something
    // else, which is why the form pops a result instead of navigating itself.
    Object? popped = 'not popped';
    var refreshed = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Builder(
            builder: (context) => TextButton(
              onPressed: () async {
                popped = await Navigator.of(context).push<bool>(
                  MaterialPageRoute<bool>(
                    fullscreenDialog: true,
                    builder: (_) => Scaffold(
                      body: EntryScreen(
                        core: fake.api,
                        onSaved: () => refreshed++,
                      ),
                    ),
                  ),
                );
              },
              child: const Text('open'),
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();

    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Save & Home'));
    await tester.pumpAndSettle();

    expect(fake.saves.length, 1, reason: 'the expense is still written');
    expect(find.byType(EntryScreen), findsNothing, reason: 'the form closed');
    // `true` and not just "popped": dismissing any other way must leave the
    // user where they were.
    expect(popped, isTrue);
    // Home is where this goes, so Home has to hear about the new expense —
    // leaving must not skip the refresh that "Save & New" gets.
    expect(refreshed, 1, reason: 'the screens underneath are told to redraw');
  });

  testWidgets('a category cannot be invented by typing it into the row',
      (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    // The field used to offer "Press Enter to add “Vet”" while onCommit quietly
    // matched nothing — so the prompt promised a category, none was made, and
    // the row was left with no category at all.
    final category = find.descendant(
      of: mainField,
      matching: find.byType(TextField),
    );
    expect(category, findsOneWidget);
    // Tapped first: the suggestion list is an overlay that opens on focus, and
    // enterText alone does not raise it.
    await tester.tap(category);
    await tester.pumpAndSettle();
    await tester.enterText(category, 'Vet');
    await tester.pumpAndSettle();

    expect(find.textContaining('Press Enter to add'), findsNothing,
        reason: 'the form must not offer to create a category');
    // Refusing without saying why reads as a bug, so it names the fix.
    expect(find.textContaining('No category called'), findsOneWidget);
    expect(find.textContaining('Budget screen'), findsOneWidget);

    // Enter does not take it either: a strict field keeps the last name it
    // knew rather than one it does not.
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.text('Vet'), findsNothing);
  });

  testWidgets('a known category is still picked normally', (tester) async {
    // The guard must not cost the ordinary case: the whole list is still one
    // keystroke away.
    final fake = Fake();
    await pump(tester, fake);

    final category = find.descendant(
      of: mainField,
      matching: find.byType(TextField),
    );
    await tester.tap(category);
    await tester.pumpAndSettle();
    await tester.enterText(category, 'Groc');
    await tester.pumpAndSettle();
    expect(find.text('Groceries'), findsWidgets);

    await tester.tap(find.text('Groceries').last);
    await tester.pumpAndSettle();
    expect(find.widgetWithText(TextField, 'Groceries'), findsOneWidget);
  });

  testWidgets('a bank amount carries its own tax, so none is added',
      (tester) async {
    // A statement gives one number per charge with the tax already inside it.
    // Adding a rate on top invents money nobody was charged.
    final fake = Fake();
    await pump(tester, fake);

    await tester.tap(find.widgetWithText(SegmentedButton<bool>, 'Bank'));
    await tester.pumpAndSettle();
    await enterAmount(tester, '13.59');

    final sent = fake.previews.last.rows.single;
    expect(sent.subtotal.value, 1359);
    // Zero, not null: null means "work it out from the rate", which is the
    // behaviour being switched off.
    expect(sent.tax?.value, 0,
        reason: 'a statement figure asserts there is nothing to add');
  });

  testWidgets('a receipt amount still leaves the tax to the rate',
      (tester) async {
    final fake = Fake();
    await pump(tester, fake);
    await enterAmount(tester, '13.59');

    final sent = fake.previews.last.rows.single;
    expect(sent.subtotal.value, 1359);
    expect(sent.tax, isNull, reason: 'Receipt is still the default');
  });

  testWidgets('switching source re-previews rather than leaving stale tax',
      (tester) async {
    final fake = Fake();
    await pump(tester, fake);
    await enterAmount(tester, '13.59');
    final int before = fake.previews.length;

    await tester.tap(find.widgetWithText(SegmentedButton<bool>, 'Bank'));
    await tester.pumpAndSettle();

    expect(fake.previews.length, greaterThan(before),
        reason: 'every amount on screen just changed meaning');
    expect(fake.previews.last.rows.single.tax?.value, 0);
  });

  testWidgets('each save notifies the caller, so the app can reload behind it',
      (tester) async {
    // What the shell hangs its refresh on. Every screen reads its data once in
    // initState, so without this a receipt is filed and the list behind the
    // form still shows the state from before it.
    final fake = Fake()
      ..previewResult = (draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          );
    int saves = 0;
    tester.view.physicalSize = const Size(900, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: EntryScreen(core: fake.api, onSaved: () => saves++),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();
    expect(saves, 1);

    // Fired per save, not per close: "Save & New" files several without ever
    // leaving the form.
    await enterAmount(tester, '3.50');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();
    expect(saves, 2);
  });

  testWidgets('a failed save says so and keeps the receipt', (tester) async {
    final fake = Fake()
      ..previewResult = ((draft) => preview(
            rows: [row(1, 'Groceries', 728, 22)],
            subtotal: 728,
            tax: 22,
            total: 750,
          ))
      ..saveError = Exception('not found: location `Nowhere`');
    await pump(tester, fake);
    await enterAmount(tester, '7.28');
    await tester.tap(find.widgetWithText(FilledButton, 'Save expense'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Save & New'));
    await tester.pumpAndSettle();

    expect(find.textContaining('not found: location'), findsOneWidget);
    expect(find.widgetWithText(TextField, '7.28'), findsOneWidget);
  });

  testWidgets('an amount fills from the cents up', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    // Typing 50 is fifty cents, not fifty dollars: nobody entering a receipt
    // types a decimal point.
    await enterAmount(tester, '50');
    expect(fake.previews.last.rows.single.subtotal.value, 50);

    await enterAmount(tester, '150');
    expect(fake.previews.last.rows.single.subtotal.value, 150);

    // And what is on screen is what was read back.
    expect(find.widgetWithText(TextField, '1.50'), findsOneWidget);
  });

  testWidgets('the amount field says what it wants, not an example',
      (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    final field = tester.widget<TextField>(
      find.widgetWithText(TextField, '0.00').first,
    );
    expect(field.decoration?.hintText, '0.00');
  });

  testWidgets('the form opens with the date ready to type over', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    // The first thing a receipt needs is its date, and it is already filled
    // in — so it opens selected, to be typed over or passed through.
    final month = tester.widget<TextField>(find.byType(TextField).first);
    expect(month.focusNode?.hasFocus, isTrue);
    expect(month.controller?.selection.start, 0);
    expect(month.controller?.selection.end, month.controller?.text.length);
  });

  testWidgets('Enter walks the date and then the form', (tester) async {
    final fake = Fake();
    await pump(tester, fake);

    Future<void> enter() async {
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
    }

    // Month, day, year, and then out of the date and on to the store.
    await enter();
    expect(
      tester.widget<TextField>(find.byType(TextField).at(1)).focusNode?.hasFocus,
      isTrue,
      reason: 'day',
    );
    await enter();
    expect(
      tester.widget<TextField>(find.byType(TextField).at(2)).focusNode?.hasFocus,
      isTrue,
      reason: 'year',
    );
    await enter();
    expect(
      tester.widget<TextField>(find.byType(TextField).at(3)).focusNode?.hasFocus,
      isTrue,
      reason: 'the store field is next',
    );
  });

  testWidgets('Enter in the note lands on Save expense, and Enter saves',
      (tester) async {
    final fake = Fake(
      previewResult: (_) =>
          preview(rows: [row(1, 'Groceries', 728, 22)], subtotal: 728, tax: 22, total: 750),
    );
    await pump(tester, fake);
    await enterAmount(tester, '7.28');

    final note = find.widgetWithText(TextField, 'optional');
    await tester.showKeyboard(note);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();

    final save = find.widgetWithText(FilledButton, 'Save expense');
    final button = tester.widget<FilledButton>(save);
    expect(button.focusNode?.hasFocus, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();

    // The check opens with its default action focused, so Enter again files it.
    expect(find.text('Does this match your receipt?'), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(fake.saves, hasLength(1));
  });

  group('Shift and the arrows move between fields', () {
    Future<void> pumpWithArrows(WidgetTester tester, Fake fake) async {
      tester.view.physicalSize = const Size(900, 1600);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        MaterialApp(
          // As the app installs it: above the navigator.
          builder: (context, child) => ShiftArrowNavigation(child: child!),
          home: Scaffold(body: EntryScreen(core: fake.api)),
        ),
      );
      await tester.pumpAndSettle();
    }

    Future<void> shift(WidgetTester tester, LogicalKeyboardKey arrow) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(arrow);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();
    }

    bool focused(WidgetTester tester, Finder f) =>
        tester.widget<TextField>(f).focusNode?.hasFocus ?? false;

    // The date is three fields — month, day, year — and the store comes next.
    Finder date(int i) => find.byType(TextField).at(i);
    final store = find.widgetWithText(TextField, 'Select a store');

    testWidgets('Shift+Up from the store goes back to the date',
        (tester) async {
      await pumpWithArrows(tester, Fake());
      await tester.tap(store);
      await tester.pumpAndSettle();
      // The store's list opens on focus; Shift+Up must leave, not scroll it.
      await shift(tester, LogicalKeyboardKey.arrowUp);

      expect(
        [for (int i = 0; i < 3; i++) focused(tester, date(i))],
        contains(true),
      );
      expect(focused(tester, store), isFalse);
    });

    testWidgets('Shift+Left and Right walk the parts of the date',
        (tester) async {
      await pumpWithArrows(tester, Fake());
      // The form opens on the month.
      expect(focused(tester, date(0)), isTrue);

      await shift(tester, LogicalKeyboardKey.arrowRight);
      expect(focused(tester, date(1)), isTrue);
      await shift(tester, LogicalKeyboardKey.arrowRight);
      expect(focused(tester, date(2)), isTrue);
      await shift(tester, LogicalKeyboardKey.arrowLeft);
      expect(focused(tester, date(1)), isTrue);
    });

    testWidgets('down the receipt: subtotal, main category, lines',
        (tester) async {
      await pumpWithArrows(tester, Fake());
      // From the subtotal: under the store are its recent-store buttons, and
      // Shift+Down from the store rightly stops on those first.
      await tester.tap(subtotalField);
      await tester.pumpAndSettle();

      Future<void> expectOn(Finder f, String reason) async => expect(
            tester
                .widget<TextField>(
                  find.descendant(
                    of: f,
                    matching: find.byType(TextField),
                    matchRoot: true,
                  ),
                )
                .focusNode
                ?.hasFocus,
            isTrue,
            reason: reason,
          );

      await shift(tester, LogicalKeyboardKey.arrowDown);
      await expectOn(mainField, 'the main category is under the subtotal');
      await shift(tester, LogicalKeyboardKey.arrowDown);
      // The first other category's row: its letters or its count, whichever
      // sits nearer the middle of the field above.
      bool on(Finder f) =>
          tester.widget<TextField>(f).focusNode?.hasFocus ?? false;
      expect(on(groupField(0)) || on(countField(0)), isTrue,
          reason: 'then the first other category');
      await shift(tester, LogicalKeyboardKey.arrowUp);
      await expectOn(mainField, 'and back up');
      await shift(tester, LogicalKeyboardKey.arrowUp);
      await expectOn(subtotalField, 'to the subtotal');
    });
  });

  group('the main category and the others', () {
    /// Pick [name] as the main category, the way a person does.
    Future<void> chooseMain(WidgetTester tester, String name) async {
      final field = find.descendant(
        of: mainField,
        matching: find.byType(TextField),
      );
      await tester.tap(field);
      await tester.pumpAndSettle();
      await tester.enterText(field, name);
      await tester.pumpAndSettle();
      await tester.tap(find.text(name).last);
      await settle(tester);
    }

    Future<void> enterSubtotal(WidgetTester tester, String digits) async {
      await tester.enterText(subtotalField, digits);
      await settle(tester);
    }

    Future<void> enter(WidgetTester tester) async {
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
    }

    bool focused(WidgetTester tester, Finder f) =>
        tester
            .widget<TextField>(
              find.descendant(
                of: f,
                matching: find.byType(TextField),
                matchRoot: true,
              ),
            )
            .focusNode
            ?.hasFocus ??
        false;

    Map<int?, int> sent(Fake fake) => {
          for (final row in fake.previews.last.rows)
            row.categoryId: row.subtotal.value,
        };

    testWidgets('one category is its subtotal, and nothing else to type',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await chooseMain(tester, 'Groceries');
      await enterSubtotal(tester, '5240');

      expect(sent(fake), {1: 5240});
    });

    testWidgets('the main category gets the rest of the subtotal',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await chooseMain(tester, 'Groceries');
      await enterSubtotal(tester, '5240');
      // Two household items off a long grocery receipt.
      await enterGroup(tester, 0, 'Hou', ['899', '250']);

      expect(sent(fake), {1: 4091, 3: 1149});
      expect(find.text('Household'), findsWidgets);
      expect(find.text(r'= $11.49 before tax'), findsOneWidget);
    });

    testWidgets('a rebate is an item of its own, with a minus',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await chooseMain(tester, 'Groceries');
      await enterSubtotal(tester, '10000');
      // A Costco item and the rebate printed under it.
      await enterGroup(tester, 0, 'Hou', ['2499', '-500']);

      expect(find.widgetWithText(TextField, '-5.00'), findsOneWidget);
      expect(sent(fake), {1: 8001, 3: 1999});
    });

    testWidgets('a count makes that many boxes, one per item', (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await pickGroup(tester, 0, 'Hou');
      await tester.enterText(countField(0), '3');
      await tester.pumpAndSettle();

      expect(priceField(0, 2), findsOneWidget);
      expect(priceField(0, 3), findsNothing);
      expect(find.text('Item 3'), findsOneWidget);

      // A line short: one more box, and the count follows.
      await tester.tap(find.text('Add item'));
      await tester.pumpAndSettle();
      expect(priceField(0, 3), findsOneWidget);
      expect(find.widgetWithText(TextField, '4'), findsOneWidget);
    });

    testWidgets('Enter: category, count, each item, then the next category',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);

      // The start of a name that only one category has, and Enter, picks it
      // and moves on to the count.
      await pickGroup(tester, 0, 'hou');
      expect(find.widgetWithText(TextField, 'Household'), findsOneWidget);
      expect(focused(tester, countField(0)), isTrue);

      await tester.enterText(countField(0), '2');
      await tester.pumpAndSettle();
      await enter(tester);
      expect(focused(tester, priceField(0, 0)), isTrue);

      await tester.enterText(priceField(0, 0), '100');
      await enter(tester);
      expect(focused(tester, priceField(0, 1)), isTrue);

      await tester.enterText(priceField(0, 1), '200');
      await enter(tester);
      expect(groupField(1), findsOneWidget);
      expect(focused(tester, groupField(1)), isTrue);

      // Enter with no category: no more of them, on to the note.
      await enter(tester);
      expect(focused(tester, find.widgetWithText(TextField, 'optional')), isTrue);
    });

    testWidgets('Enter on a start two names share waits for more',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      // Gas and Groceries both start with G: Enter takes neither.
      await pickGroup(tester, 0, 'G');
      expect(find.widgetWithText(TextField, 'Gas'), findsNothing);
      expect(find.widgetWithText(TextField, 'Groceries'), findsNothing);

      // Prices with no category are said, and not filed.
      await tester.enterText(countField(0), '1');
      await tester.pumpAndSettle();
      await tester.enterText(priceField(0, 0), '500');
      await settle(tester);
      expect(find.textContaining('Choose a category'), findsWidgets);
      expect(fake.previews, isEmpty, reason: 'nothing is filed on a guess');
      final save = tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, 'Save expense'),
      );
      expect(save.onPressed, isNull);
    });

    testWidgets('more taken than the subtotal holds is said, not filed',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await chooseMain(tester, 'Groceries');
      await enterSubtotal(tester, '500');
      await enterGroup(tester, 0, 'Hou', ['899']);

      expect(find.textContaining('more than the receipt'), findsWidgets);
      expect(
        fake.previews.where((d) => d.rows.any((r) => r.categoryId == 3)),
        isEmpty,
        reason: 'the household item is never sent',
      );
      final save = tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, 'Save expense'),
      );
      expect(save.onPressed, isNull);
    });

    testWidgets('the totals show each category and the whole receipt',
        (tester) async {
      final fake = Fake(
        previewResult: (_) => preview(
          rows: [row(1, 'Groceries', 4341, 130), row(3, 'Household', 899, 67)],
          subtotal: 5240,
          tax: 197,
          total: 5437,
        ),
      );
      await pump(tester, fake);
      await enterAmount(tester, '100');

      expect(find.text('Totals'), findsOneWidget);
      expect(find.text(r'$54.37'), findsOneWidget);
      expect(find.text(r'$52.40 + $1.97 tax'), findsOneWidget);
    });

    testWidgets('the main category list puts this store first, then overall',
        (tester) async {
      final fake = Fake()
        ..usage = (merchant) => [
              // Household is this store's habit; Gas the household's.
              CategoryUsageDto(categoryId: 3, atMerchant: 4, overall: 4),
              CategoryUsageDto(categoryId: 2, atMerchant: 0, overall: 9),
            ];
      await pump(tester, fake);
      final field = find.descendant(
        of: mainField,
        matching: find.byType(TextField),
      );
      await tester.tap(field);
      await tester.pumpAndSettle();

      double top(String name) => tester.getTopLeft(find.text(name).last).dy;
      expect(top('Household'), lessThan(top('Gas')));
      expect(top('Gas'), lessThan(top('Groceries')));
    });

    testWidgets('every amount lines up on the right', (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await tester.enterText(subtotalField, '5240');
      await enterGroup(tester, 0, 'Hou', ['899', '250']);

      final right = tester.getTopRight(subtotalField).dx;
      expect(tester.getTopRight(priceField(0, 1)).dx, right);
      // And the digits inside each box sit at its right edge too.
      final box = tester.widget<TextField>(
        find.descendant(of: priceField(0, 0), matching: find.byType(TextField)),
      );
      expect(box.textAlign, TextAlign.right);
    });

    testWidgets('Shift+Enter in an item goes straight to the note',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await enterGroup(tester, 0, 'Hou', ['899', '', '']);
      await tester.tap(priceField(0, 0));
      await tester.pumpAndSettle();

      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pumpAndSettle();

      expect(
        focused(tester, find.widgetWithText(TextField, 'optional')),
        isTrue,
      );
      // Past the empty boxes, and no new category opened on the way.
      expect(groupField(1), findsNothing);
    });

    testWidgets('items run down one column, the first level with the count',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await enterGroup(tester, 0, 'Hou', ['899', '250', '-100']);

      final count = tester.getRect(countField(0));
      final first = tester.getRect(priceField(0, 0));
      final second = tester.getRect(priceField(0, 1));
      final third = tester.getRect(priceField(0, 2));

      expect(first.top, count.top);
      expect(first.left, greaterThan(count.right));
      // One under another, on one right edge.
      expect(second.top, greaterThan(first.bottom));
      expect(third.top, greaterThan(second.bottom));
      expect(second.right, first.right);
      expect(third.right, first.right);
    });

    testWidgets('Gas is never split: no other categories to ask about',
        (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      // Something typed below first, then the main category set to Gas.
      await enterGroup(tester, 0, 'Hou', ['899']);
      await chooseMain(tester, 'Gas');
      await enterSubtotal(tester, '4000');

      expect(find.text('Other categories'), findsNothing);
      expect(groupField(0), findsNothing);
      // The whole receipt is fuel; what was typed below is not filed.
      expect(sent(fake), {2: 4000});

      // Enter from the main category goes straight on to the note.
      final main = find.descendant(of: mainField, matching: find.byType(TextField));
      await tester.tap(main);
      await tester.pumpAndSettle();
      await enter(tester);
      expect(focused(tester, find.widgetWithText(TextField, 'optional')), isTrue);
    });

    testWidgets('a car payment and tithing are never split either', (tester) async {
      final fake = Fake();
      await pump(tester, fake);
      await chooseMain(tester, 'Car Payment');
      await enterSubtotal(tester, '45000');

      expect(find.text('Other categories'), findsNothing);
      expect(sent(fake), {4: 45000});

      // Nor is tithing.
      await chooseMain(tester, 'Tithing');
      expect(find.text('Other categories'), findsNothing);
      expect(sent(fake), {5: 45000});

      // And the section comes back for a category that can be split.
      await chooseMain(tester, 'Groceries');
      expect(find.text('Other categories'), findsOneWidget);
    });
  });

  group('editing a saved expense', () {
    ExpenseDto saved({int tax = 120}) => ExpenseDto(
          id: 42,
          txnDate: '2026-11-14',
          merchantName: "Macey's",
          locationName: 'Provo',
          subtotal: 3000,
          tax: tax,
          total: 3000 + tax,
          notes: 'birthday',
          splits: [
            // The smaller first, to show the larger is the main one anyway.
            ExpenseSplitDto(
                categoryId: 3, subtotal: 1000, tax: tax ~/ 2, amount: 1000 + tax ~/ 2),
            ExpenseSplitDto(
                categoryId: 1, subtotal: 2000, tax: tax ~/ 2, amount: 2000 + tax ~/ 2),
          ],
        );

    /// The form pushed as its own route, as the Expenses list opens it, so
    /// that what it pops with can be seen.
    Future<List<bool?>> pumpEditing(
        WidgetTester tester, Fake fake, ExpenseDto expense) async {
      tester.view.physicalSize = const Size(900, 1600);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final popped = <bool?>[];
      await tester.pumpWidget(MaterialApp(
        home: Builder(
          builder: (context) => TextButton(
            onPressed: () async => popped.add(await Navigator.of(context).push<bool>(
              MaterialPageRoute(
                builder: (_) => Scaffold(
                  body: EntryScreen(core: fake.api, editing: expense),
                ),
              ),
            )),
            child: const Text('open'),
          ),
        ),
      ));
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
      await settle(tester);
      return popped;
    }

    testWidgets('opens filled in, the largest category as the main one',
        (tester) async {
      await pumpEditing(tester, Fake(), saved());

      expect(find.widgetWithText(TextField, "Macey's"), findsOneWidget);
      expect(find.widgetWithText(TextField, 'Provo'), findsOneWidget);
      expect(find.widgetWithText(TextField, 'birthday'), findsOneWidget);
      expect(
        tester.widget<TextField>(find.descendant(
                of: subtotalField, matching: find.byType(TextField)).first)
            .controller!
            .text,
        '30.00',
      );
      expect(
        tester.widget<TextField>(find.descendant(
                of: mainField, matching: find.byType(TextField)).first)
            .controller!
            .text,
        'Groceries',
      );
      expect(
        tester.widget<TextField>(groupField(0)).controller!.text,
        'Household',
      );
      expect(
        tester.widget<TextField>(find.descendant(
                of: priceField(0, 0), matching: find.byType(TextField)).first)
            .controller!
            .text,
        '10.00',
      );
      expect(find.widgetWithText(FilledButton, 'Save changes'), findsOneWidget);
    });

    testWidgets('saving replaces that expense and closes the form',
        (tester) async {
      final fake = Fake()
        ..previewResult = (draft) => preview(
              rows: [row(1, 'Groceries', 2000, 60), row(3, 'Household', 1000, 75)],
              subtotal: 3000,
              tax: 135,
              total: 3135,
            );
      final popped = await pumpEditing(tester, fake, saved());

      await tester.tap(find.widgetWithText(FilledButton, 'Save changes'));
      await tester.pumpAndSettle();
      // One way out of the check: there is no next expense to start.
      expect(find.text('Save & New'), findsNothing);
      expect(find.text('Save & Home'), findsNothing);
      await tester.tap(find.descendant(
        of: find.byType(AlertDialog),
        matching: find.widgetWithText(FilledButton, 'Save changes'),
      ));
      await tester.pumpAndSettle();

      final draft = fake.saves.single;
      expect(draft.id, 42);
      expect(draft.txnDate, '2026-11-14');
      expect(draft.merchant, "Macey's");
      expect(draft.notes, 'birthday');
      expect(
        {for (final r in draft.rows) r.categoryId: r.subtotal.value},
        {1: 2000, 3: 1000},
      );
      expect(popped, [true]);
      expect(find.byType(EntryScreen), findsNothing);
    });

    testWidgets('one that recorded no tax opens as a bank figure',
        (tester) async {
      final fake = Fake();
      await pumpEditing(tester, fake, saved(tax: 0));

      // Tax included: nothing is added on top of what was charged.
      final rows = fake.previews.last.rows;
      expect(rows, isNotEmpty);
      expect(rows.every((r) => r.tax?.value == 0), isTrue);
    });
  });
}


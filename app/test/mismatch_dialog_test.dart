import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/sync/mismatch_dialog.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

SyncMismatch differs(int id, String store, int cents,
        {String date = '2026-09-04'}) =>
    SyncMismatch(
      device: 'web-5f2a91c0-aaaa',
      expense: TxnSummary(
        id: id,
        txnDate: date,
        merchantName: store,
        total: fromCore(cents),
        taxIsEstimated: false,
        needsReview: false,
        categories: const ['Groceries'],
      ),
    );

/// The core's side: what differs, and what was decided about it.
class Core {
  Core(this.waiting);

  List<SyncMismatch> waiting;
  final kept = <int>[];
  final deleted = <int>[];

  MismatchPrompt get prompt => MismatchPrompt(
        load: () async => [...waiting],
        keep: (id) async {
          kept.add(id);
          waiting = waiting.where((m) => m.expense.id != id).toList();
        },
        delete: (id) async {
          deleted.add(id);
          waiting = waiting.where((m) => m.expense.id != id).toList();
        },
      );
}

/// A screen with a button that runs [prompt], and what each run returned.
Future<List<int?>> pumpChecker(
  WidgetTester tester,
  MismatchPrompt prompt, {
  bool asked = true,
}) async {
  tester.view.physicalSize = const Size(900, 1000);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  final results = <int?>[];
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      body: Builder(
        builder: (context) => TextButton(
          onPressed: () async =>
              results.add(await prompt.check(context, asked: asked)),
          child: const Text('check'),
        ),
      ),
    ),
  ));
  return results;
}

Future<void> check(WidgetTester tester) async {
  await tester.tap(find.text('check'));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('nothing differing asks nothing', (tester) async {
    final core = Core([]);
    final results = await pumpChecker(tester, core.prompt);
    await check(tester);

    expect(find.byType(SyncMismatchDialog), findsNothing);
    expect(results, [0]);
  });

  testWidgets('says which expenses, on which device, and asks about each',
      (tester) async {
    final core = Core([
      differs(1, "Macey's", 2400),
      differs(2, 'Chevron', 1600, date: '2026-09-12'),
    ]);
    await pumpChecker(tester, core.prompt);
    await check(tester);

    expect(find.text('Your devices do not match'), findsOneWidget);
    expect(find.textContaining('These 2 expenses'), findsOneWidget);
    expect(find.textContaining('web-5f2a'), findsOneWidget);
    expect(find.text("Macey's"), findsOneWidget);
    expect(find.text(r'$24.00'), findsOneWidget);
    expect(find.text('2026-09-12 · Groceries'), findsOneWidget);
    expect(find.text('Keep'), findsNWidgets(2));
    expect(find.text('Delete'), findsNWidgets(2));
  });

  testWidgets('keeping one and deleting the other settles it, and it closes',
      (tester) async {
    final core = Core([differs(1, "Macey's", 2400), differs(2, 'Chevron', 1600)]);
    final results = await pumpChecker(tester, core.prompt);
    await check(tester);

    await tester.tap(find.descendant(
      of: find.byKey(const ValueKey('mismatch-1')),
      matching: find.text('Keep'),
    ));
    await tester.pumpAndSettle();
    expect(find.text("Macey's"), findsNothing, reason: 'decided, so gone');
    await tester.tap(find.descendant(
      of: find.byKey(const ValueKey('mismatch-2')),
      matching: find.text('Delete'),
    ));
    await tester.pumpAndSettle();

    expect(core.kept, [1]);
    expect(core.deleted, [2]);
    expect(find.byType(SyncMismatchDialog), findsNothing);
    expect(results, [0], reason: 'nothing differs any more');
  });

  testWidgets('delete all deletes every one', (tester) async {
    final core = Core([differs(1, 'A', 100), differs(2, 'B', 200)]);
    await pumpChecker(tester, core.prompt);
    await check(tester);
    await tester.tap(find.text('Delete all'));
    await tester.pumpAndSettle();

    expect(core.deleted, [1, 2]);
    expect(find.byType(SyncMismatchDialog), findsNothing);
  });

  testWidgets('put off, it is not asked again after a background sync',
      (tester) async {
    final core = Core([differs(1, "Macey's", 2400)]);
    final prompt = core.prompt;
    final results = await pumpChecker(tester, prompt, asked: false);
    await check(tester);
    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();
    expect(results, [1], reason: 'still differs');

    await check(tester);
    expect(find.byType(SyncMismatchDialog), findsNothing);
    expect(results, [1, 1]);

    // Something new differs: that is worth asking about.
    core.waiting = [...core.waiting, differs(2, 'Chevron', 1600)];
    await check(tester);
    expect(find.byType(SyncMismatchDialog), findsOneWidget);
  });

  testWidgets('pressing Sync now asks even about what was put off',
      (tester) async {
    final core = Core([differs(1, "Macey's", 2400)]);
    final prompt = core.prompt;
    await pumpChecker(tester, prompt);
    await check(tester);
    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();

    await check(tester);
    expect(find.byType(SyncMismatchDialog), findsOneWidget);
  });

  testWidgets('fits on a phone', (tester) async {
    final core = Core([
      for (int i = 1; i <= 8; i++) differs(i, 'Store number $i', i * 1000),
    ]);
    final results = await pumpChecker(tester, core.prompt);
    tester.view.physicalSize = const Size(360, 740);
    await tester.pumpAndSettle();
    await check(tester);
    expect(tester.takeException(), isNull);
    expect(results, isEmpty);
  });
}

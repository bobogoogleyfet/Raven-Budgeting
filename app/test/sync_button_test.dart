import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/sync/mismatch_dialog.dart';
import 'package:app/src/sync/sync_button.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'relay_fakes.dart';

Future<void> pumpButton(
  WidgetTester tester,
  RelayBench bench, {
  MismatchPrompt? prompt,
}) async {
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        appBar: AppBar(
          actions: [SyncButton(relay: bench.sync, prompt: prompt)],
        ),
      ),
    ),
  );
}

void main() {
  testWidgets('sync now syncs, and says so', (tester) async {
    final bench = RelayBench();
    await tester.runAsync(() async {
      await bench.sync.load();
      await Future<void>.delayed(const Duration(milliseconds: 100));
    });
    await pumpButton(tester, bench);
    bench.relay.log.clear();

    await tester.tap(find.byKey(const ValueKey('sync-now')));
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 200)),
    );
    await tester.pump();

    expect(
      bench.relay.log.any((l) => l.startsWith('LIST')),
      isTrue,
      reason: 'it pulled',
    );
    expect(find.text('Synced.'), findsOneWidget);
    await tester.runAsync(bench.sync.dispose);
  });

  testWidgets('with sync not set up there is no button', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await tester.runAsync(bench.sync.load);
    await pumpButton(tester, bench);

    expect(find.byKey(const ValueKey('sync-now')), findsNothing);
    await tester.runAsync(bench.sync.dispose);
  });

  testWidgets('a sync that leaves the devices different is not called synced',
      (tester) async {
    final bench = RelayBench();
    await tester.runAsync(() async {
      await bench.sync.load();
      await Future<void>.delayed(const Duration(milliseconds: 100));
    });
    final waiting = [
      SyncMismatch(
        device: 'web-5f2a91c0',
        expense: TxnSummary(
          id: 9,
          txnDate: '2026-09-04',
          merchantName: "Macey's",
          total: fromCore(4000),
          taxIsEstimated: false,
          needsReview: false,
          categories: const ['Groceries'],
        ),
      ),
    ];
    await pumpButton(
      tester,
      bench,
      prompt: MismatchPrompt(
        load: () async => waiting,
        keep: (_) async {},
        delete: (_) async {},
      ),
    );

    await tester.tap(find.byKey(const ValueKey('sync-now')));
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 200)),
    );
    await tester.pumpAndSettle();
    expect(find.byType(SyncMismatchDialog), findsOneWidget);

    await tester.tap(find.text('Later'));
    await tester.pumpAndSettle();
    expect(find.text('Synced.'), findsNothing);
    expect(
      find.text('Not synced: 1 expense differs between your devices.'),
      findsOneWidget,
    );
    await tester.runAsync(bench.sync.dispose);
  });
}

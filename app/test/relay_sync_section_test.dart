// The online sync section: what somebody sees when they start, join, or get
// the phrase wrong.
import 'dart:typed_data';

import 'package:app/src/screens/settings/relay_sync_section.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'relay_fakes.dart';

Future<void> show(WidgetTester tester, RelayBench bench) async {
  await bench.sync.load();
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: SingleChildScrollView(
          child: RelaySyncSection(relay: bench.sync, browser: false),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// Stop the service's timers before the test ends, which a widget test
/// insists on.
Future<void> finish(WidgetTester tester, RelayBench bench) async {
  await bench.sync.dispose();
  await tester.pumpWidget(const SizedBox());
}

void main() {
  testWidgets('starting online shows the phrase, large and copyable', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);

    await tester.tap(find.byKey(const Key('relay-start')));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('relay-key')), 'sesame');
    await tester.tap(find.byKey(const Key('relay-start-confirm')));
    await tester.pumpAndSettle();

    expect(find.byKey(const Key('relay-phrase-card')), findsOneWidget);
    expect(find.text('generated-one-two-three-four-five'), findsOneWidget);
    expect(find.textContaining('password for your books'), findsOneWidget);
    expect(find.byTooltip('Copy the phrase'), findsOneWidget);
    expect(bench.relay.log, contains('PUT invite'));

    await tester.tap(find.byKey(const Key('relay-phrase-done')));
    await tester.pumpAndSettle();
    expect(find.text('generated-one-two-three-four-five'), findsNothing,
        reason: 'shown once, then put away');
    expect(find.byKey(const Key('relay-show-phrase')), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a typed Wi-Fi phrase is said to be replaced before starting',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: 'our secret', peers: []);
    await show(tester, bench);
    await tester.tap(find.byKey(const Key('relay-start')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('relay-replaces-phrase')), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a phrase that is not one the app made is said to be so',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tester.tap(find.byKey(const Key('relay-join')));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('relay-phrase')), 'my family motto');
    await tester.tap(find.byKey(const Key('relay-join-confirm')));
    await tester.pumpAndSettle();

    expect(find.textContaining('not a phrase this app made'), findsOneWidget);
    final note = tester.widget<Text>(find.byKey(const Key('relay-note')));
    expect(note.data, isNot(contains('motto')),
        reason: 'what was typed is not repeated back');
    expect(bench.relay.log, isEmpty);
    await finish(tester, bench);
  });

  testWidgets('no invite under the phrase says it may be mistyped', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tester.tap(find.byKey(const Key('relay-join')));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('relay-phrase')), phrase);
    await tester.tap(find.byKey(const Key('relay-join-confirm')));
    await tester.pumpAndSettle();

    expect(find.textContaining('may be mistyped'), findsOneWidget);
    expect(find.textContaining('expired after 7 days'), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a device that cannot join is told why before typing anything',
      (tester) async {
    final bench = RelayBench(
      enabled: false,
      refusal: 'this device already has 3 expense(s) of its own',
    );
    await show(tester, bench);
    await tester.tap(find.byKey(const Key('relay-join')));
    await tester.pumpAndSettle();

    expect(find.textContaining('already has 3 expense(s)'), findsOneWidget);
    expect(find.byKey(const Key('relay-phrase')), findsNothing);
    await finish(tester, bench);
  });

  testWidgets('joining with the right phrase turns sync on', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    bench.relay.invite = Uint8List.fromList([7]);
    await show(tester, bench);
    await tester.tap(find.byKey(const Key('relay-join')));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('relay-phrase')), phrase.toUpperCase());
    await tester.tap(find.byKey(const Key('relay-join-confirm')));
    await tester.pumpAndSettle();

    expect(find.textContaining('Joined'), findsOneWidget);
    expect(find.byKey(const Key('relay-status')), findsOneWidget);
    expect(find.byKey(const Key('relay-off')), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a build with no relay says online sync is not set up',
      (tester) async {
    final bench = RelayBench(enabled: false, url: '');
    await show(tester, bench);
    expect(find.byKey(const Key('relay-not-configured')), findsOneWidget);
    expect(find.byKey(const Key('relay-start')), findsNothing);
    await finish(tester, bench);
  });

  testWidgets('the devices are listed with when each was last heard from',
      (tester) async {
    const quiet = '3f2a7c1e-aaaa-4bbb-8ccc-000000000001';
    final bench = RelayBench(peers: [quiet, 'phone-0001']);
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 3));
    bench.sentAt['phone-0001'] = DateTime.now().subtract(const Duration(hours: 2));
    await show(tester, bench);

    expect(find.text('This device is ‘laptop-0’.'), findsOneWidget);
    expect(find.text('Device ‘3f2a7c1e’'), findsOneWidget);
    expect(find.text('Not heard from yet · nothing sent yet'), findsOneWidget);
    expect(find.text('Device ‘phone-00’'), findsOneWidget);
    expect(
      find.text('Last heard from 3 minutes ago · last sent to 2 hours ago'),
      findsOneWidget,
    );
    expect(find.byKey(const Key('relay-forget-$quiet')), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a device whose inbox is full is named, and can be forgotten '
      'after saying what that does', (tester) async {
    const stale = '3f2a7c1e-aaaa-4bbb-8ccc-000000000001';
    final bench = RelayBench(peers: [stale, 'phone-0001'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor[stale] = 429;
    await show(tester, bench);
    await tester.runAsync(() => bench.sync.syncNow());
    await tester.pumpAndSettle();

    final problem = tester.widget<Text>(find.byKey(const Key('relay-problem')));
    expect(problem.data, contains('‘3f2a7c1e’ has as many bundles waiting'));
    expect(problem.data, contains('forget it'));
    expect(
      find.descendant(
        of: find.byKey(const Key('relay-device-$stale')),
        matching: find.byIcon(Icons.sync_problem),
      ),
      findsOneWidget,
    );

    // Cancelling forgets nothing.
    await tester.tap(find.byKey(const Key('relay-forget-$stale')));
    await tester.pumpAndSettle();
    expect(find.text('Forget device ‘3f2a7c1e’?'), findsOneWidget);
    expect(find.textContaining('Nothing on that device is deleted'), findsOneWidget);
    expect(find.textContaining('with the phrase it can join again'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(bench.core, isNot(contains('forget $stale')));

    await tester.tap(find.byKey(const Key('relay-forget-$stale')));
    await tester.pumpAndSettle();
    bench.relay.log.clear();
    await tester.tap(find.byKey(const Key('relay-forget-confirm')));
    await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 100)));
    await tester.pumpAndSettle();

    expect(bench.core, contains('forget $stale'));
    expect(find.byKey(const Key('relay-device-$stale')), findsNothing);
    expect(find.byKey(const Key('relay-device-phone-0001')), findsOneWidget);
    expect(find.byKey(const Key('relay-problem')), findsNothing);
    expect(find.text('Forgot the device ‘3f2a7c1e’.'), findsOneWidget);
    expect(bench.relay.log, contains('LIST laptop-0001'), reason: 'it synced');
    await finish(tester, bench);
  });

  testWidgets('with no other device yet, the list says how to add one',
      (tester) async {
    final bench = RelayBench(peers: []);
    await show(tester, bench);
    expect(find.byKey(const Key('relay-no-devices')), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('the phrase is shown again only behind a tap', (tester) async {
    final bench = RelayBench();
    await show(tester, bench);
    expect(find.text(phrase), findsNothing);
    await tester.tap(find.byKey(const Key('relay-show-phrase')));
    await tester.pumpAndSettle();
    expect(find.text(phrase), findsOneWidget);
    await finish(tester, bench);
  });
}

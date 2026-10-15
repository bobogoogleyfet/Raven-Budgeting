// Settings → Sync: what somebody sees when they set it up, join, or run into
// trouble — and that none of it is in words they would have to look up.
import 'dart:typed_data';

import 'package:app/src/screens/settings/sync_section.dart';
import 'package:app/src/screens/settings/sync_wording.dart';
import 'package:app/src/sync/relay_sync.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'relay_fakes.dart';

Future<void> show(WidgetTester tester, RelayBench bench, {bool browser = false}) async {
  await tester.runAsync(() async {
    await bench.sync.load();
    await Future<void>.delayed(const Duration(milliseconds: 100));
  });
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: SingleChildScrollView(
          child: SyncSection(relay: bench.sync, browser: browser),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
}

/// Let the service's real work finish, then draw what it published.
Future<void> settle(WidgetTester tester) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 100)),
  );
  await tester.pumpAndSettle();
}

Future<void> tap(WidgetTester tester, Key key) async {
  await tester.tap(find.byKey(key));
  await settle(tester);
}

/// Stop the service's timers before the test ends, which a widget test
/// insists on.
Future<void> finish(WidgetTester tester, RelayBench bench) async {
  await tester.pumpWidget(const SizedBox());
  await tester.runAsync(bench.sync.dispose);
}

/// Words nobody setting up sync on their phone should have to know.
const List<String> jargon = [
  'relay', 'phrase', 'bundle', 'mailbox', 'peer', 'claim key', 'claim_key',
  'token', 'device id', 'invite', 'upload', 'server url', 'url', 'http',
  'online', 'wi-fi', 'paccsync', 'ciphertext', 'credential',
];

/// Every piece of text on screen — Text, field labels, helpers, errors,
/// hints, tooltips — checked for [jargon], status codes and hex ids.
void expectPlainWords(WidgetTester tester, String state) {
  final said = <String>[
    for (final text in tester.widgetList<Text>(find.byType(Text)))
      text.data ?? text.textSpan?.toPlainText() ?? '',
    for (final text in tester.widgetList<RichText>(find.byType(RichText)))
      text.text.toPlainText(),
    for (final field in tester.widgetList<TextField>(find.byType(TextField))) ...[
      field.decoration?.labelText ?? '',
      field.decoration?.helperText ?? '',
      field.decoration?.hintText ?? '',
      field.decoration?.errorText ?? '',
    ],
    for (final tip in tester.widgetList<Tooltip>(find.byType(Tooltip)))
      tip.message ?? '',
  ];
  expect(said.join().trim(), isNotEmpty, reason: state);
  for (final line in said) {
    final lower = line.toLowerCase();
    for (final word in jargon) {
      expect(lower.contains(word), isFalse,
          reason: '“$line” in $state says “$word”');
    }
    expect(RegExp(r'\b[1-5]\d\d\b').hasMatch(line), isFalse,
        reason: '“$line” in $state has a status code');
    expect(RegExp(r'[0-9a-f]{8}').hasMatch(lower), isFalse,
        reason: '“$line” in $state has an id');
    expect(RegExp(r'[a-z]+-[a-z]+-[a-z]+').hasMatch(lower), isFalse,
        reason: '“$line” in $state has a dashed code');
  }
}

void main() {
  testWidgets('off: two buttons and one line', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    expect(find.text('Sync'), findsOneWidget);
    expect(find.text(syncSummary), findsOneWidget);
    expect(find.text('Set up sync'), findsOneWidget);
    expect(find.text('Join with a sync code'), findsOneWidget);
    expect(find.byKey(const Key('sync-browser-note')), findsNothing);
    expectPlainWords(tester, 'off');
    await finish(tester, bench);
  });

  testWidgets('in a browser, the warning is one sentence', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench, browser: true);
    expect(find.text(syncBrowserNote), findsOneWidget);
    expectPlainWords(tester, 'off in a browser');
    await finish(tester, bench);
  });

  testWidgets('setting up asks for the server password, then shows the code '
      'large, copyable, and only until Done', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tap(tester, const Key('sync-set-up'));
    expect(find.text('Server password'), findsOneWidget);
    expect(find.text(syncPasswordHelper), findsOneWidget);
    expectPlainWords(tester, 'the password step');

    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await tap(tester, const Key('sync-set-up-confirm'));

    expect(bench.relay.claimKeySeen, 'sesame');
    expect(find.text('Your sync code'), findsOneWidget);
    for (final word in ['generated', 'one', 'two', 'three', 'four', 'five']) {
      expect(find.text(word), findsOneWidget);
    }
    expect(find.text(syncCodeHelp), findsOneWidget);
    expect(find.byKey(const Key('sync-copy')), findsOneWidget);
    expectPlainWords(tester, 'the sync code');

    await tap(tester, const Key('sync-code-done'));
    expect(find.text('generated'), findsNothing, reason: 'put away once done');
    expect(find.byKey(const Key('sync-status')), findsOneWidget);
    expect(bench.written.where((w) => w.contains('sesame')), isEmpty,
        reason: 'the password is never kept');
    expect(bench.vault!.value, isNot(contains('sesame')));
    await finish(tester, bench);
  });

  testWidgets('the password is never kept: a new code asks for it, the same '
      'code tries without',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tap(tester, const Key('sync-set-up'));
    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await tap(tester, const Key('sync-set-up-confirm'));
    await tap(tester, const Key('sync-code-done'));
    await tap(tester, const Key('sync-off'));
    await tap(tester, const Key('sync-off-confirm'));

    // Off again, with the same code: tried without asking; the server knows it.
    bench.relay.claimKeySeen = 'stale';
    await tap(tester, const Key('sync-set-up'));
    expect(find.byKey(const Key('sync-password')), findsNothing);
    expect(bench.relay.claimKeySeen, isNull);
    await finish(tester, bench);
  });

  testWidgets('a wrong server password is said plainly', (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    bench.relay.putInviteStatus = 403;
    await show(tester, bench);
    await tap(tester, const Key('sync-set-up'));
    await tester.enterText(find.byKey(const Key('sync-password')), 'wrong');
    await tap(tester, const Key('sync-set-up-confirm'));
    expect(find.text(syncWrongPassword), findsOneWidget);
    expect(bench.sync.state.value.enabled, isFalse);
    expectPlainWords(tester, 'a wrong password');
    await finish(tester, bench);
  });

  testWidgets('a device that synced before sets up again without the password',
      (tester) async {
    final bench = RelayBench(enabled: false);
    await show(tester, bench);
    await tap(tester, const Key('sync-set-up'));
    expect(find.byKey(const Key('sync-password')), findsNothing);
    expect(find.text('Your sync code'), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a device that synced before is asked for the password when the '
      'server has forgotten its sync', (tester) async {
    final bench = RelayBench(enabled: false);
    bench.relay.putInviteStatus = 401;
    await show(tester, bench);
    await tap(tester, const Key('sync-set-up'));
    expect(find.text(syncSetUpAgain), findsOneWidget);
    expect(find.byKey(const Key('sync-password')), findsOneWidget);
    expectPlainWords(tester, 'set up again');

    bench.relay.putInviteStatus = null;
    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await tap(tester, const Key('sync-set-up-confirm'));
    expect(bench.relay.claimKeySeen, 'sesame');
    expect(find.text('abacus'), findsOneWidget, reason: 'the same code');
    expect(bench.written.where((w) => w.contains('sesame')), isEmpty);
    await finish(tester, bench);
  });

  testWidgets('adding a device after the server forgot the sync asks for the '
      'password, then carries on', (tester) async {
    final bench = RelayBench();
    await show(tester, bench);
    bench.relay.putInviteStatus = 401;
    await tap(tester, const Key('sync-add-device'));
    expect(find.text(syncSetUpAgain), findsOneWidget);
    expect(find.text('Add another device'), findsOneWidget);
    expectPlainWords(tester, 'add a device, set up again');

    // A wrong one is said under the box, and the box stays.
    bench.relay.putInviteStatus = 403;
    await tester.enterText(find.byKey(const Key('sync-password')), 'wrong');
    await tap(tester, const Key('sync-set-up-confirm'));
    expect(find.text(syncWrongPassword), findsOneWidget);

    bench.relay.putInviteStatus = null;
    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await tap(tester, const Key('sync-set-up-confirm'));
    expect(bench.relay.claimKeySeen, 'sesame');
    expect(find.text(syncAddDeviceHelp), findsOneWidget);
    expect(bench.written.where((w) => w.contains('sesame')), isEmpty);
    expect(bench.vault!.value, phrase);

    // And the next device needs no password again.
    await tap(tester, const Key('sync-add-done'));
    await tap(tester, const Key('sync-add-device'));
    expect(bench.relay.claimKeySeen, isNull);
    expect(find.text(syncAddDeviceHelp), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('joining takes six words, spaced or dashed, any capitals',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    bench.relay.invite = Uint8List.fromList([7]);
    await show(tester, bench);
    await tap(tester, const Key('sync-join'));
    expect(find.text(syncJoinHelp), findsOneWidget);
    expectPlainWords(tester, 'the join step');

    await tester.enterText(
      find.byKey(const Key('sync-code-field')),
      '  Abacus BANJO cactus-dingo eagle Falcon ',
    );
    await tap(tester, const Key('sync-join-confirm'));
    expect(bench.core, contains('join'));
    expect(bench.vault!.value, phrase);
    expect(bench.storedPhrase, isEmpty);
    expect(find.byKey(const Key('sync-status')), findsOneWidget);
    expect(find.textContaining('Joined'), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('no budget under the words says to check them, and the 7 days',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tap(tester, const Key('sync-join'));
    await tester.enterText(find.byKey(const Key('sync-code-field')), phrase);
    await tap(tester, const Key('sync-join-confirm'));
    expect(find.text(syncNoBudgetFound), findsOneWidget);
    expectPlainWords(tester, 'nothing found');
    await finish(tester, bench);
  });

  testWidgets('words that are not a sync code are not repeated back',
      (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await show(tester, bench);
    await tap(tester, const Key('sync-join'));
    await tester.enterText(find.byKey(const Key('sync-code-field')), 'my family motto');
    await tap(tester, const Key('sync-join-confirm'));
    final field = tester.widget<TextField>(find.byKey(const Key('sync-code-field')));
    expect(field.decoration!.errorText, syncNotACode);
    expect(bench.relay.log, isEmpty);
    await finish(tester, bench);
  });

  testWidgets('a device with its own budget is told why it cannot join, '
      'and what to do, before typing anything', (tester) async {
    final bench = RelayBench(
      enabled: false,
      refusal: 'this device already has 3 expense(s) and 0 budget line(s) of '
          'its own; joining replaces everything here',
    );
    await show(tester, bench);
    await tap(tester, const Key('sync-join'));
    expect(find.byKey(const Key('sync-code-field')), findsNothing);
    final error = find.byKey(const Key('sync-error'));
    expect(
      find.descendant(of: error, matching: find.textContaining('own budget')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: error, matching: find.textContaining('Set up sync')),
      findsOneWidget,
    );
    expectPlainWords(tester, 'join refused');
    await finish(tester, bench);
  });

  testWidgets('on: up to date, with the devices by plain names in a fixed '
      'order', (tester) async {
    final bench = RelayBench(peers: ['tablet-0001', 'phone-0001']);
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 3));
    bench.receivedAt['tablet-0001'] =
        DateTime.now().subtract(const Duration(days: 3));
    await show(tester, bench);

    expect(find.textContaining('Up to date · synced'), findsOneWidget);
    expect(find.text('Your devices'), findsOneWidget);
    expect(find.text('This device'), findsOneWidget);
    expect(
      find.descendant(
        of: find.byKey(const Key('sync-device-phone-0001')),
        matching: find.text('Other device 1'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: find.byKey(const Key('sync-device-tablet-0001')),
        matching: find.text('Last synced 3 days ago'),
      ),
      findsOneWidget,
    );
    expect(find.text('Add another device'), findsOneWidget);
    expect(find.text('Turn off sync'), findsOneWidget);
    expectPlainWords(tester, 'on');
    await finish(tester, bench);
  });

  testWidgets('with no other device the list is hidden', (tester) async {
    final bench = RelayBench(peers: []);
    await show(tester, bench);
    expect(find.text('Your devices'), findsNothing);
    await finish(tester, bench);
  });

  testWidgets('adding a device offers the code again, behind a tap',
      (tester) async {
    final bench = RelayBench();
    await show(tester, bench);
    bench.relay.log.clear();
    await tap(tester, const Key('sync-add-device'));
    expect(bench.relay.log, contains('PUT invite'));
    expect(find.text(syncAddDeviceHelp), findsOneWidget);
    expect(find.text('abacus'), findsNothing);
    expectPlainWords(tester, 'add a device');

    await tap(tester, const Key('sync-show-code'));
    expect(find.text('abacus'), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('turning off asks first, saying nothing is deleted',
      (tester) async {
    final bench = RelayBench();
    await show(tester, bench);
    await tap(tester, const Key('sync-off'));
    expect(find.text(syncTurnOffWarning), findsOneWidget);
    expectPlainWords(tester, 'turn off');
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(bench.sync.state.value.enabled, isTrue);

    await tap(tester, const Key('sync-off'));
    await tap(tester, const Key('sync-off-confirm'));
    expect(bench.sync.state.value.enabled, isFalse);
    expect(find.text('Set up sync'), findsOneWidget);
    await finish(tester, bench);
  });

  testWidgets('a device that stopped syncing is named, and can be removed '
      'after saying what that does', (tester) async {
    const stale = 'tablet-0001';
    final bench = RelayBench(peers: [stale, 'phone-0001'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor[stale] = 429;
    await show(tester, bench);

    expect(
      find.text('‘Other device 2’ hasn’t synced in a long time. You can '
          'remove it below.'),
      findsOneWidget,
    );
    expectPlainWords(tester, 'a device problem');

    await tap(tester, const Key('sync-device-menu-$stale'));
    await tester.tap(find.text('Remove'));
    await settle(tester);
    expect(find.text('Remove Other device 2?'), findsOneWidget);
    expect(find.text(syncRemoveWarning), findsOneWidget);
    expectPlainWords(tester, 'remove');
    await tester.tap(find.text('Cancel'));
    await settle(tester);
    expect(bench.core, isNot(contains('forget $stale')));

    await tap(tester, const Key('sync-device-menu-$stale'));
    await tester.tap(find.text('Remove'));
    await settle(tester);
    await tap(tester, const Key('sync-remove-confirm'));
    await settle(tester);
    expect(bench.core, contains('forget $stale'));
    expect(find.byKey(const Key('sync-device-$stale')), findsNothing);
    expect(find.textContaining('hasn’t synced in a long time'), findsNothing);
    await finish(tester, bench);
  });

  testWidgets('a server that cannot be reached says it will keep trying',
      (tester) async {
    final bench = RelayBench();
    bench.relay.inboxStatus = 503;
    await show(tester, bench);
    expect(find.text(syncCantReach), findsOneWidget);
    expectPlainWords(tester, 'unreachable');
    await finish(tester, bench);
  });

  testWidgets('a refused device says to join again, with Try again',
      (tester) async {
    final bench = RelayBench();
    bench.relay.watchError = const RelayException('refused', status: 401);
    await show(tester, bench);
    expect(find.textContaining('needs to join again'), findsOneWidget);
    expect(find.byKey(const Key('sync-retry')), findsOneWidget);
    expectPlainWords(tester, 'refused');
    await finish(tester, bench);
  });

  testWidgets('a build with no server says sync is not available',
      (tester) async {
    final bench = RelayBench(enabled: false, url: '');
    await show(tester, bench);
    expect(find.text(syncUnavailable), findsOneWidget);
    expect(find.text('Set up sync'), findsNothing);
    expectPlainWords(tester, 'unavailable');
    await finish(tester, bench);
  });

  test('every kind of trouble has plain words', () {
    const state = RelaySyncState();
    for (final trouble in SyncTrouble.values) {
      for (final browser in [true, false]) {
        final words = troubleWords(trouble, state, browser: browser);
        final lower = words.toLowerCase();
        for (final word in jargon) {
          expect(lower.contains(word), isFalse, reason: '$trouble: $words');
        }
        expect('.'.allMatches(words).length, lessThanOrEqualTo(2),
            reason: 'at most two short sentences: $words');
      }
    }
  });
}

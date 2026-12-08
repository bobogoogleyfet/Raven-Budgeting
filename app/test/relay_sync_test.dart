// The relay service against a relay that lives in memory and a core that is
// not Rust: what it sends, in what order, and when it gives up.
import 'dart:async';
import 'dart:math';

import 'package:app/src/sync/redraw.dart';
import 'package:app/src/sync/relay_sync.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

import 'relay_fakes.dart';

/// Let every queued run, socket and timer of a few milliseconds finish.
Future<void> settle() async {
  for (var i = 0; i < 5; i++) {
    await pumpEventQueue();
    await Future<void>.delayed(const Duration(milliseconds: 30));
  }
}

void main() {
  test('a peer with nothing new is not sent an empty bundle', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();

    expect(bench.core, contains('exportIfChanged phone-0001'));
    expect(bench.relay.log.where((l) => l.startsWith('POST')), isEmpty);
    expect(bench.core, isNot(contains('mark phone-0001')));
    await bench.sync.dispose();
  });

  test('a change is posted, then marked delivered, in that order', () async {
    final bench = RelayBench()..changed = Uint8List.fromList([5]);
    await bench.sync.load();
    await settle();

    expect(bench.relay.log, contains('POST phone-0001'));
    final exported = bench.core.indexOf('exportIfChanged phone-0001');
    final marked = bench.core.indexOf('mark phone-0001');
    expect(exported, lessThan(marked));
    await bench.sync.dispose();
  });

  test('a peer never delivered to is sent a bundle anyway, until one gets '
      'through', () async {
    // The introduction. It is usually empty, and it is the only way the
    // device that invited learns this one exists, so a lost one is retried.
    // The core's timed export writes it; nothing else is asked.
    final bench = RelayBench(owed: ['phone-0001'])
      ..relay.failPosts = 1;
    await bench.sync.load();
    await settle();

    expect(bench.relay.log, contains('POST phone-0001'));
    expect(bench.core, isNot(contains('mark phone-0001')),
        reason: 'the relay refused it, so it was not delivered');
    expect(bench.sync.state.value.problem, isNotNull);

    bench.core.clear();
    bench.relay.log.clear();
    await bench.sync.syncNow();
    expect(bench.relay.log, contains('POST phone-0001'));
    expect(bench.core, containsAllInOrder(['exportIfChanged phone-0001', 'mark phone-0001']));

    bench.relay.log.clear();
    await bench.sync.syncNow();
    expect(bench.relay.log.where((l) => l.startsWith('POST')), isEmpty,
        reason: 'delivered once, it is an ordinary peer from now on');
    expect(bench.sync.state.value.problem, isNull);
    await bench.sync.dispose();
  });

  test('an acknowledgement with nothing else in it goes at most once a day',
      () async {
    // A device that never edits still has to say what it has received, or a
    // bundle lost on the way to it would never be noticed.
    final bench = RelayBench();
    bench.ackOwed.add('phone-0001');
    bench.sentAt['phone-0001'] = bench.now.subtract(const Duration(days: 2));
    await bench.sync.load();
    await settle();
    expect(bench.relay.log.where((l) => l == 'POST phone-0001').length, 1);
    expect(bench.core, contains('mark phone-0001'));

    // More arrives from that peer within the day: owed again, but not yet.
    bench.ackOwed.add('phone-0001');
    bench.now = bench.now.add(const Duration(hours: 23));
    bench.relay.log.clear();
    await bench.sync.syncNow();
    expect(bench.relay.log.where((l) => l.startsWith('POST')), isEmpty);

    bench.now = bench.now.add(const Duration(hours: 1));
    await bench.sync.syncNow();
    expect(bench.relay.log.where((l) => l == 'POST phone-0001').length, 1);
    await bench.sync.dispose();
  });

  test('one device whose inbox is full does not hold up the others', () async {
    const stale = '3f2a7c1e-aaaa-4bbb-8ccc-000000000001';
    final bench = RelayBench(peers: [stale, 'phone-0001'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor[stale] = 429;
    await bench.sync.load();
    await settle();

    expect(bench.relay.log, containsAllInOrder(['POST $stale', 'POST phone-0001']));
    expect(bench.core, contains('mark phone-0001'));
    expect(bench.core, isNot(contains('mark $stale')),
        reason: 'refused, so not delivered, so sent again later');
    final state = bench.sync.state.value;
    expect(state.peerProblems.keys, [stale]);
    expect(state.peerProblems[stale], contains('‘3f2a7c1e’'));
    expect(state.peerProblems[stale], contains('may no longer be syncing'));
    expect(state.peerProblems[stale], contains('forget it'));
    expect(state.problem, state.peerProblems[stale]);
    expect(state.lastSyncAt, isNotNull,
        reason: 'the sync itself worked, for every other device');

    // It catches up, and the relay takes its bundles again.
    bench.relay.refuseFor.clear();
    await bench.sync.syncNow();
    expect(bench.core, contains('mark $stale'));
    expect(bench.sync.state.value.peerProblems, isEmpty);
    expect(bench.sync.state.value.problem, isNull);
    await bench.sync.dispose();
  });

  test('a relay that cannot be reached stops the push rather than trying '
      'every peer', () async {
    final bench = RelayBench(peers: ['phone-0001', 'phone-0002'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.failPosts = 1;
    bench.relay.failPostsWith = 404;
    await bench.sync.load();
    await settle();

    expect(bench.relay.log.where((l) => l.startsWith('POST')), ['POST phone-0001'],
        reason: 'the first answer was about the relay, not about that device');
    expect(bench.sync.state.value.peerProblems, isEmpty);
    expect(bench.sync.state.value.problem, contains('404'));
    await bench.sync.dispose();
  });

  test('forgetting a device drops it and what was said about it, and syncs',
      () async {
    const stale = '3f2a7c1e-aaaa-4bbb-8ccc-000000000001';
    final bench = RelayBench(peers: [stale, 'phone-0001'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor[stale] = 429;
    await bench.sync.load();
    await settle();
    expect(bench.sync.state.value.devices.map((d) => d.device), [stale, 'phone-0001']);
    expect(bench.sync.state.value.thisDevice, 'laptop-0001');
    expect(bench.sync.state.value.problem, isNotNull);

    bench.relay.log.clear();
    await bench.sync.forgetDevice(stale);
    await settle();

    expect(bench.core, contains('forget $stale'));
    final state = bench.sync.state.value;
    expect(state.devices.map((d) => d.device), ['phone-0001']);
    expect(state.peerProblems, isEmpty);
    expect(state.problem, isNull);
    expect(bench.relay.log, contains('LIST laptop-0001'), reason: 'it synced');
    expect(bench.relay.log, isNot(contains('POST $stale')));
    await bench.sync.dispose();
  });

  test('a pull fetches, imports and deletes each bundle, oldest first', () async {
    final bench = RelayBench();
    final first = bench.relay.add('laptop-0001', 'phone-0001', [1]);
    final second = bench.relay.add('laptop-0001', 'phone-0001', [2]);
    await bench.sync.load();
    await settle();

    final calls = bench.relay.log
        .where((l) => l.startsWith('GET 0') || l.startsWith('DELETE 0'))
        .toList();
    expect(calls, ['GET $first', 'DELETE $first', 'GET $second', 'DELETE $second']);
    expect(bench.core, containsAllInOrder(['import 1', 'import 2']));
    expect(bench.relay.inboxes['laptop-0001'], isEmpty);
    expect(bench.sync.state.value.lastApplied?.applied, 2);
    await bench.sync.dispose();
  });

  test('a bundle that will not open is left on the relay and reported', () async {
    final bench = RelayBench()..unreadable.add(2);
    bench.relay.add('laptop-0001', 'phone-0001', [1]);
    final bad = bench.relay.add('laptop-0001', 'phone-0001', [2]);
    bench.relay.add('laptop-0001', 'phone-0001', [3]);
    await bench.sync.load();
    await settle();

    expect(bench.relay.log, isNot(contains('DELETE $bad')));
    expect(bench.relay.inboxes['laptop-0001']!.map((b) => b.id), [bad]);
    expect(bench.core, contains('import 3'), reason: 'one bad bundle stops nothing');
    final state = bench.sync.state.value;
    expect(state.stuck, 1);
    expect(state.problem, contains('left there'));
    await bench.sync.dispose();
  });

  test('the watch socket ringing is a pull', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    expect(bench.sync.state.value.connected, isTrue);

    bench.relay.add('laptop-0001', 'phone-0001', [4]);
    bench.relay.watches.single.ring();
    await settle();
    expect(bench.core, contains('import 4'));
    await bench.sync.dispose();
  });

  test('a token the relay refuses stops everything, without retrying', () async {
    final bench = RelayBench();
    bench.relay.watchError = const RelayException('refused', status: 401);
    await bench.sync.load();
    await settle();

    final state = bench.sync.state.value;
    expect(state.halted, isTrue);
    expect(state.problem, isNotNull);
    expect(bench.relay.watchAttempts, 1);
    expect(bench.waits, isEmpty, reason: 'no reconnect was scheduled');

    bench.relay.log.clear();
    await bench.sync.syncNow();
    expect(bench.relay.log, isEmpty, reason: 'a halted service sends nothing');
    await bench.sync.dispose();
  });

  test('an open socket closed with 4401 halts too', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.relay.watches.single.hangUp(relayUnauthorized);
    await settle();

    expect(bench.sync.state.value.halted, isTrue);
    expect(bench.relay.watchAttempts, 1);
    await bench.sync.dispose();
  });

  test('a dropped socket is reopened, waiting longer each time', () async {
    final bench = RelayBench();
    bench.relay.watchError = const RelayException('unreachable');
    await bench.sync.load();
    await settle();
    await Future<void>.delayed(const Duration(milliseconds: 100));

    expect(bench.relay.watchAttempts, greaterThanOrEqualTo(3));
    expect(bench.waits.take(3).toList(), const [
      Duration(milliseconds: 10),
      Duration(milliseconds: 20),
      Duration(milliseconds: 30),
    ]);

    bench.relay.watchError = null;
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(bench.sync.state.value.connected, isTrue);
    final attempts = bench.waits.length;
    bench.relay.watches.last.hangUp();
    await settle();
    expect(bench.waits.length, attempts + 1);
    expect(bench.waits.last, const Duration(milliseconds: 10),
        reason: 'a socket that opened resets the count');
    await bench.sync.dispose();
  });

  test('a socket displaced by a newer one for this device waits before '
      'reconnecting, rather than displacing it back', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.relay.watches.single.hangUp(relayReplaced);
    await settle();
    expect(bench.waits.last, const Duration(milliseconds: 60),
        reason: 'as though it had already failed five times');
    await bench.sync.dispose();
  });

  test('the backoff doubles to a cap, with jitter below it', () {
    final random = Random(7);
    for (var attempt = 0; attempt < 30; attempt++) {
      final ceiling = min(300000, 2000 * pow(2, min(attempt, 20)).toInt());
      final wait = relayBackoff(attempt, random).inMilliseconds;
      expect(wait, inInclusiveRange(ceiling ~/ 2, ceiling));
    }
    expect(relayBackoff(40, Random(1)).inMinutes, lessThanOrEqualTo(5));
  });

  test('triggers that arrive during a run are one more run, not many', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.relay.log.clear();

    bench.relay.holdInbox = Completer<void>();
    final first = bench.sync.syncNow();
    await settle();
    for (var i = 0; i < 5; i++) {
      unawaited(bench.sync.syncNow());
      bench.sync.nudge();
    }
    bench.relay.holdInbox!.complete();
    bench.relay.holdInbox = null;
    await first;
    await settle();

    expect(bench.relay.log.where((l) => l.startsWith('LIST')).length, 2);
    await bench.sync.dispose();
  });

  test('a local change is pushed once the edits settle', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.core.clear();
    bench.changed = Uint8List.fromList([5]);

    bench.sync
      ..nudge()
      ..nudge()
      ..nudge();
    await settle();
    expect(bench.core.where((c) => c == 'exportIfChanged phone-0001').length, 1);
    expect(bench.relay.log, contains('POST phone-0001'));
    await bench.sync.dispose();
  });

  test('leaving the app pushes a waiting change at once', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.core.clear();
    bench.relay.log.clear();
    bench.changed = Uint8List.fromList([5]);

    bench.sync.nudge();
    // Not yet: the change is waiting for the edits to settle.
    await pumpEventQueue();
    expect(bench.relay.log, isNot(contains('POST phone-0001')));

    // The app is switched away from before the wait is over.
    bench.sync.flush();
    for (var i = 0; i < 20; i++) {
      await pumpEventQueue();
    }
    expect(bench.relay.log, contains('POST phone-0001'));

    // And the timer it replaced does not push the same thing again.
    await settle();
    expect(bench.core.where((c) => c == 'exportIfChanged phone-0001').length, 1);
    await bench.sync.dispose();
  });

  test('leaving with nothing waiting sends nothing', () async {
    final bench = RelayBench();
    await bench.sync.load();
    await settle();
    bench.core.clear();
    bench.relay.log.clear();

    bench.sync.flush();
    await settle();
    expect(bench.core, isNot(contains('exportIfChanged phone-0001')));
    await bench.sync.dispose();
  });

  test('starting online sends the claim key with the invite and keeps it '
      'nowhere', () async {
    for (final secure in [true, false]) {
      final bench = RelayBench(
        enabled: false,
        storedPhrase: '',
        peers: [],
        secure: secure,
      );
      await bench.sync.load();
      final shown = await bench.sync.start(claimKey: '  sesame  ');

      expect(shown, 'generated-one-two-three-four-five');
      expect(bench.relay.log, contains('PUT invite'));
      expect(bench.relay.claimKeySeen, 'sesame');
      expect(bench.enabled, isTrue);
      expect(bench.written.where((w) => w.contains('sesame')), isEmpty,
          reason: 'not in the database');
      expect(bench.vault?.value, isNot(contains('sesame')),
          reason: 'not in the secure storage');
      expect('${bench.sync.state.value}', isNot(contains('sesame')));

      // The next invite into the claimed mailbox goes without one.
      await bench.sync.invite();
      expect(bench.relay.claimKeySeen, isNull);
      await bench.sync.dispose();
    }
  });

  test('a key an older release kept in the database is removed on start-up',
      () async {
    final bench = RelayBench(enabled: false);
    await bench.sync.load();
    expect(bench.core.first, 'forget the old key');
    await bench.sync.dispose();
  });

  test('an invite the relay turns away because it forgot the mailbox claims '
      'it again with the key given then', () async {
    final bench = RelayBench(peers: []);
    await bench.sync.load();
    await settle();
    bench.relay.putInviteStatus = 401;
    await expectLater(
      bench.sync.invite(),
      throwsA(isA<RelayException>().having((e) => e.status, 'status', 401)),
    );

    bench.relay.putInviteStatus = null;
    await bench.sync.invite(claimKey: ' sesame ');
    expect(bench.relay.claimKeySeen, 'sesame');
    expect(bench.vault!.value, phrase, reason: 'the same code, claimed afresh');
    expect(bench.written.where((w) => w.contains('sesame')), isEmpty);
    await bench.sync.dispose();
  });

  test('starting again keeps a generated phrase, so joined devices are not '
      'stranded', () async {
    final bench = RelayBench(enabled: false);
    await bench.sync.load();
    expect(await bench.sync.start(), phrase);
    await bench.sync.dispose();
  });

  test('joining takes the invite, withdraws it and introduces itself', () async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    bench.relay.invite = Uint8List.fromList([7]);
    await bench.sync.load();

    final joined = await bench.sync.join('  Abacus Banjo cactus dingo EAGLE falcon ');
    expect(joined.applied.applied, 40);
    expect(
      bench.relay.log,
      containsAllInOrder(['GET invite', 'DELETE invite', 'POST tablet-0001']),
    );
    expect(
      bench.core,
      containsAllInOrder(['join', 'exportIfChanged tablet-0001', 'mark tablet-0001']),
    );
    expect(bench.vault!.value, phrase, reason: 'kept in its one spelling');
    expect(bench.storedPhrase, isEmpty, reason: 'and not in the database');
    expect(bench.relay.claimKeySeen, isNull, reason: 'a joiner never claims');
    await settle();
    await bench.sync.dispose();
  });

  test('joining is refused before anything is fetched when the core says so',
      () async {
    final bench = RelayBench(enabled: false, refusal: 'this device has work');
    await bench.sync.load();
    await expectLater(
      bench.sync.join(phrase),
      throwsA(isA<RelayJoinException>()
          .having((e) => e.kind, 'kind', RelayJoinProblem.refused)),
    );
    expect(bench.relay.log, isEmpty);
    await bench.sync.dispose();
  });

  test('no invite, or an unclaimed mailbox, reads as a possibly mistyped phrase',
      () async {
    for (final status in [null, 401]) {
      final bench = RelayBench(enabled: false, peers: []);
      bench.relay.getInviteStatus = status;
      await bench.sync.load();
      await expectLater(
        bench.sync.join(phrase),
        throwsA(isA<RelayJoinException>()
            .having((e) => e.kind, 'kind', RelayJoinProblem.noInvite)
            .having((e) => e.message, 'message', contains('mistyped'))),
      );
      await bench.sync.dispose();
    }
  });

  test('the phrase and token appear in nothing the service publishes', () async {
    final bench = RelayBench()
      ..unreadable.add(1)
      ..relay.failPosts = 1
      ..changed = Uint8List.fromList([5]);
    bench.relay.add('laptop-0001', 'phone-0001', [1]);
    await bench.sync.load();
    await settle();

    final state = bench.sync.state.value;
    final said = '${state.problem} ${state.address} $state';
    expect(said, isNot(contains('abacus')));
    expect(said, isNot(contains('feedface')));
    expect(bench.credentials.single.toString(), isNot(contains('feedface')));
    await bench.sync.dispose();
  });

  test('a phrase replaced by a typed one stops the relay and says why', () async {
    final bench = RelayBench(storedPhrase: 'our secret');
    await bench.sync.load();
    await settle();
    expect(bench.sync.state.value.problem, contains('not one this app generated'));
    expect(bench.relay.log.where((l) => !l.startsWith('WATCH')), isEmpty);
    await bench.sync.dispose();
  });

  group('where the phrase is kept', () {
    test('one an older release kept in the database is copied to the secure '
        'storage, read back, and only then taken out of the database', () async {
      final bench = RelayBench();
      await bench.sync.load();
      await settle();

      expect(bench.vault!.value, phrase);
      expect(bench.storedPhrase, isEmpty);
      expect(bench.vault!.log.take(2), ['write', 'read']);
      expect(bench.core, contains('phrase out of the database'));
      expect(bench.sync.state.value.secureStorageUnavailable, isFalse);
      expect(bench.sync.state.value.storedPhrase, StoredPhrase.generated);
      // And sync carries on with it.
      expect(bench.relay.log, contains('LIST laptop-0001'));
      expect(bench.sync.state.value.problem, isNull);
      await bench.sync.dispose();
    });

    test('a storage that cannot be written leaves it in the database, and '
        'sync works as before', () async {
      final bench = RelayBench();
      bench.vault!.failWrites = true;
      await bench.sync.load();
      await settle();

      expect(bench.storedPhrase, phrase, reason: 'nothing lost');
      expect(bench.core, isNot(contains('phrase out of the database')));
      expect(bench.sync.state.value.secureStorageUnavailable, isTrue);
      expect(bench.relay.log, contains('LIST laptop-0001'));
      expect(bench.sync.state.value.problem, isNull);
      expect(await bench.sync.revealPhrase(), phrase);
      await bench.sync.dispose();
    });

    test('a storage that gives back something else leaves it in the database',
        () async {
      final bench = RelayBench()..vault!.garbles = true;
      await bench.sync.load();
      await settle();

      expect(bench.storedPhrase, phrase, reason: 'nothing lost');
      expect(bench.core, isNot(contains('phrase out of the database')));
      expect(bench.sync.state.value.secureStorageUnavailable, isTrue);
      expect(await bench.sync.revealPhrase(), phrase);
      await bench.sync.dispose();
    });

    test('a storage that failed is tried again at the next start, not every '
        'sync', () async {
      final first = RelayBench()..vault!.failWrites = true;
      await first.sync.load();
      await first.sync.syncNow();
      await first.sync.syncNow();
      expect(first.vault!.log.where((c) => c == 'write'), hasLength(1));
      await first.sync.dispose();

      // The next start, with the keyring back.
      final next = RelayBench(storedPhrase: first.storedPhrase);
      await next.sync.load();
      await settle();
      expect(next.vault!.value, phrase);
      expect(next.storedPhrase, isEmpty);
      await next.sync.dispose();
    });

    test('one already in the secure storage is read from there, and the '
        'database is left alone', () async {
      final bench = RelayBench(storedPhrase: '', inVault: phrase);
      await bench.sync.load();
      await settle();

      expect(bench.sync.state.value.storedPhrase, StoredPhrase.generated);
      expect(bench.written, isEmpty);
      expect(bench.relay.log, contains('LIST laptop-0001'));
      // Asked once, not on every sync.
      await bench.sync.syncNow();
      expect(bench.vault!.log, ['read']);
      await bench.sync.dispose();
    });

    test('one in the database beside an older one in the storage is the newer, '
        'and replaces it', () async {
      final bench = RelayBench(inVault: 'older-older-older-older-older-older');
      await bench.sync.load();
      await settle();
      expect(bench.vault!.value, phrase);
      expect(bench.storedPhrase, isEmpty);
      await bench.sync.dispose();
    });

    test('a locked storage is not mistaken for no phrase', () async {
      final bench = RelayBench(storedPhrase: '', inVault: phrase)
        ..vault!.failReads = true;
      await bench.sync.load();
      await settle();

      final state = bench.sync.state.value;
      expect(state.trouble, SyncTrouble.other);
      expect(state.secureStorageUnavailable, isTrue);
      expect(bench.relay.log, isEmpty);
      expect(bench.written, isEmpty);
      expect('$state ${state.problem}', isNot(contains('abacus')));
      // A new phrase would strand the other devices: setting up again waits.
      await expectLater(bench.sync.start(), throwsA(isA<SecretStoreException>()));
      expect(bench.vault!.value, phrase);

      // Unlocked: carries on as it was.
      bench.vault!.failReads = false;
      await bench.sync.syncNow();
      expect(bench.relay.log, contains('LIST laptop-0001'));
      expect(bench.sync.state.value.problem, isNull);
      await bench.sync.dispose();
    });

    test('joining where the storage fails keeps the phrase in the database',
        () async {
      final bench = RelayBench(enabled: false, storedPhrase: '', peers: [])
        ..vault!.failWrites = true
        ..vault!.failReads = true;
      bench.relay.invite = Uint8List.fromList([7]);
      await bench.sync.load();
      await bench.sync.join(phrase);

      expect(bench.storedPhrase, phrase);
      expect(bench.sync.state.value.secureStorageUnavailable, isTrue);
      expect(bench.relay.log, contains('POST tablet-0001'));
      await bench.sync.dispose();
    });

    test('a computer with no keyring at all can still set up sync', () async {
      final bench = RelayBench(enabled: false, storedPhrase: '', peers: [])
        ..vault!.failWrites = true
        ..vault!.failReads = true;
      await bench.sync.load();
      final shown = await bench.sync.start(claimKey: 'sesame');

      expect(bench.storedPhrase, shown);
      expect(bench.enabled, isTrue);
      expect(bench.written.where((w) => w.contains('sesame')), isEmpty);
      await bench.sync.dispose();
    });

    test('in a browser it stays in the database', () async {
      final bench = RelayBench(
        enabled: false,
        storedPhrase: '',
        peers: [],
        secure: false,
      );
      bench.relay.invite = Uint8List.fromList([7]);
      await bench.sync.load();
      await bench.sync.join(phrase);
      expect(bench.storedPhrase, phrase);
      expect(bench.sync.state.value.secureStorageUnavailable, isFalse);
      await settle();
      expect(await bench.sync.revealPhrase(), phrase);
      await bench.sync.dispose();
    });
  });

  test('arrivals through the relay redraw screens, once each', () {
    final relay = ValueNotifier(const RelaySyncState());
    final redraws = SyncRedraws([relay]);
    addTearDown(() {
      redraws.dispose();
      relay.dispose();
    });
    final at = DateTime(2026, 10, 15, 9);
    relay.value = RelaySyncState(lastApplied: applied(taken: 2), lastAt: at);
    relay.value = relay.value.copyWith(connected: true);
    relay.value = relay.value.copyWith(
      lastApplied: applied(taken: 1),
      lastAt: at.add(const Duration(minutes: 1)),
    );
    expect(redraws.value, 2, reason: 'one per exchange, republishing not counted');
  });

  test('trouble is classified by kind, so a screen need not parse sentences',
      () async {
    final bench = RelayBench(peers: ['phone-0001', 'phone-0002'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor['phone-0002'] = 429;
    await bench.sync.load();
    await settle();
    var state = bench.sync.state.value;
    expect(state.trouble, SyncTrouble.deviceFull);
    expect(state.peerTroubles, {'phone-0002': SyncTrouble.deviceFull});

    bench.relay.refuseFor.clear();
    bench.relay.inboxStatus = 503;
    await bench.sync.syncNow();
    state = bench.sync.state.value;
    expect(state.trouble, SyncTrouble.serverTrouble);
    expect(state.peerTroubles, isEmpty);

    bench.relay.inboxStatus = null;
    await bench.sync.syncNow();
    expect(bench.sync.state.value.trouble, isNull);
    expect(bench.sync.state.value.problem, isNull);
    expect(bench.sync.state.value.syncing, isFalse);
    await bench.sync.dispose();

    expect(troubleOf(const RelayException('x', status: 403)),
        SyncTrouble.wrongPassword);
    expect(troubleOf(const RelayException('x', status: 401)),
        SyncTrouble.notAccepted);
    expect(troubleOf(const RelayException('x', status: 507)),
        SyncTrouble.serverFull);
    expect(troubleOf(const RelayException('x', status: 404)),
        SyncTrouble.wrongAddress);
    expect(troubleOf(TimeoutException('slow')), SyncTrouble.offline);
    expect(
      troubleOf(const RelayJoinException(
        RelayJoinProblem.failed,
        'x',
        cause: RelayException('x', status: 503),
      )),
      SyncTrouble.serverTrouble,
    );
  });

  test('a relay address is https, or http to this machine only', () {
    expect(relayAddress('https://relay.example.dev/'), isNotNull);
    expect(relayAddress('http://localhost:8787'), isNotNull);
    expect(relayAddress('http://127.4.5.6:8787'), isNotNull);
    expect(relayAddress('http://[::1]:8787'), isNotNull);
    String? why;
    expect(relayAddress('http://relay.example.dev', problem: (p) => why = p), isNull);
    expect(why, contains('https://'));
    expect(relayAddress('http://127.0.0.1.evil.dev'), isNull);
    expect(relayAddress('https://user@relay.example.dev'), isNull);
    expect(relayAddress('https://relay.example.dev?x=1'), isNull);
    expect(relayAddress('ftp://relay.example.dev'), isNull);
    expect(relayAddress('relay.example.dev'), isNull);
  });

  test('an inbox listing is read defensively', () {
    Uint8List body(String s) => Uint8List.fromList(s.codeUnits);
    final entries = parseInbox(
      body('[{"id":"0000000000000001","from":"a"},{"id":"../x","from":"b"},'
          '{"id":5,"from":"c"},"junk",{"id":"0000000000000002","from":"d"}]'),
      where: 'relay',
    );
    expect(entries.map((e) => e.id), ['0000000000000001', '0000000000000002']);
    expect(() => parseInbox(body('{"id":"1"}'), where: 'relay'),
        throwsA(isA<RelayException>()));
    expect(() => parseInbox(body('not json'), where: 'relay'),
        throwsA(isA<RelayException>()));
    expect(isRing('{"type":"inbox"}'), isTrue);
    expect(isRing('{"type":"other"}'), isFalse);
    expect(isRing('x' * 5000), isFalse);
  });
}

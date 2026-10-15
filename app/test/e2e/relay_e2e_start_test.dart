// End to end, against a real relay: the app starts online sync with the relay
// key, and the CLI joins it. See relay_e2e_join_test.dart for how to run it.
@TestOn('vm')
library;

import 'package:app/src/api.dart';
import 'package:app/src/sync/relay_sync.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter_test/flutter_test.dart';

import 'e2e_bench.dart';

void main() {
  final bench = E2eBench.fromEnvironment();

  test(
    'the app starts online sync, the CLI joins, and the app hears of it '
    'without being asked',
    () async {
      await bench.setUp();
      final cli = bench.cli;
      await bench.addReceipt('E2E Before Starting');

      final sync = RelaySync(defaultAddress: bench.relayText);
      localEdits.addListener(sync.nudge);
      addTearDown(() async {
        localEdits.removeListener(sync.nudge);
        await sync.dispose();
      });
      await sync.load();

      // A wrong relay key claims nothing, and says so.
      await expectLater(
        sync.start(claimKey: 'not the key'),
        throwsA(
          isA<RelayException>()
              .having((e) => e.status, 'status', 403)
              .having((e) => e.message, 'message', contains('relay key')),
        ),
      );
      expect(sync.state.value.enabled, isFalse);
      // The relay answers a refused claim before reading its body, and under
      // `wrangler dev` the next request to the relay then fails with a 500
      // ("Can't read from request stream after response has been sent").
      // 40d1b69 releases the body but has not stopped it there. A relay fix,
      // not an app one: a throwaway request takes that failure, so this test
      // stays about the app.
      await bench.poke();

      final phrase = await sync.start(claimKey: bench.claimKey);
      expect(await isRelayPhrase(phrase), isTrue);
      expect(sync.state.value.hasKey, isTrue);

      await cli.run(['sync', 'join', '--relay', bench.relayText], phrase: phrase);
      expect(await cli.run(['list', '--all']), contains('E2E Before Starting'));

      // The CLI's introduction rings the app's doorbell.
      final me = await thisDevice();
      final cliDevice = await cli.deviceId();
      expect(cliDevice, isNot(me));
      await eventually(
        'the app learns of the device that joined',
        () async => (await syncStatus()).peers.contains(cliDevice),
        within: const Duration(seconds: 15),
      );

      // A second invite reuses the claimed mailbox, with no key needed.
      await sync.invite();

      await cli.run(['quick-add', '5.00', '--merchant', 'E2E After Joining']);
      await cli.run(['sync', 'push', '--relay', bench.relayText], phrase: phrase);
      await eventually(
        'the app pulls the CLI’s receipt when rung',
        () async => (await bench.merchants()).contains('E2E After Joining'),
        within: const Duration(seconds: 15),
      );

      await bench.addReceipt('E2E Back Again');
      await eventually('the CLI sees the app’s receipt', () async {
        await cli.run(['sync', 'pull', '--relay', bench.relayText], phrase: phrase);
        return (await cli.run(['list', '--all'])).contains('E2E Back Again');
      });
      expect(sync.state.value.problem, isNull);
    },
    skip: bench.skip,
    timeout: const Timeout(Duration(minutes: 3)),
  );
}

// End to end, against a real relay: the app's own RelaySync, its real HTTP and
// WebSocket transport and the real core, with the CLI as the other device.
//
// Skipped unless pointed at everything it needs, because it needs a relay
// running and the Rust built:
//
//   (cd relay && echo CLAIM_KEY=some-test-key > .dev.vars && npx wrangler dev --port 8787)
//   cargo build -p accounting_bridge -p raven-cli
//   cd app && RAVEN_E2E_RELAY=http://localhost:8787 RAVEN_E2E_CLAIM_KEY=some-test-key \
//     RAVEN_E2E_BRIDGE=../target/debug/libaccounting_bridge.so \
//     RAVEN_E2E_CLI=../target/debug/raven flutter test --concurrency=1 test/e2e/
//
// Each file is its own process, so each has a database of its own: this one
// joins, the other starts.
@TestOn('vm')
library;

import 'dart:typed_data';

import 'package:app/src/api.dart';
import 'package:app/src/sync/relay_sync.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter_test/flutter_test.dart';

import 'e2e_bench.dart';

void main() {
  final bench = E2eBench.fromEnvironment();

  test(
    'CLI invites, the app joins by phrase, and from then on changes flow both '
    'ways on their own',
    () async {
      await bench.setUp();
      final cli = bench.cli;

      // The mailbox has to be claimed with the relay key first, which the CLI
      // does not do; this stands in for the owner's device having started
      // online sync. The CLI's invite then replaces this placeholder.
      final phrase = await newRelayPhrase();
      final credentials = await relayCredentials(phrase);
      final claim = HttpRelayTransport(bench.relay, credentials);
      await claim.putInvite(
        from: await cli.deviceId(),
        bytes: Uint8List.fromList([1, 2, 3]),
        claimKey: bench.claimKey,
      );
      claim.close();
      await cli.run(['sync', 'invite', '--relay', bench.relayText], phrase: phrase);

      final sync = RelaySync(defaultAddress: bench.relayText);
      localEdits.addListener(sync.nudge);
      addTearDown(() async {
        localEdits.removeListener(sync.nudge);
        await sync.dispose();
      });
      await sync.load();

      // Typed the way a person would retype it.
      final joined = await sync.join(phrase.toUpperCase().replaceAll('-', ' '));
      expect(joined.applied.applied, greaterThan(0));
      expect(sync.state.value.enabled, isTrue);

      // The introduction reached the CLI, which now knows this device.
      final pulled = await cli.run(['sync', 'pull', '--relay', bench.relayText], phrase: phrase);
      expect(pulled, contains('pulled 1 bundle'));
      final me = await thisDevice();
      expect(await cli.run(['sync', 'id']), contains(me));

      // A receipt entered here is pushed without being asked.
      await bench.addReceipt('E2E App Store');
      await eventually('the CLI sees the receipt entered in the app', () async {
        await cli.run(['sync', 'pull', '--relay', bench.relayText], phrase: phrase);
        return (await cli.run(['list', '--all'])).contains('E2E App Store');
      });

      // And one entered on the CLI arrives here because the relay rang.
      await eventually('the watch socket is open', () async => sync.state.value.connected);
      await cli.run(['quick-add', '12.34', '--merchant', 'E2E CLI Store']);
      await cli.run(['sync', 'push', '--relay', bench.relayText], phrase: phrase);
      await eventually(
        'the app pulls the CLI’s receipt when rung',
        () async => (await bench.merchants()).contains('E2E CLI Store'),
        within: const Duration(seconds: 15),
      );
      expect(sync.state.value.problem, isNull);
    },
    skip: bench.skip,
    timeout: const Timeout(Duration(minutes: 3)),
  );
}

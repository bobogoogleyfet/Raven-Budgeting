/// What the end-to-end relay tests share: the real core loaded from the built
/// library, a database in a temporary directory, and the CLI as the other
/// device with a database of its own.
library;

import 'dart:io';

import 'package:app/src/api.dart';
import 'package:app/src/money.dart';
import 'package:app/src/rust/api/db.dart';
import 'package:app/src/rust/frb_generated.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';

class E2eBench {
  E2eBench._({
    required this.relayText,
    required this.claimKey,
    required this.bridge,
    required this.cliPath,
  });

  factory E2eBench.fromEnvironment() {
    final env = Platform.environment;
    return E2eBench._(
      relayText: env['RAVEN_E2E_RELAY'] ?? '',
      claimKey: env['RAVEN_E2E_CLAIM_KEY'] ?? '',
      bridge: env['RAVEN_E2E_BRIDGE'] ?? '',
      cliPath: env['RAVEN_E2E_CLI'] ?? '',
    );
  }

  final String relayText;
  final String claimKey;
  final String bridge;
  final String cliPath;

  Uri get relay => relayAddress(relayText)!;

  /// Why the test cannot run here, or null when it can.
  String? get skip => relayText.isEmpty ||
          claimKey.isEmpty ||
          bridge.isEmpty ||
          cliPath.isEmpty
      ? 'needs RAVEN_E2E_RELAY, RAVEN_E2E_CLAIM_KEY, RAVEN_E2E_BRIDGE and '
          'RAVEN_E2E_CLI; see the comment at the top of the test'
      : null;

  late final Directory _dir;
  late final Cli cli;

  Future<void> setUp() async {
    _dir = Directory.systemTemp.createTempSync('raven_relay_e2e');
    await RustLib.init(externalLibrary: ExternalLibrary.open(bridge));
    await openDatabase(appDataDir: '${_dir.path}/app', demo: false);
    // The tax rate, as first run sets it; a receipt cannot be saved without.
    await setHomeLocation(
      name: 'Provo',
      areaCode: null,
      taxRatePpm: 72500,
      foodRatePpm: null,
      restaurantRatePpm: null,
    );
    cli = Cli(cliPath, '${_dir.path}/cli.db');
    await cli.run(['init']);
  }

  /// One request the relay may fail, with a body as the failing ones had.
  Future<void> poke() async {
    final client = HttpClient();
    try {
      final request = await client.putUrl(
        relay.replace(path: '/v1/00000000000000000000000000000000/invite'),
      );
      request.add(const [0]);
      await (await request.close()).drain<void>();
    } catch (_) {
      // Whatever it answers.
    } finally {
      client.close();
    }
  }

  /// A receipt entered through the same function the entry form uses.
  Future<void> addReceipt(String merchant) async {
    final groceries =
        (await listCategories()).firstWhere((c) => c.name == 'Groceries');
    await saveSubtotals(
      SubtotalDraft(
        txnDate: '2026-10-15',
        merchant: merchant,
        rows: [DraftRow(categoryId: groceries.id, subtotal: fromCore(1999))],
      ),
    );
  }

  /// The merchants on the expense list.
  Future<List<String?>> merchants() async => [
        for (final t in await listTransactions(const TxnQuery(limit: 100)))
          t.merchantName,
      ];
}

/// The CLI, as a second device with a database of its own.
class Cli {
  Cli(this.path, this.db);

  final String path;
  final String db;

  Future<String> run(List<String> args, {String? phrase}) async {
    final result = await Process.run(
      path,
      args,
      environment: {
        'RAVEN_DB': db,
        // In the environment, as the CLI asks, never on the command line.
        'RAVEN_SYNC_PHRASE': ?phrase,
      },
    );
    if (result.exitCode != 0) {
      throw StateError(
        'raven ${args.first} ${args.length > 1 ? args[1] : ''} failed: '
        '${result.stderr}',
      );
    }
    return '${result.stdout}';
  }

  Future<String> deviceId() async {
    final out = await run(['sync', 'id']);
    return RegExp(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}')
        .firstMatch(out)!
        .group(0)!;
  }
}

/// Wait for [check] to come true, asking every half second.
Future<void> eventually(
  String what,
  Future<bool> Function() check, {
  Duration within = const Duration(seconds: 20),
}) async {
  final deadline = DateTime.now().add(within);
  while (DateTime.now().isBefore(deadline)) {
    if (await check()) return;
    await Future<void>.delayed(const Duration(milliseconds: 500));
  }
  throw StateError('timed out waiting until $what');
}

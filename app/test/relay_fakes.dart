/// A relay that lives in memory, and a bridge that is not Rust, for tests
/// that must not touch the network or the core.
library;

import 'dart:async';
import 'dart:typed_data';

import 'package:app/src/api.dart';
import 'package:app/src/sync/relay_sync.dart';
import 'package:app/src/sync/relay_transport.dart';
import 'package:app/src/sync/secret_store.dart';

/// A phrase as the core would generate it, which must never turn up in
/// anything the service publishes or says.
const String phrase = 'abacus-banjo-cactus-dingo-eagle-falcon';

/// What a mailbox holds, and a record of every request, in order.
class FakeRelay implements RelayTransport {
  final Map<String, List<({String id, String from, Uint8List bytes})>> inboxes =
      {};
  Uint8List? invite;
  String? inviteFrom;
  String? claimKeySeen;
  int _seq = 0;

  /// Every request, as `METHOD what`.
  final List<String> log = <String>[];

  /// Failures to hand out, one per request of that kind, before succeeding.
  int failPosts = 0;
  int? failPostsWith;

  /// Devices whose posts the relay refuses, with the status it answers —
  /// 429 for an inbox that is full — until taken out of here.
  final Map<String, int> refuseFor = <String, int>{};
  int? inboxStatus;
  int? getInviteStatus;
  int? putInviteStatus;

  /// What opening the watch socket does: throws this, if set.
  Object? watchError;
  final List<FakeWatch> watches = <FakeWatch>[];
  int watchAttempts = 0;

  /// Held open until completed, to make a run slow.
  Completer<void>? holdInbox;

  bool closed = false;

  String add(String to, String from, List<int> bytes) {
    final id = (++_seq).toString().padLeft(16, '0');
    inboxes.putIfAbsent(to, () => []).add(
          (id: id, from: from, bytes: Uint8List.fromList(bytes)),
        );
    return id;
  }

  @override
  Future<void> postBundle({
    required String to,
    required String from,
    required Uint8List bytes,
  }) async {
    log.add('POST $to');
    final refused = refuseFor[to];
    if (refused != null) {
      throw RelayException(
        relayStatusMessage(refused, 'a bundle', 'relay'),
        status: refused,
      );
    }
    if (failPosts > 0) {
      failPosts--;
      throw RelayException(
        relayStatusMessage(failPostsWith ?? 503, 'a bundle', 'relay'),
        status: failPostsWith ?? 503,
      );
    }
    add(to, from, bytes);
  }

  @override
  Future<List<RelayEntry>> inbox(String device) async {
    log.add('LIST $device');
    if (holdInbox != null) await holdInbox!.future;
    if (inboxStatus != null) {
      throw RelayException(
        relayStatusMessage(inboxStatus!, 'the inbox', 'relay'),
        status: inboxStatus,
      );
    }
    return [
      for (final b in inboxes[device] ?? const []) RelayEntry(id: b.id, from: b.from),
    ];
  }

  @override
  Future<Uint8List?> fetch(String id) async {
    log.add('GET $id');
    for (final list in inboxes.values) {
      for (final b in list) {
        if (b.id == id) return b.bytes;
      }
    }
    return null;
  }

  @override
  Future<void> delete(String id) async {
    log.add('DELETE $id');
    for (final list in inboxes.values) {
      list.removeWhere((b) => b.id == id);
    }
  }

  @override
  Future<void> putInvite({
    required String from,
    required Uint8List bytes,
    String? claimKey,
  }) async {
    log.add('PUT invite');
    if (putInviteStatus != null) {
      throw RelayException(
        relayStatusMessage(putInviteStatus!, 'the invite', 'relay'),
        status: putInviteStatus,
      );
    }
    invite = bytes;
    inviteFrom = from;
    claimKeySeen = claimKey;
  }

  @override
  Future<Uint8List?> getInvite() async {
    log.add('GET invite');
    if (getInviteStatus != null) {
      throw RelayException(
        relayStatusMessage(getInviteStatus!, 'the invite', 'relay'),
        status: getInviteStatus,
      );
    }
    return invite;
  }

  @override
  Future<void> deleteInvite() async {
    log.add('DELETE invite');
    invite = null;
  }

  @override
  Future<RelayWatch> watch(String device) async {
    watchAttempts++;
    log.add('WATCH $device');
    if (watchError != null) throw watchError!;
    final watch = FakeWatch();
    watches.add(watch);
    return watch;
  }

  @override
  void close() => closed = true;
}

class FakeWatch implements RelayWatch {
  final StreamController<void> _rings = StreamController<void>();

  @override
  int? closeCode;

  bool closedByClient = false;

  @override
  Stream<void> get rings => _rings.stream;

  void ring() => _rings.add(null);

  void hangUp([int code = 1006]) {
    closeCode = code;
    unawaited(_rings.close());
  }

  @override
  void close() {
    closedByClient = true;
    if (!_rings.isClosed) unawaited(_rings.close());
  }
}

Applied applied({int taken = 0, List<String> deferred = const []}) => Applied(
      applied: taken,
      ignored: 0,
      conflicts: 0,
      deferred: deferred,
      unknownKinds: const [],
    );

/// The system's secure storage, in memory: it can be told to fail, and
/// remembers what it was asked.
class FakeSecretStore implements SecretStore {
  FakeSecretStore([this.value]);

  String? value;

  /// Throw on every read, every write, or every delete — a keyring that is
  /// missing or locked.
  bool failReads = false;
  bool failWrites = false;
  bool failDeletes = false;

  /// Hand back something other than what was written: storage that claims
  /// to have kept a value and has not.
  bool garbles = false;

  /// Every call, as `read`, `write` or `delete` — never the value.
  final List<String> log = <String>[];

  @override
  Future<String?> read() async {
    log.add('read');
    if (failReads) throw Exception('no keyring');
    return garbles && value != null ? '${value}x' : value;
  }

  @override
  Future<void> write(String value) async {
    log.add('write');
    if (failWrites) throw Exception('no keyring');
    this.value = value;
  }

  @override
  Future<void> delete() async {
    log.add('delete');
    if (failDeletes) throw Exception('no keyring');
    value = null;
  }
}

/// One service, a fake relay, and a fake core with a log of what it was
/// asked to do.
class RelayBench {
  RelayBench({
    this.enabled = true,
    this.storedPhrase = phrase,
    this.url = 'https://relay.example.dev',
    List<String>? peers,
    List<String>? owed,
    this.refusal,
    this.defaultAddress = '',
    bool secure = true,
    String? inVault,
  })  : peers = peers ?? <String>['phone-0001'],
        owed = owed ?? <String>[],
        vault = secure ? FakeSecretStore(inVault) : null;

  bool enabled;
  String storedPhrase;
  String url;
  List<String> peers;
  List<String> owed;
  String? refusal;
  final String defaultAddress;

  /// The phrase as the database holds it is [storedPhrase]; this is the
  /// system's secure storage, or null for a browser, which has none.
  final FakeSecretStore? vault;

  /// Every value written to the database, in order — the settings and the
  /// phrase alike — to check that nothing else ever is.
  final List<String> written = <String>[];

  /// What exportIfChanged hands back when there are changes: null is
  /// "nothing new".
  Uint8List? changed;

  /// The fake core's clock, for the once-a-day acknowledgement.
  DateTime now = DateTime(2026, 10, 1, 12);

  /// Peers that have sent changes this device has not yet acknowledged.
  final Set<String> ackOwed = <String>{};

  /// When each peer was last handed a bundle.
  final Map<String, DateTime> sentAt = <String, DateTime>{};

  /// When a bundle from each peer was last applied.
  final Map<String, DateTime> receivedAt = <String, DateTime>{};

  /// Bundles that will not open, by their first byte.
  final Set<int> unreadable = <int>{};

  final FakeRelay relay = FakeRelay();
  final List<String> core = <String>[];
  final List<Duration> waits = <Duration>[];

  /// Every set of credentials a transport was made with.
  final List<RelayCredentials> credentials = <RelayCredentials>[];

  late final RelaySync sync = RelaySync(
    loadSettings: () async =>
        RelaySettings(enabled: enabled, url: url, phrase: storedPhrase),
    saveSettings: ({required bool enabled, required String url}) async {
      core.add('save $enabled');
      written..add('$enabled')..add(url);
      this.enabled = enabled;
      this.url = url;
    },
    savePhrase: (p) async {
      core.add(p == null ? 'phrase out of the database' : 'phrase into the database');
      if (p != null) written.add(p);
      storedPhrase = p ?? '';
    },
    vault: vault,
    forgetOldKey: () async => core.add('forget the old key'),
    loadStatus: () async =>
        SyncStatus(thisDevice: 'laptop-0001', peers: peers, openConflicts: 0),
    credentialsFor: (p) async {
      if (p != phrase && !p.startsWith('generated')) {
        throw Exception('not canonical');
      }
      return const RelayCredentials(
        mailbox: '0123456789abcdef0123456789abcdef',
        token: 'feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface',
      );
    },
    // The core's rule (merge::export_if_due): changes; else the
    // introduction to a peer never delivered to; else an acknowledgement
    // owed, once nothing has gone to that peer for a day.
    exportIfChanged: ({String? peer, required String phrase}) async {
      core.add('exportIfChanged $peer');
      if (changed != null) return changed;
      if (owed.contains(peer)) return Uint8List.fromList([9, 9]);
      final last = sentAt[peer];
      if (ackOwed.contains(peer) &&
          (last == null || now.difference(last) >= const Duration(days: 1))) {
        return Uint8List.fromList([8, 8]);
      }
      return null;
    },
    exportWhole: ({required String phrase}) async {
      core.add('exportWhole');
      return Uint8List.fromList([7, 7, 7]);
    },
    markSent: ({String? peer, required String phrase, required Uint8List bytes}) async {
      core.add('mark $peer');
      owed.remove(peer);
      ackOwed.remove(peer);
      sentAt[peer!] = now;
    },
    merge: ({required Uint8List bytes, required String phrase}) async {
      core.add('import ${bytes.first}');
      if (unreadable.contains(bytes.first)) {
        throw Exception('the bundle could not be opened');
      }
      return applied(taken: 1);
    },
    adopt: ({required Uint8List bytes, required String phrase}) async {
      core.add('join');
      peers = <String>['tablet-0001'];
      owed = <String>['tablet-0001'];
      return applied(taken: 40);
    },
    loadRefusal: () async => refusal,
    newPhrase: () async => 'generated-one-two-three-four-five',
    normalise: (p) async {
      final words = p.trim().toLowerCase().split(RegExp(r'[\s-]+'));
      if (words.length != 6) throw Exception('not a relay phrase');
      return words.join('-');
    },
    loadDevices: () async => <PeerSummary>[
      for (final p in peers)
        PeerSummary(device: p, lastReceived: receivedAt[p], lastSent: sentAt[p]),
    ],
    forget: ({required String device}) async {
      core.add('forget $device');
      final known = peers.contains(device);
      peers = List<String>.of(peers)..remove(device);
      sentAt.remove(device);
      return known;
    },
    openTransport: (uri, c) {
      credentials.add(c);
      return relay;
    },
    defaultAddress: defaultAddress,
    settleFor: const Duration(milliseconds: 20),
    catchUpEvery: const Duration(minutes: 5),
    backoff: (attempt) {
      final wait = Duration(milliseconds: 10 * (attempt + 1));
      waits.add(wait);
      return wait;
    },
  );
}

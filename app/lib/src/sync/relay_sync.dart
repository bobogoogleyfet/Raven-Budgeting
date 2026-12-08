/// Keeping devices up to date through a relay, without anybody doing anything.
///
/// # What this is
///
/// The relay (`docs/relay.md`, and `relay/` for the server) is a mailbox per
/// sync group: one device posts a sealed bundle for another, and the other
/// fetches it when it next looks. This moves those bundles and nothing else:
/// the core seals, opens and merges, and has already encrypted everything
/// under the pairing phrase before this file sees it. The relay sees ciphertext, device ids, sizes and
/// when things happen, and nothing more.
///
/// Somebody types a phrase once — or presses one button on the device with
/// the books — and from then on it is automatic: on opening, on coming back
/// to the foreground, whenever the relay rings the watch socket, a couple of
/// seconds after a local change, and every five minutes as a backstop.
///
/// # What must never leave this file
///
/// The phrase, the token and the relay key. None of them is in
/// [RelaySyncState], which a widget holds and every debugging tool prints;
/// none is in a message; the token goes only where `relay_transport.dart`
/// puts it.
///
/// # Where they are kept
///
/// The relay key nowhere: it is asked for when a mailbox has to be claimed,
/// goes into that one request's header, and is dropped with the request.
///
/// The phrase in the system's secure storage on a phone or a computer
/// (`secret_store.dart`), which this file owns: it reads the phrase from
/// there and hands it to every call into the core that seals or opens a
/// bundle. In a browser, which has no such storage, and on a computer whose
/// storage cannot be used, the phrase is kept in the database instead, as it
/// always was. A phrase found in the database where the storage works — kept
/// there by an older release, or while the storage was failing — is copied
/// over, read back, and only then taken out of the database; until all three
/// have worked it stays where it was, so a phrase is never lost on the way.
library;

import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' show ClientException;

import '../api.dart';
import 'redraw.dart';
import 'relay_transport.dart';
import 'secret_store.dart';

/// The relay this build was made for: `--dart-define=RAVEN_RELAY=https://…`,
/// which `scripts/build-web.sh` passes from the environment. Empty for a build
/// made without one, which then has no online sync unless an address is set
/// in Settings.
const String builtInRelay = String.fromEnvironment('RAVEN_RELAY');

typedef RelaySettingsLoader = Future<RelaySettings> Function();
typedef RelaySettingsSaver = Future<void> Function({
  required bool enabled,
  required String url,
});
typedef RelayPhraseSaver = Future<void> Function(String? phrase);
typedef RelayStatusLoader = Future<SyncStatus> Function();
typedef RelayCredentialsLoader = Future<RelayCredentials> Function(String phrase);
typedef RelayMaybeExporter = Future<Uint8List?> Function({
  String? peer,
  required String phrase,
});
typedef RelayWholeExporter = Future<Uint8List> Function({required String phrase});
typedef RelayMarker = Future<void> Function({
  String? peer,
  required String phrase,
  required Uint8List bytes,
});
typedef RelayMerger = Future<Applied> Function({
  required Uint8List bytes,
  required String phrase,
});
typedef RelayRefusalLoader = Future<String?> Function();
typedef RelayPhraseMaker = Future<String> Function();
typedef RelayPhraseNormaliser = Future<String> Function(String phrase);
typedef RelayKeyForgetter = Future<void> Function();
typedef RelayDevicesLoader = Future<List<PeerSummary>> Function();
typedef RelayForgetter = Future<bool> Function({required String device});

/// A device as a person is shown it: the first eight characters of its uuid,
/// enough to tell a household's devices apart and to match one against the
/// list on another device.
String shortDevice(String device) =>
    device.length > 8 ? device.substring(0, 8) : device;

/// What kind of phrase is stored, without the phrase.
enum StoredPhrase {
  /// None yet.
  none,

  /// One somebody typed — for the CLI's file sync, or for Wi-Fi sync in an
  /// older release. Refused by the relay: on a relay the phrase alone opens the
  /// mailbox, so it has to be unguessable.
  typed,

  /// One this app generated.
  generated,
}

/// What kind of trouble sync is in, for a screen to say in its own words.
///
/// [RelaySyncState.problem] and the exceptions keep the technical sentence —
/// the status, what was being asked for — for tests, logs and parity with the
/// CLI. Somebody looking at Settings needs to know what happened and what to
/// do, and that is decided by the kind, never by parsing the sentence.
enum SyncTrouble {
  /// This build has no relay, and none has been set here.
  unavailable,

  /// The relay could not be reached at all: offline, or it timed out.
  offline,

  /// The relay answered, but failed or is slowing down (5xx, 429).
  serverTrouble,

  /// The relay's storage for this sync group is full (507).
  serverFull,

  /// The relay refused this device's token (401): the sync group was never
  /// claimed, or was claimed with another one.
  notAccepted,

  /// The relay key was wrong (403).
  wrongPassword,

  /// The address does not point at a relay (404, a redirect, a request it
  /// calls malformed).
  wrongAddress,

  /// Something arrived that would not open here.
  cannotOpen,

  /// The stored phrase is not one the relay can use; joining again fixes it.
  needsJoinAgain,

  /// Particular devices could not be sent to: see
  /// [RelaySyncState.peerTroubles].
  devices,

  /// A device the relay will not take more for: its inbox is full, which
  /// means it has not synced in a long time (429 on a post to it).
  deviceFull,

  /// Anything else.
  other,
}

/// The kind of trouble [error] is: a [RelayException] by its status, a
/// [RelayJoinException] by what it wraps, a network failure as
/// [SyncTrouble.offline].
SyncTrouble troubleOf(Object error) {
  if (error is RelayJoinException) {
    final cause = error.cause;
    return cause == null ? SyncTrouble.other : troubleOf(cause);
  }
  if (error is ClientException || error is TimeoutException) {
    return SyncTrouble.offline;
  }
  if (error is! RelayException) return SyncTrouble.other;
  if (error.message == _notConfigured) return SyncTrouble.unavailable;
  if (error.message == _phraseReplaced) return SyncTrouble.needsJoinAgain;
  return switch (error.status) {
    null => SyncTrouble.other,
    401 => SyncTrouble.notAccepted,
    403 => SyncTrouble.wrongPassword,
    507 => SyncTrouble.serverFull,
    429 => SyncTrouble.serverTrouble,
    >= 500 && < 600 => SyncTrouble.serverTrouble,
    400 || 404 => SyncTrouble.wrongAddress,
    >= 300 && < 400 => SyncTrouble.wrongAddress,
    _ => SyncTrouble.other,
  };
}

/// A sentence for whoever is debugging, and the kind of trouble it is.
@immutable
class _Problem {
  const _Problem(this.text, this.kind);

  _Problem.of(Object error) : this('$error', troubleOf(error));

  final String text;
  final SyncTrouble kind;
}

/// Everything a screen needs to say about relay sync. Never the phrase.
@immutable
class RelaySyncState implements SyncArrivals {
  const RelaySyncState({
    this.enabled = false,
    this.address = '',
    this.addressIsCustom = false,
    this.storedPhrase = StoredPhrase.none,
    this.secureStorageUnavailable = false,
    this.connected = false,
    this.lastSyncAt,
    this.lastApplied,
    this.lastAt,
    this.problem,
    this.trouble,
    this.syncing = false,
    this.stuck = 0,
    this.halted = false,
    this.thisDevice,
    this.devices = const <PeerSummary>[],
    this.peerProblems = const <String, String>{},
    this.peerTroubles = const <String, SyncTrouble>{},
  });

  /// The switch, which is not the same as working: see [problem].
  final bool enabled;

  /// The relay used: the one set here, else the one this build was made for.
  /// Empty when there is neither, and online sync cannot be started.
  final String address;

  /// Whether [address] was set on this device rather than built in.
  final bool addressIsCustom;

  final StoredPhrase storedPhrase;

  /// Whether this device has a secure store for the phrase that could not be
  /// used when it was last tried — Linux without a keyring running, most
  /// often — so the phrase is kept in the database instead, as in a browser.
  ///
  /// Sync works the same either way, and nothing is shown for it: there is
  /// nothing a person could do about it from here. Kept so a screen could
  /// say so one day.
  final bool secureStorageUnavailable;

  /// Whether the watch socket is open, so a change on another device shows
  /// up here in a second or two rather than at the next five-minute check.
  final bool connected;

  /// When a sync last ran to the end.
  final DateTime? lastSyncAt;

  /// What the last pull that brought anything in applied, kept whole so the
  /// screen can say what did not arrive as well as what did.
  @override
  final Applied? lastApplied;

  /// Stamped once per pull that applied something.
  @override
  final DateTime? lastAt;

  /// What is going wrong, in a sentence, or null. Technical: a screen says
  /// [trouble] in its own words instead.
  final String? problem;

  /// What kind of trouble [problem] is; set whenever it is.
  final SyncTrouble? trouble;

  /// Whether a sync is running right now.
  final bool syncing;

  /// Bundles waiting on the relay that would not open here, left there so
  /// nothing in them is lost.
  final int stuck;

  /// Stopped because the relay refused the token: retrying would not help, so
  /// it waits for somebody to look.
  final bool halted;

  /// This device's own name, so the list of the others can say which one it
  /// is not. Null until it has been read.
  final String? thisDevice;

  /// The devices this one syncs with, and when it last heard from and wrote
  /// to each.
  final List<PeerSummary> devices;

  /// Devices the relay would not take a bundle for on the last push, each
  /// with why, by device. One that has stopped syncing fills its inbox and is
  /// refused; the others are still sent to.
  final Map<String, String> peerProblems;

  /// The kind of each of [peerProblems], by device.
  final Map<String, SyncTrouble> peerTroubles;

  bool get configured => address.isNotEmpty;

  RelaySyncState copyWith({
    bool? enabled,
    String? address,
    bool? addressIsCustom,
    StoredPhrase? storedPhrase,
    bool? secureStorageUnavailable,
    bool? connected,
    DateTime? lastSyncAt,
    Applied? lastApplied,
    DateTime? lastAt,
    String? problem,
    SyncTrouble? trouble,
    bool clearProblem = false,
    bool? syncing,
    int? stuck,
    bool? halted,
    String? thisDevice,
    List<PeerSummary>? devices,
    Map<String, String>? peerProblems,
    Map<String, SyncTrouble>? peerTroubles,
  }) {
    return RelaySyncState(
      enabled: enabled ?? this.enabled,
      address: address ?? this.address,
      addressIsCustom: addressIsCustom ?? this.addressIsCustom,
      storedPhrase: storedPhrase ?? this.storedPhrase,
      secureStorageUnavailable:
          secureStorageUnavailable ?? this.secureStorageUnavailable,
      connected: connected ?? this.connected,
      lastSyncAt: lastSyncAt ?? this.lastSyncAt,
      lastApplied: lastApplied ?? this.lastApplied,
      lastAt: lastAt ?? this.lastAt,
      problem: clearProblem ? null : (problem ?? this.problem),
      trouble: clearProblem ? null : (trouble ?? this.trouble),
      syncing: syncing ?? this.syncing,
      stuck: stuck ?? this.stuck,
      halted: halted ?? this.halted,
      thisDevice: thisDevice ?? this.thisDevice,
      devices: devices ?? this.devices,
      peerProblems: peerProblems ?? this.peerProblems,
      peerTroubles: peerTroubles ?? this.peerTroubles,
    );
  }
}

/// Why a join by phrase did not happen.
enum RelayJoinProblem {
  /// This device has work of its own that joining would throw away.
  refused,

  /// What was typed is not a phrase this app could have made.
  invalidPhrase,

  /// Nothing is on offer under that phrase.
  noInvite,

  /// Anything else: the relay, the network, a file that would not open.
  failed,
}

/// The secure storage holding the phrase could not be read just now. Says
/// what the storage said, which never includes the phrase.
class SecretStoreException implements Exception {
  const SecretStoreException(this.message);

  final String message;

  @override
  String toString() => 'The sync code could not be read from this device’s '
      'secure storage: $message';
}

class RelayJoinException implements Exception {
  const RelayJoinException(this.kind, this.message, {this.cause});

  final RelayJoinProblem kind;
  final String message;

  /// What failed underneath, for [RelayJoinProblem.failed]: so a screen can
  /// tell an unreachable relay from a wrong address — see [troubleOf].
  final Object? cause;

  @override
  String toString() => message;
}

/// What a join did.
class RelayJoined {
  const RelayJoined({required this.applied, this.note});

  final Applied applied;

  /// Something worth saying that did not stop the join.
  final String? note;
}

/// The wait before reconnecting the watch socket after [attempt] failures:
/// doubling from two seconds to at most five minutes, then somewhere between
/// half and all of that, so a relay that comes back is not met by every
/// device at the same instant.
Duration relayBackoff(int attempt, Random random) {
  const first = 2000;
  const most = 5 * 60 * 1000;
  final ceiling = min(most, first * pow(2, min(attempt, 20)).toInt());
  return Duration(milliseconds: (ceiling * (0.5 + random.nextDouble() / 2)).round());
}

/// The service: when to sync, and what syncing is.
class RelaySync {
  RelaySync({
    this.loadSettings = relaySettings,
    this.saveSettings = saveRelaySettings,
    this.loadStatus = syncStatus,
    this.credentialsFor = relayCredentials,
    this.exportIfChanged = exportBundleIfChanged,
    this.exportWhole = exportForNewDevice,
    this.markSent = markDelivered,
    this.merge = importBundle,
    this.adopt = joinBundle,
    this.loadRefusal = joinRefusal,
    this.newPhrase = newRelayPhrase,
    this.normalise = normaliseRelayPhrase,
    this.savePhrase = saveRelayPhrase,
    this.vault = platformSecretStore,
    this.forgetOldKey = forgetRelayClaimKey,
    this.loadDevices = peerSummaries,
    this.forget = forgetPeer,
    RelayTransportFactory? openTransport,
    this.defaultAddress = builtInRelay,
    this.settleFor = const Duration(seconds: 2),
    this.catchUpEvery = const Duration(minutes: 5),
    Duration Function(int attempt)? backoff,
    Random? random,
  })  : openTransport = openTransport ?? HttpRelayTransport.new,
        _random = random ?? Random(),
        _backoffArg = backoff;

  /// Every call out of this object is injectable and defaults to the real
  /// thing: a test has no Rust behind it and no relay.
  final RelaySettingsLoader loadSettings;
  final RelaySettingsSaver saveSettings;
  final RelayStatusLoader loadStatus;
  final RelayCredentialsLoader credentialsFor;
  final RelayMaybeExporter exportIfChanged;
  final RelayWholeExporter exportWhole;
  final RelayMarker markSent;
  final RelayMerger merge;
  final RelayMerger adopt;
  final RelayRefusalLoader loadRefusal;
  final RelayPhraseMaker newPhrase;
  final RelayPhraseNormaliser normalise;

  /// Keeps the phrase in the database, or takes it out with null.
  final RelayPhraseSaver savePhrase;

  /// The system's secure storage, where the phrase is kept when there is
  /// one; null in a browser. See the top of this file.
  final SecretStore? vault;

  /// Removes the relay key an older release kept in the database.
  final RelayKeyForgetter forgetOldKey;
  final RelayDevicesLoader loadDevices;
  final RelayForgetter forget;
  final RelayTransportFactory openTransport;

  /// The relay used when none has been set on this device.
  final String defaultAddress;

  /// How long a burst of local edits settles into one push.
  final Duration settleFor;

  /// The backstop, for every trigger that can be missed.
  final Duration catchUpEvery;

  /// How long to wait before reopening the watch socket after a failure;
  /// [relayBackoff] unless a test says otherwise.
  late final Duration Function(int attempt) _backoff =
      _backoffArg ?? (attempt) => relayBackoff(attempt, _random);
  final Duration Function(int attempt)? _backoffArg;
  final Random _random;

  final ValueNotifier<RelaySyncState> _state =
      ValueNotifier<RelaySyncState>(const RelaySyncState());

  /// What to show, and what to rebuild on.
  ValueListenable<RelaySyncState> get state => _state;

  bool _disposed = false;

  /// Whether the timers and the socket should be running.
  bool _active = false;

  Timer? _catchUp;
  Timer? _settle;
  Timer? _reconnect;
  int _attempts = 0;
  RelayWatch? _watch;
  StreamSubscription<void>? _rings;
  bool _connecting = false;

  /// The credentials, kept per phrase: working them out is Argon2id, slow on
  /// purpose.
  String? _credentialsPhrase;
  RelayCredentials? _credentials;
  RelayTransport? _transport;
  Uri? _transportAddress;

  /// The phrase as last read or kept, so the secure storage is asked once
  /// rather than every few minutes — on Linux each ask is a trip over D-Bus,
  /// and a locked keyring asks the person. Null until known.
  String? _held;

  /// Whether moving a phrase found in the database has been tried yet.
  bool _moveTried = false;

  /// Everything that touches the database or the relay, one at a time.
  ///
  /// Two overlapping runs would interleave an export with
  /// an import, and post a bundle whose watermark had not caught up.
  Future<void> _turn = Future<void>.value();

  bool _pushWanted = false;
  bool _pullWanted = false;
  Future<void>? _draining;

  // ------------------------------------------------------------- the switch

  /// Read what this device has been told, and start if it has been told to.
  ///
  /// Also where what older releases kept in the database is tidied away, on
  /// the first start after an update: the relay key goes, and the phrase moves
  /// to the secure storage if there is one that works (see [_phraseOf]).
  Future<void> load() async {
    try {
      await forgetOldKey();
    } catch (_) {
      // Tried again on the next start; nothing here depends on it.
    }
    try {
      final settings = await loadSettings();
      await _publishSettings(settings);
      await _refreshDevices();
      if (settings.enabled) _start();
    } catch (error) {
      _publish(
        (s) => s.copyWith(problem: '$error', trouble: SyncTrouble.other),
      );
    }
  }

  /// Start syncing online from this device, the one with the books: offer
  /// everything here on the relay for another device to join from, and
  /// return the phrase that device will need.
  ///
  /// The phrase is the one already stored if it is one this app generated —
  /// starting again after turning off must not strand the devices that
  /// joined — and a new one otherwise.
  ///
  /// [claimKey] is the relay key, needed only when the mailbox is new — or
  /// was dropped by the relay after 180 days unused — and refused with a 401
  /// when it was needed and not given, so a screen knows to ask. It goes in
  /// this one request and is kept nowhere.
  Future<String> start({String? claimKey}) {
    return _exclusive(() async {
      final settings = await loadSettings();
      final address = _address(settings);
      if (address == null) throw RelayException(_notConfigured);
      String stored;
      try {
        stored = await _phraseOf(settings);
      } on SecretStoreException {
        // A storage that cannot be read may be hiding a phrase other devices
        // use, and a new one would strand them. With no other devices there
        // is nobody to strand — and this is how a computer with no keyring
        // at all starts.
        if ((await loadStatus()).peers.isNotEmpty) rethrow;
        stored = '';
      }
      final kept = await _kindOf(stored) == StoredPhrase.generated;
      final phrase = kept ? stored : await newPhrase();

      await _offer(address, phrase, claimKey);

      await _keep(phrase);
      await saveSettings(enabled: true, url: address.toString());
      await _publishSettings(await loadSettings());
      _start();
      return phrase;
    });
  }

  /// Join the sync group a phrase names, adopting what the device that
  /// started it offered.
  ///
  /// Asked of the core first whether this device may: joining throws away
  /// what is here, so a device with work of its own is told why not before
  /// anything is fetched.
  Future<RelayJoined> join(String typed) {
    return _exclusive(() async {
      final refusal = await loadRefusal();
      if (refusal != null) {
        throw RelayJoinException(RelayJoinProblem.refused, refusal);
      }
      String phrase;
      try {
        phrase = await normalise(typed);
      } catch (_) {
        // Not the core's words, which are about the API; and never the
        // phrase back.
        throw const RelayJoinException(
          RelayJoinProblem.invalidPhrase,
          'That is not a phrase this app made. It is six words, shown on the '
          'device that started online sync; capitals and spaces do not '
          'matter, but every word has to be there.',
        );
      }
      final settings = await loadSettings();
      final address = _address(settings);
      if (address == null) {
        throw const RelayJoinException(RelayJoinProblem.failed, _notConfigured);
      }

      Uint8List? invite;
      try {
        final transport = await _transportFor(address, phrase);
        invite = await transport.getInvite();
      } on RelayException catch (error) {
        // A phrase nobody has started sync with names an unclaimed mailbox,
        // which the relay answers 401 — to a joiner, the same as no invite.
        if (error.status != 401) {
          throw RelayJoinException(
            RelayJoinProblem.failed,
            error.message,
            cause: error,
          );
        }
      } catch (error) {
        // Most often unreachable, which [troubleOf] can tell from the cause.
        throw RelayJoinException(RelayJoinProblem.failed, '$error', cause: error);
      }
      if (invite == null) {
        throw const RelayJoinException(RelayJoinProblem.noInvite, _noInvite);
      }

      Applied applied;
      try {
        applied = await adopt(bytes: invite, phrase: phrase);
      } catch (error) {
        throw RelayJoinException(
          RelayJoinProblem.failed,
          'Could not join from the invite: $error',
          cause: error,
        );
      }

      String? note;
      final transport = _transport!;
      try {
        await transport.deleteInvite();
      } catch (_) {
        // Not worth failing the join over — the offer expires on its own in
        // a week — but worth saying: until then anybody with the phrase
        // could join from it.
        note = 'Joined, but the invite could not be withdrawn from the relay. '
            'It expires on its own within a week.';
      }

      // Kept before the introduction, so a failed introduction is retried
      // by the ordinary push rather than lost.
      await _keep(phrase);
      await saveSettings(enabled: true, url: address.toString());
      await _publishSettings(await loadSettings());

      // The introduction: this device's first bundle back, sent though it
      // is usually empty. It is the only way the device that invited learns
      // this one exists. The core writes it for a peer never yet delivered
      // to, and keeps writing it until one has gone, so [_push] sends it.
      String? missed;
      try {
        missed = (await _push(phrase, transport)).values.firstOrNull;
      } catch (error) {
        missed = '$error';
      }
      if (missed != null) {
        note = 'Joined, but could not yet introduce this device to the one '
            'that invited it ($missed). It is sent again with the next sync.';
      }
      await _refreshDevices();
      _report(applied: applied.applied > 0 ? applied : null);
      _start();
      return RelayJoined(applied: applied, note: note);
    });
  }

  /// Offer this device's books again, for one more device to join.
  ///
  /// The mailbox is already claimed, so no relay key is needed — unless the
  /// relay dropped it after 180 days unused, when this is refused with a 401
  /// and a screen asks for the key and calls again with [claimKey], which
  /// claims the same mailbox afresh. Like [start]'s, the key goes in this one
  /// request and is kept nowhere.
  Future<void> invite({String? claimKey}) {
    return _exclusive(() async {
      final settings = await loadSettings();
      final address = _address(settings);
      if (address == null) throw RelayException(_notConfigured);
      final phrase = await _phraseOf(settings);
      if (await _kindOf(phrase) != StoredPhrase.generated) {
        throw RelayException(_phraseReplaced);
      }
      await _offer(address, phrase, claimKey);
    });
  }

  /// Put everything here on the relay for a device about to join, sending
  /// [claimKey] with it when one was typed.
  Future<void> _offer(Uri address, String phrase, String? claimKey) async {
    final key = claimKey?.trim();
    final transport = await _transportFor(address, phrase);
    final me = (await loadStatus()).thisDevice;
    final bytes = await exportWhole(phrase: phrase);
    await transport.putInvite(
      from: me,
      bytes: bytes,
      claimKey: key == null || key.isEmpty ? null : key,
    );
  }

  /// The stored phrase, for somebody who asked to see it. Null unless it is
  /// one the relay can use.
  Future<String?> revealPhrase() async {
    final phrase = await _phraseOf(await loadSettings());
    if (await _kindOf(phrase) != StoredPhrase.generated) return null;
    return phrase;
  }

  /// Stop syncing online. The phrase stays: turning this back on must not
  /// strand the devices that joined.
  Future<void> turnOff() {
    return _exclusive(() async {
      final settings = await loadSettings();
      await saveSettings(enabled: false, url: settings.url);
      _stop();
      _pushProblem = null;
      _pullProblem = null;
      _publish(
        (s) => s.copyWith(enabled: false, clearProblem: true, halted: false),
      );
    });
  }

  /// Use a different relay, or with an empty [address] the one this build was
  /// made for.
  Future<void> setAddress(String address) {
    return _exclusive(() async {
      String? why;
      final text = address.trim();
      if (text.isNotEmpty && relayAddress(text, problem: (p) => why = p) == null) {
        throw RelayException(why!);
      }
      final settings = await loadSettings();
      // Enabled needs an address stored; the built-in one stands in for
      // "none of my own".
      final stored = text.isEmpty && settings.enabled ? defaultAddress : text;
      await saveSettings(enabled: settings.enabled, url: stored);
      await _publishSettings(await loadSettings());
      if (_active) {
        _stop();
        _start();
      }
    });
  }

  /// Try again after the relay refused this device.
  void retry() {
    _pushProblem = null;
    _pullProblem = null;
    _publish((s) => s.copyWith(halted: false, clearProblem: true));
    if (_state.value.enabled) {
      _stop();
      _start();
    }
  }

  /// Something was written here; push it once the writing stops.
  void nudge() {
    if (!_active || _disposed) return;
    _settle?.cancel();
    _settle = Timer(settleFor, () => unawaited(_request(push: true)));
  }

  /// The app is leaving the screen: push now whatever [nudge] was still
  /// waiting to push.
  ///
  /// A phone pauses an app soon after it is switched away from, and a hidden
  /// browser tab has its timers throttled, so a change made in the last
  /// couple of seconds before leaving sat here unsent until the app was next
  /// opened — on the other devices it looked as though it had never synced.
  void flush() {
    if (!_active || _disposed) return;
    final settle = _settle;
    if (settle == null || !settle.isActive) return;
    settle.cancel();
    _settle = null;
    unawaited(_request(push: true));
  }

  /// The app came back to the foreground. Whatever happened while it was
  /// away is waiting, and a phone has usually dropped the socket.
  void resumed() {
    if (!_active || _disposed) return;
    if (_watch == null) {
      _reconnect?.cancel();
      _attempts = 0;
      unawaited(_connectWatch());
    }
    unawaited(_request(push: true, pull: true));
  }

  /// Sync now: push and pull. Completes when it, and anything asked for
  /// while it ran, is done.
  Future<void> syncNow() => _request(push: true, pull: true);

  /// Stop syncing with [device] — one that was lost, sold or reset — and
  /// forget what was recorded about it, then sync.
  ///
  /// Nothing on that device is touched, and what it contributed here stays.
  /// It is not shut out: still holding the phrase, it can join again, or
  /// simply send, which records it afresh. The sync afterwards brings the
  /// list and anything said about that device up to date.
  Future<void> forgetDevice(String device) async {
    await _exclusive(() async {
      await forget(device: device);
      _publish(
        (s) => s.copyWith(
          peerProblems: Map<String, String>.unmodifiable(
            Map<String, String>.of(s.peerProblems)..remove(device),
          ),
          peerTroubles: Map<String, SyncTrouble>.unmodifiable(
            Map<String, SyncTrouble>.of(s.peerTroubles)..remove(device),
          ),
        ),
      );
      _publishProblem();
      await _refreshDevices();
    });
    unawaited(_request(push: true, pull: true));
  }

  Future<void> dispose() async {
    _stop();
    _disposed = true;
    _transport?.close();
    _state.dispose();
  }

  // --------------------------------------------------------------- running

  void _start() {
    if (_disposed) return;
    _stop();
    _active = true;
    _catchUp = Timer.periodic(
      catchUpEvery,
      (_) => unawaited(_request(push: true, pull: true)),
    );
    _publish((s) => s.copyWith(enabled: true, halted: false));
    unawaited(_connectWatch());
    unawaited(_request(push: true, pull: true));
  }

  void _stop() {
    _active = false;
    _catchUp?.cancel();
    _settle?.cancel();
    _reconnect?.cancel();
    _catchUp = null;
    _settle = null;
    _reconnect = null;
    _closeWatch();
  }

  void _closeWatch() {
    unawaited(_rings?.cancel() ?? Future<void>.value());
    _rings = null;
    _watch?.close();
    _watch = null;
    if (!_disposed) _publish((s) => s.copyWith(connected: false));
  }

  /// Ask for a push, a pull or both. Requests made while one is running are
  /// folded into a single run after it, however many there were.
  Future<void> _request({bool push = false, bool pull = false}) {
    _pushWanted |= push;
    _pullWanted |= pull;
    return _draining ??= _drain();
  }

  Future<void> _drain() async {
    try {
      while (_pushWanted || _pullWanted) {
        final push = _pushWanted;
        final pull = _pullWanted;
        _pushWanted = false;
        _pullWanted = false;
        await _queue(() => _run(push: push, pull: pull));
      }
    } finally {
      _draining = null;
    }
  }

  Future<void> _run({required bool push, required bool pull}) async {
    if (!_active || _disposed || _state.value.halted) return;
    final settings = await loadSettings();
    if (!settings.enabled) return;
    final String phrase;
    try {
      phrase = await _phraseOf(settings);
    } on SecretStoreException catch (error) {
      // Not "join again": the phrase is very likely there, behind a keyring
      // that is locked or not running yet. The next run asks again.
      _publish(
        (s) => s.copyWith(problem: '$error', trouble: SyncTrouble.other),
      );
      return;
    }
    if (await _kindOf(phrase) != StoredPhrase.generated) {
      _closeWatch();
      _publish(
        (s) => s.copyWith(
          problem: _phraseReplaced,
          trouble: SyncTrouble.needsJoinAgain,
        ),
      );
      return;
    }
    final address = _address(settings);
    if (address == null) {
      _publish(
        (s) => s.copyWith(
          problem: _notConfigured,
          trouble: SyncTrouble.unavailable,
        ),
      );
      return;
    }

    var stuck = _state.value.stuck;
    var reached = false;
    _publish((s) => s.copyWith(syncing: true));
    try {
      final transport = await _transportFor(address, phrase);
      if (push) {
        _pushProblem = await _attempt(() => _push(phrase, transport));
      }
      if (pull) {
        _pullProblem = await _attempt(() async {
          final pulled = await _pull(phrase, transport);
          stuck = pulled.stuck;
          _report(applied: pulled.applied);
          reached = true;
          final said = pulled.problem;
          return said == null ? null : _Problem(said, SyncTrouble.cannotOpen);
        });
      }
    } catch (error) {
      _pushProblem = _Problem.of(error);
    }
    await _refreshDevices();
    if (_state.value.halted) {
      _publish((s) => s.copyWith(syncing: false));
      return;
    }
    final problem = _problemNow();
    _publish(
      (s) => s.copyWith(
        lastSyncAt: (reached && _pushProblem == null) || (!pull && problem == null)
            ? DateTime.now()
            : null,
        problem: problem?.text,
        trouble: problem?.kind,
        clearProblem: problem == null,
        syncing: false,
        stuck: stuck,
      ),
    );
  }

  /// What went wrong with the last push, and with the last pull. Kept apart
  /// so a pull that worked does not hide a push that did not.
  _Problem? _pushProblem;
  _Problem? _pullProblem;

  /// The one problem the section leads with: the push's or the pull's, else
  /// what is wrong with particular devices.
  _Problem? _problemNow() {
    final mine = _pushProblem ?? _pullProblem;
    if (mine != null) return mine;
    final state = _state.value;
    if (state.peerProblems.isEmpty) return null;
    final kinds = state.peerTroubles.values.toSet();
    return _Problem(
      state.peerProblems.values.join(' '),
      kinds.length == 1 ? kinds.single : SyncTrouble.devices,
    );
  }

  void _publishProblem() {
    if (_state.value.halted) return;
    final problem = _problemNow();
    _publish(
      (s) => s.copyWith(
        problem: problem?.text,
        trouble: problem?.kind,
        clearProblem: problem == null,
      ),
    );
  }

  /// Read the list of devices again. Not worth a problem of its own if it
  /// fails: the list keeps what it last showed.
  Future<void> _refreshDevices() async {
    try {
      final me = (await loadStatus()).thisDevice;
      final devices = await loadDevices();
      _publish((s) => s.copyWith(thisDevice: me, devices: devices));
    } catch (_) {
      // Shown as it was.
    }
  }

  /// Run one half of a sync, returning what went wrong with it, if anything.
  Future<_Problem?> _attempt(Future<Object?> Function() half) async {
    try {
      final said = await half();
      return said is _Problem ? said : null;
    } on RelayException catch (error) {
      if (error.status == 401) _halt(error.message);
      return _Problem.of(error);
    } catch (error) {
      return _Problem.of(error);
    }
  }

  /// For each peer, whatever is worth sending it; posted, then marked.
  ///
  /// The core decides what is worth it ([exportIfChanged]): changes; the
  /// introduction to a peer never yet delivered to — how a device that has
  /// just joined is first heard of — written again until one gets through;
  /// and an acknowledgement owed to a peer that has sent changes, at most
  /// once a day. Nothing else goes: this runs on a timer, and an empty
  /// envelope every five minutes is an inbox full of nothing.
  ///
  /// A peer the relay will not take a bundle for — most often a device that
  /// stopped syncing, whose inbox has filled — does not hold up the others:
  /// why is kept against that peer ([RelaySyncState.peerProblems]) and the
  /// next is tried, its own bundle left unmarked so it goes again later. A
  /// failure of the relay as a whole — unreachable, the token refused, a
  /// redirect — stops the push, since every other peer would meet it too.
  ///
  /// Returns the peers it could not deliver to, each with why.
  Future<Map<String, String>> _push(String phrase, RelayTransport transport) async {
    final status = await loadStatus();
    final failed = <String, String>{};
    final failedKinds = <String, SyncTrouble>{};
    // What was said about a peer stands until it is delivered to, or gone.
    final problems = <String, String>{
      for (final entry in _state.value.peerProblems.entries)
        if (status.peers.contains(entry.key)) entry.key: entry.value,
    };
    final kinds = <String, SyncTrouble>{
      for (final entry in _state.value.peerTroubles.entries)
        if (status.peers.contains(entry.key)) entry.key: entry.value,
    };
    try {
      for (final peer in status.peers) {
        final bytes = await exportIfChanged(peer: peer, phrase: phrase);
        if (bytes == null) continue;
        try {
          await transport.postBundle(to: peer, from: status.thisDevice, bytes: bytes);
        } on RelayException catch (error) {
          if (!_aboutOnePeer(error)) rethrow;
          failed[peer] = _peerProblem(peer, error);
          failedKinds[peer] =
              error.status == 429 ? SyncTrouble.deviceFull : SyncTrouble.devices;
          continue;
        }
        // Only now: a bundle the relay has accepted is somewhere the peer can
        // read it, which is exactly what delivered means. Marked before the
        // next peer's is built, so a failure part-way costs only the peers not
        // yet reached.
        await markSent(peer: peer, phrase: phrase, bytes: bytes);
        problems.remove(peer);
        kinds.remove(peer);
      }
    } finally {
      problems.addAll(failed);
      kinds.addAll(failedKinds);
      _publish(
        (s) => s.copyWith(
          peerProblems: Map<String, String>.unmodifiable(problems),
          peerTroubles: Map<String, SyncTrouble>.unmodifiable(kinds),
        ),
      );
    }
    return failed;
  }

  /// Whether a refused post is about the one peer it was for, so the next
  /// peer is still worth trying: its inbox full (429), its bundle too big
  /// (413) or refused (400), or the relay failing on it (5xx, a full mailbox
  /// among them).
  static bool _aboutOnePeer(RelayException error) {
    final status = error.status;
    if (status == null) return false;
    return status == 400 ||
        status == 413 ||
        status == 429 ||
        (status >= 500 && status < 600);
  }

  /// What to say about a peer the relay would not take a bundle for.
  static String _peerProblem(String peer, RelayException error) {
    final name = '‘${shortDevice(peer)}’';
    return switch (error.status) {
      429 => 'The device $name has as many bundles waiting on the relay as it '
          'will hold, so no more can be left for it — it may no longer be '
          'syncing. What it has not been sent waits here and goes once it '
          'catches up. If it was lost, sold or reset, you can forget it in '
          'Settings, under Sync → Your devices.',
      413 => 'The bundle for the device $name is larger than the relay '
          'accepts (16 MiB), so it was not sent (413).',
      _ => 'Could not leave a bundle for the device $name. ${error.message}',
    };
  }

  /// Everything waiting for this device, oldest first: fetched, applied, and
  /// only then deleted.
  Future<_Pulled> _pull(String phrase, RelayTransport transport) async {
    final me = (await loadStatus()).thisDevice;
    final waiting = await transport.inbox(me);
    Applied? total;
    var stuck = 0;
    String? firstFailure;
    for (final entry in waiting) {
      final bytes = await transport.fetch(entry.id);
      // Listed a moment ago and gone now: another pull got there first.
      if (bytes == null) continue;
      Applied applied;
      try {
        applied = await merge(bytes: bytes, phrase: phrase);
      } catch (error) {
        // Left where it is. Its changes are only ever sent once, so deleting
        // a bundle this device could not read would lose them; a later
        // release, or the right phrase, may read it.
        stuck++;
        firstFailure ??= '$error';
        continue;
      }
      // Deleted only once applied. If this fails the bundle comes round
      // again, and applying it twice is a no-op.
      await transport.delete(entry.id);
      total = total == null ? applied : _sum(total, applied);
    }
    return _Pulled(
      applied: total,
      stuck: stuck,
      problem: stuck == 0
          ? null
          : '${stuck == 1 ? 'A bundle' : '$stuck bundles'} waiting on the relay '
              'could not be applied here, and ${stuck == 1 ? 'was' : 'were'} '
              'left there, so nothing in ${stuck == 1 ? 'it' : 'them'} is lost. '
              'One sealed with a different phrase cannot be opened with this '
              'one; one from a newer release needs this app updated. '
              '($firstFailure)',
    );
  }

  // ---------------------------------------------------------- the doorbell

  Future<void> _connectWatch() async {
    if (!_active || _disposed || _watch != null || _connecting) return;
    if (_state.value.halted) return;
    _connecting = true;
    try {
      ({RelayTransport transport, String me})? session;
      var unreadable = false;
      await _queue(() async {
        final settings = await loadSettings();
        final address = _address(settings);
        if (!settings.enabled || address == null) return;
        final String phrase;
        try {
          phrase = await _phraseOf(settings);
        } on SecretStoreException {
          unreadable = true;
          return;
        }
        if (await _kindOf(phrase) != StoredPhrase.generated) return;
        session = (
          transport: await _transportFor(address, phrase),
          me: (await loadStatus()).thisDevice,
        );
      });
      if (unreadable) {
        // The keyring may be unlocked by then.
        _scheduleReconnect();
        return;
      }
      final ready = session;
      if (ready == null || !_active) return;
      final watch = await ready.transport.watch(ready.me);
      if (!_active || _disposed) {
        watch.close();
        return;
      }
      _watch = watch;
      _attempts = 0;
      _publish((s) => s.copyWith(connected: true));
      _rings = watch.rings.listen(
        (_) => unawaited(_request(pull: true)),
        onDone: () => _watchClosed(watch),
      );
      // Anything posted while the socket was down is waiting.
      unawaited(_request(pull: true));
    } on RelayException catch (error) {
      if (error.status == 401) {
        _halt(error.message);
      } else {
        _scheduleReconnect();
      }
    } catch (_) {
      _scheduleReconnect();
    } finally {
      _connecting = false;
    }
  }

  void _watchClosed(RelayWatch watch) {
    if (_watch != watch) return;
    _watch = null;
    _rings = null;
    _publish((s) => s.copyWith(connected: false));
    if (watch.closeCode == relayUnauthorized) {
      _halt(relayStatusMessage(401, 'the doorbell', ''));
      return;
    }
    if (watch.closeCode == relayReplaced) {
      // A newer socket for this same device took its place — the same
      // database open twice. Reconnecting at once would only displace that
      // one in turn, back and forth for as long as both were open, so this
      // waits as though it had already failed several times.
      _attempts = max(_attempts, 5);
    }
    _scheduleReconnect();
  }

  void _scheduleReconnect() {
    if (!_active || _disposed) return;
    _publish((s) => s.copyWith(connected: false));
    _reconnect?.cancel();
    _reconnect = Timer(_backoff(_attempts++), () => unawaited(_connectWatch()));
  }

  /// The relay refused the token. Reconnecting every few minutes would only
  /// be refused again, so everything stops until somebody looks.
  void _halt(String why) {
    _stop();
    _publish(
      (s) => s.copyWith(
        halted: true,
        problem: why,
        trouble: SyncTrouble.notAccepted,
        syncing: false,
        connected: false,
      ),
    );
  }

  /// The wait before reconnecting, exposed so a test can see the schedule.
  @visibleForTesting
  Duration nextBackoff(int attempt) => _backoff(attempt);

  // ------------------------------------------------------------ bookkeeping

  Uri? _address(RelaySettings settings) {
    final text = settings.url.isNotEmpty ? settings.url : defaultAddress;
    if (text.isEmpty) return null;
    return relayAddress(text);
  }

  Future<RelayTransport> _transportFor(Uri address, String phrase) async {
    if (_credentials == null || _credentialsPhrase != phrase) {
      _credentials = await credentialsFor(phrase);
      _credentialsPhrase = phrase;
      _transport?.close();
      _transport = null;
    }
    if (_transport == null || _transportAddress != address) {
      _transport?.close();
      _transport = openTransport(address, _credentials!);
      _transportAddress = address;
    }
    return _transport!;
  }

  Future<StoredPhrase> _kindOf(String phrase) async {
    if (phrase.isEmpty) return StoredPhrase.none;
    try {
      return await normalise(phrase) == phrase
          ? StoredPhrase.generated
          : StoredPhrase.typed;
    } catch (_) {
      return StoredPhrase.typed;
    }
  }

  Future<void> _publishSettings(RelaySettings settings) async {
    StoredPhrase? kind;
    try {
      kind = await _kindOf(await _phraseOf(settings));
    } on SecretStoreException {
      // Not known: said as it was, and asked again next time.
      kind = null;
    }
    final address = settings.url.isNotEmpty ? settings.url : defaultAddress;
    _publish(
      (s) => s.copyWith(
        enabled: settings.enabled,
        address: address,
        addressIsCustom: settings.url.isNotEmpty && settings.url != defaultAddress,
        storedPhrase: kind,
      ),
    );
  }

  // ------------------------------------------------------------ the phrase

  /// The phrase, wherever this device keeps it; empty when it has none.
  ///
  /// [settings] carries what the database holds. With no secure storage —
  /// a browser — that is the phrase. With one, a phrase in the database is
  /// one an older release kept there, or one kept there while the storage
  /// was failing, and either way the newest there is: a phrase is written to
  /// the database only when the storage fails, and taken out of it whenever
  /// it has been kept in the storage. So it is moved now ([_move]); and
  /// without one in the database, the storage holds it.
  ///
  /// Throws [SecretStoreException] when the storage holds the phrase, as
  /// far as anybody knows, but cannot be read just now — a keyring that is
  /// locked or not yet running. Saying "no phrase" then would tell somebody
  /// to join again for nothing.
  Future<String> _phraseOf(RelaySettings settings) async {
    final vault = this.vault;
    if (vault == null) return settings.phrase;
    if (settings.phrase.isNotEmpty) {
      // Once a run of the app: a storage that failed is not asked again
      // every few minutes, only at the next start.
      if (!_moveTried) {
        _moveTried = true;
        await _move(vault, settings.phrase);
      }
      return _held = settings.phrase;
    }
    final held = _held;
    if (held != null) return held;
    String? kept;
    try {
      kept = await vault.read();
    } catch (error) {
      _storageWorks(false);
      throw SecretStoreException('$error');
    }
    _storageWorks(true);
    return _held = kept ?? '';
  }

  /// Keep [phrase] as this device's: in the secure storage when there is
  /// one and it works, and out of the database once it is safe there;
  /// otherwise in the database.
  Future<void> _keep(String phrase) async {
    final vault = this.vault;
    if (vault == null || !await _move(vault, phrase)) {
      await savePhrase(phrase);
      // Anything older left in a storage that half works must not outlive
      // the phrase that replaced it. Best effort: it is most likely failing.
      try {
        await vault?.delete();
      } catch (_) {}
    }
    _held = phrase;
  }

  /// Copy [phrase] into [vault], read it back, and only when it reads back
  /// the same take it out of the database. False, with the database
  /// untouched, when any of that fails: the phrase is never lost on the way.
  ///
  /// A database that refuses to let go of it is thrown, since the phrase is
  /// then in both places and the database's copy reads as the newer one.
  Future<bool> _move(SecretStore vault, String phrase) async {
    try {
      await vault.write(phrase);
      final back = await vault.read();
      if (back != phrase) {
        throw StateError('the secure storage gave back something else');
      }
    } catch (_) {
      _storageWorks(false);
      return false;
    }
    _storageWorks(true);
    await savePhrase(null);
    return true;
  }

  void _storageWorks(bool works) {
    if (_state.value.secureStorageUnavailable == !works) return;
    _publish((s) => s.copyWith(secureStorageUnavailable: !works));
  }

  /// Run [work] after everything already asked for, and never let a failure
  /// break the chain for whatever is queued behind it.
  Future<void> _queue(Future<void> Function() work) {
    _turn = _turn.then((_) => work()).catchError((Object _) {});
    return _turn;
  }

  /// [_queue], for work whose answer or failure the caller wants.
  Future<T> _exclusive<T>(Future<T> Function() work) {
    final done = Completer<T>();
    _turn = _turn.then((_) async {
      try {
        done.complete(await work());
      } catch (error, stack) {
        done.completeError(error, stack);
      }
    });
    return done.future;
  }

  void _report({Applied? applied}) {
    if (applied == null) return;
    _publish((s) => s.copyWith(lastApplied: applied, lastAt: DateTime.now()));
  }

  void _publish(RelaySyncState Function(RelaySyncState) change) {
    if (_disposed) return;
    _state.value = change(_state.value);
  }

  static Applied _sum(Applied a, Applied b) => Applied(
        applied: a.applied + b.applied,
        ignored: a.ignored + b.ignored,
        conflicts: a.conflicts + b.conflicts,
        deferred: <String>[...a.deferred, ...b.deferred],
        unknownKinds: <String>{...a.unknownKinds, ...b.unknownKinds}.toList(),
      );
}

class _Pulled {
  const _Pulled({this.applied, required this.stuck, this.problem});

  final Applied? applied;
  final int stuck;
  final String? problem;
}

const String _notConfigured = 'Sync online is not set up for this build: no '
    'relay address was built in, and none has been set here.';

const String _noInvite = 'Nothing is waiting under that phrase. It may be '
    'mistyped — a different phrase names a different, empty mailbox rather '
    'than being refused — or the other device has not started online sync '
    'yet, or its invite expired after 7 days. On that device, Invite another '
    'device sends a fresh one.';

const String _phraseReplaced = 'The pairing phrase stored here is not one '
    'this app generated — it was typed in, for file sync or an older Wi-Fi '
    'sync — and the '
    'relay needs a generated one. Join again with the phrase from the device '
    'that started online sync.';

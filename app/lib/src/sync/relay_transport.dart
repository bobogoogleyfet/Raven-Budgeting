/// Talking to a relay: its HTTP requests and its watch socket.
///
/// The protocol is `docs/relay.md`, and `raven sync push|pull` in the CLI is a
/// working client of the same one; the statuses, the limits and what each
/// failure is called follow it, so the two say the same thing about the same
/// relay.
///
/// # What must never leave this file
///
/// The token. It goes in an `Authorization` header — and, in a browser, which
/// cannot put a header on a WebSocket, in the subprotocol a watch socket is
/// opened with (`relay_socket.dart`) — and nowhere else: never a URL, never an
/// error message, never a log line. Nor the relay key, which goes only in the
/// `X-Raven-Claim` header of the invite that claims a mailbox. Errors name the
/// relay's address and what was being asked for, which is everything a person
/// needs and nothing an attacker does. Redirects are refused rather than
/// followed, so a relay that answers with one cannot have the header carried
/// to somewhere else; a native watch socket, which `dart:io` does redirect,
/// sends the token only in the header it drops when a redirect leaves the
/// origin.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:http/http.dart' as http;
import 'package:web_socket_channel/web_socket_channel.dart';

import '../api.dart' show RelayCredentials;
import 'relay_socket.dart';

/// The largest body the relay accepts. A response is read into memory, so it
/// is capped; anything bigger is not a bundle.
const int maxRelayBundle = 16 * 1024 * 1024;

/// An inbox listing is at most 500 short entries.
const int maxRelayListing = 1024 * 1024;

/// A watch-socket message is `{"type":"inbox"}`. Anything far longer is not
/// one, and is not worth parsing.
const int maxRelayMessage = 1024;

/// A close code meaning the token was refused. The relay now refuses a wrong
/// token before the socket exists, with a plain 401; this is what an older
/// one closed with, and still means "do not reconnect".
const int relayUnauthorized = 4401;

/// The close code the relay sends a watch socket that a newer one for the
/// same device has displaced.
const int relayReplaced = 4000;

/// The subprotocol a watch socket speaks; the relay echoes back only this.
const String relaySubprotocol = 'raven.v1';

/// One entry in an inbox listing.
class RelayEntry {
  const RelayEntry({required this.id, required this.from});

  /// The relay's id for the bundle: 16 digits, in arrival order.
  final String id;

  /// The device that posted it.
  final String from;
}

/// Something went wrong talking to the relay, in a sentence for a person.
///
/// Never carries the phrase or the token, and never the relay's own response
/// text: the statuses are the protocol, and a body is only ever the relay
/// restating one of them.
class RelayException implements Exception {
  const RelayException(this.message, {this.status});

  final String message;

  /// The HTTP status, when there was one.
  final int? status;

  @override
  String toString() => message;
}

/// A watch socket that has been opened, its token accepted.
abstract interface class RelayWatch {
  /// One event per `{"type":"inbox"}`. Ends when the socket closes, for any
  /// reason; [closeCode] then says which.
  Stream<void> get rings;

  /// Why the socket closed, once it has. [relayUnauthorized] means the token
  /// was refused, which reconnecting will not change.
  int? get closeCode;

  void close();
}

/// Everything RelaySync asks of a relay. The real one is [HttpRelayTransport];
/// tests give it a relay that lives in memory.
abstract interface class RelayTransport {
  /// `POST inbox/{to}`: queue a bundle for a device.
  Future<void> postBundle({
    required String to,
    required String from,
    required Uint8List bytes,
  });

  /// `GET inbox/{device}`: what is waiting, oldest first.
  Future<List<RelayEntry>> inbox(String device);

  /// `GET bundle/{id}`, or null when it has gone.
  Future<Uint8List?> fetch(String id);

  /// `DELETE bundle/{id}`. Also fine when it has already gone.
  Future<void> delete(String id);

  /// `PUT invite`: offer everything to a device about to join.
  ///
  /// [claimKey] is the relay key, sent only by the device that starts online
  /// sync: it is what lets the invite claim a mailbox nobody has used yet.
  Future<void> putInvite({
    required String from,
    required Uint8List bytes,
    String? claimKey,
  });

  /// `GET invite`, or null when nothing is on offer for this mailbox.
  Future<Uint8List?> getInvite();

  /// `DELETE invite`.
  Future<void> deleteInvite();

  /// Open `watch/{device}`, with the token. Throws if the
  /// socket cannot be opened; a [RelayException] with status 401 means the
  /// relay refused the token, which reconnecting will not change.
  Future<RelayWatch> watch(String device);

  /// Let go of any connections held open.
  void close();
}

/// Makes a transport for one relay and one mailbox.
typedef RelayTransportFactory = RelayTransport Function(
  Uri relay,
  RelayCredentials credentials,
);

/// A relay address as it is used: https, or plain http to this machine only.
///
/// Returns null, with [problem] said, for anything else. Plain http elsewhere
/// would put the token in the clear on every request. A query, fragment or
/// user name is not something a relay's address has, and accepting one would
/// only be a way to send requests somewhere unexpected.
Uri? relayAddress(String text, {void Function(String problem)? problem}) {
  final trimmed = text.trim().replaceAll(RegExp(r'/+$'), '');
  final uri = Uri.tryParse(trimmed);
  String? why;
  if (trimmed.isEmpty) {
    why = 'No relay address has been given.';
  } else if (uri == null || !uri.hasScheme || uri.host.isEmpty) {
    // No example address here: anything named in this string is compiled
    // into the web build, whose check refuses hosts it was not told about.
    why = 'That is not a web address. It should start with https://.';
  } else if (uri.userInfo.isNotEmpty || uri.hasQuery || uri.hasFragment) {
    why = 'A relay address is just the address the relay was deployed at — '
        'no user name, “?” or “#” part.';
  } else if (uri.scheme == 'https') {
    // Fine.
  } else if (uri.scheme == 'http' && isLoopback(uri.host)) {
    // A relay on this machine, during development: nothing crosses a network.
  } else {
    why = 'The relay’s address has to start with https:// — everything sent '
        'is sealed, but the token that opens the mailbox is not, and plain '
        'http would show it to anyone on the way.';
  }
  if (why != null) {
    problem?.call(why);
    return null;
  }
  return uri;
}

/// Whether [host] is this machine.
///
/// `localhost`, all of `127.0.0.0/8`, and `::1` — what `docs/relay.md` allows
/// over plain http and ws.
bool isLoopback(String host) {
  if (host == 'localhost' || host == '::1' || host == '[::1]') return true;
  final parts = host.split('.');
  if (parts.length != 4 || parts.first != '127') return false;
  return parts.every((p) {
    final n = int.tryParse(p);
    return n != null && n >= 0 && n <= 255 && '$n' == p;
  });
}

/// The real relay, over `package:http` and `package:web_socket_channel` —
/// both of which work in a browser as well as on every native target.
class HttpRelayTransport implements RelayTransport {
  HttpRelayTransport(
    this.relay,
    this.credentials, {
    http.Client? client,
    this.patience = const Duration(seconds: 120),
  }) : _client = client ?? http.Client();

  /// The relay's base address, already checked by [relayAddress].
  final Uri relay;
  final RelayCredentials credentials;

  /// How long one request may take. Generous: a whole ledger goes up in an
  /// invite, perhaps over a phone's hotspot. What it guards against is a
  /// relay that accepted the connection and then went quiet.
  final Duration patience;

  final http.Client _client;

  /// The relay's address as it is shown in a message: no path, nothing else.
  String get _where => relay.origin;

  Uri _url(List<String> rest) => relay.replace(
        // Each segment is encoded on its own, so an id with a `/` or `?` in
        // it — the relay's to choose — cannot address a different request.
        pathSegments: <String>[
          ...relay.pathSegments.where((s) => s.isNotEmpty),
          'v1',
          credentials.mailbox,
          ...rest,
        ],
      );

  Future<_Answer> _send(
    String method,
    List<String> path,
    String what, {
    Uint8List? body,
    String? from,
    String? claimKey,
    required int limit,
  }) async {
    final request = http.Request(method, _url(path))
      // Never followed: the token is in a header, and a redirect would carry
      // it to wherever the relay pointed.
      ..followRedirects = false
      ..headers['Authorization'] = 'Bearer ${credentials.token}';
    if (from != null) request.headers['X-Raven-From'] = from;
    if (claimKey != null && claimKey.isNotEmpty) {
      request.headers['X-Raven-Claim'] = claimKey;
    }
    if (body != null) {
      request.headers['Content-Type'] = 'application/octet-stream';
      request.bodyBytes = body;
    }
    http.StreamedResponse response;
    try {
      response = await _client.send(request).timeout(patience);
    } catch (error) {
      throw RelayException(
        'Could not reach the relay at $_where for $what; nothing was changed '
        'there. ${_cause(error)}',
      );
    }
    try {
      final bytes = await _readCapped(response, limit).timeout(patience);
      return _Answer(response.statusCode, bytes);
    } on RelayException {
      rethrow;
    } catch (error) {
      throw RelayException(
        'The relay at $_where stopped answering partway through $what. '
        '${_cause(error)}',
      );
    }
  }

  /// The body, refusing anything over [limit] bytes.
  ///
  /// Content-Length is checked first so a relay that announces something
  /// huge is turned away before it is read; the running count catches one
  /// that is chunked or says less than it sends.
  Future<Uint8List> _readCapped(http.StreamedResponse response, int limit) async {
    final declared = response.contentLength;
    if (declared != null && declared > limit) {
      throw RelayException(
        'The relay at $_where sent more than this app will read '
        '(${declared ~/ 1024} KiB), so it was not read.',
      );
    }
    final out = BytesBuilder(copy: false);
    await for (final chunk in response.stream) {
      out.add(chunk);
      if (out.length > limit) {
        throw RelayException(
          'The relay at $_where sent more than this app will read, so it was '
          'not read.',
        );
      }
    }
    return out.takeBytes();
  }

  @override
  Future<void> postBundle({
    required String to,
    required String from,
    required Uint8List bytes,
  }) async {
    final answer = await _send(
      'POST',
      <String>['inbox', to],
      'a bundle',
      body: bytes,
      from: from,
      limit: maxRelayMessage,
    );
    _expect(answer.status, const <int>[201], 'a bundle');
  }

  @override
  Future<List<RelayEntry>> inbox(String device) async {
    final answer = await _send(
      'GET',
      <String>['inbox', device],
      'the inbox',
      limit: maxRelayListing,
    );
    _expect(answer.status, const <int>[200], 'the inbox');
    return parseInbox(answer.body, where: _where);
  }

  @override
  Future<Uint8List?> fetch(String id) async {
    final answer =
        await _send('GET', <String>['bundle', id], 'a bundle', limit: maxRelayBundle);
    if (answer.status == 404) return null;
    _expect(answer.status, const <int>[200], 'a bundle');
    return answer.body;
  }

  @override
  Future<void> delete(String id) async {
    final answer = await _send(
      'DELETE',
      <String>['bundle', id],
      'a bundle',
      limit: maxRelayMessage,
    );
    _expect(answer.status, const <int>[204, 200, 404], 'a bundle');
  }

  @override
  Future<void> putInvite({
    required String from,
    required Uint8List bytes,
    String? claimKey,
  }) async {
    final answer = await _send(
      'PUT',
      <String>['invite'],
      'the invite',
      body: bytes,
      from: from,
      claimKey: claimKey,
      limit: maxRelayMessage,
    );
    _expect(answer.status, const <int>[204, 200, 201], 'the invite');
  }

  @override
  Future<Uint8List?> getInvite() async {
    final answer =
        await _send('GET', <String>['invite'], 'the invite', limit: maxRelayBundle);
    if (answer.status == 404) return null;
    _expect(answer.status, const <int>[200], 'the invite');
    return answer.body;
  }

  @override
  Future<void> deleteInvite() async {
    final answer = await _send(
      'DELETE',
      <String>['invite'],
      'the invite',
      limit: maxRelayMessage,
    );
    _expect(answer.status, const <int>[204, 200, 404], 'the invite');
  }

  @override
  Future<RelayWatch> watch(String device) async {
    final url = _url(<String>['watch', device]);
    final socketUrl = url.replace(scheme: url.scheme == 'https' ? 'wss' : 'ws');
    try {
      // In `Authorization` natively, in a subprotocol in a browser: see
      // relay_socket.dart. Either way the relay checks it before the socket
      // exists.
      final channel = openRelaySocket(
        socketUrl,
        protocol: relaySubprotocol,
        token: credentials.token,
      );
      await channel.ready.timeout(const Duration(seconds: 30));
      return _ChannelWatch(channel);
    } catch (_) {
      // Neither a browser nor dart:io says why an upgrade was refused, and
      // "refused the token" has to be told apart from "not reachable": one
      // is worth retrying and the other never is. The same token on an
      // ordinary request answers the question, with a status.
    }
    await inbox(device);
    throw RelayException(
      'Could not open the relay’s doorbell at $_where, though the relay '
      'itself answers. Changes still arrive every few minutes.',
    );
  }

  @override
  void close() => _client.close();

  /// Refuse any status but the ones a request expects, saying what each means.
  void _expect(int status, List<int> ok, String what) {
    if (ok.contains(status)) return;
    throw RelayException(relayStatusMessage(status, what, _where), status: status);
  }
}

/// What a status the relay answered with means, in the CLI's words.
String relayStatusMessage(int status, String what, String where) {
  return switch (status) {
    401 => 'The relay does not accept this phrase (401). Either nobody has '
        'started online sync with it — the mailbox it names is unclaimed — or '
        'that mailbox was opened with a different token. Both come from the '
        'pairing phrase, so check it matches the other device’s exactly.',
    403 => 'The relay key is wrong (403). It is the CLAIM_KEY set on the relay '
        'when it was deployed (npx wrangler secret put CLAIM_KEY), and only '
        'the device that starts online sync needs it.',
    413 => '${_capital(what)} is larger than the relay accepts (16 MiB), so it '
        'was not sent (413).',
    429 => 'The relay is not taking this right now (429): either it holds as '
        'many bundles for that device as it will, and that device has to pull '
        'first, or it is slowing down an address after repeated failures. '
        'Nothing was marked as sent, so nothing is lost; it is tried again '
        'later.',
    400 => 'The relay refused $what as malformed (400).',
    404 => 'The relay at $where does not know that address (404) — check the '
        'relay address points at the relay itself.',
    >= 300 && < 400 => 'The relay at $where answered $what with a redirect '
        '($status), which this app does not follow: it would carry the token '
        'somewhere else. Check the relay address.',
    507 => 'The relay’s mailbox for this sync group is full (507): it holds '
        'at most 256 MiB, for at most 16 devices. Let the other devices pull '
        'what is waiting for them, and it frees up.',
    >= 500 && < 600 => 'The relay failed while handling $what ($status).',
    _ => 'The relay answered $what with an unexpected $status.',
  };
}

String _capital(String text) =>
    text.isEmpty ? text : text[0].toUpperCase() + text.substring(1);

/// An inbox listing, read defensively.
///
/// The relay is somebody's server on the internet, so its answer is checked
/// rather than trusted: a list of objects, each with a string `id` of digits
/// and a string `from`. An entry that is not that is skipped, and an answer
/// that is not a list at all is an error rather than an empty inbox.
List<RelayEntry> parseInbox(Uint8List body, {required String where}) {
  Object? decoded;
  try {
    decoded = jsonDecode(utf8.decode(body));
  } catch (_) {
    decoded = null;
  }
  if (decoded is! List) {
    throw RelayException(
      'The inbox listing from the relay at $where is not what it should be.',
    );
  }
  final entries = <RelayEntry>[];
  for (final item in decoded) {
    if (item is! Map) continue;
    final id = item['id'];
    final from = item['from'];
    if (id is! String || from is! String) continue;
    if (!_bundleId.hasMatch(id) || from.length > 64) continue;
    entries.add(RelayEntry(id: id, from: from));
  }
  return entries;
}

final RegExp _bundleId = RegExp(r'^[0-9]{1,32}$');

/// Whether a watch-socket message is the doorbell.
bool isRing(Object? message) {
  if (message is! String || message.length > maxRelayMessage) return false;
  try {
    final decoded = jsonDecode(message);
    return decoded is Map && decoded['type'] == 'inbox';
  } catch (_) {
    return false;
  }
}

/// A short reason for a failure underneath, without anything that could
/// carry an address with a secret in it.
String _cause(Object error) {
  if (error is TimeoutException) return 'It took too long to answer.';
  if (error is http.ClientException) return '(${error.message})';
  if (error is RelayException) return error.message;
  // Not a WebSocket failure's own text, which quotes the whole address.
  return '';
}

class _Answer {
  const _Answer(this.status, this.body);

  final int status;
  final Uint8List body;
}

class _ChannelWatch implements RelayWatch {
  _ChannelWatch(this._channel) {
    _rings = _channel.stream
        .where(isRing)
        .map<void>((_) {})
        // A socket that fails is a socket that closed; the reason is in
        // [closeCode], and whoever is listening reconnects.
        .handleError((Object _) {});
  }

  final WebSocketChannel _channel;
  late final Stream<void> _rings;

  @override
  Stream<void> get rings => _rings;

  @override
  int? get closeCode => _channel.closeCode;

  @override
  void close() {
    unawaited(_channel.sink.close());
  }
}

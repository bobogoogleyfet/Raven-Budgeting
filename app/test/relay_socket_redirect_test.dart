// A relay that redirects the watch socket elsewhere must not hand that
// elsewhere the token. dart:io follows a WebSocket redirect and copies the
// subprotocols, so a native client sends the token in `Authorization`, which
// it drops across origins. Two real servers on this machine: one redirecting,
// one recording what reaches it.
@TestOn('vm')
library;

import 'dart:io';

import 'package:app/src/api.dart' show RelayCredentials;
import 'package:app/src/sync/relay_transport.dart';
import 'package:flutter_test/flutter_test.dart';

const String token =
    'feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface';

/// What one request brought, as far as the token goes.
class Seen {
  Seen(HttpRequest request)
      : path = request.uri.path,
        authorization = request.headers.value('authorization'),
        protocols = request.headers.value('sec-websocket-protocol');

  final String path;
  final String? authorization;
  final String? protocols;

  bool get carriesToken =>
      (authorization ?? '').contains(token) || (protocols ?? '').contains(token);
}

void main() {
  late HttpServer elsewhere;
  late HttpServer relay;
  final reachedElsewhere = <Seen>[];
  final reachedRelay = <Seen>[];

  setUp(() async {
    reachedElsewhere.clear();
    reachedRelay.clear();
    elsewhere = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    elsewhere.listen((request) {
      reachedElsewhere.add(Seen(request));
      request.response.statusCode = 400;
      request.response.close();
    });
    // A different port is a different origin.
    relay = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    relay.listen((request) {
      reachedRelay.add(Seen(request));
      request.response.statusCode = 302;
      request.response.headers
          .set('location', 'http://127.0.0.1:${elsewhere.port}/somewhere');
      request.response.close();
    });
  });

  tearDown(() async {
    await elsewhere.close(force: true);
    await relay.close(force: true);
  });

  test('a redirected watch socket does not carry the token to where it lands',
      () async {
    final transport = HttpRelayTransport(
      Uri.parse('http://127.0.0.1:${relay.port}'),
      const RelayCredentials(
        mailbox: '0123456789abcdef0123456789abcdef',
        token: token,
      ),
    );
    addTearDown(transport.close);

    await expectLater(
      transport.watch('3f2a7c1e-0000-4000-8000-000000000001'),
      throwsA(isA<RelayException>()
          .having((e) => e.message, 'message', isNot(contains(token)))),
    );

    final socket = reachedRelay.firstWhere((s) => s.path.contains('/watch/'));
    expect(socket.authorization, 'Bearer $token',
        reason: 'the relay itself is sent the token');
    expect(socket.protocols, 'raven.v1',
        reason: 'natively the token is not in the subprotocols');

    expect(reachedElsewhere, isNotEmpty,
        reason: 'dart:io followed the redirect, so the test means something');
    for (final seen in reachedElsewhere) {
      expect(seen.authorization, isNull);
      expect(seen.carriesToken, isFalse);
    }
    // The inbox request that tells "refused" from "unreachable" is never
    // redirected either.
    expect(reachedRelay.where((s) => s.path.contains('/inbox/')), isNotEmpty);
  });

  test('the subprotocol form would have leaked it, which is why it is not '
      'used natively', () async {
    // A control: the same redirect, with the token where a browser puts it.
    await expectLater(
      WebSocket.connect(
        'ws://127.0.0.1:${relay.port}/v1/x/watch/y',
        protocols: <String>['raven.v1', 'bearer.$token'],
      ),
      throwsA(anything),
    );
    expect(reachedElsewhere.any((s) => s.carriesToken), isTrue);
  });
}

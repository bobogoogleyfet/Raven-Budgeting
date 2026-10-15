/// The browser half of `relay_socket.dart`: the token as a subprotocol, the
/// only place a page can put it. A browser follows no redirect on a WebSocket,
/// so it goes to the relay and nowhere else.
library;

import 'package:web_socket_channel/web_socket_channel.dart';

/// Open [url] speaking [protocol], with [token] as a bearer token.
WebSocketChannel openRelaySocket(
  Uri url, {
  required String protocol,
  required String token,
}) {
  return WebSocketChannel.connect(
    url,
    protocols: <String>[protocol, 'bearer.$token'],
  );
}

/// The native half of `relay_socket.dart`: the token in `Authorization`, which
/// `dart:io` does not carry across a redirect to another origin.
library;

import 'package:web_socket_channel/io.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

/// Open [url] speaking [protocol], with [token] as a bearer token.
WebSocketChannel openRelaySocket(
  Uri url, {
  required String protocol,
  required String token,
}) {
  return IOWebSocketChannel.connect(
    url,
    protocols: <String>[protocol],
    headers: <String, Object>{'Authorization': 'Bearer $token'},
  );
}

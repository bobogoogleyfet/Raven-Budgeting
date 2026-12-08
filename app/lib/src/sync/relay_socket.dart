/// Opening a relay's watch socket with the token, in the way each platform
/// can do it safely.
///
/// # Why there are two
///
/// A browser cannot put a header on a WebSocket, but can name subprotocols,
/// so on the web the token travels as the subprotocol `bearer.{token}`. A
/// browser does not follow a redirect on a WebSocket either, so it cannot be
/// carried anywhere else.
///
/// `dart:io` does follow one, and copies the subprotocols to wherever it
/// lands — the token with them. It drops `Authorization` once a redirect
/// leaves the origin (`_HttpClient.shouldCopyHeaderOnRedirect` in the SDK), so
/// a native client sends the token there instead, and asks for `raven.v1`
/// alone. The relay accepts either (`docs/relay.md`, *Watching*).
///
/// A conditional export, as `browser/browser.dart` does it: the native half
/// imports `dart:io`, which a page cannot use.
library;

export 'relay_socket_native.dart'
    if (dart.library.js_interop) 'relay_socket_web.dart';

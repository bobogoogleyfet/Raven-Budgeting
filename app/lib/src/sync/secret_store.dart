/// Where the sync code is kept on a phone or a computer: the operating
/// system's own store for secrets, not the database.
///
/// # Why not the database
///
/// The sync code — the pairing phrase — is the whole key to the budget's
/// mailbox on the relay: whoever has it can read everything sent through it.
/// The database is a file that gets copied: `raven backup`, a backup of the
/// computer, a phone's backup to the cloud. A secret kept in it travels with
/// every copy. The system's store does not: the Keychain on iOS and macOS,
/// Keystore-protected storage on Android, the credential store on Windows,
/// and the Secret Service (GNOME Keyring, KWallet) through libsecret on Linux.
///
/// A browser has nothing of the kind, so there is no store there and the
/// phrase stays in the database, which lives in the browser's own storage
/// (`docs/web.md`). A computer whose store cannot be used — Linux without a
/// keyring running, say — falls back to the database the same way; see
/// `RelaySync` for how the phrase is moved and never lost on the way.
///
/// # One small interface
///
/// So that tests never reach a platform channel: they hand `RelaySync` a fake
/// that keeps the value in memory, or throws.
library;

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter_secure_storage/flutter_secure_storage.dart';

/// One secret, kept somewhere better than the database.
abstract interface class SecretStore {
  /// The secret, or null when none is kept. Throws when the store cannot be
  /// used at all, which is not the same as empty.
  Future<String?> read();

  /// Keep [value], replacing what was there.
  Future<void> write(String value);

  /// Forget the secret. Fine when there is none.
  Future<void> delete();
}

/// The operating system's store, through `flutter_secure_storage`.
class SystemSecretStore implements SecretStore {
  const SystemSecretStore({this.key = 'sync.code'});

  /// The one entry this app keeps. Another only for a test that must not
  /// touch the real one.
  final String key;

  static const FlutterSecureStorage _storage = FlutterSecureStorage(
    // Readable once the phone has been unlocked after starting up, so a sync
    // under way when the screen locks still finishes; and never carried to
    // another device by a backup or iCloud Keychain — a restored phone joins
    // again, which is what the code is for.
    iOptions: IOSOptions(
      accountName: 'raven-budgeting',
      accessibility: KeychainAccessibility.first_unlock_this_device,
    ),
    // The login keychain, not the data protection keychain: the latter needs
    // the Keychain Sharing entitlement, which needs a provisioning profile,
    // which would tie every build to one Apple developer account and one Mac.
    // The app shares nothing with another app, so it has no use for it.
    mOptions: MacOsOptions(
      accountName: 'raven-budgeting',
      usesDataProtectionKeychain: false,
    ),
  );

  @override
  Future<String?> read() => _storage.read(key: key);

  @override
  Future<void> write(String value) => _storage.write(key: key, value: value);

  @override
  Future<void> delete() => _storage.delete(key: key);
}

/// The store this platform has: the system's, except in a browser, which has
/// none worth the name.
const SecretStore? platformSecretStore = kIsWeb ? null : SystemSecretStore();

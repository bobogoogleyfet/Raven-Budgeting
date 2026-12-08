/// The native half of `browser.dart`: a desktop or a phone, with a filesystem
/// and one process per app.
library;

import 'dart:io';

import 'package:path_provider/path_provider.dart';

import '../rust/frb_generated.dart';
import 'picked_file.dart';

/// Load the Rust library the ordinary way: the platform finds it beside the
/// executable, or inside the app bundle.
Future<void> startRust() => RustLib.init();

/// Nothing evicts an app's own files on a desktop or a phone.
Future<void> askToKeepStorage() async {}

/// Where the database lives, when only the platform can say.
///
/// Desktop resolves the path in Rust, from the same environment variables the
/// CLI reads, so the app and `raven` share one database — hence null.
///
/// Mobile cannot: there is no shared location to share *with*, and the
/// per-app directory is the platform's answer — obtainable only through the
/// Java `Context`, which is what `path_provider` wraps. Support rather than
/// documents: this is a database the app manages, not a file the user is
/// meant to browse to, and on iOS the documents directory is backed up and
/// user-visible in ways a SQLite file with a WAL beside it should not be.
Future<String?> appDataDirectory() async => Platform.isAndroid || Platform.isIOS
    ? (await getApplicationSupportDirectory()).path
    : null;

/// Never reached: only a page has a browser file picker. Here so the two
/// halves of the seam agree on their shape, and loud if that ever changes.
Future<PickedFile?> pickFile() =>
    throw UnsupportedError('The browser file picker exists only in a browser.');

/// Never reached: only a page is turned away for being open twice.
void reloadPage() =>
    throw UnsupportedError('Only a page can be reloaded.');

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';

import '../sync/lan_sync.dart';
import '../sync/relay_sync.dart';
import 'home_area_form.dart';
import 'settings/browser_storage_note.dart';
import 'settings/lan_sync_section.dart';
import 'settings/relay_sync_section.dart';
import 'settings/sync_section.dart';

/// Settings: the handful of answers the app asked for once and then relied on.
///
/// The home area was asked at first run and there was no way back to it, so a
/// user who moved, or who picked the wrong town in a list of four hundred, had
/// no way to correct the rate every later expense was estimated with.
///
/// Sync lives here too rather than on a destination of its own: it is a thing
/// you set up once and touch when you move a file, not somewhere you work.
/// The whole page scrolls as one — the form is embedded rather than scrolling
/// inside a scroller, because a section you cannot reach is a section that
/// does not exist.
class SettingsScreen extends StatelessWidget {
  const SettingsScreen({
    super.key,
    this.databasePath,
    this.lan,
    this.relay,
    this.browser = kIsWeb,
  });

  final String? databasePath;

  /// Whether the app is a page in a browser, where everything lives in the
  /// browser's storage and nowhere else. Injectable so a test can see the
  /// page as a browser shows it.
  final bool browser;

  /// The running local-network service, when there is one. Null in a test that
  /// is only interested in the rest of the page: the app itself always has one,
  /// because the switch that turns it on has to have something to turn on.
  final LanSync? lan;

  /// The relay service, likewise. In a browser it is the only automatic sync.
  final RelaySync? relay;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    return ListView(
      children: [
        HomeAreaForm(
          submitLabel: 'Save location',
          onSaved: () {},
          embedded: true,
        ),
        const Divider(height: 32),
        if (browser)
          const Padding(
            padding: EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: BrowserStorageNote(),
          ),
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
          child: SyncSection(
            browser: browser,
            onStandingChanged: lan?.recheckStanding,
          ),
        ),
        if (relay != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: RelaySyncSection(relay: relay!, browser: browser),
          ),
        if (lan != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: LanSyncSection(lan: lan!),
          ),
        if (databasePath != null) ...[
          const Divider(height: 32),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text('Database', style: theme.textTheme.labelMedium),
                const SizedBox(height: 4),
                SelectableText(
                  databasePath!,
                  style: theme.textTheme.bodySmall
                      ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
                ),
              ],
            ),
          ),
        ],
      ],
    );
  }
}

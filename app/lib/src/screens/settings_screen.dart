import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';

import '../sync/relay_sync.dart';
import '../sync/relay_transport.dart' show relayAddress;
import 'home_area_form.dart';
import 'settings/stores_section.dart';
import 'settings/sync_section.dart';

/// Settings: the handful of answers the app asked for once and then relied on.
///
/// The home area was asked at first run and there was no way back to it, so a
/// user who moved, or who picked the wrong town in a list of four hundred, had
/// no way to correct the rate every later expense was estimated with.
///
/// Sync lives here too rather than on a destination of its own: it is a thing
/// you set up once, not somewhere you work. What only a developer or somebody
/// running their own sync server needs — where the database is, which server
/// to use — is folded away under *Advanced* at the bottom, so that the page
/// reads as two plain sections.
///
/// The whole page scrolls as one — the form is embedded rather than scrolling
/// inside a scroller, because a section you cannot reach is a section that
/// does not exist.
class SettingsScreen extends StatelessWidget {
  const SettingsScreen({
    super.key,
    this.databasePath,
    this.relay,
    this.browser = kIsWeb,
    this.homeArea,
    this.stores,
  });

  /// The stores list, for a test with no core behind it. Null for the real
  /// one.
  final Widget? stores;

  /// The home-area form, for a test with no core behind it to give one that
  /// reads from fakes. Null for the real one.
  final Widget? homeArea;

  final String? databasePath;

  /// Whether the app is a page in a browser, where everything lives in the
  /// browser's storage and nowhere else. Injectable so a test can see the
  /// page as a browser shows it.
  final bool browser;

  /// The sync service. Null in a test that is only interested in the rest of
  /// the page: the app itself always has one.
  final RelaySync? relay;

  @override
  Widget build(BuildContext context) {
    final advanced = <Widget>[
      // A page may talk only to the server it was built with, so the address
      // cannot be changed there.
      if (relay != null && !browser) _ServerAddressTile(relay: relay!),
      if (databasePath != null)
        ListTile(
          leading: const Icon(Icons.folder_outlined),
          title: const Text('Where your data is kept'),
          subtitle: SelectableText(databasePath!),
        ),
    ];

    return ListView(
      children: [
        Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 720),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                homeArea ??
                    HomeAreaForm(
                      submitLabel: 'Save location',
                      onSaved: () {},
                      embedded: true,
                    ),
                if (relay != null)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
                    child: SyncSection(relay: relay!, browser: browser),
                  ),
                Padding(
                  padding: const EdgeInsets.fromLTRB(4, 8, 4, 0),
                  child: stores ?? const StoresSection(),
                ),
                if (advanced.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(4, 8, 4, 24),
                    child: ExpansionTile(
                      key: const Key('settings-advanced'),
                      title: const Text('Advanced'),
                      shape: const Border(),
                      collapsedShape: const Border(),
                      children: advanced,
                    ),
                  ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

/// Which sync server to use, for somebody who runs their own. Empty means the
/// one this app was built with.
class _ServerAddressTile extends StatelessWidget {
  const _ServerAddressTile({required this.relay});

  final RelaySync relay;

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<RelaySyncState>(
      valueListenable: relay.state,
      builder: (context, state, _) => ListTile(
        key: const Key('settings-server-address'),
        leading: const Icon(Icons.dns_outlined),
        title: const Text('Sync server address'),
        subtitle: Text(
          state.addressIsCustom
              ? state.address
              : state.configured
                  ? 'The one built into the app'
                  : 'Not set',
        ),
        trailing: const Icon(Icons.edit_outlined),
        onTap: () => _edit(context, state),
      ),
    );
  }

  Future<void> _edit(BuildContext context, RelaySyncState state) async {
    final chosen = await showDialog<String>(
      context: context,
      builder: (context) =>
          _AddressDialog(initial: state.addressIsCustom ? state.address : ''),
    );
    if (chosen == null) return;
    try {
      await relay.setAddress(chosen);
    } catch (_) {
      if (context.mounted) {
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(
          const SnackBar(content: Text('That address couldn’t be saved.')),
        );
      }
    }
  }
}

class _AddressDialog extends StatefulWidget {
  const _AddressDialog({required this.initial});

  final String initial;

  @override
  State<_AddressDialog> createState() => _AddressDialogState();
}

class _AddressDialogState extends State<_AddressDialog> {
  late final TextEditingController _text =
      TextEditingController(text: widget.initial);
  String? _error;

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  void _save() {
    final text = _text.text.trim();
    if (text.isNotEmpty && relayAddress(text) == null) {
      setState(() => _error = 'That doesn’t look right. It should start with '
          'https://');
      return;
    }
    Navigator.of(context).pop(text);
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: const Text('Sync server address'),
      content: TextField(
        key: const Key('settings-server-address-field'),
        controller: _text,
        autocorrect: false,
        keyboardType: TextInputType.url,
        onSubmitted: (_) => _save(),
        decoration: InputDecoration(
          hintText: 'https://sync.example.com',
          helperText: 'Leave empty to use the one built into the app.',
          helperMaxLines: 2,
          errorText: _error,
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(onPressed: _save, child: const Text('Save')),
      ],
    );
  }
}

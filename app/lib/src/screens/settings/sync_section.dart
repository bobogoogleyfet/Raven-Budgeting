import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../api.dart' show PeerSummary;
import '../../sync/relay_sync.dart';
import 'sync_wording.dart';

/// Settings → Sync: keeping every device's budget the same, automatically.
///
/// # Two buttons, and then nothing
///
/// The device with the budget presses *Set up sync* and is shown the sync
/// code — six words. A new device presses *Join with a sync code* and types
/// them. From then on both sync on their own, and this section only says how
/// that is going, in one line.
///
/// # Plain words
///
/// Everything this section says is in `sync_wording.dart`, written for
/// somebody who does not know what a server is. The service's own sentences
/// are for debugging and never shown; the kind of trouble
/// ([RelaySyncState.trouble]) decides what is said.
///
/// # The sync code is a password for the budget
///
/// On the relay the six words alone open the budget, so they are ones this
/// app made, never typed in. They are shown when made, large and copyable, and
/// after that only behind a tap. They are never in this widget's fields
/// beyond the moment they are on screen.
///
/// # The server password is never kept
///
/// It is asked for each time the server needs it — setting up with a new
/// code, or after the server forgot a sync nobody used for 180 days — sent
/// with that one request, and cleared from the box once it has worked.
class SyncSection extends StatefulWidget {
  const SyncSection({
    super.key,
    required this.relay,
    this.browser = kIsWeb,
  });

  /// The service, which outlives this widget: it has to keep syncing while
  /// somebody is entering an expense.
  final RelaySync relay;

  /// In a browser the data can be erased by the browser, which is said; and
  /// the server's address cannot be changed.
  final bool browser;

  @override
  State<SyncSection> createState() => _SyncSectionState();
}

/// What a server password is for.
enum _Claim { setUp, addDevice }

/// What the section is in the middle of, beyond what the service says.
enum _Step {
  /// Nothing: the off buttons, or the on status.
  none,

  /// Asking for the server password, to set up sync or to add a device:
  /// see [_SyncSectionState._claimFor].
  password,

  /// Asking for the six words.
  join,

  /// Saying how to add a device, the code behind a tap.
  addDevice,

  /// Showing the code.
  code,
}

class _SyncSectionState extends State<SyncSection> {
  final TextEditingController _password = TextEditingController();
  final TextEditingController _code = TextEditingController();

  _Step _step = _Step.none;
  bool _busy = false;
  bool _showPassword = false;

  /// What the server password is being asked for: setting up sync, or
  /// adding a device to a sync the server has since forgotten.
  _Claim _claimFor = _Claim.setUp;

  /// Whether the password is asked for because the server turned this
  /// device away without one, which is said above the box.
  bool _setUpAgain = false;

  /// The six words, only while they are on screen.
  String? _shown;

  /// What went wrong with the last button, in plain words.
  String? _error;

  /// Redraws "synced 3 minutes ago" while it is on screen.
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _tick = Timer.periodic(const Duration(seconds: 30), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void dispose() {
    _tick?.cancel();
    _password.dispose();
    _code.dispose();
    super.dispose();
  }

  RelaySync get _relay => widget.relay;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ValueListenableBuilder<RelaySyncState>(
      valueListenable: _relay.state,
      builder: (context, state, _) {
        return Card.outlined(
          margin: EdgeInsets.zero,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(20, 20, 20, 20),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    Icon(Icons.sync, color: theme.colorScheme.primary),
                    const SizedBox(width: 12),
                    Text('Sync', style: theme.textTheme.titleLarge),
                  ],
                ),
                const SizedBox(height: 8),
                Text(
                  syncSummary,
                  style: theme.textTheme.bodyMedium
                      ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
                ),
                if (widget.browser) ...[
                  const SizedBox(height: 16),
                  _BrowserNote(theme: theme),
                ],
                const SizedBox(height: 24),
                ..._body(theme, state),
                // A step with a box to type in says what is wrong under the
                // box instead.
                if (_error != null &&
                    _step != _Step.password &&
                    _step != _Step.join) ...[
                  const SizedBox(height: 16),
                  _Message(
                    key: const Key('sync-error'),
                    text: _error!,
                    error: true,
                  ),
                ],
              ],
            ),
          ),
        );
      },
    );
  }

  List<Widget> _body(ThemeData theme, RelaySyncState state) {
    if (!state.configured) {
      return [
        const _Message(key: Key('sync-unavailable'), text: syncUnavailable),
      ];
    }
    switch (_step) {
      case _Step.password:
        return _passwordStep(theme);
      case _Step.join:
        return _joinStep(theme);
      case _Step.addDevice:
        return _addDeviceStep(theme);
      case _Step.code:
        return _codeStep(theme);
      case _Step.none:
        return state.enabled ? _on(theme, state) : _off(theme, state);
    }
  }

  // ------------------------------------------------------------- the steps

  List<Widget> _off(ThemeData theme, RelaySyncState state) {
    final trouble = state.trouble;
    return [
      if (trouble != null) ...[
        _Message(
          text: troubleWords(trouble, state, browser: widget.browser),
          error: true,
        ),
        const SizedBox(height: 16),
      ],
      FilledButton.icon(
        key: const Key('sync-set-up'),
        onPressed: _busy ? null : () => _setUp(state),
        icon: _busy
            ? const _Spinner()
            : const Icon(Icons.add_circle_outline),
        label: const Text('Set up sync'),
      ),
      const SizedBox(height: 12),
      OutlinedButton.icon(
        key: const Key('sync-join'),
        onPressed: _busy ? null : _beginJoin,
        icon: const Icon(Icons.login),
        label: const Text('Join with a sync code'),
      ),
      const SizedBox(height: 12),
      Text(
        syncOffHint,
        textAlign: TextAlign.center,
        style: theme.textTheme.bodySmall
            ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
      ),
    ];
  }

  List<Widget> _passwordStep(ThemeData theme) {
    return [
      Text(
        _claimFor == _Claim.setUp ? 'Set up sync' : 'Add another device',
        style: theme.textTheme.titleMedium,
      ),
      if (_setUpAgain) ...[
        const SizedBox(height: 4),
        Text(
          syncSetUpAgain,
          key: const Key('sync-set-up-again'),
          style: theme.textTheme.bodyMedium
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
        ),
      ],
      const SizedBox(height: 16),
      TextField(
        key: const Key('sync-password'),
        controller: _password,
        obscureText: !_showPassword,
        autocorrect: false,
        enableSuggestions: false,
        onSubmitted: (_) => _claim(),
        decoration: InputDecoration(
          labelText: 'Server password',
          helperText: syncPasswordHelper,
          helperMaxLines: 3,
          errorText: _error,
          errorMaxLines: 4,
          border: const OutlineInputBorder(),
          suffixIcon: IconButton(
            tooltip: _showPassword ? 'Hide password' : 'Show password',
            icon: Icon(_showPassword ? Icons.visibility_off : Icons.visibility),
            onPressed: () => setState(() => _showPassword = !_showPassword),
          ),
        ),
      ),
      const SizedBox(height: 20),
      _Buttons(
        primary: FilledButton(
          key: const Key('sync-set-up-confirm'),
          onPressed: _busy ? null : _claim,
          child: _busy ? const _Spinner() : const Text('Continue'),
        ),
        secondary: TextButton(
          onPressed: _busy ? null : _cancel,
          child: const Text('Cancel'),
        ),
      ),
    ];
  }

  List<Widget> _joinStep(ThemeData theme) {
    return [
      Text('Join with a sync code', style: theme.textTheme.titleMedium),
      const SizedBox(height: 4),
      Text(
        syncJoinHelp,
        style: theme.textTheme.bodyMedium
            ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
      ),
      const SizedBox(height: 16),
      TextField(
        key: const Key('sync-code-field'),
        controller: _code,
        autocorrect: false,
        enableSuggestions: false,
        minLines: 1,
        maxLines: 3,
        textInputAction: TextInputAction.done,
        onSubmitted: (_) => _join(),
        decoration: InputDecoration(
          labelText: 'Sync code',
          hintText: 'six words, like: apple river …',
          border: const OutlineInputBorder(),
          errorText: _error,
          errorMaxLines: 4,
        ),
      ),
      const SizedBox(height: 20),
      _Buttons(
        primary: FilledButton(
          key: const Key('sync-join-confirm'),
          onPressed: _busy ? null : _join,
          child: _busy ? const _Spinner() : const Text('Join'),
        ),
        secondary: TextButton(
          onPressed: _busy ? null : _cancel,
          child: const Text('Cancel'),
        ),
      ),
    ];
  }

  List<Widget> _addDeviceStep(ThemeData theme) {
    return [
      Text('Add another device', style: theme.textTheme.titleMedium),
      const SizedBox(height: 4),
      Text(
        syncAddDeviceHelp,
        style: theme.textTheme.bodyMedium
            ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
      ),
      const SizedBox(height: 20),
      _Buttons(
        primary: FilledButton.icon(
          key: const Key('sync-show-code'),
          onPressed: _busy ? null : _showCode,
          icon: const Icon(Icons.visibility),
          label: const Text('Show sync code'),
        ),
        secondary: TextButton(
          key: const Key('sync-add-done'),
          onPressed: _done,
          child: const Text('Done'),
        ),
      ),
    ];
  }

  List<Widget> _codeStep(ThemeData theme) {
    final scheme = theme.colorScheme;
    final words = _shown!.split(RegExp(r'[\s-]+'));
    return [
      Text('Your sync code', style: theme.textTheme.titleMedium),
      const SizedBox(height: 12),
      Container(
        key: const Key('sync-code-card'),
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 16),
        decoration: BoxDecoration(
          color: scheme.secondaryContainer,
          borderRadius: BorderRadius.circular(16),
        ),
        child: _CodeWords(words: words, theme: theme),
      ),
      const SizedBox(height: 12),
      Text(
        syncCodeHelp,
        style: theme.textTheme.bodyMedium
            ?.copyWith(color: scheme.onSurfaceVariant),
      ),
      const SizedBox(height: 20),
      _Buttons(
        primary: FilledButton(
          key: const Key('sync-code-done'),
          onPressed: _done,
          child: const Text('Done'),
        ),
        secondary: OutlinedButton.icon(
          key: const Key('sync-copy'),
          onPressed: () => _copy(words.join(' ')),
          icon: const Icon(Icons.copy, size: 18),
          label: const Text('Copy'),
        ),
      ),
    ];
  }

  List<Widget> _on(ThemeData theme, RelaySyncState state) {
    final devices = orderedDevices(state.devices);
    return [
      _Status(state: state, browser: widget.browser),
      if (devices.isNotEmpty) ...[
        const SizedBox(height: 24),
        Text('Your devices', style: theme.textTheme.titleSmall),
        const SizedBox(height: 4),
        _DeviceTile(
          key: const Key('sync-this-device'),
          name: 'This device',
          detail: state.lastSyncAt == null
              ? 'Not synced yet'
              : 'Last synced ${timeAgo(state.lastSyncAt!)}',
          icon: switch (theme.platform) {
            TargetPlatform.android || TargetPlatform.iOS => Icons.smartphone,
            _ => Icons.computer,
          },
        ),
        for (final (i, device) in devices.indexed)
          _DeviceTile(
            key: Key('sync-device-${device.device}'),
            name: 'Other device ${i + 1}',
            detail: _lastSynced(device),
            icon: Icons.devices_other,
            problem: state.peerTroubles.containsKey(device.device),
            removable: true,
            menuKey: Key('sync-device-menu-${device.device}'),
            onRemove: _busy
                ? null
                : () => _remove(device.device, 'Other device ${i + 1}'),
          ),
      ],
      const SizedBox(height: 24),
      _Buttons(
        primary: state.halted
            ? FilledButton(
                key: const Key('sync-retry'),
                onPressed: _busy ? null : _relay.retry,
                child: const Text('Try again'),
              )
            : FilledButton.tonalIcon(
                key: const Key('sync-add-device'),
                onPressed: _busy ? null : _addDevice,
                icon: _busy ? const _Spinner() : const Icon(Icons.add),
                label: const Text('Add another device'),
              ),
        secondary: TextButton(
          key: const Key('sync-off'),
          onPressed: _busy ? null : _turnOff,
          child: const Text('Turn off sync'),
        ),
      ),
    ];
  }

  static String _lastSynced(PeerSummary device) {
    final heard = device.lastReceived;
    return heard == null ? 'Hasn’t synced yet' : 'Last synced ${timeAgo(heard)}';
  }

  // --------------------------------------------------------------- actions

  Future<void> _run(Future<void> Function() work) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await work();
    } catch (error) {
      if (mounted) {
        setState(() => _error = errorWords(error, browser: widget.browser));
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _cancel() => setState(() {
        _step = _Step.none;
        _password.clear();
        _code.clear();
        _error = null;
        _setUpAgain = false;
      });

  void _done() => setState(() {
        _step = _Step.none;
        _shown = null;
        _error = null;
      });

  void _say(String what) {
    ScaffoldMessenger.maybeOf(context)
        ?.showSnackBar(SnackBar(content: Text(what)));
  }

  /// Ask for the server password, for [claim].
  void _askPassword(_Claim claim, {bool again = false}) => setState(() {
        _claimFor = claim;
        _setUpAgain = again;
        _step = _Step.password;
        _error = null;
      });

  /// The server password is never kept on this device, so it is asked for
  /// whenever the server needs it: always for a new sync code, which needs a
  /// new place on the server; and for a device that has been in a group
  /// before, only when the server says it has forgotten that group.
  Future<void> _setUp(RelaySyncState state) async {
    if (state.storedPhrase != StoredPhrase.generated) {
      _askPassword(_Claim.setUp);
      return;
    }
    await _run(() async {
      try {
        _showFresh(await _relay.start());
      } on Object catch (error) {
        if (!_needsPassword(error)) rethrow;
        _askPassword(_Claim.setUp, again: true);
      }
    });
  }

  /// Whether the server turned a request away for want of the password.
  static bool _needsPassword(Object error) {
    final trouble = troubleOf(error);
    return trouble == SyncTrouble.notAccepted ||
        trouble == SyncTrouble.wrongPassword;
  }

  /// Continue, on the password step: the password goes with this one
  /// request and is cleared from the box once it has worked.
  Future<void> _claim() => _run(() async {
        final password = _password.text;
        if (password.trim().isEmpty) {
          setState(() => _error = 'Type the server password.');
          return;
        }
        switch (_claimFor) {
          case _Claim.setUp:
            _showFresh(await _relay.start(claimKey: password));
          case _Claim.addDevice:
            await _relay.invite(claimKey: password);
            if (mounted) setState(() => _step = _Step.addDevice);
        }
        _password.clear();
        _setUpAgain = false;
      });

  void _showFresh(String code) {
    if (!mounted) return;
    setState(() {
      _shown = code;
      _step = _Step.code;
    });
  }

  /// Asked before the box is even shown: a device with a budget of its own is
  /// told what joining would cost it, not offered a field to type into first.
  Future<void> _beginJoin() => _run(() async {
        final refusal = await _relay.loadRefusal();
        if (!mounted) return;
        if (refusal != null) {
          setState(() => _error = joinRefusalWords(refusal));
          return;
        }
        setState(() => _step = _Step.join);
      });

  Future<void> _join() => _run(() async {
        if (_code.text.trim().isEmpty) {
          setState(() => _error = syncJoinHelp);
          return;
        }
        await _relay.join(_code.text);
        if (!mounted) return;
        setState(() {
          _step = _Step.none;
          _code.clear();
        });
        _say('Joined. Your budget is now on this device.');
      });

  /// Needs no password: the server already knows this sync. Unless it has
  /// forgotten it, after 180 days with nothing synced, when the password is
  /// asked for and the same code set up again.
  Future<void> _addDevice() => _run(() async {
        try {
          await _relay.invite();
        } on Object catch (error) {
          if (troubleOf(error) != SyncTrouble.notAccepted) rethrow;
          _askPassword(_Claim.addDevice, again: true);
          return;
        }
        if (mounted) setState(() => _step = _Step.addDevice);
      });

  Future<void> _showCode() => _run(() async {
        final code = await _relay.revealPhrase();
        if (code != null) _showFresh(code);
      });

  void _copy(String words) {
    unawaited(Clipboard.setData(ClipboardData(text: words)));
    _say('Copied. Only paste it on your other device.');
  }

  Future<void> _turnOff() async {
    final sure = await _confirm(
      title: 'Turn off sync?',
      body: syncTurnOffWarning,
      action: 'Turn off',
      key: const Key('sync-off-confirm'),
    );
    if (!sure) return;
    await _run(_relay.turnOff);
  }

  Future<void> _remove(String device, String name) async {
    final sure = await _confirm(
      title: 'Remove $name?',
      body: syncRemoveWarning,
      action: 'Remove',
      key: const Key('sync-remove-confirm'),
    );
    if (!sure) return;
    await _run(() async {
      await _relay.forgetDevice(device);
      _say('Removed $name.');
    });
  }

  Future<bool> _confirm({
    required String title,
    required String body,
    required String action,
    required Key key,
  }) async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(title),
        content: Text(body),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: key,
            onPressed: () => Navigator.of(context).pop(true),
            child: Text(action),
          ),
        ],
      ),
    );
    return sure ?? false;
  }
}

// ------------------------------------------------------------------ pieces

/// The one line that says how sync is going.
class _Status extends StatelessWidget {
  const _Status({required this.state, required this.browser});

  final RelaySyncState state;
  final bool browser;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final trouble = state.trouble ?? (state.halted ? SyncTrouble.notAccepted : null);
    final unreachable =
        trouble == SyncTrouble.offline || trouble == SyncTrouble.serverTrouble;

    final IconData icon;
    final String text;
    Color background = scheme.surfaceContainerHigh;
    Color foreground = scheme.onSurface;
    Color iconColor = scheme.primary;
    if (trouble != null && !unreachable) {
      icon = Icons.error_outline;
      text = troubleWords(trouble, state, browser: browser);
      background = scheme.errorContainer;
      foreground = scheme.onErrorContainer;
      iconColor = scheme.onErrorContainer;
    } else if (unreachable) {
      icon = Icons.cloud_off_outlined;
      text = syncCantReach;
      iconColor = scheme.onSurfaceVariant;
    } else if (state.syncing || state.lastSyncAt == null) {
      icon = Icons.sync;
      text = 'Syncing…';
    } else {
      icon = Icons.check_circle;
      text = 'Up to date · synced ${timeAgo(state.lastSyncAt!)}';
    }

    return Semantics(
      liveRegion: true,
      child: Container(
        key: const Key('sync-status'),
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
        decoration: BoxDecoration(
          color: background,
          borderRadius: BorderRadius.circular(12),
        ),
        child: Row(
          children: [
            Icon(icon, color: iconColor),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                text,
                style: theme.textTheme.bodyLarge?.copyWith(color: foreground),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _DeviceTile extends StatelessWidget {
  const _DeviceTile({
    super.key,
    required this.name,
    required this.detail,
    required this.icon,
    this.problem = false,
    this.removable = false,
    this.menuKey,
    this.onRemove,
  });

  final String name;
  final String detail;
  final IconData icon;
  final bool problem;
  final bool removable;
  final Key? menuKey;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return ListTile(
      contentPadding: EdgeInsets.zero,
      leading: Icon(
        problem ? Icons.error_outline : icon,
        color: problem ? scheme.error : scheme.onSurfaceVariant,
      ),
      title: Text(name),
      subtitle: Text(detail),
      trailing: !removable
          ? null
          : PopupMenuButton<void>(
              key: menuKey,
              tooltip: 'Options for $name',
              enabled: onRemove != null,
              itemBuilder: (context) => [
                PopupMenuItem<void>(
                  onTap: onRemove,
                  child: const ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Icon(Icons.remove_circle_outline),
                    title: Text('Remove'),
                  ),
                ),
              ],
            ),
    );
  }
}

/// The six words, numbered, in two columns of three: easy to read out, and
/// easy to type one at a time.
class _CodeWords extends StatelessWidget {
  const _CodeWords({required this.words, required this.theme});

  final List<String> words;
  final ThemeData theme;

  @override
  Widget build(BuildContext context) {
    final scheme = theme.colorScheme;
    final half = (words.length + 1) ~/ 2;
    Widget column(int from, int to) => Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (var i = from; i < to && i < words.length; i++)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 4),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.baseline,
                    textBaseline: TextBaseline.alphabetic,
                    children: [
                      SizedBox(
                        width: 24,
                        child: Text(
                          '${i + 1}',
                          style: theme.textTheme.bodyMedium?.copyWith(
                            color: scheme.onSecondaryContainer
                                .withValues(alpha: 0.7),
                          ),
                        ),
                      ),
                      Flexible(
                        child: Text(
                          words[i],
                          style: theme.textTheme.titleLarge?.copyWith(
                            color: scheme.onSecondaryContainer,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                      ),
                    ],
                  ),
                ),
            ],
          ),
        );
    return Semantics(
      label: 'Sync code: ${words.join(' ')}',
      excludeSemantics: true,
      child: Row(
        key: const Key('sync-code-words'),
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [column(0, half), const SizedBox(width: 12), column(half, words.length)],
      ),
    );
  }
}

/// A primary and a secondary button, side by side, never more.
class _Buttons extends StatelessWidget {
  const _Buttons({required this.primary, required this.secondary});

  final Widget primary;
  final Widget secondary;

  @override
  Widget build(BuildContext context) {
    return Wrap(
      spacing: 8,
      runSpacing: 8,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [primary, secondary],
    );
  }
}

/// A sentence that matters: a problem, or why something cannot be done.
class _Message extends StatelessWidget {
  const _Message({super.key, required this.text, this.error = false});

  final String text;
  final bool error;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return Semantics(
      liveRegion: true,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(
            error ? Icons.error_outline : Icons.info_outline,
            size: 20,
            color: error ? scheme.error : scheme.onSurfaceVariant,
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Text(
              text,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: error ? scheme.error : scheme.onSurfaceVariant,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// A browser can throw its storage away without asking: said once, briefly.
class _BrowserNote extends StatelessWidget {
  const _BrowserNote({required this.theme});

  final ThemeData theme;

  @override
  Widget build(BuildContext context) {
    final scheme = theme.colorScheme;
    return Container(
      key: const Key('sync-browser-note'),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: scheme.tertiaryContainer,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(Icons.warning_amber_rounded,
              size: 20, color: scheme.onTertiaryContainer),
          const SizedBox(width: 12),
          Expanded(
            child: Text(
              syncBrowserNote,
              style: theme.textTheme.bodyMedium
                  ?.copyWith(color: scheme.onTertiaryContainer),
            ),
          ),
        ],
      ),
    );
  }
}

class _Spinner extends StatelessWidget {
  const _Spinner();

  @override
  Widget build(BuildContext context) => const SizedBox.square(
        dimension: 18,
        child: CircularProgressIndicator(strokeWidth: 2),
      );
}

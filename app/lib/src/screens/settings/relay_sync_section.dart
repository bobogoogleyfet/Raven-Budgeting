import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../../api.dart' show PeerSummary;
import '../../sync/relay_sync.dart';
import 'import_outcome.dart';
import 'phrase_field.dart';

/// Keeping up with the other devices through the relay, wherever they are.
///
/// # Two buttons, and then nothing
///
/// The device with the books presses *Start syncing online* and is shown a
/// phrase. The new device presses *Join with a phrase* and types it. From
/// then on both sync on their own — on opening, on a change, when the relay
/// rings — and this section only says how that is going.
///
/// # The phrase is a password for the books
///
/// On a relay the phrase alone opens the mailbox, so it is one this app made,
/// never one somebody typed in. It is shown once, when it is made, large and
/// copyable because it has to be carried to another device; after that it is
/// shown again only to somebody who taps for it. It is never in this
/// section's state, which is rebuilt and printed by every debugging tool.
///
/// # The phrase is the Wi-Fi's too
///
/// A device belongs to one sync group, so there is one stored phrase. Starting
/// online sync where a phrase was typed for the Wi-Fi replaces it with a
/// generated one, and the devices paired over the Wi-Fi then need the new one
/// — which is said before it happens, not after.
class RelaySyncSection extends StatefulWidget {
  const RelaySyncSection({
    super.key,
    required this.relay,
    this.browser = kIsWeb,
  });

  /// The service, which outlives this widget: it has to keep syncing while
  /// somebody is entering an expense.
  final RelaySync relay;

  /// In a browser the page's own policy allows only the relay it was built
  /// for, so the address cannot be changed here.
  final bool browser;

  @override
  State<RelaySyncSection> createState() => _RelaySyncSectionState();
}

enum _Mode { idle, starting, joining }

class _RelaySyncSectionState extends State<RelaySyncSection> {
  final TextEditingController _key = TextEditingController();
  final TextEditingController _phrase = TextEditingController();

  _Mode _mode = _Mode.idle;
  bool _busy = false;
  bool _showKey = false;
  bool _showTyped = false;

  /// The phrase on screen, when somebody has just been given it or asked to
  /// see it. Cleared as soon as they are done.
  String? _shown;

  /// Whether [_shown] was made just now, which changes what is said about it.
  bool _justMade = false;

  /// The outcome of the last button, in a sentence.
  String? _note;
  bool _noteFailed = false;

  /// Redraws "last synced 3 minutes ago" while it is on screen.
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
    _key.dispose();
    _phrase.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() work) async {
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      await work();
    } catch (error) {
      if (mounted) {
        setState(() {
          _note = '$error';
          _noteFailed = true;
        });
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _say(String what, {bool failed = false}) {
    setState(() {
      _note = what;
      _noteFailed = failed;
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final quiet = theme.textTheme.bodySmall
        ?.copyWith(color: theme.colorScheme.onSurfaceVariant);

    return ValueListenableBuilder<RelaySyncState>(
      valueListenable: widget.relay.state,
      builder: (context, state, _) {
        return Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text('Online', style: theme.textTheme.titleSmall),
            const SizedBox(height: 4),
            Text(
              'Keeps your devices up to date wherever they are, through a '
              'relay the owner of these books runs. What goes through it is '
              'sealed with the phrase before it leaves this device; the relay '
              'sees only scrambled bytes, which devices they are for, how big '
              'they are and when.',
              style: quiet,
            ),
            const SizedBox(height: 12),
            if (!state.configured)
              ..._notConfigured(theme, quiet)
            else if (state.enabled)
              ..._on(theme, quiet, state)
            else
              ..._off(theme, quiet, state),
            if (_shown != null) ..._phraseCard(theme),
            if (_note != null) ...[
              const SizedBox(height: 12),
              Semantics(
                liveRegion: true,
                child: Text(
                  _note!,
                  key: const Key('relay-note'),
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: _noteFailed
                        ? theme.colorScheme.error
                        : theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ),
            ],
            if (state.configured && !widget.browser) ...[
              const SizedBox(height: 8),
              TextButton(
                key: const Key('relay-address'),
                onPressed: _busy ? null : () => _editAddress(context, state),
                child: Text(
                  state.addressIsCustom
                      ? 'Relay: ${state.address}'
                      : 'Use a different relay…',
                ),
              ),
            ],
          ],
        );
      },
    );
  }

  // ------------------------------------------------------------ the states

  List<Widget> _notConfigured(ThemeData theme, TextStyle? quiet) {
    return [
      Text(
        'Sync online isn’t set up for this build: it was made without a '
        'relay address.',
        key: const Key('relay-not-configured'),
        style: theme.textTheme.bodyMedium,
      ),
      if (!widget.browser) ...[
        const SizedBox(height: 4),
        Text(
          'If you run a relay of your own (see relay/README.md), give its '
          'address here.',
          style: quiet,
        ),
        const SizedBox(height: 8),
        OutlinedButton(
          key: const Key('relay-set-address'),
          onPressed: _busy
              ? null
              : () => _editAddress(context, widget.relay.state.value),
          child: const Text('Set relay address'),
        ),
      ],
    ];
  }

  List<Widget> _off(ThemeData theme, TextStyle? quiet, RelaySyncState state) {
    switch (_mode) {
      case _Mode.idle:
        return [
          if (state.problem != null) ..._problem(theme, state.problem!),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              FilledButton(
                key: const Key('relay-start'),
                onPressed: _busy
                    ? null
                    : () => setState(() {
                          _mode = _Mode.starting;
                          _note = null;
                        }),
                child: const Text('Start syncing online'),
              ),
              OutlinedButton(
                key: const Key('relay-join'),
                onPressed: _busy ? null : _beginJoin,
                child: const Text('Join with a phrase'),
              ),
            ],
          ),
          const SizedBox(height: 4),
          Text(
            'Start on the device that has your records. Join on a new one, '
            'with the phrase the first device shows you.',
            style: quiet,
          ),
        ];
      case _Mode.starting:
        return [
          if (state.storedPhrase == StoredPhrase.typed)
            _warning(
              theme,
              'This device has a phrase typed in for Wi-Fi sync. Online sync '
              'needs one this app makes, so it will be replaced, and devices '
              'paired over Wi-Fi will need the new phrase too.',
            ),
          if (state.hasKey)
            Text(
              'The relay key is already kept on this device.',
              style: quiet,
            )
          else
            phraseField(
              fieldKey: const Key('relay-key'),
              controller: _key,
              label: 'Relay key',
              shown: _showKey,
              onToggle: () => setState(() => _showKey = !_showKey),
              helper: 'The CLAIM_KEY set on the relay when it was deployed '
                  '(npx wrangler secret put CLAIM_KEY). Only this device needs '
                  'it, to open a mailbox for your books; it is kept here and '
                  'never shown again.',
            ),
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            children: [
              FilledButton(
                key: const Key('relay-start-confirm'),
                onPressed: _busy ? null : _start,
                child: const Text('Start'),
              ),
              TextButton(
                onPressed: _busy ? null : _cancel,
                child: const Text('Cancel'),
              ),
            ],
          ),
        ];
      case _Mode.joining:
        return [
          Text(
            'Joining replaces everything on this device with the records of '
            'the device that started online sync.',
            style: quiet,
          ),
          const SizedBox(height: 8),
          phraseField(
            fieldKey: const Key('relay-phrase'),
            controller: _phrase,
            label: 'Phrase',
            shown: _showTyped,
            onToggle: () => setState(() => _showTyped = !_showTyped),
            helper: 'The six words shown on the other device. Capitals and '
                'spaces do not matter.',
          ),
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            children: [
              FilledButton(
                key: const Key('relay-join-confirm'),
                onPressed: _busy ? null : _join,
                child: const Text('Join'),
              ),
              TextButton(
                onPressed: _busy ? null : _cancel,
                child: const Text('Cancel'),
              ),
            ],
          ),
        ];
    }
  }

  List<Widget> _on(ThemeData theme, TextStyle? quiet, RelaySyncState state) {
    return [
      Row(
        children: [
          Icon(
            state.problem != null
                ? Icons.sync_problem
                : state.connected
                    ? Icons.cloud_done_outlined
                    : Icons.cloud_queue,
            size: 20,
            color: state.problem != null
                ? theme.colorScheme.error
                : theme.colorScheme.onSurfaceVariant,
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              _status(state),
              key: const Key('relay-status'),
              style: theme.textTheme.bodyMedium,
            ),
          ),
        ],
      ),
      if (state.problem != null) ..._problem(theme, state.problem!),
      if (state.lastApplied?.somethingIsMissing ?? false)
        ...importOutcome(theme, state.lastApplied!),
      const SizedBox(height: 12),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          if (state.halted)
            FilledButton(
              key: const Key('relay-retry'),
              onPressed: _busy ? null : widget.relay.retry,
              child: const Text('Try again'),
            ),
          OutlinedButton(
            key: const Key('relay-invite'),
            onPressed: _busy
                ? null
                : () => _run(() async {
                      await widget.relay.invite();
                      _say(
                        'Offered on the relay for the next 7 days. On the new '
                        'device, choose Join with a phrase.',
                      );
                    }),
            child: const Text('Invite another device'),
          ),
          OutlinedButton(
            key: const Key('relay-show-phrase'),
            onPressed: _busy
                ? null
                : _shown != null
                    ? _hidePhrase
                    : () => _run(() async {
                          final phrase = await widget.relay.revealPhrase();
                          if (!mounted) return;
                          setState(() {
                            _shown = phrase;
                            _justMade = false;
                          });
                        }),
            child: Text(_shown != null ? 'Hide phrase' : 'Show phrase'),
          ),
          TextButton(
            key: const Key('relay-off'),
            onPressed: _busy
                ? null
                : () => _run(() async {
                      await widget.relay.turnOff();
                      _hidePhrase();
                    }),
            child: const Text('Turn off'),
          ),
        ],
      ),
      ..._devices(theme, quiet, state),
    ];
  }

  /// The other devices, when each was last heard from and sent to, and a way
  /// to stop syncing with one that is gone.
  List<Widget> _devices(ThemeData theme, TextStyle? quiet, RelaySyncState state) {
    final me = state.thisDevice;
    return [
      const SizedBox(height: 16),
      Text('Devices', style: theme.textTheme.titleSmall),
      if (me != null) ...[
        const SizedBox(height: 4),
        Text(
          'This device is ‘${shortDevice(me)}’.',
          key: const Key('relay-this-device'),
          style: quiet,
        ),
      ],
      if (state.devices.isEmpty) ...[
        const SizedBox(height: 4),
        Text(
          'No other devices yet. Invite another device to add one.',
          key: const Key('relay-no-devices'),
          style: quiet,
        ),
      ],
      for (final device in state.devices)
        ListTile(
          key: Key('relay-device-${device.device}'),
          contentPadding: EdgeInsets.zero,
          leading: Icon(
            state.peerProblems.containsKey(device.device)
                ? Icons.sync_problem
                : Icons.devices_other,
            color: state.peerProblems.containsKey(device.device)
                ? theme.colorScheme.error
                : theme.colorScheme.onSurfaceVariant,
          ),
          title: Text('Device ‘${shortDevice(device.device)}’'),
          subtitle: Text(_heard(device)),
          trailing: TextButton(
            key: Key('relay-forget-${device.device}'),
            onPressed: _busy ? null : () => _forget(context, device.device),
            child: const Text('Forget'),
          ),
        ),
    ];
  }

  static String _heard(PeerSummary device) {
    final received = device.lastReceived;
    final sent = device.lastSent;
    return '${received == null ? 'Not heard from yet' : 'Last heard from ${_ago(received)}'}'
        ' · ${sent == null ? 'nothing sent yet' : 'last sent to ${_ago(sent)}'}';
  }

  List<Widget> _phraseCard(ThemeData theme) {
    final scheme = theme.colorScheme;
    return [
      const SizedBox(height: 16),
      Card(
        key: const Key('relay-phrase-card'),
        margin: EdgeInsets.zero,
        color: scheme.secondaryContainer,
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                _justMade ? 'Your sync phrase' : 'The sync phrase',
                style: theme.textTheme.titleSmall
                    ?.copyWith(color: scheme.onSecondaryContainer),
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(
                    child: SelectableText(
                      _shown!,
                      key: const Key('relay-phrase-text'),
                      style: theme.textTheme.headlineSmall?.copyWith(
                        color: scheme.onSecondaryContainer,
                        fontFamily: 'monospace',
                      ),
                    ),
                  ),
                  IconButton(
                    tooltip: 'Copy the phrase',
                    icon: const Icon(Icons.copy),
                    onPressed: () {
                      unawaited(Clipboard.setData(ClipboardData(text: _shown!)));
                      _say('Copied. Paste it only into the other device.');
                    },
                  ),
                ],
              ),
              const SizedBox(height: 8),
              Text(
                'This is a password for your books: anyone who has it can '
                'read them from the relay. On the new device, choose Join '
                'with a phrase and type it in. '
                '${_justMade ? 'It is shown here once; Show phrase brings it back if you need it again.' : ''}',
                style: theme.textTheme.bodySmall
                    ?.copyWith(color: scheme.onSecondaryContainer),
              ),
              const SizedBox(height: 8),
              Align(
                alignment: Alignment.centerRight,
                child: TextButton(
                  key: const Key('relay-phrase-done'),
                  onPressed: _hidePhrase,
                  child: const Text('Done'),
                ),
              ),
            ],
          ),
        ),
      ),
    ];
  }

  List<Widget> _problem(ThemeData theme, String problem) => [
        const SizedBox(height: 8),
        Semantics(
          liveRegion: true,
          child: Text(
            problem,
            key: const Key('relay-problem'),
            style: theme.textTheme.bodyMedium
                ?.copyWith(color: theme.colorScheme.error),
          ),
        ),
        const SizedBox(height: 8),
      ];

  Widget _warning(ThemeData theme, String text) => Padding(
        padding: const EdgeInsets.only(bottom: 12),
        child: Card(
          key: const Key('relay-replaces-phrase'),
          margin: EdgeInsets.zero,
          color: theme.colorScheme.tertiaryContainer,
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Text(
              text,
              style: theme.textTheme.bodySmall
                  ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
            ),
          ),
        ),
      );

  // --------------------------------------------------------------- actions

  void _cancel() => setState(() {
        _mode = _Mode.idle;
        _key.clear();
        _phrase.clear();
        _note = null;
      });

  void _hidePhrase() => setState(() {
        _shown = null;
        _justMade = false;
      });

  /// Asked before the phrase box is even shown: a device with work of its
  /// own is told what joining would cost it, not offered a field to type
  /// into first.
  Future<void> _beginJoin() => _run(() async {
        final refusal = await widget.relay.loadRefusal();
        if (!mounted) return;
        if (refusal != null) {
          _say('This device cannot join another: $refusal', failed: true);
          return;
        }
        setState(() => _mode = _Mode.joining);
      });

  Future<void> _start() => _run(() async {
        final phrase = await widget.relay.start(claimKey: _key.text);
        if (!mounted) return;
        setState(() {
          _mode = _Mode.idle;
          _key.clear();
          _shown = phrase;
          _justMade = true;
        });
      });

  Future<void> _join() async {
    setState(() {
      _busy = true;
      _note = null;
    });
    try {
      final joined = await widget.relay.join(_phrase.text);
      if (!mounted) return;
      setState(() {
        _mode = _Mode.idle;
        _phrase.clear();
      });
      _say(
        'Joined: this device now carries the other one’s records '
        '(${joined.applied.applied} applied), and the two keep up with each '
        'other from now on.${joined.note == null ? '' : ' ${joined.note}'}',
      );
    } on RelayJoinException catch (error) {
      if (mounted) _say(error.message, failed: true);
    } catch (error) {
      if (mounted) _say('$error', failed: true);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// Asked first, saying what forgetting does and does not do: it is easy to
  /// mistake for wiping the other device, or for locking it out.
  Future<void> _forget(BuildContext context, String device) async {
    final name = '‘${shortDevice(device)}’';
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Forget device $name?'),
        content: Text(
          'This device stops sending it changes and forgets what it had sent '
          'it. For a device that was lost, sold or reset.\n\n'
          'Nothing on that device is deleted, and what it already added here '
          'stays. It is not locked out either: with the phrase it can join '
          'again, and if it still syncs it simply comes back.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const Key('relay-forget-confirm'),
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Forget'),
          ),
        ],
      ),
    );
    if (sure != true) return;
    await _run(() async {
      await widget.relay.forgetDevice(device);
      _say('Forgot the device $name.');
    });
  }

  Future<void> _editAddress(BuildContext context, RelaySyncState state) async {
    final controller =
        TextEditingController(text: state.addressIsCustom ? state.address : '');
    final chosen = await showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Relay address'),
        content: TextField(
          key: const Key('relay-address-field'),
          controller: controller,
          autocorrect: false,
          keyboardType: TextInputType.url,
          decoration: const InputDecoration(
            hintText: 'https://raven-relay.example.workers.dev',
            helperText: 'Leave empty for the one this build was made with.',
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(controller.text),
            child: const Text('Save'),
          ),
        ],
      ),
    );
    controller.dispose();
    if (chosen == null) return;
    await _run(() => widget.relay.setAddress(chosen));
  }

  // ------------------------------------------------------------- wording

  String _status(RelaySyncState state) {
    if (state.halted) return 'Stopped: the relay refused this device.';
    final last = state.lastSyncAt;
    final when = last == null ? 'not synced yet' : 'last synced ${_ago(last)}';
    if (state.problem != null) return 'On, with a problem — $when.';
    return state.connected
        ? 'On and connected — $when.'
        : 'On — $when. Not connected right now; it checks every few minutes.';
  }

  /// "just now", "4 minutes ago", "2 hours ago", or a date.
  static String _ago(DateTime at) {
    final gone = DateTime.now().difference(at);
    if (gone.inMinutes < 1) return 'just now';
    if (gone.inMinutes < 60) {
      return '${gone.inMinutes} minute${gone.inMinutes == 1 ? '' : 's'} ago';
    }
    if (gone.inHours < 24) {
      return '${gone.inHours} hour${gone.inHours == 1 ? '' : 's'} ago';
    }
    return 'on ${at.year}-${'${at.month}'.padLeft(2, '0')}-'
        '${'${at.day}'.padLeft(2, '0')}';
  }
}

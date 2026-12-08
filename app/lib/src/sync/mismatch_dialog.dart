import 'package:flutter/material.dart';

import '../api.dart';
import '../widgets/money_text.dart';

typedef MismatchLoader = Future<List<SyncMismatch>> Function();
typedef MismatchDecision = Future<void> Function(int id);

/// The device a person is shown: the first eight characters of its id, as the
/// Settings list of devices shows it.
String _short(String device) =>
    device.length > 8 ? device.substring(0, 8) : device;

/// When to ask about expenses the devices do not agree on.
///
/// A sync that leaves the devices holding different expenses has not
/// succeeded, whatever else it did, and only a person can say which side is
/// right. So after a sync this asks, in a popup — once per set of expenses:
/// one put off with "Later" is not asked about again until something new
/// differs, or until Sync now is pressed, which always asks.
class MismatchPrompt {
  MismatchPrompt({
    this.load = syncMismatches,
    this.keep = keepMismatchedExpense,
    this.delete = deleteMismatchedExpense,
  });

  final MismatchLoader load;
  final MismatchDecision keep;
  final MismatchDecision delete;

  bool _open = false;

  /// The expenses last put off, by id.
  Set<int> _putOff = const {};

  /// Ask about whatever differs, and say how many expenses still do.
  ///
  /// [asked] is a person pressing Sync now: they are told even about what
  /// they put off before. Returns null when the popup is already open.
  Future<int?> check(BuildContext context, {bool asked = false}) async {
    if (_open) return null;
    final List<SyncMismatch> found;
    try {
      found = await load();
    } catch (_) {
      // Not knowing is not a reason to stop a sync that otherwise worked.
      return 0;
    }
    if (found.isEmpty) {
      _putOff = const {};
      return 0;
    }
    final ids = {for (final m in found) m.expense.id};
    if (!asked && ids.difference(_putOff).isEmpty) return found.length;
    if (!context.mounted) return found.length;

    _open = true;
    try {
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (_) => SyncMismatchDialog(
          mismatches: found,
          keep: keep,
          delete: delete,
        ),
      );
    } finally {
      _open = false;
    }
    final List<SyncMismatch> left;
    try {
      left = await load();
    } catch (_) {
      return 0;
    }
    _putOff = {for (final m in left) m.expense.id};
    return left.length;
  }
}

/// The expenses held here that another device does not have, each to keep
/// (and send back) or delete.
class SyncMismatchDialog extends StatefulWidget {
  const SyncMismatchDialog({
    super.key,
    required this.mismatches,
    required this.keep,
    required this.delete,
  });

  final List<SyncMismatch> mismatches;
  final MismatchDecision keep;
  final MismatchDecision delete;

  @override
  State<SyncMismatchDialog> createState() => _SyncMismatchDialogState();
}

class _SyncMismatchDialogState extends State<SyncMismatchDialog> {
  late final List<SyncMismatch> _left = [...widget.mismatches];
  bool _busy = false;
  String? _problem;

  Future<void> _decide(List<SyncMismatch> which, MismatchDecision how) async {
    setState(() {
      _busy = true;
      _problem = null;
    });
    try {
      for (final m in which) {
        await how(m.expense.id);
        if (!mounted) return;
        setState(() => _left.remove(m));
      }
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
    if (mounted && _left.isEmpty) Navigator.of(context).pop();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final devices = {for (final m in widget.mismatches) _short(m.device)};
    final String other = devices.length == 1
        ? 'your other device (${devices.single})'
        : 'your other devices';
    final int n = _left.length;

    return AlertDialog(
      title: const Text('Your devices do not match'),
      content: SizedBox(
        width: 480,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              '${n == 1 ? 'This expense is' : 'These $n expenses are'} on this '
              'device but not on $other, probably deleted there by an older '
              'version of the app. Keep one to send it back, or delete it '
              'here too.',
            ),
            const SizedBox(height: 12),
            Flexible(
              child: ListView.separated(
                shrinkWrap: true,
                itemCount: _left.length,
                separatorBuilder: (_, _) => const Divider(height: 1),
                itemBuilder: (context, index) {
                  final m = _left[index];
                  final e = m.expense;
                  return Padding(
                    key: ValueKey('mismatch-${e.id}'),
                    padding: const EdgeInsets.symmetric(vertical: 6),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Row(
                          children: [
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    e.merchantName ?? '—',
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                  Text(
                                    e.categories.isEmpty
                                        ? e.txnDate
                                        : '${e.txnDate} · '
                                            '${e.categories.join(', ')}',
                                    style: theme.textTheme.bodySmall?.copyWith(
                                      color: theme.colorScheme.onSurfaceVariant,
                                    ),
                                    overflow: TextOverflow.ellipsis,
                                  ),
                                ],
                              ),
                            ),
                            MoneyText(e.total),
                          ],
                        ),
                        // Under the expense rather than beside it: a phone
                        // has no room for both buttons next to the figures.
                        Row(
                          mainAxisAlignment: MainAxisAlignment.end,
                          children: [
                            TextButton(
                              onPressed: _busy
                                  ? null
                                  : () => _decide([m], widget.keep),
                              child: const Text('Keep'),
                            ),
                            TextButton(
                              onPressed: _busy
                                  ? null
                                  : () => _decide([m], widget.delete),
                              style: TextButton.styleFrom(
                                foregroundColor: theme.colorScheme.error,
                              ),
                              child: const Text('Delete'),
                            ),
                          ],
                        ),
                      ],
                    ),
                  );
                },
              ),
            ),
            if (_problem != null) ...[
              const SizedBox(height: 8),
              Text(
                _problem!,
                style: theme.textTheme.bodyMedium
                    ?.copyWith(color: theme.colorScheme.error),
              ),
            ],
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: _busy ? null : () => Navigator.of(context).pop(),
          child: const Text('Later'),
        ),
        if (n > 1) ...[
          TextButton(
            onPressed: _busy ? null : () => _decide([..._left], widget.keep),
            child: const Text('Keep all'),
          ),
          TextButton(
            onPressed:
                _busy ? null : () => _decide([..._left], widget.delete),
            style: TextButton.styleFrom(
              foregroundColor: theme.colorScheme.error,
            ),
            child: const Text('Delete all'),
          ),
        ],
      ],
    );
  }
}

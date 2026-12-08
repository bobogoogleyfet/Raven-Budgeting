import 'package:flutter/material.dart';

import 'relay_sync.dart';

/// Sync now, from the top bar of every screen.
///
/// Changes already sync on their own a couple of seconds after they are made,
/// but "did that go through?" deserves an answer you can ask for. Pushes and
/// pulls; spins while it runs, then says how it went. Hidden when sync is not
/// set up, since there is nothing for it to do.
class SyncButton extends StatelessWidget {
  const SyncButton({super.key, required this.relay});

  final RelaySync relay;

  Future<void> _sync(BuildContext context) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    await relay.syncNow();
    final state = relay.state.value;
    messenger
      ?..hideCurrentSnackBar()
      ..showSnackBar(
        SnackBar(
          content: Text(
            state.problem == null
                ? 'Synced.'
                : 'Could not sync: ${state.problem}',
          ),
        ),
      );
  }

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<RelaySyncState>(
      valueListenable: relay.state,
      builder: (context, state, _) {
        if (!state.enabled) return const SizedBox.shrink();
        if (state.syncing) {
          return const Padding(
            padding: EdgeInsets.all(14),
            child: SizedBox.square(
              dimension: 20,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
          );
        }
        return IconButton(
          key: const ValueKey('sync-now'),
          icon: Icon(state.problem == null ? Icons.sync : Icons.sync_problem),
          tooltip: 'Sync now',
          onPressed: () => _sync(context),
        );
      },
    );
  }
}

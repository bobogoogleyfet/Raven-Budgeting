import 'package:flutter/foundation.dart';

import '../api.dart' show Applied;

/// What a sync service says about the last exchange that brought anything in.
///
/// Both services publish one — over the Wi-Fi and through the relay — and a
/// receipt that arrived either way is the same receipt on screen.
abstract interface class SyncArrivals {
  /// What the last exchange applied.
  Applied? get lastApplied;

  /// When it was published. Stamped once per exchange.
  DateTime? get lastAt;
}

/// Counts the exchanges that actually brought something in.
///
/// Screens read their data once, in `initState`. That is right for a screen
/// nothing else writes to, and wrong for one sitting in front of somebody
/// while a receipt lands from their other device — and worse than the local
/// case, because nobody touched this device. There is nothing to make them
/// suspect the list is stale, and no gesture they would naturally make to
/// refresh it.
///
/// Counting rather than signalling, so the value can go straight into a
/// widget key: a screen built under it is rebuilt exactly when this moves.
///
/// One counter for every source, so a screen is rebuilt for an arrival
/// whichever way it came.
///
/// # Why not simply rebuild whenever the sync state changes
///
/// The local-network service publishes on every beacon, on every peer appearing and dropping
/// out, and on every exchange that turned out to have nothing in it. Rebuilding
/// five screens for those would throw away scroll position and any half-typed
/// filter several times a minute, to show data that has not moved.
class SyncRedraws extends ValueNotifier<int> {
  SyncRedraws(List<ValueListenable<SyncArrivals>> sources)
      : _sources = <_Source>[for (final source in sources) _Source(source)],
        super(0) {
    for (final source in _sources) {
      source.listener = () => _consider(source);
      source.listenable.addListener(source.listener!);
    }
  }

  final List<_Source> _sources;

  void _consider(_Source source) {
    final state = source.listenable.value;
    if ((state.lastApplied?.applied ?? 0) <= 0) return;
    final at = state.lastAt;
    // The exchange last counted from this source. Stamped once per exchange,
    // so it separates two exchanges that each applied one change from a
    // single exchange being republished — which happens, because a peer
    // appearing rewrites the state without touching the result that came
    // with it.
    if (at == null || at == source.counted) return;
    source.counted = at;
    value++;
  }

  @override
  void dispose() {
    for (final source in _sources) {
      source.listenable.removeListener(source.listener!);
    }
    super.dispose();
  }
}

class _Source {
  _Source(this.listenable);

  final ValueListenable<SyncArrivals> listenable;
  VoidCallback? listener;
  DateTime? counted;
}

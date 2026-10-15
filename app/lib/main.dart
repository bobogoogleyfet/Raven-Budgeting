import 'dart:async';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';

import 'src/api.dart' show homeLocation, localEdits, refreshRates;
import 'src/browser/browser.dart';
import 'src/destinations.dart';
import 'src/rust/api/db.dart';
import 'src/screens/blocked_screen.dart';
import 'src/screens/budget_screen.dart';
import 'src/screens/entry_screen.dart';
import 'src/screens/expenses_screen.dart';
import 'src/screens/home_area_form.dart';
import 'src/screens/inbox_screen.dart';
import 'src/screens/settings_screen.dart';
import 'src/screens/home_screen.dart';
import 'src/shell.dart';
import 'src/sync/lan_sync.dart';
import 'src/sync/redraw.dart';
import 'src/sync/relay_sync.dart';
import 'src/theme.dart';

/// Whether this build is the demo: `--dart-define=RAVEN_DEMO=true`, which is
/// what `scripts/demo.sh` passes.
///
/// The demo is a separate app rather than a mode of this one, and this is the
/// flag every layer keys on — the Android package, the Linux and Windows
/// window, the Apple bundle, and here the database — so that no build can be
/// the demo to one of them and the real app to another.
const bool isDemo = bool.fromEnvironment('RAVEN_DEMO');

Future<void> main() async {
  try {
    await _start();
  } catch (error) {
    // A native build that cannot start has a terminal or a crash log to say
    // why. A page has neither, and a blank tab is the least useful answer
    // there is — so in a browser the reason goes on screen instead.
    //
    // The usual reason is another tab: only one may have the database open,
    // and `openDatabase` refuses the second with a sentence saying so. Its
    // words are shown as they are, and reloading is what gets this tab in
    // once the other one has closed.
    if (!kIsWeb) rethrow;
    runApp(
      BlockedApp(
        icon: Icons.error_outline,
        title: 'Raven could not start',
        message: '$error',
        actionLabel: 'Reload',
        onAction: reloadPage,
      ),
    );
  }
}

Future<void> _start() async {
  // Asked before the first write rather than after, and not awaited: the
  // answer changes nothing about what happens next.
  unawaited(askToKeepStorage());

  await startRust();

  // Null on desktop and in a browser, for different reasons: desktop resolves
  // the path in Rust so the app and `raven` share one database, and a browser
  // has no directory at all — Rust opens its database by name inside the
  // origin's storage. See `appDataDirectory` for the phones.
  final String? appData = await appDataDirectory();

  // The demo never resolves to the real database on desktop: it has a
  // directory of its own beside the real one, and ignores $RAVEN_DB (see
  // `database_path` in rust/src/api/db.rs).
  final String path = await openDatabase(appDataDir: appData, demo: isDemo);
  // First run asks where the user lives before anything else.
  //
  // Detected by the home location still carrying a 0% rate, which is what the
  // seed installs: no rate means every receipt would record $0.00 of tax, and
  // the app cannot guess the right one.
  //
  // A failure here is not worth blocking entry over — the entry form will
  // surface the real error when it calls the same core.
  bool configured = false;
  try {
    final home = await homeLocation();
    configured = home != null && home.taxRatePpm > 0;
  } catch (_) {
    configured = false;
  }

  // Rates change on the first day of a quarter, so this does something four
  // times a year and nothing on the other 361 days. Deliberately not awaited:
  // the app must open instantly on all of them, including the ones where the
  // network is a captive portal that will hold a connection open for thirty
  // seconds before failing. Nothing on screen is waiting for the result, and a
  // failure is not an error — being offline is a laptop's normal state.
  //
  // Never in a browser. The Tax Commission's server sends no CORS headers, so
  // the page could not read the answer, and the page's Content-Security-Policy
  // forbids asking: the web build talks to its own origin and nothing else.
  if (!kIsWeb) {
    unawaited(() async {
      try {
        await refreshRates();
      } catch (_) {
        // Being offline is a laptop's normal state, not a fault.
      }
    }());
  }

  // Started before the first frame so a device that was told to sync is
  // already announcing itself by the time anybody looks at a screen, and so
  // whatever the other device did while this one was closed is on its way in.
  // Not awaited, for the same reason the rate refresh is not: a Wi-Fi that
  // will not carry a broadcast must cost nothing at launch, and the settings
  // screen reports whatever went wrong.
  //
  // Never started in a browser, which has no sockets to broadcast on or
  // listen with. The object still exists, because the app hangs its redraws
  // off it; left unloaded it is switched off and does nothing.
  final lan = LanSync();
  if (!kIsWeb) unawaited(lan.load());

  // Online sync through the relay, on every platform including the browser —
  // it is the browser's only automatic sync. Off until somebody starts it or
  // joins; once on, it needs nobody. It shares the stored phrase with the
  // Wi-Fi, so when it stores a new one the Wi-Fi service is told to read it.
  final relay = RelaySync(
    onPhraseChanged: () async {
      await lan.reloadSettings();
      await lan.recheckStanding();
    },
  );
  unawaited(relay.load());

  runApp(
    AccountingApp(
      databasePath: path,
      configured: configured,
      lan: lan,
      relay: relay,
    ),
  );
}

class AccountingApp extends StatefulWidget {
  const AccountingApp({
    super.key,
    required this.databasePath,
    required this.configured,
    required this.lan,
    required this.relay,
  });

  final String databasePath;

  /// Exchanging changes with the other device over Wi-Fi. Owned here rather
  /// than by the settings screen: it has to keep running while the user is
  /// entering an expense, which is precisely when it has something to send.
  final LanSync lan;

  /// Exchanging changes through the relay, for the same reason owned here.
  final RelaySync relay;

  /// Whether the app has been told where home is. Until it has, there is
  /// nothing worth showing: every receipt entered would record no tax.
  final bool configured;

  @override
  State<AccountingApp> createState() => _AccountingAppState();
}

class _AccountingAppState extends State<AccountingApp> {
  late bool _configured = widget.configured;
  final GlobalKey<AppShellState> _shell = GlobalKey<AppShellState>();

  /// Bumped when something is written, to force the visible screen to reload.
  ///
  /// Every screen reads its data once, in `initState`, which is right for a
  /// screen nothing else writes to — and wrong the moment a receipt is filed
  /// behind it. Changing this changes the key the screen is built under, so
  /// its State is rebuilt and it asks the core again. A screen-by-screen
  /// refresh hook would be four hooks that each have to remember to fire.
  int _dataVersion = 0;

  /// Bumped by an exchange that brought something in, so a screen showing a
  /// list is rebuilt when a receipt lands from the other device.
  late final SyncRedraws _redraws =
      SyncRedraws([widget.lan.state, widget.relay.state]);

  /// Coming back to the foreground is when a phone has missed things: its
  /// socket was dropped while it slept.
  late final AppLifecycleListener _lifecycle =
      AppLifecycleListener(onResume: widget.relay.resumed);

  @override
  void initState() {
    super.initState();
    _redraws.addListener(_onSynced);
    localEdits.addListener(_onEdited);
    _lifecycle;
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    localEdits.removeListener(_onEdited);
    _redraws
      ..removeListener(_onSynced)
      ..dispose();
    super.dispose();
  }

  /// Something was written on this device — by any screen, since every write
  /// goes through `api.dart`, which counts them. Both services wait a moment
  /// before doing anything, so three receipts filed with "Save & New" are one
  /// exchange rather than three.
  void _onEdited() {
    widget.lan.nudge();
    widget.relay.nudge();
  }

  void _onSynced() {
    if (mounted) setState(() => _dataVersion++);
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      // What the system calls the app while it runs — the task switcher on
      // Android, the tab on the web. The drawer keeps "Raven Budgeting",
      // because the demo is a demonstration of that app, not a different one.
      title: isDemo ? 'Raven Demo' : 'Raven Budgeting',
      // The demo has to run on a debug build — `run-as`, which is the only
      // legal way to put the demo database where the Android app looks for
      // it, works on nothing else — so the banner cannot be dropped by
      // building for release. `scripts/demo.sh` passes this instead, and an
      // ordinary debug run still gets the banner.
      debugShowCheckedModeBanner: !isDemo,
      theme: lightTheme(),
      darkTheme: darkTheme(),
      home: _configured
          ? AppShell(
              key: _shell,
              screenBuilder: _screenFor,
              onNewExpense: _newExpense,
            )
          : Scaffold(
              appBar: AppBar(title: const Text('Welcome')),
              body: HomeAreaForm(
                firstRun: true,
                submitLabel: 'Save and start',
                onSaved: () => setState(() => _configured = true),
              ),
            ),
    );
  }

  Widget _screenFor(BuildContext context, Destination destination) {
    return KeyedSubtree(
      key: ValueKey((destination, _dataVersion)),
      child: _destination(context, destination),
    );
  }

  Widget _destination(BuildContext context, Destination destination) {
    return switch (destination) {
      Destination.home =>
        HomeScreen(onSetBudget: _goToBudget, onOpenBudgets: _goToBudget),
      Destination.expenses => const ExpensesScreen(),
      Destination.budget => const BudgetScreen(),
      Destination.inbox => const InboxScreen(),
      // In a browser the path is a name inside IndexedDB that nobody can open,
      // and there is no local network to sync over.
      Destination.settings => SettingsScreen(
          databasePath: kIsWeb ? null : widget.databasePath,
          lan: kIsWeb ? null : widget.lan,
          relay: widget.relay,
        ),
    };
  }

  /// The overview offers to set a budget; the Budget screen is where that
  /// lives, so this hands over rather than growing a second copy of it.
  void _goToBudget() => _shell.currentState?.show(Destination.budget);

  /// Entering an expense is a focused task, so it gets a screen of its own
  /// rather than a pane inside the shell — Material 3's full-screen dialog,
  /// which is also what makes it work identically on a phone.
  Future<void> _newExpense(BuildContext context) async {
    // Set by the form each time it writes one, which is not the same as the
    // form being closed: "Save & New" files several without ever leaving, and
    // closing without saving must not cost a reload.
    bool saved = false;
    final bool? goHome = await Navigator.of(context).push<bool>(
      MaterialPageRoute<bool>(
        fullscreenDialog: true,
        builder: (context) => Scaffold(
          appBar: AppBar(title: const Text('New expense')),
          body: EntryScreen(onSaved: () => saved = true),
        ),
      ),
    );
    // Before the destination changes, so whichever screen lands is already
    // showing the receipt that was just filed rather than the list from
    // before it.
    if (saved) {
      // The other devices hear of it from the write itself: see [_onEdited].
      setState(() => _dataVersion++);
    }
    // The form pops `true` when the user chose "Save & Home". Dismissing it any
    // other way — the close button, Back, the system gesture — returns null and
    // leaves them wherever they were, which is the only answer that is right
    // for all of those.
    if (goHome ?? false) {
      _shell.currentState?.show(Destination.home);
    }
  }
}


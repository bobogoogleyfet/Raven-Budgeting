// Pictures of Settings → Sync in each of its states, at phone width, for a
// person to look at. Not a golden test: nothing is compared, and the PNGs are
// not committed. Skipped unless asked for:
//
//   RAVEN_SCREENSHOTS=/some/dir flutter test test/screenshots/
//
// Real fonts are loaded — Roboto and the Material icons that ship with the
// Flutter SDK — because the test fonts draw every letter as a box, which
// says nothing about whether a page reads well.
@TestOn('vm')
library;

import 'dart:io';
import 'dart:ui' as ui;

import 'package:app/src/api.dart';
import 'package:app/src/screens/home_area_form.dart';
import 'package:app/src/screens/settings/stores_section.dart';
import 'package:app/src/screens/settings/sync_section.dart';
import 'package:app/src/screens/settings_screen.dart';
import 'package:app/src/theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import '../relay_fakes.dart';

final String? _out = Platform.environment['RAVEN_SCREENSHOTS'];

/// The SDK's own copies of the Material fonts: beside the engine the test
/// runs on, under `bin/cache/artifacts/material_fonts`.
Directory _materialFonts() {
  var dir = File(Platform.resolvedExecutable).parent;
  while (dir.path != dir.parent.path) {
    final fonts = Directory('${dir.path}/material_fonts');
    if (fonts.existsSync()) return fonts;
    final nested = Directory('${dir.path}/artifacts/material_fonts');
    if (nested.existsSync()) return nested;
    dir = dir.parent;
  }
  final home = Platform.environment['HOME'];
  return Directory('$home/development/flutter/bin/cache/artifacts/material_fonts');
}

bool _fontsLoaded = false;

Future<void> _loadFonts() async {
  if (_fontsLoaded) return;
  _fontsLoaded = true;
  final fonts = _materialFonts();
  Future<ByteData> read(String name) => Future.value(
        ByteData.sublistView(File('${fonts.path}/$name').readAsBytesSync()),
      );
  final roboto = FontLoader('Roboto');
  for (final face in ['Regular', 'Medium', 'Bold', 'Light']) {
    roboto.addFont(read('Roboto-$face.ttf'));
  }
  await roboto.load();
  final icons = FontLoader('MaterialIcons')
    ..addFont(read('MaterialIcons-Regular.otf'));
  await icons.load();
}

const Key _frame = Key('frame');

Future<void> _show(
  WidgetTester tester,
  RelayBench bench, {
  bool browser = false,
  bool wholePage = false,
  double height = 844,
}) async {
  tester.view
    ..physicalSize = Size(390 * 2, height * 2)
    ..devicePixelRatio = 2;
  addTearDown(tester.view.reset);
  await _loadFonts();
  await tester.runAsync(() async {
    await bench.sync.load();
    await Future<void>.delayed(const Duration(milliseconds: 100));
  });
  await tester.pumpWidget(
    RepaintBoundary(
      key: _frame,
      child: MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: lightTheme(),
        home: Scaffold(
          appBar: AppBar(title: const Text('Settings')),
          body: wholePage
              ? SettingsScreen(
                  relay: bench.sync,
                  browser: browser,
                  databasePath: '/home/you/.local/share/raven/raven.db',
                  homeArea: _homeArea(),
                  stores: StoresSection(
                    load: () async => const [],
                    remove: (_) async {},
                  ),
                )
              : SingleChildScrollView(
                  padding: const EdgeInsets.all(16),
                  child: SyncSection(relay: bench.sync, browser: browser),
                ),
        ),
      ),
    ),
  );
  await _settle(tester);
}

/// The home-area form, reading from fakes rather than the core.
Widget _homeArea() => HomeAreaForm(
      submitLabel: 'Save location',
      onSaved: () {},
      embedded: true,
      loadAreas: () async => [
        AreaDto(
          code: '25-090',
          name: 'Provo',
          taxRatePpm: 74500,
          foodRatePpm: 30000,
          restaurantRatePpm: 84500,
        ),
      ],
      loadRelease: () async => const RateReleaseDto(
        quarter: '2026Q4',
        effectiveOn: '2026-10-01',
        current: true,
      ),
      refresh: () async => RefreshDto(
        attempted: false,
        installed: false,
        areas: 0,
        locationsUpdated: 0,
        problem: null,
      ),
      save: ({
        required String name,
        required String? areaCode,
        required int taxRatePpm,
        required int? foodRatePpm,
        required int? restaurantRatePpm,
      }) async {},
    );

Future<void> _settle(WidgetTester tester) async {
  await tester.runAsync(
    () => Future<void>.delayed(const Duration(milliseconds: 100)),
  );
  await tester.pump(const Duration(milliseconds: 500));
  await tester.pump(const Duration(milliseconds: 500));
}

Future<void> _tap(WidgetTester tester, Key key) async {
  await tester.tap(find.byKey(key));
  await _settle(tester);
}

Future<void> _shoot(WidgetTester tester, String name) async {
  final boundary = tester.renderObject<RenderRepaintBoundary>(find.byKey(_frame));
  final bytes = await tester.runAsync(() async {
    final ui.Image image = await boundary.toImage(pixelRatio: 2);
    final data = await image.toByteData(format: ui.ImageByteFormat.png);
    image.dispose();
    return data!.buffer.asUint8List();
  });
  // Synchronously: a real file operation's future never completes inside a
  // widget test's fake clock.
  File('$_out/$name.png')
    ..parent.createSync(recursive: true)
    ..writeAsBytesSync(bytes!);
}

Future<void> _finish(WidgetTester tester, RelayBench bench) async {
  await tester.pumpWidget(const SizedBox());
  await tester.runAsync(bench.sync.dispose);
}

void main() {
  final skip = _out == null ? 'set RAVEN_SCREENSHOTS to a directory' : null;

  testWidgets('off', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await _show(tester, bench);
    await _shoot(tester, '01_off');
    await _finish(tester, bench);
  });

  testWidgets('off, in a browser', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await _show(tester, bench, browser: true);
    await _shoot(tester, '02_off_browser');
    await _finish(tester, bench);
  });

  testWidgets('set up: the server password', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await _show(tester, bench);
    await _tap(tester, const Key('sync-set-up'));
    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await _settle(tester);
    await _shoot(tester, '03_set_up_password');

    bench.relay.putInviteStatus = 403;
    await _tap(tester, const Key('sync-set-up-confirm'));
    await _shoot(tester, '04_set_up_wrong_password');
    await _finish(tester, bench);
  });

  testWidgets('set up: the sync code', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await _show(tester, bench);
    await _tap(tester, const Key('sync-set-up'));
    await tester.enterText(find.byKey(const Key('sync-password')), 'sesame');
    await _tap(tester, const Key('sync-set-up-confirm'));
    await _shoot(tester, '05_sync_code');
    await _finish(tester, bench);
  });

  testWidgets('join', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, storedPhrase: '', peers: []);
    await _show(tester, bench);
    await _tap(tester, const Key('sync-join'));
    await tester.enterText(
      find.byKey(const Key('sync-code-field')),
      'Abacus banjo cactus dingo eagle falcon',
    );
    await _settle(tester);
    await _shoot(tester, '06_join');

    await _tap(tester, const Key('sync-join-confirm'));
    await _shoot(tester, '07_join_nothing_found');
    await _finish(tester, bench);
  });

  testWidgets('join refused', skip: skip != null, (tester) async {
    final bench = RelayBench(
      enabled: false,
      storedPhrase: '',
      peers: [],
      refusal: 'this device already has 3 expense(s) and 0 budget line(s) of '
          'its own; joining replaces everything here',
    );
    await _show(tester, bench);
    await _tap(tester, const Key('sync-join'));
    await _shoot(tester, '08_join_refused');
    await _finish(tester, bench);
  });

  testWidgets('on, up to date, two devices', skip: skip != null, (tester) async {
    final bench = RelayBench(peers: ['phone-0001', 'tablet-0001']);
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 2));
    bench.receivedAt['tablet-0001'] =
        DateTime.now().subtract(const Duration(days: 3));
    await _show(tester, bench);
    await _shoot(tester, '09_on_up_to_date');

    await _tap(tester, const Key('sync-add-device'));
    await _shoot(tester, '10_add_device');
    await _tap(tester, const Key('sync-show-code'));
    await _shoot(tester, '11_add_device_code');
    await _tap(tester, const Key('sync-code-done'));

    await _tap(tester, const Key('sync-off'));
    await _shoot(tester, '12_turn_off_confirm');
    await tester.tap(find.text('Cancel'));
    await _settle(tester);

    await tester.tap(find.byKey(const Key('sync-device-menu-tablet-0001')));
    await _settle(tester);
    await tester.tap(find.text('Remove'));
    await _settle(tester);
    await _shoot(tester, '13_remove_confirm');
    await tester.tap(find.text('Cancel'));
    await _settle(tester);
    await _finish(tester, bench);
  });

  testWidgets('on, a device that stopped syncing', skip: skip != null,
      (tester) async {
    final bench = RelayBench(peers: ['phone-0001', 'tablet-0001'])
      ..changed = Uint8List.fromList([5]);
    bench.relay.refuseFor['tablet-0001'] = 429;
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 2));
    bench.receivedAt['tablet-0001'] =
        DateTime.now().subtract(const Duration(days: 41));
    await _show(tester, bench);
    await _shoot(tester, '14_on_device_problem');
    await _finish(tester, bench);
  });

  testWidgets('on, cannot reach the server', skip: skip != null, (tester) async {
    final bench = RelayBench(peers: ['phone-0001']);
    bench.relay.inboxStatus = 503;
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(hours: 5));
    await _show(tester, bench);
    await _shoot(tester, '15_on_cant_reach');
    await _finish(tester, bench);
  });

  testWidgets('the whole settings page', skip: skip != null, (tester) async {
    final bench = RelayBench(peers: ['phone-0001']);
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 7));
    await _show(tester, bench, wholePage: true, height: 1400);
    await _shoot(tester, '17_settings_page');
    await tester.tap(find.text('Advanced'));
    await _settle(tester);
    await _shoot(tester, '18_settings_page_advanced');
    await _finish(tester, bench);
  });

  testWidgets('the server forgot the sync', skip: skip != null, (tester) async {
    final bench = RelayBench(peers: ['phone-0001']);
    bench.receivedAt['phone-0001'] =
        DateTime.now().subtract(const Duration(minutes: 2));
    await _show(tester, bench);
    bench.relay.putInviteStatus = 401;
    await _tap(tester, const Key('sync-add-device'));
    await _shoot(tester, '19_add_device_set_up_again');
    await _finish(tester, bench);

    final off = RelayBench(enabled: false);
    off.relay.putInviteStatus = 401;
    await _show(tester, off);
    await _tap(tester, const Key('sync-set-up'));
    await _shoot(tester, '20_set_up_again');
    await _finish(tester, off);
  });

  testWidgets('not in this build', skip: skip != null, (tester) async {
    final bench = RelayBench(enabled: false, url: '');
    await _show(tester, bench);
    await _shoot(tester, '16_unavailable');
    await _finish(tester, bench);
  });
}

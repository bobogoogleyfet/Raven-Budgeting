import 'package:app/src/widgets/combobox.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

Future<List<String>> pump(
  WidgetTester tester, {
  bool strict = false,
  bool pickFirstMatch = false,
  bool openOnFocus = true,
  String? noMatchLabel,
  List<String> options = const ['Highland', 'Salt Lake City', 'Provo'],
}) async {
  final committed = <String>[];
  final controller = TextEditingController();
  addTearDown(controller.dispose);

  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: Column(
          children: [
            Combobox(
              controller: controller,
              options: options,
              strict: strict,
              pickFirstMatch: pickFirstMatch,
              noMatchLabel: noMatchLabel,
              openOnFocus: openOnFocus,
              hint: 'Start typing…',
              emptyLabel: 'Start typing to find a city.',
              onCommit: committed.add,
            ),
            const TextField(key: Key('elsewhere')),
          ],
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return committed;
}

/// Leave the field, which is what commits it.
Future<void> leave(WidgetTester tester) async {
  await tester.tap(find.byKey(const Key('elsewhere')));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('a search field shows nothing until something is typed',
      (tester) async {
    await pump(tester, strict: true, openOnFocus: false);

    await tester.tap(find.byType(TextField).first);
    await tester.pumpAndSettle();

    // Four hundred jurisdictions dropped over the form on focus helps nobody.
    expect(find.text('Salt Lake City'), findsNothing);

    await tester.enterText(find.byType(TextField).first, 'salt');
    await tester.pumpAndSettle();

    expect(find.text('Salt Lake City'), findsOneWidget);
  });

  testWidgets('a strict field refuses a name the list does not have',
      (tester) async {
    final committed = await pump(tester, strict: true, openOnFocus: false);

    await tester.enterText(find.byType(TextField).first, 'Highland, UT');
    await tester.pumpAndSettle();
    await leave(tester);

    // A name the state does not publish would be created at 0% and record no
    // tax on every receipt filed against it.
    expect(committed, isEmpty);
    expect(
      tester.widget<TextField>(find.byType(TextField).first).controller?.text,
      '',
      reason: 'the text it could not take is put back',
    );
  });

  testWidgets('a strict field keeps the last name it knew', (tester) async {
    final committed = await pump(tester, strict: true, openOnFocus: false);

    await tester.enterText(find.byType(TextField).first, 'Provo');
    await tester.pumpAndSettle();
    await leave(tester);
    expect(committed, ['Provo']);

    await tester.enterText(find.byType(TextField).first, 'Prov');
    await tester.pumpAndSettle();
    await leave(tester);

    expect(committed, ['Provo'], reason: 'half a name commits nothing');
    expect(
      tester.widget<TextField>(find.byType(TextField).first).controller?.text,
      'Provo',
    );
  });

  testWidgets('a strict field says so rather than offering to add',
      (tester) async {
    await pump(tester, strict: true, openOnFocus: false);

    await tester.enterText(find.byType(TextField).first, 'Boise');
    await tester.pumpAndSettle();

    // The widget's own fallback. Refusing without saying anything reads as a
    // dead field, so there is always a sentence.
    expect(find.textContaining('Nothing matches'), findsOneWidget);
    expect(find.textContaining('Press Enter to add'), findsNothing);
  });

  testWidgets('a strict field can say why in its own words', (tester) async {
    // The refusal differs per field — an unpublished city and a category that
    // does not exist are different problems with different fixes — so the
    // sentence is the caller's to supply rather than the widget's to guess.
    await pump(
      tester,
      strict: true,
      openOnFocus: false,
      noMatchLabel: 'No Utah jurisdiction matches “{typed}”.',
    );

    await tester.enterText(find.byType(TextField).first, 'Boise');
    await tester.pumpAndSettle();

    expect(find.text('No Utah jurisdiction matches “Boise”.'), findsOneWidget);
  });

  testWidgets('a store field still takes a name nobody has used before',
      (tester) async {
    final committed = await pump(
      tester,
      options: const ["Macey's", 'Costco'],
    );

    await tester.enterText(find.byType(TextField).first, 'Corner Shop');
    await tester.pumpAndSettle();
    await leave(tester);

    // The shop you are standing in is more authoritative than the list.
    expect(committed, ['Corner Shop']);
  });
  testWidgets('the list opens against its first option, not below the cutout',
      (tester) async {
    // A ListView inherits padding from the ambient MediaQuery unless told
    // otherwise, and this one lives in an Overlay that still carries the
    // window's insets. On a phone that meant ~150 logical pixels of nothing
    // above the first option; on a desktop, with no cutout to inherit, it was
    // invisible.
    const cutout = EdgeInsets.only(top: 152);
    await tester.pumpWidget(
      MediaQuery(
        data: const MediaQueryData(padding: cutout, viewPadding: cutout),
        child: MaterialApp(
          home: Scaffold(
            body: Combobox(
              controller: TextEditingController(),
              options: const ['Highland', 'Provo'],
              onCommit: (_) {},
            ),
          ),
        ),
      ),
    );
    await tester.tap(find.byType(TextField));
    await tester.pumpAndSettle();

    final list = tester.getRect(find.byType(ListView).first);
    final first = tester.getRect(find.text('Highland').first);
    expect(
      first.top - list.top,
      lessThan(24),
      reason: 'the first option should sit at the top of the list',
    );
  });

  testWidgets('a known name typed in any case settles on the list spelling',
      (tester) async {
    // A store's name is free text, but "costco" is still Costco.
    final committed = await pump(tester, options: const ['Costco', "Macey's"]);
    final field = find.byType(TextField).first;

    await tester.tap(field);
    await tester.pumpAndSettle();
    await tester.enterText(field, 'costco');
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(committed.last, 'Costco');
    expect(find.widgetWithText(TextField, 'Costco'), findsOneWidget);

    // Leaving the field does the same.
    await tester.tap(field);
    await tester.pumpAndSettle();
    await tester.enterText(field, "MACEY'S");
    await leave(tester);
    expect(committed.last, "Macey's");
    expect(find.widgetWithText(TextField, "Macey's"), findsOneWidget);

    // A new store keeps the spelling it was typed in.
    await tester.tap(field);
    await tester.pumpAndSettle();
    await tester.enterText(field, 'corner shop');
    await leave(tester);
    expect(committed.last, 'corner shop');
  });

  group('a store field picks the store a partial name matches', () {
    const stores = ['Costco', 'Costa Vida', "Smith's"];

    testWidgets('Enter takes the highlighted match', (tester) async {
      final committed =
          await pump(tester, pickFirstMatch: true, options: stores);
      final field = find.byType(TextField).first;
      await tester.tap(field);
      await tester.pumpAndSettle();
      await tester.enterText(field, 'cost');
      await tester.pumpAndSettle();

      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(committed.last, 'Costco');
    });

    testWidgets('leaving the field takes it too', (tester) async {
      final committed =
          await pump(tester, pickFirstMatch: true, options: stores);
      final field = find.byType(TextField).first;
      await tester.tap(field);
      await tester.pumpAndSettle();
      await tester.enterText(field, 'smi');
      await tester.pumpAndSettle();
      await leave(tester);
      expect(committed.last, "Smith's");
    });

    testWidgets('a name typed in full is the one highlighted', (tester) async {
      final committed =
          await pump(tester, pickFirstMatch: true, options: stores);
      final field = find.byType(TextField).first;
      await tester.tap(field);
      await tester.pumpAndSettle();
      // "Costa Vida" is a match for "costa" too, but not the first.
      await tester.enterText(field, 'costa vida');
      await tester.pumpAndSettle();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(committed.last, 'Costa Vida');
    });

    testWidgets('a new store that is part of a known one is still one key away',
        (tester) async {
      final committed =
          await pump(tester, pickFirstMatch: true, options: stores);
      final field = find.byType(TextField).first;
      await tester.tap(field);
      await tester.pumpAndSettle();
      await tester.enterText(field, 'Smith');
      await tester.pumpAndSettle();
      expect(find.text('Add “Smith” as a new store'), findsOneWidget);

      // Up clears the highlight; Enter then keeps what was typed.
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pumpAndSettle();
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pumpAndSettle();
      expect(committed.last, 'Smith');
    });
  });
}

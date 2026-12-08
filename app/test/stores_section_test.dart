import 'package:app/src/api.dart';
import 'package:app/src/screens/settings/stores_section.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('stores are listed with their expenses, and removed on a yes',
      (tester) async {
    var stores = [
      const StoreDto(id: 1, name: 'Cosco', expenseCount: 1),
      const StoreDto(id: 2, name: 'Costco', expenseCount: 12),
    ];
    final removed = <int>[];

    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            child: StoresSection(
              load: () async => stores,
              remove: (id) async {
                removed.add(id);
                stores = [for (final s in stores) if (s.id != id) s];
              },
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('2 offered when you enter an expense'), findsOneWidget);
    await tester.tap(find.text('Stores'));
    await tester.pumpAndSettle();
    expect(find.text('1 expense'), findsOneWidget);
    expect(find.text('12 expenses'), findsOneWidget);

    // Asked first, and Cancel keeps it.
    await tester.tap(find.byTooltip('Remove Cosco'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Cosco?'), findsOneWidget);
    expect(find.textContaining('Its one expense keeps the name.'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(removed, isEmpty);

    // Yes removes it, and the list catches up.
    await tester.tap(find.byTooltip('Remove Cosco'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Remove'));
    await tester.pumpAndSettle();
    expect(removed, [1]);
    expect(find.text('Cosco'), findsNothing);
    expect(find.text('1 offered when you enter an expense'), findsOneWidget);
  });
}

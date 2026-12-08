import 'package:app/src/screens/entry_help_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('the help names the parts of the form it explains',
      (tester) async {
    await tester.pumpWidget(const MaterialApp(home: EntryHelpScreen()));

    expect(find.text('Adding an expense'), findsOneWidget);
    // In the order the form asks, each scrolled to: the page is longer than
    // a screen, and builds what is off it only on the way there.
    for (final heading in [
      'From',
      'Receipt subtotal and main category',
      'Other categories',
      'Totals',
      'Saving',
      'Keyboard',
    ]) {
      await tester.scrollUntilVisible(find.text(heading), 200);
      expect(find.text(heading), findsOneWidget, reason: heading);
    }
  });
}

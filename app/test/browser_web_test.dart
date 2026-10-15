// The browser half of the seam, in a real browser:
//
//   flutter test --platform chrome test/browser_web_test.dart
//
// Skipped by an ordinary `flutter test`, which runs on the VM where none of
// this exists.
@TestOn('browser')
library;

import 'package:app/src/browser/browser.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('asking to keep storage never throws, whatever the answer', () async {
    await askToKeepStorage();
  });

  test('there is no directory to offer', () async {
    expect(await appDataDirectory(), isNull);
  });
}

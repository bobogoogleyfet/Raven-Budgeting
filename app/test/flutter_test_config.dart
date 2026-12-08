import 'dart:async';

import 'package:app/src/money.dart';
import 'package:app/src/receipt_lines.dart';
import 'package:app/src/widgets/cents_field.dart';

/// Widget tests run without the compiled Rust library, so anything that would
/// call into it has to be stood in for. Only the arithmetic is: everything else
/// a test touches is Dart already.
///
/// The real one is the core's, and `integration_test/` checks that the two
/// agree — including that 1.38 and 1.84 come to 322 cents there as well as here.
Future<void> testExecutable(FutureOr<void> Function() testMain) async {
  addUp = (parts) => fromCore(
        parts.fold<int>(0, (sum, part) => sum + part.value),
      );
  restOf = (subtotal, others) {
    final rest =
        others.fold<int>(subtotal.value, (left, other) => left - other.value);
    if (rest < 0) {
      throw "The other categories come to more than the receipt's subtotal.";
    }
    return fromCore(rest);
  };
  await testMain();
}

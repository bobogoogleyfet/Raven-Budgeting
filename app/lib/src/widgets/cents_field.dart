import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api.dart' as api;
import '../money.dart';

/// How several amounts are added up — the items of one category on a
/// receipt, each typed in a field of its own.
///
/// The core's, always, in the app. It exists as a variable only because
/// `flutter test` runs without the compiled library, and a form that cannot
/// be typed into in a widget test is a form whose behaviour goes untested —
/// which would be a worse trade than this one. There is still one
/// implementation of the arithmetic, and it is in Rust.
Cents Function(List<Cents> parts) addUp = api.totalOf;

/// What a field's text comes to, or null while it holds nothing usable.
///
/// One figure per field. Adding several inside one field (`1.38 + 1.84`) is
/// gone: a figure among others in a line of text is easy to mistype and hard
/// to check, so each item on a receipt gets a field of its own instead.
Cents? amountValue(String text) => parseCents(text);

/// Fills an amount from the right, the way a till does.
///
/// Typing `5` is five cents, `50` is fifty, `150` is a dollar fifty. Nobody
/// entering a receipt types a decimal point — the point is where the digits
/// have got to, not a key — and a field that waits for one makes `1` mean a
/// dollar until proven otherwise.
///
/// The text is always a formatted amount, so what is on screen is what
/// [parseCents] will read back. Deleting is what it looks like: the digits
/// shift right again, and an empty field is empty rather than `0.00`, so the
/// hint can say what the format is.
class CentsInputFormatter extends TextInputFormatter {
  const CentsInputFormatter();

  /// Enough for any receipt, and short of anything that would overflow.
  static const int _maxDigits = 12;

  @override
  TextEditingValue formatEditUpdate(
    TextEditingValue oldValue,
    TextEditingValue newValue,
  ) =>
      _single(newValue);

  TextEditingValue _single(TextEditingValue newValue) {
    final String text = format(newValue.text);
    return TextEditingValue(
      text: text,
      // The caret stays at the end: the next digit always lands in the cents
      // and pushes everything left, so there is nowhere else for it to be.
      selection: TextSelection.collapsed(offset: text.length),
    );
  }

  /// What a field holding [raw] shows: its digits as an amount filled from
  /// the cents up, or empty, or a lone minus waiting for them.
  static String format(String raw) {
    // A refund or a rebate is a negative amount, and the core takes them —
    // so a minus survives, wherever in the text it was typed.
    final bool negative = raw.contains('-');
    // Leading zeros are dropped, so deleting the last digit empties the field
    // instead of sticking at `0.00`. That matters beyond tidiness: `0.00`
    // parses to zero, and a zero row would claim the user meant to file
    // nothing under that category, where an empty one is simply left out.
    final String digits =
        raw.replaceAll(RegExp(r'[^0-9]'), '').replaceFirst(RegExp(r'^0+'), '');
    if (digits.isEmpty) return negative ? '-' : '';

    final String capped = digits.length > _maxDigits
        ? digits.substring(digits.length - _maxDigits)
        : digits;
    final int cents = int.parse(capped);
    return formatCents(fromCore(negative ? -cents : cents));
  }
}

/// An amount field: right-aligned, filled from the cents up, one figure.
class CentsField extends StatelessWidget {
  const CentsField({
    super.key,
    required this.controller,
    this.onChanged,
    this.onSubmitted,
    this.label,
    this.autofocus = false,
    this.focusNode,
  });

  final TextEditingController controller;
  final ValueChanged<String>? onChanged;
  final ValueChanged<String>? onSubmitted;
  final String? label;
  final bool autofocus;
  final FocusNode? focusNode;

  @override
  Widget build(BuildContext context) {
    return TextField(
      controller: controller,
      focusNode: focusNode,
      autofocus: autofocus,
      onChanged: onChanged,
      onSubmitted: onSubmitted,
      textAlign: TextAlign.right,
      keyboardType: const TextInputType.numberWithOptions(decimal: true),
      inputFormatters: const [CentsInputFormatter()],
      decoration: InputDecoration(
        labelText: label,
        // What the field will hold, not an example of what to put in it: a
        // hint reading "250.00" is a number the reader has to decide not to
        // take literally.
        hintText: '0.00',
        prefixText: r'$',
        isDense: true,
        border: const OutlineInputBorder(),
      ),
    );
  }
}

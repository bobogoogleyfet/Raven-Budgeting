import 'package:flutter/material.dart';

/// A phrase box, obscured, with a way to check what was typed.
///
/// Obscured because what it protects is a whole ledger and somebody is often
/// standing next to the screen while a pairing is set up. Revealable because it
/// is typed from memory on two devices, and an unreadable field with no way to
/// check it turns one typo into "the phrase does not match" on the other
/// machine an hour later.
Widget phraseField({
  required Key fieldKey,
  required TextEditingController controller,
  required String label,
  required bool shown,
  required VoidCallback onToggle,
  required String helper,
}) {
  return TextField(
    key: fieldKey,
    controller: controller,
    obscureText: !shown,
    autocorrect: false,
    enableSuggestions: false,
    decoration: InputDecoration(
      labelText: label,
      helperText: helper,
      helperMaxLines: 4,
      border: const OutlineInputBorder(),
      suffixIcon: IconButton(
        icon: Icon(shown ? Icons.visibility_off : Icons.visibility),
        tooltip: shown ? 'Hide the phrase' : 'Show the phrase',
        onPressed: onToggle,
      ),
    ),
  );
}

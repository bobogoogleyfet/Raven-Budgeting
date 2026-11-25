import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Shift and an arrow key move to the nearest field in that direction: Shift+↑
/// from the store goes back to the date, Shift+→ from a category goes on to
/// its item count, and so on, by where things are on screen.
///
/// Tab already walks the fields in order, but a form is laid out in two
/// dimensions, and the arrows let someone go straight to the field they can
/// see rather than count presses to it.
///
/// It takes Shift+arrow away from text fields, where it would otherwise
/// extend the selection a character or a line at a time. Shift+Home and
/// Shift+End still select to either end, and every amount and name here is
/// short enough that those are the selections anyone makes.
///
/// Placed above the navigator, so every screen and dialog has it.
class ShiftArrowNavigation extends StatelessWidget {
  const ShiftArrowNavigation({super.key, required this.child});

  final Widget child;

  // `ignoreTextFields: false`, or the intent would do nothing at all when it
  // starts in a text field, which is everywhere this matters.
  static const Map<ShortcutActivator, Intent> _shortcuts = {
    SingleActivator(LogicalKeyboardKey.arrowUp, shift: true):
        DirectionalFocusIntent(TraversalDirection.up, ignoreTextFields: false),
    SingleActivator(LogicalKeyboardKey.arrowDown, shift: true):
        DirectionalFocusIntent(TraversalDirection.down, ignoreTextFields: false),
    SingleActivator(LogicalKeyboardKey.arrowLeft, shift: true):
        DirectionalFocusIntent(TraversalDirection.left, ignoreTextFields: false),
    SingleActivator(LogicalKeyboardKey.arrowRight, shift: true):
        DirectionalFocusIntent(TraversalDirection.right, ignoreTextFields: false),
  };

  @override
  Widget build(BuildContext context) =>
      Shortcuts(shortcuts: _shortcuts, child: child);
}

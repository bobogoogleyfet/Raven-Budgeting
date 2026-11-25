import 'package:flutter/material.dart';

/// How the New expense form works, field by field, in the order the form asks.
///
/// Plain text on purpose: a help page that needs help of its own has failed.
/// Every name in it is a label the form actually shows, so a reader can find
/// on screen whatever they read about here.
class EntryHelpScreen extends StatelessWidget {
  const EntryHelpScreen({super.key});

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Adding an expense')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(16, 16, 16, 32),
        children: const [
          _Para(
            'Type what the receipt shows, top to bottom. The app works out the '
            'tax and the total; you only enter the parts.',
          ),
          _Section('From', [
            _Para(
              'Receipt: the amounts you type are before tax, and tax is added '
              "at the rate for each category and the place you shopped.",
            ),
            _Para(
              'Bank: the amounts come off a statement, with the tax already '
              'inside them, so nothing is added. The choice stays put between '
              'expenses, for working through a statement.',
            ),
          ]),
          _Section('Date and store', [
            _Para(
              'The date starts as today, already selected, so you can type '
              'over it. Pick the store from the list, or tap one of the recent '
              'stores under the field.',
            ),
          ]),
          _Section('Receipt subtotal and main category', [
            _Para(
              'Pick the main category: the one most of the receipt is, like '
              'Groceries. The list puts the categories you use most at this '
              'store first, then the ones you use most anywhere.',
            ),
            _Para(
              'Type the subtotal printed on the receipt, before tax. If the '
              'whole receipt is one category, that is all: two entries, '
              'however long the receipt.',
            ),
            _Para(
              'With Gas, Car Payment or Tithing as the main category, there '
              'are no other categories: the amount you type is the whole '
              'expense.',
            ),
          ]),
          _Section('Other categories', [
            _Para(
              'Everything on the receipt that is not the main category goes '
              'here. Each item you enter is taken out of the subtotal, and the '
              'main category gets what is left, so you never add anything up.',
            ),
            _Para(
              'Choose the category from its list, the same way as the main '
              'category: start typing its name and press Enter once it is the '
              'only one that matches, or use the arrow keys. Then type how '
              'many lines of the receipt are in it and press Enter: that many '
              'boxes appear on the same line, Item 1, Item 2 and so on.',
            ),
            _Para(
              'Type each price before tax and press Enter to move to the next. '
              'Their total shows underneath. If you counted one short, Add '
              'item makes another box.',
            ),
            _Para(
              'Rebates and instant savings, like Costco\'s, are lines of their '
              'own on the receipt, so count them as items and type them with '
              'a minus: -3.00. A rebate on a main-category item needs nothing '
              'typed, because the subtotal already includes it.',
            ),
            _Para(
              'After the last item, the cursor goes to the next category. '
              'Press Enter there without choosing one when you have no more, '
              'or Shift+Enter in any item, and you are on to the note. '
              'Backspace on an empty category removes it.',
            ),
          ]),
          _Section('Totals', [
            _Para(
              'Under the lines, each category shows its amount before tax, '
              'its tax and its total, with the whole receipt\'s total last. '
              'Compare that total with the receipt: if they differ, a price '
              'was missed or mistyped.',
            ),
          ]),
          _Section('Typing amounts', [
            _Para(
              'Amounts fill from the cents up, like a till: typing 1, 5, 0 '
              'gives 1.50. There is no need to type the decimal point. A minus '
              'sign makes a refund.',
            ),
          ]),
          _Section('Location', [
            _Para(
              'Where you shopped, which decides the sales-tax rate. It starts '
              'as the store\'s usual place, or your home. Start typing a city '
              'to choose another.',
            ),
          ]),
          _Section('Saving', [
            _Para(
              'Save expense shows the receipt as it will be stored, under '
              '"Does this match your receipt?". If an amount or the tax differs '
              'from the paper, correct it there: the receipt wins.',
            ),
            _Para(
              'Save & New files it and clears the form for the next receipt. '
              'Save & Home files it and goes back to the home screen. Back '
              'returns to the form without saving.',
            ),
            _Para(
              'If something would stop the expense from saving, it is said '
              'beside the Save expense button while you type.',
            ),
          ]),
          _Section('Keyboard', [
            _Para(
              'Everything works without a mouse. Enter moves to the next field '
              'in the order a receipt is read: date, store, subtotal, main '
              'category, then each other category, its item count and its '
              'items, and finally the note.',
            ),
            _Para(
              'Enter in the note moves to Save expense, which shows a ring '
              'around it. Press Enter again to save. The check that follows '
              'opens with Save & New selected, so one more Enter files the '
              'expense and puts you back on the date of a fresh form.',
            ),
            _Para(
              'Tab and Shift+Tab move between fields and buttons, including '
              'the corrections in the check. Space or Enter '
              'presses a selected button. F1 opens this page.',
            ),
            _Para(
              'Hold Shift and use the arrow keys to jump to the nearest field '
              'in that direction: Shift+Up from the store goes back to the '
              'date, and Shift+Down from the subtotal goes to the main '
              'category and then the other categories.',
            ),
          ]),
        ],
      ),
    );
  }
}

class _Section extends StatelessWidget {
  const _Section(this.title, this.children);

  final String title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Semantics(
            header: true,
            child: Text(title, style: Theme.of(context).textTheme.titleMedium),
          ),
          const SizedBox(height: 8),
          ...children,
        ],
      ),
    );
  }
}

class _Para extends StatelessWidget {
  const _Para(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: ConstrainedBox(
        // A line a person can read without losing their place.
        constraints: const BoxConstraints(maxWidth: 640),
        child: Text(text, style: Theme.of(context).textTheme.bodyLarge),
      ),
    );
  }
}

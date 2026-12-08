import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api.dart' as api;
import '../api.dart'
    show
        CategoryDto,
        ContextDto,
        DraftRow,
        LocationDto,
        Preview,
        SubtotalDraft;
import '../dates.dart';
import '../money.dart';
import '../receipt_lines.dart';
import '../widgets/cents_field.dart';
import '../widgets/combobox.dart';
import '../widgets/date_field.dart';
import 'review_dialog.dart';

/// How long to wait after a keystroke before asking the core.
///
/// The preview runs on every change, and each one is a round trip plus a
/// SQLite read. Without this, typing "154.32" fires six of them and the
/// answers can land out of order, so the panel briefly shows the numbers for
/// "154.3" after the ones for "154.32".
const Duration _settle = Duration(milliseconds: 150);

/// How far in from the form's right edge every amount ends: the width of the
/// remove buttons beside the item boxes, so the subtotal, the items and the
/// totals make one column.
const double _amountEdge = 48;

/// Categories a receipt is never split from, by name in lower case — see
/// `_mainTakesAll`.
const Set<String> _neverSplit = {
  'gas',
  'car payment',
  'car payments',
  'tithing',
};

/// The core calls this screen makes, in one place so a test can stand in for
/// them without a database.
class EntryApi {
  const EntryApi({
    this.listCategories = api.listCategories,
    this.listMerchants = api.listMerchants,
    this.listLocations = api.listLocations,
    this.listAreas = api.listAreas,
    this.entryContext = api.entryContext,
    this.ensureLocation = api.ensureLocation,
    this.previewSubtotals = api.previewSubtotals,
    this.saveSubtotals = api.saveSubtotals,
  });

  final Future<List<CategoryDto>> Function() listCategories;
  final Future<List<api.MerchantDto>> Function() listMerchants;
  final Future<List<LocationDto>> Function() listLocations;
  final Future<List<api.AreaDto>> Function() listAreas;
  final Future<ContextDto> Function(String? merchant) entryContext;
  final Future<LocationDto> Function(String name) ensureLocation;
  final Future<Preview> Function(SubtotalDraft draft) previewSubtotals;
  final Future<int> Function(SubtotalDraft draft) saveSubtotals;
}

/// One item's price, before tax, in a box of its own.
class _Price {
  final TextEditingController text = TextEditingController();
  final FocusNode focus = FocusNode();

  void dispose() {
    text.dispose();
    focus.dispose();
  }
}

/// One category other than the main one: which it is, how many lines of the
/// receipt are in it, and a box for each.
class _Group {
  /// The category, picked from the same list as the main one.
  final TextEditingController category = TextEditingController();
  final FocusNode categoryFocus = FocusNode();
  CategoryDto? chosen;
  final TextEditingController count = TextEditingController();
  final FocusNode countFocus = FocusNode();
  final List<_Price> prices = [];

  bool get isBlank =>
      category.text.trim().isEmpty &&
      prices.every((p) => p.text.text.trim().isEmpty);

  GroupText get typed =>
      GroupText(chosen, [for (final p in prices) amountValue(p.text.text)]);

  /// Give the group [n] boxes, keeping what was typed in the ones that stay.
  void resize(int n) {
    while (prices.length < n) {
      prices.add(_Price());
    }
    while (prices.length > n) {
      prices.removeLast().dispose();
    }
  }

  void dispose() {
    category.dispose();
    categoryFocus.dispose();
    count.dispose();
    countFocus.dispose();
    for (final price in prices) {
      price.dispose();
    }
  }
}

/// The receipt entry form.
///
/// # You type what the receipt shows, and nothing else
///
/// A receipt gives you a subtotal per category. It also gives you a tax line
/// and a total, but both of those are *derivable* — and asking for a number the
/// app can work out means the two can disagree, which is then the user's
/// problem to adjudicate. So this form asks for the parts only: tax comes from
/// the location's sales-tax rate, and the total is the sum plus that tax.
///
/// # The numbers are never this file's opinion
///
/// Every change sends the rows to the core, which reconciles the amounts and
/// apportions the tax and returns exactly what a save would write. The
/// confirmation dialog renders that answer verbatim, so the figures on screen
/// are not the app's reading of the receipt — they *are* what will be stored.
///
/// That is also why this file contains no arithmetic. It never adds two
/// subtotals and never applies a rate; it asks, and it renders.
///
/// # A long receipt is two numbers
///
/// The receipt's subtotal, and the few lines that are not the main category.
/// The main category gets the rest — see `receipt_lines.dart` for the rules,
/// including how a rebate is entered.
class EntryScreen extends StatefulWidget {
  const EntryScreen({
    super.key,
    this.onSaved,
    this.core = const EntryApi(),
    this.editing,
  });

  /// Called after a receipt is written, so the screens behind can catch up.
  final VoidCallback? onSaved;

  /// An expense already saved, to change rather than add to. The form opens
  /// with it filled in, Save replaces it, and the form then closes.
  final api.ExpenseDto? editing;

  final EntryApi core;

  @override
  State<EntryScreen> createState() => _EntryScreenState();
}

class _EntryScreenState extends State<EntryScreen> {
  final TextEditingController _merchant = TextEditingController();
  final TextEditingController _place = TextEditingController();
  final TextEditingController _note = TextEditingController();

  /// The receipt's printed subtotal: optional, and when typed, what the main
  /// category's share is worked out from.
  final TextEditingController _subtotal = TextEditingController();
  final FocusNode _subtotalFocus = FocusNode();

  /// The category everything not said otherwise goes to.
  final TextEditingController _main = TextEditingController();
  final FocusNode _mainFocus = FocusNode();
  CategoryDto? _mainCategory;

  /// The categories other than the main one, each with its items.
  final List<_Group> _groups = [_Group()];

  /// Enter moves on: the field is done, the form is not. The chain runs date →
  /// store → subtotal → main category → each other category, its
  /// item count and its items → note → Save, which is the
  /// order a receipt is read in.
  final FocusNode _merchantFocus = FocusNode();
  final FocusNode _noteFocus = FocusNode();

  /// The Save expense button, which Enter in the note lands on: the form is
  /// filled in, and the next Enter files it. Nothing here needs a mouse.
  final FocusNode _saveFocus = FocusNode();
  /// Drives the date field's month segment, so a saved form can put the cursor
  /// back where the next receipt starts. `autofocus` cannot: it fires when the
  /// field appears, and the form is cleared in place rather than rebuilt.
  final FocusNode _dateFocus = FocusNode();

  /// Whether the figures being typed come off a bank statement rather than a
  /// receipt.
  ///
  /// A statement gives one number per charge with the tax already inside it,
  /// and it never breaks that tax out. A receipt gives a pre-tax subtotal and
  /// prints the tax separately. Adding a rate on top of a statement figure
  /// invents money nobody was charged, which is the same mistake untaxed
  /// categories exist to prevent — only here it is a property of the *source*
  /// rather than of the category.
  ///
  /// Kept across saves on purpose: reconciling a statement means working
  /// through a run of them, and re-picking the source for every line would be
  /// the decision this form exists to remove.
  bool _fromBank = false;

  String _date = today();
  List<CategoryDto> _categories = const [];
  List<String> _stores = const [];
  List<String> _places = const [];
  List<String> _recent = const [];
  Map<int, int> _categoryRates = const {};

  /// Receipts per category: (at this store, anywhere). The pickers put the
  /// likely ones first.
  Map<int, (int, int)> _usage = const {};
  String? _locationName;

  /// The location this form filled in last, to tell it from a user's choice.
  String? _lastDefaultPlace;

  /// The store the context was loaded for, so leaving the field unchanged does
  /// not cost a round trip and a repaint for no news.
  String? _loadedFor;
  bool _loadedOnce = false;

  Timer? _debounce;
  Preview? _preview;
  String? _problem;
  bool _saving = false;
  String? _saved;

  @override
  void initState() {
    super.initState();
    unawaited(_boot());
  }

  @override
  void dispose() {
    _debounce?.cancel();
    _merchant.dispose();
    _place.dispose();
    _note.dispose();
    _merchantFocus.dispose();
    _noteFocus.dispose();
    _saveFocus.dispose();
    _dateFocus.dispose();
    _subtotal.dispose();
    _subtotalFocus.dispose();
    _main.dispose();
    _mainFocus.dispose();
    for (final group in _groups) {
      group.dispose();
    }
    super.dispose();
  }

  Future<void> _boot() async {
    try {
      final results = await (
        widget.core.listCategories(),
        widget.core.listMerchants(),
        widget.core.listLocations(),
        widget.core.listAreas(),
      ).wait;
      final (categories, merchants, locations, areas) = results;
      if (!mounted) return;
      final known = locations.map((l) => l.name).toSet();
      setState(() {
        _categories = categories;
        _stores = [for (final m in merchants) m.name];
        // Places already shopped first, then every other jurisdiction the
        // state publishes. A name from the second list becomes a real location
        // on save, with the published rate and a link that follows the
        // quarterly refresh.
        _places = [
          for (final l in locations) l.name,
          for (final a in areas)
            if (!known.contains(a.name)) a.name,
        ];
      });
      final editing = widget.editing;
      if (editing != null) {
        _fillFrom(editing);
        await _loadContext(editing.merchantName, force: true);
        _schedulePreview();
      } else {
        await _loadContext(null);
      }
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    }
  }

  /// Fill the form in with a saved expense, the way it would have been typed.
  ///
  /// The largest category is the main one, and takes what the others leave of
  /// the subtotal; each of the others is a group with one price. An expense
  /// that recorded no tax opens as a bank figure, tax included, so nothing is
  /// added on top that was never charged. One with tax opens as a receipt, and
  /// its tax is worked out from the rate again, as it was when it was saved.
  void _fillFrom(api.ExpenseDto expense) {
    final bool bank = expense.tax == 0;
    final splits = [...expense.splits]
      ..sort((a, b) => b.amount.compareTo(a.amount));
    CategoryDto? named(int id) {
      for (final c in _categories) {
        if (c.id == id) return c;
      }
      return null;
    }

    setState(() {
      _fromBank = bank;
      _date = expense.txnDate;
      _merchant.text = expense.merchantName ?? '';
      _place.text = expense.locationName ?? '';
      _note.text = expense.notes ?? '';
      _subtotal.text =
          formatCents(fromCore(bank ? expense.total : expense.subtotal));
      if (splits.isNotEmpty) {
        _mainCategory = named(splits.first.categoryId);
        _main.text = _mainCategory?.name ?? '';
      }
      for (final group in _groups) {
        group.dispose();
      }
      _groups.clear();
      for (final split in splits.skip(1)) {
        final group = _Group()..chosen = named(split.categoryId);
        group.category.text = group.chosen?.name ?? '';
        group.count.text = '1';
        group.resize(1);
        group.prices.single.text.text =
            formatCents(fromCore(bank ? split.amount : split.subtotal));
        _groups.add(group);
      }
      if (_groups.isEmpty) _groups.add(_Group());
    });
  }

  /// What the app knows about this store.
  Future<void> _loadContext(String? merchant, {bool force = false}) async {
    // Leaving the store field commits it whether or not a letter changed, so
    // this runs on every tab-out. Reloading for a name we already hold would
    // be a round trip and a repaint for no news.
    if (!force && _loadedOnce && merchant == _loadedFor) return;
    try {
      final context = await widget.core.entryContext(merchant);
      if (!mounted) return;
      setState(() {
        _loadedFor = merchant;
        _loadedOnce = true;
        _locationName = context.locationName;
        _recent = context.recentMerchants;
        _categoryRates = {
          for (final rate in context.categoryRates) rate.categoryId: rate.ratePpm,
        };
        _usage = {
          for (final u in context.categoryUsage)
            u.categoryId: (u.atMerchant, u.overall),
        };
        // Filled in only when the user has not chosen one themselves: naming a
        // store must not silently move an expense already placed somewhere.
        if (_place.text.isEmpty || _place.text == _lastDefaultPlace) {
          _place.text = context.locationName ?? '';
        }
        _lastDefaultPlace = context.locationName ?? '';
      });
      // The store's remembered category is deliberately not filled in. A
      // category that appears by itself is one the user did not choose and may
      // not notice, and the receipt in their hand is the authority on what they
      // bought.
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    }
  }

  /// Every category, the likely ones first: most used at this store, then
  /// most used anywhere, then the alphabet — the one order a reader can
  /// predict among the never-used.
  List<CategoryDto> get _ordered {
    int here(CategoryDto c) => _usage[c.id]?.$1 ?? 0;
    int anywhere(CategoryDto c) => _usage[c.id]?.$2 ?? 0;
    return [..._categories]..sort((a, b) {
        final byStore = here(b).compareTo(here(a));
        if (byStore != 0) return byStore;
        final overall = anywhere(b).compareTo(anywhere(a));
        if (overall != 0) return overall;
        return a.name.toLowerCase().compareTo(b.name.toLowerCase());
      });
  }

  /// Whether the main category is one a receipt is never split from: a fill-up
  /// is fuel and nothing else, a car payment is the payment and tithing is
  /// the tithing, so none of them has other categories to ask about.
  ///
  /// By name, because there is no setting for it yet — a per-category
  /// "never split" would need its own column, and these are the categories
  /// the household has said it about.
  bool get _mainTakesAll =>
      _neverSplit.contains(_mainCategory?.name.trim().toLowerCase());

  /// The receipt as the lines describe it.
  ReceiptPlan get _plan => planReceipt(
        subtotal: amountValue(_subtotal.text),
        main: _mainCategory,
        // Hidden, and so not filed: anything typed there before Gas was
        // chosen comes back if the main category changes again.
        groups: _mainTakesAll
            ? const []
            : [for (final group in _groups) group.typed],
        taxIncluded: _fromBank,
      );

  /// The draft as the core wants it.
  SubtotalDraft _draft([List<DraftRow>? overrides]) {
    final place = _place.text.trim();
    return SubtotalDraft(
      txnDate: _date,
      merchant: _merchant.text.trim().isEmpty ? null : _merchant.text.trim(),
      location: place.isEmpty ? _locationName : place,
      rows: overrides ?? _plan.rows,
      notes: _note.text.trim().isEmpty ? null : _note.text.trim(),
      id: widget.editing?.id,
    );
  }

  void _schedulePreview() {
    _debounce?.cancel();
    _debounce = Timer(_settle, () => unawaited(_refreshPreview()));
  }

  Future<void> _refreshPreview() async {
    // A receipt the form cannot file — prices with no category, or more taken
    // than the subtotal holds — is said now, while it is being typed.
    final plan = _plan;
    if (plan.problem != null) {
      if (mounted) {
        setState(() {
          _preview = null;
          _problem = plan.problem;
        });
      }
      return;
    }
    final draft = _draft();
    if (draft.rows.isEmpty) {
      if (mounted) {
        setState(() {
          _preview = null;
          _problem = null;
        });
      }
      return;
    }
    try {
      final preview = await widget.core.previewSubtotals(draft);
      if (!mounted) return;
      setState(() {
        _preview = preview;
        _problem = null;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _preview = null;
        _problem = '$error';
      });
    }
  }

  /// Focus [node] once the frame that builds it is done.
  void _focusSoon(FocusNode Function() node) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) node().requestFocus();
    });
  }

  /// Enter on a category: on to its item count. Enter with none chosen means
  /// there are no more categories: on to the note.
  void _categoryDone(int index) {
    final group = _groups[index];
    (group.chosen == null ? _noteFocus : group.countFocus).requestFocus();
  }

  /// The count changed: the group gets that many boxes.
  void _countChanged(int index) {
    final group = _groups[index];
    setState(() => group.resize(int.tryParse(group.count.text) ?? 0));
    _schedulePreview();
  }

  void _countDone(int index) {
    final group = _groups[index];
    if (group.prices.isNotEmpty) group.prices.first.focus.requestFocus();
  }

  /// Enter on an item: the next item, and after the last, the next
  /// category — a new one, when this was the last category.
  void _priceDone(int index, int item) {
    final group = _groups[index];
    if (item + 1 < group.prices.length) {
      group.prices[item + 1].focus.requestFocus();
      return;
    }
    if (index + 1 < _groups.length) {
      _groups[index + 1].categoryFocus.requestFocus();
      return;
    }
    setState(() => _groups.add(_Group()));
    _focusSoon(() => _groups[index + 1].categoryFocus);
  }

  /// Shift+Enter in an item: the receipt is done, straight to the note —
  /// past any boxes left empty and without opening another category.
  KeyEventResult _itemKey(KeyEvent event) {
    if (event is! KeyDownEvent ||
        !HardwareKeyboard.instance.isShiftPressed ||
        (event.logicalKey != LogicalKeyboardKey.enter &&
            event.logicalKey != LogicalKeyboardKey.numpadEnter)) {
      return KeyEventResult.ignored;
    }
    _noteFocus.requestFocus();
    return KeyEventResult.handled;
  }

  /// One more box than counted: the count was a line short.
  void _addItem(int index) {
    final group = _groups[index];
    setState(() {
      group.resize(group.prices.length + 1);
      group.count.text = '${group.prices.length}';
    });
    _focusSoon(() => group.prices.last.focus);
  }

  void _removeGroup(int index) {
    setState(() {
      if (_groups.length == 1) {
        _groups.single.dispose();
        _groups[0] = _Group();
      } else {
        _groups.removeAt(index).dispose();
      }
    });
    _schedulePreview();
  }

  /// Backspace in the empty name of a blank category takes it away and
  /// goes back to the one above, so one Enter too many is undone by one key.
  KeyEventResult _categoryKey(int index, KeyEvent event) {
    if (event is! KeyDownEvent ||
        event.logicalKey != LogicalKeyboardKey.backspace ||
        index == 0 ||
        !_groups[index].isBlank) {
      return KeyEventResult.ignored;
    }
    final above = _groups[index - 1];
    _removeGroup(index);
    (above.prices.isNotEmpty ? above.prices.last.focus : above.countFocus)
        .requestFocus();
    return KeyEventResult.handled;
  }

  Future<void> _save() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _saved = null;
    });

    try {
      // Nothing is written until the user has seen the numbers and said yes.
      // The dialog re-previews through the core on every correction, so what
      // they approve is exactly what gets saved.
      final preview = await widget.core.previewSubtotals(_draft());
      if (!mounted) return;
      final outcome = await showReviewDialog(
        context: context,
        preview: preview,
        recompute: (edits) => widget.core.previewSubtotals(_draft(edits)),
        editing: widget.editing != null,
      );
      if (outcome == null || !mounted) return;

      final id = await widget.core.saveSubtotals(_draft(outcome.rows));
      if (!mounted) return;

      // An edit is one expense, done: close, rather than clear the form for a
      // next one that is not coming.
      if (widget.editing != null) {
        widget.onSaved?.call();
        Navigator.of(context).pop(true);
        return;
      }

      // Asked for in the dialog, honoured here. Popping with `true` rather
      // than navigating from inside the form: this screen is pushed as a
      // full-screen dialog and does not know what is underneath it, so where
      // "home" is stays the caller's business.
      if (outcome.then == SaveThen.home) {
        // Before leaving, not skipped by it: this is what tells the screens
        // underneath that there is a new expense, and Home is the one the
        // user is about to look at.
        widget.onSaved?.call();
        Navigator.of(context).pop(true);
        return;
      }
      // A blank form, not a re-run of the last one. Leaving the store and the
      // amounts on screen invites a second click that files the same expense
      // twice, and every field that survives is one the next expense has to be
      // checked against.
      setState(() {
        _saved = 'Saved expense #$id.';
        _merchant.clear();
        _place.clear();
        _note.clear();
        _date = today();
        _subtotal.clear();
        _main.clear();
        _mainCategory = null;
        for (final group in _groups) {
          group.dispose();
        }
        _groups
          ..clear()
          ..add(_Group());
        _preview = null;
        _problem = null;
      });
      // Forced past the "same store, nothing to do" guard, because one thing
      // has changed: this store was just shopped at, so the recent-store chips
      // are out of date by exactly this receipt.
      await _loadContext(null, force: true);
      if (mounted) {
        // Back to the top of a blank form, date selected. The alternative is a
        // cleared form with the cursor nowhere, which makes the next receipt
        // start with a hunt for the first field.
        _dateFocus.requestFocus();
      }
      widget.onSaved?.call();
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  /// The receipt's figures: its subtotal, the main category, the lines that
  /// are not it, and what everything comes to.
  List<Widget> _receipt(ThemeData theme) {
    final plan = _plan;
    final ordered = _ordered;
    final muted = theme.textTheme.bodySmall
        ?.copyWith(color: theme.colorScheme.onSurfaceVariant);
    final bool hasSubtotal = amountValue(_subtotal.text) != null;

    // Not a category already on this receipt: one receipt files each
    // category once, and a picker offering it again invites filing it twice.
    final mainOptions = [
      for (final c in ordered)
        if (!_groups.any((g) => g.chosen?.id == c.id)) c.name,
    ];
    final int? mainRate =
        _fromBank ? null : _categoryRates[_mainCategory?.id];

    return [
      _Field(
        label: _fromBank ? 'Charge amount' : 'Receipt subtotal',
        // On the right, where every amount on the form lines up, as the
        // prices do down the side of a receipt: the edge the item boxes end
        // at, short of the column their remove buttons sit in.
        child: Padding(
          padding: const EdgeInsets.only(right: _amountEdge),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              SizedBox(
                width: 200,
                child: CentsField(
                  key: const ValueKey('entry-subtotal'),
                  controller: _subtotal,
                  focusNode: _subtotalFocus,
                  onChanged: (_) {
                    setState(() {});
                    _schedulePreview();
                  },
                  onSubmitted: (_) => _mainFocus.requestFocus(),
                ),
              ),
              Padding(
                padding: const EdgeInsets.only(top: 4, right: 4),
                child: Text(
                  _fromBank ? 'Optional.' : 'Optional, before tax.',
                  style: muted,
                ),
              ),
            ],
          ),
        ),
      ),
      _Field(
        label: 'Main category',
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Combobox(
              key: const ValueKey('entry-main'),
              controller: _main,
              focusNode: _mainFocus,
              options: mainOptions,
              hint: 'Select a category',
              emptyLabel: 'No categories yet.',
              // Pick one, never invent one: categories are made on the Budget
              // screen, where the group they belong to is part of the question.
              strict: true,
              noMatchLabel:
                  'No category called “{typed}”. Add it on the Budget screen.',
              onSubmitted: () => (_mainTakesAll
                      ? _noteFocus
                      : _groups.first.categoryFocus)
                  .requestFocus(),
              onCommit: (name) {
                final match = _categories
                    .where((c) => c.name.toLowerCase() == name.toLowerCase())
                    .firstOrNull;
                setState(() => _mainCategory = match);
                _schedulePreview();
              },
            ),
            if (_fromBank && _mainCategory != null)
              Padding(
                padding: const EdgeInsets.only(top: 4, left: 4),
                child: Text('tax included', style: muted),
              )
            else if (mainRate != null)
              Padding(
                padding: const EdgeInsets.only(top: 4, left: 4),
                child: Text(categoryRateLabel(mainRate), style: muted),
              ),
          ],
        ),
      ),
      if (!_mainTakesAll)
        _Field(
          label: 'Other categories',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (int i = 0; i < _groups.length; i++)
                _groupBlock(i, plan.problems[i], ordered, theme),
              Padding(
                padding: const EdgeInsets.only(top: 4, left: 4),
                child: Text(
                  // How the other categories apply, which is the one thing about
                  // them that is not on the screen already.
                  hasSubtotal || _mainCategory != null
                      ? 'Each item here is taken out of the subtotal, and '
                          '${_mainCategory?.name ?? 'the main category'} gets '
                          'what is left. A rebate is an item of its own, typed '
                          'with a minus.'
                      : 'Each item here is taken out of the subtotal, and the '
                          'main category gets what is left. A rebate is an item '
                          'of its own, typed with a minus.',
                  style: muted,
                ),
              ),
            ],
          ),
        ),
      if (_preview case final preview?)
        _Field(
          label: 'Totals',
          child: Padding(
            padding: const EdgeInsets.only(right: _amountEdge),
            child: _Totals(preview: preview),
          ),
        ),
    ];
  }

  Widget _groupBlock(
    int index,
    String? problem,
    List<CategoryDto> ordered,
    ThemeData theme,
  ) {
    final group = _groups[index];
    final typed = [for (final p in group.prices) ?amountValue(p.text.text)];

    // The same list as the main category's, less the main category and those
    // other rows have taken: each category once per receipt.
    final options = [
      for (final c in ordered)
        if (c.id != _mainCategory?.id &&
            !_groups.any((g) => !identical(g, group) && g.chosen?.id == c.id))
          c.name,
    ];

    final Widget picker = Focus(
      canRequestFocus: false,
      skipTraversal: true,
      onKeyEvent: (_, event) => _categoryKey(index, event),
      child: Combobox(
        key: ValueKey('entry-group-$index'),
        controller: group.category,
        focusNode: group.categoryFocus,
        options: options,
        hint: 'Select a category',
        emptyLabel: 'No categories yet.',
        strict: true,
        noMatchLabel:
            'No category called “{typed}”. Add it on the Budget screen.',
        onSubmitted: () => _categoryDone(index),
        onCommit: (name) {
          final match = _categories
              .where((c) => c.name.toLowerCase() == name.toLowerCase())
              .firstOrNull;
          setState(() => group.chosen = match);
          _schedulePreview();
        },
      ),
    );

    final Widget count = SizedBox(
      width: 76,
      child: TextField(
        key: ValueKey('entry-count-$index'),
        controller: group.count,
        focusNode: group.countFocus,
        onChanged: (_) => _countChanged(index),
        onSubmitted: (_) => _countDone(index),
        textAlign: TextAlign.right,
        keyboardType: TextInputType.number,
        // Enough for any receipt; a slip to 900 would be 900 boxes.
        inputFormatters: [
          FilteringTextInputFormatter.digitsOnly,
          LengthLimitingTextInputFormatter(2),
        ],
        decoration: const InputDecoration(
          labelText: 'Items',
          isDense: true,
          border: OutlineInputBorder(),
        ),
      ),
    );

    // One box under another, the way the prices run down a receipt, in the
    // column on the right where every amount on the form lines up. The first
    // sits level with the count that made them.
    final Widget items = SizedBox(
      width: 128,
      child: Column(
        children: [
          for (int j = 0; j < group.prices.length; j++)
            Padding(
              padding: EdgeInsets.only(top: j == 0 ? 0 : 8),
              child: Focus(
                canRequestFocus: false,
                skipTraversal: true,
                onKeyEvent: (_, event) => _itemKey(event),
                child: CentsField(
                  key: ValueKey('entry-price-$index-$j'),
                  controller: group.prices[j].text,
                  focusNode: group.prices[j].focus,
                  label: 'Item ${j + 1}',
                  onChanged: (_) {
                    setState(() {});
                    _schedulePreview();
                  },
                  onSubmitted: (_) => _priceDone(index, j),
                ),
              ),
            ),
        ],
      ),
    );

    final Widget remove = SizedBox(
      width: _amountEdge,
      child: _groups.length == 1 && group.isBlank
          ? null
          : IconButton(
              onPressed: () => _removeGroup(index),
              icon: const Icon(Icons.close),
              iconSize: 20,
              tooltip: 'Remove this category',
            ),
    );

    return Padding(
      // Keyed by the group's own identity, so removing one never rebuilds the
      // field another is being typed into: the caret would go with it.
      key: ObjectKey(group),
      padding: const EdgeInsets.only(bottom: 12),
      child: LayoutBuilder(
        builder: (context, constraints) {
          // The items beside the category while there is room for them; on
          // the narrowest phones, under it, still on the right.
          final bool roomy = constraints.maxWidth >= 420;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(child: picker),
                  const SizedBox(width: 8),
                  count,
                  if (roomy && group.prices.isNotEmpty) ...[
                    const SizedBox(width: 12),
                    items,
                  ] else if (roomy)
                    const SizedBox(width: 140),
                  remove,
                ],
              ),
              if (!roomy && group.prices.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 8, right: _amountEdge),
                  child: Align(alignment: Alignment.centerRight, child: items),
                ),
              if (problem != null)
                Padding(
                  padding: const EdgeInsets.only(top: 4, left: 4),
                  child: Text(
                    problem,
                    style: theme.textTheme.bodySmall
                        ?.copyWith(color: theme.colorScheme.error),
                  ),
                ),
              // What the items come to before tax — the core's sum, once
              // there is more than one figure to add — beside the button for
              // one more, under the boxes.
              if (group.prices.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(right: _amountEdge),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.end,
                    children: [
                      if (typed.length > 1)
                        Text(
                          '= ${formatMoney(addUp(typed))} before tax',
                          style: theme.textTheme.bodySmall?.copyWith(
                              color: theme.colorScheme.onSurfaceVariant),
                        ),
                      const SizedBox(width: 8),
                      TextButton.icon(
                        onPressed: () => _addItem(index),
                        icon: const Icon(Icons.add, size: 18),
                        label: const Text('Add item'),
                      ),
                    ],
                  ),
                ),
            ],
          );
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final preview = _preview;
    // Blockers first, then warnings: an expense that cannot be saved should say
    // so while it is being typed rather than after the button is pressed.
    final String status = _problem ??
        (preview == null
            ? ''
            : [...preview.blockers, ...preview.warnings].join(' · '));
    final bool blocked = preview == null || !preview.canSave || _problem != null;

    return ListView(
      padding: const EdgeInsets.fromLTRB(16, 16, 16, 96),
      children: [
        _Field(
          label: 'From',
          child: Align(
            alignment: Alignment.centerLeft,
            child: SegmentedButton<bool>(
              segments: const [
                ButtonSegment(
                  value: false,
                  icon: Icon(Icons.receipt_long_outlined),
                  label: Text('Receipt'),
                ),
                ButtonSegment(
                  value: true,
                  icon: Icon(Icons.account_balance_outlined),
                  label: Text('Bank'),
                ),
              ],
              selected: {_fromBank},
              showSelectedIcon: false,
              onSelectionChanged: (picked) {
                setState(() => _fromBank = picked.first);
                // Every amount on screen just changed meaning, so the preview
                // is re-run rather than left showing tax that is no longer
                // being added.
                _schedulePreview();
              },
            ),
          ),
        ),
        _Field(
          label: 'Date',
          child: DateField(
            value: _date,
            focusNode: _dateFocus,
            // The first thing a receipt needs is its date, and it is already
            // filled in — so the form opens with it selected, ready to be
            // typed over or passed straight through with Enter.
            autofocus: true,
            onSubmitted: _merchantFocus.requestFocus,
            onChanged: (iso) {
              // Empty while the segments are half-typed. Keeping the last good
              // date would preview a receipt against a day the user is in the
              // middle of changing.
              setState(() => _date = iso);
              _schedulePreview();
            },
          ),
        ),
        _Field(
          label: 'Store',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Combobox(
                controller: _merchant,
                focusNode: _merchantFocus,
                options: _stores,
                // A partial name settles on the store it matches rather than
                // making a new one: the way stores get typed by mistake.
                pickFirstMatch: true,
                hint: 'Select a store',
                emptyLabel: 'No stores yet.',
                onSubmitted: _subtotalFocus.requestFocus,
                onCommit: (name) async {
                  await _loadContext(name.isEmpty ? null : name);
                  _schedulePreview();
                },
              ),
              if (_recent.isNotEmpty)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Wrap(
                    spacing: 8,
                    runSpacing: 4,
                    children: [
                      for (final name in _recent)
                        ActionChip(
                          label: Text(name),
                          onPressed: () {
                            _merchant.text = name;
                            unawaited(_loadContext(name).then((_) {
                              _schedulePreview();
                            }));
                          },
                        ),
                    ],
                  ),
                ),
            ],
          ),
        ),
        ..._receipt(theme),
        _Field(
          label: 'Location',
          child: Combobox(
            controller: _place,
            options: _places,
            hint: 'Start typing a city…',
            emptyLabel: 'Start typing to find a city.',
            // A search rather than a list to browse: there are four hundred
            // jurisdictions, and dropping them over the form on focus helps
            // nobody.
            openOnFocus: false,
            noMatchLabel: 'No Utah jurisdiction matches “{typed}”.',
            // Only a published jurisdiction, or somewhere already shopped. A
            // name the state does not publish would be created at 0% and
            // record no tax on every receipt filed against it — which is the
            // worst thing this app can do quietly.
            strict: true,
            onCommit: (name) async {
              if (name.isEmpty) {
                _schedulePreview();
                return;
              }
              // Created here rather than on save, because the preview has to be
              // able to name it: the core refuses a location it does not know,
              // and showing the home rate instead would put a wrong number on
              // screen.
              try {
                await widget.core.ensureLocation(name);
              } catch (error) {
                if (mounted) setState(() => _problem = '$error');
              }
              _schedulePreview();
            },
          ),
        ),
        _Field(
          label: 'Note',
          child: TextField(
            controller: _note,
            focusNode: _noteFocus,
            // On to the button rather than straight to saving: Enter here
            // ends the note, and filing the expense is worth a second,
            // deliberate press. A button that cannot be pressed cannot take
            // the focus either, so a blocked expense keeps the cursor here,
            // beside the message saying why.
            onSubmitted: (_) => _saveFocus.requestFocus(),
            decoration: const InputDecoration(
              hintText: 'optional',
              border: OutlineInputBorder(),
              isDense: true,
            ),
          ),
        ),
        const SizedBox(height: 8),
        Row(
          children: [
            FilledButton(
              focusNode: _saveFocus,
              // A ring that cannot be missed when the keyboard is on it, since
              // the next Enter or Space is going to save.
              style: ButtonStyle(
                side: WidgetStateProperty.resolveWith(
                  (states) => states.contains(WidgetState.focused)
                      ? BorderSide(width: 3, color: theme.colorScheme.onSurface)
                      : null,
                ),
              ),
              onPressed: _saving || blocked ? null : () => unawaited(_save()),
              child: Text(
                widget.editing == null ? 'Save expense' : 'Save changes',
              ),
            ),
            const SizedBox(width: 16),
            Expanded(
              child: Semantics(
                liveRegion: true,
                child: Text(
                  _saved ?? status,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: _problem != null ||
                            (preview?.blockers.isNotEmpty ?? false)
                        ? theme.colorScheme.error
                        : theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ),
            ),
          ],
        ),
      ],
    );
  }
}

class _Field extends StatelessWidget {
  const _Field({required this.label, required this.child});

  final String label;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Text(label, style: theme.textTheme.labelLarge),
          ),
          child,
        ],
      ),
    );
  }
}

/// What the receipt comes to, per category and in all — the core's preview,
/// rendered as it stands, so the figures are the ones a save would write.
class _Totals extends StatelessWidget {
  const _Totals({required this.preview});

  final Preview preview;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final muted = theme.textTheme.bodySmall
        ?.copyWith(color: theme.colorScheme.onSurfaceVariant);

    Widget line(String name, Cents subtotal, Cents tax, Cents amount,
        {bool grand = false}) {
      final style = grand
          ? theme.textTheme.titleMedium
          : theme.textTheme.bodyLarge;
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(name, style: style),
                  Text(
                    '${formatMoney(subtotal)} + ${formatMoney(tax)} tax',
                    style: muted,
                  ),
                ],
              ),
            ),
            Text(formatMoney(amount), style: style),
          ],
        ),
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final row in preview.rows)
          line(row.categoryName ?? 'Uncategorized', row.subtotal, row.tax,
              row.amount),
        const Divider(),
        line('Total', preview.subtotal, preview.tax, preview.total,
            grand: true),
      ],
    );
  }
}

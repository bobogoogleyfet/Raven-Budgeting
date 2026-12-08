import 'package:flutter/material.dart';

import '../../api.dart' as api;
import '../../api.dart' show StoreDto;

/// The stores the app knows, and a way to take one out of the store picker.
///
/// A store is made by saving a receipt under a name nobody has used, so a
/// slip of the keyboard makes one — "Cosco" beside Costco — and it then sits in
/// the picker for good. Each is listed with how many expenses are filed under
/// it, because that is how a mistake is recognised: the store with one
/// expense nobody remembers.
///
/// Removing archives the store rather than deleting it. Its expenses still
/// name it, so last month's report still says where the money went; it is
/// only gone from the picker and the recent-store buttons.
class StoresSection extends StatefulWidget {
  const StoresSection({
    super.key,
    this.load = api.listStores,
    this.remove = api.removeStore,
  });

  final Future<List<StoreDto>> Function() load;
  final Future<void> Function(int id) remove;

  @override
  State<StoresSection> createState() => _StoresSectionState();
}

class _StoresSectionState extends State<StoresSection> {
  List<StoreDto>? _stores;
  String? _problem;

  @override
  void initState() {
    super.initState();
    _refresh();
  }

  Future<void> _refresh() async {
    try {
      final stores = await widget.load();
      if (mounted) setState(() => _stores = stores);
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    }
  }

  Future<void> _confirmRemove(StoreDto store) async {
    final String filed = switch (store.expenseCount) {
      0 => 'No expenses are filed under it.',
      1 => 'Its one expense keeps the name.',
      final n => 'Its $n expenses keep the name.',
    };
    final bool? yes = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Remove ${store.name}?'),
        content: Text(
          'It will no longer be offered when you type a store. $filed',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            // Focused when the dialog opens, so from the keyboard Enter
            // removes it; Escape, or Shift+Tab to Cancel, keeps it.
            autofocus: true,
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Remove'),
          ),
        ],
      ),
    );
    if (yes != true || !mounted) return;
    try {
      await widget.remove(store.id);
      await _refresh();
    } catch (error) {
      if (mounted) setState(() => _problem = '$error');
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final stores = _stores;

    return ExpansionTile(
      key: const Key('settings-stores'),
      title: const Text('Stores'),
      subtitle: Text(
        stores == null
            ? 'The stores offered when you enter an expense'
            : '${stores.length} offered when you enter an expense',
      ),
      shape: const Border(),
      collapsedShape: const Border(),
      children: [
        if (_problem case final problem?)
          ListTile(
            title: Text(
              problem,
              style: TextStyle(color: theme.colorScheme.error),
            ),
          ),
        if (stores != null && stores.isEmpty)
          const ListTile(title: Text('No stores yet.')),
        for (final store in stores ?? const <StoreDto>[])
          ListTile(
            title: Text(store.name),
            subtitle: Text(switch (store.expenseCount) {
              0 => 'No expenses',
              1 => '1 expense',
              final n => '$n expenses',
            }),
            trailing: IconButton(
              onPressed: () => _confirmRemove(store),
              icon: const Icon(Icons.delete_outline),
              tooltip: 'Remove ${store.name}',
            ),
          ),
      ],
    );
  }
}

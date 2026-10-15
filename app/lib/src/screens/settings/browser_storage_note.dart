import 'package:flutter/material.dart';

/// What a browser does with the data, said once where sync is set up.
///
/// A page's storage is the browser's to keep or throw away. Safari clears a
/// site's storage after seven days without a visit, whatever the site asked
/// for; every browser clears it when somebody clears their browsing data; and
/// a private window forgets it on closing. None of that asks the app first.
/// So the page says so plainly, beside the one thing that protects against
/// it: another device holding a copy, kept current with the sync file below.
///
/// Deliberately a note and not a nag. It does not count days or interrupt
/// anything; the people it is for need to read it once.
class BrowserStorageNote extends StatelessWidget {
  const BrowserStorageNote({super.key});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Card(
      margin: EdgeInsets.zero,
      color: theme.colorScheme.tertiaryContainer,
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Kept in this browser only',
              style: theme.textTheme.titleSmall
                  ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
            ),
            const SizedBox(height: 4),
            Text(
              'Everything you enter is stored in this browser, on this device, '
              'and nowhere else. Browsers can clear it without asking — Safari '
              'does after seven days without a visit, and clearing browsing '
              'data does it anywhere. Keep another device up to date by '
              'exporting a sync file to it regularly, so your records are '
              'never only here.',
              style: theme.textTheme.bodySmall
                  ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
            ),
          ],
        ),
      ),
    );
  }
}

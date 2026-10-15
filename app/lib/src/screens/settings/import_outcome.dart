import 'package:flutter/material.dart';

import '../../api.dart';

/// What an import did, in full.
///
/// The three counts are the headline. Deferred changes and unknown kinds are
/// printed in full underneath rather than as a number, because both mean *data
/// did not arrive* and a count reads exactly like a clean import.
///
/// Top-level because two things import bundles now — a file somebody chose and
/// an exchange nobody watched — and the second one has more need of this than
/// the first: there was no human present to notice.
List<Widget> importOutcome(ThemeData theme, Applied applied) {
  final quiet =
      theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.onSurfaceVariant);
  return [
    const SizedBox(height: 12),
    Text('Applied ${applied.applied}', style: theme.textTheme.bodyMedium),
    Text('Changes taken, because they were newer than anything here.',
        style: quiet),
    const SizedBox(height: 8),
    Text('Ignored ${applied.ignored}', style: theme.textTheme.bodyMedium),
    Text('This device already had the same or newer. Nothing was lost.',
        style: quiet),
    const SizedBox(height: 8),
    Text('Conflicts ${applied.conflicts}', style: theme.textTheme.bodyMedium),
    Text(
      applied.conflicts == 0
          ? 'Nothing was edited on both devices at once.'
          : 'Both devices had changed the same thing. The later edit is in '
              'place and the earlier one was kept rather than dropped — '
              'losing a conflict does not mean that version was wrong. The '
              'receipts involved are back in the Inbox.',
      style: quiet,
    ),
    const SizedBox(height: 8),
    if (applied.deferred.isEmpty)
      Text('Deferred 0', style: theme.textTheme.bodyMedium)
    else
      Card(
        margin: EdgeInsets.zero,
        color: theme.colorScheme.tertiaryContainer,
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Deferred ${applied.deferred.length} — these did not arrive',
                style: theme.textTheme.titleSmall
                    ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
              ),
              const SizedBox(height: 4),
              Text(
                'Each one points at something that is not on this device, '
                'usually because an earlier file was never imported. Import '
                'that file if you still have it; otherwise export again from '
                'the other device once it has read this one’s reply.',
                style: theme.textTheme.bodySmall
                    ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
              ),
              const SizedBox(height: 8),
              for (final line in applied.deferred)
                Text(
                  line,
                  style: theme.textTheme.bodySmall
                      ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
                ),
            ],
          ),
        ),
      ),
    if (applied.unknownKinds.isNotEmpty) ...[
      const SizedBox(height: 8),
      Card(
        margin: EdgeInsets.zero,
        color: theme.colorScheme.tertiaryContainer,
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'This version does not understand: '
                '${applied.unknownKinds.join(', ')}',
                style: theme.textTheme.titleSmall
                    ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
              ),
              const SizedBox(height: 4),
              Text(
                'They were written by a newer release. Nothing was lost on '
                'the device that sent them — update this one and import the '
                'file again.',
                style: theme.textTheme.bodySmall
                    ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
              ),
            ],
          ),
        ),
      ),
    ],
  ];
}

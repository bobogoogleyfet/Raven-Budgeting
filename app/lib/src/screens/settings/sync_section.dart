import 'dart:typed_data' show Uint8List;

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';

import '../../api.dart';
import '../../browser/browser.dart';
import 'import_outcome.dart';
import 'phrase_field.dart';

typedef SyncStatusLoader = Future<SyncStatus> Function();
typedef BundleExporter = Future<Uint8List> Function({
  String? peer,
  required String phrase,
});
typedef DeliveryMarker = Future<void> Function({
  String? peer,
  required String phrase,
  required Uint8List bytes,
});
typedef BundleImporter = Future<Applied> Function({
  required Uint8List bytes,
  required String phrase,
});
typedef BundleWriter = Future<void> Function(String path, Uint8List bytes);
typedef BundleReader = Future<Uint8List> Function(String path);
typedef DirectoryFinder = Future<String> Function();
typedef FileDownloader = Future<void> Function(String name, Uint8List bytes);
typedef WholeExporter = Future<Uint8List> Function({required String phrase});
typedef RefusalLoader = Future<String?> Function();

/// Exchanging changes with another device, through a file.
///
/// # Why this is two buttons and not one
///
/// A file needs no server and no account. Each device writes what the other has
/// not seen into one sealed file; how that file travels — a synced folder, a
/// stick, a cable — is deliberately not the app's business, which is exactly
/// what makes all three work. So the app can offer "write one" and "read one",
/// and nothing in between.
///
/// # The phrase is the whole defence
///
/// A bundle is a household's entire ledger, left somewhere a second device can
/// reach it. It is encrypted with the pairing phrase and with nothing else, so
/// the phrase is obscured on screen, is never stored, and is never repeated
/// back in a message or an error — errors get pasted into bug reports.
///
/// # Why the file path is typed
///
/// A system file picker (`file_selector`) would be better and is the right
/// answer on mobile, where the destination genuinely comes from a document
/// picker. This is a text field for now: no new dependency, and a full path is
/// something a desktop user can paste.
///
/// A browser is the exception, because a page cannot write to a path or read
/// from one at all. There, exporting is a download and importing is the
/// browser's own file picker — the only two ways a file crosses into or out
/// of a page.
///
/// # Joining, and the file it needs
///
/// A device that has only just been opened has seeded its own chart of
/// accounts under uuids of its own, so importing another device's file would
/// put two of every category side by side. It *joins* instead: throws its seed
/// away and takes the other device's copy. Over Wi-Fi that is the Join button
/// in the section below; a browser has no Wi-Fi sync, so for it a file is the
/// only way, and this section offers the same step with a file.
///
/// The file has to be the right one. What Export writes on a paired device is
/// only what its peer has not been sent, and a join keeps nothing else, so the
/// other device writes a copy of everything for this instead — "For a new
/// device". The core refuses the wrong file before anything is thrown away,
/// and this section passes on why.
class SyncSection extends StatefulWidget {
  const SyncSection({
    super.key,
    this.loadStatus = syncStatus,
    this.export = exportBundle,
    this.exportWhole = exportForNewDevice,
    this.markSent = markDelivered,
    this.import = importBundle,
    this.join = joinBundle,
    this.loadRefusal = joinRefusal,
    this.writeFile = writeNewFile,
    this.readFile = readFileBytes,
    this.defaultDirectory = documentsDirectory,
    this.browser = kIsWeb,
    this.download = downloadFile,
    this.pick = pickFile,
    this.onStandingChanged,
  });

  /// Every call this section makes is injectable, and defaults to the real
  /// API. A widget test has no bridge behind it, so a screen that reached for
  /// the generated bindings directly could only be tested by starting Rust.
  final SyncStatusLoader loadStatus;
  final BundleExporter export;
  final WholeExporter exportWhole;
  final DeliveryMarker markSent;
  final BundleImporter import;
  final BundleImporter join;
  final RefusalLoader loadRefusal;
  final BundleWriter writeFile;
  final BundleReader readFile;
  final DirectoryFinder defaultDirectory;

  /// Download and pick rather than write and read paths. The last two are
  /// used only when this is set, and the three before them only when it is
  /// not.
  final bool browser;
  final FileDownloader download;
  final FilePicker pick;

  /// Called once a file has changed who this device syncs with — a join, or
  /// the import that pairs it — so the Wi-Fi service, which reads that only
  /// after its own exchanges, stops treating the device as unpaired.
  final Future<void> Function()? onStandingChanged;

  @override
  State<SyncSection> createState() => _SyncSectionState();
}

/// A downloaded bundle that nobody has yet said was kept.
typedef _Unconfirmed = ({String? peer, String phrase, Uint8List bytes});

class _SyncSectionState extends State<SyncSection> {
  final TextEditingController _exportPhrase = TextEditingController();
  final TextEditingController _exportPath = TextEditingController();
  final TextEditingController _importPhrase = TextEditingController();
  final TextEditingController _importPath = TextEditingController();
  final TextEditingController _joinPhrase = TextEditingController();
  final TextEditingController _joinPath = TextEditingController();

  SyncStatus? _status;
  String? _statusProblem;

  /// Why this device cannot join another, in the core's words; null when it
  /// can, or when it is paired and the question does not arise.
  String? _refusal;

  /// The device this file is for, when there is more than one to choose from.
  /// Left null with one peer or none: the core resolves that case itself, and
  /// with several it refuses rather than send one device's history to another.
  String? _peer;

  bool _showExportPhrase = false;
  bool _showImportPhrase = false;
  bool _showJoinPhrase = false;
  bool _exporting = false;
  bool _exportingWhole = false;
  bool _importing = false;
  bool _joining = false;

  String? _exportNote;
  bool _exportFailed = false;
  String? _importNote;
  bool _importFailed = false;
  Applied? _imported;
  String? _joinNote;
  bool _joinFailed = false;
  Applied? _joined;

  /// In a browser, the bundle last downloaded for a peer, until somebody says
  /// it was saved. See [_doExport] for why the page cannot tell.
  _Unconfirmed? _unconfirmed;
  bool _marking = false;

  @override
  void initState() {
    super.initState();
    _load();
    // A page has no directory to suggest: its exports are downloads, and the
    // browser decides where those land.
    if (!widget.browser) _fillInDefaultPath();
  }

  @override
  void dispose() {
    _exportPhrase.dispose();
    _exportPath.dispose();
    _importPhrase.dispose();
    _importPath.dispose();
    _joinPhrase.dispose();
    _joinPath.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final status = await widget.loadStatus();
      // Asked only of a device that is not paired: a paired one is not
      // offered a join at all, and the core's answer for it would only say so.
      String? refusal;
      if (!status.isPaired) {
        try {
          refusal = await widget.loadRefusal();
        } catch (error) {
          // Unanswerable is not the same as allowed. Joining throws this
          // device's records away, so the button stays off and says why.
          refusal = 'could not check whether this device has records of its '
              'own: $error';
        }
      }
      if (!mounted) return;
      setState(() {
        _status = status;
        _statusProblem = null;
        _refusal = refusal;
        // A peer that has gone away — or a second one that has appeared —
        // must not leave a stale name selected, since that name is what the
        // watermark would be written against.
        if (_peer != null && !status.peers.contains(_peer)) _peer = null;
      });
    } catch (error) {
      if (mounted) setState(() => _statusProblem = '$error');
    }
  }

  /// Offer somewhere to write, so the first export is one field rather than
  /// two. Only ever a suggestion: the user can put the file anywhere, and on a
  /// phone the real answer is a document picker.
  Future<void> _fillInDefaultPath() async {
    try {
      final dir = await widget.defaultDirectory();
      if (!mounted) return;
      final suggestion = '$dir$pathSeparator${defaultFileName()}';
      setState(() {
        if (_exportPath.text.isEmpty) _exportPath.text = suggestion;
      });
    } catch (_) {
      // A platform that cannot name a documents directory is not a failure
      // worth a message: the field simply starts empty and is typed into.
    }
  }

  /// Write everything the peer has not been sent, then record it as sent.
  ///
  /// The order is the point. The core deliberately does not advance the
  /// watermark when it builds a bundle, because a file that was written but
  /// never reached the other device must not count as delivered — everything
  /// in it would then never be sent again. From this side, writing the file
  /// *is* the delivery: the transport is a folder or a stick whose far end the
  /// app cannot see, so the last moment it can honestly vouch for is the
  /// moment the bytes are on disk.
  ///
  /// A browser cannot vouch even for that. A download is handed to the
  /// browser, which may save it, ask where to save it, or be told "cancel" —
  /// and tells the page none of it. Recording it as sent on the strength of
  /// the click would mean a cancelled download's contents never reach the
  /// other device. So in a browser the bundle is held until the user says it
  /// was kept, and only then marked; not saying so costs a re-send, not data.
  Future<void> _doExport() async {
    final phrase = _exportPhrase.text;
    final path = widget.browser ? '' : _exportPath.text.trim();
    if (phrase.isEmpty) {
      setState(() {
        _exportFailed = true;
        _exportNote = 'Enter the pairing phrase. It is the same phrase on both '
            'devices, and it is the only thing protecting the file on the way '
            'over.';
      });
      return;
    }
    if (!widget.browser && path.isEmpty) {
      setState(() {
        _exportFailed = true;
        _exportNote = 'Say where to write the file.';
      });
      return;
    }
    final status = _status;
    if (status != null && status.peers.length > 1 && _peer == null) {
      setState(() {
        _exportFailed = true;
        _exportNote = 'This database syncs with more than one device. Choose '
            'which one this file is for — guessing would send one device’s '
            'history to another.';
      });
      return;
    }

    setState(() {
      _exporting = true;
      _exportNote = null;
      _exportFailed = false;
      _unconfirmed = null;
    });
    try {
      final bytes = await widget.export(peer: _peer, phrase: phrase);
      final String written;
      if (widget.browser) {
        written = defaultFileName();
        await widget.download(written, bytes);
      } else {
        written = path;
        await widget.writeFile(path, bytes);
      }

      final paired = status?.isPaired ?? true;
      final addressee = _peer ?? (status?.peers.isNotEmpty ?? false ? status!.peers.first : null);
      String note = '${widget.browser ? 'Downloaded' : 'Wrote'} $written '
          '(${formatBytes(bytes.length)})'
          '${addressee == null ? '' : ' for $addressee'}.';
      if (paired && widget.browser) {
        _unconfirmed = (peer: _peer, phrase: phrase, bytes: bytes);
        note = '$note Your browser decides where downloads go and does not '
            'say whether this one was kept. Once it is saved, mark it as sent '
            'and the next file carries only what changes from now on; until '
            'then, the next file carries this history again.';
      } else if (paired) {
        try {
          // Only now, and only for a peer that exists: the file is on disk, so
          // from here it is the other device's to read.
          await widget.markSent(peer: _peer, phrase: phrase, bytes: bytes);
          note = '$note Marked as sent — the next file carries only what '
              'changes from now on. Move it however you like; it is sealed '
              'with the phrase, so it protects itself on the way.';
        } catch (error) {
          // The bytes are on disk either way, which is the part that matters.
          // Being unable to record it costs a re-send, not data.
          note = '$note Could not record it as sent, so the next file will '
              'carry this history again: $error';
        }
      } else {
        note = '$note This is the first file of a pairing: nothing here knows '
            'the other device yet, so nothing was recorded as sent and the '
            'next export carries the same history again. Import that device’s '
            'reply and it settles.';
      }
      if (!mounted) return;
      setState(() {
        _exportNote = note;
        _exportFailed = false;
      });
      await _load();
    } catch (error) {
      // Never the phrase, here or anywhere: an error message is the last place
      // a secret should turn up.
      if (mounted) {
        setState(() {
          _exportFailed = true;
          _exportNote = 'Could not write the file: $error';
        });
      }
    } finally {
      if (mounted) setState(() => _exporting = false);
    }
  }

  /// The user says the download was kept, which is the moment a browser
  /// export becomes a delivery.
  Future<void> _confirmSent() async {
    final sent = _unconfirmed;
    if (sent == null) return;
    setState(() => _marking = true);
    try {
      await widget.markSent(
        peer: sent.peer,
        phrase: sent.phrase,
        bytes: sent.bytes,
      );
      if (!mounted) return;
      setState(() {
        _unconfirmed = null;
        _exportFailed = false;
        _exportNote = 'Marked as sent — the next file carries only what '
            'changes from now on. Move it however you like; it is sealed with '
            'the phrase, so it protects itself on the way.';
      });
      await _load();
    } catch (error) {
      if (mounted) {
        setState(() {
          _exportFailed = true;
          _exportNote = 'Could not record it as sent, so the next file will '
              'carry this history again: $error';
        });
      }
    } finally {
      if (mounted) setState(() => _marking = false);
    }
  }

  Future<void> _doImport() async {
    final phrase = _importPhrase.text;
    final path = widget.browser ? '' : _importPath.text.trim();
    if (phrase.isEmpty) {
      setState(() {
        _importFailed = true;
        _importNote = 'Enter the pairing phrase the file was sealed with — the '
            'same one the other device used.';
      });
      return;
    }
    if (!widget.browser && path.isEmpty) {
      setState(() {
        _importFailed = true;
        _importNote = 'Say which file to read.';
      });
      return;
    }

    // Before anything is awaited: a browser opens its picker only from a
    // gesture it can still see, and one `await` is enough to lose it.
    final Future<PickedFile?>? picking =
        widget.browser ? widget.pick() : null;
    PickedFile? picked;
    if (picking != null) {
      try {
        picked = await picking;
      } catch (error) {
        if (mounted) {
          setState(() {
            _importFailed = true;
            _importNote = 'Could not read the file: $error';
          });
        }
        return;
      }
      // Closing the picker is a change of mind, not a failure.
      if (picked == null || !mounted) return;
    }

    setState(() {
      _importing = true;
      _importNote = null;
      _importFailed = false;
      _imported = null;
    });
    try {
      final bytes = picked?.bytes ?? await widget.readFile(path);
      final applied = await widget.import(bytes: bytes, phrase: phrase);
      if (!mounted) return;
      setState(() {
        _imported = applied;
        _importNote = 'Read ${picked?.name ?? path}.';
        _importFailed = false;
      });
      // Conflicts recorded by this import are waiting for a human, and the
      // sending device is now a peer even if it was not one a moment ago.
      await _load();
      await widget.onStandingChanged?.call();
    } catch (error) {
      if (mounted) {
        setState(() {
          _importFailed = true;
          _importNote = '$error';
        });
      }
    } finally {
      if (mounted) setState(() => _importing = false);
    }
  }

  /// Write a copy of everything here, for a device that will join from it.
  ///
  /// Shares the export's phrase and path: it is the same phrase, and a second
  /// pair of boxes for the same two answers would be two places to mistype
  /// them. Never marked as sent — there is nobody to mark it against until
  /// the new device's first file comes back, and that file acknowledges what
  /// this one carried.
  Future<void> _doExportWhole() async {
    final phrase = _exportPhrase.text;
    final path = widget.browser ? '' : _exportPath.text.trim();
    if (phrase.isEmpty) {
      setState(() {
        _exportFailed = true;
        _exportNote = 'Enter the pairing phrase. The new device needs the same '
            'phrase to open the file, and it is the only thing protecting it '
            'on the way over.';
      });
      return;
    }
    if (!widget.browser && path.isEmpty) {
      setState(() {
        _exportFailed = true;
        _exportNote = 'Say where to write the file.';
      });
      return;
    }

    setState(() {
      _exportingWhole = true;
      _exportNote = null;
      _exportFailed = false;
      _unconfirmed = null;
    });
    try {
      final bytes = await widget.exportWhole(phrase: phrase);
      final String written;
      if (widget.browser) {
        written = newDeviceFileName();
        await widget.download(written, bytes);
      } else {
        written = path;
        await widget.writeFile(path, bytes);
      }
      if (!mounted) return;
      setState(() {
        _exportFailed = false;
        _exportNote = '${widget.browser ? 'Downloaded' : 'Wrote'} $written '
            '(${formatBytes(bytes.length)}), a copy of everything on this '
            'device. On the new device, choose Join with a file and pick it. '
            'Nothing here was marked as sent: the new device introduces itself '
            'with its first file back.';
      });
    } catch (error) {
      if (mounted) {
        setState(() {
          _exportFailed = true;
          _exportNote = 'Could not write the file: $error';
        });
      }
    } finally {
      if (mounted) setState(() => _exportingWhole = false);
    }
  }

  /// Take another device's records from a file, replacing everything here.
  ///
  /// The file is chosen before the question is asked, not after: a browser
  /// opens its picker only from a gesture it can still see, and a dialog in
  /// between is enough to lose it. Reading a file changes nothing, so asking
  /// second costs nothing — and it lets the question name the file.
  Future<void> _doJoin(BuildContext context) async {
    final phrase = _joinPhrase.text;
    final path = widget.browser ? '' : _joinPath.text.trim();
    if (phrase.isEmpty) {
      setState(() {
        _joinFailed = true;
        _joinNote = 'Enter the pairing phrase the file was sealed with — the '
            'same one the other device used.';
      });
      return;
    }
    if (!widget.browser && path.isEmpty) {
      setState(() {
        _joinFailed = true;
        _joinNote = 'Say which file to join from.';
      });
      return;
    }

    // Before anything is awaited, for the reason above.
    final Future<PickedFile?>? picking =
        widget.browser ? widget.pick() : null;
    final String name;
    final Uint8List bytes;
    try {
      if (picking != null) {
        final picked = await picking;
        // Closing the picker is a change of mind, not a failure.
        if (picked == null || !mounted) return;
        name = picked.name;
        bytes = picked.bytes;
      } else {
        name = path;
        bytes = await widget.readFile(path);
      }
    } catch (error) {
      if (mounted) {
        setState(() {
          _joinFailed = true;
          _joinNote = 'Could not read the file: $error';
        });
      }
      return;
    }
    if (!context.mounted) return;

    final agreed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Join with this file?'),
        content: Text(
          'Everything on this device is replaced by the records in $name — '
          'categories, budgets and receipts alike. Do this only on a device '
          'with nothing of its own yet.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Join'),
          ),
        ],
      ),
    );
    if (!(agreed ?? false) || !mounted) return;

    setState(() {
      _joining = true;
      _joinNote = null;
      _joinFailed = false;
      _joined = null;
    });
    try {
      final applied = await widget.join(bytes: bytes, phrase: phrase);
      if (!mounted) return;
      setState(() {
        _joined = applied;
        _joinFailed = false;
        _joinNote = 'Joined from $name. This device now carries the other '
            'device’s records, and the two keep up with each other by file '
            'from here: export to send what changes here, import what the '
            'other device sends back.';
      });
      await _load();
      await widget.onStandingChanged?.call();
    } catch (error) {
      // The core's refusals are sentences meant for this: the device has work
      // of its own, is already paired, or the file is an ordinary exchange
      // rather than a copy of everything. Nothing was replaced in any of them.
      if (mounted) {
        setState(() {
          _joinFailed = true;
          _joinNote = 'Nothing was changed. ${_sentence(_reason(error))}';
        });
      }
    } finally {
      if (mounted) setState(() => _joining = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final SyncStatus? status = _status;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text('Sync', style: theme.textTheme.titleMedium),
        const SizedBox(height: 8),
        Text(
          'Two devices keep up with each other by passing a file. There is no '
          'server and no account: each device writes what the other has not '
          'seen, and the file travels however you like — a synced folder, a '
          'stick, a cable.',
          style: theme.textTheme.bodyMedium
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
        ),
        const SizedBox(height: 16),
        if (_statusProblem != null)
          Text(
            'Could not read the sync status: $_statusProblem',
            style: theme.textTheme.bodyMedium
                ?.copyWith(color: theme.colorScheme.error),
          ),
        if (status != null) ..._identity(theme, status),
        // First for a device that is not paired yet, because for one with
        // nothing of its own it is the first thing to do; and kept on screen
        // after a join, only to say how it went.
        if (status != null && (!status.isPaired || _joinNote != null))
          ..._joinSection(context, theme, status),
        const SizedBox(height: 24),
        Text('Export', style: theme.textTheme.titleSmall),
        const SizedBox(height: 4),
        Text(
          [
            widget.browser
                ? 'Puts everything the other device has not been sent into '
                    'one sealed file, which your browser downloads.'
                : 'Writes everything the other device has not been sent into '
                    'one sealed file.',
            'A device with nothing of its own yet — a new phone, or this app '
                'in a browser — needs a copy of everything instead: make it '
                'with For a new device, and join from it there.',
          ].join(' '),
          style: theme.textTheme.bodySmall
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
        ),
        const SizedBox(height: 12),
        if (status != null && status.peers.length > 1) ...[
          DropdownMenu<String>(
            initialSelection: _peer,
            label: const Text('Send to'),
            helperText: 'Which device this file is for.',
            onSelected: (value) => setState(() => _peer = value),
            dropdownMenuEntries: [
              for (final peer in status.peers)
                DropdownMenuEntry<String>(value: peer, label: peer),
            ],
          ),
          const SizedBox(height: 12),
        ],
        phraseField(
          // Keyed because the two phrase boxes are deliberately labelled the
          // same — it is the same phrase — and a test has to be able to say
          // which one it means.
          fieldKey: const Key('export-phrase'),
          controller: _exportPhrase,
          label: 'Pairing phrase',
          shown: _showExportPhrase,
          onToggle: () =>
              setState(() => _showExportPhrase = !_showExportPhrase),
          helper: 'The same phrase on both devices. It is what the file is '
              'encrypted with, and it is not stored anywhere — nothing can '
              'read a file whose phrase is lost.',
        ),
        if (!widget.browser) ...[
          const SizedBox(height: 12),
          TextField(
            key: const Key('export-path'),
            controller: _exportPath,
            decoration: const InputDecoration(
              labelText: 'Write to',
              helperText: 'The full path of the file to write. It must not '
                  'already exist.',
              border: OutlineInputBorder(),
            ),
          ),
        ],
        const SizedBox(height: 12),
        // A Wrap rather than a Row: two buttons side by side are wider than a
        // phone held upright once the text is enlarged, and a Row would clip.
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            FilledButton(
              onPressed: _exporting || _exportingWhole ? null : () => _doExport(),
              child: Text(
                widget.browser
                    ? (_exporting ? 'Preparing…' : 'Download')
                    : (_exporting ? 'Writing…' : 'Export'),
              ),
            ),
            OutlinedButton(
              key: const Key('export-whole'),
              onPressed: _exporting || _exportingWhole
                  ? null
                  : () => _doExportWhole(),
              child: Text(
                _exportingWhole
                    ? (widget.browser ? 'Preparing…' : 'Writing…')
                    : 'For a new device',
              ),
            ),
          ],
        ),
        if (_exportNote != null) ...[
          const SizedBox(height: 8),
          Semantics(
            liveRegion: true,
            child: Text(
              _exportNote!,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: _exportFailed
                    ? theme.colorScheme.error
                    : theme.colorScheme.onSurfaceVariant,
              ),
            ),
          ),
        ],
        if (_unconfirmed != null) ...[
          const SizedBox(height: 8),
          OutlinedButton(
            onPressed: _marking ? null : () => _confirmSent(),
            child: Text(_marking ? 'Recording…' : 'Mark as sent'),
          ),
        ],
        const SizedBox(height: 24),
        Text('Import', style: theme.textTheme.titleSmall),
        const SizedBox(height: 4),
        Text(
          [
            widget.browser
                ? 'Applies a file the other device wrote. Enter the phrase '
                    'first, then choose the file.'
                : 'Applies a file the other device wrote.',
            // An unpaired device that could join is the one that must not
            // import: both devices seeded the same categories under different
            // ids, so importing puts two of each side by side.
            if (status != null && !status.isPaired && _refusal == null)
              'This device is not paired yet, so if it has nothing of its own, '
                  'join with a file above instead — importing would put the '
                  'other device’s categories beside this one’s.',
          ].join(' '),
          style: theme.textTheme.bodySmall
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
        ),
        const SizedBox(height: 12),
        phraseField(
          fieldKey: const Key('import-phrase'),
          controller: _importPhrase,
          label: 'Pairing phrase',
          shown: _showImportPhrase,
          onToggle: () =>
              setState(() => _showImportPhrase = !_showImportPhrase),
          helper: 'The phrase the file was sealed with.',
        ),
        if (!widget.browser) ...[
          const SizedBox(height: 12),
          TextField(
            key: const Key('import-path'),
            controller: _importPath,
            decoration: const InputDecoration(
              labelText: 'Read from',
              helperText: 'The full path of the file to apply.',
              border: OutlineInputBorder(),
            ),
          ),
        ],
        const SizedBox(height: 12),
        Row(
          children: [
            FilledButton.tonal(
              onPressed: _importing ? null : () => _doImport(),
              child: Text(
                _importing
                    ? 'Reading…'
                    : (widget.browser ? 'Choose file…' : 'Import'),
              ),
            ),
          ],
        ),
        if (_importNote != null) ...[
          const SizedBox(height: 8),
          Semantics(
            liveRegion: true,
            child: Text(
              _importNote!,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: _importFailed
                    ? theme.colorScheme.error
                    : theme.colorScheme.onSurfaceVariant,
              ),
            ),
          ),
        ],
        if (_imported != null) ...importOutcome(theme, _imported!),
      ],
    );
  }

  /// Taking another device's records from a file, for a device with none of
  /// its own.
  ///
  /// Shown with its button off, and the core's reason beside it, when this
  /// device cannot join: a greyed button with no explanation reads as broken,
  /// and the reasons are ones a person can act on — export or merge the work
  /// that is here, or import rather than join a device it already syncs with.
  List<Widget> _joinSection(
    BuildContext context,
    ThemeData theme,
    SyncStatus status,
  ) {
    final refusal = _refusal;
    final offered = !status.isPaired;
    return [
      const SizedBox(height: 24),
      Text('Join with a file', style: theme.textTheme.titleSmall),
      // How to do it, only while it can still be done: once joined, the
      // outcome below is all there is left to say.
      if (offered) ...[
        const SizedBox(height: 4),
        Text(
          [
            'For a device with nothing of its own yet. It takes a copy of '
                'everything on the other device — categories, budgets and '
                'receipts — in place of what is here, and from then on the two '
                'keep up with each other by file. On the other device, make '
                'the file with For a new device.',
            if (widget.browser) 'Enter the phrase first, then choose the file.',
          ].join(' '),
          style: theme.textTheme.bodySmall
              ?.copyWith(color: theme.colorScheme.onSurfaceVariant),
        ),
      ],
      if (offered && refusal != null) ...[
        const SizedBox(height: 12),
        Card(
          key: const Key('join-refusal'),
          margin: EdgeInsets.zero,
          color: theme.colorScheme.tertiaryContainer,
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  'This device can’t join',
                  style: theme.textTheme.titleSmall
                      ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
                ),
                const SizedBox(height: 4),
                Text(
                  _sentence(refusal),
                  style: theme.textTheme.bodySmall
                      ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
                ),
              ],
            ),
          ),
        ),
      ],
      // No boxes to fill in for a join that cannot happen; the button stays,
      // off, so the card above is plainly the reason it is off.
      if (offered && refusal == null) ...[
        const SizedBox(height: 12),
        phraseField(
          fieldKey: const Key('join-phrase'),
          controller: _joinPhrase,
          label: 'Pairing phrase',
          shown: _showJoinPhrase,
          onToggle: () => setState(() => _showJoinPhrase = !_showJoinPhrase),
          helper: 'The phrase the other device sealed the file with.',
        ),
        if (!widget.browser) ...[
          const SizedBox(height: 12),
          TextField(
            key: const Key('join-path'),
            controller: _joinPath,
            decoration: const InputDecoration(
              labelText: 'Read from',
              helperText: 'The full path of the file the other device wrote '
                  'for a new device.',
              helperMaxLines: 2,
              border: OutlineInputBorder(),
            ),
          ),
        ],
      ],
      if (offered) ...[
        const SizedBox(height: 12),
        FilledButton.tonal(
          key: const Key('join-button'),
          onPressed:
              _joining || refusal != null ? null : () => _doJoin(context),
          child: Text(
            _joining
                ? 'Joining…'
                : (widget.browser ? 'Choose file and join…' : 'Join'),
          ),
        ),
      ],
      if (_joinNote != null) ...[
        const SizedBox(height: 8),
        Semantics(
          liveRegion: true,
          child: Text(
            _joinNote!,
            style: theme.textTheme.bodyMedium?.copyWith(
              color: _joinFailed
                  ? theme.colorScheme.error
                  : theme.colorScheme.onSurfaceVariant,
            ),
          ),
        ),
      ],
      if (_joined != null) ...importOutcome(theme, _joined!),
    ];
  }

  /// A refusal as the core worded it, without the category label it files
  /// every refusal under. "invalid input:" is true of a file that holds only
  /// recent changes, and tells the person reading it nothing they can use.
  String _reason(Object error) {
    const label = 'invalid input: ';
    final text = '$error';
    return text.startsWith(label) ? text.substring(label.length) : text;
  }

  /// The core's reasons are clauses, written to follow "cannot join:"; on a
  /// card of their own they read as a sentence.
  String _sentence(String reason) {
    if (reason.isEmpty) return reason;
    final capital = reason[0].toUpperCase() + reason.substring(1);
    return capital.endsWith('.') ? capital : '$capital.';
  }

  /// Who this device is, and who it syncs with.
  List<Widget> _identity(ThemeData theme, SyncStatus status) {
    final quiet =
        theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.onSurfaceVariant);
    return [
      Text('This device', style: theme.textTheme.labelMedium),
      const SizedBox(height: 4),
      SelectableText(status.thisDevice, style: theme.textTheme.bodyMedium),
      const SizedBox(height: 4),
      Text(
        'The name of this database, not of the machine. A backup restored onto '
        'new hardware carries on as this same device.',
        style: quiet,
      ),
      const SizedBox(height: 16),
      Text('Syncs with', style: theme.textTheme.labelMedium),
      const SizedBox(height: 4),
      if (status.peers.isEmpty)
        Text(
          'No other device yet. If this one has nothing of its own, join '
          'another device’s copy with a file; otherwise export a file and '
          'import it there to start a pairing.',
          style: quiet,
        )
      else
        for (final peer in status.peers)
          SelectableText(peer, style: theme.textTheme.bodyMedium),
      if (status.openConflicts > 0) ...[
        const SizedBox(height: 16),
        Card(
          margin: EdgeInsets.zero,
          color: theme.colorScheme.tertiaryContainer,
          child: Padding(
            padding: const EdgeInsets.all(12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  '${status.openConflicts} '
                  '${status.openConflicts == 1 ? 'disagreement' : 'disagreements'} '
                  'waiting to be looked at',
                  style: theme.textTheme.titleSmall
                      ?.copyWith(color: theme.colorScheme.onTertiaryContainer),
                ),
                const SizedBox(height: 4),
                Text(
                  'Both devices changed the same thing. The later edit is in '
                  'place and the earlier one was kept rather than dropped — '
                  'losing a disagreement does not mean that version was wrong. '
                  'The receipts involved are flagged in the Inbox.',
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

}

/// A size a person can read, for the "wrote it" message.
String formatBytes(int bytes) {
  if (bytes < 1024) return '$bytes bytes';
  final double kb = bytes / 1024;
  if (kb < 1024) return '${kb.toStringAsFixed(1)} kB';
  return '${(kb / 1024).toStringAsFixed(1)} MB';
}

/// A name for a file that does not exist yet.
///
/// Stamped with the local date and time because a sync file is never
/// overwritten, so a fixed name would refuse the second export of the day and
/// leave the user renaming things by hand.
String defaultFileName([DateTime? now]) {
  final when = now ?? DateTime.now();
  String two(int n) => n.toString().padLeft(2, '0');
  return 'raven-${when.year}${two(when.month)}${two(when.day)}'
      '-${two(when.hour)}${two(when.minute)}.paccsync';
}

/// A name for a copy of everything, made for a device that will join.
///
/// Named apart from an ordinary exchange file because the two look identical
/// in a downloads folder and only one of them can be joined from; the new
/// device's picker shows the name and nothing else.
String newDeviceFileName([DateTime? now]) =>
    defaultFileName(now).replaceFirst('raven-', 'raven-new-device-');

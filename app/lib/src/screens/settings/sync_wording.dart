/// What the Sync section says, in words for somebody who does not know or care
/// how syncing works.
///
/// # Why the words live apart from the widget
///
/// The service and the transport describe trouble for whoever is debugging:
/// the status, which request, what the relay was asked. None of that means
/// anything to the person holding the phone, who needs two things — what
/// happened, and what to do about it — in a sentence each at most. Keeping
/// every sentence the section can show in one file is what lets a test read
/// them all and check that none of them slips back into jargon.
///
/// # The vocabulary
///
/// *Sync*, never "online sync" or the relay. The *sync code* is the six words
/// (never "phrase"). The *server password* is the relay key, asked for when
/// the server needs it and never kept. The other devices are *Other device 1,
/// 2, …*, never an id.
library;

import '../../api.dart' show PeerSummary;
import '../../sync/relay_sync.dart';

/// The line under the section's title.
const String syncSummary =
    'Keep your budget the same on your phone, computer, and anyone you share '
    'it with.';

const String syncUnavailable = 'Sync isn’t available in this version of the app.';

const String syncOffHint =
    'Set up sync on the device that has your budget. Join on the others.';

const String syncPasswordHelper = 'The password made when the sync server was '
    'set up. It isn’t saved on this device.';

const String syncSetUpAgain =
    'Sync needs to be set up again. Enter the server password.';

const String syncCodeHelp = 'Type these words on the other device. Keep them '
    'private — anyone with them can see your budget.';

const String syncJoinHelp = 'Type the 6 words from your other device.';

const String syncAddDeviceHelp = 'On the other device, open Settings and tap '
    'Join with a sync code. The code works for 7 days.';

const String syncTurnOffWarning = 'Nothing is deleted. This device just stops '
    'getting changes until you turn sync back on.';

const String syncRemoveWarning = 'It won’t be deleted from that device. It can '
    'join again with the sync code.';

const String syncBrowserNote = 'This browser can erase its data. Keep sync on so '
    'your budget is also on another device.';

const String syncWrongPassword = 'That server password isn’t right.';

const String syncNoBudgetFound = 'No budget found for those words. Check them '
    'for typos, or tap Add another device on your other device — codes stop '
    'working after 7 days.';

const String syncNotACode =
    'That doesn’t look like a sync code. It’s the 6 words shown on your other '
    'device.';

const String syncCantReach = 'Can’t reach sync right now — will keep trying';

/// The other devices in a fixed order, so "Other device 2" is the same device
/// every time the list is drawn: by id, which never changes.
List<PeerSummary> orderedDevices(List<PeerSummary> devices) =>
    [...devices]..sort((a, b) => a.device.compareTo(b.device));

/// What a device is called on screen: "Other device 1", "Other device 2", …
/// in [orderedDevices] order. A device not in the list is just "another
/// device".
String deviceName(String device, List<PeerSummary> devices) {
  final index = orderedDevices(devices).indexWhere((d) => d.device == device);
  return index < 0 ? 'another device' : 'Other device ${index + 1}';
}

/// Why this device cannot join, from the core's reason.
///
/// The core gives one of two: the device has entries of its own, or it has
/// synced before. Either way joining would cost something, so it is refused,
/// and what to do instead is said.
String joinRefusalWords(String refusal) {
  if (refusal.contains('already syncing')) {
    return 'This device has synced before, so it can’t join again. Tap Set up '
        'sync to turn sync back on.';
  }
  return 'This device already has its own budget, and joining would erase it. '
      'To share this one instead, tap Set up sync here.';
}

/// The sentence for a kind of trouble, while sync is on.
///
/// [state] supplies the devices, for trouble that is about one of them;
/// [browser] decides whether there is an Advanced setting to point at.
String troubleWords(
  SyncTrouble trouble,
  RelaySyncState state, {
  required bool browser,
}) {
  switch (trouble) {
    case SyncTrouble.unavailable:
      return syncUnavailable;
    case SyncTrouble.offline:
    case SyncTrouble.serverTrouble:
      return syncCantReach;
    case SyncTrouble.serverFull:
      return 'The sync server is full. Open the app on your other devices so '
          'they can catch up.';
    case SyncTrouble.notAccepted:
    case SyncTrouble.needsJoinAgain:
      return 'This device needs to join again. Turn off sync, then join with the '
          'sync code from your other device.';
    case SyncTrouble.wrongPassword:
      return syncWrongPassword;
    case SyncTrouble.wrongAddress:
      return browser
          ? 'Can’t find the sync server. Please try again later.'
          : 'Can’t find the sync server. Check its address under Advanced.';
    case SyncTrouble.cannotOpen:
      return 'Some changes from another device couldn’t be added here. Update '
          'the app on this device.';
    case SyncTrouble.deviceFull:
    case SyncTrouble.devices:
      final full = state.peerTroubles.entries
          .where((e) => e.value == SyncTrouble.deviceFull)
          .map((e) => e.key)
          .firstOrNull;
      if (full != null) {
        return '‘${deviceName(full, state.devices)}’ hasn’t synced in a long '
            'time. You can remove it below.';
      }
      final other = state.peerTroubles.keys.firstOrNull;
      return other == null
          ? 'Couldn’t send your changes to another device. Will keep trying.'
          : 'Couldn’t send your changes to ‘${deviceName(other, state.devices)}’. '
              'Will keep trying.';
    case SyncTrouble.other:
      return 'Something went wrong with sync. It will try again soon.';
  }
}

/// The sentence for a button that failed: setting up, joining, adding a
/// device, removing one.
String errorWords(Object error, {required bool browser}) {
  if (error is RelayJoinException) {
    switch (error.kind) {
      case RelayJoinProblem.refused:
        return joinRefusalWords(error.message);
      case RelayJoinProblem.invalidPhrase:
        return syncNotACode;
      case RelayJoinProblem.noInvite:
        return syncNoBudgetFound;
      case RelayJoinProblem.failed:
        break;
    }
  }
  final trouble = troubleOf(error);
  return switch (trouble) {
    SyncTrouble.other => 'Something went wrong. Please try again.',
    SyncTrouble.offline || SyncTrouble.serverTrouble =>
      'Can’t reach sync right now. Check your internet and try again.',
    _ => troubleWords(trouble, const RelaySyncState(), browser: browser),
  };
}

/// "just now", "2 minutes ago", "3 days ago".
String timeAgo(DateTime at, {DateTime? now}) {
  final gone = (now ?? DateTime.now()).difference(at);
  String count(int n, String unit) => '$n $unit${n == 1 ? '' : 's'} ago';
  if (gone.inMinutes < 1) return 'just now';
  if (gone.inHours < 1) return count(gone.inMinutes, 'minute');
  if (gone.inDays < 1) return count(gone.inHours, 'hour');
  if (gone.inDays < 60) return count(gone.inDays, 'day');
  return 'over 2 months ago';
}

#!/usr/bin/env bash
#
# Build the Android app for release, with its relay compiled in.
#
#   scripts/build-android.sh            build app/build/app/outputs/flutter-apk/app-release.apk
#   scripts/build-android.sh --install  then install it on the one connected phone
#
# The relay (docs/relay.md) is the address the app syncs through without
# anybody typing it in. It comes from $RAVEN_RELAY, else from the first line of
# ~/.config/raven-budgeting/relay — never from the repository, which is public:
# the address is the owner's own Cloudflare account, and nothing here should
# hand it out. It has to be https, except a relay on this machine. With
# neither set, the build has no relay and Settings asks for one.
#
# Signed with the release key (docs/android-signing.md); the build fails
# without it. $FLUTTER names the flutter binary when it is not the one on
# $PATH, and $ADB the adb.
#
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$REPO/app"
APK="$APP/build/app/outputs/flutter-apk/app-release.apk"
FLUTTER="${FLUTTER:-flutter}"
ADB="${ADB:-adb}"
RELAY_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/raven-budgeting/relay"
PACKAGE=com.tannerhathaway.app

INSTALL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --install) INSTALL=1; shift ;;
    -h|--help) sed -n '3,17p' "${BASH_SOURCE[0]}" | sed 's/^# \?//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

die() { echo "error: $*" >&2; exit 1; }

# ---------------------------------------------------------------------------
# The relay, if this build has one
# ---------------------------------------------------------------------------
RELAY="${RAVEN_RELAY:-}"
RELAY_FROM='$RAVEN_RELAY'
if [ -z "$RELAY" ] && [ -f "$RELAY_FILE" ]; then
  RELAY="$(head -n 1 "$RELAY_FILE" | tr -d '[:space:]')"
  RELAY_FROM="$RELAY_FILE"
fi
RELAY="${RELAY%/}"
if [ -n "$RELAY" ]; then
  # The same rule the core enforces (relay::normalise_url): the token that
  # opens the mailbox travels in a header, so plain http only to this machine.
  [[ "$RELAY" =~ ^(https?)://([A-Za-z0-9.-]+|\[::1\])(:[0-9]{1,5})?(/[A-Za-z0-9._~/-]*)?$ ]] ||
    die "the relay address '$RELAY' is not a plain web address like https://raven-relay.example.workers.dev"
  host="${BASH_REMATCH[2]}"
  if [ "${BASH_REMATCH[1]}" != https ]; then
    case "$host" in
      localhost | '[::1]' | 127.*) ;;
      *) die "the relay address must be https:// (plain http is allowed only for a relay on this machine)" ;;
    esac
  fi
  echo "==> this build syncs through the relay in $RELAY_FROM"
else
  echo "==> no relay set (\$RAVEN_RELAY or $RELAY_FILE): Settings will ask for one"
fi

# ---------------------------------------------------------------------------
# Build
# ---------------------------------------------------------------------------
( cd "$APP" && "$FLUTTER" build apk --release ${RELAY:+"--dart-define=RAVEN_RELAY=$RELAY"} )

[ "$INSTALL" = 1 ] || exit 0

# ---------------------------------------------------------------------------
# Install
# ---------------------------------------------------------------------------
# -r keeps the app's data. If the phone has a copy signed with another key,
# Android refuses, and the only way past is an uninstall, which deletes the
# books on the phone — so that is left to a person who has synced first.
if ! out="$("$ADB" install -r "$APK" 2>&1)"; then
  echo "$out" >&2
  if grep -q INSTALL_FAILED_UPDATE_INCOMPATIBLE <<<"$out"; then
    die "the phone has $PACKAGE signed with a different key. Sync it, uninstall it for every user on the phone, and run this again."
  fi
  die "adb install failed"
fi
"$ADB" shell monkey -p "$PACKAGE" -c android.intent.category.LAUNCHER 1 >/dev/null
echo "==> installed and started $PACKAGE"

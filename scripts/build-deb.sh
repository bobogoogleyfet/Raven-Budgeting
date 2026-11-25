#!/usr/bin/env bash
#
# Build the Linux desktop app for release and package it as a .deb.
#
#   scripts/build-deb.sh             build app/build/raven-budgeting_<version>_<arch>.deb
#   scripts/build-deb.sh --install   then install it with apt (asks for sudo)
#
# Installs the app to /opt/raven-budgeting, the command `raven-budgeting` on
# $PATH, and a menu entry with its icon. The books are not in the package and
# are never touched by it: the app keeps them in ~/.local/share/raven-budgeting
# as before, and removing the package leaves them there.
#
# The relay (docs/relay.md) comes from $RAVEN_RELAY, else from the first line
# of ~/.config/raven-budgeting/relay, as for Android: never from the
# repository. Without either the build has no relay and Settings asks for one.
#
# Needs Flutter, libsecret-1-dev and dpkg-deb. $FLUTTER names the flutter
# binary when it is not the one on $PATH. The package's Maintainer field is
# $DEB_MAINTAINER, else the name and email git puts on your commits.
#
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$REPO/app"
PACKAGING="$APP/linux/packaging"
FLUTTER="${FLUTTER:-flutter}"
RELAY_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/raven-budgeting/relay"
NAME=raven-budgeting
APP_ID=com.tannerhathaway.app

INSTALL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --install) INSTALL=1; shift ;;
    -h|--help) sed -n '3,19p' "${BASH_SOURCE[0]}" | sed 's/^# \?//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

die() { echo "error: $*" >&2; exit 1; }

command -v dpkg-deb >/dev/null || die "dpkg-deb is not installed."
pkg-config --exists libsecret-1 ||
  die "libsecret-1-dev is not installed (sudo apt install libsecret-1-dev)."

# ---------------------------------------------------------------------------
# What is being built
# ---------------------------------------------------------------------------
# pubspec's 1.2.3+4 becomes Debian's 1.2.3-4.
PUBSPEC_VERSION="$(sed -n 's/^version:[[:space:]]*//p' "$APP/pubspec.yaml" | tr -d '[:space:]')"
[[ "$PUBSPEC_VERSION" =~ ^([0-9]+\.[0-9]+\.[0-9]+)(\+([0-9]+))?$ ]] ||
  die "cannot read a version like 1.2.3+4 from app/pubspec.yaml (found '$PUBSPEC_VERSION')."
VERSION="${BASH_REMATCH[1]}-${BASH_REMATCH[3]:-1}"

ARCH="$(dpkg --print-architecture)"
case "$ARCH" in
  amd64) FLUTTER_ARCH=x64 ;;
  arm64) FLUTTER_ARCH=arm64 ;;
  *) die "Flutter does not build Linux desktop apps for $ARCH." ;;
esac
BUNDLE="$APP/build/linux/$FLUTTER_ARCH/release/bundle"
DEB="$APP/build/${NAME}_${VERSION}_${ARCH}.deb"

MAINTAINER="${DEB_MAINTAINER:-}"
if [ -z "$MAINTAINER" ]; then
  # The identity git would sign a commit with, from config or $GIT_AUTHOR_*.
  MAINTAINER="$(git -C "$REPO" var GIT_AUTHOR_IDENT 2>/dev/null | sed 's/>.*/>/' || true)"
  [[ "$MAINTAINER" =~ ^[^\<]+\ \<[^@\>]+@[^\>]+\>$ ]] ||
    die "set DEB_MAINTAINER='Your Name <you@example.com>' (or git's user.name and user.email): a .deb must name its maintainer."
fi

# ---------------------------------------------------------------------------
# The relay, if this build has one (the same rules as build-android.sh)
# ---------------------------------------------------------------------------
RELAY="${RAVEN_RELAY:-}"
RELAY_FROM='$RAVEN_RELAY'
if [ -z "$RELAY" ] && [ -f "$RELAY_FILE" ]; then
  RELAY="$(head -n 1 "$RELAY_FILE" | tr -d '[:space:]')"
  RELAY_FROM="$RELAY_FILE"
fi
RELAY="${RELAY%/}"
if [ -n "$RELAY" ]; then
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
# --release, never anything else: a debug build is the demo app
# (linux/CMakeLists.txt), with the demo's name, id and data directory.
( cd "$APP" && "$FLUTTER" build linux --release ${RELAY:+"--dart-define=RAVEN_RELAY=$RELAY"} )

[ -x "$BUNDLE/$NAME" ] || die "the build left no $BUNDLE/$NAME. Is BINARY_NAME in app/linux/CMakeLists.txt still $NAME?"
# The real app's id is compiled in; the demo's ends in .demo.
grep -qa "$APP_ID.demo" "$BUNDLE/$NAME" && die "$BUNDLE/$NAME is the demo app. Build without RAVEN_DEMO."

# A package goes to other people. Nothing that looks like books goes with it.
data="$(find "$BUNDLE" -type f \( -iname '*.db' -o -iname '*.db-*' -o -iname '*.sqlite*' \
  -o -iname '*.raven*' -o -iname '*.csv' -o -iname '*.xlsx' \) -print)"
[ -z "$data" ] || die "the build holds files that look like data, and they must not be packaged:
$data"

# ---------------------------------------------------------------------------
# Package
# ---------------------------------------------------------------------------
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
ROOT="$STAGE/root"

install -d "$ROOT/opt/$NAME" "$ROOT/usr/bin" "$ROOT/DEBIAN" \
  "$ROOT/usr/share/applications" "$ROOT/usr/share/icons/hicolor/scalable/apps"
cp -a "$BUNDLE/." "$ROOT/opt/$NAME/"
# The engine finds data/ and lib/ beside the real executable, which it looks
# up through /proc/self/exe, so a symlink on $PATH is enough.
ln -s "/opt/$NAME/$NAME" "$ROOT/usr/bin/$NAME"
install -m 644 "$PACKAGING/$APP_ID.desktop" "$ROOT/usr/share/applications/"
install -m 644 "$PACKAGING/$APP_ID.svg" "$ROOT/usr/share/icons/hicolor/scalable/apps/"

# Dependencies from what the binaries actually link, leaving out the libraries
# the bundle carries itself.
DEPENDS=""
if command -v dpkg-shlibdeps >/dev/null; then
  mkdir -p "$STAGE/debian"
  printf 'Source: %s\n\nPackage: %s\nArchitecture: any\n' "$NAME" "$NAME" >"$STAGE/debian/control"
  elves=()
  while IFS= read -r f; do
    file -b "$f" | grep -q '^ELF' && elves+=("$f")
  done < <(find "$ROOT/opt/$NAME" -type f)
  DEPENDS="$(cd "$STAGE" && dpkg-shlibdeps -O -l"$ROOT/opt/$NAME/lib" "${elves[@]}" 2>/dev/null |
    sed -n 's/^shlibs:Depends=//p')" || DEPENDS=""
fi
if [ -z "$DEPENDS" ]; then
  echo "==> dpkg-shlibdeps gave nothing; using a fixed list of dependencies"
  DEPENDS="libc6, libgtk-3-0t64 | libgtk-3-0, libsecret-1-0, libstdc++6"
fi

SIZE_KB="$(du -sk --exclude=DEBIAN "$ROOT" | cut -f1)"
cat >"$ROOT/DEBIAN/control" <<EOF
Package: $NAME
Version: $VERSION
Architecture: $ARCH
Maintainer: $MAINTAINER
Installed-Size: $SIZE_KB
Depends: $DEPENDS
Recommends: gnome-keyring | kwalletmanager
Section: utils
Priority: optional
Homepage: https://raven-budgeting.github.io/
Description: Budgeting that keeps your books on your own devices
 Raven Budgeting tracks a budget, expenses and receipts in a database on
 this computer. It can sync with your other devices through a relay you run
 yourself, which only ever holds encrypted bundles. The sync code is kept in
 the desktop's keyring when one is running.
EOF

find "$ROOT" -type d -exec chmod 755 {} +
dpkg-deb --root-owner-group --build "$ROOT" "$DEB" >/dev/null
echo "==> built $DEB"

[ "$INSTALL" = 1 ] || exit 0

# ---------------------------------------------------------------------------
# Install
# ---------------------------------------------------------------------------
# apt rather than dpkg -i, so missing dependencies are fetched.
sudo apt install -y "$DEB"
echo "==> installed; run raven-budgeting or find Raven Budgeting in the menu"

#!/bin/bash
# Builds ExtMonitorsSwitch.app (arm64, ad-hoc signed) into dist/.
#   --install  copy the app to ~/Applications
#   --zip      also create dist/ExtMonitorsSwitch-<version>-macos-arm64.zip
set -euo pipefail
cd "$(dirname "$0")/.."

INSTALL=0; ZIP=0
for a in "$@"; do
  case "$a" in
    --install) INSTALL=1 ;;
    --zip) ZIP=1 ;;
    *) echo "unknown option: $a" >&2; exit 2 ;;
  esac
done

TARGET=aarch64-apple-darwin
BIN=ext-monitors-switch
APP=dist/ExtMonitorsSwitch.app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
SHORT=$VERSION

cargo test --quiet
MACOSX_DEPLOYMENT_TARGET=13.0 cargo build --release --target "$TARGET"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/$TARGET/release/$BIN" "$APP/Contents/MacOS/$BIN"
sed -e "s/__VERSION__/$VERSION/" -e "s/__SHORT_VERSION__/$SHORT/" bundle/Info.plist > "$APP/Contents/Info.plist"
cp bundle/AppIcon.icns bundle/Assets.car "$APP/Contents/Resources/"
printf 'APPL????' > "$APP/Contents/PkgInfo"

xattr -cr "$APP"
codesign --force --options runtime --timestamp=none --sign - "$APP"

# checks
plutil -lint "$APP/Contents/Info.plist" >/dev/null
codesign --verify --strict --verbose=1 "$APP"
[ "$(lipo -archs "$APP/Contents/MacOS/$BIN")" = "arm64" ] || { echo "not arm64" >&2; exit 1; }
"$APP/Contents/MacOS/$BIN" --version

echo "built $APP ($(du -sh "$APP" | cut -f1), binary $(stat -f %z "$APP/Contents/MacOS/$BIN") bytes)"

if [ $ZIP = 1 ]; then
  ZIPFILE="dist/ExtMonitorsSwitch-$VERSION-macos-arm64.zip"
  rm -f "$ZIPFILE"
  ditto -c -k --norsrc --noextattr --keepParent "$APP" "$ZIPFILE"
  echo "zip: $ZIPFILE"
fi

if [ $INSTALL = 1 ]; then
  mkdir -p "$HOME/Applications"
  pkill -x "$BIN" 2>/dev/null && sleep 1 || true
  rm -rf "$HOME/Applications/ExtMonitorsSwitch.app"
  ditto "$APP" "$HOME/Applications/ExtMonitorsSwitch.app"
  echo "installed: $HOME/Applications/ExtMonitorsSwitch.app"
fi

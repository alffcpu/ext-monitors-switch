#!/bin/bash
# Regenerates bundle/Assets.car (macOS 26+) and bundle/AppIcon.icns (older macOS)
# from icon/AppIcon.icon. Needs Xcode 26+ (actool, Icon Composer's ictool).
# The generated files are committed, so building the app does not need Xcode.
set -euo pipefail
cd "$(dirname "$0")/.."

XCODE=${XCODE:-/Applications/Xcode.app}
export DEVELOPER_DIR="$XCODE/Contents/Developer"
ICTOOL="$XCODE/Contents/Applications/Icon Composer.app/Contents/Executables/ictool"
SRC="$PWD/icon/AppIcon.icon"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# Liquid Glass icon with all appearances (default, dark, clear, tinted)
xcrun actool "$SRC" --compile "$TMP" --app-icon AppIcon --include-all-app-icons \
  --platform macosx --target-device mac --minimum-deployment-target 13.0 \
  --output-partial-info-plist "$TMP/partial.plist" >/dev/null
cp "$TMP/Assets.car" bundle/Assets.car

# Legacy .icns: 824 px artwork centred on a 1024 canvas (Apple macOS icon grid)
"$ICTOOL" "$SRC" --export-image --output-file "$TMP/art.png" --platform macOS \
  --rendition Default --width 824 --height 824 --scale 1 >/dev/null
sips --padToHeightWidth 1024 1024 "$TMP/art.png" --out "$TMP/1024.png" >/dev/null
SET="$TMP/AppIcon.iconset"
mkdir "$SET"
for s in 16 32 128 256 512; do
  sips -z $s $s "$TMP/1024.png" --out "$SET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) "$TMP/1024.png" --out "$SET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o bundle/AppIcon.icns

echo "bundle/Assets.car $(stat -f %z bundle/Assets.car) bytes, bundle/AppIcon.icns $(stat -f %z bundle/AppIcon.icns) bytes"

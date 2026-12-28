#!/usr/bin/env bash
# Builds FlashDB.app and its disk image from a folder holding the program and
# the files that travel with it.
#   packaging/macos/bundle.sh <folder> <output folder> [arm64|x64]
set -euo pipefail

files=$1
arch=${3:-arm64}
mkdir -p "$2"
out=$2
root=$(cd "$(dirname "$0")/../.." && pwd)
version=$(grep -m1 '^version = ' "$root/Cargo.toml" | cut -d'"' -f2)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app="$work/image/FlashDB.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 "$files/flashdb" "$app/Contents/MacOS/flashdb"
cp "$files"/README.md "$files"/LICENSE-*.txt "$app/Contents/Resources/"

icons="$work/flashdb.iconset"
mkdir "$icons"
for size in 16 32 128 256 512; do
  sips -z $size $size "$root/assets/icons/icon.png" --out "$icons/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$root/assets/icons/icon.png" --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/flashdb.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>FlashDB</string>
  <key>CFBundleDisplayName</key><string>FlashDB</string>
  <key>CFBundleIdentifier</key><string>dev.flashdb.app</string>
  <key>CFBundleExecutable</key><string>flashdb</string>
  <key>CFBundleIconFile</key><string>flashdb</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Ad-hoc: there is no Apple Developer ID, so Gatekeeper still asks on first open.
codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"
ln -s /Applications "$work/image/Applications"
hdiutil create -volname FlashDB -srcfolder "$work/image" -ov -format UDZO "$out/flashdb-macos-$arch.dmg"

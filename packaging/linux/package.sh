#!/usr/bin/env bash
# Builds the .deb and the AppImage from a folder holding the program and the
# files that travel with it.
#   packaging/linux/package.sh <folder> <output folder> [x64|arm64]
set -euo pipefail

arch=${3:-x64}
files=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
root=$(realpath "$(dirname "$0")/../..")
version=$(grep -m1 '^version = ' "$root/Cargo.toml" | cut -d'"' -f2)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The program, its menu entry and icon, laid out as under /usr.
layout() {
  install -Dm755 "$files/flashdb" "$1/usr/bin/flashdb"
  install -Dm644 "$root/packaging/linux/flashdb.desktop" "$1/usr/share/applications/flashdb.desktop"
  mkdir -p "$1/usr/share/icons/hicolor/256x256/apps" "$1/usr/share/doc/flashdb"
  convert "$root/assets/icons/icon.png" -resize 256x256 "$1/usr/share/icons/hicolor/256x256/apps/flashdb.png"
  cp "$files"/README.md "$files"/LICENSE-*.txt "$1/usr/share/doc/flashdb/"
}

deb="$work/deb"
layout "$deb"
mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: flashdb
Version: $version
Section: database
Priority: optional
Architecture: $([ "$arch" = arm64 ] && echo arm64 || echo amd64)
Maintainer: FlashDB <noreply@github.com>
Homepage: https://github.com/nghiaomg/FlashDB
Depends: libc6, libstdc++6, libssl3 | libssl3t64, zlib1g, libxcb1, libxcb-xkb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1, libfreetype6, libvulkan1
Description: Multi-engine database client
 PostgreSQL, MySQL/MariaDB, DuckDB, MongoDB and Redis in one window.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/flashdb-linux-$arch.deb"

# The AppImage runtime is pinned for x86_64 only; other architectures ship the .deb and the archive.
[ "$arch" = x64 ] || exit 0

appdir="$work/FlashDB.AppDir"
layout "$appdir"
cp "$appdir/usr/share/applications/flashdb.desktop" "$appdir/"
cp "$appdir/usr/share/icons/hicolor/256x256/apps/flashdb.png" "$appdir/"
ln -s usr/bin/flashdb "$appdir/AppRun"

# The tools that write an AppImage, pinned by checksum.
fetch() {
  curl -fsSL -o "$work/$1" "$2"
  echo "$3  $work/$1" | sha256sum -c - >/dev/null
  chmod +x "$work/$1"
}
fetch appimagetool \
  https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage \
  46fdd785094c7f6e545b61afcfb0f3d98d8eab243f644b4b17698c01d06083d1
fetch runtime \
  https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$work/appimagetool" --no-appstream \
  --runtime-file "$work/runtime" "$appdir" "$out/flashdb-linux-x64.AppImage"

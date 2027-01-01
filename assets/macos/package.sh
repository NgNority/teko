#!/bin/sh
# Builds Teko.app, which a Mac opens from Finder, Spotlight or the
# Dock. It is signed for the computer that builds it and not notarized, so
# another Mac blocks a downloaded copy until it is allowed there, under System
# Settings > Privacy & Security.
#
# Usage: assets/macos/package.sh [--dmg] [<folder>]
# The app is put into <folder>, such as /Applications, replacing an older one
# there, also one from when it was called booru-manager. Without a folder it goes into Cargo's release folder.
# With --dmg a disk image to copy the app from is made instead, and put into
# <folder>, or without one into dist/ in Cargo's target folder.
set -eu
if [ "$(uname -s)" != Darwin ]; then
    echo "This makes a Mac app, so it needs a Mac." >&2
    exit 1
fi
root=$(cd "$(dirname "$0")/../.." && pwd)
dmg=
if [ "${1:-}" = --dmg ]; then
    dmg=yes
    shift
fi
destination=${1:+$(cd "$1" && pwd)}
cd "$root"

# Nobody's folder names go into what is handed out.
unit=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~$unit--remap-path-prefix=$root=."
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=~"

cargo build --release --locked
target=$(cargo metadata --format-version 1 --no-deps |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
built=$target/release
# The FFmpeg that reads videos.
"$root/assets/ffmpeg/build.sh" "$target/package-ffmpeg"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
# The oldest macOS that the program and every library beside it were built for.
# One library can need a newer one than the program does.
oldest=$(for file in "$built/teko" "$built"/*.dylib; do
    if [ -e "$file" ]; then
        otool -l "$file" |
            awk '$1 == "cmd" { build = $2 == "LC_BUILD_VERSION" } build && $1 == "minos" { print $2; exit }'
    fi
done | sort -t . -k 1,1n -k 2,2n | tail -n 1)

# Put together somewhere else, so that a failure leaves an older app as it was.
assembly=$(mktemp -d)
trap 'rm -rf "$assembly"' EXIT
app=$assembly/Teko.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$built/teko" "$app/Contents/MacOS/"
# What runs the automatic taggers on the graphics card is a library beside the
# program. Cargo may have put a link there, so copy what it points to.
for library in "$built"/*.dylib; do
    if [ -e "$library" ]; then
        cp -L "$library" "$app/Contents/MacOS/"
    fi
done
cp assets/icon/teko.icns "$app/Contents/Resources/"
# Beside the program, where it looks for them first.
cp "$target/package-ffmpeg/ffmpeg" "$target/package-ffmpeg/ffprobe" "$app/Contents/MacOS/"
cp "$target/package-ffmpeg/ffmpeg-licenses.txt" "$app/Contents/Resources/"
cp LICENSE "$app/Contents/Resources/"
python3 assets/notices.py "$app/Contents/Resources/third-party-notices.txt"

reason="Teko shows the pictures in your library folders."
cat >"$app/Contents/Info.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Teko</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.ngnority.teko</string>
    <key>CFBundleExecutable</key>
    <string>teko</string>
    <key>CFBundleIconFile</key>
    <string>teko</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>$oldest</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.photography</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSDesktopFolderUsageDescription</key>
    <string>$reason</string>
    <key>NSDocumentsFolderUsageDescription</key>
    <string>$reason</string>
    <key>NSDownloadsFolderUsageDescription</key>
    <string>$reason</string>
    <key>NSRemovableVolumesUsageDescription</key>
    <string>$reason</string>
    <key>NSNetworkVolumesUsageDescription</key>
    <string>$reason</string>
</dict>
</plist>
END
plutil -lint -s "$app/Contents/Info.plist"

# An Apple silicon Mac runs only signed programs. "-" signs for this computer.
for library in "$app/Contents/MacOS/"*.dylib "$app/Contents/MacOS/ffmpeg" "$app/Contents/MacOS/ffprobe"; do
    if [ -e "$library" ]; then
        codesign --force --sign - "$library"
    fi
done
codesign --force --sign - "$app"

if [ -n "$dmg" ]; then
    destination=${destination:-$target/dist}
    mkdir -p "$destination"
    # The app beside a way into Applications, to drag it there.
    mkdir "$assembly/image"
    mv "$app" "$assembly/image/"
    ln -s /Applications "$assembly/image/Applications"
    image=$destination/teko-$version-macos-$(uname -m).dmg
    hdiutil create -quiet -ov -format UDZO -volname Teko \
        -srcfolder "$assembly/image" "$image"
    echo "Made $image"
    exit 0
fi

destination=${destination:-$built}
rm -rf "$destination/Teko.app"
mv "$app" "$destination/"
echo "Made $destination/Teko.app"
# The app was called booru-manager. One of it there goes, as Teko takes its place
# and moves what it kept at its first start.
old=$destination/booru-manager.app
if [ "$(plutil -extract CFBundleIdentifier raw "$old/Contents/Info.plist" 2>/dev/null)" = \
    io.github.ngnority.booru-manager ]; then
    rm -rf "$old"
    echo "Removed $old, which Teko replaces."
fi

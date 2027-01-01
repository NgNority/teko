#!/bin/sh
# Builds Teko and packs it for Linux, as a .deb and as an AppImage.
# Both need a system at least as new as the one they are built on.
#
# Usage: assets/linux/package.sh [<folder>]
# The two files are put into <folder>, or without one into dist/ in Cargo's
# target folder. Needs curl, dpkg-dev and desktop-file-utils, and what
# assets/ffmpeg/build.sh needs. The first run downloads the tool that makes
# AppImages.
set -eu
if [ "$(uname -s)-$(uname -m)" != Linux-x86_64 ]; then
    echo "This makes packages for 64-bit x86 Linux, so it needs one." >&2
    exit 1
fi
for tool in cargo curl sha256sum dpkg-deb dpkg-shlibdeps desktop-file-validate; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "This needs $tool." >&2
        exit 1
    fi
done
root=$(cd "$(dirname "$0")/../.." && pwd)
destination=${1:+$(mkdir -p "$1" && cd "$1" && pwd)}
cd "$root"

# Nobody's folder names go into what is handed out.
unit=$(printf '\037')
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~$unit--remap-path-prefix=$root=."
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=~"

cargo build --release --locked
target=$(cargo metadata --format-version 1 --no-deps |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
built=$target/release
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
destination=${destination:-$target/dist}
mkdir -p "$destination"
# The FFmpeg that reads videos.
"$root/assets/ffmpeg/build.sh" "$target/package-ffmpeg"

# The tool that makes AppImages, and the part of an AppImage that runs it. Both
# are checked against what was downloaded when this was written.
tools=$target/package-tools
mkdir -p "$tools"
fetch() {
    file=$tools/$1
    if ! echo "$3  $file" | sha256sum --check --status 2>/dev/null; then
        curl --proto '=https' --tlsv1.2 -sSfL -o "$file" "$2"
        echo "$3  $file" | sha256sum --check --quiet
    fi
    chmod +x "$file"
}
fetch appimagetool-1.9.0 \
    https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage \
    46fdd785094c7f6e545b61afcfb0f3d98d8eab243f644b4b17698c01d06083d1
fetch runtime-20251108 \
    https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

assembly=$(mktemp -d)
trap 'rm -rf "$assembly"' EXIT
# Readable by all once installed, whatever this user's umask is.
umask 022

# The files as they lie on an installed system.
tree=$assembly/tree
own=$tree/usr/lib/teko
mkdir -p "$own" "$tree/usr/bin" "$tree/usr/share/applications"
install -m 755 "$built/teko" "$own/"
# Beside the program, where it looks for them first.
install -m 755 "$target/package-ffmpeg/ffmpeg" "$target/package-ffmpeg/ffprobe" "$own/"
# What runs the automatic taggers on the graphics card is a library beside the
# program. Cargo may have put a link there, so copy what it points to.
for library in "$built"/*.so; do
    if [ -e "$library" ]; then
        install -m 644 "$library" "$own/"
    fi
done
if command -v strip >/dev/null 2>&1; then
    strip --strip-unneeded "$own"/*
fi
ln -s ../lib/teko/teko "$tree/usr/bin/teko"
mkdir -p "$tree/usr/share/doc/teko"
install -m 644 "$target/package-ffmpeg/ffmpeg-licenses.txt" "$tree/usr/share/doc/teko/"
install -m 644 LICENSE "$tree/usr/share/doc/teko/"
python3 assets/notices.py "$tree/usr/share/doc/teko/third-party-notices.txt"
for size in 16 24 32 48 64 128 256 512; do
    folder=$tree/usr/share/icons/hicolor/${size}x$size/apps
    mkdir -p "$folder"
    install -m 644 "assets/icon/linux/$size.png" "$folder/teko.png"
done
cat >"$tree/usr/share/applications/teko.desktop" <<END
[Desktop Entry]
Type=Application
Name=Teko
Comment=Browse your own images by booru-style tags
Exec=teko
Icon=teko
StartupWMClass=teko
Terminal=false
Categories=Graphics;Viewer;
END

# The .deb. Installing it removes the one of booru-manager, which the app was
# called before. What the program is linked to is worked out from the program. What it
# loads only once it runs, for the window and the graphics card, is named here.
mkdir -p "$assembly/shlibs/debian"
printf 'Source: teko\n\nPackage: teko\nArchitecture: amd64\n' \
    >"$assembly/shlibs/debian/control"
# It warns about the libraries beside the program, so it is heard only if it fails.
linked=$(cd "$assembly/shlibs" &&
    dpkg-shlibdeps -O -l"$own" "$own/teko" "$own/ffmpeg" "$own/ffprobe" "$own"/*.so \
        2>"$assembly/shlibs.log" |
    sed -n 's/^shlibs:Depends=//p')
if [ -z "$linked" ]; then
    cat "$assembly/shlibs.log" >&2
    echo "Could not work out what the program depends on." >&2
    exit 1
fi
loaded="libegl1, libfontconfig1, libvulkan1, libwayland-client0, libwayland-egl1, \
libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0"
cp -a "$tree" "$assembly/deb"
mkdir "$assembly/deb/DEBIAN"
cat >"$assembly/deb/DEBIAN/control" <<END
Package: teko
Version: $version
Architecture: amd64
Maintainer: NgNority <15368803+NgNority@users.noreply.github.com>
Installed-Size: $(du -sk "$tree" | cut -f 1)
Depends: $linked, $loaded
Conflicts: booru-manager
Replaces: booru-manager
Recommends: xdg-desktop-portal-gtk | xdg-desktop-portal-backend | zenity
Section: graphics
Priority: optional
Description: Browse your own images by booru-style tags
 Loads your own images, tags them automatically, and searches and sorts them
 by booru-style tags.
END
deb=$destination/teko_${version}_amd64.deb
dpkg-deb --root-owner-group --build "$assembly/deb" "$deb"

# The AppImage: the same files, with what starts it at the top.
appdir=$assembly/teko.AppDir
cp -a "$tree" "$appdir"
ln -s usr/lib/teko/teko "$appdir/AppRun"
cp "$appdir/usr/share/applications/teko.desktop" "$appdir/"
cp assets/icon/linux/256.png "$appdir/teko.png"
ln -s teko.png "$appdir/.DirIcon"
appimage=$destination/teko-$version-x86_64.AppImage
# The tool is an AppImage itself, and unpacks itself where it cannot be mounted.
ARCH=x86_64 VERSION=$version "$tools/appimagetool-1.9.0" --appimage-extract-and-run \
    --no-appstream --runtime-file "$tools/runtime-20251108" "$appdir" "$appimage"

echo "Made $deb"
echo "Made $appimage"

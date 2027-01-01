#!/bin/sh
# Puts the app and its icon in the desktop's menu, for your user only. A Linux
# desktop finds the icon of a window this way, and under Wayland in no other.
#
# Usage: assets/icon/linux/install.sh [<program>]
# <program> is target/release/teko in this repository unless given.
# Run it again if the program moves or the icon changes.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
program=${1:-$here/../../../target/release/teko}
if [ ! -x "$program" ]; then
    echo "No program at $program. Build it first: cargo build --release" >&2
    exit 1
fi
program=$(cd "$(dirname "$program")" && pwd)/$(basename "$program")
data=${XDG_DATA_HOME:-$HOME/.local/share}

for size in 16 24 32 48 64 128 256 512; do
    folder=$data/icons/hicolor/${size}x$size/apps
    mkdir -p "$folder"
    cp "$here/$size.png" "$folder/teko.png"
done

# The path is quoted as desktop files ask, so that it may hold spaces.
quoted=$(printf '%s' "$program" | sed 's/[\\"`$]/\\\\&/g; s/%/%%/g')
mkdir -p "$data/applications"
cat >"$data/applications/teko.desktop" <<END
[Desktop Entry]
Type=Application
Name=Teko
Comment=Browse your own images by booru-style tags
Exec="$quoted"
Icon=teko
StartupWMClass=teko
Terminal=false
Categories=Graphics;Viewer;
END
# What this added when the app was called booru-manager.
rm -f "$data/applications/booru-manager.desktop" \
    "$data/icons/hicolor/"*/apps/booru-manager.png
# Some desktops read a list of the icons that is made ahead.
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
fi
echo "Added Teko to the menu."

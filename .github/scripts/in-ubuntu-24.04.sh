#!/bin/sh
# Runs a command in Ubuntu 24.04 on a newer Linux, so that what is built there
# runs on 24.04 and newer. That Ubuntu is a folder of its own: it is made and
# used without root, and nothing is installed on the computer. Needs bubblewrap.
#
# Usage: .github/scripts/in-ubuntu-24.04.sh <folder> <command>
# The Ubuntu is kept in <folder>, and the command is run by sh in the current
# folder, which is /work inside.
set -eu
if ! command -v bwrap >/dev/null 2>&1; then
    echo "This needs bwrap (on Ubuntu: sudo apt install bubblewrap)." >&2
    exit 1
fi
mkdir -p "$1"
base=$(cd "$1" && pwd)
command=$2
root=$base/root
# A quarter of the processors, as for CI: the computer is in everyday use.
jobs=$(($(nproc) / 4))
if [ "$jobs" -lt 2 ]; then jobs=2; fi

inside() {
    bwrap --die-with-parent --unshare-user --unshare-pid --uid 0 --gid 0 \
        --bind "$root" / --proc /proc --dev /dev --tmpfs /tmp \
        --ro-bind /etc/resolv.conf /etc/resolv.conf \
        --bind "$PWD" /work --chdir /work \
        --setenv HOME /root --setenv TMPDIR /tmp \
        --setenv RUSTUP_HOME /root/.rustup --setenv CARGO_HOME /root/.cargo \
        --setenv CARGO_TARGET_DIR /root/target \
        --setenv CARGO_INCREMENTAL 0 \
        --setenv CARGO_BUILD_JOBS "$jobs" --setenv RUST_TEST_THREADS "$jobs" \
        --setenv PATH /root/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
        sh -euc "$1"
}
# There is only the one user inside, so apt cannot change to its own.
apt='apt-get -o APT::Sandbox::User=root'

# What the builds need in it.
# The second line is what assets/ffmpeg/build.sh needs, also for Windows.
packages='build-essential ca-certificates curl desktop-file-utils dpkg-dev file
git nasm python3-venv meson ninja-build pkg-config gcc-mingw-w64-x86-64'
# On one line, to go into a command.
packages=$(echo $packages)

# Made once, and marked when it is whole with what was put in, so that a
# half-made one, or one without a package added since, is made again.
ready=$root/root/.ready
if [ "$(cat "$ready" 2>/dev/null)" != "$packages" ]; then
    archive=ubuntu-base-24.04.5-base-amd64.tar.gz
    curl --proto '=https' --tlsv1.2 -sSfL -o "$base/$archive" \
        "https://cdimage.ubuntu.com/ubuntu-base/releases/24.04/release/$archive"
    echo "e77b6f10c2590cef872b33ee9f635a0e3fd1f57fb074c0e52b5c7f56147a0c86  $base/$archive" |
        sha256sum --check --quiet
    rm -rf "$root"
    mkdir -p "$root/work"
    tar -xzf "$base/$archive" -C "$root" --no-same-owner
    rm "$base/$archive"
    inside "$apt update && DEBIAN_FRONTEND=noninteractive $apt install -y --no-install-recommends \
        $packages"
    inside "curl --proto '=https' --tlsv1.2 -sSfL -o /tmp/rustup-init \
        https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init &&
        chmod +x /tmp/rustup-init &&
        /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain stable"
    echo "$packages" >"$ready"
fi
inside "rustup update stable --no-self-update"
inside "$command"

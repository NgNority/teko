#!/bin/sh
# Builds the ffmpeg and ffprobe that Teko reads videos with: only the
# parts that decode MP4 and WebM, with dav1d for AV1, under the LGPL. The
# packaging scripts run this. It is also the way to get video in an app built
# with `cargo run --release`, on a computer without FFmpeg.
#
# Usage: assets/ffmpeg/build.sh [--windows] [<folder>]
# The two programs and their licences are put into <folder>, or without one
# into Cargo's release folder, where the app finds them. With --windows they are
# built for 64-bit x86 Windows, on Linux.
#
# Needs git, make, a C compiler and python3, and nasm on x86 (for Windows also
# mingw-w64). meson, ninja and pkg-config are used if they are there, and
# otherwise put into a folder of their own under Cargo's target folder, so that
# a Mac needs nothing but its command line tools.
set -eu

ffmpeg_tag=n9.1
ffmpeg_commit=74e4393595cf2b5857f0da925c4e0dd74ea306e5
dav1d_tag=1.6.0
dav1d_commit=fea5342874fecce9020b0580073962b1e4999b15

root=$(cd "$(dirname "$0")/../.." && pwd)
windows=
if [ "${1:-}" = --windows ]; then
    windows=yes
    shift
fi
system=$(uname -s)
machine=$(uname -m)
if [ -n "$windows" ]; then
    name=windows-x86_64
    suffix=.exe
    cross=x86_64-w64-mingw32-
    needed="git make python3 nasm ${cross}gcc ${cross}ar ${cross}strip"
else
    name=$system-$machine
    suffix=
    cross=
    needed="git make python3 cc"
    case $system-$machine in
    *-x86_64) needed="$needed nasm" ;;
    esac
fi
for tool in $needed; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "Building FFmpeg needs $tool." >&2
        exit 1
    fi
done

target=${CARGO_TARGET_DIR:-$root/target}
case $target in
/*) ;;
*) target=$PWD/$target ;;
esac
if [ -n "${1:-}" ]; then
    mkdir -p "$1"
    destination=$(cd "$1" && pwd)
elif [ -n "$windows" ]; then
    destination=$target/ffmpeg/windows
else
    destination=$target/release
fi
work=$target/ffmpeg/$name
# Built again only when this script changes.
stamp=$work/built-$(cksum <"$root/assets/ffmpeg/build.sh" | tr ' ' -)
jobs=${CARGO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)}

# Fetches one tag into a folder, and checks that it is the commit it was.
fetch() {
    rm -rf "$3"
    git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$2" "$1" "$3"
    got=$(git -C "$3" rev-parse HEAD)
    if [ "$got" != "$4" ]; then
        echo "$1 at $2 is $got, not $4." >&2
        exit 1
    fi
}

if [ ! -f "$stamp" ]; then
    rm -rf "$work"
    mkdir -p "$work"
    # The oldest macOS that the programs run on.
    if [ "$system" = Darwin ]; then
        export MACOSX_DEPLOYMENT_TARGET=11.0
    fi
    # Whichever of these the computer lacks.
    lacking=
    command -v meson >/dev/null 2>&1 || lacking="$lacking meson==1.9.1"
    command -v ninja >/dev/null 2>&1 || lacking="$lacking ninja==1.13.0"
    command -v pkg-config >/dev/null 2>&1 || lacking="$lacking pkgconf==2.5.1.post1"
    if [ -n "$lacking" ]; then
        tools=$target/ffmpeg/tools
        # Afresh: one left from an earlier build, or restored from a cache, may not run.
        python3 -m venv --clear "$tools"
        # shellcheck disable=SC2086 # One word for each.
        "$tools/bin/pip" install --quiet $lacking
        PATH=$tools/bin:$PATH
    fi

    echo "Building dav1d $dav1d_tag"
    fetch https://github.com/videolan/dav1d.git "$dav1d_tag" "$work/dav1d" "$dav1d_commit"
    cross_file=
    if [ -n "$windows" ]; then
        cat >"$work/windows.meson" <<END
[binaries]
c = '${cross}gcc'
ar = '${cross}ar'
strip = '${cross}strip'
windres = '${cross}windres'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
END
        cross_file="--cross-file=$work/windows.meson"
    fi
    # shellcheck disable=SC2086 # No option at all where there is no cross file.
    meson setup $cross_file --prefix="$work/prefix" --libdir=lib --buildtype=release \
        --default-library=static -Denable_tools=false -Denable_tests=false \
        "$work/dav1d/build" "$work/dav1d" >"$work/dav1d.log"
    ninja -C "$work/dav1d/build" -j "$jobs" install >>"$work/dav1d.log"

    echo "Building FFmpeg $ffmpeg_tag"
    fetch https://github.com/FFmpeg/FFmpeg.git "$ffmpeg_tag" "$work/ffmpeg" "$ffmpeg_commit"
    set -- --disable-everything --disable-autodetect --disable-doc --disable-debug \
        --disable-network --disable-avdevice --disable-ffplay --enable-ffmpeg --enable-ffprobe \
        --enable-libdav1d --pkg-config=pkg-config --pkg-config-flags=--static \
        --enable-protocol=file,pipe \
        --enable-demuxer=mov,matroska \
        --enable-decoder=h264,hevc,vp8,vp9,libdav1d,mpeg4 \
        --enable-decoder=aac,opus,vorbis,mp3,flac,ac3,eac3,alac \
        --enable-decoder=pcm_s16le,pcm_s16be,pcm_s24le,pcm_f32le \
        --enable-parser=h264,hevc,vp8,vp9,av1,mpeg4video,aac,opus,vorbis,mpegaudio,flac,ac3 \
        --enable-filter=scale,fps,format,aformat,aresample,setsar,transpose,hflip,vflip,rotate \
        --enable-muxer=rawvideo,pcm_f32le \
        --enable-encoder=rawvideo,pcm_f32le
    if [ -n "$windows" ]; then
        # With what Windows lacks built in, so that there is nothing beside them.
        set -- "$@" --target-os=mingw32 --arch=x86_64 --cross-prefix="$cross" \
            --extra-ldflags=-static
    fi
    (
        cd "$work/ffmpeg"
        # Only what was just built, not what the computer has.
        PKG_CONFIG_LIBDIR=$work/prefix/lib/pkgconfig ./configure "$@" >"$work/ffmpeg.log" ||
            { tail -20 ffbuild/config.log >&2; exit 1; }
        make -j "$jobs" >>"$work/ffmpeg.log" 2>&1 || { tail -30 "$work/ffmpeg.log" >&2; exit 1; }
    )
    touch "$stamp"
fi

mkdir -p "$destination"
for program in ffmpeg ffprobe; do
    cp "$work/ffmpeg/$program$suffix" "$destination/"
    "${cross}strip" "$destination/$program$suffix"
done
{
    echo "Teko reads videos with FFmpeg ($ffmpeg_tag) and dav1d ($dav1d_tag),"
    echo "which run as programs of their own beside it. Their source is at"
    echo "https://github.com/FFmpeg/FFmpeg/tree/$ffmpeg_commit"
    echo "https://github.com/videolan/dav1d/tree/$dav1d_commit"
    echo "and they are built from it by assets/ffmpeg/build.sh in Teko."
    echo
    echo "==== FFmpeg: GNU Lesser General Public License, version 2.1 or later ===="
    cat "$work/ffmpeg/COPYING.LGPLv2.1"
    echo
    echo "==== dav1d ===="
    cat "$work/dav1d/COPYING"
} >"$destination/ffmpeg-licenses.txt"
echo "Put ffmpeg and ffprobe into $destination"

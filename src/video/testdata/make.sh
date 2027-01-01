#!/bin/sh
# Makes the files the video tests read. Needs an ffmpeg with libx264, libvpx,
# libopus, libsvtav1 and libwebp, such as Ubuntu's. The files are committed, so
# that the tests need only decode them.
set -eu
cd "$(dirname "$0")"
run() { ffmpeg -v error -y "$@"; }
halves='color=c=red:s=64x48:r=10:d=1[a];color=c=blue:s=64x48:r=10:d=1[b];[a][b]concat[v]'
tone='sine=frequency=440:sample_rate=48000:duration=2'
# Two seconds, red and then blue, with a tone.
run -filter_complex "$halves" -f lavfi -i "$tone" -map '[v]' -map 0:a \
    -c:v libx264 -pix_fmt yuv420p -c:a aac -b:a 32k -movflags +faststart halves.mp4
run -filter_complex "$halves" -f lavfi -i "$tone" -map '[v]' -map 0:a \
    -c:v libvpx-vp9 -pix_fmt yuv420p -c:a libopus -b:a 32k halves.webm
# AV1, with no sound.
run -f lavfi -i color=c=green:s=64x64:r=10:d=1 -c:v libaom-av1 -cpu-used 8 -pix_fmt yuv420p av1.mp4
# Recorded on its side, as phones do.
run -display_rotation 90 -i halves.mp4 -an -c copy turned.mp4
# A WebP that moves: red, then green, each a fifth of a second.
run -filter_complex 'color=c=red:s=32x16:r=5:d=0.2[a];color=c=lime:s=32x16:r=5:d=0.2[b];[a][b]concat' \
    -c:v libwebp_anim -lossless 1 -loop 0 moving.webp

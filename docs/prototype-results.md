# Prototype results

Measured on 27 December 2026 for [issue 8](https://github.com/NgNority/booru-manager-v2/issues/8),
on the code of commit `38188c8`.

## Answer

**The prototype passes both bars on a Mac. The recommendation is to keep
building on Rust with egui and wgpu.**

| Pass bar | Target | Worst measured |
| --- | --- | --- |
| 95% of frames take at most | 16.7 ms (60 fps) | 9.9 ms (the screen runs at 120 Hz) |
| Memory stays under | 1 GB | 403 MB |

Speed on **Windows and Linux has not been measured** on real hardware. CI
builds and tests the app there, which says nothing about speed.

## Test machine

- MacBook Pro, Apple M1 Pro, 16 GB, macOS 27.3.1, on mains power, built-in
  120 Hz screen, unlocked for every run
- Release build, Rust 1.101.0
- Window of 1280 x 800 points at scale 2, drawn through Metal
- The Mac was busy with other work. The one minute load average was 3 to 6
  during the test library and sample image runs, and rose as high as 161 during
  the 1,000 GIF runs, apparently while an other programs started up (the Mac has
  8 cores).

## Runs

Each run is the built-in `--bench` scroll test: about half a minute of holding
on the screen with the most GIFs, scrolling at reading speed, and sweeping the
whole folder down and back in 8 seconds. GIF previews were capped at the
default 20 fps, with up to 100 moving at once.

- **Test library:** 10,000 images and 100 GIFs from `make-test-library`.
- **1,000 GIFs:** those 100 GIFs, each hard linked 10 times. In the test library
  the GIFs sit on one screen, so few move while it scrolls. This folder keeps
  about 100 moving during the scrolling as well.
- **Sample images:** a folder of 6 personal files, 1 of them a GIF, only read.

"First" means with an empty thumbnail cache, "cached" means a later run. Cells
of 80 points fit 100 GIFs on screen. 128 points is the app's starting size.

| Folder | Cache | Cells | Avg fps | Frame p95 | Frame p99 | Worst frame | Peak memory |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Test library | first | 80 | 119.0 | 9.8 ms | 10.6 ms | 25 ms | 403 MB |
| Test library | cached | 80 | 119.6 | 9.8 ms | 10.4 ms | 26 ms | 363 MB |
| Test library | cached, again | 80 | 119.1 | 9.9 ms | 10.7 ms | 28 ms | 368 MB |
| Test library | cached | 128 | 119.6 | 9.6 ms | 10.2 ms | 26 ms | 348 MB |
| 1,000 GIFs | first | 80 | 118.5 | 9.1 ms | 16.0 ms | 33 ms | 380 MB |
| 1,000 GIFs | cached | 80 | 118.1 | 9.1 ms | 16.1 ms | 41 ms | 356 MB |
| Sample images | first | 128 | 119.4 | 9.1 ms | 9.8 ms | 26 ms | 120 MB |
| Sample images | cached | 128 | 118.7 | 9.1 ms | 12.5 ms | 26 ms | 121 MB |

Peak memory is what the app reports, and `/usr/bin/time -l` gave the same
figure. About 220 MB of it is textures in the test library and GIF runs.

### GIF playback

A GIF frame is late if it is shown more than 34 ms after it was due.

| Run | Part | GIFs moving (average) | Late frames |
| --- | --- | --- | --- |
| Test library, cached, 80 | holding on the GIF screen | 100 | 0.0% |
| 1,000 GIFs, cached | holding | 100 | 0.0% |
| 1,000 GIFs, cached | scrolling at reading speed | 99 | 0.0% |
| 1,000 GIFs, cached | fast sweep | 98 | 0.0% |
| 1,000 GIFs, first | scrolling at reading speed | 66 | 0.0% |
| 1,000 GIFs, first | fast sweep | 86 | 2.8% |

In the last two rows the previews were still being made, so fewer GIFs could
move.

## Opening a folder

Time until every file has its thumbnail or preview, while the scroll test ran:

| Folder | First time | From the cache |
| --- | --- | --- |
| Test library, thumbnails (10,100) | 14.4 s | 0.2 s |
| Test library, GIF previews (100) | 2.5 s | 0.1 s |
| Sample images | under 0.1 s | under 0.1 s |

With 1,000 GIFs, thumbnails took 4.4 s, and 950 previews were ready when the
first run ended, after about 35 seconds. The cache took about 190 MB on disk
for the test library, and the same for the 1,000 GIFs.

The test files had just been written, so macOS probably still held much of
them in memory. A first open from a cold or external drive will be slower.

## What these numbers do not show

- **Fast sweeps show gaps.** While the whole test library went past in a few
  seconds, only 33% to 40% of the cells on screen had their picture. At reading
  speed all of them did. If this is noticeable in use, it is the first thing to
  improve.
- **The test GIFs are small and simple:** typically 320 pixels, 21 frames and
  40 KB. Real GIFs are often larger. Playback works from a small preview, so
  the size should mostly affect how long previews take to make and the space
  they need, but that has not been measured on a large real collection.
- **Only 6 real images** were tried.
- **GPU time** is not measured. The frame times include waiting for the screen.
- **Single slow frames** of up to 41 ms happened. 99% of frames stayed within
  16.1 ms.

## Repeating it

```sh
cargo run --release --example make-test-library -- <folder>
```

```sh
cargo run --release -- <folder> --cell 80 --bench summary.txt
```

Delete the thumbnail cache first to time a first open. See the
[technical details](technical.md#gifs-in-the-grid) for where it is.

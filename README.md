# booru-manager

A local desktop app for browsing your own images by booru-style tags.
Written in Rust, for macOS, Windows and Linux.

Early prototype. The plan lives in this repository's GitHub milestones and issues.

## Run

```sh
cargo run --release -- <folder>
```

Shows the JPEG, PNG, WebP and GIF files directly inside the folder (not its
subfolders) as a grid, sorted by name. The cells are placeholders for now.

The line at the bottom shows the frame rate, the average and worst frame time
and CPU time per frame, the memory the app is using and the memory in textures.

## Benchmark

```sh
cargo run --release -- <folder> --bench summary.txt
```

Scrolls through the folder by itself in a fixed pattern for about half a minute,
including pauses on the screen with the most GIFs, then writes the average, 95th
and 99th percentile frame times and the peak memory to the file and closes.
Leave the window in front while it runs.

## Test library

To write the 10,000 images and 100 GIFs used to test the grid into a new or
empty folder:

```sh
cargo run --release --example make-test-library -- <folder>
```

It needs about 4 GB of disk. The same `--seed` always gives the same files, and
`--images` and `--gifs` set how many to write.

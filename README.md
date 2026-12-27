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

## Test library

To write the 10,000 images and 100 GIFs used to test the grid into a new or
empty folder:

```sh
cargo run --release --example make-test-library -- <folder>
```

It needs about 4 GB of disk. The same `--seed` always gives the same files, and
`--images` and `--gifs` set how many to write.

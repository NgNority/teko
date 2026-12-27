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

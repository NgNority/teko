# Teko

A local desktop app: load your own images, tag them automatically, then search
and sort by booru-style tags from a search bar. Images are mostly anime and
illustrations.

## Constraints

- Speed comes first. Large grids of images and GIFs must stay smooth.
- Rust, with egui on the wgpu renderer. No Electron.
- Must work on macOS, Windows and Linux.
- Taggers will be open: an anime and a general model to choose from, and users
  can supply their own.

## Build and run

Needs Rust 1.96 or newer. CI uses current stable.

```sh
cargo run --release
```

Always judge speed on a release build. Before pushing, run what CI runs:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## How work is organised

- The plan lives in GitHub milestones and issues. Only the current milestone is
  planned.
- Each issue is one pull request.

## A public repository

- Never write personal details, such as email addresses, home folder paths or
  computer names, in files, commits, pull requests, comments or logs. CI checks
  for the first two; run `python3 .github/scripts/check-personal.py` too.
- Claude may merge its own pull requests. Never merge anyone else's: the owner
  reviews those.

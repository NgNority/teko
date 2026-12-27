# booru-manager

A local desktop app for browsing your own images by booru-style tags.
Written in Rust, for macOS, Windows and Linux.

Early prototype. The plan lives in this repository's GitHub milestones and issues.

## Run

```sh
cargo run --release -- <folder>
```

Shows the JPEG, PNG, WebP and GIF files directly inside the folder (not its
subfolders) as a grid, sorted by name.

### Selecting

Click a picture to select it. Cmd-click (Ctrl-click on Windows and Linux) adds
or takes one out, and Shift-click selects everything in between. The arrow keys
move the selection, with Shift to extend it, Cmd or Ctrl+A selects everything
and Esc selects nothing.

### Looking at one picture

Double-click a picture or press Enter to see it large. The left and right arrow
keys go to the previous and next file, and Esc goes back to the grid.

A picture starts fitted to the window. F or 0 fits it again, 1 shows it at its
actual size, and + and - zoom. So do a mouse wheel and a pinch on a trackpad,
and a double click switches between fitted and actual size. Drag, or scroll
with two fingers on a trackpad, to move around. GIFs play at full size and at
their own speed.

### GIFs in the grid

GIFs move in the grid. "moving at once" in the top bar limits how many do, 100
unless changed. The rest show their first frame and move while the pointer is
over them.

What plays is a small animated preview made from each GIF. It keeps the GIF's speed, at no more than 20 frames a second. To change that
cap, drag or click "GIF previews up to" in the top bar, from 1 to 50. The
previews are then made again.

Each file gets a small thumbnail, made in the background and kept in the app's
cache folder until the file changes, and so does each preview. Your own files are only read. The cache is
in `booru-manager/thumbnails` inside:

- macOS: `~/Library/Caches`
- Linux: `$XDG_CACHE_HOME`, or `~/.cache`
- Windows: `%LOCALAPPDATA%`

It can be deleted at any time, and is then made again.

The frame cap and the number of moving GIFs are kept in `booru-manager/settings.txt` inside:

- macOS: `~/Library/Application Support`
- Linux: `$XDG_CONFIG_HOME`, or `~/.config`
- Windows: `%APPDATA%`

The line at the bottom shows the frame rate, the average and worst frame time
and CPU time per frame, the memory the app is using, the memory in textures and
how many GIFs are moving. While only GIFs move, the window redraws no more often
than they change, and the waits between their frames are not counted against the
frame rate.

## Library

Tags, ratings and where your pictures are will be kept in one SQLite database.
The window does not use it yet. It will be `booru-manager/library.db` inside:

- macOS: `~/Library/Application Support`
- Linux: `$XDG_DATA_HOME`, or `~/.local/share`
- Windows: `%LOCALAPPDATA%`

Copies are kept in `backups` beside it: one a day, the last seven, and the last
three from before an upgrade changed the database. To go back to one, close the
app, delete `library.db` and any `library.db-wal` and `library.db-shm` beside
it, and copy the backup to `library.db`.

## Benchmark

```sh
cargo run --release -- <folder> --bench summary.txt
```

Scrolls through the folder by itself in a fixed pattern for about half a minute,
including pauses on the screen with the most GIFs, then writes the average, 95th
and 99th percentile frame times, the share of cells that had their picture, the
peak memory and how long the thumbnails took to the file and closes. Leave the
window in front while it runs. To time making the thumbnails, delete the cache
first. It waits, for up to two minutes, until the GIFs on the first screen move,
and records how many moved and how many of their frames were late. Add
`--cell 80` to fit 100 GIFs in the window at its starting size.

## Test library

To write the 10,000 images and 100 GIFs used to test the grid into a new or
empty folder:

```sh
cargo run --release --example make-test-library -- <folder>
```

It needs about 4 GB of disk. The same `--seed` always gives the same files, and
`--images` and `--gifs` set how many to write.

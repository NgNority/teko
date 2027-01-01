# <img src="assets/icon/cat.svg" alt="" width="36" height="36" align="top"> Teko

A desktop app that tags your picture collection by itself and lets you search it
the way you would search a booru. It is made for anime and illustrations, works
on photos too, and runs on macOS, Windows and Linux.

![The grid of pictures, with common tags at the left, the selected picture's tags at the right and its right-click menu open](docs/screenshot.png)

![One picture opened, with the tags a tagger gave it and how sure it was of each](docs/screenshot-picture.png)

Your pictures stay where they are and are never changed. Everything, tagging
included, happens on your own computer. The one thing it uses the
internet for is downloading a tagger when you ask it to.

Teko is an early version, so expect things to change.

## Features

- **Fast.** The grid is drawn on your graphics card and is built to stay smooth
  with thousands of pictures and GIFs moving.
- **Automatic tagging.** A tagger model looks at each picture and adds booru
  tags, and the anime models add a rating. Choose one of four, or use your own.
- **Booru search.** The Danbooru syntax, with `-tag`, `or`, wildcards and
  filters such as `rating:`, `width:` and `date:`. Saved and recent searches.
- **Your own marks.** Add and remove tags, rate, give stars and favorite, one
  picture or hundreds at once, with undo.
- **Tag management.** Categories, aliases, implied tags, renaming, merging and
  restoring deleted tags.
- **Works with what you have.** Reads and writes tags in `.txt` files beside
  pictures, watches folders for new files, and copies pictures into other apps.
- **Portable.** Export your library and import it on another computer, on any of
  the three systems.

It shows JPEG, PNG, WebP and GIF files, and plays MP4 and WebM videos. Videos
and animated GIF and WebP files move in the grid.

## Install

Download Teko from the
[Releases page](https://github.com/NgNority/Teko/releases/latest):

| System | File | Then |
| --- | --- | --- |
| macOS, Apple silicon | `.dmg` | open it and drag the app to Applications |
| Windows, 64-bit | `setup.exe`, or `.zip` | run the installer, or unzip anywhere and run `teko.exe` |
| Linux, 64-bit Intel or AMD: Ubuntu 24.04, Debian 13 or newer | `.deb` or `.AppImage` | `sudo apt install ./<file>.deb`, or make the AppImage executable and run it |

Videos need nothing else. The packages are not signed, so the first start is
blocked or warned about:

- **macOS:** open System Settings > Privacy & Security and press "Open Anyway".
- **Windows:** press "More info", then "Run anyway".

To update, download the new version and install it over the old one. Your
library, tags and settings are kept.

### Build it from source

Instead, for example on an Intel Mac, you can build the app yourself. It takes a
few commands, and the first build takes a few minutes.

You need [Git](https://git-scm.com/downloads) and
[Rust](https://rustup.rs) 1.96 or newer, plus the build tools for your system:

| System | Build tools |
| --- | --- |
| macOS | the command line tools: `xcode-select --install` |
| Windows | Visual Studio Build Tools with C++, which the Rust installer offers to add |
| Linux | a C compiler and `curl`, on Ubuntu: `sudo apt install build-essential curl git` |

Then get the source:

```sh
git clone https://github.com/NgNority/Teko.git
cd Teko
```

#### macOS

```sh
assets/macos/package.sh /Applications
```

This puts `Teko.app` in Applications. Open it like any other app. It
also builds the part that reads videos, which takes a few minutes more the first
time. On an Intel Mac that needs `nasm` (`brew install nasm`).

#### Windows

```bat
powershell -ExecutionPolicy Bypass -File assets\windows\package.ps1 -ZipOnly
```

This makes a `.zip` in `target\dist`. Unzip it wherever you like and run
`teko.exe`. To make an installer instead, see
[Packages](docs/technical.md#packages).

For videos, also install FFmpeg (`winget install Gyan.FFmpeg`), then restart
the app. The command warns that it packs without it, which is expected.

#### Linux

Linux needs Ubuntu 24.04, or a distribution at least as new.

```sh
cargo build --release
assets/icon/linux/install.sh
sudo apt install ffmpeg    # for videos
```

This adds Teko to your app menu. The menu entry runs the program inside
this folder, so keep the folder. To make a `.deb` or an AppImage instead, see
[Packages](docs/technical.md#packages).

#### Updating a build

Run `git pull` in the folder, then the commands for your system again. Your
library, tags and settings are kept.

## Getting started

### 1. Add your pictures

Press "Add folder…", or drop a folder on the window (dropping does not work on
Linux under Wayland). Subfolders are included. To have new files appear by
themselves, tick "Watch this folder for new pictures" in Settings > Library.

### 2. Tag them

Open the settings with the gear in the top bar, go to **Automatic tagging**,
choose a model and press its download button. Models are between 0.4 and 1.9 GB.

| Model | Download | Pick it for |
| --- | --- | --- |
| WD EVA02 canary | 0.7 GB | anime, on a modest computer or a Mac |
| PixAI Tagger 1.0 | 1 GB | anime, most accurate, also series and artists |
| RAM++ | 1.9 GB | photos and everything else, in everyday words |
| JoyTag | 0.4 GB | photos and everything else, in booru tags |

Then press **Finish tagging** to tag the pictures you already added. Pictures
added later are tagged by themselves. You can keep using the app while it works,
and pause or stop it from the bottom bar.

Automatic tagging needs an Apple silicon Mac, or Windows or Linux on a 64-bit
Intel or AMD processor. Other computers can run everything else.

If your pictures came with `.txt` tag files, the app offers to import them.

### 3. Search

Press `/` and type. Results update as you type, and tags are suggested. You can
also click `+` or `−` beside a tag at the left to add it to the search or leave
it out.

| Type | To find pictures |
| --- | --- |
| `long_hair blue_eyes` | with both tags |
| `cat_ears -hat` | with cat ears and no hat |
| `cat_ears or dog_ears` | with either |
| `*_hair` | with any tag ending in `_hair` |
| `rating:g` | rated general |
| `is:favorite stars:>=4` | that you favorited and gave 4 or 5 stars |
| `is:animated order:random` | that move, shuffled |
| `tagger:none` | that no tagger has looked at |

The [full list of filters](docs/technical.md#search) has the rest.

### 4. Browse and tidy up

- Double-click a picture to see it large. The arrow keys go through the others,
  and Esc goes back.
- Click to select, Shift-click for a range, Cmd-click (Ctrl-click on Windows and
  Linux) to add one.
- The panel at the right adds and removes tags, and sets the rating, stars and
  favorite of what is selected.
- Right-click a picture to copy it, show its file or tag it again.
- "Manage", beside "Common tags", renames, merges and deletes tags.

Keys that save time (Cmd on a Mac, Ctrl elsewhere):

| Key | Does |
| --- | --- |
| `/` | search |
| Cmd or Ctrl + `[` `]` | back and forward, also Cmd or Alt + arrows |
| `Enter` | open the picture |
| `Space` | pause or play a video |
| `M` | silence videos |
| `T` | type tags |
| `G` `S` `Q` `E` | rate general, sensitive, questionable or explicit |
| `H` | favorite |
| Cmd or Ctrl + `1` to `5` | stars |
| `N` | next picture without tags |
| Cmd or Ctrl + `Z` | undo |
| Cmd or Ctrl + `C` | copy pictures |
| Cmd or Ctrl + `,` | settings |

The settings list every key under Shortcuts.

## Your library

Tags, ratings and favorites are kept in the app's own library, not in your
picture files, and the app backs it up once a day. See
[where it is kept](docs/technical.md#library) and
[how to move it to another computer](docs/technical.md#moving-to-another-computer).

## More

[Technical details and full reference](docs/technical.md): how every feature
behaves, making your own tagger work, building packages, and the benchmark.

## License and contributing

The code is under the [MIT License](LICENSE). The screenshots show other people's
artwork, which that license does not cover. The packages carry the licenses of
what they are built with. To help, see [CONTRIBUTING.md](CONTRIBUTING.md).

# Teko: technical details and full reference

How each part of the app behaves, and how to build, package and measure it. For
what the app is and how to get started, read the [README](../README.md).

Early prototype. The plan lives in this repository's GitHub milestones and issues.

- Building: [Run](#run), [Packages](#packages), [Benchmark](#benchmark),
  [Test library](#test-library)
- Using: [Settings](#settings), [Folders](#folders), [Videos](#videos), [Tagging](#tagging),
  [Managing tags](#managing-tags), [Search](#search),
  [Automatic tagging](#automatic-tagging), [Library](#library)

## Run

Building needs Rust 1.96 or newer.

```sh
cargo run --release -- [<folder>...]
```

Always judge speed on a release build. Before pushing, run what CI runs:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Shows the JPEG, PNG, WebP, GIF, MP4 and WebM files in your library as a grid,
folder by folder, sorted by name. Folders given on the command line are added to it.

On a Mac, `assets/macos/package.sh /Applications` builds `Teko.app` and
puts it there, to open like any other app. Run it again after changing the code.

On Linux, `assets/icon/linux/install.sh` adds the built app and its icon to your
desktop's menu. Under Wayland the window has no icon without that.

## Packages

Each system's packages are made on that system, from a checkout of this
repository. They go into `target/dist`. The version in their names is the one in
`Cargo.toml`.

| System | Command | Makes | Also needs |
| --- | --- | --- | --- |
| macOS | `assets/macos/package.sh --dmg` | a `.dmg` | `nasm` on an Intel Mac |
| Windows | `powershell -ExecutionPolicy Bypass -File assets\windows\package.ps1` | a `setup.exe` and a `.zip` | [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the `setup.exe` |
| Linux | `assets/linux/package.sh` | a `.deb` and an AppImage | `curl`, `dpkg-dev`, `desktop-file-utils`, `git`, `make`, `python3`, `nasm` |

- **macOS:** open the `.dmg` and drag the app to Applications. The app is not
  notarized, so a Mac that downloaded it blocks it the first time. Allow it under
  System Settings > Privacy & Security with "Open Anyway". A package is for the
  kind of processor it was built on.
- **Windows:** the `setup.exe` installs for the current user, without
  administrator rights, and can be uninstalled from Settings. The `.zip` is
  unpacked anywhere and needs no installing. Neither is signed, so Windows may
  warn about an unknown publisher: "More info", then "Run anyway".
- **Linux:** the `.deb` installs with `sudo apt install ./<file>.deb`. The
  AppImage runs as it is once it is made executable. Under Wayland its window has
  no icon. Both need a system at least as new as the one they were built on. Built
  on Ubuntu 24.04, that is Ubuntu 24.04, Debian 13 or newer.

The packages carry the FFmpeg that reads [videos](#videos), which adds about
10 MB to each. `assets/ffmpeg/build.sh` builds it from source: only what decodes
MP4 and WebM, with dav1d for AV1, under the LGPL. Its licences go in with it.
The Mac and Linux scripts run it themselves. For Windows it is built on Linux,
such as in WSL, and needs `mingw-w64` there:

```sh
assets/ffmpeg/build.sh --windows
```

`package.ps1` takes the files from `target\ffmpeg\windows`, or from the folder
given with `-FFmpeg`, and without them packs the app without video.

Automatic tagging is in the packages for Apple silicon Macs and 64-bit x86
Windows and Linux. Uninstalling keeps your library, settings and downloaded
taggers.

The icon is drawn in `assets/icon/cat.svg`. After changing it, run
`assets/icon/make.py`, which makes the other files there.

## Releases

A release puts every system's packages on the repository's
[Releases page](https://github.com/NgNority/Teko/releases). It is
made only when someone decides on one, never by a merge.

1. Set `version` in `Cargo.toml` to the new version, run `cargo check` so that
   `Cargo.lock` follows, and merge that into `main`. A version that has been
   released is refused.
2. Start it: on the Actions tab, "Release", then "Run workflow". Or run
   `gh api -X POST repos/NgNority/Teko/actions/workflows/release.yml/dispatches -f ref=main`.

The packages are built on the self-hosted runners, so those computers have to be
on, and nothing is paid for. The tests run on each system first.

The release is published once all of the packages are on it. If one system
fails, it stays a draft, which only collaborators can see: "Re-run failed jobs"
on the run finishes it. To try the whole thing without publishing, tick "Leave
the release as a draft", or add `-f 'inputs[draft]=true'` to the command, and
delete the draft afterwards.

### The runners

What each computer has for this. Everything is in the runner's own folders, and
no job needs an administrator.

- **Linux** (Ubuntu 26.04 under WSL): its packages would not run on older
  systems, so they are built in an Ubuntu 24.04, about 2 GB, that the job makes
  once in the runner's tool folder, under `booru-manager/ubuntu-24.04`. This
  uses `bubblewrap`, which that Ubuntu already has.
  The FFmpeg for all of Linux and for Windows is built in it, with `mingw-w64`. Delete the folder to have it
  made again.
- **Windows:** the runner's account cannot use a program installed for a person,
  so the job puts a portable Inno Setup 6.7.3 in the tool folder, under
  `booru-manager\inno-6.7.3`.
- **macOS:** a runner added by hand on an Apple silicon Mac with the Xcode
  command line tools, which FFmpeg's build also uses, in `~/actions-runner-booru-manager`. Follow GitHub's
  Settings > Actions > Runners > "New self-hosted runner", then
  `./svc.sh install && ./svc.sh start` there, so that it starts at login.
  `./svc.sh uninstall` and `./config.sh remove` take it away again.

Each runner also gets a Rust of its own in its tool folder.

## Settings

The gear near the right end of the top bar, or Cmd or Ctrl+`,`, opens the settings in
a window over the grid. Each change is in use at once. The cross, Esc or a click
outside closes it. It opens on Library the first time, and after that on the
section you last looked at.

- **Library:** your folders, described under [Folders](#folders).
- **General:** "Show recent searches" lists your latest searches at the top of
  the sidebar, and is on unless you turn it off. "Show speed and memory" puts a
  line of numbers at the bottom, and is off unless you turn it on.
- **Viewport:** the two limits for GIFs in the grid, described under
  [GIFs in the grid](#gifs-in-the-grid).
- **Import and export:** [moving a library](#moving-to-another-computer)
  to another computer, and [tags in text files](#tags-in-text-files).
- **Automatic tagging** and **Downloaded models:** choosing, downloading and
  running a tagger, described under [Automatic tagging](#automatic-tagging).
- **Shortcuts:** a list of the app's keys.

They are kept in `teko/settings.txt` inside:

- macOS: `~/Library/Application Support`
- Linux: `$XDG_CONFIG_HOME`, or `~/.config`
- Windows: `%APPDATA%`

## The two bars

Along the top, from the left: the button that shows or hides the sidebar, the
search box with the number of results at its right end, the button that clears
it, the bookmark button for [saved searches](#saved-searches), the sort picker
and its direction, the gear for the settings, and the button that shows or hides
the tags panel.

Along the bottom: how many pictures the library has, how many are selected and
what is still being done with them, such as "adding 120 of 3,000", how far
[automatic tagging](#automatic-tagging) has got, and at the
right the slider for the size of the thumbnails. Both bars have other controls
while [one picture](#looking-at-one-picture) is shown.

The sidebar and the tags panel can be dragged wider or narrower. In a narrow
window they give up some width to leave room for the pictures, and take it back
when the window is wider again.

## Messages

What the app has to say is on a card over the bottom of the grid, or of the one
picture shown: the offer to import tags from text files, how an import or export
of text files went, and what could not be done, such as adding a folder. It
takes no room from the pictures. With more than one message, the card shows the
latest and says how many more there are. What went wrong stays until you press
"Dismiss". What could not be done with a folder is also listed under Library in
the settings.

## Folders

Add a folder with "Add folder…", under Library in the settings, by dropping it
on the window, or on the command line. Its subfolders are included. Hidden
files and folders (by a dot at the start of the name, or on Windows by being
marked hidden), the Windows recycle bin and Mac Photos libraries are left out.
Your files are never changed or written over.

The pictures appear as soon as the folder has been listed. Recording them in the
library then goes on in the background, with its progress in the bottom bar.

At each start, and on "Check for changes", the app looks for new, changed, moved
and removed files. A file whose size and date are unchanged is not read again.

- A moved or renamed file keeps its tags.
- A file that was edited in place keeps its tags, rating, stars and favorite.
- A removed file leaves the grid. Its tags are kept, and it has them again if it
  returns.
- A folder that cannot be found, such as one on an unplugged drive, is left as
  it was.

A folder with "Watch this folder for new pictures" ticked in Settings > Library
is checked by itself, a second or two after something changes in it. A file that
is still being copied or downloaded is added once it stops changing. It is off
until ticked.

On a network drive, pictures added from another computer are picked up too,
usually within a minute. The app asks the drive every 15 seconds whether a
folder has changed, and lists everything every five minutes to catch what that
misses, such as a file edited where it is. A slow drive is asked less often.

Library in the settings lists each folder with how many pictures it has, and how
many are missing. If a whole folder moved, or its drive has another name, use
"Locate…" beside it to say where it is now. "Remove" takes a folder out of the
library without touching its files. Its pictures keep their tags, and have them
again if you add it back.

Dropping folders does not work on Linux under Wayland. The "Add folder…" button
needs the desktop's file chooser portal (or `zenity`) on Linux.

### Selecting

Click a picture to select it. Cmd-click (Ctrl-click on Windows and Linux) adds
or takes one out, and Shift-click selects everything in between. The arrow keys
move the selection, with Shift to extend it, Cmd or Ctrl+A selects everything
and Esc selects nothing.

### The menu on a picture

Right-click a picture, or Ctrl-click it on a Mac, for a menu. A picture that was
not selected becomes the only one selected, and on a selected one the menu acts
on the whole selection.

- **Open** shows the picture you clicked large, as Enter does.
- **G, S, Q, E** and the heart rate the selected pictures and make them
  favorites, as in the tags panel, also while the panel is hidden. Pointing at a
  letter shows its full name. The menu stays open to show what you set, and one
  undo takes each change back.
- **Tag automatically** tags the selected pictures with the chosen
  [tagger](#automatic-tagging), ahead of everything else, also ones that have
  been tagged before and ones in folders that are switched off. What you choose
  during a pause is tagged all the same, and "Pause" holds that too. Without a
  downloaded tagger it opens Automatic tagging in the settings.
- **Remove automatic tags** takes off the tags and ratings that taggers gave the
  selected pictures. Those from you and from text files stay. The app does not
  tag these pictures again unless you ask with "Tag automatically". Undo does not
  cover this.
- **Copy picture**, or "Copy 3 pictures" with three selected, copies what is
  selected to paste into another app, as Cmd+C (Ctrl+C on Windows and Linux)
  does, also without the menu. With videos the line says "Copy video" or "Copy 3
  videos", and "Copy 3 files" for some of each. See
  [Copying pictures](#copying-pictures).
- **Show in Finder** on a Mac, **Show in File Explorer** on Windows or **Show
  in folder** on Linux opens the folder of the picture you clicked, with it
  selected. On Linux, a file manager that cannot select it only opens the
  folder.
- **Export tags to text files…** writes a text file for each selected picture,
  as described under [Tags in text files](#tags-in-text-files).

Esc or a click elsewhere closes the menu and leaves the selection as it is.

### Copying pictures

What is copied is the original file, one or many, stills, GIFs or videos. Pasting into a
folder makes copies of the files, in the order of the grid, and a chat app
attaches them, so a GIF keeps moving where the app plays GIFs. One still picture
is also copied as an image, at full size, the right way up and with its
transparency, for apps that only take that, such as picture editors. A GIF is not,
as it would stop moving.

If a file is gone or cannot be read, the message card says so, and the others are
copied. Success says nothing. A large picture may take a moment before it can be
pasted.

On Linux, what was copied is handed out by the app, so it is gone once the app
closes, unless the desktop keeps a clipboard history. On Wayland it goes through
the compositor's data control, and where there is none, as on GNOME, through
Xwayland.

### Looking at one picture

Double-click a picture or press Enter to see it large. The arrows over the left
and right sides of the picture, and the left and right arrow keys, go to the
previous and next file. "Back" at the left end of the top bar, or Esc, goes back
to the grid. The top bar also has the file's name and its place, such as "12 of
48", then "Fit", "Actual size", the gear and the tags panel button. The bottom
bar shows the zoom and the picture's size in pixels.

A picture starts fitted to the window. F or 0 fits it again, 1 shows it at its
actual size, and + and - zoom. So do a mouse wheel and a pinch on a trackpad,
and a double click switches between fitted and actual size. Drag, or scroll
with two fingers on a trackpad, to move around. GIFs and animated WebP files
play at full size and at their own speed, and so do [videos](#videos).

To search for tags of the picture, press the `+` or `−` before them in the panel
at the right, or pick "Add to the search" or "Leave out of the search" from a
tag's right-click menu. They are not searched for at once, but queue in a small
search bar over the top of the picture, where you can also edit them. The button
of a queued tag is blue: press it again to take the tag out, or the other one to
switch it. The queue stays while you go from picture to picture.

`/` opens that bar to type a search in, after whatever is queued. It takes the
same words as the [search box](#search), and suggests them the same way: pick
with the arrows, Enter or Tab, or a click. Esc closes the list first.

- Enter adds the queue to what is already searched for and shows the results in
  the grid, as one search among the recent ones. A tag that is already in the
  search is not added twice, and one that is there the other way round is
  switched.
- Esc empties the queue, closes the bar and stays on the picture. Another Esc
  goes back to the grid.
- "Back" drops the queue.

While you type in the bar, the keys above are for what you type.

Right-click the picture, or Ctrl-click it on a Mac, for a menu with two lines,
and a third on a video. The arrows and the bar of queued tags have none.

- **Copy picture**, or **Copy video** on a video, copies the file on screen, as
  Cmd+C (Ctrl+C on Windows and Linux) does, also without the menu, unless you
  are typing or have words selected. See [Copying pictures](#copying-pictures).
- **Show in Finder**, **Show in File Explorer** or **Show in folder** opens the
  folder of the picture with it selected, as from the grid.
- **Loop video**, on a video, turns looping off and on. See [Videos](#videos).

Esc or a click elsewhere closes only the menu, and a right click elsewhere on
the picture moves it there. While it is open, no key or wheel changes the
picture.

### Back and forward

The searches and pictures you visit are places to go back and forward through, as
in a browser.

| Goes | Mac | Windows and Linux |
| --- | --- | --- |
| back | Cmd+Left or Cmd+`[` | Alt+Left or Ctrl+`[` |
| forward | Cmd+Right or Cmd+`]` | Alt+Right or Ctrl+`]` |

A search is a place once you leave the box, with Enter or a click elsewhere, and
going back to one scrolls the grid to where it was. A picture shown large is one
place, however many you look at with the arrows, and closing it with Esc or
"Back" is the same as going back, so that forward opens it again. While you type
in a text box the side arrows move the cursor, and the brackets still go back and
forward.

### Tagging

The panel at the right shows the tags, rating, stars and favorite of the selected
pictures, or of the one shown large. The button at the right end of the top bar
hides it. What you do
there applies to all of them at once, and one undo takes it back.

From the top, it has the file name or the number of pictures, with the undo and
redo arrows beside it, then the rating, the stars, the favorite heart, and the
tags under the box for adding them. Pointing at an arrow says what it would undo
or redo. "Next untagged" is at the bottom, under a line saying what was just
done. Where the pictures differ, it says "mixed" or how many are favorites.

Type in the box and press Enter to add tags, separated by spaces. A new tag can
be given a category as you type it, as in `artist:name`, `character:name`,
`series:name` or `meta:name`; `art:`, `char:`, `copy:` and `copyright:` work too.
Tags you already have are suggested as you type: Tab takes the first, or pick one
with the up and down arrows and press Enter. A tag that pictures already have
keeps its category. Each tag in the list has a
button at its right end to remove it. A tag that only some of the pictures have
shows how many, with a button to add it to the rest.

With one picture selected, each tag also has `+` and `−` before its name, to add
it to the search or to leave it out, as in the sidebar. With a picture shown
large they [queue the tag](#looking-at-one-picture) instead. With several
pictures selected they are not there.

With one picture, a tag that a tagger gave shows in grey how sure it was, such
as "88%", and a rating that a tagger gave says "by tagger". Click that to keep
the tag or rating as your own, so that no later tagging changes it. Asking for
the same rating, by its button or key, keeps it too. One undo takes it back.

| Keys | Does |
| --- | --- |
| T | type tags; Esc leaves the box |
| G, S, Q, E | rate general, sensitive, questionable or explicit |
| Cmd or Ctrl + 1 to 5 | give stars |
| H | make favorites |
| N | go to the next picture without tags |
| Cmd or Ctrl + Enter, in the box | add what is typed and go on to the next one without tags |
| Cmd or Ctrl + Z | undo |
| Cmd or Ctrl + Shift + Z, or Ctrl + Y | redo |

The same rating, stars or favorite again takes it off, but for a rating that a
tagger gave, which it keeps. These keys work while the
panel is shown. Undo and redo work without it too, and G, S, Q, E and H also
while the [menu on a picture](#the-menu-on-a-picture) is open. Undo lasts until
the app is closed.

### Managing tags

"Manage" beside "Common tags" in the sidebar opens a window with every tag and
how many pictures a search for it finds, the most used first. Type to filter by
name or alias, and click a tag to work on it. The cross, Esc or a click outside
closes the window. In a text box, the first Esc only leaves the box.

To go straight to one tag, right-click it, in the sidebar or in the panel at the
right, and choose "Edit this tag…". That works in the panel while the sidebar is
hidden.

- **Category and name.** A rename keeps the old name as an alias, unless you
  untick that. Saved searches that use the old name then go on working.
- **Aliases** are other names for a tag. Typing or importing one gives the tag,
  and searching for one finds it.
- **Implies.** Pictures with the tag also count as having the tags it implies, as
  a character's pictures count as their series. A new tag can be made here, as in
  `series:name`. Pictures only store the tags they were given, so removing a rule
  undoes its effect. Rules that would go round in a loop are refused.
- **Merge into** moves the tag's pictures, aliases and implied tags to another,
  and leaves its name behind as an alias of that one.
- **Delete** takes the tag off every picture, with its aliases and implied tags.
  Automatic taggers then leave its name out.

**Merged tags**, under the list, merges tags and takes merges back. Pick any
number of tags and the one they go into, then **Merge…**; one undo takes them all
back. Below is every merge, grouped by the tag kept, each with an × that removes
it. Removing one gives the tag its name, category, aliases, implied tags and
pictures again, also after the app was closed. Changes made by hand since then
stay. Pictures tagged since the merge keep the kept tag, unless a tagger's
stored scores show the old name. Names merged before this list existed are
listed apart: removing one can only give the tag back to pictures a tagger gave
that name. Removing such an alias from the tag's own page makes the app forget
the merge.

**Deleted tags**, under the list, shows what was deleted. **Restore** puts a tag
back on the pictures that had it, with its aliases and implied tags, also after
the app was closed. If something else uses one of those names by then, it stays
there. Pictures added or tagged while the tag was deleted do not get it until
they are tagged again. Using a deleted name yourself, or from a text file, makes
a new tag, and the old one can still be restored into it. A tag deleted before
this list existed has at most its name kept, and "Allow again" lets taggers give
it.

Each change shows in the search at once. The undo and redo arrows at the top of
the window, or their keys, take back changes made here and tagging done by hand,
newest first.

### Videos

MP4 and WebM files are part of the library like pictures: they are tagged by
hand or automatically, searched with `filetype:mp4` or `filetype:webm`, and
found by `is:animated` and `duration:`. A tagger looks at four frames spread
over the video.

A video opened large plays at once, with its sound, round and round. The bar
over its bottom pauses it, goes to another place in it and silences it. It shows
while the pointer moves and while the video is paused. Space pauses and plays,
and M silences, which is remembered. The arrow keys go to the previous and next
file, as with pictures. Videos larger than 2560 pixels on a side are shown at
that size.

"Loop video" in the right-click menu of an opened video and "Loop videos", under
Viewport in the settings, are one setting for all videos, on until turned off.
Without it, a video plays once and stops on its last frame, and Space or the
bar's button starts it over. The previews in the grid loop either way.

Videos are read by FFmpeg, run as a program of its own. The packages carry it.
A build from source looks beside the app, then on the `PATH`, then in the usual
places such as Homebrew's. The folder in `TEKO_FFMPEG` comes before all
of them. `assets/ffmpeg/build.sh` puts the packages' FFmpeg beside a
`cargo run --release` build. Without FFmpeg, videos have no thumbnail and
opening one says why.

### GIFs in the grid

GIFs move in the grid, and so do animated WebP files and videos. A video's
preview is of its first ten seconds, and everything below about GIFs holds for
all three. "GIFs moving at once", under Viewport in the settings,
limits how many do, from 0 to 500, 100 unless changed. The rest show their first
frame and move while the pointer is over them.

What plays is a small animated preview made from each GIF. It keeps the GIF's
speed, at no more than 20 frames a second. To change that cap, from 1 to 50, use
"GIF preview frame rate" there. The previews are made again once the slider is
let go. Both numbers can also be typed, after a click on them.

Each file gets a small thumbnail, made in the background and kept in the app's
cache folder until the file changes, and so does each preview. Your own files are only read. The cache is
in `teko/thumbnails` inside:

- macOS: `~/Library/Caches`
- Linux: `$XDG_CACHE_HOME`, or `~/.cache`
- Windows: `%LOCALAPPDATA%`

It can be deleted at any time, and is then made again.

With "Show speed and memory" on, the bottom bar also shows the frame rate,
the average and worst frame time and CPU time per frame, the memory the app is
using, the memory in textures and how many GIFs are moving. While only GIFs move,
the window redraws no more often than they change, and the waits between their
frames are not counted against the frame rate.

## Library

Tags, ratings and the places of your pictures are kept in one SQLite database,
`teko/library.db` inside:

- macOS: `~/Library/Application Support`
- Linux: `$XDG_DATA_HOME`, or `~/.local/share`
- Windows: `%LOCALAPPDATA%`

Copies are kept in `backups` beside it: one a day, the last seven, and the last
three from before an upgrade changed the database. To go back to one, close the
app, delete `library.db` and any `library.db-wal` and `library.db-shm` beside
it, and copy the backup to `library.db`.

### Coming from booru-manager

Teko was called booru-manager up to version 0.1.0. At its first start it moves
the library, its backups, the settings, the searches, the thumbnails and the
downloaded taggers from the `booru-manager` folders to the `teko` folders. Each
is moved by one rename, so nothing is copied or written over, and files in those
folders that are not the app's stay there. While booru-manager is open, nothing
is moved: Teko uses the files where they are and moves them at a later start.

On Windows the setup uninstalls booru-manager first, and installing the `.deb`
removes its package. On a Mac, drag `booru-manager.app` to the Bin yourself
after installing from the `.dmg`; `assets/macos/package.sh` removes it. Delete
an old AppImage or unzipped folder yourself. Opened again after the move,
booru-manager starts with an empty library of its own.

### Moving to another computer

"Export library…", under Import and export in the settings, writes one of two
things into a place you choose:

- **Tags only:** one SQLite file with your tags, aliases, implied tags, ratings,
  stars, favorites and saved searches. You copy the pictures yourself. It also
  says where your added folders are, which can include your user name, so that
  they can be found again.
- **Tags and pictures:** a folder with that file and a copy of every picture, to
  move on a drive. Names that another system would not take, such as ones with
  `:` or `?` on Windows, are changed in the copy.

On the other computer, choose "Import library…" there and pick the `.db` file.
For an export with pictures that is all, and the pictures stay in the exported
folder, so copy it to its lasting place first. For tags only, say where each of
your old folders is now.

Files are matched by their place in their folder, and then checked by their
contents in the background, so a moved or renamed file is found too. A picture
that is not there gets its tags back when it appears. Importing into a library
that has pictures merges the two: tags and saved searches are combined, this
computer's ratings, stars and removed tags stay, as does its saved search where
both have one of the same name, and nothing is deleted. A copy of the library from
before is kept as `backups/before-import.db`.

It does not matter which system each computer runs. An export from an older
version of the app is upgraded, and one from a newer version is refused.

## Tags in text files

Downloaders can save a picture's tags in a text file beside it. When the app
finds `picture.jpg.txt`, or else `picture.txt`, with tags the library does not
have, it says how many and offers to import them on the
[message card](#messages). "Import from text files…", under Import and export in
the settings, looks again, also after "No thanks".
Imported tags are marked as such, and never undo what you did by hand.

A file holds one tag to a line, or several with commas between them, and spaces
in a tag become `_`. `artist:`, `character:`, `series:` (or `copyright:`) and
`meta:` say what sort of tag it is, and `rating:g`, `s`, `q` or `e` gives the
rating.

"Export all…", under Import and export in the settings, and "Export tags to
text files…" in the [menu on a picture](#the-menu-on-a-picture) for the
selected ones, write such files into a folder you choose, and never write over
a file that is already there. The settings close for both text file buttons, so
that how it went can be seen. The files are laid out as your pictures are, so
choosing the pictures' own folder puts each one beside its picture. Pictures
from several added folders each get a folder of their own inside the one you
chose. Pictures without tags or a rating get no file.

## Search

Type in the box in the top bar, which `/` or Cmd or Ctrl+F goes to. The grid
follows as you type, with the number of results at the right end of the box.
What is wrong with a search is said under the box, which is outlined in red.
The X button beside the box clears it.

While you type a word, tags and filters that fit it are listed, tags in the
colour of their category and with how many pictures have them, found by their
aliases too. The up and down arrows choose one, and Enter, Tab or a click takes
it. Esc closes the list. With no list open, Enter leaves the box for the grid,
and up and down go through your past searches, which are kept in `searches.txt`
beside the settings. A search is added to them when you leave the box, with
Enter or a click elsewhere, when you pick a saved one and when you click a tag
in the sidebar. One with a mistake in it is not added.

Results stay in the grid's own order, folder by folder, unless the sort picker
or an `order:` in the search says otherwise. The button beside the picker turns
the order round.

A picture that stops matching, because its tags changed, stays in the results
until you press Enter in the box to search again.

The syntax is Danbooru's.

| Typed | Finds pictures |
| --- | --- |
| `long_hair blue_eyes` | with both |
| `-hat` | without it; `-` also turns a filter or a group round |
| `cat_ears or dog_ears` | with either; `~cat_ears ~dog_ears` is the same |
| `(cat_ears or dog_ears) -hat` | grouped with parentheses |
| `*_hair` | with any tag ending in `_hair` |

Aliases are followed, and a picture also has the tags that its own tags imply.
A tag or filter that does not exist is reported.

Numbers and dates take `10`, `>10`, `>=10`, `<10`, `<=10`, `5..20`, `..20`,
`5..` and lists such as `1,2`.

| Filter | Finds by |
| --- | --- |
| `rating:g,s,q,e`, `is:sfw` (g, s), `is:nsfw` (q, e) | general, sensitive, questionable, explicit |
| `tagcount:0`, `gentags:`, `chartags:`, `copytags:`, `arttags:`, `metatags:` | how many tags, implied ones included |
| `width:`, `height:`, `mpixels:`, `ratio:16:9` | dimensions and shape |
| `filesize:>2mb` | size, in b, kb, mb or gb |
| `filetype:jpg,png,webp,gif,mp4,webm`, `is:animated` | kind of file |
| `duration:>5` | length of an animation or a video, in seconds unless `ms` or `m` is given |
| `date:2026-12`, `added:>=2026-12-27` | the file's date, or when it was added: a year, month or day |
| `age:<2w` | how long ago it was added: `s`, `mi`, `h`, `d`, `w`, `mo`, `y` |
| `folder:wallpapers`, `name:blue`, `name:*.png` | where the file is, from the added folder down, and what it is called; put quotes round spaces: `name:"my cat"` |
| `is:favorite`, `stars:>=4` | your own marks |
| `tagger:none`, `tagger:any` | whether an [automatic tagger](#automatic-tagging) has looked |
| `tagger:pixai*` | the tagger that looked, by name with `_` for spaces; `*` works as in tag names |
| `tagged:<2d` | how long ago it was tagged automatically, as `age:` is written |
| `unsure:>5` | how many of its automatic tags only just passed: scored less than 0.1 above what was needed |

`mpixels:`, `filesize:` and `duration:` alone match all that rounds to what was
typed, so `filesize:2mb` finds 1.5 to 2.5 MB and `filesize:2.0mb` 1.95 to 2.05.

`order:` takes `added` (newest first), `date`, `name`, `filesize`,
`width`, `height`, `mpixels`, `landscape`, `portrait`, `tagcount`, `duration`,
`stars`, `tagged` (the latest tagged first) and `random`. Add `_asc` or `_desc`
to choose the direction.

### Recent searches and common tags

The sidebar at the left starts with your last five searches, the latest first,
with the one on screen marked. A click runs one. While you click one tag after
another, only where you ended up is listed. "Clear" forgets your past searches,
those the arrow keys go through too. "Show recent searches", under General in
the settings, hides the list.

Below them it lists the tags that the most pictures in the grid have,
by category, with how many: of the whole library, or of what a search found.
Click a tag, or its `+`, to add it to the search, and its `−` to leave out the
pictures that have it. A right click on a tag offers both, and "Edit this tag…",
and so does a right click on a tag in the panel at the right. The button at the
left end of the top bar hides the sidebar.

### Saved searches

The bookmark button beside the search box opens your saved searches. "Save this
search" keeps the current one under a name, and a click on a name runs it again.
The `…` beside it renames it, replaces it with the current search or deletes it.
Saved searches are kept in the library, so they move with it.

To time searches over 100,000 made-up pictures with about 35 tags each:

```sh
cargo test --release search_speed -- --ignored --nocapture
```

## Automatic tagging

A tagger is a neural network that looks at each picture and gives it booru tags
and a rating, on your own computer. Choose one under Automatic tagging in the
settings: one of these, or [one of your own](#your-own-tagger).

| Box | Model | Download | Good at |
| --- | --- | --- | --- |
| Anime and illustrations | WD EVA02 canary | 0.7 GB | faster; general tags, characters and ratings |
| Anime and illustrations | PixAI Tagger 1.0 | 1 GB | most accurate; also series and artists |
| General | RAM++ | 1.9 GB | photos and everything else, in everyday words |
| General | JoyTag | 0.4 GB | photos and everything else, in booru tags |

For anime the box starts with PixAI on a computer with its own graphics card of
6 GB or more, and with the canary anywhere else, Macs included. A model that is
already downloaded comes first, and one you pick stays picked.

Press the download button beside the model. It shows how far the download has
got, and pressing that cancels it. The app uses the internet for nothing else. A
download that was cut off by a lost connection or by closing the app carries on
from there when you press the button again.

Once the chosen model is here, pictures that are added from then on are tagged
by themselves, in the folders that have "Tag new pictures automatically" on,
under Library. "Finish tagging" tags the pictures that no tagger has looked at
yet. "Retag all" tags every picture in those folders again, with the chosen
model: it replaces automatic tags and keeps your own. The general models give
no ratings, so switching to one keeps the ratings an anime model gave.

"Tag threshold" sets how sure a tagger must be of a tag. In the middle, "Normal",
it is what the tagger's makers advise. Lower gives more tags, and more wrong
ones. Each model has its own, and changing it also applies to everything that
model has tagged, without looking at the pictures again.

Downloaded models lists what is on this computer and how much room it takes.
"Delete" removes a model and keeps the tags it gave.

Tagging runs in the background: the pictures on screen first, then the rest. The
bottom bar says how far it has got and about how long is left, with "Pause" or
"Resume" beside it, and so does Automatic tagging in the settings. A pause lasts
until you resume, also after the app is closed, and a run that is cut short goes
on at the next start. A tagger never changes a tag or a rating that you gave,
imported or removed. A picture that cannot be read is skipped, and the [message
card](#messages) says how many were.

Beside "Resume" is "Stop", which ends the run without asking. It can be pressed
a second after it appears, so that a second click on "Pause" does not end the
run. Tags already added stay. The pictures it did not reach stay as they were,
so after "Retag all" they keep their old tags, and "Finish tagging" is there
for those that no tagger has looked at. Pictures added later are tagged by
themselves again. If the tagger fails three times in a row, the bar says
"tagging failed", and the run can be resumed or stopped in the same way.

The tagger runs in a process of its own: the app starts itself again for it, so
a crash in a graphics driver cannot take the app down, and the tagger's memory
is given back after a minute with nothing to do.

A tagger is an ONNX model, its list of tags and the settings that say how the
model takes its pictures. It runs on the graphics card, through DirectML on
Windows and WebGPU elsewhere, or on the processor where there is no card or that
fails. A driver that only draws on the processor, such as Mesa's llvmpipe, does
not count as a card.

It runs on Apple silicon Macs, and on 64-bit x86 Windows and Linux. Intel Macs
and ARM computers with Windows or Linux can run the app but not a tagger. On
Linux the app needs glibc 2.38 or newer, such as Ubuntu 24.04.

ONNX Runtime, which runs the models, makes the program 30 to 40 MB larger. It
brings a library that has to stay in the same folder as the program:
`DirectML.dll` on Windows, about 18 MB, and elsewhere one for WebGPU,
`libwebgpu_dawn.dylib` (9 MB) on a Mac and `libwebgpu_dawn.so` (12 MB) on Linux.
`cargo build` puts it there, after downloading both from `cdn.pyke.io` the first
time. What it puts there may be a link, so a copy of the app needs the file
itself.

### Your own tagger

"Choose files…", in the "Your own" box, asks for the ONNX file of a tagger you
already have. The app looks beside it for the rest, and uses the files where
they are, so keep them there. These layouts are known without a question:

| Layout | Beside the model | For example |
| --- | --- | --- |
| This app's own | `tagger.txt`, [described below](#writing-a-settings-file) | |
| deepghs | `preprocess.json`, `selected_tags.csv` and, if there is one, `thresholds.csv` | [PixAI v0.9](https://huggingface.co/deepghs/pixai-tagger-v0.9-onnx) |
| WD | `selected_tags.csv`, for a model that takes rows of whole pixels | [WD EVA02 v3](https://huggingface.co/SmilingWolf/wd-eva02-large-tagger-v3) |

For anything else, a window asks for what it cannot tell, with the likely answer
filled in: which file lists the tags, the order of the colours, what goes around
a picture that is not square and, if the model takes any size, which. Either way
it then runs the tagger on the selected picture and shows its best tags, and the
tagger can only be chosen once that has worked. A wrong answer usually gives odd
tags rather than an error, so look at them.

The tagger is listed in the box by the name you gave it, with a button that
removes it from the list. That deletes none of your files, and keeps the tags it
gave. If its files are gone, the box says which.

Only ONNX files are taken, which cannot run programs of their own choosing. The
model has to take one square picture as 32-bit numbers, and give one score for
each tag. Python scripts and tagging servers do not work.

#### Writing a settings file

For a tagger in another layout, put a `tagger.txt` beside the model, with one
`key = value` to a line:

```
name = My tagger
size = 448
tags = tags.csv
colors = rgb
mean = 0.5
std = 0.5
resize = bicubic
fit = pad
pad = 255
sigmoid = yes
threshold = 0.35
threshold.character = 0.85
```

| Key | Value |
| --- | --- |
| `name` | What to call it. The library records its tags under this. Optional. |
| `size` | The width and height of the picture the model takes. |
| `tags` | The list of tags, in the order of the model's scores: a `.csv` with `name` and `category` columns, numbered as Danbooru numbers them with 9 for a rating, or a text file with one tag to a line. |
| `colors` | `rgb` or `bgr`, the order it takes them in. |
| `mean`, `std` | Each colour, from 0 to 1, is given as `(colour - mean) / std`. One number, or one each for red, green and blue. |
| `resize` | `bilinear` or `bicubic`. |
| `fit` | `pad` keeps the picture's shape and fills the rest of the square. `stretch` does not keep it. |
| `pad` | With `fit = pad`, the colour to fill with, from 0 to 255: one number for a grey, or three. |
| `sigmoid` | `yes` if the model's scores still need a sigmoid, else `no`. |
| `threshold` | What a score must reach for the picture to get the tag. |
| `threshold.general` and so on | The same for one category: `general`, `character`, `series`, `artist` or `meta`. |
| `thresholds` | Instead, a file with one threshold for each tag, a line for each line of `tags`. |

Files are named relative to the folder. A line that starts with `#` is a note.
The model is the file you pick.

## Benchmark

```sh
cargo run --release -- <folder> --bench summary.txt
```

The benchmark shows the files directly inside the folder, without subfolders,
and does not use the library. To measure with automatic tagging going on beside
it, add `--tagger <a tagger's folder>`: the folder is then also tagged, in a
library of the benchmark's own that is removed afterwards, and the test begins
once the first pictures have their tags.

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

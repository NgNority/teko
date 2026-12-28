# Redesign results

Measured on 28 December 2026 for [issue 51](https://github.com/NgNority/booru-manager-v2/issues/51),
on the code of commit `a2124bb`, on a Mac and on Windows.

## Answer

**The speed bars hold on both computers, and every control in the design's
table is where it says.** A few things still need trying by hand: see
[Not tried](#not-tried).

| Milestone's bar | Mac | Windows | Result |
| --- | --- | --- | --- |
| 95% of frames at 16.7 ms or less, 10,000 images + 100 moving GIFs | 10.0 ms at most | 6.9 ms at most | Met |
| Memory under 1 GB | 426 MB at most | 442 MB at most | Met |
| Search of 100,000 pictures under 50 ms | 11 ms for the search itself; 33 ms to show the first one, measured before the redesign | 8 ms for the search itself; 41 ms median and 47 ms worst to show the first one | Met |

## Test machines

- **Mac:** MacBook Pro, Apple M1 Pro, macOS 27.3.1, 120 Hz screen at scale 2,
  Metal. It was busy with other programs: the one minute load average was mostly
  9 to 15.
- **Windows:** Windows 11, Ryzen 7 5700X3D, RTX 4070 (Vulkan), 3440 x 1440 at
  165 Hz, scale 1. DaVinci Resolve was open but idle. No CI job was running.

Both used release builds and a window of 1280 x 800 points.

## The grid

The `--bench` scroll test on the test library of 10,000 images and 100 GIFs.
Times are the 95th percentile and the worst frame.

| Cache | Cells | Mac p95 / worst | Mac memory | Windows p95 / worst | Windows memory |
| --- | --- | --- | --- | --- | --- |
| first | 80 | 9.1 / 34 ms | 426 MB | 6.9 / 14 ms | 442 MB |
| cached | 80 | 10.0 / 39 ms | 376 MB | 6.2 / 8 ms | 262 MB |
| cached | 128 | 9.9 / 50 ms | 360 MB | 6.2 / 7 ms | 250 MB |

No GIF frame was late. On the Mac these match
[before the redesign](tagging-results.md#the-grid-as-in-milestone-1), when 95% of
frames took 9.0 to 9.8 ms and memory reached 421 MB.

`--bench` shows no sidebar or tags panel, so the library was also scrolled in the
normal window with both open, for 30 seconds:

| | p95 | p99 | Worst | Memory at most |
| --- | --- | --- | --- | --- |
| Mac | 9.6 ms | 10.8 ms | 24 ms | 378 MB |
| Windows | 6.2 ms | 6.3 ms | 7 ms | 312 MB |

In the fast sweep through everything, not every picture is there in time: 31 to
39% of cells had theirs on the Mac, as in the first milestone, and on Windows
62% with an empty cache and all of them once cached.

## Search

`search_speed`, with 100,000 made-up pictures and about 35 tags each:

| | Slowest median search | Suggestions |
| --- | --- | --- |
| Mac | 11.2 ms | under 1 ms |
| Windows | 8.2 ms | under 1 ms |

Opening the app on Windows with 100,000 tagged pictures, 12 launches, which was
not measured there before:

| From launch or from asking | Median | Worst | Target |
| --- | --- | --- | --- |
| Ready to search | 1.17 s | 1.73 s | 2 s |
| First search shown in the grid | 41 ms | 47 ms | 50 ms |
| The second search shown | 45 ms | 49.6 ms | 50 ms |

The Mac's figures from before the redesign are in
[tagging results](tagging-results.md#since-then-opening-and-the-first-search).
They were not measured again.

## The screens

A temporary script inside the app clicked through the design's table on both
computers and on Linux, saving a screenshot at each step. It puts its clicks and
keys into the app itself, so the system's own handling of them is not part of
that. On Windows the following were also done with the real mouse, keyboard or
accessibility interface: "Add folder…" and "Export library…" with the system's
pickers, the right-click menu, "Show in File Explorer", managing tags, searching,
opening a picture and the arrow keys. "Show in Finder" and "Show in File
Explorer" each selected the right file.

One row of the table is not built, as planned: the choice of tagger
([issue 52](https://github.com/NgNority/booru-manager-v2/issues/52)).

### Fixed with this report

- The category names over tags, in the sidebar and the tags panel, were smaller
  than in the design.
- The box for adding tags was lower than in the design.
- The sidebar started closer to the top bar than in the design.
- In "Save this search", the name stood on the box's edge.

### Filed

- [Issue 74](https://github.com/NgNority/booru-manager-v2/issues/74): at the
  smallest window size, the two side panels leave no room for pictures. This is
  older than the redesign. It was fixed while this check ran, after the commit
  measured here ([pull request 75](https://github.com/NgNority/booru-manager-v2/pull/75)).
- [Issue 76](https://github.com/NgNority/booru-manager-v2/issues/76): a long
  folder path under Settings, Library loses the folder's name.

## Not tried

- Dragging a folder from Finder or File Explorer onto the window.
- Cmd, Ctrl and Shift clicks with a real mouse. They worked from the script. On
  Windows the screen control tool let go of the key too soon to tell.
- On the Mac, anything with the real mouse and keyboard, and the system's folder
  and file pickers.

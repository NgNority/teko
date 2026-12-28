# Tags and search results

Measured on 27 December 2026 for [issue 26](https://github.com/NgNority/booru-manager-v2/issues/26),
on the code of commit `51731f2`, on a Mac.

## Answer

**Nearly every target is met. Two miss, both just after the app opens**, and
they have their own issue, [39](https://github.com/NgNority/booru-manager-v2/issues/39).
Both have been fixed since: see [Since then](#since-then-opening-and-the-first-search).

| Target, with 100,000 pictures | Measured | Result |
| --- | --- | --- |
| Ready to search within 2 s of opening | 1.5 s median; over 2 s in 14 of 71 launches, worst 4.0 s | Misses in 1 launch in 5 |
| A search takes under 50 ms | 33 ms median to results in the grid; 2 of 49 took 57 ms; the first after opening, 108 ms | Misses on the first search, and now and then by a few ms |
| Suggestions under 16 ms | under 1 ms | Met |
| 95% of frames at 16.7 ms or less | 9.8 ms or less on the test library, 9.6 ms with 100,000 pictures | Met |
| Memory under 1 GB | 421 MB at most | Met |
| An export imports with the pictures moved and keeps every tag | all 3,514,082 taggings | Met |

**Recommendation: fix those two, then plan automatic tagging.** Nothing measured
stands in its way, but it will add tags for the search index to read at every
start, which is the slower of the two misses.

Speed on **Windows and Linux** is not covered here.

## Test machine

- MacBook Pro, Apple M1 Pro (8 cores), 16 GB, macOS 27.3.1, built-in 120 Hz
  screen, kept awake
- Release build, Rust 1.101.0, a window of 1280 x 800 points at scale 2
- The Mac was busy with other programs and other work. The one minute load
  average was mostly 4 to 12, and rose to about 100 during the last grid runs.

## The library of 100,000

100,000 small JPEGs (256 to 512 pixels, 1.3 GB), each different, added to the
library by the app itself. Each was then given about 35 made-up tags, with
ratings, stars and favorites, as `search_speed` gives them: 20,001 tags, 500
aliases, 490 implied tags and 3.5 million taggings. The database is 140 MB.

| First time | Took |
| --- | --- |
| Adding the 100,000 files to the library | 11 s |
| Making their thumbnails (1.0 GB of cache) | 25 s |

Real pictures are larger, so both will take longer with a real collection.

## Opening the app

| From launch until | Median | Worst |
| --- | --- | --- |
| the window is drawn | 0.18 s | 0.95 s |
| the pictures on screen are shown | 0.30 s | 1.5 s |
| searches and suggestions answer | 1.5 s | 4.0 s |

The wait for searches is the building of the search index, nearly all of it
reading the taggings from the database. It took 0.6 to 3.2 s of wall time but
only 0.5 to 1.1 s of CPU time. The files were probably still in the system's
memory from earlier runs, so a first launch after a restart may be slower.

## Searching and tagging

Times are from asking until the window shows the answer, over five rounds of
ten searches: single tags, two tags, a negated tag, a rare tag, a wildcard,
filters, three orders and a long mix.

| | Time |
| --- | --- |
| Search, after the first | 8 to 57 ms, median 33 ms |
| Of which the search itself | 19 ms at most |
| The first search after opening | 108 ms |
| Clearing the search | 10 ms |
| Listing the suggestions for a typed word | under 1 ms |

The rest of a search's time goes on putting what was found in the grid's order,
counting its common tags, copying the paths and waiting for the next frame.

With all 100,000 pictures selected, everything stayed smooth (no frame took over
8 ms of CPU time), but each step took a moment:

| With all selected | Took |
| --- | --- |
| Showing their tags in the panel | 2.9 to 3.1 s |
| Rating them all | 0.8 to 0.9 s |
| Adding a tag to them all | 1.3 to 2.0 s |
| Undoing either | 0.4 to 0.6 s |

With one picture selected, rating and undoing showed within 25 ms.

Scrolling those 100,000 pictures with the sidebar and tag panel open held 95% of
frames to 9.6 ms, with 387 MB of memory at most. Memory was about 200 MB after
opening and 420 MB at most, while tagging them all.

## The grid, as in milestone 1

The `--bench` scroll test on the test library of 10,000 images and 100 GIFs, the
same as in the [prototype results](prototype-results.md).

| Cache | Cells | Avg fps | Frame p95 | Frame p99 | Worst frame | Peak memory |
| --- | --- | --- | --- | --- | --- | --- |
| first | 80 | 118.8 | 9.0 ms | 13.8 ms | 18 ms | 421 MB |
| cached | 80 | 119.3 | 9.8 ms | 11.2 ms | 28 ms | 366 MB |
| cached, again | 80 | 118.2 | 9.7 ms | 16.3 ms | 42 ms | 392 MB |
| cached | 128 | 117.7 | 9.6 ms | 16.3 ms | 40 ms | 357 MB |

No GIF frame was late. Milestone 1 measured 9.6 to 9.9 ms and 348 to 403 MB.

`--bench` shows no sidebar or tag panel, so the test library was also scrolled
in the normal window with both open. Over two runs at each size, 95% of frames
took 9.8 ms or less and memory reached 397 MB. One frame took 84 ms. All GIFs on
screen moved (81 at 80 points, 30 at 128), with at most 0.7% of frames late.

## Moving the library

The library of 100,000 was exported both ways. The picture folder was then moved,
and 1,000 of the files renamed into another subfolder. Each export was imported
into an empty library by the same code that the Import window runs.

| | Tags only | With pictures |
| --- | --- | --- |
| Export | 3 s, 124 MB | 27 s |
| Read and merge on import | 11 s | 8 s |
| Checking the files by their contents afterwards | 5 s | 7 s |

Both imports kept every tag, rating, star, favorite, alias, implied tag and
saved search, compared picture by picture by contents. The tags-only import
found all 1,000 renamed files. The system's file dialogs were not part of this.

## What these numbers do not show

- **Your own pictures.** Tagging and searching a real folder by hand, to note
  what is awkward, is still to do.
- **Fast sweeps show gaps.** Sweeping through all 100,000 in a few seconds, under
  1% of the cells had their picture. At reading speed all of them did.
- **Selecting very many pictures** lists every tag any of them has, by name. With
  all 100,000 selected that is 20,000 tags, mostly rare ones, which may be hard
  to use.
- **Real pictures and tags** differ from made-up ones, in file size above all.

## Since then: opening and the first search

Measured on 28 December 2026 on the same Mac and the same kind of library, the
old and new app taking turns so that both met the same load.

**What caused the slow launches.** Building the search index was mostly one
thread reading the taggings, and it spent much of that time waiting for a free
core: in one measurement 1.8 s passed while it ran for 0.6 s. Disk reads did
not explain it. The slow first search was real work, finding where each of the
100,000 pictures is in the grid.

**What changed.** The taggings are read on up to four threads, macOS is told
that the user is waiting for them, and where each picture is gets worked out
before searches are said to be ready.

| Median (worst) | Before | After |
| --- | --- | --- |
| Ready to search, 25 launches | 1.1 s (3.0 s) | 0.54 s (1.1 s) |
| The first search, the same launches | 107 ms (108 ms) | 33 ms (34 ms) |
| Ready to search, 10 launches with 16 other busy programs | 2.6 s (3.1 s) | 0.73 s (0.91 s) |
| The first search, the same launches | 108 ms (141 ms) | 30 ms (53 ms) |

With the database rewritten before each of 6 launches, so that it had to come
from the disk, one launch of each took 2.1 s. That is not the same as a first
launch after a restart, which was not measured. Peak memory rose by about 20 MB.

## Repeating it

```sh
cargo test --release search_speed -- --ignored --nocapture
```

```sh
cargo test --release transfer_speed -- --ignored --nocapture
```

```sh
cargo run --release --example make-test-library -- <folder>
```

```sh
cargo run --release -- <folder> --cell 80 --bench summary.txt
```

The times for opening the app and for searching and tagging in the window came
from a temporary driver that logged when each thing showed and pressed the keys
itself. It is not part of the app.

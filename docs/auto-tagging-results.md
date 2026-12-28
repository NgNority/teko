# Automatic tagging results

Measured on 28 December 2026 for
[issue 73](https://github.com/NgNority/booru-manager-v2/issues/73), on a Mac, on
Windows and on Linux. The Mac was measured on commit `e35a499` and Windows on
`0b63fd4`, after the fixes listed under [Problems](#problems).

## Answer

**Every bar is met on Windows. On the Mac all are met but one: with 100,000
pictures that carry both hand-given and automatic tags, the app can take more
than 2 seconds to be ready.** the owner accepted that on the same day, as the Mac
was very busy and the app was still up in under 5 seconds
([issue 109](https://github.com/NgNority/booru-manager-v2/issues/109)).

| Milestone's bar | Mac | Windows | Result |
| --- | --- | --- | --- |
| 95% of frames at 16.7 ms or less while tagging, 10,000 images + 100 moving GIFs | 9.0 ms in 3 runs, worst 17 ms | 8.1 ms, one 229 ms hitch in a fast fling | Met |
| App under 1 GB, the tagger reported apart | 412 MB, tagger about 860 MB | 538 MB, tagger in [Memory](#windows) | Met |
| 10,000 pictures tagged in 8 hours or less with the starting anime tagger | 2 h 1 min for 10,100 files (WD canary) | about 42 min (PixAI), worked out from 1,993 | Met |
| Closing mid-run loses at most a few pictures and changes nothing done by hand | nothing lost | nothing lost | Met |
| Searches of 100,000 pictures under 50 ms | slowest median 23 ms; 8 to 45 ms in the app, with 80 and 52 ms once each | 13 ms or less in the speed tests; 8 to 41 ms in the app | Met |
| 100,000 pictures ready to search within 2 seconds | about 2.2 s median with both kinds of tags | 1.59 s median, worst 1.84 s | **Missed on the Mac, accepted** |

## Test machines

- **Mac:** MacBook Pro, Apple M1 Pro, macOS 27.3.1. It was very busy with other
  work, and its swap grew during the run.
- **Windows:** Windows 11, Ryzen 7 5700X3D, RTX 4070, 32 GB. Taggers run through
  DirectML. This computer counts as powerful, so PixAI is the anime tagger it
  starts with.
- **Linux:** a cloud container with 4 processor cores and no graphics card.

Clicks and keys in the app were put in by a temporary script inside the app, so
the system's own handling of them and its file choosers are not part of this.

## Start-up with 100,000 pictures

| Tags on each picture | Mac median | Mac launches over 2 s | Windows median |
| --- | --- | --- | --- |
| Hand-given only (35) | 1.0 to 1.2 s | 4 of 35 | 1.23 s |
| Automatic only (35) | 1.2 s | 1 of 15 | not measured |
| Both | about 2.2 s, worst 4.2 s | 39 of 56 | 1.59 s, worst 1.84 s |

On Windows "both" means hand-given tags and 120 scores a picture added, 16
launches each, with tiny stand-in files.

Applying a new tag threshold to 100,000 pictures took 29 to 71 s on the busy
Mac.

## As a new user

On both computers these worked: choosing and downloading a tagger, cancelling a
download and starting again, tags and their percentages, removing a wrong tag,
"Tag automatically" and "Remove automatic tags", the tag threshold in both
directions, RAM++ and "Retag all", a tagger of one's own
(`wd-vit-tagger-v3`, recognised without questions) and deleting a model, which
keeps its tags. On the Mac the settings are laid out properly at the usual size
and at 480 x 320, also during a download.

On Windows a new profile has PixAI chosen, with no warning about the graphics
card. A settings file from before that named WD canary keeps it.

On the Mac's sample pictures, WD canary gave one GIF two characters who do not
seem to be in it (at 66% and 64%) and missed the character in another picture.
RAM++ gives very general words.

the owner then tagged their own pictures and reported that tagging worked
perfectly fine.

### Windows

| Tagger | Memory, ordinary / graphics | Seconds a picture |
| --- | --- | --- |
| PixAI 1.0 | 3.1 GB / 2.6 GB | 0.246 |
| WD canary | 1.8 GB / 0.8 GB | 0.063 |
| RAM++ | 4.9 GB / 1.3 GB | not timed |
| `wd-vit-tagger-v3` | 0.85 GB / 0.6 GB | not timed |

## Interruptions

| What was done | What happened |
| --- | --- |
| Quit or force-killed the app during a tagging run | Nothing lost, hand-given tags unchanged, no tagger process left |
| Quit or force-killed the app during a download | The part file was kept, and the download went on from it |
| Killed the tagger process | It was started again and the run went on |
| Paused the app and tagger for some minutes | Both went on. This is not real sleep |
| Connection stalled in a download (through a local proxy) | Mac: no message for about 4 minutes. Windows, with the fix: a message after about 10 s, then it went on |
| Connection dropped in a download | A message after about 40 s, and "Download" goes on from there |

## Export and import

On both computers, a library exported after tagging and imported into an empty
one came out the same: tags, percentages, ratings and the record of what was
tagged. Nothing was tagged again.

**Across computers:** a "Tags and pictures" export of 22 test pictures made on
Windows was imported on the Mac, on a release build of `354c0cf`. All 22 came
out as on Windows: tags and where each came from, percentages, removed tags,
ratings, stars and the record of what was tagged. The `tagger:`, `tagged:` and
`unsure:` searches found them, and nothing was waiting to be tagged, also after
a restart. No tagger was installed on the Mac for this, and none of the pictures
was a favorite. The other direction, Mac to Windows, was not tried.

## Linux

The app builds and its tests pass. All four taggers run on the processor. In the
app, with no graphics card to be found, the settings warn that tagging will be
slow, and pictures are tagged. Times a picture on 4 cores: JoyTag 0.8 s, RAM++
1.6 s, WD canary 3.3 s, PixAI 23 s.

**Nothing was tried with a graphics card on Linux.**

## Problems

Accepted by the owner and not being changed: start-up over 2 s on the Mac
([issue 109](https://github.com/NgNority/booru-manager-v2/issues/109)).

Found during this check and fixed while it ran:

- An exported library still held the old folder path in unused space
  ([pull request 112](https://github.com/NgNority/booru-manager-v2/pull/112),
  merged after the export and import above were tried).
- Windows did not link ONNX Runtime
  ([pull request 92](https://github.com/NgNority/booru-manager-v2/pull/92)).
- A software graphics driver was taken for a graphics card, which made WD canary
  take 78 s a picture on Linux
  ([pull request 91](https://github.com/NgNority/booru-manager-v2/pull/91)).
- "Retag all" with a tagger that gives no ratings removed the ratings
  ([pull request 102](https://github.com/NgNority/booru-manager-v2/pull/102),
  not tried again in the app for this report).
- A stalled download said nothing for minutes, messages showed raw error text,
  and an unfinished download was not listed
  ([pull request 103](https://github.com/NgNority/booru-manager-v2/pull/103)).

## Not tried

- Real sleep, and a real loss of the network (the cable or Wi-Fi).
- The system's file choosers and a real mouse and keyboard.
- All 10,000 pictures on Windows: the run was stopped at 1,993 because the
  computer was needed.
- JoyTag in the app on the Mac and Windows.
- A graphics card on Linux.
- The fixed download messages on the Mac.
- Importing on Windows a library exported on the Mac.

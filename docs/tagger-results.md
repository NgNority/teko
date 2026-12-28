# Tagger results

Measured on 28 December 2026 for [issue 65](https://github.com/NgNority/booru-manager-v2/issues/65),
with [`examples/try-tagger.rs`](../examples/try-tagger.rs).

Both computers are measured: the Mac first, then the Windows PC the same day.

## Answer

| Choice | Result |
| --- | --- |
| Anime | Offer PixAI v1.0 and the WD EVA02 canary. **Start with the canary.** |
| General | Offer RAM++ and JoyTag. **Start with RAM++.** |
| Running | **WebGPU** on the Mac, **DirectML** on Windows, and the processor alone where there is no graphics card. |

- **Anime.** The issue said to start with PixAI v1.0 unless it takes over 2.9 s a
  picture on the Mac, which is more than 8 hours for 10,000 pictures. It takes
  3.25 to 3.33 s in three runs, or 9 hours. The canary takes 0.63 s, or
  1 hour 45 minutes. PixAI knows more (artist styles, series, 30,877 tags
  against 16,473), so it stays in the drop-down as the most accurate one. The
  rule is about the Mac: on the Windows PC PixAI takes only 0.22 s. So the app
  starts with PixAI on a computer with its own graphics card of 6 GB or more,
  and with the canary elsewhere. Only those two computers have been timed.
- **General.** For photos RAM++ is more specific (`tabby`, `pagoda`, `espresso`,
  `dahlia`), where JoyTag gives broader booru tags and called a flower `food`.
  JoyTag is still worth having: booru tags, the smallest download and the
  fastest.
- **Running, Mac.** CoreML failed for JoyTag and PixAI, and took 7 to 11 minutes
  to load the others. Where it worked it was slower, except the canary on the
  graphics card alone: 0.33 s against 0.63 s, which is 1.9 times as fast and
  short of the "twice as fast" the issue asked for.
- **Running, Windows.** The issue preferred WebGPU on all three systems. On
  Windows the ready-made WebGPU build does not link: it needs Microsoft's build
  tools 14.50 or newer, and the PC has 14.44. So the two were never compared.
  DirectML runs all four taggers without trouble, and the app uses it since
  [#92](https://github.com/NgNority/booru-manager-v2/pull/92).
- **Linux** has not been timed. It uses WebGPU.

## Test machines

Both used release builds and `ort` 2.0.0-rc.15 (ONNX Runtime 1.31).

**Mac**

- MacBook Pro, Apple M1 Pro, 16 GB, macOS 27.3.1, built-in 120 Hz screen,
  unlocked and on. Rust 1.101.0.
- The grid was the app as of commit `a2124bb`.
- The Mac was busy with other work: the load average ran from 4 to over 200 on 8
  cores, so read the timings as rough.
- 13 pictures: 6 personal ones and 7 freely licensed photos (from scikit-image
  and scikit-learn).

**Windows**

- Ryzen 7 5700X3D, RTX 4070 (driver 621.47), 32 GB, Windows 11, 3440x1440
  screen at 165 Hz. MSVC 14.44.
- The grid was the app as of pull request #92.
- The 7 free photos only. The PC is in everyday use; processor runs that
  overlapped a build were repeated.

All pictures were small, so larger files will take longer to decode.

## Speed and memory

### Mac

Seconds are for one picture, after the first. "Load" is the time to open the
model, "first" the first picture (which also sets up the graphics card), and
"prepare" reading and resizing a picture. Memory is the whole process at its
peak; on Apple silicon it includes the graphics memory.

| Tagger | File | Way | Load | First | Median | p95 | Prepare | Peak memory |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| JoyTag | fp32 | WebGPU | 1.2 | 0.54 | 0.20 | 0.23 | 0.004 | 712 MB |
| JoyTag | fp32 | processor | 0.4 | 0.67 | 0.61 | 0.86 | 0.005 | 551 MB |
| RAM++ | fp32 | WebGPU | 2.2 | 1.2 | 0.62 | 0.72 | 0.004 | 3,080 MB |
| RAM++ | fp32 | CoreML | 491 | 9.6 | 1.68 | 2.57 | 0.007 | 2,906 MB |
| RAM++ | fp32 | processor | 4.8 | 4.0 | 1.51 | 2.55 | 0.004 | 2,670 MB |
| RAM++ | int8 | WebGPU | 0.8 | 1.6 | 0.95 | 1.12 | 0.003 | 2,110 MB |
| RAM++ | int8 | processor | 0.7 | 0.64 | 0.64 | 1.33 | 0.005 | 1,622 MB |
| Canary | fp16 | WebGPU | 1.1 | 1.0 | 0.63 | 0.78 | 0.005 | 897 MB |
| Canary | fp16 | CoreML | 672 | 3.1 | 2.72 | 3.91 | 0.007 | 3,918 MB |
| Canary | fp16 | CoreML, graphics only | 414 | 4.8 | 0.33 | 0.54 | 0.005 | 2,158 MB |
| Canary | fp32 | processor | 1.1 | 3.1 | 4.33 | 7.22 | 0.005 | 1,677 MB |
| PixAI | fp16 | WebGPU | 1.6 | 4.0 | 3.25 | 3.45 | 0.013 | 3,842 MB |
| PixAI | fp16_mha | WebGPU | 3.0 | 3.9 | 3.37 | 3.54 | 0.012 | 2,029 MB |
| PixAI | fp32 | processor | 8.0 | 25 | 25 | 37 | 0.013 | 10,027 MB |

A second session compared two PixAI files and timed two more on the processor:

| Tagger | File | Way | Median | p95 | Peak memory |
| --- | --- | --- | --- | --- | --- |
| PixAI | fp16, 2 runs | WebGPU | 3.27, 3.33 | 3.58, 3.41 | 3.8 GB |
| PixAI | fp16_mha, 2 runs | WebGPU | 3.43, 3.45 | 3.55, 3.48 | 2.0 GB |
| PixAI | fp16_mha | processor | 17.7 | | 3.1 GB |
| Canary | fp16 | processor | 2.68 | | 2.0 GB |

- Both PixAI rows on the processor are from 3 pictures, so treat them as rough.
- JoyTag on CoreML stops with a shape error inside Apple's model compiler.
  PixAI on CoreML stops with "Failed to build the model execution plan",
  error -14.
- RAM++ on CoreML with the graphics card alone was stopped to protect the disk:
  its compiled files had reached 5.7 GB.
- On WebGPU, at most 1.5% of the time went to steps that ran on the processor,
  all of them small bookkeeping.

#### Without a graphics card

The processor alone takes 0.6 s (JoyTag), 1.5 s (RAM++) and 2.7 s (canary) a
picture on the Mac. PixAI takes 18 s, which is two days for 10,000 pictures.
It needs the `fp16_mha` file there: it peaks at 3 GB, where the fp32 file (and
on Linux the plain fp16 one) takes 10 GB.

### Windows

Columns as above. "Graphics memory" is how much the card's memory in use rose
while the tagger ran, which the process figure does not include.

| Tagger | File | Way | Load | First | Median | p95 | Process peak | Graphics memory |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| JoyTag | fp32 | DirectML | 1.07 | 1.34 | 0.025 | 0.028 | 490 MB | 583 MB |
| RAM++ | fp32 | DirectML | 4.55 | 0.07 | 0.037 | 0.039 | 2,602 MB | 2,857 MB |
| RAM++ | int8 | DirectML | 2.92 | 0.08 | 0.050 | 0.053 | 1,653 MB | 1,966 MB |
| Canary | fp16 | DirectML | 1.90 | 0.07 | 0.055 | 0.058 | 1,003 MB | 814 MB |
| PixAI | fp16 | DirectML | 3.11 | 1.23 | 0.263 | 0.278 | 1,177 MB | 3,667 MB |
| PixAI | fp16_mha | DirectML | 3.10 | 0.89 | 0.222 | 0.227 | 1,171 MB | 2,625 MB |
| PixAI | fp32 | DirectML | 4.61 | 1.29 | 0.710 | 0.725 | 2,229 MB | 7,262 MB |
| JoyTag | fp32 | processor | 0.57 | 0.47 | 0.46 | 0.48 | 577 MB | |
| RAM++ | fp32 | processor | 3.59 | 0.98 | 0.93 | 0.94 | 2,695 MB | |
| RAM++ | int8 | processor | 1.60 | 0.57 | 0.57 | 0.58 | 1,723 MB | |
| Canary | fp16 | processor | 1.97 | 2.31 | 2.26 | 2.28 | 2,050 MB | |
| Canary | fp32 | processor | 1.78 | 2.19 | 2.08 | 2.20 | 1,703 MB | |
| PixAI | fp16_mha | processor | 5.92 | 14.1 | 14.1 | 14.1 | 3,103 MB | |
| PixAI | fp32 | processor | 3.76 | 13.5 | 12.2 | 14.6 | 10,034 MB | |

- On the graphics card, 10,000 pictures take about 10 minutes with the canary
  and 40 with PixAI.
- All three PixAI files load on DirectML, though one community page says some do
  not.
- On DirectML, part of the model step time ran on the processor, in many small
  bookkeeping steps: none for the canary and RAM++, 7% for JoyTag, 13 to 15% for
  PixAI.
- No crash, hang or driver reset: 5 minutes of the canary (5,102 pictures),
  5 minutes of PixAI `fp16` (1,126) and 10 quick starts.
- The `DirectML.dll` in use was the one the build puts beside the program
  (1.15.4), not the one in Windows.

## Beside the grid

### Mac

The grid's own `--bench` with 1,500 pictures and 100 GIFs, while a tagger ran in
a second process. Frame times are in milliseconds, and memory is the app's
alone. The target is 95% of frames within 16.7 ms.

| Tagging at the same time | Average fps | p95 | p99 | Worst | Memory |
| --- | --- | --- | --- | --- | --- |
| Nothing (4 runs) | 117.6 to 119.0 | 9.5 to 10.2 | 11.9 to 16.3 | 23 to 102 | 368 to 376 MB |
| Canary, WebGPU | 115.8 | 10.0 | 16.7 | 46 | 373 MB |
| Canary, WebGPU, 100 ms between pictures | 117.3 | 10.5 | 16.2 | 35 | 371 MB |
| Canary, WebGPU, 500 ms between pictures | 118.9 | 9.0 | 10.7 | 41 | 376 MB |
| Canary, CoreML graphics only | 113.8 | 11.6 | 17.3 | 95 | 368 MB |
| PixAI fp16, WebGPU | 114.2 | 11.4 | 16.7 | 49 | 381 MB |
| PixAI fp16, WebGPU, 100 ms between pictures | 112.8 | 15.5 | 17.3 | 51 | 361 MB |
| PixAI fp16, WebGPU, 500 ms between pictures | 115.1 | 10.0 | 16.8 | 60 | 377 MB |

**Tagging on WebGPU costs about 3 to 5 frames a second, and the grid stays
within the target.** At most 0.3% of GIF frames were late (up to 9% with
CoreML). The app needs no pause between pictures and no shorter pieces of work.
Each pause was run once, so small differences may be noise.

The second session, with the Mac quieter (load 3 to 12), showed that **the
`fp16_mha` file makes the grid less smooth**:

| Tagging at the same time | Runs | Average fps | p95 | p99 | Worst |
| --- | --- | --- | --- | --- | --- |
| Nothing | 3 | 119.7 | 8.9 to 9.7 | 9.7 to 10.4 | 17 to 23 |
| PixAI fp16, WebGPU | 2 | 116.2 to 116.4 | 9.4 to 9.5 | 16.7 to 16.8 | 26 to 34 |
| PixAI fp16_mha, WebGPU | 3 | 107.1 to 108.2 | 16.7 to 16.8 | 18.5 to 20.8 | 61 to 101 |

With `fp16_mha` about one frame in ten was late, against three in a hundred
with `fp16`, and its p95 sits on the target itself. So the app should use
`fp16` on a graphics card despite the extra memory.

### Windows

The same `--bench` with 10,000 pictures and 100 GIFs, with the tagger on
DirectML.

| Tagging at the same time | Runs | Average fps | p95 | p99 | Worst | Late GIF frames |
| --- | --- | --- | --- | --- | --- | --- |
| Nothing | 5 | 164.9 | 6.2 | 6.3 to 6.5 | 6.6 to 14.9 | 0% |
| Canary | 4 | 164.9 | 6.4 | 6.5 | 6.9 to 7.4 | 0% |
| Canary, one bad run | 1 | 85.1 | 31.7 | 50.4 | 57.7 | up to 6.1% |
| PixAI fp16 | 2 | 164.9 | 6.4 | 6.5 | 6.9 to 7.2 | 0% |
| PixAI fp16_mha | 2 | 164.9 | 6.4 | 6.5 | 6.9 to 7.3 | 0% |

**Tagging costs the grid nothing that shows:** it stays at the screen's 165 Hz.
The one bad run did not happen again in four more. The test window was mostly
not in front during it, so something else on the PC may have caused it, but that
is not known. No run used a pause between pictures, and how fast tagging went
during these runs was not measured. The app used about 260 MB.

## Tags

- All four give sensible tags for photos, and the anime taggers for
  illustrations. Every personal picture got tags, different from one picture to
  the next.
- WebGPU and the processor agree: JoyTag and RAM++ differ in no tag on the 7
  photos. The half-size files differ from the full ones in a few tags near a
  threshold (canary 2 of 104, PixAI 6 of 86 on WebGPU against fp32 on the
  processor). PixAI's two half-size files differ in 2 of 188 on WebGPU.
- RAM++ int8 differs from fp32 in 7 of 77 tags on the Mac.
- On Windows, DirectML agrees with the processor: JoyTag differs in 0 of 88
  tags, RAM++ fp32 in 0 of 75 and int8 in 4 of 74, canary fp16 (against fp32)
  in 1 of 103, and either half-size PixAI file (against fp32) in 3 of 174. The
  two half-size PixAI files differ in none.

## The taggers

All four are Apache 2.0 and download without signing in, from
`https://huggingface.co/<repository>/resolve/<version>/<file>`.

For all of them: turn the picture the way its EXIF data says, put see-through
parts over white, and give 8-bit colours as `(value / 255 - mean) / std` in
planes (`[1, 3, side, side]`, 32-bit floats).

### PixAI v1.0 (anime, most accurate)

- Repository `Mexes/pixai-tagger-v1.0-onnx-fp32-fp16-int8`, version
  `3b3ba424e3eff2ef07eb30ea145db22e594cea21`

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `model_fp16.onnx` | 992,916,002 | `cd668e6760bb58ec400ce1b0286e5c9133f83b543caac6a378406b7d56f8c303` |
| `model_fp16_mha.onnx` | 992,412,978 | `fa21cf32be78bc5f6dd3f40f4e78caff59c44a14cef74793950f6fd893d6d766` |
| `selected_tags.csv` | 804,671 | `a9455cbf0a910d4a3890739f2f70bd986278f4594285ef1049121a03896e2a6d` |

- **Which file**
  - Mac, graphics card: `model_fp16.onnx`. The other halves the memory but makes
    the grid stutter.
  - Windows, graphics card: `model_fp16_mha.onnx`. It is 15% faster, takes
    1 GB less graphics memory, gives the same tags and leaves the grid as
    smooth. The app downloads it since
    [#96](https://github.com/NgNority/booru-manager-v2/issues/96); a
    `model_fp16.onnx` downloaded before stays in use until the tagger is removed
    and downloaded again.
  - Linux, graphics card: `model_fp16.onnx`, not having been timed.
  - No graphics card: `model_fp16_mha.onnx`, on every system.
- **Picture:** longer side to 1008 (bilinear, smoothed), centred on black.
  Red, green, blue. Mean and std 0.5.
- **Model:** input `input`, output `prediction`, which is already a score from
  0 to 1.
- **Thresholds:** general 0.17, style 0.15, copyright 0.24, character 0.27, meta
  0.17, rating 0.41 (the maker's). Take the surest rating.

### WD EVA02 2026 canary (anime, faster)

- Repository `craftingmod/wd-eva02-tagger-2026-canary-onnx`, version
  `adba8a81c1f24427148be7223b86429953baa03b` (the issue's address, which ends
  `-fp16`, now redirects here)

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `wd_fp16_b1.onnx` | 654,619,683 | `d6f3b1d2bb55dc9f03764d60d7ebb23129d20f1960ac403e68bbec27ca762341` |
| `selected_tags.csv` | 467,782 | `3f78c28ee0d50779edb320733f76aeaf4184694cbd09c631deef6889865f9178` |

- **Picture:** longer side to 448 (bicubic), centred on white. Mean and std 0.5.
- **Colour order is blue, green, red.** The repository's page says red first,
  and that is wrong: fed that way, an orange flower is tagged `blue_flower` and
  a red square `blue_theme`.
- **Model:** input `input`, output `output`, which needs a sigmoid. A second
  output, `embedding`, is not used.
- **Thresholds:** 0.6094 for every tag, the maker's one figure. Take the surest
  rating.

### RAM++ (general)

- Repository `imagent/ram-plus-onnx`, version
  `ceffc7a263e5d9cb24cec8216541c7b3c2221162`

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `ram_plus.onnx` | 1,859,243,322 | `4197a2cd19b6623e1286e9feda991e793fed7749ed9cee9793b174fee0eb844f` |
| `ram_tag_list.txt` | 41,904 | `5d96d2f7225527480ad773aaac76b6e5c08a18adf6eae9ca7d2ab923d5e7bd8b` |
| `ram_tag_list_threshold.txt` | 22,016 | `b6f81d0de1bc7f9c251af512c413eae976c77dbfbadf700d4e3d90510f4c6447` |

- **Picture:** stretched to 384 by 384 (bilinear), not padded. Red, green,
  blue. Mean 0.485, 0.456, 0.406 and std 0.229, 0.224, 0.225.
- **Model:** input `input`, output `output`, which needs a sigmoid.
- **Thresholds:** one for each tag, on the same line of the threshold file. Ten
  tags have 1.0, which turns them off.
- The full file is chosen over `ram_plus_int8.onnx` (0.9 GB) because it is
  faster on the graphics card. The int8 one is better on the processor alone
  (0.64 s against 1.5 s).

### JoyTag (general)

- Repository `imagent/joytag-onnx`, version
  `81ab41f7b064cbb222016b1622cacb7a93819400`

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `model.onnx` | 366,116,154 | `f85b7130e6e549b5b0822537007b7482e8c4c8e754c8d9a5bee08e27050e1097` |
| `top_tags.txt` | 76,752 | `32b1963a234af848643b2bbf47d8eff1f1c7889406810c57b980f41b2b9e01d0` |

- **Picture:** centred on a white square, then 448 (bicubic). Red, green, blue.
  Mean 0.48145466, 0.4578275, 0.40821073 and std 0.26862954, 0.26130258,
  0.27577711.
- **Model:** input `input`, output `output`, which needs a sigmoid.
- **Threshold:** 0.4.

## What running them takes

- **Ask for the processor by name.** `ort` lets ONNX Runtime choose where to run
  unless told otherwise, and on a Mac it then chooses CoreML. Adding the
  processor's provider does not stop it;
  `with_auto_device(AutoDevicePolicy::PreferCPU)` does.
- **Ship the graphics library** with the app, where the app will find it:
  `libwebgpu_dawn` for WebGPU, `DirectML.dll` on Windows.
- **DirectML** wants ONNX Runtime's memory pattern off.
- **Turn telemetry off** (`ort::init().with_telemetry(false)`). It is on unless
  asked.
- Keep to one session on the graphics card at a time, as the issue warns. Not
  tried here.
- There is no ready-made ONNX Runtime for Intel Macs.
- Do not use CoreML as it stands: it compiles the model on every load and leaves
  gigabytes behind if it crashes. Caching its files was not tried.

## Repeating it

```sh
cargo run --release --features try-tagger,webgpu --example try-tagger -- \
    canary canary/wd_fp16_b1.onnx <folder of pictures> --on webgpu --rounds 3
```

On Windows use `directml` in place of `webgpu`, both in `--features` and after
`--on`. The model's list of tags goes in the same folder as the model. Run it
with no arguments for the other options. Add `coreml` to `--features` to try
that.

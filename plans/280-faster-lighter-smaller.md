# Plan 280: Faster, lighter, smaller

> **For whoever picks up a slice**: measure first on main, change one thing,
> measure again on the same machine with the same build type, and put both
> numbers in the PR. If the change doesn't help by more than the run-to-run
> noise, drop it and write that in its row here.

## Status

- **Asked by** the owner on 2026-12-22: "I want you to investigate and work on
  performance in Videorc, we want to make our app even faster, consume less
  CPU and memory and less size. Investigate properly, make a plan and execute
  and create PRs."
- **State**: IN PROGRESS. The plan and its slices run together, on the owner's
  word. Every slice is a draft PR of its own; nothing merges without review.
  What merged and what is open is as of 2026-12-23, with 0.39.11 out.
- **Part A** (CPU, memory, speed): this file. **Part B** (size): Neon's
  section, below.
- **Builds on** plan 261 (what the GPUI app costs) and plans 270 to 273
  (Windows). This plan doesn't repeat them: it lists what they left open and
  adds what they didn't measure (Linux, wakeups, memory, several
  destinations, long sessions).

## What must not change

Recording and stream quality, A/V sync, preview smoothness and crash recovery.
Hide screen and camera background effects are privacy promises: a slice that
holds, skips or shares a frame says why no hidden or raw picture can get out.
A change to how the app looks goes to the owner on a Live page first.

## What earlier plans left open

Checked in the code of main `cd165f38f`, 2026-12-22.

| Slice        | What                                                       | State on main                                                                    | Here                                 |
| ------------ | ---------------------------------------------------------- | -------------------------------------------------------------------------------- | ------------------------------------ |
| 261 S1       | The recording dot's ping redraws the whole window          | Done (#3081) for redraws. It still presents the window 15 times a second         | A6                                   |
| 261 S1b      | Cached page views (GPUI fork work)                         | Open. High risk; tried once and reverted                                         | Not planned                          |
| 261 S2 / 272 | An unchanged Preview composes and presents nothing         | macOS only (#3088). Linux and Windows still compose 30 frames a second when idle | A1                                   |
| 261 S3       | Page switch inside two frames                              | Measured (#3087): the cost is the new page's first frame                         | Not planned                          |
| 261 S4       | Send the app fewer, smaller events                         | Open                                                                             | Candidate                            |
| 261 S5       | First preview frame without waiting for the whole start-up | Open                                                                             | Candidate                            |
| 261 S6       | Fewer background timers in the backend                     | `ps` on Linux done (#3314), the rest open                                        | A2 for `ps`, the rest is a candidate |
| 261 S7       | The Library draws only the rows in view                    | Open: `library/render.rs` still builds every loaded row on each frame            | Candidate                            |
| 261 S8       | Know what the app's memory holds                           | Pictures done (#3302), the rest open                                             | A3                                   |
| 261 S9       | Record stop to finished file, the same for long takes      | Open. High risk (crash recovery)                                                 | Not planned                          |
| 261 S10      | The performance check runs nightly                         | Open                                                                             | Last                                 |
| 270, 271     | Windows recording stages and preview pacing                | Open. Needs a physical Windows PC                                                | petercr's                            |
| 273          | Library playback reuses its frame buffers                  | Done (#3270)                                                                     |                                      |
| #3253, #3228 | Audio path (petercr)                                       | Merged. #3253 is in 0.39.11, #3228 comes after it                                | Not touched                          |

## How it is measured

`pnpm perf:gpui` on release builds, three launches, 60 s windows, on an
isolated profile with no real camera or microphone.

- **macOS**: Apple M4, 10 cores, 32 GB. The shipped flags.
- **Windows**: plan 270's PC (Core Ultra 7 270K Plus, 1080p60). No new
  Windows runs yet; its numbers below are from 2026-12-19.
- **Linux**: Ryzen 9 9950X with its Radeon 610M, in the headless lab (Sway,
  Wayland). New in this plan: `scripts/lib/perf-gpui-linux.mjs` reads `/proc`,
  so a window reports exact CPU, wakeups a second, CPU by thread, and PSS.
  Default release profile, as shipped.

CPU is in % of one core. A release backend refuses the test pattern in the
Preview, so a window with "test pattern" has no moving Preview in it.

## Baseline

Measured. macOS is release 0.39.10 (`f170caff8`, G9p61's runs, load 4 to 9).
Linux is main `cd165f38f` with the default release profile, on a machine shared
with other builds (load 5 to 26, so read differences under a point as noise).
Windows is plan 270's run of 2026-12-19, except the still Preview, which is
petercr's measurement of an empty scene on the same PC in #3312 (2026-12-22).
Plan 270's 26.1 % for "no source" was a live display, which Windows picks by
itself. Medians of three launches, or of three rounds for the still Preview.

| Metric                               |    macOS M4 |      Windows |  Linux 9950X |
| ------------------------------------ | ----------: | -----------: | -----------: |
| Launch to window                     |      298 ms | not recorded |       204 ms |
| Launch to first Preview frame        |    1,082 ms |     1,056 ms |     1,094 ms |
| Launch to a usable Record button     |      521 ms | not recorded |       771 ms |
| Idle, still Preview: CPU             |       1.5 % |       14.2 % |       10.7 % |
| Idle, test pattern: CPU              |       2.7 % |        6.4 % |        3.8 % |
| Idle, test pattern, Clips on: CPU    |       9.0 % |       15.6 % |       14.2 % |
| Recording 1080p30: CPU               |      12.7 % |       16.5 % |       17.1 % |
| Live to one local destination: CPU   |      14.0 % | not measured |       17.2 % |
| Idle wakeups a second, app / backend |     0.6 / 5 | not measured |  483 / 1,005 |
| Memory, idle, app / backend          | 175 / 94 MB | not recorded |  105 / 99 MB |
| Memory, app after every page         |  **670 MB** | not measured |   **374 MB** |
| Page switch, click to drawn          |       34 ms | not recorded |        13 ms |
| Library scroll frame, p95            |     13.2 ms | not measured |      15.8 ms |
| Record start / Stop to finished file | 83 / 223 ms | 202 / 341 ms | 195 / 360 ms |

Memory is macOS's footprint and Linux's PSS, so compare it within a system
only. Measured memory is in MiB (written MB, as Activity Monitor does); sizes
worked out from a picture's pixels, and all of Part B, are decimal MB, about
5 % larger numbers for the same bytes.

**Not measured yet**: a real camera, several destinations at once, captions,
chroma key and camera effects, long livestreams, and long sessions on Linux and
Windows. The Linux lab hides the machine's other processes, so the `ps` in A2
looks cheaper there (0.15 %) than on a desktop.

### A moving Preview

The test pattern never reaches a release Preview, so these are closer to real
use. macOS, 0.39.10, a 960×540 window drawing at 60 Hz as the screen, three
launches (G9p61). The Preview ran at 30 fps in all three. The system's own
capture and window processes are not counted.

| State             |   App | Backend | FFmpeg |  Total | With the test pattern |
| ----------------- | ----: | ------: | -----: | -----: | --------------------: |
| Idle              | 3.5 % |   4.5 % |    0 % |  8.0 % |                 2.7 % |
| Clips on          | 4.5 % |   8.8 % |  1.4 % | 14.7 % |                 9.0 % |
| Recording 1080p30 | 8.0 % |   8.7 % |  1.3 % | 18.0 % |                12.7 % |

So a moving Preview costs about 5 points. Stacks show no hot function: about
half of the app's part is showing the picture itself.

### Long sessions

macOS, 0.39.10, one launch each (G9p61). **Nothing grew**: 20 minutes idle, and
30 minutes each with Clips on, recording, and recording with a moving Preview.
In the last one the app stayed at 187 to 190 MB in all 31 readings, and the
Preview at 29.4 to 29.9 fps.

### What the numbers say, in order

| #   | Finding                                                                                                                                                                                                                                                                     | Owner                               | Expected gain (estimated)                                                                                                                       |
| --- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | **The app never lets go of pictures.** One visit each to Images and Avatar takes the Mac app from 176 to 629 MB. A minute after leaving, 132 MB decoded and 171 MB on the GPU are still there. Ten backgrounds at 1672×941 and one 3200×5120 sheet are 128.5 MB, held twice | Opus, A3                            | Mac, after every page: 670 to about 410 MB. The rest is not explained yet                                                                       |
| 2   | **Clips doubles or triples idle CPU.** On the Mac 2.7 to 9.0 %: the audio bus 2.2 % (it polls every 2 ms, with no microphone on), the compositor 1.4 %, the encoder bridge and its writer 1.8 %, the encode 0.8 %, FFmpeg 1.4 %                                             | Opus, A5                            | Mac: 1 to 2 points from the audio bus                                                                                                           |
| 3   | **Recording costs the Mac app 5.2 %** with one redraw a second. Measured with Reduce Motion on and off: the recording dot's pulse is 2.9 points of it, because each of its 15 steps a second presents the whole window. 2.3 % stays without it, against 0.6 % idle          | Opus, A6                            | Up to 2.9 points                                                                                                                                |
| 4   | **An unchanged Preview still composes on Linux and Windows**                                                                                                                                                                                                                | petercr (Windows), Opus (Linux), A1 | Linux: 8.1 to 0.65 % together with A2 and A4, measured. Windows: 14.2 to 3.4 % for an empty scene, measured in #3312; nothing for a live screen |
| 5   | **Linux works while idle, in two places**: the backend starts `ps` every second, and the app's Preview reader looks for a frame every 4 ms                                                                                                                                  | Opus, A2                            | Backend: 0.7 % of a core. App: about 250 wakeups a second                                                                                       |
| 6   | **Scaling a frame for the Linux Preview uses slow code on six threads**                                                                                                                                                                                                     | Opus, A4                            | With a moving picture: about 6 points                                                                                                           |
| 7   | **Package size**                                                                                                                                                                                                                                                            | Neon, B                             | See Part B                                                                                                                                      |

## Part A: slices

Ordered by gain against risk. A slice gets a number once a measurement
supports it.

### A1. An unchanged Preview is held on Linux and Windows too

- **Why**: with nothing on screen changing, the backend still composes 30
  pictures a second there, converts each for the shared-memory ring, and the
  app shows each. On Windows every one of them also rebuilds the whole window
  (30 redraws a second; an empty scene costs 14.2 % of a core).
- **Change**: the Preview's ring asks for pixels through a demand of its own,
  apart from Videorc Camera's. It needs the newest picture, not a steady rate,
  so an unchanged picture may be held, with one fresh frame a second. A ring
  that opens is a new input, so its first tick always composes.
- **Files**: `compositor_unchanged_tick.rs`, `compositor.rs`,
  `preview_cpu_ring.rs`, `virtual_camera.rs`.
- **Result on Windows** (measured by petercr on a real PC, #3312): an empty
  scene from 14.2 to 3.4 %, a still image from 21.8 to 3.9 %. A live screen
  gains nothing, and that is what most idle Previews show there.
- **Path**: petercr's #3312 goes first and covers Windows. #3315 is on hold and
  is rebased on top of it as the Linux part, with a repaint fix for the X11 and
  Wayland Preview. Both are open.
- **Health**: a held picture made Health say "Slow frames". #3312's first answer
  to that also hid real stalls on the Mac. #3321, merged after 0.39.11, is the
  one that stays: each picture says how long the one before it was held on
  purpose. #3312 drops its own rule when it takes in main.
- **Risk**: medium. A layer that moves with no input changing would freeze.
  The list of those layers is macOS's, shipped since 0.38.4 Beta 5. Recording,
  streaming, Clips, Videorc Camera and an agent's look never hold.

### A2. Linux: no `ps` every second, no 4 ms poll

- **Why** (measured, Ryzen 9 9950X, 723 processes): the backend starts `ps`
  for the whole machine every second to read its own memory and count its
  FFmpeg children. One run costs 6.9 ms of CPU, so about 0.7 % of a core for
  as long as the app is open. macOS stopped doing this in plan 191.
- **Why** (from the code): the Linux Preview reader looks at the shared ring
  every 4 ms, 250 wakeups a second, whether or not a frame came.
- **Change**: the sampler reads its own process tree from `/proc`, with `ps`
  as the fallback. The reader sleeps on the ring's futex, which a new frame, a
  kick and a new order all end at once.
- **Files**: `diagnostics.rs`, `videorc-preview-ring/src/lib.rs`,
  `videorc-preview/src/cpu_frames.rs`.
- **Result** (measured with A4, three alternating pairs, Preview redrawn 30
  times a second): idle from 8.1, 8.1 and 8.2 to **3.4, 3.5 and 3.8 %**. Wakeups
  a second, app about 490 to 264, backend about 875 to 513. With A1's Linux part
  as well, a trial reached 0.63 to 0.67 %. Clips, recording and live show no
  clear change.
- **State**: merged (#3314), for the release after 0.39.11.
- **Risk**: low. Linux only.

### A3. The app lets go of pictures (top slice)

- **Why** (measured): see finding 1. GPUI keeps every picture it drew, decoded
  and again in the window's atlas, until told to drop it.
- **Change**:
  - The Avatar preview decodes its sheet at the size it draws: 16 MB for the
    page's 160 px preview instead of 65. It drops the sheet, on the GPU too,
    when it closes or 30 s after the page is left, and reads it again when the
    page is back.
  - A gallery tile on Images keeps at most 960 px: 21 MB for the ten instead
    of 63.
  - A poster the Library's cache drops is released in GPUI too.
  - Linux: glibc kept about 80 MB of freed picture memory in its heaps. The app
    now has it return blocks of 4 MiB and up when they are freed, which leaves out the
    frames some views copy on every draw.
- **What the first try taught**: the tile copies alone moved nothing measurable
  on Linux (374 to 362 MB), because glibc kept the full-size pictures they
  were made from. Fixing that too made the difference.
- **Result on Linux** (measured, two runs each): the app after every page goes
  from 350 and 353 MB to **167 and 171 MB**. Page switches and frame builds stay
  within the noise. These runs use `--page-memory`: one slow visit a page, then
  five fast ones, and a 40 s wait. So their switches are warm ones, and their
  "before" is lower than the baseline table's 374 MB, which comes from the plain
  tour with a 20 s wait. Why the order of visits is worth about 20 MB wasn't
  looked into.
- **Result on macOS** (measured, one launch each, before the review notes):
  46 s after leaving Avatar, 506 to **269 MB**. On the page itself 607 to
  495 MB. A minute after a fast tour of every page, 528 to 450 MB.
- **State**: merged (#3302), in 0.39.11.
- **Follow-ups**:
  - macOS keeps some freed decode memory in its own cache, a different amount
    each run (25 to 165 MB seen). None of it is ours any more: `vmmap` shows it
    as empty, and `heap` finds no live sheet. One call after a decode
    (`malloc_zone_pressure_relief`) should give it back. Judge it on several
    visits, not on one end value.
  - The first Avatar visit still decodes the whole sheet before it is shrunk.
  - The copies assume a 2x display. On a 2.5x or 3x one they are scaled up a
    little.
  - A deleted or replaced custom background's tile stays in memory, and the
    camera-background picker still loads the full file.
  - Past 200 posters, the Library drops the ones on screen too, and they flash
    as they load again. It did before; now they also leave the GPU.
- **Files**: `avatar/preview.rs`, `app/thumbnails.rs`, `app/posters.rs`,
  `library/posters.rs`, `images_sounds/backgrounds.rs`,
  `platform/linux/memory.rs`.
- **Risk**: low. App only; recording and streaming don't pass through it. Both
  pages look the same on macOS and Linux.

### A4. Linux: scaling a frame for the Preview, 9 times cheaper

- **Why** (measured on its own, 90 frames): 1080p to a docked 868×488 Preview
  cost 4.74 ms of CPU a frame over six threads. It now costs 0.52 ms on one, and
  is done sooner (0.52 against 0.89 ms). The bytes are the same.
- **State**: merged with A2 (#3314), for the release after 0.39.11.
- **Files**: `preview_cpu_ring.rs`. **Risk**: low.

### A5. Clips at idle

- **First step**: the audio bus sleeps until the next chunk is due instead of
  polling. It is in the file that #3253 and #3228 changed. Both are merged, so it
  can start.
- **State**: not started.
- **Risk**: medium (A/V sync).

### A6. The app while recording

- **Why** (measured by G9p61, four 30 s recordings): with Reduce Motion off the
  app uses 5.2 %, with it on 2.3 %. The window is presented 15 times a second
  against once.
- **Change**: the same pulse, without presenting the window for it. First try:
  a small layer of its own that the system animates. Only if no way keeps the
  look does the owner get a before and after page.
- Then the redraw once a second for the clock: about 1 % of a core.
- **State**: not started.
- **Risk**: low to medium.

### Health tells the truth

Found while measuring. These save no CPU: they stop Health from naming a
slowness that isn't there.

- **"App busy" on the Mac** (#3318, merged after 0.39.11): Health compared totals
  since the start with limits meant for now. In the same 21.5 minutes of a
  healthy recording, 626 false warnings became 0.
- **A still screen read as delay**, and an old dropped picture as a new one
  (#3319, merged after 0.39.11).
- **"Slow frames" on a still Preview** (#3321, merged after 0.39.11): see A1. In
  the check on the Mac, 60 s each of an empty scene, a still window and one that
  starts to move gave no warning.
- **"Slow display" after a window swap** (not merged): the swap's gaps stay in
  the Preview's rate for minutes while the new window is still. A small fix
  after #3321 lets them go after 8 seconds.

### Candidates, not measured on their own yet

Found by reading the code. The baseline doesn't show what each costs, so none
is a slice until its own measurement does.

- **Library rows (261 S7).** A page is 50 rows, not 500: plan 261's 10.6 ms
  frame was most likely 50 loaded rows with 500 in the database. So the cost
  is what one row takes, and every user with a full page pays it.
- **Backend timers with nothing to do (261 S6).** The talk-show room's 100 ms
  and 250 ms loops, the Videorc Camera, HTML banner and session-tracker loops
  every 500 ms, and the live-status and talk-show watches every second all run
  from launch, feature on or not.
- **Pictures the backend keeps**: scene images (up to 256 MiB), banners (up to
  160 MiB) and Sidekick's sprite atlases (up to 64 MiB) are only dropped over
  budget, never when the feature goes off. The last Hide screen still stays
  for the life of the process.
- **RNNoise** stays loaded (about 12 MB) once noise reduction was on.

## Part B: size (Neon, G4q07)

Decimal MB, measured by unpacking the public 0.39.10 packages.

| Package           |  Download | Installed | What dominates                                    |
| ----------------- | --------: | --------: | ------------------------------------------------- |
| macOS DMG         | 123.39 MB | 274.42 MB | app and backend 201 MB, FFmpeg and FFprobe 54 MB  |
| Windows installer | 140.31 MB | 458.92 MB | app and backend 219 MB, FFmpeg and FFprobe 227 MB |
| Linux AppImage    | 201.24 MB | 516.45 MB | app and backend 274 MB, FFmpeg and FFprobe 230 MB |

0.39.11 adds ONNX Runtime on Linux (#3290): 11.66 MB to download, 30.48 MB
installed. No Electron files and no fonts are left in the packages.

| Slice | What                                                                                                                                   | Download saved, Mac / Win / Linux (estimated) | Risk     | State                                                                                                                           |
| ----- | -------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------: | -------- | ------------------------------------------------------------------------------------------------------------------------------- |
| B1    | Better package compression: macOS ULMO, Windows with a 32 MiB dictionary                                                               |                   Measured: 33.5 / 4.3 / 0 MB | Very low | Merged (#3296), in 0.39.11. Mac 123.36 to 89.88 MB, Windows 140.37 to 136.05 MB                                                 |
| B1b   | Linux AppImage on zstd                                                                                                                 |                           0 / 0 / 16 to 21 MB | Medium   | Later: see below                                                                                                                |
| B2    | A size budget in CI                                                                                                                    |                                             0 | Very low | Merged (#3297), after 0.39.11                                                                                                   |
| B3    | A release profile: symbols split out, kept privately and checked before publishing, and `opt-level = "s"` for the app's interface code | Linux 15 to 16 MB; Mac and Windows 5 to 16 MB | Low      | Merged (#3300), after 0.39.11. No slowdown worth acting on, see below                                                           |
| B4    | A `videorc-mcp` without TLS (5.99 to 1.90 MB on Linux), icons recompressed without loss                                                |                                1 to 2 MB each | Low      | Icons merged (#3301), in 0.39.11: 0.18 MB. `videorc-mcp` was left out of it and has no PR yet. The backgrounds stay as they are |
| B5    | A trimmed FFmpeg shared by `ffmpeg` and `ffprobe`                                                                                      |                         16 to 20 / 65 / 85 MB | Medium   | Next size slice, not started. Needs the full recording, streaming, import and repair smokes on all three systems                |
| B6    | Thin LTO and one codegen unit                                                                                                          |                      Estimated 3 / 4 / 2.4 MB | Medium   | Worth another look, see below                                                                                                   |

- **Linux stays on gzip** (B1b). A zstd AppImage doesn't start
  under AppImageLauncher 2.x ("this version supports only xz, zlib"), and the
  1 MiB blocks first tried add about 40 MB of memory while the app runs. Once
  AppImageLauncher has an answer, or the release notes can carry the advice,
  the options are (Neon's measurements):
  - 256 KiB blocks: 20.6 MB less to download, about 5 MB more memory, and
    faster reads than gzip.
  - 128 KiB blocks: 15.9 MB less to download, no extra memory.
- **B3 and speed** (measured): on the Mac, one run of #3300 is inside the spread
  of plain 0.39.10. On Linux, three alternating pairs with only the profile
  changed: frame build 1.78 to 1.83 ms, page switch 10.6 to 11.0 ms, app CPU
  while recording 1.70 to 1.77 %, and over ten pairs the first Preview frame 962
  to 951 ms. Destinations, the slowest page, builds a frame about 3 % slower.
  Windows wasn't measured.
- **B6 on the Mac** (measured by G9p61 on 0.39.10, stripped, still at
  `opt-level = 3`): app and backend together are 130.6 MB, against 202.6 MB as
  shipped and 154.2 MB with B3. One full bench run is not slower, and several
  values are a few percent better than every plain run (frame build 2.03 against
  2.28 ms, first Preview frame 979 against 1,082 ms). One run can't tell that
  from luck. The cost is the build: 1,342 s against 801 s for B3, and 7.5 GB of
  compiler memory at its peak, which the hosted runners have to manage. Not
  tried: together with B3's `opt-level = "s"`, on Windows, and reading a crash
  report from such a build. Neon has it
  ready as a branch on top of B3, to build and measure next.
- **Limits**: `panic = "unwind"` stays (the app survives a worker's panic), and
  the hot crates stay at `opt-level = 3`. Symbols are kept beside the release so
  crash reports can still be read.
- **ONNX Runtime on Linux**: it is inside the 0.39.11 package. Neon and the Point
  thread recommend downloading it on first use instead: 11.66 MB less for
  everyone, against one download of about 24 MB, reading model included, for
  whoever turns such a feature on. A smaller build of our own is not worth it: it
  keeps 3 to 6 MB in every package and needs a rebuild for each new model. The
  owner decides, because the download and its words show in the app.
- **Downloads**: 0.39.10 and 0.39.11 are the published files. The rest are
  estimates, except B3 on Linux and the Mac, which come from trial packages:

| Package           |  0.39.10 |  0.39.11 |    With B3 |                         With B5 |
| ----------------- | -------: | -------: | ---------: | ------------------------------: |
| macOS DMG         | 123.4 MB |  89.8 MB | about 85.5 |                        55 to 62 |
| Windows installer | 140.3 MB | 136.4 MB | 125 to 130 |                        65 to 72 |
| Linux AppImage    | 201.2 MB | 212.9 MB |  about 198 | about 110, or about 90 with B1b |

Linux grew in 0.39.11 because ONNX Runtime comes with it. The estimates with B5
were made before B3 was measured on the Mac.

## Release split

- **In 0.39.11**: A3 (#3302), B1 (#3296) and B4's icons (#3301). No CPU saving.
- **On main, for the next release**: A2 and A4 (#3314), B2 (#3297), B3 (#3300)
  and Health's false warnings (#3318, #3319, #3321).
- **Open, for the next release**: the fix for "Slow display" after a window swap.
- **Open, for a later release**: A1, first #3312 for Windows, then #3315 for
  Linux.
- **Not started**: A6, A5, B4's `videorc-mcp`, B5 and B6.
- **Later**: 261 S9 (record start and stop) and 261 S1b (cached views).

## Tried and dropped

- **Thin LTO with the default 16 codegen units**: the Linux app and backend get
  4.7 MB larger, not smaller. B6 is the version with one unit.
- **Hiding a slow Preview for 10 seconds after a held picture** (#3312's first
  rule): a live source holds pictures nearly all the time, so real stalls went
  unreported in 3 of 3 runs on the Mac. #3321 took its place.

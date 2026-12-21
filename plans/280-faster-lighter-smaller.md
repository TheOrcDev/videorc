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

| Slice        | What                                                       | State on main                                                                    | Here              |
| ------------ | ---------------------------------------------------------- | -------------------------------------------------------------------------------- | ----------------- |
| 261 S1       | The recording dot's ping redraws the whole window          | Done (#3081). Live still redrew 3.8 times a second; the cause was never found    | A, to be measured |
| 261 S1b      | Cached page views (GPUI fork work)                         | Open. High risk; tried once and reverted                                         | Not planned       |
| 261 S2 / 272 | An unchanged Preview composes and presents nothing         | macOS only (#3088). Linux and Windows still compose 30 frames a second when idle | A1                |
| 261 S3       | Page switch inside two frames                              | Measured (#3087): the cost is the new page's first frame                         | Not planned       |
| 261 S4       | Send the app fewer, smaller events                         | Open                                                                             | A, to be measured |
| 261 S5       | First preview frame without waiting for the whole start-up | Open                                                                             | A, to be measured |
| 261 S6       | Fewer background timers in the backend                     | Open                                                                             | A, to be measured |
| 261 S7       | The Library draws only the rows in view                    | Open: `library/render.rs` still builds every loaded row on each frame            | A, to be measured |
| 261 S8       | Know what the app's memory holds                           | Open                                                                             | A, to be measured |
| 261 S9       | Record stop to finished file, the same for long takes      | Open. High risk (crash recovery)                                                 | Not planned       |
| 261 S10      | The performance check runs nightly                         | Open                                                                             | Last              |
| 270, 271     | Windows recording stages and preview pacing                | Open. Needs a physical Windows PC                                                | petercr's         |
| 273          | Library playback reuses its frame buffers                  | Done (#3270)                                                                     |                   |
| #3253, #3228 | Audio path (petercr)                                       | Open PRs                                                                         | Not touched       |

## How it is measured

`pnpm perf:gpui` on release builds, three launches, 60 s windows, on an
isolated profile with no real camera or microphone.

- **macOS**: Apple M4, 10 cores, 32 GB. The shipped flags.
- **Windows**: plan 270's PC (Core Ultra 7 270K Plus, 1080p60). No new
  Windows runs yet; its numbers below are from 2026-12-19.
- **Linux**: Ryzen 9 9950X with its Radeon 610M, in the headless lab (Sway,
  Wayland). New in this plan: `scripts/lib/perf-gpui-linux.mjs` reads `/proc`,
  so a window reports exact CPU, wakeups a second, CPU by thread, and PSS.
  Release code with line tables added for `perf`; the code is the same.

CPU is in % of one core. A release backend refuses the test pattern in the
Preview, so a window with "test pattern" has no moving Preview in it.

## Baseline

| Metric                          | macOS 0.39.10 | Windows (plan 270) | Linux main |
| ------------------------------- | ------------- | ------------------ | ---------- |
| Launch to first preview frame   | pending       | 1,056 ms           | pending    |
| Idle, no source                 | pending       | 26.1 %             | pending    |
| Idle, test pattern              | pending       | 6.4 %              | pending    |
| Idle, test pattern, Clips armed | pending       | 15.6 %             | pending    |
| Recording 1080p30               | pending       | 16.5 %             | pending    |
| Live to one local destination   | pending       | not measured       | pending    |
| Memory, idle (app / backend)    | pending       | not recorded       | pending    |

## Part A: slices

Ordered by gain against risk. A slice gets a number once a measurement
supports it.

### A1. An unchanged Preview is held on Linux and Windows too

- **Why**: with nothing on screen changing, the backend still composes 30
  pictures a second there, converts each for the shared-memory ring, and the
  app shows each. On Windows every one of them also rebuilds the whole window
  (plan 270: 30 redraws a second, 26.1 % of a core).
- **Change**: the Preview's ring asks for pixels through a demand of its own,
  apart from Videorc Camera's. It needs the newest picture, not a steady rate,
  so an unchanged picture may be held, with one fresh frame a second. A ring
  that opens is a new input, so its first tick always composes.
- **Files**: `compositor_unchanged_tick.rs`, `compositor.rs`,
  `preview_cpu_ring.rs`, `virtual_camera.rs`.
- **Expected** (estimated): most of the 26 % on Windows. Linux after its
  baseline.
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
- **Risk**: low. Linux only.

### A3. The app keeps small pictures small, and lets dropped ones go

- **Why** (estimated from picture sizes): GPUI keeps every picture it drew,
  decoded and again in the window's atlas. The Images page draws ten bundled
  1672×941 backgrounds as small tiles: about 126 MB after one visit. Library
  posters leave our cache but not GPUI's: up to 0.5 MB each.
- **Change**: a gallery tile keeps a copy of at most 960 px (about 41 MB for
  the ten, estimated). A poster the cache drops is released in GPUI too.
- **Files**: `app/thumbnails.rs`, `app/posters.rs`, `library/posters.rs`,
  `images_sounds/backgrounds.rs`.
- **Risk**: low. The tiles should look the same; screenshots go in the PR.

### Candidates, waiting for the baseline

Found by reading the code. None is a slice until a measurement supports it.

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

## Part B: size

Neon's section goes here.

## Tried and dropped

Nothing yet.

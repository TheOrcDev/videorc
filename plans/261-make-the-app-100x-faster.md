# Plan 261: Make Videorc 100 times faster (measured, then cut)

> **Executor instructions**: work the slices in the battle order below, one
> PR each. Every slice starts by re-running its own measurement on main
> (`pnpm perf:gpui`, as its "Done when" names) and ends when the same
> measurement meets its target. A slice whose "before" no longer matches the
> baseline here is a STOP: re-measure, update this plan, then go on. Record
> each slice's before/after (median and p95, load average) in its PR and in
> the slice's row here.

## Status

- **Asked by** the owner on 2026-12-13: "I want you to investigate how we can
  make our app faster. It needs to be 100 times faster. Investigate, create a
  proper plan for something like that, and create a PR."
- **Scope**: the GPUI desktop app (`apps/videorc`, `crates/videorc-app-core`,
  `crates/videorc-kit`, `crates/videorc-preview`) and the Rust backend
  (`crates/videorc-backend`). Electron is out of scope.
- **Baseline**: measured 2026-12-14 on main `f9d27e27c`, macOS release build
  (`cargo build --release -p videorc-app --no-default-features`, the shipped
  flags), Apple M4 (4P + 6E, 32 GB), built-in 120 Hz display.
- **Priority**: P1. **Risk**: per slice, stated below. **Category**: perf.
- **Route**: Orchestrator owns the plan (fit 10); slices S1, S2 and S4 are
  Diagnose/Implementation on the preview and recording path (fit 9, high-rigor
  model lane); S3, S5, S6 and S7 are Implementation (fit 8).

## The short answer to "100 times faster"

100x is real for the work the app does **when nothing changes**, and not for
the work that is bound by the hardware, the camera or the display:

- **Idle and wasted work can go 10 to 100x down.** At idle the preview runs a
  30 fps compose-and-present pipeline for a picture that does not change
  (empty scene: 5.4 % of a core; with nothing presenting it is 2.4 %, of which
  the app is 0.4 %). While recording or live, a status dot's ping redraws the
  **whole window 11.7 times a second**, which is most of the app's 11 % CPU.
  These go to near zero: a static scene presents nothing, a ping repaints one
  dot.
- **Latency can go 2 to 5x down, not 100x.** A page switch already takes 31 ms
  median; the floor is one display frame (8.3 ms at 120 Hz) plus the build. The
  first preview frame takes 1.2 to 2.1 s; the floor is about 0.3 to 0.5 s.
- **Encoding, capture and the display are floors.** VideoToolbox encodes on
  the media engine, a 30 fps camera delivers a frame every 33 ms, a 120 Hz
  display shows one every 8.3 ms. Recording CPU can drop about 3x (the app's
  part about 20x), not 100x.

So the plan is: make the app do **nothing** when nothing changes, then cut each
latency to within a frame or two of its floor, and guard both with a
benchmark that fails a PR that regresses them.

## How it was measured

`pnpm perf:gpui` (`scripts/perf-gpui-bench.mjs`, this PR) launches the release
app cold on a fresh isolated profile through the repo's smoke launcher
(devices withheld, an OS-level camera/microphone guard on its process groups,
nothing leaves the machine) and measures, per run:

| Phase         | What                                                                                                                                                          | How                                                                                                                                                                                                                                                             |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| launch        | spawn → backend ready, → backend connected, → main window and smoke server up, → first preview frame presented, → interactive (Record in a drawn frame)       | app output line times; `native-preview-surface-status.presentedFrameId > 0` polled every 10 ms; `ui-find` of Record (the `ui` phase only: it turns accessibility on)                                                                                            |
| idle          | CPU of app, backend and their children over 60 s; whole-window redraws a second; memory; events a second                                                      | `ps` cumulative CPU time (exact, not the decayed `%cpu`); `main-window-state.shellRenders` (a counter this PR adds: the Shell is the window's root view, so it renders once per window draw); `top` phys_footprint; a listener socket of its own on the backend |
| idle + source | the same with the test pattern on, and again with the Clips ring armed                                                                                        |                                                                                                                                                                                                                                                                 |
| record        | Space, as a person presses it; CPU over 60 s; Stop → final file on disk                                                                                       | `recording.status`; the final path polled every 10 ms; the backend log's stop phases (`recording timeline mark`)                                                                                                                                                |
| live          | stream the same scene to a local RTMP listener (ffmpeg on 127.0.0.1)                                                                                          | `session.start` with `streamEnabled`                                                                                                                                                                                                                            |
| ui            | click a sidebar row → the new page rendered (every page, 5 times each way); whole-window frame build per page; keystroke → rendered; scene switch → presented | `ui-click`, then `main-window-state` polled every ~1 ms until the page changed and a frame rendered (smoke round trip 0.43 ms median); `ui-scroll repeat: 30` times each frame's layout+prepaint+paint in-process                                               |
| library       | a 3 s take copied to 500 Library rows, relaunch, open Library                                                                                                 | same as page switch                                                                                                                                                                                                                                             |

Run it: `pnpm perf:gpui -- --binary <target>/release/Videorc --runs 3 --devguard <guard>`.
`--budgets scripts/perf-gpui-budgets.json` (`pnpm perf:gpui:gate`) fails on a
regression. Results land in `output/perf-gpui-<time>/summary.json` and
`raw.json`. Rules: keep the window uncovered (GPUI stops drawing a covered
window), no other Videorc running (the bench waits with `--wait-min`), and read
every number with its load average (the bench records it per window; on this
Mac system daemons alone hold the load at 6 to 10).

Raw results (per window, scrubbed of local paths): `plans/261-evidence/*.json`
(`baseline-1`, the reverted S1a A/B `ab-{base,cached}-{1,2}`, the S1 sprite A/B
`ab2-{base,fix}-{1,2}`, `camera-1`).

Profiler evidence: `sample` of the app and backend at idle, idle with the test
pattern and while recording (`evidence` below); backend log timings; the event
listener's per-event rates.

## Baseline (main `f9d27e27c`, release, 2026-12-14 01:44-02:04)

Medians and p95 over 3 cold launches (2 at load 7-12, 1 at load 16-33,
marked); page switch over 330 clicks. Runs 4-7 (the A/B below) agree within 0.5 points.

| #   | Metric                                                                                                            |                    Median |                                   p95 | Floor (why)                                                                     |                       Target | Slice  |
| --- | ----------------------------------------------------------------------------------------------------------------- | ------------------------: | ------------------------------------: | ------------------------------------------------------------------------------- | ---------------------------: | ------ |
| 1   | Launch → backend ready (READY line)                                                                               |                     88 ms |                                117 ms | process spawn + DB open, ~50 ms                                                 |                        60 ms | S5     |
| 2   | Launch → backend connected (`backend.ready`)                                                                      |                    523 ms |                                610 ms | WebSocket accept right after READY, ~100 ms                                     |                       150 ms | S5     |
| 3   | Launch → main window + smoke server                                                                               |                    428 ms |                                588 ms | dyld of an 87 MB binary + AppKit window (~140 ms window → frame, plan 260 S0.5) |                       300 ms | S5     |
| 4   | Launch → interactive Studio (Record drawn)                                                                        |                    810 ms |                                863 ms | ~300 ms                                                                         |                       400 ms | S5     |
| 5   | Launch → first preview frame                                                                                      |                   2118 ms |                               2651 ms | backend connected + one compositor tick + Metal init (~20 ms) ≈ 300-500 ms      |                       500 ms | S5     |
| 6   | Idle CPU, preview presenting an unchanged picture (app + backend)                                                 |                    5.35 % |                                6.36 % | ~0: nothing changes                                                             |                        0.3 % | S2     |
| 6a  | of which app                                                                                                      |                    2.85 % |                                 3.3 % |                                                                                 |                        0.1 % | S2     |
| 6b  | of which backend                                                                                                  |                     2.5 % |                                3.06 % |                                                                                 |                        0.2 % | S2     |
| 7   | Idle with nothing presenting (test pattern: the release preview refuses it)                                       |                    2.35 % |                                2.56 % | ~0                                                                              |                        0.3 % | S6     |
| 8   | Whole-window redraws a second, idle                                                                               |                         0 |                                     0 | 0                                                                               |                            0 | guard  |
| 9   | Whole-window redraws a second, recording                                                                          |                     11.66 |                                 11.67 | 1 (the clock)                                                                   |             ≤ 1 full redraws | S1     |
| 10  | CPU while recording 1080p30 (app + backend + FFmpeg)                                                              |                   18.37 % |                               18.75 % | VideoToolbox encode is on the media engine; compose + mux ≈ 5-6 %               |                          7 % | S1, S2 |
| 10a | of which app                                                                                                      |                   10.97 % |                               11.51 % | the 1 s clock                                                                   |                        0.5 % | S1     |
| 11  | CPU while live to a local RTMP listener                                                                           |                   19.57 % |                             25.64 %\* | as recording                                                                    |                          7 % | S1, S2 |
| 11a | of which app                                                                                                      |                   12.33 % |                              16.9 %\* |                                                                                 |                        0.5 % | S1     |
| 12  | Memory, idle (phys_footprint)                                                                                     | app 179 MB, backend 90 MB |                          180 / 102 MB | GPUI atlas + fonts ≈ 80-120 MB                                                  |                   app 140 MB | S8     |
| 13  | Page switch, click → new page rendered                                                                            |                   30.6 ms |                               43.4 ms | one 120 Hz frame (8.3 ms) + build                                               |                12 ms / 20 ms | S3     |
| 14  | Whole-window frame build (layout + prepaint + paint)                                                              |    2.26 ms (page medians) |            10.8 ms (Destinations p95) | < 1 ms for a frame that changes one element                                     | 0.5 ms for an unchanged page | S1     |
| 15  | Library, 500 recordings: open                                                                                     |      33.6 ms (first 50.1) |                               50.1 ms | one frame                                                                       |                        12 ms | S7     |
| 16  | Library, 500 recordings: scroll frame build                                                                       |               p50 10.6 ms | p95 14.8 ms (every frame over 8.3 ms) | virtualized list: < 2 ms                                                        |                         2 ms | S7     |
| 17  | Stop recording → final file on disk (1 min take, 6.3 MB)                                                          |                    226 ms |                                309 ms | FFmpeg flush ~60 ms; faststart rewrite grows with the file                      |       100 ms, flat in length | S9     |
| 18  | Record start (Space → recording)                                                                                  |                    149 ms |                                155 ms | admission + encoder open ≈ 50 ms                                                |                        80 ms | S9     |
| 19  | Backend events a second at idle (all events, one listener)                                                        |          33.5 /s, 33 KB/s |                                       | 0 when nothing changes                                                          |                       ≤ 1 /s | S4     |
| 20  | Smoke command round trip (measurement floor)                                                                      |                   0.43 ms |                               0.54 ms |                                                                                 |                              |        |
| 21  | Idle with a moving camera (fixture camera, dev-profile backend, 29.9 fps presented)                               |                app 3.23 % |                                       | the present itself (~0.5 %)                                                     |                          1 % | S2     |
| 22  | Idle, source on, Clips ring armed (the default)                                                                   |                    9.34 % |                                9.40 % | 0 when nothing records                                                          |                   owner call | D1     |
| 23  | Keystroke → rendered (typed into the open command palette; from the base A/B runs, baseline-1 did not measure it) |                   14.3 ms |                                       | one 120 Hz frame + build                                                        |                        10 ms | S1     |

\* run 3 ran at load 16-33 (another project's ffmpeg encode used 7 cores).

### S1 in this PR: the ping as a timed sprite

The StatusDot ping is an SVG disc with a timed transformation (scale
0.5 → 1, alpha 1 → 0, ease-out, ≤ 30 presents/s): GPUI's renderer moves it
between presents of the last scene (`scene.rs` `advance_animations`), so a
step renders no view. Release builds, alternating base → fix → base → fix,
2026-12-14 06:46-07:18 (`plans/261-evidence/ab2-*.json`; fix round 2's windows
ran at load 20-37, another lane's build):

| Metric                   | base r1 | base r2 |      fix r1 |    fix r2\* |
| ------------------------ | ------: | ------: | ----------: | ----------: |
| Redraws/s recording      |   11.67 |   11.46 |    **1.00** |    **1.02** |
| Recording: app CPU       |  9.94 % | 13.31 % |  **4.81 %** |  **5.38 %** |
| Recording: whole app     | 16.62 % | 22.09 % | **11.09 %** | **13.10 %** |
| Redraws/s live           |   14.24 |   14.21 |    **3.81** |    **3.73** |
| Live: app CPU            | 11.84 % | 15.97 % |  **6.64 %** |  **7.69 %** |
| Idle CPU (preview on)    |  5.53 % |  6.09 % |      5.11 % |      5.43 % |
| Page switch median       | 29.8 ms | 31.3 ms |     29.4 ms |     33.0 ms |
| Keystroke → drawn median | 14.9 ms | 16.6 ms |     15.0 ms |     16.0 ms |

Recording now redraws once a second (the session clock) and the app's
recording cost roughly halves. Live keeps ~3.8 redraws/s from something else
(S1 step 3 finds it). The ~2 points the app still spends above idle while
recording are the sprite's presents (30 a second); 15 a second would halve
that at a slightly coarser pulse. First launches of a freshly copied binary
(both r1 and fix r2) pay ~2.5-3 s of macOS verification: their launch rows are
not comparable.

Correctness, on debug builds of S1a and of this fix:
`smoke:gpui-studio` passes on the fix. The accessibility tree keeps the Studio
page while recording (132 nodes, "Stop recording" present in 12 of 12 samples,
0-1 redraws per 250 ms). A Select on Output opens, follows ArrowDown and closes
on a click outside, with real OS input (cua-driver key and click events).

### Tried and reverted: S1a, each page a cached view

The first version of this PR made each page a cached GPUI view
(`.cached(size_full)` in `shell.rs` `page_body`). It halved the recording
cost (app 10.9 % → 5.8 %, live 13.3 % → 7.4 %; A/B in
`plans/261-evidence/ab-*.json`; its launch rows are first launches of
a freshly copied binary plus a load spike, not comparable) and passed a by-eye A/B, but Neon's review
found it is not correct in this GPUI fork, so it is reverted:

- A cache hit replays layout, hitboxes and dispatch but pushes **no
  accessibility nodes** (`patches/gpui-pre/src/window.rs` `reuse_prepaint`),
  and `a11y.begin_frame()` clears the tree every frame: with VoiceOver or the
  ui-driver on, every Shell-only redraw dropped the whole page from the tree.
- A cached page re-renders only when a rendered _view_ under it notifies
  (`mark_view_dirty` walks `dispatch_tree.view_node_ids`). Keyed-state
  entities (`SelectOpen`, `MenuNav`) are not views: a Select's arrow and hover
  highlight, a click outside, and menu hover and submenus froze on a cached page.
- Draw-time work inside a page (Linux `note_docked_cover`) and reads it does
  not observe (`StudioPage::stage_aspect`, permission snapshots) went stale.

Reproduced on a debug S1a build (`plans/261-evidence/` and the scratch
shots): while recording, `ui-tree` held 39 nodes in 12 of 12 samples, the
Studio page's nodes ("Stop recording", "Edit scene") missing, 3 Shell-only
redraws per 250 ms; on the Output page the tree held only the Shell, so the
probe could not find the Select. The Select freeze (finding 2) did **not**
reproduce on S1a, with the ui-driver (its hover and click call
`window.refresh()`, which bypasses the cache) nor with real OS key and click
events: the highlight followed ArrowDown and a click outside closed it. Menu
hover and submenus were not checked. Finding 1 alone is reason enough to
revert.

Page caching comes back only with those fixed in `patches/gpui-pre` (push the
cached subtree's a11y nodes on reuse; let keyed state dirty its view), as a
slice of its own (S1b).

### Clips ring at idle (owner decision D1 of plan 191, now measured)

Idle with a source on (the test pattern), same launches: ring off 2.41-2.55 %,
ring armed (the default) **9.11-9.40 %** (backend 6.7 %, FFmpeg 1.2 %, app
1.4 %). The always-on ring is the largest idle cost a user with a source
on pays, 3.7x the rest of the idle app.

## Where 100x is real and where it isn't

| Metric                                     | Can it get 10-100x better?                          | Why                                                                                                                                                                                                                                        |
| ------------------------------------------ | --------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Idle CPU (6, 7)                            | **Yes, 10-50x**                                     | Nothing changes, yet the compositor renders 30 fps, publishes `preview.frameReady` 30 /s, the app leases, presents and releases each frame, and `diagnostics.stats` (13.8 KB) goes out 1.5 times a second. A static scene needs one frame. |
| Redraws while recording/live (9, 10a, 11a) | **Yes, 10-20x for the app**                         | The status dot's 15 fps ping notifies the root view, and GPUI rebuilds and repaints the whole window for it (no production view is cached). A ping the renderer animates without rendering a view removes the redraws.                     |
| CPU while recording/live, total (10, 11)   | **About 3x**                                        | Encoding is hardware; compose + mux remain (backend 6 %, FFmpeg 1 %).                                                                                                                                                                      |
| Launch to first frame (5)                  | **3-5x**                                            | The first preview frame waits for the Studio's whole bootstrap (device list, settings, "its other reads", the source reconcile) before the first scene commit (#2786 order), then for a 750 ms watchdog tick to report.                    |
| Launch to interactive (4)                  | **About 2x**                                        | Process load + AppKit window + first frame are fixed costs.                                                                                                                                                                                |
| Page switch (13)                           | **2-3x**                                            | Already 31 ms; floor is a frame.                                                                                                                                                                                                           |
| Library (15, 16)                           | **5x for scroll at scale**                          | The list is not virtualized: every row is laid out each frame.                                                                                                                                                                             |
| Memory (12)                                | **No (1.2-1.5x)**                                   | Fonts, glyph atlas and Metal buffers are fixed costs.                                                                                                                                                                                      |
| Stop → file (17)                           | **Flat in take length, not faster for short takes** | The faststart rewrite reads and writes the whole file; a 1 h take pays seconds.                                                                                                                                                            |
| Preview latency (camera → glass)           | **No**                                              | Camera frame interval (33 ms at 30 fps) + one compositor tick + a display frame. Only the tick can move (S2 makes it event-driven).                                                                                                        |
| Record start, scene switch                 | **About 2x**                                        | Bound by admission, encoder open and one compositor tick.                                                                                                                                                                                  |

## Top bottlenecks, with evidence

Ranked by CPU recovered per unit of work. Each line names its evidence.

- **B1, whole-window redraws while recording/live (S1).** `shellRenders`
  counts 11.66 redraws/s recording, 14.4 live, 0 idle. The source is
  `StatusDot`'s ping (`crates/videorc-kit/src/status_dot.rs:158`,
  `with_max_fps(15)`) in the status bar and the sidebar's session clock
  (`apps/videorc/src/app/shell.rs:189`, `:2978`). The timer notifies the view
  that drew it (`patches/gpui-pre/src/elements/animation.rs:436-447`): the root
  Shell. App CPU 10.9-11.0 % recording against 2.9 % idle ≈ 0.7 % per redraw/s
  (~7 ms of CPU per redraw). The S1 A/B above (the ping as a timed sprite) takes recording to one redraw a second and halves the app's cost.
- **B2, an unchanged preview presents 30 fps (S2).** At idle with an empty
  scene: `preview.frameReady` 30.1 /s (355 B) on the preview feed, each frame
  leased and released over the lease socket (`crates/videorc-preview/src/feed.rs:1394`,
  `:1464`), presented, and counted; app 2.9 %, backend 2.5-2.8 %. With the
  preview not presenting (test pattern refused by the release backend,
  `compositor_preview_frame_lease.rs:28-57`): app 0.37 %, backend 2.1 %. With
  the fixture camera moving (dev-profile backend): app 3.2 %, 29.9 fps — the
  unchanged picture costs the app as much as a moving one.
- **B3, the Clips ring encodes at idle (owner decision).** Armed by default
  (`crates/videorc-app-core/src/studio/clips.rs:289-316`), with a source on it
  runs a hardware H.264 encode, a 2 s segment muxer (FFmpeg) and a prune loop:
  9.1-9.4 % against 2.4-2.6 % without it.
- **B4, the first preview frame waits for the bootstrap (S5).** Launch log, run
  1 (seconds from spawn): READY 0.39, preview element placed 0.55, app connected
  0.69, scene committed 1.49, surface 1.49, Metal 1.51, on screen 1.53. The
  commit waits for `preview_scene_request` (`preview_scene.rs:186`:
  `settings.hydrated && working_sources_reconciled`), which follows the device
  list and the Studio's other start-up reads.
- **B5, ~14 KB `diagnostics.stats` parsed on the app's main path (S4).** 1.5 /s
  idle (13.8 KB), 3.5 /s recording (15.3 KB, 53 KB/s), in the app's include
  list for the Health page (`crates/videorc-app-core/src/studio/mod.rs:290`),
  then `HealthTelemetry::apply` reports a change every time (`health.rs:78-107`)
  and six watchers recompute. `compositor.status` (1.9-2.6 KB) and
  `preview.surface.status` (1 KB) go out on a timer, changed or not.
- **B6, the backend's idle floor (S6).** With nothing presenting the backend
  still uses 2.0-2.2 %: the compositor tick at the preview rate plus the 100 ms
  to 1 s timers listed in S6.
- **Not a bottleneck:** the Library query (S7's cost is layout: every one of
  500 rows lays out on each scroll frame, p50 10.6 ms, all over 8.3 ms), the
  smoke round trip (0.43 ms), memory growth (flat over each 5-minute run).

`sample` profiles of the app and backend (idle, test pattern, recording) came
back with empty call graphs, once in parallel and once one process at a time:
`sample` reports "failed to get thread state" for every thread of the
smoke-launched app and backend (macOS 26.5). Stacks need Instruments/`xctrace`
or a root `sample`; S1 and S2 start by taking them. The ranking above rests on
the counters and the A/B windows, not on stacks.

## Battle order

| Slice | Title                                                                   | Depends on | Win                                                | Effort | Risk        |
| ----- | ----------------------------------------------------------------------- | ---------- | -------------------------------------------------- | ------ | ----------- |
| S0    | Measure: `pnpm perf:gpui`, the redraw counter, budgets (this PR)        | none       | the guard                                          | S      | low         |
| S1    | No whole-window redraw for an animation (the ping: this PR)             | S0         | recording/live app CPU 11 % → ≤ 4 %                | S      | low         |
| S1b   | Cached views that stay correct (GPUI fork)                              | S1         | per-redraw cost of an unchanged page → ~0          | L      | high        |
| S2    | Present only what changed: a static scene composes and presents nothing | S0         | idle 5.4 % → ≤ 0.5 %                               | M      | medium-high |
| S3    | Page switch inside two frames                                           | S0         | 31 → 12 ms                                         | S      | low         |
| S4    | Event diet: send what a screen reads, when it changes                   | S0         | 33 events/s → ≤ 1; stats parsing off the idle path | M      | medium      |
| S5    | Launch: first preview frame without waiting for the whole bootstrap     | S0         | first frame 2.1 s → 0.5 s; connected 523 → 150 ms  | M      | medium      |
| S6    | One housekeeping tick: merge the backend's 1 s/500 ms timers            | S2         | idle backend floor                                 | S      | low         |
| S7    | Library: a virtualized list                                             | S0         | scroll frame 10.6 → 2 ms at 500 rows               | S      | low         |
| S8    | Memory: measure the atlas and caches, trim what's unbounded             | S0         | app 179 → 140 MB                                   | S      | low         |
| S9    | Record start and stop → file flat in take length                        | S0         | stop → file 226 ms, flat for 1 h takes             | M      | high        |
| S10   | Perf gate in the loop: nightly `perf:gpui:gate` on main                 | S0         | gains stay                                         | S      | low         |

Every slice's measurement is `pnpm perf:gpui -- --binary <its release build>
--runs 3 --devguard <guard>` on a quiet Mac (load under 10, the window
uncovered), run A/B against main's build in the same hour, unless the slice
names another phase. "Done when" numbers are medians unless they say p95.

## Slice S0 — Measure: `pnpm perf:gpui`, the redraw counter, budgets

**Goal:** anyone can re-run the baseline above and a PR that regresses it fails.
**Depends on:** none.
**Touches:** `scripts/perf-gpui-bench.mjs`, `scripts/lib/perf-gpui-bench.mjs`
(+ test), `scripts/lib/app-launcher.mjs` (spawn and marker times),
`apps/videorc/src/app/shell.rs` (`SHELL_RENDERS`, `main-window-state.shellRenders`),
`scripts/perf-gpui-budgets.json`, `package.json` (`perf:gpui`, `perf:gpui:gate`).
**Steps:** this PR.
**Done when:** `node --test scripts/lib/perf-gpui-bench.test.mjs` passes and
`pnpm perf:gpui -- --binary <release> --runs 1` prints every metric above
(it does, `evidence/`).
**Out of scope:** CI wiring (S10).

## Slice S1 — No whole-window redraw for an animation

**Goal:** an animation that runs for minutes (the recording/live ping, a
pulsing dot anywhere) never rebuilds the window.
**Depends on:** S0.
**Touches:** `crates/videorc-kit/src/status_dot.rs` (done in this PR: the ping
is an SVG disc with `with_timed_transformation`); the other endless element
animations: `skeleton.rs:68`, `spinner.rs:89`, the app's `request_animation_frame`
loops (session player, go-live, first run, chat, stage draw).
**Evidence:** recording redraws the window 11.66 times a second
(`shellRenders`) from `StatusDot`'s `Animation::new(PING).repeat().with_max_fps(15)`,
which notifies the view that drew it
(`patches/gpui-pre/src/elements/animation.rs:436-447`): the root Shell; no
production view is cached, so the whole tree is rebuilt. App CPU: idle 2.9 %,
recording 11.0 %, live 12.3 % (14.4 redraws/s): ~0.7 % of a core per redraw a
second. A timed SVG transformation is moved by the renderer between presents
of the last scene (`scene.rs` `advance_animations`), with no view rendered.
**Steps:**

1. The ping (this PR). A/B above.
2. Skeleton and spinner: the same sprite technique where the shape allows
   (a disc, a bar), else keep them (they run only while loading).
3. Audit `request_animation_frame` loops that can outlive a user gesture.
   **Done when:** `recordRedrawsPerSecond` and the live equivalent ≤ 1.5 (the
   1 s clock), recording app CPU ≤ 4 % (from 11.0 %), `smoke:gpui-studio`
   passes, and the ping is checked by eye in both themes and with Reduce Motion.
   **Risk:** low: the sprite only moves pixels; the look must match
   (`animate-ping`: 60 % → 0 opacity, 1x → 2x, ease-out).
   **Out of scope:** page caching (S1b).

## Slice S1b — Cached views that stay correct (GPUI fork work)

**Goal:** a redraw a page did not cause reuses its frame, without dropping
its accessibility nodes or freezing its widgets.
**Depends on:** S1.
**Touches:** `patches/gpui-pre/src/window.rs` (`reuse_prepaint` must replay the
cached range's a11y nodes; `mark_view_dirty` must reach the view that read a
keyed-state entity), then `apps/videorc/src/app/shell.rs` `page_body`.
**Steps:** fix the two GPUI gaps with tests (a cached subtree's nodes survive a
parent-only redraw; a `use_keyed_state` notify re-renders its cached view),
then re-apply S1a's `.cached(size_full)` and audit each page's reads that it
does not observe (Neon's table in the #3081 review: `stage_aspect`, permission
snapshots, Linux `note_docked_cover`).
**Done when:** ui-tree keeps every page node across 50 Shell-only redraws; a
Select's arrow, hover and click-outside and a menu's hover and submenu work on
every page; `frameBuildP95Ms` for an unchanged page ≤ 0.5 ms.
**Risk:** high (framework change; upstream gpui behaviour).

## Slice S2 — Present only what changed

**Goal:** a scene whose inputs did not change composes, publishes and presents nothing.
**Depends on:** S0.
**Touches:** `crates/videorc-backend/src/compositor.rs` (the tick at ~:7005,
`publish_compositor_frame` :10575, `preview.frameReady` emit), its
`SourceFrameFingerprint`; `crates/videorc-preview/src/feed.rs` (the 1 s
present report, lease per frame).
**Evidence:** idle with an unchanged, empty scene: 30 `preview.frameReady`
a second (355 B each) to the preview feed, each answered with a lease
acquire and release, and a 30 fps present; app 2.85 %, backend 2.5 %. The same
app with nothing presenting (test pattern refused by the release preview):
app 0.37 %, backend 2.0 %. So presenting an unchanged picture costs the app
~2.5 % and the backend ~0.5 %; composing it the rest.
**Steps:**

1. In the compositor tick, skip render + publish + `frameReady` when every
   source's frame id, the scene revision, the canvas and every animated layer
   (live backgrounds, banners and their fades, transitions, chat overlay,
   the clock widgets, Buddy) are unchanged; keep a 1 fps heartbeat.
2. The preview keeps its last drawable (no present without a new frame).
3. Recording and streaming keep their own cadence (encoders need a frame
   every interval: repeat the last one there, as today).
   **Done when:** idle (unchanged scene) app + backend ≤ 0.5 % (from 5.35 %),
   `preview.frameReady` ≤ 1 /s idle, a moving source still presents 30 fps
   (`native-preview-surface-status.presentFps` ≥ 29.5 with `--camera fixture`),
   and `pnpm probe:preview-lifecycle`, `pnpm smoke:live-background`,
   `pnpm smoke:gpui-studio` pass.
   **Risk:** medium-high (recording and preview path): a layer that animates
   without changing an input freezes. List every animated layer from
   `compositor.rs` first, including HTML overlays, live captions, cursor motion,
   live backgrounds, banners, transitions and the chat overlay. Skipping
   `preview.frameReady` meets the preview stall watchdog and the first-frame
   contract, so the gate is `pnpm smoke:recording-studio`
   (`smoke:preview-overlay-presentation`, `smoke:preview-check-invisible`,
   `smoke:html-overlay`, `smoke:captions-live`) as well as the probes above.
   **Out of scope:** the encoder legs' cadence.

## Slice S3 — Page switch inside two frames

**Goal:** click → new page rendered ≤ 12 ms median, ≤ 20 ms p95 (from 30.6 / 43.4 ms).
**Depends on:** S0 (S1b's cached views would make the switch frame build only the new page, but S3 does not wait for it).
**Touches:** `apps/videorc/src/app/shell.rs` `navigate` (~:2391: `set_active`
on ~10 pages synchronously in the click), the pages whose first render
rebuilds from the Studio snapshot.
**Evidence:** every page lands at 25-45 ms median (Avatar 40-48 ms,
Destinations 26-44 ms); whole-window frame build p95 up to 10.8 ms (Destinations).
**Steps:** time `navigate` and the first frame per page with the bench's
`frameBuild` and a `Instant` around `set_active`; make `set_active` cheap
(defer rebuilds to the shown page's first render), then re-measure.
**Done when:** `pageSwitchMs` median ≤ 12, p95 ≤ 20, and leaving a page still
stops its work at once (`set_active(false)` stays eager: mic meters, the camera
frame poll, clocks), checked by `idleCpuPct` after visiting every page.
**Risk:** low.

### S3 measured (2026-12-14): the switch is the frame, not `set_active`

Release builds, base 7d6583e54, seeded profile with devices Off, devguard2,
one launch each, 66 clicks (every page 3 times each way), load 4-7. A
timing build of the same base (an `Instant` around each `set_active`, the UI
driver's click phases, and the new page's first and second draw timed
in-process) gave the split; it is not committed.

| Page          | base median | base p95 | driver tree read | driver press frame | release + navigate | new page 1st frame | 2nd frame |
| ------------- | ----------: | -------: | ---------------: | -----------------: | -----------------: | -----------------: | --------: |
| Sources       |     24.1 ms |  35.7 ms |           1.3 ms |             6.2 ms |             3.2 ms |             7.6 ms |    1.7 ms |
| Studio (back) |        27.8 |     38.7 |              1.0 |                4.7 |                3.1 |               12.0 |       4.9 |
| Scene         |        28.8 |     32.9 |              1.3 |                7.4 |                2.4 |               15.4 |       4.1 |
| Captions      |        26.7 |     31.2 |              1.5 |                7.5 |                3.6 |                9.4 |       3.8 |
| Output        |        27.6 |     28.2 |              1.3 |                6.2 |                3.0 |                9.1 |       3.9 |
| Destinations  |        31.7 |     35.2 |              1.3 |                6.7 |                3.7 |               16.4 |       3.6 |
| Avatar        |        34.4 |     38.9 |              1.3 |                6.3 |                3.2 |               15.5 |       3.2 |
| Sidekick      |        27.5 |     28.4 |              1.3 |                6.3 |                2.9 |                7.9 |       3.1 |
| Images        |        40.5 |     69.5 |              1.3 |                6.9 |                2.9 |               10.6 |       5.2 |
| Sounds        |        26.6 |     27.0 |              1.4 |                6.4 |                3.1 |                9.9 |       6.2 |
| Library       |        23.1 |     24.5 |              1.5 |                6.5 |                3.5 |                4.5 |       2.5 |
| Settings      |        24.6 |     27.8 |              1.3 |                5.8 |                2.8 |               12.3 |       4.3 |
| **All**       | **27.8 ms** | **38.9** |                  |                    |                    |                    |           |

- `set_active` on all ten pages costs under 1 ms a switch together (the
  Studio's 0.4-0.7 ms, Destinations' rebuild 0.8 ms on its own page, the
  rest ~0). Deferring rebuilds cannot reach the goal.
- `pageSwitchMs` includes the UI driver's own click: its accessibility tree
  read (~1.3 ms) and the press frame it draws synchronously before the
  release (~6.5 ms), which a person's click pays before letting go.
- The new page's first frame costs 2-4 times its second (Destinations 16.4
  vs 3.6 ms). A `sample` profile of a tour puts text shaping of strings the
  page had not drawn (`LineLayoutCache::layout_line` misses; GPUI keeps
  only the last frame's layouts) at ~1.3 ms a switch. The unchanged press
  frame also takes 6.5 ms against 2-3 ms when warm, so part of the first
  frame is a cold CPU after the bench's 150 ms pause.
- In `navigate`, the native window title (AppKit: the Window menu item,
  title bar, traffic lights) is ~0.4 ms when it changes, and it was set
  again on every frame from `render`; the docked Preview's hide or show
  is a Core Animation commit (~0.4 ms) that must land with the new frame.

This PR (S3) ships what the numbers support: `main-window-state` reports
`pageFrameMs` (navigate → the new page's frame painted, the app's own clock)
and the bench reads it as `pageSwitchInAppMs`; the title is set only when
the page changes; the bench measures the Studio's idle before and after the
page tour (`tourIdleBeforeCpuPct`, `tourIdleAfterCpuPct`); and it refuses a
release binary outside `target/<profile>/` (one runs as packaged, with its
smoke server and so its device protections off). Not measured: no A/B of
this head and no `pageSwitchInAppMs` or tour idle numbers yet (the owner
called the merge before the Mac was quiet). The goal above is not met; the
remaining cost is the first frame (S1/S1b) and the driver's press frame.

## Slice S4 — Event diet: send what a screen reads, when it changes

**Goal:** idle events to the app ≤ 1 /s; no 14 KB payload parsed while nobody reads it.
**Depends on:** S0.
**Touches:** `crates/videorc-backend/src/compositor.rs:7907-7910` (2 s
`compositor.status`/`preview.surface.status`/`diagnostics.stats`),
`preview_surface.rs:2108-2141` (stats per present report),
`state.rs:1697-1716` (`emit_event` serializes and redacts before any filter),
`crates/videorc-app-core/src/studio/health.rs:78` (`HealthTelemetry::apply`
always reports a change), `apps/videorc/src/main.rs:1645` `backend_events()`.
**Evidence:** at idle `diagnostics.stats` 1.5 /s × 13.8 KB and
`preview.surface.status` 1.5 /s × 1 KB reach the app; while recording
`diagnostics.stats` is 3.5 /s × 15.3 KB (53 KB/s), each parsed and cloned into
the telemetry watchers on the main thread.
**Steps:** send `compositor.status` and `preview.surface.status` only on a
change (ignoring timestamps and counters); include `diagnostics.stats` in the
app's socket only while Health shows (`EventFilter` update on page enter/leave);
redact once at emit and check the filter before serializing.
**Done when:** idle events on the app's socket ≤ 1 /s and ≤ 2 KB/s, recording
app CPU drops by at least 0.5 points (`recordAppCpuPct`, A/B), and the
consumers below still update.
**Risk:** medium (recording/live observability): `studio.telemetry()` drives
the Session section, the preview notes, Quick settings and the Destinations
drop readiness, and Health logs background amber/red blips (#2786,
`screens/health/mod.rs:129-145`). Split a small live-alert event from the full
stats (or throttle) rather than dropping stats while Health is hidden.

## Slice S5 — Launch: first preview frame without the whole bootstrap

**Goal:** first preview frame ≤ 500 ms (from 2118 ms), backend connected ≤ 150 ms (from 523 ms).
**Depends on:** S0.
**Touches:** `crates/videorc-app-core/src/studio/preview_scene.rs:186`
(`preview_scene_request` waits for `settings.hydrated` and
`working_sources_reconciled`), the Studio bootstrap reads, `crates/videorc-preview/src/feed.rs:2296`
(`FIRST_SCENE_WAIT` 5 s), `crates/videorc-backend/src/main.rs` (the work between
`READY` and `axum::serve`, ~:917-1089).
**Evidence (run 1 log):** backend READY 0.39 s after spawn, the app connected
at 0.69 s, the Studio's scene committed only at 1.49 s ("scene committed …
(idle; connected)"), surface 1.49 s, Metal 1.51 s, on screen 1.53 s. The 0.8 s
between connect and commit is the bootstrap: device list, settings, "its other
reads", then the source reconcile (#2786 order). Between READY and connected
the backend binds OAuth, backfills Community and fetches remote service flags
before it serves the socket.
**Steps:** log each bootstrap read with its time; commit the stored scene as
soon as settings and the device list are in (the reconcile only matters when
a stored source is missing); serve the socket before the post-READY work.
**Done when:** `launchFirstFrameMs` ≤ 500, `launchBackendConnectedMs` ≤ 150,
and the #2786 regression test (`preview_scene_request_waits_for_the_first_source_reconcile`)
still holds for a missing source.
**Risk:** medium (#2786 recorded black when a session started in the gap).

## Slice S6 — One housekeeping tick

**Goal:** the backend's own idle floor ≤ 0.2 %.
**Depends on:** S2 (only visible once the compositor is quiet).
**Touches:** `room_avatar_build.rs:549` (100 ms flush + 250 ms poll, always on
because the GPUI app sets `VIDEORC_ROOM_HOST=backend`), `html_overlay.rs:1020`
(500 ms, takes two locks), `main.rs:1316` (500 ms), `live_status.rs:560`,
`watchdog/mod.rs:655`, `supervisor_watch.rs:38`, `diagnostics.rs:2370` (1 s each).
**Evidence:** with nothing presenting the backend still uses 2.0 % (test
pattern window); the timers are listed from the code, not from stacks
(`sample` returns no stacks for the smoke-launched backend, see above).
**Done when:** idle backend (S2 applied) ≤ 0.2 % (`idleBackendCpuPct`), and
the backend's wakeups a second ≤ 5, counted by a debug-build tick counter (or
`xctrace` Time Profiler) rather than `sample`.
**Risk:** low.

## Slice S7 — Library: a virtualized list

**Goal:** Library scroll frame ≤ 2 ms at 500 rows (from p50 10.6 ms, every frame over 8.3 ms).
**Depends on:** S0.
**Touches:** `apps/videorc/src/screens/library/render.rs:765` (plain list with
Load more), `library/mod.rs:357-376` (`view()` clones `LibraryData` and the
snapshot every render).
**Steps:** `uniform_list` for the rows (it needs one row height: check rows
with an expanded state, multi-file takes and badges first; else `list` with
measured heights); memoize the view on the data revision.
**Done when:** `libraryScrollFrameP95Ms` ≤ 4 and `libraryOpenMs` ≤ 12 at 500 rows,
and at 5,000 rows (`--library-rows 5000`) the same within 2x.
**Risk:** low.

## Slice S8 — Memory: account for the 179 MB

**Goal:** know what the app's phys_footprint holds; cap what grows.
**Depends on:** S0.
**Steps:** `footprint -v` and `vmmap --summary` of the app at idle and after
visiting every page; the glyph atlas, image cache (posters, backgrounds) and
Metal buffers; cap any unbounded cache.
**Done when:** app idle ≤ 140 MB after visiting every page, and over a 30 min
soak the footprint grows ≤ 5 MB after the first 5 minutes (≤ 10 MB/h).
**Risk:** low.

## Slice S9 — Record start and stop → file

**Goal:** stop → final file ≤ 100 ms and flat in take length; start ≤ 80 ms.
**Depends on:** S0.
**Touches:** `crates/videorc-backend/src/recording.rs` (the MP4 export:
`-c:v copy` + `+faststart` rewrites the whole file, :10303).
**Evidence:** a 65 s take (6.3 MB): backend stop phases end at 80-111 ms
(`ffmpeg-exit` 62-67 ms), the final MP4 lands at 226 ms; the faststart pass
reads and writes the file once, so a 1 h, 2.7 GB take pays seconds.
**Steps:** measure with `--rec-s 600`; write the moov up front (reserve
space) or keep fragmented MP4 so no rewrite runs; open the encoder before the
start ack where it is safe.
**Done when:** `stopToFileMs` ≤ 100 for 1 min and ≤ 150 for 10 min takes, and
`recordStartMs` ≤ 80.
**Risk:** high (recording path): the raw MKV exists for crash safety mid-take;
fragmented MP4 or a reserved moov changes crash recovery, editor seeking and
separate-source multi-file takes. Gates: `pnpm smoke:recording-matrix`,
`pnpm smoke:recording-studio`, `pnpm smoke:separate-source-fixture`,
`pnpm smoke:record-latency:gate`, and a killed-mid-take recovery check.

## Slice S10 — Perf gate in the loop

**Goal:** gains stay.
**Depends on:** S0, and each slice tightens its budget when it lands.
**Steps:** run `pnpm perf:gpui:gate` nightly on main next to the nightly
backend suite (sentinel `nightly-backend.py` pattern: quiet window, one run of
3 launches); a red names the metric; a slice PR attaches its before/after.
**Done when:** a deliberate regression (an uncapped `.repeat()` animation in
the status bar) turns the gate red on `recordRedrawsPerSecond`.

## Regression guard

- **The bench**: `pnpm perf:gpui -- --binary <release Videorc> --runs 3
--devguard <guard>` (phases `launch,idle,record,live,ui,library`, each
  selectable with `--phases`). `--camera fixture` with a dev-profile backend
  beside the app measures a moving camera (the release backend refuses the
  fixture camera and test-pattern frames to the Preview).
- **The budgets**: `scripts/perf-gpui-budgets.json`, today's baseline plus about
  25 % for noise; `pnpm perf:gpui:gate` exits 1 on any metric over budget and
  names it, and lists metrics it could not measure instead of passing them.
- **The ratchet**: a slice that lands a win lowers its metrics' budgets in the
  same PR (S1 in this PR: `recordRedrawsPerSecond` 1.5, `recordAppCpuPct` 6.5,
  `liveAppCpuPct` 9, `liveRedrawsPerSecond` 4.8; S2:
  `idleCpuPct` to 0.8 and `idleEventsPerSecond` to 2; and so on).
- **When to run it**: before marking a perf slice ready (A/B against main's
  build, same hour), and nightly on main once S10 lands.
- **Reading a red**: re-run once on a quiet Mac (load under 10, no other
  Videorc, the window uncovered); a red that holds is real. The redraw count
  is load-independent and the first thing to read: a new endless animation or
  a hidden page that notifies shows there before it shows in CPU.
- **Review rule** (from the 12-03 StatusDot lesson): no `.repeat()` animation
  and no per-tick `cx.notify()` for something that animates: an endless
  animation is a timed sprite (`Svg::with_timed_transformation`, as the
  StatusDot ping and the chrome ring), which renders no view.

## Not measured, and why

- **Moving camera in the release build**: the release backend refuses the
  fixture camera and the test pattern in the Preview by design (plan 212 S6),
  and real devices are off limits for this work. The camera rows come from
  the release app with a dev-profile backend (opt-level 2, the same backend
  `pnpm dev` runs), labelled as such.
- **Glass-to-glass preview latency** (camera → screen): needs a camera
  filming the screen; bounded instead by its parts (33 ms frame interval, one
  compositor tick, one display frame) and the backend's own "scene revision on
  screen N ms after its commit" line (37 ms at launch).
- **Windows and Linux**: the bench runs on macOS only today (`ps`, `top`,
  `sample`); the counter and the phases are portable, the process probes are not.
- **Energy and GPU**: `powermetrics` needs sudo.
- **The owner's real profile** (many scenes, a real camera, chat): use the
  bench's `--seed <sqlite>` with a scrubbed copy; not done here.

## Considered and rejected

- **Lower the ping's rate again (15 → 8 fps)**: halves the cost and changes
  the look; S1 removes the cost and keeps the look.
- **Turn off the Preview when idle**: users watch it; S2 keeps the picture
  and stops redrawing an unchanged one.
- **Measure in debug builds**: the app crate is opt-level 0 in dev; every UI
  number would be several times worse than what users run.
- **`%cpu` from `ps`**: a decayed average; the bench uses cumulative CPU time.

# Plan 270 · Windows performance and recording quality

Proposed 2026-12-19 · P1 · Performance · M for measurement, L for tuning · Low risk to measure, high risk to change recording · No dependencies

**Start with one question. On a laptop that misses 1080p30, where does the first frame go missing?** Compare the file, the encoder, GPU work and the preview over the same interval. Fix the first failing stage. A smoother preview alone cannot make a poor recording pass.

## Scope and baseline

Written in checkout `ecc414c38` against **`origin/main` at `b7924d69d`**. Implement on a descendant of that main revision. The checkout predates the GPUI app. The [0.39.7 release record](https://github.com/TheOrcDev/videorc/blob/b7924d69d/docs/releases/0.39.7.md) identifies the first public Windows GPUI beta, built at `8f0d3a736`. Its acceptance was on a VM with physical acceptance waived. Existing Electron Alpha installs use another feed. Keep their results separate.

Before implementation run `git merge-base --is-ancestor b7924d69d HEAD` and `git diff --stat b7924d69d..HEAD -- scripts crates/videorc-backend/src apps/videorc/src/preview`. If the first fails or any cited behavior has changed, reconcile against current main before coding. All source paths below refer to the audited main revision. Use one independently reversible change per numbered step. No installer, publishing, real streaming, UI rewrite or automatic quality changes.

## What the evidence supports

| Priority | Finding                                                                                                                                                                                          | Confidence and impact                                                           | Effort / risk       |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------- | ------------------- |
| 1        | [#3116](https://github.com/TheOrcDev/videorc/issues/3116) reported 25 encoded frames for a take with thousands of GPU samples. The summary still uses generic bridge counters.                   | High. A misleading summary can point tuning at the wrong stage.                 | S / low             |
| 2        | [#3117](https://github.com/TheOrcDev/videorc/issues/3117) reported 13.3 fps at 1080p30 on Iris Xe, GPU compose p95 of 36 ms and 1,026 pressure skips. The in-app check cannot select this route. | High on the route mismatch. Current severity needs a retest.                    | M / low for harness |
| 3        | GPU completion, encoder holds and queue pressure can each delay recording. [#1042](https://github.com/TheOrcDev/videorc/issues/1042) also reports Intel cadence misses.                          | Medium on which cost remains. A 30 fps output has 33.3 ms per frame on average. | L / high            |
| 4        | [Plan 271](271-windows-preview-pacing.md) isolates a timing cutoff that can halve preview copies under jitter.                                                                                   | High on the synthetic case, unknown frequency on real PCs.                      | M / medium          |
| 5        | [Plan 272](272-static-preview.md) extends unchanged-frame handling to the Windows CPU preview.                                                                                                   | High on eligibility, unknown CPU saving with Clips off.                         | M / high            |
| 6        | [Plan 273](273-playback-buffer-reuse.md) reuses decoded frame storage on Windows and Linux.                                                                                                      | High on allocations, unknown user-visible gain. Can land independently.         | S / low             |

[PR #3136](https://github.com/TheOrcDev/videorc/pull/3136) already changed the preview rate window, removed an extra GPU flush, expanded staging, reduced redundant screen copies and reused matching renders. The intermediate Iris Xe result in commit `ed9c7626e` cut submit p95 from 63 to 0.17 ms while the take still ran around 15 fps. That measurement preceded the last changes. **No current Windows speed or expected speedup is inferred from it.**

## 1. Make the D3D11 stop summary trustworthy

Limit changes to `crates/videorc-backend/src/diagnostics.rs` and its inline tests. Inspect `recording.rs:12637–12645,13378–13403` for snapshot ownership and event order. The event is emitted before the media state is cleared. A session ID is assigned to the final snapshot, so that ID alone cannot establish counter ownership.

- At `diagnostics.rs:479–489,549–555,651–687`, the summary derives input from bridge fresh, repeat and synthetic counts and prints `stats.encoder_bridge_encoded_output_frames`. Add a pure D3D11 formatter selected by confirmed session evidence. Keep existing bridge text for CPU, fallback and other platforms. Preserve the lifecycle suffix.
- Use `recording.rs:21635–21664,21892–21959` as the field map. Label composed frames, repeats, GPU samples, per-role hold times, NV12 exhaustions and render-pressure skips separately. The pressure aggregate already includes skips. Never sum them again. A GPU sample is not proof of a muxed frame. Report unavailable output counts as unknown. Use per-take deltas or explicitly label pump totals when Clips shares the pump.
- Extend `recording_frame_accounting_message_names_every_stage` at `diagnostics.rs:4246`. Cover a D3D11 snapshot with conflicting bridge counters, unavailable media with retained counters, partial data, Clips reuse and a CPU fallback. If ownership cannot be proven, label it unknown and investigate snapshot lifetime separately.

Verify with `cargo test -p videorc-backend recording_frame_accounting` and `cargo test -p videorc-backend windows_d3d11_media_session_end`. Both must run matching tests and pass. The D3D11 fixture must no longer present the bridge's 25 as the file count.

## 2. Add a repeatable Windows benchmark

Keep this in `scripts/perf-gpui-bench.mjs`, `scripts/lib/perf-gpui-bench{,.test}.mjs` and a Windows sampler and tests beside those helpers. The commands below target the new Windows support. They cannot run against the old checkout.

1. Preserve the cargo-layout refusal, isolated profile, fixture-only device selection and launch markers at lines 137–147 and 231–260. Follow `scripts/lib/gpui-windows-launch.mjs:1–32,89–125` for binaries and PID ownership. Replace the Windows uses of `pgrep`, `ps`, `top`, `sysctl`, POSIX process groups and colon-containing directory timestamps at lines 152–199, 291–300 and 1021–1030. Refuse unsupported guard options explicitly. Keep macOS behavior intact.
2. Normalize Windows process snapshots to PID, parent, start identity, name and cumulative CPU seconds. Reuse `processTree` and `cpuBetween` in `scripts/lib/perf-gpui-bench.mjs:47–100`. One busy core equals 100%. Label working set and private bytes separately. Reject PID reuse, incomplete samples and unstable process trees. Never treat missing counters or Windows load average as zero load. Test paths with spaces, concurrent apps, exit during sampling, invalid samples and cancellation. Use readiness signals and bounded cleanup of owned children.
3. Add a proposed `--windows-display-fixture` opt-in for an attended, isolated test display showing only a moving frame counter and scrolling text. Verify the selected monitor, actual capture route, encoder, preview visibility, dimensions and Clips state. Refuse unattended display capture or a mismatched display. Use the real GPUI Record command. Keep the preview open. The existing native-screen smoke disables auto preview at `scripts/smoke-windows-native-screen-app.mjs:145–165`. Its path checks and artifact analysis are useful controls. Its BMP polling is unsuitable for measuring GPUI paint.
4. Write per-run JSON with version, build profile, adapter and driver, display scale/refresh, power, scenario, wall time and stage counters. Record ready, connected, first preview, interactive, Record to active, Stop to finished file, process CPU, memory and dropped or repeated frames. Keep raw recordings and machine identifiers local. Validate with `node --test scripts/lib/perf-gpui-bench.test.mjs`, the new helper tests and `pnpm test:scripts`. Require zero failures and a nonzero test count.

Run in PowerShell 7 on a physical Windows 11 x64 PC with an awake display and AC power. Use the release app with its matching backend, MCP and bundled FFmpeg tools. Build using the repo's Windows GPUI launch recipe, with the beta's backend features when comparing to the beta. Verify launch before timing.

```powershell
cargo build --release --locked -p videorc-app -p videorc-backend --features videorc-backend/windows-room
$env:VIDEORC_APP = 'gpui'
$env:VIDEORC_GPUI_APP_BINARY = (Resolve-Path target/release/Videorc.exe).Path
pnpm check:gpui-launch -- --launch
pnpm perf:gpui -- --binary "$env:VIDEORC_GPUI_APP_BINARY" --runs 3 --phases launch,idle,ui
# Proposed flag, only on an isolated fixture display
pnpm perf:gpui -- --binary "$env:VIDEORC_GPUI_APP_BINARY" --runs 3 --phases record --rec-s 60 --attended --windows-display-fixture
```

Require three complete reports per case with actual route evidence. A release backend refuses a fixture camera and test-pattern preview. Label any dev-backend controls separately. Do not combine them with release measurements. Keep the existing macOS budgets separate.

## 3. Find the limiting stage and try one change

Use the same build and scene on an integrated Intel laptop and a discrete GPU desktop. This workspace's GTX 1650 SUPER drives a 1920×1080 display and is a useful discrete control. It cannot establish Iris Xe performance. Start with 1080p30 screen only. Repeat with Clips off and on, a small and large preview, then 720p30 and 1080p60. Add screen plus fixture camera on a labelled development backend. Run a three-minute take for any failure that appears after warm-up. Keep power, refresh, scale and input motion fixed. Alternate baseline and candidate runs. Report medians across runs and p95 within each run.

In the harness child environment only, compare automatic selection, required D3D11 and disabled D3D11 via `VIDEORC_WINDOWS_D3D11_MEDIA` (`windows_d3d11_session.rs:473–509`). Verify the actual encoder and capture separately. Disabling this route does not guarantee a particular CPU encoder. Record refusals as blocked. Compare decoded marker progress to distinguish real motion from repeated frames.

| First failure in the trace                              | Next experiment                                                                                                                                                                                                                                                     | Reject the change if                                                                                                                                 |
| ------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| Capture is slow before compose                          | Separate Desktop Duplication from WGC and compare source freshness. Repeat monitor A → B → A. At `windows_d3d11_session.rs:2983–3015,3356–3379` changing bindings retires native capture and uploads new BGRA frames.                                               | Any stale generation, wrong monitor or privacy leak. Investigate native reacquisition only if uploads persist and cost measurable time.              |
| GPU queue grows and compose exceeds budget              | Compare preview visible and detached/closed with identical output, verifying whether readback demand actually stops. Attribute to scene, NV12 or readback before changing passes.                                                                                   | Output pixels, overlays, color or freshness change. A hidden preview is a diagnostic control only.                                                   |
| GPU work fits, yet encoder holds and NV12 pressure rise | Split worker wait, input credit, ProcessInput, output and release using `windows_d3d11_stage_timing.rs:403–452`. Only for transient stalls, compare one bounded extra Record input and matching NV12 slot within the ceiling in `windows_d3d11_session.rs:386–464`. | Sustained backlog, more stop latency beyond repeat noise, stream starvation or increasing memory. Keep live depth unchanged. Revert if inconclusive. |
| File passes while preview loses frames                  | Run Plan 271 before considering a new presenter.                                                                                                                                                                                                                    | More recording skips or a worse final artifact.                                                                                                      |

The current recording budget is 200 ms, six inputs plus two slots at 30 fps. The stage timer samples the longest hold per release batch. Do not size a pool from that p95 or interpret a mean role hold as encoder service time.

**Artifact gate for every take** — run `node scripts/analyze-recording.mjs "<file>" --fps 30 --json` using the intended fps and add `--expect-audio` for audio fixtures. Require exit 0, duration against actual wall time, frame count and cadence within the existing 2% gates, no new A/V failures and no loss of unique marker progress. Retain strict zero-pressure requirements wherever the existing D3D11 smoke enforces them. Accept a tuning change only if it fixes the failing gate in all three repeats without a regression on the control. A clean baseline ends that experiment.

## 4. Make the product check describe what it tested

Separate follow-up for [#3117](https://github.com/TheOrcDev/videorc/issues/3117). At `performance_check.rs:977–985`, `screen_id: None` and `test_pattern: true` are deliberate. At `recording.rs:5838–5841,5869–5909` the pattern is unsupported, and `windows_d3d11_session.rs:669–706` also requires a monitor. Setting a screen ID alone cannot fix this.

First add a regression test for the real selector and label synthetic results as scoped to the measured pipeline. Keep the existing check private. Prototype synthetic GPU input through the same compose and encoder stages only after comparing to step 2. Label capture unmeasured. Keep separate cache identities by route, adapter, driver and profile. Preserve cancellation on Record, cleanup, Clips and preview invisibility. No automatic live desktop capture, silent downgrade, mid-take switching or new recommendation policy. If a new protocol field is needed, split out the mirrored contract and compatibility tests before changing clients.

Verify `cargo test -p videorc-backend performance_check`, `pnpm smoke:performance-check`, `pnpm smoke:performance-check:step-down` and `pnpm smoke:preview-check-invisible`. Require the expected selected path, zero synthetic preview frames and a clean real Record during cancellation.

## First Windows baseline · 2026-12-19

Release build of `2dfa723ba` plus this branch's S2 and Plan 273 changes. Intel Core Ultra 7 270K Plus, Intel Graphics and GTX 1650 SUPER at 1920×1080 60 Hz, AC power, 120% scale. `pnpm perf:gpui -- --binary target/release/Videorc.exe --runs 3 --phases launch,idle,record` with 60 s windows. All three runs completed. Medians, with one busy core as 100%:

| Window                          | CPU (app / backend) | Whole-window redraws/s | Preview                      |
| ------------------------------- | ------------------- | ---------------------- | ---------------------------- |
| Launch to first preview frame   | 1,056 ms            |                        |                              |
| Idle, no source                 | 26.1% (13.9 / 10.9) | 30.0                   | 30 commits/s, unchanged      |
| Idle, test pattern              | 6.4%                | 0.02                   | held by the release backstop |
| Test pattern, Clips on          | 15.6%               | 0                      | held                         |
| Recording, 1080p30 test pattern | 16.5% (2.0 / 12.8)  | 1                      | held                         |
| Record → active / Stop → file   | 202 ms / 341 ms     |                        |                              |

Each 66.5 s take passed the analyzer: 30 fps cadence, 33.3 ms longest gap, no dropped or repeated bridge frames. Encoding used the CPU compositor and Intel Quick Sync. A tester build on the same PC encoded with the NVIDIA MFT, so compare runs only with the same adapter and encoder, both of which reports now record.

**Correction, 2026-12-21:** the "Idle, no source" window was not an empty scene. On Windows the app picks the first display itself, smoke runs included, so that window showed a live capture of the desktop (`sourceFps` 29 when measured again). Its 26% is the cost of a moving screen, not of an unchanged picture. `perf:gpui` now records `sources` with every window, and `--phases static` hides the capture to measure a scene that does not change: 16.4% before Plan 272, 3.4% after.

What this run changes in the plan:

- **A release backend never shows the test pattern in the Preview.** `presented_frame_store_for` refuses frames composed from a test-pattern scene when `!cfg!(debug_assertions)`, and the Preview keeps its last frame. The pattern, Clips and record windows above therefore contain no Preview work. Reports keep the state `no-progress` and add `likelyCause: held-by-backstop` when the backend refusal line is in its log. The backend logs that refusal once per compositor run, so the label is a likely cause for the run, not proof about the measured interval. A moving-Preview baseline needs the S2.3 display fixture, or a debug-backend run labelled as such.
- **Every preview frame rebuilds the whole window.** The scene is composed and presented 30 times a second and the Shell renders 30 times a second. A held preview costs the app 0.7–1.1%, a presenting one 13–16%: about 4.5 ms of app CPU per frame. Plan 261 measured 0 idle redraws on macOS, where the preview is a native layer. On Windows the GPUI image path notifies only the image entity (`apps/videorc/src/preview/windows.rs` `paint_latest`). GPUI still rebuilds every uncached view, and `render_image` uploads a new `RenderImage` each frame. Plan 272 removes the recomposition for an unchanged scene. A moving source keeps the per-frame window rebuild.

### Where a preview frame's app time goes · 2026-12-19

`pnpm perf:gpui -- --binary target/release/Videorc.exe --runs 1 --phases ui` on the same build. `ui-scroll` forces 30 whole-window draws per page (layout, prepaint and paint, not presented) and times each. The preview image does not change between them, so no atlas upload is included.

| Page                                    | Frame build p50 | p95     |
| --------------------------------------- | --------------- | ------- |
| Studio                                  | 2.57 ms         | 2.85 ms |
| Destinations, the slowest page          | 3.53 ms         | 3.83 ms |
| Library, the simplest (about the shell) | 0.84 ms         | 0.95 ms |

A presented preview frame costs the app about 4.3 ms: 13.0% of a core over 30 frames/s, comparing the presenting and held idle windows above. The whole-window rebuild is about 2.6 ms of that, or 60%. The other ~1.7 ms is presenting the GPUI frame, allocating and uploading a new 1.2 MB atlas tile, and the reader's copy (`copy_tight`). A single run, but every page's p95 is within 15% of its p50.

Decision, in order:

1. **Unchanged scenes: Plan 272.** With nothing new to show there is no frame, no rebuild and no upload. That removes 11 to 13 of the 14 to 16 points an empty scene costs (see the correction above; it does nothing for the 26% of a live screen), and costs the least.
2. **Moving sources: cache the views around the Preview.** Wrap the sidebar, status bar and the Studio's panes other than the Preview in `AnyView::cached`, so that a frame rebuilds the Preview's own subtree and the root. A cached pane is reused until its entity notifies. Expected saving: up to about 2 ms a frame, roughly 6% of a core at 30 fps, and every other redraw cause (the recording clock, meters) gets cheaper too. Risk: a pane whose state changes without notifying its own view goes stale. Each wrapped view needs a test that a change to its state repaints it. Verify with `--phases ui` (Studio frame build) and `--phases idle` against a source the Preview shows: the S2.3 fixture or a labelled debug backend.
3. **Not now: reusing one texture.** GPUI has no in-place atlas update for a `RenderImage`, so it needs a GPUI patch and saves only the allocation; the upload stays. A native presenter (a swapchain or DirectComposition visual over the slot, as macOS's layer) would remove the window work entirely, at a large cost. Revisit only if the ~1.7 ms left after step 2 still shows on weak iGPUs.

## Library: only the rows near the view are drawn · 2026-12-23

The Library built and laid out every loaded recording on every frame. It loads 50 at a time, so `perf:gpui --library-rows 500` seeds 500 and scrolls 50: plan 261's 10.6 ms a scroll frame (S7) is the cost of 50 rows, and each Load more adds as much again.

The list now draws the rows from the top of the view down a window's height, four more at each end, and the active row (the screen reader's). Rows are placed by the height they were drawn at, because an "ended early" note makes one taller; one never drawn counts as a plain row. Each node says its place in the whole list. The arrow keys and "show this recording" now scroll to their row; before, they moved to a row that could be out of view.

The real page in a test window, no text shaping and no GPU, optimised build, two runs of 60 frames each:

| Recordings loaded | Before        | After       |
| ----------------- | ------------- | ----------- |
| 10                | 1.4, 1.4 ms   | 1.9, 1.8 ms |
| 50                | 6.7, 5.4 ms   | 4.2, 3.3 ms |
| 200               | 31.7, 29.2 ms | 4.9, 4.6 ms |
| 500               | 78.0, 78.1 ms | 6.5, 6.0 ms |

The app itself on the Core Ultra 7 270K Plus PC, optimised builds with debug assertions (a release build has no accessibility tree on Windows for the bench to click), 500 recordings in the database, order before, after, after, before. A scroll frame, p50:

| Recordings loaded | Before        | After       |
| ----------------- | ------------- | ----------- |
| 50                | 8.9, 8.7 ms   | 4.9, 4.8 ms |
| 200               | 48.9, 48.6 ms | 6.0, 6.4 ms |

With 200 loaded the app's private memory read 122 MB before and 77 to 81 MB after.

After the review changes (measured row heights) and #3427, with another build running on the PC, the test window read 2.0 and 2.1 ms at 10, 4.1 and 4.2 ms at 50, 5.5 and 5.3 ms at 200, and 8.1 and 8.3 ms at 500; the page's own facts are 3.9 ms of the last. The app itself was not measured again.

Repeat the test-window numbers with `cargo test -p videorc-app --release -- --ignored --nocapture a_library_frame_by_rows`. The page's own facts are still worked out for every recording each frame, 1.3 to 1.8 ms at 500.

## Launch: the app waited on PowerShell · 2026-12-23

Seven saved launches on this PC show the backend's READY line 0.57 to 1.1 s before the app acted on it. In between, the supervisor re-read the backend's identity for the owned-process ledger (`refresh_wrapper_identity`), and on Windows that started PowerShell. It had started one already right after the spawn, before it read the backend's stdout. One PowerShell takes about 550 ms here, the first about 1,070 ms. The liveness check beside it started `tasklist`.

Both now ask Windows directly (`crates/videorc-app-core/src/process_windows.rs`, `OpenProcess`, `GetProcessTimes` and `QueryFullProcessImageNameW`, about 0.2 ms). The start time is printed in the same ticks, so a ledger from an earlier version still matches. The path matches for a normal launch; it differs only for one through a junction or in another letter case. A path outside the console's code page, which PowerShell garbled, is now read whole.

The app's own supervisor starting the release backend, debug build of the supervisor, no window, order before, after, after, before, four launches each:

| Spawn to Ready  | Before          | After       |
| --------------- | --------------- | ----------- |
| A new profile   | 1,214, 978 ms   | 329, 322 ms |
| A returning one | 923 to 1,121 ms | 63 to 70 ms |

The GPUI app in release, `perf:gpui` launches, order before, after, after, before, three each. From the process start to the first Preview frame: 1,161, 1,192, 1,121 and 1,007, 1,081, 1,007 ms before; 962, 495, 499 and 499, 505, 492 ms after. The 962 is the first start of that binary, whose window also took twice as long to open.

A new profile creates its database, about 250 ms. `perf:gpui` launches with a new profile each time, so its launch numbers include that, and a daily launch is quicker than it says.

## Shared performance follow-up

Use [Plan 261](https://github.com/TheOrcDev/videorc/blob/b7924d69d/plans/261-make-the-app-100x-faster.md) for these existing work items. Run the same workload on each OS and compare changes within each machine. Pick the largest measured delay first. These are separate follow-ups outside the Windows recording patch.

| User experience                           | What to measure next                                                                                                                                                                                                                                    | Guardrail                                                                                                                                                                                                                                                                                                                                                                                        |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| A usable preview sooner after launch (S5) | Compare ready → connected → sources reconciled → first real frame. Defer only work outside that sequence. Check fresh and returning profiles with a missing source.                                                                                     | Keep the hydration and reconcile checks at `crates/videorc-app-core/src/studio/preview_scene.rs:194–195`. Require `cargo test -p videorc-app-core preview_scene_request_waits_for_the_first_source_reconcile` to pass.                                                                                                                                                                           |
| Less background CPU (S4)                  | Count bytes and events at idle and during Record with Health visible and hidden. The broadcast at `crates/videorc-backend/src/preview_surface.rs:2166–2195` is already throttled. Profile the remaining serialization and consumers before changing it. | Retain immediate fault alerts and fresh on-demand diagnostics. Require `cargo test -p videorc-backend back_to_back_present_reports` to pass.                                                                                                                                                                                                                                                     |
| Smooth Library scrolling (S7)             | `apps/videorc/src/screens/library/render.rs:765` builds every loaded row. Compare 500 and 5,000 seeded rows, record the loaded count, and try rendering only visible rows if frame time grows.                                                          | Verify the isolated database and the Python 3 launcher the Library seed uses (`py -3` on Windows, `python3` elsewhere, or `VIDEORC_SMOKE_PYTHON_PATH`; `cloneSessions` in `scripts/perf-gpui-bench.mjs`) before using `--phases library --library-rows 500`. Keep selection, variable row heights, keyboard focus and accessibility. Measure p95 scroll frame time against one refresh interval. |

## Completion and maintenance

For backend or media changes run `cargo fmt --check --all`, `cargo test -p videorc-backend`, `cargo clippy -p videorc-backend --all-targets -- -D warnings`, `cargo clippy --release -p videorc-backend -- -D warnings`, `pnpm smoke:windows-d3d11-media -- --verify-windows-rust`, `pnpm smoke:windows-native-screen` and `pnpm smoke:recording-studio`. Add `pnpm smoke:smart-scenes` for D3D11 session or capture edits, `pnpm smoke:recording-matrix` for fps or encoding edits and `pnpm smoke:record-latency` for session or encoder startup and stop edits. Follow AGENTS.md for Windows process-test repetitions, applicable platform gates and prebuild disk checks. Record unsupported machines or missing grants as blocked. Never count skipped hardware as a pass.

Mark each step separately in the index with commit, hardware, before/after, analyzer verdict and what stayed untested. Recheck after driver, capture route or encoder changes. Keep synthetic diagnostics and physical acceptance distinct. Do not promote a benchmark to a release gate without repeatable hardware baselines.

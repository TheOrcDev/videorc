# Plan 272 · Stop recomposing an unchanged Windows preview

Proposed 2026-12-19 · P1 · Performance · M · High risk of a stale frame · Depends on Plan 270's idle measurements for rollout

Written in checkout `ecc414c38` for main `b7924d69d`. Run `git merge-base --is-ancestor b7924d69d HEAD` and `git diff --stat b7924d69d..HEAD -- crates/videorc-backend/src/compositor.rs crates/videorc-backend/src/compositor_unchanged_tick.rs crates/videorc-backend/src/preview_cpu_ring.rs`. Reconcile any change to the contracts below. Limit edits to those three files and inline tests. All paths below are relative to `crates/videorc-backend/src/`.

## Why Windows needs a separate test

Plan 261 S2 already holds a static macOS preview. `compositor_unchanged_tick.rs:64–72` requires both `cfg!(target_os = "macos")` and `!self.pixel_demanded`. Windows GPUI opens the CPU ring at `apps/videorc/src/preview/windows.rs:182` from the repo root. The ring takes `pixel_demand.map(|demand| demand.hold())` for its lifetime at `preview_cpu_ring.rs:266,419–443`. A virtual camera viewer holds the same kind of demand at `virtual_camera.rs:1081–1084`.

At `compositor.rs:11181–11235,11326–11356`, demand blocks a hold and requests actual CPU pixels. Removing the platform check alone leaves the veto. Removing all demand checks risks starving a camera viewer. A static scene with Clips off is the first target. A live camera or desktop publishing new frames may see no benefit.

## Implementation and proof

1. **Characterize eligibility.** Extend `an_animated_layer_or_a_cadence_reader_never_holds` in `compositor_unchanged_tick.rs:478`. Add a Windows CPU test patterned on `compositor.rs:31191` with a real ring guard and no Metal dependency. Verify first publish has pixels, an equal eligible tick can hold after the change, a new input forces publish and a failed publish invalidates history. Use injected instants and channels for readiness. Run `cargo test -p videorc-backend unchanged_tick` and `cargo test -p videorc-backend unchanged_preview`. Confirm the new tests actually execute on Windows.
2. **Separate display and cadence demand.** Keep the existing counter for fixed-rate consumers. Give the Windows GPUI display ring an independent runtime-owned demand counter with the existing `PixelDemand::from_counter` and guard pattern at `compositor.rs:5299–5302` and `virtual_camera.rs:798–831`. Propagate through the runtime and render cache at `compositor.rs:520,1603,1700,3823`. Either kind requires pixels on a published tick. Any cadence consumer vetoes holding. Avoid subtracting two independently sampled counts. Invalidate the last key on a new ring owner or generation, including close and immediate reopen between ticks. Keep playback's demand-free ring unchanged. Verify `cargo test -p videorc-backend preview_cpu_ring` and `cargo test -p videorc-backend pixel_demand`, including overlapping guards and drop in either order.
3. **Narrow the first rollout.** Allow holds only on an eligible Windows preview with a display reader and known static inputs. Start with empty scenes and static images. Preserve macOS rules. Reuse the key at `compositor.rs:10665`, the one-second heartbeat at `compositor_unchanged_tick.rs:39,285–326` and success-only history at `compositor.rs:12061–12075`. Force a fresh frame on resize, reopen, scene or privacy generation change and the first tick after a session. If any input cannot be classified, compose. Never hold Record, live, Clips, ISO, benchmark, virtual camera, picture requests, transitions, moving backgrounds, animated overlays or editor drafts. Run `cargo test -p videorc-backend compositor`. Include a privacy toggle during a hold and verify no old frame after the transition.
4. **Measure on Windows.** Use a GPUI release build under `target/release`, isolated profile, visible window, Clips confirmed off. After the Windows sampler lands run `pnpm perf:gpui -- --binary target/release/Videorc.exe --runs 3 --phases idle --idle-s 60` with `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` in the baseline child and unset in the candidate. Compare the empty-scene window only. Repeat with a static image, moving input and Clips armed as separate controls. Count actual publishes, ring writes, unique image frames, CPU by process and watchdog heals. Assess Linux CPU-ring fallback separately after Windows passes. Leave Linux GPU and macOS paths unchanged here.

## Result · 2026-12-22

Steps 1 to 3 are built. The CPU ring holds its own `DisplayDemand` (open rings and every open there ever was, in one word) in place of Videorc Camera's `PixelDemand`. Windows holds only while the ring reads and the scene draws no camera, screen or window; the key gained the ring's open count and Hide screen's state and span. macOS keeps its rules and Linux still never holds.

Measured on main `8f7c5e5a6` plus this change, on the Core Ultra 7 270K Plus PC of Plan 270's baseline. Release build without `windows-room`, the same binary with `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` and without, three alternating rounds of 20 s windows. CPU is app and backend together, one core = 100%, median (range):

| Scene                  | Always compose      | Hold                | Redraws/s, compose to hold |
| ---------------------- | ------------------- | ------------------- | -------------------------- |
| Empty                  | 14.2 (14.2 to 14.7) | 3.4 (3.2 to 3.4)    | 30 to 0.96                 |
| Still image (takeover) | 21.8 (20.8 to 21.9) | 3.9 (3.5 to 4.7)    | 30 to 0.96                 |
| Live screen            | 25.6 (24.4 to 26.8) | 26.6 (25.2 to 34.4) | 30 to 30                   |
| Empty, Clips on        | 27.3 (27.2 to 38.8) | 32.1 (28.0 to 37.0) | 30 to 30                   |
| Still image, Clips on  | 29.4 (28.0 to 38.4) | 29.0 (27.9 to 33.8) | 30 to 30                   |

The last three rows are the controls: nothing is held there, and their ranges overlap. No watchdog recovery and no "Slow frames" warning in any of the six runs. Before the rebase, a 60 s window wrote 60 ring frames (accepted: 55 to 62).

What it did not do (see the follow-up below): a scene with a live screen costs what it did. The app picks the first display itself on Windows, so that is what most idle Previews show, and a display that shows the Preview keeps moving. Plan 270's next step, cached views around the Preview, is the one that helps there.

Found on the way: the presenter reports a held picture's 1 s gaps, and Health read them as "Slow frames", on and off about every second. The first version of this plan kept the compositor's own rate and frame times in Health for 10 s after a held picture. On macOS that hid a real presenter stall (0 of 3 runs reported it, against 3 of 3 on main; found in the #3312 review on an Apple Silicon Mac), so it is gone. Since #3321 and #3381 each picture carries the total time a picture was held on purpose, and the presenter takes the part since the last picture it showed off its own gap: a held picture is no slow frame, and a stall still is.

### Checks

On the rebased code: format, clippy (debug and release, Windows and Linux) and the full Windows backend suite three times. One test fails there every time, `golden_grids_match_the_glsl_reference`, as it does on this PC without the change; a Twitch chat test failed once beside a release build, then passed 25 of 25 alone. The five new tests passed 25 of 25. The Linux backend suite under WSL: 6,620 pass and 3 network tests fail, the same 3 that always fail under this PC's WSL networking.

The 45 steps of `smoke:recording-studio`, run one by one: 35 pass, 10 fail, and none of the 10 is traced to this change. Steps 21 and 33 to 44, and the with-and-without runs, used the rebased code; the other steps ran the day before on the earlier base `bbd4b7ae8`.

- Fail the same with and without the change: 15 (editor pointer to paint, 34 to 44 ms against 33), 26 (waits for the compositor to report a live background that the proof surface draws on Windows), 33 (window widths 1 to 3 px off at 120% scaling), 40 (waits for `nativeOwnsPlacement`, which is false on Windows).
- Written for macOS (20 also for Linux): 20, 27, 30, 37, 43, 44.
- Pass only with an adjustment for this PC: 11 (the fixture window moved to the primary display) and 42 (`VIDEORC_PERFORMANCE_CHECK_FORCE_FAIL_ABOVE_HEIGHT=720`, because a 1080p display has no rung above 1080p to fail).

Also run before the rebase: `smoke:gpui-studio` passes. The GPUI preview lifecycle probe passes with and without the change once the step that uses the Preview window's own close button is left out (not written for Windows yet). One earlier `smoke:preview-check-invisible` run with the change failed with `preview-not-back` after an Electron sampling command hung for 120 s; later runs did not repeat it and the cause is not known.

`smoke:virtual-camera` skips from a staged package folder: Videorc Camera is not available on Windows yet. So a camera viewer's veto is covered by the unit tests only.

Not run: anything on macOS, the app itself on Linux, and `smoke:smart-scenes` beyond its Windows Hide screen step.

## Follow-up: a live screen that does not change · 2026-12-23

Windows now holds with a live source in the scene too. The key already carried each source's frame, so a camera or a moving screen composes every frame it sends, as before.

Holding alone is not enough on the display that shows the Preview: each picture the Preview presents is a change of that display, so its capture and the Preview kept each other going (24% of a core with the rule alone, one run). The Windows capture now compares each picture it reads back with the stored one, and stores no picture that is pixel for pixel the same.

Measured on the Core Ultra 7 270K Plus PC on main `0f90cadc3` plus this change. Release build, the same binary with `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` and without, in the order compose, hold, hold, compose, 25 s windows, plain still windows behind the app. CPU is app and backend together, one core = 100%, both runs:

| Live screen in the Preview   | Always compose | Hold       | Redraws/s, compose to hold |
| ---------------------------- | -------------- | ---------- | -------------------------- |
| The app's own display, still | 26.3, 32.0     | 9.5, 3.9   | 30 to 1                    |
| Second display, still        | 22.5, 26.8     | 3.3, 4.7   | 30 to 1                    |
| Second display, moving block | 40.5, 31.9     | 31.0, 29.2 | 30 to 25                   |

The moving display is the control: it composes once per picture the display sends (24 to 27 a second there), not once per tick.

**Still or hung?** Windows Graphics Capture sends nothing while a display is still, and nothing when it hangs. Health ages a picture from its capture, so on main a still second display read 1,124 ms and could show as "App busy" or "Lagging". The capture's silence now counts as "still the right picture" for 5 s after a frame. Then a second capture opens for one frame (about 32 ms, 1 to 2 ms of CPU) and its picture is compared with the stored one. The same picture vouches for another 5 s. A different one is what the capture missed: it is published through the Hide screen gate, and the capture stays unproven, so a hung one still reads as late. Nothing in a running capture could be asked instead: recreating its pool, or setting its cursor or interval, brought no frame. Where Windows cannot turn its yellow capture border off there is no check, and a still display ages as before.

Hide screen decides first: a picture with the same pixels is never taken as confirmed while hidden, for the still, or before the first frame after a Show.

Not covered: the FFmpeg fallback capture (it sends every frame, changed or not) and Linux.

## Follow-up: a still picture while Clips, a recording or a stream runs · 2026-12-23

The compositor holds nothing while something else needs every frame, and the Clips ring, on by default, is one of those. So with Clips on a still picture still reached the app 30 times a second, and GPUI rebuilt the window for each (the last two rows of the first table).

The CPU ring's writer now leaves out a picture that is pixel for pixel the last one it wrote (`preview_cpu_unchanged.rs`). It compares the source bytes before converting them: the CPU compositor's I420, or a D3D11 session's read-back. The recording, the stream and the Clips ring take their frames before this point, so they are untouched. A picture is still written when the ring, the scene revision or the sources' liveness changed, when its scene is not known, and at least every 900 ms, which keeps the presenting watch fed. The time held goes to the compositor's `HeldTotal`, less what the compositor counted itself, so Health takes it off the presenter's gap. Windows only; a playback's ring never holds. `VIDEORC_COMPOSITOR_ALWAYS_COMPOSE=1` turns it off.

Backend alone (no app), same PC and release build, Clips on, an empty 1080p30 scene on the CPU compositor, 12 s windows in the order off, on, on, off. One core = 100%, both runs:

|                              | Off        | On       |
| ---------------------------- | ---------- | -------- |
| Backend                      | 11.2, 10.2 | 9.3, 8.5 |
| Of it, the ring's own thread | 3.1, 2.6   | 1.1, 1.1 |
| Pictures written /s          | 30         | 1.1      |

What is left of the thread is mostly the comparison, about 1% of a core for 1080p. A moving picture pays at most that, and less the earlier in the frame it differs.

A picture left out is no lag. The writer notes in the ring's header the newest frame its latest picture still stands for, and the app measures `previewCompositorFrameLag` from there. Without it the CPU compositor's route read up to 27 on a still screen, and Health says "App busy" from 3.

The two holds never add up. When the compositor goes quiet right after a picture the writer left out, the writer writes that one at its own 900 ms, dated by the time the compositor has held it on purpose; without that the app could wait 1.85 s.

## Proposed acceptance and rollback

For a settled 60 s static window require 55–62 fresh publications with no watchdog recovery, a visible first frame and changed pixels on the next eligible tick. Target at least 20% lower median combined app and backend CPU versus forced composition, beyond run-to-run variation. For moving controls require no loss of unique frames beyond baseline variation and no new file analyzer failures. Do not count a blank, hidden or disconnected preview as a saving.

Run `cargo fmt --check --all`, `cargo test -p videorc-backend`, `pnpm probe:preview-lifecycle`, `pnpm smoke:gpui-studio`, `pnpm smoke:preview-overlay-presentation`, `pnpm smoke:preview-check-invisible`, `pnpm smoke:smart-scenes` and `pnpm smoke:recording-studio`. Confirm camera continuity with `pnpm smoke:virtual-camera -- "<packaged Videorc.exe>"` on a supported installation. Record any blocked platform tests. Follow AGENTS.md for Windows async/process repetitions. Revert Windows eligibility on any stale, missing or exposed frame. Future animated layers must opt out or contribute to the key. Record the result in the index.

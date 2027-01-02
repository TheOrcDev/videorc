# Plan 271 · Keep Windows preview cadence stable under jitter

Proposed 2026-12-19 · P1 · Performance investigation · M · Medium risk · Depends on the physical recording baseline in Plan 270 for rollout

Written in checkout `ecc414c38` for main `b7924d69d`. Run `git merge-base --is-ancestor b7924d69d HEAD` and `git diff --stat b7924d69d..HEAD -- crates/videorc-backend/src crates/videorc-preview/src apps/videorc/src/preview scripts/lib/windows-d3d11-media.mjs`. Recheck the following excerpts if anything changed. The old checkout lacks the GPUI route.

## Why a smooth input can produce a choppy preview

Windows GPUI uses `FrameSource::CpuRing` at `apps/videorc/src/preview/windows.rs:182`. During a D3D11 take the backend copies the preview from the GPU to staging textures. In `crates/videorc-backend/src/`, `windows_d3d11_device.rs:4885–4896` supplies `Instant::now()`. The minimum interval is 30 ms in `preview_cpu_readback.rs:38–39`. At `windows_d3d11_cpu_readback.rs:471–481,512–523` the guard is

```rust
let due = self
    .last_copy
    .is_none_or(|at| now.saturating_duration_since(at) >= READBACK_INTERVAL);
```

Only a successful copy advances the reference to `now`. In a 60-second simulation of this predicate with slots always free, 1,800 steady 30 fps inputs yielded 1,800 copies. Moving every odd input 4 ms early produced alternating 29.33 and 37.33 ms gaps. Only 900 copies were accepted. This isolates a timing sensitivity. It does not establish the cause of [#3113](https://github.com/TheOrcDev/videorc/issues/3113) on hardware.

## Steps and gates

1. **Characterize the current rule.** Extract a pure pacing helper in `windows_d3d11_cpu_readback.rs`. Use synthetic instants in the style of `copies_are_paced_to_the_previews_rate` at line 927. Generate microsecond offsets as `round(i * 1_000_000 / fps) - (i % 2) * jitter_us`, starting with zero. At 30 fps expect 1,800, 1,800 and 900 copies for 0, 3,000 and 4,000 µs respectively. At 60 fps with those same offsets expect 1,800 from 3,600. Test full slots, a replaced lease, a long pause and a new surface. Run `cargo test -p videorc-backend windows_d3d11_cpu_readback` on Windows and require these tests to run and pass. Register new Windows tests in `scripts/lib/windows-d3d11-media.mjs:173–184`.
2. **Locate the loss on a PC.** At `windows_d3d11_stage_timing.rs:338–360`, distinguish rate refusals from staging full, still drawing and completed maps. Collect bounded interval histograms and totals locally with no per-frame logging. At `crates/videorc-preview/src/gpui_image.rs:330–357`, a visible mailbox insertion counts as shown. The log at `feed.rs:2875–2884` also counts UI takes. Neither proves a draw. In `apps/videorc/src/preview/windows.rs:410–427,759–788` count distinct generation and frame IDs consumed by the image render, excluding redraws of an old image. Label that metric as render submissions. Use an external visible marker trace if claiming display FPS. Test replacement, repeated repaint, hidden window and reconnect with `cargo test -p videorc-preview` and `cargo test -p videorc-app preview`. Preserve existing Health fields.
3. **Replay before tuning.** On an integrated laptop and discrete control, collect three 60 s runs with a moving test display at 1080p30 and 1080p60, same driver, scale, power and preview size. Verify the D3D11 route and stable input. Save only anonymized relative times and counts. Compare accepted copies to the lesser of source rate and 30 fps. At 60 fps, declining every other input is expected. Stop if the source itself is slow, free slots are exhausted or most loss occurs after copies. Those need different fixes.
4. **Only for confirmed pacing loss**, compare a fractional 30 Hz deadline with small bounded early tolerance against the current rule. Preserve phase across normal jitter, consume a deadline only on successful submit, discard missed periods after stalls, forbid catch-up bursts and reset on replacement. Preserve the nonblocking map and newest completed frame policy. Never add a flush or alter output fps. The existing 29 ms refusal test expresses the old minimum. Document the changed contract and replace that assertion with early, due, too-early and sustained-rate checks only when the hardware result warrants it.

## Acceptance

- On the proposed rule, steady and ±4 ms offset traces above must yield 1,799–1,801 copies in 60 s at either input rate. A 1 s stall gives no backlog of catch-up copies. Full staging never overwrites an unread texture. The original and candidate traces remain reproducible.
- On a healthy 30 fps source, target at least 29 unique preview renders/s, with lower p95 gaps on the affected machine, no higher recording pressure or worse latency on the control. Verify each file with `node scripts/analyze-recording.mjs "<file>" --fps 30 --json` or 60 as appropriate. Any new artifact failure rejects the change.
- Run `pnpm smoke:windows-d3d11-media -- --verify-windows-rust`, `pnpm probe:preview-lifecycle`, `pnpm smoke:recording-studio`, `pnpm smoke:recording-matrix`, `cargo fmt --check --all` and `cargo test -p videorc-backend`. Require passing relevant tests and report unavailable hardware explicitly. Follow AGENTS.md for Windows async test repetition if applicable.

Keep changes within the named files and their tests. Leave the presenter architecture, staging depth, buffer ownership, encoder queues and macOS preview alone. A measurement-only result is valid if the timing hypothesis does not explain the trace. Record that outcome in the index to avoid retuning by guesswork.

## Result · 2026-12-31

One Windows 11 PC (Core Ultra 7, a screen on the Intel GPU and one on a GTX 1650 SUPER), engine only, a CPU Preview ring open, each compose timed for about 11 to 16 s a take.

**The loss is real, and comes and goes.** Of 16 takes at 60 fps, four held a Preview picture for more than 45 ms: 45, 4, 2 and 1 times. Of 10 takes at 30 fps, one did, once (61 ms). No take ran out of staging textures. In the takes with the most, each lost copy followed one late compose: gaps of about 20 and 13 ms instead of 16.7 and 16.7, which left the next copy 28.8 to 29.9 ms after the last.

**Why a compose is late.** The capture thread waits up to 4 ms in `AcquireNextFrame` for a new desktop picture (`WINDOWS_D3D11_CAPTURE_POLL_WAIT_MS`, #3617), and the compose waits for the device's lock meanwhile (`deviceLockWait` up to 4.9 ms). It needs a tick on which the screen has nothing new, so a display that redraws at every refresh hides it. The wait itself is unchanged.

**The rule now.** `CopyPace` keeps a schedule of the Preview's 30 a second and takes a frame up to 6 ms early. A copy a whole interval late starts the schedule again. (It was half an interval at first: CodeRabbit's review found that this cost a custom rate between 30 and 45 fps up to 38% of its copies. Every rate from 31 to 60 fps now gives 29 to 30 a second.) Each copy also moves the schedule an eighth of the way to itself. A first version without that move kept the rate but took frames 50 and 17 ms apart in one of two real takes: its schedule had begun on a late frame, which left the others at the edge of the 6 ms. Replayed over 20 recorded takes from 34 starting points each, that version had long gaps in 55 of 680 runs, the present one in none (32 takes and 1,088 runs for the whole-interval rule).

**After.** Four takes at 60 fps and three at 30 fps, two of them with composes as late as before (gaps up to 21 ms): no picture held for more than 38 ms.

Not measured: an Iris Xe laptop, AMD, the pictures the app's window draws (step 2's render count), or a completely still screen.

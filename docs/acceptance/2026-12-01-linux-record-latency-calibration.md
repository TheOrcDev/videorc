# Linux Record Start/Stop Latency Calibration (ogre), 2026-12-01

Scope: calibrate `LINUX_RECORD_LATENCY_BUDGETS` in `scripts/lib/record-latency-gate.mjs`
for `pnpm smoke:record-latency:gate` on Linux (`VIDEORC_APP=gpui`), parallel to
`WINDOWS_RECORD_LATENCY_BUDGETS` (`2026-11-12-windows-record-latency-calibration.md`).
The macOS and Windows budgets are unchanged.

## Host and build

| Item       | Value |
| ---------- | ----- |
| Commits    | `main` `b0068e425` and `1e3d7d07f` (after `#2770` Linux preview CPU fix) |
| Machine    | `ogre`: T2 MacBook Pro (`MacBookPro15,1`), Intel Core i7-8750H, 16 GB RAM, `btrfs` on `dm-crypt` LUKS |
| GPU        | `renderD128` (`i915`, Intel UHD 630, iHD 26.3.5 VAAPI); `renderD129` (`amdgpu`) quarantined |
| OS         | Omarchy 4.5.0 (Arch Linux), isolated headless Sway (`HEADLESS-1` 1920x1080@60) + Xwayland (`:1`) |
| App        | GPUI app (`VIDEORC_APP=gpui`), debug dev backend (`Videorc` + `videorc-backend`) |
| Scene      | renderer-owned synthetic test pattern, screen-only, CPU compositor |
| Output     | `tutorial-1080p30` (1920x1080 @ 30 fps, 6000 kbps), MKV -> background MP4 export |
| Clips ring | on (30 s); every warm Record hands over from the buffer-only ring |

Procedure: `node scripts/smoke-record-latency-app.mjs --enforce` across 4 runs
(Wayland + X11 on `b0068e425`, Wayland + X11 on `1e3d7d07f`, 5 cycles per run =
4 cold + 16 warm = 20 cycles total). All 20 artifacts passed the recording
analyzer, the first-2-seconds startup-resolution gate, and the wall-duration
gate (1920x1080, 4.03-4.10 s), and 20/20 cycles armed the compositor in place
with 0 restarts.

## Results (cool host: Wayland + X11 on `b0068e425`, Wayland cycles 0-3 on `1e3d7d07f`)

Milliseconds across the cool-host runs (`b0068e425` Wayland & X11, plus the
non-throttled cycles of `1e3d7d07f` Wayland):

| Metric                             | cold range | warm p50 | warm p95 (cool) | throttled X11 (`1e3d7d07f` post-build) |
| ---------------------------------- | ---------: | -------: | --------------: | -------------------------------------: |
| click -> `starting`                |    397-448 |  329-337 |         376-423 |                                    450 |
| click -> `recording`               |    425-506 |  386-395 |     **405-474** |                                    542 |
| click -> remote ack                |    532-554 |  416-435 |         426-515 |                                    586 |
| stop click -> `stopping`           |        7-8 |      7-7 |            9-10 |                                     34 |
| stop click -> `idle`               |    320-323 |  322-325 |     **331-350** |                      693-1114 (PROCHOT) |
| stop click -> remote ack           |    329-364 |  332-392 |         363-392 |                                   1156 |
| idle -> MP4 published              |    650-733 |  615-718 |         738-768 |                                   1140 |

## Why Linux differs from Apple Silicon macOS (`350 ms` warm start / `300 ms` stop)

1. **Start path (`~385-415 ms` warm p50/p95):** `start_session` records ~10
   SQLite WAL autocommit writes (`synchronous = FULL`, Plan 191 durability),
   costing ~20-21 ms per fsync on Linux `btrfs` + `dm-crypt` (`~210 ms` total
   across `ffmpeg-work-permit`, `preview-stop`, `compositor-arm`, and
   `bridge-fifo-open`), plus `clips-stopped` (~77 ms), `startup-barrier`
   (~63 ms), and `bridge-ready` (~17-35 ms).
2. **Stop path (`~325-350 ms` cool p95):** Intel iHD VAAPI flush takes
   `250-300 ms` on Stop (already documented in `recording.rs`,
   `claim_unflushed_handover`), plus ~40 ms of MKV bind and SQLite commit.
   Running immediately after a sustained 22-minute Rust build triggered
   thermal clamping (`800 MHz` PROCHOT) and `recording-output-pressure`, which
   pushed flush times to `693-1114 ms` on the throttled X11 run.

## Enforced Linux budgets (`LINUX_RECORD_LATENCY_BUDGETS`)

Every value carries explicit headroom over cool-host `ogre` p95 while remaining
tight enough to catch real regressions (hung FFmpeg, broken Clips handover, or
VAAPI/PipeWire stall):

- `warmStartClickToRecordingP95Ms`: `750` (headroom over `405-474 ms` cool p95 and `542 ms` warm-throttle p95; fails any `>= 1 s` start stall)
- `coldStartClickToRecordingMs`: `1500` (headroom over `425-718 ms` cold max)
- `stopClickToIdleP95Ms`: `600` (headroom over `331-350 ms` cool VAAPI flush p95; fails `>= 1 s` teardown/flush stalls)
- `finalizationIdleToFinalizedP95Ms`: `5000` (shared across macOS, Windows, and Linux; headroom over `738-1140 ms` p95)

## Post-fix verification (`#2774`, `aba9d14cb`, 2026-12-01)

Verified live on `ogre` in the isolated headless Sway (`HEADLESS-1`
1920x1080@60) + Xwayland (`:1`) lab with `VIDEORC_APP=gpui` and
`h264_vaapi -compression_level 7` on `/dev/dri/renderD128` (`i915` iHD):

| Gate | Session | Result | Key measurements |
| --- | --- | --- | --- |
| `pnpm smoke:record-latency:gate` (`--enforce`) | Wayland | **PASS** (44s) | cold `552 ms`, warm start p50 `394 ms` / p95 `457 ms`, stop p50 `319 ms` / p95 `325 ms`, finalization p95 `689 ms`, 5/5 armed in place |
| `pnpm smoke:record-latency:gate` (`--enforce`) | X11 | **PASS** (44s) | cold `451 ms`, warm start p50 `363 ms` / p95 `423 ms`, stop p50 `319 ms` / p95 `321 ms`, finalization p95 `752 ms`, 5/5 armed in place |
| `pnpm smoke:recording-matrix` | Wayland | **PASS 18/18** (288s) | `4K60` PASS on encoder bridge (`7.15 s`, `60 fps`, `level 5.2`, `bt709/tv`, tail `18 ms`, VAAPI speed `0.555x` vs `0.171x` prior, `renderFps 59.9`); `1080p60:hard` & `4K30:hard` PASS |
| `pnpm smoke:recording-matrix` | X11 | **PASS 18/18** (305s) | `4K60` PASS on encoder bridge (`7.58 s`, `60 fps`, `level 5.2`, `bt709/tv`, tail `12 ms`, VAAPI speed `0.550x`, `renderFps 60.1`); `1080p60:hard` & `4K30:hard` PASS |

# Performance check — scoring calibration

The thresholds in `crates/videorc-backend/src/performance_check.rs` are frozen
budgets. This file records what they were calibrated against. Change a budget
only together with a new row here.

## Budgets

| Signal | Budget | Source |
| --- | --- | --- |
| Encoder speed | >= 0.95 | Encoder pace: FFmpeg output clock (`out_time`) advance per wall second between the first progress report after the warm-up and the first after the measured window; FFmpeg `speed=` (cumulative since process start) only when no clock is reported (see 2026-10-26) |
| Delivered fps | >= 0.95 x target | `encoderBridgeInputFps`, else `renderFps` |
| Skipped + dropped + repeated frames | <= 2 % of the measured window | bridge counters, delta over the window |
| Oldest queued frame | <= 500 ms | `encoderBridgeOutputQueueOldestFrameAgeHighWaterMs` |
| Writer active p95 | <= 60 % of a frame | `encoderBridge(Recording)WriterActiveP95Ms` |
| Compositor tick gap p95 | <= 1.5 frames | `compositorTickGapP95Ms` |
| Encoder pipe write p95 | <= 1 frame | raw / encoded FIFO write p95 |
| Drain after Stop | <= 2000 ms | wall time of `stop_recording` |
| Fast skip of the next rung | speed < 0.5, never on Linux | ogre Omarchy 2026-09-28: VAAPI soft-failed 1440p and skipped 1080p while Record→file @1080p passed |
| OpenH264 synthetic speed / fps / stalls | ignored | ogre Omarchy 2026-09-28: speed ≈ 0.08 at 720p while Record→file @1080p passed |

Each rung: 1.5 s warm-up (discarded) + 4 s measured, hard synthetic content
(per-frame noise), test-pattern source, no microphone.

### Windows: the D3D11 rung (#3117)

The CPU rung records a test pattern with no screen, so on Windows it always
measures the CPU compositor. A take with a monitor and the Media Foundation
encoded bridge composes on the D3D11 path instead. When a take at the rung's
size would feed D3D11 textures to Media Foundation (the same bridge decision
and bitrate rule a Record makes, inside the D3D11 envelope, with no separate
files), the same rung runs again on the D3D11 path
(`windows_d3d11_session::benchmark`). That run uses its own media coordinator
(so a Record pressed during the check never waits on it), the take's
compositor, NV12 pool and Media Foundation encoder, on the first DXGI monitor's
adapter. It uploads the same noise where the captured screen would be, and
drops the encoded frames. Beside that it carries a take's load: it captures
that monitor at the take's poll cadence (each frame stays on the GPU and is
released unused), and each tick it composes the Preview and reads it back to
the CPU as the GPUI Preview reads a take's, into staging of its own that is
counted and dropped. If the capture cannot open, the rung does not start and
the CPU verdict stands. It never touches the Preview the user sees or the
shared compositor. The app's own drawing of the Preview is not in it: the
check holds the Preview still.

The rung keeps its CPU verdict, which the software encoder cap and CPU Go
Live headroom read. The D3D11 measurement rides beside it as `d3d11`, and the
recommendation follows the take's verdict: the D3D11 one when it ran, else
the CPU one. The ladder keeps stepping down until both a CPU verdict and a
take verdict have passed, and stops measuring D3D11 once a take rung has
passed. A D3D11 rung that cannot start
leaves the CPU verdict standing, as a take would fall back.

The fast-skip (a CPU rung whose encoder ran far below realtime also drops the
next rung) is the CPU compositor's evidence. While the take's verdict is still
open it drops only the CPU session of the next rung: a take that composes on
D3D11 there is still measured, and the rung is saved as CPU `skipped` with its
`d3d11` verdict. The wall budget drops both paths. A request the encoder
bridge is ruled out for (the developer opt-out, a profile outside the bridge
envelope) records through legacy FFmpeg, so it gets no D3D11 rung.

The apps read the same take verdict for Recording Output, the automatic apply
and the too-heavy notice (`outputVerdict`, `output_verdict`): the `d3d11`
verdict where a rung has one, down to the take's first pass. The CPU rungs
measured below that pass only finish the CPU ladder and say nothing about a
take.

The CPU's readers keep the CPU ladder whole: the software stream cap and CPU
Go Live headroom read each rung's own verdict, and take their recommendation
and floor from that ladder too (`cpuRecommendation`, `cpu_recommendation`:
the first rung the CPU held, else its floor). `recommended` and `belowFloor`
on the result are the take's and differ wherever the two paths disagree.

| Signal | Budget | Source |
| --- | --- | --- |
| Encoded fps | >= 0.95 x target | frames the encoder returned per second over the measured window |
| Skipped slots | <= 2 % of the measured window | output slots with nothing sent: no composed frame in time, no NV12 texture, or no encoder credit within a frame (#1075's retry) |
| Compose call p95 | <= 1 frame | `compose_scene` round trip: upload, scene and NV12 passes queued |
| Drain after the last slot | <= 2000 ms | `drain_encoder` wall time |

## Measurements

### 2026-09-20 — Apple silicon Mac, macOS, debug backend, VideoToolbox + Metal

`pnpm smoke:performance-check` and `:step-down` (isolated database).

| Rung | Speed | Delivered fps | Oldest queued frame | Writer active p95 | Drain | Verdict |
| --- | --- | --- | --- | --- | --- | --- |
| 3840x2160@30 | 1.03–1.04 | 29.9–30.05 | — | — | 90–129 ms | passed |
| 2560x1440@30 | 1.01 | 30.03 | — | — | 77 ms | passed (forced to fail by the step-down seam) |
| 1920x1080@60 | 1.00 | 60.2 | 50 ms | 2.6 ms | 83 ms | passed |
| 1920x1080@30 | 0.992–1.00 | 29.96–30.01 | — | — | 86–107 ms | passed |

Notes:

- Encoder speed reads 0.99 on a machine with ample headroom because FFmpeg
  counts from process start. The first budget (0.98, copied from
  `RISK_ENCODER_SPEED_MIN`) had no margin against that and was loosened to 0.95.
- A whole check that passes on its first rung takes ~5.8 s; a three-rung
  step-down takes ~17 s. Cancel settles in ~250 ms.
- 4K60 (experimental) records through the legacy FFmpeg capture path and
  publishes no bridge signals, so it is not a ladder rung. The check never
  recommends it; the Output picker shows it as not measured.

### Reference failure — Intel UHD Graphics 600, Windows, 0.9.91 (support bundle 20260920-160103Z)

Not a check run: the real session that motivated the check, scored by the unit
test `uhd_600_bundle_shape_fails_loudly_and_fast_skips`.

| Output | Speed | Delivered fps | Oldest queued frame | Pipe write p95 | Drain |
| --- | --- | --- | --- | --- | --- |
| 2560x1440@30 (OpenH264, CPU compositor) | 0.277 | 2.5 | 12 000 ms | 9 700 ms | > 3 s (we TERMed it) |

Every budget above fails on these numbers by an order of magnitude; the fast
skip also removes the next rung. OpenH264 synthetic scoring still fails this
shape on queue, pipe, drain and finalize.

### 2026-09-28 — Omarchy Linux, i7-8750H + UHD 630 (ogre)

Fresh ladder vs. acceptance Record→file on the same box. The stored
`performance_check_result` was `belowFloor` with every rung `did-not-start`;
the v1 capability key used a constant Linux GPU string and crate `0.9.0`, so
packaged auto-rerun never fired.

| Path | 720p30 | 1080p30 | Notes |
| --- | --- | --- | --- |
| OpenH264 synthetic | speed ≈ 0.08 (would fail the old speed budget) | — | Acceptance Record→file @1080p already PASS |
| VAAPI renderD128 | passed | fast-skipped after a soft 1440 fail | Acceptance Record→file @1080p already PASS |

Scoring change: OpenH264 synthetic no longer uses speed, delivered fps or
stalled frames. Linux never fast-skips mid-ladder. Capability key is now v2
plus desktop app version plus render-node identity.

### 2026-10-26 — Omarchy Linux, i7-8750H + UHD 630 (ogre), packaged 0.13.0

The packaged auto-run failed every rung, so Output said "Nothing held steady on
this computer, not even 540p · 30 fps" and recommended 540p30 (CPU held at
800 MHz by the platform during the run).

| Rung (VAAPI renderD128) | Cumulative speed | Delivered fps | Stalled | Drain | Verdict | Reasons |
| --- | --- | --- | --- | --- | --- | --- |
| 2560x1440@30 | 0.5 | 7.4 | 74 | 8369 ms | failed | speed, fps, stalls, queue, pipe, drain |
| 1920x1080@30 | 0.708 | 14.3 | 29 | 3964 ms | failed | speed, fps, stalls, queue, pipe, drain |
| 1280x720@30 | 0.941 | 30.0 | 0 | 557 ms | failed | `encoder-below-realtime` only |
| 960x540@30 | 0.941 | 30.0 | 0 | 498 ms | failed | `encoder-below-realtime` only |

The same reading at two sizes is the encoder's startup, not its pace. A real
720p30 VAAPI recording on the same box delivered 30.0 fps throughout while the
cumulative speed read 0.866 at 2 s, 0.94 at 5 s, 0.976 at 12 s and 0.99 at 26 s:
a constant ~0.3 s start lag spread over a 5.5 s rung. The speed signal is now
the encoder's pace: how far FFmpeg's output clock moves per wall second between
the first progress report after the warm-up and the first after the measured
window (each pinned to within 20 ms by waiting for the clock to move). The
budget stays 0.95. The 1440p and
1080p rungs fail on every other signal as before.

### 2026-12-14 — Windows 11, Core Ultra 7 PC, GPUI dev app, D3D11 + CPU rungs (#3117)

GPUI debug app on an isolated profile; `VIDEORC_PERFORMANCE_CHECK_FORCE_FAIL_ABOVE_HEIGHT=1080`
so the ladder stepped down from 4K30 and three rungs ran on both paths. The
4K and 1440p verdicts are the seam's; the measurements are real.

| Rung | Path | Delivered / encoded fps | Skipped | Compose call p95 | Writer active p95 | Drain | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 3840x2160@30 | CPU | 30.00 | 0 | — | 3.1 ms | 98 ms | (forced) |
| 3840x2160@30 | D3D11 | 30.00 | 0 | 0.63 ms | — | 0 ms | (forced) |
| 2560x1440@30 | CPU | 30.00 | 0 | — | 1.9 ms | 93 ms | (forced) |
| 2560x1440@30 | D3D11 | 30.00 | 0 | 0.48 ms | — | 0 ms | (forced) |
| 1920x1080@30 | CPU | 30.00 | 0 | — | 1.0 ms | 92 ms | passed |
| 1920x1080@30 | D3D11 | 30.00 | 0 | 0.41 ms | — | 0 ms | passed |

The whole three-rung check took 48 s with both paths (about 6 s per D3D11
rung). The drain reads 0 ms because the encoder had nothing left to drain:
every accepted input was already encoded.

### 2026-12-14 — HP EliteBook 840 G6 (UHD 620), packaged GPUI release build (#3117)

Unsigned release build of this branch, the owner's own profile, no test seam.
The display is 1080p, so the ladder starts at 1080p30 and that was the only
rung.

| Rung | Path | Delivered / encoded fps | Skipped | Compose call p95 | Writer active p95 | Drain | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1920x1080@30 | CPU | 29.82 | 0 | — | 6.5 ms | 146 ms | passed |
| 1920x1080@30 | D3D11 | 30.00 | 0 | 0.81 ms | — | 103 ms | passed |

Recommended 1080p30, which matches this laptop's earlier 1080p screen takes on
the D3D11 path (no drops), and a 25 s Screen + camera take right after it on
the D3D11 path held: capture 30 fps, 0 dropped frames, Health good after 1 s.
The run took 13 s. It does not show the D3D11 rung
failing a weak GPU.

### Reference failure — Intel Iris Xe, Windows, GPUI 0.38.4 (#3117)

Not a check run: a 1080p30 take on the D3D11 path, scored by the unit test
`the_iris_xe_take_fails_the_d3d11_rung_its_cpu_rung_passed`. Its CPU rung had
failed 1080p30 and passed 720p30 (`frames-skipped-or-repeated`,
`encoder-input-no-headroom`).

| Output | Encoded fps | Skipped slots | GPU compose p95 | Quick Sync hold | Verdict |
| --- | --- | --- | --- | --- | --- |
| 1920x1080@30 | 13.3 | 1,026 in 115 s | 36 ms | 266 ms mean | fails fps, skipped, compose |

The test passes the take's GPU compose p95 as the compose call p95. The call
queues GPU work without waiting for it, so on that laptop the encoded-fps and
skipped-slot budgets are the ones expected to fail the rung.

## Still to calibrate

- The D3D11 rung on the Iris Xe tester's laptop. Its first version captured
  no screen and read back no Preview, and passed 1080p30 there while real
  1080p30 takes recorded 11 to 12 fps. The rung now carries both; it still
  misses the app's drawing, and Desktop Duplication delivers a frame only when
  the screen changes, so a still desktop during the check captures less than
  a busy take.

- A real run on the UHD 600 tester's machine (expected: 720p30 or 1080p30).
- The Windows CI runner and one mid-range Windows laptop (D3D11 + Media
  Foundation path, and the OpenH264 fallback).
- An Intel Mac.
- Headroom vs. real load: the benchmark has no screen-capture or camera cost.
  Compare a passed rung against a real screen+camera recording at the same
  output on the weakest machine that passes it.

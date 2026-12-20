# Plan 278: Camera vision foundation

> **Executor instructions**: work the slices in order (F1 and F3 can run
> side by side). Each slice names its "Done when" (unit and CI gates) and
> its "Prove it" (a smoke or an app check). PRs are drafts until their
> batch is done; one PR per area (`AGENTS.md` batching rules apply, and go
> in every helper's brief). Every cargo command goes through
> `node scripts/with-build-slot.mjs`, one at a time; on Warchief wrap
> backend compiles in `flock /tmp/videorc-backend-build.lock`. No product
> code in this plan PR. Plans 274-277 build on these slices; none of them
> may bring its own face detector, ONNX runtime, model downloader or
> speech engine.

## Status

- **Asked by** the coordinator on 2026-12-20, after Neon's cross-model
  reviews of plans 274 (Say it, see it), 275 (Paper deck), 276 (Calm
  light) and 277 (B-cam) each found the same pieces planned two or three
  times: a face detector (276 C2/C4, 277 B2/B5), an ONNX runtime (258
  S10/S11, 274 S5, 275 R1, 276 C4, 277 B5, plus a second copy inside 274
  S6's sherpa-onnx), a model downloader (274 D7), a camera frame reader
  (275 S1, 276 C2, 277 B2) and on-device speech (274 S6). This plan owns
  them once.
- **State:** PLANNED 2026-12-20. Research and plan only; no product code.
  D1-D4 are owner decisions (recommended answers marked); F1 needs none of
  them.
- **Base:** `origin/main` `44d310486` (2026-12-20).
- **Route:** Orchestrator, then Implementation (recording-studio area),
  Claude Hub Opus. Review by Neon (cross-model). F3's packaging half and
  F5's spike are good Neon lanes (wide reading: ONNX Runtime releases,
  sherpa-onnx's build, licences).

## What it is, in one paragraph

Five backend pieces, no UI of their own beyond one Settings list. **F1**
a camera frame reader: any feature reads the camera's newest published
frame at its own rate, whether the frame holds CPU BGRA bytes or a macOS
zero-copy pixel buffer, and sees whether a background effect's cover was
on. **F2/F4** `camera_face`: one face detector per running camera, shared
by every subscriber, Apple Vision on macOS and YuNet on Windows and Linux,
giving boxes, head turn and keypoints inside the process only. **F3** one
ONNX Runtime for Windows and Linux, shipped and signed with the app, plus
a model store that downloads larger models on first use from our own
release storage and checks each against a checksum built into the app.
**F5** `local_stt`: on-device speech on the same microphone tap captions
use, giving words with times and phrase starts, so Say it see it, B-cam's
auto cuts and later voice markers and offline captions share one engine.

## Who builds on what

| Piece                               | Users (plan · slice)                                                                                                                                 |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| F1 camera frame reader              | 275 S1 (pre-effect grey tap, D2), 276 C2 (pulse), 277 B2 (face follow)                                                                               |
| F2 `camera_face`, macOS             | 276 C2 (landmarks for skin patches), 277 B2 (box and yaw)                                                                                            |
| F3 ONNX Runtime and model store     | 258 S10/S11 (selfie segmentation), 274 S5 (PP-OCRv5 on Linux), 275 R1 (hand landmarker off macOS), 276 C4, 277 B5, F4, F5                            |
| F4 `camera_face`, Windows and Linux | 276 C4 (replaces `Windows.Media.FaceAnalysis` and `tract-onnx` YuNet), 277 B5 (replaces BlazeFace)                                                   |
| F5 `local_stt`                      | 274 S6 (replaces its own sherpa-onnx bundle and `say_point_listen.rs`), 277 B4 (phrase starts, not typing), later voice markers and offline captions |

Each of those plans says "depends on plan 278 Fn" in its slice; their
threads update their own plans.

## What exists today (reused)

| Piece                                   | Where                                                                                                                                                        | Used for                                                           |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------ |
| Camera publish points                   | macOS `copy_sample_buffer` (`preview_camera.rs:9234`); Linux and Windows `publish_bgra_frame` / `publish_bgra_frame_at` (:5952-6016)                         | F1's pre-effect tap (D2) sits here                                 |
| macOS zero-copy frames                  | `preview_camera.rs:9295-9313`: with zero-copy on, the stored frame has empty `bytes` and a `RetainedPixelBuffer` (`frame_store.rs:294`, field :435)          | F1 hands the pixel buffer to Vision without a copy                 |
| `FrameStore::latest()`                  | `frame_store.rs:607`                                                                                                                                         | F1 reads the published (post-effect) frame                         |
| Camera effect stage                     | `camera_effect_stage.rs` (effect on: only processed frames or the cover enter the store)                                                                     | F1 reports `Processed` or `Cover`; plan 258 D2 holds by design     |
| Vision through the objc runtime         | `camera_effect_metal.rs:396-453` (`VNGeneratePersonSegmentationRequest`, no extra crate)                                                                     | F2 calls `VNDetectFaceLandmarksRequest` the same way               |
| Fixture camera                          | `camera_fixture.rs`, `VIDEORC_FIXTURE_CAMERA`                                                                                                                | F2 adds a face fixture                                             |
| Caption microphone tap                  | `session_audio.rs:7133` → `captions::offer_caption_frame` (`captions.rs:151`): denoised, microphone only; `downmix_resample_to_16k_mono` (`captions.rs:390`) | F5 listens here; speech check today is RMS only (`:6288`, `:6300`) |
| HTTP, hashing, atomic files, disk space | `reqwest` (rustls), `sha2`, `atomic_file.rs`, `disk_space.rs`                                                                                                | F3's model store needs no new crate for these                      |
| System camera effects poller            | `camera_system_effect.rs`                                                                                                                                    | Not touched here; 277 B2 extends it for Center Stage               |

**Not there:** no ML runtime crate (`ort`, tract, candle, CoreML wrapper);
no face detection; no model download; no on-device speech. The only Swift
in the repo is the macOS camera extension (`apps/desktop/camera-extension`).

## Design rules (each one a test)

1. **Derived data only leaves a worker.** Frames, crops and landmarks stay
   inside the worker that made them. Out go boxes and keypoints (to
   in-process subscribers), numbers and words. Nothing from F1, F2, F4 or
   F5 is written to a file, a log, an event, the support bundle, the remote
   or LAN sockets, or MCP. The reading types are not `Serialize`.
2. **The camera's privacy promise is kept by construction.** F1's default
   mode reads `FrameStore::latest()`, which with a background effect on
   holds only processed frames or the cover (plan 258 D2). The one
   exception, the pre-effect grey tap, exists only if D2 says yes.
3. **No work while nobody listens.** No subscriber: no thread, no copy, no
   detection, no download.
4. **One of each.** One face detector per camera, one ONNX Runtime
   environment per process, one speech engine per session, whatever the
   number of subscribers. The rate is the highest any subscriber asked for.
5. **Never on a hot thread.** Not the capture queue, not the render
   thread, not the audio bus. Workers run below normal priority with a
   capped thread count.
6. **Downloads are pinned.** A model's URL, size and SHA-256 are compiled
   into the app. A file that does not match is deleted, never loaded. No
   model comes from anywhere but our release storage.

## How it works

### F1: the camera frame reader (`camera_frames.rs`)

- `CameraFrameReader::published(max_hz)` and, if D2 allows,
  `CameraFrameReader::pre_effect_grey(max_hz, max_side)`.
- `next()` returns the newest frame not yet seen (by capture time), or
  waits; it never queues: latest wins.
- `CameraFrameView { captured_at, width, height, stage: Raw | Processed |
Cover, pixels }` with `pixels` one of:
  - `Bgra8 { frame: FrameHandle, stride }`: Linux, Windows, the fixture
    camera, and macOS when zero-copy is off or a room keeps CPU bytes;
  - `PixelBuffer(RetainedPixelBuffer)`: macOS zero-copy.
- Helpers every user needs, so nobody writes their own: `luma(max_side)`
  and `bgra(max_side)` (box-filter downscale; locks a pixel buffer
  read-only off the capture thread), and on macOS `pixel_buffer()` for
  Vision.
- **Pre-effect grey tap (D2)**: at the publish points, only while a
  pre-effect subscriber exists, at most 10 Hz, the capture thread writes a
  grey copy at half size or less into a latest-wins slot; it never enters
  a `FrameStore`. Paper deck needs this so a blurred background does not
  hide its sheet (plan 275 S1).
- Status: subscribers, rate, frames skipped, `stage` counts.

### F2: `camera_face` on macOS

- One worker per running camera, started by the first subscription,
  stopped by the last. `camera_face::subscribe(FaceWants { hz, landmarks })`
  returns a handle; dropping it unsubscribes.
- Vision `VNDetectFaceLandmarksRequest` (revision 3: box, yaw, roll,
  pitch, the landmark constellation) on a `VNSequenceRequestHandler`, fed
  F1's pixel buffer (no copy) or a BGRA buffer. When no subscriber wants
  landmarks, `VNDetectFaceRectanglesRequest` (cheaper, same angles).
- `FaceReading { captured_at, stage, faces: [Face { box, confidence, yaw,
roll, pitch, keypoints5, landmarks: Option<…> }] }`, coordinates
  normalized to the camera frame. `keypoints5` (eyes, nose tip, mouth
  corners) exists on every platform, so subscribers that need only those
  are written once; full landmarks are macOS only.
- A frame whose `stage` is `Cover` gives no faces.
- **Budget**: p95 15 ms or less per detection at up to 10 Hz on Apple
  silicon, on a ≤ 480 px input; measured in F2 and reported in status.
- **Face fixture**: `camera_fixture.rs` gains a face mode: a CC0 face
  photo moving on a set path, so smokes know where the face is.

### F3: one ONNX Runtime and the model store (Windows, Linux)

- **Runtime**: the `ort` crate (MIT OR Apache-2.0), pinned, built with
  `load-dynamic`. CI fetches Microsoft's official ONNX Runtime release for
  each platform with a pinned checksum (the way `pnpm ffmpeg:fetch:linux`
  fetches FFmpeg), and the installer ships it beside the backend, signed
  with the app. The backend loads it on first use, so a missing or broken
  library makes the features that need it unavailable with a named reason;
  the app still starts. CPU execution by default; DirectML on Windows only
  where plan 258 S10 measures it worth it.
- **macOS has no ONNX Runtime (D3).** Every macOS user of this plan uses
  an Apple framework: Vision (faces, hands, text, segmentation), Core ML
  (depth in 277 B6), SpeechAnalyzer (F5).
- **One environment**: a process-wide `ort` environment with a capped
  intra-op thread pool (2 threads by default) shared by every session;
  sessions cached per model; a session is built on a worker, never on a hot
  thread.
- **Model store** (`model_store.rs`): a manifest compiled into the app
  (`id`, `version`, files with path, bytes and SHA-256, licence, which
  features use it). Files live in the app data folder under
  `models/<id>/<version>/`.
  - `models.ensure { id }` downloads on first use with resume (HTTP range),
    checks free space first (`disk_space.rs`), verifies SHA-256, then
    publishes with `atomic_file.rs`. A mismatch deletes the file and reports
    `failed: checksum`.
  - `models.status` and a `models.changed` event: `missing | downloading
{ pct } | ready | failed { reason }`; never a path or a URL in events.
  - `models.remove { id }`. Old versions are deleted after a new one is
    ready.
  - Offline: the feature says "This needs a one-time download of N MB".
  - Tiny models ship in the app (D1): YuNet (about 230 KB), the selfie
    segmenter (about 0.5 MB), Silero VAD (about 2 MB). Larger ones (speech,
    OCR, hand landmarker) are downloaded.
- **Settings → General → On-device models**: one list (name, size, what
  uses it, Remove). Kit components only.
- **Remote, LAN and MCP**: `models.*` is not on any allowlist.
- **Cost**: no new service. Downloads come from the release storage the
  updater already uses; the cost is that storage's egress for each user who
  turns on a feature with a large model (the speech model is the largest,
  measured in F5).

### F4: `camera_face` on Windows and Linux

- The F2 API on F3's runtime: OpenCV's YuNet (MIT, about 230 KB, from the
  OpenCV model zoo; a box and five keypoints per face) on the CPU, at a
  320 px input, at up to 10 Hz. Yaw is estimated from the keypoints (the
  nose's offset between the eyes); roll from the eye line; no pitch.
- Replaces plan 276 C4's `Windows.Media.FaceAnalysis.FaceDetector` (box
  only) and its `tract-onnx` YuNet, and plan 277 B5's BlazeFace.
- **Budget**: p95 15 ms or less per detection at 320 px on Warchief's CPU
  and on a mid-range Windows laptop; at most 3 % of one core at 10 Hz.

### F5: `local_stt`, on-device speech behind `captions.rs`

- **Where it listens**: the same tap as captions, the denoised
  microphone-only frame (`captions::offer_caption_frame`), resampled once
  with `downmix_resample_to_16k_mono`. `local_stt` is a provider beside
  the gateway provider inside `captions.rs`, not a second tap.
- **What subscribers get**: `SpeechEvent::PhraseStart { at }`,
  `PhraseEnd { at }`, `Words { text, start, end, final }`, times on the
  session timeline. A subscriber can ask for phrases only (cheap, VAD
  only) or for words.
- **Engines**:
  - macOS 26 and later: `SpeechAnalyzer` with `SpeechTranscriber` (word
    times through `audioTimeRange`) and `SpeechDetector` for phrases. The
    API is Swift-only, so F5 adds a small Swift static library to the
    backend build (or the `speech-rs` bindings if the spike finds them
    sound and licence-clean). Permission: sources disagree on whether
    macOS 26 asks for Speech Recognition as well as the microphone; the
    spike checks on the owner's Mac, the app carries
    `NSSpeechRecognitionUsageDescription`, and any prompt appears only when
    the creator turns on a feature that listens.
  - macOS 25 and earlier: none (D4). Features fall back to their cloud
    path or say they need macOS 26.
  - Windows and Linux: sherpa-onnx (Apache-2.0) with a Moonshine streaming
    English model (MIT; the model 274 S6 chose) and Silero VAD (MIT),
    **built against F3's ONNX Runtime** with `SHERPA_ONNXRUNTIME_LIB_DIR`
    and `SHERPA_ONNXRUNTIME_INCLUDE_DIR`, so there is one runtime, not two.
    Known snag: a pre-installed runtime on a Windows CPU build fails
    sherpa-onnx's CMake today (the import library is only set on its GPU
    branch); the spike patches or works around it. If linking cannot be
    made to work, Moonshine and Silero run directly on `ort` with our own
    greedy decode.
- **Captions stay on the gateway** in this plan. Because `local_stt` sits
  behind `captions.rs` on the same tap, offline captions later are a
  provider switch, not new plumbing.
- **Budget**: under 10 % of one core while transcribing words; under 1 %
  for phrases only; no gateway lease opened (a test asserts it).

## Platforms

|                             | macOS                                       | Windows                                 | Linux (X11 and Wayland)   |
| --------------------------- | ------------------------------------------- | --------------------------------------- | ------------------------- |
| F1 frame reader             | Yes (pixel buffer and BGRA)                 | Yes (BGRA)                              | Yes (BGRA)                |
| F2/F4 `camera_face`         | F2, Vision, landmarks                       | F4, YuNet, five keypoints               | F4, YuNet, five keypoints |
| F3 ONNX Runtime             | None (D3)                                   | Bundled, signed; CPU (DirectML per 258) | Bundled; CPU              |
| F3 model store and Settings | Yes (for any future large Core ML model)    | Yes                                     | Yes                       |
| F5 `local_stt`              | macOS 26+: SpeechAnalyzer; older: none (D4) | sherpa-onnx + Moonshine + Silero on F3  | Same                      |

## Owner decisions

| #   | Question                                                   | Choices                                                                                 | Recommended                                                                        |
| --- | ---------------------------------------------------------- | --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| D1  | How models reach the computer                              | Tiny ones in the app, large ones downloaded on first use / All downloaded / All bundled | **Tiny in the app, large on first use** (checksummed, from our release storage)    |
| D2  | May analysis read the camera before the background effect? | Yes, a small grey copy that never leaves the worker / Never                             | **Yes, grey and small, derived data only** (Paper deck needs it; nothing is shown) |
| D3  | ONNX Runtime on macOS                                      | None, Apple frameworks only / Bundle it there too                                       | **None** (keeps the Mac app smaller; Vision and Core ML cover every macOS use)     |
| D4  | On-device speech on macOS 25 and older                     | None, cloud or off / Run sherpa-onnx there (needs D3's bundle)                          | **None**                                                                           |

## Slices

Battle order:

1. F1 Camera frame reader, every platform (none). Size S, about 4 days.
2. F2 `camera_face` on macOS (F1). Size S-M.
3. F3 One ONNX Runtime and the model store, Windows and Linux (none; D1,
   D3). Size M. Runs beside F1 and F2.
4. F4 `camera_face` on Windows and Linux (F1, F3). Size S.
5. F5 `local_stt` (F3 for Windows and Linux; D4). Size M-L, starts with a
   two-day spike.
6. F6 One build and one smoke per platform on main (F1-F5 merged).

## Slice F1 — Camera frame reader

**Goal:** any backend feature can read the camera's newest frame at its
own rate, in either pixel form, and knows whether it was processed or the
cover.
**Depends on:** none (the pre-effect tap waits for D2; the rest does not).
**Touches:** `crates/videorc-backend/src/camera_frames.rs` (new), the
publish points in `preview_camera.rs` (only the pre-effect slot write,
behind a subscriber check), `frame_store.rs` (read-only accessors if
needed), `CONTEXT.md` (glossary: camera frame reader).
**Done when:** unit tests: latest-wins, never a frame twice, the rate cap
at 5, 10 and 30 Hz; `luma` and `bgra` downscales of a known BGRA pattern
and of a pixel buffer (macOS test) agree within 1 level; `stage` is
`Cover` while a fake stalled segmenter holds the cover; no subscriber
means no copy at the publish point (a counter stays 0); the pre-effect
copy is grey and at most half size; `FaceReading` and `CameraFrameView`
are not `Serialize` (a compile-fail test); fmt, clippy (debug and
release), Windows and Linux CI green.
**Prove it:** new `pnpm smoke:camera-vision -- --reader`: dev app,
isolated profile, the fixture camera; a debug-only `test.cameraFrames.probe
{ hz }` (refused in packaged builds) subscribes and reports frames seen,
rate and stage; require the asked rate within 10 %, `Processed` with Strong
blur on, `Cover` during `test.cameraBackground.segmentationStall`, and
`pnpm perf:gpui` unchanged with no subscriber.
**Out of scope:** any detector; a second camera (plan 275 S3 adds a
source later).

## Slice F2 — `camera_face` on macOS

**Goal:** one shared face detector on macOS that Calm light and B-cam
subscribe to.
**Depends on:** F1.
**Touches:** `camera_face/mod.rs` (API, subscriptions, the worker),
`camera_face/vision.rs` (the Vision requests through the objc runtime,
sharing helpers with `camera_effect_metal.rs`), `camera_fixture.rs` (face
mode with a CC0 photo, its licence note), status fields (rate, p95,
subscribers; never a box).
**Done when:** unit tests on the subscription rules (one worker for three
subscribers, the highest rate wins, the last drop stops the thread,
landmarks requested only when someone wants them); a macOS test finds one
face in each of a small CC0 photo set with the box within 5 % of a hand
label, and none in a face-free photo; `Cover` frames give no faces; the
log and event scan finds no box.
**Prove it:** `pnpm smoke:camera-vision -- --face` (macOS): the face
fixture moves on a known path; `test.cameraFace.probe` (debug only)
subscribes at 10 Hz; the reported box centre tracks the path within 5 %
of the frame, p95 within budget in a release build, and the camera fps and
compositor tick unchanged within 5 %.
**Out of scope:** Windows, Linux; any feature's own use of the box.

## Slice F3 — One ONNX Runtime and the model store

**Goal:** Windows and Linux builds carry one signed ONNX Runtime, and any
feature can ask for a model and get a verified file.
**Depends on:** none; D1 and D3.
**Touches:** `crates/videorc-backend/Cargo.toml` (`ort`, `load-dynamic`,
`cfg(not(target_os = "macos"))`), `ml_runtime.rs` (new: load, the one
environment, the thread cap, the session cache, the unavailable reason),
`model_store.rs` (new), `scripts/fetch-onnxruntime.mjs` (new, pinned
versions and checksums, like the FFmpeg fetch) and the Windows and Linux
packaging, `main.rs` (`models.*` RPCs), app-core and the GPUI Settings
list, `THIRD_PARTY_NOTICES.md` (ONNX Runtime MIT; each bundled model's
licence), the remote, LAN and MCP allowlist tests (no `models.*`).
**Done when:** unit tests: manifest parsing; a download that is
interrupted and resumes; a wrong checksum deleted and reported; too little
disk refused before downloading; an old version removed after the new one
is ready; the runtime missing gives the named reason and the app still
starts. The Windows and Linux CI jobs load the bundled runtime and run a
tiny committed test model (an identity graph) to a known output. The
installer size change is measured and written in the PR.
**Prove it:** `pnpm smoke:camera-vision -- --models` on Linux (Warchief)
and a Windows box: a local fake storage server (never real storage) serves
a test model; `models.ensure` reaches `ready`; a second server serving a
tampered file ends in `failed: checksum` with no file left; with the
server stopped the status says offline. Plus the owner looks at the
Settings list once.
**Out of scope:** any real model's use; DirectML (plan 258 S10 decides).

## Slice F4 — `camera_face` on Windows and Linux

**Goal:** the F2 API on Windows and Linux with YuNet.
**Depends on:** F1, F3.
**Touches:** `camera_face/yunet.rs` (pre- and post-processing, the yaw
and roll estimate), the bundled YuNet model and its MIT notice (D1).
**Done when:** the F2 photo tests pass with YuNet's boxes (5 % of the hand
label) on the Windows and Linux CI jobs; keypoint-based yaw has the right
sign on left and right turned faces; p95 under 15 ms at 320 px on the CI
runner (reported, not gated, on shared runners).
**Prove it:** `pnpm smoke:camera-vision -- --face` on Warchief and on a
Windows box, as in F2, with `pnpm perf:gpui` within budget on Warchief; per
AGENTS.md, Windows process tests run 25 times.
**Out of scope:** Windows Studio Effects' own framing; NPU paths.

## Slice F5 — `local_stt`

**Goal:** on-device phrases and words with real times, one engine for
every feature that listens.
**Depends on:** F3 (Windows and Linux); D4.
**Steps:**

1. **Spike (two days), written up in `docs/local-stt.md`**: sherpa-onnx
   built against F3's runtime on Linux and Windows (the Windows CPU import
   library snag); Moonshine streaming size and speed on Warchief and a
   Windows laptop; on the owner's Mac (macOS 26), SpeechAnalyzer through a
   Swift static library versus `speech-rs`, and whether a Speech
   Recognition prompt appears. Picks the path; if sherpa-onnx cannot share
   the runtime, the fallback is Moonshine and Silero directly on `ort`.
2. `local_stt/` (new): the provider beside the gateway's in `captions.rs`,
   the subscriber API, the engines per platform, the Moonshine model in the
   F3 store (downloaded), Silero bundled.
3. Status (engine, rate, CPU, subscribers; never text) and the honest
   lines ("On-device speech needs macOS 26", "This needs a one-time
   download of N MB").

**Done when:** a committed WAV fixture (licence-clean speech with typing
and desk knocks between phrases) gives phrase starts within 100 ms of hand
labels and no phrase on the typing or the knocks; words within 150 ms of
hand labels on macOS 26 and on Linux; no gateway lease is opened (a test);
the Windows and Linux CI jobs build sherpa-onnx against the bundled
runtime (one ONNX Runtime library in the package, checked by a script).
**Prove it:** `pnpm smoke:camera-vision -- --speech` with the WAV played
into the debug synthetic microphone: the probe (`test.localStt.probe`,
debug only) reports the phrases and words; CPU under 10 % of one core on
the Mac and on Warchief; `pnpm smoke:captions-contract` still green (the
gateway path untouched).
**Out of scope:** switching captions or voice markers to it (later, in
their own plans); languages other than English.

## Slice F6 — One build and one smoke per platform on main

**Goal:** prove the merged foundation once per platform.
**Depends on:** F1-F5 merged.
**Steps:** build the GPUI app from main on the Mac, Warchief and a Windows
box; `pnpm smoke:camera-vision` (all steps that apply);
`pnpm smoke:camera-background -- --effect all` (F1 beside the effect
stage); `pnpm perf:gpui` with no subscriber and with a face and a speech
subscriber.
**Done when:** all green or a named reason per box; then plans 274-277's
dependent slices may start on it.

## Risks and unknowns

- **sherpa-onnx and one runtime.** Its Windows CPU build does not take a
  pre-installed runtime cleanly today, and its default runtime version may
  differ from ours. The spike decides; the fallback (Moonshine on `ort`
  directly) costs a decoder of our own.
- **Package size.** ONNX Runtime adds tens of MB to the Windows and Linux
  packages (measured in F3). The Mac app adds nothing (D3).
- **SpeechAnalyzer permissions** may differ from Apple's documentation;
  the spike settles it before any user sees a prompt.
- **YuNet's yaw is rough** (from five points). B-cam needs only its sign
  and rough size; Calm light needs only the box and keypoints.
- **A slow face detector steals time from the effect stage** on the same
  Neural Engine or CPU. Workers run below normal priority with capped
  threads, and F2/F4 budgets are measured with the background effect on.
- **Downloads fail** (captive portal, proxy, disk full): every failure has
  a named reason, a retry, and the feature stays off until `ready`.
- **Model licences change upstream.** The manifest pins versions; a
  licence is checked when a version is added, and listed in the notices.

## Out of scope

- Any user-facing feature (each lives in plans 274-277 and 258).
- Recognition of who someone is. `camera_face` detects faces; it never
  identifies them, and there is no face print anywhere.
- Text recognition (OCR): plan 274 owns it, on Vision, `Windows.Media.Ocr`
  and PP-OCRv5 on F3's runtime.
- Hand pose: plan 275 R1 owns it, on Vision and on F3's runtime.
- Cloud models and any paid service.
- The Electron app (retired for Mac and Linux).

## Sources

- ONNX Runtime and `ort`: [ort crate](https://crates.io/crates/ort)
  (MIT OR Apache-2.0); ONNX Runtime (MIT).
- YuNet: [OpenCV model zoo](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet)
  (MIT, about 230 KB).
- sherpa-onnx with a pre-installed runtime:
  [OPENVINO.md](https://github.com/k2-fsa/sherpa-onnx/blob/master/OPENVINO.md),
  [Linux install](https://k2-fsa.github.io/sherpa/onnx/install/linux.html);
  the Windows CPU import-library snag:
  [knovum #85](https://github.com/madebyzan/knovum/pull/85).
- SpeechAnalyzer permissions, conflicting:
  [speech-analyzer-cli](https://github.com/simonw/speech-analyzer-cli/blob/main/README.md),
  [Blake Crosley](https://blakecrosley.com/blog/speech-framework-vs-sfspeechrecognizer),
  [speech-rs](https://github.com/doom-fish/speech-rs).
- Vision face tracking: [Apple sample notes](https://github.com/yamazaki8934/VisionFaceTrack).
- Neon's cross-model reviews on PRs #3271, #3272, #3273 and #3274
  ("Cross-plan shared pieces").

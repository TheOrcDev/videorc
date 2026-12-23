# Plan 278: Camera vision foundation

> **Executor instructions**: work the slices in order (F1's two sides and
> F3a can run side by side). Each slice names its "Done when" (unit and CI gates) and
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
- **F5, on-device speech, was stopped by the owner on 2026-12-23. Don't
  start it again without a new decision.** The two models measured on Linux
  found 208 and 172 of 220 test phrases, and the better one (188 MB) was
  trained on GigaSpeech, whose terms limit its recordings to non-commercial
  research. [Plan 274 S6](274-say-it-see-it.md#slice-s6--on-device-hearing-stopped)
  has the details. Speech stays on the gateway.
- **State:** PLANNED 2026-12-20. Research and plan only; no product code.
  D1-D4 are TAKEN AS DEFAULTS 2026-12-20: the owner closed the decision
  page (Q404-Q407) without choosing, so each recommended answer stands
  (see Owner decisions); any of them can still be changed before its
  slice starts. Revised 2026-12-20 after Neon's cross-model review (PR #3275):
  the pre-effect tap covers the SRT camera and Y'CbCr pixel buffers; F1 gains a
  screen side that reads one screen frame on demand (macOS zero-copy,
  Windows D3D11, Linux) for plan 274; F3 is split into F3a (the runtime, with Windows static-CRT,
  signing and sibling-path loading, and the Linux glibc gate) and F3b (the
  model store); F5's Swift code keeps the macOS 12.0 floor with Speech
  weak-linked and asks for no speech-recognition permission; F5 no longer
  claims word times from Moonshine on Windows and Linux.
- **Base:** `origin/main` `44d310486` (2026-12-20).
- **Route:** Orchestrator, then Implementation (recording-studio area),
  Claude Hub Opus. Review by Neon (cross-model). F3a's packaging is
  a good Neon lane (wide reading: ONNX Runtime releases and build flags, licences).

## What it is, in one paragraph

Five backend pieces, no UI of their own beyond one Settings list. **F1**
a camera frame reader: any feature reads the camera's newest published
frame at its own rate, whether the frame holds CPU BGRA bytes or a macOS
zero-copy pixel buffer, and sees whether a background effect's cover was
on; **F1's screen side** does a one-off read of the newest screen frame
(macOS zero-copy, Windows D3D11 texture, Linux CPU bytes), refused while
the screen is hidden. **F2/F4** `camera_face`: one face detector per running camera, shared
by every subscriber, Apple Vision on macOS and YuNet on Windows and Linux,
giving boxes, head turn and keypoints inside the process only. **F3a** one
ONNX Runtime for Windows and Linux, shipped and signed with the app and
loaded only from beside the backend; **F3b** a model store that downloads larger models on first use from our own
release storage and checks each against a checksum built into the app.
**F5** (stopped) `local_stt`: on-device speech on the same microphone tap captions
use, giving partial words within a second, word times where the engine
gives them, and phrase starts, so Say it see it, B-cam's
auto cuts and later voice markers and offline captions share one engine.

## Who builds on what

| Piece                               | Users (plan · slice)                                                                                                                                 |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| F1 camera frame reader              | 275 S1 (pre-effect grey tap, D2), 276 C2 (pulse), 277 B2 (face follow)                                                                               |
| F1's screen side                    | 274 S4 (OCR on macOS) and S5 (OCR on Windows and Linux)                                                                                              |
| F2 `camera_face`, macOS             | 276 C2 (landmarks for skin patches), 277 B2 (box and yaw)                                                                                            |
| F3a ONNX Runtime                    | 258 S10/S11 (selfie segmentation), 274 S5 (PP-OCRv5 on Linux), 275 R1 (hand landmarker off macOS), 276 C4, 277 B5, F4                                |
| F3b model store                     | 274 S5 (OCR models), 275 R1 (hand model)                                                                                                             |
| F4 `camera_face`, Windows and Linux | 276 C4 (replaces `Windows.Media.FaceAnalysis` and `tract-onnx` YuNet), 277 B5 (replaces BlazeFace)                                                   |
| F5 `local_stt` (stopped)            | 274 S6 (replaces its own sherpa-onnx bundle and `say_point_listen.rs`), 277 B4 (phrase starts, not typing), later voice markers and offline captions |

Each of those plans says "depends on plan 278 Fn" in its slice; their
threads update their own plans.

## What exists today (reused)

| Piece                                   | Where                                                                                                                                                                                                                                                                                                                | Used for                                                                                                           |
| --------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| Camera publish points (three)           | macOS `copy_sample_buffer` (`preview_camera.rs:9234`); Linux and Windows `publish_bgra_frame` / `publish_bgra_frame_at` (:5952-6016); the SRT Camera's `publish_srt_frame` (:6032, which also skips CPU bytes under macOS zero-copy, :6352-6355)                                                                     | F1's pre-effect tap (D2) sits at all three                                                                         |
| macOS zero-copy frames                  | `preview_camera.rs:9295-9313`: with zero-copy on and a BGRA device, the stored frame has empty `bytes` and a `RetainedPixelBuffer` (`frame_store.rs:294`, field :435)                                                                                                                                                | F1 hands the pixel buffer to Vision without a copy                                                                 |
| macOS Y'CbCr cameras                    | `copy_sample_buffer` takes NV12 and UYVY buffers as well as BGRA and converts them to BGRA bytes (`preview_camera.rs:9340-9352`); zero-copy is BGRA only                                                                                                                                                             | F1's stored-frame path sees BGRA bytes; the pre-effect tap reads the device buffer and must take NV12 and UYVY too |
| Screen frames                           | macOS: `preview_screen.rs:8958-8985` (zero-copy: empty `bytes`, a `RetainedIoSurface` or `RetainedPixelBuffer`); Windows: `d3d11_frame_store` (`preview_screen.rs:1089`, published :1572, read :848), a D3D11 texture; Linux PipeWire: CPU BGRA bytes; `try_latest_frame_result` (:796)                              | F1's screen side reads each form once, on demand                                                                   |
| `FrameStore::latest()`                  | `frame_store.rs:607`                                                                                                                                                                                                                                                                                                 | F1 reads the published (post-effect) frame                                                                         |
| Camera effect stage                     | `camera_effect_stage.rs` (effect on: only processed frames or the cover enter the store)                                                                                                                                                                                                                             | F1 reports `Processed` or `Cover`; plan 258 D2 holds by design                                                     |
| Vision through the objc runtime         | `camera_effect_metal.rs:396-453` (`VNGeneratePersonSegmentationRequest`, no extra crate)                                                                                                                                                                                                                             | F2 calls `VNDetectFaceLandmarksRequest` the same way                                                               |
| Fixture camera                          | `camera_fixture.rs`, `VIDEORC_FIXTURE_CAMERA`                                                                                                                                                                                                                                                                        | F2 adds a face fixture                                                                                             |
| Caption microphone tap                  | `session_audio.rs:7133` → `captions::offer_caption_frame` (`captions.rs:151`): denoised, microphone only; `downmix_resample_to_16k_mono` (`captions.rs:390`)                                                                                                                                                         | F5 listens here; speech check today is RMS only (`:6288`, `:6300`)                                                 |
| HTTP, hashing, atomic files, disk space | `reqwest` (rustls), `sha2`, `atomic_file.rs`, `disk_space.rs`                                                                                                                                                                                                                                                        | F3b's model store needs no new crate for these                                                                     |
| Windows package gates                   | `scripts/lib/windows-pe-imports.mjs` (W199: no shipped PE may import `VCRUNTIME140*.dll` / `MSVCP140.dll`, :36-41, :228-241; `OWN_BINARIES` must also be `+crt-static`, `gpui-windows-bundle.mjs:107`); `gpui-windows-package-check.mjs:220-240` (every PE Authenticode-valid, signed by our publisher, timestamped) | F3a ships an ONNX Runtime that passes both                                                                         |
| Linux package gate                      | `scripts/lib/gpui-linux-package-check.mjs` (`GLIBC_FLOOR = '2.39'`, :33; checked only on `ELF_PROGRAMS`, :74-80)                                                                                                                                                                                                     | F3a adds the shipped `.so` files to it                                                                             |
| macOS deployment floor                  | `scripts/lib/macos-minos.mjs` (`MACOS_MINIMUM_SYSTEM_VERSION = '12.0'`, :21): no Mach-O in the app may have a newer `minos`                                                                                                                                                                                          | F5's Swift code builds for 12.0                                                                                    |
| System camera effects poller            | `camera_system_effect.rs`                                                                                                                                                                                                                                                                                            | Not touched here; 277 B2 extends it for Center Stage                                                               |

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
   exception, the pre-effect grey tap, exists because D2 (default yes) allows it.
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

### F1's camera side: the camera frame reader (`camera_frames.rs`)

- `CameraFrameReader::published(max_hz)` and (D2, default yes)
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
- **Pre-effect grey tap (D2)**: at all three publish points
  (`copy_sample_buffer`, `publish_bgra_frame_at`, `publish_srt_frame`),
  only while a pre-effect subscriber exists, at most 10 Hz, the capture
  thread writes a grey copy at half size or less into a latest-wins slot;
  it never enters a `FrameStore`. On macOS it reads the device's own
  buffer, whatever its format: BGRA (luma from the three channels), NV12
  (the Y plane as is, the cheapest) or UYVY (every other byte). Paper deck
  needs this so a blurred background does not hide its sheet (plan 275
  S1).
- Status: subscribers, rate, frames skipped, `stage` counts.

### F1's screen side: one screen frame on demand (`screen_frames.rs`)

- One call, on demand, never a stream: `read_latest_screen(max_side) ->
Result<ScreenFrameView, Refused>`. Plan 274 asks for one frame when a
  spoken name needs reading; nothing runs between asks.
- **Refused while hidden.** `try_latest_frame_result`
  (`preview_screen.rs:796`) holds the hidden still while Hide screen is on;
  the screen side refuses with `Hidden` rather than hand over the still or anything
  older (plan 210's promise).
- **The three forms**, same helpers as F1 (`luma`, `bgra`, and on macOS
  the buffer itself for Vision):
  - macOS zero-copy (`preview_screen.rs:8958-8985`): a `RetainedIoSurface`
    or `RetainedPixelBuffer` with no CPU bytes. Vision takes the pixel
    buffer directly; a CPU copy locks the surface read-only off the capture
    thread.
  - Windows: the newest texture in `d3d11_frame_store`. A D3D11 immediate
    context is not thread-safe, so the read is a request to the thread that
    owns the capture's device: it copies the texture into a staging texture
    of the asked size, maps it, copies the bytes out and unmaps, then
    answers. The screen side never touches the device from another thread. When the
    session runs without the D3D11 store (the CPU bridge), the CPU bytes
    are used.
  - Linux (PipeWire, X11 and Wayland alike): CPU BGRA bytes.
- Same rules as F1: not `Serialize`, never logged, never kept after the
  caller's read.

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

### F3a: one ONNX Runtime (Windows, Linux)

- **Crate and loading**: the `ort` crate (MIT OR Apache-2.0), pinned, with
  `load-dynamic`. `ort` needs the library's exact minor version, so the
  backend loads it **only by explicit path beside itself**
  (`ort::init_from(<backend dir>/onnxruntime.dll)` on Windows,
  `<resources>/onnxruntime/libonnxruntime.so.<ver>` on Linux), never by
  name, so a copy in `System32` or `/usr/lib` can never be picked up. At
  load it reads the library's version string and refuses a mismatch with a
  named reason. A missing, broken or mismatched library makes the features
  that need it unavailable; the app still starts.
- **Windows: the CRT (gate W199).** Microsoft's prebuilt `onnxruntime.dll`
  is built with the dynamic CRT and imports `VCRUNTIME140.dll`,
  `VCRUNTIME140_1.dll` and `MSVCP140.dll`, which a clean Windows 11 lacks
  and which `windows-pe-imports.mjs` refuses. F3a therefore **builds ONNX
  Runtime from source with the static CRT** (its build script's
  `--enable_msvc_static_runtime`), at a pinned release tag, in a CI job
  whose output (the DLL and its SHA-256) is stored in our release storage
  and fetched by `scripts/fetch-onnxruntime.mjs` like FFmpeg. The fallback,
  only if the static build fails, is to ship the app-local VC runtime DLLs
  beside it and teach `windows-pe-imports.mjs` to accept a sibling it
  validates; that is a gate change and needs its own review. Only the CPU
  provider is built; DirectML waits for plan 258 S10.
- **Windows: signing.** Every PE in the package must be Authenticode-valid,
  signed by our publisher and timestamped
  (`gpui-windows-package-check.mjs:220-240`). `onnxruntime.dll` (and
  `onnxruntime_providers_shared.dll` if the build emits it) is signed in
  the same step as our own binaries; a Microsoft signature would fail the
  publisher check anyway.
- **Windows: our own binary.** `videorc-backend.exe` is in `OWN_BINARIES`
  (`+crt-static` required). Anything C++ linked statically into it (F5's
  sherpa-onnx, if linked that way) must be built with the static CRT too,
  or W199 fails on the backend itself.
- **Linux: the glibc floor.** `gpui-linux-package-check.mjs` checks
  `GLIBC_FLOOR = '2.39'` only on `ELF_PROGRAMS`. F3a adds every shipped
  shared library (`libonnxruntime.so*`, and sherpa-onnx's if it is
  dynamic) to that check, for `GLIBC_*` and for `GLIBCXX_*` against Ubuntu
  24.04's libstdc++ (F3a pins the exact version from that box), and checks
  that anything linking them uses an `$ORIGIN`-relative `RUNPATH`.
  Microsoft's Linux release is built for an older glibc, so it is expected
  to pass; the gate proves it.
- **macOS has no ONNX Runtime (D3).** Every macOS user of this plan uses
  an Apple framework: Vision (faces, hands, text, segmentation), Core ML
  (depth in 277 B6), SpeechAnalyzer (F5).
- **One environment**: a process-wide `ort` environment with a capped
  intra-op thread pool (2 threads by default) shared by every session;
  sessions cached per model; a session is built on a worker, never on a hot
  thread.
- **Bundled tiny models (D1)**: YuNet (MIT, about 230 KB) and Silero VAD
  (MIT, about 2 MB) ship in the app with F3a. Plan 258's selfie segmenter
  (MediaPipe selfie landscape, about 250 KB; Apache-2.0 per its model card
  as plan 258 records) joins them only after its licence is checked again
  against the exact file we ship.

### F3b: the model store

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
  - Larger models (speech, OCR, hand landmarker) are downloaded (D1).
- **Settings → General → On-device models**: one list (name, size, what
  uses it, Remove). Kit components only.
- **Remote, LAN and MCP**: `models.*` is not on any allowlist.
- **Cost**: no new service. Downloads come from the release storage the
  updater already uses; the cost is that storage's egress for each user who
  turns on a feature with a large model (the speech model is the largest,
  sized in F5).

### F4: `camera_face` on Windows and Linux

- The F2 API on F3a's runtime: OpenCV's YuNet (MIT, about 230 KB, from the
  OpenCV model zoo, bundled; a box and five keypoints per face) on the CPU,
  at a 320 px input, at up to 10 Hz. Yaw is estimated from the keypoints
  (the nose's offset between the eyes); roll from the eye line; no pitch.
- Replaces plan 276 C4's `Windows.Media.FaceAnalysis.FaceDetector` (box
  only) and its `tract-onnx` YuNet, and plan 277 B5's BlazeFace.
- **Budget**: p95 15 ms or less per detection at 320 px on Warchief's CPU
  and on a mid-range Windows laptop; at most 3 % of one core at 10 Hz.

### F5: `local_stt`, on-device speech behind `captions.rs` (stopped)

> **Stopped by the owner on 2026-12-23** (see [Status](#status)). Kept as a
> record of the design; none of it is on main.

- **What its users need** (and nothing more): English, a short grammar of
  pointing phrases and names (plan 274), phrase starts that are not typing
  or knocks (plan 277 B4), **partial words within 1 s** of being spoken,
  and word times where the engine gives them. F5 picks the engines; no
  other plan does.
- **Where it listens**: the same tap as captions, the denoised
  microphone-only frame (`captions::offer_caption_frame`), resampled once
  with `downmix_resample_to_16k_mono`. `local_stt` is a provider beside
  the gateway provider inside `captions.rs`, not a second tap.
- **What subscribers get**: `SpeechEvent::PhraseStart { at }`,
  `PhraseEnd { at }`, `Words { text, start, end, final, timing: exact |
estimated }`, times on the session timeline. A subscriber can ask for
  phrases only (cheap, VAD only) or for words.
- **macOS 26 and later**: `SpeechAnalyzer` with `SpeechTranscriber`
  (volatile results for partials; word times through `audioTimeRange`, so
  `timing: exact`) and `SpeechDetector` for phrases.
  - **Build floor.** The app's floor is macOS 12.0 and `check-macos-minos`
    refuses any Mach-O with a newer `minos`. F5's Swift code is a small
    static library built with `MACOSX_DEPLOYMENT_TARGET=12.0`, links the
    `Speech` framework **weak**, and guards every call with
    `#available(macOS 26.0, *)`, so the backend loads and runs on 12-25
    and the speech features say they need macOS 26. Built with the macOS
    26 SDK. `speech-rs` (MIT OR Apache-2.0) is not used unless the spike
    shows it can build to a 12.0 floor with Speech weak-linked; our own
    Swift glue is the default.
  - **Permission.** SpeechAnalyzer fed our own audio buffers uses the
    microphone permission the app already has (`NSMicrophoneUsageDescription`
    in `gpui-macos-bundle.mjs`), not Speech Recognition; the report of a
    Speech Recognition prompt came from a tool that also calls the older
    `SFSpeechRecognizer` authorization. F5 adds **no**
    `NSSpeechRecognitionUsageDescription` and calls no
    `SFSpeechRecognizer` API. The spike confirms on a packaged
    `Contents/MacOS/videorc-backend` that no prompt appears; only if macOS
    demands one does the key get added, with the owner told first.
- **macOS 25 and earlier**: none (D4). Features fall back to their cloud
  path or say they need macOS 26.
- **Windows and Linux: the model is a streaming Zipformer transducer in
  sherpa-onnx** (Apache-2.0), not Moonshine. sherpa-onnx runs Moonshine
  only as an offline recognizer over VAD-cut chunks, with no partials while
  speaking and no per-word times, which misses the 1 s partials. A
  streaming transducer (`OnlineRecognizer`) gives partials as the words
  come and token timestamps.
  - Default: `sherpa-onnx-streaming-zipformer-en-20M-2023-02-17`, int8
    (the smallest English streaming model, made for small CPUs; about 128
    MB as fp32 and int8 together, the int8 files alone much smaller; F5
    ships only int8 through the F3b store). Step-up if the 20M model's
    word errors on the fixture are too high for plan 274's names:
    `sherpa-onnx-streaming-zipformer-en-2023-06-26`. Both licences are
    confirmed from their model cards in the spike before either enters the
    manifest.
  - Word times come from the transducer's token timestamps
    (`timing: exact`) once the spike measures their lag against hand
    labels and subtracts a fixed calibration; if they are not within 150 ms
    after that, words are marked `timing: estimated` and plan 274 keeps
    its position-in-utterance estimate there.
  - Silero VAD (bundled) gives phrase starts and ends, which reject typing
    and knocks better than the RMS floor.
  - **One runtime**: sherpa-onnx is built against F3a's ONNX Runtime with
    `SHERPA_ONNXRUNTIME_LIB_DIR` and `SHERPA_ONNXRUNTIME_INCLUDE_DIR`
    (and `SHERPA_ONNX_USE_PRE_INSTALLED_ONNXRUNTIME_IF_AVAILABLE`), static
    CRT on Windows. Known snag: on a Windows CPU build its CMake sets the
    import library only on its GPU branch; the spike patches it (and offers
    the patch upstream). If it cannot share the runtime, the fallback runs
    the same Zipformer's encoder, decoder and joiner directly on `ort` with
    our own greedy transducer search.
- **Captions stay on the gateway** in this plan. Because `local_stt` sits
  behind `captions.rs` on the same tap, offline captions later are a
  provider switch, not new plumbing.
- **Budget**: partial words within 1 s of speech; under 10 % of one core
  while transcribing words; under 1 % for phrases only; no gateway lease
  opened (a test asserts it).

## Platforms

|                              | macOS                                                         | Windows                                                               | Linux (X11 and Wayland)                     |
| ---------------------------- | ------------------------------------------------------------- | --------------------------------------------------------------------- | ------------------------------------------- |
| F1 camera side               | Yes (pixel buffer and BGRA; tap takes BGRA, NV12, UYVY)       | Yes (BGRA)                                                            | Yes (BGRA)                                  |
| F1 screen side               | Yes (IOSurface or pixel buffer)                               | Yes (D3D11 staging readback on the device's thread; CPU bridge bytes) | Yes (PipeWire BGRA bytes)                   |
| F2/F4 `camera_face`          | F2, Vision, landmarks                                         | F4, YuNet, five keypoints                                             | F4, YuNet, five keypoints                   |
| F3a ONNX Runtime             | None (D3)                                                     | Built from source, static CRT, signed by us, loaded by path           | Microsoft's release, glibc-checked, by path |
| F3b model store and Settings | Yes (for any future large Core ML model)                      | Yes                                                                   | Yes                                         |
| F5 `local_stt` (stopped)     | macOS 26+: SpeechAnalyzer (12.0 floor kept); older: none (D4) | sherpa-onnx streaming Zipformer + Silero on F3a                       | Same                                        |

## Owner decisions

Taken as defaults on 2026-12-20: the owner closed the decision page
(Q404-Q407) without answering, so the recommended answer for each is what
the slices build. **The owner did not choose these.** Each can be changed
before the slice that uses it starts (D1 and D3 by F3a, D2 by F1's camera
side). D4 has no use while F5 is stopped.

| #   | Question                                                   | Choices                                                                                 | Default taken (recommended; owner did not choose)                                  |
| --- | ---------------------------------------------------------- | --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| D1  | How models reach the computer                              | Tiny ones in the app, large ones downloaded on first use / All downloaded / All bundled | **Tiny in the app, large on first use** (checksummed, from our release storage)    |
| D2  | May analysis read the camera before the background effect? | Yes, a small grey copy that never leaves the worker / Never                             | **Yes, grey and small, derived data only** (Paper deck needs it; nothing is shown) |
| D3  | ONNX Runtime on macOS                                      | None, Apple frameworks only / Bundle it there too                                       | **None** (keeps the Mac app smaller; Vision and Core ML cover every macOS use)     |
| D4  | On-device speech on macOS 25 and older (F5 is stopped)     | None, cloud or off / Run sherpa-onnx there (needs D3's bundle)                          | **None**                                                                           |

## Slices

Battle order:

1. F1 Frame reader, camera side, every platform (none). Size S, about 4
   days.
2. F1 Frame reader, screen side, every platform (none). Size S, about 3
   days. Runs beside the camera side.
3. F2 `camera_face` on macOS (F1 camera side). Size S-M.
4. F3a One ONNX Runtime, Windows and Linux (none; D1, D3). Size M. Runs
   beside F1 and F2.
5. F3b The model store and its Settings list (F3a for its tests on
   Windows and Linux; D1). Size S-M.
6. F4 `camera_face` on Windows and Linux (F1 camera side, F3a; YuNet is
   bundled, so not F3b). Size S.
7. F5 `local_stt`: **stopped by the owner, 2026-12-23**.
8. F6 One build and one smoke per platform on main (all merged).

## Slice F1 — Frame reader, camera side

**Goal:** any backend feature can read the camera's newest frame at its
own rate, in either pixel form, and knows whether it was processed or the
cover.
**Depends on:** none (D2 taken as default yes, so the pre-effect tap is in).
**Touches:** `crates/videorc-backend/src/camera_frames.rs` (new), the
three publish points in `preview_camera.rs` (`copy_sample_buffer`,
`publish_bgra_frame_at`, `publish_srt_frame`: only the pre-effect slot
write, behind a subscriber check), `frame_store.rs` (read-only accessors if
needed), `CONTEXT.md` (glossary: frame reader).
**Done when:** unit tests: latest-wins, never a frame twice, the rate cap
at 5, 10 and 30 Hz; `luma` and `bgra` downscales of a known BGRA pattern
and of a pixel buffer (macOS test) agree within 1 level; the pre-effect
grey of a BGRA, an NV12 and a UYVY buffer of the same picture agree within
2 levels (macOS test); the SRT path writes the tap like the others; `stage`
is `Cover` while a fake stalled segmenter holds the cover; no subscriber
means no copy at any publish point (a counter stays 0); the pre-effect copy
is grey and at most half size; `FaceReading` and `CameraFrameView` are not
`Serialize` (a compile-fail test); fmt, clippy (debug and release), Windows
and Linux CI green.
**Prove it:** new `pnpm smoke:camera-vision -- --reader`: dev app,
isolated profile, the fixture camera; a debug-only `test.cameraFrames.probe
{ hz }` (refused in packaged builds) subscribes and reports frames seen,
rate and stage; require the asked rate within 10 %, `Processed` with Strong
blur on, `Cover` during `test.cameraBackground.segmentationStall`, and
`pnpm perf:gpui` unchanged with no subscriber. On the Mac, a second run
with `pnpm smoke:srt-camera`'s sender as the camera shows the tap on the
SRT path.
**Out of scope:** any detector; a second camera (plan 275 S3 adds a
source later).

## Slice F1 — Frame reader, screen side

**Goal:** plan 274 can read the newest screen frame once, in whatever form
the capture published it, and is refused while the screen is hidden.
**Depends on:** none.
**Touches:** `crates/videorc-backend/src/screen_frames.rs` (new), a
readback request handled on the thread that owns the Windows capture's
D3D11 device (`preview_screen.rs`, beside `d3d11_frame_store`), the shared
`luma` / `bgra` helpers from the camera side.
**Done when:** unit tests: `Hidden` while Hide screen holds the still
(never the still, never an older frame); macOS IOSurface and pixel buffer
reads equal a CPU copy of the same picture within 1 level; on Windows CI,
a D3D11 texture with a known pattern reads back through a staging texture
at the asked size, from the owner thread only (a test that a read from
another thread is turned into a request); the CPU-bridge session uses its
bytes; the Linux CPU path reads its bytes; nothing is kept after the call.
**Prove it:** `pnpm smoke:camera-vision -- --screen` with the fixture
screen source (the smart-scenes fixture apps' content clock): a debug-only
`test.screenFrames.probe` reads one frame, and the smoke matches the clock
cells in it; with Hide screen on it gets `Hidden`. Run on the Mac,
Warchief and a Windows box (awake display, issue #1088).
**Out of scope:** OCR (plan 274); streams of screen frames.

## Slice F2 — `camera_face` on macOS

**Goal:** one shared face detector on macOS that Calm light and B-cam
subscribe to.
**Depends on:** F1 camera side.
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

## Slice F3a — One ONNX Runtime

**Goal:** Windows and Linux packages carry one ONNX Runtime that passes
every existing package gate, loaded only from beside the backend.
**Depends on:** none; D1 and D3.
**Touches:** a CI job that builds ONNX Runtime for Windows from a pinned
tag with `--enable_msvc_static_runtime` (CPU only) and stores the DLL and
its SHA-256 in release storage; `scripts/fetch-onnxruntime.mjs` (new,
pinned versions and checksums for both platforms, like the FFmpeg fetch);
the Windows packaging (the DLL beside the backend, signed in our signing
step) and Linux packaging (`resources/onnxruntime/`);
`scripts/lib/gpui-linux-package-check.mjs` (shipped `.so` files under the
`GLIBC_*` and `GLIBCXX_*` floors, `$ORIGIN` `RUNPATH`) and its tests;
`crates/videorc-backend/Cargo.toml` (`ort`, `load-dynamic`,
`cfg(not(target_os = "macos"))`); `ml_runtime.rs` (new: load by explicit
path, version check, the one environment, the thread cap, the session
cache, the unavailable reason); YuNet and Silero VAD in resources;
`THIRD_PARTY_NOTICES.md` (ONNX Runtime MIT, YuNet MIT, Silero MIT).
**Done when:** `pnpm check:gpui-packaged-app -- --windows` passes with the
runtime in the package (W199: no VC runtime import; every PE signed by our
publisher, timestamped); the Linux package check passes with the new `.so`
checks, and its tests fail on a fixture library that needs a newer
`GLIBC_` or `GLIBCXX_`; `ml_runtime` tests: a library placed in a system
folder is never loaded, a version mismatch gives the named reason, a
missing library leaves the app starting; the Windows and Linux CI jobs load
the bundled runtime and run a tiny committed identity model to a known
output. The package size change per platform is written in the PR.
**Prove it:** install the packaged app on a clean Windows 11 VM (no Visual
C++ Redistributable; the shared Windows VM, checked free first) and on Warchief, and run
the debug-only `test.mlRuntime.probe` through the packaged backend: it
reports the runtime version and the identity model's output.
**Out of scope:** the model store (F3b); DirectML (plan 258 S10 decides).

## Slice F3b — The model store

**Goal:** any feature can ask for a large model and get a verified file;
the creator can see and remove what was downloaded.
**Depends on:** F3a (its CI jobs); D1.
**Touches:** `model_store.rs` (new), `main.rs` (`models.*` RPCs),
app-core and the GPUI Settings list (Settings → General → On-device
models), the remote, LAN and MCP allowlist tests (no `models.*`).
**Done when:** unit tests: manifest parsing; a download that is
interrupted and resumes; a wrong checksum deleted and reported; too little
disk refused before downloading; an old version removed after the new one
is ready; events carry no path or URL; app-core view-model tests for the
list's words.
**Prove it:** `pnpm smoke:camera-vision -- --models` on the Mac, Warchief
and a Windows box: a local fake storage server (never real storage) serves
a test model; `models.ensure` reaches `ready`; a second server serving a
tampered file ends in `failed: checksum` with no file left; with the
server stopped the status says offline. Plus the owner looks at the
Settings list once.
**Out of scope:** any real model's use.

## Slice F4 — `camera_face` on Windows and Linux

**Goal:** the F2 API on Windows and Linux with YuNet.
**Depends on:** F1 camera side, F3a.
**Touches:** `camera_face/yunet.rs` (pre- and post-processing, the yaw
and roll estimate), on the bundled YuNet model.
**Done when:** the F2 photo tests pass with YuNet's boxes (5 % of the hand
label) on the Windows and Linux CI jobs; keypoint-based yaw has the right
sign on left and right turned faces; p95 under 15 ms at 320 px on the CI
runner (reported, not gated, on shared runners).
**Prove it:** `pnpm smoke:camera-vision -- --face` on Warchief and on a
Windows box, as in F2, with `pnpm perf:gpui` within budget on Warchief; per
AGENTS.md, Windows process tests run 25 times.
**Out of scope:** Windows Studio Effects' own framing; NPU paths.

## Slice F5 — `local_stt` (stopped)

> **Stopped by the owner on 2026-12-23. Don't build it.** Its spike ran on
> Linux: 208 of 220 phrases found with the 188 MB model, 172 with the 73 MB
> one, and an unclear licence for the better one (GigaSpeech). See
> [Plan 274 S6](274-say-it-see-it.md#slice-s6--on-device-hearing-stopped).

**Goal:** on-device phrases and partial words within 1 s, with word times
where the engine gives them, one engine for every feature that listens.
**Depends on:** F3a and F3b (Windows and Linux); D4.
**Steps:**

1. **Spike (two days), written up in `docs/local-stt.md`**:
   - Windows and Linux: sherpa-onnx built against F3a's runtime (the
     Windows CPU import-library snag, the static CRT); the 20M streaming
     Zipformer (int8) and the 2023-06-26 one on Warchief and a Windows
     laptop: partial latency, word errors on the fixture's phrases, token
     timestamp lag against hand labels, CPU; both model cards' licences.
     Picks the model. If sherpa-onnx cannot share the runtime, the
     fallback is the same model on `ort` with our own greedy search.
   - macOS: the Swift static library at a 12.0 floor with Speech
     weak-linked, built with the macOS 26 SDK; `check-macos-minos` on the
     result; the packaged backend on the owner's Mac (macOS 26) shows no
     permission prompt beyond the microphone; and it loads on a macOS 12-15
     machine or VM with the speech features reporting "needs macOS 26".
2. `local_stt/` (new): the provider beside the gateway's in `captions.rs`,
   the subscriber API with `timing`, the engines per platform, the chosen
   Zipformer in the F3b store (downloaded), Silero bundled (F3a).
3. Status (engine, model, rate, CPU, subscribers; never text) and the
   honest lines ("On-device speech needs macOS 26", "This needs a one-time
   download of N MB").

**Done when:** a committed WAV fixture (licence-clean speech with typing
and desk knocks between phrases) gives phrase starts within 100 ms of hand
labels and no phrase on the typing or the knocks; partial words arrive
within 1 s of their hand-labelled end on every platform; words within 150
ms of hand labels on macOS 26, and on Windows and Linux either within 150
ms (marked `exact`) or marked `estimated` as the spike found; no gateway
lease is opened (a test); `check-macos-minos` passes with the Swift library
linked; the Windows and Linux CI jobs build sherpa-onnx against the bundled
runtime (one ONNX Runtime library in each package, checked by a script),
and W199 passes for the backend.
**Prove it:** `pnpm smoke:camera-vision -- --speech` with the WAV played
into the debug synthetic microphone: the probe (`test.localStt.probe`,
debug only) reports the phrases and words with their timing marks; CPU
under 10 % of one core on the Mac and on Warchief;
`pnpm smoke:captions-contract` still green (the gateway path untouched).
**Out of scope:** switching captions or voice markers to it (later, in
their own plans); languages other than English.

## Slice F6 — One build and one smoke per platform on main

**Goal:** prove the merged foundation once per platform.
**Depends on:** F1 to F4 merged. F5 is stopped and not part of it.
**Steps:** build the GPUI app from main on the Mac, Warchief and a Windows
box (the packaged app, so the package gates run); `pnpm smoke:camera-vision`
(all steps that apply); `pnpm smoke:camera-background -- --effect all`
(F1 beside the effect stage); `pnpm perf:gpui` with no subscriber and with
a face subscriber.
**Done when:** all green or a named reason per box; then plans 274-277's
dependent slices may start on it.

## Risks and unknowns

- **The four F5 risks below only matter if F5 is ever started again** (the
  owner stopped it on 2026-12-23): sherpa-onnx, the two about
  SpeechAnalyzer, and the small model's accuracy.
- **F5 (stopped): sherpa-onnx and one runtime.** Its Windows CPU build does not take a
  pre-installed runtime cleanly today, and its default runtime version may
  differ from ours. The spike ran the Zipformer on `ort` directly instead,
  which costs a transducer search of our own.
- **Building ONNX Runtime on Windows** with the static CRT is a long CI
  job and one more thing to update per release; it runs only when the
  pinned tag changes, and its output is checksummed like FFmpeg's. If it
  fails, the fallback (app-local VC runtime DLLs) changes a package gate
  and needs its own review.
- **Package size.** ONNX Runtime adds tens of MB to the Windows and Linux
  packages (measured in F3a). The Mac app adds nothing (D3).
- **F5 (stopped): SpeechAnalyzer and old Macs.** A Swift library built carelessly for
  macOS 26 would stop the backend loading on 12-25. The 12.0 floor, weak
  linking and `check-macos-minos` in the Done when would prevent it, and it would
  have to be loaded on an older macOS first. Never started.
- **F5 (stopped): SpeechAnalyzer permissions** were expected to need only the
  microphone. Never confirmed.
- **F5 (stopped): small streaming model accuracy.** Measured on Linux: 208 of
  220 phrases with the 188 MB model, 172 with the 73 MB one
  ([Plan 274 S6](274-say-it-see-it.md#slice-s6--on-device-hearing-stopped)).
- **A screen readback on Windows** touches the capture's D3D11 device. It
  runs only on demand, on the device's own thread, at a reduced size, and
  is timed in the screen-side smoke.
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
  and PP-OCRv5 on F3a's runtime.
- Hand pose: plan 275 R1 owns it, on Vision and on F3a's runtime.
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
- SpeechAnalyzer permissions (the conflicting report comes from a tool
  that also calls `SFSpeechRecognizer` authorization):
  [speech-analyzer-cli](https://github.com/simonw/speech-analyzer-cli/blob/main/README.md),
  [Blake Crosley](https://blakecrosley.com/blog/speech-framework-vs-sfspeechrecognizer),
  [speech-rs](https://github.com/doom-fish/speech-rs).
- sherpa-onnx streaming Zipformer models:
  [small models](https://k2-fsa.github.io/sherpa/onnx/pretrained_models/small-online-models.html),
  [Zipformer transducers](https://k2-fsa.github.io/sherpa/onnx/pretrained_models/online-transducer/zipformer-transducer-models.html).
- Vision face tracking: [Apple sample notes](https://github.com/yamazaki8934/VisionFaceTrack).
- Neon's cross-model reviews on PRs #3271, #3272, #3273 and #3274
  ("Cross-plan shared pieces"), and on this plan, #3275.

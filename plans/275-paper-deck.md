# Plan 275: Paper deck

> **Executor instructions**: work the slices in order. Each slice names its
> "Done when" check and its "Prove it" step. PRs are drafts until their batch
> is done; one PR per area (`AGENTS.md` batching rules apply, and they go in
> any brief handed to a helper agent). D1 to D8 are set to their
> recommended defaults (the owner did not choose; see Owner decisions), so
> S1 can start; any answer the owner gives later replaces its default.

## Status

- **Asked by** the owner on 2026-12-20: one of four ideas picked from "10
  crazier things only Videorc could invent" ("lets plan out these 4"). The
  idea (round 2, no. 7): print a sheet of buttons from Videorc, lay it where
  a camera sees it, cover or tap a printed square, and Videorc runs the
  action: switch scene, start recording, mute, run a takeover. A Stream Deck
  made of paper.
- **State:** PLANNED 2026-12-20. Nothing built. Docs-only PR. Neon's
  cross-model review (PR 3271) folded in on 2026-12-20. Decisions D1 to D8
  DEFAULTED 2026-12-20: the owner closed the decision page (Q387 to Q393)
  without answering, so each takes its recommended answer.
- **Base:** `origin/main` `44d310486` (2026-12-20).
- **Route:** Implementation, Claude Hub Opus (backend detector, intents,
  Studio UI); Neon reviews (cross-model) and takes the research slice R1's
  wide read. Size M for S1 and S2; S3 is size L (it needs capture code
  pulled out of `PreviewCameraShared`); S4 M; R1 research.
- **Depends on plan 278, Camera vision foundation** (written by the B-cam
  thread, plan 277), for the pieces several camera plans share. Paper deck
  brings none of its own:
  - **The camera frame reader** (S1): one helper that reads a camera frame
    whether it holds CPU `Bgra8` bytes or only a `RetainedPixelBuffer`
    (macOS zero-copy). Paper deck's tap is a caller of it.
  - **The `ort` runtime and its checksummed first-use model downloader**
    (R1 only): the MediaPipe hand landmarker on Windows and Linux is
    downloaded and checked through it, never bundled by this plan.
  - Plan 278's `camera_face` and `local_stt` are not used by Paper deck.
  - If S1 starts before 278 has built the reader, S1 builds it to 278's
    spec, in 278's module and under 278's name, never inside `paper_deck/`.
- **Builds on** the camera publish points (`preview_camera.rs`, plan 258's
  stage), the remote-control intents and their debounce
  (`remote_control.rs`, `studio/remote.rs`), scenes (`sceneApply`), video
  takeovers (plan 268, `takeoverShow`), the fixture camera
  (`camera_fixture.rs`) and `resvg` (already in the tree) for the sheet.

## The user problem

A Stream Deck costs money and takes desk space, and most creators have none:
they fumble in menus mid-show or learn shortcuts they forget. Phone remotes
need the phone. A sheet of paper costs nothing, sits anywhere the camera can
see, and can be reprinted with new names in ten seconds.

## Is it new, and is it hard

- **New for creators.** Stream Deck alternatives are hardware (DIY pads,
  where the paper is only a label) or phone apps (Touch Portal, Stream Deck
  Mobile). The round 2 search found no camera-read paper buttons in a
  streaming or recording app.
- **Not research-grade, in its first form.** "A printed square that fires
  when covered" is a proven pattern: Vuforia shipped occlusion-based
  "virtual buttons" on printed targets for a decade (an area of the target
  whose features disappear from the camera's view is a press; its guidance
  is about 10 % of the target per button, away from the border, printed
  large). Fiducial markers (AprilTag) find the sheet reliably and cheaply.
  This plan builds exactly that, in pure Rust, on-device.
- **Research-grade, and kept out of the first slices:** telling a real
  touch from a hand hovering above the square (needs depth, or a
  shadow/fingertip model nobody ships for this), and reading a sheet the
  creator draws by hand with no printed markers. R1 explores the first as a
  go/no-go; S4 does a hand-drawn sheet only inside printed corner markers.

## What exists today (reused)

| Piece                                                                                                                                                                                                                                                       | Where                                                                       | Reused for                                                                                |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| Remote intents (`recordToggle`, `micToggle`, `sceneApply`, `takeoverShow`, `bannerToggle`, `soundPlay`, `clipMark`, ...)                                                                                                                                    | `crates/videorc-backend/src/remote_control.rs` (`RemoteIntent`, `validate`) | A press becomes one of these, validated the same way                                      |
| Debounce buckets (`debounce_kind`, `admit_intent`, 150 ms)                                                                                                                                                                                                  | `remote_control.rs`                                                         | A paper press and a Stream Deck press share the bucket: they never double-toggle          |
| The Studio's intent runner (`execute_remote_intent`)                                                                                                                                                                                                        | `crates/videorc-app-core/src/studio/remote.rs`, `remote_actions.rs`         | A press runs the exact code the on-screen buttons and the Stream Deck run; no second path |
| The remote catalog (scenes, takeovers, banners, sounds; `RemoteSurface`)                                                                                                                                                                                    | `studio/remote.rs`, `remote_lists.rs`                                       | The names printed on the sheet and the S2 action picker                                   |
| Camera publish points: `copy_sample_buffer` (macOS AVFoundation, `:9234`), `publish_bgra_frame` / `publish_bgra_frame_at` (`:5952-5967`: fixture `:6160`, Linux V4L2/FFmpeg `:7010`, Windows DirectShow `:8245`), `publish_srt_frame` (SRT Camera, `:6373`) | `crates/videorc-backend/src/preview_camera.rs`                              | The three places a frame is handed to the detector, before the effect stage               |
| Camera demand on a layout change (`latest_needs_camera`, `iso.camera`; the stop at `live_layout.rs:2405-2418`, the reconcile at `:2445`)                                                                                                                    | `crates/videorc-backend/src/live_layout.rs`                                 | D4: Paper deck adds its own demand bit beside `iso.camera`                                |
| Plan 258's effect stage and its fail-closed rule                                                                                                                                                                                                            | `camera_effect_stage.rs`                                                    | The detector sits beside it, never in an output's path (privacy section)                  |
| The fixture camera (debug only, `VIDEORC_FIXTURE_CAMERA`)                                                                                                                                                                                                   | `camera_fixture.rs`                                                         | S1's smoke draws a printed sheet into the fixture room and covers its squares on cue      |
| SVG rendering (`resvg`, `tiny-skia`)                                                                                                                                                                                                                        | `Cargo.lock`                                                                | The sheet's on-screen preview; the PDF comes from the same SVG                            |
| Settings → Remote (Stream Deck, phone remote)                                                                                                                                                                                                               | `apps/videorc/src/screens/settings/remote.rs`                               | The Paper deck section sits beside the Stream Deck                                        |
| Single camera slot (`AppState::preview_camera`)                                                                                                                                                                                                             | `state.rs`                                                                  | A limit: there is no second scene camera today, so S3's desk camera is analysis-only      |

**New:** `paper_deck/` in the backend (sheet layout, detector, press state
machine, the deck camera in S3), `paperDeck.*` RPCs and events, the sheet
generator (SVG, then PDF), the Studio's mapping and Paper deck UI.

## What the creator gets

### S1, within a week: "Cover a square, the scene changes"

1. **Settings → Remote → Paper deck**: a switch (off by default) and
   **Print Paper deck**. Videorc saves a one-page PDF (A4 or Letter, the
   locale's default, both offered) and opens it. The sheet is a strip of
   six big squares (7 cm), each with its name and an icon:
   **Scene 1, Scene 2, Scene 3** (the creator's first three scenes, by
   name), **Record**, **Mic**, **Clip**. Four small square markers sit at
   the corners.
2. The creator tapes the strip where the webcam sees it: on the wall
   behind, on a shelf, on the monitor's side. The Paper deck section shows
   a live diagram (not the picture): six boxes in the sheet's shape, grey
   while the camera can't see the sheet, outlined when it does, with the
   line "Videorc sees your Paper deck." or "Videorc can't see your Paper
   deck. Put the whole sheet in the camera's view, about 2 m away at most."
3. **Cover a square with a hand for about half a second.** The action runs.
   The Studio's status bar shows "Paper deck · Scene 2" for a moment; the
   Preview is the confirmation. Lift the hand to use it again.
4. Covering two squares at once, or sweeping an arm across, does nothing.
   Stop recording needs a longer hold (1.2 s) so a passing arm can't end a
   take.
5. If the creator doesn't want the sheet on stream, they crop it out of the
   camera box in the Scene editor (the detector reads the whole camera
   frame, not the crop). The panel says so under the diagram.

### Later

- **S2:** choose what each square does (any scene, takeover, banner, sound,
  Record, Mic, System audio, Ring light, Clip, Hide screen), up to 12
  squares, and reprint with the new names.
- **S3:** a desk camera: a second camera pointed at the desk (on a Mac,
  Apple's Desk View camera from an iPhone or a 2024+ MacBook Pro or iMac),
  used only to read the sheet, never shown. The sheet lies flat on the desk
  and the creator taps it like a real deck.
- **S4:** draw your own: print only the corner markers and a dotted grid,
  draw your own buttons, and let Videorc learn them.

## How it works

### The sheet (S1)

- A pure function builds the sheet as SVG from `PaperSheet { id, size:
A4|Letter, layout: Strip6|Grid12, buttons: [{ slot, label, icon }] }`.
  `resvg` draws it for the Settings preview; `svg2pdf` (new dependency,
  MIT OR Apache-2.0) writes the PDF at true scale. A line at the foot says
  "Print at 100 %, not Fit to page", and a 5 cm ruler lets the creator check.
- **Corner markers**: four AprilTags (family 36h11) whose ids encode the
  sheet's print code and which corner (`id = 4 × code + corner`; 36h11's
  587 ids give 146 codes). They give the sheet's place in the picture (a
  homography) and tell two printed sheets apart.
- **An out-of-date print.** Every Print takes a new code, and the Studio
  keeps only the newest code per sheet. A sheet whose code is not current
  (one still on the wall after S2 changed what its squares do) presses
  nothing; the diagram and the chip say "That printed Paper deck is out of
  date. Print it again." So a printed name never runs a different action.
- **Squares**: thick-bordered, high-contrast, each with a different icon so
  no two squares look alike to the detector. No tag inside a square: the
  detector judges a square by whether it still looks like itself.

### The detector (S1), `crates/videorc-backend/src/paper_deck/`

- **Tap.** At each of the three camera publish points, while Paper deck is
  on, at most 10 times a second, the capture thread makes a half-size grey
  copy of the frame and hands it to the deck worker, latest wins. It reads
  the frame through plan 278's frame reader, because on macOS with
  zero-copy on (the Metal default) `copy_sample_buffer` and the SRT Camera
  publish **empty** CPU bytes (`preview_camera.rs:9306`, `:6352-6355`) and
  keep the pixels only in a `RetainedPixelBuffer`. The reader locks the
  `CVPixelBuffer` (`CVPixelBufferLockBaseAddress`, read-only) inside the
  10 Hz gate and reads it in place: the luma plane of a 420v/NV12 buffer,
  a box filter over a BGRA one. It never keeps a pixel buffer past that
  call, so the camera's buffer pool is never held short. CPU frames (V4L2,
  DirectShow, the fixture) are read from their bytes.
- The copy is taken **before** plan 258's effect stage replaces the frame,
  so a blurred background doesn't blind the deck. The copy never enters a
  `FrameStore`, a file, a log or an event (privacy section).
- **Mirroring.** The copy is the camera's own picture, unmirrored: the
  scene's "mirror camera" is drawn by the compositor, never in capture. A
  camera whose driver (or a virtual camera) already mirrors its picture
  would hide every tag, since 36h11 tags don't read backwards. While the
  sheet is not locked, a search that finds no tag tries the flipped copy
  once; if that finds the sheet, the deck reads flipped from then on and the
  panel says "Your camera mirrors its picture. Paper deck reads it anyway."
- **Find the sheet.** The worker runs `kornia-apriltag` (pure Rust,
  Apache-2.0; no C, no OpenCV) over the whole half-size copy every 500 ms
  while the sheet is not locked, with `DecodeTagsConfig::downscale_factor`
  2 for the quad search (0.2.0's name for the C library's
  `quad_decimate`; whether it then decodes at full size like the C
  library is one of the things the S1 step 1 bench measures). Once all
  four corners are found, it
  keeps the homography and searches only the sheet's region (plus a margin)
  every frame. The camera and the sheet don't move, so a corner covered by
  an arm is not "sheet lost": the sheet stays locked while at least two
  corners agree with the kept homography, and for 2 s after the last good
  sighting.
- **Learn the empty look.** The first time the sheet locks with no square
  covered (all squares match the printed design closely), the worker warps
  each square to a 32×32 patch and keeps it as that square's reference. It
  refreshes the reference slowly while the square is plainly uncovered, so
  daylight drift isn't a press.
- **A square is covered** when its patch's normalized cross-correlation with
  its reference falls under 0.5 while the other squares still match (a
  change on every square is lighting or auto-exposure, never a press).
- **Press rules** (a pure state machine, `PressMachine`, `Duration` inputs):
  - Exactly one square covered, continuously, for its hold (400 ms; 1.2 s
    for Stop recording and Hide screen): one press, then that square is
    disarmed until it has been seen uncovered for 300 ms.
  - Two or more covered, or the sheet lost: every hold resets.
  - At most one press a second from the whole sheet.
- **Event**: `paperDeck.press { sheetId, slot }` to the Studio, and
  `paperDeck.status { on, camera, sheet: "unseen" | "locked", squares:
[{ slot, state: "clear" | "covered" | "disarmed", holdPct }] }` at most 5
  times a second while the Paper deck panel is open, once a second
  otherwise. Never a frame, a crop or a coordinate in camera pixels.

### The press becomes an intent (S1)

- The mapping lives in the Studio's settings (`paperDeck.sheets[].buttons[]
.action`), where the remote catalog already lives. S1 writes the fixed
  default (first three scenes, Record, Mic, Clip); S2 lets the creator
  change it.
- On `paperDeck.press`, the Studio maps the slot to a `RemoteIntent`, checks
  it against the **paper allowlist** (pure function, tested), admits it
  through the backend's debounce (`paperDeck.intent`, which calls the same
  `admit_intent` the Stream Deck uses), and runs it with
  `execute_remote_intent`, origin `paper-deck` in the log. No second code
  path to start a session or switch a scene.
- **Paper allowlist**: `recordToggle`, `recordStart`, `recordStop` (long
  hold), `micToggle`, `micMute`, `micUnmute`, `sceneApply`, `takeoverShow`,
  `takeoverHide`, `bannerToggle`, `soundPlay`, `clipMark`,
  `systemAudioToggle`, `ringLightToggle`, `screenHide` (long hold).
  **Never**: `streamStart` (already refused from any remote), `streamStop`
  (D5), `screenShow` and `screenHideToggle` (a reveal must never come from a
  square an arm can cover), window keys, room keys, comment highlight.

### The camera the deck reads (S1, S3)

- **S1: the scene's camera.** There is one camera slot in the backend
  (`AppState::preview_camera`). Paper deck reads whatever camera it holds
  (a USB webcam, the built-in camera, the SRT Camera from plan 255). It
  never opens a camera itself in S1.
- **Camera-less scenes (D4).** A screen-only scene does close the camera
  today: `live_layout.rs:2405-2418` stops it when the latest layout doesn't
  need it and no separate source recording does (`!latest_needs_camera &&
!iso.camera`). The deck would go blind exactly when the creator wants to
  switch back. With D4's recommended answer, S1 adds a Paper deck demand
  bit beside `iso.camera` at both places that read it (the stop above and
  the reconcile at `:2445`), so the camera stays open while Paper deck is
  on (its light stays on, and the panel says so).
- **No segmentation for a camera only the deck uses.** If the creator has a
  background blur or picture on and switches to a screen-only scene, the
  effect stage would keep running Vision segmentation (about 25 ms a frame)
  for a camera no scene shows. While Paper deck is the camera's only
  demand, the capture publishes plan 258's cover into the store without
  segmenting (fail closed, nothing raw stored), and the deck reads its tap
  as usual. When a scene uses the camera again, segmentation restarts and
  the store holds the cover until the first fresh matte (plan 258 D6). A
  test pins both edges.
- **S3: the deck camera.** A second, analysis-only capture at 640×480 and
  15 fps on a different device, that feeds only the deck worker: no
  `FrameStore`, no compositor, no recording. macOS: an `AVCaptureSession`
  on the chosen device, with `AVCaptureDevice.DeviceType.deskViewCamera`
  (macOS 13+; one 420v format; an iPhone 11+ on iOS 16+, or a 2024+ MacBook
  Pro or iMac) listed first as "Desk View". Linux: a second V4L2 device.
  Windows: a second DirectShow or Media Foundation device. Choosing the same
  device as the scene's camera is refused with "That camera is already your
  scene camera. Paper deck reads it there." The camera permission is the
  one Videorc already has.
- **S3 is size L.** Today each capture's lifecycle (the AVFoundation
  session, the FFmpeg DirectShow and V4L2 pipes) is tied to
  `PreviewCameraShared`. S3 first pulls the open, read and close steps out
  into capture primitives both the scene camera and the deck camera call,
  with the scene camera's tests unchanged, and only then adds the deck
  camera.

### Studio UI (S1, S2)

- **Settings → Remote → Paper deck** (beside Stream Deck): the switch, the
  camera line (S1: "Reads your scene camera."; S3: a picker), the diagram,
  Print Paper deck, and in S2 the squares list (one row per square: name on
  the sheet, action, hold).
- **Status bar** chip "Paper deck" while on (dim while the sheet is unseen);
  for 900 ms after a press it reads "Paper deck · <action>". A click opens
  the section.
- **⌘K**: "Print Paper deck", "Paper deck settings".
- Kit components only (Switch, Button, Select, StatusBarAction); no kit
  change, so no videorc-ui twin PR.

## Privacy

- The deck reads raw camera frames in memory, the same frames the camera
  already captures. Nothing leaves the machine; S1 to S4 download no model
  and call no service (R1's optional model comes through plan 278's
  checksummed downloader, on Windows and Linux only).
- The grey copy lives in the worker's one-slot buffer and is dropped on the
  next frame. It is never stored, logged, written to a support bundle,
  shown, or sent to an agent. Events carry square states only.
- Plan 258's promise (no raw frame reaches any output with an effect on)
  holds: the deck is not an output, and the Paper deck diagram is drawn
  from square states, never from the picture.
- The Phone remote, MCP and Stream Deck never see Paper deck events.
- Off by default; on only while the Studio runs.

## Performance budget (laptop, recording or streaming)

| Step                                                                                        | Budget                                           | How it's measured                                           |
| ------------------------------------------------------------------------------------------- | ------------------------------------------------ | ----------------------------------------------------------- |
| Grey half-size copy on the capture thread, ≤ 10 Hz (CPU bytes, or a locked `CVPixelBuffer`) | ≤ 1 ms per copy at 1080p                         | Unit bench + capture timing stats                           |
| Sheet search, `downscale_factor` 2, every 500 ms while unseen                               | ≤ 25 ms per search on an M1 / 11th-gen i5        | Bench on fixtures, S1 step 1, before anything else is built |
| Locked tracking (sheet region + 6 to 12 patches)                                            | ≤ 4 ms per frame                                 | Same                                                        |
| Whole deck, average                                                                         | ≤ 3 % of one core; no compositor tick regression | `pnpm perf:gpui` deck on vs. off, 1080p60 recording         |
| Memory                                                                                      | ≤ 10 MB                                          | Worker buffers counted in status                            |

The AprilTag 2 paper reports ~22 ms for a 640×480 frame at decimation 2 on
2016 hardware (the C library). No published number exists for
`kornia-apriltag`, so S1's first step benchmarks it on the fixture sheets
(time and the distance it still reads a 7 cm sheet at) before the tap, the
RPCs or the UI are built. If it misses the budget, S1 switches to the
AprilTag C library (BSD-2-Clause, via `apriltag-sys`) then, not at the end.
The full search runs only twice a second, and the locked path skips it.

## Platforms

|                          | macOS                                                       | Linux (X11 and Wayland)                                                                       | Windows                                                                                               |
| ------------------------ | ----------------------------------------------------------- | --------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| S1 scene camera tap      | `copy_sample_buffer` (zero-copy: read through 278's reader) | V4L2 `publish_bgra_frame`                                                                     | DirectShow pipe `publish_bgra_frame` (`preview_camera.rs:8245`, the only Windows camera path on main) |
| SRT Camera as the source | yes, `publish_srt_frame` (zero-copy: 278's reader)          | not shipped (plan 255 is macOS)                                                               | not shipped                                                                                           |
| Detector, press machine  | same pure Rust                                              | same                                                                                          | same                                                                                                  |
| S3 deck camera           | AVFoundation, Desk View                                     | second V4L2 device                                                                            | second DirectShow / MF device                                                                         |
| Status bar chip          | yes                                                         | yes                                                                                           | yes                                                                                                   |
| Print                    | PDF opened in Preview                                       | PDF opened with `xdg-open`                                                                    | PDF opened with the default app                                                                       |
| R1 fingertip check       | Vision hand pose (macOS 11+, free)                          | MediaPipe hand landmarker (Apache-2.0) on plan 278's `ort` runtime, fetched by its downloader | same as Linux                                                                                         |

Wayland has nothing to say about cameras, so Paper deck works on Wayland
exactly as on X11. Proof order: Mac in S1, the Warchief Linux lab and a
Windows box in P1.

## Licences and cost

- `kornia-apriltag` Apache-2.0 (one transitive dependency, `atomic-wait`,
  is BSD-2-Clause). `svg2pdf` MIT OR Apache-2.0. `resvg` already in the
  tree.
- No tool checks licences on main: `pnpm audit:rust`
  (`scripts/audit-rust.mjs:76-90`) runs only `cargo audit` (RustSec
  advisories), and there is no `cargo-deny` or `deny.toml`. S1 records each
  new crate and its licence by hand in `THIRD_PARTY_NOTICES.md`, as the
  other third-party code is.
- Apple Vision hand pose: part of macOS, free. MediaPipe hand landmarker:
  Apache-2.0, about 8 MB, only if R1 says go, downloaded on first use
  through plan 278 (its notice is 278's to record).
- No paid service, no cloud, no new running cost.

## Owner decisions

**Defaulted, not chosen.** The owner closed the decision page (Q387 to
Q393, D1 to D7) on 2026-12-20 without answering, so every decision takes
its recommended answer below; D8 was never on the page and takes its
recommendation too. The owner did not choose any of them. Each default is
reversible (a name, a setting, a constant or a slice order), and an answer
the owner gives later replaces it before the slice it touches starts.

| #   | Question                    | Choices                                                             | Default (recommended; owner did not choose)                        |
| --- | --------------------------- | ------------------------------------------------------------------- | ------------------------------------------------------------------ |
| D1  | Name                        | Paper deck / Paper buttons / Desk deck                              | **Paper deck**                                                     |
| D2  | Which camera first          | The scene camera (sheet on the wall) / A desk camera first          | **The scene camera**: no second camera to set up, usable in a week |
| D3  | The gesture                 | Cover and hold / Cover and lift (fires on release) / Two steps      | **Cover and hold**: 0.4 s, 1.2 s for Stop and Hide screen          |
| D4  | Camera-less scenes          | Keep the camera open while Paper deck is on / The deck sleeps there | **Keep it open**, and say so in the panel                          |
| D5  | End a livestream from paper | Never / With a 2 s hold                                             | **Never**: a livestream ends on the computer                       |
| D6  | Feedback on a press         | Status bar chip only / Chip plus a soft click in the headphones     | **Chip only**: no sound can leak into the recording                |
| D7  | Free or Premium             | Free / Premium                                                      | **Free**: on-device, no running cost                               |
| D8  | Paper sizes                 | Locale default with both offered / Ask every time                   | **Locale default, both offered**                                   |

## Slices

Battle order:

1. S1 Wall strip on the scene camera (plan 278's frame reader) — about a
   week
2. S2 Choose what each square does (S1)
3. S3 Desk camera (S1) — size L
4. S4 Draw your own sheet (S1)
5. R1 Fingertip check, research go/no-go (S3; plan 278's `ort` runtime
   and downloader off macOS)
6. P1 One build and one smoke per platform on main (S1, S2 merged)

## Slice S1 — Wall strip on the scene camera

**Goal:** print a six-square strip, tape it where the webcam sees it, cover
a square, and the scene changes, Record starts or stops, the mic mutes, or a
clip is saved.
**Depends on:** D1 to D4 (defaulted); plan 278's camera frame reader (or S1
builds it to 278's spec, in 278's module).
**Touches:** `crates/videorc-backend/src/paper_deck/` (new: `sheet.rs`
layout and SVG, `detect.rs` tag search and patches, `press.rs`
`PressMachine`, `worker.rs`, `mod.rs` RPCs), `preview_camera.rs` (the tap at
the three publish points, one call each: `copy_sample_buffer`,
`publish_bgra_frame_at`, `publish_srt_frame`; the cover without segmenting
while only the deck uses the camera), `live_layout.rs` (the Paper deck
demand bit beside `iso.camera`), `THIRD_PARTY_NOTICES.md`,
`camera_fixture.rs` (a debug-only
printed-sheet mode), `main.rs` (`paperDeck.configure`, `paperDeck.status`,
`paperDeck.intent`, `paperDeck.print`, `test.paperDeck.cover` debug only),
`videorc-protocol`, `videorc-app-core` (`studio/paper_deck.rs`: settings,
default mapping, allowlist, press → intent), `apps/videorc`
(`screens/settings/remote.rs` section, status bar chip, ⌘K), `CONTEXT.md`
(glossary: Paper deck, square, sheet), `docs/remote-control.md` (the paper
allowlist and why it is not a remote socket).
**Steps:**

0. (Answered by the review from `origin/main`: a screen-only scene closes
   the camera, `live_layout.rs:2405-2418`; Windows cameras publish only
   through `publish_bgra_frame`, `preview_camera.rs:8245`.)
1. `sheet.rs` (the Strip6 layout and its SVG, enough to render fixtures),
   then the `kornia-apriltag` bench on those fixtures: time per search at
   1080p half-size with `downscale_factor` 2, and the farthest scale it
   still reads. Over budget: switch to `apriltag-sys` now.
2. `detect.rs` and `press.rs`: pure, with fixture images rendered from the
   SVG under a perspective warp, blur, noise, a lighting step and a
   mirrored copy; then the PDF and the SVG snapshot tests.
3. The tap at the three publish points through plan 278's frame reader,
   and the worker (latest wins, ≤ 10 Hz, before the effect stage); the
   demand bit in `live_layout.rs`; the cover without segmenting while only
   the deck uses the camera.
4. RPCs and events; `paperDeck.intent` through `admit_intent`; the print
   code and the out-of-date refusal.
5. The Studio: settings, default mapping, allowlist, the runner, the panel,
   the chip, ⌘K.
   **Done when:** `cargo test -p videorc-backend paper_deck` passes: the
   sheet is found under 30° tilt and at 2 m-equivalent scale; one covered
   square for 400 ms is one press; 399 ms is none; a sweep across all six
   squares is none; a lighting step on the whole sheet is none; a covered
   corner keeps the lock; the square re-arms only after 300 ms uncovered;
   Stop needs 1.2 s; a mirrored sheet is found and presses; a sheet with
   an old print code presses nothing and reports out of date. Tap tests: a
   zero-copy frame with empty bytes still gives the deck its grey copy, and
   no `RetainedPixelBuffer` outlives the tap call. Layout tests: with Paper
   deck on, a screen-only scene keeps the camera; with it off, the camera
   stops as today. Effect tests: with a blur armed and only the deck using
   the camera, the store holds the cover and the segmenter is not called;
   when a scene takes the camera again the store holds the cover until the
   first fresh matte. App-core tests: the default mapping, the allowlist
   refuses `streamStop`, `screenShow` and `screenHideToggle`, a press runs
   through `execute_remote_intent`. fmt, clippy, `pnpm test:scripts` clean.
   **Prove it:** new `pnpm smoke:paper-deck`: the dev app with the fixture
   camera showing the printed strip, `test.paperDeck.cover` covering a
   square for 600 ms at a time: Scene 2 then Scene 1 confirmed through
   `compositor.status`; Record starts and a 3 s take passes the analyzer;
   Mic mutes; a sweep makes no press; Stop with a 600 ms cover does nothing
   and with 1.4 s stops; in a screen-only scene, covering Scene 1 brings
   the camera scene back. Then `pnpm smoke:camera-background -- --effect
all` unchanged (the deck must not weaken plan 258's promise), and `pnpm
perf:gpui` deck on vs. off (the budget table). Then the owner's check on
   the Mac: print, tape, cover Scene 2.
   **Out of scope:** remapping, a second camera, Windows and Linux proof
   runs (P1).

## Slice S2 — Choose what each square does

**Goal:** any allowlisted action on any square, up to 12 squares, reprinted
with the names.
**Depends on:** S1.
**Touches:** `studio/paper_deck.rs` (mapping, per-action hold), the Paper
deck section (squares list with Select per row), `sheet.rs` (Grid12 layout,
names from the catalog, long names shortened to fit), the remote catalog.
**Done when:** app-core tests: each allowlisted action maps and validates;
a deleted scene or takeover leaves the square "Not set" and a press says
"Paper deck: that square has no action" in the chip; the sheet SVG
snapshot for Grid12 with long names.
**Prove it:** `pnpm smoke:paper-deck` gains a takeover square and a sound
square on a Grid12 fixture sheet; the takeover's first frame shows in the
recording.
**Out of scope:** more than one sheet at once (a later choice).

## Slice S3 — Desk camera

**Goal:** a second camera, pointed at the desk, read only by Paper deck;
the sheet lies flat and the creator taps it.
**Depends on:** S1.
**Touches:** first the capture primitives pulled out of
`PreviewCameraShared` in `preview_camera.rs` (AVFoundation session, the
FFmpeg DirectShow and V4L2 pipes: open, read, close), with the scene
camera moved onto them and its tests unchanged; then `paper_deck/camera.rs`
(new, per platform, analysis-only capture at 640×480 15 fps on those
primitives), the camera picker in the Paper deck section, `devices.list`
(Desk View marked), the A4 desk layout.
**Done when:** the scene camera's existing tests and `pnpm
smoke:recording-studio` pass unchanged after the extraction; tests prove the
deck camera's frames reach only the deck
worker (no `FrameStore`, no compositor source, no source registry entry); the
same device as the scene camera is refused; unplugging it says "Videorc
can't see your Paper deck camera." and the deck goes quiet.
**Prove it:** the macOS by-eye check with an iPhone's Desk View and with a
second USB webcam; the Linux lab box with a second V4L2 device; recording
analyzer shows the deck camera in no artifact.
**Out of scope:** showing the deck camera in a scene (that is a second scene
camera, a separate plan).

## Slice S4 — Draw your own sheet

**Goal:** print only the corner markers and a dotted grid, draw your own
buttons, and Videorc learns them.
**Depends on:** S1.
**Touches:** `sheet.rs` (DrawYourOwn layout), `detect.rs` (learn references
on "Learn my sheet", reject a square too plain to tell from its cover), the
section's learn flow ("Take your hands off the sheet, then press Learn").
**Done when:** fixture tests: a learned hand-drawn grid presses like a
printed one; a blank square is refused with "Square 4 is too plain to read.
Draw something bolder in it."
**Prove it:** the smoke on a hand-drawn fixture sheet; the owner by eye with
a marker pen.
**Out of scope:** sheets with no printed markers (research-grade).

## Slice R1 — Fingertip check (research, go/no-go)

**Goal:** fewer false presses from a passing arm: a square presses only
when an index fingertip is inside it.
**Depends on:** S3 (it matters most on a desk).
**Touches:** a spike branch only until go: Vision
`VNDetectHumanHandPoseRequest` on macOS (index tip, confidence ≥ 0.5) and
the MediaPipe hand landmarker elsewhere, on plan 278's `ort` runtime and
fetched by its checksummed first-use downloader (this plan adds no runtime
and no downloader of its own), run only on frames where a square is
already covered.
**Done when (go):** on 30 minutes of recorded deck footage (owner's desk,
two lighting setups) false presses fall by at least 80 % with no missed
deliberate presses, within the performance budget. Otherwise no-go,
written down here.
**Out of scope:** telling a touch from a hover (needs depth; research-grade).

## Slice P1 — One build and one smoke per platform on main

**Goal:** prove the merged work in the real app on each platform once.
**Depends on:** S1, S2 merged.
**Steps:** build the GPUI app from main on the Mac, the Warchief Linux lab
(through its wrapper, debug build rule) and a Windows box; run `pnpm
smoke:paper-deck` and `pnpm smoke:recording-studio` on the Mac,
`smoke:paper-deck` on Linux and Windows; `pnpm perf:gpui` on the Mac.
**Done when:** all green, and the owner checks a printed strip by eye on the
Mac.

## Risks and unknowns

- **False presses.** An arm reaching for a mug, a cat, a person walking
  past. Mitigations: one square at a time, a hold, a re-arm, one press a
  second, longer holds for Stop and Hide, no Go Live or End livestream. R1
  if it still happens on a desk.
- **Distance and focus.** A webcam focused on a face can blur a sheet 2 m
  behind. Big squares (7 cm) and corner markers sized for 2 m; the panel
  says plainly when the sheet can't be read. Measured in S1 with a real
  1080p webcam.
- **Auto-exposure.** A hand entering the frame shifts exposure on every
  square; the "every square changed" rule ignores it.
- **The sheet on stream.** With the scene camera it is in the picture unless
  cropped. The panel says how to crop it out; some creators will want it in.
- **Another crop can undo that crop (plan 277).** B-cam's B1 draft builds
  its close-up crop from the full frame and replaces the camera's crop.
  Cutting to B-cam would then show a paper strip the creator cropped out.
  Plan 277 must compose its crop inside the user's crop (the visible area);
  raised on PR 3271 and to the B-cam thread. Any later camera reframing
  (Focus zoom is screen-only, so not today) needs the same rule.
- **Camera-less scenes** (D4): keeping the camera open costs its light and a
  little power; no segmentation runs for it (above).
- **Mirrored cameras.** A camera that mirrors in its driver hides every tag
  until the flipped search finds it; a camera that flips mid-show loses the
  lock for one search (500 ms).
- **Zero-copy reads.** Locking a `CVPixelBuffer` 10 times a second on the
  capture thread is the same work the CPU copy path already does at the
  full rate; the bench in S1 confirms it stays under 1 ms.
- **Performance** on older Intel laptops while recording 1080p60: measured
  first in S1, with the AprilTag C library as the early fallback.
- **Paper scale.** A sheet printed "fit to page" is a little smaller; the
  detector uses the markers, so scale doesn't matter, only legibility.

## Out of scope

- Showing a second camera in a scene.
- Phone-in-browser deck reading: the Phone remote page is served over the
  LAN without TLS (docs/remote-control.md "Why not TLS"), and browsers only
  give a page a camera in a secure context.
- Paper deck in the talk-show room's guests' cameras.
- The Electron app (retired for Mac and Linux).

## Prior art and sources

- Vuforia virtual buttons (occlusion on printed targets):
  https://library-archive.vuforia.com/articles/Solution/How-To-Implement-Virtual-Buttons.html
- AprilTag 2, Wang and Olson, IROS 2016:
  https://april.eecs.umich.edu/media/media/pdfs/wang2016iros.pdf
- kornia-apriltag (pure Rust, Apache-2.0): https://lib.rs/crates/kornia-apriltag
  and its `DecodeTagsConfig` (`downscale_factor`):
  https://docs.rs/kornia-apriltag/latest/kornia_apriltag/struct.DecodeTagsConfig.html
- apriltag-rust (C library binding, BSD-2-Clause):
  https://github.com/jerry73204/apriltag-rust
- Desk View camera, WWDC22 "Bring Continuity Camera to your macOS app":
  https://developer.apple.com/videos/play/wwdc2022/10018/
- Vision hand pose, WWDC20 "Detect Body and Hand Pose with Vision":
  https://developer.apple.com/videos/play/wwdc2020/10653/
- MediaPipe hand landmarker (Apache-2.0 model card):
  https://huggingface.co/litert-community/MediaPipe-HandLandmarker-Full
- The ideas list (round 2, no. 7), Live page "10 crazier things only
  Videorc could invent".

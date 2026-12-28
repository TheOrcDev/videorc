# Plan 277: B-cam, a second camera angle from one webcam

> **Executor instructions**: work the slices in order. Each slice names its
> "Done when" (unit and CI gates) and its "Prove it" (a smoke or an app
> check). PRs are drafts until their batch is done; one PR per area
> (`AGENTS.md` batching rules apply, and go in every helper's brief). Every
> cargo command goes through `node scripts/with-build-slot.mjs`, one at a
> time; on Warchief wrap backend compiles in
> `flock /tmp/videorc-backend-build.lock`. No product code in this plan PR.

## Status

- **Asked by** the owner on 2026-12-20, from the round 2 ideas page "10
  crazier things only Videorc could invent" (idea 9, B-cam): "lets plan out
  these 4". The idea: Videorc makes a second angle from the one webcam and
  cuts to it on emphasis or on a key, like a two-camera show.
- **State:** PLANNED 2026-12-20. Research and plan only; no product code.
  Decisions D1-D10 are TAKEN AS DEFAULTS 2026-12-20: the owner closed the
  decision page (Q394-Q399) without choosing, so every recommended answer
  stands (see Owner decisions). Each is a setting or a constant and can
  still be changed before the slice that uses it starts.
  Revised 2026-12-20 after Neon's cross-model review (PR #3274): B-cam
  composes inside the creator's own camera crop, the popover shows a
  framing sketch instead of a live thumbnail, Center Stage is read by the
  existing system-effect poller, and every shared piece (the camera frame
  reader, face detection, the ONNX runtime and model downloads, on-device
  speech) now comes from
  [plan 278, Camera vision foundation](278-camera-vision-foundation.md),
  which plans 274, 275 and 276 share.
- **Paused; B1 moves to plan 279** (owner, 2026-12-21, plan 279 D5 /
  Q418): B1's close-up is built as a crop angle in
  [plan 279, Multi-camera](279-multi-camera.md) slice M11, cut by the same
  keys as a real camera, with no `apply_camera_angle` step of its own. B1 is
  done once M11 merges; the app calls it a close-up. B2,
  B3 and B4 stay here, paused; when they resume they target plan 279's
  cut. B6 and B7 are unchanged.
- **Base:** `origin/main` `44d310486` (2026-12-20).
- **Route:** Orchestrator, then Implementation (recording-studio area),
  Claude Hub Opus. Review by Neon (cross-model). B6 (the research spike) is
  a good Neon lane for the reading half and an Opus lane for the Metal half.
- **Builds on** the camera pipeline (plan 258's effect stage, the per-camera
  setting), the compositor's snapshot choke point (plan 269's Focus zoom,
  `apply_focus_zoom_for_tick`), scene transitions, saved-scene keys and the
  separate source recordings (plan 157). Face detection, the frame reader
  and the ONNX runtime come from plan 278 (F1-F4; its F5, on-device speech, was
  stopped on 2026-12-23); this plan brings none of its own.

## The answer in one paragraph

A crop is not a new angle, and this plan says so up front. What a laptop
can do **now**, on every platform, is a convincing second _shot_: a tight,
off-centre close-up of the same camera that the creator cuts to with one
key, with the cut landing on every output at once. Add face-following
framing (on-device, macOS first), a sharper capture so the close-up is not
soft, and an optional auto-director that cuts on emphasis, and a solo
creator gets the rhythm of a two-camera show. A real **side view** (the
camera seeming to move) is research: a small 2.5D parallax trick from depth
plus the person matte is worth one measured spike on macOS; a true novel
view from a generative model is datacenter-only in 2026 and is not built.

## The user problem

1. **One webcam looks flat.** Talk segments and tutorials hold one framing
   for an hour. Shows with crews cut between a wide and a close-up to mark
   emphasis and to hide jump cuts. A solo creator has one camera.
2. **Doing it today is fiddly.** In OBS a creator builds two scenes with a
   cropped camera, wires a hotkey and a Move transition, and re-does it
   whenever they move the camera. The close-up drifts off their face when
   they lean. Nobody gets it automatically.

## Prior art (searched 2026-12-20)

- **Hardware switchers** do crop close-ups: YoloBox Pro crops a close-up out
  of one input and has auto-switching
  ([YoloLiv](https://www.yololiv.com/yoloboxPro)); Logitech's Mevo Studio
  pans, zooms and crops each Mevo camera with an Auto-Director
  ([Mevo](https://mevo.com/pages/multi-camera-app)). Both need their own
  hardware.
- **Virtual-camera apps** (SplitCam, ManyCam, Prism) can be hand-built into
  a wide and a cropped scene; none tracks the face or cuts by itself.
- **System framing** crops the camera to follow the user: macOS Center Stage
  (`AVCaptureDevice.centerStageControlMode`, `isCenterStageEnabled`, app or
  cooperative mode, macOS 12.3+,
  [Apple](https://developer.apple.com/documentation/avfoundation/supporting-continuity-camera-in-your-macos-app))
  and Windows Studio Effects' Automatic framing (a KS property,
  `KSPROPERTY_CAMERACONTROL_EXTENDED_DIGITALWINDOW`, on NPU PCs,
  [Microsoft](https://learn.microsoft.com/en-us/windows/apps/develop/windows-integration/studio-effects)).
  They give one framing, not a second angle to cut to.
- **True new views** exist only as research (see "What is realistic").

So the crop tier is "partly done" (hardware switchers); what is new is a
face-following second angle and an on-emphasis cut inside a laptop recorder,
on every output at once, plus an honest path towards a real side view.

## What is realistic (the three tiers)

| Tier              | What the viewer sees                                                                                  | How                                                                                                                                                | State in 2026                                                                                                               | In this plan                                                               |
| ----------------- | ----------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| 1. Reframe        | A tight, off-centre close-up; it follows your face                                                    | A second crop of the same frame at the compositor; a face box from an on-device detector                                                           | Ready now on every platform; face detection on macOS for free (Vision), on Windows and Linux with YuNet once plan 278 lands | B1-B5                                                                      |
| 2. 2.5D side view | The close-up seems to have moved a few degrees to the side: you and the room shift against each other | Monocular depth plus plan 258's person matte; warp the person layer by a small yaw, move the background less, fill edges from a blurred background | Research-grade but plausible on Apple silicon for small turns (5° or less); faces may look rubbery                          | B6, a measured spike with an owner by-eye gate; not shipped from this plan |
| 3. Novel view     | A genuine second camera position                                                                      | A generative video model or a 3D head avatar                                                                                                       | Datacenter or desktop-GPU only, face-only, or not licensed for us                                                           | B7, a watch list with the bar a model must clear                           |

### Tier 2 numbers

- **Depth Anything V2 Small** is Apache-2.0 (Base and Large are CC BY-NC,
  not usable), 24.8 M parameters, and Apple publishes a Core ML build
  ([Apple on Hugging Face](https://huggingface.co/apple/coreml-depth-anything-v2-small)):
  about 25 ms on an M3 Max's Neural Engine at 518×392. Community
  conversions at smaller inputs report about 6 ms at 364×210 and 12 ms at
  448×252 on M-series chips
  ([rhythmic-visions](https://huggingface.co/rhythmic-visions/depth-anything-v2-small-coreml);
  third-party, unverified, B6 measures them).
- Depth Anything 3 Small (Nov 2025) is also reported Apache-2.0 and better
  at the same size; B6 confirms its licence before using it.
- The person matte already exists while a background effect is on (plan
  258: Vision `.balanced`, 22.6-26.5 ms p95 measured in S0). With no effect
  on, B6 would need to run it for B-cam alone.
- Budget for a live tier 2: depth at 15 Hz on the Neural Engine, the warp
  as one Metal pass at 1 ms or less at 1080p, no more than one frame of
  added latency. Windows and Linux have no measured path; tier 2 is
  macOS-only until a spike says otherwise.

### Tier 3 numbers (why not now)

- **RealCam** (arXiv 2605.06051, May 2026): real-time camera-controlled
  video-to-video, the closest thing to B-cam in research. 1.3 B and 5 B
  models on Wan 2.1/2.2, 480×832, 0.72 s first-frame latency on an NVIDIA
  H20 datacenter GPU; no frame rate published, no code or weights released,
  no licence ([paper](https://arxiv.org/html/2605.06051v1)).
- **face-vid2vid** (NVIDIA, CVPR 2021): free-view talking heads; code for
  non-commercial use only ([project](https://nvlabs.github.io/face-vid2vid/)).
- **LivePortrait**: MIT code and weights, 12.8 ms on an RTX 4090, but it
  moves a face, not a scene, and its default face detector (InsightFace) is
  non-commercial ([HN](https://news.ycombinator.com/item?id=40876840)).
- **One-shot Gaussian head avatars** (SEGA 50 ms a frame, OMG-Avatar, a
  full-head model at 246 fps on an RTX 3090;
  [SEGA](https://arxiv.org/html/2504.14373v2),
  [OMG-Avatar](https://arxiv.org/html/2603.01506),
  [full-head](https://arxiv.org/html/2601.12770v1)): free-view heads in
  real time on desktop GPUs, but only the head, with the body and room left
  to fake, and every one is a synthetic face of the creator.
- A cloud GPU would make tier 3 possible for recordings, at a per-minute GPU
  cost we would pay. Not proposed: no new paid service in this plan.

## What exists today (reused)

| Piece                                                                                                  | Where                                                                                                                                                                                                 | Reused for                                                                                                        |
| ------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| The snapshot choke point: transition, then ISO snapshots, then Focus zoom, once per tick for both legs | `compositor.rs` publish loop (`snapshot_with_transition` :11440, ISO :11473-11480, `apply_focus_zoom_for_tick` :11484, `focus_zoom_legs` :2699)                                                       | B1 applies the angle here, after Focus zoom, so every output gets the same cut and the ISO files never do         |
| Camera crop from zoom and offset                                                                       | `crop_for_zoom` (`scene_geometry.rs:1832`, zoom 100-200), `preset_camera_transform` (:1844), `camera_zoom` / `camera_offset_x/y` on the layout (`videorc-protocol` `lib.rs:730-735`)                  | The B framing is a second zoom and offset pair through the same helpers, so the box's aspect, Fill and shape hold |
| Crops honoured on every render path                                                                    | Metal (`compositor.rs:10172`), CPU (:13872), Linux GL (:13390, `linux_gl_compositor.rs:2030`), Windows D3D11 (`windows_d3d11_session.rs:4015`, :4160)                                                 | No shader work for B1                                                                                             |
| Focus zoom's visible area                                                                              | `VisibleArea::of(transform)` (`focus_zoom.rs:62-75`)                                                                                                                                                  | B1 composes B inside angle A's visible area, so nothing A crops away ever shows                                   |
| Focus zoom's follow and ease                                                                           | `focus_zoom.rs`: `follow_axis` (:173, exponential follow with a still zone), `FocusZoomAnimator` (:270), `zoomed_transform` (:108)                                                                    | B2 follows the face box with the same pure functions                                                              |
| System camera effects poller                                                                           | `camera_system_effect.rs` (macOS `AVCaptureDevice` flags every `MACOS_POLL_INTERVAL`; Windows extended camera controls every `WINDOWS_POLL_INTERVAL`)                                                 | B2 adds Center Stage (macOS) and Automatic framing (Windows) to it; no second poller                              |
| Microphone-only caption tap                                                                            | `session_audio.rs:7133` hands the denoised microphone frame (before the system-audio mix) to `captions::offer_caption_frame` (`captions.rs:151`); speech check is RMS only (`chunk_has_speech` :6288) | B4 reads the same frame, with its own impulse filter (plan 278 F5's voice activity is stopped)                    |
| Plan 278 (shared, not yet built)                                                                       | F1's camera side (frame reader), F2/F4 `camera_face`, F3a ONNX Runtime, F3b checksummed model store (F5 `local_stt` is stopped)                                                                       | B2 and B5 consume these instead of building their own                                                             |
| Capture size cap                                                                                       | `camera_capture.rs:106-114` (camera long side capped at the canvas long side)                                                                                                                         | B3 raises it while B-cam is on                                                                                    |
| Global shortcuts                                                                                       | `GPUI_ACTIONS` (`desktop/global_shortcuts.rs:54`), `apps/videorc/src/app/hotkeys.rs`                                                                                                                  | B1 adds `b-cam-toggle` the way Focus zoom did                                                                     |
| Studio foot row: Ring light and Focus zoom                                                             | `apps/videorc/src/screens/studio/mod.rs:1069-1071`, `apps/videorc/src/focus_zoom.rs`                                                                                                                  | B1's control sits next to them                                                                                    |
| Scene page camera inspector                                                                            | `apps/videorc/src/screens/scene/camera.rs` (`camera_sections` :155, Lens :299-372)                                                                                                                    | B1 adds a B-cam section beside Lens                                                                               |
| Per-camera settings                                                                                    | `cameraBackgrounds` in `crates/videorc-app-core/src/studio/camera_background.rs`                                                                                                                      | B1 stores `cameraAngles` the same way                                                                             |
| Camera ISO file (macOS, Windows)                                                                       | `source_iso.rs`, `source_iso_snapshot` (`compositor.rs:17120`)                                                                                                                                        | Stays wide by construction (D5)                                                                                   |

**Not there:** no face or person box anywhere in the code (no Vision face
request, no auto framing, no Center Stage reading); no ML runtime crate
(`ort`, CoreML, tract); no post-recording multi-angle editor (Clean cut is
a single-input trim, `clean_cut/render.rs:333-421`). The face box and the
runtime arrive with plan 278, once, for every plan that needs them.

## What the creator sees

### B1, the first week

- **Studio, under the Preview**, next to Focus zoom: a **B-cam** toggle
  (pressed on the chrome plate while the B angle is live) with its key chip
  in the tooltip, and a caret, **B-cam settings**, opening a 320 px popover:
  - **Framing**: a toggle group, Close (1.6×), Closer (2×), Medium (1.3×);
    default Close.
  - **Place you**: Left third, Centre, Right third; default Left third
    (looking room to the right, the way a second camera is usually set).
  - A framing sketch: the camera's outline with the B rectangle drawn
    inside it (no video), so the creator sees where B sits before cutting.
    A live thumbnail would need a second preview texture in a popover;
    it is a later add only if the sketch is not enough.
  - The honest line when it can't run: "B-cam needs a camera in the scene."
- **The key**: ⌃⌥B (D7) cuts to B; press again, back to A. The cut is a hard
  cut (D3), on the Preview, the recording, every stream leg, Clips and
  Videorc Camera in the same frame.
- **Status bar**: a "B-cam" chip only while B is live; a click opens the
  same popover. Nothing toasts: the Preview is the confirmation.
- **Scene page → Camera**: a **B-cam** section under Lens with the same
  Framing and Place you, plus Zoom and Pan knobs for a hand-tuned B framing.
- **⌘K**: "Cut to B-cam", "Back to the main camera", "B-cam settings".
- **Rules the creator can feel**: B applies in any scene with the camera,
  full frame or a bubble; a scene change keeps the current angle; the
  vertical stream cuts with the horizontal one, each in its own camera box;
  the Camera file of separate source recordings stays the full camera (D5),
  so an editor can recut later. A background effect still covers what it
  covers: B crops the frame the effect already made.
- **B is always inside your own framing.** If the creator zoomed the
  camera in Lens or cut an edge away (a Paper deck strip, plan 275), B is a
  closer view of that framing, never a wider one, and never shows what was
  cut away.

### Later slices

- **B2 Follows your face** (macOS): the close-up stays on the face when the
  creator leans or shifts, calmly (a still zone, no hunting), with the
  looking room on the side the face turns away from. A second face in frame
  never steals it; a lost face holds for 2 s, then eases to the fixed B
  framing.
- **B3 Sharp close-up**: with B-cam on, the camera is captured larger than
  the canvas (up to the camera's native size, at most 4K), so a 2× close-up
  in a full-frame 1080p shot stays sharp.
- **B4 Auto cuts** (D6): a switch, "Cut on emphasis", in the popover. On
  air or recording, Videorc cuts to B when the creator starts a phrase with
  emphasis and back after a few seconds, never mid-word, never twice in 3 s.
  A cut log is written beside the recording.
- **B5 Follows your face** on Windows and Linux.

## How it works

### The angle at the choke point (B1)

- **Request vs. state.** `CompositorRuntime` holds
  `CameraAngleRequest { angle: A | B, framing: BFraming, generation }`, set
  by a new RPC; it reaches the render loop through `CompositorRenderCache`
  as Focus zoom's request does, so the loop never takes the runtime lock.
- **Per tick**, after `apply_focus_zoom_for_tick`: when the angle is B,
  `apply_camera_angle(snapshot, &framing)` finds the visible Camera sources
  (today at most one, `source:camera`) and **narrows** their crop, never
  replaces it. It takes angle A's `VisibleArea::of(transform)` (whatever
  Lens zoom, offsets, vertical framing and Fill already cropped), shrinks
  it by the B level on both axes (so the box's aspect is unchanged and
  Fill, Fit, the circle and the rounded shape hold), places the smaller
  view by Place you, and clamps it inside A's area, the same rule
  `zoomed_transform` uses for Focus zoom. B can only ever show less of
  what A shows. Called for the primary and the simulcast snapshot, each
  against its own camera box and its own A crop. Focus zoom never targets
  the camera (plan 269 D2), so the two compose without a fight.
- **Portrait boxes.** In the vertical camera scene A is already the middle
  9:16 slice of a 16:9 camera (`vertical_camera_framing`,
  `videorc-protocol` `lib.rs:745`). B narrows that slice the same way;
  Place you moves the B view to the left or right third of the slice and
  clamps at its edges, so on a narrow portrait slice Left and Right differ
  only a little, and B never reaches past the slice into the 16:9 frame.
- **Total zoom cap.** A Lens zoom of 2× times a B of 2× is 4× of the
  camera; the B level is clamped so the total stays at 3× or under, which
  B3's sharper capture can carry.
- **The cut.** A hard cut swaps the crop on the next tick (no easing). D3's
  alternative, a quick push, would reuse `lerp_scene_transform` over 150 ms.
- **ISO.** The ISO snapshots are taken before this point, so the Camera
  file is never cropped (D5) with no extra code; a test pins it.
- **RPC** `compositor.cameraAngle.set { angle, framing? }` → `{ angle,
framing, available, unavailableReason? }`; `compositor.status` carries the
  same `cameraAngle` object. Unavailable when no visible source is a camera,
  during a takeover or a countdown (the angle is held and applies when the
  camera returns), and on a benchmark scene.
- **Framing**: B level relative to A's view (Medium 1.3×, Close 1.6×,
  Closer 2×; the hand-tuned knobs 1.25-2×) and an x offset in A's view
  (-1..1). Place you maps to the offset that puts the view's centre line
  on a third.

### Face-following framing (B2, macOS)

- **Detector: plan 278's `camera_face`, not B-cam's own.** On macOS it is
  one Vision `VNDetectFaceLandmarksRequest` pass (box, yaw, roll, pitch and
  landmarks; Calm light, plan 276, reads the landmarks from the same pass).
  B-cam subscribes at 10 Hz while B-cam is enabled; `camera_face` runs once
  at the highest rate any subscriber asked for, on its own queue, never on
  the capture queue or the render thread.
- **Which frame it reads**: plan 278 F1's camera side takes the camera's
  post-effect `FrameStore::latest()`. On macOS's default zero-copy path
  (`preview_camera.rs:9295-9313`) that frame has no CPU bytes, only a
  `RetainedPixelBuffer`, which F1 hands straight to Vision; so with a
  background effect on, the detector sees the processed frame and plan
  258's no-raw-frame promise holds without a rule of B-cam's own. Seconds
  where the stage shows its cover count as "no face".
- **Pick the face**: the largest face, kept by overlap with the last one
  (so a second person or a poster does not steal it); faces under 96 px
  tall are ignored (Vision's reliable floor, third-party).
- **Framing**: the B crop height is the face height times a constant
  (head and shoulders, about 3.2× at Close), the face's eye line on the
  upper third, looking room on the side opposite the face's yaw. The
  centre follows with `follow_axis` (still zone 15 % of the B view, τ
  350 ms); the size follows slower (τ 800 ms) so the shot does not breathe.
- **What crosses threads**: only a normalized box and a confidence, through
  an atomic slot the render loop reads. No face picture, no identity, no
  landmarks are kept or logged; boxes never leave the process (D9).
- **Center Stage**: B2 adds `isCenterStageActive` to the macOS reads in
  `camera_system_effect.rs` (the poller that already reads Portrait, Studio
  Light and background replacement every `MACOS_POLL_INTERVAL`), and the
  Windows side reads Automatic framing
  (`KSPROPERTY_CAMERACONTROL_EXTENDED_DIGITALWINDOW`) beside the
  background-segmentation control it already polls. While either is on,
  the system already crops and moves the frame; B2 keeps following (its
  box is in the cropped frame's coordinates) and says "Center Stage is
  also framing you" (or "Windows automatic framing…") in the popover.
  Videorc never changes the user's setting (D10).
- **Budget**: B-cam's share of `camera_face` is the 10 Hz subscription;
  plan 278 F2 owns the detector's budget (p95 15 ms or less per run on
  Apple silicon). `pnpm perf:gpui` while recording stays within 1 % of a
  core of B-cam off.

### Sharp close-up (B3)

`camera_capture.rs` caps the camera's long side at the canvas's. With
B-cam enabled the cap becomes `min(native, B zoom × canvas, 3840)` on the
long side. Like Sharp zoom (plan 269 S3), it is decided by the setting,
never by the key, so a cut never re-opens the camera. Plan 258's effect
stage already segments a downscaled copy; its composite cost rises with
the frame and is part of the B3 gate.

### Auto cuts (B4)

- **Signals, all on device**: the microphone-only, denoised frame that
  `session_audio.rs:7133` hands to `captions::offer_caption_frame`
  (`captions.rs:151`), before system audio is mixed in, so game sound or a
  video never triggers a cut. No transcript, no cloud.
- **Speech, not typing.** Today's speech check is an RMS floor
  (`chunk_has_speech`, `captions.rs:6288`; `pcm_has_speech_energy`
  :6300): a key clack or a desk knock passes it. Where plan 278 F5 runs,
  B4 takes its phrase starts and ends (Silero VAD on Windows and Linux,
  SpeechAnalyzer's speech detector on macOS 26+). The owner stopped F5 on
  2026-12-23, so without it B4 uses the RMS floor plus its own impulse filter: a
  burst under 40 ms with a flat spectrum is not a phrase start. Both paths
  have explicit typing and desk-bump fixtures.
- **Rules** (pure, in `b_cam_director.rs`): a cut opportunity is a phrase
  start after 350 ms or more of quiet. Cut to B when that phrase's first
  500 ms is 4 dB or more above the speaker's running median (emphasis); go
  back to A at the first pause after 4-12 s on B. Never cut within 3 s of
  the last cut, a scene change, a takeover or Hide screen; never while the
  creator is not speaking for 20 s (screen-share stretches stay wide).
  Constants tuned in B4 against recorded speech fixtures.
- **Cut log**: at Stop, a small JSON beside the recording, `{t, angle}` per
  cut, so an editor (or a later Library feature) can rebuild or move cuts.
  It holds times only.

### Face following on Windows and Linux (B5)

No face model of B-cam's own: plan 278 F4 gives `camera_face` on Windows
and Linux, OpenCV's YuNet (MIT, about 230 KB; a box and five keypoints,
from which a rough yaw is read) on F3a's one ONNX Runtime (`ort`, MIT OR
Apache-2.0). B5 only turns B2's follow on there and proves it. Until F4
lands, B5 waits; B1, B3 and B4 already work there.

## Platforms

|                         | macOS                                      | Windows                                                          | Linux X11 and Wayland        |
| ----------------------- | ------------------------------------------ | ---------------------------------------------------------------- | ---------------------------- |
| B1 key, fixed B framing | Yes                                        | Yes (D3D11 reads the edited snapshot; a Windows CI test pins it) | Yes (GL and CPU paths)       |
| B2/B5 face follow       | B2 (plan 278 F2, Vision)                   | B5 (plan 278 F4, YuNet)                                          | B5 (plan 278 F4, YuNet)      |
| B3 sharp close-up       | Yes                                        | Yes (dshow size)                                                 | Yes (V4L2 size)              |
| B4 auto cuts            | Yes                                        | Yes                                                              | Yes                          |
| B6 2.5D side view spike | Spike only                                 | No                                                               | No                           |
| Camera ISO stays wide   | Yes                                        | Yes                                                              | No Camera ISO on Linux today |
| Talk-show rooms         | Out (the room renders in the cloud runner) | Out                                                              | Out                          |

## Privacy

- Everything runs on the device; no frame, box or number leaves it.
- Face **detection**, never recognition: no face prints, no identity, no
  stored landmarks. Boxes live in memory for one tick.
- B crops the frame the camera effect stage already published, so plan
  258's promise (no raw camera frame on any output with an effect on) holds
  with no change; a test crops the cover and finds the cover.
- Hide screen is untouched (the camera is not the screen).
- Tier 2 and tier 3 change the creator's own image. If either ever ships,
  it is labelled in the app while on, is off by default, and only ever
  applies to the creator's own camera (D8).

## Risks and unknowns

- **It reads as a zoom, not a second camera.** A crop keeps the same eye
  line and perspective. Mitigations: a hard cut (not a glide), a real
  change of size (1.6× or more), off-centre placement, and B4 cutting on
  phrase starts the way an editor would. The owner judges by eye after B1.
- **Soft close-ups** on a 1080p webcam in a full-frame 1080p shot until
  B3. A built-in 1080p camera at 1.6× gives about 1200×675 real pixels; in
  a bubble the close-up is sharp already.
- **Face follow hunting or stealing**: still zone, slow size, biggest face
  kept by overlap, lost-face hold. Unit-tested with recorded box tracks.
- **Auto cuts annoy**: off by default (D6), never more often than every
  3 s, and one key takes over (a manual cut pauses Auto for 30 s).
- **Center Stage or Studio Effects framing on top**: both fine, said in
  the popover; Videorc never flips system settings.
- **B3 cost**: 4K camera frames raise decode and memory bandwidth for the
  whole session while B-cam is enabled. Gated by `pnpm perf:gpui` and the
  recording matrix; off if over budget.
- **Tier 2 looks rubbery**: the spike's gate is the owner's eye on a
  recorded A/B clip, not a metric.
- **Showing what the creator cropped away.** Replacing A's crop with a
  full-frame B would zoom out past a Lens zoom or expose a cropped edge
  (a Paper deck strip). B1 only narrows A's visible area; tests pin it.
- **Plan 278 slips.** B1, B3 and B4's fallback path need nothing from it;
  B2 and B5 wait for it.
- **Two camera sources later**: the layout-wide camera options (mirror,
  mask, key, look) would apply to both; B1 keeps one camera source and only
  changes its crop, which sidesteps this.

## Out of scope

- A second physical camera (scenes already handle that).
- Re-cutting a finished recording between angles in the Library (no
  multi-angle editor exists; the cut log keeps the door open).
- B-cam from the phone remote, the Stream Deck and MCP: each needs its
  allowlist entry and leak argument; a follow-up once the RPC settles.
- Talk-show rooms and guests.
- Any cloud model or paid service.
- The Electron app (retired for Mac and Linux).

## Owner decisions

Taken as defaults on 2026-12-20: the owner closed the decision page
without answering, so the recommended answer for each is what B1-B5
build. **The owner did not choose these.** The page asked six of them
(Q394 D3 the cut, Q395 D4 the framing, Q396 D6 auto cuts, Q397 D5 the
Camera file, Q398 D8 the side-view spike, Q399 D9 Free or Premium); D1,
D2, D7 and D10 were never put to the owner and are defaults too. Each is
a setting or a constant and can be changed before its slice starts.

| #   | Question                                  | Choices                                                              | Default taken (recommended; owner did not choose)    |
| --- | ----------------------------------------- | -------------------------------------------------------------------- | ---------------------------------------------------- |
| D1  | Name                                      | B-cam / Second angle / Close-up                                      | **B-cam**, tooltip "A second angle from your camera" |
| D2  | First slice                               | Key and fixed framing on every platform (B1) / Wait for face follow  | **B1 first**: usable in a week, everywhere           |
| D3  | The cut                                   | Hard cut / Quick push (150 ms) / Follow the scene transition setting | **Hard cut**, like a real switcher                   |
| D4  | Default B framing                         | Close, left third / Close, centred / Medium                          | **Close (1.6×), left third**                         |
| D5  | Camera file of separate source recordings | Stays the full camera / Follows the angle                            | **Stays the full camera**                            |
| D6  | Auto cuts                                 | Off, key only / On for recordings / On everywhere                    | **Off by default**, a switch in the popover          |
| D7  | Default key                               | ⌃⌥B / Unset                                                          | **⌃⌥B** (Focus zoom ships ⌃⌥Z)                       |
| D8  | Side view research (B6)                   | Spike after B1-B4 / Spike now / Not at all                           | **Spike after B1-B4 ship**                           |
| D9  | Free or Premium                           | Free / Premium                                                       | **Free** (local, no cloud cost)                      |
| D10 | macOS Center Stage                        | Leave it alone and say so / Turn it off while B-cam is on            | **Leave it alone**                                   |

## Slices

Battle order:

1. B1 B-cam by key, every platform (none)
2. B2 Face-following B framing, macOS (B1, plan 278 F1's camera side and F2)
3. B3 Sharp close-up capture (B1)
4. B4 Auto cuts on emphasis, and the cut log (B1; its own
   fallback, as plan 278 F5 is stopped)
5. B5 Face following on Windows and Linux (B2, plan 278 F3a and F4)
6. B6 Spike: a 2.5D side view on macOS (B2; D8)
7. B7 Watch list: true novel view (none; no code)
8. B8 One build and one smoke on main (B1-B4 merged)

## Slice B1 — B-cam by key, every platform

**Goal:** one key cuts the camera between its framing and a tight,
off-centre close-up on every output, and back.
**Depends on:** none. About a week.
**Touches:** `crates/videorc-backend/src/camera_angle.rs` (new, pure: the
B crop from framing and box aspect), `compositor.rs` (request on the
runtime, `apply_camera_angle` after `apply_focus_zoom_for_tick` on both
legs), `main.rs` (the RPC), `videorc-protocol` (`CameraAngleParams`,
`CameraAngleStatus`), `videorc-app-core` (`cameraAngles` per camera,
`Studio::toggle_b_cam`, `desktop/global_shortcuts.rs`),
`apps/videorc/src/b_cam.rs` (new, the foot-row control, popover and chip,
copying `focus_zoom.rs`'s shape), `screens/scene/camera.rs` (the B-cam
section), the command palette, `CONTEXT.md` (glossary: B-cam, angle A, angle
B), `docs/ui-copy.md` lines.
**Steps:**

1. Pure `camera_angle.rs`: `b_crop(a_visible: VisibleArea, framing) ->
crop`, narrowing A's area (Medium, Close, Closer and the three
   placements), clamped inside it, with the 3× total cap.
2. Runtime request, cache field, `apply_camera_angle` on the primary and
   simulcast snapshots; ISO untouched.
3. `compositor.cameraAngle.set` and `cameraAngle` in `compositor.status`.
4. App-core: per-camera framing, the toggle, `b-cam-toggle` in
   `GPUI_ACTIONS` with "Cut to B-cam and back" and ⌃⌥B.
5. GPUI: foot-row toggle and caret, popover with the framing sketch (two
   rectangles, no video), chip,
   Scene page section, ⌘K. Kit components only (Button, Popover,
   ToggleGroup, StatusBarAction); no kit change, so no videorc-ui twin PR.

**Done when:** `cargo test -p videorc-backend --bin videorc-backend
camera_angle` passes (each framing and placement inside A's visible area,
the box aspect kept for Fill, Fit, circle and vertical boxes; with a Lens
zoom of 150, an offset, a cropped-away edge and the 9:16 vertical slice, B
never shows a pixel outside A's area; the 3× total cap); compositor tests show the primary and vertical snapshots get B and
the ISO snapshot none, a scene change keeps B, a takeover holds it, a
cover frame stays a cover; the RPC round-trips; the shortcut tests list
`b-cam-toggle`; app-core and GPUI view-model tests for the words; fmt,
clippy (debug and release), `pnpm test:scripts` green; the Windows and
Linux CI jobs green.
**Prove it:** new `pnpm smoke:b-cam`: debug app, isolated profile, the
fixture camera (`VIDEORC_FIXTURE_CAMERA`), a full-frame camera scene;
record 6 s, `compositor.cameraAngle.set` to B at 2 s and back at 4 s; with
ffprobe/ffmpeg read the fixture's known pattern scale in frames before,
during and after, and require the change within one frame of each cut on
the recording and a local RTMP sink, and the Camera file (macOS) unchanged
throughout. Then the owner's app check: press ⌃⌥B while talking, by eye.
**Out of scope:** face tracking, capture size, auto cuts.

## Slice B2 — Face-following B framing, macOS

**Goal:** the close-up stays on the creator's face as they move.
**Depends on:** B1, plan 278 F1's camera side (frame reader) and F2 (`camera_face` on
macOS).
**Touches:** `b_cam_follow.rs` (new: a 10 Hz `camera_face` subscription,
the face pick, the atomic box slot the render loop reads),
`camera_angle.rs` (framing from a box), the compositor's angle step (reads
the slot, follows with `follow_axis`), `camera_system_effect.rs`
(`isCenterStageActive`; Windows Automatic framing), the popover line for
Center Stage, `docs/b-cam.md` (what is measured). No Vision code of its
own.
**Done when:** unit tests on recorded box tracks (lean left, stand up, a
second face enters, face lost for 1 s and for 3 s, a poster face) hold the
rules above; follow is frame-rate independent at 30 and 60 fps; the
system-effect tests read Center Stage on and off; B-cam's subscription
shows in `camera_face`'s status and the detector stays within plan 278
F2's budget on the owner's Mac in a release build.
**Prove it:** `pnpm smoke:b-cam -- --follow`: the fixture camera gains a
moving face picture (plan 278 F2's face fixture, moved left to right),
and the smoke reads the face's
place in the recorded B frames: within the still zone of the third it was
asked for, never off frame. Plus the owner by eye, leaning and standing.
**Out of scope:** Windows, Linux; changing Center Stage.

## Slice B3 — Sharp close-up capture

**Goal:** a 2× close-up in a full-frame 1080p shot is as sharp as the
camera allows.
**Depends on:** B1.
**Touches:** `camera_capture.rs` (the cap and the re-plan when B-cam is
enabled or disabled), the Windows dshow and Linux V4L2 size choice.
**Done when:** unit tests pin the new cap (a 1080p canvas with a 4K camera
at Close asks 3072 on the long side; with B-cam off it asks 1920 as
today); enabling B-cam re-opens the camera once, a cut never does.
**Prove it:** `pnpm perf:gpui` before and after with B-cam on (recording
CPU, GPU and the compositor tick at 1080p60 and 4K30) within plan 261's
budgets; `pnpm smoke:recording-matrix` and
`pnpm smoke:camera-background -- --effect all` green (the effect stage on
bigger frames); `pnpm smoke:b-cam` measures B-frame sharpness (high-
frequency energy of the fixture pattern) above the B1 baseline.
**Out of scope:** changing size on a cut (never).

## Slice B4 — Auto cuts on emphasis, and the cut log

**Goal:** with "Cut on emphasis" on, Videorc cuts to B on emphasised phrase
starts and back at a pause.
**Depends on:** B1. It uses its own fallback below: plan 278 F5's voice
activity was stopped on 2026-12-23.
**Touches:** `b_cam_director.rs` (new, pure rules), a level and phrase
subscriber on the microphone-only caption tap (`session_audio.rs:7133` →
`captions::offer_caption_frame`), the fallback impulse filter, the angle
request (an `origin: key | auto`), the popover switch, the cut log written at
Stop (`recording_finalization.rs`).
**Done when:** rule tests on recorded speech envelopes (a calm talk, an
excited talk, typing with no speech, desk knocks, game sound on system
audio only, a long pause) cut only at phrase starts, never within 3 s,
never during silence stretches; a manual cut pauses Auto for 30 s; the cut
log matches the cuts in the recording to one frame.
**Prove it:** `pnpm smoke:b-cam -- --auto` with the debug synthetic
microphone playing a committed speech fixture (a short licence-clean
clip), recording 60 s: the cuts land at the fixture's known phrase starts,
the log matches the ffprobed picture changes. Then the owner records one
real 5-minute take with Auto on and says whether the rhythm feels like a
show.
**Out of scope:** transcript-based cuts, re-cutting after Stop.

## Slice B5 — Face following on Windows and Linux

**Goal:** B2's follow on Windows and Linux.
**Depends on:** B2 and plan 278 F3a (one ONNX Runtime; YuNet is bundled, so not F3b)
and F4 (`camera_face` with YuNet on Windows and Linux).
**Touches:** `b_cam_follow.rs` (drop the macOS-only gate), the yaw read
from YuNet's five keypoints (F4 gives it), the popover's Windows
Automatic framing line. No model, runtime or download code of its own.
**Done when:** the B2 recorded-track tests pass on F4's boxes; the
Windows and Linux CI jobs compile and run them.
**Prove it:** `pnpm smoke:b-cam -- --follow` on a Windows box and on the
Linux lab (Warchief; `docs/linux-dev-loop.md`'s ogre if that is the box
in use), or a named reason why not; per AGENTS.md, Windows process tests
run 25 times.
**Out of scope:** NPU paths (Studio Effects, DirectML) until measured.

## Slice B6 — Spike: a 2.5D side view on macOS

**Goal:** answer one question with a recording: does a small parallax turn
fool the eye?
**Depends on:** B2; D8.
**Touches:** a spike branch only, `scripts/spikes/b-cam-side-view/` and a
debug-only effect behind a `test.*` RPC. Nothing ships.
**Steps:**

1. Depth Anything V2 Small (Core ML, Apache-2.0) at 364×210 and 448×252 on
   the Neural Engine; measure p50/p95 on the owner's Mac.
2. With plan 258's matte: warp the person layer by 3° and 5° of virtual
   yaw using depth, shift the background less, fill uncovered edges from a
   blurred background; one Metal pass.
3. Record the same 60 s take three ways: A, B1's crop close-up, and the
   side view.

**Done when:** a short note in `docs/acceptance/` with the timings, the
three clips (kept out of the tree, linked), and the owner's verdict.
**Prove it:** the owner watches the three clips blind (shuffled) and picks
which looked like a second camera. If the side view does not win, it stops
here.
**Out of scope:** Windows, Linux, shipping.

## Slice B7 — Watch list: true novel view

**Goal:** know when tier 3 becomes buildable, without building it.
**Depends on:** none. No code.
**Steps:** keep `docs/b-cam.md`'s watch list (RealCam, one-shot Gaussian
heads, LivePortrait-style pose edits) and the bar a model must clear:
open weights under a licence that allows a commercial app; a whole frame,
not only a head; 720p at 24 fps or better on an M-series laptop with under
two frames of added latency while recording; identity-stable over 10
minutes. Recheck when a paper or release claims it.
**Prove it:** n/a (a doc).

## Slice B8 — One build and one smoke on main

**Goal:** prove the merged B1-B4 in the real app once.
**Depends on:** B1-B4 merged.
**Steps:** build the GPUI app from main; `pnpm smoke:b-cam` with
`--follow` and `--auto`; `pnpm smoke:recording-studio` (the angle step
touches the compositor's tick); `pnpm smoke:camera-background -- --effect
all` (B on a covered frame); `pnpm perf:gpui` with B-cam on and off.
**Done when:** all green, and the owner records a short talk with ⌃⌥B
and with Auto, and says it feels like two cameras (or not, which reopens
D3 and D4).

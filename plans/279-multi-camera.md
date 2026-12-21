# Plan 279: Multi-camera

> **Executor instructions**: this is a plan. Nothing here is built yet. Work
> the slices in [Slices](#slices) in order; each names its **Done when**
> (unit and CI gates) and its **Prove it** (a smoke or an app check). PRs
> are drafts until their batch is done; one PR per area (`AGENTS.md`
> batching rules apply, and go in every helper's brief). Every cargo
> command goes through `node scripts/with-build-slot.mjs`, one at a time;
> backend tests run as `--bin videorc-backend -j 1`. On Warchief wrap
> backend compiles in `flock /tmp/videorc-backend-build.lock`. Smokes use
> fixture cameras only (`AGENTS.md`, incident 2026-12-09); a real-camera
> check runs only where a slice says so, with
> `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1` in the launch env. No product code in
> this plan PR.

## Status

- **Asked by** the owner on 2026-12-21: "plan out multi camera for
  videorc" (W48).
- **State:** DECIDED 2026-12-21. Research and plan only; no product code.
  The owner answered all six decisions on the plan's Live page
  (Q414-Q419): Free, keep cameras running, align to the slowest, effects
  on two cameras on Mac and one elsewhere, fold B-cam's B1 in, and build
  Linux ISO files last (see [Owner decisions](#owner-decisions)). The
  slices are written for these answers.
- **Base:** `origin/main` `d19eb914e` (2026-12-21).
- **Starting point:** Neon's multi-camera audit on main `d19eb914e`
  (Live page `170a6125…`, thread S4z:P7998:G15sa). Every claim it made
  that this plan relies on was re-checked in the code; see
  [What exists today](#what-exists-today).
- **Route:** Orchestrator, then Implementation (recording-studio area for
  the backend, app area for the Studio and scene editor), Claude Hub Opus.
  Review by Neon (cross-model). M4's USB topology reading on three
  platforms and M12's Linux encoder reading are good Neon lanes (wide
  reads); M2 (the camera pool) stays on Opus.
- **Relates to** plan 277 (B-cam, paused) and plan 278 (Camera vision
  foundation); see [Plans 277 and 278](#plans-277-and-278). Plan 269's
  scene transitions already glide two cameras by id; Focus zoom is
  untouched (see [Focus zoom and Point](#focus-zoom-and-point)).

## What it is, in one paragraph

Two to four local cameras open at once, on macOS, Windows and Linux. The
creator cuts between them with a key while recording or live, and the cut
lands on every output in the same frame because every camera is already
running. Scenes can hold more than one camera: a dual split, a picture in
picture (face plus an overhead desk camera), or any placement in the
scene editor. With separate source recordings on, each camera gets its own
file. Videorc reads which cameras share a USB controller and lowers a
camera's mode before the bus fails, says so in plain words, and never lets
a new camera disturb one already on air. Cameras with different delays are
held to the slowest, so a cut never moves the lips off the voice.

## The user problem

1. **One camera per show.** Videorc composes one local camera per scene and
   keeps one camera open. A creator with a face camera and an overhead
   (cooking, drawing, soldering, board games, unboxing) or a wide and a
   close-up has to use OBS or a hardware switcher.
2. **Switching cameras live is a gap.** Today a camera change during a
   session is a warm swap: the new camera starts, the old one stays on air
   until the first fresh frames, then it cuts (`live_layout.rs:11`, up to
   `WARM_CAMERA_START_TIMEOUT` 15 s, :71). That is a second or more, not a
   cut on a beat. On Linux it is refused outright (`recording.rs:8389`).
3. **Two identical webcams cannot both be used on Windows.** The camera's
   id is its DirectShow friendly name, and two "USB Camera"s are refused as
   ambiguous (`audio_capture_adapter.rs:1318-1327`).

## Prior art (searched 2026-12-21)

- **OBS**: any number of Video Capture Device sources; no bandwidth guard
  (a second USB 2 camera on the same hub fails to start or shows black;
  users are told to change ports or drop to MJPEG). Per-source "Render
  Delay" filter for sync, set by hand.
- **Ecamm Live** (macOS): several cameras, number-key cuts, picture in
  picture; per-camera video delay by hand.
- **vMix / Wirecast**: switcher model (preview and program), per-input
  delay, ISO recording of every input (vMix MultiCorder).
- **Riverside / StreamYard**: multi-camera per guest in the browser; no
  local ISO of each camera.
- **Hardware** (ATEM Mini, YoloBox): HDMI inputs, hard cuts, PiP layouts;
  ISO on the ISO models.

What none of the laptop apps do: read USB topology and choose modes before
a camera fails, or align camera delays automatically. Those two are this
plan's own (M4, M8).

## What exists today

Re-verified on `d19eb914e`.

| Piece                                | Where                                                                                                                                                                      | Today                                                                                                                                    |
| ------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| One camera per session               | `SourceSelection.camera_id` (`videorc-protocol` `lib.rs:542-549`)                                                                                                          | One optional camera id                                                                                                                   |
| One open camera                      | `AppState.preview_camera: PreviewCameraSlot` (`state.rs:1131`), `Arc<Mutex<PreviewCameraRuntime>>` (`preview_camera.rs:219`)                                               | A singleton: status, run id, publication epoch, the effect stage, recovery                                                               |
| One camera in the compositor         | `CompositorLiveSources { camera: Option<PreviewCameraFrameSource>, last_camera_frame }` (`compositor.rs:1505-1513`); render inputs `camera_frame` (:2972, drawn at :10735) | Every visible `Camera` scene source draws the same frame                                                                                 |
| Scene sources already carry a device | `SceneSource { id, kind, device_id, transform, … }` (`lib.rs:1181-1193`)                                                                                                   | The model can hold several cameras; the binding (`source_matches_key`, `compositor.rs:1959`) checks them all against the one open camera |
| Transitions with two cameras         | `two_cameras_that_swap_places_each_glide_from_their_own` (`compositor.rs:11530`), plan 269                                                                                 | Already match cameras by id, then by kind                                                                                                |
| One Camera ISO                       | `CompositorSourceIsoFrameStores { screen, camera, camera_size }` (`compositor.rs:781-788`); `RecordingRole::Camera` (`source_iso.rs:977`)                                  | Fixed roles: one Screen file, one Camera file                                                                                            |
| ISO platforms                        | `SEPARATE_SOURCE_RECORDINGS_SUPPORTED = cfg!(macos or windows)` (`source_iso.rs:45`)                                                                                       | **No ISO on Linux** (its raw YUV bridge cannot be stream-copied); none on Windows' D3D11 media path (#1631)                              |
| Warm swap                            | `live_layout.rs:11-14` (swap on ready), `plan_live_swap` (:394)                                                                                                            | macOS and Windows                                                                                                                        |
| Linux camera switch off              | `recording.rs:8389-8400`: "no Linux adapter swaps a screen or camera mid-session yet"                                                                                      | Refused with a named reason                                                                                                              |
| Layout-wide camera options           | `LayoutSettings.camera_*` (`lib.rs:673-739`: look, background, shape, corner, size, key, mirror, zoom, offsets, fit)                                                       | One set per layout, not per camera                                                                                                       |
| Layout presets                       | `LayoutPreset` (`lib.rs:906-920`)                                                                                                                                          | Screen+camera, screen, camera, side by side, the vertical ones; none with two cameras                                                    |
| Camera ids                           | macOS `AVCaptureDevice.uniqueID`; Linux `camera:linux-v4l2:` from `/dev/v4l/by-id` (`linux_v4l2_camera.rs:6`, :141); Windows hex of the dshow friendly name                | Windows refuses twins (`audio_capture_adapter.rs:1318`); Linux twins without a USB serial share a by-id name                             |
| Camera sources                       | macOS AVFoundation, one `AVCaptureSession` per camera (`preview_camera.rs:8825`); Windows FFmpeg dshow child per camera (:5216); Linux V4L2 (`linux_v4l2_camera.rs`); SRT  | USB/UVC, capture cards, Continuity (macOS), and one SRT Camera; the SRT Camera takes the same single slot (`compositor.rs:1795-1800`)    |
| USB shortfall step-down              | `capture_health.rs:543` and `camera_capture.rs:9` (the Cam Link field diagnosis)                                                                                           | One camera, after it is already slow: one restart a tier down                                                                            |
| Capture size cap                     | `camera_capture_box` (`camera_capture.rs:106-116`): long side capped at the canvas's                                                                                       | Per camera already; does not know the camera's box on the canvas                                                                         |
| Microphone sync offset               | `microphone_sync_offset_ms` (`lib.rs:2111`), `split_sync_offsets` (`session_audio.rs`)                                                                                     | One offset for the one camera                                                                                                            |
| Camera effect stage                  | `camera_effect_stage.rs`, armed per camera session (`apply_camera_background_to_shared`, `preview_camera.rs:186`)                                                          | Lives inside the camera session, so it is per camera already; today it reads `state.preview_camera.active`                               |
| Windows D3D11 media path             | `windows_d3d11_unmapped_scene_features` (`windows_d3d11_session.rs:663`)                                                                                                   | Draws one camera; unmapped features fall back to the CPU bridge                                                                          |
| Scene editor                         | `apps/videorc/src/screens/scene/editor.rs:258` (`camera_id: Option<String>`), freeform canvas (`canvas.rs`)                                                                | One camera per scene in the editor                                                                                                       |

## Design rules (each one a test)

1. **A new camera never disturbs one on air.** Opening, failing, stepping
   down or closing camera B never restarts, stalls or re-times camera A.
2. **A cut never opens a camera.** A cut only changes which open camera a
   scene box shows. A box bound to a camera that is not running refuses
   the cut with a reason; it never shows black.
3. **Every leg cuts on the same tick.** The Preview, the recording, every
   stream leg, Clips and Videorc Camera.
4. **Per-camera privacy.** Each camera's background effect (plan 258) runs
   in that camera's session; cutting to a camera with an effect on shows
   its processed frame or its cover, never a raw frame.
5. **Degrade, never fail the show.** A camera the bus cannot carry at its
   mode runs a tier lower and says why; if no tier fits it stays closed
   and says why. Nothing on air goes black.
6. **One clock.** Every camera on air shows the same moment the microphone
   hears, within one frame at 30 fps after alignment (M8).

## How it works

### The camera pool (M2)

- `AppState.preview_camera` becomes `cameras: CameraPool`, a map from
  `SourceKey` to today's `PreviewCameraRuntime` (each with its own status,
  recovery, effect stage and `FrameStore`). A pool of one is today's app;
  M2 changes no behaviour until a second camera is asked for.
- **The cap:** four local cameras plus the SRT Camera (a fifth source).
  The SRT Camera leaves the single slot and joins the pool like any other.
- **Who keeps a camera open:** the scenes of the running session, plus the
  Studio's "Ready cameras" list (Settings → Cameras). A camera in neither
  is closed. Talk-show rooms keep today's rule: the room borrows one
  camera (`lent_to_talk_show`).
- **Standby cameras (D2):** a camera open but on no output keeps capturing
  at its full rate (so a cut is instant and its effect matte is fresh), but
  the compositor neither uploads nor draws it; only its latest frame
  handle is kept.
- **Compositor:** `CompositorLiveSources.camera` becomes a map; each
  visible `Camera` scene source binds by its `device_id`, and
  `last_camera_frame` is kept per camera. The render inputs carry a small
  list of camera frames instead of one.
- **Backward compatibility:** `SourceSelection.camera_id` stays and means
  "the main camera"; a new `cameras: Vec<String>` (default empty) lists the
  others. Old saved scenes load as one camera.

### The hot cut (M3)

- A scene has a **main camera box** (the camera in single-camera presets;
  the large box in Picture in picture). `compositor.cameraCut { cameraId }`
  rebinds that box's `device_id` in the primary and the vertical snapshot
  on the same tick; layout, crop and Lens stay the box's. ISO snapshots are
  untouched (each camera has its own file).
- **Hard cut** by default (a switcher's cut). A scene change still uses the
  scene transition (plan 269). A cut during a running transition applies
  to the transition's target.
- **Keys:** ⌃⌥1 to ⌃⌥4 cut to Ready camera 1-4 (`GPUI_ACTIONS`,
  `desktop/global_shortcuts.rs`); ⌘K "Cut to <camera name>".
- **Refusals in plain words:** "Camera 2 isn't running", "Camera 2 is
  paused: the iPhone is locked" (Continuity), "Camera 2 is still starting".
- **Linux:** the camera source switch is turned on for cuts between open
  cameras (no capture restart is involved). Switching to a camera that is
  not open stays refused on Linux until a later plan.
- Not on the remote, LAN or MCP allowlists in this plan (each needs its
  leak argument); a follow-up once the RPC settles.

### USB bandwidth (M4)

- **Read the topology.** For each camera, which host controller and which
  speed (USB 2 high speed or USB 3): Linux sysfs
  (`/sys/class/video4linux/videoN/device` up to the `usbN` root, `speed`);
  macOS IORegistry `locationID` (its top byte names the controller);
  Windows `DEVPKEY_Device_LocationPaths` and the parent chain through
  CfgMgr32. PCIe capture cards and Continuity have no USB budget. Unknown
  topology is treated as one shared USB 2 controller (the cautious
  guess).
- **Plan before opening.** Each mode has an estimated rate (raw: width ×
  height × bytes per pixel × fps; MJPEG: a fraction, from a table the probe
  fills). Cameras on one controller must fit its budget (USB 2 about 60 %
  of 480 Mbit/s for periodic transfers; USB 3 far more; numbers set by
  M2's probe). The planner prefers MJPEG on USB 2, and sizes each camera to
  the largest box it fills on any output (a PiP inset needs far less than
  1080p), never above `camera_capture_box`'s cap.
- **Catch what the plan missed.** A start that fails the way a full bus
  fails (Linux `VIDIOC_STREAMON` `ENOSPC`; a Windows dshow or Media
  Foundation start error; a macOS session that delivers nothing within its
  warm-up) is retried one tier down, then two; the existing step-down
  (`capture_health.rs:543`) covers a camera that slows later.
- **Say so.** Studio status and Settings → Cameras: "Camera 3 shares a USB
  port's bandwidth with Camera 1, so it runs at 720p. Plug it into another
  port for full quality." Never a toast per retry; one line per camera.

### Layouts (M5, M6)

- Two new presets, horizontal and vertical: **Dual split** (two cameras
  side by side, or stacked in vertical) and **Picture in picture** (the
  main camera full, a second camera in a corner box that reuses the
  camera corner and size controls).
- **Per-camera options.** The layout's camera options (shape, look,
  background, mirror, Lens zoom and offset, key) move to each camera
  source, keyed by device like `cameraBackgrounds`
  (`videorc-app-core` `studio/camera_background.rs`). The layout values
  stay as the default for a camera with none of its own, so old layouts
  load unchanged.
- **Freeform (M6):** the scene editor's "Add camera" picks any Ready
  camera; each camera source has its own inspector (Lens, shape, effects).
  Plan 269's transitions already glide two cameras by id.

### Per-camera ISO files (M7, M12)

- `CompositorSourceIsoFrameStores.camera` becomes a list, one store,
  raster and encoder leg per camera on an output (or on standby, D2), each
  named in the Library by the camera's name ("Combined", "Screen", "Face
  cam", "Overhead"). Plan 200's shed rule keeps Combined first: under load
  the camera files shed from the last camera to the first, then the Screen
  file.
- **Encoder sessions.** Combined, two stream legs, a Screen file and four
  camera files is eight encodes. Apple silicon's VideoToolbox carries
  that; consumer NVIDIA drivers cap concurrent NVENC sessions (5 to 8 by
  driver). M7 probes the limit at arm time and refuses the extra camera
  files with a named reason before Record, never mid-take.
- **Linux (D6, M12, last):** Linux has no ISO at all today. M12 builds the
  encoded, timestamped bridge the ISO legs need (VAAPI where the box
  passes the render-node policy, openh264 otherwise), for the Screen file
  and every camera file. Large and risky; last.

### One clock (M8)

- **The problem.** Each camera shows the room some time after it happened:
  a USB webcam roughly 60-120 ms, a camera through an HDMI capture card
  roughly 50-150 ms, Continuity over Wi-Fi roughly 100-250 ms, the SRT
  Camera at least its latency setting (numbers from vendor notes and
  forums, unverified; M8 measures). One microphone offset cannot fit two
  cameras, so a cut from a fast camera to a slow one moves the lips.
- **Align to the slowest (D3).** Each camera gets `delay_ms` = the slowest
  on-air camera's latency minus its own. The compositor keeps a short
  history of frame handles per camera (no copies) and picks, per tick, the
  newest frame captured at or before `tick − delay`. The microphone offset
  then matches the common delay. A cap of 250 ms; a camera slower than
  that is said in status and left unaligned.
- **macOS zero-copy.** Holding pixel buffers from AVFoundation's pool
  starves the capture (it drops late frames). The history holds at most
  the buffers the pool can spare; M8 proves no extra drops, or copies into
  our own IOSurface pool for the delayed camera only.
- **Sync check.** Settings → Cameras → Sync check: clap once where every
  camera sees it. The app finds the clap's sound onset on the microphone
  and its motion onset in each camera (a frame-difference spike) and sets
  each camera's delay; each camera keeps a manual trim (±250 ms).

### Effects and vision per camera (M9)

- The effect stage is already per camera session, so a pool gives each
  camera its own. The budget is the limit: plan 258 measured Vision's
  `.balanced` matte at 22.6-26.5 ms p95 per frame, and Windows and Linux
  run their matte on the CPU until 258 S10/S11.
- **The cap (D4):** background effects on up to two cameras at once on
  macOS, one on Windows and Linux; a further camera's Background tile is
  disabled with "Background effects run on two cameras at a time". A
  standby camera with an effect keeps its matte running (rule 4), so the
  cap counts open cameras, not on-air ones.
- Plan 278's frame reader (F1) and `camera_face` (F2/F4) are keyed by
  camera: one reader and one detector per running camera, as 278 already
  says ("one face detector per running camera"). F1's "a second camera" out
  of scope note is lifted by M9.

### Plans 277 and 278

- **Plan 277 (B-cam) is paused.** B-cam's goal, a second angle to cut to,
  is what real cameras give. Decided (D5): 279 **folds in B1** as a
  **crop angle** (M11): a second camera source bound to the same device
  with its own Lens framing, cut by the same keys as a real camera. That
  replaces B1's special `apply_camera_angle` step with the general cut, so
  there is one cut path. B2 (face follow), B3 (sharp capture) and B4 (auto
  cuts) stay in 277, paused, and when they resume they target 279's cut:
  face follow frames a crop angle; the auto director picks between any
  open angles, real or crop. 277 B6 and B7 (side view research) are
  unchanged.
- **Plan 278** is not needed by M1-M8. M9 depends on 278 F1 only for its
  per-camera reader; if 278 has not landed, M9 ships the effect cap alone.

### Focus zoom and Point

- Focus zoom zooms the screen or window only (plan 269 D2), so cameras
  never zoom with it and the count of cameras does not change it. A cut
  does not reset Focus zoom; a scene change keeps today's rule.
- The compositor choke point stays: transition, ISO snapshots, Focus zoom,
  then the Point mark (plan 274). The cut is a snapshot rebinding before
  all of them, so each sees the cut camera like any other.
- Point (plan 274) marks the screen, never a camera; unaffected.

### Continuity Camera and AVFoundation (macOS)

- macOS has no `AVCaptureMultiCamSession` (that class is iOS and iPadOS);
  Videorc already gives each camera its own `AVCaptureSession`, which is
  how macOS apps run several cameras. Apple does not document a count; M2's
  probe measures four at once on the owner's Mac.
- **Continuity stalls**: the phone locks, takes a call, is moved or walks
  out of range. The camera stops delivering without an error. Its box
  holds the last frame, then after 2 s shows a designed still ("Camera
  paused"); a cut to it is refused with the reason; it rejoins when frames
  return. A Continuity camera is never the only camera the pool would drop
  to.
- **Desk View** is a second device from the same phone and a natural
  overhead for Picture in picture; whether macOS runs it beside the phone's
  main camera in another app's sessions is measured in M2.

## Platforms

|                            | macOS                          | Windows                                      | Linux (X11 and Wayland)                     |
| -------------------------- | ------------------------------ | -------------------------------------------- | ------------------------------------------- |
| M1 twin cameras            | Already unique (`uniqueID`)    | dshow moniker ids                            | `by-path` when `by-id` collides             |
| M2 pool, M3 hot cut        | Yes                            | Yes (one FFmpeg dshow child per camera)      | Yes (the switch turned on for open cameras) |
| M4 USB topology            | IORegistry `locationID`        | CfgMgr32 location paths                      | sysfs                                       |
| M5/M6 layouts and freeform | Yes                            | Yes, on the CPU bridge until M10             | Yes (GL and CPU paths)                      |
| M7 per-camera ISO          | Yes                            | Yes (CPU bridge; NVENC session limit probed) | M12                                         |
| M8 one clock               | Yes (zero-copy history capped) | Yes                                          | Yes                                         |
| M9 effects per camera      | Two at once                    | One at once                                  | One at once                                 |
| M10 D3D11 draws N cameras  | n/a                            | Yes                                          | n/a                                         |
| Continuity and Desk View   | Yes                            | n/a                                          | n/a                                         |

## Privacy

- Rule 4: each camera's effect runs in its own session; a cut never shows
  a raw frame of a camera with an effect on (a test cuts to such a camera
  at its first frame).
- Standby cameras are not on any output, but the camera light is on for
  every open camera. Settings → Cameras says which cameras are kept ready;
  removing one closes it.
- Hide screen is untouched (cameras are not the screen).
- No camera frame, topology or latency leaves the device; status shows
  numbers and names only.

## Performance budget (targets, set from M2's probe)

- A standby camera costs capture and decode only: no upload, no draw.
  Target on the owner's Mac: under 3 % of one core per standby 1080p30
  camera; on Windows (an FFmpeg MJPEG decode per camera) under 10 %.
- Four cameras open, two on air, recording 1080p60 and streaming: the
  compositor tick p95 within plan 261's budgets in `pnpm perf:gpui`.
- Each camera on air adds one texture upload (zero-copy on macOS).

## Risks and unknowns

- **The pool refactor (M2)** touches the most-used camera code in the
  backend (`preview_camera.rs` is 14.7k lines, with recovery, warm-up and
  zombie rules tuned on field incidents). Mitigation: a pool of one first,
  every existing camera test and smoke green before a second camera is
  allowed; the second camera behind a debug flag until M3.
- **USB bandwidth (M4)** varies by controller, hub, cable and camera
  firmware; estimates will be wrong for some cameras. Mitigation: the
  failure catch and step-down behind the planner; the planner is cautious
  for unknown topology; the probe's table is committed and grows with
  field reports.
- **AVFoundation limits**: the number of concurrent sessions and their
  behaviour under memory pressure are undocumented. M2's probe measures;
  the cap of four may drop on older Macs (said in Settings).
- **Continuity stalls** are silent; handled by the stall still and the
  refused cut. Desk View beside the main Continuity camera is unverified.
- **Windows twins**: the dshow moniker (`@device_pnp_…`) is stable per USB
  port, not per camera; moving a camera to another port makes it a new
  camera. M1 keeps a friendly-name fallback when only one camera has that
  name, so single-camera users see no change.
- **GPU and CPU cost**: four FFmpeg decodes on Windows; four uploads on
  Linux GL. Standby cameras skip the upload; the budget gates each slice.
- **Segmentation budget**: two mattes at 30 fps on macOS is about 1.5
  Vision pipelines' worth; the cap (D4) holds it. Windows and Linux are
  CPU mattes until 258 S10/S11.
- **A/V sync (M8)**: camera latency is not in the timestamps (sensor to
  USB happens before the host stamps the frame), so only the sync check
  measures it; a camera whose latency changes (Continuity on Wi-Fi) drifts.
  M8 shows the measured delay and when it was measured.
- **Encoder sessions (M7)**: NVENC caps; refused at arm time, never
  mid-take.
- **Linux ISO (M12)** is a new encoded bridge on a platform with VAAPI
  quirks and render-node quarantine; it needs the named Linux box
  (`docs/linux-port-plan.md`) for every behaviour claim.
- **Windows D3D11 media path (M10)** draws one camera; until M10 a scene
  with two cameras runs on the CPU bridge on Windows, which costs more.

## Out of scope

- More than four local cameras; network cameras other than the one SRT
  Camera (NDI, RTSP).
- A preview/program switcher (the Studio stays one program view).
- Cut by phone remote, Stream Deck or MCP (follow-up, each with its
  allowlist entry and leak argument).
- Talk-show rooms with several host cameras (the room publishes one).
- Re-cutting a finished take from its camera files in the Library (the
  files and a cut log keep the door open).
- Switching to a camera that is not open, on Linux, mid-session.
- The Electron app (retired for Mac and Linux).

## Owner decisions

The owner answered all six on the plan's Live page on 2026-12-21, each
with the recommended choice.

| #   | Question (tag)                               | Owner's answer                              | What it means for the slices                                                                                                                                                        |
| --- | -------------------------------------------- | ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | Free or Premium (Q414)                       | **Free**                                    | No entitlement gate in any slice; every camera count, layout, cut and camera file is free (local, no cloud cost, as 277 D9)                                                         |
| D2  | Cameras not on air (Q415)                    | **Keep running**                            | Ready cameras capture at full rate but are not uploaded or drawn (M2); a cut never opens a camera (rule 2, M3); standby cameras record their files (M7) and keep a fresh matte (M9) |
| D3  | Keeping cameras in sync (Q416)               | **Align to the slowest**, with a clap check | M8 holds faster cameras back to the slowest (cap 250 ms), the microphone offset matches, the clap check sets the delays and each camera keeps a manual trim                         |
| D4  | Background effects on several cameras (Q417) | **Two on Mac, one elsewhere**               | M9's cap until plan 258 S10/S11 move Windows and Linux mattes to the GPU; the cap counts open cameras, not on-air ones                                                              |
| D5  | Plan 277 B-cam (Q418)                        | **Fold B1 in**, the rest stays paused       | M11 builds B1 as crop angles on 279's cut and marks 277 B1 done; 277 B2-B4 resume later on that cut; B6 and B7 unchanged                                                            |
| D6  | Linux camera files (Q419)                    | **Build it in this plan, last**             | M12 is the last build slice: it starts after M1-M11 are merged and M13's first pass is green, and M13 re-runs on Linux when it lands                                                |

## Slices

Battle order (size; risky ones marked). Slice ids keep their numbers from
the first draft; M13's first pass runs before M12 so Linux ISO is last (D6).

1. M1 Twin cameras get their own names, every platform (none). **S**,
   about 3 days. The smallest slice; ships on its own.
2. M2 The camera pool: several cameras open, one on air (M1). **M**,
   **risky**.
3. M3 Hot cut between open cameras, while recording or live (M2). **S-M**.
4. M4 USB bandwidth: read the topology, plan modes, degrade (M2). **M**,
   **risky**.
5. M5 Dual split and Picture in picture (M3; M4 recommended). **M**.
6. M6 Freeform cameras in the scene editor (M5). **M**.
7. M7 Per-camera ISO files, macOS and Windows (M2; M5 to see it). **M**,
   **risky**.
8. M8 One clock: cameras in sync with the microphone (M3). **M**,
   **risky**.
9. M9 Effects and vision per camera (M2; plan 278 F1 for the reader).
   **S-M**.
10. M10 Windows D3D11 media path draws every camera (M5). **M**, **risky**.
11. M11 Crop angles, plan 277 B1 folded in (M3). **S**.
12. M13 One build and one smoke per platform on main (M1-M11 merged).
13. M12 Linux ISO files, last (M7, M13's first pass). **L**, **risky**.
    M13's Linux steps re-run when it lands.

## Slice M1 — Twin cameras get their own names

**Goal:** two identical cameras can be told apart and either can be
picked, on every platform, even with one open at a time.
**Depends on:** none.
**Touches:** Windows: the dshow inventory parse (`audio_capture_adapter.rs`
`resolve_dshow_kind`, :1297) gives each camera an id from its preferred
moniker (`@device_pnp_…`) when its friendly name is not unique, and keeps
today's hex-of-name id when it is (so saved scenes keep working); the
picker label adds "(2)" and the USB port. Linux: when two cameras share a
`/dev/v4l/by-id` link (no USB serial), fall back to `/dev/v4l/by-path` for
both (`linux_v4l2_camera.rs:141`). macOS: a test that two devices with the
same name keep their `uniqueID` ids. `devices.rs` label rule; app-core
picker words.
**Done when:** unit tests: an inventory with two "USB Camera" video
devices yields two distinct ids, each resolving to its own moniker; one
"USB Camera" keeps its old id; an old hex id resolves while unambiguous
and gives the named "plug it back into the port it used" reason when it
is not; Linux twins get by-path ids, a single camera keeps by-id; fmt,
clippy (debug and release), Windows and Linux CI green.
**Prove it:** on a Windows box with two identical USB webcams (or one
webcam plus a fixture inventory if none exist, said in the PR), pick each
in turn and see its own picture; on Warchief the same with two V4L2
cameras or a named reason. Real devices only with the launch-env flag.
**Out of scope:** opening both at once (M2).

## Slice M2 — The camera pool

**Goal:** the backend can hold up to four local cameras and the SRT Camera
open at once; scenes still show one.
**Depends on:** M1.
**Steps:**

1. `pnpm probe:multi-camera` (new, `scripts/probe-multi-camera.mjs`):
   opens one to four cameras through the debug backend (fixture cameras by
   default; real ones with the launch-env flag) and records per camera:
   time to first frame, delivered fps, CPU, failures, and on macOS whether
   Desk View runs beside its phone's main camera. Run on the owner's Mac,
   a Windows box and Warchief; results in `docs/acceptance/`.
2. `CameraPool` in place of `AppState.preview_camera`; every call site
   takes a `SourceKey` (today's one camera passes the main camera's key).
   A pool of one must pass every existing camera test unchanged.
3. Fixture cameras: `VIDEORC_FIXTURE_CAMERAS=1..4`, each its own colour
   and index code plus a frame counter (`camera_fixture.rs`), refused in
   packaged builds like the one fixture camera.
4. The compositor's live sources and render inputs hold a list of camera
   frames; each `Camera` scene source binds by `device_id`; standby
   cameras are not uploaded (D2).
5. `SourceSelection.cameras`, `cameras.status` (per camera: state, mode,
   fps, reason), Settings → Cameras → Ready cameras (kit components only).
6. Rule 1 in code: a camera's failure, restart or step-down is contained
   in its pool entry.

**Done when:** every existing camera test, `pnpm smoke:recording-studio`
and `pnpm smoke:camera-background -- --effect all` pass with a pool of
one; new tests: two fixture cameras open, killing one leaves the other's
frame cadence unchanged (rule 1); a standby camera's frames are never
uploaded (a counter); the SRT Camera opens beside a local camera; old
saved scenes load; fmt, clippy, Windows and Linux CI green.
**Prove it:** new `pnpm smoke:multi-camera -- --pool`: debug app,
isolated profile, four fixture cameras ready, one on air, recording 20 s:
the recording shows only camera 1's colour, every camera's status reports
its fps within 10 %, and `pnpm perf:gpui` shows the standby cost within
the budget. Run on the Mac, Warchief and a Windows box.
**Out of scope:** cuts, layouts with two cameras.

## Slice M3 — Hot cut

**Goal:** a key cuts the main camera box between open cameras on every
output in the same frame, on every platform.
**Depends on:** M2.
**Touches:** `compositor.rs` (`cameraCut` rebinding on both snapshots,
the cut during a transition), `main.rs` (`compositor.cameraCut`),
`videorc-protocol`, `recording.rs` (turn the Linux camera switch on for
open cameras, :8389), app-core (`Studio::cut_to_camera`, `GPUI_ACTIONS`
⌃⌥1-4), GPUI (a Cameras strip under the Preview: one chip per Ready
camera with its key, pressed while on air; ⌘K entries; the refusal
lines), `CONTEXT.md` (glossary: Ready camera, main camera box, cut),
`docs/ui-copy.md`.
**Done when:** compositor tests: a cut changes the primary and vertical
snapshots on the same tick and no ISO snapshot; a cut to a camera that is
not running is refused with its reason; a cut during a transition lands
on the target; a cut to a camera with an effect shows its processed frame
or cover, never raw (rule 4); the shortcut tests list ⌃⌥1-4; app-core
view-model tests for the strip's words.
**Prove it:** `pnpm smoke:multi-camera -- --cut`: two fixture cameras,
record and stream to a local RTMP sink for 10 s, cut at 3 s, 5 s and 7 s;
ffmpeg reads the fixture colour per frame and requires each change within
one frame of its cut on the recording and the sink, both legs on the same
frame; on Warchief the same run proves the Linux cut. Then the owner cuts
by key with two real cameras, by eye.
**Out of scope:** two cameras in one scene (M5).

## Slice M4 — USB bandwidth

**Goal:** a camera the bus cannot carry is planned or stepped down before
it fails, says why, and never disturbs a camera on air.
**Depends on:** M2.
**Touches:** `camera_topology.rs` (new; Linux sysfs, macOS IORegistry,
Windows CfgMgr32 readers behind one pure planner), `camera_capture.rs`
(mode choice from the planner and the box size), the start-failure
classifier per platform, `cameras.status` (controller, speed, planned
mode, the reason line), Settings → Cameras.
**Done when:** planner unit tests: two 1080p30 MJPEG cameras on one USB 2
controller fit, a third is planned at 720p; raw YUYV is never planned on
a shared USB 2 controller above 480p; unknown topology plans as one USB 2
controller; a PiP inset camera is sized to its box; failure classifier
tests on recorded error strings for each platform (ENOSPC, the dshow and
MF start errors, a silent macOS session); a failed start retries at most
two tiers down and never touches another camera.
**Prove it:** on Warchief and a Windows box, three real USB 2 webcams on
one hub (launch-env flag): all three open, at least one stepped down with
the reason line, none black; then on separate controllers, none stepped
down. The owner reads the reason line once.
**Out of scope:** USB hubs' own power limits; Thunderbolt docks beyond
reading them as controllers.

## Slice M5 — Dual split and Picture in picture

**Goal:** a scene can show two cameras: side by side (stacked in
vertical) or one inset in the other.
**Depends on:** M3; M4 recommended.
**Touches:** `LayoutPreset` (`DualSplit`, `CameraPip` and vertical
twins), `scene.rs` and `live_layout.rs` (two camera needs), per-camera
options keyed by device (`videorc-app-core`, defaults from the layout's
values), the Studio layout picker and the camera inspector, Windows
`windows_d3d11_unmapped_scene_features` ("multi-camera" until M10).
**Done when:** scene tests: both presets build two bound camera sources
with the second camera's own options; an old layout loads unchanged; a
cut in PiP swaps only the main box; Windows picks the CPU bridge for two
cameras with the named reason; render tests on Metal, CPU, Linux GL and
D3D11's fallback draw both colours in their boxes.
**Prove it:** `pnpm smoke:multi-camera -- --layouts`: each preset
recorded and streamed, ffmpeg reads each fixture colour inside its box;
the owner looks at PiP with a face and an overhead camera.
**Out of scope:** freeform (M6).

## Slice M6 — Freeform cameras in the scene editor

**Goal:** any Ready camera can be added and placed anywhere in a scene.
**Depends on:** M5.
**Touches:** `apps/videorc/src/screens/scene/editor.rs` (`camera_id`
becomes a list of camera sources), `canvas.rs`, `inspector.rs`,
`camera.rs` (one inspector per camera source), saved scenes.
**Done when:** editor view-model tests: add, move, resize, remove a
second and a third camera; a saved scene with three cameras reloads;
plan 269's two-camera glide test passes with editor-made scenes.
**Prove it:** `pnpm smoke:multi-camera -- --freeform` with three fixture
cameras in a hand-placed scene, each colour read in its box; the owner
builds a scene by hand once.
**Out of scope:** more than four cameras.

## Slice M7 — Per-camera ISO files, macOS and Windows

**Goal:** with separate source recordings on, every open camera on an
output (or standby, D2) records its own file.
**Depends on:** M2; M5 to see two cameras.
**Touches:** `CompositorSourceIsoFrameStores` (a camera list),
`source_iso.rs` (roles per camera, names, the plan 200 shed order),
`compositor_source_iso_batch.rs`, the encoder-session probe at arm time,
the Library rows and export, `pnpm smoke:separate-source-fixture` (two
cameras).
**Done when:** fixture tests: two cameras give two Camera files, each its
own camera's colour only, each the camera's own size (plan 200 D2), each
with no captions, banners or marks; the shed order is last camera first;
an encoder limit refuses the extra file before Record with the named
reason; the Library lists each by camera name.
**Prove it:** `pnpm smoke:separate-source-fixture` and
`pnpm smoke:multi-camera -- --iso` on the Mac and a Windows box: every
file passes the analyzer; on the Mac a real two-camera take through the
packaged app with `pnpm smoke:separate-source-take`.
**Out of scope:** Linux (M12); the D3D11 media path (#1631).

## Slice M8 — One clock

**Goal:** a cut between cameras with different delays keeps the lips on
the voice.
**Depends on:** M3.
**Touches:** `camera_sync.rs` (new, pure: delays from latencies, the
history pick), the compositor's per-camera frame pick, the microphone
offset (`split_sync_offsets`), the sync check (audio onset on the
caption tap's microphone frame, motion onset per camera), fixture cameras
with a set latency and a flash, Settings → Cameras → Sync check.
**Done when:** unit tests: delays from latencies, the 250 ms cap, the
pick never shows a frame newer than `tick − delay`; macOS: the history
never holds more buffers than the pool spares (a fake pool), or the copy
path takes over; the sync check finds a synthetic clap within 1 frame;
`pnpm test:scripts` A/V analyzer green.
**Prove it:** `pnpm smoke:multi-camera -- --sync`: two fixture cameras at
40 ms and 160 ms latency flash with the synthetic microphone's click; the
recording's analyzer puts each camera's flash within one frame of the
click on both sides of a cut. Then the owner's clap check with a webcam
and a Continuity camera.
**Out of scope:** drift correction while live (a re-check is manual).

## Slice M9 — Effects and vision per camera

**Goal:** background effects and plan 278's readers work per camera,
within budget.
**Depends on:** M2; plan 278 F1 for the reader (the cap ships without it).
**Touches:** effect arming per pool entry, the cap and its disabled tile
line, 278's `CameraFrameReader` and `camera_face` keyed by camera.
**Done when:** tests: effects on two cameras on macOS, a third refused
with the line; one on Windows and Linux; a standby camera with an effect
keeps a fresh matte; a reader per camera, one detector per running
camera.
**Prove it:** `pnpm smoke:camera-background -- --effect all` with two
fixture cameras (the room in neither recording, either side of a cut);
`pnpm perf:gpui` with two mattes on the Mac.
**Out of scope:** raising the cap (after 258 S10/S11).

## Slice M10 — Windows D3D11 media path draws every camera

**Goal:** Windows scenes with two or more cameras stay on the D3D11 media
path.
**Depends on:** M5.
**Touches:** `windows_d3d11_session.rs` (N camera inputs in the scene
plan; "multi-camera" leaves the unmapped list).
**Done when:** Windows CI tests draw two and four cameras through the
D3D11 plan; per `AGENTS.md`, process tests 25 times and the full Windows
suite three times.
**Prove it:** `pnpm smoke:multi-camera -- --layouts` on a Windows box
reports the D3D11 media path; `pnpm perf:gpui` better than M5's CPU
bridge numbers.
**Out of scope:** ISO on the D3D11 path (#1631).

## Slice M11 — Crop angles (plan 277 B1)

**Goal:** a second "camera" that is a closer framing of a real one, cut
by the same keys.
**Depends on:** M3 (D5 decided: this slice replaces plan 277 B1).
**Touches:** a camera source kind flag `cropOf` bound to the same pool
entry with its own Lens; the Ready cameras list ("Face cam, close");
`plans/277-b-cam.md` status (B1 done by 279 M11 once it merges). No
`apply_camera_angle` step and no `b-cam-toggle` key: crop angles cut with
⌃⌥1-4 like any Ready camera.
**Done when:** tests: a crop angle never opens a second capture; it only
narrows its device's frame (277 B1's visible-area rule); the Camera file
of that device stays wide.
**Prove it:** `pnpm smoke:multi-camera -- --cut` with one fixture camera
and one crop angle; the owner cuts between them by key.
**Out of scope:** face follow and auto cuts (277 B2, B4, paused).

## Slice M12 — Linux ISO files (last)

**Goal:** separate source recordings on Linux: the Screen file and every
camera file.
**Depends on:** M7 and M13's first pass (D6 decided: built in this plan,
last, so its risk never holds up M1-M11).
**Touches:** a Linux encoded, timestamped ISO bridge (VAAPI under the
render-node policy, openh264 otherwise), `SEPARATE_SOURCE_RECORDINGS_SUPPORTED`
on Linux, `smoke:separate-source-fixture` on Linux.
**Done when:** the fixture smoke passes on the Linux CI job; the analyzer
passes each file.
**Prove it:** the direct matrix command and `pnpm smoke:multi-camera --
--iso` on the named Linux box (`docs/linux-port-plan.md`), or an explicit
reason why that box could not run it; never probe a quarantined render
node.
**Out of scope:** anything else on the Linux bridge.

## Slice M13 — One build and one smoke per platform on main

**Goal:** prove the merged plan once per platform.
**Depends on:** M1-M11 merged. M12 starts after this first pass; when it
lands, the Linux steps (with `--iso`) run again on Warchief.
**Steps:** build the GPUI app from main on the Mac, Warchief and a
Windows box; `pnpm smoke:multi-camera` (all steps); `pnpm
smoke:recording-studio`; `pnpm smoke:camera-background -- --effect all`;
`pnpm perf:gpui` with one, two and four cameras.
**Done when:** all green or a named reason per box, and the owner runs a
real show with two cameras and says it works.

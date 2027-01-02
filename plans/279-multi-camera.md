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
- **The look, answered 2026-12-23** on its own Live page (W125, Q488 to
  Q491): small live pictures in the Cameras strip; **Ready cameras lives in
  Sources → Camera, not in a Cameras tab in Settings** (read "Settings →
  Cameras" below as Sources); **each scene remembers its camera**, so a cut
  saves into the scene on stream and the scene keys switch cameras too; the
  rest as shown. A scene that never had a cut shows the camera picked in
  Sources, and with one ready camera nothing changes.
- **Base:** `origin/main` `d19eb914e` (2026-12-21).
- **Starting point:** Neon's multi-camera audit on main `d19eb914e`
  (Live page `170a6125…`, thread S4z:P7998:G15sa). Every claim it made
  that this plan relies on was re-checked in the code; see
  [What exists today](#what-exists-today).
- **Route:** Orchestrator, then Implementation (recording-studio area for
  the backend, app area for the Studio and scene editor), Claude Hub Opus.
  Review by Neon (cross-model). M4's USB topology reading on three
  platforms and M12's Linux encoder reading are good Neon lanes (wide
  reads); M2a and M2b (the camera pool) stay on Opus.
- **Revised 2026-12-21** after Neon's cross-model review of `e3d7d85a2`
  (NEEDS CHANGES, PR #3287): every finding re-checked on `d19eb914e` and
  applied; slice numbers kept, M2 split into M2a and M2b. See
  [Review changes](#review-changes).
- **Relates to** plan 277 (B-cam, paused by this plan's D5; its status
  line says so) and plan 278 (Camera vision foundation); see
  [Plans 277 and 278](#plans-277-and-278). Plan 269's
  scene transitions already glide two cameras by id; Focus zoom is
  untouched (see [Focus zoom and Point](#focus-zoom-and-point)).

## What it is, in one paragraph

Two to four local cameras open at once, on macOS, Windows and Linux. The
creator cuts between them with a click (or a key they set) while recording
or live, and the cut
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
   id is its friendly name (found through Media Foundation, opened through
   DirectShow), and two "USB Camera"s are refused as ambiguous when the
   camera opens (`audio_capture_adapter.rs:1318-1327`). On Linux,
   serial-less twins share one `/dev/v4l/by-id` link, so one of them falls
   back to an unstable `/dev/videoN` id.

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

| Piece                                | Where                                                                                                                                                                                                                       | Today                                                                                                                                        |
| ------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| One camera per session               | `SourceSelection.camera_id` (`videorc-protocol` `lib.rs:542-549`)                                                                                                                                                           | One optional camera id                                                                                                                       |
| One open camera                      | `AppState.preview_camera: PreviewCameraSlot` (`state.rs:1131`), `Arc<Mutex<PreviewCameraRuntime>>` (`preview_camera.rs:219`)                                                                                                | A singleton: status, run id, publication epoch, the effect stage, recovery                                                                   |
| One camera in the compositor         | `CompositorLiveSources { camera: Option<PreviewCameraFrameSource>, last_camera_frame }` (`compositor.rs:1505-1513`); render inputs `camera_frame` (:2972, drawn at :10735)                                                  | Every visible `Camera` scene source draws the same frame                                                                                     |
| Scene sources already carry a device | `SceneSource { id, kind, device_id, transform, … }` (`lib.rs:1181-1193`)                                                                                                                                                    | The model can hold several cameras; the binding (`source_matches_key`, `compositor.rs:1959`) checks them all against the one open camera     |
| Transitions with two cameras         | `two_cameras_that_swap_places_each_glide_from_their_own` (`compositor.rs:11530`), plan 269                                                                                                                                  | Already match cameras by id, then by kind                                                                                                    |
| One Camera ISO                       | `CompositorSourceIsoFrameStores { screen, camera, camera_size }` (`compositor.rs:781-788`); `RecordingRole::Camera` (`source_iso.rs:977`)                                                                                   | Fixed roles: one Screen file, one Camera file                                                                                                |
| ISO platforms                        | `SEPARATE_SOURCE_RECORDINGS_SUPPORTED = cfg!(macos or windows)` (`source_iso.rs:45`)                                                                                                                                        | **No ISO on Linux** (its raw YUV bridge cannot be stream-copied); none on Windows' D3D11 media path (#1631)                                  |
| Warm swap                            | `live_layout.rs:11-14` (swap on ready), `plan_live_swap` (:394)                                                                                                                                                             | macOS and Windows                                                                                                                            |
| Linux camera switch off              | `recording.rs:8389-8400`: "no Linux adapter swaps a screen or camera mid-session yet"                                                                                                                                       | Refused with a named reason                                                                                                                  |
| Layout-wide camera options           | `LayoutSettings.camera_*` (`lib.rs:673-739`: look, background, shape, corner, size, key, mirror, zoom, offsets, fit)                                                                                                        | One set per layout, not per camera                                                                                                           |
| Layout presets                       | `LayoutPreset` (`lib.rs:906-920`)                                                                                                                                                                                           | Screen+camera, screen, camera, side by side, the vertical ones; none with two cameras                                                        |
| Camera ids                           | macOS `AVCaptureDevice.uniqueID`; Linux `camera:linux-v4l2:` from `/dev/v4l/by-id` (`linux_v4l2_camera.rs:6`, :93-156); Windows hex of the friendly name                                                                    | Windows refuses twins at open (`audio_capture_adapter.rs:1318`); a Linux by-id link points at one node, so the other twin gets `/dev/videoN` |
| Windows camera discovery             | `list_media_foundation_cameras` (`camera_capture.rs:681-746`, `MFEnumDeviceSources`, symbolic link at :719-734); dshow inventory only at open (`preview_camera.rs:1221-1270`, `Semaphore::new(2)` with `try_acquire_owned`) | Discovery and open speak different ids (MF symbolic link vs dshow moniker); a third concurrent open is refused "still closing"               |
| Windows camera id users              | `camera_low_light.rs:550, 570, 685-725` (`MatchingCameras::open`), `camera_system_effect.rs:560-563`                                                                                                                        | Both decode `parse_windows_dshow_camera_id` and match the MF friendly name                                                                   |
| Global shortcuts                     | `SCENE_SLOT_ACTIONS` default `Control+Alt+1..9` on macOS, `Control+Alt+Shift+1..9` elsewhere (`desktop/global_shortcuts.rs:246-266`), registered before `GPUI_ACTIONS` (:307-316, :54)                                      | ⌃⌥1-4 are taken on macOS; the gate refuses duplicates (:14)                                                                                  |
| Unused camera stop                   | `UNUSED_CAMERA_STOP_GRACE` 1 s (`live_layout.rs:80`), the screen-only stop and `reconcile_source_iso_capture_demand` (:2405-2469); `capture_recovery.rs`                                                                    | A camera no scene needs is stopped after 1 s                                                                                                 |
| Metal key cache                      | `keyed_camera_identity: Option<u64>` (`metal_compositor.rs:1622`, compared at :3376)                                                                                                                                        | One camera's chroma-key history; another camera resets it                                                                                    |
| Windows D3D11 camera read            | `WindowsLiveSources` (`windows_d3d11_session.rs:1228-1270`, reads `state.preview_camera`), drawn at :3372, :4134; unmapped features checked only at start (`recording.rs:5858`)                                             | Reads the camera apart from `compositor.rs`                                                                                                  |
| ISO eligibility and audio            | `validate_source_eligibility` (`source_iso.rs:244-265`, needs a camera **and** a screen); `SourceAudioTaps` (:741-775, one `microphone` tap and FIFO)                                                                       | No camera-only take; one microphone FIFO                                                                                                     |
| ISO roles in storage                 | `recording_role IN ('screen', 'camera')` (`storage.rs:2374, 2989, 3048-3054, 3157, 3325, 3342, 3350`), `stream_report.rs:690`                                                                                               | Crash recovery and reports key on those two strings                                                                                          |
| ISO batch store                      | `compositor_source_iso_batch.rs:16-22` (`MEMBERS = 3`, `SEPARATE_MEMBERS = [SCREEN, CAMERA]`), `shed_separate_members` (:88-100)                                                                                            | Fixed arrays; sheds every separate member at once                                                                                            |
| Linux encode                         | `EncoderBridgeVideoOutput::RawYuv420p` (`recording.rs:1942`) into FFmpeg `h264_vaapi` or `libopenh264` (`select_linux_h264_encoder`, :18200); ISO needs `-c:v copy` from timestamped MPEG-TS (`source_iso.rs:519-535`)      | No in-process H.264 on Linux                                                                                                                 |
| Camera sources                       | macOS AVFoundation, one `AVCaptureSession` per camera (`preview_camera.rs:8825`); Windows FFmpeg dshow child per camera (:5216); Linux V4L2 (`linux_v4l2_camera.rs`); SRT                                                   | USB/UVC, capture cards, Continuity (macOS), and one SRT Camera; the SRT Camera takes the same single slot (`compositor.rs:1795-1800`)        |
| USB shortfall step-down              | `capture_health.rs:543` and `camera_capture.rs:9` (the Cam Link field diagnosis)                                                                                                                                            | One camera, after it is already slow: one restart a tier down                                                                                |
| Capture size cap                     | `camera_capture_box` (`camera_capture.rs:106-116`): long side capped at the canvas's                                                                                                                                        | Per camera already; does not know the camera's box on the canvas                                                                             |
| Microphone sync offset               | `microphone_sync_offset_ms` (`lib.rs:2111`), `split_sync_offsets` (`session_audio.rs`)                                                                                                                                      | One offset for the one camera                                                                                                                |
| Camera effect stage                  | `camera_effect_stage.rs`, armed per camera session (`apply_camera_background_to_shared`, `preview_camera.rs:186`)                                                                                                           | Lives inside the camera session, so it is per camera already; today it reads `state.preview_camera.active`                                   |
| Windows D3D11 media path             | `windows_d3d11_unmapped_scene_features` (`windows_d3d11_session.rs:663`)                                                                                                                                                    | Draws one camera; unmapped features fall back to the CPU bridge                                                                              |
| Scene editor                         | `apps/videorc/src/screens/scene/editor.rs:258` (`camera_id: Option<String>`), freeform canvas (`canvas.rs`)                                                                                                                 | One camera per scene in the editor                                                                                                           |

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

### The camera pool (M2a, M2b)

- `AppState.preview_camera` becomes `cameras: CameraPool`, a map from
  `SourceKey` to today's `PreviewCameraRuntime` (each with its own status,
  recovery, effect stage and `FrameStore`). A pool of one is today's app;
  M2a changes no behaviour (`preview_camera` has about 1,500 references in
  24 backend files: `preview_camera.rs`, `diagnostics.rs`, `live_layout.rs`,
  `recording.rs`, `compositor.rs`, `capture_recovery.rs`, `main.rs`,
  `camera_effect_stage.rs`, `windows_d3d11_session.rs` and more). M2b
  allows the second to fourth camera.
- **Windows opens.** The dshow inventory read at open
  (`preview_camera.rs:1239-1245`, two permits, refused when busy) becomes
  single-flight and shared, like `list_devices_shared` (`devices.rs:118`):
  four cameras opening at once wait on one inventory, none is refused.
- **Keep-open.** `live_layout.rs`'s 1 s unused-camera stop (:80, :2405-2469)
  and `capture_recovery.rs` treat a Ready camera as needed, so a standby
  camera is never torn down by a screen-only scene or an ISO reconcile.
- **Per-camera caches.** `metal_compositor.rs`'s `keyed_camera_identity`
  (:1622, :3376) becomes a map keyed by camera, so a cut or a scene with
  two keyed cameras never wipes another camera's key history.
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
  list of camera frames instead of one. On Windows, `WindowsLiveSources`
  (`windows_d3d11_session.rs:1228-1270`) reads the main camera from the
  pool, not `state.preview_camera`.
- **Backward compatibility:** `SourceSelection.camera_id` stays and means
  "the main camera"; a new `cameras: Vec<String>` (default empty) lists the
  others. Old saved scenes load as one camera.

### The hot cut (M3)

- A scene has a **main camera box** (the camera in single-camera presets;
  the large box in Picture in picture). `compositor.cameraCut { cameraId }`
  rebinds that box's `device_id` in the primary and the vertical snapshot
  on the same tick; layout, crop and Lens stay the box's. ISO snapshots are
  untouched (each camera has its own file).
- **Windows D3D11.** A single-camera take on Windows runs on the D3D11
  media path, which reads its camera through `WindowsLiveSources`
  (`windows_d3d11_session.rs:1228`, drawn at :3372 and :4134), not through
  `compositor.rs`. The cut rebinds `WindowsLiveSources`' camera on the same
  tick there too.
- **Hard cut** by default (a switcher's cut). A scene change still uses the
  scene transition (plan 269). A cut during a running transition applies
  to the transition's target.
- **Keys: unset by default.** ⌃⌥1-9 are already the macOS scene-slot
  defaults (⌃⌥⇧1-9 elsewhere), registered before `GPUI_ACTIONS`, and the
  shortcut gate refuses a duplicate
  (`crates/videorc-app-core/src/desktop/global_shortcuts.rs`, :14, :246-266,
  :307-316). So `camera-cut-1` to `camera-cut-4` join `GPUI_ACTIONS` unset,
  like Ring light and Point here (:54), and the creator sets them in
  Settings → Shortcuts. Out of the box, a cut is a click on the Cameras
  strip or ⌘K "Cut to <camera name>"; and a creator who saves one scene per
  camera already cuts with the scene-slot keys (a hot scene switch once
  every camera is open).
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
  (`/sys/class/video4linux/videoN/device` up to the `usbN` root, `speed`;
  Linux has separate root hubs for USB 2 and USB 3); macOS IORegistry
  `locationID` (its top byte names the xHCI controller) plus the device's
  speed, through new IOKit FFI (`IOServiceGetMatchingServices`,
  `IORegistryEntryCreateCFProperty`); Windows `DEVPKEY_Device_LocationPaths`
  and the parent chain through CfgMgr32 (`CM_Get_Parent`,
  `CM_Get_DevNode_PropertyW`), which needs the `windows` crate feature
  `Win32_Devices_DeviceAndDriverInstallation` added in
  `crates/videorc-backend/Cargo.toml:126`. PCIe capture cards and
  Continuity have no USB budget. Unknown topology is treated as one shared
  USB 2 controller (the cautious guess).
- **Budgets by controller and speed class.** One macOS xHCI controller
  serves both its USB 2 (480 Mbit/s) and USB 3 ports, so budgets are
  bucketed by `(controller, speed class)`: a USB 3 camera never eats a USB
  2 camera's budget on the same controller.
- **Plan before opening.** Each mode has an estimated rate (raw: width ×
  height × bytes per pixel × fps; MJPEG: from a measured table). Cameras in
  one bucket must fit its budget (USB 2 about 60 % of 480 Mbit/s for
  periodic transfers; USB 3 far more). M2a's probe records each camera's
  controller, speed and measured MJPEG rates per mode; M4 commits the table
  it calibrates from them. The planner prefers MJPEG on USB 2, and sizes
  each camera to the largest box it fills on any output (a PiP inset needs
  far less than 1080p), never above `camera_capture_box`'s cap. A camera
  with a crop angle (M11) is sized for the angle's crop, so a close-up
  keeps its headroom.
- **Catch what the plan missed.** Until W148 measures real cameras, every
  camera (on air or ready) opens with today's normal first try so
  calculated numbers alone never lower or close a working camera and hot
  cuts stay instant and full-size. A start that fails the way a full bus
  fails (Linux `VIDIOC_STREAMON` `ENOSPC`; a Windows dshow or Media
  Foundation start error; a macOS session that delivers nothing within its
  warm-up) is retried one tier down, then two, with the smallest useful
  compressed size (e.g. 640×360) guaranteed as the last try; any
  non-refusal failure continues with today's normal tries within the
  single start time limit. The existing step-down (`capture_health.rs:543`)
  covers a camera that slows later. On macOS, a main or on-air camera that
  gets no pictures on a full port is left alone with today's capture
  recovery; the warm-up step-down and pause apply only to ready off-air
  cameras on shared USB 1/2 ports. When the camera going on air is refused
  on a full port at its smallest size too (Linux and Windows say so; a Mac
  never does), cameras that are only ready give way to it one at a time,
  from the end of the ready list (`camera_room.rs`, W151). They come back
  when the port has room, or at once if the start came to nothing,
  ahead of the other ready cameras on that port. A camera
  on air, or one a file records, never gives way.
  A scene's second camera (Dual split, Picture in picture, 9:16) asks for room
  the same way when a scene shows it (W422), after the scene's main camera and
  only when the system says for certain that the port is full. That is Linux:
  FFmpeg on Windows gives the same error for a camera another app uses. If it
  asked in vain, it asks no more until no scene shows it.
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
- **A camera that is away keeps its box** (24 December 2026): unplugged,
  opening or failed, a ready camera's box is black, without words, in its own
  shape. Nothing under it shows, no other camera takes it, and it fills by
  itself when the picture is there. One off the ready list has no box.
- **Freeform (M6):** the scene editor's "Add camera" picks any Ready
  camera; each camera source has its own inspector (Lens, shape, effects).
  Plan 269's transitions already glide two cameras by id.
- **Windows until M10.** `windows_d3d11_unmapped_scene_features` is checked
  only at session start (`recording.rs:5858`), so a take that starts on the
  D3D11 path with one camera and switches to Dual split would draw camera
  1 in both boxes (`windows_d3d11_session.rs:4134`). Until M10, a Windows
  session takes the CPU bridge at start whenever it could show two cameras
  (more than one Ready camera, or a two-camera scene in the session), and
  a switch into a two-camera scene on a D3D11 session is refused with
  "Two-camera scenes need a restart of this recording on Windows" rather
  than drawn wrong.

### Per-camera ISO files (M7, M12)

- `CompositorSourceIsoFrameStores.camera` becomes a list, one store,
  raster and encoder leg per camera on an output (or on standby, D2), each
  named in the Library by the camera's name ("Combined", "Screen", "Face
  cam", "Overhead"). Plan 200's shed rule keeps Combined first: under load
  the camera files shed from the last camera to the first, then the Screen
  file. The batch store (`compositor_source_iso_batch.rs:16-22`,
  `MEMBERS = 3`) grows to the Screen plus up to four cameras, and sheds one
  member at a time instead of every separate member at once (:88-100).
- **Camera-only takes.** `validate_source_eligibility`
  (`source_iso.rs:244-265`) needs a camera and a screen today. M7 accepts a
  take with two or more cameras and no screen (Dual split, Picture in
  picture); one camera and no screen keeps today's refusal (Combined is
  already that camera).
- **Microphone per file.** `SourceAudioTaps` (`source_iso.rs:741-775`)
  holds one microphone tap and one FIFO; FFmpeg muxers cannot share a
  FIFO. M7 adds one microphone tap per camera leg in `source_audio_tap.rs`
  and `session_audio.rs`, each fed the same frames, so every camera file
  carries the microphone like today's Camera file.
- **Storage keeps `recording_role = 'camera'`.** Crash recovery,
  unfinished-take cleanup and stream reports match the query
  `recording_role IN ('screen', 'camera')` (`storage.rs:2374`, `:2989`,
  `:3048-3054`, `:3157`, `:3325`, `:3342`, `:3350`, `stream_report.rs:690`).
  Every camera file keeps the role `camera`; a new `source_label` column
  (with the camera's index and name) tells them apart, so those queries
  stay correct untouched. A migration adds the column; old rows read as
  camera 1.
- **Encoder sessions.** Combined, two stream legs, a Screen file and four
  camera files is eight encodes. Apple silicon's VideoToolbox carries
  that; consumer NVIDIA drivers cap concurrent NVENC sessions (5 on drivers
  531-550, 8 from 551.76, 3 on a GTX 1630). M7 opens the real ISO encoders
  once at arm time, before Record; one that fails with a session limit is
  closed and its camera file refused with a named reason. No separate
  dry-run open: it would add start latency and driver teardown risk.
- **Linux (D6, M12, last):** Linux has no ISO at all today. M12 takes
  architecture **(a)**: one FFmpeg encoder per ISO leg fed CFR-paced raw
  YUV420p, reusing `select_linux_h264_encoder` and the VAAPI render-node
  quarantine, with no new encoder FFI. The other architecture, (b), is an
  in-process libva or openh264 encoder writing MPEG-TS (new FFI or dlopen
  bindings, SPS VUI rewriting, rate control, glibc and licence checks). It
  is not in this plan; if (a) fails its budget, (b) becomes its own plan.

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
- **One pick for both paths.** The delayed pick lives in the shared camera
  read (the pool's frame source), so `compositor.rs` and the Windows D3D11
  session (`windows_d3d11_session.rs:3372`, which reads cameras on its
  own) get the same frame for the same tick.
- **macOS zero-copy.** Holding pixel buffers from AVFoundation's pool
  starves the capture (it drops late frames). The history holds at most
  the buffers the pool can spare; M8 proves no extra drops, or copies into
  our own IOSurface pool for the delayed camera only.
- **Sync check.** Settings → Cameras → Sync check: clap three times where
  every camera sees it.
  - **Sound.** The caption tap is not used: it gets no frames while idle
    and sits behind the playout delay (`session_audio.rs:41-46`) and
    `microphone_delay_frames`. The check opens a short-lived native audio
    source (`audio::start_native_audio_source`, `audio.rs:770`, as
    `sample_native_audio_meter` does at :880) and stamps each onset on the
    same monotonic `Instant` clock as a camera frame's `captured_at`
    (`frame_store.rs:446`).
  - **Picture.** Each camera's luma comes from plan 278 F1 camera side
    (`camera_frames.rs`), which reads macOS zero-copy pixel buffers (empty
    `bytes` under zero-copy, `preview_camera.rs:9295-9313`). The contact is
    the frame where the hands' motion stops (peak deceleration), not the
    first frame-difference spike, which fires as the hands close.
  - **Accuracy.** One frame at 30 fps quantizes to ±16.7 ms, so the three
    claps are averaged. Each camera keeps a manual trim (±250 ms).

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
- Plan 278 F1 camera side (the frame reader) and `camera_face` (F2 on
  macOS, F4 on Windows and Linux) are keyed by camera: one reader and one
  detector per running camera, as 278 already says ("one face detector
  per running camera"). F1 camera side's "a second camera" out-of-scope
  note is lifted by M9.

### Plans 277 and 278

- **Plan 277 (B-cam) is paused by D5** (this PR adds that to 277's
  status). B-cam's goal, a second angle to cut to, is what real cameras
  give. Decided (D5): 279 **folds in B1** as a **crop angle** (M11): a
  second camera source bound to the same device with its own Lens framing,
  cut the same way as a real camera (the Cameras strip, ⌘K, and the
  camera-cut keys once the creator sets them). That
  replaces B1's special `apply_camera_angle` step with the general cut, so
  there is one cut path. B2 (face follow), B3 (sharp capture) and B4 (auto
  cuts) stay in 277, paused, and when they resume they target 279's cut:
  face follow frames a crop angle; the auto director picks between any
  open angles, real or crop. 277 B6 and B7 (side view research) are
  unchanged.
- **Plan 278** is not needed by M1-M7. M8's Sync check needs 278 F1
  camera side to read zero-copy frames (the alignment itself does not, so
  M8's delays can ship with a manual trim first if F1 is late). M9 needs
  F1 camera side for its per-camera reader and F2/F4 for `camera_face`; if
  278 has not landed, M9 ships the effect cap alone.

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
  how macOS apps run several cameras. Apple does not document a count;
  M2a's probe measures four at once on the owner's Mac.
- **Continuity stalls**: the phone locks, takes a call, is moved or walks
  out of range. The camera stops delivering without an error. Its box
  holds the last frame, then after 2 s shows a designed still ("Camera
  paused"); a cut to it is refused with the reason; it rejoins when frames
  return. A Continuity camera is never the only camera the pool would drop
  to.
- **Desk View** is a second device from the same phone and a natural
  overhead for Picture in picture; whether macOS runs it beside the phone's
  main camera in another app's sessions is measured in M2a.

## Platforms

|                            | macOS                                                | Windows                                                                                                      | Linux (X11 and Wayland)                     |
| -------------------------- | ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ | ------------------------------------------- |
| M1 twin cameras            | Already unique (`uniqueID`)                          | Twin ids from the PnP device instance path, shared by MF discovery, dshow open, low light and Studio Effects | `by-path` for sysfs-detected twins          |
| M2a/M2b pool, M3 hot cut   | Yes                                                  | Yes (one FFmpeg dshow child per camera; single-flight inventory; the cut rebinds `WindowsLiveSources`)       | Yes (the switch turned on for open cameras) |
| M4 USB topology            | IORegistry `locationID` + speed                      | CfgMgr32 location paths (new crate feature)                                                                  | sysfs                                       |
| M5/M6 layouts and freeform | Yes                                                  | Yes, on the CPU bridge chosen at start until M10                                                             | Yes (GL and CPU paths)                      |
| M7 per-camera ISO          | Yes                                                  | Yes (CPU bridge; NVENC limit met at arm)                                                                     | M12 (FFmpeg per leg)                        |
| M8 one clock               | Yes (zero-copy history capped; 278 F1 for the check) | Yes (same pick in the D3D11 session)                                                                         | Yes                                         |
| M9 effects per camera      | Two at once                                          | One at once                                                                                                  | One at once                                 |
| M10 D3D11 draws N cameras  | n/a                                                  | Yes                                                                                                          | n/a                                         |
| Continuity and Desk View   | Yes                                                  | n/a                                                                                                          | n/a                                         |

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

## Performance budget (targets, set from M2a's probe)

- A standby camera costs capture and decode only: no upload, no draw.
  Target on the owner's Mac: under 3 % of one core per standby 1080p30
  camera; on Windows (an FFmpeg MJPEG decode per camera) under 10 %.
- Four cameras open, two on air, recording 1080p60 and streaming: the
  compositor tick p95 within plan 261's budgets in `pnpm perf:gpui`.
- Each camera on air adds one texture upload (zero-copy on macOS).

## Risks and unknowns

- **The pool refactor (M2a)** touches the most-used camera code in the
  backend (`preview_camera.rs` is 14.7k lines, with recovery, warm-up and
  zombie rules tuned on field incidents; about 1,500 `preview_camera`
  references in 24 files). Mitigation: M2a is a pool of one with no
  behaviour change, every existing camera test and smoke green; M2b adds
  the second camera, behind a debug flag until M3.
- **USB bandwidth (M4)** varies by controller, hub, cable and camera
  firmware; estimates will be wrong for some cameras. Mitigation: the
  failure catch and step-down behind the planner; the planner is cautious
  for unknown topology; the probe's table is committed and grows with
  field reports.
- **AVFoundation limits**: the number of concurrent sessions and their
  behaviour under memory pressure are undocumented. M2a's probe measures;
  the cap of four may drop on older Macs (said in Settings).
- **Continuity stalls** are silent; handled by the stall still and the
  refused cut. Desk View beside the main Continuity camera is unverified.
- **Windows twins**: the PnP device instance path is stable per USB port,
  not per camera; moving a twin to another port makes it a new camera. M1
  keeps today's friendly-name id when only one camera has that name, so
  single-camera users, low light and Studio Effects see no change.
- **Linux twins**: udev keeps one `by-id` link for serial-less twins, so
  the detection is by sysfs, not by link; `by-path` ids change with the
  port the same way.
- **Shortcuts**: the camera-cut keys ship unset (⌃⌥1-9 are the macOS scene
  slots); a creator who wants keys sets them once.
- **GPU and CPU cost**: four FFmpeg decodes on Windows; four uploads on
  Linux GL. Standby cameras skip the upload; the budget gates each slice.
- **Segmentation budget**: two mattes at 30 fps on macOS is about 1.5
  Vision pipelines' worth; the cap (D4) holds it. Windows and Linux are
  CPU mattes until 258 S10/S11.
- **A/V sync (M8)**: camera latency is not in the timestamps (sensor to
  USB happens before the host stamps the frame), so only the sync check
  measures it; a camera whose latency changes (Continuity on Wi-Fi) drifts.
  M8 shows the measured delay and when it was measured. A clap at 30 fps
  is ±16.7 ms, so the check averages three.
- **Encoder sessions (M7)**: NVENC caps; met when the real encoders open at
  arm time, never mid-take.
- **ISO storage (M7)**: a per-camera role string would hide camera files
  from crash recovery and reports; keeping the role `camera` with a label
  column avoids it, and a test runs recovery over a two-camera take.
- **Linux ISO (M12)** feeds raw YUV420p to one FFmpeg encoder per leg:
  about 93 MB/s of FIFO traffic per 1080p30 leg, so four cameras and a
  screen is heavy; M12 gates it with `pnpm perf:gpui` on the named Linux
  box (`docs/linux-port-plan.md`) and sizes each camera leg to the camera.
  VAAPI quirks and render-node quarantine apply to every leg.
- **Windows D3D11 media path (M10)** draws one camera; until M10 a session
  that could show two cameras takes the CPU bridge at start, which costs
  more, and a mid-session switch into a two-camera scene on a D3D11
  session is refused.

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

| #   | Question (tag)                               | Owner's answer                              | What it means for the slices                                                                                                                                                         |
| --- | -------------------------------------------- | ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| D1  | Free or Premium (Q414)                       | **Free**                                    | No entitlement gate in any slice; every camera count, layout, cut and camera file is free (local, no cloud cost, as 277 D9)                                                          |
| D2  | Cameras not on air (Q415)                    | **Keep running**                            | Ready cameras capture at full rate but are not uploaded or drawn (M2b); a cut never opens a camera (rule 2, M3); standby cameras record their files (M7) and keep a fresh matte (M9) |
| D3  | Keeping cameras in sync (Q416)               | **Align to the slowest**, with a clap check | M8 holds faster cameras back to the slowest (cap 250 ms), the microphone offset matches, the clap check sets the delays and each camera keeps a manual trim                          |
| D4  | Background effects on several cameras (Q417) | **Two on Mac, one elsewhere**               | M9's cap until plan 258 S10/S11 move Windows and Linux mattes to the GPU; the cap counts open cameras, not on-air ones                                                               |
| D5  | Plan 277 B-cam (Q418)                        | **Fold B1 in**, the rest stays paused       | M11 builds B1 as crop angles on 279's cut and marks 277 B1 done; 277 B2-B4 resume later on that cut; B6 and B7 unchanged                                                             |
| D6  | Linux camera files (Q419)                    | **Build it in this plan, last**             | M12 is the last build slice: it starts after M1-M11 are merged and M13's first pass is green, and M13 re-runs on Linux when it lands                                                 |

## Slices

Battle order (size; risky ones marked). Slice ids keep their numbers from
the first draft (M2 is split into M2a and M2b); M13's first pass runs
before M12 so Linux ISO is last (D6).

1. M1 Twin cameras get their own names, every platform (none). **S**,
   about 5 days. The smallest slice; ships on its own.
2. M2a The camera pool, a pool of one: probe, `CameraPool`, the SRT Camera
   in the pool, no behaviour change (M1). **M**, **risky**.
3. M2b Several cameras open, one on air: fixture cameras, the compositor
   map, standby, keep-open, Ready cameras (M2a). **M**, **risky**.
4. M3 Hot cut between open cameras, while recording or live (M2b).
   **S-M**.
5. M4 USB bandwidth: read the topology, plan modes, degrade (M2b). **M**,
   **risky**.
6. M5 Dual split and Picture in picture (M3; M4 recommended). **M**.
7. M6 Freeform cameras in the scene editor (M5). **M**.
8. M7 Per-camera ISO files, macOS and Windows (M2b; M5 to see it). **M**,
   **risky**.
9. M8 One clock: cameras in sync with the microphone (M3; plan 278 F1
   camera side for the Sync check). **M**, **risky**.
10. M9 Effects and vision per camera (M2b; plan 278 F1 camera side, F2 and
    F4 for the readers). **S-M**.
11. M10 Windows D3D11 media path draws every camera (M5). **M**, **risky**.
12. M11 Crop angles, plan 277 B1 folded in (M3). **S**.
13. M13 One build and one smoke per platform on main (M1-M11 merged).
14. M12 Linux ISO files, last (M7, M13's first pass). **L**, **risky**.
    M13's Linux steps re-run when it lands.

## Slice M1 — Twin cameras get their own names

**Goal:** two identical cameras can be told apart and either can be
picked, on every platform, even with one open at a time.
**Depends on:** none. About 5 days.
**Touches:**

- **Windows discovery** (`camera_capture.rs:681-750`,
  `list_media_foundation_cameras`): Media Foundation gives each camera a
  symbolic link (`MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK`,
  :719-734), not a dshow moniker. When two cameras share a friendly name,
  each gets an id from its **PnP device instance path**, which both the MF
  symbolic link and the dshow `@device_pnp_…` moniker contain
  (`camera:windows-dshow:<hex name>~<short hash of the instance path>`). A
  camera with a unique name keeps today's hex-of-name id, so saved scenes
  keep working.
- **Windows open** (`audio_capture_adapter.rs` `resolve_dshow_kind`,
  :1297-1338; `preview_camera.rs:1221-1270`): a twin id resolves to the
  dshow moniker whose instance path matches, never by name.
- **Windows id users**: `camera_low_light.rs:550, 570, 685-725`
  (`MatchingCameras::open`) and `camera_system_effect.rs:560-563` decode
  `parse_windows_dshow_camera_id` and match the MF friendly name; both
  learn the twin form and match by the symbolic link's instance path, so
  low light and Studio Effects keep working on twins.
- **Linux** (`linux_v4l2_camera.rs:93-156`): udev keeps one
  `/dev/v4l/by-id` link for serial-less twins (pointing at the last node),
  and the other falls back to an unstable `/dev/videoN` (:97). Twins are
  found in sysfs instead: nodes with the same USB `(idVendor, idProduct)`
  or V4L2 card name where any of them lacks a `by-id` link or a USB
  `serial`. All of those use `/dev/v4l/by-path` ids.
- **macOS**: a test that two devices with the same name keep their
  `uniqueID` ids.
- `devices.rs` label rule ("USB Camera (2)" plus the USB port); app-core
  picker words.

**Done when:** unit tests:

- Windows: an MF list and a dshow inventory with two "USB Camera"s give
  two distinct ids, each resolving to its own moniker by instance path;
  one "USB Camera" keeps its old id; an old hex id resolves while
  unambiguous and gives the named "plug it back into the port it used"
  reason when it is not; low light and system-effect matching find each
  twin by its id.
- Linux: a fake sysfs with two serial-less twins (one with a by-id link,
  one without) gives both by-path ids; a single camera keeps by-id; twins
  with distinct serials keep by-id.
- fmt, clippy (debug and release), Windows and Linux CI green.
  **Prove it:** on a Windows box with two identical USB webcams (or one
  webcam plus a fixture inventory if none exist, said in the PR), pick each
  in turn and see its own picture; on Warchief the same with two V4L2
  cameras or a named reason. Real devices only with the launch-env flag.
  **Out of scope:** opening both at once (M2b).

## Slice M2a — The camera pool, a pool of one

**Goal:** the backend holds its camera in a pool, with no behaviour
change, and the probe has measured what several cameras cost.
**Depends on:** M1.
**Steps:**

1. `pnpm probe:multi-camera` (new, `scripts/probe-multi-camera.mjs`):
   opens one to four cameras through the debug backend (fixture cameras by
   default; real ones with the launch-env flag) and records per camera:
   time to first frame, delivered fps, CPU, failures, the USB controller
   and speed class, and the measured MJPEG rate per mode (for M4's table);
   on macOS also whether Desk View runs beside its phone's main camera.
   Run on the owner's Mac, a Windows box and Warchief; results in
   `docs/acceptance/`.
2. `CameraPool` in place of `AppState.preview_camera`; every call site
   (about 1,500 references in 24 backend files, `diagnostics.rs`,
   `live_layout.rs`, `recording.rs`, `compositor.rs`,
   `capture_recovery.rs`, `main.rs`, `camera_effect_stage.rs` and
   `windows_d3d11_session.rs:1231, 1269` among them) takes a `SourceKey`;
   today's one camera passes the main camera's key.
3. The SRT Camera moves into the pool (it leaves the single slot,
   `compositor.rs:1795-1800`), still one camera at a time in M2a.
4. The Windows dshow inventory read at open becomes single-flight and
   shared (`preview_camera.rs:1239-1245`, like `list_devices_shared`,
   `devices.rs:118`), so a later concurrent open waits instead of being
   refused "still closing".

**Done when:** every existing camera test, `pnpm smoke:recording-studio`,
`pnpm smoke:camera-background -- --effect all` and `pnpm smoke:srt-camera`
pass unchanged with a pool of one; a test opens four cameras' inventory
reads at once on Windows and none is refused; fmt, clippy (debug and
release), Windows and Linux CI green.
**Prove it:** the probe's results on three platforms are committed; the
recording studio smoke on the Mac and Warchief and the Windows camera
smokes on a Windows box are green with the pool.
**Out of scope:** a second open camera (M2b).

## Slice M2b — Several cameras open, one on air

**Goal:** the backend holds up to four local cameras and the SRT Camera
open at once; scenes still show one.
**Depends on:** M2a.
**Steps:**

1. Fixture cameras: `VIDEORC_FIXTURE_CAMERAS=1..4`, each its own colour
   and index code plus a frame counter (`camera_fixture.rs`), refused in
   packaged builds like the one fixture camera.
2. The compositor's live sources and render inputs hold a list of camera
   frames; each `Camera` scene source binds by `device_id`; standby
   cameras are not uploaded (D2). `metal_compositor.rs`'s
   `keyed_camera_identity` (:1622, :3376) becomes per camera.
3. **Keep-open:** `live_layout.rs`'s 1 s unused-camera stop (:80) and
   `reconcile_source_iso_capture_demand` (:2405-2469), and
   `capture_recovery.rs`, count a Ready camera as needed.
4. `SourceSelection.cameras`, `cameras.status` (per camera: state, mode,
   fps, reason), Settings → Cameras → Ready cameras (kit components only).
5. Rule 1 in code: a camera's failure, restart or step-down is contained
   in its pool entry.

**Done when:** new tests: two fixture cameras open, killing one leaves the
other's frame cadence unchanged (rule 1); a standby camera's frames are
never uploaded (a counter); a Ready camera survives a screen-only scene
and an ISO reconcile; a chroma key on camera 1 keeps its history while
camera 2 is drawn; the SRT Camera opens beside a local camera; old saved
scenes load; fmt, clippy, Windows and Linux CI green.
**Prove it:** new `pnpm smoke:multi-camera -- --pool`: debug app,
isolated profile, four fixture cameras ready, one on air, recording 20 s
with a switch to a screen-only scene and back: the recording shows only
camera 1's colour, no Ready camera restarted, every camera's status
reports its fps within 10 %, and `pnpm perf:gpui` shows the standby cost
within the budget. Run on the Mac, Warchief and a Windows box.
**Out of scope:** cuts, layouts with two cameras.

## Slice M3 — Hot cut

**Goal:** one click (or a key the creator sets) cuts the main camera box
between open cameras on every output in the same frame, on every
platform.
**Depends on:** M2b.
**Touches:** `compositor.rs` (`cameraCut` rebinding on both snapshots,
the cut during a transition), `windows_d3d11_session.rs` (the same cut
rebinds `WindowsLiveSources`' camera, :1228-1270, drawn at :3372 and
:4134), `main.rs` (`compositor.cameraCut`), `videorc-protocol`,
`recording.rs` (turn the Linux camera switch on for open cameras, :8389),
app-core (`Studio::cut_to_camera`; `camera-cut-1` to `camera-cut-4` in
`GPUI_ACTIONS`, **unset by default**, in
`crates/videorc-app-core/src/desktop/global_shortcuts.rs`), GPUI (a
Cameras strip under the Preview: one chip per Ready camera, with its key
when set, pressed while on air; ⌘K entries; the refusal lines),
`CONTEXT.md` (glossary: Ready camera, main camera box, cut),
`docs/ui-copy.md`.
**Done when:** compositor tests: a cut changes the primary and vertical
snapshots on the same tick and no ISO snapshot; a cut to a camera that is
not running is refused with its reason; a cut during a transition lands
on the target; a cut to a camera with an effect shows its processed frame
or cover, never raw (rule 4). A Windows CI test: a cut on a D3D11 media
session changes the camera `WindowsLiveSources` hands the scene plan. The
shortcut tests: the camera-cut actions are listed, unset by default, and
registering the defaults on macOS and elsewhere leaves no duplicate
refused by the gate (scene slots keep ⌃⌥1-9 and ⌃⌥⇧1-9). App-core
view-model tests for the strip's words.
**Prove it:** `pnpm smoke:multi-camera -- --cut`: two fixture cameras,
record and stream to a local RTMP sink for 10 s, cut at 3 s, 5 s and 7 s;
ffmpeg reads the fixture colour per frame and requires each change within
one frame of its cut on the recording and the sink, both legs on the same
frame. On Warchief the same run proves the Linux cut; on a Windows box it
runs once on the D3D11 media path (one camera scene) and once on the CPU
bridge. Then the owner cuts from the strip, and by a key they set, with
two real cameras, by eye.
**Out of scope:** two cameras in one scene (M5).

## Slice M4 — USB bandwidth

**Goal:** a camera the bus cannot carry is planned or stepped down before
it fails, says why, and never disturbs a camera on air.
**Depends on:** M2b (and M2a's probe results for the rate table).
**Touches:** `camera_topology.rs` (new; Linux sysfs, macOS IORegistry
through new IOKit FFI, Windows CfgMgr32 readers behind one pure planner),
`crates/videorc-backend/Cargo.toml:126` (the `windows` feature
`Win32_Devices_DeviceAndDriverInstallation`), the committed MJPEG rate
table calibrated from M2a's probe, `camera_capture.rs` (mode choice from
the planner, the box size and any crop angle's crop), the start-failure
classifier per platform, `cameras.status` (controller, speed, planned
mode, the reason line), Settings → Cameras.
**Done when:** planner unit tests: two 1080p30 MJPEG cameras on one USB 2
controller fit, a third is planned at 720p; raw YUYV is never planned on
a shared USB 2 controller above 480p; on one macOS controller a USB 3
camera and two USB 2 cameras are budgeted in separate speed buckets;
unknown topology plans as one USB 2 controller; a PiP inset camera is
sized to its box, but a camera with a crop angle keeps the size its crop
needs; failure classifier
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
values), the Studio layout picker and the camera inspector. Windows:
`windows_d3d11_unmapped_scene_features` ("multi-camera" until M10) and
the session start in `recording.rs:5858`, which picks the CPU bridge
whenever the session could show two cameras (more than one Ready camera,
or a two-camera scene in the session); `live_layout.rs` refuses a switch
into a two-camera scene on a D3D11 media session with a named reason.
**Done when:** scene tests: both presets build two bound camera sources
with the second camera's own options; an old layout loads unchanged; a
cut in PiP swaps only the main box; a Windows session with two Ready
cameras starts on the CPU bridge with the named reason; a Windows D3D11
session (one Ready camera) refuses a switch to Dual split with its reason
and never draws camera 1 in both boxes; render tests on Metal, CPU, Linux
GL and D3D11's fallback draw both colours in their boxes.
**Prove it:** `pnpm smoke:multi-camera -- --layouts`: each preset
recorded and streamed, ffmpeg reads each fixture colour inside its box;
on a Windows box, the refused mid-session switch is checked too; the
owner looks at PiP with a face and an overhead camera.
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
**Depends on:** M2b; M5 to see two cameras.
**Touches:** `CompositorSourceIsoFrameStores` (a camera list);
`source_iso.rs` (camera legs per camera, names, the plan 200 shed order;
`validate_source_eligibility`, :244-265, accepts two or more cameras with
no screen; `SourceAudioTaps`, :741-775, one microphone tap per camera
leg); `source_audio_tap.rs` and `session_audio.rs` (the extra taps, fed
the same frames); `compositor_source_iso_batch.rs` (members grow from 3
to the Screen plus up to four cameras, :16-22; shedding one member at a
time, :88-100); `storage.rs` (a `source_label` column and its migration;
the `recording_role IN ('screen', 'camera')` queries at :2374, 2989,
3048-3054, 3157, 3325, 3342, 3350 stay as they are, since every camera
file keeps the role `camera`); `stream_report.rs:690` (unchanged, a test
pins it); the ISO encoders opened for real at arm time, with a session
limit failure refusing that camera file; the Library rows and export;
`pnpm smoke:separate-source-fixture` (two cameras).
**Done when:** fixture tests: two cameras give two Camera files, each its
own camera's colour only, each the camera's own size (plan 200 D2), each
with the microphone and no captions, banners or marks; a take with two
cameras and no screen arms, one camera and no screen keeps today's
refusal; the shed order is last camera first, one at a time; a fake
encoder that fails its third open refuses that camera file before Record
with the named reason and the others record; crash recovery and the
unfinished-take cleanup find every camera file of a two-camera take, and
the stream report leaves them out; the Library lists each by camera name.
**Prove it:** `pnpm smoke:separate-source-fixture` and
`pnpm smoke:multi-camera -- --iso` on the Mac and a Windows box: every
file passes the analyzer; on the Mac a real two-camera take through the
packaged app with `pnpm smoke:separate-source-take`.
**Out of scope:** Linux (M12); the D3D11 media path (#1631).

## Slice M8 — One clock

**Goal:** a cut between cameras with different delays keeps the lips on
the voice.
**Depends on:** M3; plan 278 F1 camera side for the Sync check (the
delays and a manual trim can ship first if F1 is late).
**Touches:** `camera_sync.rs` (new, pure: delays from latencies, the
history pick, the clap contact finder); the delayed pick in the pool's
shared camera read, so `compositor.rs` and `windows_d3d11_session.rs`
(:3372) get the same frame; the microphone offset (`split_sync_offsets`);
the Sync check (a short-lived `audio::start_native_audio_source`,
`audio.rs:770`, as `sample_native_audio_meter` at :880, its onsets
stamped on the same `Instant` clock as `captured_at`, `frame_store.rs:446`;
luma per camera from 278 F1 camera side; contact by peak deceleration;
three claps averaged); fixture cameras with a set latency and a flash;
Settings → Cameras → Sync check.
**Done when:** unit tests: delays from latencies, the 250 ms cap, the
pick never shows a frame newer than `tick − delay` on both the compositor
and the D3D11 session's read; macOS: the history never holds more buffers
than the pool spares (a fake pool), or the copy path takes over; the
check runs with no session (idle) and its audio onsets carry no playout
delay; the contact finder picks the contact frame, not the first motion,
on a recorded clap clip; three synthetic claps give each camera's delay
within one frame; `pnpm test:scripts` A/V analyzer green.
**Prove it:** `pnpm smoke:multi-camera -- --sync`: two fixture cameras at
40 ms and 160 ms latency flash with the synthetic microphone's click; the
recording's analyzer puts each camera's flash within one frame of the
click on both sides of a cut. Then the owner's clap check with a webcam
and a Continuity camera.
**Out of scope:** drift correction while live (a re-check is manual).

## Slice M9 — Effects and vision per camera

**Goal:** background effects and plan 278's readers work per camera,
within budget.
**Depends on:** M2b; plan 278 F1 camera side for the reader and F2 (macOS)
and F4 (Windows, Linux) for `camera_face` (the cap ships without them).
**Touches:** effect arming per pool entry, the cap and its disabled tile
line, 278 F1 camera side's `CameraFrameReader` and F2/F4's `camera_face`
keyed by camera.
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
**Decided (2026-12-24):** a session that starts in a scene without a screen
(Camera only, Dual split, Picture in picture) stays on the CPU path. The
D3D11 session starts from a display capture, and Videorc never captures a
screen nobody shows. A session that starts with a screen stays on the D3D11
path when it switches to those layouts.
**Done when:** Windows CI tests draw two and four cameras through the
D3D11 plan; per `AGENTS.md`, process tests 25 times and the full Windows
suite three times.
**Prove it:** `pnpm smoke:multi-camera -- --layouts` on a Windows box
reports the D3D11 media path; there it starts in Screen + Camera, not in
Dual split, and then goes through the same layouts. `pnpm perf:gpui`
better than M5's CPU bridge numbers. Both need a PC whose graphics card
runs the D3D11 path.
**Out of scope:** ISO on the D3D11 path (#1631).

## Slice M11 — Crop angles (plan 277 B1)

**Goal:** a second "camera" that is a closer framing of a real one, cut
the same way as a real camera.
**Depends on:** M3 (D5 decided: this slice replaces plan 277 B1).
**Touches:** a camera source kind flag `cropOf` bound to the same pool
entry with its own Lens; the Ready cameras list ("Face cam, close");
M4's planner (the device is sized for the crop); `plans/277-b-cam.md`
status (B1 done by 279 M11 once it merges). No `apply_camera_angle` step
and no `b-cam-toggle` key: a crop angle is a chip on the Cameras strip,
a ⌘K entry and a `camera-cut-N` action like any Ready camera, with no key
unless the creator sets one (M3).
**Done when:** tests: a crop angle never opens a second capture; it only
narrows its device's frame (277 B1's visible-area rule); the Camera file
of that device stays wide; it takes a camera-cut slot and is cut through
the same `compositor.cameraCut` path.
**Prove it:** `pnpm smoke:multi-camera -- --cut` with one fixture camera
and one crop angle; the owner cuts between them from the strip.
**Out of scope:** face follow and auto cuts (277 B2, B4, paused).

## Slice M12 — Linux ISO files (last)

**Goal:** separate source recordings on Linux: the Screen file and every
camera file.
**Depends on:** M7 and M13's first pass (D6 decided: built in this plan,
last, so its risk never holds up M1-M11).
**Architecture: (a), FFmpeg per ISO leg.** Each file (the Screen and every
camera) has its own FFmpeg that encodes raw YUV420p with the encoder
Combined's render-node policy chose (`h264_vaapi`, or `libopenh264` with its
reason). No new encoder FFI. The in-process alternative (b) (libva or openh264
bindings writing MPEG-TS, SPS VUI rewriting, rate control, glibc and licence
checks) is a plan of its own and is not part of this slice.
**The rule above all: a separate file never shortens, slows or stops the main
recording.** So on Linux the files only follow it (`source_iso_linux.rs`):

- Combined takes the path it takes with the setting off: no start barrier, no
  shared batches, wall-clock stamps, its own Stop.
- A file starts at Combined's epoch and shows, tick for tick, the pictures
  Combined shows. Its time is its frame count, so no tick is ever skipped.
  Pictures it owes wait in a queue of at most 128 MB; past that the last one
  repeats.
- Encoders open one after the other, Combined's first, then the Screen's, then
  the cameras' in their order. Record waits for none of them.
- An encoder that can't open is known by FFmpeg's own line for it, never by a
  driver's words: that file is left out, with the encoder-limit notice.
- A file more than 1 s behind ends alone when it falls back further than it
  began, or has gained nothing in 3 s. One that opened late and catches up is
  left alone.
- When a fifth of Combined's pictures are not new two seconds in a row, files
  end one at a time, the last camera first (plan 200 D1). A computer that misses
  that many with the setting off too therefore loses all its files. The files'
  FFmpegs run at a lower CPU priority, so Combined is served first.
- After Stop a file has 2 s to finish, then keeps what it has. One that ends
  before its first picture is not kept; when that is because the computer
  couldn't keep up, its notice says 0:00.
- 128 MB hold about 1.4 s of 1080p30 but only 0.3 s of 4K30, so a 4K file may
  open on a still. A picture from just before Hide screen can stand there until
  the queue has room, then the hidden still follows at once; nothing captured
  while hidden gets in.
- No trouble of a separate file fails the take, also not at the start: a file
  that can't start is left out, with a notice.

**Touches:** the Linux arm of `source_iso.rs` (per-leg encoder args from
`select_linux_h264_encoder`), the new `source_iso_linux.rs`,
`SEPARATE_SOURCE_RECORDINGS_SUPPORTED` on Linux, the per-leg microphone
taps from M7, `smoke:separate-source-fixture` on Linux.
**Done when:** the fixture smoke passes on the Linux CI job (openh264);
the analyzer passes each file; a VAAPI leg on a quarantined node falls
back to openh264 with its reason; four camera legs and a screen leg at
their own sizes stay within `pnpm perf:gpui`'s budget on the named box, or
the plan 200 shed order sheds them with its one toast.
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

## Review changes

Neon's cross-model review of `e3d7d85a2` (PR #3287 comment, NEEDS
CHANGES). Each finding was re-checked on `d19eb914e` and applied; slice
numbers kept.

| #   | Finding                                                                                                                            | Change                                                                                                                                                                           |
| --- | ---------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | ⌃⌥1-4 are the macOS scene-slot defaults, registered first; the gate refuses duplicates                                             | Camera-cut actions ship unset (like Ring light and Point here); cuts by the Cameras strip, ⌘K, or a key the creator sets; M11 says the same                                      |
| 2   | Windows discovery is Media Foundation, not `resolve_dshow_kind`; moniker ids would break low light and Studio Effects              | M1 ids twins by the PnP device instance path shared by the MF symbolic link and the dshow moniker; touches `camera_capture.rs`, `camera_low_light.rs`, `camera_system_effect.rs` |
| 3   | A by-id link points at one node, so "two cameras share a link" never fires                                                         | M1 finds Linux twins in sysfs (`idVendor`/`idProduct`, card name, missing link or serial) and gives them all by-path ids                                                         |
| 4   | Windows inventory `Semaphore(2)`; 1 s unused-camera stop; per-camera Metal key cache; D3D11 reads its own camera; start-only check | M2a single-flight inventory; M2b keep-open and per-camera `keyed_camera_identity`; M3 rebinds `WindowsLiveSources`; M5 picks the CPU bridge at start and refuses the switch      |
| 5   | M4: missing Windows crate feature and IOKit FFI; macOS HS/SS share a controller; probe lacked USB data; crop headroom              | Feature and FFI named; budgets by `(controller, speed class)`; M2a's probe records controller, speed and MJPEG rates; crop angles keep their size                                |
| 6   | M7: ISO needs a screen; one microphone FIFO; SQL keyed on `'camera'`; fixed batch arrays; dry-run NVENC probe                      | Camera-only takes with two or more cameras; a tap per leg; role stays `camera` plus a `source_label` column; batch members grow and shed one at a time; real opens at arm        |
| 7   | M8: caption tap idle and delayed; zero-copy needs 278 F1; D3D11 reads cameras itself; clap quantization                            | Short-lived native audio source on the frames' clock; M8 depends on 278 F1 camera side; one shared delayed pick; three claps, contact by peak deceleration                       |
| 8   | M12 architecture not chosen                                                                                                        | Architecture (a): FFmpeg per ISO leg on raw YUV420p; (b) in-process encoding is a separate plan                                                                                  |
| 9   | 277 not marked paused; 278 slice names                                                                                             | 277's status line added in this PR (D5); M8 and M9 cite 278 F1 camera side, F2 and F4                                                                                            |
| 10  | Sizes: M1 about a week; M2 is L                                                                                                    | M1 about 5 days; M2 split into M2a (pool of one, probe, SRT in the pool, inventory) and M2b (several open, standby, keep-open, Ready cameras)                                    |

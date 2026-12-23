# Plan 283: Blind spots

> **Executor instructions**: the owner decided Q445 on 2026-12-22 (D1–D4
> below): dashed hairline + corners, always while recording or live, cameras
> only in v1, free. Work the slices in [Slices](#slices) in order; each names
> its **Done when** (unit and CI gates) and its **Prove it** (automated capture
> smoke or manual check). PRs are drafts until their batch is done; one PR
> per area (`AGENTS.md` batching rules apply, and go in every helper's
> brief). Every cargo command goes through `node scripts/with-build-slot.mjs`,
> one at a time; backend tests run as `--bin videorc-backend -j 1`. On
> Warchief wrap backend compiles in `flock /tmp/videorc-backend-build.lock`.
> Smokes never open a real camera or microphone without
> `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1`, and never draw visible overlays over
> an unattended desktop without the explicit visible smoke env. No product
> code in this plan PR.

## Status

- **Asked by** the owner on 2026-12-22 (W71), picked from the round 3 ideas
  page ("New ideas nobody else has", Q443, `new-ideas.html`).
- **State:** DECIDED 2026-12-22, no product code in this PR. The owner
  answered all four questions on the Live page (`Q445`, `Q445a`–`Q445c`),
  each with the recommended choice: **dashed hairline + corners**, **always
  while recording or live**, **cameras only** in v1, and **free** (see
  [Owner decisions](#owner-decisions)). The slices are written for these
  answers.
- **Base:** `origin/main` `0c94bb2b0` (2026-12-22).
- **Scope:** the native GPUI app (`apps/videorc`) on macOS, Windows, and
  Linux (KDE Plasma 6.6+ only, in a later slice). Not the retired Electron
  app.
- **Open PRs this plan builds on (not yet merged on `0c94bb2b0`):**
  - **PR #3329** (`fix/notes-hidden-before-shown`, `protected_windows.rs`
    `CaptureFilterGate`): **hard dependency of B2a.** Closes the macOS 15+
    late-filter race for Notes, the Stream Manager, and native overlays
    registered in `HideFromStream`. Without #3329, a display switch, Space
    change, wake, or filter rebuild drops the panel from the active filter
    before `preview.screen.status` reaches the app, so clearing opacity on
    the app side would happen _after_ a leaked frame. With #3329,
    `CaptureFilterGate` holds unexcluded frames at the capture source while
    B2a also arms its own panel at `layer.opacity = 0.0` until
    `matchedProtectedWindowIds` + 100 ms settle.
  - **PR #3338** (`feat/notes-hidden-linux`, `desktop/linux/capture_exclusion.rs`,
    `platform/linux/hide_window.rs`): **hard dependency of B7.** Hides Notes
    on KDE Plasma 6.6+ and Hyprland 0.51+. B7 reuses the KWin 6.6+ route
    once verified on `LayerShellV1Window` in the isolated lab; Hyprland's
    black-box route is unusable here (see
    [Keeping it out of the picture](#4-keeping-it-out-of-the-picture)).
- **Revised 2026-12-22** after cross-model review by the Opus planner of
  Leak guard (`S4z:P7998:G7u20`, NEEDS CHANGES): every finding verified and
  folded in; B2 split into B2a (macOS presenter, exclusion & smoke) and B2b
  (Studio control, shortcuts & persistence). See
  [Review changes](#review-changes).
- **Relates to** plan 279 (Multi-camera): B1 iterates every visible
  `Camera` source above the screen in `scene.sources`, so extra cameras from
  plan 279 M5/M6 work without changing the blind-spots geometry.
- **Route:** Orchestrator, then Implementation (recording-studio area for
  the backend geometry and event, app area for the native presenters and
  Studio control). Cross-model review of this plan by the Opus planner of
  Leak guard (`S4z:P7998:G7u20`).

## What the build changed

Read against `origin/main` `36771f7b1` and #3329 `7723db508` by the builder
(Opus, 2026-12-22). The approach held. These points did not, and this section
wins where the text below still says otherwise.

| #   | The plan said                                                                                  | Built instead                                                                         | Why                                                                                                                                                                                                                                                                           |
| --- | ---------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | The capture smoke looks for the marker in the recording                                        | It reads the separate **Screen file**, and the finished video beside it               | The outline lies exactly under the camera, which is drawn over it: a leak would be invisible in the finished video and the check would always pass. The Screen file is the same capture without the camera. The control then also proves the place: found there, covered here |
| 2   | The backend sends captured-frame fractions; the app maps them to a display or window (Stage 2) | The backend sends finished **desktop rectangles**                                     | It already looks up `CGDisplayBounds`, `kCGWindowBounds` and `rcMonitor` for Focus zoom (`focus_zoom_pointer.rs`). The app needs no display matching, no window polling and no second copy of the letterbox maths. Only AppKit's flip is left there                           |
| 3   | Extract `source_fit` into `scene_geometry.rs`                                                  | Nothing moved: the maths is a child module of `compositor.rs`                         | It can use the draw's own fit. Point's forward mapping and this inverse now share one placement                                                                                                                                                                               |
| 4   | Tests round-trip through `point_canvas_mapping`                                                | That, and a **rendered** proof                                                        | Sharing the placement would let a wrong one agree with itself. The claimed spots are painted red on the screen, and the real CPU compositor draws the scene with and without its camera                                                                                       |
| 5   | The panel arms when a session starts                                                           | It is up, clear, for as long as the switch is on, and stays through a capture restart | #3329's gate holds the picture while a new window joins the filter. Joining at Record would freeze every recording's first moment                                                                                                                                             |
| 6   | A display-sized `NSPanel`                                                                      | A panel as small as what is covered                                                   | Nothing full-screen for the window server to blend                                                                                                                                                                                                                            |
| 7   | A 2 s flash when it is turned on while idle                                                    | None: the popover says when it shows, and has "Show for 3 seconds"                    | The owner's answer is off when idle                                                                                                                                                                                                                                           |
| 8   | It goes when the main window closes                                                            | It follows the session                                                                | Closing the main window doesn't stop a recording                                                                                                                                                                                                                              |
| 9   | Windows raises its window again every 2 s                                                      | It is raised when it is placed                                                        | No timer at all while nothing changes                                                                                                                                                                                                                                         |
| 10  | The line is centred on the covered edge                                                        | It runs just inside it                                                                | It never hides something viewers can see                                                                                                                                                                                                                                      |
| 11  | Toggle and Peek shortcuts                                                                      | One shortcut, Peek                                                                    | The owner asked for a Peek key; the switch is in the Studio and ⌘K                                                                                                                                                                                                            |
| 12  | A small `Camera` tag in the corner                                                             | None in v1                                                                            | Only cameras are outlined, so it would say nothing. B5 and B6 bring other kinds, and the tag with them                                                                                                                                                                        |

**Changed by the owner on 2026-12-23**, after the first version: three choices
where "Show for 3 seconds" was. This wins over rows 6 to 8 and everything below
that says "only while recording or live".

- **Turn on** keeps the outline on the screen until it is turned off, recording
  or not. It is the switch that was there, with a wider meaning: one state, in
  the Studio's toggle, the popover ("Turn off" while it is on) and ⌘K. It is
  remembered: what stays until you turn it off should not be turned off by a
  restart.
- **Show 10 seconds** and **Show 3 seconds** show it for that long. They can't
  turn off what is turned on. The optional key stays the 3 seconds.
- The Preview rests on another page and no compositor runs then. A small
  follower in the backend (4 Hz, only while it is on) keeps the place right.
- FFmpeg's own grab of the screen can leave no window out. A session that needs
  it (4K at 60 fps on a Mac) now waits for the app's word that the outline is
  dark, and refuses to start without it. The outline comes back by itself after
  that recording. Turned off by hand, it stays off.

The PRs: the maths and its event (B1); the Mac outline with the Studio control
(B2a and B2b in one, stacked on #3329); the Windows outline (B3).

## What it is, in one paragraph

While you record or stream a screen (or a single window on macOS), Videorc
draws a quiet, click-through outline directly on your real screen showing
where your camera sits in the viewers' picture, so you don't put code,
slides, buttons, or terminal output underneath your own face. Viewers never
see the outline — not in the recording, not on the stream, not in Clips, and
not in the Screen ISO file. The outline stays exact across Fit and Fill
framing, Freeform screen crops, scene background margins, Focus zoom, circle
and rounded camera bubbles, multi-monitor setups, Retina and Windows DPI
scaling, and (in a later slice) vertical 9:16 simulcast layouts and
persistent overlays like Chat and Avatar.

## The user problem

When you share your screen with a camera bubble in the corner (or placed
anywhere in Freeform), your own monitor shows your whole desktop with
nothing marking where your face sits in the viewers' picture. Creators
regularly scroll an error message, a slide footer, or a button right under
their own camera and only find out ten seconds later when chat says "your
cam is covering it", or after finishing a 20-minute recording. Watching the
Preview window to check requires looking away from your work (and on a
single monitor, the Preview is behind the app you're showing).

## User story

> I'm recording a coding walkthrough on my 16:10 MacBook display at 1080p
> with my rounded camera in the bottom-right corner. I press Record. A thin,
> dashed outline with small corner brackets appears on my real screen right
> where my camera covers the code — slightly inset from the right edge
> because Fit mode puts pillarbox bars on the sides. I click and type right
> inside the box without ever losing focus; my code editor never knows it's
> there. I notice the terminal error sits inside the dashed corner, so I
> scroll it up a few lines before explaining it. I trigger Focus zoom at 2×
> on a function in the middle of the screen, and the outline shrinks and
> moves to the corner of the zoomed region where my camera now covers the
> code. When I press Hide screen or switch to Camera-only, the outline
> vanishes. When I play back the recording, the outline is nowhere in any
> frame.

## Prior art (searched 2026-12-22)

- **OBS / Ecamm / ScreenFlow / Loom**: none draws a click-through,
  capture-excluded blind-spot outline on your real screen matched to the
  live scene's crop, Fit/Fill, and zoom. Loom's own floating camera bubble
  sits on your screen, which _is_ captured if you record your screen in
  another mode, and blocks clicks where it sits unless dragged away.
- **Ring light (`plans/263`) & Windows capture outline
  (`windows_capture_outline.rs`)**: Videorc already draws click-through,
  non-activating, capture-excluded overlays over the real screen on macOS
  and Windows. Blind spots applies that proven presenter pattern to the
  exact inverse of the compositor's scene geometry.

## What exists today (reused)

Re-verified on `origin/main` `0c94bb2b0` (plus open PRs #3329 and #3338).

| Piece                                                                                                                | Where                                                                                                                                                                                                                                                                                                                              | Reused for                                                                                                                                                                                                                |
| -------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Stage margin, render transform, uncut pixel rect, contain fit, source fit policy, camera mask, chroma-key hide edges | `crates/videorc-backend/src/scene_geometry.rs` (`BackgroundStage::for_scene`:228, `scene_source_render_transform`:239, `scene_source_rect_pixels`:323, `contain_rect_pixels`:356, `scene_source_fit`:472, `camera_mask`:532, `ChromaKeyEdges`:607)                                                                                 | Exact forward transform for both the base screen/window and every `Camera` source above it                                                                                                                                |
| `SourceFit` and `source_fit` (Cover + Contain + crop + pan)                                                          | `crates/videorc-backend/src/compositor.rs:17331, 17387` (`f64`, with `pan`) and `windows_d3d11_compositor.rs:982, 990` (`f32`, centred, no `pan`)                                                                                                                                                                                  | Extract `compositor.rs`'s `f64` `source_fit` to `scene_geometry.rs` so compositor, Point, and Blind spots share one oracle; keep `windows_d3d11_compositor.rs` untouched in B1 and pin both with a cross-path parity test |
| Forward screen-to-canvas mapping (Point)                                                                             | `crates/videorc-backend/src/compositor.rs:2915-2967` (`point_canvas_mapping`)                                                                                                                                                                                                                                                      | Mathematical dual of Blind spots' canvas-to-screen inverse; used directly as the round-trip property-test oracle                                                                                                          |
| Focus zoom crop & base source finder                                                                                 | `crates/videorc-backend/src/focus_zoom.rs` (`base_source_index`:154, `zoomed_transform`:124, `SourcePoint`:60)                                                                                                                                                                                                                     | Zoomed screen crop is already baked into the tick's `CompositorSceneSnapshot` after `apply_focus_zoom_for_tick` (`compositor.rs:2695`) and `focus_zoomed_render_edit` (`windows_d3d11_session.rs:1353`)                   |
| Single-window letterbox fit & platform display/window bounds                                                         | `crates/videorc-backend/src/focus_zoom_pointer.rs` (`fit_into_frame`:158, `CGDisplayBounds`:289, `lookup_window_rect`:307, Windows `PhysicalPixels`/`screen_rect`:425-527, Linux `portal_monitor_rect`:116)                                                                                                                        | Exact inverse `unfit_from_frame` for macOS resized window captures; platform display & window rect lookup                                                                                                                 |
| macOS native overlay panel, Core Animation layers, screen observer, mouse-moved monitors, smoke invisible discipline | `apps/videorc/src/ring_light/macos.rs` (`Panel::build`:647, `LEVEL = 101`:67, `ScreenObserver`:425, `follow_pointer`:766), `apps/videorc/src/ring_light/mod.rs` (`Presentation::Invisible`:136, `exclusion_from_capture`:81)                                                                                                       | Native click-through, non-activating `NSPanel` with `CAShapeLayer`s, multi-display refresh, zero redraws when still, invisible-by-default smokes                                                                          |
| macOS capture exclusion & late-filter gate                                                                           | `apps/videorc/src/app/hide.rs` (`HideFromStream::register_native`:169), `crates/videorc-app-core/src/desktop/capture_protection.rs` (`WindowRole`:35, `window_in_capture_filter`:122), `crates/videorc-backend/src/preview_screen.rs:8338` (`matched_protected_window_ids`), PR #3329 (`protected_windows.rs` `CaptureFilterGate`) | New `WindowRole::BlindSpots` registered in ScreenCaptureKit's display filter; arming invisible until `matchedProtectedWindowIds` + 100 ms settle                                                                          |
| Windows layered click-through overlay & `WDA_EXCLUDEFROMCAPTURE`                                                     | `apps/videorc/src/ring_light/windows.rs` (`Strip::create`:200, `UpdateLayeredWindow`:299, `read_screens`:94), `crates/videorc-backend/src/windows_capture_outline.rs` (`outline_thickness_px`:72, `RAISE_INTERVAL`:42, `WM_NCHITTEST -> HTTRANSPARENT`:386, `WM_DISPLAYCHANGE`:391)                                                | Per-box tight `WS_POPUP` layered `HWND`s excluded before first `ShowWindow`, physical pixels under `PER_MONITOR_AWARE_V2`, zero redraws when still                                                                        |
| Linux Wayland layer-shell & KWin capture exclusion                                                                   | `apps/videorc/src/ring_light/linux/mod.rs` (`WindowKind::LayerShell`, `exclusive_zone: -1`, `set_input_region(Some(&[]))`), `ring_light/linux/wayland.rs` (`probe`), PR #3338 (`desktop/linux/capture_exclusion.rs`, `platform/linux/hide_window.rs`)                                                                              | Reused in B7 for KDE Plasma 6.6+ once `LayerShellV1Window` + `excludeFromCapture` is verified in the isolated lab                                                                                                         |
| Hide screen & takeover gates                                                                                         | `crates/videorc-backend/src/screen_privacy.rs` (`ScreenPrivacyGate`), `compositor.rs:14754` (`active_image_source`)                                                                                                                                                                                                                | Clear blind spots immediately on Hide screen and full-frame takeovers                                                                                                                                                     |
| Persistent overlay rects & blit oracle                                                                               | `crates/videorc-backend/src/overlay_layout.rs` (`OverlayLayout`, `overlay_blit_layout`:275)                                                                                                                                                                                                                                        | Reused in B5 for Chat box and Avatar/Buddy blind spots                                                                                                                                                                    |
| Talk-show layout proof                                                                                               | `crates/videorc-app-core/src/guests/layout.rs:6`                                                                                                                                                                                                                                                                                   | Proves talk-show tiles never overlap the shared screen (no guest blind spots needed)                                                                                                                                      |
| Studio foot row & global shortcuts                                                                                   | `apps/videorc/src/screens/studio/mod.rs:1069-1075` (Ring light, Focus zoom, Point), `crates/videorc-app-core/src/desktop/global_shortcuts.rs:53-67`                                                                                                                                                                                | Blind spots toggle + popover in the Studio foot row, ⌘K command, unset-by-default Peek/toggle shortcut                                                                                                                    |

## Design rules (each one a test)

1. **Never in the viewers' picture (fail closed).** On macOS display capture
   (**requires PR #3329's `CaptureFilterGate`**), `CaptureFilterGate` holds
   frames at the capture source whenever any registered overlay window is
   missing from the active filter (including display switches, Space
   changes, wake, and filter rebuilds), while the presenter also keeps
   `layer.opacity = 0.0` until `preview.screen.status`'s
   `matchedProtectedWindowIds` holds the panel's window number and the
   100 ms settle window has passed. On Windows, a window whose
   `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` fails is destroyed
   before `ShowWindow`. On Linux, desktops that cannot genuinely omit the
   overlay (showing what is behind it) keep Blind spots unavailable. If
   exclusion is ever lost mid-session, the outline clears on the next status
   event while PR #3329 holds frames on macOS.
2. **Never steals a click or focus.** Every platform presenter is strictly
   click-through and non-activating (`ignoresMouseEvents = true`,
   `NonactivatingPanel`; `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
WS_EX_TOOLWINDOW`, `HTTRANSPARENT`; empty Wayland input region,
   `KeyboardInteractivity::None`).
3. **One math oracle.** Blind spots never re-implements Fit, Fill, crop, or
   stage margin separately from the compositor. It computes the exact
   inverse of the shared `source_fit` + `BackgroundStage` + `SceneTransform`
   used to render the frame, pinned by a round-trip test against
   `point_canvas_mapping`.
4. **Zero cost when off, zero redraws when still.** Turning Blind spots off
   creates no window, installs no hook/monitor, runs no geometry math, and
   emits no events. While on with a steady scene, the backend emits nothing
   and the presenter does zero redraws per second.
5. **Honest about what it cannot do.** Never claim Blind spots "protects"
   anything, never guess which monitor Linux shared when `position` is
   absent on a multi-monitor setup, never show on a legacy FFmpeg capture on
   macOS without a ScreenCaptureKit filter, and never hide the macOS 15+
   other-app capture caveat.

## How it works

### 1. Turning the camera box back into a place on the real screen

The backend already holds the complete truth for every tick — committed
scene, active `BackgroundStage`, active Focus zoom crop, Hide screen,
takeovers, captured frame dimensions, active camera visibility, and vertical
simulcast leg — in **two** tick choke points:

- `compositor.rs` (macOS Metal, CPU bridge, Linux GL/CPU), right after
  `apply_focus_zoom_for_tick` (`compositor.rs:2695`).
- `WindowsLiveSources::snapshot` (`windows_d3d11_session.rs:1353`), right
  after `compositor.focus_zoomed_render_edit` (the Windows D3D11 media
  path).

Both paths call one pure helper, `blind_spots_for_tick(...)` (skipped
entirely when the feature is off), producing a `BlindSpotsFrame` in
**captured-frame fractions** (`[0, 1]^2`) plus source identity, shape, and
output leg. The backend compares against the last emitted frame (epsilon
`1e-4` in fraction space, roughly `< 0.4 px` on 4K) and emits
`blindSpots.changed` only when it actually changes.

The inverse transform runs in three exact stages:

#### Stage 1 — Canvas pixels $\to$ Captured-frame fractions (`videorc-backend`, pure)

Given a leg's post-transition, post-Focus-zoom `CompositorSceneSnapshot`,
canvas dimensions $(W_c, H_c)$, captured screen/window frame dimensions
$(F_w, F_h)$, and `background_drawn`:

1. Locate the base capture source `base_idx = focus_zoom::base_source_index(scene)`.
   Require `source.kind` to be `Screen` or `Window` (never `TestPattern`:
   a synthetic pattern has no real screen).
2. Compute the base source's exact `SourceFit` using the shared `f64`
   `scene_geometry::source_fit` (extracted from `compositor.rs:17387`;
   `windows_d3d11_compositor.rs:990`'s `f32` copy is left untouched in B1 to
   avoid moving Windows render pixels and is pinned by a cross-path parity
   test), with `BackgroundStage::for_scene`,
   `scene_source_render_transform`, `scene_source_rect_pixels`,
   `scene_crop_from_transform` (which already contains both Freeform crop
   and Focus zoom!), and `scene_source_fit` (`Contain` vs `Cover`).
   - On the canvas, the captured screen occupies
     $P_{\text{screen}} = [\text{fit}.x,\; \text{fit}.x + \text{fit}.w] \times [\text{fit}.y,\; \text{fit}.y + \text{fit}.h]$
     intersected with the canvas $[0, W_c] \times [0, H_c]$.
3. Iterate every visible occluder drawn **after** `base_idx` in
   `scene.sources` (anything drawn _before_ `base_idx` sits behind the
   screen and does not cover it):
   - In v1: every visible `SceneSourceKind::Camera` with `device_id.is_some()`
     (automatically covers 1 camera today and 2–4 cameras under plan 279).
   - Compute the camera's painted canvas rectangle $B_{\text{cam}}$ via the
     same `scene_source_render_transform` $\to$ `scene_source_rect_pixels`
     $\to$ `source_fit` (under `Cover` this is the whole rect, so pan does
     not move $B_{\text{cam}}$; under `CameraFit::Fit` it is the exact
     contain rect, avoiding transparent padding inside a Freeform box, and
     a parity test compares `scene_geometry::source_fit` against
     `windows_d3d11_compositor::source_fit` so any rounding delta is
     bounded within `<= 1 px`).
   - Intersect $I = B_{\text{cam}} \cap P_{\text{screen}} \cap [0, W_c] \times [0, H_c]$.
     If $I$ is empty (as in `SideBySide`, `VerticalCameraTop`,
     `VerticalCameraBottom`, `VerticalSplit`, or a Freeform camera dragged
     off the screen), emit nothing for this camera.
   - Map $I$'s four edges (and the unclipped $B_{\text{cam}}$'s edges, needed
     so a partially-clipped circle or rounded corner keeps its true radius
     and centre!) back to captured-frame fractions using the exact inverse
     of `point_canvas_mapping` (`compositor.rs:2958-2962`; `scene_blit_options`
     at `compositor.rs:15308` always sets `mirror_x = false` for `Screen`
     and `Window` sources, and the pure helper still accepts `mirror_x` by
     reflecting $c_x \mapsto 2\cdot\text{fit}.x + \text{fit}.\text{width} - c_x$
     before inverting so it stays an exact dual of `point_canvas_mapping`):
     $$s_x(c_x) = \frac{\text{fit}.\text{source\_x} + (c_x' - \text{fit}.x) \cdot \text{fit}.\text{source\_width} / \text{fit}.\text{width}}{F_w}$$
     $$s_y(c_y) = \frac{\text{fit}.\text{source\_y} + (c_y - \text{fit}.y) \cdot \text{fit}.\text{source\_height} / \text{fit}.\text{height}}{F_h}$$
     where $c_x' = 2\cdot\text{fit}.x + \text{fit}.\text{width} - c_x$ when
     `mirror_x` is true and $c_x' = c_x$ otherwise.
   - Attach the camera's `SceneMask` (`Rectangle`, `Rounded { radius_pct }`,
     `Circle`) from `scene_geometry::camera_mask(&snapshot.layout)` (and
     note `ChromaKeyEdges` hide-edges crop when chroma key is enabled so a
     trimmed green-screen box doesn't over-warn the cropped-out sides).

Why every layout case falls out automatically from Stage 1:

- **Crop (Freeform `crop_left/top/right/bottom`)**: baked into `fit.source_x/y/width/height`.
- **Fit vs Fill (`HorizontalScreenFraming`, `VerticalScreenFraming`, `SideBySide`)**:
  - In **Fit** on a 16:10 MacBook (`1512×982`) on a 16:9 canvas (`1920×1080`),
    $P_{\text{screen}}$ has ~6.7% pillarbox bars left and right. Intersecting
    $B_{\text{cam}} \cap P_{\text{screen}}$ clips off the bar overhang and
    places the outline flush against the real screen's right edge at the
    exact narrower width.
  - In **Fill** on the same 16:10 MacBook, `source_fit` crops ~6.7% top and
    bottom, so `fit.source_y > 0` and `fit.source_height < F_h`; a camera at
    the canvas bottom-right maps **above** the real MacBook's bottom edge,
    matching the actual covered pixels.
- **Scene background margin (`BackgroundStage`)**: shrinks the screen into
  the stage (`visibility_percent / 200`) while keeping the camera at the
  full-canvas corner (`scene_source_uses_background_stage` is `false` for
  cameras in screen scenes, `scene_geometry.rs:288`). Both transforms run
  through `scene_source_render_transform`, so the overlap is exact.
- **Focus zoom**: `focus_zoom::zoomed_transform` rewrites the screen's
  `crop_*` fields before Stage 1 runs. At 2× zoom on the screen centre,
  `fit.source_width` and `fit.source_height` halve and shift to the zoomed
  quarter, so the blind spot shrinks to half size inside that quarter.
- **Vertical output (B6)**: when `simulcast` is armed/live, Stage 1 runs a
  second time on the `simulcast` snapshot with the vertical canvas size
  (e.g. `1080×1920`), producing `OutputLeg::Vertical` entries alongside
  `OutputLeg::Primary`. In `VerticalScreenCamera` with `Fill`, the vertical
  camera maps to the real middle strip of the horizontal monitor.

#### Stage 2 — Captured-frame fractions $\to$ Real screen / window rect (`videorc-app-core` + presenter)

The GPUI app maps each captured-frame fraction rect $(s_{x0}, s_{y0}, s_{x1}, s_{y1})$
onto the real screen or window:

- **macOS whole display (`screen:screencapturekit:<display_id>`)**:
  - Look up `display_id` in `MacPresenter::screens` (reusing
    `ring_light/macos.rs`'s `read_screens()` + `ScreenObserver`).
  - Retina 2×/1× scaling is uniform across the display, so source fractions
    multiply directly by the display's point size `(frame.size.width,
frame.size.height)`.
  - AppKit coordinates are bottom-left relative to the **primary** display's
    height (`NSScreen.screens[0].frame.size.height`), whereas Quartz global
    coordinates are top-left. Because the `NSPanel` is already framed to the
    captured `MacScreen.frame` (identical to `ring_light/macos.rs:856`),
    every `CAShapeLayer` inside the panel simply uses display-local
    bottom-left points: `y_appkit = screen_height - y_top_left - h`, with
    `setContentsScale(screen.scale)` snapping strokes to whole device
    pixels. This works identically across any number of monitors in any
    horizontal or vertical arrangement, mixed 1× and 2× Retina.
- **macOS single window (`window:screencapturekit:<window_id>`)**:
  - ScreenCaptureKit sizes the window's buffer at capture start and fits a
    resized window centred with bars (`focus_zoom_pointer.rs:158`).
    Stage 2 first runs `unfit_from_frame` (exact inverse of
    `fit_into_frame`) using the window's live point size $(W_w, W_h)$ and
    the captured frame size $(F_w, F_h)$:
    $$
    w_x = \frac{s_x \cdot F_w - (F_w - C_w)/2}{C_w}, \qquad
      w_y = \frac{s_y \cdot F_h - (F_h - C_h)/2}{C_h}
    $$
    clipped to $[0, 1]^2$ (ignoring any portion of the camera sitting over
    letterbox bars).
  - Then map $(w_x, w_y)$ into Quartz global top-left points via the
    window's live `kCGWindowBounds` (`focus_zoom_pointer::lookup_window_rect`,
    polled every 250 ms only while Blind spots is actively showing for a
    window capture), and convert to AppKit bottom-left points against
    `primary_screen_height`.
  - If the window straddles two displays, clip the outline to each display
    it touches (or frame a single panel per touched display, reusing the
    same `Panel` type).
- **Windows whole display (`screen:dxgi:<adapter>:<output>`)**:
  - Resolve `HMONITOR` via `find_dxgi_output` / `EnumDisplayMonitors` under
    `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` (reusing
    `ring_light/windows.rs:94` and `focus_zoom_pointer.rs:425`).
  - `MONITORINFO.rcMonitor` gives exact **physical pixels** on the virtual
    desktop (including negative coordinates for monitors left of or above
    the primary, and mixed DPI like 150% laptop + 100% external). Source
    fractions multiply directly by `(rcMonitor.right - rcMonitor.left,
rcMonitor.bottom - rcMonitor.top)` — Windows scaling cancels out cleanly
    with zero rounding drift!
  - Stroke width scales with `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` (reusing
    `windows_capture_outline::outline_thickness_px`).
- **Windows virtual desktop (`screen:gdigrab:desktop`)**:
  - Maps to `(SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN,
SM_CYVIRTUALSCREEN)` in physical pixels (`focus_zoom_pointer.rs:451`).
    Each blind-spot box lands on whichever monitor(s) those physical pixels
    fall on.
- **Windows single window**: Videorc has no native single-window capture on
  Windows today (`focus_zoom_pointer.rs:531`); if added in the future, it
  plugs into Stage 2 with `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`.
- **Captured area (region capture)**: Videorc has no separate region-capture
  source today (`SourceSelection` has `screen_id` and `window_id` only);
  capturing part of a screen is done via Freeform screen crop, which Stage 1
  already handles. If a native region-capture source is ever added, Stage 2
  maps $(s_x, s_y)$ onto that region's sub-rect of its display.
- **Linux KDE Plasma 6.6+ (`screen:portal:monitor`, B7)**:
  - `PortalGrant` carries `position: Option<(i32, i32)>` and
    `size: Option<(u32, u32)>` (`linux_portal_session.rs:58-62`), which the
    backend publishes on `preview.screen.status` (or `blindSpots.changed`).
  - Match `(position, size)` to the Wayland `wl_output` from
    `ring_light/linux/wayland.rs` + GPUI `cx.displays()`. On a single
    monitor, `position == None` still matches the one output; on multiple
    monitors with `position == None`, refuse to guess (same rule as
    `focus_zoom_pointer::portal_monitor_rect`).
  - A Linux portal window (`window:portal:window`) reports no position
    (`PointerPlatform::SharedWindow`, PR #3337), so Blind spots hides with an
    honest line ("Your desktop doesn't tell Videorc where a shared window
    sits, so Blind spots works only when sharing a screen here.").

### 2. What else covers the screen

Every layer the compositor draws over the screen (`compositor.rs:14415-14453`
and `guests/layout.rs`), and whether it belongs in v1:

| Element                                                       | Covers the real screen?                                                                                               | Plan                                              | Why                                                                                                                                          |
| ------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| **Primary camera**                                            | Yes, persistently whenever overlaid on the screen                                                                     | **v1 (B1)**                                       | Core feature                                                                                                                                 |
| **Extra cameras (plan 279)**                                  | Yes, whenever placed over the screen in Dual/PiP/Freeform                                                             | **v1 (B1)**                                       | Free to support by iterating all visible `Camera` sources after `base_idx`                                                                   |
| **Chat overlay** (`overlay_layout.chat`)                      | Yes, persistently (default 30%×44% box) when enabled for the active output                                            | **Later (B5)** (or v1 if owner picks D3 Option B) | Exact `OverlayRect` already in backend; opt-in toggle so screen stays uncluttered by default                                                 |
| **Avatar / Sidekick Buddy** (`overlay_layout.buddy`)          | Yes, persistently (default 18%×32% box) when shown on the active output                                               | **Later (B5)** (or v1 with Chat in D3 Option B)   | Same `OverlayRect` + `OverlayLegPlan` pipeline as Chat                                                                                       |
| **Highlight card** (`overlay_layout.highlight`)               | Only for 10 s when the streamer clicks Highlight (`COMMENT_HIGHLIGHT_TTL`, `comment_highlight.rs:23`), dynamic height | **Not in v1** (optional later)                    | Transient and user-triggered; height changes with message length                                                                             |
| **Live captions** (`overlay_layout.captions`)                 | Dynamic height (0–2 lines) along the bottom bar, moves above highlight cards                                          | **Not in v1**                                     | Resizing every phrase flickers; outlining an empty bar clutters the bottom edge                                                              |
| **Banners & HTML overlays** (`banners.rs`, `html_overlay.rs`) | Persistent while shown, **but** full-frame decorative borders / HUD frames have a 100% transparent middle             | **Not in v1**                                     | Outlining a full-frame transparent banner's bounding box would outline the whole screen; needs non-transparent alpha-bounds extraction first |
| **Guests (talk shows)** (`guests/layout.rs`)                  | **No**                                                                                                                | **Not needed**                                    | Verified in `guests/layout.rs:6`: talk-show layouts place every guest and screen tile in strictly non-overlapping 16:9 cells                 |
| **Point marks** (`say_point`)                                 | Transient 3 s ring/highlight                                                                                          | **No**                                            | Never a blind spot                                                                                                                           |

### 3. How it looks, when it shows, and how it stays out of the way

- **Visual styles** (owner decision **D1** on Live page `Q445`):
  - **Recommended — Dashed hairline + corner brackets**: a crisp 1.5 pt
    (2 px at 1×, 3 px at 2×) dashed outline with slightly bolder 14 pt
    L-brackets at the corners (or a dashed circle for `CameraShape::Circle`,
    rounded dashed outline matching `camera_corner_radius_pct` for
    `CameraShape::Rounded`), rendered with a **dual stroke** (soft white
    inner stroke + subtle 1 px dark outer halo) so it stays readable over
    both black terminals and white web pages. No interior fill, so text and
    code inside the zone keep 100% contrast. A tiny 10 pt muted tag
    (`Camera`, or `9:16` in B6) sits tucked inside the top corner of the box
    only when the box is at least 120×80 pt.
  - **Alternative A — Corner marks only**: just the four L-brackets (or four
    short arcs on a circle). Least visual clutter, slightly harder to read
    mid-edge on large camera boxes.
  - **Alternative B — Outline + faint tint**: the dashed outline plus a ~8%
    tinted interior fill. Hardest to miss, slightly tints apps underneath.
- **When it shows** (owner decision **D2** on Live page `Q445a`):
  - **Recommended — Always while recording or live** (when toggled on), plus
    an optional **Peek** global shortcut (unset by default, shows for 3 s)
    and a 2 s confirmation flash when you turn it on while idle so you know
    it works. Zero cursor or foreign-window polling in steady state; warns
    you _before_ you scroll text or drag a window under your camera.
  - **Alternative A — Only when your pointer goes near/under it**: stays
    invisible until the cursor comes within 40 pt of a blind spot, then
    fades in (150 ms) and fades out (400 ms after leaving). Reuses Ring
    light's `NSEvent` mouse-moved monitor on macOS (no Accessibility
    permission!) and a 50 ms `GetCursorPos` timer on Windows (never a global
    `WH_MOUSE_LL` mouse hook). **Honest drawbacks**: does not trigger when
    you scroll code with the keyboard or when a terminal prints an error at
    the bottom without mouse movement, and cannot work on Linux Wayland
    because Wayland hides the global pointer (`PointerPlatform::Wayland`).
  - **Alternative B — Only when you press a key (Peek)**: invisible until
    you press/hold a shortcut. Cleanest screen, but relies on remembering to
    check.
  - **Why not "when a window goes under it"**: polling foreign windows'
    bounds (`CGWindowListCopyWindowInfo` / `EnumWindows`) continuously burns
    CPU and still misses scrolling inside an already-maximized IDE or
    browser window, which is the most common case.
- **Click-through and zero focus theft**:
  - **macOS**: native `NSPanel` (`Borderless | NonactivatingPanel`,
    `setIgnoresMouseEvents(true)`, `setHidesOnDeactivate(false)`,
    `setLevel(101)`, `CanJoinAllSpaces | FullScreenAuxiliary | Stationary |
IgnoresCycle`, `setHasShadow(false)`, `setAnimationBehavior(None)`),
    copied directly from `apps/videorc/src/ring_light/macos.rs:647-670`.
  - **Windows**: `WS_POPUP` with `WS_EX_LAYERED | WS_EX_TRANSPARENT |
WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`,
    `WM_NCHITTEST -> HTTRANSPARENT`, `WM_MOUSEACTIVATE -> MA_NOACTIVATE`,
    `SW_SHOWNOACTIVATE`, copied directly from `ring_light/windows.rs:206`
    and `windows_capture_outline.rs:285, 386`.
  - **Linux (KDE Plasma 6.6+, B7)**: GPUI `WindowKind::LayerShell` with
    `Layer::Overlay`, `KeyboardInteractivity::None`, `exclusive_zone: -1`,
    `window.set_input_region(Some(&[]))` before first commit, copied from
    `ring_light/linux/mod.rs:621-730`.
- **Studio controls**:
  - A **Blind spots** toggle in the Studio stage foot row beside Ring light,
    Focus zoom, and Point (`apps/videorc/src/screens/studio/mod.rs:1069`),
    with a small caret opening a popover: look/mode (if configurable),
    overlays toggle (B5), Peek button, and the honest status line when
    unavailable or paused.
  - Remembered in `ui-local.json` (unlike Ring light, which is a bright lamp
    that always starts off, a quiet Blind spots preference can be remembered
    across launches — active only while recording or live).
  - ⌘K entries ("Toggle Blind spots", "Peek Blind spots") and an unset-by-
    default global shortcut in `global_shortcuts.rs` (same pattern as
    `POINT_HERE`).

### 4. Keeping it out of the picture

#### macOS

- **Display capture**:
  1. Add `WindowRole::BlindSpots` to
     `crates/videorc-app-core/src/desktop/capture_protection.rs` with its own
     distinct `smoke_marker` (`#20b2aa`) and `window_in_capture_filter`
     returning `true` on `"darwin"`.
  2. Set `window.setSharingType(NSWindowSharingType::None)` (helps legacy
     CoreGraphics capturers) and `window.setAlphaValue(1.0)` (so
     ScreenCaptureKit lists the panel in `SCShareableContent.windows`),
     while holding the root content `CALayer` at `opacity = 0.0`.
  3. Register the panel's `windowNumber` via
     `HideFromStream::register_native("blind-spots", number, WindowRole::BlindSpots, cx)`.
  4. **Late-filter protection (requires PR #3329 + own arming gate)**:
     - **PR #3329 is a hard dependency of B2a.** Without `CaptureFilterGate`
       (`protected_windows.rs`), a display switch, Space change, wake, or
       filter rebuild drops the panel from the active filter before
       `preview.screen.status` reaches the app, so setting `opacity = 0.0`
       in the app happens _after_ a leaked frame. With PR #3329,
       `CaptureFilterGate` holds unexcluded frames at the capture source
       fail-closed.
     - Alongside PR #3329, the presenter keeps `layer.opacity = 0.0` until
       `preview.screen.status.matchedProtectedWindowIds` contains the
       panel's `windowNumber` **and** `FILTER_SETTLE` (100 ms, matching
       PR #3329 `protected_windows.rs:26`) has elapsed. Only then does the
       outline fade in (`opacity = 1.0`).
     - If `matchedProtectedWindowIds` ever stops listing the panel while
       capturing its screen, the presenter sets `layer.opacity = 0.0` on the
       next status event (while `CaptureFilterGate` holds frames in the
       backend) and shows a non-blocking status line in the popover.
- **Single-window capture (`window:screencapturekit:<id>`)**:
  - `SCContentFilter::initWithDesktopIndependentWindow:` captures only the
    target window's backing store; our floating `NSPanel` is never part of
    that capture (`matched_protected_window_ids` is `None`,
    `exclusion_from_capture` returns `Exclusion::NotNeeded`). No filter wait
    is needed and zero frames can leak.
- **Legacy FFmpeg display grab (macOS fallback without encoder bridge)**:
  - Has no ScreenCaptureKit filter at all. While a legacy FFmpeg display
    capture runs on macOS, Blind spots **refuses to show** and says why in
    the popover.
- **Other apps on macOS 15+**:
  - Because macOS 15+ ScreenCaptureKit ignores `NSWindow.sharingType = .none`,
    another app capturing the whole screen (Zoom, Discord screen share, OBS,
    QuickTime) _will_ see the Blind spots outline while it is visible. Stated
    plainly in the popover tooltip and on the owner's Live page.

#### Windows

- Every Blind spots `HWND` calls
  `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` **before** its
  first `ShowWindow(hwnd, SW_SHOWNOACTIVATE)` (same order as
  `ring_light/windows.rs:230` and `windows_capture_outline.rs:308`).
- If `SetWindowDisplayAffinity` fails, the window is destroyed immediately
  and never shown (fail-closed).
- On Windows 10 2004+ / Windows 11 (Videorc's GPUI floor is Windows 11),
  `WDA_EXCLUDEFROMCAPTURE` excludes the window from Desktop Duplication,
  Windows Graphics Capture, GDI (`gdigrab`), and other capture apps too,
  showing what is behind it cleanly.
- Single-window capture is not native on Windows today; if added later,
  `WDA_EXCLUDEFROMCAPTURE` still keeps the overlay out.

#### Linux (PR #3338 analysis)

PR #3338 (`feat/notes-hidden-linux`) hides Notes on **KDE Plasma 6.6+** and
**Hyprland 0.51+**. Blind spots cannot simply copy both:

| Desktop                                           | How PR #3338 hides Notes                                                                                                                                      | Works for Blind spots?           | Why                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **KDE Plasma 6.6+ (Wayland)**                     | KWin script (`org.kde.kwin.Scripting`) sets `window.excludeFromCapture = true` before first draw; confirmed by script heartbeat + Plasma 6.7+ `getWindowInfo` | **Yes — in B7, after lab check** | KWin genuinely **omits** the window and shows what is behind it (`InItsPlace::Nothing`). Two items must be verified in the isolated KWin 6.6+ lab before shipping B7: (1) matching our `LayerShellV1Window` (namespace `"videorc-blind-spots"`, `pid`) in KWin scripting and confirming `excludeFromCapture = true` works on layer-shell surfaces, and (2) matching `PortalGrant.(position, size)` to the right `wl_output` under fractional scaling (125%, 150%). The layer surface stays transparent until `Exclusion::Hidden(InItsPlace::Nothing)` is confirmed; if `Exclusion::Exposed` arrives, it clears immediately. |
| **Hyprland 0.51+ (Wayland)**                      | `windowrule` + `dispatch setprop` with `no_screen_share` + `no_anim`                                                                                          | **No — unavailable**             | Hyprland replaces `no_screen_share` windows (and `layerrule = no_screen_share` surfaces) with an **opaque black box** (`InItsPlace::BlackBox`) in captures. A full-screen transparent layer would black out the whole screen; even a tight box around the camera would burn a black hole into the Screen ISO file, leave black corners around circle/rounded/cutout/green-screen cameras, and put a black rectangle onto a vertical stream. Blind spots stays unavailable on Hyprland with an honest explanation until Hyprland omits excluded surfaces instead of painting black (or `wayland-protocols` !450/!554 lands). |
| **GNOME (Mutter), Sway, X11, older KDE/Hyprland** | Cannot hide (`Exclusion::Exposed`); Notes stays usable with a red warning banner because you can put it on another monitor                                    | **No — unavailable**             | Blind spots _must_ sit on top of the captured screen. Showing it unhidden would burn the outline into viewers' video. GNOME Mutter also lacks `zwlr_layer_shell_v1`. Blind spots stays disabled with the plain line: _"Your desktop can't hide an overlay from recordings without covering your screen, so Blind spots isn't available here."_                                                                                                                                                                                                                                                                              |

### 5. When it goes away

| Situation                                                                                                                                                  | Behaviour                                                                                                                                                                                                                                                        |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Not recording and not live (idle)**                                                                                                                      | Hidden by default (except a 2 s confirmation flash when first toggled on, or when the user triggers Peek, and only if a screen capture is live and exclusion is confirmed)                                                                                       |
| **Camera off / hidden / no camera** (`source_visibility.camera == false`, `camera_id == None`, voice-only take #3289, or camera source `visible == false`) | Backend clears state on that tick and emits `blindSpots.changed`; panel clears on the next app event                                                                                                                                                             |
| **Camera temporarily unavailable/reconnecting** while visible in the scene                                                                                 | Stays up while the compositor draws the unavailable-camera box (`compositor.rs:14850`), because that box still covers the screen for viewers                                                                                                                     |
| **Camera-only scene** (`CameraOnly`, `VerticalCameraOnly`) or test-pattern-only scene                                                                      | Backend clears on that tick; panel clears on the next app event (`base_source_index` is `None` or `TestPattern`)                                                                                                                                                 |
| **Non-overlapping layout** (`SideBySide`, `VerticalCameraTop`, `VerticalCameraBottom`, `VerticalSplit`, or Freeform camera moved off the screen)           | Empty intersection $\implies$ nothing drawn                                                                                                                                                                                                                      |
| **Screen hidden (`Hide screen`)** (`screen_privacy.view().hidden == true`)                                                                                 | Backend clears on that tick; panel clears on the next app event; returns when Show restores live screen                                                                                                                                                          |
| **Takeover on air** (image, video, or countdown takeover, `active_image_source.is_some()`)                                                                 | Backend clears on that tick; panel clears on the next app event while the takeover covers the canvas                                                                                                                                                             |
| **Performance check running** (`benchmark == true`)                                                                                                        | Clears until the check finishes                                                                                                                                                                                                                                  |
| **Scene switch with a glide** (`SceneTransition`, plan 269)                                                                                                | Never chases 60 fps intermediate glide positions. Gliding _out_ of a screen+camera scene: fades out immediately (150 ms). Gliding _between_ screen+camera scenes: fades out on start and fades in at the settled target (or cuts immediately with Reduce Motion) |
| **macOS single window minimized, hidden, closed, or on another Space**                                                                                     | `lookup_window_rect` / `window_presence` sees it gone $\implies$ hides immediately; returns when window is back on screen                                                                                                                                        |
| **Display unplugged or rearranged**                                                                                                                        | Screen observer re-reads displays; hides if captured display disappeared, repositions if moved/scaled                                                                                                                                                            |
| **Capture exclusion lost / legacy FFmpeg capture**                                                                                                         | Immediately sets opacity `0.0` (fail-closed) and shows status line in popover                                                                                                                                                                                    |
| **Main window closed / Videorc quits**                                                                                                                     | Tears down panels/`HWND`s immediately (`Drop`), never leaves an orphan outline                                                                                                                                                                                   |

### 6. Cost (performance budget)

| State                                                      | Backend work                                                                                        | App / UI work                                                                                                                                                                                                                                                       | Target budget                                                                              |
| ---------------------------------------------------------- | --------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| **Blind spots off**                                        | Zero (one bool check before tick math)                                                              | Zero (no windows, no monitors, no timers)                                                                                                                                                                                                                           | **0.0 ms, 0 bytes, 0 wakeups** — `pnpm perf:gpui` identical to baseline                    |
| **On, steady state** (whole display, no Focus zoom motion) | Recomputes only on scene/layout/session/privacy/size change; emits nothing when equal within `1e-4` | **0 redraws/sec.** macOS: `CAShapeLayer` held by WindowServer GPU, 0 timers. Windows: per-box tight `HWND` (`~480×270` ≈ 0.5 MB vs 33 MB full-screen!) held by DWM, 0 redraws, one 2 s `SetWindowPos` topmost check (no paint). Linux B7: GPUI paints only on event | **< 0.1 % CPU**, **0 extra wakeups/sec** on macOS/Linux (0.5/s on Windows topmost restack) |
| **On, Focus zoom moving** (450 ms ease or active pan)      | Throttled to **≤ 20 Hz** (50 ms interval), plus immediate final emit when zoom settles              | macOS: `CAShapeLayer` path update (< 0.2 ms). Windows: tight-box SDF DIB + `UpdateLayeredWindow` (< 1 ms). Drops back to 0 Hz as soon as pointer enters Focus zoom's still zone                                                                                     | **< 0.5 % CPU** only while actively panning; 0 when still                                  |
| **On, macOS single-window capture**                        | Same steady-state backend                                                                           | 250 ms `kCGWindowBounds` check (`WINDOW_BOUNDS_REFRESH`) only while Blind spots is showing for a window capture; redraws only when bounds actually change                                                                                                           | **< 0.2 % CPU**                                                                            |
| **On, near-pointer mode (if chosen / B8)**                 | None                                                                                                | macOS: event-driven `NSEvent` mouse-moved monitors (0 wakeups when mouse still; flips opacity only on boundary crossing). Windows: 50 ms `GetCursorPos` poll only while active                                                                                      | **< 0.1 % CPU**                                                                            |

Windows bitmap drawing uses a ~50-line pure SDF rasterizer in
`videorc-app-core::blind_spots::raster` (same zero-dependency pattern as
`ring_light::geometry::band_coverage`), so `apps/videorc` adds **zero new
crates** and zero binary-size growth (plan 280 Part B). macOS adds only two
existing-crate Cargo features in `apps/videorc/Cargo.toml`: `"CAShapeLayer"`
on `objc2-quartz-core` and `"CGPath"` on `objc2-core-graphics`. Note also
that Windows Desktop Duplication can flag the full screen as dirty when an
excluded layered window presents (observed in Phosphor PR #13); because our
Windows presenter performs zero `UpdateLayeredWindow` calls while the scene
is steady, steady-state captures (and Leak guard's dirty-region hints in
plan 282) see zero extra dirty flags, and during Focus zoom updates are
already capped at ≤ 20 Hz.

## Platforms

| Capability                                          | macOS                                                                                         | Windows                                          | Linux KDE Plasma 6.6+ (Wayland)                     | Linux Hyprland 0.51+               | Linux GNOME / Sway / X11               |
| --------------------------------------------------- | --------------------------------------------------------------------------------------------- | ------------------------------------------------ | --------------------------------------------------- | ---------------------------------- | -------------------------------------- |
| Whole display outline                               | **v1 (B2)**                                                                                   | **v1 (B3)**                                      | **Later (B7)**                                      | Unavailable (black box in capture) | Unavailable (cannot hide from capture) |
| Single window outline                               | **v1 (B2)** (`fit_into_frame` inverse + `kCGWindowBounds`)                                    | n/a (no native window capture)                   | Unavailable (portal gives no window position)       | Unavailable                        | Unavailable                            |
| Hidden from Videorc recordings/streams/Clips/ISO    | Yes (ScreenCaptureKit filter + arming + PR #3329 gate; single window excluded by capture API) | Yes (`WDA_EXCLUDEFROMCAPTURE` before first show) | Yes (KWin `excludeFromCapture`, verified in B7 lab) | No (paints black box)              | No                                     |
| Hidden from other capture apps (Zoom, OBS, Discord) | **No on macOS 15+** (ScreenCaptureKit ignores `sharingType`)                                  | Yes (`WDA_EXCLUDEFROMCAPTURE`)                   | Yes (KWin hides from all screencasts)               | n/a                                | n/a                                    |
| Multi-monitor + Retina / mixed DPI                  | **v1 (B2)**                                                                                   | **v1 (B3)**                                      | **Later (B7)** (when portal gives `position`)       | n/a                                | n/a                                    |
| Focus zoom tracking                                 | **v1 (B1–B2)**                                                                                | **v1 (B1, B3)**                                  | **Later (B7)**                                      | n/a                                | n/a                                    |
| Vertical 9:16 blind spots                           | **Later (B6)**                                                                                | **Later (B6)**                                   | **Later (B6+B7)**                                   | n/a                                | n/a                                    |

## Privacy and honesty (what it can miss)

Blind spots is a **visual helper**, never a privacy shield. Copy in the app
and docs must never say "protects" or "guarantees nothing is covered".

Honest limits:

1. **Green screen and AI cutout cameras**: Blind spots outlines the camera's
   box (trimmed by `ChromaKeyEdges` if set), not the live moving outline of
   your head and shoulders. Viewers can see through the transparent edges of
   your cutout even though they sit inside the dashed box.
2. **Other apps capturing your screen on macOS 15+**: Videorc's own
   recordings, streams, and Clips never include the outline, but another app
   sharing your whole display (Zoom, Discord, OBS, QuickTime) _will_ see it
   on macOS 15 and later because Apple's ScreenCaptureKit ignores
   `NSWindow.sharingType = .none`.
3. **Single-window occlusion (macOS)**: If you share one window and drag
   another app's window on top of it, the outline stays at topmost level
   above the covering window until you move it away (checking full z-order
   occlusion of foreign windows on every tick is too expensive). Viewers
   still only see the shared window.
4. **Focus zoom lag during fast motion**: While Focus zoom is actively
   panning, the outline updates at up to 20 Hz (~50 ms step), then snaps to
   the exact settled position the instant zoom stops.
5. **Scene glides**: During a 250–600 ms scene glide, the outline fades out
   rather than chasing every intermediate frame, and reappears at the
   settled spot.
6. **Cropped-off screen edges (Fill / Freeform crop / vertical Fill)**:
   In v1, Blind spots shows what your **camera** covers inside the visible
   screen picture, not the outer strips cut off by Fill or Freeform crop
   (an optional "Out of frame" crop guide is left to B8).
7. **Linux coverage**: Unavailable on Hyprland (black box), GNOME, Sway,
   X11, and Plasma < 6.6. Even on Plasma 6.6+, single-window shares have no
   position from the portal, and multi-monitor shares without a portal
   `position` cannot be placed safely.
8. **Near-pointer mode (if chosen)**: Misses keyboard scrolling and terminal
   output that moves under your camera without moving the mouse, and cannot
   run on Linux Wayland.

## Risks and unknowns

- **AppKit vs Quartz Y-flip on multi-monitor Macs**: Secondary displays
  positioned above, below, or with different heights than the primary
  display are a classic source of inverted-Y bugs. Mitigation: keep panel
  drawing in display-local coordinates inside an `NSPanel` framed to
  `MacScreen.frame` for whole displays, and write explicit uneven-height
  multi-monitor unit tests for single-window global-to-AppKit conversion,
  plus a real two-monitor Mac check in B4.
- **macOS 15+ ScreenCaptureKit late frames when toggled on mid-recording**:
  Mitigation: double barrier — B2 holds `layer.opacity = 0.0` until
  `matchedProtectedWindowIds` + 100 ms settle, AND PR #3329's
  `CaptureFilterGate` holds frames whenever any protected window isn't yet
  in the active filter. Proven by `smoke:blind-spots-capture` with a
  negative control that fails if the smoke can't detect a leaked outline.
- **Windows D3D11 vs CPU bridge parity**: Windows recordings take
  `windows_d3d11_session.rs` (not `compositor.rs`'s loop), and
  `windows_d3d11_compositor.rs:990` has its own `f32` `source_fit` without
  `pan`. Mitigation: leave `windows_d3d11_compositor.rs` untouched in B1 so
  no Windows render pixels move, call the shared blind-spots publisher from
  both `compositor.rs` and `windows_d3d11_session.rs:1353`, and add a
  cross-path parity unit test comparing `scene_geometry::source_fit` against
  `windows_d3d11_compositor::source_fit` across all presets, odd sizes, and
  Fit/Fill camera boxes (`<= 1 px`).
- **Windows `HWND` topmost z-order under full-screen apps / taskbar**:
  Clicking the taskbar can raise it over a `WS_EX_TOPMOST` window.
  Mitigation: reuse `windows_capture_outline.rs`'s 2 s `SetWindowPos(
HWND_TOPMOST, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` check (zero
  bitmap redraw).
- **KWin `LayerShellV1Window` + `excludeFromCapture` (B7)**: KWin's
  `Window` base class owns `excludeFromCapture`, and PR #3338 proved it for
  `XdgToplevelWindow` (Notes), **not** yet for `LayerShellV1Window`.
  Mitigation: B7 starts with an isolated KWin 6.6+ lab probe; if KWin does
  not expose or honour `excludeFromCapture` on layer-shell surfaces, B7
  either stops honestly or falls back to a frameless `XdgToplevelWindow`
  only if KWin can keep it click-through and on top without stealing focus.
- **Visual fatigue / distraction**: An overly loud outline can annoy
  creators during long streams. Mitigation: thin dual-stroke hairline with
  no fill by default, off while idle, instant toggle in the Studio foot row
  and via shortcut.

## Out of scope

- Drawing an "Out of frame" shaded curtain around Fill/crop edges in v1
  (considered for B8).
- Real-time person-silhouette outlining for cutout/green-screen cameras.
- Outlining banners or HTML overlays before non-transparent alpha-bounds
  extraction exists.
- Talk-show guest outlines (proven non-overlapping in `guests/layout.rs`).
- Phone remote, Stream Deck, or Agent MCP intents for Blind spots (can be
  added later with allowlist entries).
- The retired Electron app.

## Owner decisions

The owner answered all four questions on the plan's Live page on 2026-12-22,
each with the recommended choice.

| #   | Question (tag)                 | Owner's answer                     | What it means for the slices                                                                                                                                                                                                                                    |
| --- | ------------------------------ | ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | How the outline looks (`Q445`) | **Dashed hairline + corners**      | B2a and B3 draw a crisp 1.5 pt dual-stroke dashed outline with 14 pt L-shaped corner brackets (dashed circle / rounded outline for Circle / Rounded camera masks), zero interior fill, and a small muted `Camera` corner tag when the box is at least 120×80 pt |
| D2  | When it appears (`Q445a`)      | **Always while recording or live** | Active automatically while recording or streaming (remembered across launches in `ui-local.json`, off while idle except a 2 s confirmation flash on toggle-on and an optional unset-by-default Peek shortcut in B2b); near-pointer reveal stays deferred to B8  |
| D3  | First-version scope (`Q445b`)  | **Cameras only**                   | v1 (B1, B2a, B2b, B3, B4) outlines every visible `Camera` source above the screen (single camera today and multi-camera under plan 279); Chat & Avatar overlays follow in B5 and vertical 9:16 simulcast in B6                                                  |
| D4  | Free or Premium (`Q445c`)      | **Free**                           | No entitlement gate in any slice; 100% local with zero cloud cost, matching Ring light, Focus zoom, Notes, and Multi-camera                                                                                                                                     |

## Slices

Battle order (size: **Small**, **Medium**, **Large**; risky ones marked).

### First version (v1) — smallest useful release

1. **B1 — Shared pure geometry & backend event** (none). **Medium**.
   Pure inverse math, `compositor.rs`'s `f64` `source_fit` extracted into
   `scene_geometry.rs` (with cross-path parity test against Windows D3D11),
   `blindSpots.changed` emitted from both tick choke points, app-core Stage 2
   math + SDF rasterizer + state machine.
2. **B2a — macOS native presenter, capture exclusion & capture smoke**
   (B1, **PR #3329 merged**). **Medium**, **risky** (capture exclusion).
   `NSPanel` + `CAShapeLayer`, `WindowRole::BlindSpots`, arming invisible +
   PR #3329 `CaptureFilterGate`, single-window tracking, solid-block marker
   capture smoke with negative control.
3. **B2b — Studio control, popover, shortcuts & persistence** (B2a).
   **Small**. Shared across platforms: Studio foot-row toggle + popover,
   ⌘K entries, unset-by-default shortcut, `ui-local.json` persistence, and
   honest status copy.
4. **B3 — Windows native presenter & capture exclusion** (B1, B2b).
   **Small**. Per-box tight layered `HWND`s, `WDA_EXCLUDEFROMCAPTURE` before
   first show, pure SDF rasterizer from B1, Windows solid-block capture
   smoke with negative control.
5. **B4 — Verification, perf gate & real-Mac eyes-on sign-off** (B2b, B3).
   **Small**. Full capture smokes with negative controls, `pnpm perf:gpui`,
   and the manual Mac checklist below.

### Later slices (after v1 proves itself)

6. **B5 — Persistent overlays: Chat box & Avatar/Buddy** (B1–B3). **Small**.
   Maps active `overlay_layout.chat` and `overlay_layout.buddy` rects
   through Stage 1 behind an opt-in popover toggle.
7. **B6 — Vertical 9:16 simulcast blind spots** (B1–B3). **Small**.
   Maps the active `simulcast` leg's camera onto the real screen with a
   distinct finer dash and `"9:16"` corner tag.
8. **B7 — Linux on KDE Plasma 6.6+** (B1–B2b, **PR #3338 merged**).
   **Medium**, **risky** (KWin layer-shell exclusion & portal monitor
   matching). Isolated KWin 6.6+ lab proof first, then Wayland layer-shell
   presenter + KWin exclusion confirmation; Hyprland/GNOME/Sway/X11 stay
   honestly unavailable.
9. **B8 — Extra display modes (Near-pointer reveal, Peek key, Out-of-frame
   crop guide)** (B2b, B3). **Small**. Adds optional pointer-proximity mode
   on macOS/Windows and an optional faint frame for Fill/crop edges if
   requested.

---

### Slice B1 — Shared pure geometry & backend event

**Goal:** The backend computes exact blind-spot shapes in captured-frame
fractions for every scene, layout, crop, Fit/Fill, background stage, Focus
zoom, and multi-camera arrangement, and emits `blindSpots.changed` only on
change, with zero cost when off.
**Size:** Medium.
**Depends on:** none.
**Touches:**

- `crates/videorc-backend/src/scene_geometry.rs`: extract `compositor.rs`'s
  `f64` `SourceFit` and `source_fit` here (zero behaviour change on CPU/Metal;
  leave `windows_d3d11_compositor.rs:990` untouched in B1 and pin parity via
  unit test).
- `crates/videorc-backend/src/blind_spots.rs` (new, pure): Stage 1 inverse
  mapping (`blind_spots_for_leg`, including `mirror_x` dual),
  `unfit_from_frame` (inverse of `focus_zoom_pointer::fit_into_frame`),
  diff/epsilon deduplication (`1e-4`), Focus zoom 20 Hz throttle, and clear
  rules (idle, camera off, camera-only, Hide screen, takeover, benchmark,
  active glide).
- `crates/videorc-backend/src/compositor.rs`: `CompositorRuntime` bool
  `blind_spots_enabled`, helper `publish_blind_spots_if_changed`, called
  right after `apply_focus_zoom_for_tick` and inside
  `focus_zoomed_render_edit` (so `windows_d3d11_session.rs:1353` shares the
  exact same publisher).
- `crates/videorc-protocol/src/lib.rs` & `crates/videorc-backend/src/main.rs`:
  `BlindSpotsState`, `BlindSpotRegion` (source-fraction clipped rect +
  unclipped rect + `SceneMask` + `BlindSpotKind` + `OutputLeg`),
  `blindSpots.setEnabled` RPC, `blindSpots.changed` event.
- `crates/videorc-app-core/src/blind_spots/` (new, pure): Stage 2
  source-fraction $\to$ screen/window coordinate math (macOS AppKit Y-flip
  including uneven-height multi-monitor, Windows physical pixels, Linux
  portal monitor match), pure SDF pixel rasterizer (`raster.rs` for
  Windows), state machine (`state.rs`: Off / Armed / Visible / Paused /
  Unavailable, fail-closed exclusion transitions, Peek timer).

**Done when (unit & CI tests that can fail):**

- Pure geometry test for **every** `LayoutPreset` (`ScreenCamera`,
  `ScreenOnly`, `CameraOnly`, `SideBySide`, `VerticalScreenCamera`,
  `VerticalCameraTop`, `VerticalCameraBottom`, `VerticalSplit`,
  `VerticalScreenOnly`, `VerticalCameraOnly`): exact bounds checked;
  non-overlapping and screen-less presets return empty.
- Aspect mismatch tests: 16:10 (`1512×982`) and 21:9 (`3440×1440`) on
  16:9 (`1920×1080`) under both Fit (clipped pillarbox overhang) and Fill
  (inward-shifted cropped screen).
- Freeform screen crop, `BackgroundStage` (20% visibility), camera dragged
  partially off-canvas, camera z-ordered _behind_ screen (returns empty),
  and two cameras above screen (plan 279 readiness: returns two regions).
- **Cross-path Windows D3D11 parity test**: compares `scene_geometry::source_fit`
  against `windows_d3d11_compositor::source_fit` on every preset, odd canvas
  and source dimensions, and Fit/Fill camera boxes ($B_{\text{cam}}$),
  pinning any rounding difference within `<= 1 px`.
- Focus zoom tests at 2× centre and 2× corner-clamped: region shrinks to
  half size inside zoomed crop.
- **Round-trip property test**: every generated blind-spot corner fed back
  into `point_canvas_mapping` (with `mirror_x` both false and true) lands
  within `<= 1.0` canvas pixel of the camera's clipped canvas corner across
  all presets, crops, Fit/Fill, and zoom levels.
- `unfit_from_frame(fit_into_frame(p, win, frame), win, frame) == p`
  round-trip test for wider, taller, and matching resized macOS windows.
- Multi-monitor & scaling tests: macOS 2× + 1× uneven-height vertical &
  horizontal stacks (AppKit Y-flip against primary screen height); Windows
  negative-origin left monitor at 150% + primary at 100%.
- Lifecycle & clear tests: idle, camera off, camera-only, Hide screen,
  takeover, benchmark, glide-out, exclusion lost $\implies$ cleared;
  disabled $\implies$ zero events emitted.
- Pure SDF rasterizer tests: interior pixels alpha `0`, stroke pixels
  non-zero with dark outer halo + light inner core, circle and rounded
  corners symmetric.
- `cargo fmt --check --all`, `cargo clippy` (debug & release), `cargo test`
  green.

**Prove it:** All unit tests green in CI on Linux, macOS, and Windows.
**Out of scope:** Native OS windows (B2a, B3), Studio UI (B2b), overlays
(B5), vertical simulcast UI (B6).

---

### Slice B2a — macOS native presenter, capture exclusion & capture smoke

**Goal:** Working macOS native overlay presenter (whole displays,
multi-monitor, Retina, single-window capture), guaranteed absent from
Videorc's own recordings/streams/Clips/ISO, verified by a leak-catching
capture smoke.
**Size:** Medium (**risky**: capture exclusion).
**Depends on:** B1, **PR #3329 merged** (hard dependency for fail-closed
exclusion across display switches, Space changes, wake, and filter
rebuilds).
**Touches:**

- `crates/videorc-app-core/src/desktop/capture_protection.rs`: add
  `WindowRole::BlindSpots` (`smoke_marker` `#20b2aa`,
  `window_in_capture_filter` returns `true` on `"darwin"`).
- `apps/videorc/Cargo.toml`: add `"CAShapeLayer"` to `objc2-quartz-core`
  and `"CGPath"` to `objc2-core-graphics`.
- `apps/videorc/src/blind_spots/mod.rs` & `macos.rs` (new): native
  `NSPanel` + `CAShapeLayer` presenter (dashed dual-stroke outline + corner
  brackets, clipped to display/window picture rect, `setContentsScale`),
  `HideFromStream::register_native("blind-spots", number,
WindowRole::BlindSpots, cx)`, arming invisible at `opacity = 0.0` until
  `matchedProtectedWindowIds` + 100 ms settle (backed by PR #3329's
  `CaptureFilterGate`), single-window 250 ms `kCGWindowBounds` follower,
  legacy FFmpeg refusal, `Presentation::Invisible` for unattended smokes,
  debug marker mode `VIDEORC_BLIND_SPOTS_MARKER=1` (draws a **solid filled
  block of at least 24×24 px** in `#20b2aa` inside the blind spot so 4:2:0
  H.264 chroma subsampling can never wash out a thin dashed hairline), and
  negative control `VIDEORC_BLIND_SPOTS_NO_EXCLUSION=1`.
- `scripts/smoke-blind-spots-capture-app.mjs` & `package.json`
  (`pnpm smoke:blind-spots-capture`): automated real-screen capture smoke
  (attended with explicit screen arg on macOS, modeled on
  `smoke:notes-capture` and `smoke:ring-light-capture`).

**Done when (unit & CI tests that can fail):**

- `capture_protection` tests: `WindowRole::BlindSpots` has a unique marker,
  is in the macOS filter only, and never collides with Notes or Ring light.
- App-core controller tests with fake presenter: panel stays at opacity 0
  while arming, turns visible only after `matchedProtectedWindowIds` + 100 ms
  settle, clears on the next event if exclusion drops, shows immediately for
  macOS single-window capture, refuses legacy FFmpeg display capture, tears
  down on main window close.
- Smoke read-back verifies `ignoresMouseEvents == true`,
  `nonactivatingPanel == true`, `canBecomeKey == false`, `isKey == false`,
  `hasShadow == false`, `sharingType == "none"`.
- `pnpm smoke:blind-spots-capture` (uses the same solid `>= 24×24 px`
  `#20b2aa` marker block and calibrated YUV/RGB tolerance matcher in both
  passes, scanning **every single frame** around the mid-recording toggle-on,
  never sparse samples):
  - Pass 1 (protected, including toggling Blind spots ON mid-recording):
    **0 matched frames** across the entire recording.
  - Pass 2 (negative control, `VIDEORC_BLIND_SPOTS_NO_EXCLUSION=1`):
    detects the marker block in **>= 10 frames** (proves Pass 1 is genuinely
    testing exclusion, not a broken draw or overly tight colour match).
- `cargo fmt`, `cargo clippy` (debug & release), desktop unit tests green.

**Prove it:** `pnpm smoke:blind-spots-capture` green on a Mac (both passes
logged), plus `pnpm smoke:recording-studio` unchanged.
**Out of scope:** Studio UI & shortcuts (B2b), Windows presenter (B3),
Linux (B7), Chat/Avatar (B5), vertical 9:16 (B6).

---

### Slice B2b — Studio control, popover, shortcuts & persistence

**Goal:** The creator can turn Blind spots on/off, peek at it, read honest
status when unavailable/paused, and have their preference remembered across
launches (auto-showing on the next recording or stream).
**Size:** Small.
**Depends on:** B2a.
**Touches:**

- `apps/videorc/src/screens/studio/mod.rs` & `apps/videorc/src/blind_spots/ui.rs`:
  Studio foot-row toggle + caret popover (Peek button, honest status copy,
  macOS 15+ other-app capture note), kit components only (`videorc-design`).
- `crates/videorc-app-core/src/desktop/global_shortcuts.rs` &
  `apps/videorc/src/screens/command_palette/mod.rs`: ⌘K entries ("Toggle
  Blind spots", "Peek Blind spots") and unset-by-default global shortcuts.
- `ui-local.json` persistence for the Blind spots preference.
- `CONTEXT.md` & `docs/ui-copy.md` (plain words: never "protects").

**Done when:** App-core view-model tests for toggle, remembered preference,
Peek timer, unavailable/paused copy, and shortcut registration (no duplicate
conflicts); design & lint checks green.
**Prove it:** Owner checks the Studio control and popover on a Mac.
**Out of scope:** Windows presenter (B3), overlays (B5), vertical 9:16 (B6).

---

### Slice B3 — Windows native presenter & capture exclusion

**Goal:** Working end-to-end Blind spots on Windows (whole displays,
multi-monitor, mixed DPI, D3D11 media path and CPU bridge), excluded from
every capture via `WDA_EXCLUDEFROMCAPTURE`.
**Size:** Small.
**Depends on:** B1, B2b (reuses Studio control and `blind_spots/mod.rs`).
**Touches:**

- `apps/videorc/src/blind_spots/windows.rs` (new): one tight `WS_POPUP`
  layered `HWND` per blind-spot region (`WS_EX_LAYERED | WS_EX_TRANSPARENT |
WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`),
  `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` before first
  `ShowWindow` (fail-closed: destroy if refused), premultiplied BGRA DIB
  filled from `videorc_app_core::blind_spots::raster`, `UpdateLayeredWindow`,
  `WM_NCHITTEST -> HTTRANSPARENT`, `WM_MOUSEACTIVATE -> MA_NOACTIVATE`,
  `WM_DISPLAYCHANGE` reposition, 2 s `HWND_TOPMOST` restack (no repaint),
  debug solid-block marker (`>= 24×24 px`, `#20b2aa`) and negative control.
- Windows capture smoke test (automated DXGI Desktop Duplication check with
  protected pass + negative control using the same solid-block marker and
  tolerance matcher across every frame, modeled on
  `windows_capture_outline::tests::the_capture_outline_never_reaches_the_recording`).

**Done when (unit & CI tests that can fail):**

- Windows CI compile & unit tests green.
- Presenter read-back verifies `WS_EX_LAYERED`, `WS_EX_TRANSPARENT`,
  `WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_TOPMOST`, and
  `GetWindowDisplayAffinity == WDA_EXCLUDEFROMCAPTURE`.
- Windows capture smoke: protected pass detects **0 matched frames**;
  negative control without `WDA_EXCLUDEFROMCAPTURE` detects the marker block
  in **>= 10 frames**.

**Prove it:** Windows capture smoke green on a Windows 11 box (both D3D11
media path and CPU bridge), plus `pnpm perf:gpui` within budget.
**Out of scope:** Single-window capture on Windows (not native in Videorc
today).

---

### Slice B4 — Verification, perf gate & real-Mac sign-off

**Goal:** Prove v1 end to end on real hardware before merging out of draft
and before starting B5–B8.
**Size:** Small.
**Depends on:** B2b, B3.
**Steps:**

1. Run `pnpm smoke:blind-spots-capture` on Mac and Windows (protected +
   negative control).
2. Run `pnpm perf:gpui` on Mac and Windows:
   - Blind spots off vs baseline (0 regression).
   - Blind spots on, steady state (within plan 280 budgets, 0 extra redraws).
   - Blind spots on during Focus zoom pan (within budget).
3. Run the manual Mac eyes-on checklist below with a real camera and real
   apps.

**Manual Mac check (eyes-on):**

1. **Pixel accuracy (Fit & Fill):** Put a bright coloured window border or
   line of text right along the inner and outer edges of the Blind spots
   outline on a Retina 16:10 display. Record 5 s in **Fit** mode and 5 s in
   **Fill** mode. Play back both recordings: the border/text sits within
   ~2 px of the camera's edge, and the outline appears in **0 frames**.
2. **Camera shapes:** Repeat with **Circle** and **Rounded** camera shapes;
   verify crisp 2× strokes and matching curvature.
3. **Second monitor:** Move the shared screen to an external 1× or 2×
   display (try side-by-side and stacked arrangements). Verify the outline
   lands on the shared display at the exact spot, not shifted or Y-flipped.
4. **Single-window capture:** Share one app window; drag and resize it;
   verify the outline follows it, clips cleanly if resized, and never
   appears in the recording.
5. **Focus zoom:** Trigger Focus zoom (2×), move the pointer around, verify
   the outline tracks into the zoomed region and stops updating when still.
6. **Click-through & focus:** Click buttons, select text, scroll, and type
   directly _inside_ the outline — zero dropped clicks, zero focus theft,
   zero cursor flicker.
7. **Going away:** Switch to Camera-only, press Hide screen, play a
   takeover, and stop recording — outline disappears immediately each time.
8. **Comfort on light & dark apps:** Look at the outline over a white
   browser page and a dark terminal over a 5-minute test take; confirm it is
   readable without feeling distracting.

**Done when:** All smokes green, `pnpm perf:gpui` within budget, and the
owner signs off on the Mac check.

---

### Slice B5 — Persistent overlays: Chat box & Avatar/Buddy (later)

**Goal:** Optionally outline persistent on-stream overlays (Chat box and
Avatar/Buddy) alongside the camera.
**Size:** Small.
**Depends on:** B1–B3.
**Touches:** `blind_spots.rs` (feed active `overlay_layout.chat` and
`overlay_layout.buddy` rects gated by `OverlayLegPlan` for the active
output), `BlindSpotKind::Chat` / `BlindSpotKind::Avatar`, popover toggle
("Also outline chat and avatar", off by default), subtle label pills
(`Chat`, `Avatar`).
**Done when:** Unit tests verify Chat and Avatar rects map cleanly onto the
real screen only when enabled on the active output (e.g. a stream-only chat
box does not outline during a local-only recording); hidden when off.
**Prove it:** Record with Chat + Avatar enabled on recording; verify both
outlines align with the recorded overlays and appear in 0 frames.

---

### Slice B6 — Vertical 9:16 simulcast blind spots (later)

**Goal:** When vertical streaming is armed/live, show where the 9:16
output's camera covers your horizontal screen.
**Size:** Small.
**Depends on:** B1–B3.
**Touches:** `blind_spots.rs` (run Stage 1 on the `simulcast` snapshot too,
tagged `OutputLeg::Vertical`), macOS & Windows presenters (distinct finer
dash + tiny `"9:16"` tag), popover toggle ("Show vertical output", on by
default when vertical simulcast is running).
**Done when:** Unit tests for `VerticalScreenCamera` (both Fill and Fit)
and `VerticalCameraTop` (non-overlapping $\implies$ empty); round-trip test
against `point_canvas_mapping` on the 9:16 canvas.
**Prove it:** Arm vertical simulcast with `VerticalScreenCamera` (Fill) and
check that the `"9:16"` box sits over the middle strip of the horizontal
screen where the vertical camera lands, and is absent from both horizontal
and vertical recordings.

---

### Slice B7 — Linux on KDE Plasma 6.6+ (later)

**Goal:** Support Blind spots on Linux KDE Plasma 6.6+ Wayland with
confirmed capture exclusion, while keeping Hyprland, GNOME, Sway, and X11
honestly unavailable.
**Size:** Medium (**risky**: KWin layer-shell exclusion & portal monitor
matching).
**Depends on:** B1–B2, PR #3338 merged.
**Steps:**

1. **Isolated KWin 6.6+ lab spike first (go/no-go):** Verify that KWin's
   `org.kde.kwin.Scripting` sees our `LayerShellV1Window` (namespace
   `"videorc-blind-spots"`, matching `pid`) in `workspace.windowAdded`, sets
   `excludeFromCapture = true`, omits it cleanly (`InItsPlace::Nothing`) in
   PipeWire ScreenCast frames, and works under 100%, 125%, and 150%
   fractional scaling. If KWin refuses `excludeFromCapture` on layer-shell
   surfaces, stop and document the blocker rather than shipping an exposed
   overlay.
2. **Linux presenter (`apps/videorc/src/blind_spots/linux.rs`):** GPUI
   `WindowKind::LayerShell` (`Layer::Overlay`, `exclusive_zone: -1`,
   `KeyboardInteractivity::None`, empty input region) matched to the shared
   monitor via `PortalGrant.(position, size)`, wired to PR #3338's
   `HiddenWindow` thread. Stays transparent until
   `Exclusion::Hidden(InItsPlace::Nothing)` is confirmed; clears immediately
   on `Exclusion::Exposed`.
3. **Explicit refusal on all other Linux desktops:** Hyprland (`BlackBox`),
   GNOME, Sway, X11, Plasma < 6.6 report `Unavailable` with a plain-English
   reason.

**Done when:** Isolated KWin 6.6+ lab smoke passes (0 marker pixels in
protected pass, > 0 in negative control, click-through confirmed, 125%
fractional scale aligned); Hyprland/GNOME/Sway/X11 unit tests return
`Unavailable` and never open a window.
**Prove it:** `pnpm smoke:blind-spots-capture` in the isolated KWin 6.6+
lab on Warchief (never the owner's live desktop session).

---

### Slice B8 — Extra display modes (later)

**Goal:** Optional visibility modes if creators ask for them after v1:
near-pointer reveal (macOS/Windows), dedicated Peek behaviour, and an
optional faint "Out of frame" crop boundary for Fill/Freeform-cropped
screens.
**Size:** Small.
**Depends on:** B2, B3.
**Touches:** macOS `NSEvent` mouse-moved monitors (reusing
`ring_light/macos.rs:766`), Windows 50 ms `GetCursorPos` timer (only while
active in near-pointer mode), optional crop-rect pass from Stage 1's
`fit.source_x/y/width/height`.
**Done when:** Unit tests for proximity hysteresis (40 pt enter, 150 ms in,
400 ms out) and crop-rect bounds; Wayland hides near-pointer mode with an
honest reason.
**Prove it:** Manual check on Mac and Windows, `pnpm perf:gpui` unchanged
when steady.

## Review changes

Cross-model review by the Opus planner of Leak guard (`S4z:P7998:G7u20`,
2026-12-22, NEEDS CHANGES). Every finding was verified against `origin/main`
(`0c94bb2b0`) and folded in:

| #   | Severity    | Finding                                                                                                                                                                                        | Change                                                                                                                                                                                                                  |
| --- | ----------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | High        | Rule 1 fail-closed on macOS does not hold without PR #3329: display switches, Space changes, wake, or filter rebuilds capture unexcluded frames before `preview.screen.status` reaches the app | Made **PR #3329 a hard dependency of B2a** (Status, Rule 1, Section 4, B2a)                                                                                                                                             |
| 2   | Medium      | B1 is Medium, not Small, and merging `windows_d3d11_compositor.rs:990`'s `f32` `source_fit` into `compositor.rs`'s `f64` one is a live render-path change                                      | Raised B1 size to **Medium**; extracted only `compositor.rs`'s `f64` `source_fit` into `scene_geometry.rs`, left `windows_d3d11_compositor.rs` untouched in B1                                                          |
| 3   | Medium      | Camera box $B_{\text{cam}}$ under `CameraFit::Fit` may round differently on Windows D3D11 vs CPU                                                                                               | Added cross-path parity unit test comparing `scene_geometry::source_fit` vs `windows_d3d11_compositor::source_fit` across presets, odd sizes, and Fit/Fill camera boxes (`<= 1 px`)                                     |
| 4   | Medium      | A 1.5 pt dashed line can be washed out by 4:2:0 H.264 chroma subsampling, letting the smoke pass while leaking                                                                                 | Marker mode draws a **solid filled block `>= 24×24 px`** in `#20b2aa`, matched with calibrated tolerance across **every frame** around toggle-on; negative control must match in `>= 10` frames using the same detector |
| 5   | Medium      | B2 packs too much work for Medium (native presenter, single-window tracking, arming, Studio UI, shortcuts, persistence, smoke)                                                                 | Split B2 into **B2a** (macOS presenter, capture exclusion & smoke — Medium, risky) and **B2b** (Studio control, popover, shortcuts & persistence — Small)                                                               |
| 6   | Low         | "Clears immediately on the same tick" crosses IPC to the app process                                                                                                                           | Clarified: backend clears state on that tick and emits `blindSpots.changed`; panel clears on the next app event                                                                                                         |
| 7   | Low         | `point_canvas_mapping` supports `mirror_x` while Stage 1 omitted it                                                                                                                            | Noted `scene_blit_options` sets `mirror_x = false` for Screen/Window and included `mirror_x` inversion in the pure Stage 1 helper + round-trip test                                                                     |
| 8   | Low         | Remembered toggle auto-draws on the next recording without a press                                                                                                                             | Stated plainly on the owner's Live page                                                                                                                                                                                 |
| —   | Shared note | Windows Desktop Duplication may flag the whole screen dirty when an excluded overlay presents (`Phosphor#13`)                                                                                  | Noted in Section 6 (Cost): steady state performs 0 `UpdateLayeredWindow` calls, so no extra dirty flags; Focus zoom already capped at ≤ 20 Hz                                                                           |

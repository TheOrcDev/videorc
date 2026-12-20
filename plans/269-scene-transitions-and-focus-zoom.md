# Plan 269: Smooth scene transitions and Focus zoom

> **Executor instructions**: work the slices in order. Each slice names its
> "Done when" check. PRs are drafts until their batch is done; one PR per
> area (`AGENTS.md` batching rules apply). No app runs inside a slice: the
> app proof is S8, one build and one smoke on main after the merges.

## Status

- **Asked by** the owner on 2026-12-20 (Q374, one of three picked feature
  ideas): "plan out properly these features, execute and open prs". The idea:
  animated transitions between scenes where boxes glide to their new place
  (a move transition), and a hotkey, Focus zoom, that smoothly zooms the
  program into the pointer for code and UI demos.
- **State:** PLANNED 2026-12-20. S1, S2, S4 and S5 built the same day in
  draft PR 3254 (branch `feat/269-scene-transitions-focus-zoom`), unit
  gates green, no app run. S3, S6 and S7 planned, not built; S8 after the
  merge.
- **Base:** `origin/main` `578f12c3a` (2026-12-20).
- **Route:** Orchestrator, then Implementation with UI/Product Design, fit 8,
  Claude Hub Opus. Review by Neon (cross-model).
- **Builds on** the 0.9.63 scene motion (memory "Scene transitions"; #238 to
  #244): one eased glide derived per tick at the compositor's snapshot choke
  point, before the Metal/CPU/D3D11 split, so every output draws the same
  geometry by construction; capture geometry is layout-invariant, so a scene
  change never re-opens a capture. This plan keeps both rules and adds no
  new capture session.

## The user problem

1. **Scene changes feel like hard cuts.** The glide exists but is off by
   default (owner call 2026-08-20, after the 0.9.64 glitches that 0.9.65
   fixed), it is one speed, and the vertical stream still cuts while the
   horizontal one glides. With two cameras, or a screen and a window, a box
   can glide from the wrong predecessor.
2. **Code and UI are unreadable on stream.** A 1440p or 5K screen squeezed
   into a 1080p stream turns 13 px code into mush. Streamers today zoom with
   macOS accessibility zoom (which zooms their own screen too) or cut to a
   pre-cropped scene. Screen Studio, Tella and OBS's zoom-to-mouse scripts
   show what people want: one key, the stream eases in on the pointer,
   follows it calmly, one key out.

## What exists today (reused)

| Piece                                                                                                                              | Where                                                                        | Reused for                                                           |
| ---------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| Scene motion: `SceneTransition`, `scene_with_transition`, `next_scene_transition`, `snapshot_with_transition`, `ease_in_out_cubic` | `crates/videorc-backend/src/compositor.rs`                                   | S4 extends it; S1 adds Focus zoom beside it at the same choke point  |
| Full-transform lerp incl. the four crops                                                                                           | `lerp_scene_transform`                                                       | Focus zoom is a crop, so it glides with a scene change for free      |
| `transition_ms` on `CompositorSceneUpdateParams` and the scene commit                                                              | `videorc-protocol`, `scene_switch.rs` (`SCENE_TRANSITION_MS = 320`)          | S5 sends the chosen speed in the same field; no protocol change      |
| "Animate scene changes" (`settings.animateSceneChanges`)                                                                           | `studio/settings.rs`, Scene page `layout.rs` (P511), Settings → General link | S5 turns it into the Scene transition row                            |
| Crops drawn on every render path (Metal, CPU, Windows D3D11 via `source_render_edit`)                                              | compositor                                                                   | Focus zoom needs no shader work                                      |
| Global shortcuts: `GlobalShortcutsConfig`, `GPUI_ACTIONS`, `StudioActions`                                                         | `desktop/global_shortcuts.rs`, `apps/videorc/src/app/hotkeys.rs`             | S1 adds `focus-zoom-toggle` the way plan 263 R5 added the ring light |
| Ring light's foot-row toggle, popover and status-bar chip                                                                          | `apps/videorc/src/ring_light/ui.rs`                                          | S2 copies its shape for Focus zoom                                   |
| Off-stream key HUD (plan 231 D20)                                                                                                  | scene key path                                                               | S2, only if the owner says yes (D11)                                 |
| Separate source recordings build their own full-frame source                                                                       | `source_iso_snapshot`                                                        | The Screen file stays unzoomed by construction (D10)                 |

**New:** the Focus zoom state machine and pointer follow (pure, in a new
`crates/videorc-backend/src/focus_zoom.rs`), a pointer sampler per platform
(`focus_zoom_pointer.rs`), the `compositor.focusZoom.set` RPC and its status,
the `focus-zoom-toggle` action, the Studio control, and the transition
speed.

## What the user sees

### Focus zoom

- **The key.** Settings → Shortcuts lists "Focus zoom in or out" with
  ⌃⌥Z (D3). Press it while coding: over 450 ms the screen (or window) box
  eases in to 2× centred on the pointer. The camera, banners, captions and
  the background stay where they are (D2). Move the pointer: the view
  follows calmly; small moves inside the middle of the view don't pan it, so
  typing and small clicks hold still. Press again: it eases back out.
- **Everywhere at once.** The Preview, the recording, every stream leg,
  Clips and Videorc Camera show the same zoom, because it is applied once
  at the compositor choke point. The Screen file of separate source
  recordings stays the whole screen (D10), so an editor can zoom later.
- **The Studio control** (S2), under the Preview in the stage's foot row
  next to Ring light: a **Zoom** toggle (pressed on the chrome plate while
  zoomed) with its key chip in the tooltip, and a caret, **Focus zoom
  settings**, that opens a 320 px popover below it:
  - **Zoom** — a toggle group: 1.5×, 2×, 3× (default 2×).
  - **Follow** — a toggle group: Calm, Tight (Calm: a wide still zone and a
    slow follow; Tight: the pointer stays near the centre).
  - The honest line when it can't run: "Focus zoom needs a screen or window
    in the scene." or, on Linux Wayland, "Wayland doesn't share where the
    pointer is, so Focus zoom isn't available here yet."
- **Status bar**: a "Zoom 2×" chip only while zoomed, on every page; a
  click opens the same popover. Nothing toasts: the Preview is the
  confirmation.
- **⌘K**: "Focus zoom in", "Focus zoom out", "Focus zoom settings".
- **Off-stream**: when the key fires with no Videorc window in front, the
  plan 231 D20 HUD may show "Focus zoom · 2×" for 900 ms, left out of
  every capture (D11; not built until answered).
- **Rules** the user can feel: a scene change with Focus zoom on keeps the
  zoom if the new scene shows a screen or window, gliding with the move;
  otherwise it ends. Hide screen eases the zoom out (the hidden still is
  never zoomed into). Pointer off the captured display: the view holds where
  it was. Reduce Motion: the zoom cuts in and out, and follows without easing.

### Move transitions

- **Scene page → Layout**: "Animate scene changes" stays the switch (Move
  on, Cut off; its name and role are what the parity proof and Settings →
  General's link use), and while it is on a **Speed** row sits under it: a
  segmented control Quick, Smooth, Slow (200, 320, 500 ms; default Smooth),
  "How long a scene change takes to glide into place." (Changed while
  building S5 from a Cut | Move picker: same behaviour, nothing renamed.)
- Boxes glide to their new place on **both** the horizontal and the
  vertical stream (S4). A box matches its predecessor by its source first,
  then by kind (camera to camera, screen to screen), so with two cameras
  each glides to its own place.
- The default stays **Cut** until the owner checks the glide by eye (D7):
  the owner turned it off on 2026-08-20.

## How it works

### Focus zoom in the compositor (S1)

- **Request vs. animation.** `CompositorRuntime` holds the request:
  `FocusZoomRequest { on, level, follow, generation }`, set by the RPC. The
  render loop holds the animator (`FocusZoomAnimator`, local state like
  `live_sources`): the current level, the eased start, the smoothed centre,
  the last tick time. The request reaches the loop through
  `CompositorRenderCache` (nonblocking refresh, as the scene does); the
  animator never takes the runtime lock.
- **Per tick**, after `snapshot_with_transition` and before the editor draft
  and the Metal/CPU split: if the animator's level is above 1, find the base
  capture source (the first visible Screen or Window source; never Camera or
  TestPattern), and replace its crop with the zoomed crop. The vertical
  (simulcast) snapshot gets the same normalized centre and level against its
  own base source, so both legs zoom to the same place. One function,
  `apply_focus_zoom(snapshot, &frame) -> snapshot`, called for both.
- **The crop.** In source fractions, the visible area is
  `V = [cl, 1 - cr] × [ct, 1 - cb]` (the user's own crop). At level `z` the
  zoomed area has `V.size / z` and is centred on the pointer, clamped inside
  `V`, so the edge of the screen never shows past its crop and the box's
  aspect is unchanged (Fill and Fit both hold).
- **Easing.** Level eases with `ease_in_out_cubic` over 450 ms in and out
  (no overshoot; the design's nothing-bounces rule). The centre follows the
  pointer with a dead zone (Calm: the middle 60 % of the view; Tight: 20 %)
  and a frame-rate-independent exponential follow (Calm τ 220 ms, Tight τ
  90 ms). All pure functions with `Duration` inputs, unit-tested.
- **Pointer sampling** (`focus_zoom_pointer.rs`), only while the animator is
  above 1× or the request is on, once per tick:
  - macOS: `CGEventCreate(NULL)` + `CGEventGetLocation` (global points, no
    permission); the display's `CGDisplayBounds(display_id)` from the
    selected source; a window's bounds from `CGWindowListCopyWindowInfo`
    (`kCGWindowBounds`), looked up at most 4× a second (cached between),
    so a window lookup costs a fraction of a millisecond a few times a
    second. Normalized to the captured content.
  - Windows (S6): `GetCursorPos` against the DXGI output's desktop rect or
    `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`, both physical
    pixels (per-monitor DPI aware).
  - Linux (S6): X11 `XQueryPointer` (x11rb 0.13, already used by the app and
    `videorc-preview`; new for the backend). Wayland: unavailable with the
    reason above; the portal's metadata cursor mode is S7's question.
  - A debug-only override, `test.focusZoom.pointer { x, y }` (refused in
    packaged builds, like the other `test.*` RPCs), pins the pointer for
    tests and the S8 smoke.
- **RPC** `compositor.focusZoom.set { on, level?, follow? }` → `{ on, level,
follow, available, unavailableReason? }`; `compositor.status` carries the
  same `focusZoom` object. Refused (`available: false`) when the scene shows
  no screen or window, while the screen is hidden (it turns off), and on a
  benchmark scene. `level` is clamped to 1.25…4.
- **No capture change in S1.** The capture stays at its planned size, so a
  2× zoom of a 1080p output upscales a 960×540 area: readable, a little
  soft. S3 makes it sharp.
- **The Screen file.** The ISO legs are derived from the snapshot before
  Focus zoom is applied, so they never see it.

### Sharp zoom (S3)

`choose_preview_dimensions` caps the screen capture at the output size.
With "Sharp zoom" (D6) the cap becomes `min(native, 2 × output, 3840×2160)`
for a display or window capture. The size is decided by the setting, never
by the key, so pressing the key never re-opens a capture (the
layout-invariant rule). Changing the setting re-plans the capture once,
through the plan 213 F2 path a display resolution change already uses.
Gate: `pnpm perf:gpui` before and after (recording CPU, GPU and the
compositor tick at 1080p60 and 4K30) and `pnpm smoke:recording-matrix`.

### Move transitions (S4, S5)

- `update_compositor_simulcast_scene` (compositor.rs) installs the vertical
  snapshot with no transition. S4 gives the simulcast scene its own
  `SceneTransition`, built by the same `next_scene_transition` from the
  vertical leg's previous effective scene, with the same `transition_ms`,
  applied with `snapshot_with_transition` where the stream leg reads
  `simulcast_snapshot`.
- `scene_with_transition` matches the predecessor by `source.id` first (the
  same source in both scenes), then by motion family, and never hands one
  predecessor to two targets.
- S5 adds `sceneTransitionMs` (200, 320 or 500) beside
  `animateSceneChanges` in the Studio settings; `scene_switch.rs` sends it
  as `transitionMs` (default 320). No protocol or backend change: the
  backend already clamps to 1000.

### App (S1, S2)

- `videorc-app-core`: `Studio::set_focus_zoom(on)`, `toggle_focus_zoom()`,
  the Focus zoom fields in the Studio snapshot from the RPC answers, and the
  `focusZoom` Studio settings (`level`, `follow`), persisted like the ring
  light's.
- `apps/videorc`: `focus-zoom-toggle` in `GPUI_ACTIONS`, `supported()` and
  `StudioActions::run`; the foot-row control and the status-bar chip in a
  new `apps/videorc/src/focus_zoom/ui.rs` (copying `ring_light/ui.rs`'s
  shape); ⌘K entries in the command palette. Kit components only (Button,
  Popover, ToggleGroup, StatusBarAction); no kit change, so no videorc-ui
  twin PR.

## Platforms

|                    | macOS  | Windows                                                                        | Linux X11          | Linux Wayland                                                       |
| ------------------ | ------ | ------------------------------------------------------------------------------ | ------------------ | ------------------------------------------------------------------- |
| Move transitions   | S4/S5  | S4/S5 (D3D11 reads `source_render_edit`, which already applies the transition) | S4/S5              | S4/S5                                                               |
| Focus zoom pointer | S1     | S6                                                                             | S6                 | unavailable, honest line (S7 explores the portal's cursor metadata) |
| Global key         | Carbon | `RegisterHotKey`                                                               | X11                | portal GlobalShortcuts                                              |
| Sharp zoom         | S3     | S3 (WGC size)                                                                  | S3 (PipeWire size) | S3                                                                  |

## Risks and unknowns

- **Preview smoothness.** Focus zoom adds one syscall and a few float ops
  per tick, only while zoomed or easing; nothing at all otherwise. The
  window bounds lookup runs at most 4× a second. Measure with `pnpm
perf:gpui` in S8.
- **Soft zoom until S3.** S1 upscales the captured area; S3 is the fix.
- **Sharp zoom cost (S3).** A 4K capture of a 5K display raises GPU and
  memory bandwidth for every session that has Sharp zoom on, zoomed or not.
  Gated by the perf bench; the default is the owner's (D6).
- **The pointer drawn into the capture** (`include_cursor`): zoomed, the
  pointer is drawn bigger. That is what people expect from a zoom; no
  change.
- **Window capture with `scales_to_fit`**: the window's content is fitted
  into the capture with its aspect kept; the normalization must use the
  fitted rect, not the frame. Unit-tested with letterboxed cases.
- **Multiple displays with different scales**: CG points vs. capture pixels;
  normalization is in points against `CGDisplayBounds`, so scale cancels.
- **Wayland** cannot tell an app where the pointer is. Honest line, no
  fallback to the centre (a zoom to the centre would look broken).
- **Mid-glide commits**: a scene change during a zoom ease must not snap;
  the zoom is applied after the transition, so both compose.

## Out of scope

- Auto-zoom on clicks or typing (Screen Studio's auto mode). A later plan
  once manual zoom is proven.
- Zooming the whole program (camera included) — D2.
- Enter and exit fades (per-source opacity in Metal, CPU and D3D11) and
  exiting boxes that shrink away: S7, planned, not built this round.
- Focus zoom from the phone remote, the Stream Deck and MCP: each needs its
  allowlist entry and leak argument; a follow-up once the RPC settles.
- Talk-show rooms (cloud scene): the room renders in the cloud runner.
- The Electron app (retired for Mac and Linux).

## Owner decisions

Built with the recommended choice where it is reversible; each is a setting
or a constant.

| #   | Question                   | Choices                                                  | Recommended (built)                                                  |
| --- | -------------------------- | -------------------------------------------------------- | -------------------------------------------------------------------- |
| D1  | Name                       | Focus zoom / Zoom to pointer / Spotlight                 | **Focus zoom**                                                       |
| D2  | What zooms                 | The screen or window only / The whole picture            | **Screen or window only**: the camera and banners stay readable      |
| D3  | Default key                | ⌃⌥Z on every platform / Unset, like Ring light           | **⌃⌥Z** (Hide screen also ships a default)                           |
| D4  | Default zoom               | 1.5× / 2× / 3×                                           | **2×**                                                               |
| D5  | Key behaviour              | Press in, press out / Hold to zoom                       | **Press in, press out** (hold is awkward while typing)               |
| D6  | Sharp zoom capture         | On by default / Off by default / Not at all              | **On by default after the perf bench passes** (S3, not built)        |
| D7  | Move transitions default   | Keep Cut (owner call 2026-08-20) / Move for new installs | **Keep Cut** until the owner checks the glide                        |
| D8  | Transition speed           | Quick, Smooth, Slow / One fixed speed                    | **Quick, Smooth, Slow**                                              |
| D9  | Free or Premium            | Free / Premium                                           | **Free** (local, no cloud cost)                                      |
| D10 | Screen file                | Stays the whole screen / Zoomed like the recording       | **Whole screen**                                                     |
| D11 | Off-stream HUD for the key | Show "Focus zoom · 2×" for 900 ms / Nothing              | **Show it** (plan 231 D20 says nothing else chips; asked, not built) |

## Slices

Battle order:

1. S1 Focus zoom by key, macOS (none)
2. S2 Focus zoom controls in the Studio (S1)
3. S3 Sharp zoom capture (S1)
4. S4 Move transitions on both legs (none)
5. S5 Scene transition picker and speed (S4)
6. S6 Focus zoom pointer on Windows and Linux X11 (S1)
7. S7 Enter and exit fades, Wayland pointer (S4, S6) — later
8. S8 One build and one smoke on main (all merged)

## Slice S1 — Focus zoom by key, macOS

**Goal:** pressing ⌃⌥Z eases the screen or window into 2× around the
pointer on every output, and again eases it out.
**Depends on:** none.
**Touches:** `crates/videorc-backend/src/focus_zoom.rs` (new, pure),
`focus_zoom_pointer.rs` (new, macOS sampler), `compositor.rs` (request on
the runtime, animator in the render loop, `apply_focus_zoom` after
`snapshot_with_transition`), `main.rs` (the RPC and the debug pointer
override), `videorc-protocol` (`FocusZoomParams`, `FocusZoomStatus`),
`videorc-app-core` (`desktop/global_shortcuts.rs`, `studio`),
`apps/videorc/src/app/hotkeys.rs`, `CONTEXT.md` (glossary).
**Steps:**

1. Pure `focus_zoom.rs`: `zoom_crop(visible, centre, level)`,
   `follow_centre(current, pointer, view, follow, dt)`, `ease_level(...)`,
   `FocusZoomAnimator::tick(request, pointer, now) -> Option<FocusZoomFrame>`.
2. macOS sampler: pointer in points, display bounds, cached window bounds;
   normalized into the captured content.
3. Runtime request + cache field; render loop applies the frame to the
   primary and simulcast snapshots; the ISO path untouched.
4. `compositor.focusZoom.set` and `test.focusZoom.pointer` (debug only);
   `focusZoom` in `compositor.status`; off on Hide screen.
5. `focus-zoom-toggle` in `GPUI_ACTIONS` with its label "Focus zoom in or
   out" and default ⌃⌥Z; `StudioActions::run` calls
   `studio.toggle_focus_zoom()`.
   **Done when:** `cargo test -p videorc-backend --bin videorc-backend focus_zoom`
   passes (crop clamping at each edge, aspect kept, dead zone holds, follow is
   frame-rate independent at 30 and 60 fps, ease reaches 1× exactly, a
   benchmark scene and a hidden screen refuse), the compositor test shows the
   primary and the vertical snapshot get the same zoom and the ISO snapshot
   none, the RPC test round-trips, and the global-shortcut tests list the new
   action with its default key; fmt and clippy clean.
   **Out of scope:** UI beyond Settings → Shortcuts' automatic row; Windows,
   Linux; capture size.

## Slice S2 — Focus zoom controls in the Studio

**Goal:** the Zoom toggle and its settings popover under the Preview, the
status-bar chip, and ⌘K.
**Depends on:** S1.
**Touches:** `apps/videorc/src/focus_zoom/` (new `ui.rs`, `mod.rs`), the
Studio stage foot row and status bar in `apps/videorc/src/app/shell.rs`
(one call each, next to Ring light), the command palette, the app-core
`focusZoom` settings.
**Steps:**

1. Settings fields `focusZoom.level` and `focusZoom.follow`, read by the
   RPC call.
2. The foot-row toggle and caret, the popover (Zoom, Follow, the honest
   line), the chip while zoomed, the ⌘K entries.
3. Copy constants in one place with tests for the words.
   **Done when:** unit tests for the view model (label "Zoom 2×", the
   unavailable lines, the level and follow round-trip through settings) pass;
   `pnpm test:scripts` design guards pass; clippy on `apps/videorc` clean.
   **Out of scope:** the off-stream HUD (D11), remote and MCP.

## Slice S3 — Sharp zoom capture

**Goal:** a 2× zoom stays sharp on a Retina or 4K display.
**Depends on:** S1.
**Touches:** `preview_screen.rs` (`choose_preview_dimensions` and the
re-plan), the Windows and Linux capture size, the setting.
**Done when:** unit tests pin the new cap; `pnpm perf:gpui` before and
after within the plan 261 budgets; `pnpm smoke:recording-matrix` and
`pnpm smoke:recording-studio` green on the Mac.
**Out of scope:** changing capture size on a key press (never).

## Slice S4 — Move transitions on both legs

**Goal:** the vertical stream glides with the horizontal one, and each box
glides from its own predecessor.
**Depends on:** none.
**Touches:** `compositor.rs` (`scene_with_transition` matching; a
`simulcast_transition` beside `scene_transition`, installed where the
simulcast scene is installed and applied where the stream leg reads it).
**Done when:** compositor tests: two cameras swap places and each glides
from its own old rect; one predecessor is never used twice; a vertical-leg
install with `transition_ms` glides and without it carries an active glide
forward; the existing transition tests stay green.
**Out of scope:** fades (S7).

## Slice S5 — Scene transition picker and speed

**Goal:** a Speed (Quick, Smooth, Slow) under Animate scene changes on the
Scene page, sent with every scene commit and every vertical-leg request.
**Depends on:** S4.
**Touches:** `crates/videorc-app-core/src/studio/settings.rs`
(`sceneTransitionMs`), `scene_switch.rs` (send it), the Scene page Layout
section (`apps/videorc/src/screens/scene/layout.rs`, `model.rs`).
**Done when:** app-core tests: Cut sends no `transitionMs`, Move sends the
chosen speed, an unknown stored speed falls back to 320; the Scene page
model test shows the row; clippy clean.
**Out of scope:** changing the default (D7).

## Slice S6 — Focus zoom pointer on Windows and Linux X11

**Goal:** Focus zoom follows the pointer on Windows and on Linux X11.
**Depends on:** S1.
**Touches:** `focus_zoom_pointer.rs` (`cfg(windows)`, `cfg(linux)`), the
backend's Linux dependencies (x11rb), the Wayland unavailable reason.
**Done when:** the Windows CI job and the Linux CI job compile and run the
normalization tests; a Windows box and ogre by-eye check after S8.
**Out of scope:** Wayland pointer.

## Slice S7 — Enter and exit fades; Wayland pointer (later)

**Goal:** a box that enters fades and grows in, one that leaves fades out;
explore the portal's metadata cursor mode for Wayland.
**Depends on:** S4, S6.
**Done when:** per-source opacity draws the same on Metal, CPU and D3D11
(pixel tests), `pnpm smoke:recording-studio` green.
**Out of scope:** everything else.

## Slice S8 — One build and one smoke on main

**Goal:** prove the merged work in the real app once.
**Depends on:** S1, S2, S4, S5 merged.
**Steps:** build the GPUI app from main; `pnpm smoke:live-layout-switch-recording`
(already sends `transitionMs` on every switch), `pnpm smoke:recording-studio`;
a scripted Focus zoom check: debug app, test-pattern screen,
`test.focusZoom.pointer` at a corner, `compositor.focusZoom.set on`, record
3 s, ffprobe the artifact and compare a frame's corner pattern scale to the
unzoomed frame; `pnpm perf:gpui` zoomed and not.
**Done when:** all green, and the owner checks the glide and the zoom by eye
(Move on, a two-scene switch, ⌃⌥Z over code).

# Plan 263: Ring light, a screen-edge light for the streamer's face

> **Executor instructions**: this is a plan. Nothing here is built yet. Work
> the slices in [Slices](#slices) in order, one PR each (the repo's batching
> rules in `AGENTS.md` apply: drafts first, push per batch). Each slice has
> its own "Done when". Read [STOP](#stop-conditions) before each slice. The
> [open owner questions](#open-owner-questions) carry a recommended answer.
> Until the owner answers, build to the recommended answer, and keep each
> choice behind one constant or one setting, so a different answer is a
> small change.

## Status

- **Asked by** the owner on 2026-12-14: "I want the "light ring" to have a
  button to put on a screen (or monitor if there is two monitors) to turn on
  light that is going on the edges of monitor only, and we can pin it to stay
  there so it can be like a light ring to our users. plan it out properly
  [...] plan also where to put it in UI etc everything".
- **State:** planned, not started. No "ring light" or "light ring" exists in
  the code on `origin/main` (`git grep -i 'light ring\|ring light'` finds
  nothing; `crates/videorc-preview-ring` is the preview's shared-memory frame
  ring, unrelated).
- **Base:** `origin/main` `7b16b89fd` (2026-12-14).
- **Route:** Orchestrator + UI/Product Design planning, fit 9, Claude Hub
  Opus. Each slice names its own route.
- **Scope:** the GPUI app on macOS first, then Linux. Windows stays on
  Electron for now (plan 262 D18); its path is written down in
  [Windows](#windows-later) and not built here.

## The problem

A streamer at a desk at night is lit by the screen in front of them, often
badly: a dark face, blue light from one side. A physical ring light costs
money and desk space. The screen itself is a large, bright light source
right next to the camera. A bright frame along the edges of the monitor the
camera sits on lights the face evenly, and the middle of the screen stays
usable.

Apple ships the same idea as Edge Light in macOS Tahoe 26.2 (see
[Prior art](#prior-art)), but only on Apple silicon, only while a video call
is running, and only on the built-in display (built-in camera) or the main
display (other cameras). Videorc streamers record and go live outside video
calls, on Linux too, and often with the camera on a second monitor.

## What it is

**Ring light**: a frame of soft white light along the edges of one monitor,
drawn by Videorc over every other app. The middle of the screen is untouched
and every click goes through the light to the app under it. It never shows
in Videorc's own recording, stream, Clips or Preview (macOS; see
[Capture exclusion](#capture-exclusion) for Linux). The streamer picks the
monitor, the brightness, the width and the warmth, and can keep it on after
closing the Studio window.

## User stories

1. As a streamer at night, I turn on the ring light from the Studio, next to
   my camera, and my face is lit in the Preview at once.
2. With two monitors and the camera on the second one, I pick that monitor,
   and the light moves there.
3. I make it warmer or cooler, brighter or dimmer, wider or thinner, and see
   the change on my face in the Preview while I drag.
4. I keep it on while I work in other apps, including full-screen ones, and
   it never blocks a click or a menu.
5. I close the Studio window and the light stays on (Keep on after closing);
   I turn it off from the menu bar icon or my shortcut.
6. My viewers never see the light frame in my screen capture.
7. I can have it turn on when I record or go live, and off when I stop.
8. If I unplug the monitor it is on, it goes off and the Studio tells me;
   when I plug it back in during the same run, it comes back.

## Prior art

- **Apple Edge Light** (macOS Tahoe 26.2, Apple silicon;
  [Apple Support 125934](https://support.apple.com/en-us/125934)). Turned on
  from the Video menu in the menu bar during a video call. Built-in camera:
  shows on the built-in display; Continuity Camera or another external
  camera: shows on the primary display. A brightness slider "adjust[s]
  illumination by changing the width of the effect" and a colour
  temperature slider makes it warmer or cooler. Optional auto-on when a call
  starts in low light (Macs from 2024). "The effect automatically recedes
  from the area around your mouse pointer." What we take: the
  camera-follows-display default, the warmth slider, the pointer recede (as a
  later slice), auto-on as an option. What we add: any monitor, Linux,
  works outside calls, a separate width and brightness, per-edge choice, a
  shortcut, keep on after closing.
- **Videorc's own key HUD** (plan 231 D20): a small click-through,
  non-focusable chip over other apps, left out of every capture, and "if the
  exclusion can't be confirmed, it doesn't show". The ring light reuses its
  route for capture exclusion.
- **Videorc's Windows capture outline**
  (`crates/videorc-backend/src/windows_capture_outline.rs:1-11`,
  `:296-345`): four click-through, topmost, layered edge windows along the
  captured display, each excluded with `WDA_EXCLUDEFROMCAPTURE` before it is
  shown, re-raised every 2 s, repositioned on `WM_DISPLAYCHANGE`. That is the
  ring light's shape on Windows, already proven in this repo.
- **The legacy macOS preview overlay** (`crates/videorc-backend/src/native_preview_host.rs:584-627`):
  a borderless, clear, `setIgnoresMouseEvents(true)`, shadowless window with
  `FullScreenAuxiliary | IgnoresCycle`. The macOS recipe the ring light
  follows, applied to a GPUI window instead of a raw NSWindow.

## UI placement

### Decision (recommended, Q4)

Three surfaces, each with one job, and no new page:

1. **Home: the Studio's Camera row** (inspector, Sources group). A
   **Ring light** trigger sits under the Camera row's Background trigger,
   reading "Ring light · Off" or "Ring light · Studio Display". It opens a
   320 px popover, the same recipe as the Background popover
   (`apps/videorc/src/screens/studio/quick_settings.rs:586-611`: a
   controlled kit `Popover` with `.open`, `.on_open_change`, `.trigger_with`,
   `.content`). The popover holds every control:
   - the **on switch** in its header ("Ring light", `Switch`);
   - **Screen**: a `Select` of the monitors by name, the one with the
     camera marked "Camera";
   - **Brightness**, **Width**, **Warmth**: three kit `Slider`s
     (`crates/videorc-kit/src/slider.rs:38`), Warmth with a warm-to-cool
     track and marks at Warm, Neutral and Cool;
   - **Edges**: a multi-select `ToggleGroup` (Top, Left, Right, Bottom), all
     on by default;
   - **Keep on after closing** (`Switch`), with the line "Turn it off from
     the menu bar or your shortcut." (macOS);
   - **Turn on when I record or go live** (`Switch`, off by default);
   - a quiet line with the shortcut, if one is set, through `ShortcutKeys`,
     and "Set a shortcut" (a kit Button to Settings, Shortcuts) if none is.
     Why here: the light is for the camera, and this row is where the
     streamer already looks at their face and the camera's Background. The
     Preview right above shows the effect while dragging.
2. **While on: a status bar chip.** A `StatusBarHint` "Ring light" beside
   Preview, Notes and Stream Manager (`apps/videorc/src/app/shell.rs:3156-3221`),
   shown only while the light is on, on every page. A click opens the same
   popover anchored to the status bar (the bell's recipe,
   `apps/videorc/src/screens/notifications/render.rs:293-320`). It answers
   "why is my screen glowing" from any page.
3. **macOS menu bar icon, only while the light is on and kept on.** A
   `NSStatusItem` with a lightbulb glyph: Turn off ring light, the Screen
   submenu, Open Videorc. It exists so the light can be turned off when the
   Studio window is closed. It disappears when the light goes off.

Plus the reach every other Studio action has:

- **⌘K**: "Turn on ring light" / "Turn off ring light", "Ring light settings"
  (opens the popover).
- **Global shortcut**: a new action, "Turn the ring light on or off", unset
  by default, set in Settings, Shortcuts
  (`apps/videorc/src/screens/settings/shortcuts.rs:280`).
- **Window menu**: "Ring light" with a check mark
  (`apps/videorc/src/app/menus.rs:364-374`).

### Alternatives

| Placement                                | For                               | Against                                                                                                                                                                                                                |
| ---------------------------------------- | --------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Page toolbar button                      | Always visible                    | Breaks the owner call "The toolbar holds only the page title" (2026-09-23, design skill, Owner calls). Rejected.                                                                                                       |
| Under the Preview, in the dock row       | Next to the picture it changes    | The dock row is the Preview window's own controls (Pop out, Keep on top, `screens/studio/mod.rs:930-1118`). Mixing a light into it muddles what the row is about, and the row is gone while the Preview is popped out. |
| A Settings section only                  | Simple, no Studio change          | Needs four clicks to turn it on mid-stream, and no live feedback from the Preview. Settings has no section today for something operated live.                                                                          |
| Sidekick page                            | "Sidekick helps you look good"    | Sidekick is the Premium helper's page (owner call 2026-11-20). A lighting tool there is hard to find. A Sidekick or agent tool ("turn on the ring light") is a later slice, as a mirror.                               |
| Menu bar icon always (not only while on) | Works with the main window hidden | A permanent menu bar icon is a new app-wide surface the app has never had (no tray today, see below). Only-while-on keeps it to the one case it is needed for.                                                         |

### What "Keep on after closing" means

The owner's "pin it to stay there". The glossary forbids "Pin" as a word
(`CONTEXT.md`: "Keep on top ... _Avoid_: Pin, Always on top, Float"), and
the light is always over other apps anyway, so the switch is named for what
it does.

- **Off (default):** the light is on while Videorc's Studio window is open,
  shown or minimised, over every app. Closing the Studio window turns it off.
- **On:** the light stays on after the Studio window closes, until it is
  turned off from the menu bar icon, the shortcut, ⌘K or the popover, or
  Videorc quits. On macOS the app keeps running when the main window closes
  (`apps/videorc/src/app/exit.rs:151-159`), so this works today. On Linux
  the last window closing quits the app (`apps/videorc/src/main.rs:1528-1535`)
  and there is no tray, so the ring light window must not count as a window
  that keeps the app alive with no way back. On Linux the switch reads "Keep
  on while minimised" instead, and closing the Studio turns it off (Q2).
- **Never across a relaunch** (recommended, Q3): Videorc always starts with
  the light off. A screen that lights up at login is a surprise. The
  settings (screen, brightness, width, warmth, edges) are remembered.

### Words

Feature name **Ring light** (Q1), sentence case. Glossary entry for
`CONTEXT.md`: "**Ring light**: the frame of light Videorc draws along the
edges of one monitor to light the streamer's face. It is never in Videorc's
own capture on macOS. _Avoid_: light ring, edge light, fill light, ring (the
Clips ring is a different thing)." Copy follows `docs/ui-copy.md`.

## Architecture

### One app-side module, one window per lit monitor

- **Model** in `crates/videorc-app-core/src/ring_light/` (pure, tested):
  `RingLightSettings`, the state machine, the Kelvin-to-colour map, the edge
  geometry, the default-screen rule and the display-loss rules. No GPUI.
- **Controller** in `apps/videorc/src/ring_light/` (GPUI): owns zero or one
  ring window, follows the settings, the displays, the session and the exit
  path, and talks to the capture-exclusion route.
- **One borderless, transparent, click-through window covering the whole
  monitor** (including the menu bar and notch area), drawn once per size,
  redrawn only when a setting or the display changes. One window, not four
  edge strips, because the inner corners are rounded and the inner edge is a
  soft falloff, which crosses strip boundaries. The capture filter then
  needs one window id. Four strips stay the fallback where click-through is
  impossible (X11 without XShape).

### State machine

```
Off --turn on--> Arming --exclusion confirmed or not needed--> On
Arming --1 s without confirmation--> On + "shows in your capture" line (Q5)
On --display removed--> Lost(display uuid) --same display back--> Arming
On/Arming --turn off / Studio closed (not kept on) / quit--> Off
any --platform can't draw over other apps--> Unavailable(reason)
```

`Unavailable` carries the reason the popover shows (for example GNOME on
Wayland, below). The popover's switch is disabled with that reason through
the shared disabled-reason primitive, never hidden.

### The draw

- Fill: the warmth colour at the brightness, along each enabled edge, with
  the band's full strength at the screen edge, falling to transparent over
  the inner 40 % of the band, and rounded inner corners (radius = the band
  width).
- Built from GPUI quads with linear gradients for the four edges and four
  corner images rasterised once per size and scale (the kit's Liquid Chrome
  route, design skill "The GPUI flavour"). Never a per-frame loop. Release
  the corner images on resize (plan 261's soak found image leaks when an
  `img(Arc<Image>)` is replaced without releasing its asset).
- Width: 2 % to 15 % of the monitor's short side, default 6 %.
- Brightness: 10 % to 100 % of full white, default 80 %.
- Warmth: 2700 K to 6500 K, default 4500 K, through a pure Kelvin-to-sRGB
  map with tests at 2700, 4500 and 6500 K (6500 K is white).
- Fades: `motion::presence`'s 100 ms fade on show and hide, the one
  overlay burst the design skill allows. Slider changes apply at once (the
  streamer is dragging). Brightness never jumps up by more than half its
  range in under 100 ms, and the controller turns the light on or off at
  most three times in any one second (the WCAG 2.3.1 three-flashes line),
  so a held shortcut or a script cannot strobe it.
- Increase Contrast and the app theme do not change the light: it is light,
  not UI. Night Shift and True Tone still tint it; that is the system's
  choice.
- The light cannot be brighter than the display's white: we never touch the
  backlight. The popover's line under Brightness: "For more light, turn up
  your screen's brightness." An extra-bright mode on XDR displays (EDR
  headroom through a CAMetalLayer) is a later idea, not in this plan.

### Which screen by default

1. If the Studio's camera is the Mac's built-in camera (`BuiltInWideAngleCamera`,
   not Continuity; `crates/videorc-backend/src/camera_capture.rs:845-847`),
   the built-in display, found with `CGDisplayIsBuiltin` (app-side; nothing
   in the repo calls it today).
2. Otherwise the main display (`cx.primary_display()`), as Apple does.
3. Once the streamer picks a screen, that pick (by display uuid) wins.

The Screen picker names monitors with `NSScreen.localizedName` (the app
already reads it, `apps/videorc/src/platform/macos/mod.rs:171-202`) and
marks the default one "Camera". Linux names come from the output name
(Wayland) or RandR (X11); Windows has no names today ("Screen N",
`crates/videorc-app-core/src/studio/remote_screens.rs:9-16`).

### Displays coming and going

- The controller follows `cx.observe_displays` (`DisplayEvent::{Added,
Removed, Changed}`, `patches/gpui-pre/src/app.rs:1865-1873`; the app's
  only user today is `apps/videorc/src/app/remote_keys.rs:71`).
- **Removed** while on: the window closes, the state is `Lost(uuid)`, the
  status chip stays and the popover says "Studio Display was disconnected.
  The ring light comes back when you connect it." No toast (the light going
  out is the confirmation).
- **Added** with the lost uuid in the same run: back through `Arming`.
- **Changed** (resolution, arrangement, scale): resize and redraw.
- Identity is GPUI's `PlatformDisplay::uuid()` (unused today,
  `patches/gpui-pre/src/platform.rs:680`): `CGDisplayCreateUUIDFromDisplayID`
  on macOS, a v5 UUID of the output name on Wayland.
- Clamshell (lid closed): the built-in display is gone, so the rule above
  falls to the main display only if the streamer never picked one;
  otherwise `Lost`.

### macOS

GPUI already gives most of it; the rest is app-side calls on the NSWindow,
through the helpers the app already uses (`ns_window()`,
`apps/videorc/src/platform/macos/mod.rs:228-239`). **No GPUI patch.** The
macOS window code is the unpatched registry crate `gpui-pre-macos`, and a
fourth GPUI patch is a STOP (`Cargo.toml:52-53`).

| Need                            | How                                                                                                                                                                                                                                                                                                  |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| On a chosen monitor             | `WindowOptions.display_id`; bounds are relative to that screen (`gpui-pre-macos` `window.rs:1106-1143`).                                                                                                                                                                                             |
| Over other apps and full screen | `WindowKind::PopUp`: a non-activating `NSPanel` at `NSPopUpWindowLevel` (101) with `CanJoinAllSpaces \| FullScreenAuxiliary` (`window.rs:1096-1099`, `:1311-1320`). Above the menu bar (24) and the Dock (20). App-side: add `Stationary \| IgnoresCycle`, so Mission Control and ⌘` leave it alone. |
| Transparent                     | `WindowBackgroundAppearance::Transparent` (GPUI sets `setOpaque:NO` and a near-clear background, `window.rs:1925-1962`).                                                                                                                                                                             |
| No frame                        | GPUI always makes a Titled window (`window.rs:1088`). App-side: set the style mask to `Borderless` after creation, so AppKit does not keep the frame below the menu bar, and hide the traffic lights.                                                                                                |
| Click-through                   | App-side `setIgnoresMouseEvents(true)`. GPUI has no window-level API; its `set_ignores_mouse` patch is for embedded native views only (`patches/gpui-pre.patch:705-766`).                                                                                                                            |
| No shadow                       | App-side `setHasShadow(false)`.                                                                                                                                                                                                                                                                      |
| Stays when Videorc is in back   | App-side `setHidesOnDeactivate(false)`. An NSPanel hides on deactivate by default and GPUI never turns it off (the app's own note, `platform/macos/mod.rs:340-341`).                                                                                                                                 |
| Never steals focus              | `focus: false` (GPUI orders front without making it key, `window.rs:1370-1375`); the panel is non-activating.                                                                                                                                                                                        |
| Survives closing the Studio     | `close_others` closes every other window when the main one closes (`apps/videorc/src/app/exit.rs:133-139`). It must skip the ring window while Keep on after closing is on, and close it otherwise.                                                                                                  |
| Menu bar icon                   | New app-side `NSStatusItem` through objc2 (no tray exists anywhere in the repo). Its menu actions hop to the GPUI thread.                                                                                                                                                                            |

All of these live behind one new method on the platform trait
(`apps/videorc/src/platform/mod.rs:42-216`), `make_light_overlay(window)`,
with a no-op default, so other platforms say what they can't do.

### Linux

| Session                                         | How                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | Status                    |
| ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------- |
| Wayland, wlroots and KDE (Sway, Hyprland, KWin) | `WindowKind::LayerShell` already in the vendored GPUI (`patches/gpui-pre/src/platform/layer_shell.rs:59-77`): layer `Overlay`, all four anchors, exclusive zone 0, keyboard `None`, `display_id` to the `wl_output`. Click-through with `window.set_input_region(Some(&[]))` (`patches/gpui-pre/src/window.rs:2929-2931`), Wayland-only and implemented.                                                                                                                               | Supported by GPUI today   |
| Wayland, GNOME (Mutter)                         | No layer-shell; a normal window can't stay on top or cover the top bar. `LayerShellNotSupportedError` (`layer_shell.rs:81-83`) maps to `Unavailable("Your desktop doesn't let apps draw over other windows.")`.                                                                                                                                                                                                                                                                        | Unavailable, said plainly |
| X11                                             | `WindowKind::PopUp` is override-redirect with an ARGB visual (`patches/gpui-pre-linux/src/linux/x11/window.rs:519`, `:172-225`). App-side: `_NET_WM_STATE_ABOVE` (helper exists, `apps/videorc/src/platform/linux/mod.rs:158-198`), an empty XShape input region for click-through (add x11rb's `shape` feature to the app's own x11rb, `apps/videorc/Cargo.toml:91`), and RandR monitor rectangles, because GPUI's X11 displays are X screens, not monitors (`x11/display.rs:14-56`). | Needs app-side work       |

If the XShape input region fails, fall back to four edge strips (the Windows
outline's shape), so the middle of the screen still takes clicks.

### Windows (later)

Windows stays on Electron (plan 262 D18). When the ring light comes there,
two routes, both already proven in the repo:

- **Backend, like the capture outline**
  (`crates/videorc-backend/src/windows_capture_outline.rs`): Win32 layered,
  transparent, no-activate, tool, topmost windows with
  `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` set before they show
  (Windows 10 2004 or later;
  [Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)),
  re-raised every 2 s. Works for both the Electron app and the future GPUI
  Windows app, because it lives in the backend.
- **GPUI on Windows**: `PopUp` already gives `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`
  (`gpui-pre-windows` `window.rs:494-495`); the app adds `WS_EX_LAYERED |
WS_EX_TRANSPARENT | WS_EX_NOACTIVATE` and uses its existing
  `SetWindowDisplayAffinity` helper (`apps/videorc/src/platform/windows/mod.rs:516-545`).

Recommended: the backend route, when Windows is in scope. Not in this plan's
slices.

## Capture exclusion

The ring light must never appear in Videorc's own recording, stream, Clips,
Screen file or Preview.

### macOS: Videorc's own capture filter, not `sharingType`

- **`NSWindow.sharingType = .none` is not enough.** On macOS 15 and later,
  ScreenCaptureKit captures windows with sharing type none, and only the
  legacy CoreGraphics capture honours it (reported across
  [tauri#14200](https://github.com/tauri-apps/tauri/issues/14200) and
  [electron#48258](https://github.com/electron/electron/issues/48258); Apple
  documents no replacement). The comment at `apps/videorc/src/app/hide.rs:6-8`
  ("hides it from every capture app") over-promises for the same reason; a
  one-line fix rides with slice R3.
- **What works: the SCK content filter Videorc builds itself.** For display
  capture the backend builds `SCContentFilter::initWithDisplay_excludingWindows`
  with `protected_overlay_windows()`, the window ids the app sent
  (`crates/videorc-backend/src/preview_screen.rs:8039-8045`, `:8969-8986`).
  The app sends them through Hide from stream
  (`apps/videorc/src/app/hide.rs:61-126`, published at
  `apps/videorc/src/main.rs:777-789` to
  `crates/videorc-app-core/src/studio/mod.rs:3144-3180`). The backend
  applies a changed list to a running capture in place, reloading
  `SCShareableContent` first (`preview_screen.rs:5882-5921`, `:8504-8545`).
  Notes already rides this route.
- **The ring light joins it** as a new `WindowRole::RingLight`
  (`crates/videorc-app-core/src/desktop/capture_protection.rs:33-42`), always
  in the filter on macOS (`window_in_capture_filter`, `:125-138`).

### Three gaps to close (slice R3)

1. **Idle capture is not updated.** `set_protected_overlay_window_ids` sends
   a changed list only while the session is Starting, Recording or Live
   (`studio/mod.rs:3158-3168`). Clips keeps a capture running whenever
   Videorc is open, and the Preview always runs one, so a ring light turned
   on while idle would be in the Preview and the Clips buffer until the next
   start. Fix: send the change whenever a screen capture is running, idle
   included, through the same in-place update.
2. **No confirmation comes back.** The backend logs success and sets a
   status message (`SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE`,
   `preview_screen.rs:5897-5905`), but the app can't tell which ids are
   applied. Fix: a field on `PreviewScreenStatus` with the applied ids
   (protocol change; the TS mirror and a protocol fixture follow, and
   `skip_serializing_if` on the `Option`, so an older Electron build reads
   it as absent).
3. **The window must be on screen to be listed.** The backend matches ids
   against on-screen windows only (`preview_screen.rs:8977-8984`,
   `onScreenWindowsOnly = true`). So the ring window is ordered front at
   alpha 0, its id is sent, and it fades in only once the status lists it.
   That is the `Arming` state.

When no Videorc capture shows that monitor (a window source, a different
display, or the screen off), `Arming` needs no confirmation and goes straight
to `On`.

If the confirmation does not come within 1 s, Q5 decides. Recommended: show
the light anyway and say so on the popover and the status chip ("The ring
light shows in your screen capture."), because the light is a lighting tool,
not a privacy promise, and a light that silently refuses to turn on looks
broken. The key HUD fails closed because it is optional; the light is the
whole point.

### What it will still appear in (said in the docs, not hidden)

- **Other apps' captures** on macOS 15+ (Zoom or Meet screen share,
  QuickTime, OBS): there is no public API to hide a window from them. The
  ring light only lights the face of a Videorc stream; in a Zoom screen
  share of that monitor the frame is visible.
- **The talk-show room's screen share** on macOS uses the browser capturer,
  which leaves out only content-protected windows
  (`crates/videorc-app-core/src/studio/room_screen_source.rs:47-61`). Set
  `sharingType = .none` on the ring window too (it helps legacy capturers),
  and note the room share as a known gap.
- **The legacy FFmpeg avfoundation path** (sessions without the encoder
  bridge) grabs the display without the SCK filter
  (`crates/videorc-backend/src/recording.rs:3756-3767`). The bridge is the
  default; the popover says "shows in your capture" when the session runs
  that path.
- **Linux**: the xdg-desktop-portal ScreenCast API has no window exclusion
  (`crates/videorc-backend/src/linux_portal_capture.rs:1-47`), and
  `set_hidden_from_capture` is unsupported (`apps/videorc/src/platform/linux/mod.rs:295-297`).
  A capture of the lit monitor shows the light. The Linux popover says so
  under Screen ("On Linux the ring light shows in a capture of this
  screen."), and suggests a monitor you don't capture.

### Window pickers

The GPUI scene picker already removes every window with Videorc's bundle id
(`crates/videorc-app-core/src/scenes/picker.rs:127-163`), so the ring window
never shows as a source to pick. The backend's own list
(`crates/videorc-backend/src/screen_capture.rs:1811-1830`) would list it;
the protected-id refusal (`preview_screen.rs:1957-1972`) already refuses a
protected window as a source.

## Settings

Device-local, because a display uuid means nothing on another computer: one
`ring-light` entry in `ui-local.json` through `UiLocal`
(`crates/videorc-app-core/src/studio/ui_local.rs:1-14`), with a version
field.

| Key                | Type                            | Default               |
| ------------------ | ------------------------------- | --------------------- |
| `display`          | display uuid or none            | none (the rule above) |
| `brightness`       | 0.10 to 1.00                    | 0.80                  |
| `width`            | 0.02 to 0.15 of the short side  | 0.06                  |
| `warmthKelvin`     | 2700 to 6500                    | 4500                  |
| `edges`            | set of top, left, right, bottom | all four              |
| `keepOnAfterClose` | bool                            | false                 |
| `autoOnSession`    | bool                            | false                 |

The on state itself is never stored (Q3). The global shortcut lives with the
others in `settings.globalShortcuts` as a new fixed action, `ring-light-toggle`
(`crates/videorc-app-core/src/desktop/global_shortcuts.rs:39-49`), unset by
default.

### Auto-on with a session (Q6)

The controller follows `capture::follow`'s `MainCaptureState`
(`apps/videorc/src/app/capture.rs`, wired at `main.rs:515`; the display
sleep guard is the model subscriber, `apps/videorc/src/app/sleep.rs:26-64`).
With `autoOnSession` on: Recording or Streaming turns the light on, and the
session ending turns it off only if auto-on turned it on (a light the
streamer turned on by hand stays on).

## Performance

The light is a static window. GPUI redraws a window only on change, so the
idle cost should be WindowServer compositing one transparent layer. Proof,
not hope: slice R2's "Done when" runs `pnpm perf:gpui` (plan 261's bench)
with the light off and on, idle and recording, and the light must add less
than 0.5 % of a core in the app and nothing visible in WindowServer.

## Risks

| Risk                                                                                      | Mitigation                                                                                                                                                                                                          |
| ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A light that covers the screen blocks clicks                                              | `setIgnoresMouseEvents` / empty input region; a test clicks through it in the smoke (R2). Four-strip fallback where click-through fails.                                                                            |
| The light leaks into the stream                                                           | The SCK filter with a confirmed id (R3), a marker-colour smoke over a recording, a Clips save and the Preview, and honest copy where exclusion is impossible (Linux, other apps).                                   |
| A borderless style mask on a GPUI window breaks GPUI's view setup                         | GPUI already switches to borderless for its own simple full screen (`gpui-pre-macos` `window.rs:636`). R2 starts with a spike; if it breaks, use `setFrame` over the menu bar on a Titled panel and accept the gap. |
| Flashing light (photosensitivity)                                                         | 100 ms fades, no more than three on/off changes a second, no flash mode in v1 (Q8).                                                                                                                                 |
| Camera auto-exposure and white balance fight the light                                    | Expected and fine: the camera adjusts. The popover's Preview above the trigger shows the result while dragging.                                                                                                     |
| The status item and objc2 code are new surface                                            | Small, behind the platform trait, macOS only, appears only while kept on.                                                                                                                                           |
| GNOME Wayland users can't use it                                                          | Said in the popover, with the reason. Not worked around.                                                                                                                                                            |
| macOS display bounds from GPUI have a zero origin (`gpui-pre-macos` `display.rs:114-125`) | The window is placed with `display_id` and screen-relative bounds, which is what GPUI expects; NSScreen gives global frames where needed (`platform/macos/mod.rs:168-202`).                                         |

## Open owner questions

Each has a recommendation; build to it until answered.

- **Q1. Name.** Ring light (recommended; the common word for the thing it
  copies) / Light ring (the owner's words) / Edge light (Apple's word).
- **Q2. What "pin" means.** Keep on after closing: stays on after the Studio
  window closes until turned off from the menu bar, shortcut or quit
  (recommended) / Stays on only while Videorc's window is open, no menu bar
  icon.
- **Q3. Come back on at next launch?** No, always starts off; settings are
  remembered (recommended) / Yes, if it was on when Videorc quit.
- **Q4. Where it lives.** Camera row popover in the Studio, a status bar chip
  while on, and a menu bar icon while kept on (recommended) / A Settings
  section only / A button under the Preview.
- **Q5. When Videorc can't confirm the light is out of its own capture.**
  Show it and say so (recommended) / Don't show it until it can.
- **Q6. Auto-on when recording or live.** Offered, off by default
  (recommended) / On by default / Not offered.
- **Q7. Screens at once.** One screen at a time (recommended) / One or every
  screen.
- **Q8. A "fill the whole screen" mode** (a full white screen for more light).
  Leave out of v1 (recommended: flash risk, blocks the screen) / Include,
  with a fade.
- **Q9. Pointer recede** (the light softens near the pointer, as Apple's
  does). A later slice (recommended) / In the first release.

## Slices

Cut in the `cut-it` shape: one PR each, main green after each, a check that
proves it. R1 to R5 are macOS and ship as one batch (drafts until the batch
is done, `AGENTS.md`). R6 is Linux. R7 and R8 are later.

Rust gates for every Rust slice: `cargo fmt --check --all`, and the crate's
tests on a build slot after the coordinator's GO (backend tests as
`--bin videorc-backend -j 1`). Backend slices add both clippy shapes from
`AGENTS.md` (`cargo clippy -p videorc-backend --all-targets -- -D warnings`
and the `--release` one). UI slices add `pnpm test:scripts` (the GPUI design
guards) and screenshots in dark, light and both Increase Contrast looks,
captured with `screencapture -l <window id>` (never the full screen).

### R1. The model (app-core, no UI). Size S.

`crates/videorc-app-core/src/ring_light/`: settings with defaults and
clamping, the state machine, the Kelvin-to-sRGB map, the edge geometry
(band rectangles and corner radii for a display size, scale and edge set),
the default-screen rule, the display-loss rules, the flash limiter (three
changes a second).
_Done when:_ unit tests cover every transition in the state machine, the
colour at 2700, 4500 and 6500 K, geometry at 1x and 2x with one and four
edges, the default-screen rule with a built-in camera, an external camera
and a stored pick, the lost-and-back case, and the limiter dropping a
fourth toggle in one second. `cargo test -p videorc-app-core ring_light`.
Route: Implementation, fit 8, Opus; review by Neon.

### R2. The macOS light window. Size M.

The controller in `apps/videorc/src/ring_light/`, the `PopUp` window per
the [macOS table](#macos), `make_light_overlay` on the platform trait, the
draw, display follow, `close_others` honouring Keep on after closing, a dev
command (debug builds) to turn it on with given settings, for smokes.
Starts with a one-hour spike on the borderless style mask (Risks).
_Done when:_ on a debug build, the light shows on a chosen display over a
full-screen app and the menu bar; a scripted click in the middle and on the
band reaches the app under it; it never takes focus (the front app stays
front); it survives Videorc going to the back; unplugging a display (or a
simulated display event in a test) closes it; `pnpm perf:gpui` shows less
than 0.5 % of a core added, idle and recording. Screenshots of the light on
a display (`screencapture -l` of a test window under it, never the owner's
screen).
Route: Implementation, fit 9, Opus; review by Neon.

### R3. Out of Videorc's capture (macOS). Size M.

`WindowRole::RingLight` in the capture filter; the idle in-place update;
the applied-ids field on `PreviewScreenStatus` with its TS mirror and
protocol fixture; `Arming` waits for it; the 1 s rule (Q5); the room-share
and legacy-path lines; the `hide.rs:6-8` comment fixed.
_Done when:_ a smoke with the fixture screen source turns the light on in
a marker colour while idle, then records, streams to the local RTMP sink and
saves a Clip, and finds no marker pixels in the recording, the sink, the
Clip or a Preview sample (the key HUD's marker-colour approach, plan 231
S10); the same run with the filter forced off finds them (the check can
fail); backend tests cover the idle update and the status field;
`pnpm smoke:recording-studio` passes (capture exclusion is capture
selection). Never a real camera (`AGENTS.md`, Shared host).
Route: Diagnose/Implementation, fit 9, Opus; review by Neon. Touches the
capture path: high rigour.

### R4. The Studio controls. Size M.

The Camera row trigger and its popover, the status bar chip, ⌘K commands,
the Window menu item, the new lightbulb icon (videorc-ui first, then
`ui:sync --flavour gpui`, design skill "Where components come from"), the
copy, the glossary entry, the design skill's "Where things live" entry.
_Done when:_ every control changes the light on a debug build; the popover
and chip are screenshotted in dark, light and both Increase Contrast looks;
the disabled-with-reason state is screenshotted; `pnpm test:scripts` passes
(design guards); `pnpm ui:check` passes; copy matches `docs/ui-copy.md`.
Route: UI/Product Design, fit 9, Opus; review by Neon.

### R5. Keep on after closing, the menu bar icon, the shortcut, auto-on. Size M.

The `NSStatusItem` (only while on and kept on), `ring-light-toggle` in
`FIXED_ACTIONS`, `hotkeys::supported` and `StudioActions::run` (with the hop
to the GPUI thread), the Settings, Shortcuts row, auto-on from
`MainCaptureState`.
_Done when:_ closing the Studio with Keep on after closing leaves the light
and the menu bar icon; the icon turns it off and goes away; the shortcut
toggles it with the Studio closed; a fourth press in one second does
nothing; auto-on turns it on at Record and off at Stop, and leaves a
hand-turned light on; `pnpm smoke:remote-control` passes (it covers global
shortcuts).
Route: Implementation, fit 8, Opus; review by Neon.

### R6. Linux. Size M to L.

Layer shell on wlroots and KDE, `Unavailable` on GNOME Wayland, X11
override-redirect with `_NET_WM_STATE_ABOVE`, the XShape input region and
RandR monitors (x11rb `shape` and `randr` features in the app), the
four-strip fallback, the Linux copy ("shows in a capture of this screen",
"Keep on while minimised").
_Done when:_ on the ogre lab (fail closed, never the owner's `:0`;
the lab's in-lab X11 recipe), the light shows on a chosen output under Sway
and under X11, a click in the middle reaches the app under it, GNOME
reports the reason, and the `Linux` CI job is green (it is the compile gate
for `cfg(target_os = "linux")`).
Route: Implementation, fit 8, Opus or Neon; the other reviews.

### R7. Later: pointer recede, remote reach. Size M.

The light softens within about 120 px of the pointer (a global
mouse-moved monitor, only while on; no Accessibility grant is needed for
mouse events), and the ring light as a Stream Deck, phone remote and agent
(MCP) intent, with a leak argument for each new intent (`AGENTS.md`).
Owner go needed (Q9).

### R8. Later: Windows.

The backend route under [Windows](#windows-later), when Windows is in scope
(plan 260).

### Size

R1 S, R2 M, R3 M, R4 M, R5 M: the macOS batch is about one week of agent
work with reviews. R6 adds three to four days with lab runs.

## STOP conditions

- A change to `patches/gpui-pre*` or a fourth GPUI patch: stop and ask.
- Any change that makes `sharingType` or the SCK filter apply to a window
  other than the ring light's or the ones it applied to before: stop (Notes
  and the Stream Manager's Hide from stream are promises).
- A capture-exclusion smoke that can't fail (forced-off run finds no
  marker): stop; the check proves nothing.
- Any run that would draw on, capture or click on the owner's real screen
  or open a real camera: stop.
- A design change that bends an owner call (toolbar, a permanent menu bar
  icon, tinted UI): stop and ask.

## Sources

- Code: every `path:line` above, on `origin/main` `7b16b89fd`.
- [Apple Support: Use Edge Light to illuminate your face during video calls](https://support.apple.com/en-us/125934)
- [Microsoft Learn: SetWindowDisplayAffinity](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)
- [tauri-apps/tauri#14200: macOS 15+ ScreenCaptureKit ignores sharingType](https://github.com/tauri-apps/tauri/issues/14200)
- [electron/electron#48258: setContentProtection and ScreenCaptureKit](https://github.com/electron/electron/issues/48258)
- Plan 231 D20 and S10 (the key HUD), plan 261 (the perf bench and image
  release), plan 262 D18 (Windows stays on Electron).

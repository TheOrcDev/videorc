# Plan 263: Ring light, a screen-edge light for the streamer's face

> **Executor instructions**: this is a plan. Nothing here is built yet. Work
> the slices in [Slices](#slices) in order, one PR each (the repo's batching
> rules in `AGENTS.md` apply: drafts first, push per batch). Each slice has
> its own "Done when". Read [STOP](#stop-conditions) before each slice. The
> owner answered every question on 2026-12-14
> ([Owner answers](#owner-answers-2026-12-14)); build to them.

## Status

- **Asked by** the owner on 2026-12-14: "I want the "light ring" to have a
  button to put on a screen (or monitor if there is two monitors) to turn on
  light that is going on the edges of monitor only, and we can pin it to stay
  there so it can be like a light ring to our users. plan it out properly
  [...] plan also where to put it in UI etc everything".
- **Decided** 2026-12-14: the owner answered Q1 to Q9 the same day. Two
  answers differ from the first draft's recommendation: the control goes
  **under the Preview** (not the Camera row), and the light stays on **only
  while Videorc's main window is open** (no keep-on after closing, so no menu
  bar icon).
- **Reviewed** 2026-12-14 by Neon (second read, PR #3111 comment
  `7715525482`, at `743e784ca`) and re-checked (comment `7715817931`, at
  `a6393b030`, five small fixes). Every finding was checked against the code;
  what changed and what was rejected is under
  [Review (Neon, 2026-12-14)](#review-neon-2026-12-14).
- **State:** planned, not started. No "ring light" exists in the code on
  `origin/main` (`crates/videorc-preview-ring` is the preview's frame ring,
  unrelated).
- **Base:** `origin/main` `7b16b89fd` (2026-12-14).
- **Route:** Orchestrator + UI/Product Design planning, fit 9, Claude Hub
  Opus. Each slice names its own route.
- **Scope:** the GPUI app on macOS first, then Linux. Windows stays on
  Electron (plan 262 D18); its path is in [Windows](#windows-later), not
  built here.

## The problem

A streamer at a desk at night is lit by the screen in front of them, often
badly: a dark face, blue light from one side. A physical ring light costs
money and desk space. The screen itself is a large, bright light source right
next to the camera. A bright frame along the edges of the monitor the camera
sits on lights the face evenly, and the middle of the screen stays usable.

Apple ships the idea as Edge Light in macOS Tahoe 26.2
([Prior art](#prior-art)), but only on Apple silicon, only during a video
call, and only on the built-in display (built-in camera) or the main display
(other cameras). Videorc streamers record and go live outside calls, on
Linux too, often with the camera on a second monitor.

## What it is

**Ring light**: a frame of soft white light along the edges of one monitor,
drawn by Videorc over every other app while Videorc's main window is open.
The middle of the screen is untouched and every click goes through the light
to the app under it. It never shows in Videorc's own recording, stream,
Clips or Preview on macOS ([Capture exclusion](#capture-exclusion) for the
limits). The streamer turns it on with one click under the Preview and picks
the monitor, brightness, width and warmth in a popover there.

## User stories

1. As a streamer at night, I click Ring light under the Preview and my face
   is lit in the Preview at once.
2. With two monitors and the camera on the second one, I pick that monitor
   and the light moves there.
3. I make it warmer or cooler, brighter or dimmer, wider or thinner, and see
   my face change in the Preview right above while I drag.
4. I keep it on while I work in other apps, including full-screen ones, and
   it never blocks a click or a menu.
5. My viewers never see the light frame in my screen capture.
6. I can have it turn on when I record or go live, and off when I stop.
7. If I unplug the monitor it is on, it goes off and the Studio tells me;
   when I plug it back in during the same run, it comes back.
8. When I close Videorc's window or quit, the light goes off.

## Owner answers (2026-12-14)

| Q   | Question                       | Answer                                                                                                                                            |
| --- | ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| Q1  | Name                           | **Ring light**                                                                                                                                    |
| Q2  | What "pin" means               | **Only while open**: on only while Videorc's main window is open. No keep-on after closing, no menu bar icon, no Linux "keep on while minimised". |
| Q3  | Back on at next launch         | **No**, always starts off; settings remembered                                                                                                    |
| Q4  | Where it lives                 | **Under the Preview** (owner's choice, not the Camera row)                                                                                        |
| Q5  | Exclusion can't be confirmed   | **Show it and say so**                                                                                                                            |
| Q6  | Auto-on with Record or Go Live | **Offered, off by default**                                                                                                                       |
| Q7  | Screens at once                | **One screen at a time**                                                                                                                          |
| Q8  | Fill-the-whole-screen mode     | **Not in v1**                                                                                                                                     |
| Q9  | Pointer recede                 | **Later** (slice R7)                                                                                                                              |

"Open" means Videorc's main window exists, shown or minimised, on any page.
Closing it (⌘W, the close button; on macOS the app stays in the Dock,
`apps/videorc/src/app/exit.rs:151-159`) or quitting turns the light off. The
light does not go off when the streamer leaves the Studio page for another
page: the main window is still open.

## Prior art

- **Apple Edge Light** (macOS Tahoe 26.2, Apple silicon;
  [Apple Support 125934](https://support.apple.com/en-us/125934)). Turned on
  from the Video menu during a video call. Built-in camera: built-in display;
  Continuity Camera or another external camera: primary display. A
  brightness slider "adjust[s] illumination by changing the width of the
  effect", a colour temperature slider, optional auto-on in low light (Macs
  from 2024), and "the effect automatically recedes from the area around your
  mouse pointer." We take the camera-follows-display default, warmth, auto-on
  as an option, and the pointer recede later.
- **Videorc's key HUD** (plan 231 D20): a click-through, non-focusable chip
  over other apps, left out of every capture. The ring light reuses its
  capture-exclusion route.
- **Videorc's Windows capture outline**
  (`crates/videorc-backend/src/windows_capture_outline.rs:1-11`, `:296-345`):
  four click-through, topmost, layered edge windows, excluded with
  `WDA_EXCLUDEFROMCAPTURE` before they show, re-raised every 2 s. The ring
  light's shape on Windows and its X11 fallback.
- **The legacy macOS preview overlay**
  (`crates/videorc-backend/src/native_preview_host.rs:584-627`): a native
  `Borderless` NSWindow, clear, `setIgnoresMouseEvents(true)`, shadowless,
  `FullScreenAuxiliary | IgnoresCycle`. The macOS ring light follows this
  recipe as a native panel, not a GPUI window
  ([macOS](#macos-a-native-panel)).

## UI

### Under the Preview (Q4)

The Studio's stage column is the title, the stage, then the dock row and the
health alert (`apps/videorc/src/screens/studio/mod.rs:1224-1241`). The dock
row (`dock_row`, `:930-1118`) is the Preview's own controls, right-aligned
(`justify_end`, `:1034`): Pop out and Close while docked; Show here, Bring to
front, Close Preview and Keep on top while floating; status words such as
"Checking performance" take the start of the row (`flex_1`, `:964-1001`).
It returns `None` while the closed card holds its own buttons (`:935-938`),
and the whole row is skipped while a talk-show room's Show stage replaces the
Preview (`:1236-1240`).

So the Ring light control does not go inside `dock_row`. It gets its own
place at the **start of a stage foot row** that always renders under the
stage: the Ring light control at the start, then whatever `dock_row` (or
`stage_buttons`) renders, pushed to the end. With the closed card, or with
the Show stage, the foot row holds the Ring light control alone. This keeps
the control in one place in every Preview state. With the Show stage the
stage column drops its gutter (`.when(!preview_replaced, |column|
column.p(px(size::GUTTER)))`, `studio/mod.rs:1232`), so in that state the
foot row carries its own horizontal and bottom `size::GUTTER` padding and
never sits flush against the pane edge.

The control is two kit parts side by side:

1. **A toggle button, "Ring light"**, with the lightbulb icon: one click
   turns the light on or off. Off: the `Secondary` look, like Pop out. On:
   pressed, the chrome plate the design skill gives an active toggle
   ("Hairlines and selection"). Its tooltip names the screen ("On Studio
   Display") and the shortcut, if set, through `ShortcutKeys`.
2. **A small icon button** (`ButtonSize::IconXs`, a caret) right after it,
   "Ring light settings", which opens the **popover** (kit `Popover`, the
   controlled recipe of the camera Background popover,
   `apps/videorc/src/screens/studio/quick_settings.rs:586-611`), 320 px,
   **opening below the button** (`Anchor::TopLeft`, the kit's default,
   `crates/videorc-kit/src/popover.rs:52`, as the Stream Manager's stats
   card does, `apps/videorc/src/screens/stream_manager/stats.rs:505`), so
   the Preview above stays in view while dragging. Opening above
   (`Anchor::BottomLeft`, the status bar bell's way) would cover the Preview.
   GPUI's `anchored` flips above only when there is no room below
   (`AnchoredFitMode::SwitchAnchor`, its default,
   `patches/gpui-pre/src/elements/anchored.rs:43`, `:232`); R4 confirms the
   `gpui_base` popover keeps that default. It holds:
   - header: "Ring light" and the same on/off `Switch`;
   - **Screen**: a `Select` of monitors by name; under it, "Your camera is on
     this screen." for the camera's screen;
   - **Brightness**, **Width**, **Warmth**: three standard kit `Slider`s
     (`crates/videorc-kit/src/slider.rs:38-109`), monochrome as Hard Rule 4
     wants. Warmth shows its value as words after the label ("Warm",
     "Neutral", "Cool", by Kelvin band), not a coloured track;
   - **Edges**: a multi-select `ToggleGroup` (Top, Left, Right, Bottom;
     `toggle_group.rs:99-103`), all on by default;
   - **Turn on when I record or go live** (`Switch`, off by default);
   - under Brightness: "For more light, turn up your screen's brightness.";
   - the honest lines when they apply: "The ring light shows in your screen
     capture." (Q5), "Studio Display was disconnected." (hot-plug), and the
     disabled reason when the platform can't draw over other apps.

### Status bar chip, while on

A `StatusBarAction` (`crates/videorc-kit/src/status_bar_action.rs:28-43`,
the bell's recipe, `apps/videorc/src/screens/notifications/render.rs:293-320`)
labelled "Ring light", only while the light is on, on every page. A click
opens the same popover anchored to the status bar. **Kept**, because the
light now lives as long as the main window, on every page: from Library or
Settings the control under the Preview is out of sight, and the chip answers
"why is my screen glowing" and turns it off in two clicks. Not
`StatusBarHint`: that one requires a `ShortcutKeys` and always draws a key
chip (`crates/videorc-kit/src/status_bar.rs:243-257`), and the ring light has
no default key.

### Other reach

- **⌘K**: "Turn on ring light" / "Turn off ring light", "Ring light settings"
  (opens the Studio and the popover).
- **Global shortcut**: a new fixed action, "Turn the ring light on or off",
  unset by default, set in Settings, Shortcuts
  (`apps/videorc/src/screens/settings/shortcuts.rs:280`). It works while the
  main window is open (minimised included), never after it closes.
- **No Window menu entry** (Neon's suggestion, taken): that menu lists
  focusable windows with bound chords (`apps/videorc/src/app/menus.rs:364-374`),
  and the light is not one.
- **No menu bar icon** (Q2): nothing outlives the main window.

### Words and design rules

- Feature name **Ring light**, sentence case. Glossary entry for
  `CONTEXT.md`: "**Ring light**: the frame of light Videorc draws along the
  edges of one monitor to light the streamer's face, while Videorc's window
  is open. It is never in Videorc's own capture on macOS. _Avoid_: light ring,
  edge light, fill light, ring (the Clips ring is a different thing)."
- **An owner-call exception, written down.** The design skill says "Every
  window is opaque (D1)" (`.claude/skills/videorc-design/SKILL.md:171`). The
  light is not UI: it is a light source, a transparent, click-through surface
  with no text, like the key HUD's exception to "no success toast". The owner
  asked for exactly this on 2026-12-14. Slice R4 adds the exception to the
  design skill's Owner calls with that date, so the next reader does not
  "fix" it.
- The light follows neither the theme nor Increase Contrast. Night Shift and
  True Tone still tint it; that is the system's choice.

## Architecture

### Shared model, per-platform presenter

- **Model** in `crates/videorc-app-core/src/ring_light/` (pure, tested, no
  GPUI): settings, the state machine, the Kelvin-to-colour map, the band
  geometry, the default-screen rule, the display-loss rules, the flash
  limiter.
- **Controller** in `apps/videorc/src/ring_light/` (GPUI): follows the
  settings, the main window's life, displays, the session and the exclusion
  confirmation; drives one presenter.
- **Presenter** per platform behind one trait: macOS a native panel, Linux a
  GPUI window (layer shell on Wayland, an override-redirect window on X11).
- The main window owns the light: the controller turns it off in the exit
  path (`close_main`, `apps/videorc/src/app/exit.rs:151-159`, and quit). On
  Linux the GPUI ring window is a GPUI window, so `close_others`
  (`exit.rs:133-139`) already closes it with the main window; the controller
  must also keep the ring window out of any `cx.windows()` loop that means
  "the user's windows" (`main.rs:1528-1535` quits when the last window
  closes: the ring window closes first in `close_main`, so it never keeps the
  app alive).

### State machine

```
Off --turn on--> Arming --confirmed, or no Videorc capture shows that screen--> On
Arming --1 s without confirmation--> On + "shows in your screen capture" (Q5)
On --display removed--> Lost(display) --same display back, same run--> Arming
Arming/On/Lost --turn off / main window closes / quit--> Off
any --platform can't draw over other apps--> Unavailable(reason)
```

`Unavailable` carries the reason the popover shows; the control is disabled
with it (the shared disabled-reason primitive), never hidden.

### The light's look

- Each enabled edge: the warmth colour at the brightness, full strength at
  the screen edge, falling to transparent over the inner 40 % of the band,
  inner corners rounded with radius = the band width.
- Width 2 % to 15 % of the monitor's short side (default 6 %); brightness
  10 % to 100 % (default 80 %); warmth 2700 K to 6500 K (default 4500 K),
  through a pure Kelvin-to-sRGB map (6500 K is white).
- Fades of 100 ms on show and hide (`motion::presence`'s budget). Slider
  changes apply at once. The controller turns the light on or off at most
  three times in any one second (the WCAG 2.3.1 three-flashes line), so a
  held shortcut cannot strobe it.
- It can't be brighter than the display's white; we never touch the
  backlight. An XDR extra-bright mode (EDR headroom) is a later idea.

### Which screen by default

1. The Studio's camera is the Mac's built-in camera: the built-in display
   (`CGDisplayIsBuiltin`).
2. Otherwise the main display, as Apple does.
3. Once the streamer picks a screen, that pick (by display identity) wins.

The app can't tell a built-in camera today: `camera_is_builtin` is private to
the backend (`crates/videorc-backend/src/camera_capture.rs:845-847`) and
`Device` (`crates/videorc-protocol/src/lib.rs:307-326`) has no such field;
the type only appears in the human `detail` string (`camera_capture.rs:948-986`).
Slice R3 adds `builtin: Option<bool>` to `Device` (cameras only,
`skip_serializing_if = "Option::is_none"`, TS mirror optional), set from
`camera_is_builtin`. Never parse `detail`.

### macOS: a native panel

Neon's simpler design, taken. The first draft used a GPUI `PopUp` window and
then changed it natively; checking that route showed it fights GPUI at every
step:

- GPUI builds every macOS window Titled (`gpui-pre-macos-0.3.14/src/window.rs:1088`)
  and a `PopUp` adds `NonactivatingPanel` (`:1097-1099`). Setting the mask to
  `Borderless` (0) would drop `NonactivatingPanel`.
- `Window::new` orders the window front and sets its frame
  (`window.rs:1370-1382`) before the app's `build_root_view` runs
  (`patches/gpui-pre/src/app.rs:1653-1660`), with `UtilityWindow` animation
  (`window.rs:1315-1318`) and AppKit's clamp below the menu bar.
- A transparent GPUI window still keeps a Metal swapchain and frame callbacks
  per monitor, and corner images need atlas release.

The ring light needs app-side objc2 code on macOS anyway, so it is a native
`NSPanel` the controller owns, built like `native_preview_host.rs:584-627`:

| Need                            | How                                                                                                                                                                                                                                                                     |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Panel                           | `NSPanel` with `Borderless \| NonactivatingPanel`, `defer: true`, created hidden; every setting below applied before the first `orderFrontRegardless`.                                                                                                                  |
| Over other apps and full screen | `setLevel(NSPopUpWindowLevel)` (101, above the menu bar and the Dock); collection behaviour `CanJoinAllSpaces \| FullScreenAuxiliary \| Stationary \| IgnoresCycle`.                                                                                                    |
| Frame                           | `setFrame(screen.frame, display: true)` in global coordinates from `NSScreen` (the app already reads NSScreen frames, `apps/videorc/src/platform/macos/mod.rs:168-202`). Borderless, so AppKit does not clamp it below the menu bar.                                    |
| Transparent                     | `setOpaque(false)`, `setBackgroundColor(clearColor)`, `setHasShadow(false)`, `setAnimationBehavior(None)`.                                                                                                                                                              |
| Click-through, no focus         | `setIgnoresMouseEvents(true)`; `canBecomeKey`/`canBecomeMain` stay NO for a borderless non-activating panel; shown with `orderFrontRegardless`, never `makeKey`.                                                                                                        |
| Stays when Videorc is in back   | `setHidesOnDeactivate(false)` (panels hide on deactivate by default, the app's own note at `platform/macos/mod.rs:340-341`).                                                                                                                                            |
| The draw                        | A layer-backed content view: four `CAGradientLayer`s (axial, colour to clear) for the edges and four radial `CAGradientLayer`s for the inner corners. Core Animation composites it; no app redraw, no Metal, no per-frame work. Changes go through one `CATransaction`. |
| Arming                          | The panel is on screen with `alphaValue` 1.0 and the layers' opacity 0, so `SCShareableContent` with `onScreenWindowsOnly` lists it. Never `setAlphaValue(0)` while arming (a precaution: a fully transparent window may drop out of that listing).                     |
| Window number                   | `windowNumber` for the capture filter (the same id `capture_window_id` reads for GPUI windows, `platform/macos/mod.rs:335-338`).                                                                                                                                        |
| Displays                        | `NSApplicationDidChangeScreenParametersNotification`, observed by the presenter itself, re-reads `NSScreen.screens` and the display uuid; see [Displays](#displays-coming-and-going).                                                                                   |
| Built-in display                | `CGDisplayIsBuiltin(displayID)`.                                                                                                                                                                                                                                        |

Dependencies (`apps/videorc/Cargo.toml:101-112`):

- `objc2-app-kit` gains `NSColor` (`NSColor::clearColor()` for the panel's
  background). Add `NSApplication` too if the presenter uses the typed
  `NSApplicationDidChangeScreenParametersNotification` symbol; otherwise it
  names the notification with a plain `NSString`, as the app already reaches
  `NSApplication` through `msg_send!` (`platform/macos/mod.rs:248`, `:278`).
- `objc2-quartz-core` gains `CAGradientLayer`.
- `objc2-core-graphics` gains `CGColor` and `CGColorSpace` (the gradient
  layers' `setColors` takes `CGColor`s) and `CGDirectDisplay`
  (`CGDisplayIsBuiltin`); today it has only `CGWindow`.
- `NSScreen` keeps the dynamic `AnyClass` route the app already uses
  (`platform/macos/mod.rs:143`, `:176`).

**Smoke presentation.** The light must never light the owner's screen in an
unattended run (STOP). Every launch through the smoke launcher carries
`VIDEORC_SMOKE_RUN=1` (`AGENTS.md`, Shared host); in such a run the
presenter builds and shows the panel with every flag, level, collection
behaviour and frame exactly as in production, on screen at `alphaValue` 1.0,
but holds the gradient layers at opacity 0, so nothing is drawn. Only a run
that passes `VIDEORC_RING_LIGHT_VISIBLE=1` in its launch env draws the light
(the pattern of `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1`: a value exported in the
shell does not reach the app), and such a run is _attended_.
`ring-light-state` reports which presentation is in force. Release builds
ignore both variables. No GPUI patch: the macOS window
code is the unpatched registry crate, and a fourth GPUI patch is a STOP
(`Cargo.toml:52-53`).

### Linux

GPUI windows, since GPUI already speaks layer shell.

**Wayland, wlroots and KDE (Sway, Hyprland, KWin):** `WindowKind::LayerShell`
(`patches/gpui-pre/src/platform/layer_shell.rs:59-77`), implemented in
`patches/gpui-pre-linux/src/linux/wayland/window.rs:163-207`:

- layer `Overlay`, all four anchors, keyboard `None`, `display_id` to the
  `wl_output` (`wayland/client.rs:1321-1328`);
- **`exclusive_zone: Some(px(-1.0))`**, not 0: under `zwlr_layer_shell_v1`, 0
  moves the surface to make room for other surfaces' exclusive zones
  (Waybar, KDE panels), which would push the light off the screen edge; -1
  keeps it at the edge over them (`wayland/window.rs:196-198`);
- **size**: GPUI sends the window's own bounds as the layer size
  (`set_size(width, height)`, `:178-180`, the same size its renderer uses),
  so the compositor treats it as fixed-size. On an output resize the
  presenter closes and reopens the layer window at the new size (simplest
  correct route; no GPUI change);
- **click-through**: `window.set_input_region(Some(&[]))`
  (`patches/gpui-pre/src/window.rs:2929-2931`, implemented at
  `wayland/window.rs:2173-2194`), called inside `build_root_view`. GPUI's
  first commit (`:894`) carries no buffer (the layer-shell handshake), so the
  region is in place before the first painted frame;
- GNOME (Mutter) has no layer shell: `LayerShellNotSupportedError`
  (`layer_shell.rs:81-83`) maps to `Unavailable("Your desktop doesn't let
apps draw over other windows.")`.

**X11:** a `WindowKind::PopUp` window is override-redirect with an ARGB
visual (`patches/gpui-pre-linux/src/linux/x11/window.rs:519`, `:172-225`).
App-side, with the app's own x11rb (`apps/videorc/Cargo.toml:91`, gaining
the `shape` and `randr` features):

- **Stacking**: window managers ignore `_NET_WM_STATE_ABOVE` on
  override-redirect windows, so the app's `x11_set_above`
  (`apps/videorc/src/platform/linux/mod.rs:158-198`) does nothing here. The
  presenter raises it with `ConfigureWindow` `stack_mode: Above`, again every
  2 s (the Windows outline's cadence) and on every RandR event.
- **Position**: GPUI creates X11 windows 2 px to the right
  (`x11/window.rs:558`, `:585`); the presenter moves it to the monitor's
  exact rectangle with `ConfigureWindow` after creation.
- **Click-through**: an empty XShape input region.
- **Compositor**: without one (no owner of `_NET_WM_CM_S<screen>`), an ARGB
  window is not blended and the whole monitor turns black. The presenter
  checks first; with no compositor it draws **four solid edge strips**
  instead (opaque bars, no soft edge, no rounded corners), each an
  override-redirect window with an empty input region, so the middle has no
  window at all.
- **Monitors**: GPUI's X11 displays are X screens, not monitors
  (`x11/display.rs:14-56`), with an all-zero uuid (`:34`), and X11 never
  reports display changes (`on_display_changed` is a no-op, `x11/window.rs:1761`;
  only Wayland calls `displays_changed`). The presenter reads RandR monitors
  (`RRGetMonitors`) and listens for `RRScreenChangeNotify` itself; a
  monitor's identity is its RandR output name.

### Displays coming and going

- **macOS**: the native presenter observes
  `NSApplicationDidChangeScreenParametersNotification` and re-reads
  `NSScreen.screens`. GPUI's `cx.observe_displays` is not enough there: its
  `Changed` event compares bounds and refresh rate only
  (`patches/gpui-pre/src/app.rs:426-457`), and macOS reports every display's
  bounds with a zero origin (`gpui-pre-macos-0.3.14/src/display.rs:114-125`),
  so a rearrangement is never reported. Identity is the display uuid
  (`CGDisplayCreateUUIDFromDisplayID`).
- **Wayland**: `cx.observe_displays` (added and removed outputs come from
  the registry, `wayland/client.rs:1639-1652`, `:1781-1792`); identity is
  GPUI's uuid (a v5 UUID of the output name).
- **X11**: RandR, above.
- **Removed while on**: the light goes, the state is `Lost`, the chip stays,
  and the popover says "Studio Display was disconnected. The ring light comes
  back when you connect it." No toast.
- **Back in the same run**: through `Arming` again. **Resized or moved**:
  re-frame (macOS) or reopen (Linux).
- **Lid closed**: the built-in display is gone; the default rule falls to the
  main display only if the streamer never picked one, else `Lost`.

### Windows (later)

Windows stays on Electron (plan 262 D18). Recommended route when it comes:
the backend, like the capture outline
(`crates/videorc-backend/src/windows_capture_outline.rs`), with
`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` set before showing
(Windows 10 2004 or later;
[Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)).
It serves the Electron app and a future GPUI Windows app alike.

## Capture exclusion

The ring light must never appear in Videorc's own recording, stream, Clips,
Screen file or Preview.

### macOS: Videorc's own filter, not `sharingType`

- **`NSWindow.sharingType = .none` is not enough.** On macOS 15 and later,
  ScreenCaptureKit still captures such windows; only the legacy CoreGraphics
  capture honours it (reported in
  [tauri#14200](https://github.com/tauri-apps/tauri/issues/14200) and
  [electron#48258](https://github.com/electron/electron/issues/48258); Apple
  documents no replacement). The comment at `apps/videorc/src/app/hide.rs:6-8`
  ("hides it from every capture app") over-promises; R3 fixes it.
- **What works: the SCK filter Videorc builds itself.** Display capture uses
  `SCContentFilter::initWithDisplay_excludingWindows` with
  `protected_overlay_windows()`, the window ids the app sent
  (`crates/videorc-backend/src/preview_screen.rs:8039-8045`, `:8969-8986`),
  sent through Hide from stream (`apps/videorc/src/app/hide.rs:61-126`,
  `apps/videorc/src/main.rs:777-789`,
  `crates/videorc-app-core/src/studio/mod.rs:3144-3180`). A changed list is
  applied to a running capture in place, after reloading `SCShareableContent`
  (`preview_screen.rs:5882-5921`, `:8504-8548`). Notes rides this route.
- **The ring light joins it** with a new `WindowRole::RingLight`
  (`crates/videorc-app-core/src/desktop/capture_protection.rs:33-42`), always
  in the filter on macOS (`window_in_capture_filter`, `:125-138`). Its id is
  the native panel's `windowNumber`. The panel also gets
  `sharingType = .none`, which helps legacy capturers only.
- **`HideFromStream` gains a native entry point.** Today it takes only a
  GPUI window (`HideFromStream::apply(window: &Window, ...)`,
  `apps/videorc/src/app/hide.rs:88-118`) and forgets an id only when GPUI
  reports a window closed (`cx.on_window_closed`, `:71-79`); the native panel
  is neither. R3 adds `register_native(key, window_number, role)` and
  `unregister_native(key)`, feeding the same `filter_ids` watch channel. The
  `filtered` map is keyed by GPUI window id (a `u64`) today, so native
  entries get their own key space (a separate map merged in `publish()`, or
  an enum key), never a number that could collide with a GPUI window id. The
  controller unregisters when the light turns off, when the panel closes and
  when the main window closes. Notes and the Stream Manager keep the GPUI
  route unchanged.

### Gaps to close (slice R3)

1. **Idle changes are never sent.** `set_protected_overlay_window_ids` sends
   a change only while the session is Starting, Recording or Live **and**
   `exclusion.session_capture` is set (`studio/mod.rs:3158-3168`), and only
   `prepare_session_capture` sets it (`:3194-3197`). `start_picked_screen_capture`
   sends the list at an idle pick (`:3221-3246`) but stores nothing, so a
   later change while idle goes nowhere. Clips keeps a capture running
   whenever Videorc is open, and the Preview always runs one. Fix: remember
   the running idle capture's params at `start_picked_screen_capture` too,
   and send a changed list whenever a screen capture is running.
2. **Scene and source switches drop the list.** `studio_scene_params`
   hardcodes `protected_overlay_window_ids: Vec::new()`
   (`crates/videorc-app-core/src/studio/preview_scene.rs:170`), which the
   backend's live source switch uses (`crates/videorc-backend/src/live_layout.rs:712`,
   `:2061`). A switch that rebuilds the capture can rebuild it without the
   exclusion. This already affects Notes. Fix: pass `exclusion.wanted`.
3. **No confirmation, and silent misses.** `protected_overlay_windows` skips
   ids absent from `content.windows()` without a word, and `update_filter`
   still returns `Ok`. Fix: `select_content` returns the ids it actually put
   in the filter, and a new `PreviewScreenStatus` field carries those
   **matched** ids, at start (`:8034-8045`) and on every in-place update
   (`:8526`), never an echo of the requested list. Protocol change: TS mirror
   and a protocol fixture, `skip_serializing_if` on the `Option`, so older
   builds read it as absent.
4. **The timeout fallback can't see the app.** When ScreenCaptureKit
   discovery times out, `load_shareable_content` falls back to
   `CurrentProcessContent` (`preview_screen.rs:8162-8168`), which lists only
   the backend's own windows, never the app's. With matched ids reported,
   this shows up honestly (zero matched, `Arming` times out, the popover says
   the light shows in the capture). Log it as its own reason.
5. **The window must be on screen to be listed**
   (`preview_screen.rs:8220-8222`, `onScreenWindowsOnly = true`): hence the
   `Arming` state with the panel on screen and its layers at opacity 0.

When no Videorc capture shows that monitor (a window source, another display,
the screen off), `Arming` needs no confirmation.

### What it will still appear in (said in the docs)

- **Other apps' captures** on macOS 15+ (Zoom or Meet screen share,
  QuickTime, OBS): no public API hides a window from them.
- **The talk-show room's screen share** on macOS, which leaves out only
  content-protected windows
  (`crates/videorc-app-core/src/studio/room_screen_source.rs:47-61`).
- **The legacy FFmpeg avfoundation path** (sessions without the encoder
  bridge) grabs the display without the filter
  (`crates/videorc-backend/src/recording.rs:3756-3767`). The popover says so
  when the session runs that path.
- **Linux**: the portal ScreenCast API has no window exclusion
  (`crates/videorc-backend/src/linux_portal_capture.rs:1-47`;
  `set_hidden_from_capture` is unsupported,
  `apps/videorc/src/platform/linux/mod.rs:295-297`). The Linux popover says
  under Screen: "On Linux the ring light shows in a capture of this screen."

### Window pickers

The GPUI scene picker removes every window with Videorc's bundle id
(`crates/videorc-app-core/src/scenes/picker.rs:127-163`), and the native panel
belongs to the app process, so it never shows as a source. The backend
refuses a protected window as a source (`preview_screen.rs:1957-1972`).

## Settings

Device-local (a display identity means nothing elsewhere), in `ui-local.json`
through `UiLocal` (`crates/videorc-app-core/src/studio/ui_local.rs:60-92`).
`UiLocal` keeps string values only and drops anything else on open
(`:75-92`), so the settings are **one JSON-encoded string** under the key
`ringLight`, with a `version` field inside, parsed and clamped by the model.

| Field           | Type                            | Default                 |
| --------------- | ------------------------------- | ----------------------- |
| `display`       | display identity or none        | none (the default rule) |
| `brightness`    | 0.10 to 1.00                    | 0.80                    |
| `width`         | 0.02 to 0.15 of the short side  | 0.06                    |
| `warmthKelvin`  | 2700 to 6500                    | 4500                    |
| `edges`         | set of top, left, right, bottom | all four                |
| `autoOnSession` | bool                            | false                   |

The on state is never stored (Q3). The shortcut is a new fixed action,
`ring-light-toggle`, in `settings.globalShortcuts`
(`crates/videorc-app-core/src/desktop/global_shortcuts.rs:39-49`), unset by
default.

### Auto-on (Q6)

The controller follows `MainCaptureState` (`apps/videorc/src/app/capture.rs:38-75`,
wired at `main.rs:515`; the display sleep guard is the model subscriber,
`apps/videorc/src/app/sleep.rs:26-64`). With `autoOnSession` on, Recording or
Streaming turns the light on, and the session ending turns it off only if
auto-on turned it on. `MainCaptureState` counts this computer's cloud room on
air or recording as live too (`crates/videorc-app-core/src/desktop/capture_state.rs:80-90`):
that is going live, so auto-on includes it.

## Performance

On macOS the light is Core Animation layers in a static panel: no app
redraw, no Metal. On Linux it is a GPUI window drawn once per size. Proof:
R2 adds a ring-light switch to `pnpm perf:gpui`
(`scripts/perf-gpui-bench.mjs`, phases `idle` and `record`, `:70`; it has no
such hook today), and the light must add less than 0.5 % of a core to the
app in both phases. The bench is a smoke launch, so by default it runs the
invisible presentation ([Smoke presentation](#macos-a-native-panel)): that
unattended run measures the panel, its layers and the controller. The
visible light's compositing cost is measured once in an _attended_ run with
`VIDEORC_RING_LIGHT_VISIBLE=1`, which adds the WindowServer process to the
bench's sample.

## Risks

| Risk                                                 | Mitigation                                                                                                                                                                                             |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| The light blocks clicks                              | `ignoresMouseEvents` / empty input region, read back by a smoke command (R2, R6); four-strip fallback on X11 without a compositor.                                                                     |
| The light leaks into the stream                      | The filter with matched ids reported (R3), a real ScreenCaptureKit smoke with a negative control, and honest copy where exclusion is impossible.                                                       |
| A rebuilt capture drops the exclusion (scene switch) | R3 gap 2, with a test.                                                                                                                                                                                 |
| Flashing light                                       | 100 ms fades, at most three on/off changes a second, no fill mode (Q8).                                                                                                                                |
| Camera exposure and white balance fight the light    | Expected: the camera adjusts, and the Preview right above the control shows the result.                                                                                                                |
| Native panel code outside GPUI                       | Small, one presenter behind a trait, macOS only, the same recipe as `native_preview_host.rs`.                                                                                                          |
| GNOME Wayland can't have it                          | Said in the popover with the reason.                                                                                                                                                                   |
| Smokes would light or capture the owner's screen     | There is one Mac (no second Mac). Smoke runs use the invisible presentation by default; only a run with `VIDEORC_RING_LIGHT_VISIBLE=1` draws the light, and it is attended with the owner's go (STOP). |

## Slices

Cut in the `cut-it` shape: one PR each, main green after each. R1 to R5 are
macOS and ship as one batch (drafts until the batch is done). R6 is Linux. R7
and R8 are later.

**Gates in every Rust slice:** `cargo fmt --check --all`; the touched
crates' tests on a build slot after the coordinator's GO (backend tests as
`--bin videorc-backend -j 1`). Backend slices add both clippy shapes from
`AGENTS.md`. UI slices add `pnpm test:scripts` (the GPUI design guards).

**Unattended checks** run the invisible smoke presentation (the panel built,
configured and on screen, its layers at opacity 0), so they light nothing.
**Attended checks** (marked _attended_) pass `VIDEORC_RING_LIGHT_VISIBLE=1`
and so draw the light on, or capture, the owner's screen. They run only with
the owner's go in that session, keep the light on for under 10 s, and their
screenshots are `screencapture -l` of Videorc's own windows or of the light
panel itself, never the full screen.

### R1. The model (app-core, no UI). Size S.

`crates/videorc-app-core/src/ring_light/`: settings (JSON string in
`UiLocal`, versioned, clamped), the state machine, the Kelvin-to-sRGB map
and the warmth words, the band geometry (rectangles and radii for a size,
scale and edge set; the four-strip variant), the default-screen rule, the
display-loss rules, the flash limiter.
_Done when:_ `cargo test -p videorc-app-core ring_light` passes with tests
for: every state transition; the colour at 2700, 4500 and 6500 K; geometry
at 1x and 2x with one and four edges; the default screen for a built-in
camera, an external camera and a stored pick; lost and back; a fourth toggle
in one second dropped; a settings string with a bad value clamped and an
unknown version reset to defaults.
Route: Implementation, fit 8, Opus; review by Neon.

### R2. The macOS light panel. Size M.

The native presenter ([macOS](#macos-a-native-panel)), the controller and
its tie to the main window, the display observer, a debug-only smoke command
pair (`ring-light-set` with settings, `ring-light-state` answering the
panel's level, style mask, `ignoresMouseEvents`, `hasShadow`,
`hidesOnDeactivate`, collection behaviour, frame, screen frame, alpha,
layer opacity, presentation and window number), the invisible smoke
presentation, and the `perf:gpui` ring-light switch.
_Done when:_

- an unattended smoke on a debug build (invisible presentation) turns the
  light on through `ring-light-set` and `ring-light-state` reads back:
  presentation `invisible`, layer opacity 0, `alphaValue` 1.0; level 101; mask
  `Borderless | NonactivatingPanel`; `ignoresMouseEvents` true; no shadow;
  `hidesOnDeactivate` false; the four collection flags; frame equal to the
  chosen screen's frame; the app's key window unchanged (the light never
  took focus);
- the same smoke closes the main window and `ring-light-state` answers "no
  panel";
- a unit test feeds the presenter a screen list without the lit display and
  gets `Lost`, then with it again and gets `Arming`;
- a unit test: smoke presentation is invisible unless the launch env has
  `VIDEORC_RING_LIGHT_VISIBLE=1`, and a release build ignores both;
- `pnpm perf:gpui --phases idle,record` with and without the light
  (invisible presentation, unattended) shows under 0.5 % of a core added;
- _attended_: the same bench with `VIDEORC_RING_LIGHT_VISIBLE=1` shows
  under 0.5 % of a core added to the app and WindowServer together;
- _attended_: the owner sees the light on a chosen screen over a full-screen
  app and the menu bar, clicks a menu and a window through the band, and a
  `screencapture -l` of the panel window shows the frame.

Route: Implementation, fit 9, Opus; review by Neon.

### R3. Out of Videorc's capture (backend + app-core). Size M.

The five [gaps](#gaps-to-close-slice-r3) (idle sends, scene-switch list,
matched ids on `PreviewScreenStatus`, the fallback reason, arming on
screen), `WindowRole::RingLight`, `HideFromStream`'s native
`register_native` / `unregister_native`, the 1 s rule (Q5) and its copy,
the room-share and legacy-path lines, `Device.builtin`, the `hide.rs:6-8`
comment.
_Done when:_

- app tests on `HideFromStream`: a registered native id appears in the
  published list beside a GPUI window's id, unregistering removes only it,
  a native key never collides with a GPUI window id, and Notes' entry is
  unchanged through both;

- backend unit tests: matched ids exclude an id absent from the window list
  (a pure helper over id lists, no ScreenCaptureKit), and the status carries
  matched ids after start and after an in-place update;
- app-core tests: a changed list is sent while idle with a picked screen
  capture running, and a scene switch's params carry the wanted list;
- protocol fixture round-trips `PreviewScreenStatus` with and without the
  field, and `Device` with and without `builtin`;
- _attended_ (the fixture screen source can't prove this: it publishes
  synthetic frames without ScreenCaptureKit, `preview_screen.rs:4526-4648`):
  `pnpm smoke:ring-light-capture` (new, macOS, needs the dev app's Screen
  Recording grant and SKIPs naming it) captures the real display through
  ScreenCaptureKit with the light visible (`VIDEORC_RING_LIGHT_VISIBLE=1`)
  in a marker colour, then records, streams
  to a local RTMP sink and saves a Clip, and finds no marker pixels in the
  recording, the sink, the Clip or a `preview.debug.sample`; the same run
  with a debug-only `VIDEORC_RING_LIGHT_NO_EXCLUSION=1` finds them (the check
  can fail);
- `pnpm smoke:recording-studio` passes (capture selection is touched).

Route: Diagnose/Implementation, fit 9, Opus; review by Neon. High rigour:
the capture path and Notes' promise.

### R4. The control under the Preview. Size M.

The stage foot row, the Ring light toggle and settings button, the popover,
the status bar chip, ⌘K, the lightbulb icon (videorc-ui first, then
`ui:sync --flavour gpui`), the copy, the glossary entry, the design skill's
"Where things live" entry and its D1 exception.
_Done when:_

- GPUI view tests (or the smoke command server's UI driver) show the
  control in every Preview state: docked, floating, closed card, failed, and
  with the Show stage (with its own gutter there); the toggle's pressed
  state follows the light; the chip shows only while on;
- the popover opens below the settings button (its laid-out bounds sit under
  the foot row and do not overlap the Preview's bounds), and flips above only
  in a window too short for it below;
- each popover control changes the settings the controller reads
  (`ring-light-state` reflects it), in the invisible presentation;
- `pnpm test:scripts` (design guards) and `pnpm ui:check` pass;
- `screencapture -l` of the Studio window in dark, light and both Increase
  Contrast looks, with the popover open and with the disabled reason (a
  debug override forces `Unavailable`);
- copy checked against `docs/ui-copy.md`.

Route: UI/Product Design, fit 9, Opus; review by Neon.

### R5. Shortcut and auto-on. Size S.

`ring-light-toggle` in `FIXED_ACTIONS`, `hotkeys::supported` and
`StudioActions::run` (with the hop to the GPUI thread), its Settings,
Shortcuts row, and auto-on from `MainCaptureState`.
_Done when:_ `hotkeys.rs` unit tests cover the action; the smoke command
`global-shortcuts-fire` with `ring-light-toggle`
(`apps/videorc/src/smoke/mod.rs:785-789`, the route
`scripts/smoke-os-integration-1-parity.mjs:826` uses) turns the light on and
off in the invisible presentation, and a fourth fire in one second changes
nothing (`ring-light-state`);
unit tests for auto-on: on at Recording, Streaming and a cloud room live, off
at the end only when auto-on turned it on.
Route: Implementation, fit 8, Opus; review by Neon.

### R6. Linux. Size M to L.

The [Linux](#linux) presenter: layer shell with exclusive zone -1, reopen on
resize, input region in `build_root_view`, GNOME `Unavailable`; X11
override-redirect with `ConfigureWindow` stacking and placement, XShape,
the compositor check and the four-strip fallback, RandR monitors and events;
the Linux copy.
_Done when:_ on the ogre lab (fail closed, never the owner's `:0`; the
in-lab X11 recipe), a smoke reads back through `ring-light-state`. Under
Sway, `zwlr_layer_shell_v1` has no getters, so the read-back is what the app
configured (layer `Overlay`, the four anchors, exclusive zone -1, keyboard
`None`, an empty input region, the target output) plus the size the
compositor sent in its last `configure` event, equal to the output's mode
from `swaymsg -t get_outputs`, and again after an output mode change. The
click-through is proven behaviourally: a lab test window under the band
receives a click the lab Sway sends with `swaymsg seat - cursor set <x> <y>`
and `cursor press button1` / `release button1`, both in the band and in the
middle. Under X11 the server answers directly: with a compositor one ARGB
window at the monitor's
exact rectangle (`get_geometry`), stacked above a test window
(`query_tree` order), with an empty input shape (`shape::get_rectangles`);
without a compositor four strips; GNOME (or a compositor without
layer shell) gives `Unavailable`; the `Linux` CI job is green.
Route: Implementation, fit 8, Neon; review by Opus.

### R7. Later: pointer recede, remote reach. Size M.

The light softens within about 120 px of the pointer (Q9: later), and the
ring light as a Stream Deck, phone remote and agent (MCP) intent, each with
a leak argument (`AGENTS.md`).

### R8. Later: Windows.

The backend route under [Windows](#windows-later), when Windows is in scope
(plan 260).

### Size

R1 S, R2 M, R3 M, R4 M, R5 S: the macOS batch is about a week of agent work
with reviews and one attended session with the owner. R6 adds three to four
days with lab runs.

## Review (Neon, 2026-12-14)

Neon's second read (PR #3111 comment `7715525482`) checked against the code
at `7b16b89fd` and the pinned GPUI crates.

**Taken:**

- macOS `PopUp` mask and open order (`gpui-pre-macos` `window.rs:1088`,
  `:1097-1099`, `:1370-1382`, `:1315-1318`): true. Superseded by taking
  Neon's native-panel design, which avoids both.
- Wayland exclusive zone -1, the fixed layer size, and the input region
  before the first frame (`wayland/window.rs:178-198`, `:894`, `:1356-1380`):
  true; folded into [Linux](#linux).
- X11 override-redirect ignoring `_NET_WM_STATE_ABOVE`, the 2 px offset
  (`x11/window.rs:519`, `:558`, `:585`), and the compositor check: true;
  folded in, with four solid strips as the no-compositor path.
- Hot-plug: macOS rearrangements emit no `Changed` (`app.rs:426-457`,
  `display.rs:114-125`), X11 never reports display changes and has a zero
  uuid (`x11/display.rs:34`, `x11/window.rs:1761`): true; macOS observes
  the AppKit notification, X11 uses RandR.
- SCK gaps: idle `session_capture` (`studio/mod.rs:3164`, `:3194-3197`,
  `:3221-3246`), the hardcoded empty list (`preview_scene.rs:170`), silent
  misses (`preview_screen.rs:8969-8986`, `:8526-8548`), the
  `CurrentProcessContent` fallback (`:8162-8168`), arming on screen: true;
  now gaps 1 to 5. The `alphaValue` point is taken as a precaution; whether
  an alpha-0 window drops out of the listing was not verified.
- `Device` has no built-in flag (`lib.rs:307-326`, `camera_capture.rs:845-847`):
  true; R3 adds one.
- `StatusBarAction`, not `StatusBarHint` (`status_bar.rs:243-257`): true.
- `Slider` has no gradient or marks (`slider.rs:52-109`): true; Warmth is a
  plain monochrome slider with words, and Neon's Hard Rule 4 point stands.
- The D1 "every window is opaque" call: true; R4 writes the exception down.
- `UiLocal` keeps strings only (`ui_local.rs:75-92`): true; one JSON string.
- Auto-on and cloud rooms (`capture_state.rs:80-90`): true; decided to
  include rooms.
- R3's fixture source can't fail (`preview_screen.rs:4526-4648`), R2's
  clicks and screenshots conflict with STOP, `perf:gpui` has no hook, R5's
  smoke has no global-shortcut check (`smoke-remote-control-app.mjs`: no
  match for "global"): all true; every "Done when" was rewritten to a state
  read-back plus marked _attended_ checks.
- Drop the Window menu entry: taken.

**Rejected or narrowed:**

- "Scale-only changes at the same logical size emit no `Changed`" on macOS:
  narrowed. `CGDisplayBounds` is in points, so the usual scale change ("More
  space") changes the size and is reported; the real gap is rearrangement,
  which the plan handles.
- "`objc2-app-kit` lacks `NSScreen`, `NSStatusBar`, `NSStatusItem`,
  `NSMenu`...": narrowed. The app reaches `NSScreen` through `AnyClass`
  without the feature (`platform/macos/mod.rs:143`, `:176`), and the menu bar
  icon is gone (Q2). Kept: `CGDirectDisplay` and `CAGradientLayer`.
- "Call `set_input_region` before the first painted frame commits" as a
  separate risk: narrowed. GPUI's commit at `:894` has no buffer (the
  layer-shell handshake), so calling it in `build_root_view` is already
  before the first painted frame; the plan says so.

**Re-check (comment `7715817931`, at `a6393b030`), all five taken:**

1. Unattended smokes and `perf:gpui` turned the light on against STOP:
   true. Smoke runs now use an invisible presentation (panel configured and
   on screen, layers at opacity 0); `VIDEORC_RING_LIGHT_VISIBLE=1` makes a
   run visible and _attended_; the visible perf number is attended.
2. The popover opened above the button, over the Preview: true (the Preview
   sits above the foot row, `studio/mod.rs:1235-1240`). It now opens below
   (`Anchor::TopLeft`), and the foot row carries its own gutter with the Show
   stage (`:1232`).
3. `HideFromStream` takes only GPUI windows (`hide.rs:71-79`, `:88-118`):
   true; R3 adds `register_native` / `unregister_native` with their own key
   space.
4. Missing features: true; `NSColor` (and `NSApplication` only for the typed
   symbol), `CGColor`, `CGColorSpace` added beside `CGDirectDisplay` and
   `CAGradientLayer`.
5. Layer shell has no getters: true; R6 reads back the configured options
   and the configured size, checks the size against `swaymsg -t get_outputs`,
   and proves click-through with clicks the lab Sway sends.

## STOP conditions

- A change to `patches/gpui-pre*` or a fourth GPUI patch: stop and ask.
- Any change that makes the SCK filter or `sharingType` apply to windows
  other than the ring light's and the ones it applied to before: stop (Notes
  and the Stream Manager's Hide from stream are promises).
- A capture-exclusion smoke whose negative control finds no marker: stop;
  the check proves nothing.
- Drawing the light on, capturing or clicking on the owner's screen, or
  opening a real camera, without the owner's go in that session: stop.
- A design change that bends another owner call (toolbar, a menu bar icon,
  tinted UI, the light outliving the main window): stop and ask.

## Sources

- Code: every `path:line` above, on `origin/main` `7b16b89fd`, plus the
  pinned `gpui-pre-macos 0.3.14` crate.
- [Apple Support: Use Edge Light to illuminate your face during video calls](https://support.apple.com/en-us/125934)
- [Microsoft Learn: SetWindowDisplayAffinity](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity)
- [tauri-apps/tauri#14200](https://github.com/tauri-apps/tauri/issues/14200)
- [electron/electron#48258](https://github.com/electron/electron/issues/48258)
- Neon's review: PR #3111 comment `7715525482`.
- Plan 231 D20 and S10 (the key HUD), plan 261 (the perf bench), plan 262
  D18 (Windows stays on Electron).

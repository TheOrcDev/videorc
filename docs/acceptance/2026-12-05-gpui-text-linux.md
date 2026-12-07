# GPUI text on Linux, re-measured on Warchief (plan 260 S0.5)

2026-12-05. The S0.5 spike (`spike-text` on the `spikes/gpui` branch, release
build) re-run on Warchief, which replaces ogre: x86_64 Ryzen 9 9950X, Radeon
610M, Omarchy with Hyprland as the owner's session. Every run was inside the
fail-closed lab (`~/videorc-lab/lab-tools/videorc-lab`): headless Sway 1.12 at
1920 x 1080 **60 Hz**, its own Xwayland for `--x11`, a rootful Xwayland window
for `--x11-rootful`, a private D-Bus and a private fcitx5 5.1.24 (Mozc,
Pinyin, `UseOnTheSpot=True`) connected only to the lab's displays. Keys went in
with `wtype` on Wayland and an XTEST typer that refuses any display but the
lab's on X11. Three runs per row unless stated.

ogre's four gaps, and what they are now:

| Gap on ogre                                                | Wayland                                                                                                                               | X11 (Sway's Xwayland)                                                                                                                   | X11 (rootful Xwayland)                                                                                                                                  | Verdict                                                              |
| ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| Scroll at 60 fps (ogre: 48 fps at 800 MHz, X11 held at 30) | 61.9 to 62.4 fps, p95 16.1 to 16.3 ms, 1 frame of ~373 over 16.7 ms                                                                   | 60.0 fps, p95 16.69 ms, none over                                                                                                       | 30.0 fps: the window is never active (no window manager, so no focus) and GPUI's inactive-window cap holds it; with the cap lifted, 60.0 fps, none over | **PASS.** ogre's numbers were its 30 Hz output and its 800 MHz clock |
| First paint ≤ 100 ms (ogre: 144 ms at 4 GHz)               | Process start to first frame 60 to 77 ms (window open to frame 51 to 65 ms)                                                           | 66 to 88 ms (55 to 76 ms)                                                                                                               | 70 to 89 ms (58 to 76 ms)                                                                                                                               | **PASS**                                                             |
| X11 IME (XIM fails without a GPUI patch)                   | Passes as shipped: `nihon` composes `にほん`, converts and commits `日本`; `zhongwen` commits `中文`                                  | **Fails as shipped:** `XIMClientError: Server send error code: BadProtocol`, XIM dropped, every key raw. **Passes patched**, as Wayland | **Fails as shipped:** no error, but Mozc chosen before the first key never applies (`nihon` raw; Pinyin works only after keys). **Passes patched**      | **PASS with `patches/gpui-pre-linux`**                               |
| Tabular numbers                                            | `1111111111` 61.01 px and `8888888888` 92.80 px, **the same with `tnum`**. Patched: both 97.27 px with `tnum`, proportional unchanged | Same                                                                                                                                    | Same                                                                                                                                                    | **PASS with the `gpui-pre` fallback fix**                            |

Memory with 10,000 rows against none: +10.5 MB on Wayland (88.2 to 98.7 MB),
+13.1 MB on X11 (86.6 to 99.7 MB). The line is +100 MB.

## Causes and fixes

- **Tabular numbers.** On Linux `.SystemUIFont` is "IBM Plex Sans"
  (hard-coded in `gpui-pre-linux`), which Omarchy, like most desktops, does
  not ship. `TextSystem::resolve_font_uncached` then walks its fallback stack
  with the bare entries (`font("Adwaita Sans")`), which carry no features and
  ask for Regular, so `tnum` never reached the shaper. The fix (part 4 of
  `patches/gpui-pre.patch`): a fallback family keeps the requested weight,
  style and features.
- **X11 IME.** `FocusIn` sent `CreateIc` (and `FocusOut` `ResetIc`) with input
  method 0 while `Open` was still in flight; fcitx5 answered `BadProtocol` and
  GPUI dropped XIM for the session. And GPUI never sent `XIM_SET_IC_FOCUS`, so
  fcitx5 learnt the focused context only from the first key. The fix
  (`patches/gpui-pre-linux.patch`): no IC request before the handshake has
  made the IC, and the IC is focused when it is made.
- **Rootful X11 at 30 fps** is the lab, not GPUI: with no window manager
  nothing gives the window focus. A desktop X11 session has one, as the Sway
  Xwayland rows show.
- **The lab's headless Sway has no keyboard** until a client makes one, so a
  window there is inactive and held at 27 fps (`frames_with_window_active`
  0). The runs above hold a `wtype` keyboard, as a desktop always has one.

## Variable font weights (fixed after the first pass)

The first pass found the app's Settings, Studio and Library pixel-identical
before and after the fallback fix: Medium and Semibold still drew Regular.
Adwaita Sans, the face `.SystemUIFont` falls back to here, is one variable
file (`wght` 100 to 900, default 400; `opsz` 14 to 32), and Linux drew text
with gpui_wgpu's `CosmicTextSystem`, which loads every face at its default
instance, gives the shaper the face's stored weight and rasterizes with no
variation coordinates.

The fix (part 2 of `patches/gpui-pre-linux.patch`): Linux draws with our copy
of that text system, where each weight the `wght` axis covers, other than its
default, gets its own loaded instance, shaped (cosmic-text) and rasterized
(swash) at that weight, its metrics read at the same coordinates. swash's
scaler shares one coordinate buffer across fonts and never clears it, so the
copy sets it on every draw: without that, a face drawn without coordinates
after an instance took the instance's weight (a Regular row measured 169.0 in
ink, the Semibold row's 169.75; set, 135.4).

The spike's new weight rows (`Go live with Videorc Studio` at 17 px, 400 to
700), Wayland and Sway's Xwayland, three runs each, identical across runs and
modes:

| Weight | Width before | Width after | Ink before | Ink after |
| ------ | ------------ | ----------- | ---------- | --------- |
| 400    | 191.48 px    | 191.48 px   | 135.4      | 135.4     |
| 500    | 191.48 px    | 193.51 px   | 135.4      | 152.0     |
| 600    | 191.48 px    | 195.52 px   | 136.2      | 169.8     |
| 700    | 191.48 px    | 197.50 px   | 134.0      | 183.6     |

Ink is the row's mean grey (x 1000) in the window shot. Scrolling (62.4 fps
Wayland, 60.0 X11), first paint (70 to 90 ms) and tabular numbers (97.27 px)
are unchanged. In the app, Studio, Settings and Library change in 3,850,
6,206 and 2,314 pixels, the same on Wayland and X11: titles, section labels
and selected tabs now draw at their weights; body text is unchanged.

A weight outside the axis now draws at its nearest end, as cosmic-text shapes
it: 950 measures 202.68 px (900's width) and 50 measures 181.16 px (100's),
where both drew Regular (191.48 px) before. A glyph cosmic-text takes from a
fallback face also draws at the weight it was shaped with. The lab could not
reach that path: on Warchief the only variable face is Adwaita Sans, and the
Bold rows set in Noto Sans Arabic (no Latin) with Adwaita Sans as their
fallback reach the text system already as Adwaita Sans at 700 (traced), so
they draw the same before and after.

`.SystemUIFont` stays on the fallback stack's first installed family. Chromium
draws `system-ui` on Linux in the desktop's interface font (GTK's
`gtk-font-name`; here `Adwaita Sans 11`), not fontconfig's `sans-serif`
(here Liberation Sans), so switching to fontconfig would move away from
Electron on this desktop. Reading the desktop's interface font is the
faithful fix, and is not in this change.

## Not closed here

- **The app asks for `tnum` nowhere.** Electron's renderer uses
  `tabular-nums` in 54 files; the GPUI app and kit have no tabular style, on
  any platform. GPUI now honours it on Linux when asked.
- The candidate window is a separate surface, so the window-only shots show
  composition inline but not the candidate list.

Evidence (Warchief): `~/videorc-lab/evidence/2026-12-05-s05-text-linux/`, a
summary JSON, log and window shot for every run; `ime-*` runs carry fcitx5's
log, the typed steps and a shot after each step. The weights:
`~/videorc-lab/evidence/2026-12-05-s05-weights-linux/` (`spike-*` runs, the
app's `app-{before,after}-{wayland,x11}-*` shots, and `debug/` for the
coordinate-buffer run).

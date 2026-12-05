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

## Not closed here

- **Weights on variable fonts.** Adwaita Sans, the face `.SystemUIFont` falls
  back to here, is one variable file. GPUI's Linux text system loads every
  face at its default instance, so Medium and Semibold still draw Regular in
  the app (the app's Settings, Studio and Library screens are pixel-identical
  before and after the fallback fix). A separate gap.
- **The app asks for `tnum` nowhere.** Electron's renderer uses
  `tabular-nums` in 54 files; the GPUI app and kit have no tabular style, on
  any platform. GPUI now honours it on Linux when asked.
- The candidate window is a separate surface, so the window-only shots show
  composition inline but not the candidate list.

Evidence (Warchief): `~/videorc-lab/evidence/2026-12-05-s05-text-linux/`, a
summary JSON, log and window shot for every run; `ime-*` runs carry fcitx5's
log, the typed steps and a shot after each step.

# Blind spots: the check on a Mac

Blind spots (plan 283) outlines on your own screen what your camera covers in
the viewers' picture, until you turn it off or for 10 or 3 seconds, recording
or not. Viewers must never see the outline. `pnpm smoke:blind-spots-capture`
proves that on a Mac, and the list below covers what needs eyes.

## The recording check (attended only)

With `virtual` it records a **display made for the run**: 1920x1080, beside the
real ones, without a window on it, and gone with the run
(`scripts/fixtures/virtual-display.m`). Nobody's screen is recorded. The screens
may flicker once as that display comes and goes. `main` or `screen:screencapturekit:<display id>` records a real screen
instead: **that needs its owner's yes for that run and that screen, and a second
run, or a retry of one clip, needs a new yes.**

It lays a moving test picture over the screen first; the menu bar, the Dock and a
16 px edge can still show. The app is a debug build on
an isolated profile, with the fixture camera and no microphone. Each clip, its
separate files and the profile are deleted as its pass ends, also when it fails.

1. Check out the commit and run `pnpm install --frozen-lockfile`. Quit Videorc
   and OBS. Give the terminal Screen Recording access; without it the check
   says SKIP and records nothing. The virtual display needs `cc` (Xcode's
   command line tools).
2. Dry run first: the command below with `VIDEORC_BLIND_SPOTS_CAPTURE_DRY=1`
   added. It records nothing. It brings the outline's window up, clear, and
   checks that it lies in front of the test picture. It must say `DRY good` for
   every pass, and its first line must name the agreed screen.
3. Run it:

   ```sh
   VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
   VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=virtual \
   pnpm smoke:blind-spots-capture
   ```

`VIDEORC_BLIND_SPOTS_CAPTURE_ONLY=on,look3` runs some passes, always after the
control.

A good run:

```text
PASS control: Screen file worst 0.0…, finished video worst 0, the app said 0.0…
PASS on: Screen file worst 0 …
PASS during: Screen file worst 0 …
PASS look10: Screen file worst 0 …
PASS look3: Screen file worst 0 …
PASS grab: finished video worst 0 …
```

- The test picture is at window level 100, just under the outline's own 101, and
  has no magenta in it: the marker is one. The test camera wears greens for the
  same reason.
- The outline lies exactly under the camera, so the finished video would hide
  a leak. The check reads every frame of the separate **Screen file** too: the
  same capture, without the camera.
- **control** keeps the outline out of the exclusion list on purpose. It must be
  found in the Screen file, as big as the app says, and be fully covered by the
  camera in the finished video. That is also the proof that it is in the right
  place. If the control fails, the check stops: the rest would prove nothing.
- **on** turns it on while nothing records. The outline must light, stay on
  another page (where the Preview rests), follow the camera to another corner
  from there, be lit through the recording and stay lit after Stop.
- **during** turns it on in the middle of the recording; **look10** and
  **look3** show it for a moment there, and it must go by itself.
- **grab** takes the fallback that records the screen through FFmpeg (4K at 60
  fps does). That grab can leave no window out, so the outline must go dark
  before it starts, stay dark, and come back after Stop. It makes one file, so
  the finished video is what the check reads.

Report the macOS version, every line and `blind-spots-capture.json`, which
holds numbers only. Don't run it again if a line fails: report it.

## What it costs

The same command with `VIDEORC_BLIND_SPOTS_CAPTURE_COST=1` records nothing. It
measures the CPU time of the app, the backend and WindowServer over 12 seconds
each, in the Studio and on another page, with the outline off and then on. Nothing
moves on the virtual display, so on and off must be the same within the noise. Report
the four `COST` lines.

## By eye, with test sources

An isolated profile, the test camera and a screen you may show. Nothing here
needs a recording of the real screen kept: delete the takes.

1. **Place.** Record with the camera in a corner. The outline sits where the
   camera is in the Preview, on the matching spot of the real screen. Repeat
   with Framing on Fill, a circle camera, and Focus zoom on.
2. **Second screen.** Share a screen beside, and one above or below, the main
   one: the outline is on the shared screen, not mirrored up or down.
3. **One window.** Share a window, move and resize it: the outline follows
   within a moment. Minimize it: the outline goes.
4. **Clicks and focus.** Click, select, scroll and type inside the outline, in
   another app. Nothing is swallowed and that app stays in front.
5. **It goes.** Hide screen, a takeover, a camera-only scene and hiding the
   camera each take it away, and it comes back after them.
6. **Turn on.** Not recording, it shows and stays: through Record and Stop, on
   every page, and with the Preview closed. "Turn off" takes it away at once.
   Quit with it on: after a restart it is on again.
7. **10 and 3 seconds.** Each shows it for that long, then it goes. Turned on
   during a look, it stays when the look's time ends.
8. **Looks.** The line reads on a white page and on a dark terminal, on a Retina
   and a plain screen.
9. **Full screen.** Over a full-screen app and on another Space it still shows.
10. **It follows while it stays on.** Change the scene, the camera's corner and
    size, the screen it shares, and that display's resolution or scale: the
    outline is right again within a moment, also from another page.
11. **Off is off.** With it off, no window named by Videorc is in the window list
    for it.

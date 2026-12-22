# Blind spots: the check on a Mac

While you record or are live, Blind spots (plan 283) outlines on your own
screen what your camera covers in the viewers' picture. Viewers must never see
the outline. `pnpm smoke:blind-spots-capture` proves that on a Mac, and the
list below covers what needs eyes.

## The recording check (attended only)

ScreenCaptureKit has no test display, so this records a real screen. **One run
is exactly three clips of about six seconds, and needs its owner's yes for that
run and that screen. A second run, or a retry of one clip, needs a new yes.** It
never picks a screen itself. It lays a moving test picture over that screen
first; the menu bar, the Dock and a 16 px edge of the desktop can still show.
The app is a debug build on an isolated profile, with the fixture camera and no
microphone. Each clip, its separate files and the profile are deleted as its
pass ends, also when it fails.

1. Check out the commit and run `pnpm install --frozen-lockfile`. Quit Videorc
   and OBS. Give the terminal Screen Recording access; without it the check
   says SKIP and records nothing.
2. Dry run first. It covers the screen for a moment in each pass and records
   nothing: the command below with `VIDEORC_BLIND_SPOTS_CAPTURE_DRY=1` added.
   It also brings the outline's window up, clear, and checks that it lies in
   front of the test picture. It must say `DRY good` three times, and its first
   line must name the agreed screen.
3. Run it once. `main` is the screen with the menu bar; for another one use
   `screen:screencapturekit:<display id>`.

   ```sh
   VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
   VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=main \
   pnpm smoke:blind-spots-capture
   ```

A good run:

```text
PASS control: Screen file worst 0.0…, finished video worst 0, the app said 0.0…
PASS before: Screen file worst 0 …
PASS during: Screen file worst 0 …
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
- **before** has the switch on before Record; **during** turns it on in the
  middle of the recording.

Report the macOS version, the three lines and `blind-spots-capture.json`, which
holds numbers only. Don't run it again if a line fails: report it.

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
5. **It goes.** Hide screen, a takeover, a camera-only scene, hiding the camera
   and Stop each take it away.
6. **Idle.** Not recording, there is no outline. "Show for 3 seconds" shows it
   for three seconds, then it goes.
7. **Looks.** The line reads on a white page and on a dark terminal, on a Retina
   and a plain screen.
8. **Full screen.** Over a full-screen app and on another Space it still shows.
9. **Cost.** With the switch on and nothing moving, Videorc's CPU is the same as
   with it off. With it off, no window named by Videorc is in the window list
   for it.

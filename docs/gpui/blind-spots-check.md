# Blind spots: the check on a Mac

Blind spots (plan 283) outlines on your own screen what your camera covers in
the viewers' picture, until you turn it off or for 10 or 3 seconds, recording
or not. Viewers must never see the outline. `pnpm smoke:blind-spots-capture`
proves that on a Mac, and the list below covers what needs eyes.

Until the agreed source is picked, no scene names a display
(`VIDEORC_SMOKE_NO_DISPLAY`): a scene's card takes a picture of the display its
scene names. Every scene is read back before the layout, the outline and
Record, and the check stops when one shows anything else. It is a debug build on
an isolated profile, with the fixture camera and no microphone.

## On someone's Mac: a test window, no file kept

```sh
VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=window \
pnpm smoke:blind-spots-capture
```

It shares one still test window. No display is captured. Clips runs for part of
it, so its ring holds a few seconds of the test window until the profile goes.

- **cost**: the CPU time of the app, the backend and WindowServer over 10
  seconds each, with the outline off, on, off and on again: in the Studio and on
  another page without Clips, then in the Studio with it (`clips` in each line).
  Compare lines with the same `clips` only: Clips keeps the backend drawing. A
  cost of the outline is what "on" adds beyond the gap between the two "off"
  lines. The test window has no shadow: with one, macOS sends it again and again,
  unchanged. It also reads back that the outline's window is not shareable
  (`none`).
- **look**: pictures of Videorc's own window with the popover open (off, during
  10 seconds, turned on, dark and light) and of the outline over the test
  window, each window captured alone by its number. It also checks that a look
  can't turn off what is on, that a look ends by itself, and that the outline
  follows the camera from another page, without Clips and with it.

## Recording a whole screen

Only this shows that a recording of a display leaves the outline out. **A
person's screen needs its owner's yes for that run and that screen; a second
run, or a retry of one clip, needs a new yes.** A hosted Mac runner's screen
belongs to nobody. A moving test picture is laid over the screen first; the menu
bar, the Dock and a 16 px edge can still show. Each clip, its separate files and
the profile are deleted as its pass ends, also when it fails.

1. Check out the commit and run `pnpm install --frozen-lockfile`. Quit Videorc
   and OBS. Give the terminal Screen Recording access; without it the check
   says SKIP and records nothing.
2. Dry run first: the command below with `VIDEORC_BLIND_SPOTS_CAPTURE_DRY=1`
   added. It records nothing. It brings the outline's window up, clear, and
   checks that it lies in front of the test picture. It must say `DRY good` for
   every pass, and its first line must name the agreed screen.
3. Run it. `main` is the screen with the menu bar; for another one use
   `screen:screencapturekit:<display id>`.

   ```sh
   VIDEORC_BLIND_SPOTS_CAPTURE_ATTENDED=1 \
   VIDEORC_BLIND_SPOTS_CAPTURE_SCREEN=main \
   pnpm smoke:blind-spots-capture
   ```

`VIDEORC_BLIND_SPOTS_CAPTURE_ONLY=on,look3` runs some passes, always after the
control.

`VIDEORC_BLIND_SPOTS_CAPTURE_SLOW=1` is for a slow hosted Mac only, never for
someone's own screen: waits are four times as long, clips can last 30 seconds,
Record is tried up to five times when the screen gives no picture in time, and a
pass that breaks off doesn't end the others. A Mac that can't keep up ends the
Screen file early (plan 200 D1), often before the outline is lit; there that file
is only judged for a leak, and the finished video has to bring the proof.

A good run:

```text
PASS control: Screen file worst 0.0… a leak covers 0.0…; finished video worst 0.0… a leak covers 0.0…
PASS on: Screen file worst 0 … finished video worst 0 … pictures drawn while lit …
PASS during: Screen file worst 0 … finished video worst 0 …
PASS look10: Screen file worst 0 … finished video worst 0 …
PASS look3: Screen file worst 0 … finished video worst 0 …
PASS grab: finished video worst 0 … pictures of the screen
PASS refused: … Turn off Blind spots, then record or go live again.
```

- The test picture is at window level 100, just under the outline's own 101, and
  has no magenta in it: the marker is one. The test camera wears greens for the
  same reason.
- The outline lies exactly under the camera, which would hide a leak. So the
  check paints the camera's whole box and the camera is round: a leak shows at
  its corners in the finished video, and whole in the separate **Screen file**,
  the same capture without the camera. Every frame of both is read.
- The test picture carries the time it was drawn, as black and white cells. Only
  pictures drawn while the app said the outline was lit count, and at least 10
  are needed: a clean file from before it was lit proves nothing.
- The `light:` line under each pass says when the outline lit and went dark, and
  what the capture said then. It goes dark for a moment when the capture starts
  over; that is what it should do.
- **control** keeps the outline out of the exclusion list on purpose. It must be
  found in the Screen file, as big as the app says, and in the finished video
  only at the camera's corners. That is also the proof that it is in the right
  place. If the control fails, the check stops: the rest would prove nothing.
- **on** turns it on while nothing records. The outline must light, stay on
  another page (where the Preview rests), follow the camera to another corner
  from there, be lit through the recording and stay lit after Stop.
- **during** turns it on in the middle of the recording; **look10** and
  **look3** show it for a moment there, and it must go by itself.
- **grab** records at 4K and 60 fps, set as in Output: such a recording takes
  the screen through FFmpeg. That grab can leave no window out, so the outline
  must go dark before it starts, stay dark, and come back after Stop. It makes
  one file, so the finished video is what the check reads, and it must be 3840 by 2160. A slow Mac may write fewer than 60 frames a second; the pass needs 10
  pictures of the screen.
- **refused** is the same with an app that never says its outline is dark. Record
  must be refused, in words that say what to do, and the outline comes back.
- FFmpeg picks a screen by its place in a list. With more than one screen it
  could record another, so **grab** and **refused** run only where there is one.

Report the macOS version, every line and `blind-spots-capture.json`, which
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

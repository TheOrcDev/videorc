# Notes stays out of Videorc's capture: the check on a Mac

`pnpm smoke:notes-capture` proves that Notes never shows in Videorc's own
screen capture in the GPUI app, also while its window comes onto the captured
screen. It is macOS only, and **attended only**.

## What it needs, and why

ScreenCaptureKit has no test display. The only proof is a real capture of a
real screen, so the check starts the app four times and records one screen of
the Mac for about five seconds each time.

- It never picks a screen. You name the one its owner agreed to.
- It covers that screen with a moving test picture. The menu bar, the Dock and
  a 16 px edge of the desktop can still show. Close or hide what is private
  first, or use a spare screen or a dummy display plug.
- The app is a debug build on an isolated profile. The note is a test note in
  a marker colour, never the streamer's. No camera or microphone is opened.
- Recordings are deleted once they are read. `VIDEORC_NOTES_CAPTURE_KEEP=1`
  keeps them.

## Run it

1. Check out the commit to check, then `pnpm install --frozen-lockfile`.
2. Give the terminal (or the dev app) Screen Recording access in System
   Settings, Privacy & Security, Screen & System Audio Recording. Without it
   the check says SKIP and why.
3. List the screens and pick the agreed one:

   ```sh
   swift -e 'import AppKit
   for s in NSScreen.screens {
     let id = s.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")]!
     print("screen:screencapturekit:\(id)", s.localizedName, s.frame)
   }'
   ```

4. Run it:

   ```sh
   VIDEORC_NOTES_CAPTURE_ATTENDED=1 \
   VIDEORC_NOTES_CAPTURE_SCREEN=screen:screencapturekit:<display id> \
   pnpm smoke:notes-capture
   ```

   Do a dry run first: the same command, with both variables, plus
   `VIDEORC_NOTES_CAPTURE_DRY=1`. It needs the screen's id to lay the test
   picture over it, so it covers that screen for a while in each pass, but it
   captures and records nothing. It only reads the window list (numbers, layers
   and frames). It must end with `DRY good in all four passes`: the test picture
   was over the whole screen, and Notes lay on it, in front, with a readable
   sharing type. Anything else says what was wrong: don't record then.

## What a good run says

```text
PASS opened: 0 of N frames show Notes, …
PASS opened-negative: … (more than 0 frames show Notes)
PASS restored: 0 of N frames show Notes, …
PASS restored-negative: … (more than 0 frames show Notes)
```

- **opened**: Notes is opened during the recording.
- **restored**: Notes is minimized when the recording starts, then restored.
- The **negative** runs keep Notes out of the exclusion list on purpose. If
  they don't find it, the check can't see Notes and proves nothing: stop and
  say so.
- In all four, Notes keeps a readable sharing type, so macOS can't hide it by
  itself. On 2026-12-22 (macOS 26.5.1) the negative runs found no Notes while
  it still had `sharingType = .none`, although it was in front of the test
  picture, so that run proved nothing. With a readable sharing type they found
  it in 104 of 215 and 117 of 166 frames, and the filter kept it out of all.
- `proves nothing` names what was wrong with the setup: the test picture missing
  or misplaced, Notes behind it, on another screen, not on screen, or not
  readable. `the screen was not captured` means the test picture didn't cover it.
- `did not come back` means the picture stayed held after Notes was filtered.

Report the macOS version, the four lines, `notes-capture.json` from the report
folder, and the backend log lines with `[videorc-capture-exclusion]` (they say
how long each filter change took).

## By hand, with the same screen and the same care

No API moves a window between Spaces, and two cases need eyes:

1. **Another Space.** Start `VIDEORC_NOTES_SMOKE_MARKER=1` with the dev app on
   an isolated profile. Open Notes, switch to an empty Space, start recording
   there, then switch back to the Space with Notes. Step through the recording
   frame by frame around the switch: no red window in any frame.
2. **The Dock.** With the Dock on the captured screen, minimize Notes during a
   recording and restore it. Look at the animation both ways, and at the small
   window picture in the Dock while Notes is minimized. The app doesn't control
   either picture: say what they show.
3. **Two screens.** Record one screen, open Notes on the other: the recording
   must keep moving without a pause, and Notes must show no red alert.
   Then drag Notes slowly across onto the recorded screen, mid-recording: from
   the first edge that crosses, no frame shows it.
4. **Opening feels right.** Notes should come up at once with no capture
   running, and within a moment during a recording, also while another app is
   in front (a Stream Deck key or an agent's `open_window`), and with no red
   alert. Quit with Notes open and launch again: it comes back the same way.
5. **30 frames a second.** Run the check again with Output at 30 fps. A Mac may
   hand over a frame or two from the old filter after it says the new one is
   in; the app allows 100 ms.
6. **Cost while minimized.** Record at 60 fps with Notes minimized from before
   Record, and compare the backend's CPU with Notes closed: the capture asks
   the window server once per frame then, and must not slow down.

## Notes playing its text (plan 281), on a Mac

The same rules: test sources and a test script only, never the streamer's
notes, and no camera or microphone.

1. **It works at all.** `VIDEORC_APP=gpui pnpm smoke:notes-prompter`
   (`VIDEORC_NOTES_PROMPTER_SCALE=2` on a Retina screen). It opens no real
   device and records a test pattern. Every line must say PASS; a SKIP names
   its reason.
2. **What it costs.** With a release build:
   `pnpm perf:gpui -- --binary <target>/release/Videorc --phases prompter --runs 3 --rec-s 30`.
   The `prompter` line gives paused, playing and the points between them. The
   limit is 3 points on an M4. Report the three numbers and the text redraws a
   second.
3. **It stays out of the recording.** Run `smoke:notes-capture` as above, then
   once by hand on the same screen: press Play in Notes during the recording,
   let it count in and run for ten seconds, press Space twice, and step through
   the file. No frame shows Notes.
4. **It feels right.** Read a page out loud at 150 words a minute with another
   app in front. The text must glide without a jerk at S, L and XL, stop at once
   on Space, and go on without a jump. A drag on the trackpad moves it, and it
   plays on a second later. Wake the Mac from sleep: it waits, paused.
5. **Keys and voices.** `+` and `=` both make it faster, `D` doesn't change the
   theme while it plays, a clicker's Page Up and Page Down move by paragraph.
   With VoiceOver on, the page is named and its paragraphs read in order; Tab
   reaches each control and Space presses it.
   The pace is a field named "Words a minute": click it, type 180 and press
   Return while the text moves (it speeds up without a jump), type 999 (300) and
   a word (the old number), and press Escape in it (the old number, still
   playing). VoiceOver reads its name and number.
6. **The display stays awake** while it plays, with nothing recording:
   `pmset -g assertions` lists Videorc's reason, and no longer after a pause.

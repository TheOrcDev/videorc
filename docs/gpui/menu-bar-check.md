# The Mac menu bar item: the check on a Mac

For the quick actions of plan 265 D10 and D11 (PR #3332). Everything runs in
the smoke's own temporary profile, whose scenes all show the test picture, and
on its synthetic microphone. Never use the owner's camera, microphone, screen,
Notes or Library, never go live, and never run it while the owner records or
streams. The smoke stops by itself, also during a hold, as soon as a scene or a
picked source is anything but a test one: pick nothing in Sources and add no new
scene.

## 1. The smoke

```bash
pnpm smoke:status-item -- --out <a folder of yours>
```

It must end with `ALL 9/9 MENU BAR ITEM CHECKS PASSED`. S9 is the new step. It
also covers most of step 2 below: which window is in front with the main window
closed, with the window minimized, and with the main window open, read from
AppKit by window number. It brings its own Videorc to the front to do so, as
its older steps do. Whether the main window stays behind another app is for a
person: "Open Videorc" has just raised it when the smoke looks.

## 2. By hand

```bash
pnpm smoke:status-item -- --hold
```

It stops twice and prints `HOLD`. Two Videorc icons are in the menu bar when
the owner's own app runs: quit nothing of theirs, and use the one whose menu
lists "Menu one" and "Menu two" under Switch scene.

### At the first stop (nothing running)

Open the main window once with Open Videorc.

1. **The menu.** Words and order, top to bottom: Ready · Start recording |
   Hide screen · Mute microphone · Switch scene | Open Videorc · Open Notes ·
   Open Stream Manager · Show last recording | Quit Videorc. Turn Clips on in
   Output: Save clip comes between Mute microphone and Switch scene. Do step 3
   before you record: the smoke's engine opens no microphone, so a recording
   takes Mute microphone out of this menu.
2. **Only its window comes forward.** Put another app in front of Videorc's
   main window, click in that app, then pick Open Notes. Notes comes up in
   front with the keyboard in it, and the main window stays behind the other
   app. Do it again with Notes already open, with Notes minimized in the Dock,
   and with the main window closed (it must stay closed). Then all of it with
   Open Stream Manager.
3. **Mute.** Pick Mute microphone: the tick is there the next time the menu
   opens, and Studio → Audio is muted. Unmute in the Studio: the tick is gone.
4. **Hide.** Pick Hide screen: no question, and the Studio says Screen hidden.
   The menu now says Show screen.
5. **An open menu holds still.** Open the menu, leave it open and press the
   Hide screen shortcut (⌃⌥H). The row still says Hide screen, nothing moves,
   and picking it leaves the screen hidden. Open the menu again: Show screen.
   If macOS holds the shortcut back until the menu closes, say so and go on:
   the smoke covers the rest.
6. **Scenes.** Hover Switch scene: the scenes in the Studio's order, a tick on
   the current one. Pick another. Leave the list open for ten seconds while a
   recording runs: the clock ticks and the list stays open.
7. **Many scenes.** Duplicate a scene in the Studio (never Add scene, which
   takes a real screen) until the list is taller than the screen: it scrolls.
8. **Save clip.** With Clips on for 30 seconds, pick it: the same message as
   the Stream Manager's Clip gives. Turn Clips off again.
9. **Show last recording.** Record a few seconds, stop, and open the menu at
   once: the entry is there, for the recording that just ended, not the one
   before. "Saving MP4…" shows under it while it saves, if it takes long enough
   to see. Open the menu again a little later and pick it: Finder opens on that
   same recording. Move that file to another folder, open the menu twice: the
   entry is dimmed, and "The local recording file is missing." is under it. Put
   the file back.
10. **Keyboard and VoiceOver.** ⌃F8, arrow to the icon, ↓ opens the menu; the
    arrows, → into Switch scene, Return and Esc work. VoiceOver reads each
    row, "dimmed" where it is, and the tick on Mute microphone and the scene.
11. **Idle cost.** With the menu closed and nothing running, Videorc's CPU in
    Activity Monitor is the same with Show Videorc in the menu bar on and off.

Stop any recording, turn Clips off, show the screen, then press Enter.

### At the second stop (a seeded on-air session, nothing is sent)

12. The first rows are On air with its clock and End livestream, then the same
    list. Do not pick End livestream. Press Enter.

## 3. Pictures for the owner

Six: nothing running, recording, and on air, each in light and dark (System
Settings → Appearance; put it back). Capture only the open menu and the icon,
with a plain test window behind it, so nothing of the owner's desktop shows.
Record's picture is taken at the first stop. If a word or the order is not
what the page "Mac menu bar: the new menu" shows, say so.

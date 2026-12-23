# Plan 281: A teleprompter in Notes

> **Executor instructions**: the owner said to build it now (D4). Work the
> slices in order. Each slice names its "Done when"
> check and its "Prove it" step. PRs are drafts until their batch is done; one
> PR per area (`AGENTS.md` batching rules apply, and they go in any brief
> handed to a helper agent). Changes to shared components go to `videorc-ui`
> first and come here with `pnpm ui:sync --flavour gpui`.

## Status

- **Asked by** the owner on 2026-12-22 (W59): "plan out to add teleprompter to
  our notes, so we should be able to play it and letters going down, think
  about what good teleprompter apps have that we can implement, make a
  complete plan".
- **State:** S1 BUILT 2026-12-22, not merged: videorc #3331, on top of
  the Notes fix below, and its kit part videorc-ui #162. The owner answered the four
  questions on the Live page (D1 to D4 below): inside Notes, everything free,
  voice after the first version, and built **now, 2026-12-22**, not after Point.
  Open for S1: the Mac and Windows checks, and the owner's look at it.
- **Already fixed apart from this plan:** what S1a found about Notes as it is
  today on the Mac has its own PR (#3329, branch `fix/notes-hidden-before-shown`), for
  the release after 0.39.11.
- **Base:** `origin/main` `64a4c1629` (2026-12-22, 0.39.11).
- **Scope:** the GPUI app on macOS, Windows and Linux. Not the Electron app.
- **Route:** Claude Hub Opus builds (UI, capture, risky parts); Neon reviews.
  In S4 and S7, Neon can take the pure parsing and matching modules as a lane.
- **Reading of the request:** "letters going down" is taken as what every
  teleprompter does: the script plays by itself, and the words move **up**
  past a fixed reading line while you read down the page.
- **Needs plan 278's F5** (`local_stt`) for S7 only. The owner stopped F5 on
  2026-12-23, so S7 can't start without a new decision. Nothing else here
  waits for another plan.

## What the creator gets

Write a script in Notes, press **Play**, and the text scrolls at your reading
pace past a line near the top of the window. Press Space to stop, ↑ to go
back a line, − and = to change pace while you talk. The window stays out of
your recording where the system allows it, and says so plainly where it
doesn't. Later slices start it with Record, let you run it from any app, your
phone or a Stream Deck, and make it wait when you stop talking. Following your
words (S7) is on hold.

## How Notes works today

Read in the code of the base commit.

| Piece                     | What it does                                                                                                                                                                                        | Where                                                                                                                            |
| ------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| Window                    | One native window, ⇧⌘N (Ctrl+Shift+N), 640×420 by default, 360×240 at least. Header, one plain-text editor, status bar (words, Saved, "Hidden from recordings and streams", text size, Keep on top) | `apps/videorc/src/screens/notes/window.rs:200-228`, `:567-772`; `frame.rs:20-23`                                                 |
| Text                      | One script, plain text, no formatting, up to 1,000,000 characters. Three sizes: 18, 24, 32 px, line height 1.45                                                                                     | `crates/videorc-app-core/src/notes/view.rs:49-55`, `copy.rs:56`; `crates/videorc-kit/src/textarea.rs:131`                        |
| Storage                   | `notes-window.json` in the app's data folder: text, size, frame, Keep on top, open. Written at every change. An unreadable file is never overwritten. Unknown keys are kept                         | `notes/view.rs:124-142`; `screens/notes/frame.rs:112-127`; `desktop/window_frames.rs:488-554`                                    |
| Scroll                    | By hand only. Nothing moves by itself                                                                                                                                                               | `notes/window.rs:544-553`                                                                                                        |
| Pointer                   | The I-beam is covered by an arrow, because the window is hidden from capture and the pointer is not                                                                                                 | `notes/window.rs:536-553`                                                                                                        |
| Keys                      | ⇧⌘N opens and closes it; Escape leaves the editor. No global key for Notes                                                                                                                          | `crates/videorc-app-core/src/desktop/menu.rs:119-124`; `notes/window.rs:351-362`                                                 |
| Phone remote, Stream Deck | Only "bring Notes forward" (`windowFront`). No text ever goes to a phone                                                                                                                            | `crates/videorc-backend/src/remote_control.rs` (`WindowFront`); `docs/remote-control.md:202`; `remote_lan.rs:813` (`LAN_EVENTS`) |
| Agents (MCP)              | `notes` reads, appends, or replaces the text (replacing asks first); `open_window` brings it forward                                                                                                | `protocol-fixtures/agent-tools.json`; `studio/agent_notes.rs`; `notes/window.rs:119-169`                                         |
| Sidekick                  | No link. The `notes` tool is marked `"buddy": false`, so Sidekick can't read or change Notes. This plan keeps that                                                                                  | `protocol-fixtures/agent-tools.json`                                                                                             |
| Name                      | The window is **Notes**. The glossary says to avoid "Teleprompter" as its name                                                                                                                      | `CONTEXT.md:468-470`                                                                                                             |

### What is really hidden, and where ("vampire notes")

| Where you record or share                                | Notes in the picture?                                                     | How, and the evidence                                                                                                                                                                                                                                                                                                                                                                      |
| -------------------------------------------------------- | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Mac**, Videorc's own recording, stream, Clips, Preview | **Hidden**, with a possible gap while it opens (below)                    | Videorc's own ScreenCaptureKit filter leaves the window out by id: `crates/videorc-app-core/src/desktop/capture_protection.rs:126-144`, `apps/videorc/src/app/hide.rs:12-17`, `crates/videorc-backend/src/preview_screen.rs:8332`. The smoke `notes-window-invisible` is Mac only, starts the **Electron** app unless `VIDEORC_APP=gpui` is set, and opens Notes only before the recording |
| **Mac**, other apps (Zoom, Meet, OBS, QuickTime)         | **Visible** on macOS 15 and later. Hidden from older capture methods only | `NSWindow.sharingType = .none` (`platform/macos/mod.rs:424`) no longer stops ScreenCaptureKit: `hide.rs:19-22`, plan 263, and [Electron's docs](https://www.electronjs.org/docs/latest/api/browser-window)                                                                                                                                                                                 |
| **Mac**, FFmpeg's own display grab (fallback)            | **Not covered by our filter**                                             | The legacy graph grabs the display itself (`recording.rs:3780`; plan 263, "What it will still appear in")                                                                                                                                                                                                                                                                                  |
| **Windows**, Videorc and every other app                 | **Hidden** (Windows 10 version 2004 and later)                            | `WDA_EXCLUDEFROMCAPTURE`, read back after it is set: `platform/windows/mod.rs:593-628`. Checked by hand as W09 and P1547 in `docs/gpui/parity.md`                                                                                                                                                                                                                                          |
| **Linux**, everywhere                                    | **Visible.** Videorc can't hide it, and Notes says so in a red alert      | `platform/linux/mod.rs:307`; the alert at `notes/window.rs:685-700`; the screen portal has no way to leave a window out (`linux_portal_capture.rs`)                                                                                                                                                                                                                                        |

**Three weak spots on the Mac**, found by reading, not measured:

1. **The opening moment.** Notes is on screen first, and then its id travels
   to the running capture (`notes/window.rs:290` → `hide.rs` watch →
   `main.rs:849-859` → `studio/mod.rs:3355`). On macOS 15 and later nothing
   else hides it until that update lands, so opening Notes **during** a
   recording may show it for a moment.
2. **The promise is not checked.** The footer says "Hidden from recordings
   and streams" as soon as `sharingType` is set (`notes/window.rs:290-294`),
   not when the capture confirms it. The confirmation exists
   (`matchedProtectedWindowIds`) and the ring light already waits for it
   (`apps/videorc/src/ring_light/mod.rs:73-105`). Notes doesn't.

3. **Coming back.** If the recording starts while Notes is minimized or on
   another desktop, the capture doesn't list it, so the filter doesn't hold
   it. Its id hasn't changed when it comes back, so nothing is sent again
   (`studio/mod.rs:3358-3360`). Neon found this one.

A teleprompter makes people open Notes while recording, so all three are fixed first, in a
PR of their own (Status).

**Linux, honestly.** The text can't be kept out of a recording by Videorc.
The desktop sometimes can, and a person has to set it:

- Hyprland: the `no_screen_share` window rule draws a **black box** in the
  window's place ([wiki](https://wiki.hypr.land/configuring/core/rules/window-rules/)).
  Viewers see the box, not the words.
- KDE Plasma 6.6 adds Hide from Screencast on a window's title bar menu
  ([changelog](https://kde.org/announcements/changelogs/plasma/6/6.5.5-6.6.0/));
  permanent rules are announced for the release after it
  ([KDE](https://blogs.kde.org/2026/02/21/this-week-in-plasma-6.6-is-here/)).
- GNOME, Sway and X11: nothing found that we can rely on.
- An agent's look at the screen and Point's screen reading see it too.
- What always works: put Notes on a screen you don't capture, or capture one
  window instead of the screen. The alert says this first.

### What we can reuse, and what isn't there

| Piece                            | State                                                                                                                                                                            |
| -------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **On-device speech recognition** | **Not there yet.** Captions (plan 175) and Point's hearing (274 S1) both use the cloud. Plan 278 F5 planned it, and the owner stopped it on 2026-12-23. Nothing of it is on main |
| Its foundations                  | On main: ONNX Runtime shipped on Linux (F3a, #3290) and the model store with checked downloads (F3b, #3291)                                                                      |
| "Is someone talking?"            | There: `audio.levels`, the microphone's peak and RMS about 20 times a second, recording or idle (`studio/audio_levels.rs`, `videorc-protocol/src/lib.rs:2539-2598`)              |
| Microphone while idle            | There: the warm microphone sends about 20 levels a second while Studio is visible (`warm_microphone.rs`)                                                                         |
| Global shortcuts                 | There, in one table (`desktop/global_shortcuts.rs`). Taken by default: Control+Alt+H, Control+Alt+Z and the scene positions. None on Linux Wayland without the shortcuts portal  |
| Phone remote and Stream Deck     | There. New intents need an allowlisted projection and a leak argument                                                                                                            |
| Scenes                           | There. A scene has a stable id, so a script can point at one (`scenes/model.rs:68`)                                                                                              |
| Countdown (plan 268)             | Not reusable. It is an on-stream takeover of 10 s or more, and viewers see it. The count-in here is private, inside Notes                                                        |
| Clean cut                        | There. It finds retakes with the cloud and proposes cuts (`clean_cut/edl.rs`). S6 can hand it exact retake points                                                                |
| Markers                          | There, with labels, on the recording's own time (`session_markers.rs`)                                                                                                           |
| Display sleep guard              | There, but it holds for one reason only, recording or live (`app/sleep.rs:21-59`). S1 lets two holders share it                                                                  |

## What good teleprompters do

From their own pages and docs, read 2026-12-22. "Hidden" and "recovers from
ad-libs" are the makers' claims; no app was tested. Links are in Sources.

### Must have (S1 to S3)

| Feature                                       | Who does it                                      | Why                                                                                                  |
| --------------------------------------------- | ------------------------------------------------ | ---------------------------------------------------------------------------------------------------- |
| Play and pause on one key                     | All                                              | The whole point                                                                                      |
| Pace in words a minute, changed while talking | BIGVU (WPM), Elgato (1.0x is about 150 WPM)      | A pace that means something, and stays the same when the text gets bigger                            |
| A reading line, with read text dimmed         | Elgato, Speakflow, Descript, QPrompt             | The eye finds its place at once after looking away                                                   |
| Back a line, back a paragraph                 | PromptSmart, Speakflow, Prompter Studio          | Everyone fluffs a line                                                                               |
| Text size, and a narrow column                | All                                              | Short lines near the lens keep the eyes still                                                        |
| Time left                                     | Teleprompter Premium+, Teleprompter Pro, QPrompt | Tells you if the script fits                                                                         |
| Count-in before it moves                      | Speakflow, Docked Teleprompter, Teleprompter Pro | Time to look up                                                                                      |
| Start and stop with Record                    | Descript, Docked Teleprompter                    | One press. Docked Teleprompter moves only once the recording is confirmed: right, and we do the same |
| Control without the window in front           | Most: keys, pedals, clickers, phone, Stream Deck | You are clicking in another app while you read                                                       |
| Honest about being hidden                     | Few say what the system really allows            | Ours must never promise what macOS or Linux won't do                                                 |

### Worth having (S4 to S8)

| Feature                                    | Who does it                                          | Why                                                    |
| ------------------------------------------ | ---------------------------------------------------- | ------------------------------------------------------ |
| Waits when you stop talking                | BIGVU, Moody, Notchie, NotchPrompter                 | Simple, any language, no speech model                  |
| Follows your words                         | PromptSmart (on-device), Elgato, Speakflow, Textream | The best mode when it works. Ours only on-device       |
| Several scripts                            | Speakflow, Elgato, Teleprompter Premium+             | People keep more than one                              |
| Notes to self and pauses in the text       | BIGVU, Speakflow, Teleprompter Premium+ (brackets)   | "[smile]" should show, and not count as words          |
| Place it under the camera                  | Elgato, Notchie, Textream                            | Eyes stay near the lens                                |
| Mirror for glass prompters, second display | Most                                                 | Needed with prompter hardware. Costly in GPUI, so late |
| Easier letter shapes                       | Elgato, NotchPrompter (OpenDyslexic)                 | Helps some readers; a font to license and ship         |

### Skip

| Feature                           | Why                                                                                                       |
| --------------------------------- | --------------------------------------------------------------------------------------------------------- |
| See-through, click-through window | Videorc's windows are solid by the owner's design rule. Being hidden from the recording does the real job |
| Cloud speech for following        | No audio leaves the computer for this                                                                     |
| Script text on the phone          | It would put private words on a network page. The phone gets buttons, never text                          |
| Volume keys, gamepads, MIDI       | Global keys, clickers and Stream Deck cover them                                                          |
| An AI script writer               | Agents can already write to Notes                                                                         |
| Voice commands ("go next")        | They end up in the recording                                                                              |
| Rich text, colours, imports       | Plain text stays plain. Paste works                                                                       |

### Only Videorc can do these, because it is the recorder too

1. **It knows when recording has really started**, on every way to start it,
   and counts you in from there (S2).
2. **It is left out of our own recording, and checks that it is** (S1).
3. **"Back a paragraph" tells Clean cut where you fluffed.** The retake is
   already found when you stop (S6).
4. **Headings in the script become markers in the recording** as you pass
   them, ready for chapters (S6).
5. **The script can change the scene**: `[scene: Demo]` switches when you
   reach it (S6).
6. **A script for each scene** (S4). We found no other app that does it.

## The exact behaviour

### One window, two views

Notes keeps its one window. **Play** in the status bar swaps the editor for
the play view; **Edit** (or Escape) swaps back. Same window instance, so the
capture protection is never re-applied and never at risk (D2). Everything of
the play view draws inside this window: no tooltip, menu, toast or
notification outside it ever carries script text.

The play view: the text in one column; a **reading line** 30 % from the top,
shown as a small mark in both margins, never a coloured bar; lines above it in
the muted text colour; the arrow pointer, as today. Under it a control row
holds Play or Pause, back a line, the pace and the text size, and wraps at the
window's least width. The status bar below says the state, the time left, and
whether the window is hidden. A thin progress line sits between text and
controls and moves once a second.

### States

| State        | What shows                                  | Leaves by                                                                                                           |
| ------------ | ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| **Editing**  | Today's editor                              | Play                                                                                                                |
| **Counting** | 3, 2, 1 at the reading line; the text still | The end (Playing); Space or Escape (Paused, no jump)                                                                |
| **Playing**  | Text moving                                 | Space (Paused); the last line reaching the reading line (Ended); Escape (Editing); the window out of sight (Paused) |
| **Held**     | You are scrolling; the text is yours        | 1 s after the last wheel or drag it plays on from there                                                             |
| **Waiting**  | S5 and S7: you stopped talking              | You talk again                                                                                                      |
| **Paused**   | Still, at the same word                     | Space                                                                                                               |
| **Ended**    | Last line at the reading line, "End"        | Space starts from the top; ↑ goes back and pauses                                                                   |

**The place is a character in the text plus how far through its line you are,
never a number of pixels.** Every layout change keeps that word on the reading
line.

### Edge cases

| Case                                            | What happens                                                                                                                                                                                                                                                               |
| ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Where Play starts                               | At the caret's line. At the top when the caret is at the very end (you just finished typing) or was never placed                                                                                                                                                           |
| Editing while playing                           | The play view is read-only. Escape stops it and puts the caret on the reading line's word; Play goes on from the caret                                                                                                                                                     |
| The text changes underneath (an agent)          | Added at the end: it plays on. Replaced: it pauses at the top and says "Notes changed."                                                                                                                                                                                    |
| Empty text                                      | Play is off, with the reason "Write something first."                                                                                                                                                                                                                      |
| One line, or a script shorter than the window   | It still moves from the reading line to its end, then Ended. Space below the text lets the last line reach the line                                                                                                                                                        |
| Very long (1,000,000 characters)                | Only the paragraphs in and near view are laid out. Heights outside view are estimated and corrected without moving the word at the line. Play starts within 100 ms                                                                                                         |
| Resizing while playing                          | Re-wrapped at once, the same word on the line, still playing                                                                                                                                                                                                               |
| Text size or width changed while playing        | The same. Words a minute stay the same, so the pixels a second change                                                                                                                                                                                                      |
| Pace changed while playing                      | Takes effect over 200 ms, so the text doesn't jerk                                                                                                                                                                                                                         |
| Started while recording                         | Nothing in the recording changes. Notes takes no focus from the app you're recording unless you click it                                                                                                                                                                   |
| Another app in front                            | It plays on. That is the normal case                                                                                                                                                                                                                                       |
| A click on a line                               | That line goes to the reading line, playing or paused. A drag scrolls instead                                                                                                                                                                                              |
| Minimized, fully covered, or on another desktop | Pauses after 1 s once the system says the window can't be seen, and doesn't restart by itself. macOS reports all three. Windows reports only minimized. Wayland reports it on newer desktops. X11 rarely reports being covered (`patches/gpui-pre/src/platform.rs:92-105`) |
| Moved to another display                        | Plays on; steps follow that display's scale and refresh. Its place is remembered as today                                                                                                                                                                                  |
| A display unplugged                             | The window comes back on a remaining display (`clamp_frame_to_work_area`), playing                                                                                                                                                                                         |
| Sleep and wake, or the app stalls               | Any gap over 500 ms moves the text by nothing. After sleep it is Paused at the same word. While Playing the display is kept awake, as while recording                                                                                                                      |
| Closed while playing                            | Stops. Opening it again starts in Editing with the caret at the last place (kept until the app quits)                                                                                                                                                                      |
| Recording stops                                 | With Start with Record on: pauses and keeps its place, so the next take can go on or go back. Off: nothing                                                                                                                                                                 |
| Notes is closed when recording starts           | Nothing. Start with Record never opens a window                                                                                                                                                                                                                            |
| Recording fails to start                        | The text never moved, because it waits for the confirmed start                                                                                                                                                                                                             |
| Notes couldn't load its text                    | Play is off; today's error and Retry stay                                                                                                                                                                                                                                  |
| Right-to-left text                              | A right-to-left paragraph starts at the right. Movement is the same. Mixed lines follow the text system's own order                                                                                                                                                        |
| Chinese, Japanese, Thai                         | No spaces to count, so pace uses characters: two count as one word                                                                                                                                                                                                         |

### Pace

- 60 to 300 words a minute, **150** by default: − and + go in steps of 5, and
  the number between them is a field for any whole number (the owner asked for
  it on 2026-12-23). Return or leaving it applies the number, Escape puts the
  old one back, a number out of range becomes the nearest allowed one, and
  anything else the old one. Boyd's
  _Broadcast Journalism_ puts a comfortable range at 140 to 220 and the BBC
  World Service at 140 to 160; Elgato uses 150, BIGVU 160.
- The text moves at one steady speed:
  `line height × (WPM ÷ 60) ÷ words in a full line`. Blank and short lines
  then give a natural breath, and nothing lurches at a one-word line.
- **Time left** is the distance left divided by that speed, so it is what
  really happens, breaths included.

### Keys

In the play view (plain keys are free there; while the pace field has the
focus they are the field's, and Return or Escape gives them back):

| Key                               | Does                                                          |
| --------------------------------- | ------------------------------------------------------------- |
| Space                             | Play or pause                                                 |
| ↑ / ↓                             | Back or forward one line                                      |
| Page Up / Page Down, ← / →        | Back or forward one paragraph. Clickers send one or the other |
| − / =                             | Slower or faster by 5                                         |
| Home, or ⌘↑ (Ctrl+↑)              | To the top. Many laptops have no Home key                     |
| Escape                            | Back to editing                                               |
| ⌘Enter (Ctrl+Enter) in the editor | Play                                                          |

- **No clash:** the play view has its own key context. Space records on the
  Studio page only (`studio/mod.rs:96`). **D is switched off here**: outside
  text fields it flips the whole app between dark and light
  (`app/menus.rs:611-615`), which mid-take would light up your face. ⌘Enter is
  used in the Go Live dialog and the Say box, not in Notes. A test walks
  `app_shortcuts` and the Notes context.
- The keys work wherever the focus is in the play view: a click on Keep on top
  or a text size gives the focus back, so Space always pauses.
- **Global keys** (S2), all **unset** at first, like Point here and the ring
  light: Play or pause Notes, Notes back a line, Notes slower, Notes faster.
  On macOS, Windows and X11 they are registered only while Notes is open, so
  a key is never taken from every app for nothing, and Settings shows them as
  set, not failed, while it is closed. On Wayland they stay bound and do
  nothing while Notes is closed: changing the list there reopens the
  desktop's permission dialog (`app/hotkeys.rs:612-626`). No Control+Alt
  default: with AltGr those type letters on some keyboards (AltGr+N is ń in
  Polish).

## How it works

### Smooth, and cheap

An endless GPUI animation asks for every frame and rebuilds the window each
time, 60 or 120 times a second. We don't do that.

**The fact that makes it cheap:** GPUI draws text only on whole device pixels
up and down (`SUBPIXEL_VARIANTS_Y = 1`, `patches/gpui-pre/src/text_system.rs:53`;
`window.rs:5409-5421`). A frame that moves the text less than one pixel looks
exactly the same. So we redraw **only when the text has moved one more device
pixel**, and never more than 60 times a second.

Worked out for the default window (596 px of text, 150 WPM, a letter about
half its height wide; estimates, S1 measures them):

| Text size      | Speed   | Redraws a second, normal display | Redraws a second, Retina (2x) |
| -------------- | ------- | -------------------------------- | ----------------------------- |
| 24 px (Medium) | 10 px/s | 10                               | 20                            |
| 32 px (Large)  | 18 px/s | 18                               | 36                            |
| 48 px (new)    | 40 px/s | 40                               | 60 (capped)                   |

- One timer sleeps until the next pixel is due, then asks the play view to
  draw. The place is **worked out from the clock at each draw**, never added
  up, so a late tick can't make it drift.
- The header and status bar are **cached views** (`Entity::cached`,
  `patches/gpui-pre/src/view.rs:258`). Being separate isn't enough: a change
  marks every view above it too, so Notes itself renders each time
  (`window.rs:2580-2592`). Time left changes once a second. The Studio window
  is not touched.
- Only lines in view are shaped and drawn, and shaped lines are kept.
- **Paused, Ended, Editing or Waiting: no timer, no redraw, no cost.** The
  count-in draws three times.

**The number to hold.** Added CPU of the app while playing, in % of one core,
release build, `pnpm perf:gpui` with a new `prompter` window, 60 s, median of
three:

| State                                                      | Budget                                                                                                   |
| ---------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Playing, 32 px, 150 WPM, Retina, idle or recording, Mac M4 | **at most 3.0 points** over the same state without it                                                    |
| The same on plan 280's Linux and Windows machines          | at most 5.0 points                                                                                       |
| Paused                                                     | **0 redraws** over 60 s (counted), and inside the bench's noise                                          |
| Redraws while playing                                      | device pixels moved, or 60 a second if that is less, within 5 % (counted, so it can gate on any machine) |
| Recording                                                  | no extra dropped or late frame (`pnpm smoke:recording-performance`)                                      |

For scale (plan 280, M4): recording 1080p30 costs 12.7 % for the app and the
backend **together**; the app's own part is 5.2 %, of which the recording dot's
15 presents a second of the whole main window are 2.9. So 3 points is a lot for
the app, and it is a ceiling, not a goal. At the dot's price 36 redraws a second
would be about 7 points. Notes is a far smaller window, but it rebuilds rather
than only presents, so its cost is **not known yet**. S1 measures it before any
UI is built.

**It missed at first, and is inside now (2026-12-23, #3369).** 0.39.12 cost
4.39 points on an M4: about half of the main thread's time was drawing the
whole Notes window for each pixel. A step now moves the text already painted
and presents the window again, without drawing it: a step is a whole device
pixel, so the letters are the same pictures one pixel up. Our GPUI does that
for subpixel text and emoji too (`Scene::slide`, `patches/gpui-pre.patch` part
10); GPUI's own sliding, for the recording dot, moves single-colour sprites
only. Measured back to back on that M4 (built-in display, 120 Hz, scale 2, a
second 30 Hz monitor connected): **3.58 points before, 2.42 after**, 30 steps a
second in both. The 4.39 was with the built-in display alone; the new build is
not measured that way yet.

If it misses the budget again: move two pixels at a time (half the steps, a
coarser one), or offer Line by line first on that machine. Both change what
the reader sees, so the owner decides.

**Known limit:** steps are whole pixels, so on a 60 Hz display 36 steps a
second fall one or two frames apart, and on a normal-density display slow small
text moves only 10 to 18 pixels a second. It can look slightly stepped. Every
GPUI scroll has this. The owner's eye decides in S1. The fix would be
quarter-pixel text positions in the GPUI patch we already carry, at up to four
times the redraws, measured first.

### Parts

| Part                                                                                                                                                                                  | Lives in                                                                                                                               |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| **Prompter view**: a read-only column of paragraphs that lays out only what is in view, keeps a word on the reading line, dims what's above, handles right-to-left, reports each line | **UI kit** (`videorc-ui`, GPUI flavour, item `prompter`), with a gallery page: light, dark, high contrast, right-to-left, long text    |
| **Pace stepper** (− 150 +)                                                                                                                                                            | **UI kit**, only if no existing piece fits; first try two icon buttons and `tabular_nums`                                              |
| Play button, menus, status bar, sizes                                                                                                                                                 | Existing kit pieces (`button`, `segmented_control`, `status_bar`, `kbd`, `switch`)                                                     |
| State machine, pace, time left, place in the text, cue marks                                                                                                                          | **App core**, pure: `crates/videorc-app-core/src/notes/prompter.rs`, `cues.rs`. Time comes in as a value, so every rule is a unit test |
| Window, timer, keys, sleep guard, Record link                                                                                                                                         | **App**: `apps/videorc/src/screens/notes/` (`play.rs` new)                                                                             |
| Waiting for you (S5)                                                                                                                                                                  | **App core**, pure, on the `audio.levels` it already gets                                                                              |
| Following words (S7)                                                                                                                                                                  | **Backend**: F5's words matched beside the microphone tap; it sends the app places in the text, never words                            |

Design follows the `videorc-design` skill: solid window, no tint, no coloured
reading line, state in one quiet word, one primary button (Play).

### Waiting for you (S5), any language

The simplest voice mode, and the one that works everywhere. The text moves
while you talk and stops when you stop.

- **No new audio code.** The backend already sends the microphone's level
  (peak and RMS) to the app about 20 times a second: from the session's bus
  while recording, live or keeping Clips (`recording.rs:12094`), and from the
  standing-by microphone while idle (`warm_microphone.rs:503-512`). The rule
  reads that number in the app. No audio reaches Notes, and nothing is
  listened to, stored or sent that isn't today.
- **Only the microphone's own reading**, never System audio, sounds or guests.
- **Rule** (pure, in `prompter.rs`): speech is 9 dB over the room's own floor
  (the quietest tenth of the last 10 s), and at least −45 dBFS. Two readings
  over it start the text; 700 ms under it stop it, easing over 200 ms, so
  breaths don't stutter.
- **Works in every language**, needs no download and no new macOS.
- **Its limit, said in the app:** it hears that you talk, not what you say. A
  loud room, typing or an ad-lib moves it too.
- **Rehearsing without recording:** the idle microphone stands by only while
  Studio or Sources is on screen and unmuted
  (`studio/warm_microphone.rs:4-16`). S5 adds one more reason to that gate:
  Notes is Playing or Waiting in this mode.
- **No level for 1 s** (muted, no microphone, no permission, an open talk
  show): it doesn't pretend. It plays at the steady pace and says "No
  microphone, so it keeps a steady pace."
- The level rule can't tell typing and knocks from talking. The voice
  detector that could was part of plan 278 F5, which is stopped.

### Following your words (S7), on-device only

> **On hold:** the owner stopped plan 278 F5, which this needs, on
> 2026-12-23. The rest of this section is the design as it was planned.

- **What we ship for this today: nothing.** It was to use plan 278 F5: Apple's
  SpeechAnalyzer on **macOS 26 and later**, the small streaming Zipformer on
  **Windows and Linux** (a one-time checked download). **English only** at
  first, because F5 is. On macOS 25 and older, and in other languages, the
  choice shows its reason and S5 is offered.
- **No cloud fallback, ever.** A test proves that no gateway lease opens.
- **Audio:** F5 listens at the tap Captions uses, which only runs while
  recording, live or keeping Clips (`session_audio.rs:7398`). Rehearsing with
  nothing running needs the standing-by microphone to feed F5 too. S7 builds
  that, or says "Starts following when you record." The microphone only, after
  noise removal while recording.
- **Matching** (pure, `follow.rs`): the last 12 words heard against the script
  from 8 words behind the place to 25 ahead, allowing small errors and
  counting common words ("the", "and") for less.
  - Script words are first turned into how they are said: "4K60", "$99",
    "0.39.11", "⌘K", "GPU". Creators' scripts are full of these.
  - It moves on 3 or more matching words at a score of 0.6 or better. A run of
    5 in order counts even when all are common ("and that is why we").
  - It skips ahead past that window only on 5 different matching words.
  - It goes **back** when 5 of the last 6 words match the last 40 you read: you
    restarted a sentence. One slip or an "um" doesn't break it.
  - Between results (up to 1 s apart) it goes on at your measured pace, and
    stops **at once** when the voice detector hears you stop.
- **When it loses the place:** it stops, keeps the last sure word on the line,
  and shows "Lost your place" with the keys for back and forward. It never
  guesses. It picks up again by itself once 5 words match anywhere in the next
  60 words. One key switches to the steady pace.
- **Ad-libs:** no match means no movement, so it waits for you.
- **Your pace:** after a take that followed your words, "You read at about 162
  words a minute. Use it?" Only here: in the other modes it would just repeat
  the setting.
- **Privacy:** heard words live in memory for the match, 10 s at most, and
  never reach a log, a file, an event, the support bundle, the phone or an
  agent. The app gets places in the text, not words.
- **Cost:** F5's own budget (under 10 % of one core) plus under 0.5 points for
  matching.

The numbers above are starting values. S7 tunes them on the fixtures.

### Remote, Stream Deck and agents (S2)

- **Intents** (allowlisted, one debounce bucket): `prompterPlay`,
  `prompterPause`, `prompterToggle`, `prompterBack { by: line | paragraph }`,
  `prompterForward`, `prompterPace { delta }`. Refused with a reason when
  Notes is closed or empty.
- **`remote.state` gains** `prompter: { state, wpm, secondsLeft, at }`, or
  nothing while Notes is closed. It is sent when the state, pace or place
  jumps, and the phone counts down by itself, so nothing goes out each second.
- **Leak argument:** four values about playing. Never the text, a line, a
  heading, a script's name or a word count. A test sends a canary script and
  scans every remote frame.
- **Phone page:** a Notes group with Play or Pause (large), Back a line,
  Slower and Faster. Shown only while Notes is open.
- **Stream Deck:** the same actions as keys.
- **Agents:** a new `prompter` tool with `play`, `pause`, `back`, `forward` and
  `pace`, answering only state, pace and seconds left. It is apart from
  `notes`, whose answer always carries the whole text. It doesn't ask first:
  playing changes nothing on stream, and an agent's Play never arms scene cues
  (S6). `docs/agents-mcp.md` gets the row and the leak argument.
- **Sidekick** still can't read or run Notes.

### Accessibility

- Every control has a name and a key. "Playing", "Paused" and "End" are
  announced politely; the moving text is **not** a live region, or a screen
  reader would talk over the person speaking.
- The play view reads as paragraphs in order, with its name and "read-only".
- **Pause is always one key and one visible button away**, and stays paused
  (WCAG 2.2.2). Nothing pauses on hover alone.
- **Reduced motion:** the text still scrolls smoothly, because that is what
  was asked for by pressing Play. Count-in, dimming and state changes lose
  their fades. EyePrompt first made the text jump line by line under Reduce
  Motion and then took it back, for this reason. A **Line by line** choice is
  there for anyone who wants no scrolling at all (it also costs almost
  nothing), and Reduce Motion offers it the first time.
- Read text keeps 4.5:1 contrast; high contrast themes are honoured by the
  kit's tokens.

## Platforms

|                                       | macOS                              | Windows                    | Linux                                                                                    |
| ------------------------------------- | ---------------------------------- | -------------------------- | ---------------------------------------------------------------------------------------- |
| Play, pace, keys in the window (S1)   | Yes                                | Yes                        | Yes                                                                                      |
| Out of Videorc's recording and stream | Yes, checked with the capture (S1) | Yes                        | **No.** Said before the first Play, with what to do                                      |
| Out of other apps' captures           | No on macOS 15 and later           | Yes                        | No                                                                                       |
| Keep on top                           | Yes                                | Yes                        | X11 yes. Wayland no: use the desktop's own window menu                                   |
| Global keys                           | Yes                                | Yes                        | X11 yes. Wayland only where the desktop has the shortcuts portal; the phone remote works |
| Place under the camera (S3)           | Yes                                | Yes                        | X11 yes. Wayland no: drag it there                                                       |
| Waits when you stop talking (S5)      | Yes                                | Yes                        | Yes                                                                                      |
| Pauses when fully covered             | Yes                                | Minimized only             | Newer Wayland desktops; X11 minimized only                                               |
| Follows your words (S7)               | macOS 26 and later, English        | English, one-time download | English, one-time download                                                               |

## Privacy

1. Script text stays in Notes' own files and memory. Never in a log, an
   event, the support bundle, the phone or `remote.state`, and never sent to
   Clean cut's server. Agents read it only through the `notes` tool, as today.
   **One exception, off until turned on:** heading markers (S6) copy the
   heading's words into the recording's markers.
2. The words "Hidden from recordings and streams" show only when it is true:
   on the Mac while a capture runs, when the capture has **confirmed** it.
3. No microphone audio leaves the computer for the teleprompter, in any mode.
4. Scene cues never start or stop a recording or a livestream, and never
   show the screen again after Hide screen. Only a person can arm them.

## Owner decisions

**Decided by the owner on 2026-12-22**, on the Live page "Teleprompter in
Notes: the plan" (Q430 to Q433).

| #   | Question        | Decided                                                                                                                                                                                 |
| --- | --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| D1  | Free or Premium | **Everything is free, voice included.** No entitlement check, no lock, no Premium mention anywhere in the teleprompter. It runs on the creator's computer and costs us nothing to serve |
| D2  | Where it lives  | **Inside Notes.** One window to hide and to place                                                                                                                                       |
| D3  | Voice           | **After the first version.** S1 to S4 ship without it; S5 (waits when you stop talking) and S7 (follows your words) come after                                                          |
| D4  | When to build   | **Now, 2026-12-22.** The first answer was after Point (plan 274); the owner changed it the same day                                                                                     |

Taken here, not asked: the window stays called Notes and
the button is Play; 150 WPM; the reading line at 30 %; Start with Record is a
switch, off at first; global keys start unset; Line by line is a choice.

## Slices

Battle order. Sizes are S, M or L.

1. **S1** Play (none). **M**: S1a groundwork, S1b the feature
2. **S2** Hands free: Record, global keys, phone, Stream Deck, agents (S1).
   **M**, two PRs
3. **S3** Look and place (S1). **S**
4. **S4** Scripts and cues (S1). **M**
5. **S5** Waits when you stop talking (S1). **S**
6. **S6** Only in Videorc: retakes, markers, scene cues (S2, S4). **M**
7. **S7** Follows your words (S4, S5, plan 278 F5, which is stopped). **L**
8. **S8** Glass prompter: mirror and second display (S3). **L**
9. **S9** One build and one smoke per platform on main. **S**

S1 is the first version, and has no voice in it (D3). S1 to S3 is a teleprompter
people would choose. Voice starts at S5, after S4. Every slice is free (D1): a
review refuses an entitlement check in any of them.

## Slice S1: Play

**Goal:** press Play in Notes and read a script that moves smoothly, in a
window that is really left out of the recording.
**Depends on:** none.
**Touches:** `videorc-ui` (`prompter`), `crates/videorc-kit`,
`crates/videorc-app-core/src/notes/{prompter,view,copy}.rs`,
`apps/videorc/src/screens/notes/{window,play}.rs`, `app/hide.rs`,
`app/sleep.rs`, `scripts/perf-gpui-bench.mjs`, `docs/gpui/parity.md`,
`CONTEXT.md` (Play, reading line).

**S1a, groundwork (S).**

1. **Measured first: done 2026-12-22, inside the budget.** Warchief (Linux,
   Ryzen 9 9950X, headless screen), release build, 640 × 420 window, one core:

   | Text                 | 1x                            | 2x                            |
   | -------------------- | ----------------------------- | ----------------------------- |
   | Paused               | 0.01 %, no redraw             | 0.01 %, no redraw             |
   | 32 px, 150 WPM       | 0.87 %, 17.9 redraws a second | 1.53 %, 35.9 redraws a second |
   | 48 px, 150 WPM       | 1.24 %, 39.9 redraws a second | 1.37 %, 59.8 redraws a second |
   | A redraw every frame | 2.0 %                         | not measured                  |

   In the real app while recording a test pattern, playing cost 0.65 points
   over paused (one run of 20 s, `perf:gpui --phases prompter`). The limit
   there is 5. The Mac: 2.42 points since #3369 ("The number to hold"). Windows
   is not measured yet.

2. **Notes is really hidden on the Mac: done apart** (Status). Check that the
   PR is merged and that `pnpm smoke:notes-capture` passed on a Mac. Its rules
   hold for the play view too: Notes opens off screen until the capture knows
   it, and no frame that could show it is published.

**S1b, Play (M).**

4. The pure state machine: states, pace, place, time left, gap rule.
5. The kit's `prompter` view, gallery and snapshots.
6. The play view: status bar, progress line, keys, click, wheel and drag,
   reading line, count-in, text sizes with a new 48 px, Line by line.
7. The sleep guard takes two holders, so stopping a recording doesn't let the
   display sleep under a playing script, or the other way round.
8. Linux: before the first Play, one plain card says the text will show in a
   screen recording, and what to do about it.

**Done when:** unit tests cover every row of States and Edge cases that needs
no window (a 10 minute gap moves nothing; 1,000 late ticks end on the same
word as 1,000 on time; a new size, width or scale keeps the word at the line;
a one-line script ends; replaced text pauses at the top); a GPUI test proves
the redraw rule in the budget table, below and above 60 pixels a second, and 0
while paused for 60 s of GPUI's test clock; a 1,000,000 character script
starts within 100 ms and each redraw stays under 4 ms; Arabic and Hebrew fixtures start at the right; keys don't clash;
the CPU budget holds; fmt, clippy, `pnpm ui:check`, `pnpm test:scripts` clean.
**Prove it:** new `pnpm smoke:notes-prompter`: the app on an isolated profile
plays a fixture script while recording a **fixture** screen, resizes, changes
size and pace, pauses, ends, and reads place and redraw counts back; the take
passes the analyzer. `pnpm smoke:notes-capture` (attended, on a Mac) finds the
marker colour in **no** frame with the play view up. Then the owner reads a page aloud and
says if it feels smooth.
**Out of scope:** starting with Record, global keys, voice.

## Slice S2: Hands free

**Goal:** never touch the Notes window during a take.
**Depends on:** S1.
**Touches:** `desktop/global_shortcuts.rs`, `shortcuts.rs`,
`app/hotkeys.rs`, `remote_control.rs`, `studio/remote*.rs`, `remote_web/`,
`apps/streamdeck-plugin`, `agent-tools.json`, `studio/agent_notes.rs`,
`docs/remote-control.md`, `docs/agents-mcp.md`.
**What it does:** a **Start with Record** switch in Notes, off at first and
remembered. With it on and Notes open, a **confirmed** recording or livestream
(`SessionPhase::Recording` or `Live`, however it was started) starts the text.
A recording gives the count-in first; a livestream doesn't, so nobody stares at
viewers for three seconds. Stop pauses it in place. Count-in is Off, 3 or
5 s. The global keys, the intents, the phone group, the Stream Deck keys and
the agent tool above. First PR: Record, global keys, ⌘K. Second: phone, Stream
Deck, agents. ⌘K finds it under "Play notes" and "teleprompter".
**Done when:** tests: a start that fails never moves the text; a resumed show
doesn't count in again; keys register only while Notes is open (on Wayland
they stay bound, and opening Notes shows no dialog) and refuse taken
combinations; every intent validates, debounces and refuses with a
reason; the canary script appears in no remote frame.
**Prove it:** `pnpm smoke:remote-control`, `pnpm smoke:remote-lan`,
`pnpm smoke:agent-mcp`, `pnpm smoke:record-latency:gate` (Record must not get
slower), and the prompter smoke with Record starting it.
**Out of scope:** any text on a remote.

## Slice S3: Look and place

**Goal:** the text sits under the lens at a size you can read.
**Depends on:** S1.
**What it does:** any size from 18 to 96 px; line spacing; column
width; the reading line's place; **Place under camera** (the window centred at the top of the display
whose built-in camera is on air, else the display it is on; not on Wayland,
where the button isn't shown).
**Done when:** size and width keep the word on the line; the placed frame is
inside the work area on one, two and mixed-scale displays (pure tests);
settings survive a restart and an older Videorc opens the same file.
**Prove it:** the prompter smoke at 96 px within the redraw cap; placement
checked by eye on a laptop with a second display.
**Out of scope:** covering the notch, a see-through window.

## Slice S4: Scripts and cues

**Goal:** more than one script, and notes to self that don't count as words.
**Depends on:** S1.
**What it does:**

- **Scripts:** a list in the Notes header (New, Rename, Duplicate, Delete with
  Undo). Today's text becomes the first script, untouched. Each keeps its own
  pace. Stored as `notes/<id>.json` beside an index; `notes-window.json`
  keeps the open script's text too, so going back a version loses nothing.
  Each file is read and checked before every write: `WindowPrefsFile::save`
  alone would write over one it can't read (`window_frames.rs:537-554`).
- **A script for a scene:** optional. Switching to that scene opens its
  script, but only while Notes isn't Playing or Counting.
- **Cues:** `[pause]` stops until you press Space; `[pause 3]` stops 3 s; any
  other `[words]` show muted, aren't counted in the pace, and are skipped by
  S7. `# Heading` lines show stronger and can be jumped to. Typing marks is
  the whole syntax; a small menu inserts them.

**Done when:** tests: migration keeps the text byte for byte and is safe to
repeat; an unreadable script is never overwritten; unclosed brackets are plain
text; `[pause 3]` counts in the time left; a deleted scene leaves its script.
**Prove it:** the smoke with two scripts, a scene switch and each cue; a
round trip with the previous release's file.
**Out of scope:** folders, sync, imports.

## Slice S5: Waits when you stop talking

**Goal:** the text moves only while you speak, in any language.
**Depends on:** S1.
**Touches:** `notes/prompter.rs` (the rule), the play view's mode choice
(Steady, Waits for me), the gate in `studio/warm_microphone.rs`. No backend
change.
**Done when:** on recorded level traces (quiet room, fan, typing, soft voice,
loud voice) as unit fixtures: moves within 250 ms of speech, stops within 1 s
of silence, holds through 500 ms breaths, and a System audio reading alone
never moves it; no reading for 1 s falls back to the steady pace and says so;
with the mode off the microphone's gate answers exactly as today.
**Prove it:** the prompter smoke with the synthetic microphone, recording and
idle; `pnpm perf:gpui` with it on, no more than the steady mode. The owner
tries it by voice.
**Out of scope:** knowing which word you said.

## Slice S6: Only in Videorc

**Goal:** the script helps the recording, not only the reader.
**Depends on:** S2, S4.
**What it does:**

- **Retakes:** back a paragraph while recording saves a retake point: the two
  times in the recording, never script text. Clean cut shows it as a
  proposed cut you can switch off, and never cuts from it alone unless its
  transcript also shows the repeated words.
- **Headings become markers** in the recording when they cross the line while
  Playing. **Off** until turned on, because it copies those words. Going
  back over one doesn't add it twice.
- **Scene cues:** `[scene: Demo]` puts that scene on stream when it crosses
  the line, only while Playing or following, never on a jump, never while a
  take isn't running. **Off** until turned on, and armed only when a person
  presses Play or starts the take. An agent's Play doesn't arm them, and a cue
  an agent added runs only after a person has pressed Play again. It runs
  the same `apply_saved_scene_by_id` a key press runs. An unknown name shows in the
  play view before you start.

**Done when:** tests for each rule, above all: a jump over a scene cue
switches nothing; an agent that adds a cue and plays switches nothing; a cue
can't start, stop, go live or undo Hide screen; retake
points survive a crash with the recording; old Clean cut jobs still open.
**Prove it:** `pnpm smoke:smart-scenes`, a Clean cut run on a fixture take
with one retake, the prompter smoke with a cue in a recording.
**Out of scope:** cues for takeovers, banners and sounds (later, one PR, if
people use scene cues).

## Slice S7: Follows your words

> **On hold:** the owner stopped plan 278's F5 on 2026-12-23. S7 needs a new
> decision before anyone starts it.

**Goal:** the text goes where you are, on-device.
**Depends on:** S4 (bracket cues aren't words), S5, and plan 278 F5 merged and
measured.
**Done when:** on committed, licence-clean fixtures (steady, fast, an ad-lib
of 20 words, a skipped sentence, a restarted sentence, a repeated phrase, a
strong accent, typing between phrases): the spoken word is within one line of
the reading line for 95 % of speaking time; no jump of more than 25 words that
isn't real; the ad-lib moves it by at most one line; it is right again within
3 s of coming back to the script; no lease and no network request; the canary
words are in no log, event or bundle.
**Prove it:** `pnpm smoke:notes-prompter -- --voice` on the Mac, Windows and
Linux with the WAV in the synthetic microphone; the owner's own reading, once.
**Out of scope:** other languages (they come with F5's), voice commands.

## Slice S8: Glass prompter

**Goal:** a clean full-screen script on a second display, mirrored for glass.
**Depends on:** S3.
**Why late, and L:** GPUI can't turn or flip text (only pictures and SVGs take
a transform, `crates/videorc-kit/src/motion.rs:11`). Doing it in GPUI would need
a fourth patched crate, for Windows, and our rule is that a fourth is a STOP
(`Cargo.toml:53`). So it starts with a two-day spike: draw the text into a
picture and flip that, measured against the budget. It can end in "not now".
Meanwhile many prompter displays mirror in their own menu.
**What it does:** Play on another display, controls kept on this one, both
hidden from capture where the system can; flip left to right, top to bottom.
**Done when:** flipped text matches a mirrored snapshot to the pixel at 1x
and 2x; each window meets the redraw rule; unplugging the display returns to
Notes at the same word.

## Slice S9: One build and one smoke on main

Build the GPUI app from main on the Mac, Warchief and a Windows box. Run
`smoke:notes-prompter`, `smoke:notes-capture` (attended), `smoke:remote-lan`,
`smoke:recording-studio` and `perf:gpui`. **Done when:** green, or a named
reason for each box, and the owner has read one real script on the Mac.

## Risks and unknowns

- **The cost is an estimate** until S1's first step. That is why it is first.
- **Stepped motion**, most of all on normal displays with slow, small text.
  The owner's eye decides in S1; the fix is known and costs redraws.
- **The opening moment on the Mac** is fixed in a PR of its own; its check on a
  real Mac settles it before S1b starts.
- **People will trust "hidden" in Zoom.** On macOS 15 and later other apps can
  see it. The help text says so in one line.
- **Reflections and eyes.** Glasses mirror a bright window and wide lines make
  eyes sweep. Dark ground, a narrow column and Place under camera help; no
  software removes it.
- **Voice in noisy rooms** (S5). Said in the app.
- **F5 is stopped**, so S7 is on hold. S1 to S6 don't need it.
- **A scene cue firing at the wrong time is on air.** Off by default, only
  while playing, never on a jump.
- **Typing now rewrites the whole notes file at each change.** Pace and place
  must not add to that: pace saves when you let go, place isn't saved.

## Out of scope

The Electron app; a see-through window; script text on the phone; cloud
speech; rich text; script writing; prompting for guests in a talk show.

## Review changes

**Neon (Gemini Neon, 2026-12-22), eleven findings, checked in the code and
folded in:** the capture confirmation only when Notes' own display is captured,
and sent again when Notes comes back; the GPUI app has no invisibility smoke
for the opening moment; a separate agent tool, and agents never arm scene cues; the exceptions to
"script text stays in Notes" said out loud; Wayland's global keys stay bound;
cached header and status bar, no sliding of drawn text, a redraw gate that knows
the 60 a second cap; visibility said per system; D switched off while reading;
matching that survives "um", "4K60" and common words; no count-in for a
livestream; no message each second to the phone; click a line, line spacing and
a progress line; S1 is large and comes in two parts; six file references.

**Changed before the review arrived:** S5 reads the microphone level the app
already gets, instead of a new listener.

**Left:**

- _Voice only while recording_ (Neon's smaller option for S5). Rehearsing is
  when people try it, and one more reason in the microphone's gate is enough
  for the level. S7 keeps the honest fallback.
- _Splitting S1 and S2 into more slices._ They stay one slice each with two
  parts, so the owner sees whole features.
- _Drawing text into a texture to make scrolling cheaper._ Only worth it if
  the first measurement fails; S8's spike would show if it works.

## Sources

Teleprompters, read 2026-12-22:
[PromptSmart](https://promptsmart.com/how-it-works.html) and its
[help](https://promptsmart.com/help.html),
[Teleprompter Premium+](https://www.teleprompterpremium.app/),
[Teleprompter Pro](https://teleprompterpro.com/features),
BIGVU [web](https://bigvu.tv/tools/online-teleprompter/) and
[voice control](https://bigvu.tv/tutorials/voice-control/),
Elgato [Studio 2.0 and 2.1](https://www.elgato.com/us/en/explorer/products/teleprompter/elgato-studio-2-0-the-prompter-experience-rebuilt/)
and [Virtual Prompter](https://www.elgato.com/us/en/explorer/products/teleprompter/virtual-prompter/)
(Elgato now calls Camera Hub its older app),
Speakflow [scroll modes](https://www.speakflow.com/docs/scroll-modes-flow-auto),
[brackets](https://www.speakflow.com/docs/using-square-brackets-for-notes-and-cues) and
[keys](https://www.speakflow.com/docs/teleprompter-shortcuts),
[Descript](https://help.descript.com/record/record-with-descript-s-built-in-teleprompter),
OBS [Docked Teleprompter](https://github.com/merkrahq/obs-teleprompter) and
[Prompter Studio](https://github.com/candelas741/Prompter-Studio),
[Textream](https://github.com/f/textream/blob/master/README.md),
[Moody](https://moodyteleprompter.com/),
[Notchie](https://apps.apple.com/us/app/notchie/id6756745307?mt=12),
NotchPrompter ([site](https://notchprompter.com/),
[open source one](https://github.com/magnram/notchprompter)),
[QPrompt](https://qprompt.app/),
[Imaginary Teleprompter](https://imaginary.tech/wp-content/uploads/sites/4/2019/03/Imaginary-Teleprompter-v2.3.1-Documentation-rev.237.pdf),
[EyePrompt](https://apps.apple.com/uy/app/eyeprompt-teleprompter-camera/id6789464484).

Pace: [Boyd, _Broadcast Journalism_](https://www.worldradiohistory.com/BOOKSHELF-ARH/Education/Broadcast-Journalism-3rd-Boyd-1994.pdf).
Accessibility: WCAG
[2.2.2 Pause, Stop, Hide](https://www.w3.org/WAI/WCAG22/Understanding/pause-stop-hide.html)
and [2.3.3 Animation from Interactions](https://www.w3.org/WAI/WCAG22/Understanding/animation-from-interactions.html).

**Not verified:** no teleprompter app was run; Elgato's help centre wouldn't
open; BIGVU's exact pace range and Speakflow's speech provider aren't stated;
no app we read states screen reader support for its moving text.

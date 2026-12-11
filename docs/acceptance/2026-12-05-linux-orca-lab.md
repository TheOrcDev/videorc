# Orca reads the GPUI app in the Linux lab (plan 260 S0.6, Linux)

Date: 2026-12-05 · Machine: Warchief (Omarchy, x86_64) · Build: GPUI debug
build of `ccffd485f` plus this series' P100 and P675 fixes · Orca 51.2,
at-spi2-core 2.62, speech-dispatcher 0.12.1 with espeak-ng.

**Result: Orca reads the GPUI app inside the lab, with no real desktop
session.** Every page's title and focused control are spoken, and Tab walks
each page with every stop announced by name, role and state. Nothing needs an
unlocked real session.

## How the lab runs it

- The app runs inside the fail-closed lab (bubblewrap: its own network, PID,
  IPC and UTS namespaces, a headless Sway with its own Wayland socket, never
  the desktop's), on a private D-Bus session bus with no activatable services.
- On that bus: `at-spi-bus-launcher` (the AT-SPI bus), `org.a11y.Status`
  `IsEnabled` set to true (at-spi2-core 2.62 has no `ScreenReaderEnabled`;
  AccessKit's Linux adapter follows `IsEnabled`), and `at-spi2-registryd`.
- speech-dispatcher with espeak-ng under a private HOME. The lab has no
  audio device and no sound server, so nothing reaches the host's speakers;
  speech-dispatcher's output module times out, and Orca still records every
  utterance.
- Orca with `--debug-file`: the transcript is the `SPEECH OUTPUT:` lines,
  split per page by the driver's timestamped markers.
- **A keyboard for the lab's seat.** Headless Sway's seat has no keyboard,
  so no window ever gets keyboard focus, and AccessKit holds back every focus
  event: Orca then read page titles and selection changes but no Tab stop.
  A virtual keyboard on the lab's own compositor (`wtype`,
  `zwp_virtual_keyboard_v1` on the lab's Wayland socket) held open for the run
  gives the seat one. Tab is then a real key press on the lab compositor
  (`wtype -k Tab`), not the in-app driver.
- The driver opens each page with the smoke command `open-tab`, presses Tab
  15 to 35 times (0.7 s apart), then opens the palette and first-run setup as
  dialogs.

## Findings

- **The palette's results are silent.** Orca reads "Search dialog", "Search
  entry" when the palette opens, but arrowing through the results (Down × 4)
  says nothing: the selected row is not exposed as focus, an active
  descendant or a selection change. Electron's cmdk list is read row by row.
  Worth fixing on every platform (the row is `CommandItem`, a kit button).
- **The sidebar's page buttons are not in the Tab order.** Tab goes header
  (Search, Sign in, Toggle color theme), then the page, then the status bar
  (Ready, Search, Preview, Notes, Stream Manager, Notifications), then back
  to the header. The page buttons (Studio, Sources, …) are in the tree, with
  their shortcuts.
- **Health announces no title.** Opening Health reads only "Health – Videorc
  frame"; the other pages read their title first ("Sources – Videorc").
- **Two odd reads on Studio:** the Hide screen shortcut chip reads
  "Shortcut: CtrlAltH" (no separators), and the Go Live reason is a stop of
  its own: "Turn on a destination in Destinations before you go live."
- Lists are read with their size ("Scenes List with 4 items"), sliders with
  range and value ("Microphone gain horizontal slider 0 50 percent."), and
  toggles with state ("Hear sounds yourself toggle button pressed").

## What Orca read, per page

### Studio

- On open: nothing new (Studio was already on screen after setup was skipped)
- Tab order (the first 30 presses; the page has more): Pop out button → Close button → Edit scene button → Add scene… button → Horizontal studio (16:9) selected radio button → Actions for Screen + camera button → Actions for Screen only button → Actions for Camera only button → Actions for Side by side button → Open Sources button → Shortcut: CtrlAltH → Change screen… button → Layout combo box → Play Airhorn button → Play Applause button → Play Laugh button → Play Rimshot button → Play Sad trombone button → Play Drumroll button → Play Tada button → Play Buzzer button → Play Ding button → Play Crickets button → Play Boom button → Play Woah button → Record button → Turn on a destination in Destinations before you go live. → Livestream, No destinations button → Output, 1080p · 30 fps button → Mute microphone toggle button not pressed

### Sources

- On open: "Sources – Videorc", "Sources – Videorc frame"
- Tab order (21 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → Refresh button → Open Health button → Screen / window combo box → Open Scenes button → Synthetic diagnostic source toggle button not pressed → Camera combo box → Mute microphone toggle button not pressed → More button → Microphone combo box → Microphone gain horizontal slider 0 50 percent. → Sounds level horizontal slider 0 66 percent. → Hear sounds yourself toggle button pressed → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Scene

- On open: "Scene – Videorc", "Scene – Videorc frame", "Layout panel", "Layout", "Screen + camera selected radio button"
- Tab order (the first 25 presses; the page has more): Edit scene button → Add scene… button → Actions for Screen + camera button → Screen only button → Actions for Screen only button → Actions for Camera only button → Actions for Side by side button → Open Sources button → Horizontal (16:9) selected radio button → Freeform button → Open Sources button → Animate scene changes toggle button not pressed → Select Screen capture toggle button pressed → Select Highlight toggle button not pressed → Select Captions, off toggle button not pressed → Select Avatar, off toggle button not pressed → Select Chat, off toggle button not pressed → Canvas → Pop out button → Shortcut button → Visible in scene toggle button pressed → Open Images button → Ready button → Search button → Preview toggle button pressed

### Captions

- On open: "Captions – Videorc", "Captions – Videorc frame"
- Tab order (20 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → Mixed selected radio button → Live stream only selected radio button → Microphone, Off button → Placement, Bottom button → Classic toggle button pressed → Glass toggle button not pressed → Lower third toggle button not pressed → High contrast toggle button not pressed → Medium selected radio button → Spoken language combo box → Open Captions reader button → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Output

- On open: "Output – Videorc", "Output – Videorc frame", "Resolution panel", "Resolution", "1080p selected radio button"
- Tab order (22 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → Save a local recording toggle button pressed → Recording preset combo box → Check this computer button → 1080p selected radio button → Width entry 1920 → Height entry 1080 → FPS entry 30 → Bitrate kbps entry 6000 → Keep the last seconds toggle button pressed → Save a 30-second clip: Unassigned button → Save a 1-minute clip: Unassigned button → Choose… button → Keep original recording toggle button not pressed → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Destinations

- On open: "Destinations – Videorc", "Destinations – Videorc frame", "Output quality panel", "Output quality", "1080p · 30 fps selected radio button"
- Tab order (the first 35 presses; the page has more): Search button → Sign in button → Toggle color theme button → Setup page tab → YouTube button → Enable YouTube toggle button not pressed → Twitch button → Enable Twitch toggle button not pressed → Kick button → Enable Kick toggle button not pressed → X button → Enable X toggle button not pressed → Facebook button → Enable Facebook toggle button not pressed → YouTube Vertical button → Enable YouTube Vertical toggle button not pressed → TikTok button → Enable TikTok toggle button not pressed → Instagram button → Enable Instagram toggle button not pressed → Custom RTMP button → Enable Custom RTMP toggle button not pressed → Save button → Title entry → Description entry → Choose thumbnail… button → Answer !commands toggle button pressed → Add command… button → 1080p · 30 fps selected radio button → Microphone muted toggle button pressed → Microphone silent toggle button pressed → No voice toggle button pressed → Viewers hear nothing toggle button pressed → Black picture toggle button pressed → Picture stopped toggle button pressed

### Avatar

- On open: "Avatar – Videorc", "Avatar – Videorc frame", "Profile page tab"
- Tab order (the first 25 presses; the page has more): Search button → Sign in button → Toggle color theme button → Profile page tab → Place on Scene button → New avatar… button → Start button → Dismiss button → Use button → Use button → Use button → Use button → Sign in button → Name entry Flint → Start over button → Personality entry → Grumpy old orc who secretly loves chat button → Cheerful goblin merchant button → Deadpan stone golem button → About you entry → Speech selected radio button → Zoom in on the bubble button → Alive selected radio button → Activate to react. Press Escape to re-center. → Pause Flint button

### Sidekick

- On open: "Sidekick – Videorc", "Sidekick – Videorc frame", "Overview page tab"
- Tab order (17 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → Overview page tab → Open Stream Manager button → Sign in button → Open Chat settings for Never miss a question button → Open Chat settings for Chat stays safe button → Open Chat settings for The room, handled button → Open Voice settings for Talk to Sidekick button → Allow cloud AI toggle button not pressed → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Images

- On open: "Images – Videorc"
- Tab order (the first 15 presses; the page has more): Search button → Sign in button → Toggle color theme button → Import image… button → Silk button → Adjust style for Silk button → Side Rays button → Adjust style for Side Rays button → Plasma Wave button → Adjust style for Plasma Wave button → Liquid Chrome button → Adjust style for Liquid Chrome button → Line Waves button → Adjust style for Line Waves button → Beams button

### Sounds

- On open: "Sounds – Videorc", "Sounds – Videorc frame"
- Tab order (the first 15 presses; the page has more): Search button → Sign in button → Toggle color theme button → Import sounds… button → Play Airhorn button → How Airhorn plays combo box → Airhorn volume horizontal slider 0 80 percent. → Airhorn key combo box → Actions for Airhorn button → Play Applause button → How Applause plays combo box → Applause volume horizontal slider 0 80 percent. → Applause key combo box → Actions for Applause button → Play Laugh button

### Library

- On open: "Library No recordings yet", "Local page tab"
- Tab order (11 stops, then it wraps to the header): Filter combo box → Sort combo box → Search recordings entry → Import… button → Open Studio button → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Settings

- On open: "Settings – Videorc", "Settings – Videorc frame", "General page tab"
- Tab order (24 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → General page tab → Dark page tab → Animate scene changes, Scene button → Chat in Studio toggle button not pressed → Open Stream Manager when you go live toggle button not pressed → Show 7TV emotes in chat toggle button pressed → GIFs in Twitch chat combo box → Run setup again… button → Import from OBS… button → Account and Premium, Sign in button → Sidekick, chat posting and Clean cut, Sidekick button → Your avatar, its look and greetings, Avatar button → Recording quality and files, Output button → Destinations and stream details, Destinations button → Checks and the support bundle, Health button → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Health

- On open: "Health – Videorc frame"
- Tab order (12 stops, then it wraps to the header): Search button → Sign in button → Toggle color theme button → Show all checks (16) button → Export support bundle button → Technical details button → Ready button → Search button → Preview toggle button pressed → Notes toggle button not pressed → Stream Manager toggle button not pressed → Notifications toggle button not pressed

### Dialogs

- Palette: on open "Search dialog", "Search entry"; Down × 4 reads nothing
  (see the finding above); Escape reads "Studio – Videorc frame".
- First-run setup (the Look step, goal Stream): on open "Camera shape panel",
  "Camera shape", "Rectangle selected radio button", "None button"; Tab reads
  Silk button → Side Rays button → Plasma Wave button → Liquid Chrome button →
  Line Waves button → Beams button.

## Evidence

Kept on Warchief under `~/videorc-lab/evidence/`:
`2026-12-05-orca-transcript/` (all pages; Images was rerun as
`2026-12-05-orca-transcript-assets/`) and
`2026-12-05-orca-transcript-dialogs/`, each with `orca-debug.log` (Orca's
full log), `markers.log`, `transcript.md` and the AT-SPI, registry and
speech-dispatcher logs. The lab's wrapper (`videorc-lab`), `orca-lab.sh` and
the driver live in the lab's own tools, outside this repo.

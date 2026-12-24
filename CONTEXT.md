# Videorc language

The words Videorc uses, in the app and when we talk about it. The recording
timeline terms come first; the UI glossary after them is the canonical
vocabulary for copy (plan 174, D3 and D4). How to write with these words is
in [`docs/ui-copy.md`](docs/ui-copy.md).

## Language

These terms distinguish points on a recording or livestream timeline from
moments proposed for clipping.

**Marker**:
A point on a recording or livestream timeline, with an optional title, that
its owner wants to find again. It identifies where that subject starts.
_Avoid_: Chapter, clip, chat message

**Clip mark**:
A hint from the owner that the moment leading up to a point in a recording is worth clipping. A Clip press while recording keeps one beside the saved clip.
_Avoid_: Marker, exported clip

**Moment**:
A suggested time range worth reviewing, drawn from clip marks or activity during a stream.
_Avoid_: Marker, finished clip

## UI glossary

One word per thing on every surface: buttons, toasts, ⌘K, menus, the phone
remote and the docs. Code names may differ (`session`, `cohost`, `target`);
copy never shows them. Capitalized terms are names and keep their capitals
mid-sentence; everything else is sentence case.

### Going live and recording

**Go Live**:
The action that starts a livestream. The Studio button reads "Go Live"
with no "…" although it opens a dialog: the owner's
exception (plan 235 D2). The dialog's title and its primary button read
"Go live"; ⌘K reads "Go live…".
_Avoid_: Stream (as a button), Start streaming, Confirm Go Live

**End livestream**:
Stopping a livestream. The recording of that session stops too, and the
confirmation says so: "Your recording stops too."
_Avoid_: Stop all, End stream, Stop streaming

**On air**:
The state while a livestream runs, and only then.
_Avoid_: Live (for a recording, a source or any running session), Streaming (as a state)

**Livestream**:
The broadcast itself; as a noun it is lowercase. "Stream" is its short form in
running text ("Your stream stopped"). Capitalized, it names the sidebar group
that holds Destinations and Sidekick (plan 235 D6), and the Studio's Session row
("Livestream · 4 destinations").
_Avoid_: broadcast (except a platform's own object, like an X broadcast), live session

**Stream report**:
The email Videorc sends after a live stream (plan 237): watching at the
peak and on average, and how many people chatted, platform by platform.
Sidekick's in-app summary stays the "Sidekick report" (Sidekick → Reports).
_Avoid_: viewers reached, unique viewers, audience size, recap email

**Watching**:
A platform's count of people watching at the same moment.
_Avoid_: viewers (for that count), subscribers, reach

**Recording**:
What Videorc writes to a file, and each item in Library.
_Avoid_: session (in copy), take, capture

**Program**:
What goes out: every layer at least one running output carries, and while
nothing runs, every layer with a switch on. The Preview shows the program;
Clips keeps what a recording would (each item's Show in recording).

**Clips**:
The Output section and its one switch, "Keep the last seconds" (plan 181,
the owner's redesign): whenever Videorc is open it keeps the last minute
ready (plan 199), using each item's Show in recording switch and writing
nothing permanent. The status bar shows nothing for it (the "Clip · 1:00"
chip was removed 2026-11-13); the ring is never "Recording" or "On air".
_Avoid_: Replay buffer, instant replay, replay cache, buffer (alone)

**Clip** (the action):
The one action that saves the last seconds as a clip, at one of two lengths
(plan 199): the last 30 seconds (the Stream Manager's "Clip 30 s", the Save
a 30-second clip key, ⌘K "Save a 30-second clip", a deck key, `/clip`, the
spoken "clip that") or the last minute ("1 min", the Save a 1-minute clip
key, ⌘K "Save a 1-minute clip", `/clip 60`, the spoken "clip the last
minute" or "long clip"). While a recording runs the moment is also kept as a
mark in the recording and its report, spanning the length asked for.
_Avoid_: Mark clip, Save replay, Capture replay

**Clip** (the file):
The saved video ("Clip 2026-10-12 18-30-05.mp4" in the Clips folder, a row
in Library titled Clip).
_Avoid_: replay, highlight (for the file)

**On stream**:
Shown in what viewers see: a chat message, a takeover, your avatar. The actions
are "Show on stream" and "Take off stream".
_Avoid_: On air (for an item), live (for an item)

**Receiving**:
A source that is producing frames.
_Avoid_: Live, Active, On air

**Vertical stream**:
The 9:16 twin of a livestream that goes out beside the horizontal one. It
shows the scene on stream in that scene's 9:16 layout (plan 231 D4).
_Avoid_: vertical leg, simulcast leg

**Ring light**:
The frame of light Videorc draws along the edges of one monitor to light the
streamer's face, while Videorc's window is open. It is never in Videorc's own
capture on macOS (plan 263).
_Avoid_: light ring, edge light, fill light, ring (the Clips ring is a
different thing)

### Scenes and sources

**Scene**:
What the streamer switches to on stream: what it shows (an app's front
window, a fixed window, a display, or no screen) and how it's arranged (its
16:9 layout and its 9:16 layout, the camera's spot and shape, its
background). One scene works in both orientations: a 16:9 studio, a 9:16
studio and the vertical stream each take its layout for their shape (plan 231
D2, D4). One scene is always on stream ("On stream: Figma"). Every Screen
picker changes that scene's screen, and every edit on the Scene page saves
into it. Studio's **Scenes** section is the home of scenes (D8): its cards,
the scene on stream's Screen, Layout and Framing, and Add scene…; the Scene
page lists the same scenes as rows above the canvas. With one ready camera
the camera device is one for every scene, and a scene only decides whether the
camera shows, where and in what shape (D9). With two or more, each scene
remembers its camera (plan 279, owner 2026-12-23): a cut saves into the scene
on stream, and a scene that never had a cut shows the camera picked in
Sources.
_Avoid_: saved scene, unsaved scene, layout (for the thing you switch to),
preset, view

**Layout**:
A choice inside a scene: where the screen and the camera sit. 16:9 has
Screen + camera, Screen only, Camera only and Side by side; 9:16 has Camera
top, Camera bottom, Split, Screen + camera, Screen only and Camera only. With
two or more ready cameras both shapes add **Two cameras**: Dual split (one
half each) and Picture in picture (one in a corner of the other). A
scene keeps one of each, and choosing one saves into the scene on stream.
Nobody switches to a layout, only to a scene.
_Avoid_: scene (for the arrangement), composition, Layouts (as things to
switch to)

**Default scene**:
One of the four scenes every library starts with, named after their 16:9
layouts: Screen + camera, Screen only, Camera only and Side by side (plan 231
D3). For a new streamer the three screen scenes show the main display and
Camera only shows no screen; on update they show the screen in use, so
nothing on stream changes. They are scenes like any other: rename, move,
change their screen, or delete them.
_Avoid_: built-in layout, layout card, preset

**Scene key**:
A key that puts a scene on stream from any app, idle or live (plan 231 D5).
The first nine scenes answer to their position keys, Control-Option-1 to
Control-Option-9 on macOS (Ctrl+Alt+Shift+1 to 9 on Windows and Linux, where
Ctrl+Alt is AltGr); moving a scene moves its position key with the place,
and each card shows its chip. ⋯ → Set key… gives a scene a custom key that
stays with it wherever it moves, the only key for a tenth scene and after.
Settings → Shortcuts lists the positions as "Scene 1 · Figma" and each custom
key. Next scene and Previous scene walk the same order.
_Avoid_: layout key, slot, hotkey (in copy)

**Add scene…**:
The one way to make scenes (plan 231 D6), in Studio's Scenes section, on the
Scene page and in ⌘K. It offers Apps (macOS), Displays and Camera only, and
several can be chosen ("Add 3 scenes"). Each new scene is named after what
it shows ("Figma", then "Figma 2"), takes the look of the scene on stream,
goes at the end of the list with the next position key, and never changes
what's on stream. ⋯ → Duplicate makes another one like a scene.
_Avoid_: New scene…, Save scene…, Save as new scene…, Create scene

**Change screen…**:
Changes what one scene shows (plan 231 D2, D6): an app (its front window), A
specific window, a display, or No screen, which puts the scene on Camera
only. It is in every scene's ⋯ and, for the scene on stream, beside its
Screen in Studio's Scenes section. Only that scene changes; when it's on
stream, the stream changes too.
_Avoid_: Change app…, Change source, Edit screen

**Preset**:
A quality preset only: resolution, frame rate and bitrate together.
_Avoid_: preset for a scene or a layout ("Layout preset")

**Scene for an app**:
A scene that shows an app (plan 210), made with Add scene… → Apps or Change
screen…: it shows the app's front window, whichever window that is, and keeps
working after the app quits and comes back. Its Screen reads "Figma · front
window"; its card says "Front window" under its name.
_Avoid_: app scene (in copy), window scene, app capture

**Follow the app in front**:
When the streamer brings an app to the front, the stream switches to that
app's scene. Each scene for an app follows; its ⋯ menu's "Stop following"
turns that off, and its row says "Follows" while it does. The switch sits in
Studio's Scenes section (plan 231 D8). macOS only.
_Avoid_: auto-switch, smart switching

**Swap in place**:
How a scene switch changes the screen or window on stream (plan 210 D5): the
one running capture changes its target instead of stopping and starting, and
the program keeps the outgoing picture (the **held frame**) until the new
window's first frame, then cuts. No black frame, no frame of the new window
under the old scene's layout. Budget: 150 ms p95 from the click.
_Avoid_: crossfade (there is none), warm capture, restart

**Background** (the camera's):
What is behind the person on one camera, as one pick kept in every scene
(plan 258): Off, Slight blur, Strong blur, a picture from the Images library,
Green screen or Blue screen; never two at once. It runs on the computer
before anything is recorded or sent, on every output; while it can't keep
up, viewers see the cover (the whole camera blurred, or the picture alone),
never the room. Its home is the Scene page's Background section; the Studio's
Camera row and ⌘K mirror it.
_Avoid_: virtual background, privacy blur, background removal, green screen
(that is one of its picks)

**Hide screen**:
Covers the screen on every output (the recording, every stream, Clips and the
Screen file) with a designed still (a calm gradient with a glass disc and
the eye-slash; nothing of the screen shows through), while the camera and
microphone stay on; "Show screen" brings it back. The button sits on the scene's Screen row in
Studio's Scenes section (plan 231 D8), and while a room is open, in the Show
stage's Screens (plan 254 D4). While it holds, the Studio and the Stream
Manager say "Screen hidden". Its key is Control-Option-H (Ctrl+Alt+H on
Windows and Linux) until changed in Settings → Shortcuts, and on macOS a
password manager in front hides the screen too. Plan 210.
_Avoid_: blur (it isn't live), privacy mode, BRB (that's a takeover), censor

**Focus zoom**:
Eases the scene's screen or window into a zoom around the pointer (1.5×, 2×
or 3×) on every output except the Screen file, follows the pointer calmly,
and eases back out on the next press; the camera and banners stay where
they are. Its key is Control-Option-Z (Ctrl+Alt+Z on Windows and Linux)
until changed in Settings → Shortcuts; the Studio's Zoom toggle under the
Preview, the status bar's "Zoom 2×" chip and ⌘K mirror it. Hide screen and
a scene without a screen end it. Plan 269.
_Avoid_: magnifier, spotlight, zoom to cursor, punch-in

**Blind spots**:
The outline Videorc draws on the streamer's own screen, while recording or
live, of the part their camera covers in the viewers' picture, so nothing they
want seen ends up under it. Viewers never see the outline: it is never in
Videorc's own capture. Off until turned on under the Preview, and remembered.
"Show for 3 seconds" shows it at any time; its key is unset until chosen in
Settings → Shortcuts. It is a guide and promises nothing about privacy. Plan
283.
_Avoid_: safe area, camera guide, mask, protected zone

**Point mark**:
The soft ring Point draws where the pointer was when the streamer said
"look at this" (or "right here", "circle this"), or pressed the Point here
key: it eases in, holds 3 seconds and fades, on every output except the
Screen file. There is only ever one; "never mind" or "clear that" removes it
at once. Saying it is Premium, because it goes through Sidekick's listening;
the Point here key is free and unset until chosen in Settings → Shortcuts.
Hide screen, a takeover on air and a scene without a screen remove it.
"Say it, see it" is only the What's new headline. Plan 274.
_Avoid_: annotation, highlight (that is one of its looks), laser pointer

**Source**:
A capture input: a screen or window, a camera, a microphone, system audio.
_Avoid_: input, feed

**Takeover**:
A full-frame image or video the streamer puts on stream over everything
else. Images → Takeovers manages them; Studio's Takeover section puts one on
stream.
_Avoid_: screen, takeover screen

**Video takeover**:
A takeover that plays a video (MP4, MOV or WebM) with its sound into the
recording and every stream, then comes off by itself, or plays again with
Loop (plan 268). Its first frame is its still. It is not a clip: a clip is
what Clips saves.
_Avoid_: clip, media, B-roll (as the feature's name), intro video

**Countdown**:
The "Starting soon" clock on stream (plan 268): a title and the time left
over a designed still or a picture takeover, started from the Takeover
section's Countdown. At 0:00 it comes off and the chosen scene goes on
stream, or it holds 0:00 with "Stay on the countdown".
_Avoid_: timer, starting-soon screen

**Banner**:
An image the streamer places anywhere on the picture: a sponsor, their
socials, a logo, a frame. Images → Banners imports and manages them; the
Scene page places them and shows or hides them ("Show", "Hide"). A banner
stays over a takeover and under captions, the avatar and the highlight card.
_Avoid_: overlay (in copy), image source, sticker, sponsor (as the feature's
name)

**HTML banner**:
A banner whose picture is a web page with a transparent background, so it
can move: an animated badge, a ticker, a lower third (plan 232). Images →
Banners → "Import HTML…" takes an `.html` file or a folder with
`index.html`. It is a banner in every other way. Code and wire names say
`html overlay`; copy never does.
_Avoid_: HTML overlay (in copy), browser source, web source, widget

**Live background**:
An animated background behind the screen and camera: Silk, Side Rays, Plasma
Wave, Liquid Chrome or Line Waves, from React Bits (plan 190). Images →
Backgrounds → Live puts one on the scene, and a click on its tile takes it
off. A scene has one background, live or an image. Where it can't move, it
shows a still frame of its look, and its Adjust style says why.
_Avoid_: animated background, shader, video background, motion background

**Look**:
One of a live background's three curated color sets ("Silk · Satin"), chosen
in its Adjust style. Each live background remembers its own look, Motion
(Calm or Normal), Visibility and Dim.
Not the avatar's look (its pictures, Still or Alive, on Avatar → Profile).
_Avoid_: preset (a preset is quality only), theme, variant, style

**Sound**:
A short audio file (up to 30 seconds) the streamer plays into the recording
and every stream from the Soundboard: an airhorn, applause, a laugh.
The Sounds page imports and manages them; Sources → Sounds sets their level
and whether the streamer hears them.
_Avoid_: clip (a clip is a stretch of a recording), sample, SFX, sound effect
(as the feature's name), jingle

**Soundboard**:
Studio's grid of pads, one per sound, under Scenes. A click or the sound's
key (1–9) plays it; the Stream Manager, `/sound`, ⌘K, the Stream Deck and
the phone play the same sounds.
_Avoid_: sound pad (in copy; it is the component's name), sampler

**Off**:
A source or a feature the streamer turned off ("Camera: Off"). When there
is nothing to pick, say so: "No camera found"; while looking, "Finding
devices…".
_Avoid_: None, Disabled (for something turned off)

**Gain**:
The fader that raises or lowers a source's volume, in dB.
_Avoid_: Level (for the fader), volume (for a source)

**Level**:
How loud a source is right now, on its meter.
_Avoid_: Gain (for the meter), Monitoring

**Microphone**:
The microphone, spelled out.
_Avoid_: mic

**Camera**:
The camera, spelled out.
_Avoid_: cam, webcam

**Ready camera**:
A camera Videorc keeps open so the streamer can cut to it at once, up to four
(plan 279). Sources → Camera → Ready cameras is its home; the list shows with
one camera in use, for its **Close-up**, and always from the second camera on.
Its light stays on even while viewers don't see it. With one ready camera and
no close-up nothing else about several cameras shows anywhere.
_Avoid_: standby camera, hot camera, camera pool (in copy), input

**Close-up**:
A closer framing of a camera, cut to like a camera of its own (plan 279 M11):
its own card on the Cameras strip, named "Face camera, close". Each camera has
at most one, made in Ready cameras. It opens no second camera, and the camera's
own file stays whole.
_Avoid_: crop angle (in copy), B-cam, second angle, zoom (that is the Lens)

**Camera sync**:
Lining up ready cameras that reach Videorc at different times (plan 279 M8):
the faster ones are held back to the slowest, by 250 ms at most, and the
microphone with them. Its home is Sources, under Ready cameras, with two or
more ready cameras.
_Avoid_: camera delay, latency (in copy), genlock, camera offset

**Sync check**:
The check that measures how late each ready camera is, from three claps
("Check sync…", in ⌘K "Check camera sync…"). It records and sends nothing.
_Avoid_: calibration, clap test, sync test

**Fine-tune**:
The streamer's own correction of one camera's sync, by hand, up to 250 ms
later or earlier.
_Avoid_: trim (in copy), offset

**Main camera**:
The camera a scene shows, or the large one of Picture in picture and the first
half of Dual split: the one a cut changes. An internal word; copy says the
camera's name.
_Avoid_: primary camera, camera 1 (in copy, except where a key names a place)

**Second camera**:
The other camera of a Two cameras layout. A cut never changes it. The Scene
page picks it when three or more cameras are ready.
_Avoid_: secondary camera, inset camera, B-cam

**Cut**:
Putting another ready camera on stream in the main camera's place, in one
frame on every output: a click on the **Cameras** strip under the Preview, or a
cut key. The camera's place and shape stay the scene's.
_Avoid_: switch camera, take, transition (a cut has none)

**Videorc Camera**:
The camera other apps see: Videorc's program, as the Preview shows it, offered
as a camera that Meet, Zoom, Teams, Discord or FaceTime can choose. No sound.
Output → Camera for other apps is its one home (a switch, off by default);
⌘K and agents mirror it, and Health removes it on macOS. Windows adds
" Windows Virtual Camera" to the name on its own. Plan 214.
_Avoid_: virtual cam, vcam, webcam, virtual camera (in copy)

**Frame reader**:
Code's way to look at a camera beside the outputs, for finding a face, a hand
or a clap: the newest frame at the reader's own rate, or a small grey copy from
before the background effect. It answers numbers, never a picture that leaves
Videorc. An internal word; copy never says it. Plan 278.
_Avoid_: camera tap (in docs), frame grabber, vision feed

**SRT Camera**:
A camera made from an SRT stream another app or device sends to this
computer, named "SRT Camera (port 9000)" in the camera list. Settings →
General → SRT input (Beta, macOS) is the switch that adds it; its port,
passphrase and Connection sit on the Camera row in Sources while it is the
picked camera, as Sources is the home of every camera. Videorc only listens,
and only while a scene uses the camera. Plan 255.
_Avoid_: network camera, IP camera, SRT source

### Destinations and accounts

**Destinations** (the page):
Where destinations and stream details are set up, in the sidebar's Livestream
group: Setup, Upcoming and Discord (Guests is its own page since 0.31.1). It was the Livestream page until plan 235
(2026-11-14); its id is still `live`, and ⌘K still finds it by "livestream" and
"stream key". Quote its tabs as "Destinations → Setup".
_Avoid_: Livestream (for the page), Connections, Channels, Streaming tab

**Destination**:
Where a livestream goes: a YouTube channel, a Twitch account, a Custom RTMP
server.
_Avoid_: target, provider, output, platform (for the destination itself)

**Account**:
The platform sign-in behind a destination. A destination connects with
"Sign in" or with a "Stream key".
_Avoid_: OAuth, auth mode, credentials

**Channel**:
The platform's own channel a destination streams to.
_Avoid_: target

**Stream key**:
The secret a platform gives for RTMP.
_Avoid_: Manual RTMP, RTMP credentials

**X**:
The platform.
_Avoid_: X / Twitter, Twitter

**Custom RTMP**:
A destination that is any RTMP server.
_Avoid_: Manual RTMP, Custom (alone)

**Stream details**:
A livestream's title, description, privacy and category.
_Avoid_: Broadcast info, metadata, Metadata draft

**Read-only**:
A chat Videorc can read but not post to.
_Avoid_: receive-only

**Reconnect**:
What a destination or a chat needs after its connection dropped, and the
action that fixes it ("Twitch: reconnect to send").
_Avoid_: re-auth, re-authorize

**Discord announcement**:
The one message Videorc posts to each of the streamer's Discord channels when
they go live, through the webhooks they pasted in Destinations → Discord
(one per server). It links each live destination and becomes "Was live" at
the stop (plan 187).
_Avoid_: notification, alert, ping (a ping is only the @here or @everyone it
carries)

**Webhook**:
The Discord URL that lets Videorc post to one channel. It is a secret:
Videorc shows only its last four characters.
_Avoid_: hook, integration, bot

### Windows and pages

**First-run setup**:
The welcome steps shown once on a fresh install: Permissions ("Welcome to
Videorc"), What are you making?, Your look, Sound check, and Where you
stream. Where you stream shows only for Livestreams or Both; Recordings
has four steps. Liquid Chrome fills the main window behind one card; Your
look's scene picture plays the chosen live background inside it. Settings
→ General → Setup and ⌘K offer "Run setup again…"; replaying returns to the
page it opened from and preserves the first-run record. Existing installs
skip setup on update.
_Avoid_: onboarding (in copy), Setup alone (also a sidebar group and a
Destinations tab)

**Stream Manager**:
The live dashboard window: chat, activity, the Sidekick pane (with your
avatar's block at its foot) and the stats bar.
_Avoid_: Chat window, Comments window, comments (for chat)

**Chat**:
The viewers' messages, in Stream Manager and, while on air with Chat in
Studio on, in the Studio's Chat section (plan 204).
_Avoid_: comments

**Presenting screen**, **Monitor screen**:
The two screens of the Stream Deck's Stream Manager Screen key (plan 230).
The Presenting screen is the one viewers see; the Monitor screen is where
the streamer reads chat. A tap moves the Stream Manager from one to the
other; from anywhere else it goes to the Monitor screen. On the key:
Present and Monitor.
_Avoid_: main screen, second screen, shared screen, chat screen

**Chat command**:
A `!name` a viewer types as the first word in chat (`!go`). Videorc answers
as you with the reply you saved, starting with `@their name`, only in the
chat they asked in; `!commands` lists them (plan 226). Edited in
Destinations → Setup → Chat commands. Not the composer's `/` commands (`/marker`,
`/clip`), which never reach chat.
_Avoid_: bot command, slash command (for these), auto reply

**Captions reader**:
The window that shows live captions as text for the streamer.
_Avoid_: Captions window, caption viewer

**Preview**, **Notes**:
The two other windows, by these names.
_Avoid_: Teleprompter, Preview window (as a title)

**Play** (in Notes):
Notes moves its text up by itself while you read it out loud, past the
**reading line**: the row between the two marks, where your eyes stay. Edit
goes back to typing. Inside Notes, free for everyone (plan 281).
_Avoid_: teleprompter mode, autoscroll, presenter view

**Chrome ground**:
The still of Liquid Chrome that plan 208 put under every Videorc window. The
owner removed it on 2026-10-29: windows are now the plain solid (chrome
black in dark, porcelain in light), and only the phone remote still shows
the still.
_Avoid_: wallpaper, background (a scene has one), live background (it never
moves), glass

**Chrome controls**:
The polished controls you touch: the chrome primary button (Go Live,
Continue, Save), the beads on switches and sliders, the plate on what is
selected, and the red Record LED that lights while a recording or
livestream runs. Panels, menus, dialogs and text stay flat.
_Avoid_: metallic, shiny, glass buttons

**Keep on top**:
The pin that keeps a window over other apps, the same name in every window.
_Avoid_: Pin, Always on top, Float

**Health**:
The page with Videorc's verdicts, warnings and the support bundle.
_Avoid_: diagnostics, Diagnostics tab

**Support bundle**:
The redacted file a streamer exports from Health to send to support.
_Avoid_: diagnostics, logs (as the thing to send)

**Import…**:
Bringing a local file into Videorc: an image, a recording, an OBS setup.
_Avoid_: Upload (for a local file), Add file

**Notifications**:
The list behind the bell at the right end of the status bar (plan 250):
what Videorc noticed on its own, one entry per subject, each with its way
out and a Clear. "A notification" is one entry. The operating system's own
banner stays a "system notification".
_Avoid_: alerts, inbox, activity (Activity is the Stream Manager's feed)

**Quiet while recording or live**:
The rule, and its switch in Settings → General → Notifications, that only an
urgent notification pops up while a recording or a livestream runs.
_Avoid_: Do not disturb, DND, focus mode

**Menu bar item**:
Videorc's icon in the macOS menu bar (plan 265). A click opens its menu,
never a recording: the status bar's words and clock ("Recording 2:05"),
then "Start recording", or while something runs "Stop recording" or "End
livestream" (a talk show's livestream ends in the Studio), then the quick
actions ("Hide screen", "Mute microphone", "Save clip", "Switch scene"), the
doors ("Open Videorc", "Open Notes", "Open Stream Manager", "Show last
recording") and "Quit Videorc". Its icon turns red
only while a recording or a livestream runs. The switch is "Show Videorc in
the menu bar" in Settings → General. When the ports land, Windows calls the
same place the notification area and Linux the system tray; copy takes the
platform's word.
_Avoid_: tray (on macOS), status bar icon (the status bar is the Studio's),
menulet

### Agents

**Agents**:
AI apps on this computer (Claude, Cursor, Codex, VS Code and others) that
run Videorc through Videorc MCP: Settings → Remote → Agents, "Let AI agents
control Videorc". Each connected app is "an agent" with the name the
streamer gave it ("Claude Desktop"); Stop disconnects every agent. Plan 209.
_Avoid_: bots, AI assistants, integrations, MCP clients (in copy)

**Videorc MCP**:
What docs and the website call the way agents connect. In agent apps the
server is named `videorc`.
_Avoid_: Videorc API, MCP server (in the app's own copy)

### Avatar, Sidekick and Premium

Two products since plan 239, joined by one rule: Sidekick writes, the avatar
says.

**Avatar**:
The character on the stream: the name, personality and look the streamer
gave it, its comic bubble, reactions and greeting lines. Viewers see it. In
a sentence it is a lower-case common noun ("your avatar", "My avatars",
"New avatar…", "Create your avatar"); capitalized, "Avatar" names the page
(Setup, ⌘6) and the Stream Manager block. Where its own name is at hand the
character goes by it ("Flint on stream", "Say something as Flint"). The
default avatar is Flint the Golem, the official stone character (plan 239
D2; it was named Sidekick until then); "Golem" names only that creature
(kind "Golem", slug `golem`), never a product. Free, except a look made
with AI and creating an Alive avatar. Names a program reads keep `buddy`
and `cohost` (`overlayLayout.buddy`, `cohost.buddy*`, `buddy_say`,
`videorc://buddy`, saved values).
_Avoid_: Sidekick (for the character), the Sidekick, mascot, pet (an Alive
avatar's pack is a "pet pack" in docs and code; copy says "moves"), Avatars
(capitalized mid-sentence), Buddy

**Sidekick**:
The helper only the streamer sees, with no article ("Sidekick reads
chat"): it reads chat, hears the streamer, catches questions, drafts
replies, flags spam, removes comments when asked, takes voice commands and
writes the stream's report. Premium with Cloud AI. It was the name of both
the helper and the character until plan 239, which gave the character its
own word, the avatar. "Sidekick" is the word that wakes it ("Sidekick, clip
that"); speech to text also writes "side kick" or "side-kick", and all
three wake it. The avatar's own name still wakes it too, but copy teaches
"Sidekick" alone. It was called Buddy until plan 236, because speech to
text heard "Buddy" as "body". The hidden "buddy" and "bodhi" wake aliases
expired after 0.26.1; a deliberately chosen avatar name "Buddy" still works. Names a program reads keep `buddy` (`/api/buddy/*`,
`cohost.buddy*`, `set_buddy`, the page id `ai`, saved values).
_Avoid_: Buddy, buddy, co-host (in copy), the Sidekick, Orcle, Sidekick for
the character on stream, "your Sidekick", "Sidekicks"

**Sidekick Live**:
The switch that lets Sidekick join a livestream.
_Avoid_: Buddy Live, Joins my streams, chat mode (for the on switch)

**{name} talks**:
How the avatar talks on its own, named after it ("Flint talks"): Off,
Bubble (in its bubble on stream, never in chat) or Suggest (a card; one
click posts it to chat as you). It is the avatar talking: its greeting lines
and the lines Sidekick writes for it (Answers, Banter, greetings written
with AI). It lives in the Stream Manager's Avatar block. Nothing is ever
posted in chat on its own. It never turns Sidekick on or off; Sidekick Live
does. Plans 211 and 239.
_Avoid_: Chat posting, chat mode, auto chat, Auto (gone since plan 211),
Sidekick talks

**`/sidekick`**:
The Stream Manager composer's command that asks Sidekick to do something
("/sidekick switch to BRB"). `/buddy` still works, unlisted, for two
releases.
_Avoid_: /buddy (in copy)

**Profile**:
The Avatar page's first tab: where the avatar shows, My avatars, Name and
personality with About you, the look (Still or Alive), Reactions and Motion.
Its second tab is Greetings. The page is Avatar; its tabs are Profile and
Greetings.
_Avoid_: the Avatar tab (for the first tab)

**Overview**:
The Sidekick page's first tab (id `live`; it was Profile until plan 239):
Sidekick Live and its status, listening, What Sidekick does and Cloud AI.
The page is Sidekick; its tabs are Overview, Chat, Community, Voice,
Reports and Clean cut.
_Avoid_: Profile, the Sidekick tab (for the first tab)

**Premium**:
The paid plan. A locked feature says "{Feature} is part of Videorc Premium."
with one "View Premium" action.
_Avoid_: Premium required, Upgrade to unlock, Pro, entitlement

### Taking things away

**Delete**:
Destroy something the streamer made: a recording, a scene, a marker. A
recording goes to the Trash (the Recycle Bin on Windows), and the copy names
the bin.
_Avoid_: Remove (for a destroy)

**Remove**:
Take something out of a list or off the stream without destroying it: a
destination, a source, a chat message, a background.
_Avoid_: Delete (when nothing is destroyed)

**Discard**:
Throw away unsaved changes.
_Avoid_: Revert, Cancel changes

**Clear**:
Empty a field, a filter or a view.
_Avoid_: Reset (unless it restores a default), Delete

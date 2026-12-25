# Writing Videorc's UI copy

How every word a streamer reads in Videorc is written: buttons, labels,
toasts, errors, menus, ⌘K, tooltips, the phone remote and the release notes
that quote them. The words themselves (one name per thing) are the glossary
in [`CONTEXT.md`](../CONTEXT.md). The look of the surfaces that carry copy
(toasts, alerts, empty states) is the design skill,
`.claude/skills/videorc-design/SKILL.md`.

Plan 174 S2.1 wrote these rules down; S2.2 to S2.5 apply them across the
app. Two checks hold them (see [Guards](#guards)).

## Voice

- Plain, short and specific. Say what happened, then what to do.
- Talk to the streamer ("you"). When Videorc acts, Videorc is the subject:
  "Videorc is reconnecting."
- Use contractions: can't, don't, isn't, you're, couldn't. Not "cannot" or
  "could not".
- American English: color, canceled, behavior, center, gray.
- No em dashes. Reword with a period, a comma or a colon. `pnpm lint` runs
  `scripts/check-em-dashes.mjs`, which fails on one in app copy.

## Casing

- Sentence case on every button, menu item, tab, title, label, toast and
  status word: "Save local recording", "Needs reconnect".
- Capitalize only names:
  - Videorc, Premium, Sidekick, Sidekick Live. Sidekick, with no article,
    means the helper only: Sidekick Live, reading chat, drafts, flags,
    removals, voice commands, reports, "Sidekick, …" (plan 239 D1);
  - the avatar, the character on the stream, is a lower-case common noun in
    a sentence ("your avatar", "My avatars", "New avatar…", "Use as my
    avatar"); "Avatar" capitalized names the page and the Stream Manager
    block. The character goes by its own name wherever one is at hand
    ("{name} on stream", "{name} talks", "Say something as {name}"). The
    test for a sentence: about the look, the bubble, reactions, motion, the
    picture, the library, creating one or being on the stream, it is the
    avatar; about reading chat, hearing, writing lines, flagging, removing,
    commands, reports or Premium, it is Sidekick. Sidekick writes, the
    avatar says;
  - Go Live, as the action's name ("Go Live", "Use for Go Live…"); the verb
    in a sentence is lowercase ("Go live", "when you go live");
  - pages, sidebar groups and windows: Studio, Sources, Scene, Assets,
    Captions, Avatar, Output, Destinations, Sidekick, Library, Settings,
    Health, Setup, Livestream (the group), Stream Manager, Preview, Notes,
    Captions reader;
  - Scenes, Studio's section that is the home of scenes ("Open Scenes",
    plan 231 D8); a scene in a sentence stays lowercase;
  - platforms and products: YouTube, Twitch, Kick, X, TikTok, Custom RTMP,
    OBS, macOS, Windows.
- A status is a word, never a raw value: "Reconnecting", not "closed" or
  "device-missing".

## Ellipsis

- One character, "…", never three dots ("...").
- On a command that opens a further step asking for a choice or input:
  "Import…", "Rename…", "Choose thumbnail…", "Edit…", "Go live…" (⌘K), "Pair a
  phone…", "Run setup again…", "What's new…", "Add scene…", "Change screen…",
  "Set key…", "Sign in…" and "Authorize X Live…" (both open an account flow in
  the browser).
- Not on a command that acts at once, or one that only opens a page, a
  section or a window: "Delete", "Duplicate", "Open Output", "Open Stream
  Manager", "Open Destinations", "Open Scenes". A dialog's own button acts, so
  Add scene…'s reads "Add scene" or "Add 3 scenes". "Set level for me"
  changes Gain at once, so it has no ellipsis either.
- On every pending label: "Saving…", "Importing…", "Exporting…",
  "Applying…", "Opening preview…".
- A pending label never replaces the name of what was clicked. A scene or
  layout being applied keeps its name with a spinner and "Applying…"
  (issue #1275); a switch still running after a moment adds one status line
  under the list naming what it waits for ("Side by side · Waiting for the
  camera's first frame…"), and a click that takes a switch over says so
  ("Replaces the switch to Screen + camera.").
- Search placeholders say what they search: "Search recordings…".

## Going live (D3)

One verb pair on every surface (plan 174 S2.2). The strings live in
`apps/desktop/src/renderer/src/lib/go-live-copy.ts`, and
`pnpm smoke:start-labels` pins them.

| Where                 | Copy                                                                            |
| --------------------- | ------------------------------------------------------------------------------- |
| Studio buttons        | "Record" (with ␣) and "Go Live": no "…", the owner's exception (plan 235 D2)    |
| Go Live dialog        | title "Go live"; primary "Go live" or "Go live on 3 destinations"               |
| Not public on YouTube | "Go live unlisted?" with "Go live unlisted" and "Change privacy" (or Private)   |
| Stopping while on air | "End livestream", with "Your recording stops too."                              |
| The state             | "On air"                                                                        |
| ⌘K                    | "Start recording", "Go live…"; while running "Stop recording", "End livestream" |
| Shortcut labels       | "Record / stop recording", "Go Live / end livestream"                           |
| An Upcoming event     | "Use for Go Live…"                                                              |
| Menu bar item         | "Start recording"; while running "Stop recording", "End livestream" (below)     |

### The menu bar item

The macOS menu bar item (plan 265) speaks the Studio's words; its strings
live in the core, never as literals in the app: its own in
`desktop/status_item.rs`, the transport's in `studio/transport.rs`, "Start
recording" in `livestream/go_live_copy.rs` (shared with ⌘K) and the
setting's in `settings_page/mod.rs`.

- The first line is the status bar's own words and clock, disabled: "Ready",
  "Recording 2:05", "On air 12:04", "On air · Rec 12:04", "Starting…",
  "Stopping…", "Videorc is reconnecting…".
- The action is ⌘K's: "Start recording"; while something runs "Stop
  recording" or "End livestream" (no "…": the confirmation does the asking),
  and the Studio's "Stopping…", "Force stop" and "Cancel livestream" when
  the Record button shows them.
- Under it, a disabled line when there is one: the reason Start recording
  is disabled, verbatim ("Videorc's recorder isn't available. Export a
  support bundle from Health."), "Wait for Go Live's checks to finish."
  while they run, "Starting Videorc's capture engine…" before the backend
  has been read, or "Your recording stops too." while on air.
- A talk show's livestream ends in the Studio: the item says "On air" for
  it but offers no End livestream. While the local session rests ("Ready",
  or "Failed" until the next status), the room's "On air" or "Recording"
  takes its word.
- Then the quick actions, always in this order (plan 265, D10): "Hide
  screen" (or "Show screen" while it is hidden), "Mute microphone" with a
  tick while muted (never "Unmute microphone": the tick says it), "Save clip"
  and "Switch scene" with the scenes in the Studio's order.
- Then the doors: "Open Videorc", "Open Notes", "Open Stream Manager" (the
  comments' window; never "Open Comments") and "Show last recording". Then
  "Quit Videorc".
- An entry with nothing it could be about is left out: no microphone chosen,
  Clips off, one scene, no recording yet. One that is there but can't run now
  is dimmed, with its reason on the line under it, in the app's own words:
  Hide screen's refusal, "Saving MP4…", "The local recording file is
  missing." While Videorc reconnects, the first line is the reason for all
  of them.
- Its name for a screen reader: "Videorc, Ready", "Videorc, Recording",
  "Videorc, On air". No clock.
- The setting reads "Show Videorc in the menu bar" · "Record, hide your
  screen, mute your microphone and more from the menu bar, even when
  Videorc's window is closed." It
  shows on macOS only until the Windows ("notification area") and Linux
  ("system tray") items land; each platform's word comes from a platform
  helper, never a literal.

## Words to use

- One name per thing: the glossary in `CONTEXT.md`. Recording, not
  session; destination, not target or provider; Stream key, not Manual
  RTMP; X, not X / Twitter; Health and support bundle, not diagnostics.
- "Choose", not "Select", for picking something.
- Delete destroys, Remove takes out of a list or off stream, Discard drops
  unsaved changes, Clear empties a field, a filter or a view.
- Quote a control or a page exactly as it reads today, with "→" for a path:
  "Destinations → Setup", "Settings → Shortcuts". Never point at a page, a tab
  or a button that does not exist.
- Scenes (plans 210 and 231) read the same everywhere. The words are in the
  glossary (Scene, Layout, Default scene, Scene key, Add scene…, Change
  screen…); the strings:
  - Studio's Scenes section and the Scene page say "Each scene shows its own
    screen. ⌃⌥1 to ⌃⌥9 switch them from any app." (the platform's keys), or
    "A scene's key switches to it from any app." once the streamer changed
    them.
  - "Add scene…" makes scenes; its picker's button reads "Add scene" or "Add 3
    scenes", and "Choose at least one." with nothing chosen.
  - "Change screen…" changes what one scene shows: an app, "A specific
    window", a display, or "No screen". A scene for an app says "{App} ·
    front window" ("Front window" on its own card), and a scene whose layout
    draws no screen says "No screen".
  - The scene on stream's fields start "On stream: Figma"; Sources → Screen
    says whose screen it is: "Shown by “Figma”, the scene on stream. Each
    scene keeps its own screen.", or "“Camera only”, the scene on stream,
    shows no screen. Each scene keeps its own screen.", with "Open Scenes".
  - Settings → Shortcuts names a position by the scene in it: "Scene 1 ·
    Figma", and "Scene 9 · no scene" while it's empty. A key another app
    holds says "Another app uses ⌃⌥3". The key HUD's switch (plan 231 D20)
    reads "Show the scene's name when a key switches it".
  - The refusals, as warnings: "Keep at least one scene." (the last one),
    "Switch to another scene first." (deleting the scene on stream while
    recording or live), "This scene is going on stream. Try again in a
    moment." (deleting a scene while a switch puts it on), "No scene uses Side
    by side" (a remote's old layout request), "“Camera only” shows no screen.
    Choose one with Change screen… first." (a layout that draws a screen,
    asked for from outside Studio and the Scene page, which open Change
    screen… instead), "Figma isn't open", "“Figma” already shows this.", and
    "Update Videorc to change your scenes." (a library from a newer Videorc).
  - "Follow the app in front" is the switch, in Studio's Scenes section, and
    "Follows" a row's mark ("Stop following" and "Follow the app" in its ⋯
    menu).
  - Never "saved scene", "Unsaved scene", "New scene…", "Save scene…",
    "Change app…", or a layout as something to switch to.
- Hide screen (plan 210) reads the same everywhere: the control is "Hide
  screen" and then "Show screen", on the scene's Screen row in Studio's Scenes
  section (in the Show stage's Screens while a room is open), and the chip
  while it holds is "Screen hidden". Never "blur",
  "privacy mode" or "censor".
- Several cameras (plan 279) are named, never numbered: "Cut to Overhead
  camera", "Keep Overhead camera ready". Only Settings → Shortcuts names a
  place, "Cut to camera 2", as the key belongs to the place on the strip. The
  words live in `crates/videorc-app-core/src/cameras/copy.rs`.
  - "Ready cameras" is the list in Sources; "Cameras" is the strip under the
    Preview. A camera's state there is "On stream", "Also on stream" (the
    second camera), "Ready", "Starting…", "Paused", "Can't open" or "Off".
  - A problem line says what happens, then why, then what to try, and never
    promises that another port fixes it: "Overhead camera shares USB bandwidth
    with Desk camera, so it runs at 720p. Another USB port may help, or a
    USB 3 camera."
  - A camera's closer framing is its "close-up", named after it: "Desk camera,
    close". The button is "Add close-up", and its choices are "Framing"
    (Medium, Close, Closer), "Place you" (Left third, Center, Right third) and
    "Height" (Higher, Middle, Lower). Never "crop angle", "crop" or "angle".
  - "Camera sync" lines the cameras up: "120 ms late", "held back 80 ms", "not
    lined up". The check is "Check sync…" and asks for claps; a trim by hand is
    "Fine-tune". Never "latency", "offset", "calibrate" or "genlock". The words
    live in `crates/videorc-app-core/src/cameras/sync_copy.rs`.
  - On the Scene page: "Two cameras" (Dual split, Picture in picture), "Second
    camera", "Add camera" and "Remove camera". Never "PiP", "multicam",
    "B-cam" or "input". A layout or a pick that opens a camera says so first:
    "Picking one turns on Overhead camera and keeps it ready." With one camera
    connected: "Connect a second camera to use these." With Camera set to Off:
    "Choose a camera in Sources first." Never "next to each other": in 9:16
    one is above the other. The Studio has the same two layouts under the camera
    pictures, after the name of the scene's own layout, which is the way back:
    "Screen + camera", "Dual split", "Picture in picture". Beside them,
    "Second camera" picks who stands there.
- Videorc Camera (plan 214) is the camera other apps see, one name
  everywhere: "Videorc Camera", never "virtual cam", "vcam" or "webcam".
  Its home is Output → Camera for other apps; ⌘K reads "Turn Videorc
  Camera on" and "Turn Videorc Camera off". The words live in
  `lib/virtual-camera-view.ts`, and its test pins every state's line.
  macOS asks for approval in a place that moved, so the line names the path
  for the Mac's version, quoted exactly as System Settings reads it, with
  one "Open System Settings" button:
  - macOS 13 and 14: "Allow Videorc Camera in System Settings → Privacy &
    Security."
  - macOS 15 and later: "Allow Videorc Camera in System Settings → General
    → Login Items & Extensions → Camera Extensions."
- Community (plan 225) reads the same everywhere. The tab is **Community**,
  in Sidekick after Chat. A viewer is a **person** with **accounts**; the
  chip on the first row of their stream is "Regular · 14", "Back · 3 wk"
  (weeks under 8, then "Back · 3 mo") or the milestone label ("10th
  stream", "5 in a row", "One year"); "First chat" stays as it was. Say
  "in a row", never "streak" (Twitch's word), and "regular", never "VIP" or
  "loyal". The card is "About {name}", with "Same person as…", "Not the
  same" ("Split off"), "Mark as bot" / "Not a bot", "Forget {name}…" and
  the note's line "Only you see this. Sidekick never changes it." Links the
  streamer settles are "Links that need you", with "Same person" and "Not
  the same"; a suggestion reads "Might be the same as {name} on
  {platform}"; a cancelled or hijacked word reads "A !link with {name} on
  {platform} needs you". The settings are "Remember my community",
  "Regular after", "Welcome regulars on stream", "Show milestone cards
  automatically", "Sidekick remembers" and "Community sync"; the data actions
  are "Export…", "Import…" and "Forget everyone…" (the confirm "Forget
  everyone?"). The YouTube line is exactly "YouTube viewers are remembered
  for 30 days after they chat (YouTube's rules)." The avatar's bubble lines
  for the viewers' commands are "Done, {name}. I've forgotten you.", "Welcome
  back to the list, {name}.", "Unlinked, {name}." and "Linked: {name} on
  {platform} and {name} on {platform}." (one name when both match); the
  wave says "Hey {name}!". Never promise chat: nothing in Community posts.
- Blind spots (plan 283) is the feature and its switch, under the Preview,
  with "Blind spots settings" on its caret. The popover's button is "Show for
  3 seconds"; the key and ⌘K say "Show blind spots for 3 seconds". ⌘K also has
  "Turn on Blind spots" and "Turn off Blind spots". It is a guide: never say
  it protects, guarantees or hides anything.
- Point (plan 274) reads the same everywhere. The feature and its switch are
  **Point**, under the Preview, with "Point settings" on its caret; the key
  is **Point here** (in Settings → Shortcuts and ⌘K), and the chip
  while a mark shows is **Pointing** (clicking it clears the mark). ⌘K reads
  "Turn Point on", "Turn Point off", "Point here" and "Point settings". The
  popover's rows are "Look" ("Circle", "Highlight", "Zoom"), "Hold",
  "Listen for" ("Pointing phrases only", "Pointing and names") and "What
  you can say", which lists only phrases that work today. Saying it is
  Premium and the key is not, so the Premium line adds one sentence:
  "Saying “look at this” is part of Videorc Premium. The Point here key
  works without it.", with "View Premium". Every line that says saying it
  can't work ends by saying the key still does. Where the pointer can't be
  found the popover says why in one line at its top, as Focus zoom's does:
  over a window shared on Linux, "Point can't find the pointer over a shared
  window here. Share the screen to point.", with "Naming things works."
  where it does. A choice not built yet is
  shown off with "… comes in a later update." Names ("the Save button",
  "line 40", "where it says …", "the error at the bottom") need "Pointing
  and names"; where the screen can't be read yet that choice is off with
  "Naming things on screen comes to this computer in a later update." A
  name that finds no single place marks nothing and shows "Didn’t find
  ‘{words}’" under the Point control for 3 s, seen only by the creator. A
  screen that can't be read in time says "Too much text to read in time." in
  the same place for 6 s, with "Say where, like “at the top”." where that
  would help. Either goes sooner once a mark comes or names go off, and
  neither is ever a toast. The words live in `crates/videorc-app-core/src/studio/point.rs`, and its
  tests pin them. Never "laser", "pointer mode", "annotate" or "wake word".
- Premium, always the same sentence and action: "{Feature} is part of
  Videorc Premium." with one "View Premium" button.
- Platform-true words come from the platform helpers, never a literal:
  `revealInFileManagerLabel()` ("Show in Finder" or "Show in folder"),
  `trashName()` (Trash or Recycle Bin) and `osSettingsName()` in
  `lib/platform.ts`, and the computer noun and default paths in
  `lib/platform-copy.ts` (plan 174 S1.4). Shortcut keys come from the
  shortcut helpers (S1.2), never a typed "⌘" or "Cmd+".

## No internals

Copy never names how Videorc is built. The copy guard fails on these words
in readable strings:

| Never                                       | Say instead                                                  |
| ------------------------------------------- | ------------------------------------------------------------ |
| backend, socket, WebSocket, RPC             | "Videorc": "Videorc is reconnecting. Try again in a moment." |
| OAuth, callback                             | "Sign in", "Connect", "Finish connecting {Platform}"         |
| provider                                    | the platform's name, or "destination"                        |
| revision, compositor                        | what the streamer sees: "the scene", "the preview"           |
| entitlement                                 | the Premium sentence                                         |
| `VIDEORC_*`, Electron                       | nothing: developer strings go to the console                 |
| diagnostics                                 | "Health", "support bundle"                                   |
| Manual RTMP                                 | "Stream key"                                                 |
| X / Twitter                                 | "X"                                                          |
| Streaming tab, Recording → Output           | "Destinations", "Output"                                     |
| Open Live, Open Recording, Customize        | the control's real label                                     |
| Command Palette                             | "Search" (⌘K)                                                |
| receive-only                                | "read-only"                                                  |
| "..."                                       | "…"                                                          |
| an icon's component name, like `DeleteIcon` | the word: "Trash"                                            |

Raw error text never reaches a toast or a line. Map it to copy
(`userErrorMessage`, plan 174 S2.4); the raw text goes to the console and
the support bundle.

## Toasts

A toast is the answer to something the streamer just did, for news the
interface does not already show (the design skill's "Toast discipline").
Never a success toast for a scene, layout or source change: the stage is
the confirmation. The one exception is the key HUD (plan 231 D20), and it is
not a toast: when a key, the Stream Deck or the phone switches the scene
while no Videorc window is in front, a chip off stream shows the scene's
name and key for a moment ("T3 Code ⌃⌥2"), or the refusal ("Figma isn't
open"). What Videorc notices on its own is a notification ("Notifications"
below), and its words follow the same shape.

- Shape:
  - the title is the outcome, with no period: "MP4 ready", "Couldn't
    import the image";
  - the description is whole sentences, with periods;
  - at most one action, named by its verb: "Show in Finder", "Retry",
    "Open Destinations".
- Type by meaning; the type colors the icon only, never the toast:
  - error: it failed and needs you;
  - warning: it can't happen now, or it is degraded;
  - info: neutral news, or a step to take ("Approve the connection in your
    browser");
  - success: something finished out of view (a recording saved, an import
    done, an account connected).
- Duration:
  - about 4 s for a one-line toast;
  - 8 s or more with a description;
  - persistent with an action. Never pinned to mirror a state: a state
    that is still true is an open notification, and "{X} is back" resolves
    it.
- One id per kind of toast, so a newer one replaces the older and the same
  news never stacks twice.
- Never a refusal as an error. "Renaming takeovers is locked while you're recording
  or live" is a warning.

## Notifications

The list behind the bell (plan 250). One entry per subject, in the words a
toast would use.

- The title is the outcome with no period ("Your stream is choppy"); the
  detail is whole sentences ("The other 2 destinations keep streaming.").
- A recovery takes the entry over with its own title and says how long the
  problem lasted: "Your stream is smooth again" · "It was choppy for 38 s."
  Without words of its own: "It lasted 38 s."
- A repeat says so in the detail and never adds a row: "Twice.",
  "3 times.". A problem that cleared and returned inside a minute: "Came
  back once.", "Came back 3 times."
- A session's open problems end with it: "Ended with the livestream.",
  "Ended with the recording."
- At most two buttons, the first one the way out: a fix by its verb
  ("Unmute", "Retry"), or a door as "Open {page or section}" ("Open Audio",
  "Open Destinations"), quoted as the page reads.
- The fixed words: "Notifications", "Now", "Earlier", "Clear all", "Clear
  {title}" (the button's name), "No notifications" · "Problems and finished
  work show up here.", "Quiet while recording or live." and "Quiet is off
  while recording or live." (the list's footer), "Open notifications" (⌘K).
- The setting reads "Quiet while recording or live" · "Only urgent problems
  pop up. Everything else waits in Notifications."
- The bell's name for a screen reader: "Notifications, 2 unread, 1 urgent".
- Times: an open problem shows how long it has been open ("0:40", then
  "2 min"); everything else how long ago it happened ("now", "14 min",
  "3 h").

## Errors

- Shape: "Couldn't {verb} {object}", then why when Videorc knows it, then
  one fix.
  - "Couldn't import the image" · "It isn't a PNG or a JPEG. Choose another
    image."
  - "Couldn't start recording" · "The microphone is in use by another app."
    · Retry
- Unknown cause: "Couldn't {verb} {object}." and "Try again. If it keeps
  happening, export a support bundle from Health."
- Videorc offline: "Videorc is reconnecting. Try again in a moment."
- A field's own error sits under the field (`FieldError`), in monochrome
  text with the error icon.

## Disabled and locked

- A disabled control always says why, in one of these:
  - a line under it (`SegmentedControl`'s `disabledReason`, PowerSlider);
  - the `DisabledReason` tooltip (plan 174 S1.1);
  - one Alert that leads the tab, when everything in it is locked.
- Locked while recording or live: "Locked while you're recording or live.
  Changes apply the next time you record or go live." (the lock Alert of
  plan 174 S1.5; "session" stays out of copy).
- Locked by the plan: the Premium sentence and "View Premium".

Takeover imports remain available while recording or live. Only rename,
reorder and delete use the session lock; explain that scope beside them.

## Numbers, time and missing values

- One spelling per fact, from the formatters (plan 174 S1.4): "1080p ·
  30 fps · 6 Mbps", "1920 × 1080", "2:05" and "1:02:05".
- Plurals are real words: "1 viewer", "12 viewers". Never "viewer(s)".
- A value Videorc can't read shows "–" with the reason on hover. Never an
  unmeasured zero.

## Guards

- `apps/desktop/src/renderer/src/renderer-copy-guards.test.ts` reads every
  JSX text and every string that reads as prose in the renderer (a toast, an
  error message, a label, a placeholder) and fails on:
  - an icon component's name (`DeleteIcon`), with no exceptions;
  - the words in [No internals](#no-internals) and "...", with no
    exceptions (plan 174 S2.5 brought the last offenders to zero, so there
    is no allowlist);
  - a Title Case command label: the text of a `Button`, a menu item, a tab
    or a dialog action may capitalize a word after its first only when it
    is a name from [Casing](#casing) (`CAPITALIZED_NAMES` in the test).
    "Import From OBS" fails; "Open Stream Manager" passes.
- `pnpm lint` runs `scripts/check-em-dashes.mjs` (no em dash in app copy).
- `renderer-buddy-name-guard.test.ts` keeps the companion's retired names
  out of copy (plans 170 and 171, and "Buddy" since plan 236). The Buddy
  check reads only what a person reads (JSX text and string literals): code
  names stay `buddy`. The backend's words have the same check,
  `the_backend_copy_says_sidekick_not_buddy` in `buddy_act.rs`.

## Page shortcut numbering

Page numbers follow the visible sidebar rows in both apps (owner Q187).
Studio through Destinations keep ⌘1–⌘6. When Guests is hidden, Avatar is ⌘7
and Sidekick is ⌘8. When Guests is visible, Guests is ⌘7, Avatar is ⌘8 and
Sidekick is ⌘9. Update chips, tooltips, Search, Settings → Shortcuts, menus
and bindings together as talk-show availability changes, including an open
room keeping Guests visible. On Windows and Linux, use Ctrl in place of ⌘.
Images ⇧⌘G, Sounds ⇧⌘S, Library ⌘0 and Settings ⌘, remain fixed.
Remote and Stream Deck actions address stable IDs, not sidebar positions.

The temporarily unused ninth page key stays reserved for page navigation,
so a saved global binding cannot take it when Guests becomes visible.

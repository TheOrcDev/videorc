# Remote Control

Videorc exposes a local, token-gated remote-control surface (issue #143) so a
Stream Deck — or any local integration (Companion, Loupedeck, scripts) — can
start/stop sessions, switch scenes, mute the mic, show takeovers and banners,
and bring windows forward. **Off by default**; enable it in Settings → Remote → Remote control.

Two integration tiers:

1. **Global shortcuts (no protocol):** Settings → Shortcuts → Global shortcuts registers
   OS-wide accelerators for record/stream/mic/system audio. Bind them to any
   macro tool or a Stream Deck Hotkey action. Works while Videorc is in the
   background. While live, a stop needs a second press within 2 s ("Press
   again to end the livestream", plan 174 D2).
2. **The remote protocol below** — richer: scenes, takeovers, banners, windows,
   and live state for key rendering. The official plugin lives in
   `apps/streamdeck-plugin`.

### The Stream Manager Screen key

The **Stream Manager Screen** key (plan 230) moves the Stream Manager
between two screens you pick in its settings:

- **Presenting screen**: the screen viewers see.
- **Monitor screen**: the screen where you read chat.

A tap moves the window to the other screen. If the window is closed,
minimized or on a third screen, a tap puts it on the Monitor screen.
Each screen keeps the frame the window had there last, so you place it once
on each screen. The key never changes Hide from stream: that switch stays in
the Stream Manager and ⌘K. A tap to the Presenting screen gives the
window the focus, so you can answer viewers at once. A tap to the Monitor
screen while the Stream Manager has the focus hands it to the app you used
last before Videorc, if it still runs. macOS brings that app to the front.
Windows lets no app pick another app's window, so there the window gives
the focus up and Windows hands it to the window behind; Videorc's own
windows (the Studio, the preview, Notes) are passed over until the focus
reaches another app, usually the one you present from. Otherwise a tap to
the Monitor screen leaves the focus where it is: a minimized window comes
back without it on Windows, and on macOS, where restoring a window
activates Videorc, the focus goes back to the app you used last.

The tap moves the window on macOS, Windows and Linux on X11. Wayland gives
no app a say in where its window goes, so in a Wayland session the key
reads **Not on Wayland** and a tap does nothing; a hold still works.

Hold the key for half a second to bring the Stream Manager to the front
where it is, with the focus: for example when another app covers it on the
Monitor screen. A hold on a closed window opens it where it was last. A
hold while you are using it (it has the focus) closes it. The key shows its
tick when the hold lands.

The title says where the window is: **Present**, **Monitor**, or **Hidden**
when it sits on the Presenting screen and viewers really do not see it
(Hide from stream is on, and this computer can hide it). It reads **Closed** while the window is closed or minimized,
**Away** while it sits on another screen, and **Pick screens** until both
screens are picked, connected and different. With a Videorc older than the
key (one that sends no screen list), it reads **Update Videorc**, a press
does nothing, and its settings say to update. A tap refuses while either
screen is not connected ("That screen isn't connected. Pick your screens
again."), and says so when the window did not reach its screen.

The key remembers each screen's name as well as its id. While a picked
screen's id is connected, the key keeps it. macOS gives a monitor a new id
when you plug it in again, so when the id is gone the key finds the screen
by its name and keeps working without a new pick. A key picked before it
saved names learns them the next time both screens are connected. Some
labels are numbered by the screens' order, which can change after a
re-plug: two monitors of the same model and size ("DELL U2723QE 1 (2560 ×
1440)") and a screen Videorc can't name ("Screen 1"). The key never moves by
those labels, only by id, so after re-plugging twin monitors it may read
**Pick screens**: pick them again.

### Stream Deck key states

Each toggle key of the plugin has two states, and Videorc's confirmed state
picks one: state 0 when off, state 1 when on. Give each state its own image
in the Stream Deck app to see what the audience sees at a glance.

| Key                   | On (state 1) while                                                   |
| --------------------- | -------------------------------------------------------------------- |
| Record                | a session runs with recording on                                     |
| Go Live               | a session runs with streaming on                                     |
| Mic                   | the mic is not muted                                                 |
| System audio          | the session mixes system audio                                       |
| Sidekick              | Sidekick Live is on                                                  |
| Layout                | its layout is on the picture                                         |
| Scene                 | its saved scene is the active one                                    |
| Takeover              | its own takeover shows                                               |
| Banner                | its banner shows                                                     |
| Play sound            | its sound plays                                                      |
| Hide screen           | the screen is hidden                                                 |
| Stream Manager Screen | the Stream Manager shows on the Presenting screen and viewers see it |

A press follows the state the key shows. The Stream Manager Screen key is
the exception: it is not a toggle. Its state only says whether viewers see
the window, and a tap goes where its section above says. An off Record or Go Live key
starts (Videorc refuses while another session runs, and the key alerts);
an on key stops the session. A Takeover key shows its takeover, switching
from any other, and hides it when it already shows. When Videorc is
offline, every key shows state 0.

**AI agents** (Claude, Cursor, Codex and other MCP apps on this computer)
use a separate door, Videorc MCP: Settings → Remote → Agents, its own
loopback listener, role, per-agent tokens and tool catalog
([`docs/agents-mcp.md`](agents-mcp.md), plan 209). It reuses the same Studio
action executor as the intents below, so a tool and a key run the same
handler, but it changes nothing here: the remote and Phone remote
allowlists, `RemoteIntent`, `LAN_EVENTS` and the Stream Deck's Go Live
behaviour are exactly as this page describes (D19).

## Pairing (same machine)

When Remote Control is enabled, the backend writes a discovery file next to
its database (macOS: `~/Library/Application Support/Videorc/remote-control.json`),
mode `0600`, deleted on disable and at shutdown:

```json
{ "host": "127.0.0.1", "port": 54321, "token": "…", "protocol": 1 }
```

Connect a WebSocket to `ws://<host>:<port>/ws?token=<token>`. Settings →
Remote → Remote control → Regenerate rotates the token after a confirmation
("Regenerate the pairing token?"); **regenerating closes every paired
client**. Turning Remote control off asks first too, because it closes
Phone remote and every Stream Deck with it.

## Security model

- The remote token maps to a dedicated backend role whose method admission is
  a hard allowlist: `remote.describe` and `remote.intent`. Everything else
  answers `forbidden-method` — including the event-filter mutation commands,
  so a remote socket can only ever receive `remote.state` and `remote.ack`
  events. No tokens, file paths, or URLs cross the remote socket — including
  `backend.ready`, which carries the renderer credential and is never sent to
  a remote socket.
- Intents are validated and debounced (150ms per intent family) by the
  backend, then RELAYED to the renderer, which executes them through the
  same code paths as the on-screen buttons — validation and confirmation
  logic included. There is no way to start a session the UI would refuse.
  The three banner intents are one family of their own, so a banner key
  never swallows the takeover key beside it.
- A banner intent names its banner by id. One the list no longer has acks
  `ok: false` with "That banner isn't available anymore."; a refusal acks
  the desktop's own sentence ("Four banners are showing. Hide one first.");
  any other failure "Couldn't show the banner.", "Couldn't hide the banner."
  or "Couldn't hide the banners.".
- The two sound intents (plan 189) are a family of their own too, debounced
  at 80 ms instead of 150 ms so a fast drummer still gets every press, and
  per sound: two different sound keys pressed together both play, while one
  key bouncing is refused (`soundStop` with a `soundId` shares that sound's
  window; stop-all has its own). One
  whose sound is gone acks "That sound isn't available anymore."; a refusal
  acks the desktop's sentence; any other failure "Couldn't play the sound.",
  "Couldn't stop the sound." or "Couldn't stop the sounds.". The renderer
  runs sound intents in order among themselves but never behind another kind
  of intent (a slow scene switch can't hold an airhorn back); a sound intent
  that still waited over a second acks "That sound was pressed too long ago,
  so it didn't play." instead of playing late.

## Requests

`{"id":"…","method":"remote.describe"}` → `{ describe, state, protocol }`
where `describe` lists `layoutPresets`, `layoutLabels` (each preset id's
name as the desktop shows it, `{ "screen-camera": "Screen + camera" }`,
since plan 174 S2.3a; absent from older apps), `takeovers` (`{id, name}`),
`banners` (`{id, name, shown}` in Assets order, since plan 186; absent from
older apps), `sounds` (`{id, name, playing}` in board order, since plan 189;
absent from older apps), `windows`, and `screens` (`{id, name}`: each
display's id and the monitor's name as the OS shows it (twin monitors get
their size, then a number; a display without a name is "Screen N"), for the Stream
Manager Screen key, since plan 230; absent from older apps).

`describe` changes too: a banner shown or hidden flips its `shown` there, and
a sound starting or ending flips its `playing`, not in `remote.state`. Every change the desktop publishes arrives as a
`remote.state` event, so a client that renders banners re-reads
`remote.describe` after each one (one read at a time). The official Stream
Deck plugin and the phone page both do.

`{"id":"…","method":"remote.intent","params":{…}}` → `{ intentId, accepted,
message? }`. Accepted intents produce a `remote.ack` event
(`{intentId, ok, message?}`) after the renderer executes them.

Intent params (`kind` + fields):

| kind                                                     | fields                                   | effect                                                                                                                                                                                                                                                                            |
| -------------------------------------------------------- | ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `recordStart` / `recordStop` / `recordToggle`            | —                                        | start or stop recording (see [Starting and stopping](#starting-and-stopping))                                                                                                                                                                                                     |
| `streamStart` / `streamStop`                             | —                                        | go live or end the livestream; `streamStart` needs a ready destination                                                                                                                                                                                                            |
| `micMute` / `micUnmute` / `micToggle`                    | —                                        | microphone mute                                                                                                                                                                                                                                                                   |
| `systemAudioOn` / `systemAudioOff` / `systemAudioToggle` | —                                        | system audio on/off (plan 069); refused while the device cannot run                                                                                                                                                                                                               |
| `buddyLiveOn` / `buddyLiveOff` / `buddyLiveToggle`       | —                                        | turn Sidekick Live on or off, with the same rules as the Stream Manager: on needs Premium and the Cloud AI consent, and a refused ack says why; off has no gate. While Sidekick's settings load, all three are refused ("Loading your Sidekick settings… Try again in a moment.") |
| `ringLightOn` / `ringLightOff` / `ringLightToggle`       | —                                        | turn the ring light on or off (plan 263 R7) through the app's own toggle, its three-a-second limit included; refused with the reason when the platform can't draw it, no screen is connected, or the key came too fast |
| `sceneApply`                                             | `sceneId?`, `screenId?`, `layoutPreset?` | switch by `sceneId`; legacy `layoutPreset` switches to the first scene using it in the current orientation, else "No scene uses {Layout}"; `screenId` changes the screen of the scene on stream (at least one target required; `sceneId` takes precedence over layout)            |
| `takeoverShow`                                           | `assetId`                                | show a takeover image (BRB etc.)                                                                                                                                                                                                                                                  |
| `takeoverHide`                                           | —                                        | hide the takeover                                                                                                                                                                                                                                                                 |
| `bannerShow`                                             | `bannerId`                               | show that banner (plan 186; explicit, idempotent)                                                                                                                                                                                                                                 |
| `bannerHide`                                             | `bannerId?`                              | hide that banner; without `bannerId`, hide every banner                                                                                                                                                                                                                           |
| `bannerToggle`                                           | `bannerId`                               | show or hide that banner, from its `shown` in `describe` (for one deck key)                                                                                                                                                                                                       |
| `soundPlay`                                              | `soundId`                                | press that sound (plan 189): the sound's own mode decides, like its key in Studio                                                                                                                                                                                                 |
| `soundStop`                                              | `soundId?`                               | stop that sound; without `soundId`, stop every sound                                                                                                                                                                                                                              |
| `windowFront`                                            | `window`: `notes`\|`comments`\|`preview` | bring window forward (`comments` is the Stream Manager)                                                                                                                                                                                                                           |
| `streamManagerScreenSwap`                                | `presentingScreen`, `monitorScreen`      | move the Stream Manager to the other of the two screens (display ids); from closed, minimized or a third screen it goes to the Monitor screen. Both ids are required, must differ and are at most 32 bytes. It never sets Hide from stream (plan 230)                             |
| `streamManagerFrontOrClose`                              | —                                        | the same key held (plan 230): bring the Stream Manager to the front where it is, with the focus, or close it when it already has the focus. Shares the `streamManagerScreenSwap` debounce                                                                                         |
| `commentHighlight`                                       | `messageId`                              | put that live-chat comment on stream (explicit show, idempotent — never a toggle)                                                                                                                                                                                                 |
| `commentHighlightClear`                                  | —                                        | take the on-stream comment down                                                                                                                                                                                                                                                   |
| `clipMark`                                               | `seconds?`: `30`\|`60`                   | save a clip: the last 30 seconds (no `seconds`) or the last minute (`60`) whenever the ring holds frames, and a mark while recording; any other length is refused (plans 068, 181, 199)                                                                                           |
| `roomLayout`                                             | `layout`: `solo`\|`side-by-side`\|`screen-people`\|`spotlight` | set the open talk show's layout (plan 267), with the Show stage's rules: a layout the Show stage disables is refused with its reason; no room open is refused ("No talk show is open.") |
| `roomPersonOn` / `roomPersonOff`                         | `identity`                               | bring someone in the room on stage (the host stays first) or send them backstage (their spotlight and screens go with them); a full stage refuses with the Show stage's words, and the host is never sent off |
| `roomSpotlight`                                          | `identity?`                              | spotlight someone on stage (the Spotlight layout); without `identity`, clear the spotlight |

### The talk-show stage (plan 267)

While a talk-show room is open, `remote.state` carries `room`:
`{ layout, layouts[{id,label,enabled,reason?}], people[{identity,name,host,
onStage,spotlight}], bringOnBlocked? }`. It is absent while no room is open.
The Studio applies each room intent to the stage it holds and sends it whole
(`cloud.stage.set`), exactly as the Show stage does, so the Show stage and
every remote see the same stage. The four intents share one debounce bucket.

**Leak argument:** the names are the ones on the program already (the
host's row reads "Host"), identities are LiveKit identities and not
secrets, and no invite link, token, join request, device, connection
quality or screen appears. `remote.state` is already a LAN event, so no new
event reaches a phone.

The phone page shows a Stage group (the layouts, then People: tap to bring
on or send backstage, hold to spotlight) while `room` is present.

### Starting and stopping

Plan 174 S3.1 made every start explicit. `recordStart` records and
`streamStart` goes live, whatever output mode the Studio saved last, and both
run the Studio's own starts, so a remote can never start what the Studio
would refuse. The failed ack carries the reason, so a deck key can say why.

- `recordStart` refused: the Studio's reason ("Pick a screen or a camera
  first."), or "You're already recording or live." while one runs.
- `streamStart` needs a ready destination. Without one the ack is
  `ok: false` with the Studio's reason ("Set up a destination to go live.").
  With one it opens the Go Live dialog on the computer, where the streamer
  confirms; the ack is `ok: false` with "The livestream didn't start. Finish
  going live on your computer." Go Live records too only when Output's
  recording is on (D19).
- `recordStop` and `streamStop` stop the running recording or livestream at
  once. Unlike an in-app stop, there is no End livestream confirmation: a
  Stream Deck key and the phone's hold-to-stop are deliberate device actions
  (plan 174 D2). `recordToggle` stops whatever runs.

## Events

- `remote.state` — the full projection on every change:
  `{ sessionState, sessionActive, recordEnabled, streamEnabled, micMuted,
layoutPreset, activeTakeoverId, windows, systemAudioOn, systemAudioAvailable, savedScenes, activeSavedSceneId, buddyLive, ringLight, streamManager }`.
  Render keys from THIS, not from optimistic intent. `systemAudioOn` is what
  the session mixes (the request while idle, or until the session reports
  it) and is always `false` while `systemAudioAvailable` is `false`. An app
  that predates plan 069 omits both. While a session runs,
  `recordEnabled` and `streamEnabled` say what that session does (a Record
  take is `true`/`false` whatever Output says), until the stop completes;
  while idle, they are the saved Output and Destinations settings. Apps up to
  0.20.2 always send the saved settings. `buddyLive` is `true` while Sidekick
  Live is on, and `false` until Sidekick's settings load. Apps up to 0.20.2
  omit it. `streamManager` is `{ screenId, visible, hiddenFromStream }`:
  the display the Stream Manager sits on (`null` while closed), whether it
  shows (open and not minimized), and whether viewers really do not see it:
  its Hide from stream switch is on and this computer hides it (plan 230).
  Apps up to 0.22.1 omit it.
- `remote.ack` — `{ intentId, ok, message? }` after the renderer executed
  (or refused) an accepted intent.

Renderer/admin sockets (never remote sockets — their event filter is locked
to the two events above) additionally receive `remote.control.status` —
`{ enabled, token, port, connectedClients, discoveryPath }` — on every
enable/disable/regenerate and on each remote client connect/disconnect, so
UI surfaces track the remote-control state without polling.

## Gates

`pnpm smoke:record-latency` pairs a fake client the same way and drives real
`recordStart` / `recordStop` intents through the renderer to measure Record
button latency; `pnpm smoke:record-latency:gate` enforces the calibrated OBS-parity
budgets (`docs/acceptance/2026-09-16-record-latency-calibration.md`).

`pnpm smoke:remote-control` (part of `smoke:local-gates`) drives the real
app: discovery-file contract (0600, port/token match), allowlist enforcement,
filter-lock enforcement, micToggle + sceneApply round trips against
backend-confirmed state, debounce, and regenerate-cuts-clients.

---

# Protocol 2 — Phone remote (LAN)

A phone on the same Wi-Fi as a **live comment monitor + Stream Deck**: read
every chat message, tap one to put it on stream, switch scenes, show takeovers
and banners, mute the mic, start/stop. **Off by default**; Settings → Remote → Phone remote. Turning
it on also turns Remote control on; turning Remote control off closes it (the
confirmation names how many paired phones it disconnects).

The backend serves its own client at `http://<lan-ip>:<port>/` — a static page
(`crates/videorc-backend/remote_web/`). `remote-client.js` in that folder is
the **reference client**: zero dependencies, runs in a browser and in node, and
is what the smoke and the unit tests drive. A native mobile app is a port of
that one file; everything it needs is specified here.

Protocol 1 (loopback, discovery file, token in the URL) is unchanged.

## Listener

- A **separate listener and a separate router** on `0.0.0.0:7420` (falls back
  through 7421–7429; the chosen port is persisted so bookmarks survive
  restarts; all busy ⇒ an explicit error in Settings, never a random port).
  It exists only while Phone remote is enabled.
- It serves the page assets and `/ws`, nothing else. The main backend router
  (preview frames, session posters, compositor status, OAuth callback) stays on
  `127.0.0.1` and is structurally unreachable here.
- `Host` must be an IPv4 literal (DNS-rebinding guard → `421`). A websocket
  `Origin`, when present, must equal the listener's own origin (→ `403`).
  Native clients send no `Origin`.
- Every response: strict CSP (`default-src 'self'`, no third-party requests,
  `frame-ancestors 'none'`), `Cache-Control: no-store`, `nosniff`,
  `Referrer-Policy: no-referrer`.
- Renderer and admin tokens **do not authenticate** on this listener; its
  handler never consults them. Every LAN socket is `BackendRole::Remote`.
- Limits: 5 s to authenticate, 1 KB pre-auth frame, 16 KB frames, 8 sockets,
  16 paired devices, 5 credential failures per minute per address (→ `429`).

## Why not TLS

A self-signed certificate is unusable for a page on a phone: iOS Safari refuses
`wss://` to an untrusted cert outright, and both platforms put a full-screen
warning in front of the page. So the transport is plain HTTP/WS (the same
trade OBS WebSocket makes) and the security is in the application layer:

- **No secret ever crosses the wire.** The QR code carries a single-use,
  5-minute pairing ticket in the URL _fragment_, which browsers never send.
  Both sides _derive_ the long-lived device key from it.
- **Mutual challenge-response** on every connection.
- **Every client frame is MAC'd** with a strictly increasing sequence number:
  a passive sniffer learns nothing reusable to forge or replay commands; an
  on-path attacker cannot inject or replay an intent. Any frame that fails
  verification closes the socket. Server-to-client content (chat and, when
  enabled, Notes) crosses Wi-Fi in plain text, so Notes is off by default with
  a trusted-Wi-Fi warning right at the switch.

**Residual risk (accepted for the web page only):** an _active_ attacker on the
user's own LAN could tamper with the page's JavaScript while it is being
served. A native app does not have this hole (its code is not delivered over
the network), and a pinned-TLS upgrade stays possible — the QR can carry a
certificate fingerprint.

Browsers treat `http://` LAN origins as insecure contexts, so `crypto.subtle`
and `navigator.wakeLock` do not exist there. The page ships a pure-JS
HMAC-SHA256 (`hmac.js`, vector-tested against `node:crypto`).

## Pairing URL

```
http://<lan-ip>:<port>/#p=<pairingId>.<pairingSecret>      from the QR code
http://<lan-ip>:<port>/#d=<deviceId>.<deviceKey>           after pairing
```

Secrets and keys are 32 bytes, **base64url without padding**. After pairing the
page rewrites its own URL to the `#d=` form (and stores it in `localStorage`):
the origin is an IP address, so if DHCP moves the computer the storage is gone
but a bookmark or home-screen icon still carries the credential. If the address
changed, scan a new code.

## Handshake

`MAC(key, a, b, c)` = `HMAC-SHA256(key, a + "\n" + b + "\n" + c)`, base64url.

```
S→C  {"t":"hello","protocol":2,"serverNonce":"<b64url 32B>"}

C→S  {"t":"pair","pairingId":"…","clientNonce":"<b64url 32B>","deviceName":"iPhone · Safari",
      "mac": MAC(pairingSecret, "pair", serverNonce, clientNonce)}          first time
C→S  {"t":"auth","deviceId":"…","clientNonce":"…",
      "mac": MAC(deviceKey, "auth", serverNonce, clientNonce)}              afterwards

S→C  {"t":"ready","protocol":2,"deviceId":"…","deviceName":"…",
      "mac": MAC(deviceKey, "ready", clientNonce, serverNonce)}
S→C  {"t":"error","code":"…","message":"…"}   then close
```

- `deviceKey  = HMAC(pairingSecret, "device\n"  + serverNonce + "\n" + clientNonce)` (pair path; raw 32 bytes)
- `sessionKey = HMAC(deviceKey,     "session\n" + serverNonce + "\n" + clientNonce)`
- The client **must verify `ready.mac`** before trusting anything — it proves
  the desktop holds the key too.
- The ticket is consumed only by a successful `pair`; a forged attempt cannot
  burn the owner's code. One live ticket at a time.
- Error codes: `malformed`, `rate-limited`, `unknown-device`, `bad-mac`,
  `pairing-expired`, `too-many-devices`. The last four are permanent for those
  credentials — stop reconnecting and ask for a new scan.

## Signed frames (client → server)

```
{"seq": n, "mac": MAC(sessionKey, "frame", String(n), body), "body": "<JSON string>"}
```

`seq` starts at 1 and strictly increases per connection (gaps are fine).
`body` is the ordinary `{"id","method","params"}` command **as a string**; the
MAC covers that exact string, so there is no JSON canonicalisation to get
wrong. Server → client frames are unsigned in v1: a spoofed comment cannot
reach the stream because `commentHighlight` targets are looked up by id in the
desktop's own store.

## Methods

The Remote allowlist: `remote.describe`, `remote.intent` (both as in protocol
1, including the two comment intents above) and:

`remote.chat.snapshot` → `{ chatSeq, messages: RemoteChatMessage[≤200], highlight }`

### System audio on the phone (plan 069 leak argument)

The phone gets a System audio key only while `systemAudioAvailable` is true.
What crosses the LAN socket is two booleans in `remote.state`
(`systemAudioOn`, `systemAudioAvailable`) and what a paired phone can do is
send `systemAudioOn` / `systemAudioOff` / `systemAudioToggle`. No audio,
level, device id or name, permission detail, or app list ever reaches a
remote socket: the renderer builds the projection from the device status and
the confirmed mix, and `LAN_EVENTS` and the router are unchanged. The worst a
paired device can do is what it could already do with the mic: switch the
computer's sound into, or out of, the recording and the stream. Turning it on
is the privacy-relevant direction, so it runs through the same renderer path
as the Studio switch, and the Studio shows the change.

### Layout names on the phone (plan 174 S2.3a leak argument)

The phone names its scene keys the way the desktop does ("Screen + camera",
"Vertical split") instead of title-casing preset ids ("Side By Side"). What
crosses the LAN socket is one more field in the existing `remote.describe`
answer: `layoutLabels`, a map from the built-in layout preset ids already
listed in `layoutPresets` to their fixed English names from
`lib/layout-labels.ts`. The names are compiled into the app, the same for
every user: no scene a streamer named, no device, path, account, token or
setting. No route, method or event is added, `LAN_EVENTS` and the router are
unchanged, and the backend stores `describe` as an opaque value as before. A
paired phone learns nothing it could not already derive from the ids, and
can do nothing new.

### Banners on the phone (plan 186 leak argument)

The phone lists the streamer's banners by name under Controls → Banners, and
each key shows or hides one. What crosses the LAN socket is one more field
in the existing `remote.describe` answer, `banners: [{id, name, shown}]`,
and what a paired phone can do is send `bannerShow`, `bannerHide` or
`bannerToggle` through the existing `remote.intent`:

- Ids are opaque UUIDs.
- Names are labels the streamer typed for graphics they show viewers.
- No file paths and no image bytes cross the LAN. The phone shows names
  only: the renderer whitelists the three fields when it builds `describe`.
- No route is added to the LAN router and nothing is added to `LAN_EVENTS`.
  The intents ride the existing `remote.intent` and `remote.describe`.

The worst a paired device can do is what the Studio's Show and Hide do:
put one of the streamer's own banners on the picture, or take it off. A
show past the four-at-once cap is refused with the desktop's sentence.

### Sounds on the phone (plan 189 leak argument)

The phone lists the soundboard's sounds by name under Controls → Sounds;
each key presses one, and "Stop all sounds" stops them. What crosses the LAN
socket is one more field in `remote.describe`, `sounds: [{id, name,
playing}]`, and what a paired phone can do is send `soundPlay` or
`soundStop` through the existing `remote.intent`:

- Ids are opaque UUIDs.
- Names are labels the streamer typed for sounds they play to viewers.
- No file paths and no audio bytes cross the LAN.
- No route is added to the LAN router and nothing is added to `LAN_EVENTS`.

The worst a paired device can do is what a pad in Studio does: play one of
the streamer's own sounds into the stream, or stop it. A While held sound
pressed from a remote plays to its end: `describe` carries no mode, so a
remote has no release to send.

The phone's other words now match the desktop too, with no protocol change:
the tabs read Chat and Controls, the header reads ON AIR while a livestream
runs, the on-stream badge reads "On stream", the clear key reads "Take off
stream", and the stop key reads "End livestream".

### Ring light on the Stream Deck and the phone (plan 263 R7 leak argument)

The Stream Deck's Ring light key turns the ring light (the frame of light
Videorc draws along one monitor's edges) on or off. The phone shares the
remote allowlist, so a paired phone can do it too. What crosses the socket is
one boolean in `remote.state`, `ringLight`, and what a paired device can do is
send `ringLightOn`, `ringLightOff` or `ringLightToggle` through the existing
`remote.intent`:

- `ringLight` says only whether the light is on. No screen name or id, no
  brightness, warmth, width or edge, no capture state crosses the socket.
- A refused key acks with one of four fixed sentences (the platform's
  reason, "There's no screen to light.", "Pressed too fast. Press again in a
  moment.", "Open Videorc's window to use the ring light."), never a
  screen's name. While the main window is closed (on macOS it only hides)
  nothing turns the light on: not a key, the shortcut or auto-on.
- No route is added to the LAN router and nothing is added to `LAN_EVENTS`.

The worst a paired device can do is light or darken the streamer's screen
edge, which the streamer sees at once. It runs the app's own toggle, so it is
held to three changes a second (no strobe), it lives only while the main
window is open, and it never changes what Videorc captures: the light stays
out of Videorc's own capture as it does from the app.

### Sidekick Live on the phone (leak argument)

The Stream Deck's Sidekick key turns Sidekick Live on or off. The phone shares the
remote allowlist, so a paired phone can do it too, though the phone page
draws no Sidekick key. What crosses the LAN socket is one boolean in
`remote.state`, `buddyLive`, and what a paired phone can do is send
`buddyLiveOn`, `buddyLiveOff` or `buddyLiveToggle` through the existing
`remote.intent`:

- `buddyLive` says only whether Sidekick Live is on, that is whether Sidekick
  joins the streamer's streams and reads their chat. It carries no content.
- No persona, name, avatar, chat, transcript, account or setting crosses
  the LAN. A refused turn-on acks with the desktop's own sentence, which
  names the missing step (Premium, Cloud AI, or settings still loading) and
  nothing more.
- No route is added to the LAN router and nothing is added to `LAN_EVENTS`.

The worst a paired device can do is what the Sidekick Live switch in the
Stream Manager does. Turning it on is the privacy-relevant direction, so it
runs the same save as that switch and as the agents' `set_buddy`: it needs
Premium and the Cloud AI consent, which only the streamer gives on the
computer, and it never turns listening on. Turning it off has no gate.

## Events (LAN sockets only)

Loopback protocol-1 sockets keep their original two-event filter.

| event                        | payload                                                                                                    |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `remote.state`, `remote.ack` | as protocol 1                                                                                              |
| `remote.chat.message`        | `{ chatSeq, message }` — also how deletions arrive (`isDeleted: true`, same `id`)                          |
| `remote.chat.reset`          | `{ chatSeq, messages }` — session swap or local clear; replace the list                                    |
| `remote.highlight`           | `{ messageId?, phase: "idle"\|"live"\|"failed", expiresAt?, reason? }` — render "on stream" from THIS only |

`chatSeq` increases by one per chat event. A gap means events were dropped
(slow link): call `remote.chat.snapshot` and replace the list. Chat is
projected only while at least one phone is connected.

`RemoteChatMessage` is built by **whitelist**: `id`, `platform`, `authorName`,
`authorBadges`, `authorRoles`, `publishedAt`, `messageText`, `eventType`,
`amountText?`, `isDeleted`, `fragments[{type,text}]`. Author ids, avatar URLs,
target/session ids, provider ids, and every URL are excluded by construction.
Chat text is attacker-controlled — render it as text, never as markup.

## Desktop RPCs (renderer/admin only)

`remote.lan.status | enable | disable`, `remote.lan.pairing.begin {address?}` →
`{ url, address, addresses, expiresAt }`, `remote.lan.pairing.cancel`,
`remote.lan.devices.revoke {id}`, `remote.lan.devices.rename {id,name}`,
`remote.lan.devices.role {id, role: "full"|"producer"}` (plan 267),
`remote.lan.notes.set {enabled}`, `remote.lan.devices.notes {id, allowed}`,
`remote.lan.notes.publish {text, fontScale, prompter?}`.
Pushed: `remote.lan.status` `{ enabled, port?, addresses, devices[{id,name,
createdAt,lastSeenAt?,connected,role,notesAllowed}], bindError?, firewallBlocks?, pairingExpiresAt?, notesEnabled }` (never any
key material and never any note text) and `remote.lan.paired {deviceId, deviceName}` (the renderer
toasts it — a new device on the control surface is never silent).

A **producer** phone (plan 267 P3) runs the show's picture and never the
session or the host's devices. Its `remote.intent` frames are checked on the
socket, before admission and the relay, against `PRODUCER_INTENT_KINDS` in
`remote_lan.rs`: the room intents, `sceneApply` (by `sceneId` or
`layoutPreset`, never with a `screenId`: changing which display is captured
could put a monitor the host never shared on stream, the same reason agents'
`switch_scene` takes `sceneId` only), takeovers, banners, comment
highlights, sounds, `screenHide` (hide only; only the host shows the screen
again) and `clipMark`. A device the runtime no longer knows (revoked, its
socket not closed yet) sends no intent at all. Anything else answers `forbidden-intent` with "A
producer can't do that. Ask the host." The role is read live, frame by
frame; a role change also closes the device's sockets so its page reconnects
and learns the role from `ready` (`role`), and hides the keys it would be
refused. A device paired before roles, or with no role stored, is full
control. Loopback clients (the Stream Deck) are always full control.

Revoking a device closes that device's sockets only. `addresses` are private
IPv4 addresses on physical interfaces; VPN tunnels, bridges and virtual
adapters are excluded so the QR never encodes an address a phone cannot reach.

## Known limits

- Same network only. Guest/office Wi-Fi with client isolation cannot work.
- macOS with the firewall on asks once to allow incoming connections for the
  backend; Windows Defender asks on first bind. Cancel there (or any answer
  without administrator rights) leaves Block rules for `videorc-backend.exe`;
  `firewallBlocks` is true while those rules stop every phone
  (`remote_lan_firewall.rs`). Absent means nothing was found, not that a phone
  gets through.
- No wake lock on an `http://` page — disable auto-lock on the phone while
  streaming. (A native app solves this.)
- IPv4 only; no mDNS discovery; no sending chat from the phone.
- If a phone is asleep, out of range, or far behind on very slow Wi-Fi when
  Phone remote itself is turned off, it may miss the final clear frame and
  cannot reconnect to learn that Notes went off, so it keeps the notes text
  until its page is closed or reloaded.

## Gates

`pnpm smoke:remote-lan` (part of `smoke:local-gates`) drives the real app and
the reference client **over the machine's LAN address**: stable port + master
switch, page CSP and router isolation (main-router paths 404, the loopback port
is not reachable on the LAN address), backend tokens refused, pairing and
single-use ticket, re-auth, a signed intent against confirmed state, chat
snapshot, highlight refusal, the allowlist, no `backend.ready` on any remote
socket, revoke-cuts-one-device, and disable-closes-the-port. It skips with an
explicit reason on a machine with no LAN interface.

Unit coverage: `cargo test -p videorc-backend remote_` (handshake, replay,
limiter, projection leak test, router isolation over a real socket) and
`scripts/lib/remote-lan-client.test.mjs` in `pnpm test:scripts` (pure-JS HMAC
vs `node:crypto`, and the client against an independent node-crypto desktop).

### Scene names on the phone (plans 210 and 231)

`remote.state` includes `savedScenes: { id, name }[]` in library order and
`activeSavedSceneId: string | null`. Only opaque ids and typed display names
cross the socket; scene sources, app identities, paths, window titles and
scene snapshots stay on the desktop. Takeover names are the precedent: typed
names already reach a paired phone. Names may contain personal text the owner
chose, so paired phones can now read those scene labels. A paired device can
apply a scene through `sceneApply { sceneId }` (non-empty, at most 128
characters), with the same app-availability refusals as Studio. The phone and
Stream Deck list these scenes only. A legacy `layoutPreset` chooses the first
scene with that layout in the current orientation, or returns
"No scene uses {Layout}". A `screenId` changes the scene on stream's screen
through the same picker path as Sources; it never leaves that scene.
No new route, method or event is added; `LAN_EVENTS` and the router are unchanged.

## Hide screen (plan 210 S8a)

| Intent             | Fields | Effect             |
| ------------------ | ------ | ------------------ |
| `screenHide`       | none   | Hide screen        |
| `screenShow`       | none   | Show screen        |
| `screenHideToggle` | none   | Toggle Hide screen |

These share the `privacy` debounce bucket and a renderer lane independent
of scene switches. `remote.state.screenHidden` is a boolean, confirmed by
the Studio's privacy state. Only that boolean crosses the LAN: no reason,
timestamp or screen contents. The phone is the streamer's own paired
device. Hiding is the safe direction; showing is a deliberate key press.
No route, credential or LAN event is added.

### Plan 249 room output observations

`remote.state.outputSession` is additive: `owner` (`native` or `cloud-room`),
`freshness` (`fresh` or `stale`), `roomOpen`, `microphoneConfirmed` and nullable
`cameraOff`. The legacy `micMuted` is the last confirmed value when a room loses
its connection; clients must read `microphoneConfirmed: false` as unknown, not
as proof of current silence. Record and stream flags reflect the corresponding
cloud output. Record Stop and Stream Stop end only that output in rooms.

Leak argument: this extension contains fixed enums, booleans and null only. It
adds no identifiers, paths, destinations, tokens, URLs, events or LAN routes.

### Notes on the phone (leak argument)

When the user turns on **Show notes on phone** in Settings → Remote → Phone
remote (`notesEnabled`, **off by default**), Videorc pushes read-only Notes
text and optional desktop teleprompter state (`state`, `placeChars`, `progress`,
`wordsPerMinute`, `count`) to authorized paired phones on the same LAN over
their existing authenticated WebSocket:

- **Route added to the LAN router:** `GET /notes.js` — pure static ES module
  containing read-only Notes formatting/teleprompter helpers, served under the
  same strict `default-src 'self'` CSP as `/app.js` and `/stage.js`, carrying
  zero secrets or user state.
- **No change to `LAN_EVENTS` or `remote_allowed_method`:** `remote.notes` is
  delivered on a dedicated per-LAN-socket watch channel (`RemoteLanShared.notes_tx`),
  never emitted on the backend's global event bus. Loopback Stream Deck sockets,
  MCP agents, logs, telemetry, support bundles, and cloud rooms never receive
  note text. `LanNotesSnapshot`'s `Debug` implementation omits the note body.
- **Role and device gating:** Off by default (`notesEnabled: false`). Once on,
  a `Full` phone gets read-only Notes unless hidden for that phone; a
  `Producer` phone (or unknown role) is denied by default and receives Notes
  only if the host explicitly allows that phone (`remote.lan.devices.notes`).
  Demoting a phone to Producer clears any prior `Some(true)` grant while
  preserving an explicit `Some(false)` ("Hide notes").
- **Transport confidentiality (plain HTTP/WS):** Because the phone remote runs
  over plain HTTP and WebSocket on the local LAN (see **Why not TLS** above),
  Notes text travels over your Wi-Fi without encryption. A passive listener on
  the same Wi-Fi could read Notes while sharing is on, and an active on-path
  attacker could tamper with the served web page. Notes is therefore off by
  default and carries a plain trusted-Wi-Fi warning right at the switch in
  Settings → Remote → Phone remote.
- **Strictly read-only and immediate clear:** The phone has no RPC or intent
  that edits Notes (`remote_allowed_method` is unchanged). Turning Notes off,
  disabling Phone remote, hiding Notes on a phone, demoting a phone to
  Producer, or revoking a phone immediately wipes/notifies phones before
  persisting, flushes `{ allowed: false, cleared: true }` before closing the
  socket, and on reconnect `ready.notesAllowed: false` clears any phone that
  was offline when Notes went off. If a phone is asleep, out of range, or far
  behind on very slow Wi-Fi when Phone remote itself is turned off, it may miss
  the final clear frame and cannot reconnect to learn Notes went off, so it
  keeps the text until its page is closed or reloaded. The phone wipes its DOM
  and in-memory state immediately (never storing note text in `localStorage`)
  and renders text strictly via `textContent`, never HTML.

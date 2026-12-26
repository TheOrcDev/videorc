# Plan 267: Guest co-streaming and a backstage Producer

> **Executor instructions**: read `AGENTS.md`, the `videorc-design` skill,
> plan 224 (guests from a link), `docs/remote-control.md` and this whole plan
> first. Work the desktop slices in order (P1 first). The cloud slices (W1 to
> W6) are in `videorc-web` and `videorc-cloud`: they are planned here and
> **not built from this repo**. Batch the desktop slices into two draft PRs
> (one for the Producer, one for guest channels) per the `AGENTS.md`
> batching rules: drafts until the batch is done, push per finished batch,
> no back-to-back merges.

## Status

- **Asked by** the owner on 2026-12-20 (Q374, one of three picked feature
  ideas): "plan out properly these features, execute and open prs". The
  idea: Talk Show guests simulcast the show to their own channels (growth:
  each guest's audience sees it), plus an off-camera Producer who changes
  layouts, banners and highlights during the show.
- **State (2026-12-26):** P1 to P3 and G1 to G2 are on main; G1 and G2 stay
  hidden until the web says a show supports guest channels. The owner gave
  the go for W1 to W3 on 2026-12-25, built from "The exact cloud plan" below:
  - **Web half:** merged and live since 2026-12-25 with the switch
    `features.guestChannels` off, so nobody sees it yet.
  - **Runner half:** a reviewed draft in `videorc-cloud`, with two fixes it
    needs: FFmpeg gave no picture on Linux, and the key proxy could hang up on
    its own FFmpeg and lose the end of a stream. The long local tests pass
    with all three together on FFmpeg 6.1.
  - **Before the switch goes on,** back to the owner: the privacy text, the
    cost, and one test show with a real platform.
  - W4 to W6 come after, with their own go.
- **Base:** `origin/main` `578f12c3a` (2026-12-20).
- **Route:** Orchestrator, then Implementation with UI/Product Design, fit 8,
  Claude Hub Opus. A Neon thread reviews each PR (cross-model rule).
- **Builds on:** plan 224 (rooms, guests, the stage, `cloud.show.goLive`),
  plan 234 (managed shows on LiveKit), plan 184 X2 (the producer seat, never
  started), the Phone remote (`remote_lan*.rs`, `remote_web/`) and the remote
  intents (`remote_control.rs`, `docs/remote-control.md`).
- **In flight elsewhere:** a bug-fix thread is fixing Talk Show Record and
  Go Live in the GPUI app (today the GPUI Go Live sends `session.start`,
  which the backend refuses while a room is open, `main.rs` "cloud-talk-show-open";
  only Electron and the smokes send `cloud.show.goLive`). This plan does not
  touch that path. Guest channels (G1, W2) assume that fix has landed.

## The user problem

1. **Growth.** A talk show is seen only by the host's audience. Guests
   usually have their own channel and would bring their viewers, but today
   the only way is for the guest to hand the host their stream key, which
   the host then adds as a custom RTMP destination. Nobody should share a
   stream key, and the guest can't see or stop their own leg.
2. **One person can't run a show alone.** During a talk show the host is on
   camera, talking. Changing the layout, bringing a guest on, putting a
   banner up or a comment on screen means looking away and clicking. Real
   shows have a producer: a second person, off camera, doing exactly that.
   Today nothing but the host's own computer can change the talk-show stage.

## What exists today (reused)

| Piece | Where | Reused for |
| --- | --- | --- |
| The stage (`stage.set`: layout, on stage, spotlight, screens) | `cloud_talk.rs` `CloudStage`, `set_stage`; GPUI `talk_show_host.rs` `set_stage`; `show_stage/mod.rs` `stage_with`, `stage_for_layout` | Producer layout and people controls (P1) |
| Remote intents with a hard allowlist, debounce buckets, acks against confirmed state | `remote_control.rs` `RemoteIntent`; app-core `studio/remote.rs` `execute_remote_intent` | Producer actions ride the same path (P1) |
| Banners, comment highlights, takeovers (Be right back) from the phone; they already reach a talk show | `remote_actions.rs` (takeover to the room, highlight while a room is open; banners via `room_graphics.rs` on managed shows) | Producer banners and highlights: already work, no new code |
| The Phone remote: pairing, signed frames, per-device revoke, a web page with Chat (tap to highlight) and Controls | `remote_lan.rs`, `remote_lan_server.rs`, `remote_web/` | The Producer's panel on the same network (P2, P3) |
| Runner legs: `destinations.set` upserts by id (up to 16), `replace` ends unnamed legs, `legs.end` ends all | `videorc-cloud` `crates/protocol/src/control.rs`; desktop `cloud_show.rs` `HandoverDestination`, `RunnerLeg` | Guest legs (W2) |
| Managed shows: one streaming egress per orientation, `PUT …/destinations` | `docs/cloud/managed-media-wire.md` §6.5 | Guest legs on managed shows (W2) |
| Room settings `PATCH …/room` (`RoomPatch { openDoor, title, platforms }`) | `cloud_talk.rs`, web `lib/cloud/talk-route.ts` `parseRoomPatch` | The host's "guests can stream" switch (G2, W1) |
| The guest page | `videorc-web` `app/guest/[slug]`, `components/guest/*` | "Also stream to my channel" (W1) |

**New:** room stage intents on the remote surface, a `room` block in the
remote state, a Stage group on the phone page, a Producer role per paired
device, guest-owned legs in the cloud status, the guest-channels UI, and
(cloud) guest destinations and producer seats.

## What the user sees

### Producer, on the same network (P1 to P3, desktop only)

- **Settings → Phone remote** pairs a phone or a laptop as today (full
  control). Each paired device's row gains one button, **Make producer** /
  **Give full control**, whose tooltip says what a producer can do
  ("Layouts, guests, banners, comments and takeovers. It can't record, go
  live, end the show or touch your microphone."), and a producer's line
  reads "Producer · Connected". (Built without a pairing-time choice: a
  phone is paired once and made a producer from its row, one control fewer.)
- **The phone page** (`remote_web`) gains a **Stage** group in Controls,
  right under the session keys (the first group for a producer, who has no
  session keys), while a talk-show room is open: the layouts as keys (Solo, Side
  by side, Screen + people, Spotlight; a layout the room can't show is
  disabled with its reason, the same words as the Show stage), then **People**:
  one key per person in the room (the host first), lit while on stage, with
  a tap that brings them on or sends them backstage, and a long-press that
  spotlights them. "Room full" refuses with the Show stage's words. Banners,
  Takeovers and Chat (tap to put a comment on screen) are the existing
  groups. A producer device never shows Record, Go Live, End, Mic or System
  audio keys.
- **The host's Studio** needs no new surface: the Show stage is the
  confirmation (no toast for a layout change, design skill). The Phone
  remote status-bar chip already says a device is connected.

### Producer, from anywhere (W4 to W6, cloud; planned only)

- The Guests page gains a **Producers** section: "Invite a producer"
  (email), up to 2 seats (plan 184 X2), each with Remove. The producer
  opens a link on videorc.com, signs in, and gets the same panel as the
  phone page (it is the same `remote_web` bundle, served by the web) plus
  the program return video. Their actions reach the host's desktop through
  the cloud and run through the same Producer allowlist. The host stays
  the one authority over the stage.

### Guest channels (G1, G2 desktop; W1 to W3 cloud)

- **Host, Guests page → Room:** a switch, **"Guests can stream the show to
  their channels"**, off by default, shown only when the web says the show
  supports it. Under it: "Each guest's stream starts when you go live and
  ends with yours."
- **Guest page (web):** backstage, after the camera check, a collapsed
  **"Also stream to my channel"**: platform (YouTube, Twitch, Kick, X,
  Custom RTMP), server and stream key, **Save**. The key goes to Videorc
  Cloud only; "The host never sees your key." The guest sees "Your channel:
  Live" / "Reconnecting" / "Stopped" and a **Stop streaming to my channel**
  button.
- **Host, Who's here:** each guest row with a channel shows a chip, e.g.
  `Twitch · Live`, and the row's ⋯ gains **"Stop their channel"**
  (confirm: "Stop {name}'s channel? Their viewers stop seeing the show.").
  Guest channels never count as the host's destinations: not in the Go Live
  dialog, not in "Go live on 3 destinations", not in the Stream Manager's
  destination health, not in On air.

## How it works

### P1: stage intents on the remote surface

- `RemoteIntent` gains `roomLayout { layout }`, `roomPersonOn { identity }`,
  `roomPersonOff { identity }` and `roomSpotlight { identity? }` (no
  identity clears it). Validation before relay: layout is one of the four
  wire names (never `two-screens`), identity non-empty, at most 128 bytes,
  no control characters (`CloudStage::validate`'s rule). One `room`
  debounce bucket.
- The app-core executor runs them with the Show stage's own pure edits,
  moved from `apps/videorc/src/screens/studio/show_stage/mod.rs` to
  `crates/videorc-app-core/src/guests/stage_edit.rs` (`stage_with`,
  `stage_for_layout`, a new `stage_with_spotlight`) so both callers share
  one rule. It reads the room from the cloud state
  (`RoomStatus::from_value`), refuses with words when no room is open
  ("No talk show is open."), when the person isn't in the room, or when
  bringing on would pass the stage limit (`bring_on_blocked_reason`), and
  sends `cloud.stage.set` with `stage_set_params` and the host shape from
  Sources, exactly as `TalkShowRoomHost::set_stage` does.
- The remote state gains `room` while a room is open:
  `{ layout, layouts: [{ id, label, enabled, reason? }], people: [{ identity,
  name, host, onStage, spotlight }] }`. **Leak argument**: display names
  are on the program already; identities are LiveKit identities, not
  secrets; no invite link, token, quality, device or request appears.
  `remote.state` is already in `LAN_EVENTS`, so no new event.

### P3: a Producer role per paired device

- `LanDevice` gains `role: "full" | "producer"` (serde default `full`, so
  every paired phone keeps working). A phone pairs with full control;
  `remote.lan.devices.role` changes it, and closes the device's sockets so
  its page learns the role from `ready` (`role`).
- The backend refuses a producer's intent **before relay** with
  `producer_allows(intent)`: allowed are the room intents, `sceneApply`,
  `takeoverShow/Hide`, `bannerShow/Hide/Toggle`, `commentHighlight`,
  `commentHighlightClear`, `soundPlay/Stop`, `screenHide` (hide only, never
  show: the privacy rule agents follow) and `clipMark`. Everything else is
  refused ("A producer can't do that."). `describe` carries the role so the
  page draws only allowed keys. Loopback (Stream Deck) clients stay full.

### Guest channels (G1, G2 desktop; W1 to W3 cloud)

- **Wire (G1):** guest legs travel in the runner state's (and the managed
  state's) **room block**, `room.guestLegs: [{ guestId, platform, state,
  error? }]`, never in `legs`. `CloudRoomStatus.guestLegs` carries them to
  the Guests page. On air, the dashboard, destination health, Go Live and
  the reconnect, resend and replace logic read `legs` only, so they never
  see a guest leg, and an older desktop ignores the field. No address or
  key is ever in it.
- **Room settings (G2):** `RoomSettingsRecord` gains `features.guestChannels`
  (the web says the show can do it) and `guestChannels: bool`; the RPC is
  `cloud.room.guestChannels.set { enabled }`. `RoomPatch`
  gains `guestChannels`, sent in its own PATCH so an old web refusing the
  field never breaks the door switch. The switch is hidden until
  `features.guestChannels` is true.
- **Stop their channel:** `cloud.guest.act` with a new action
  `stop-channel` (the web ends that guest's leg; W3).
- **Cloud (W1 to W3, not built here):**
  - W1 web: the guest page's "Also stream to my channel"; the key is
    encrypted at rest for the show's life only, deleted when the show
    ends, never returned to any client, never in a log. `features.guestChannels`
    and `guestChannels` on the room. A guest without a key never sees the
    section; a host with the switch off hides it.
  - W2 web + runner: when the host goes live (and only then), the web adds
    each saved guest destination as a leg, reported in `room.guestLegs`
    (never in `legs`). Managed shows: one
    more `StreamOutput` on the orientation's egress. Node shows: the
    runner's `destinations.set` must learn **owner-scoped replace**: a host
    `replace: true` ends only host legs, never guest legs (today it would end
    them). `legs.end` still ends every leg (End livestream ends the guests'
    channels too). Guest legs count toward `MAX_DESTINATIONS` (16).
  - W3 web: guest stop and host `stop-channel`; a guest who leaves or is
    removed or banned loses their leg at once.

### Producer from anywhere (W4 to W6, cloud; planned only)

- W4 web: producer seats (invite by email, accept, remove; 2 per show,
  plan 184 X2), a `producer` LiveKit token: hidden, subscribe-only, the
  return track only.
- W5 web: the producer page serves the `remote_web` bundle over a cloud
  relay: the producer's intents go to the web, the host desktop picks them
  up on its existing show channel (the controller lease's connection,
  `cloud_controller.rs`) and runs them through `producer_allows` and the
  same executor as a LAN producer. State goes back the same way. No new
  authority: the host desktop still owns the stage.
- W6 desktop (after W4 and W5): the Producers section on the Guests page
  and the relay client. Its own short plan when W4 lands.

## Platforms

- **macOS and Linux (GPUI):** all desktop slices. Talk shows host on the
  GPUI app (backend room host).
- **Windows:** still Electron for the Studio; Windows does not host talk
  shows (plan 184 D19). The backend pieces (intents, roles, the leg split)
  build on Windows and change nothing there. The phone page is shared.
- **Guest page and producer page:** any browser (web).

## Risks and unknowns

- **Owner-scoped replace in the runner (W2)** is the one change that can
  take a guest off air by mistake. Until it lands, the web must not add
  guest legs to node shows.
- **Cost.** Each guest leg is one more RTMP push from our egress. Bandwidth
  is ours. See decision D5.
- **Platform rules.** Re-streaming someone else's show to your channel is
  allowed on YouTube, Twitch and Kick for your own participation, but each
  platform's simulcast rules differ (Twitch partners). The guest page says
  the guest is responsible for their channel's rules; legal copy is the
  owner's call.
- **Two controllers.** A producer and the host can change the stage at the
  same moment. The backend applies whole-stage frames in order, so the
  last one wins and both see the result on the Show stage or the phone.
  Fine for v1.
- **The talk-show Go Live fix** is in flight; G1's on-air split touches
  `cloud_status`, not the Go Live path.

## Out of scope

- Guest channels with OAuth (title, thumbnail and chat on the guest's
  channel). v1 is server and key only; the guest sets their title on their
  platform.
- A guest's chat merged into the host's Stream Manager.
- Producer audio (talkback to the host) and producer camera.
- Stream Deck keys for the stage (the intents are there; the plugin is a
  follow-up).
- Producers ending the show, going live or recording (D2).
- Vertical guest legs (guest channels are horizontal in v1).

## Owner decisions

**Answered by the owner on 2026-12-25:** guest channels are off by default and
the host turns them on per show (D3); a guest's channel streams only while the
host is live, from Go Live to End livestream (D4); they are part of Max at no
extra charge, at most 3 per show, and the server enforces the cap (D5); the
Producer ships on the Phone remote first and never records, goes live, ends,
or touches the microphone or system audio (D1, D2); the cloud work is planned
first, then built. The list below is the recommendation as it was asked.

- **D1. Producer first ships on the Phone remote (same network)**, ahead
  of the cloud producer seat. *Recommended: yes.* Easy to change: the cloud
  producer reuses the same intents and role.
- **D2. What a producer may do:** layouts, people, spotlight, scenes,
  banners, comment highlights, takeovers, sounds, Hide screen (hide only)
  and clips; never record, go live, end, mic, system audio, Sidekick, ring
  light or windows. *Recommended: this list.*
- **D3. Guest channels are off by default**, a host switch per show.
  *Recommended: off by default.*
- **D4. A guest's channel goes live with the host and ends with End
  livestream.** *Recommended: yes* (no guest can stream the show while the
  host isn't on air).
- **D5. Paid or free:** guest channels and producer seats ride the
  talk-show plan (Max) with no extra charge, up to 3 guest channels per
  show. *Recommended: yes, cap 3.* This is a money decision on cloud
  bandwidth and needs the owner before W2 ships.
- **D6. Names:** "Producer"; host switch "Guests can stream the show to
  their channels"; guest page "Also stream to my channel". *Recommended.*
- **Cloud go (W1 to W3):** given on 2026-12-25. W4 to W6 are not started.

## Slices

Battle order:

1. P1, stage intents on the remote surface (none)
2. P2, the Stage group on the phone page (P1)
3. P3, the Producer role per paired device (P1)
4. G1, guest legs in the cloud status (none)
5. G2, the guest-channels switch and chips on the Guests page (G1)
6. W1 to W3, guest channels in the cloud (G1, G2; owner go)
7. W4 to W6, producer seats from anywhere (P3; owner go)

PR batching: **PR A** = P1, P2, P3 ("Producer on the Phone remote").
**PR B** = G1, G2 ("Guest channels, desktop side"). P1 plus P2 is the
smallest piece a user can feel: a phone that runs the talk-show stage.

### Slice P1: stage intents on the remote surface

**Goal:** a paired remote can set the layout, bring people on or off and
spotlight someone in an open talk show, and sees the room in its state.
**Depends on:** none.
**Touches:** `crates/videorc-backend/src/remote_control.rs` (the four
intents, validation, the `room` bucket, wire-tag tests);
`crates/videorc-app-core/src/guests/stage_edit.rs` (new; moved from
`apps/videorc/src/screens/studio/show_stage/mod.rs`, which now imports
them); `crates/videorc-app-core/src/studio/remote.rs` (dispatch, the `room`
block in `RemoteState`), a new `studio/remote_room.rs` (executor);
`docs/remote-control.md` (intents and the leak argument).
**Steps:**
1. Move `stage_with` and `stage_for_layout` (with `one_screen_stage`,
   `two_screens_stage`, `prune_stage_screens` if they are private there)
   into `guests/stage_edit.rs`; add `stage_with_spotlight`.
2. Add the intents to `RemoteIntent` with validation; tests for wire tags,
   refusal of bad identities and `two-screens`, and the debounce bucket.
3. Execute in app-core: read the room, apply the edit, send
   `cloud.stage.set` with `stage_set_params`; refusals in words.
4. Project `room` into `RemoteState` while a room is open.
**Done when:** `cargo test -p videorc-app-core stage_edit remote` and the
backend remote-control tests pass (backend through `--bin videorc-backend
-j 1`); app-core tests prove a `roomPersonOn` sends a stage with the host
first, a full stage refuses with the Show stage's words, no room refuses,
and the state lists people without any invite or token field;
`cargo fmt --check --all` and clippy on the touched crates are clean.
**Out of scope:** the phone page, roles, Stream Deck keys.

### Slice P2: the Stage group on the phone page

**Goal:** the phone page shows layouts and people while a room is open and
sends P1's intents.
**Depends on:** P1.
**Touches:** `crates/videorc-backend/remote_web/index.html`, `app.js`,
`app.css`; a pure helper module (`remote_web/stage.js`) with a node test in
`scripts/lib/` (runs under `pnpm test:scripts`).
**Steps:**
1. A pure `stageKeys(state.room)` returning the layout and people keys
   (lit, disabled, reason).
2. Render a Stage group first in Controls while `state.room` exists; tap a
   person toggles on and off; long-press spotlights; tap a layout sets it.
3. Show the ack's refusal in the existing snack.
**Done when:** the node test passes for: no room (no group), host first,
lit on-stage people, a disabled layout with its reason; `pnpm
test:scripts` passes for the new file; `pnpm format:check` clean.
**Out of scope:** role-based hiding (P3).

### Slice P3: the Producer role per paired device

**Goal:** a paired device can be a Producer that can't record, go live,
end or touch the mic.
**Depends on:** P1.
**Touches:** `crates/videorc-backend/src/remote_lan.rs` (`LanDevice.role`,
`producer_allows`), `remote_lan_server.rs` (refuse before relay; role in
`ready`), `main.rs` (`remote.lan.devices.role`, the socket check);
`apps/videorc/src/screens/settings/remote.rs` (the row's button and line),
`crates/videorc-app-core/src/settings_page/phone_role.rs` (its words);
`remote_web/app.js`, `stage.js` (hide refused keys).
**Steps:**
1. `role` with a `full` default; persisted devices without it load as full.
2. `producer_allows` table and the refusal before relay; tests for each
   intent kind.
3. The RPC and the Settings row (a kit `Button`, "Make producer" / "Give
   full control", and "Producer · Connected").
4. The page hides keys the role refuses.
**Done when:** backend tests prove an old persisted device loads as full,
a producer's `streamStop`, `recordStart` and `micMute` are refused before
relay and its `roomLayout`, `bannerShow` and `commentHighlight` pass; the
settings view helper test covers the chip and the menu items; fmt and
clippy clean.
**Out of scope:** the cloud producer seat.

### Slice G1: guest legs in the cloud status

**Goal:** a leg owned by a guest is never read as the host's.
**Depends on:** none.
**Touches:** `crates/videorc-backend/src/cloud_talk.rs`
(`RunnerRoomState.guest_legs`, `CloudGuestLeg`, `CloudRoomStatus.guest_legs`);
`crates/videorc-app-core/src/guests/wire.rs` (`GuestLeg`).
**Steps:**
1. `guestLegs` in the runner's room block, serde default.
2. `CloudRoomStatus.guest_legs` from it; `legs` is untouched.
3. Tests: a state with guest legs keeps `legs` empty and the room status
   carries them with no address.
**Done when:** the backend and app-core tests above pass; fmt and clippy
clean.
**Out of scope:** UI.

### Slice G2: the guest-channels switch and chips

**Goal:** the host turns guest channels on and sees each guest's channel.
**Depends on:** G1.
**Touches:** `cloud_talk.rs` (`RoomPatch.guest_channels`,
`RoomSettingsRecord.features`, `GuestAction::StopChannel`);
`crates/videorc-app-core/src/guests/view.rs` (pure copy: switch visibility,
chip label per leg state, the confirm copy);
`apps/videorc/src/screens/guests/mod.rs` (the switch in Room, the chip and
⋯ item in Who's here); `scripts/lib/fake-cloud-web.mjs` (the new PATCH
field, `features`, guest legs on the fake runner state).
**Steps:**
1. Wire fields, all optional and skipped when absent.
2. View helpers with tests (hidden without `features.guestChannels`;
   `Twitch · Live`, `· Reconnecting`, `· Stopped`; the confirm copy).
3. The UI with kit `Switch`, `Badge`, `KebabMenuItem`, `ConfirmDialog`
   recipe.
**Done when:** view tests pass; backend tests prove the PATCH body carries
only `guestChannels` and an old room record parses; fmt and clippy clean.
**Out of scope:** the guest page, egress, the runner (W1 to W3).

### Slices W1 to W6: cloud

W1 to W3 are specified in "The exact cloud plan (W1 to W3)" below, which wins
over "How it works" where they differ. Order: the runner first, then W1, W2,
W3. W4, W5, then W6 on the desktop need their own go.

## Verification

- Per PR: the slice tests, `cargo fmt --check --all`, clippy with
  `-D warnings` on the touched crates (both backend shapes for backend
  changes), backend tests only through `--bin videorc-backend -j 1`, every
  cargo command through the build slot, one at a time. `pnpm
  test:scripts` for the phone page helper.
- After both PRs merge: one build on main and one `pnpm smoke:remote-lan`
  run (it must pass unchanged), plus `pnpm smoke:cloud-talk-show:backend-host`
  for G1's on-air split.

## Untested until the cloud lands

Guest legs and the switch against the real web; a producer from anywhere.

## The exact cloud plan (W1 to W3)

Written on 2026-12-25 from the code: the web at `f6c536f8`, the runner repo at
`bf544f4`, this repo at `48c39bd68`.

### What really exists, against what this plan assumed

| Assumed on 2026-12-20 | What the code says | What follows |
| --- | --- | --- |
| Runner ("node") shows matter most, so owner-scoped replace comes first | No media node runs today: every cloud show is managed. The runner path is built and tested, not live | The runner work still goes first, but it blocks nothing in production |
| A guest leg on a managed show is "one more `StreamOutput`" | Right, and it costs no extra transcode: one egress sends to every address | Guest legs share the horizontal egress |
| The web can hand saved addresses to a show | The web stores **no** stream address. It forwards one and keeps keyed hashes. LiveKit removes a stream only by its full address | Guest addresses need their own encrypted store, and it must outlive the stop call |
| A guest leg only needs to be left out of `legs` in the state | The stored `legs` also drive On air, the live interval, provider completion, `replace`, Stop recording and the egress-death rules | Guest legs get their own stored list (`state_json.guestLegs`), so no reader of `legs` can meet one |
| The web adds guest legs to a runner show at Go Live | The web never hears of a runner show's Go Live: the desktop tells the runner directly | The web hands the runner the guest list; the runner starts it only while the host is live |
| Ending a show ends the legs | Yes, but a host's `replace` restarts a managed egress, which drops every address on it | Guests are added again after every (re)start |
| Every talk show can offer it | Talk shows are also in Premium, with one guest | The offer checks for Max |
| Refusing a bad address is the platform guard's job | The guard checks the shape (so a key never shows in LiveKit's records). It allows any host and port | A guest's address gets a stricter check of its own |

### Data (web, migration `0050`, only adds)

- `cloud_rooms.guest_channels boolean not null default false`: the host's switch.
- `cloud_guest_channels`, primary key (`show_id`, `guest_id`), cascade on the show:
  `platform`, `sealed` (the encrypted address), `wanted`, `blocked` (the host
  stopped it), `created_at`, `updated_at`.
- `sealed` is AES-256-GCM with a fresh nonce, bound to its show and guest, under
  a key of its own (`VIDEORC_CLOUD_GUEST_CHANNEL_KEY`, 32 bytes).
- **Lifetime.** The address goes when the guest stops, leaves, is removed or
  banned, when the host turns the switch off, and when the show ends, whoever
  ends it. Ending a show never waits on that delete: the one-minute reaper
  deletes the rows of any show that is over or past its limit, so a failed
  delete, a crash or an abandoned show leaves nothing behind.
- A stop that LiveKit did not confirm keeps the address with `wanted` false,
  because the removal needs it; the reaper tries again every minute.
- The host's stop is final for that guest in that show. A guest's own Stop is
  not: they can save again.
- A guest who is out of the room for two minutes (a closed tab says nothing)
  loses the channel as if they had left, on both kinds of show.
- When every platform of the host's has failed, guests come off too, and return
  with the host's Reconnect: a guest never streams alone.

### Routes (web)

| Route | Who | What |
| --- | --- | --- |
| `PATCH /api/cloud/shows/:id/room` with `guestChannels` | Host | The switch. Off stops every guest channel |
| Room answers | Host | `guestChannels` and `features.guestChannels` |
| `GET /api/guest/:slug/channel` | The guest, by cookie, while let in | `{ available, channel: { platform, state } or null }`. Never the server or key |
| `PUT /api/guest/:slug/channel` | The same | `{ platform, server, key }`. Checked, encrypted, saved |
| `DELETE /api/guest/:slug/channel` | The same | Stops the channel and deletes the address |
| `POST …/guests/:guestId` with `stop-channel` | Host | The same, for that guest. The guest stays in the room |

- **The offer** (`features.guestChannels`) needs all of: the switch
  `VIDEORC_CLOUD_GUEST_CHANNELS` (off unless explicitly on), the key, a talk
  show, a host on Max, and for a runner show a node that supports it.
- **The cap of 3** is part of the insert, under a lock per show, so four saves
  at once leave three.
- **The address.** YouTube, Twitch, Kick and X must name that platform's own
  ingest hosts. Custom RTMP (own nodes only) must be a public DNS name (no IP address, no
  `localhost` or internal name) on a streaming port, and every address the name
  resolves to must be public, checked on save and again before each start.
  Errors to the guest are fixed sentences, so the page can't be used to probe
  a network.

**No Custom RTMP on managed shows in the first version** (after the review of
2026-12-25). We can check a name, but LiveKit looks it up again itself, so a name
a stranger controls could lead somewhere else by then. The four platforms' names
are their own. On our own nodes Custom RTMP stays: there the runner connects to
exactly the addresses it has just checked. The guest page lists only what the
show takes, and the web refuses the rest.

### Managed shows (web)

1. The host's Go Live runs as today. Then, holding the same per-show lease, one
   function brings the guest legs in line with what is saved: it adds what is
   missing and removes what is stopped (`UpdateStream`).
2. A guest is never part of the host's `StartEgress`, so an address LiveKit
   refuses can't stop the host's Go Live.
3. The same function runs when LiveKit reports the egress active, after a
   save, a stop, a leave, a removal or a ban, and in the reaper.
4. A guest who saves while the host is already live starts at once. Waiting
   for the next Go Live would mean never, in most shows.
5. `room.guestLegs` carries `guestId`, `platform`, `state` and a fixed error.

### Runner shows (runner and node agent)

- A leg has an owner. A host's `destinations.set` upserts, replaces and
  reconnects only host legs; `legs.end` and the show's end stop every leg.
- `PUT /v1/shows/:id/guest-legs`, signed by the web, carries the whole guest
  list. The runner keeps it in memory and runs it only while the host is live
  (from the first host destination to `legs.end`). A second Go Live starts them
  again. `GET` on the same path answers their states for the guest page.
- The agent remembers host and guest lists apart, for a runner that crashed.
- The runner's own proxy opens a guest's connection, after checking the
  address it resolved. An address the proxy can't carry is refused, so FFmpeg
  never connects to one by itself.
- `room.guestLegs` is always present from a new runner, which is how the agent
  knows the runner supports it.

### Old next to new

| Mix | What happens |
| --- | --- |
| Old desktop, new web | Never sees the switch, so guest channels stay off. It ignores `guestLegs` |
| New desktop, old web | No `features`, so the switch stays hidden (today) |
| New web, old node or runner | The node lacks the route: the web does not offer the feature for that show |
| Old web, new runner | No guest list ever arrives. The host's `replace` behaves as before |
| New web rolled back | The old code ignores the new table and column. **Turn the switch off first**: old code can't stop a guest leg by itself, though End livestream still does |

### Order of deployment

1. Runner and agent, before the first media node is rented.
2. The web, switch off. Its production build applies the migration.
3. The owner approves the guest page. Then set the key and turn the switch on
   for a test show, then for everyone.
4. The desktop is already out.

### What it costs

- **Traffic: about 2.8 GB per guest channel per hour** (6,000 kbps of video and
  160 kbps of sound), so about 8.3 GB per show hour at the cap of three.
- **No extra transcode minutes.** LiveKit counts the minutes a composite egress
  runs ([pricing guide](https://kb.livekit.io/articles/3947254704-understanding-livekit-cloud-pricing)),
  and one egress "transcodes once while sending output to multiple
  destinations" ([outputs](https://docs.livekit.io/transport/media/ingress-egress/egress/outputs/)).
  A guest channel joins the egress the host already runs.
- **Whether the traffic is billed is not settled by LiveKit's public pages**
  (read on 2026-12-25). None names RTMP. The
  [price page](https://livekit.com/pricing) defines data transfer as "from our
  network to participants", which leaves a platform out: then a guest channel
  costs nothing more. [Quotas and limits](https://docs.livekit.io/deploy/admin/quotas-and-limits/)
  defines it as all data "transferred out of LiveKit Cloud during a session",
  which would count it. The highest it can be, past the plan's included traffic:

| LiveKit plan | Price past the included traffic | One guest channel, per hour | Three, per show hour | Included traffic covers |
| --- | --- | --- | --- | --- |
| Ship | $0.12 per GB after 250 GB a month | $0.33 | $1.00 | about 90 channel hours, shared with everything else |
| Scale | $0.10 per GB after 3 TB a month | $0.28 | $0.83 | about 1,080 channel hours, shared with everything else |

- New settings: the key and the switch above. No new service.

### Launch checklist (before `VIDEORC_CLOUD_GUEST_CHANNELS` goes on)

- [ ] **Open cost decision for the owner:** may guest channels cost up to $1.00
  per show hour at three channels, past the included traffic (Ship; $0.83 on
  Scale)? That is the worst case. It is $0 if LiveKit does not bill the traffic,
  and LiveKit's support, or the usage page before and after one test show,
  settles which. The web repo's cost file counts it as **not billed today: an
  assumption, not a fact**. Correct it once it is settled.
- [ ] The owner approved the guest page.
- [ ] **The privacy page is updated in the same step.** It says today that
  stream keys are passed on and not stored. That stays true for the host's keys
  and would be false for a guest's, which is stored encrypted until their
  channel or the show ends. The words are the owner's.
- [ ] The web is deployed with the switch off, and migration `0050` ran.
- [ ] `VIDEORC_CLOUD_GUEST_CHANNEL_KEY` is set (32 random bytes). Changing it
  later makes saved addresses unreadable, so change it only while no show runs.
- [ ] One test show against a test channel: start, stop, End livestream, and
  the row is gone afterwards.
- [ ] Rolling back the web: turn the switch off first and wait a minute.

### What W4 to W6 need from this

- The stop path and the lease-held "bring in line" function are reusable; a
  producer must not get `stop-channel` by default (it is not on D2's list).
- The runner's list of who may see the return is keyed by identity; a
  `producer:` identity joins it there.
- Guest legs already travel in the room block, so a producer page fed by that
  block would see platforms and states, never an address.

### Not tested by this work

No real platform, account, guest room or deploy. Legs are proven against local
receivers (runner) and a stand-in for LiveKit's API (web).

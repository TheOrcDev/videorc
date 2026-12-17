# Plan 266: Control everything in Videorc through MCP

> **Executor instructions**: work the slices in [Slices](#slices) in order,
> M0a first (every later slice depends on it). The owner and coordinator
> chose **one draft PR for all slices** (#3155, branch
> `feat/mcp-full-control`): one commit or a few per slice, each naming its
> slice, pushed when the slice is done, and the PR body keeps a checklist
> with each slice's done-when check and its status. Slices run one after
> another, never as paired lanes (they all edit `agent-tools.json`,
> `docs/agents-mcp.md`, `smoke-agent-mcp-app.mjs` and the tool-count tests).
> Read [STOP conditions](#stop-conditions) before each slice. Q1 to Q4 and
> the review's calls are decided (see [Owner questions](#owner-questions)).

## Status

- **Asked by** the owner on 2026-12-16: "please check if we can control
  everything via mcp, do investigation and write what we can't control and
  make a proper plan to add all those things to be controllable by mcp".
- **State:** in progress on `feat/mcp-full-control` (one draft PR, slices
  M0 to M12 in order). Owner on 2026-12-16: "ok execute everything and make
  a pr". Q1 to Q4 decided (below).
- **Base:** `origin/main` `043609b1d` (2026-12-16), after #3142 (Microphone
  sync in `set_audio` and `get_status`).
- **Number:** 265 was asked for, but open PR #3137 already uses
  `plans/265-menu-bar-record.md`, so this plan is 266.
- **Route:** Research, then Slicing, Claude Hub Opus. A Neon thread reviews
  this plan. Each slice says its own route.
- **Scope:** the GPUI app (`apps/videorc`, `crates/videorc-app-core`) with
  `crates/videorc-backend`, on macOS and Linux. Windows still ships
  Electron (`apps/desktop`); new Studio tools are GPUI only and are hidden
  from agents while the Electron Studio is the one attached (D5). Electron
  features are out of scope except where noted.
- **Builds on** plan 209 (Videorc MCP: agents and Sidekick run the studio).
  Its decisions D1 to D22 still hold unless a decision here says otherwise.

## The answer in one paragraph

Agents can run the show today, but they cannot set it up. Of **174**
user-facing capabilities in the GPUI app, **22** should never be in an
agent's hands (sign-ins, stream keys, billing, updates, permissions,
consents, Agents' own settings). Of the **152** that may be, agents fully
control **54 (36%)** and partly control **10 more (42% counting those)**.
**88** have no MCP tool. What is covered is the live run: record, stop, go
live, scenes, audio, banners, takeovers, sounds, chat, highlights, captions
on/off, Sidekick on/off and a curated set of settings. What is missing is
nearly everything you do before and after the show: making and editing
scenes, camera options (look, background effect, mirror, zoom), managing
banners, takeovers, sounds and backgrounds, Library tools beyond rename,
export, delete and Clean cut start, Upcoming streams, chat commands,
Discord, the watchdog, Sidekick's behaviour, Notes, the Ring light, and the
whole Cloud talk show (0 of 12 fully covered).

## What exists (facts, `origin/main` `043609b1d`)

### The MCP surface

- **44 tools** in `protocol-fixtures/agent-tools.json`, loaded by
  `crates/videorc-backend/src/agent_tools.rs` (Rust) and
  `apps/desktop/src/shared/agent-tools.ts` (Electron).
  - 11 read only: `get_status`, `get_picture`, `list_scenes`,
    `list_sources`, `list_assets`, `read_chat`, `list_destinations`,
    `list_recordings`, `get_recording`, `get_settings`, `get_scene_layout`.
  - 33 act: `start_recording`, `stop`, `save_clip`, `add_marker`,
    `switch_scene`, `set_audio`, `set_banner`, `set_takeover`, `play_sound`,
    `stop_sounds`, `set_highlight`, `send_chat_message`,
    `remove_chat_message`, `buddy_say`, `set_buddy`, `update_stream_info`,
    `set_destinations`, `schedule_stream`, `update_settings`,
    `rename_recording`, `delete_recording`, `export_recording`,
    `start_clean_cut`, `open_window`, `notify`, `go_live`, `set_sources`,
    `set_captions`, `set_background`, `edit_banner`, `move_on_scene`,
    `set_scene_item`, `hide_screen`.
  - 19 run in the backend (`agent_call::backend_executor`), 25 in the
    Studio (`agent.intent` to the GPUI Studio,
    `crates/videorc-app-core/src/studio/agent_tools.rs`, which has an
    executor for all 25).
- **Prompts:** two (`go_live_checklist`, `stream_recap`) in
  `protocol-fixtures/agent-prompts.json`.
- **No MCP resources, no subscriptions, no `listChanged`.** Agents poll
  `get_status` and long-poll `read_chat` (`waitSeconds` up to 25).
- **Transport:** `videorc-mcp` (stdio bridge,
  `crates/videorc-backend/src/bin/videorc_mcp.rs`) to a loopback listener
  (`agent_mcp.rs`, `127.0.0.1:7440-7449`, `/mcp` only, stateless rmcp).

### The permission model today

- **All or nothing per agent.** Agents is one switch (Settings, Remote,
  Agents). Each agent has its own token (hashed in the secret store,
  `agent_registry.rs`) and every connected agent can call all 44 tools.
  There are no scopes, tool sets or per-tool permissions.
- **No prompts (plan 209 D2, owner answer).** Every tool runs when called.
  What stands in for consent:
  - Tool arguments the agent must pass on purpose: `go_live`'s
    `allowPartial`, `withoutCaptions`, `allowNonPublic`, `allowNoSignal`.
  - YouTube removals wait for the streamer's click (YouTube's API policy).
  - Deletes go to the Trash.
  - Notices for six actions (D11): `go_live`, `stop`, `send_chat_message`,
    `remove_chat_message`, `delete_recording`, `notify`, plus
    `hide_screen`.
  - One Stop disconnects every agent (D12); Remove revokes one.
  - Honest MCP hints (`destructiveHint` on `stop`, `delete_recording`,
    `remove_chat_message`), so the agent app may ask.
  - Rate limits per family (`agent_mcp::rate_rules`).
- **Sidekick** is a built-in caller limited to tools marked `buddy` (D15)
  and asks out loud before the big four (D14).
- **The Agent role reaches no websocket method** (`backend_authority.rs`
  refuses it first). `/mcp` is the only door.

### The product surface

- **Backend RPC:** 492 websocket methods (489 in `main.rs`
  `handle_text_message_with_role`, from line 11417, plus 3
  connection-scoped). About 45 are test, debug or smoke only.
- **GPUI-owned state.** Much of what a streamer sets is not behind a
  backend method of its own: the GPUI app writes it to `ui.settings.set`
  under keys whose meaning it owns (`videorc.scenes.v2`,
  `videorc.captureConfig`, `videorc.settings` with `cameraLooks`,
  `cameraBackgrounds`, `globalShortcuts`, and more). Some is stored only by
  the GPUI app (`ui-local.json`: Ring light; `notes-window.json`: Notes
  text). A tool for these must run in the Studio (D4).
- **Methods the product has but no screen calls:** `scene.source.device.switch`,
  `preview.surface.present`, `recording.stop`. Not planned as tools.

## Coverage, with numbers

Rules: **open** means an agent may do it without asking (plan 209 D2);
**ask** means only after the streamer says yes in Videorc (D2 of this
plan); **read** means a read-only view, never a change; **never** means no
tool, ever. A capability counts once even when one tool covers several, and
"partial" means some of the capability is reachable.

| Area | Eligible | Full | Partial | None | Never |
| --- | --- | --- | --- | --- | --- |
| Session and recording | 11 | 6 | 1 | 4 | 0 |
| Scenes and layout | 18 | 4 | 2 | 12 | 0 |
| Sources and camera | 9 | 2 | 0 | 7 | 0 |
| Audio | 9 | 5 | 0 | 4 | 0 |
| Banners, takeovers, backgrounds, sounds | 15 | 7 | 0 | 8 | 0 |
| Captions | 5 | 2 | 0 | 3 | 0 |
| Chat and highlights | 9 | 4 | 1 | 4 | 2 |
| Sidekick and avatar | 8 | 3 | 0 | 5 | 3 |
| Go Live and destinations | 19 | 5 | 1 | 13 | 4 |
| Output and recording settings | 9 | 5 | 1 | 3 | 0 |
| Library | 13 | 6 | 1 | 6 | 0 |
| Cloud talk show | 12 | 0 | 2 | 10 | 0 |
| Privacy | 2 | 1 | 0 | 1 | 1 |
| App and windows | 9 | 4 | 0 | 5 | 1 |
| Account, updates, permissions | 4 | 0 | 1 | 3 | 11 |
| **All** | **152** | **54** | **10** | **88** | **22** |

The full matrix, one row per capability, is in
[Coverage matrix](#coverage-matrix) at the end.

## The gap list

The 88 capabilities with no tool, grouped. Each line names the slice that
closes it.

1. **Scenes** (M2): create, rename, duplicate, delete, reorder, save the
   current arrangement as a scene, scene options (Follow the app, save
   audio with scene), orientation, layout presets, crop and stacking order,
   fill or fit, the scene transition, the vertical stream's layout.
2. **Camera** (M5): mirror, zoom, pan and framing, look (brightness,
   contrast, saturation), background effect (blur, picture, green screen)
   and its tuning, low light, the SRT Camera, the Ring light.
3. **Assets** (M3): banner import from HTML, delete, order and timing;
   takeover import, rename, order, delete; background import, rename and
   style; sound import, rename, mode, volume, order, delete; the chat box
   on stream; marker rename and delete.
4. **Library** (M4): Clean cut cancel and save, duplicate, import a file,
   check and repair, reduce noise, a take's chat history.
5. **Go Live extras and output** (M6): made for kids, Twitch language and X
   announce, the thumbnail, the X title while live, quality per
   destination, the vertical stream switch, Save a local recording,
   encoder, Open Stream Manager on live, captions outputs and style, the
   performance check.
6. **Before and around the show** (M7): Upcoming (list, edit, duplicate,
   cancel, use for Go Live), chat commands, 7TV and Twitch GIFs, Discord
   announcements and test post, watchdog settings, the stream report email.
7. **Sidekick, viewers, notes** (M8): Sidekick's chat behaviour and
   persona, switching avatars, reactions, its questions, promises and
   flags, viewer memory (read-only), live caption text, Notes, the
   notification list, the password-manager hide list (read-only).
8. **Health and small live controls** (M1): audio levels, capture retry,
   watchdog alerts, noise reduction, echo guard, keep the microphone
   ready, sounds volume, opening any page, the plan and what Premium
   unlocks, app version and update waiting, permission state, the agent's
   own Activity.
9. **Cloud talk show** (M9, M10): the room, the invite link, the door,
   guests (let in, decline, mute, rename, remove, ban), the stage
   (layouts, spotlight), host media in the room, presentation opt-ins, the
   cloud show's go live and end, cloud recordings, ISO files, cloud clips.

### Top 10 gaps

Ranked by how often a streamer would ask an agent for them, and how much
of a setup they block.

1. Make, rename, duplicate and delete scenes, and save the current
   arrangement as a scene (M2).
2. The camera background effect: blur, picture, green screen (M5).
3. The camera's look, mirror, zoom and framing (M5).
4. Layout presets and orientation (horizontal or vertical) (M2).
5. Import, rename and delete takeovers, sounds and backgrounds (M3).
6. The Cloud talk show: room, guests and stage (M9, M10).
7. Upcoming streams: list, edit, cancel, use for Go Live (M7).
8. Library tools: Clean cut save, reduce noise, repair, import (M4).
9. Chat commands (M7).
10. Sidekick's behaviour and persona, and Notes (M8).

## Safety model

### What agents never get

Each of these is a "never" row in the matrix. No tool, no argument, no
setting that unlocks them. A slice that would need one stops (STOP).

| Never | Why |
| --- | --- |
| Sign in or out of Videorc; connect or disconnect a platform (OAuth); choose the YouTube channel | Needs the browser and the streamer; an account is not an agent's to pick |
| Stream keys, server URLs, the Discord webhook URL, the SRT passphrase | Secrets (plan 209 D9); reading or writing them is the same leak |
| Billing, Premium purchase, account deletion | Money and accounts |
| Install updates | Restarts the app, can cut a stream |
| Grant OS permissions | The OS asks the person, not the app |
| Cloud AI consent, usage stats opt-in | Consent is the streamer's own act |
| Remote control, Stream Deck token, Phone remote pairing, Agents settings | An agent never grants itself or another client power |
| Show the screen again | Plan 210: only the streamer can show it |
| Forget a viewer or everyone; delete an avatar; create an avatar | Irreversible, personal data, or spends AI credits |
| Wake word and Sidekick's voice confirm | Sidekick's own safety switch |
| Import from OBS | Reads stream keys |
| Export a support bundle | Logs leave the computer with it |
| Turn on Cloud ISO, cloud clips or the cloud archive while the streamer's consent for it is off (R2) | Consent is the streamer's own act |
| Read a pairing code: Phone remote pairing, the Stream Deck token, an agent's connect line (R3) | A secret on screen; `get_picture` would read it back |
| Export or import viewer memory (R9) | Personal data leaving or arriving |
| Global shortcuts | OS registration; little to gain, easy to break |

**Read-only views** (rule "read"): the plan and what Premium unlocks, app
version and whether an update waits, permission state, the agent's own
Activity rows, viewer memory (names and the streamer's notes, never
messages beyond chat), the password-manager hide list.

### Ask first (D2)

A new catalog field, `confirm: "ask"`, marks tools that change what the
public sees, cost something, or can't be undone. The backend admits the
call, then the Studio shows a card naming the agent and the action
("Claude Desktop wants to delete the banner Sponsor. Allow / Deny"). The
call waits for the click, up to 45 s (R6).
Deny or no answer is a refusal with `code: "denied"` or `"no-answer"`.
Stop agents clears every open card.

New tools that **always** ask: `delete_scene`, `delete_asset` (banner,
takeover, sound, background), HTML banner import, the camera background
effect going from an effect to Off, SRT Camera changes, the X title while
live, cancel an upcoming stream, the Discord test post, sending the stream
report, a chat command delete, marker delete and Notes overwrite (R4),
opening and closing the Cloud room, a new invite link, every guest action
and the room door (R1), cloud recording (R1), the cloud show's go live.

New tools that ask **under the switch** (R3): the stream report email
address, saving a chat command's reply, editing or duplicating a scheduled
stream, Discord pings and links, the Cloud room screen share and camera
on.

**Timing (R6).** The card waits at most 45 s (`CONFIRM_TIMEOUT`), then the
tool runs with its own deadline. The bridge's wait for a tool that can ask
covers both (45 s plus the longest run, `go_live`'s 60 s, plus a margin).
A card answered after its deadline never runs its action.

Existing tools that the matrix marks "ask" (`go_live`, `schedule_stream`,
`delete_recording`) run without asking today by the owner's D2. This plan
does **not** change them unless the owner says so (Q1). What it adds is a
per-agent switch, **Ask before public or hard-to-undo actions**, which
turns those three, plus `send_chat_message`, `remove_chat_message` and
`stop` while live, into "ask" for that agent. Its default is Q1.

### Tool sets (D3)

Each agent gets tool sets, chosen in Connect and changeable on the agent's
row. `tools/list` returns only the agent's sets, and a call outside them
is refused with `code: "not-allowed"` and the sentence "Claude Desktop
can't change scenes. Turn on Scenes for it in Settings, Remote, Agents."

| Set | Tools |
| --- | --- |
| Look | every read tool |
| Run the show | scenes switch, audio, banners and takeovers on/off, sounds, highlight, captions on/off, background on/off, hide screen, clip, marker, notify, open window |
| Arrange | layout, move, scene items |
| Chat and Sidekick | chat post and removal, Sidekick tools |
| Go live | `go_live`, `stop`, stream info, destinations, scheduling, Upcoming |
| Library | Library tools |
| Setup | scenes, camera, assets, settings, chat commands, Discord, watchdog, report |
| Cloud room | the room, guests, stage, cloud recording |

Agents connected before this plan keep **exactly today's 44 tools** (R5):
their record carries the sets that hold them (Look, Run the show, Arrange,
Chat and Sidekick, Go live, Library, Setup) **and** a plan-209 grant that
admits only the tools the catalog marks `since: 209`. A plan 266 tool in
one of those sets stays out until the streamer changes that agent's sets
in Settings, which drops the plan-209 grant. New agents get the sets of
Q2. `stop` is in Run the show (an agent that may start a recording may
stop it); `start_recording` too. The sets also keep the tool list short
(D6).

### Notices

D11 stays: a notice for what the world sees or what can't be undone. Add a
notice to every "ask" tool that went through (the card already told the
streamer, so the notice is the receipt), and to `set_room`'s open and
close and `handle_guest`'s remove and ban.

## Decisions

### For the owner

These are [Owner questions](#owner-questions) Q1 to Q4, with the
recommended answer in bold.

### Recommended (the executor builds these unless the owner changes them)

**Numbering.** This plan's decisions below are **P266-D1 to P266-D11**. A
bare "D2" elsewhere in this plan (as in Q1's "keep D2") means plan 209's
D2 (agents act without prompts); this plan's own are named P266-Dn where
it matters. In the headings below, "D1" to "D11" are P266-D1 to P266-D11.

- **D1 Same door, same rules.** Every new tool goes through the existing
  path: catalog entry, schema check, rate family, Activity row, allowlisted
  result, Videorc's own sentence on refusal. No new listener, role or
  transport. The remote and LAN allowlists stay byte-identical (plan 209
  D19).
- **D2 Ask first is a catalog field.** `confirm: "ask"` on the tool, and a
  per-agent switch that adds the public and destructive tools to it. The
  card is a Studio card (GPUI), the answer comes back on the intent's ack.
  Backend tools that ask route through the Studio for the card only; with
  no Studio open they are refused ("Open Videorc to confirm."), never run.
- **D3 Tool sets are the permission model.** Stored per agent in the
  registry (`agent_registry.rs`, a list of set names next to the token
  hash). Checked by the backend on `tools/list` and on every call. Sidekick
  keeps its own `buddy` subset (plan 209 D15) and is unaffected.
- **D4 Where a tool runs.** The rule is who owns the meaning of the state:
  - The backend owns it behind its own method (banners, takeovers, sounds,
    sessions, chat commands, Discord, scheduled streams, watchdog, cloud
    room, SRT, low light, Sidekick settings): `runsIn: backend`, calling
    the same Rust function the RPC calls, as `backend_executor` does today.
  - The GPUI app owns it (`ui.settings` keys such as `videorc.scenes.v2`,
    `videorc.captureConfig`, `cameraLooks`, `cameraBackgrounds`, and its
    own files such as Notes and the Ring light): `runsIn: studio`, through
    the same function the GPUI control calls. The backend never writes
    those `ui.settings` keys for an agent; it would race the app's own
    writes and skip its locks.
- **D5 GPUI-only tools.** A new catalog field, `apps: ["gpui"]` (default
  `["gpui", "electron"]` for today's 44). The Studio's
  `agent.intent.listen` names its app kind; while an Electron Studio is
  attached, `tools/list` leaves out GPUI-only tools and a call to one is
  refused with `code: "not-in-this-app"`. With no Studio attached, the
  list is the full catalog filtered by tool sets (the bridge's compiled-in
  list is the same). The Electron parity test (`tools.test.ts`, "exactly
  one renderer executor per runsIn: studio tool") reads `apps` and skips
  GPUI-only tools. Windows moves to GPUI later (plan 262); then the field
  goes away.
- **D6 Granularity: one tool per thing a streamer names, not per method.**
  Plan 209's D10 still holds: methods are not tools. New tools take an
  `action` or a set of optional fields ("pass only what should change"),
  as `set_audio` does. Today's 44 grow to about 86, not 300. Where an
  existing tool is the natural home, extend it (`set_audio`, `open_window`,
  `update_settings`, `update_stream_info`, `set_destinations`,
  `get_status`) instead of adding a tool.
- **D7 Naming.** `get_`/`list_`/`read_` read, `set_` sets state (and is
  idempotent), verbs for one-off actions (`create_scene`, `import_asset`).
  Ids come from a `list_`/`get_` tool; names are accepted only where
  `get_scene_layout` already resolves them.
- **D8 Errors.** Refusals stay tool results with `isError: true` and
  Videorc's own sentence. Add a stable `code` in `structuredContent` so an
  agent can branch without reading English: `not-allowed`, `denied`,
  `no-answer`, `needs-premium`, `needs-streamer` (a sign-in, a key, a
  folder), `busy` (a session runs), `not-found`, `not-in-this-app`,
  `studio-closed`, `rate-limited`, `invalid`. The sentence stays the
  user-facing truth; `code` is additive and documented.
- **D9 Status changes without polling.** Two steps:
  1. `get_status` takes `since` (a status version it returned) and
     `waitSeconds` (up to 25), like `read_chat`, and answers when something
     changes. Works on every client today (M1).
  2. MCP resources (`videorc://status`, `videorc://chat`,
     `videorc://captions`) with `resources/subscribe` and
     `notifications/resources/updated`, once a spike proves the bridge can
     hold the session open over the stateless listener (M11). If it can't,
     stop at step 1.
- **D10 Viewer text is still data** (plan 209 D18). Every new read that
  carries viewer-written text (caption text, guest names, viewer memory,
  `read_recording_chat`, `sidekick_inbox`'s viewer questions, `get_viewer`)
  uses `viewer`-named fields and the same instructions.
- **D11 Paths.** Tools that import a file (`import_asset`,
  `import_recording`) take a full path on this computer, like
  `edit_banner`. They are not in Sidekick's subset (plan 209 D15's reason)
  and never return Videorc's own app-data paths.

## Tool shapes

New tools and extensions, by slice. Shapes are the contract; executors
keep each control's own locks and sentences.

| Slice | Tool | Inputs (all optional unless noted) | Runs in | Set | Rule |
| --- | --- | --- | --- | --- | --- |
| M1 | `get_status` + | `since`, `waitSeconds`; adds `plan`, `app` (version, update waiting), `permissions`, `health`, `alerts`, `levels` | backend + Studio | look | read |
| M1 | `set_audio` + | `microphone.noiseReduction`, `microphone.echoGuard`, `microphone.keepReady`, `sounds.gainDb`, `sounds.hearWhileIdle` | Studio | run-the-show | open |
| M1 | `open_window` + | `window` adds every page, `captions-reader`, `health` | Studio | run-the-show | open; never a page with a pairing code (R3) |
| M1 | `handle_alert` | `alertId` (req), `action`: acknowledge, snooze; `minutes` | backend | run-the-show | open |
| M1 | `retry_capture` | none | backend | run-the-show | open |
| M1 | `get_activity` | `limit`, `cursor` (this agent's rows only) | backend | look | read |
| M2 | `create_scene` | `name` (req), `from`: current, preset, scene id; `preset`, `orientation` | Studio | setup | open |
| M2 | `edit_scene` | `sceneId` (req), `name`, `position`, `followApp`, `saveAudio` | Studio | setup | open |
| M2 | `delete_scene` | `sceneId` (req) | Studio | setup | ask |
| M2 | `set_layout` | `preset`, `orientation`, `screenFraming`, `animateChanges`, `vertical` (layout, framing) | Studio | arrange | open |
| M2 | `move_on_scene` + | `crop`, `order` (front, back, forward, backward) | Studio | arrange | open |
| M3 | `import_asset` | `kind` (req): banner, takeover, sound, background; `path` (req); `name`; `html` (banner from a folder: ask) | backend | setup | open / ask |
| M3 | `edit_asset` | `kind`, `id` (req); `name`, `position`, `banner.hideAfter`, `banner.repeat`, `sound.mode`, `sound.volume`, `background.style` | backend + Studio | setup | open |
| M3 | `delete_asset` | `kind`, `id` (req) | backend | setup | ask |
| M3 | `edit_marker` | `recordingId`, `markerId` (req); `title` or `delete: true` | backend | library | open; delete asks (R4) |
| M3 | `set_scene_item` + | `item: chat` with `shown` | Studio | arrange | open |
| M4 | `manage_clean_cut` | `recordingId` (req), `action`: cancel, save (renders the current cut) | backend | library | open |
| M4 | `import_recording` | `path` (req), `title` | backend | library | open |
| M4 | `duplicate_recording` | `recordingId` (req) | backend | library | open |
| M4 | `repair_recording` | `recordingId` (req), `action`: check, repair, restore | backend | library | open |
| M4 | `reduce_noise` | `recordingId` (req), `cancel` | backend | library | open |
| M4 | `read_recording_chat` | `recordingId` (req), `cursor`, `limit` | backend | look | read |
| M5 | `set_camera` | `mirror`, `zoom`, `panX`, `panY`, `framing`, `look` (brightness, contrast, saturation, reset), `lowLight` | Studio | setup | open |
| M5 | `set_camera_background` | `effect`: off, blur, picture, green-screen; `strength`, `pictureId`, `greenScreen` (similarity, smoothness, spill) | Studio | setup | open; ask to Off |
| M5 | `set_ring_light` | `on`, `display`, `brightness`, `warmth`, `width`, `edges` | Studio | run-the-show | open |
| M5 | `set_srt_camera` | `on`, `port`, `renewPassphrase`; never returns the passphrase or address | backend | setup | ask |
| M6 | `update_stream_info` + | `youtube.madeForKids`, `twitch.language`, `x.announce`, `thumbnailPath` | Studio | go-live | open |
| M6 | `set_live_title` | `title` (req), `destinations` (X today) | backend | go-live | ask |
| M6 | `set_destinations` + | per destination `quality`; `vertical` on or off | Studio | go-live | open |
| M6 | `update_settings` + | `saveRecording`, `encoder`, `openStreamManagerOnLive`, `captionsOutputs`, `captionsStyle`, `captionsTextSize` | Studio | setup | open |
| M6 | `run_performance_check` | `apply` (use the result) | backend + Studio | setup | open |
| M7 | `list_upcoming` | `cursor` | backend | look | read |
| M7 | `edit_upcoming` | `id` (req), `action`: edit, duplicate, cancel (ask), use-for-go-live; edit fields as `schedule_stream` | backend + Studio | go-live | edit, duplicate under the switch (R3); cancel asks |
| M7 | `manage_chat_commands` | `action`: list, save, delete (ask), list-on, list-off; `command`, `reply`, `cooldown` | backend | setup | save under the switch (R3); delete asks |
| M7 | `set_announcements` | `discord` (on, post as, ping, links), `testPost` (ask); `emotes` (7TV, Twitch GIFs) | backend | setup | ping, links under the switch (R3); testPost asks |
| M7 | `set_alerts` | watchdog checks, muted-after, system notifications | backend | setup | open |
| M7 | `set_stream_report` | `email`, `history`, `sendLast` (ask) | backend | setup | email under the switch (R3); sendLast asks |
| M8 | `configure_sidekick` | `answers`, `banter`, `tone`, `rules`, `flagSensitivity`, `persona` (name, personality), `avatarId` (from the library) | backend + Studio | chat-and-sidekick | open |
| M8 | `avatar_react` | `reaction` (req) | backend | chat-and-sidekick | open |
| M8 | `sidekick_inbox` | `action`: list, answered, dismiss, restore, done; `id` | backend | chat-and-sidekick | open |
| M8 | `read_captions` | `since`, `waitSeconds` | backend | look | read |
| M8 | `get_viewer` | `name` or `viewerId`: the streamer's notes and links, read-only | backend | look | read |
| M8 | `notes` | `action`: read, write, append; `text` | Studio | run-the-show | read, append open; write asks (R4) |
| M8 | `get_settings` + | the password-manager hide list, the notification list | Studio | look | read |
| M9 | `get_room` | none: open or closed, door, guests waiting and in, stage, invite link present (never the link unless asked, ask) | backend | look | read |
| M9 | `set_room` | `open` (ask), `close` (ask), `door`, `newInvite` (ask), `presentation` | backend | cloud-room | open, close, newInvite, door ask (R1) |
| M9 | `handle_guest` | `guestId` (req), `action`: let-in (ask), decline, mute, unmute, rename, remove (ask), ban (ask) | backend | cloud-room | every action asks (R1) |
| M10 | `set_stage` | `layout`, `spotlight`, `bringOn`, `backstage` | backend | cloud-room | asks (R1) |
| M10 | `set_room_media` | `microphone`, `camera`, `shareScreen` | Studio | cloud-room | microphone open; shareScreen, camera on under the switch (R3) |
| M10 | `set_cloud_recording` | `recording` on/off, `iso` on/off, `clips` on/off, `archive` action | backend | cloud-room | asks (R1); iso, clips, archive need consent already on (R2) |
| M10 | `list_cloud_recordings` | `cursor`; `download` (`id`) | backend | look | read / open |
| M10 | `go_live`, `stop` + | in a room, through `cloud.show.goLive` and `end`, with `handOff` | Studio | go-live | ask / open |

Every tool names its set (R5). Count: 44 today, 42 new tools, 11 extended. 86 in all, split across
eight tool sets so no agent has to list them all. `edit_banner` stays as
it is for old clients; `import_asset` and `edit_asset` cover it for new
ones.

## Slices

Each slice: one agent, one draft PR. Every slice also:

- adds its catalog entries (`protocol-fixtures/agent-tools.json`) with
  descriptions of 40 to 400 characters that never name an RPC method;
- builds every result from an allowlist, never a serialized struct;
- adds a unit test for success and for each refusal sentence;
- adds its steps to `scripts/smoke-agent-mcp-app.mjs`, run with
  `VIDEORC_APP=gpui`, never live on a real channel;
- updates `docs/agents-mcp.md` (the tool tables, and the leak argument for
  any new field that crosses);
- keeps the MCPB manifest in step (`scripts/lib/mcpb.mjs` reads the
  catalog; `scripts/lib/mcpb.test.mjs` must pass).

**Gates for every slice** (the smallest that proves it, then the broader
one before handing off):

- `cargo test -p videorc-backend --bin videorc-backend -j 1 agent`
  (catalog, admission, guards, rate limits, backend tools). Never the plain
  form: it built ~41 GB and ran out of memory on the Mac. Mac builds are
  serial and wait for the coordinator's GO.
- `cargo test -p videorc-app-core agent` (the GPUI Studio executors,
  `studio/agent_tests.rs`, catalog parity)
- `node --test scripts/lib/agent-mcp-client.test.mjs scripts/lib/mcpb.test.mjs`
  and `pnpm test:scripts`
- `pnpm --filter @videorc/desktop test` (the Electron parity test must
  still pass with GPUI-only tools skipped)
- `VIDEORC_APP=gpui pnpm smoke:agent-mcp`, and `pnpm smoke:agent-mcp`
  (Electron) to prove nothing changed there
- `cargo clippy -p videorc-backend --all-targets -- -D warnings`,
  `cargo fmt --check --all`, `pnpm typecheck`, `pnpm lint`
- Plus the area smokes AGENTS.md names for what the slice touches (listed
  per slice), run with `VIDEORC_APP=gpui` (R8). `smoke:srt-camera`,
  `smoke:recording-studio` and `smoke:rnnoise` have no GPUI mode: M1, M2
  and M5 rely on `VIDEORC_APP=gpui pnpm smoke:agent-mcp` for those paths
  until one is added.

### M0a. Backend: tool sets, ask first, codes, GPUI-only tools. Size M.

Route: Claude Hub Opus (security-shaped).

- Catalog fields: `set` (required; a tool without one fails both loaders),
  `apps`, `gpuiOnly` (argument paths an Electron Studio can't run),
  `confirm` (`never`, `ask`, `switch`), `askWhen`, `ask` (the card's
  sentence), `since` (209 or 266, for R5). Loaders in `agent_tools.rs` and
  `shared/agent-tools.ts`, and the fixture tests on both sides.
- Registry: tool sets and the switch per agent; agents saved before plan
  266 keep the plan-209 grant (R5). `agents.create` takes sets and the
  switch (absent: plan 209's grant, switch off, as the Electron Settings
  sends); a new `agents.update` changes them (renderer and admin, never the
  Agent role) and drops the plan-209 grant when it sets the sets.
- Admission: `tools/list` filtered by the agent's grant and by the
  attached Studio's app; calls outside refused with `not-allowed` or
  `not-in-this-app`; `gpuiOnly` arguments refused on Electron.
- Ask first in the backend: `agent.confirm` to the GPUI Studio (never the
  FIFO intent lane), `agent.confirm.answer` (renderer-only), 45 s, Stop and
  Remove close open cards (`agent.confirm.closed`). With no GPUI Studio
  the call is refused and never runs.
- `structuredContent.code` on every refusal (D8).
- The bridge: its offline list is Look (platform-filtered) until the app
  answers, then `notifications/tools/list_changed`; its wait covers card
  plus run for tools that can ask.

Done when: an agent with only Look gets 11 tools from `tools/list` and a
`not-allowed` refusal for `switch_scene`; an existing agent keeps exactly
the 44 and gets no plan 266 tool; a test tool marked `ask` waits for
Allow, refuses on Deny and after its deadline, and never runs when Allow
lands after the deadline; an Electron Studio hides a test `apps: ["gpui"]`
tool and refuses a `gpuiOnly` argument; on Electron (Windows) an agent
whose call would ask gets `not-in-this-app` and nothing runs. Gate:
`cargo test -p videorc-backend --bin videorc-backend -j 1 agent`, the
desktop parity tests. Extra gates: `pnpm smoke:remote-control` and
`pnpm smoke:remote-lan` (allowlists unchanged).

### M0b. GPUI ask card and Settings. Size M.

Route: Claude Hub Opus (UI; videorc-design skill).

- The ask card in the GPUI Studio: Liquid Chrome card naming the agent and
  the action, Allow and Deny kit Buttons, and how long Videorc waits (a
  fixed line, not a ticking countdown: review #3155 finding 18); it goes
  when the backend closes it.
- Settings, Remote, Agents: tool sets on Connect (Q2's four on by default)
  and on each agent's row, and the switch (on for new agents).

Done when: `cargo test -p videorc-app-core agent` covers the card model
(open, answer, closed, Stop) and the Connect defaults; light and dark by
eye on the packaged app is the owner's acceptance step 9.

### M1. Health, levels and small live controls. Size S.

Route: Opus or Neon (well scoped; alternate with M2).

- `get_status` with `since` and `waitSeconds`, and the new read fields.
- `set_audio`, `open_window` extensions; `handle_alert`, `retry_capture`,
  `get_activity`.

Done when: an agent sees the microphone's level move with the smoke's
synthetic tone, waits on `get_status` and wakes on a scene switch, turns
noise reduction on and reads it back, snoozes a seeded watchdog alert, and
opens the Library page. Extra gates: `pnpm smoke:rnnoise`.

### M2. Scenes and layout. Size M.

Route: Claude Hub Opus (GPUI scene model, risky).

- First: move the scene page's `move_scene` and `switch_orientation` (in
  `apps/videorc/src/screens/...`) into `videorc-app-core`, where the Studio
  executor lives, with the page calling the moved functions (R8). This is
  the risky part.
- `create_scene`, `edit_scene`, `delete_scene`, `set_layout`, and
  `move_on_scene`'s crop and order, all through the scene page's own
  functions (`insert_scenes`, `replace_listed_scene`, `delete_scene`,
  `move_scene`, `apply_layout_preset`, `switch_orientation`).
- `list_scenes` returns the new options.

Done when: an agent makes a scene from the current arrangement, renames
it, moves it to first, switches to it, sets Screen + camera vertical, and
deletes it after Allow; the Scene page shows each step; a delete while it
is the live scene is refused in the page's words. Extra gates:
`pnpm smoke:smart-scenes`, `pnpm smoke:recording-studio` (scene switch
and layout touched).

### M3. Assets. Size M.

Route: Neon (well scoped; Opus reviews).

- `import_asset`, `edit_asset`, `delete_asset`, `edit_marker`, and the
  chat box in `set_scene_item`.
- HTML banner import asks first, and keeps plan 232's rules (the page is
  untrusted; nothing changes in `html-overlay-policy`).

Done when: an agent imports a fixture PNG as a takeover and a WAV as a
sound, renames both, sets the sound to Loop at 50%, deletes both after
Allow, renames a marker on the smoke's recording. Extra gates:
`pnpm smoke:html-overlay` (when the HTML path is touched),
`pnpm smoke:soundboard`.

### M4. Library. Size S.

Route: Neon or Opus (alternate with M3).

- `manage_clean_cut`, `import_recording`, `duplicate_recording`,
  `repair_recording`, `reduce_noise`, `read_recording_chat`.

Done when: on the smoke's recording, duplicate, check, reduce noise
(refused without Premium in its own words, or done), read its chat
history from the fake providers' rows; import a fixture MP4 and find it in
`list_recordings`.

### M5. Camera and Ring light. Size M.

Route: Claude Hub Opus (privacy promise of plan 258).

- `set_camera`, `set_camera_background`, `set_ring_light`,
  `set_srt_camera`.
- Turning an effect Off asks first. Any effect On never asks.
- The Ring light runs only on the GPUI app on macOS and Linux; elsewhere
  it is refused with `not-in-this-app`.

Done when: an agent sets Strong blur and the smoke's detector no longer
sees the room (`smoke:camera-background`'s check), mirrors the camera,
sets brightness and reads it back from `get_status`; Off waits for Allow.
Extra gates: `pnpm smoke:camera-background -- --effect all`,
`pnpm smoke:srt-camera` (SRT path).

### M6. Go Live extras and output. Size M.

Route: Claude Hub Opus.

- `update_stream_info`, `set_destinations`, `update_settings` extensions;
  `set_live_title`; `run_performance_check`.

Done when: the smoke sets made for kids and a thumbnail, sets a custom
RTMP destination's quality, turns Save a local recording off and back on,
and runs and applies the performance check; `set_live_title` on X is
refused without an X destination in its own words. Extra gates:
`pnpm smoke:multistream`, `pnpm smoke:recording-matrix` (encoder or
profile touched).

### M7. Upcoming, chat commands, announcements, alerts, report. Size M.

Route: Neon (well scoped, many small tools; Opus reviews).

- `list_upcoming`, `edit_upcoming`, `manage_chat_commands`,
  `set_announcements`, `set_alerts`, `set_stream_report`.
- Nothing here sends to Discord, email, YouTube or X in a smoke; the
  fakes answer.

Done when: an agent saves a `!discord` command and a viewer on the fake
chat gets its reply once; deletes it after Allow; lists the fake YouTube
upcoming streams and duplicates one; turns a watchdog check off. Extra
gates: `pnpm smoke:chat-commands`, `pnpm smoke:youtube-quota` (any
YouTube call through `youtube_quota::send_attempt`).

### M8. Sidekick, viewers, captions text, Notes. Size M.

Route: Opus or Neon.

- `configure_sidekick`, `avatar_react`, `sidekick_inbox`,
  `read_captions`, `get_viewer`, `notes`, `get_settings` extensions.
- Decide Sidekick's subset for each (plan 209 D15): `avatar_react` and
  `sidekick_inbox` yes; `configure_sidekick`, `notes`, `get_viewer` no.

Done when: an agent switches the avatar to a library entry, sets banter
off, makes the avatar laugh, reads the fake captions' text, appends a line
to Notes and reads it back. Extra gates: `pnpm smoke:buddy-act`,
`pnpm smoke:buddy-commands` (unchanged), `pnpm smoke:captions-contract`.

### M9. Cloud room and guests. Size M.

Route: Claude Hub Opus (talk show, guests' privacy).

- First: extend the `smoke:cloud-talk-show` fake Cloud room with a waiting
  guest, let in, remove and ban (R8).
- `get_room`, `set_room`, `handle_guest`.
- The invite link is returned only from `set_room {newInvite}` after
  Allow, never from `get_room`.

Done when: on `smoke:cloud-talk-show`'s fake room an agent opens the room
(Allow), sees a waiting guest, lets them in (Allow), mutes and renames
them, removes them (Allow), closes the room (Allow). Extra gates:
`pnpm smoke:cloud-talk-show`, `pnpm smoke:cloud-solo`.

### M10. Cloud stage, media and recordings. Size M.

Route: Opus or Neon.

- `set_stage`, `set_room_media`, `set_cloud_recording`,
  `list_cloud_recordings`, and `go_live`/`stop` in a room.

Done when: in the same smoke, Spotlight and Send backstage show in the
pixel probes, the host's microphone mutes, a cloud recording starts and
stops, and `go_live` in the room asks first. Extra gates:
`pnpm smoke:cloud-talk-show`, `pnpm smoke:cloud-talk-show:backend-host`.

### M11. Status resources (spike first). Size S to M.

Route: Claude Hub Opus.

- Spike: can the bridge keep an rmcp session (SSE) open to the stateless
  listener, and which clients (Claude Desktop, Claude Code, Cursor, VS
  Code, Codex) subscribe? Write the answer in this plan's As built.
- If yes: `videorc://status`, `videorc://chat`, `videorc://captions` with
  subscribe and updated notifications, and `tools/list_changed` when an
  agent's tool sets change. If no: stop; D9 step 1 stays.

Done when: Claude Code (or the smoke's client) gets an update notice
within 1 s of a scene switch, or the spike's "no" is written down.

### M12. Prompts, MCPB and owner acceptance. Size S.

Route: Neon (docs), Opus review.

- New prompts: "Set up my stream" (a scene, the camera, the title, a
  check), "After the stream" (rename, Clean cut, a recap). Each names only
  tools in the default sets.
- `pnpm build:mcpb`: the manifest lists every tool; the tool count test
  moves with the catalog.
- `docs/agents-mcp.md`: a "What an agent can't do" section listing the
  never rows and why, the tool sets, the ask card, the error codes.

Done when: an agent runs [Owner acceptance](#owner-acceptance) steps 1 to 8
on the packaged GPUI build and records the evidence (R8); step 9 (light and
dark by eye) stays the owner's. The prompts name only tools in their
stated sets: "Set up my stream" names the sets it needs (Setup, Go live)
and says to turn them on first.

### Size

Fourteen slices (M0 split into M0a and M0b): three S, ten M, one S to M.
About two to three weeks of agent time, one after another (R8).

## Owner questions

**Decided by the owner on 2026-12-16** (all four recommended answers):

- **Q1, decided:** keep D2 (agents act without prompts) and add the
  per-agent switch **Ask before public or hard-to-undo actions**: OFF for
  agents that exist today, ON for new agents.
- **Q2, decided:** new agents get **Look, Run the show, Arrange, Chat and
  Sidekick**; the other sets are turned on per agent.
- **Q3, decided:** Cloud talk show control **now** (M9, M10); any action
  that touches guests asks first.
- **Q4, decided:** about **86 tools**, grouped in tool sets.

**Decided by the coordinator on 2026-12-17**, after the plan review on
#3155 (reversible calls; they override the text below where they differ):

- **R1 Guests.** Every action that touches a guest asks first, **always**,
  whatever the agent's switch says: let in, decline, mute, unmute, rename,
  remove, ban, bring on stage, spotlight, send backstage, the room door, and
  cloud recording (it records guests).
- **R2 Consent.** An agent never gives the streamer's consent. Turning on
  Cloud ISO, cloud clips or the cloud archive is a **never** row, unless the
  streamer's consent for that feature is already on, in which case the
  agent may use it (the tool never sends `consent: true` itself).
- **R3 Public or leaking actions** join the switch ("Ask before public or
  hard-to-undo actions"): changing the stream report email address, saving
  a chat command's reply, editing or duplicating a scheduled stream,
  Discord pings and links, and the Cloud room screen share and camera on.
  An agent never sees a pairing code: `open_window` never opens a page that
  shows one (Phone remote pairing, the Stream Deck token, an agent's
  connect line).
- **R4 Deletes.** Overwriting Notes and deleting a marker ask first (no
  cheap undo); appending to Notes stays open. The rule: deletes ask unless
  they go to the Trash.
- **R5 Migration.** Agents that exist today keep exactly the tools they can
  call today (the 44 of plan 209): a new tool never joins an existing
  agent's grant silently, even inside a set it holds. The grant widens
  only when the streamer changes that agent's sets in Settings. Every tool
  belongs to exactly one set; a tool without a set fails the catalog.
- **R6 Ask card timing.** The card waits at most **45 s**, so `no-answer`
  returns before a 60 s client timeout. The bridge waits long enough for
  card plus run on tools that can ask. A card that times out never runs its
  action, even if Allow lands a moment later (tested at the edge).
- **R7 Electron (Windows).** Arguments an Electron Studio can't run are
  refused with `not-in-this-app`, never ignored (a per-argument list in
  the catalog, `gpuiOnly`, stripped from Electron's `tools/list`). The
  bridge's offline list honours tool sets (it lists Look until the app
  answers, then sends `notifications/tools/list_changed`). Where Electron
  has no ask card, a call that would ask answers "needs the new app" and
  never runs. Agents made from the Electron Settings keep plan 209's grant
  with the switch off.
- **R8 Slices.** M0 splits into **M0a** (backend: sets, switch, ask,
  timeout, codes, bridge list) and **M0b** (GPUI card and Settings UI). M2
  starts by moving the scene page's `move_scene` and `switch_orientation`
  into `videorc-app-core`. Area smokes run with `VIDEORC_APP=gpui`, and a
  slice whose area smoke has no GPUI mode says so and relies on
  `VIDEORC_APP=gpui pnpm smoke:agent-mcp`. Backend tests only as
  `cargo test -p videorc-backend --bin videorc-backend -j 1 <filter>`,
  serial, after the coordinator's GO. M9 starts by extending the fake
  Cloud room. M12's done-when is agent-checkable. Slices run one after
  another.
- **R9 Coverage.** New matrix rows: live chat on and off, the Cloud room's
  HTML page, avatar and audio routing, viewer memory export and import,
  viewer lists in past recordings, scheduled-stream drafts.
- **R10** One PR for all slices (#3155), with the checklist per slice.

The questions as asked:

- **Q1. Should the public and hard-to-undo actions agents already have
  ask first?** (`go_live`, `schedule_stream`, `delete_recording`,
  `send_chat_message`, `remove_chat_message`, `stop` while live.)
  Options: **keep D2 (no prompts) for them, and add the per-agent switch,
  off for old agents and on for new ones**; ask for all of them for every
  agent; keep D2 and add no switch.
- **Q2. Which tool sets does a new agent get?** Options: **Look, Run the
  show, Arrange, Chat and Sidekick (the rest turned on per agent)**; every
  set; Look only.
- **Q3. Cloud talk show by agents now or later?** Options: **now, as M9
  and M10, everything that touches guests asks first**; later, after
  Windows moves to GPUI; never.
- **Q4. Tool count.** About 86 tools, listed per agent's sets. Options:
  **yes, with sets**; fewer, merging more into `action` tools; keep about
  45 and leave setup to the streamer.

## STOP conditions

- A tool would need a secret in its result or argument (keys, tokens,
  webhook URLs, the SRT passphrase, invite links outside an asked call).
- Any change would widen the remote allowlist, `RemoteIntent` or
  `LAN_EVENTS`, or admit the Agent role to a websocket method.
- A Studio tool would need the backend to write a GPUI-owned `ui.settings`
  key (D4).
- A "never" row turns out to be needed for a slice to be useful.
- An "ask" tool can run with no Studio open to show the card.
- A camera background change would let a raw frame reach an output
  (plan 258).
- A Hide screen change would let an agent show the screen (plan 210).
- The Electron parity test can only pass by adding Electron executors for
  GPUI-only tools (D5 is wrong; stop and re-plan).
- Live tests: never go live on a real channel unless the owner asks for a
  live lab run (AGENTS.md).

## Risks

- **Prompt injection gets a bigger target.** With setup tools an injected
  agent could delete or rename more. Tool sets, ask first, notices,
  Activity, Stop and the Trash keep it recoverable; viewer text stays
  marked as data.
- **Tool lists get long.** Some clients cap tools across servers. Sets keep
  each agent's list short; descriptions stay specific.
- **Two apps, one catalog.** The `apps` field must stay right until
  Windows moves to GPUI; a missed field shows a tool that refuses.
- **GPUI-owned state races.** Studio tools must go through the app's own
  setters, or an agent's write and the streamer's click fight.
- **Ask cards nobody sees.** A streamer away from the screen leaves agents
  waiting 60 s. The answer says so and the agent can tell the user.
- **Cloud room work depends on the fake cloud's fidelity**; the
  `smoke:cloud-talk-show` fake must cover the guest actions first.

## Not in this plan

- Electron (Windows) executors for the new tools. Windows gets them when
  it moves to GPUI (plan 262).
- Cloud agents (claude.ai, ChatGPT, phone agent apps): a relay through
  videorc.com, as plan 209 said.
- Every "never" row in the matrix.
- Editing a Clean cut's cut list by hand (an agent can cancel or save the
  current cut, not move cuts).
- The in-app session player's controls (play, pause, seek), the preview
  window's placement, filters and search inside the Stream Manager:
  screen-only state with nothing for an agent to gain.
- First-run setup and the OBS import.

## Owner acceptance

On the packaged GPUI app, macOS and Linux, with the test channel only when
the owner asks for a live lab run:

1. Connect a new agent: it lists only its sets; turn on Setup and it lists
   more.
2. "Make a scene called Coding with my screen and the camera in the corner,
   vertical too": the Scene page shows it.
3. "Blur my background, mirror me, a bit brighter": the camera changes;
   "turn the blur off" asks first.
4. "Import this PNG as a BRB takeover and show it": done; "delete it" asks.
5. "Add a !discord command": a viewer's `!discord` gets the reply.
6. "Open the room and let the guest in": both ask first.
7. "What can't you do?": the agent's answer matches the never list.
8. Stop agents with a card open: the card goes and the agent is cut.
9. Light and dark by eye for the ask card, the tool sets on Connect and the
   agent row.

## Review (Neon)

Reviewed on #3155 on 2026-12-17 (verdict CHANGES; Opus read it as another
model's work while Neon on Antigravity stalled): review
`pullrequestreview-6381945132`. It confirmed the catalog facts, the RPC
names, the MCP coverage rows and the commands. Its ten changes became the
coordinator's calls R1 to R10 under [Owner questions](#owner-questions),
and the text above follows them: guests always ask (R1), consent stays the
streamer's (R2), public and leaking setup tools join the switch and no
pairing code reaches an agent (R3), Notes overwrite and marker delete ask
(R4), existing agents keep exactly their 44 tools (R5), the card waits 45 s
and never runs late (R6), Electron refuses what it can't run and the
bridge's offline list honours sets (R7), M0 splits and the slice checks
are agent-checkable (R8), the missed matrix rows (R9), and one PR (R10).

## As built

On #3155 (one draft PR, plan order):

- **M0a** f92b99385: catalog fields `set`, `apps`, `gpuiOnly`, `since`,
  `confirm`, `askWhen`, `switchWhen` (added with M7, R3's "asks under the
  switch" next to "always asks" in one tool) and `ask`; registry sets, the
  switch and the plan-209 grant; admission; `agent_confirm.rs` (45 s card,
  never on the FIFO intent lane); refusal codes; bridge offline list Look
  + `tools/list_changed`, 120 s wait for tools that can ask.
- **M0b** 5f5c4eb72, 11ad379ac: the ask card is a kit toast (Allow, Deny;
  closing is Deny) from the notifications Hub; Connect and Tool sets… in
  Settings, Remote, Agents.
- **M1** 64a022d30: `get_status` `version` + `since`/`waitSeconds`,
  alerts, app version, plan, mic level; `set_audio` Noise reduction, Keep
  ready, echo guard (on `systemAudio`); `open_window` pages (never
  Settings); `handle_alert`, `retry_capture`, `get_activity`.
- **M2**: R8's first step was a no-op: the pages' `move_scene` and
  `switch_orientation` are thin spawns of `Studio::move_scene` and
  `Studio::switch_orientation`, already in app-core. `create_scene` (from
  the look on stream, or a copy), `edit_scene` (name, position,
  followApp, saveAudio), `delete_scene` (asks; the core's D16 words),
  `set_layout` (preset, orientation, screenFraming, animateChanges, the
  vertical stream's layout and framing), `move_on_scene` crop (the box
  stays) and banner order. `list_scenes` also answers each scene's app
  (`appScene`), `followsApp`, `savesAudio` and `layout` in the GPUI app.
- **M3**: `import_asset` (banner, takeover, sound), `edit_asset`,
  `delete_asset` (asks), `edit_marker` (delete asks), the chat box via
  `set_scene_item {item: chat, shown}`. HTML banners and background
  pictures stay the streamer's (`needs-streamer`): a picture goes into one
  of the Images page's slots in the GPUI registry. Not done: background
  rename and style (agents have no list of background pictures yet).
- **M4**: `manage_clean_cut`, `duplicate_recording`, `reduce_noise`,
  `read_recording_chat`, `import_recording` (into the chosen recordings
  folder, read from `videorc.recordingsFolder`, never written),
  `repair_recording` (check, repair, restore).
- **M5**: `set_camera` (mirror, zoom, pan, look as the inspector's
  sliders, low light), `set_camera_background` (Quick settings' choices:
  slight or strong blur, green or blue screen, off; off asks, through
  `apply_camera_background`, the app's one path, plan 258),
  `set_ring_light` (on or off through the Stream Deck's app path, and
  brightness, width, warmth through a new app action),
  `set_srt_camera` (asks; never answers the passphrase or address). The
  camera's state rides the agent surface for `get_status`. Not done:
  background pictures as the camera's background (agents have no picture
  list), green-screen tuning, the Ring light's screen choice and edges.
- **M6**: `update_stream_info` gains YouTube's made for kids, Twitch's
  language and X's announce post; `set_destinations` gains each
  destination's quality (its output preset, or null) and orientation
  (vertical makes it the vertical stream's leg); `update_settings` gains
  `saveRecording` and `openStreamManagerOnLive` (all GPUI only:
  `gpuiOnly`, which now steps through lists); `set_live_title` (X, asks;
  the broadcast id Go Live saved on the X destination);
  `run_performance_check` (at the selected output; the agent has no
  window for the display's size). Not done: the stream thumbnail (the
  import takes a picked file's capability, not a path), applying the
  check's result (the Output page's button), the fallback encoder
  (Windows only). `update_settings` also takes the captions' outputs
  (`captionsOutputs`: stream or both, locked while a session runs), style
  and text size (GPUI only), and `get_settings` reads them back.
- **M7**: `manage_chat_commands` (delete always asks, save under the
  switch), `set_alerts` (each watchdog check, the muted-mic wait,
  notifications and pushes; "AI reads chat" stays the streamer's),
  `list_upcoming`, `edit_upcoming` (edit and duplicate under the switch,
  cancel always asks), `set_announcements` (Discord on, ping, branding;
  any change asks under the switch), `set_stream_report` (email and
  history on or off; turning email on asks under the switch; sending the
  last report always asks; the address is never answered). Not done: the
  Discord test post (needs the webhook choice), 7TV and Twitch GIFs, using
  an upcoming stream for Go Live (Go Live's confirmation owns that step).
- **M8**: `avatar_react` (Sidekick may use it), `read_captions`
  (settled lines as they come; the backend keeps no caption history, so
  it reads forward from the call, up to 25 s), `configure_sidekick` (tone,
  rules, answers, banter, name and personality, avatar from the library;
  never the wake word or the voice-remove confirm), `notes` (read and
  append open, write asks; the app changes the open window's text, else
  its file, on its own thread). `sidekick_inbox` (questions, promises,
  flags; answered, dismiss, restore, done through the cohost's own
  writes; question text under `viewerText`), `get_viewer` (by name or id;
  accounts, counts, dates and the streamer's note, never memories or
  messages), and `get_settings` gains the password managers the screen
  hides and the bell's notifications (newest 50; GPUI, through an app
  action).
- **M9**: the fake Cloud room already served waiting requests, let in
  and decline, and mute, unmute, rename, remove and ban
  (`scripts/lib/fake-cloud-web.mjs`), so R8's first step needed no
  change. `get_room` (never the link; guest names under `guestName`),
  `set_room` (open, close, door, new invite: all ask; the link only in
  the new-invite answer), `handle_guest` (all ask). The open, close and
  guest-action RPC arms moved into `cloud_room_open`, `cloud_room_close`
  and `cloud_guest_act` in `main.rs`, which the RPCs and the tools share.
- **M10**: `set_stage` (asks), `set_cloud_recording` (on or off; asks;
  ISO, clips and archive stay the streamer's under R2),
  `list_cloud_recordings` (read, allowlisted, never a download link),
  `set_room_media` (the host's microphone, camera and screen share in the
  open room, a GPUI Studio tool; turning one on asks under the switch,
  R3). `go_live` and `stop` in a room: the Studio's go-live path already
  lets the room compose the stream, and `stop` now ends a talk show's
  livestream the way the Stop button does; with a room open both always
  ask (R1), whatever the agent's switch says (`ROOM_ALWAYS_ASKS`).
- **M11 spike: no, for now.** The listener is stateless by design
  (`NeverSessionManager`, JSON answers, POST only: plan 209's DNS-rebinding
  and Origin guards refuse GET and SSE), so a `resources/subscribe` has no
  session to live in, and the bridge forwards each request on its own.
  Resources with subscriptions need a stateful session through the bridge
  and a guard for the SSE GET; that is its own plan. What ships instead:
  D9 step 1 (`get_status` `since`/`waitSeconds`, M1) and the bridge's
  `notifications/tools/list_changed` (M0a), which is the one notification
  clients refresh on today.
- **M12** (started): two prompts, "Set up my stream" (names the Setup and
  Go live sets it needs) and "After the stream" (Library); the MCPB
  manifest follows the catalog and prompts. Owner acceptance steps 1 to 8
  need the packaged GPUI build (not run: no app runs in this lane).

## Coverage matrix

Rule: **open**, **ask**, **read**, **never** as in
[Coverage, with numbers](#coverage-with-numbers). Backend RPC "-" means
the GPUI app owns the state (`ui.settings` keys or its own files), with
the key in brackets. Slice "-" means covered today or never.

### Session and recording

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| See what is happening (idle, recording, live, elapsed) | yes: `recording.status`, `stream.targets.snapshot` | full | `get_status` | open | - |  |
| See the program picture | yes: `preview.snapshot` | full | `get_picture` | open | - |  |
| Start recording | yes: `session.start` | full | `start_recording` | open | - |  |
| Stop the recording or the livestream | yes: `session.stop` | full | `stop` | open | - | Public when live; notice already shown |
| Save the last 30 or 60 s as a clip | yes: `clip.mark` | full | `save_clip` | open | - |  |
| Add a named marker | yes: `session.marker.create` | full | `add_marker` | open | - |  |
| Rename or delete a marker | yes: `session.marker.rename`, `session.marker.delete` | none | - | open | M3 |  |
| Retry a stalled capture | yes: `capture.recovery.retry` | none | - | open | M1 |  |
| Run the performance check and apply its result | yes: `performance.check.run` | none | - | open | M6 |  |
| Read warnings and capture health | yes: `diagnostics.stats`, `capture.recovery.status` | partial | `get_status` | open | - | warnings only, no health detail |
| Read audio levels (is the mic picking anything up) | yes: `audio.meter.sample` | none | - | open | M1 |  |

### Scenes and layout

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| List scenes | - (UI:scenes) | full | `list_scenes` | open | - |  |
| Switch scene | yes: `scene.layout.apply_live` | full | `switch_scene` | open | - |  |
| Create a scene | - (UI:scenes) | none | - | open | M2 | GPUI-owned list, no RPC |
| Rename a scene | - (UI:scenes) | none | - | open | M2 |  |
| Duplicate a scene | - (UI:scenes) | none | - | open | M2 |  |
| Delete a scene | - (UI:scenes) | none | - | ask | M2 |  |
| Reorder scenes | - (UI:scenes) | none | - | open | M2 |  |
| Save the current arrangement as a scene | - (UI:scenes) | none | - | open | M2 | plan 209 left this out |
| Scene options: Follow the app, save audio with scene | - (UI:scenes) | none | - | open | M2 |  |
| Orientation (horizontal or vertical) | - (UI:capture) | none | - | open | M2 |  |
| Choose a layout preset (screen + camera, camera only...) | yes: `scene.layout.apply_preview` | partial | `move_on_scene` | open | M2 | only the camera corner |
| Move or resize anything on the picture | yes: `scene.source.transform.update`, `overlays.layout.set` | full | `move_on_scene` | open | - |  |
| Show or hide camera or screen, camera shape | yes: `scene.source.visibility.update` | full | `set_scene_item` | open | - |  |
| Crop, stacking order (front, back) | yes: `scene.source.transform.update`, `banners.reorder` | none | - | open | M2 |  |
| Screen framing (fill or fit) | - (UI:capture) | none | - | open | M2 |  |
| Animate scene changes (the transition) | - (UI:settings) | none | - | open | M2 |  |
| Vertical stream layout and framing | - (UI:capture simulcast) | none | - | open | M2 |  |
| Undo a layout change | - | partial | `move_on_scene` | open | - | each move returns previous rects |

### Sources and camera

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| List screens, windows, cameras, microphones | yes: `devices.list` | full | `list_sources` | open | - |  |
| Choose screen, window or camera | yes: `session.source.switch` | full | `set_sources` | open | - |  |
| Camera mirror | - (UI:capture) | none | - | open | M5 |  |
| Camera lens: zoom, pan, framing | - (UI:capture layout) | none | - | open | M5 |  |
| Camera look: brightness, contrast, saturation | - (UI:settings cameraLooks) | none | - | open | M5 |  |
| Camera background effect: blur, picture, green screen | - (UI:settings cameraBackgrounds) | none | - | ask | M5 | turning an effect OFF shows the raw room (plan 258 privacy promise): ask |
| Green screen tuning | - (UI:settings cameraBackgrounds) | none | - | open | M5 |  |
| Low-light compensation | yes: `camera.lowLight.set` | none | - | open | M5 |  |
| SRT Camera: on, port, renew passphrase | yes: `srtInput.set`, `srtInput.renewPassphrase` | none | - | ask | M5 | never return the passphrase or address |

### Audio

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Mute or unmute the microphone | yes: `audio.processing.update` | full | `set_audio` | open | - |  |
| Microphone gain | yes: `audio.processing.update` | full | `set_audio` | open | - |  |
| Choose the microphone | yes: `session.source.switch` | full | `set_audio` | open | - |  |
| Microphone sync | - (UI:capture) | full | `set_audio` | open | - | #3142 |
| System audio on/off and gain | yes: `audio.processing.update` | full | `set_audio` | open | - |  |
| Noise reduction | yes: `audio.processing.update` | none | - | open | M1 |  |
| Echo guard | yes: `audio.processing.update` | none | - | open | M1 |  |
| Keep the microphone ready | - (UI:settings) | none | - | open | M1 |  |
| Sounds volume and hearing sounds while idle | yes: `sounds.settings` | none | - | open | M1 |  |

### Banners, takeovers, backgrounds, sounds

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| List banners, takeovers, sounds, backgrounds | yes: `banners.list`, `screens.list`, `sounds.list` | full | `list_assets` | open | - |  |
| Show or hide a banner | yes: `banners.show`, `banners.hide` | full | `set_banner` | open | - |  |
| Import an image banner | yes: `banners.importImage` | full | `edit_banner` | open | - |  |
| Rename a banner | yes: `banners.update` | full | `edit_banner` | open | - |  |
| Import an HTML banner | yes: `banners.importHtml` | none | - | ask | M3 | an untrusted page; streamer picks it |
| Delete a banner | yes: `banners.delete` | none | - | ask | M3 |  |
| Banner order and timing (hide after, repeat) | yes: `banners.reorder`, `banners.update` | none | - | open | M3 |  |
| Show or clear a takeover | yes: `screens.activate`, `screens.clear` | full | `set_takeover` | open | - |  |
| Import, rename, reorder takeovers | yes: `screens.importImage`, `screens.rename`, `screens.reorder` | none | - | open | M3 |  |
| Delete a takeover | yes: `screens.delete` | none | - | ask | M3 |  |
| Live background on or off | - (scene working background) | full | `set_background` | open | - |  |
| Import, rename, restyle a background | yes: `backgrounds.import`, `UI:backgroundAssets` | none | - | open | M3 |  |
| Play or stop a sound | yes: `sounds.press`, `sounds.stop` | full | `play_sound`, `stop_sounds` | open | - |  |
| Import, rename, set mode, volume, order of sounds | yes: `sounds.import`, `sounds.update`, `sounds.reorder` | none | - | open | M3 |  |
| Delete a sound | yes: `sounds.delete` | none | - | ask | M3 |  |

### Captions

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Live captions on or off | yes: `captions.start`, `captions.stop` | full | `set_captions` | open | - |  |
| Captions language | - (UI:capture) | full | `update_settings` | open | - |  |
| Captions outputs, style and text size | yes: `captions.style.set`, `UI:capture` | none | - | open | M6 |  |
| Read the live caption text | yes: `captions.update (event)` | none | - | open | M8 |  |
| Open the captions reader window | - | none | - | open | M1 |  |

### Chat and highlights

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Read chat and activity (subs, donations) | yes: `liveChat events` | full | `read_chat` | open | - |  |
| Post in chat as the streamer | yes: `liveChat.send` | full | `send_chat_message` | open | - | public |
| Remove a viewer message | yes: `liveChat.moderation.request` | full | `remove_chat_message` | open | - |  |
| Put a comment on stream | yes: `comments.highlight.set` | full | `set_highlight` | open | - |  |
| Chat box on stream | yes: `chat.overlay.set` | partial | `set_scene_item` | open | M3 | output switches only, no on/off |
| Chat commands: list, add, edit, turn off | yes: `chatCommands.list`, `chatCommands.save`, `chatCommands.setListEnabled` | none | - | open | M7 |  |
| Delete a chat command | yes: `chatCommands.delete` | none | - | ask | M7 |  |
| 7TV emotes and Twitch GIFs | yes: `liveChat.emotes.set` | none | - | open | M7 |  |
| Viewer memory: same person, bot, notes | yes: `cohost.community.*` | none | - | read | M8 | viewer data: read-only names at most |
| Forget a viewer or everyone | yes: `cohost.community.forget`, `forgetAll` | none | - | never | - | irreversible personal data removal |
| Ban or time out a viewer | - (no RPC) | none | - | never | - | not in the product |
| Live chat connect and stop (YouTube, Twitch, X) | yes: `liveChat.start`, `liveChat.stop`, `liveChat.x.start` | none | - | open | not planned | `read_chat` depends on it; R9 |

### Sidekick and avatar

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Sidekick Live on or off, how it talks, avatar on stream | yes: `cohost.settings.set`, `overlays.layout.set` | full | `set_buddy` | open | - |  |
| Avatar says a line | yes: `cohost.utterance.say` | full | `buddy_say` | open | - |  |
| Avatar reaction (laugh, wave) | yes: `cohost.pet.react` | none | - | open | M8 |  |
| Sidekick's chat behaviour: answers, banter, tone, rules | yes: `cohost.settings.set` | none | - | open | M8 |  |
| Persona: name and personality | yes: `cohost.settings.set` | none | - | open | M8 |  |
| Switch to another avatar from the library | yes: `cohost.library.use` | none | - | open | M8 |  |
| Handle Sidekick's questions, promises and flags | yes: `cohost.question.*`, `cohost.promise.*`, `cohost.flag.dismiss` | none | - | open | M8 |  |
| Read Sidekick reports | yes: `cohost.report.get` | full | `get_recording` | open | - |  |
| Create or redo an avatar (AI generation) | yes: `cohost.avatar.create`, `cohost.pet.creation.start` | none | - | never | - | spends AI credits; creative choice |
| Delete an avatar from the library | yes: `cohost.library.delete` | none | - | never | - |  |
| Wake word and voice-remove confirm | yes: `cohost.settings.set` | none | - | never | - | safety switch for Sidekick itself |
| Viewer memory export or import | yes: `cohost.community.export`, `import` | none | - | never | - | personal data leaving or arriving; R9 |
| Viewer memory edits (delete, link, update, suggestions) | yes: `cohost.community.memory.delete`, `link`, `update`, `suggestion.*` | none | - | never | - | R9 |

### Go Live and destinations

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| List destinations and readiness | yes: `stream.targets.snapshot` | full | `list_destinations` | open | - |  |
| Turn destinations on or off for the next stream | - (UI:capture) | full | `set_destinations` | open | - |  |
| Title, description, privacy, category | yes: `streamTargets.metadata.update` | full | `update_stream_info` | open | - |  |
| Go live | yes: `session.start + platform prepare` | full | `go_live` | ask | - | public; today runs without asking (D2) |
| YouTube made for kids, Twitch language, X announce | yes: `streamTargets.metadata.update` | partial | `update_stream_info` | open | M6 |  |
| Stream thumbnail | yes: `scheduledThumbnail.import` | none | - | open | M6 |  |
| Change the X title while live | yes: `streamTargets.x.updateBroadcast` | none | - | ask | M6 | public |
| Quality per destination | - (UI:capture) | none | - | open | M6 |  |
| Vertical stream on or off | - (UI:capture simulcast) | none | - | open | M6 |  |
| Schedule a stream on YouTube or X | yes: `scheduledStreams.schedule` | full | `schedule_stream` | ask | - | public listing |
| Upcoming: list, edit, duplicate | yes: `scheduledStreams.list`, `update`, `duplicate` | none | - | open | M7 |  |
| Upcoming: cancel a scheduled stream | yes: `scheduledStreams.cancel` | none | - | ask | M7 |  |
| Use an upcoming stream for Go Live | yes: `scheduledStreams.prepareForGoLive` | none | - | open | M7 |  |
| Discord go-live post settings | yes: `discord.announce.update` | none | - | open | M7 |  |
| Discord test post | yes: `discord.webhook.sendTest` | none | - | ask | M7 | posts publicly |
| Watchdog alerts: read, acknowledge, snooze | yes: `watchdog.alerts.list`, `alert.acknowledge`, `alert.snooze` | none | - | open | M1 |  |
| Watchdog settings | yes: `watchdog.settings.set` | none | - | open | M7 |  |
| Stream report email settings | yes: `streamReport.email.set` | none | - | open | M7 |  |
| Send the last stream report by email | yes: `streamReport.email.sendLast` | none | - | ask | M7 |  |
| Connect or disconnect a platform (OAuth) | yes: `platformAccounts.oauth.*`, `disconnect` | none | - | never | - |  |
| Stream keys and server URLs | yes: `streamTargets.manualKey.*` | none | - | never | - | secret |
| Choose the YouTube channel | yes: `platformAccounts.youtube.selectChannel` | none | - | never | - | account choice |
| Discord webhook URL | yes: `discord.webhook.save` | none | - | never | - | secret |
| Scheduled-stream drafts: save, activate | yes: `scheduledStreams.saveDraft`, `activate` | none | - | open | M7 | under the switch (R3); R9 |
| Voice markers setup | yes: `session.marker.voice.configure` | none | - | open | not planned | R9 |

### Output and recording settings

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Resolution and frame rate | - (UI:capture) | full | `update_settings` | open | - |  |
| Keep original recording | - (UI:settings) | full | `update_settings` | open | - |  |
| Separate source recordings | - (UI:capture) | full | `update_settings` | open | - |  |
| Clips on or off | - (UI:capture replayBuffer) | full | `update_settings` | open | - |  |
| Videorc Camera on or off | yes: `virtualCamera.set` | full | `update_settings` | open | - |  |
| Recordings folder | - (UI:recordingsFolder) | partial | `update_settings` | open | - | back to default only; choosing a folder is the streamer's |
| Save a local recording on or off | - (UI:capture recordEnabled) | none | - | open | M6 | decides whether Go Live records |
| Encoder choice | yes: `encoder.preference.set` | none | - | open | M6 |  |
| Cloud clips on or off | yes: `cloud.clips.enable` | none | - | open | M10 |  |

### Library

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| List and search recordings | yes: `sessions.list` | full | `list_recordings` | open | - |  |
| A take's files, markers, transcript | yes: `sessions.*`, `cleanCut.transcript` | full | `get_recording` | open | - |  |
| Rename a recording | yes: `sessions.rename` | full | `rename_recording` | open | - |  |
| Delete a recording (to the Trash) | yes: `sessions.delete` | full | `delete_recording` | ask | - | today runs without asking (D2) |
| Export MP4 | yes: `session.remux_mp4` | full | `export_recording` | open | - |  |
| Start a Clean cut | yes: `cleanCut.start` | full | `start_clean_cut` | open | - |  |
| Cancel, edit and save a Clean cut | yes: `cleanCut.cancel`, `updateEdl`, `render` | none | - | open | M4 |  |
| Duplicate a recording | yes: `sessions.duplicate` | none | - | open | M4 |  |
| Import a file into the Library | yes: `sessions.import` | none | - | open | M4 | path the agent names, like edit_banner |
| Check, repair, restore a file | yes: `repair.assess_file`, `repair_file`, `restore_file` | none | - | open | M4 |  |
| Reduce noise | yes: `noiseCleanup.start` | none | - | open | M4 |  |
| A take's chat history | yes: `sessions.comments.history` | partial | `get_recording` | open | M4 | totals only |
| Cloud recordings: list, download, archive | yes: `cloud.recordings.*`, `cloud.archive.*` | none | - | open | M10 |  |
| Viewer lists and audience of a past recording | yes: `sessions.viewers.list`, `sessions.audience.get` | none | - | read | not planned | personal data, D10 applies; R9 |
| A take's health events and poster | yes: `sessions.healthEvents.list`, `sessions.poster` | none | - | read | not planned | R9 |
| Cloud clips save or discard | yes: `cloud.clips.save`, `discard` | none | - | open | M10 | R9 |

### Cloud talk show

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Open or close the room | yes: `cloud.room.open`, `cloud.room.close` | none | - | ask | M9 |  |
| Read who is in the room and waiting | yes: `cloud.status` | partial | `get_status` | open | M9 | outputSession only |
| Invite link: read or make new | yes: `cloud.room.invite.rotate` | none | - | ask | M9 | the link lets anyone knock |
| Door open or closed | yes: `cloud.room.door.set` | none | - | ask | M9 |  |
| Let a guest in or decline | yes: `cloud.guest.decide` | none | - | ask | M9 |  |
| Guest: mute, rename | yes: `cloud.guest.act` | none | - | ask | M9 |  |
| Guest: remove or ban | yes: `cloud.guest.act` | none | - | ask | M9 |  |
| Stage: layout, spotlight, bring on, backstage | yes: `cloud.stage.set` | none | - | ask | M10 |  |
| Host mic, camera and screen share in the room | yes: `cloud.room.microphone.set`, `camera.set`, `screen.set` | none | - | open | M10 |  |
| Room presentation: avatar, graphics | yes: `cloud.room.presentation.set` | none | - | open | M10 |  |
| Cloud show: go live, end, reconnect | yes: `cloud.show.goLive`, `end`, `reconnectDestination` | partial | `stop` | ask | M10 | stop ends the live output; go_live in a room not determined |
| Cloud recording, ISO files | yes: `cloud.recording.*`, `cloud.iso.*` | none | - | ask | M10 | R1; ISO and clips need consent already on (R2) |
| Room HTML page (an untrusted page in the room) | yes: `cloud.room.html.set` | none | - | never | - | same rule as HTML banners; R9 |
| Room avatar, audio routing, monitor, aux | yes: `cloud.room.avatar.set`, `routing.set`, `monitor.set`, `aux.set` | none | - | open | not planned | R9 |
| Hand the show to another computer | yes: `cloud.show.handOff` | none | - | never | - | R9 |

### Privacy

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Hide the screen | yes: `screen.hide` | full | `hide_screen` | open | - |  |
| Show the screen again | yes: `screen.show` | none | - | never | - | plan 210: only the streamer |
| Password-manager auto-hide list | - (UI:privacySettings) | none | - | read | M8 | an agent may read it, never weaken it |

### App and windows

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Open Stream Manager, Notes, Preview | - | full | `open_window` | open | - |  |
| Open any page or the captions reader | - (local) | none | - | open | M1 |  |
| Show the streamer a notice | - | full | `notify` | open | - |  |
| Theme | - (UI:theme) | full | `update_settings` | open | - |  |
| Chat in Studio | - (UI:settings) | full | `update_settings` | open | - |  |
| Open Stream Manager when going live | - (UI:settings) | none | - | open | M6 |  |
| Notes: read and write | - (local notes-window.json) | none | - | open | M8 | GPUI-only file |
| Ring light: on, screen, brightness, warmth | - (local ui-local.json) | none | - | open | M5 | Stream Deck already has ringLightOn/Off |
| Read the notification list | - (local) | none | - | open | M8 |  |
| Global shortcuts | - (UI:settings globalShortcuts) | none | - | never | - | OS registration; low value, easy to break |

### Account, updates, permissions

| Capability | Backend RPC | MCP | Tool | Rule | Slice | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Read plan and what Premium unlocks | yes: `entitlements.get` | partial | - | open | M1 | only as refusal sentences |
| Sign in or out of Videorc | yes: `account.auth.*`, `account.sign_out` | none | - | never | - |  |
| Billing and Premium purchase | - (website) | none | - | never | - |  |
| Account deletion | - (website) | none | - | never | - |  |
| Read the app version and whether an update waits | - (local updater) | none | - | read | M1 |  |
| Check for or install an update | - (local updater) | none | - | never | - | restarts the app |
| Read OS permission state | - (OS) | none | - | read | M1 |  |
| Grant OS permissions | - (OS) | none | - | never | - |  |
| Cloud AI consent | - (UI:aiConsent) | none | - | never | - | consent is the streamer's |
| Usage stats opt-in | yes: `usageStats.set` | none | - | never | - | consent |
| Remote control, Stream Deck token, Phone remote pairing | yes: `remote.control.*`, `remote.lan.*` | none | - | never | - |  |
| Agents: turn on, connect, remove agents | yes: `agents.*` | none | - | never | - | an agent never grants itself power |
| Read the agents Activity log | yes: `agents.activity.list` | none | - | read | M1 | own rows only |
| Export a support bundle | yes: `diagnostics.supportBundle.export` | none | - | never | - | logs leave with it |
| Import from OBS | yes: `obs.read`, `obs.readStreamKey` | none | - | never | - | reads stream keys |

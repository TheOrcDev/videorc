# GPUI parity audit, 2026-11-28 (S5.0)

Every macOS line of [parity.md](parity.md) that was still unticked on `origin/main` `0a840ec05` (565 of 1,496) was read against the GPUI code: the Electron source each line names, and the GPUI screen, the app-core view-model and the kit component that should draw it. **This reads code only.** It ticks nothing: a tick needs the by-eye, keyboard, screen-reader and smoke proof the parity list describes. It tells the screen lanes where GPUI already has a control (so the proof can run), where it has part of it, and where it has none.

On **2026-11-30** this audit was synced against `origin/main` `e3930fbb8` plus `P613` (Images drag-reorder and inline rename): 62 lines that have since been built (60 already ticked `[x]` on macOS in [parity.md](parity.md), plus `P613` and `P985`) were removed from the gaps table below, `P946` and `P988` moved from `missing` to `partial` after `#2743`, `P1021` and `P1453` were narrowed to their remaining sub-gaps, and three genuinely partial/missing unticked lines exposed by the OS and X category parity sweeps (`P1551`, `P1559`, `P1562`) were added.

- **present** (511 of the 572 tracked lines, including `P1560` to `P1566`): GPUI draws the control with the same words and behaviour (most already ticked `[x]` on macOS in [parity.md](parity.md); remaining unticked ones wait for proof). Not listed below.
- **partial** (33) and **missing** (28): listed below with the file that holds what exists and what is different or absent (61 lines total).
- **removed** (0): none; Electron removed no control that had a line.

Line numbers in the evidence column are approximate where marked with `~`; the file is the anchor.

## By section

| Section | Present | Partial | Missing |
| --- | ---: | ---: | ---: |
| Studio ⌘1 and Sources ⌘2 › Session runtime alert (session-runtime-alert.tsx) | 3 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Watchdog alert card (watchdog-alert-card.tsx) | 7 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Cloud resume notice (cloud-resume-notice.tsx + CloudResumeSlot) | 5 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Chat in Studio (studio-chat.tsx) | 12 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Quick settings (quick-settings.tsx) | 9 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Camera background popover (opened from Camera row) | 7 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Source switch status (source-switch-status.tsx) | 4 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Takeover section (session-panel.tsx TakeoverSection) | 3 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Scene dialogs (scene-dialogs.tsx, scene-picker-dialog.tsx) | 16 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Scene on stream fields (scene-on-stream.tsx) | 11 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Screen privacy control (screen-privacy-control.tsx) | 4 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Soundboard (soundboard-section.tsx) | 7 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Room sounds and room audio routing (room-sounds.tsx, room-audio-routing.tsx) | 9 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Scene ⋯ menu and dialogs (components/scene/scene-dialogs.tsx) | 17 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Add scene / Change screen picker (components/scene/scene-picker-dialog.tsx) | 13 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Canvas / freeform stage editor (components/scene/scene-stage.tsx) | 30 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Inspector, source / placement / transforms (components/tabs/layout-tab.tsx, source-transform-fields.tsx, screen-*) | 13 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Camera inspector, placement / lens / mask (layout-tab.tsx CameraInspector) | 18 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Camera Background (components/camera-background/*) | 15 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Overlay item inspector (layout-tab.tsx) | 7 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Banners (components/scene/banner-inspector.tsx, banners-section.tsx, banner-*) | 19 | 0 | 1 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Shortcuts, follow app, Studio scenes section | 4 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › YouTube consent dialog (destination-card.tsx) | 4 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Category combobox (category-combobox.tsx) | 5 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Thumbnail field (thumbnail-field.tsx) | 6 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Chat command dialog (chat-command-dialog.tsx) | 6 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Upcoming view (scheduled-streams.tsx) | 19 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Schedule dialog (schedule-stream-dialog.tsx) | 1 | 6 | 10 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Discord view (discord-section.tsx) | 19 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › X live categories and edit (P1560 to P1566) | 6 | 0 | 1 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - stats bar (stats-bar.tsx) | 6 | 1 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - panes and shortcuts (stream-manager.tsx) | 2 | 2 | 1 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - chat pane filters and list (chat-pane.tsx) | 4 | 7 | 3 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - composer (chat-pane.tsx Composer) | 3 | 4 | 5 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - activity pane (activity-pane.tsx) | 6 | 1 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sidekick pane and cards | 6 | 4 | 7 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - status bar (stream-manager-status-bar.tsx) | 15 | 1 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sounds popover (sounds-popover.tsx) | 3 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Notes window (notes-window.tsx) | 12 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Avatar onboarding dialog (buddy-onboarding.tsx, copy in lib/buddy-onboarding-copy.ts) | 17 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Alive creator (buddy-pet-creator.tsx) | 17 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Co-host pane (Stream Manager; cohost-pane.tsx, cohost-*.tsx) | 21 | 4 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library: player, markers and cloud markers (media/*, session-markers-dialog.tsx, cloud-markers-dialog.tsx) | 12 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library → Cloud (library-cloud-recordings.tsx, library-cloud-iso.tsx, library-cloud-archive.tsx) | 11 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Cloud clips (tabs/cloud-clips-section.tsx; rendered on the Output page, not Library) | 3 | 0 | 0 |
| Dialogs › Global dialogs (not owned by one page) | 20 | 1 | 0 |
| OS › OS integration: macOS menu bar (app-menu.ts) | 15 | 0 | 0 |
| OS › OS integration: dock, lifecycle, deep links, single instance | 9 | 0 | 0 |
| OS › OS integration: global shortcuts | 12 | 0 | 0 |
| OS › OS integration: permissions, camera, power, protection, windows, updates, notifications | 18 | 2 | 0 |

## The lines that are not fully there

### Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Banners (components/scene/banner-inspector.tsx, banners-section.tsx, banner-*)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P604 | HTML overlay status line | missing | apps/videorc/src/screens/scene/banners.rs:238-239 (comment: waits for HTML overlay statuses); app-core editor/ | The core computes the line (Loading the page…, stopped, network blocked) but the banner inspector never reads statuses or draws it (awaits videorc-page-host). |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Schedule dialog (schedule-stream-dialog.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P861 | "YouTube channel"/"X account" select | partial | apps/videorc/src/screens/destinations/schedule.rs:142-172 | Account select present and locked when editing, but label is 'Channel'/'Account', not 'YouTube channel'/'X account' |
| P862 | "Sign in to … first." + "Open Setup" | missing | apps/videorc/src/screens/destinations/schedule.rs:134-141 | No 'Sign in to ... first.' / Open Setup state when no account |
| P863 | Title / Description / Privacy (YouTube) | partial | apps/videorc/src/screens/destinations/schedule.rs:175-188 | Title and Description only; no Privacy (YouTube); privacy hard-coded public at :282 |
| P864 | "Date and time" (datetime-local) + summary | partial | apps/videorc/src/screens/destinations/schedule.rs:189-195 | Plain text input (YYYY-MM-DDTHH:MM), not a datetime picker; no summary |
| P865 | "Planned end" | missing | apps/videorc/src/screens/destinations/schedule.rs:189 | No Planned end field |
| P866 | "Time zone" picker ("Search time zones…", "No time zones found.") | missing | apps/videorc/src/screens/destinations/schedule.rs:63 | No time zone picker; zone hard-coded Etc/UTC |
| P867 | "This time happens twice" select | missing | apps/videorc/src/screens/destinations/schedule.rs:189 | No DST ambiguity select |
| P868 | "Keep replay available" switch | missing | apps/videorc/src/screens/destinations/schedule.rs:189 | No Keep replay available switch |
| P869 | "Made for kids" select | missing | apps/videorc/src/screens/destinations/schedule.rs:282 | No Made for kids select; hard-coded false |
| P870 | Thumbnail field | missing | apps/videorc/src/screens/destinations/schedule.rs:189 | No thumbnail field in the schedule dialog |
| P871 | "Event created." + "Open event on {platform}" | missing | apps/videorc/src/screens/destinations/schedule.rs:293 | Success just closes the dialog; no Event created. / Open event link |
| P872 | "This event changed while you were editing" + "Reload latest changes" | missing | apps/videorc/src/screens/destinations/schedule.rs:298 | No revision-conflict alert or Reload latest changes |
| P873 | Error / capability warning alerts | partial | apps/videorc/src/screens/destinations/schedule.rs:201 | Save error line shown; no capability warning alerts |
| P874 | "Cancel" / "Save draft" | partial | apps/videorc/src/screens/destinations/schedule.rs:227 | Cancel present; no Save draft |
| P875 | "Schedule on {platform}" / "Update {noun}" + ⌘↵ | partial | apps/videorc/src/screens/destinations/schedule.rs:209,239 | Schedule on / Update labels present; no Cmd+Enter shortcut or kbd hint |
| P876 | Dialog "Discard changes?" ("Keep editing"/"Discard changes") | missing | apps/videorc/src/screens/destinations/schedule.rs:216 | Escape/Cancel closes immediately; no Discard changes? guard |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › X live categories and edit (P1560 to P1566)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1562 | Category select in Go Live and Schedule dialogs (X) | partial | apps/videorc/src/screens/go_live/mod.rs; apps/videorc/src/screens/destinations/schedule.rs | Go Live X Category select is wired and proven on macOS; Schedule dialog X Category in schedule.rs remains for #2651. |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - chat pane filters and list (chat-pane.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P957 | Platform filter "All" + per-platform icon chips ("Only {platform}") | partial | apps/videorc/src/screens/stream_manager/chat.rs:1093-1127 | All + per-platform mark chips (>=2 platforms) exist; 'Only {platform}' tooltip (pane::only_platform) is never used |
| P958 | "Questions" / "Mentions" toggles | partial | apps/videorc/src/screens/stream_manager/chat.rs:1062-1091 | Mentions toggle works; Questions chip only shows while already on (pane doesn't read Sidekick's open questions), so it can't be turned on |
| P960 | "Search chat…" (⌘F chip; Esc clears) | partial | apps/videorc/src/screens/stream_manager/chat.rs:1152-1166 | Search input, 'Search chat…' and cmd-F chip present; Esc-to-clear not wired |
| P961 | "Chat on stream" switch | partial | apps/videorc/src/screens/stream_manager/chat.rs:998-1000,1174-1191 | Switch with 'Chat on stream' label exists but only stores local state; not wired to the chat overlay (studio/chat_overlay.rs unused here) |
| P963 | Chat command failure rows + "Dismiss" | missing | crates/videorc-app-core/src/livestream/chat_commands.rs:129 | Only the failure-list logic exists in core; no failure rows or Dismiss in the chat pane |
| P965 | Off-air/empty: "Start a livestream to see chat here." / "Chat is connected…" | partial | apps/videorc/src/screens/stream_manager/chat.rs:1392-1406 | 'Start a livestream to see chat here.' shown; 'Chat is connected…' and 'No destination…' copy constants are never used by the pane |
| P966 | Row keys ↑/↓ Home End, R reply, C copy, ⇧⌫ remove, Esc composer | missing | apps/videorc/src/screens/stream_manager/rows.rs | No roving row focus or keys (arrows, Home/End, R, C, Shift+Backspace, Esc) in chat rows; only the Sidekick list has keys |
| P967 | Row ⋯: "Show on stream"/"Take off stream", "Reply", "About {name}", "Open/Copy link", "Cop | partial | apps/videorc/src/screens/stream_manager/rows.rs:83-117 | Menu items/labels come from row_menu; Reply, Open link, Copy link and Copy handlers are no-ops (only Highlight and Remove act) |
| P968 | Right-click person menu: "About {name}", "Same person as…" (X disabled), "Mark as bot" | partial | apps/videorc/src/screens/stream_manager/rows.rs:131-143 | Right-click menu with About/Same person as…/Mark as bot (X disabled) drawn, but every item's on_select is a no-op |
| P969 | "Mark as bot" toast + "Undo" | missing | apps/videorc/src/screens/stream_manager/rows.rs:36 | Mark as bot does nothing, so no toast or Undo |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - activity pane (activity-pane.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P988 | Row ⋯: "Show on stream"/"Take off stream", "Thank in chat", "Reconnect Twitch", "Copy" | partial | apps/videorc/src/screens/stream_manager/activity.rs; crates/videorc-app-core/src/stream_manager/activity.rs | Show on stream/Take off stream (with On stream badge), Reconnect Twitch, Copy, icons, thank_you_draft, and ActivityEvent::PrefillChat are wired and proven; subscribing ActivityEvent::PrefillChat into ChatPane composer in stream_manager/window.rs remains for #2647. |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - status bar (stream-manager-status-bar.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1021 | ⋯ "More Stream Manager actions" (Narrow): hints, Hide screen, Highlight position, Keep on  | partial | apps/videorc/src/screens/stream_manager/status.rs:344-407 | #2743 wired Chat commands…, Open Preview, and Highlight position; hints, Notifications (n), and 'Show or hide stats' still remain outside the Narrow More menu. |

### Dialogs › Global dialogs (not owned by one page)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1453 | Native main-process dialogs | partial | apps/videorc/src/screens/images_sounds/images.rs:430 (HTML banner file pick via prompt_for_paths); apps/videorc/src/platform/windows/ (#2701) | Windows 11 required dialog landed in #2701; HTML banner picker still takes a single .html file only (directories: false; folder import awaits videorc-page-host). |

## Lines added by S5.0 (P1560 to P1566)

X's live categories and the live edit: GPUI has `screens/destinations/x_details.rs` (the Category select, accessible name "X category"), `screens/destinations/x_live.rs` ("Update X"), and `screens/go_live/mod.rs` (Go Live X Category select) over `app-core/livestream/x_categories.rs` and `x_live_edit.rs`. `P1560`, `P1561`, `P1563`, `P1564`, `P1565`, and `P1566` are built and proven on macOS; `P1562` is narrowed to `partial` above (Go Live half proven; Schedule dialog half in `schedule.rs` remains for #2651).

## Re-audited on 2026-11-29 (partial to present)

Five OS lines this audit listed as partial were read again on `origin/main` `182756d13` (lane G1k7e, `briefs/windows-phase4-gaps.md`) and moved to **present** (and have since been proven on macOS in `#2750`). A sixth line (`P1559`, Aux-window key forwarding) had its Window menu Captions entry fixed there, but live macOS testing in `#2751` exposed a remaining Stream Manager close bug, so `P1559` is tracked as `partial` above under `#2647`:

| # | Control | Was missing | In GPUI now |
| --- | --- | --- | --- |
| P1519 | `videorc://buddy`, `videorc://buddy/library?alive=<id>` | nothing subscribed to the link's `ShowBuddy` effect | apps/videorc/src/main.rs:547 (`deep_links.effects()`), :1339-1341 (`LinkEffect::ShowBuddy` to `shell.show_buddy_link`); apps/videorc/src/app/shell.rs:744-754 (opens the Avatar page, `show_from_link(open_creator)`) |
| P1523 | "The Videorc window stopped working" ("Reload" / "Quit Videorc") | the dialog and its repeated-crash trigger | **GPUI form: S4.M2 crash notice (no renderer process)**, coordinator 2026-11-29: apps/videorc/src/main.rs:212-224 (panic hook, `take_unnotified_app_crash` on the next launch); crates/videorc-app-core/src/notices/sources/app.rs:24-25 ("Videorc quit unexpectedly"), #2619. See the note under P1523 in parity.md |
| P1530 | "Turn system audio on or off" | the `systemAudioTarget` guard and its refusal toast | apps/videorc/src/app/hotkeys.rs:132-144 (`system_audio_target`; else `system_audio_key_refusal` posted as a notice) |
| P1536 | Registration toasts ("Global shortcuts don't work here", "Global shortcuts didn't register") | the notice only reached the log | apps/videorc/src/app/hotkeys.rs:338-343 (the notice is sent); apps/videorc/src/screens/notifications/mod.rs:212-221 (published as `global_shortcuts_problem`, resolved when registration recovers) |
| P1510 | Text context menu | no right-click Cut / Copy / Paste / Select All on text fields, no spelling items | crates/videorc-kit/src/input.rs:284-296 (a right-click focuses the field and `context_menu::attach` opens `build_text_menu`), :406-422 and the `text_menu` module at :524 (spelling at the caret or the one selected word: up to five guesses, or No Guesses Found); apps/videorc/src/main.rs:572 (macOS spelling through NSSpellChecker), #2623 synced from videorc-ui#112. Windows and Linux show the menu without spelling items |

## Re-audited on 2026-11-30 (sync against `origin/main` `e3930fbb8` + `P613`)

Synced after the screen, dialog, destination, room, stage, and OS parity waves (`#2668` to `#2752`) plus `P613` (Images drag-reorder and inline rename):

- Removed 62 built rows (60 already ticked `[x]` on macOS in [parity.md](parity.md), plus `P613` and `P985` built in `#2743`): `P267`, `P347`, `P356`, `P518`, `P533`, `P576`, `P588`, `P612`, `P613`, `P614`, `P754`, `P758`, `P809`, `P811`, `P812`, `P841`, `P843`, `P844`, `P845`, `P849`, `P850`, `P851`, `P852`, `P853`, `P854`, `P855`, `P856`, `P857`, `P858`, `P859`, `P879`, `P881`, `P884`, `P893`, `P894`, `P895`, `P947`, `P951`, `P985`, `P986`, `P987`, `P989`, `P1007`, `P1009`, `P1016`, `P1018`, `P1019`, `P1038`, `P1040`, `P1362`, `P1364`, `P1367`, `P1368`, `P1369`, `P1371`, `P1372`, `P1373`, `P1374`, `P1433`, `P1445`, `P1446`, `P1506`.
- Upgraded `P946` and `P988` from `missing` to `partial` (partially wired in `#2743`), and narrowed `P1021` (`#2743`) and `P1453` (`#2701`).
- Added three unticked genuine gaps exposed during live sweeps: `P1551` (`partial`), `P1559` (`partial`), and `P1562` (`missing`).
- Co-host live sweep (`P1256` to `P1280`): proved 21 rows on macOS and exposed four `#2647`-owned `cohost.rs` / `cohost_list.rs` gaps (`P1259`, `P1261`, `P1262`, `P1268`), now listed as `partial` above.
- Stream Manager Sounds popover (`P1023`, `P1024`, `P1025`) moved from `partial` to `present` and proven on macOS alongside Studio Soundboard (`P341` to `P346`, completing `Studio ⌘1 and Sources ⌘2` at 303/303) and `#2651` `DropdownMenu` per-item focus (`videorc-ui#119`, `videorc-ui#123`).
- Stream Manager Sidekick cards, composer, panes, OS window fixes, and Co-host accessibility (`feat/gpui-stream-manager-cards-composer`, superseding `#2647`): built and proven on macOS (39 rows ticked `[x]`, removing 29 audit rows: `P952`, `P954`, `P956`, `P972` to `P974`, `P976` to `P980`, `P982`, `P992` to `P1000`, `P1003`, `P1006`, `P1259`, `P1261`, `P1262`, `P1268`, `P1551`, and `P1559`). This completes `Avatar, Sidekick, Images, Sounds, Library & Settings` at 379/379 (100%) and lifts macOS `OS` to 54/55 (98.2%). `P1004` ("Let {name} post as you?" posting-consent dialog) remains unticked pending a dedicated modal sweep.
- Go Live X Category (`P1562` Go Live half), Stream Manager `stats.rs` (`P946`, `P949`, plus `P945` ON AIR/Recording and `StatsView::apply_history`), and `activity.rs` (`P988` Show on stream/Take off stream + `thank_you_draft` + `ActivityEvent::PrefillChat`, `P985` narrow trigger polish): `P946` and `P949` are proven `[x]` on macOS and removed from the gaps table; `P1562` narrowed from `missing` to `partial` (Schedule dialog half remains in `schedule.rs` for `#2651`); `P988` narrowed to its 2-line `ActivityEvent::PrefillChat` subscription in `stream_manager/window.rs` (`#2647`).

## P1557: the Windows pilot gating is not ported, on purpose (2026-11-29)

Electron gates its Windows alpha with a pilot feed, `https://www.videorc.com/api/updates/windows-pilot/` (`apps/desktop/src/main/windows-pilot-update.ts`), probed with a signed-in account's grant or pinned by an operator's token. That feed serves **Electron's** installer, under the same file name (`Videorc-<v>-win-x64.exe`) and publisher as the GPUI app's. The GPUI app never reads Electron's feeds (plan 220 P5-D6, `crates/videorc-updater/src/second_feed.rs`), so its Windows updater no longer probes or pins that feed (`apps/videorc/src/app/update_feed.rs`, `win::start`, with the guard test `never_electrons_pilot_feed`). Wired, it would install Electron over the GPUI app as soon as Electron's pilot ran a higher version. P1557's pilot half stays open until the owner decides whether the GPUI app gets a pilot channel of its own (a web route first). The port in `crates/videorc-updater/src/windows_pilot.rs` and its tests stay for that.

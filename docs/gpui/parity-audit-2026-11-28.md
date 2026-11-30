# GPUI parity audit, 2026-11-28 (S5.0)

Every macOS line of [parity.md](parity.md) that was still unticked on `origin/main` `0a840ec05` (565 of 1,496) was read against the GPUI code: the Electron source each line names, and the GPUI screen, the app-core view-model and the kit component that should draw it. **This reads code only.** It ticks nothing: a tick needs the by-eye, keyboard, screen-reader and smoke proof the parity list describes. It tells the screen lanes where GPUI already has a control (so the proof can run), where it has part of it, and where it has none.

On **2026-11-30** this audit was synced against `origin/main` `e3930fbb8` plus `P613` (Images drag-reorder and inline rename): 62 lines that have since been built (60 already ticked `[x]` on macOS in [parity.md](parity.md), plus `P613` and `P985`) were removed from the gaps table below, `P946` and `P988` moved from `missing` to `partial` after `#2743`, `P1021` and `P1453` were narrowed to their remaining sub-gaps, and three genuinely partial/missing unticked lines exposed by the OS and X category parity sweeps (`P1551`, `P1559`, `P1562`) were added.

- **present** (508 of the 572 tracked lines, including `P1560` to `P1566`): GPUI draws the control with the same words and behaviour (most already ticked `[x]` on macOS in [parity.md](parity.md); remaining unticked ones wait for proof). Not listed below.
- **partial** (36) and **missing** (28): listed below with the file that holds what exists and what is different or absent (64 lines total).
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
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sounds popover (sounds-popover.tsx) | 0 | 3 | 0 |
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
| P1562 | Category select in Go Live and Schedule dialogs (X) | missing | apps/videorc/src/screens/go_live/mod.rs; apps/videorc/src/screens/destinations/schedule.rs | X category select is drawn on Destinations (x_details.rs) but not wired into Go Live or Schedule dialogs yet (#2651). |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - stats bar (stats-bar.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P946 | Watchdog alert chip + hover card (fix relayed to Studio) | partial | apps/videorc/src/screens/stream_manager/stats.rs:344-410 | Watchdog alert chip and hover card added in #2743, but the fix action is not relayed to Studio yet. |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - panes and shortcuts (stream-manager.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P952 | Below-Wide tabs "Chat" / "Activity" / "Sidekick" | partial | apps/videorc/src/screens/stream_manager/panes.rs:90 (Panes::pick), layout.rs:105 | Pane selection logic exists but no Chat/Activity/Sidekick tab strip is rendered below Wide |
| P954 | Tab unseen badge (count, "99+", "New"), status dot, "On stream" dot | missing | apps/videorc/src/screens/stream_manager/layout.rs:142 | unseen_badge/sidekick_dot helpers exist but are not used; tabs at window.rs:1008 carry no badge or dots |
| P956 | Auto-reveal Sidekick pane on new card | partial | apps/videorc/src/screens/stream_manager/panes.rs:124,142 | Panes::cards/cards_settled logic exists and is tested, but window.rs never calls it |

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

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - composer (chat-pane.tsx Composer)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P972 | Mode tag ("Local · current session", "Sidekick", "All chats", "Local") | missing | apps/videorc/src/screens/stream_manager/chat.rs:1492-1573 | No mode tag ('Local · current session'/'Sidekick'/'All chats'/'Local') in the composer |
| P973 | Message input ("Message, /marker [title] or /clip…") | partial | apps/videorc/src/screens/stream_manager/chat.rs:1511-1515,911-943 | Input with Electron placeholders and Enter-to-send exist; local commands (/marker, /clip, /hide…) are not run, text just goes to chat |
| P974 | Character counter (n/max, marker n/120) | partial | apps/videorc/src/screens/stream_manager/chat.rs:1516-1524 | n/max counter shown; no marker n/120 limit and no over-limit icon |
| P976 | Completions: /hide, /show, /marker, /clip, /clip 60, /banner, /sound, /buddy, /help, !comm | partial | apps/videorc/src/screens/stream_manager/chat.rs:1543-1571; crates/videorc-app-core/src/stream_manager/completi | Slash completions list present; named !commands missing (only bare '!'), 'Edit chat commands…' does nothing (chat.rs:892) |
| P977 | Marker voice status line | missing | apps/videorc/src/screens/stream_manager/chat.rs | No marker voice status line |
| P978 | Notice line + "Undo" (marker) | missing | apps/videorc/src/screens/stream_manager/chat.rs | No notice line or marker Undo in the composer |
| P979 | "Sidekick's draft. Enter sends it." | missing | apps/videorc/src/screens/stream_manager/chat.rs:957-962 | prefill() puts the draft in, but no "Sidekick's draft. Enter sends it." hint |
| P980 | Destination status + "Retry" | partial | apps/videorc/src/screens/stream_manager/chat.rs:1346-1355 | Destination notes line (e.g. 'X read-only') exists; no failed-send status or Retry |
| P982 | "Sending…" delivery badge | missing | apps/videorc/src/screens/stream_manager/rows.rs | No 'Sending…' delivery badge on rows |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - activity pane (activity-pane.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P988 | Row ⋯: "Show on stream"/"Take off stream", "Thank in chat", "Reconnect Twitch", "Copy" | partial | apps/videorc/src/screens/stream_manager/activity.rs:320-395 | Menu added in #2743 with Copy and Reconnect Twitch wired; Show on stream and Thank in chat remain no-ops. |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sidekick pane and cards

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P992 | "N waiting" + polite announcement | partial | apps/videorc/src/screens/stream_manager/sidekick.rs:363-383 | 'N waiting' shown (count>1), no polite announcement, and no card bodies to wait on |
| P993 | Card keys Enter primary; Esc/⌫/Del decline; 1–3 choose | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:1-6 | Card bodies not drawn so no Enter/Esc/Backspace/1-3 card keys; only the triage list has its own keys (cohost.rs:105-114) |
| P994 | "Which comment did you mean?" chooser + "Cancel" | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:1-6 | No 'Which comment did you mean?' chooser |
| P995 | "Show this comment on stream?" / "Remember this?" ("Show"/"Save"/"Yes", "Cancel") | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:1-6 | No 'Show this comment on stream?' / 'Remember this?' cards |
| P996 | "Remove {author}'s message from {platform}?" ("Remove"/"Remove now", "Cancel", timer) | partial | apps/videorc/src/screens/stream_manager/cohost_list.rs:696-721; apps/videorc/src/screens/stream_manager/chat.r | Flag rows have Remove from chat with 3 s Undo toast; no 'Remove {author}'s message from {platform}?' card with timer, Remove now or Cancel |
| P997 | "{name} wants to post" ("Send"/"Dismiss") | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:180-190 | Proposed utterances are counted only; no '{name} wants to post' card with Send/Dismiss |
| P998 | "{name}'s milestone" ("Show on stream") | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:1-6 | No '{name}'s milestone' card with Show on stream |
| P999 | "Linked A and B" ("Undo"/"Keep") | missing | apps/videorc/src/screens/stream_manager/sidekick.rs:1-6 | No 'Linked A and B' card with Undo/Keep |
| P1000 | "Reconnect {platform} to let Sidekick remove messages." + "Reconnect" | missing | apps/videorc/src/screens/stream_manager/sidekick.rs | No 'Reconnect {platform} to let Sidekick remove messages.' row |
| P1003 | Behaviour chips ("What {name} says") | partial | apps/videorc/src/screens/stream_manager/sidekick.rs:412-420 | Behaviour chips drawn as plain badges; clicking doesn't open that behaviour's settings |
| P1006 | Person card: popover/"About {name}" dialog (<640 px), "View Premium", Forget dialogs | partial | apps/videorc/src/screens/stream_manager/rows.rs:131-143; apps/videorc/src/screens/sidekick/community.rs:259 | Person card/Forget dialogs exist on the Sidekick page, but Stream Manager hosts none: About {name} is a no-op, no popover/narrow dialog |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - status bar (stream-manager-status-bar.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1021 | ⋯ "More Stream Manager actions" (Narrow): hints, Hide screen, Highlight position, Keep on  | partial | apps/videorc/src/screens/stream_manager/status.rs:344-407 | #2743 wired Chat commands…, Open Preview, and Highlight position; hints, Notifications (n), and 'Show or hide stats' still remain outside the Narrow More menu. |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sounds popover (sounds-popover.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1023 | "Sounds" header + Stop all | partial | apps/videorc/src/screens/stream_manager/status.rs:468-470 | 'Stop all sounds' menu item, no 'Sounds' header and wording differs from 'Stop all' |
| P1024 | Sound pads (4 per row) | partial | apps/videorc/src/screens/stream_manager/status.rs:460-467 | Each sound is a menu row that plays it, not a 4-per-row pad grid; no stop-on-press |
| P1025 | "Loading sounds…" / "No sounds yet. Add them in Sounds." | partial | apps/videorc/src/screens/stream_manager/status.rs:451-457 | 'Loading sounds…' matches; empty state is disabled 'Import sounds in Sounds' not 'No sounds yet. Add them in Sounds.' |

### Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Co-host pane (Stream Manager; cohost-pane.tsx, cohost-*.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1259 | Status pill (tooltip, unread badge) | partial | apps/videorc/src/screens/stream_manager/cohost_list.rs:158-188 | `#cohost-status` pill is a plain `div` with `.aria_label(...)` and no `.role(...)`, no `track_focus`, and no `.tab_stop(true)`, so it is invisible to AccessKit and unreachable by Tab, with no separate unread badge node (#2647). |
| P1261 | "Sidekick questions and flags" list (↑/↓ select) | partial | apps/videorc/src/screens/stream_manager/cohost.rs:186; apps/videorc/src/screens/stream_manager/cohost_list.rs:444-457,556-681 | `↑`/`↓` selection works after `⌘J`, but `list_focus` lacks `.tab_stop(true)` (Tab skips the list), `#cohost-list` has `.aria_label(...)` with no `.role(...)` (invisible in AccessKit), and question/flag rows have no `.aria_label(...)` or AccessKit text nodes (#2647). |
| P1262 | Question badges "On topic" / "Answered from About you" / "Talking about this" | partial | apps/videorc/src/screens/stream_manager/cohost_list.rs:536-540 | `"On topic"`, `"Talking about this"`, and `"On stream"` badges appear in AccessKit, but the `"Answered from About you"` icon `div` has `.aria_label(...)` with no `.role(...)`, so it is invisible in AccessKit (#2647). |
| P1268 | Remove from chat (Shift+Backspace) | partial | apps/videorc/src/screens/stream_manager/cohost_list.rs:759 | `Shift+Backspace` binding works, but the button renders `ShortcutKeys::keystrokes(REMOVE_FLAGGED_KEY)` with Electron syntax `"Shift+Backspace"` instead of `"shift-backspace"`, visibly printing raw `shift+backspace` in the keycap chip instead of `⇧⌫` (#2647). |

### Dialogs › Global dialogs (not owned by one page)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1453 | Native main-process dialogs | partial | apps/videorc/src/screens/images_sounds/images.rs:430 (HTML banner file pick via prompt_for_paths); apps/videorc/src/platform/windows/ (#2701) | Windows 11 required dialog landed in #2701; HTML banner picker still takes a single .html file only (directories: false; folder import awaits videorc-page-host). |

### OS › OS integration: permissions, camera, power, protection, windows, updates, notifications

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1551 | Stream Manager per-screen frames | partial | apps/videorc/src/screens/stream_manager/frame.rs:157-204 | Per-screen frame persistence logic exists, but manual move/close does not save `screenFrames` back to disk yet (#2647). |
| P1559 | Aux-window key forwarding | partial | apps/videorc/src/screens/stream_manager/window.rs:103 | Captions, Notes, and Preview aux-window toggle forwarding works, but synchronous `ToggleStreamManager` from an active Stream Manager window fails to close it (#2647). |

## Lines added by S5.0 (P1560 to P1566)

X's live categories and the live edit: GPUI has `screens/destinations/x_details.rs` (the Category select, accessible name "X category") and `screens/destinations/x_live.rs` ("Update X") over `app-core/livestream/x_categories.rs` and `x_live_edit.rs`. `P1560`, `P1561`, `P1563`, `P1564`, `P1565`, and `P1566` are built and proven on macOS; `P1562` (Go Live and Schedule dialogs) is listed as `missing` above (#2651).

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

## P1557: the Windows pilot gating is not ported, on purpose (2026-11-29)

Electron gates its Windows alpha with a pilot feed, `https://www.videorc.com/api/updates/windows-pilot/` (`apps/desktop/src/main/windows-pilot-update.ts`), probed with a signed-in account's grant or pinned by an operator's token. That feed serves **Electron's** installer, under the same file name (`Videorc-<v>-win-x64.exe`) and publisher as the GPUI app's. The GPUI app never reads Electron's feeds (plan 220 P5-D6, `crates/videorc-updater/src/second_feed.rs`), so its Windows updater no longer probes or pins that feed (`apps/videorc/src/app/update_feed.rs`, `win::start`, with the guard test `never_electrons_pilot_feed`). Wired, it would install Electron over the GPUI app as soon as Electron's pilot ran a higher version. P1557's pilot half stays open until the owner decides whether the GPUI app gets a pilot channel of its own (a web route first). The port in `crates/videorc-updater/src/windows_pilot.rs` and its tests stay for that.

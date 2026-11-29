# GPUI parity audit, 2026-11-28 (S5.0)

Every macOS line of [parity.md](parity.md) that was still unticked on `origin/main` `0a840ec05` (565 of 1,496) was read against the GPUI code: the Electron source each line names, and the GPUI screen, the app-core view-model and the kit component that should draw it. **This reads code only.** It ticks nothing: a tick needs the by-eye, keyboard, screen-reader and smoke proof the parity list describes. It tells the screen lanes where GPUI already has a control (so the proof can run), where it has part of it, and where it has none.

- **present** (446, six of them re-audited on 2026-11-29, see the end): GPUI draws the control with the same words and behaviour; the line waits for its proof. Not listed below.
- **partial** (73) and **missing** (46): listed below with the file that holds what exists and what is different or absent.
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
| Studio ⌘1 and Sources ⌘2 › Source switch status (source-switch-status.tsx) | 3 | 1 | 0 |
| Studio ⌘1 and Sources ⌘2 › Takeover section (session-panel.tsx TakeoverSection) | 3 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Scene dialogs (scene-dialogs.tsx, scene-picker-dialog.tsx) | 16 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Scene on stream fields (scene-on-stream.tsx) | 11 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Screen privacy control (screen-privacy-control.tsx) | 4 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Soundboard (soundboard-section.tsx) | 7 | 0 | 0 |
| Studio ⌘1 and Sources ⌘2 › Room sounds and room audio routing (room-sounds.tsx, room-audio-routing.tsx) | 7 | 2 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Scene ⋯ menu and dialogs (components/scene/scene-dialogs.tsx) | 17 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Add scene / Change screen picker (components/scene/scene-picker-dialog.tsx) | 13 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Canvas / freeform stage editor (components/scene/scene-stage.tsx) | 28 | 2 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Inspector, source / placement / transforms (components/tabs/layout-tab.tsx, source-transform-fields.tsx, screen-*) | 13 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Camera inspector, placement / lens / mask (layout-tab.tsx CameraInspector) | 18 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Camera Background (components/camera-background/*) | 13 | 1 | 1 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Overlay item inspector (layout-tab.tsx) | 7 | 0 | 0 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Banners (components/scene/banner-inspector.tsx, banners-section.tsx, banner-*) | 16 | 3 | 1 |
| Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Shortcuts, follow app, Studio scenes section | 4 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › YouTube consent dialog (destination-card.tsx) | 4 | 0 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Category combobox (category-combobox.tsx) | 4 | 1 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Thumbnail field (thumbnail-field.tsx) | 5 | 1 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Chat command dialog (chat-command-dialog.tsx) | 3 | 2 | 1 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Upcoming view (scheduled-streams.tsx) | 4 | 6 | 9 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Schedule dialog (schedule-stream-dialog.tsx) | 1 | 6 | 10 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Discord view (discord-section.tsx) | 13 | 2 | 4 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - stats bar (stats-bar.tsx) | 4 | 2 | 1 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - panes and shortcuts (stream-manager.tsx) | 2 | 2 | 1 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - chat pane filters and list (chat-pane.tsx) | 4 | 7 | 3 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - composer (chat-pane.tsx Composer) | 3 | 4 | 5 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - activity pane (activity-pane.tsx) | 2 | 2 | 3 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sidekick pane and cards | 6 | 4 | 7 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - status bar (stream-manager-status-bar.tsx) | 10 | 6 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sounds popover (sounds-popover.tsx) | 0 | 3 | 0 |
| Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Notes window (notes-window.tsx) | 10 | 2 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Avatar onboarding dialog (buddy-onboarding.tsx, copy in lib/buddy-onboarding-copy.ts) | 17 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Alive creator (buddy-pet-creator.tsx) | 17 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Co-host pane (Stream Manager; cohost-pane.tsx, cohost-*.tsx) | 25 | 0 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library: player, markers and cloud markers (media/*, session-markers-dialog.tsx, cloud-markers-dialog.tsx) | 11 | 1 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library → Cloud (library-cloud-recordings.tsx, library-cloud-iso.tsx, library-cloud-archive.tsx) | 3 | 8 | 0 |
| Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Cloud clips (tabs/cloud-clips-section.tsx; rendered on the Output page, not Library) | 3 | 0 | 0 |
| Dialogs › Global dialogs (not owned by one page) | 17 | 4 | 0 |
| OS › OS integration: macOS menu bar (app-menu.ts) | 14 | 1 | 0 |
| OS › OS integration: dock, lifecycle, deep links, single instance | 9 | 0 | 0 |
| OS › OS integration: global shortcuts | 12 | 0 | 0 |
| OS › OS integration: permissions, camera, power, protection, windows, updates, notifications | 20 | 0 | 0 |

## The lines that are not fully there

### Studio ⌘1 and Sources ⌘2 › Source switch status (source-switch-status.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P267 | "Check again" | partial | apps/videorc/src/screens/studio/scenes/on_stream.rs:593 (Check again only on the Scene screen-capture line) | Camera/microphone pickers in Quick settings (Q:451) and Sources page (sources/mod.rs:1185) draw only the message line; no Check again button there |

### Studio ⌘1 and Sources ⌘2 › Room sounds and room audio routing (room-sounds.tsx, room-audio-routing.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P347 | "Room sounds · Preview" status | partial | apps/videorc/src/screens/studio/soundboard/room.rs:86-115; mod.rs:179-190 | Label, status sentence and toggle exist, but room_aux is only ever the closed default plus the enabled flag: state/reason/queued_voices/observed are never updated from the backend, so the status never reflects published  |
| P356 | Takeover routing note | partial | apps/videorc/src/screens/studio/soundboard/room.rs:222-227; crates/videorc-app-core/src/soundboard/room.rs:231 | Note text and footnote exist, but RoomAudioRouting.takeover is never set from takeover state (always false), so the takeover sentence never shows |

### Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Canvas / freeform stage editor (components/scene/scene-stage.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P518 | Resize handles ("Resize {id}") | partial | apps/videorc/src/screens/scene/stage/mod.rs:259-275, 896-929; stage/draw.rs:63-66 | 8 handles are drawn and resize works, but they are painted, not nodes with the "Resize {id}" accessible name |
| P533 | Live hint (why the docked preview is hidden) | partial | apps/videorc/src/screens/scene/canvas.rs:390-396 | Only the vertical-view line is shown; the dock-hidden reason line (dockHiddenDisplay title + detail) is not, by design comment 'never hidden' - not verified against real hide cases |

### Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Camera Background (components/camera-background/*)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P576 | Tiles "Off" / "Slight blur" / "Strong blur" | partial | apps/videorc/src/screens/scene/camera.rs:368-433,443-483 | Tiles, labels and platform disabling are there; radio semantics and arrow-key movement between tiles are an open TODO(kit) (Return/Space pick only). |
| P588 | Dialog "Replace which background?" (10 slot tiles, "Cancel", "Replace {name}") | missing | crates/videorc-app-core/src/assets/copy.rs:37-38 (copy constants only, unused by any screen); apps/videorc/src | No Replace which background? dialog: no slot-tile picker, Cancel or Replace {name}. import_background just calls backgrounds.import and never handles the all-ten-slots-in-use case. |

### Scene ⌘3, Captions ⌘4 and Output ⌘5 › Scene ⌘3: Banners (components/scene/banner-inspector.tsx, banners-section.tsx, banner-*)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P604 | HTML overlay status line | missing | apps/videorc/src/screens/scene/banners.rs:238-239 (comment: waits for HTML overlay statuses); app-core editor/ | The core computes the line (Loading the page…, stopped, network blocked) but the banner inspector never reads statuses or draws it. |
| P612 | (Images page) row menu: "Show/Hide", "Place on Scene", "Rename…", "Move earlier" (⌥←), "Mo | partial | apps/videorc/src/screens/images_sounds/images.rs:1090-1160 | Menu has Show/Hide, Place on Scene, Rename…, Move earlier/later, Delete… with the right reasons, but no ⌥←/⌥→ shortcut hints and no Alt+arrow key handling on a focused banner. |
| P613 | (Images page) drag reorder; inline rename (Enter / Escape) | partial | apps/videorc/src/screens/images_sounds/images.rs:288-302,322-330,349-370 | Rename is a dialog (save_rename), not inline with Enter/Escape; no drag reorder (list rows, only the menu's Move earlier/later). |
| P614 | (Images page) "Delete banner?" confirm ("Delete banner" / "Deleting…") | partial | apps/videorc/src/screens/images_sounds/images.rs:372-375,1403-1450 | Title Delete banner? and Delete banner button exist, but the dialog has no description (Electron: name and its image/files will be deleted), and no Deleting… pending state; the closed ConfirmRequest in dialogs/copy.rs:22 |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Category combobox (category-combobox.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P754 | "Search categories…" input | partial | apps/videorc/src/screens/destinations/category.rs:40 | Searches on every keystroke; no 300 ms debounce (>=2 chars guard is in studio/stream_details.rs:268) |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Thumbnail field (thumbnail-field.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P758 | Thumbnail preview image | partial | apps/videorc/src/screens/destinations/thumbnail.rs:34 | Shows text 'Thumbnail set (id)' instead of the 16:9 preview image |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Chat command dialog (chat-command-dialog.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P809 | "Name" (with "!" prefix) | partial | apps/videorc/src/screens/destinations/chat_commands.rs:265 | Name input has no '!' prefix adornment; name_input() (leading ! strip) not used in the dialog |
| P811 | "Reply" (one line, room counter, "X gets this in 2 posts.") | partial | apps/videorc/src/screens/destinations/chat_commands.rs:280 | Reply field and room counter present; no 'X gets this in 2 posts.' note, no Cmd+Enter save |
| P812 | "Preview" | missing | apps/videorc/src/screens/destinations/chat_commands.rs:262 | No Preview block (PREVIEW_* constants unused in the dialog) |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Upcoming view (scheduled-streams.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P841 | Header "Upcoming streams"/"Past streams" + last-checked | partial | apps/videorc/src/screens/destinations/upcoming.rs:31,128 | Last-checked line and Upcoming/Past section titles exist, but no single header whose title switches with the tab |
| P843 | "Upcoming" / "Past" tabs | missing | apps/videorc/src/screens/destinations/upcoming.rs:91-105 | No Upcoming/Past tabs; both lists render stacked |
| P844 | Error alert / loading skeleton | partial | apps/videorc/src/screens/destinations/upcoming.rs:62,79 | Error alert present; loading is a text line, not a skeleton |
| P845 | Provider section (YouTube, X) + count | partial | apps/videorc/src/screens/destinations/upcoming.rs:153-158 | One section per platform with its label; no count |
| P849 | Event row (thumbnail, title, lifecycle chip, privacy, meta, "Last checked" tooltip) | partial | apps/videorc/src/screens/destinations/upcoming.rs:207-240 | Title, lifecycle chip, privacy, when shown; no thumbnail and no Last checked tooltip |
| P850 | Event error alert / "Updating {noun}…" | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No per-event error alert or 'Updating {noun}...' pending state |
| P851 | "Retry thumbnail" | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No Retry thumbnail action (copy const only, scheduled_copy.rs:66) |
| P852 | "Recover" | partial | apps/videorc/src/screens/destinations/upcoming.rs:260 | Recover is a kebab item that fires the recover mutation directly; no recovery dialog (P857) |
| P853 | "Use for Go Live…" | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No Use for Go Live... action on event rows |
| P854 | "Schedule" (draft) | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No Schedule button to publish a draft |
| P855 | ⋯ "Edit…", "Duplicate", "Copy link", "Open on {platform}", "Cancel {noun}"/"Move to Past" | partial | apps/videorc/src/screens/destinations/upcoming.rs:246,281,301 | Edit, Duplicate, Cancel {noun} present; no Copy link, Open on {platform}, or Move to Past |
| P856 | Dialog "Cancel this … ?" / "Move draft to Past?" | missing | apps/videorc/src/screens/destinations/upcoming.rs:301 | Cancel fires the mutation at once; no confirmation dialog |
| P857 | Dialog "Find the … created" + candidate select + "Use selected candidate"/"Close" | missing | apps/videorc/src/screens/destinations/upcoming.rs:260 | No recovery dialog with candidate select |
| P858 | Dialog "Use this … for Go Live" + destination select + "Use saved event"/"Cancel" | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No Use-for-Go-Live destination dialog |
| P859 | "No … destination signs in as …" alert + "Open Setup" | missing | apps/videorc/src/screens/destinations/upcoming.rs:207 | No no-matching-destination alert or Open Setup |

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

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Discord view (discord-section.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P879 | "Webhook URL" field (Enter saves, Esc cancels) | partial | apps/videorc/src/screens/destinations/discord.rs:85-97 | Webhook URL field present; no Enter-saves / Esc-cancels handling |
| P881 | "Cancel" (add another) | missing | apps/videorc/src/screens/destinations/discord.rs:85-134 | No Cancel button on the add-another field |
| P884 | "Remove" | partial | apps/videorc/src/screens/destinations/discord.rs:188 | Remove deletes the webhook directly; no confirm step (P895) |
| P893 | "Add link…" / edit pencil / remove-typed X / link input + Save/Cancel | missing | apps/videorc/src/screens/destinations/discord.rs:336-364 | Link rows only toggle include/exclude; no Add link, edit pencil, clear X or link input |
| P894 | "Changes apply to your next stream." | missing | apps/videorc/src/screens/destinations/discord.rs:368 | No 'Changes apply to your next stream.' live notice |
| P895 | Dialog "Remove the … webhook?" ("Remove webhook") | missing | apps/videorc/src/screens/destinations/discord.rs:188 | No removal confirmation dialog |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - stats bar (stats-bar.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P946 | Watchdog alert chip + hover card (fix relayed to Studio) | missing | apps/videorc/src/screens/stream_manager/stats.rs:323 | No watchdog alert chip or hover card in the stats bar |
| P947 | Stat cells: Clock, Viewers, Followers, Subs and members, Tips, Chat pace | partial | apps/videorc/src/screens/stream_manager/stats.rs:105-146,338 | Cells for Clock, Viewers, Followers, Subs and members, Tips, Chat pace; no details hover card |
| P951 | Right-click menu "Stats": per-stat checkboxes, "Move {stat} left/right", "Reset stats" | partial | apps/videorc/src/screens/stream_manager/stats.rs:394-453 | Right-click has only Move left / Move right; no Stats per-stat checkboxes or Reset stats |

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
| P985 | "Filters" menu (Narrow): "Everything"/kinds + platforms | missing | apps/videorc/src/screens/stream_manager/activity.rs:149-240 | No Narrow 'Filters' menu; chips always shown |
| P986 | "Auto-show" switch | partial | apps/videorc/src/screens/stream_manager/activity.rs:228-243 | Auto-show switch exists but only toggles local state; no auto-highlight on stream |
| P987 | Power-ups banner + "Reconnect Twitch" | missing | apps/videorc/src/screens/stream_manager/activity.rs | No Power-ups banner or Reconnect Twitch |
| P988 | Row ⋯: "Show on stream"/"Take off stream", "Thank in chat", "Reconnect Twitch", "Copy" | missing | apps/videorc/src/screens/stream_manager/activity.rs:306-348 | Activity rows have no ⋯ menu (Show on stream, Thank in chat, Reconnect Twitch, Copy) |
| P989 | Empty: "Follows, subs, gifts…" / "Nothing matches this filter." + "Reconnect Twitch" | partial | apps/videorc/src/screens/stream_manager/activity.rs:350-376 | Both empty-state lines present; no Reconnect Twitch action |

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
| P1007 | Per-platform chat state (icon, dot, words, hover card) | partial | apps/videorc/src/screens/stream_manager/status.rs:476-544 | Per-platform mark, dot and words present; no hover card |
| P1009 | Hints "Search" ⌘F, "Write" ⌘L, "Sidekick" ⌘J | partial | apps/videorc/src/screens/stream_manager/status.rs:165-175 | Search/Write/Sidekick hints with ⌘F/⌘L/⌘J drawn but on_click is a no-op |
| P1016 | "Sounds" | partial | apps/videorc/src/screens/stream_manager/status.rs:279-292,446-474 | Sounds opens a dropdown menu, not Electron's popover of pads |
| P1018 | "Commands" ("Chat commands…") | partial | apps/videorc/src/screens/stream_manager/status.rs:302-310 | 'Chat commands…' action drawn (>=800 px) but on_click is a no-op |
| P1019 | "Open {Preview}" | partial | apps/videorc/src/screens/stream_manager/status.rs:311-316 | Open Preview action drawn but on_click is a no-op |
| P1021 | ⋯ "More Stream Manager actions" (Narrow): hints, Hide screen, Highlight position, Keep on  | partial | apps/videorc/src/screens/stream_manager/status.rs:344-407 | More menu has Hide screen, Clips, Banners, Sounds…, Clear view; Highlight position, Chat commands… and Open Preview are no-ops; no hints, Notifications (n) or 'Show or hide stats' (Keep on top/Hide from stream/bell sit o |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Stream Manager - Sounds popover (sounds-popover.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1023 | "Sounds" header + Stop all | partial | apps/videorc/src/screens/stream_manager/status.rs:468-470 | 'Stop all sounds' menu item, no 'Sounds' header and wording differs from 'Stop all' |
| P1024 | Sound pads (4 per row) | partial | apps/videorc/src/screens/stream_manager/status.rs:460-467 | Each sound is a menu row that plays it, not a 4-per-row pad grid; no stop-on-press |
| P1025 | "Loading sounds…" / "No sounds yet. Add them in Sounds." | partial | apps/videorc/src/screens/stream_manager/status.rs:451-457 | 'Loading sounds…' matches; empty state is disabled 'Import sounds in Sounds' not 'No sounds yet. Add them in Sounds.' |

### Destinations ⌘6, Guests ⌘7, Stream Manager and Notes › Notes window (notes-window.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1038 | Notes textarea ("Notes for this recording…") | partial | apps/videorc/src/screens/notes/window.rs:167-175,403-409 | Textarea, placeholder and autosave present; Esc-to-blur not wired |
| P1040 | "Couldn't open your notes…" + "Retry" | partial | apps/videorc/src/screens/notes/window.rs:148,428-456 | Message and Retry drawn, but load_failed is hard-coded false at open (load error falls back to empty text) |

### Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library: player, markers and cloud markers (media/*, session-markers-dialog.tsx, cloud-markers-dialog.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1362 | "Show markers" button + dialog | partial | apps/videorc/src/screens/library/cloud_markers.rs:280 (dialog), apps/videorc/src/screens/library/cloud.rs:316  | No header 'Show markers' button for the current cloud show (Electron: CloudMarkersButton next to Refresh); only a row-menu item opens the dialog |

### Avatar ⌘7/⌘8, Sidekick ⌘8/⌘9, Images, Sounds, Library ⌘0 and Settings ⌘, › Library → Cloud (library-cloud-recordings.tsx, library-cloud-iso.tsx, library-cloud-archive.tsx)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1364 | Header "Cloud recordings" + "Refresh" + "Show markers" | partial | apps/videorc/src/screens/library/cloud.rs:230-241 | Title/description plain text and Refresh exist; the header "Show markers" button for the current show is missing |
| P1367 | "Cloud recordings" grid (↑/↓/Home/End) | partial | apps/videorc/src/screens/library/cloud.rs:276-335 | Rows render, but ArrowUp/Down/Home/End navigation is not wired for the cloud list (keys in library/render.rs:51 act on local rows only) |
| P1368 | Row primary button (Download / Open in Library / reveal / Try again / Cancel download) | partial | apps/videorc/src/screens/library/cloud.rs:284-306 | Primary button works for Download/Open in Library/Try again/Cancel; Reveal and Open-on-web primary actions are disabled no-ops (cloud.rs:213) |
| P1369 | "Cloud recording actions" menu: "Open in Library", reveal, "Open on videorc.com", "Downloa | partial | apps/videorc/src/screens/library/cloud.rs:308-323 | Row menu holds only 'Show markers'; Open in Library, reveal, Open on videorc.com, Download/Try again, Cancel download missing from the menu |
| P1371 | ISO "Separate files": "Import separate files"/"Import again", "Cancel" | partial | crates/videorc-app-core/src/library/cloud_takes.rs:40-58 | App-core import logic only; no GPUI Library view with 'Import separate files'/'Import again'/Cancel |
| P1372 | ISO file rows + "Open in Library" / status dot | partial | crates/videorc-app-core/src/library/cloud_takes.rs | No GPUI ISO file rows, status dot or Open in Library; app-core logic only |
| P1373 | "Local program archive": "Horizontal"/"Vertical" + "Enable local archive" | partial | crates/videorc-app-core/src/library/cloud_archive.rs:13-30 | Copy/logic in app-core, but no GPUI control (Horizontal/Vertical, Enable local archive) in apps/videorc |
| P1374 | "Stop archive", "Cancel archive", "Resume archive", "Discard staging files" | partial | crates/videorc-app-core/src/library/cloud_archive.rs:23-26 | Stop/Cancel/Resume/Discard words in app-core only; no GPUI buttons |

### Dialogs › Global dialogs (not owned by one page)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1433 | What's New "What's new in Videorc {v}" | partial | apps/videorc/src/screens/settings/changelog.rs:25 (manual dialog, titled via crates/videorc-app-core/src/setti | Only the manual Settings → About open exists; no automatic post-update show, no wait-for-setup, and mark_whats_new_seen / resolve_whats_new_action are not called by the app |
| P1445 | Root error "Videorc hit a problem" ("Try again", reload, "Copy details") | partial | apps/videorc/src/screens/error_panels.rs:17-26,50-116 (title, body, Try again, Reload Videorc, Copy details);  | Nothing ever calls show_root or show_page (both dead_code, awaiting a panic boundary), so the panel never appears on a real failure |
| P1446 | Page error "This page hit a problem" ("Try again") | partial | apps/videorc/src/screens/error_panels.rs:20-21,94-130 (This page hit a problem, Other pages still work, Reload | No page failure ever triggers show_page, so the panel never appears; the button is Reload page where the row says Try again |
| P1453 | Native main-process dialogs | partial | apps/videorc/src/screens/images_sounds/images.rs:430 (HTML banner file pick via prompt_for_paths) | No Windows 11 required dialog; no window-stopped-working dialog; the HTML banner picker takes a single .html file only (folder import is not in app-core yet, images.rs:432) |

### OS › OS integration: macOS menu bar (app-menu.ts)

| # | Control | Status | In GPUI | What is missing |
| --- | --- | --- | --- | --- |
| P1506 | Window: "Preview" ⌘P, "Notes" ⇧⌘N, "Stream Manager" ⇧⌘J, "Captions reader" ⇧⌘C | partial | apps/videorc/src/app/menus.rs:344-346,120-129; handlers main.rs:1161 (Preview), screens/notes/window.rs:51, sc | windows() lists only Preview, Stream Manager and Notes, so the Captions reader item and its ⇧⌘C key are never put in the Window menu even though the ToggleCaptions handler exists |

## Lines added by S5.0 (P1560 to P1566)

X's live categories and the live edit: GPUI has `screens/destinations/x_details.rs` (the Category select, accessible name "X category") and `screens/destinations/x_live.rs` ("Update X") over `app-core/livestream/x_categories.rs` and `x_live_edit.rs`. All seven lines wait for their proof.

## Re-audited on 2026-11-29 (partial to present)

Six OS lines this audit listed as partial were read again on `origin/main` `182756d13` (lane G1k7e, `briefs/windows-phase4-gaps.md`). Each now has what was missing, so it moves to **present** and waits for its proof like the others:

| # | Control | Was missing | In GPUI now |
| --- | --- | --- | --- |
| P1519 | `videorc://buddy`, `videorc://buddy/library?alive=<id>` | nothing subscribed to the link's `ShowBuddy` effect | apps/videorc/src/main.rs:547 (`deep_links.effects()`), :1339-1341 (`LinkEffect::ShowBuddy` to `shell.show_buddy_link`); apps/videorc/src/app/shell.rs:744-754 (opens the Avatar page, `show_from_link(open_creator)`) |
| P1523 | "The Videorc window stopped working" ("Reload" / "Quit Videorc") | the dialog and its repeated-crash trigger | **GPUI form: S4.M2 crash notice (no renderer process)**, coordinator 2026-11-29: apps/videorc/src/main.rs:212-224 (panic hook, `take_unnotified_app_crash` on the next launch); crates/videorc-app-core/src/notices/sources/app.rs:24-25 ("Videorc quit unexpectedly"), #2619. See the note under P1523 in parity.md |
| P1530 | "Turn system audio on or off" | the `systemAudioTarget` guard and its refusal toast | apps/videorc/src/app/hotkeys.rs:132-144 (`system_audio_target`; else `system_audio_key_refusal` posted as a notice) |
| P1536 | Registration toasts ("Global shortcuts don't work here", "Global shortcuts didn't register") | the notice only reached the log | apps/videorc/src/app/hotkeys.rs:338-343 (the notice is sent); apps/videorc/src/screens/notifications/mod.rs:212-221 (published as `global_shortcuts_problem`, resolved when registration recovers) |
| P1559 | Aux-window key forwarding | ⇧⌘C: the Captions reader was missing from `windows()` | apps/videorc/src/app/menus.rs:128 (`WindowId::Captions` to `ToggleCaptions`), :346-352 (`windows()` lists Captions) |
| P1510 | Text context menu | no right-click Cut / Copy / Paste / Select All on text fields, no spelling items | crates/videorc-kit/src/input.rs:284-296 (a right-click focuses the field and `context_menu::attach` opens `build_text_menu`), :406-422 and the `text_menu` module at :524 (spelling at the caret or the one selected word: up to five guesses, or No Guesses Found); apps/videorc/src/main.rs:572 (macOS spelling through NSSpellChecker), #2623 synced from videorc-ui#112. Windows and Linux show the menu without spelling items |

## P1557: the Windows pilot gating is not ported, on purpose (2026-11-29)

Electron gates its Windows alpha with a pilot feed, `https://www.videorc.com/api/updates/windows-pilot/` (`apps/desktop/src/main/windows-pilot-update.ts`), probed with a signed-in account's grant or pinned by an operator's token. That feed serves **Electron's** installer, under the same file name (`Videorc-<v>-win-x64.exe`) and publisher as the GPUI app's. The GPUI app never reads Electron's feeds (plan 220 P5-D6, `crates/videorc-updater/src/second_feed.rs`), so its Windows updater no longer probes or pins that feed (`apps/videorc/src/app/update_feed.rs`, `win::start`, with the guard test `never_electrons_pilot_feed`). Wired, it would install Electron over the GPUI app as soon as Electron's pilot ran a higher version. P1557's pilot half stays open until the owner decides whether the GPUI app gets a pilot channel of its own (a web route first). The port in `crates/videorc-updater/src/windows_pilot.rs` and its tests stay for that.

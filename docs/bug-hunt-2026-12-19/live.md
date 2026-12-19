# GPUI Bug Hunt — `live` lane

- **Worktree**: `/home/orcdev/projects/videorc-hunt-live` (`origin/main` @ `578f12c3a`)
- **Date**: 2026-12-19
- **Summary**: 13 CONFIRMED findings (**7 P1**, **6 P2**, **0 P3**), grouped into 7 PR-sized fixer batches by touched files.

---

## Group A: Talk Show (Guests room) Record & Go Live

**Files a fixer touches**:
- `crates/videorc-app-core/src/studio/mod.rs`
- `crates/videorc-app-core/src/studio/go_live.rs`
- `crates/videorc-app-core/src/studio/cloud.rs`
- `crates/videorc-app-core/src/studio/transport.rs`
- `apps/videorc/src/screens/studio/transport.rs`

### 1. Record and Go Live always fail in an open Talk Show (Guests) room
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Open **Guests** (`⌘7`) and click **Open the room** (`cloud.room.open` succeeds; `room.phase == "open"`).
  2. Return to **Studio**.
  3. Click **Record**, or click **Go Live** and confirm in the Go Live dialog.
  4. Both fail with `"Record and Go Live work through the room while it is open."` (`cloud-talk-show-open`). Additionally, if the local Studio scene has no active camera/screen, both **Record** and **Go Live** buttons are disabled before you can even click them.
- **Cause**:
  - `Studio::start_recording` (`crates/videorc-app-core/src/studio/mod.rs:2731-2733`) and `Studio::start_prepared` (`crates/videorc-app-core/src/studio/go_live.rs:825-839`) both invoke `start_via(..., StartVia { rpc: StartRpc::SessionStart, ... })`, which calls `self.backend.session_start_into(...)` (`crates/videorc-app-core/src/studio/mod.rs:3120-3123`) -> RPC `session.start`.
  - Neither `cloud.recording.start` nor `cloud.show.goLive` is called anywhere in `crates/videorc-app-core/src/` or `apps/videorc/src/` (only `cloud.recording.stop` and `cloud.show.legs.end` were ported).
  - The backend's `start_session_command` (`crates/videorc-backend/src/main.rs:20369-20378`) unconditionally refuses `session.start` while `cloud_talk_show_open(state)` is true, returning `cloud-talk-show-open`.
  - Separately, `SessionControls::of` (`apps/videorc/src/screens/studio/transport.rs:56-68`) calls `TransportView::from_snapshot` (`crates/videorc-app-core/src/studio/transport.rs:307-365`) without passing `talk_show_room_open`, so local scene/source blockers (`inspector::record_blocked_reason` and `live_stream_blocked_reason`) still disable the transport buttons even though `mod.rs:2821` and `go_live.rs:583` note that local sources never block a talk show.
- **Electron behaviour**:
  - `apps/desktop/src/renderer/src/hooks/use-studio.tsx:18669-18689` (`startWithIntent`) checks `if (talkShowRoomOpenRef.current)` and calls `client.requestTyped('cloud.recording.start')` instead of `session.start`.
  - `apps/desktop/src/renderer/src/hooks/use-studio.tsx:17735-17767` (`runStartSession`) checks `if (talkShowRoomOpenRef.current && streamingForStart)` and calls `startTalkShowLivestream` (`cloud.recording.start` if recording + `cloud.show.goLive` with `{ streaming }`), installs `platformLifecycleOwnerRef` with `showId`, and activates prepared YouTube/X broadcasts against `showId`.
- **Suggested fix**:
  - In `Studio::start_recording` (or `start_via`) and `Studio::start_prepared`, branch on `self.talk_show_room_open()` to call `cloud.recording.start` / `cloud.show.goLive`, commit the returned `CloudStatus`, install the platform owner with `show.id`, and run `activate_platforms` against `show.id`.
  - Pass `talk_show_open` into `TransportView::from_snapshot` (or bypass local source blockers in `RecordFace::of` / `GoLiveFace::of`) so Record and Go Live stay enabled while a room is open.

---

## Group B: Cloud / Guest Separate Files (ISO) Import

**Files a fixer touches**:
- `apps/videorc/src/screens/library/cloud_iso.rs`
- `apps/videorc/src/screens/library/cloud.rs`

### 2. "Import separate files" for guest/cloud ISO takes always fails and ignores the Recordings folder
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Record a Talk Show with **Separate files** (Cloud ISO) turned on.
  2. Open **Library -> Cloud**, expand a take's **Separate files**, and click **Import separate files** (or **Import again**).
  3. The import fails immediately with `"Couldn't import the separate files."`.
- **Cause**:
  - `LibraryScreen::iso_import_take` (`apps/videorc/src/screens/library/cloud_iso.rs:135-145`) sends `backend.request("cloud.iso.import", serde_json::json!({ "takeId": take_id }))`.
  - On the backend (`crates/videorc-backend/src/main.rs:15216`), `cloud.iso.import` deserializes `IsoImportParams` (`crates/videorc-backend/src/cloud_control_web.rs:2941-2950`, `#[serde(rename_all = "camelCase", deny_unknown_fields)]`), which requires **`show_id: String` (`"showId"`)**. Omitting `showId` causes every call to fail deserialization with `missing field 'showId'`.
  - It also omits `outputDirectoryCapability` (consumed by `resolve_cloud_download_resource` at `crates/videorc-backend/src/main.rs:15209`), so even with `showId` added it would ignore the user's configured Recordings folder.
- **Electron behaviour**:
  - Electron passes `{ showId, takeId, outputDirectoryCapability }` (same folder capability resolution used by `cloud.recordings.download` in `crates/videorc-app-core/src/library/cloud.rs:1007-1016`).
- **Suggested fix**:
  - Thread `show_id` onto `IsoTakeView` / `iso_import_take`, mint the Recordings folder capability via `studio.recordings_folder_capability()` (matching `cloud.recordings.download`), and send `{ showId, takeId, outputDirectoryCapability }` to `cloud.iso.import`.

---

## Group C: Go Live Dialog State Machine & Blocker Resolution

**Files a fixer touches**:
- `apps/videorc/src/screens/go_live/mod.rs`
- `crates/videorc-app-core/src/studio/go_live.rs`

### 3. Pressing Escape or clicking backdrop/X while Go Live is preparing wedges the Go Live dialog invisible and permanently locks out Go Live & Destinations
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Open the **Go Live** dialog and click **Go live**.
  2. While Go Live is preparing destinations (`pending == true`, e.g., "Preparing YouTube…"), press **Escape** or click the dialog backdrop/close button.
  3. If preparation stops with a partial failure, invalid preflight, scheduled event change, or error (`state.open` stays `true`), the dialog never reappears.
  4. Clicking **Go Live** in Studio does nothing, and **Destinations -> Setup** stays permanently locked until the app is restarted.
- **Cause**:
  - `GoLiveDialog::render` (`apps/videorc/src/screens/go_live/mod.rs:1428-1435`) registers `.on_open_change` that unconditionally sets `this.dismissing = true; this.cancel();` without checking `this.state.pending`.
  - `Studio::cancel_go_live` (`crates/videorc-app-core/src/studio/go_live.rs:596-599`) ignores cancellation while `state.pending == true`, leaving `state.open == true`.
  - `GoLiveDialog::sync_handle` (`apps/videorc/src/screens/go_live/mod.rs:655-658`) returns early when `self.dismissing == true`, bypassing the `if self.state.pending { self.dialog.open(window, cx); }` recovery at line 664.
  - `self.dismissing` is only reset when `!self.state.open` (line 679). If `confirm_go_live` settles without closing `state.open` (partial setup, preflight invalid, scheduled event changed, or `Err` via `go_live_failed` at `go_live.rs:706`), `state.open` remains `true` with `dialog.is_open() == false`. `Studio::open_go_live` (`go_live.rs:475`) returns early on `state.open`, and `DestinationsPanel::build_setup` (`destinations/mod.rs:568`) keeps Setup disabled via `go_live_pending: go_live.open || go_live.pending`.
- **Electron behaviour**:
  - Electron ignores dismiss requests (`onOpenChange(false)`) while `pending` is true and keeps the sheet open.
- **Suggested fix**:
  - In `GoLiveDialog::render`'s `.on_open_change` callback (`apps/videorc/src/screens/go_live/mod.rs:1428-1435`), if `this.state.pending` is true, re-open `this.dialog` without setting `this.dismissing = true` or calling `this.cancel()`. Also pass `.close_button(!pending)` on the `Dialog`.

### 4. Clicking "Use stream key" on a Go Live partial-setup failure makes the destination disappear and leaks already-prepared broadcasts
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Enable two destinations (e.g. YouTube OAuth + Twitch OAuth) and click **Go live**.
  2. YouTube OAuth fails preparation (e.g. YouTube quota paused), while Twitch succeeds; Go Live shows the partial-setup alert with **"Use stream key"** on YouTube.
  3. Click **"Use stream key"**.
  4. YouTube disappears from the Go Live dialog completely instead of switching to stream key, and any already-prepared YouTube/X broadcast or scheduled preparation lease from the partial setup is leaked.
- **Cause**:
  - When a target fails in `Studio::prepare_targets` (`crates/videorc-app-core/src/studio/go_live.rs:948-954`), it saves `enabled: false` to `capture_doc` (`self.save_target_patch`).
  - Clicking **"Use stream key"** (`apps/videorc/src/screens/go_live/mod.rs:1342`) calls `Studio::resolve_go_live_blocker(id, "manual-rtmp")` (`crates/videorc-app-core/src/studio/go_live.rs:619-624`), which patches only `authMode: "manual-rtmp"` — it does **not** restore `enabled: true` — and drops `state.partial = None` without calling `self.settle_prepared_platforms(partial.streaming).await` (unlike `cancel_go_live` at `go_live.rs:601`).
  - `recheck_go_live` then validates only enabled targets, so YouTube vanishes; meanwhile any already-prepared broadcast/lease in `partial.streaming` is never released.
- **Suggested fix**:
  - In `Studio::resolve_go_live_blocker`, capture any `state.partial.take()` and call `self.settle_prepared_platforms(partial.streaming).await` before rechecking; when `resolution == "manual-rtmp"` is triggered from a partial failure (where `prepare_targets` disabled the target), also set `enabled: true` in the target patch.

---

## Group D: Destinations — Stream Details Category Picker

**Files a fixer touches**:
- `apps/videorc/src/screens/destinations/mod.rs`
- `apps/videorc/src/screens/destinations/category.rs`
- `crates/videorc-app-core/src/studio/stream_details.rs`

### 5. Opening both Twitch and Kick in "Details for each destination" breaks both Category pickers completely
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Connect and enable both **Twitch** and **Kick** in **Destinations -> Setup**.
  2. Under **Stream details**, expand both the **Twitch** row and the **Kick** row (both stay open simultaneously via `details_open: BTreeSet<String>`).
  3. Click **Choose category** on either Twitch or Kick.
  4. Neither popover ever opens — clicking does nothing (blocking Kick, which requires a category to go live), and every render frame leaks two new `InputState` entities and detached subscriptions.
- **Cause**:
  - `DestinationsPanel` holds only a single `category_picker: Option<CategoryPicker>` (`apps/videorc/src/screens/destinations/mod.rs:193`), while `details_for_each` (`apps/videorc/src/screens/destinations/details_each.rs:93-106`) renders both `category_row("twitch", ...)` and `category_row("kick", ...)` in the same render pass.
  - `ensure_category_picker` (`apps/videorc/src/screens/destinations/category.rs:31-93`) checks `p.platform == platform`; when they differ, it overwrites `self.category_picker` with a brand-new `CategoryPicker { open: false, query: "" }` and spawns a new `InputState` + `cx.subscribe(...).detach()`.
  - Each render: Twitch destroys Kick's picker and creates a closed `"twitch"` picker; Kick immediately destroys Twitch's picker and creates a closed `"kick"` picker. Clicking **Choose category** sets `open = true` and calls `cx.notify()`, whose very next render wipes it back to `open: false`.
  - Additionally, `DetailsState::category_results` / `category_pending` / `category_searched` (`crates/videorc-app-core/src/studio/stream_details.rs:311-383`) is a single platform-unkeyed cache shared by both Twitch and Kick searches.
- **Electron behaviour**:
  - Each `MetadataOverride` row mounts its own independent `CategoryCombobox` component with its own open/query/results state.
- **Suggested fix**:
  - Replace `category_picker: Option<CategoryPicker>` with `category_pickers: BTreeMap<String, CategoryPicker>` keyed by platform, and key `category_results` / `category_pending` / `category_searched` by platform (or store results per picker).

---

## Group E: Destinations — OAuth Accounts, Scheduled Streams & Kick Permissions

**Files a fixer touches**:
- `crates/videorc-app-core/src/studio/platforms.rs`
- `crates/videorc-app-core/src/livestream/targets.rs`
- `crates/videorc-app-core/src/livestream/scheduled.rs`
- `apps/videorc/src/screens/destinations/mod.rs`
- `apps/videorc/src/screens/destinations/youtube_consent.rs`
- `apps/videorc/src/screens/destinations/upcoming_dialogs.rs`

### 6. "Use for Go Live" on a scheduled YouTube or X stream fails with "No destination signs in as …" until you have gone live once
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Connect **YouTube** or **X** via OAuth in **Destinations -> Setup** (or reconnect / switch Sign in -> Stream key -> Sign in).
  2. Open **Destinations -> Upcoming** and schedule a broadcast on YouTube or X.
  3. Click **Use for Go Live** on that scheduled event.
  4. The dialog displays **"No YouTube/X destination signs in as \<account\>"** with an **Open Setup** button and refuses to let you select the destination, even though YouTube/X is connected and in Sign-in mode.
- **Cause**:
  - Both `matching_start_targets` (`apps/videorc/src/screens/destinations/upcoming_dialogs.rs:703-721`) and `scheduled::select_for_target` (`crates/videorc-app-core/src/livestream/scheduled.rs:926-933`) require `target["accountId"].as_str() == Some(account_id)` on `capture_doc["streaming"]["targets"]` (and `capture_config.rs:1086` strips `scheduledEventId` if `saved.accountId` is missing).
  - Connecting a platform via OAuth (`Studio::handle_platforms_event` and `Studio::handle_oauth_callback` in `crates/videorc-app-core/src/studio/platforms.rs:205-305`) **never** writes `accountId` / `accountLabel` onto the platform's OAuth targets in `capture_doc`.
  - `target["accountId"]` is only written by `Studio::select_youtube_channel` (`platforms.rs:519`) or during an instant Go Live prepare (`go_live.rs:1149`), and is explicitly deleted by `targets::forget_account` (`targets.rs:675`) and auth-mode switches (`targets.rs:479`). On X (which has no channel switcher) and on any new/reconnected YouTube connection before its first instant stream, `target["accountId"]` is `None`.
- **Suggested fix**:
  - Sync the connected platform account's `accountId` and `accountLabel` onto that platform's `authMode == "oauth"` targets in `capture_doc` whenever `platformAccounts.changed` / `refresh_platform_accounts` / switching `authMode` to `"oauth"` sees a connected account (and fall back to the connected platform account in `matching_start_targets` / `select_for_target` when `target["accountId"]` is unset).

### 7. Clicking "Reconnect" on Kick's missing-permissions row in Destinations never requests Kick's moderation scope
- **Severity**: P1
- **Status**: CONFIRMED
- **User path**:
  1. Connect **Kick** in **Destinations -> Setup** (normal Kick connect intentionally omits `moderation:chat_message:manage`).
  2. Expand Kick; it shows the permissions prompt to remove chat messages with a **Reconnect** button (`dest-permissions-kick`).
  3. Click **Reconnect** and complete OAuth in the browser.
  4. Return to Videorc: Kick still lacks `moderation:chat_message:manage`, the warning never clears, and removing Kick chat messages remains blocked.
- **Cause**:
  - In `apps/videorc/src/screens/destinations/mod.rs:1615-1623`, the `account.permissions` button calls `this.begin_connect(platform.clone(), window, cx)` -> `this.connect_platform("kick", cx)` (`apps/videorc/src/screens/destinations/youtube_consent.rs:91`), which passes `accounts::connect_scopes("kick")`.
  - `connect_optional_scopes("kick")` (`crates/videorc-app-core/src/livestream/accounts.rs:187-193`) returns `Vec::new()`, whereas `permission_reconnect_scopes("kick")` (`accounts.rs:197-203`) returns `vec!["moderation:chat_message:manage"]` (explicitly documented as "the only place Kick's moderation permission is asked for").
- **Electron behaviour**:
  - `apps/desktop/src/renderer/src/components/streaming/destination-card.tsx:1117` calls `startSignIn(permissionReconnectOptions(platform))` for the permissions row, distinct from `platformConnectOptions(platform)`.
- **Suggested fix**:
  - Add a `begin_permission_reconnect(platform, window, cx)` (or pass `optional_scopes` into `connect_platform`) that uses `permission_reconnect_scopes(&platform)` and wire `dest-permissions-{id}` (`destinations/mod.rs:1619`) to it.

### 8. Reconnecting an expired YouTube account never auto-loads the user's YouTube channels
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Have a YouTube account whose token validation failed (`NeedsReconnect`).
  2. Click **Reconnect** in **Destinations -> Setup** and finish Google OAuth.
  3. Open the **Channel** dropdown on the YouTube card: only the single previously stored channel is listed; other channels on the account do not appear until you manually click **Refresh channels** or restart.
- **Cause**:
  - When OAuth completes, the backend emits `platformAccounts.changed` (`crates/videorc-backend/src/main.rs:2798`) before `platformAccounts.oauth.callback` (`main.rs:2200`).
  - `Studio::handle_platforms_event` (`crates/videorc-app-core/src/studio/platforms.rs:216-226`) replaces `state.accounts` while leaving `state.validations` stale with `NeedsReconnect`, then calls `follow_platform_accounts()` (`platforms.rs:182-189`). `should_auto_refresh_youtube` (`platforms.rs:45-58`) sees `NeedsReconnect` in `state.validations`, returns `false`, and clears `state.youtube_channels`.
  - `Studio::handle_oauth_callback` (`platforms.rs:297-300`) then calls `refresh_platform_accounts()` and `validate_platform_accounts()` (updating `state.validations` to `Valid`), but never calls `follow_platform_accounts()` afterwards. Likewise, `disconnect_platform` (`platforms.rs:365-384`) never removes the disconnected platform's stale entry from `state.validations`.
- **Electron behaviour**:
  - Electron runs `shouldAutoRefreshYouTubeChannels` in a `useEffect` depending on both `platformAccounts` and `platformAccountValidations`, so channels automatically load as soon as validation resolves to `valid`.
- **Suggested fix**:
  - Call `self.follow_platform_accounts().await` after `validate_platform_accounts().await` in `Studio::handle_oauth_callback` (`platforms.rs:300`), and strip the disconnected platform's entry from `state.validations` in `disconnect_platform`.

---

## Group F: Destinations — Custom RTMP, Videorc Cloud & Discord Forms

**Files a fixer touches**:
- `apps/videorc/src/screens/destinations/mod.rs`
- `apps/videorc/src/screens/destinations/key_save.rs`
- `apps/videorc/src/screens/destinations/cloud.rs`
- `apps/videorc/src/screens/destinations/discord.rs`

### 9. Switching Custom RTMP URL mode leaves stale text in the URL box and can silently erase a saved Server URL
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Expand **Custom RTMP** in **Destinations -> Setup** (in **Server URL + Stream key** mode), enter a server URL (`rtmp://live.example.com/app`), and blur to save.
  2. Switch **URL mode** to **Full RTMP URL**: the old plain server URL remains in the now-masked password input as dots.
  3. Conversely, save a **Full RTMP URL** (which clears the input), then switch **URL mode** back to **Server URL + Stream key**: the Server URL field stays blank instead of showing any stored `serverUrl`, and focusing/blurring it commits `""` and erases the saved `serverUrl`.
  4. Also, opening Destinations with a previously saved invalid Server URL does not show its validation error until the field is manually focused and blurred.
- **Cause**:
  - `DestinationsPanel::ensure_manual_inputs` (`apps/videorc/src/screens/destinations/mod.rs:1076-1126`) populates `manual_url_drafts` only on initial insert (`!contains_key`, lines 1077-1089). When `urlMode` changes, lines 1105-1125 update `placeholder` and `masked` via `manual_looks`, but never sync `input.set_value(manual.server_value, window, cx)`.
  - On blur in `server-and-key` mode, `watch_manual_input` (`apps/videorc/src/screens/destinations/key_save.rs:97-102`) commits `value` whenever `value != target.server_url`, overwriting a stored server URL with the stale `""`.
  - `PageMemory::page_opened` (`crates/videorc-app-core/src/livestream/setup.rs:117`) is never called by `DestinationsPanel` (only in unit tests), so D-19 initial server-URL validation never runs.
- **Suggested fix**:
  - When `full_url` flips in `manual_looks` (or when `manual.server_value` changes while the input is unfocused), call `input.set_value(manual.server_value.clone(), window, cx)` and clear the stale draft; call `self.memory.page_opened(&capture)` when `DestinationsPanel` mounts/activates.

### 10. Videorc Cloud "Hold image" picker never lists the user's takeover screens
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Import one or more screens in **Images & sounds -> Screens**.
  2. Open **Destinations -> Setup -> Videorc Cloud**, turn on **Stream through Videorc Cloud**, and open the **Hold image** dropdown.
  3. Only **"Be right back card"** is listed; none of the user's screens appear. If a custom screen was previously selected as `holdImageScreenId`, the dropdown shows an unmatched/blank value.
- **Cause**:
  - `DestinationsPanel::cloud_section` (`apps/videorc/src/screens/destinations/cloud.rs:128`) calls `cloud_view::hold_image_choices(&[])` with a hardcoded empty slice instead of passing the user's screens (`(screen.id, screen.name)`) from `self.studio.snapshot().screens`.
- **Electron behaviour**:
  - `apps/desktop/src/renderer/src/components/streaming/cloud-section.tsx:163-166` maps `...screens.map((screen) => ({ value: screen.id, label: screen.name }))` into the Select items.
- **Suggested fix**:
  - Build `screens: Vec<(String, String)>` from `self.studio.snapshot().screens` (id, name) in `cloud.rs:128` and pass `&screens` to `cloud_view::hold_image_choices`.

### 11. Discord webhook input stays populated with the previous secret URL after connecting while keeping Connect disabled
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Open **Destinations -> Discord**, paste a webhook URL, and click **Connect** (succeeds).
  2. Click **Add webhook** (or remove the webhook so the paste field reappears).
  3. The input box still shows the previous webhook's full secret URL, while the **Connect** button is disabled.
- **Cause**:
  - `DestinationsPanel::connect_webhook` (`apps/videorc/src/screens/destinations/discord.rs:896-907`) clears `this.discord_memory.paste.clear()` on success, but never calls `set_value("", window, cx)` on `self.discord_paste` (`Entity<InputState>`).
  - Because `can_connect` checks `!self.discord_memory.paste.trim().is_empty()` (`discord.rs:146`), the button stays disabled while the stale URL remains visible in the text field.
- **Suggested fix**:
  - Use `cx.spawn_in(window, ...)` in `connect_webhook` (or clear `self.discord_paste` in `start_add_webhook` / when `discord_memory.paste` is empty and unfocused) so `input.set_value("", window, cx)` runs when a webhook connects.

---

## Group G: Live Streaming Notifications & Press-Answer Toasts

**Files a fixer touches**:
- `apps/videorc/src/screens/notifications/mod.rs`
- `apps/videorc/src/screens/notifications/routing.rs`
- `crates/videorc-app-core/src/studio/go_live.rs`
- `crates/videorc-app-core/src/studio/platforms.rs`
- `crates/videorc-app-core/src/studio/stream_details.rs`
- `crates/videorc-app-core/src/studio/cloud.rs`

### 12. Failed YouTube instant-broadcast thumbnail uploads are silently dropped (no notification, no Retry)
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Pick a thumbnail in **Destinations -> Stream details** and save.
  2. Go live on an instant YouTube broadcast where YouTube rejects the thumbnail (e.g. unverified channel, API error).
  3. The stream goes live with no warning that the thumbnail failed and no way to retry uploading it.
- **Cause**:
  - The backend uploads the thumbnail asynchronously after `streamTargets.youtube.prepare` and emits `streamTargets.youtube.thumbnail` (`crates/videorc-backend/src/main.rs:3505-3515`).
  - `crates/videorc-app-core/src/notices/sources/platforms.rs:339-475` already implements `youtube_thumbnail_failure`, `youtube_thumbnail_set`, and `PlatformPress::RetryThumbnail` (for `streamTargets.youtube.thumbnail.retry`), but **`hub_reads` (`apps/videorc/src/screens/notifications/mod.rs:60-72`), `Hub::event` (`apps/videorc/src/screens/notifications/routing.rs:116-215`), and action dispatch never subscribe to `streamTargets.youtube.thumbnail` or invoke `streamTargets.youtube.thumbnail.retry`**.
- **Electron behaviour**:
  - `apps/desktop/src/renderer/src/hooks/use-studio.tsx:9588-9594` listens for `streamTargets.youtube.thumbnail` and publishes a warning entry with a **Retry** button (`lib/notifications/sources/platforms.ts:304-325`) that calls `streamTargets.youtube.thumbnail.retry` and resolves on success.
- **Suggested fix**:
  - Add `"streamTargets.youtube.thumbnail"` to `hub_reads` and `Hub::event` (calling `sources::platforms::youtube_thumbnail_failure` when `state == "error"`), and handle `PlatformPress::RetryThumbnail` in `Hub`'s action handler by calling `streamTargets.youtube.thumbnail.retry` and resolving with `youtube_thumbnail_set()`.

### 13. Live-streaming button-press feedback & errors silently vanish into the Notification Bell instead of toasting
- **Severity**: P2
- **Status**: CONFIRMED
- **User path**:
  1. Trigger **Go Live** (button, hotkey, or `⌘K`) when no destination is ready -> no toast appears; the action looks dead.
  2. Click **Authorize X Live** in Destinations or **Connect/Reconnect** inside the Go Live dialog -> the **"Copy link"** toast for signing in on another browser never appears.
  3. Click **Save** on Stream details with validation issues, **Save key** / **Disconnect** / **Select YouTube channel** / **Search categories**, or **Open room** / **Mute/Ban/Rename guest** when the backend returns an error -> no error toast appears on screen.
- **Cause**:
  - `Studio::refuse_go_live` (`crates/videorc-app-core/src/studio/go_live.rs:202`), `Studio::show_browser_approval` (`crates/videorc-app-core/src/studio/platforms.rs:766`), `Studio::report_error` (`platforms.rs:747`), `Studio::disconnect_platform` (`platforms.rs:378`), `Studio::save_metadata_draft` (`crates/videorc-app-core/src/studio/stream_details.rs:246`), and `Studio::toast_cloud_error` (`crates/videorc-app-core/src/studio/cloud.rs:455`) all call `self.post(...)` (`answers_press: false`) instead of `self.post_press_answers(...)`.
  - `Hub::legacy` (`apps/videorc/src/screens/notifications/routing.rs:279-360`) only emits `Delivery::Press` (a visible toast) when `notice.answers_press` is `true` or the id is in its narrow allowlist (none of `"go-live-no-destination"`, `"session-start-blocked"`, `"oauth-authorization-link"`, `"stream-details-saved"`, `"videorc-cloud"`, or id-less errors are listed; `routing.rs:435` even asserts `!account_connect_answer("oauth-authorization-link")`). Everything else falls through to `background_problem` (`backend-error`) or `app_news`, neither of which pops a toast (`crates/videorc-app-core/src/notices/kinds.rs:157,168`).
- **Electron behaviour**:
  - All direct user-action refusals, errors, and browser-approval links pop immediate toasts (`refuseStart`, `showBrowserApproval`, `reportError`, `toastUserError`).
- **Suggested fix**:
  - Switch user-initiated press responses (`refuse_go_live`, `show_browser_approval`, `report_error` when called from a button press, `disconnect_platform`, `save_metadata_draft` validation warning, and `toast_cloud_error`) from `self.post(...)` to `self.post_press_answers(...)`.

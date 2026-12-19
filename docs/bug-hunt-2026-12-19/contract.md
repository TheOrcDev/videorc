# GPUI Bug Hunt — `contract` Lane

- **Date:** 2026-12-19
- **Baseline:** `origin/main` @ `578f12c3a` (`v0.39.8`)
- **Worktree:** `/home/orcdev/projects/videorc-hunt-contract` (read-only audit; no edits, builds, or runs)
- **Scope:** GPUI (`apps/videorc/src/**`) and `crates/videorc-app-core/src/**` RPC calls, role/capability gates, wire/serde contracts, event subscriptions, timeouts, bootstrap/path contracts, and RPC error mapping vs `crates/videorc-backend` and Electron (`apps/desktop`).
- **Excluded (already fixed or in review):** #3218, #3226, #3227, #3230, #3231, #3232, #3235, #3236, #3237.

## Summary

| Severity | Count | Status |
| --- | ---: | --- |
| P1 | 6 | 6 CONFIRMED |
| P2 | 5 | 5 CONFIRMED |
| P3 | 1 | 1 CONFIRMED |
| **Total** | **12** | **12 CONFIRMED** |

Findings are grouped below by the files a fixer would touch so each group maps cleanly to one PR.

---

## Group 1: Avatar move-pack import (`AdminOnly` gate + timeout)

**Files to touch:** `apps/videorc/src/screens/avatar/look.rs`, `apps/videorc/src/screens/avatar/mod.rs`

### 1.1 Importing a move pack ("Import moves…") always fails with `"This backend method is restricted to Electron main."`
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Open **Avatar → Look → Alive** → click **Import moves…** (or press `I`) → choose a valid page-pet folder containing `manifest.json`.
- **Cause:**
  - `apps/videorc/src/screens/avatar/look.rs:669, 686-688` copies the pack folder into `buddy-assets/<personaId>/pets/<packId>` and calls `backend.request("cohost.pet.import", json!({ "folderToken": token }))` on `self.studio.backend()`, which is authenticated with the **Renderer** role token.
  - `crates/videorc-backend/src/backend_authority.rs:160, 285` marks `"cohost.pet.import"` as `admin_only_method` (`MethodAdmissionError::AdminOnly`).
  - The backend rejects every Renderer call before the handler runs with `code: "forbidden-method"` and `message: "This backend method is restricted to Electron main."` (`backend_authority.rs:36, 43`).
  - `look.rs:691-693, 709, 1544` deletes the copied folder and displays `error.message` verbatim in the Look page alert.
  - Additionally, `BackendClient::request` uses the 30 s default timeout (`crates/videorc-app-core/src/client/timeouts.rs:9`), whereas decoding/validating large pet packs was given 60 s in Electron.
- **Electron behaviour:** `apps/desktop/src/main/index.ts:17570` invokes `requestBackendAdmin<BuddyPetSummary>('cohost.pet.import', { folderToken }, 60_000)` over the admin socket with a 60 s timeout.
- **Suggested fix:** Pass `watch::Receiver<BackendState>` into `AvatarScreen`, call `videorc_app_core::desktop::camera_extension::admin_request(&bootstrap, "cohost.pet.import", json!({ "folderToken": token }), Duration::from_secs(60))`, and map non-validation RPC errors through `user_error_message` instead of showing raw `error.message`.

---

## Group 2: Stream Manager Sidekick Talk mode (destructive partial `autoChat` patch)

**Files to touch:** `apps/videorc/src/screens/stream_manager/sidekick.rs`, `crates/videorc-app-core/src/client/cohost_parity_mock.rs`

### 2.1 Changing Sidekick's Talk mode (Off / Bubble / Suggest) in Stream Manager silently wipes all custom Greetings, Answers, and Banter settings
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Configure custom greeting templates, Answers, or Banter toggles/cooldowns under **Sidekick → Chat** or **Avatar → Greetings**. Open **Stream Manager → Sidekick** and change the **Talk** segmented control (Off / Bubble / Suggest).
- **Cause:**
  - `apps/videorc/src/screens/stream_manager/sidekick.rs:610-624, 650-658` (`request_talk` → `apply_talk`) sends `cohost.settings.set` with a partial object: `json!({ "autoChat": { "talk": talk } })`.
  - In the backend wire contract, `CohostSettingsPatch.auto_chat` is `Option<CohostAutoChat>` ("The whole automatic chat block", `crates/videorc-protocol/src/lib.rs:6884-6886`).
  - `CohostAutoChat` (`crates/videorc-protocol/src/cohost.rs:437-455`) fills omitted `greetings`, `answers`, and `banter` fields using `#[serde(default)]` (`default_answers()`, `default_banter()`, default empty greetings).
  - `CohostSettings::apply` (`crates/videorc-backend/src/cohost.rs:826-828`) replaces `self.auto_chat = auto_chat` wholesale and persists it to SQLite (`cohost.rs:11005-11007`). Every custom greeting template, enabled switch, and cooldown is silently reset to factory defaults.
  - Why parity tests missed it: `crates/videorc-app-core/src/client/cohost_parity_mock.rs:240-242` runs `merge_json_object(&mut self.settings, params)`, masking the full-block replacement behaviour of the real backend.
- **Electron behaviour:** `apps/desktop/src/renderer/src/lib/studio-actions/buddy.ts:75` merges `{ talk }` into the full `current.autoChat` object via `mergeAutoChatRelayPatch` (pinned by `apps/desktop/src/renderer/src/lib/studio-actions/buddy.test.ts:127-128`, asserting `greetings.templates` is preserved). GPUI's own Sidekick settings page also clones the full `auto_chat` struct before patching (`apps/videorc/src/screens/sidekick/mod.rs:1580-1610`).
- **Suggested fix:** Clone `self.auto_chat()`, set `next.talk = Some(talk)` (preserving `greetings`, `answers`, `banter`), and send `json!({ "autoChat": next })`. Update `cohost_parity_mock.rs:242` to replace `autoChat` / `persona` / `community` blocks rather than deep-merging them.

---

## Group 3: Stream Manager Person Card (nonexistent RPCs, wrong query param, raw error text)

**Files to touch:** `apps/videorc/src/screens/stream_manager/person_card.rs`

### 3.1 Saving a viewer's note on the Stream Manager person card always fails (calls nonexistent RPC `cohost.community.note.set`)
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Open **Stream Manager → Chat** → click a viewer's name to open their person card → type a note in **Your note** and blur / save.
- **Cause:**
  - `apps/videorc/src/screens/stream_manager/person_card.rs:391-395` calls `"cohost.community.note.set"` with `{ "personId": person_id, "note": trimmed }`.
  - No `"cohost.community.note.set"` handler exists in `crates/videorc-backend/src/main.rs:12803-12885`. The backend method is `"cohost.community.update"` taking `CommunityUpdateParams { person_id, note, status }` (`crates/videorc-backend/src/community.rs:396-403`).
  - Every save fails with `unknown-method`, AND because `person_card.rs:387` sets `self.note_saved = trimmed.clone()` optimistically before the RPC completes and never reverts it on failure, subsequent attempts to save the same text return early (`note_to_save` sees no change, line 384).
- **Electron behaviour:** `apps/desktop/src/renderer/src/components/community/person-card-body.tsx:335` calls `cohost.community.update` with `{ personId: person.id, note }`. (GPUI's Sidekick Community tab also calls `cohost.community.update` correctly at `apps/videorc/src/screens/sidekick/community.rs:745`.)
- **Suggested fix:** Call `"cohost.community.update"` with `json!({ "personId": person_id, "note": trimmed })`, and only update `self.note_saved` once the backend answers `Ok` (or roll it back on `Err`).

### 3.2 Marking or unmarking a viewer as a bot on the Stream Manager person card silently fails (calls nonexistent RPC `cohost.community.bot.set`)
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Open **Stream Manager → Chat** → click a viewer's name → click **Mark as bot** (or **Not a bot**).
- **Cause:**
  - `apps/videorc/src/screens/stream_manager/person_card.rs:462-477` (`toggle_bot`) calls `"cohost.community.bot.set"` with `{ "personId": person_id, "bot": next_bot }`.
  - No `"cohost.community.bot.set"` handler exists in `crates/videorc-backend/src/main.rs:12803-12885`. The backend expects `"cohost.community.update"` with `{ "personId": person_id, "status": "bot" | "normal" }` (`crates/videorc-backend/src/community.rs:396-403`).
  - Additionally, `person_card.rs:480-488` ignores `Err` completely, so the button clears `busy` and silently does nothing with no toast or error feedback.
- **Electron behaviour:** `apps/desktop/src/renderer/src/components/community/person-card-body.tsx:214-217` calls `cohost.community.update` with `{ personId: person.id, status: person.status === 'bot' ? 'normal' : 'bot' }`.
- **Suggested fix:** Call `"cohost.community.update"` with `json!({ "personId": person_id, "status": if next_bot { "bot" } else { "normal" } })`, and toast `Failure::Rpc(&error)` on failure.

### 3.3 Searching for a person to link on the Stream Manager person card ignores the search text (`"search"` instead of `"query"`)
- **Severity:** P2
- **Status:** CONFIRMED
- **User path:** Open **Stream Manager → Chat** → click a viewer's name → click **Link to another person** → type a viewer's name in the search box.
- **Cause:**
  - `apps/videorc/src/screens/stream_manager/person_card.rs:492-504` (`refresh_link_hits`) calls `"cohost.community.list"` with `json!({ "filter": "everyone", "search": query, "limit": 12 })`.
  - `CommunityListParams` (`crates/videorc-backend/src/community.rs:344-354`) defines the search field as `query: Option<String>` (serialized as `"query"`), not `"search"`. Serde ignores the unknown `"search"` key and treats `query` as `None`, so the backend always returns the unfiltered top 12 people regardless of what the user types.
- **Electron behaviour:** Sends `{ query, filter: 'everyone', ... }` (same as GPUI's Sidekick Community tab at `apps/videorc/src/screens/sidekick/mod.rs:1091`).
- **Suggested fix:** Rename `"search"` to `"query"` in `person_card.rs:501` (and omit it when empty).

### 3.4 Stream Manager person card surfaces raw backend error messages verbatim in toasts
- **Severity:** P3
- **Status:** CONFIRMED
- **User path:** Trigger any failed RPC action on the Stream Manager person card (save note, wave, forget person, forget memory — e.g. when offline, timed out, or backend returns an internal/SQLite error).
- **Cause:**
  - `apps/videorc/src/screens/stream_manager/person_card.rs:401-403, 438-440, 589-591, 653-655` wraps `RpcError` as `Failure::Sentence { text: &error.message, warning: false }` instead of `Failure::Rpc(&error)`.
  - `user_error_message` treats `Failure::Sentence` as pre-vetted user copy and passes `text` straight through as the toast description (`crates/videorc-app-core/src/user_error.rs:296-299`), bypassing `Failure::Rpc` sanitization (`user_error.rs:300-319`).
- **Suggested fix:** Pass `Failure::Rpc(&error)` to `toast_user_error` at all four call sites (plus `toggle_bot`).

---

## Group 4: Library → Cloud → Separate files (Cloud ISO)

**Files to touch:** `apps/videorc/src/screens/library/cloud.rs`, `apps/videorc/src/screens/library/cloud_iso.rs`, `crates/videorc-app-core/src/library/mod.rs`, `apps/videorc/src/main.rs`

### 4.1 Paid Cloud ISO ("Separate files") recordings can never be listed, imported, or cancelled in Library → Cloud
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Open a cloud talk show → in **Guests → Separate files**, opt in and enable Cloud ISO (`cloud.iso.enable`, `apps/videorc/src/screens/guests/iso.rs`) → record a take → open **Library → Cloud** to view and import the separate per-guest ISO files (or cancel an in-progress import).
- **Cause:** Four stacked contract breaks prevent the entire flow from working in production:
  1. **Listing is stubbed to `None` outside debug smoke seeds:** `apps/videorc/src/screens/library/cloud.rs:108-120` (`cloud_iso_for_item`) only reads `self.smoke_cloud_seed` under `#[cfg(debug_assertions)]` and otherwise returns `None`. Nothing in `apps/videorc/src/screens/library/` calls `cloud.iso.status` or `cloud.iso.imports` (`crates/videorc-backend/src/main.rs:15187, 15251`), and the `"cloud.iso.import"` progress event (`crates/videorc-backend/src/main.rs:15237`) is missing from both `LIBRARY_EVENTS` (`crates/videorc-app-core/src/library/mod.rs:84-90`) and `backend_events()` (`apps/videorc/src/main.rs:1700-1728`), so the backend socket filter drops it.
  2. **Import omits required `showId` and custom folder `outputDirectoryCapability`:** `apps/videorc/src/screens/library/cloud_iso.rs:139` sends `backend.request("cloud.iso.import", json!({ "takeId": take_id }))`. The backend's `IsoImportParams` (`crates/videorc-backend/src/cloud_control_web.rs:2943-2950`, `deny_unknown_fields`) requires `show_id: String` (`"showId"`), so every call fails deserialization (`missing field 'showId'`). It also never issues an `OutputDirectory` capability for a custom Recordings folder (unlike `cloud.rs:383-392` and `cloud_archive.rs:157-166`).
  3. **Cancel calls a nonexistent RPC method:** `apps/videorc/src/screens/library/cloud_iso.rs:178-181` sends `"cloud.iso.import.cancel"`, whereas the backend handler is `"cloud.iso.cancelImport"` (`crates/videorc-backend/src/main.rs:15259`).
- **Electron behaviour:** `apps/desktop/src/renderer/src/components/tabs/library-cloud-iso.tsx:137-232` fetches `cloud.iso.imports` and per-show `cloud.iso.status`, subscribes to `cloud.iso.import` events, authorizes `outputDirectoryHandle` into `outputDirectoryCapability`, sends `cloud.iso.import` with `{ showId, takeId, outputDirectoryCapability? }`, and cancels via `cloud.iso.cancelImport` with `{ jobId }`.
- **Suggested fix:** Add `"cloud.iso.import"` to `LIBRARY_EVENTS`, wire real `cloud.iso.status` + `cloud.iso.imports` loading and event updates into `LibraryScreen` (using existing wire types in `crates/videorc-app-core/src/guests/iso.rs`), pass `showId` + optional `outputDirectoryCapability` to `cloud.iso.import`, and rename `"cloud.iso.import.cancel"` to `"cloud.iso.cancelImport"`.

---

## Group 5: Images & Sounds imports + HTML banner host gap

**Files to touch:** `apps/videorc/src/screens/images_sounds/images.rs`, `apps/videorc/src/screens/images_sounds/sounds.rs`, `crates/videorc-app-core/src/client/timeouts.rs`, `crates/videorc-page-host/src/lib.rs` (plus app bootstrap wiring for HTML overlays)

### 5.1 HTML banners imported via "Import HTML…" never render anywhere in GPUI (and HTML overlay folders cannot be selected)
- **Severity:** P1
- **Status:** CONFIRMED
- **User path:** Open **Images → Banners** → click **Import HTML…** → select a folder with `index.html` (blocked by picker) or a single `.html` file → toggle **Show** on the imported HTML banner.
- **Cause:**
  - `apps/videorc/src/screens/images_sounds/images.rs:886-909` exposes an active **Import HTML…** action (`banners.importHtml`), disabling directory selection (`directories: false`) because `InputDirectory` is not yet wired in `videorc-app-core::resources::capability::ResourceKind`.
  - On the backend (`crates/videorc-backend/src/html_overlay.rs:1-16`, `backend_authority.rs:274`), HTML banners require the desktop shell to subscribe to `htmlOverlays.targets`, render the HTML page offscreen in a sandboxed webview, upload BGRA frames to the backend's loopback `/html-overlays/frame` endpoint, and report host health via `htmlOverlays.host.report` (`AdminOnly`).
  - In GPUI, `crates/videorc-page-host/src/lib.rs:1-3` is still an empty placeholder ("Empty until plan 260 S1.7"), and nothing in `apps/videorc` or `crates/videorc-app-core` listens to `htmlOverlays.targets`, uploads frames, or calls `htmlOverlays.host.report`. Showing an imported HTML banner never produces a single frame on preview, recording, or stream.
- **Electron behaviour:** `apps/desktop/src/main/index.ts:17227` supports both `.html` files (`input-file`) and overlay folders (`input-directory`), and `apps/desktop/src/main/html-overlay-host.ts` + `index.ts:8792` renders targets offscreen, uploads frames, and calls `htmlOverlays.host.report`.
- **Suggested fix:** Either implement and wire the GPUI HTML overlay host (Plan 260 S1.7 + `InputDirectory` capability) or gate/hide **Import HTML…** with an explicit unsupported notice until the host ships so users are not led into a dead feature.

### 5.2 Banner, Takeover, Background, and Sound imports silently swallow all failures and abort multi-file batches on the first bad file
- **Severity:** P2
- **Status:** CONFIRMED
- **User path:** In **Images** or **Sounds**, import an unsupported, corrupt, or oversized file (or hit the banner/soundboard count limit, or drop 5 files where the first is invalid).
- **Cause:**
  - **Banners (`banners.importImage` / `banners.importHtml`):** `apps/videorc/src/screens/images_sounds/images.rs:941-946` ends with `let _ = job.await;` — every capability or backend refusal is silently dropped with zero UI feedback.
  - **Takeovers (`screens.importImage`):** `apps/videorc/src/screens/images_sounds/images.rs:1025-1044` uses `?` inside `for path in paths` (aborting all remaining files if an earlier file fails) and then discards the result with `let _ = job.await;`.
  - **Backgrounds (`backgrounds.import`):** `apps/videorc/src/screens/images_sounds/images.rs:1575-1577` handles `if let Ok(Ok(asset)) = result` with no `else` branch, silently dropping any import failure.
  - **Sounds (`sounds.import`):** `apps/videorc/src/screens/images_sounds/sounds.rs:575-594` uses `?` inside `for path in paths` (aborting remaining sounds on first failure) and discards the result with `let _ = job.await;`.
  - **Timeout mismatch:** `crates/videorc-app-core/src/client/timeouts.rs:41-52` gives `screens.importImage`, `banners.importImage`, and `sounds.import` 45 s, but omits `backgrounds.import` (Electron uses 60 s at `apps/desktop/src/main/index.ts:17846, 17905`) and `banners.importHtml` (up to 64 MB / 512 files copied), leaving both on the 30 s default.
- **Electron behaviour:** Each importer collects per-file errors without aborting remaining files in a batch and posts a user-facing toast/alert with the refusal reason; `backgrounds.import` uses a 60 s timeout.
- **Suggested fix:** Continue the `for path in paths` loops on per-file errors, surface failures via `toast_user_error` (preserving intentional backend refusal sentences like size/count/format limits while sanitizing unexpected `RpcError`s), and add `backgrounds.import` (60 s) and `banners.importHtml` (45 s) to `timeouts.rs`.

---

## Group 6: Linux managed asset roots (`Screens` and `Banners` paths)

**Files to touch:** `apps/videorc/src/screens/scene/stage/mod.rs`, `apps/videorc/src/screens/scene/banners.rs`, `apps/videorc/src/screens/studio/show_stage/program.rs`, `apps/videorc/src/main.rs` (threading `managed_asset_roots` or reading from `BackendState`)

### 6.1 On Linux, Banner thumbnails/stage overlays and Talk-Show Takeover previews look in `~/.config/Videorc` instead of `~/.videorc`, ignoring `BackendBootstrap.managedAssetRoots`
- **Severity:** P2
- **Status:** CONFIRMED
- **User path:** On a standard Linux install (no `--profile` flag), import a Banner or a Takeover (Screen) image, then open **Scene** (to inspect/arrange banners) or activate a Takeover during a Cloud Talk Show (**Studio → Show stage → Program monitor**).
- **Cause:**
  - On Linux without `--profile`, GPUI's `default_user_data_dir()` is `$XDG_CONFIG_HOME/Videorc` (`~/.config/Videorc`, `crates/videorc-app-core/src/paths.rs:115-121`).
  - GPUI only sets `VIDEORC_DATABASE_PATH` for isolated `--profile` launches (`crates/videorc-app-core/src/process.rs:1074`), so on normal Linux launches the backend opens `~/.videorc/videorc.sqlite3` (`crates/videorc-backend/src/storage.rs:11122-11124`) and writes managed files to `~/.videorc/Screens/` and `~/.videorc/Banners/` (`storage.rs:8786-8811`).
  - The backend explicitly sends `managedAssetRoots: { screens, banners, sounds }` in `BackendBootstrap` (`crates/videorc-backend/src/backend_authority.rs:67-86`, `crates/videorc-backend/src/main.rs:1431-1437`) specifically to fix this Linux split (Electron release test 146, plan 0005).
  - `videorc-app-core` parses `bootstrap.managed_asset_roots` (`crates/videorc-app-core/src/process.rs:132, 211`), but **no production code in `apps/videorc` reads it**. Instead, three UI readers hardcode `user_data_dir`:
    - `apps/videorc/src/screens/scene/stage/mod.rs:162, 710` (`user_data_dir.join("Banners").join(file)`)
    - `apps/videorc/src/screens/scene/banners.rs:582` (`super::stage::banner_file(&self.user_data_dir, &banner.thumbnail_file)`)
    - `apps/videorc/src/screens/studio/show_stage/program.rs:436` (`user_data_dir.join("Screens").join(name)`)
  - Every lookup points to a non-existent path under `~/.config/Videorc/`, leaving banner thumbnails, Scene editor banner previews, and Talk-Show takeover previews missing on Linux.
- **Electron behaviour:** Electron main reads `bootstrap.managedAssetRoots.{screens,banners,sounds}` and serves `videorc-asset://screen|banner|sound/<file>` from those roots instead of `app.getPath('userData')` (`crates/videorc-backend/src/backend_authority.rs:67-85`).
- **Suggested fix:** Resolve `Banners` and `Screens` files from `backend.borrow().bootstrap().and_then(|b| b.managed_asset_roots.as_ref())`, falling back to `user_data_dir.join(...)` only when `managed_asset_roots` is absent (tests/seeds).

---

## Group 7: Notifications — YouTube thumbnail upload failures

**Files to touch:** `apps/videorc/src/main.rs`, `apps/videorc/src/screens/notifications/mod.rs`, `apps/videorc/src/screens/notifications/routing.rs`

### 7.1 Failed YouTube custom thumbnail uploads during Go Live are silently dropped (no notification and no Retry action)
- **Severity:** P2
- **Status:** CONFIRMED
- **User path:** Select a custom YouTube thumbnail in **Destinations → Stream details**, then click **Go Live** when YouTube rejects or fails the thumbnail upload (e.g. unverified channel, API error, quota/transient failure).
- **Cause:**
  - After creating the broadcast, the backend uploads the thumbnail asynchronously and emits `"streamTargets.youtube.thumbnail"` (`crates/videorc-backend/src/main.rs:3514`).
  - `crates/videorc-app-core/src/notices/sources/platforms.rs:339-435` already implements `youtube_thumbnail_failure`, `youtube_thumbnail_set`, and the retry payload for `"streamTargets.youtube.thumbnail.retry"`.
  - However, `"streamTargets.youtube.thumbnail"` is omitted from `backend_events()` in `apps/videorc/src/main.rs:1700-1728` (so the backend drops it via `events.setIncluded`), omitted from `hub_reads()` in `apps/videorc/src/screens/notifications/mod.rs:189-203`, and never matched in `apps/videorc/src/screens/notifications/routing.rs:113+`; `"streamTargets.youtube.thumbnail.retry"` is never called anywhere in `apps/videorc`.
  - The streamer goes live with YouTube's auto-generated frame instead of their chosen thumbnail without ever being told the upload failed or given a Retry button.
- **Electron behaviour:** `apps/desktop/src/renderer/src/hooks/use-studio.tsx:9588` listens for `streamTargets.youtube.thumbnail`, posts a failure notification, and wires its Retry button to `streamTargets.youtube.thumbnail.retry` (`apps/desktop/src/renderer/src/lib/notifications/sources/platforms.ts:313`).
- **Suggested fix:** Include `"streamTargets.youtube.thumbnail"` in `backend_events()` and `hub_reads()`, route it to `sources::platforms::youtube_thumbnail_failure` / `youtube_thumbnail_set` in `notifications/routing.rs`, and wire the Retry notification action to call `streamTargets.youtube.thumbnail.retry`.

---

## Group 8: Live Captions error mapping

**Files to touch:** `apps/videorc/src/screens/captions/feed.rs`

### 8.1 Live Captions displays raw internal RPC error strings (`"captions.start failed: ... (code)"`) as the alert title
- **Severity:** P2
- **Status:** CONFIRMED
- **User path:** Enable Live Captions and start a session (or click **Retry** on **Captions**) when `captions.start` fails with an RPC error (offline, timeout, entitlement/backend refusal).
- **Cause:**
  - `apps/videorc/src/screens/captions/feed.rs:394` handles `Ok(Err(error))` with `Some(error.to_string())`.
  - `RpcError::Display` (`crates/videorc-app-core/src/client/socket.rs:104-111`) formats as `"{} failed: {} ({})"` — exposing the raw RPC method name, raw backend message, and internal error code (e.g. `"captions.start failed: ... (not-connected)"`).
  - `apps/videorc/src/screens/captions/page.rs:566-573` renders `start_error` verbatim as the destructive `Alert` title.
- **Suggested fix:** Format `Ok(Err(error))` through `user_error_message(Failure::Rpc(&error), Some(UserErrorContext { action: "start", object: "live captions" }))` (matching other screens).

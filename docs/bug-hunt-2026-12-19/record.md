# GPUI Bug Hunt — `record` Lane

- **Base commit**: `origin/main` @ `578f12c3a` (v0.39.8)
- **Worktree**: `/home/orcdev/projects/videorc-hunt-record` (read-only audit)
- **Summary**: 13 findings — **4 P1**, **8 P2**, **1 P3** (all **CONFIRMED** from source)
- **Excluded (already fixed / in review)**: #3218, #3226, #3227, #3230, #3231, #3232, #3235, #3236, #3237

Findings are grouped by the files a fixer would touch so each group can land as one PR.

---

## Group 1 — Avatar: Import moves (AdminOnly RPC sent on Renderer socket)

**Files a fixer touches**:
- `apps/videorc/src/screens/avatar/look.rs`
- `apps/videorc/src/screens/avatar/mod.rs`
- `apps/videorc/src/main.rs` (pass `watch::Receiver<BackendState>` into `AvatarScreen::new` if not already held)

### 1.1 Avatar → "Import moves…" always fails and shows raw `"This backend method is restricted to Electron main."`
- **Severity**: P1 | **Status**: CONFIRMED
- **User path**:
  1. Open **Avatar** → **Look** (Alive mode) and click **Import moves…** (or press `I`).
  2. Pick a valid page-pet pack folder.
  3. The import always fails, deletes the copied folder, and renders the raw internal error `"This backend method is restricted to Electron main."` inline under the importer.
- **Cause**:
  - `apps/videorc/src/screens/avatar/look.rs:686-688` calls `self.studio.backend().request("cohost.pet.import", json!({ "folderToken": token }))` on the **Renderer** socket.
  - `crates/videorc-backend/src/backend_authority.rs:163, 285` puts `"cohost.pet.import"` in `admin_only_method`, rejecting any non-`BackendRole::Admin` call with `MethodAdmissionError::AdminOnly` (`"This backend method is restricted to Electron main."`, lines 40–42).
  - `apps/videorc/src/screens/avatar/look.rs:691-708` deletes the copy and writes `screen.look_ui.import_error = Some(reason)` verbatim (also surfacing raw `std::io::Error::to_string()` from `copy_pet_folder` at `look.rs:881-921`).
- **Electron behaviour**: `apps/desktop/src/main/index.ts:17569-17570` called `requestBackendAdmin<BuddyPetSummary>('cohost.pet.import', { folderToken }, 60_000)` on the admin socket.
- **Suggested fix**: Hold `watch::Receiver<BackendState>` on `AvatarScreen` and send `"cohost.pet.import"` through `videorc_app_core::desktop::camera_extension::admin_request(&bootstrap, "cohost.pet.import", json!({ "folderToken": token }), Duration::from_secs(60))`. Map unexpected transport/filesystem errors to a plain user sentence while preserving backend validation refusals.

---

## Group 2 — Linux managed asset roots & Health support bundle export

**Files a fixer touches**:
- `apps/videorc/src/screens/health/actions.rs`
- `apps/videorc/src/screens/scene/stage/mod.rs`
- `apps/videorc/src/screens/scene/banners.rs`
- `apps/videorc/src/screens/studio/show_stage/program.rs`
- `apps/videorc/src/screens/scene/mod.rs` / `apps/videorc/src/screens/studio/show_stage/mod.rs` (thread `bootstrap.managed_asset_roots` or backend data root)

### 2.1 Linux: Banner images on Scene stage/inspector, Takeover images in Show stage Program monitor, and Health "Show in folder" for support bundles all fail due to `~/.config/Videorc` vs `~/.videorc` mismatch
- **Severity**: P1 | **Status**: CONFIRMED
- **User path**:
  - **Health**: On Linux, open **Health** → **Export support bundle** → click **Show in folder**. Always fails with `"Only an exported support bundle can be revealed."`
  - **Scene**: On Linux, import a banner image in **Images**, open **Scene** → **Banners** and select/show the banner. Both the Banners list thumbnail and the banner image on the Scene canvas fail to load.
  - **Show stage**: On Linux, activate a takeover image during a talk show. The Show stage Program monitor cannot load the takeover image.
- **Cause**:
  - On Linux (default non-isolated profile), `crates/videorc-app-core/src/paths.rs:114-120` resolves `user_data_dir` to `~/.config/Videorc`, while the backend's `platform_default_database_path()` (`crates/videorc-backend/src/storage.rs:11122-11125`) is `~/.videorc/videorc.sqlite3`.
  - The backend writes `support-bundles/` (`crates/videorc-backend/src/support_bundle.rs:640-644`), `Banners/` (`crates/videorc-backend/src/storage.rs:8801-8810`), and `Screens/` (`crates/videorc-backend/src/storage.rs:8786-8795`) beside its database (`~/.videorc/...`). It explicitly exports `managedAssetRoots: { screens, banners, sounds }` in `BackendBootstrap` (`crates/videorc-backend/src/main.rs:1425`, `backend_authority.rs:71-76`), and `videorc-app-core` parses `bootstrap.managed_asset_roots` (`crates/videorc-app-core/src/process.rs:132, 211`), yet **nothing in `apps/videorc` reads it**.
  - Instead, all three sites hardcode `user_data_dir.join(...)`:
    - `apps/videorc/src/screens/health/actions.rs:84, 136-139`: `let root = self.paths.user_data_dir.join("support-bundles");` fails `path.parent()? != root` against `~/.videorc/support-bundles/...`.
    - `apps/videorc/src/screens/scene/stage/mod.rs:161-162, 710` and `apps/videorc/src/screens/scene/banners.rs:582`: `user_data_dir.join("Banners").join(file)` misses `~/.videorc/Banners/<file>`.
    - `apps/videorc/src/screens/studio/show_stage/program.rs:429-437`: `user_data_dir.join("Screens").join(name)` misses `~/.videorc/Screens/<name>`.
- **Electron behaviour**: Electron fixed this exact Linux regression (release test 146, plan 0005) by reading `bootstrap.managedAssetRoots.{screens,banners}` for `videorc-asset://` (`backend_authority.rs:71-76`) and deriving the support-bundle reveal root from `dirname(databasePath)` (`apps/desktop/src/main/support-bundle-reveal.ts:15-17`).
- **Suggested fix**: Resolve `Banners` and `Screens` from `bootstrap.managed_asset_roots` (falling back to `user_data_dir` only if absent), and derive the support-bundle reveal root from the backend data directory (e.g., parent of `bootstrap.managed_asset_roots.screens` or a `support_bundles` root in `ManagedAssetRoots`).

### 2.2 Health → "Export support bundle" drops all app logs, runtime info, and preview surface diagnostics, and records the wrong app version
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. On any platform (macOS, Linux, Windows), open **Health** and click **Export support bundle**.
  2. Open the exported `videorc-support-bundle-*.json`. `rendererDiagnostics` is null/absent (no app logs, no runtime info, no preview surface status) and `app.version` reports the backend crate version (`0.9.0`) instead of the desktop app version (`0.39.x`).
- **Cause**:
  - `apps/videorc/src/screens/health/actions.rs:61` sends top-level keys `{ "runtimeInfo": ..., "nativePreviewSurfaceStatus": ..., "logs": ... }` to `diagnostics.supportBundle.export`.
  - `crates/videorc-backend/src/support_bundle.rs:28-38` defines `SupportBundleExportParams` with `app_version: Option<String>` (`appVersion`) and `renderer_diagnostics: Option<Value>` (`rendererDiagnostics`). Without `deny_unknown_fields`, serde silently discards the top-level fields and leaves both `app_version` and `renderer_diagnostics` as `None`.
- **Electron behaviour**: `apps/desktop/src/renderer/src/hooks/use-studio.tsx:14612-14635` wrapped runtime info, preview surface status, and diagnostics inside `rendererDiagnostics` and passed `appVersion`.
- **Suggested fix**: Send `json!({ "appVersion": crate::app::update_feed::running_version(), "rendererDiagnostics": { "runtimeInfo": runtime_info, "nativePreviewSurfaceStatus": telemetry.preview_surface, "logs": logs } })` in `health/actions.rs:61`.

---

## Group 3 — Library → Cloud → Separate files (Cloud ISO)

**Files a fixer touches**:
- `apps/videorc/src/screens/library/cloud.rs`
- `apps/videorc/src/screens/library/cloud_iso.rs`
- `apps/videorc/src/screens/library/mod.rs`
- `apps/videorc/src/main.rs` (add `"cloud.iso.import"` to `backend_events()` / `LIBRARY_EVENTS`)

### 3.1 Library → Cloud → "Separate files" (Cloud ISO) never shows in release builds, and both Import and Cancel RPC calls fail
- **Severity**: P1 | **Status**: CONFIRMED
- **User path**:
  1. Record a Talk Show with **Separate files** (Cloud ISO) enabled, then open **Library → Cloud**.
  2. The **Separate files** section never appears under the cloud take in real runs (only behind a `#[cfg(debug_assertions)]` smoke seed).
  3. Even if rendered, clicking **Import separate files** always fails with `"Couldn't import the separate files."`, and clicking **Cancel** always fails with `"Couldn't cancel the import."`.
- **Cause**:
  - `apps/videorc/src/screens/library/cloud.rs:108-120` (`cloud_iso_for_item`) returns `None` unconditionally outside `#[cfg(debug_assertions)]` `smoke_cloud_seed`. Neither `cloud.iso.status` nor `cloud.iso.imports` is ever fetched by `LibraryScreen`, and `"cloud.iso.import"` is not subscribed in `LIBRARY_EVENTS` / `backend_events()`.
  - `apps/videorc/src/screens/library/cloud_iso.rs:139` sends `"cloud.iso.import"` with `{ "takeId": take_id }` — missing the required `showId` field in `IsoImportParams` (`crates/videorc-backend/src/cloud_control_web.rs:2943-2945`, `pub show_id: String`), so backend deserialization always fails. It also omits `outputDirectoryCapability`, which would ignore any custom Recordings folder configured in Output.
  - `apps/videorc/src/screens/library/cloud_iso.rs:178-181` calls `"cloud.iso.import.cancel"`, which does not exist in `crates/videorc-backend/src/main.rs`; the backend method is `"cloud.iso.cancelImport"` (`crates/videorc-backend/src/main.rs:15259`).
- **Electron behaviour**: `apps/desktop/src/renderer/src/components/tabs/library-cloud-iso.tsx:137-228` loaded `cloud.iso.imports`, listened to `cloud.iso.import` events, sent `{ showId, takeId, outputDirectoryCapability }` to `cloud.iso.import`, and called `cloud.iso.cancelImport`.
- **Suggested fix**: Wire `LibraryScreen` to load `cloud.iso.status` / `cloud.iso.imports` and follow `cloud.iso.import` events (adding `"cloud.iso.import"` to `LIBRARY_EVENTS`), pass `showId` and `outputDirectoryCapability` to `cloud.iso.import`, and rename `"cloud.iso.import.cancel"` to `"cloud.iso.cancelImport"`.

---

## Group 4 — Agent / Sidekick Videorc Camera setting

**Files a fixer touches**:
- `crates/videorc-app-core/src/studio/agent_settings.rs`

### 4.1 Turning Videorc Camera on or off via AI Agents (MCP) or `/sidekick` always fails with unknown RPC method
- **Severity**: P1 | **Status**: CONFIRMED
- **User path**:
  1. Connect an AI agent (or invoke `/sidekick`) and ask it to enable or disable **Videorc Camera** (`videorcCamera: true` / `false`).
  2. The backend rejects the request because the RPC method does not exist, returning the raw backend error to the agent/user.
- **Cause**:
  - `crates/videorc-app-core/src/studio/agent_settings.rs:532-540` calls `self.backend.virtual_camera_request("virtualCamera.enable", Value::Null)` / `"virtualCamera.disable"`, which forwards verbatim to `BackendClient::request` (`crates/videorc-app-core/src/studio/backend.rs:584-590`).
  - Neither `"virtualCamera.enable"` nor `"virtualCamera.disable"` exists in `crates/videorc-backend/src/main.rs`. The real backend RPC is `"virtualCamera.set"` with `{ "on": true | false }` (`crates/videorc-backend/src/main.rs:18408-18420`).
- **Electron behaviour**: `apps/desktop/src/renderer/src/hooks/use-virtual-camera.ts:130` (and GPUI's `output/mod.rs:1355`, `command_palette/mod.rs:1472`, `health/actions.rs:113`) all call `"virtualCamera.set"` with `{ "on": on }`.
- **Suggested fix**: Replace lines 533–540 in `agent_settings.rs` with `self.backend.virtual_camera_request("virtualCamera.set", json!({ "on": on })).await`.

---

## Group 5 — First-run setup ("Your look")

**Files a fixer touches**:
- `apps/videorc/src/screens/first_run/mod.rs`

### 5.1 First-run setup "Your look": Camera shape and Orientation never save or apply to Studio (and replay ignores current settings)
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. Launch Videorc on a fresh profile (or click **Settings → General → Run setup again…**).
  2. On step **Your look**, pick **Circle** or **Rounded** for Camera shape, or switch Orientation to **Vertical 9:16** and click **Continue** (without clicking a layout card afterwards).
  3. Finish setup and enter Studio: the camera is still **Rectangle** and the orientation is still **Horizontal 16:9**.
- **Cause**:
  - `apps/videorc/src/screens/first_run/mod.rs:2362-2389`: `first-run-shape`'s `on_change` only mutates `this.camera_shape` in local UI state (changing only the miniature card diagram) and never calls `studio.apply_camera_preset(camera_shape_patch(...))`.
  - `apps/videorc/src/screens/first_run/mod.rs:2335-2360`: `first-run-orientation`'s `on_change` only mutates `this.orientation` locally and never calls `studio.switch_orientation(...)` or updates `this.layout_preset` to match the new orientation.
  - `apps/videorc/src/screens/first_run/mod.rs:653-681` (`open_replay`): does not seed `orientation`, `camera_shape`, `layout_preset`, or `live_background` from the current `StudioSnapshot`, so replaying setup always shows hardcoded `Horizontal` / `Rectangle` / `None`.
- **Electron behaviour**: `apps/desktop/src/renderer/src/components/first-run/look-step.tsx:96-98` wrote every look choice (orientation, layout, shape, background) straight to Studio state on click and initialized controls from current capture config.
- **Suggested fix**: In `first-run-shape` `on_change`, commit `camera_shape_patch(value)` through `studio.apply_camera_preset`; in `first-run-orientation` `on_change`, call `studio.switch_orientation(vertical)` (updating `layout_preset`); and hydrate initial look fields from `self.studio.snapshot()` in `open_replay` / `open_first_run`.

---

## Group 6 — Images & Sounds (silent import failures & stuck Play state)

**Files a fixer touches**:
- `apps/videorc/src/screens/images_sounds/images.rs`
- `apps/videorc/src/screens/images_sounds/sounds.rs`

### 6.1 Images & Sounds: Every import error (Banners, Takeovers, Backgrounds, Sounds) is silently swallowed, and multi-file imports abort remaining files on first failure
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. Open **Images** or **Sounds** and try importing an invalid, oversized, too-long, or over-limit file (or drop multiple files where the first one is invalid).
  2. The button spinner finishes and resets to idle with **no toast, alert, or error message**; if multiple takeovers or sounds were selected/dropped and file 1 fails, files 2..N are silently skipped.
- **Cause**:
  - `apps/videorc/src/screens/images_sounds/images.rs:944-949` (`import_banner`), `:1045-1051` (`run_takeover_import`), `:1576-1579` (`import_background`), and `apps/videorc/src/screens/images_sounds/sounds.rs:593-599` (`run_sound_import`) all discard the `Result` returned by `job.await` (`let _ = job.await;` or `if let Ok(Ok(asset)) = result`).
  - Both `run_takeover_import` (`images.rs:1025-1044`) and `run_sound_import` (`sounds.rs:576-592`) use `?` inside `for path in paths`, exiting the loop on the first error instead of continuing with the remaining files.
- **Electron behaviour**: `apps/desktop/src/renderer/src/hooks/use-studio.tsx:14483` and `apps/desktop/src/renderer/src/lib/soundboard-actions.ts:212-227` toasted the backend's refusal sentence for each failed file via `toastUserError` and continued importing subsequent files unless a count limit was hit.
- **Suggested fix**: Surface failed imports through `toast_user_error` + `self.studio.post_press_answers(...)` (matching the existing drop-refusal and starter-restore toasts in the same files), and handle errors per-file inside the `for path in paths` loops so valid files still import.

### 6.2 Sounds page: Play button stays permanently stuck on Stop after a sound finishes, and remote/Studio edits never sync
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. Open **Sounds** (`⇧⌘S`) and click Play on a sound row.
  2. Let the 1–2 second sound finish playing.
  3. The row's button remains stuck showing **Stop** indefinitely. Clicking it again sends a no-op `sounds.stop` instead of playing the sound, requiring two clicks to replay any sound.
- **Cause**:
  - `apps/videorc/src/screens/images_sounds/sounds.rs:342-359` (`play_or_stop`) inserts `id` into `self.playing` when starting playback.
  - `SoundsPanel::new` (`apps/videorc/src/screens/images_sounds/sounds.rs:89-135`) never subscribes to `studio.backend().subscribe()` for `"sounds.playback"` or `"sounds.changed"` (both events are already in `backend_events()` via `screens::studio::soundboard::EVENTS`). Nothing ever clears `self.playing` when playback ends, nor updates `self.board` when modified from Studio or a remote.
- **Suggested fix**: Subscribe `SoundsPanel` to `"sounds.playback"` (rebuilding `self.playing` from `playback.voices` like `SoundboardSection` does in `apps/videorc/src/screens/studio/soundboard/mod.rs:255-261`) and `"sounds.changed"` (updating `self.board`).

---

## Group 7 — Studio Takeover & Sources Sounds live event sync

**Files a fixer touches**:
- `apps/videorc/src/screens/studio/takeover.rs`
- `apps/videorc/src/screens/sources/mod.rs`

### 7.1 Studio → Takeover never updates after adding/editing/deleting takeovers in Images or toggling via Remote/Agents
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. In **Studio**, click **Add in Images** under **Takeover** (when empty) or open **Images** (`⇧⌘G`).
  2. Import, rename, reorder, or delete a takeover image, then return to **Studio** (`⌘1`).
  3. **Takeover** in Studio still says `"No takeovers yet."` (or shows the stale list) until Videorc is restarted or the backend reconnects. Activating/clearing a takeover via Stream Deck, Phone Remote, or an Agent also leaves Studio's takeover button out of sync.
- **Cause**:
  - `apps/videorc/src/screens/studio/takeover.rs:113-135` (`TakeoverSection::new`) only calls `section.refresh(cx)` once at construction and when `TakeoverLink` (connection state) changes.
  - It never subscribes to `"screens.changed"` or `"screens.active.changed"`, even though the backend emits both (`crates/videorc-backend/src/main.rs:11421, 18298`) and both are already included in `STUDIO_EVENTS` (`crates/videorc-app-core/src/studio/mod.rs`).
- **Electron behaviour**: `apps/desktop/src/renderer/src/hooks/use-studio.tsx:9382-9387` subscribed to both `screens.changed` and `screens.active.changed`.
- **Suggested fix**: Subscribe `TakeoverSection` to `backend.subscribe()` and update `self.screens` on `"screens.changed"` and `self.active` on `"screens.active.changed"`.

### 7.2 Sources → Audio → Sounds channel stays stale when soundboard volume or "Hear sounds yourself" changes outside Sources
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. Open **Studio** (or use a Remote/Agent) and change the Soundboard volume or toggle **Hear sounds yourself**.
  2. Open **Sources** (`⌘2`) and check the **Sounds** strip under Audio.
  3. The slider and **Hear sounds yourself** switch still show the old values from launch (and interacting with one pushes stale state).
- **Cause**:
  - `apps/videorc/src/screens/sources/mod.rs:747-790, 845-875` loads `self.board` once via `sounds.list` and never subscribes to `"sounds.changed"` (already included in `backend_events()`).
- **Suggested fix**: Subscribe `SourcesPanel` to `"sounds.changed"` (or refresh `self.board` on `sounds.changed` / `set_active(true)`) so `self.board` and `self.sounds_gain` stay current.

---

## Group 8 — Captions raw internal RPC error text

**Files a fixer touches**:
- `apps/videorc/src/screens/captions/feed.rs`

### 8.1 Captions page displays raw internal RPC method name and error code when Live Captions fail to start
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. Open **Captions** (`⌘4`) and turn on **Live captions** (or press **Retry**) when the backend rejects or drops `captions.start`.
  2. A destructive Alert displays raw internal text such as `"captions.start failed: ... (captions-start-failed)"` or `"captions.start failed: backend socket closed (not-connected)"`.
- **Cause**:
  - `apps/videorc/src/screens/captions/feed.rs:394` stores `Ok(Err(error)) => Some(error.to_string())` in `this.start_error`, which `apps/videorc/src/screens/captions/page.rs:566-573` renders directly in an `Alert::new("captions-start-error").title(error)`.
  - `RpcError::fmt` (`crates/videorc-app-core/src/client/socket.rs:104-112`) formats as `"{method} failed: {message} ({code})"`.
- **Suggested fix**: Map `Ok(Err(error))` through `videorc_app_core::user_error::user_error_message(Failure::Rpc(&error), ...)` instead of `error.to_string()`.

---

## Group 9 — Scene "Set key…" false Wayland warning

**Files a fixer touches**:
- `apps/videorc/src/screens/scene/dialogs/setkey.rs`

### 9.1 Linux Wayland: Scene → "Set key…" always warns that global shortcuts don't work, even when the Wayland portal is active
- **Severity**: P2 | **Status**: CONFIRMED
- **User path**:
  1. On a Linux Wayland desktop with a working `xdg-desktop-portal` `GlobalShortcuts` portal, open a scene's `⋯` menu in **Studio** or **Scene** and click **Set key…**.
  2. The dialog displays a yellow warning alert and description claiming `"This Wayland session can't hear keys while Videorc is in the background, so a key for “…” won't work here."`, contradicting **Settings → Shortcuts** where global shortcuts work.
- **Cause**:
  - `apps/videorc/src/screens/scene/dialogs/setkey.rs:203` ignores `self.hotkeys.registration().unavailable` and hardcodes `unavailable_reason(cfg!(target_os = "linux"), wayland())`, which unconditionally returns `Some(...)` whenever `WAYLAND_DISPLAY` is set.
  - Meanwhile, `apps/videorc/src/app/hotkeys.rs:344-366` implements `ShortcutBackendKind::WaylandPortal` and sets `registration.unavailable` to `None` when the portal starts (which `apps/videorc/src/screens/settings/shortcuts.rs:297-305` correctly reads).
- **Suggested fix**: Replace `unavailable_reason(cfg!(target_os = "linux"), wayland())` in `setkey.rs:203` with `self.hotkeys.registration().unavailable`.

---

## Group 10 — Settings → About update button icon contrast

**Files a fixer touches**:
- `apps/videorc/src/screens/settings/about.rs`

### 10.1 Settings → About: "Restart & install" button draws its icon in `t.foreground` on a chrome primary fill (near-invisible in both Dark and Light themes)
- **Severity**: P3 | **Status**: CONFIRMED
- **User path**:
  1. Wait for an update to download, then open **Settings → About**.
  2. Look at the **Restart & install** button: its text is readable, but the leading refresh icon blends into the button fill (near-white `#f5f5f5` icon on light silver `#d7d7d7` fill in Dark mode; near-black `#0f0f0f` icon on dark charcoal `#262626` fill in Light mode).
- **Cause**:
  - `apps/videorc/src/screens/settings/about.rs:34, 62, 204-215`: `Button::new("update-install")` omits `.variant(...)`, so it uses `ButtonVariant::Default` (`crates/videorc-kit/src/button.rs:46-47, 275-281`), whose foreground ink is `t.chrome_fill_ink` (`#070707` dark / `#fafafa` light, `crates/videorc-kit/src/tokens.rs:281-282, 520-521`).
  - `about.rs:208` instead passes `ink = hsla(t.foreground)` to `icon(IconName::ArrowsClockwise, 16., ink)`.
- **Suggested fix**: Pass `hsla(t.chrome_fill_ink)` for the `UpdateRowControl::Install` button icon (matching `apps/videorc/src/screens/studio/takeover.rs:205`).

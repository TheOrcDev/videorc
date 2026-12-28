//! The smoke commands the GPUI app runs (plan 260 S2.5, from plan 220
//! S2.5a), as Electron main runs them in `runSmokePreviewMotionCommand`.
//!
//! The core runs the ones that need only the backend's admin credential and
//! the app's quit, with Electron's rules and answers:
//!
//! - `app-quit`: the app quits (the harness's quit never waits on a
//!   question). Answers `{"quitting":true}` before it goes.
//! - `authorize-smoke-resource`: a single-use backend resource capability
//!   for a file or directory inside `VIDEORC_SMOKE_STATE_DIR`, as
//!   `{capabilityId, kind, displayName}`.
//! - `backend-debug-rpc`: one allowlisted debug RPC on the admin credential.
//! - `inspect-backend-state-isolation`: whether the backend's sqlite,
//!   secrets and recordings live inside the smoke state directory, and the
//!   backend reports that database.
//! - `inspect-packaged-bundled-background` (a packaged app's harness only):
//!   the first bundled preset, registered with the backend and decoded, as
//!   `{id, name, fileName, managedAssetPath, assetUrl, decodedWidth,
//!   decodedHeight}` (`smoke:packaged`, `smoke:virtual-camera`).
//! - The preview lifecycle probe's quit guard (`SmokeAppQuitGuard`):
//!   `preview-lifecycle-attempt-app-quit` (an unrelated quit, prevented
//!   while `VIDEORC_PREVIEW_LIFECYCLE_PROBE=1` and not yet allowed) and
//!   `preview-lifecycle-allow-app-quit`.
//!
//! Everything else belongs to a part of the app the core does not hold. The
//! app hands each one in as a [`SmokeCommandHandler`] when it exists:
//!
//! - [`STUDIO_COMMANDS`]: the Studio's intents and state (`studio-*`, the
//!   capture source picks, the scenes, Upcoming), on S1.6a's Studio (L7).
//! - [`APP_WINDOW_COMMANDS`]: what needs a window, on the UI thread: the UI
//!   driver (`ui-*`, `capture-page`, `resize-window`: `apps/videorc/src/smoke`,
//!   L6), the shell's (`open-tab`, `main-window-*`: L4), the preview's (L1)
//!   and each window's as its screen lands.
//!
//! A known command nobody runs yet answers, by name, that it is not
//! supported ([`not_supported_message`]); none ever succeeds silently.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::admin::{ADMIN_TIMEOUT, AdminRpc};
use super::security::{
    resource_capability_id_valid, validate_smoke_backend_rpc_request,
    validate_smoke_resource_authorization,
};
use super::server::{CommandFuture, SmokeCommandRunner};
use super::vars;
use crate::process::IsolatedBackendPaths;

/// The commands the core runs; the handlers run the rest.
pub const IMPLEMENTED_COMMANDS: &[&str] = &[
    "app-quit",
    "authorize-smoke-resource",
    "backend-debug-rpc",
    "html-overlay-stats",
    "import-smoke-background",
    "import-smoke-scheduled-thumbnail",
    "import-takeover-image",
    "inspect-backend-state-isolation",
    "inspect-packaged-bundled-background",
    "preview-lifecycle-allow-app-quit",
    "preview-lifecycle-attempt-app-quit",
];

/// The Studio's commands (the Rust app's own names, plan 220 S3.1c to
/// S3.6a): what Electron's smokes reach through the renderer (`eval-js`,
/// `window.__videorcSmoke*`). The app's Studio handler takes exactly these.
pub const STUDIO_COMMANDS: &[&str] = &[
    "enable-synthetic-source",
    "gallery-seed-show-stage",
    "gallery-seed-vertical-stream",
    "preview-surface-scene-state",
    "scheduled-mutate",
    "scheduled-state",
    "select-camera-device",
    "select-camera-shape",
    "select-layout-preset",
    "select-microphone-device",
    "select-screen-device",
    "studio-ai-consent",
    #[cfg(debug_assertions)]
    "studio-avatar-parity-seed",
    "studio-background-remove",
    #[cfg(debug_assertions)]
    "studio-camera-state-seed",
    "studio-capture-configure",
    #[cfg(debug_assertions)]
    "studio-chat-seed",
    #[cfg(debug_assertions)]
    "studio-cohost-parity-calls",
    #[cfg(debug_assertions)]
    "studio-cohost-parity-seed",
    #[cfg(debug_assertions)]
    "studio-destinations-parity-seed",
    #[cfg(debug_assertions)]
    "studio-discord-parity-seed",
    "studio-go-live",
    #[cfg(debug_assertions)]
    "studio-library-cloud-parity-seed",
    #[cfg(debug_assertions)]
    "studio-live-audio-hold",
    #[cfg(debug_assertions)]
    "studio-live-sources-seed",
    "studio-microphone-mute",
    #[cfg(debug_assertions)]
    "studio-notices-seed",
    "studio-performance-check",
    "studio-privacy-add-app",
    "studio-privacy-state",
    "studio-put-setting",
    "studio-record",
    "studio-replay-buffer",
    "studio-room-fixture-devices",
    "studio-scene-apply",
    "studio-scene-background",
    #[cfg(debug_assertions)]
    "studio-scene-banners-parity-seed",
    "studio-scene-delete",
    "studio-scene-edit",
    "studio-scene-insert",
    "studio-scene-layout",
    "studio-scene-move",
    "studio-scene-save",
    "studio-scenes-state",
    "studio-screen-privacy",
    #[cfg(debug_assertions)]
    "studio-screen-privacy-seed",
    "studio-shortcut",
    "studio-state",
    "studio-stop",
    #[cfg(debug_assertions)]
    "studio-stream-manager-parity-seed",
    #[cfg(debug_assertions)]
    "studio-watchdog-seed",
    "windows-live-audio-harness",
];

/// Every command the app's window handlers take, Electron's names and the
/// Rust app's, kept sorted; the app's tests check its handlers take only
/// these.
pub const APP_WINDOW_COMMANDS: &[&str] = &[
    "account-sign-in",
    "account-sign-out",
    "account-state",
    "app-menu",
    "app-menu-activate",
    "app-menu-key",
    "apply-native-preview-host-commands",
    "blind-spots-set",
    "blind-spots-state",
    "camera-extension-request",
    #[cfg(debug_assertions)]
    "cameras-parity-seed",
    "captions-state",
    "captions-window-close",
    "captions-window-open",
    "captions-window-set-bounds",
    "captions-window-state",
    "capture-page",
    "capture-page-alpha",
    "comments-window-authority-probe",
    "comments-window-capture-page",
    "comments-window-click-message",
    "comments-window-close",
    "comments-window-command-trace",
    "comments-window-context-click-link",
    "comments-window-layout-metrics",
    "comments-window-open",
    "comments-window-push-delta",
    "comments-window-push-snapshot",
    "comments-window-reader-state",
    "comments-window-route-send-result",
    "comments-window-seed-cohost",
    "comments-window-seed-dashboard",
    "comments-window-seed-viewers",
    "comments-window-set-auto-show-activity",
    "comments-window-set-bounds",
    "comments-window-set-command-fixture",
    "comments-window-set-hidden-from-stream",
    "comments-window-set-highlight-anchor",
    "comments-window-set-smoke-marker",
    "comments-window-set-theme",
    "comments-window-set-view-mode",
    "comments-window-state",
    "comments-window-submit-message",
    "comments-window-toggle",
    "deep-link-apple-event",
    "deep-links-state",
    #[cfg(debug_assertions)]
    "destinations-upcoming-parity-seed",
    "destroy-native-preview-surface",
    "dispatch-preview-shortcut",
    "drain-native-preview-host-commands",
    "exercise-native-preview-scene",
    "exercise-native-preview-scene-after-surface-loss",
    "exercise-preview-click-focus",
    "first-run-state",
    "force-app-panic",
    "global-shortcuts-fire",
    "global-shortcuts-recorder",
    "global-shortcuts-state",
    #[cfg(debug_assertions)]
    "guests-page-offline",
    #[cfg(debug_assertions)]
    "health-alerts-parity-seed",
    "inspect-native-preview-bootstrap",
    "inspect-native-preview-live-background",
    "inspect-native-preview-runtime",
    "inspect-preview-stage-badges",
    #[cfg(debug_assertions)]
    "main-window-close",
    "main-window-focus",
    "main-window-id",
    "main-window-set-bounds",
    "main-window-set-hidden-from-stream",
    "main-window-set-smoke-marker",
    "main-window-state",
    "managed-asset-read",
    "measure-native-preview-surface",
    "measure-preview-motion",
    "minimize-window",
    "move-window",
    "native-preview-surface-status",
    "notes-window-close",
    "notes-window-open",
    #[cfg(debug_assertions)]
    "notes-window-parity-seed",
    "notes-window-play",
    "notes-window-save-document",
    "notes-window-set-bounds",
    #[cfg(debug_assertions)]
    "notes-window-set-capture-protection",
    #[cfg(debug_assertions)]
    "notes-window-set-minimized",
    "notes-window-state",
    "notifications-state",
    "obs-import-read",
    "open-layout-tab",
    "open-tab",
    #[cfg(debug_assertions)]
    "os-integration-2-parity-seed",
    #[cfg(debug_assertions)]
    "os-integration-parity-seed",
    "permissions-recheck",
    "permissions-relaunch",
    "permissions-request",
    "permissions-state",
    #[cfg(debug_assertions)]
    "preview-parity-seed",
    "preview-retry",
    "preview-route-set",
    "preview-route-state",
    "preview-surface-sample",
    "preview-toggle-open",
    "preview-window-close",
    "preview-window-open",
    "preview-window-os-close",
    "preview-window-report-dock-slot",
    "preview-window-report-permission-required",
    "preview-window-set-always-on-top",
    "preview-window-set-bounds",
    "preview-window-set-dock-overlay",
    "preview-window-set-mode",
    "preview-window-state",
    "preview-window-toggle",
    "raise-window",
    "resize-window",
    "restore-window",
    "resume-native-preview-surface",
    "ring-light-set",
    "ring-light-state",
    "room-switch-set",
    "runtime-info",
    "scene-stage-gesture",
    "scene-stage-key",
    #[cfg(debug_assertions)]
    "scene-stage-parity-seed",
    "scene-stage-reveal",
    "scene-stage-select",
    "scene-stage-state",
    "scroll-studio",
    "session-player-geometry",
    "session-player-open",
    "session-player-sample",
    #[cfg(debug_assertions)]
    "shell-dialogs-parity-seed",
    #[cfg(debug_assertions)]
    "status-item-activate",
    #[cfg(debug_assertions)]
    "status-item-state",
    #[cfg(debug_assertions)]
    "stream-manager-cards-composer-seed",
    "studio-dock-slot",
    // Gallery: scroll Studio to the Vertical stream panel (GPUI window).
    "studio-reveal-vertical-stream",
    #[cfg(debug_assertions)]
    "studio-room-picker-parity-seed",
    #[cfg(debug_assertions)]
    "studio-soundboard-parity-seed",
    "suspend-native-preview-surface",
    "ui-appearance",
    "ui-click",
    "ui-drag",
    "ui-find",
    "ui-focus",
    "ui-hover",
    "ui-key",
    "ui-modifiers",
    "ui-scroll",
    "ui-set-value",
    "ui-toast",
    "ui-tree",
    "ui-type",
    "window-theme-tokens",
];

/// A part of the app that runs some smoke commands: the Studio's, or a
/// window's on the UI thread.
pub trait SmokeCommandHandler: Send + Sync + 'static {
    /// Whether this handler takes `command`.
    fn handles(&self, command: &str) -> bool;
    /// Runs it; the answer is the command's result or its error sentence.
    fn run<'a>(&'a self, command: &'a str, params: Map<String, Value>) -> CommandFuture<'a>;
}

/// `SmokeAppQuitGuard`: while the lifecycle probe runs, a quit it did not
/// ask for is prevented until it allows one.
#[derive(Debug, Default)]
pub struct QuitGuard {
    enabled: bool,
    allowed: AtomicBool,
}

impl QuitGuard {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            allowed: AtomicBool::new(false),
        }
    }

    pub fn should_prevent_quit(&self) -> bool {
        self.enabled && !self.allowed.load(Ordering::SeqCst)
    }

    pub fn allow_quit(&self) {
        self.allowed.store(true, Ordering::SeqCst);
    }
}

/// The answer for a known command the GPUI app cannot run yet.
pub fn not_supported_message(command: &str) -> String {
    format!(
        "Smoke command {command} is not supported by the GPUI app yet (plan 260: it comes \
         with the part of the app that runs it)."
    )
}

/// The quit the app performs for `app-quit`.
pub type QuitHook = Arc<dyn Fn() + Send + Sync>;

/// What the commands need to know about the app.
#[derive(Debug, Clone, Default)]
pub struct AppSmokeConfig {
    /// A packaged app refuses the resource, debug and inspection commands
    /// even inside its harness's subset, as Electron's do.
    pub packaged: bool,
    /// `VIDEORC_SMOKE_STATE_DIR`: the only place smoke resources come from.
    pub state_directory: Option<String>,
    /// `VIDEORC_SMOKE_OUTPUT_DIR`: the isolation root when no state
    /// directory is set.
    pub output_directory: Option<String>,
    /// Where the backend keeps its sqlite, secrets and recordings when it is
    /// isolated; `None` for the owner's real data.
    pub isolated_backend: Option<IsolatedBackendPaths>,
    /// `VIDEORC_PREVIEW_LIFECYCLE_PROBE=1`: the quit guard is armed.
    pub lifecycle_probe: bool,
}

impl AppSmokeConfig {
    /// The smoke directories from the environment.
    pub fn from_env(
        env: impl Fn(&str) -> Option<String>,
        packaged: bool,
        isolated_backend: Option<IsolatedBackendPaths>,
    ) -> Self {
        let non_empty = |name: &str| env(name).filter(|value| !value.trim().is_empty());
        Self {
            packaged,
            state_directory: non_empty(vars::STATE_DIR),
            output_directory: non_empty(vars::OUTPUT_DIR),
            isolated_backend,
            lifecycle_probe: env(vars::PREVIEW_LIFECYCLE_PROBE).as_deref() == Some("1"),
        }
    }
}

/// The app's runner: the core's commands, then each handler's.
pub struct AppSmokeCommands {
    admin: Arc<dyn AdminRpc>,
    config: AppSmokeConfig,
    quit: QuitHook,
    quit_guard: QuitGuard,
    handlers: Vec<Arc<dyn SmokeCommandHandler>>,
}

impl AppSmokeCommands {
    pub fn new(admin: Arc<dyn AdminRpc>, config: AppSmokeConfig, quit: QuitHook) -> Self {
        let quit_guard = QuitGuard::new(config.lifecycle_probe);
        Self {
            admin,
            config,
            quit,
            quit_guard,
            handlers: Vec::new(),
        }
    }

    /// A part of the app that runs some commands (the Studio, a window).
    /// The first handler that takes a command runs it.
    pub fn with_handler(mut self, handler: Arc<dyn SmokeCommandHandler>) -> Self {
        self.handlers.push(handler);
        self
    }

    /// `app.quit()` as the probe's guard sees it: prevented while the
    /// lifecycle probe has not allowed a quit, otherwise the hook runs after
    /// the answer (`setImmediate(() => app.quit())`).
    fn request_quit(&self) -> bool {
        if self.quit_guard.should_prevent_quit() {
            return true;
        }
        let quit = self.quit.clone();
        tokio::spawn(async move {
            tokio::task::yield_now().await;
            quit();
        });
        false
    }

    async fn dispatch(&self, command: &str, params: Map<String, Value>) -> Result<Value, String> {
        if let Some(handler) = self.handlers.iter().find(|each| each.handles(command)) {
            return handler.run(command, params).await;
        }
        match command {
            "app-quit" => {
                if self.request_quit() {
                    Ok(json!({ "quitting": false, "prevented": true }))
                } else {
                    Ok(json!({ "quitting": true }))
                }
            }
            "preview-lifecycle-allow-app-quit" => {
                no_params(command, &params)?;
                self.quit_guard.allow_quit();
                Ok(json!({ "allowed": true }))
            }
            "preview-lifecycle-attempt-app-quit" => {
                no_params(command, &params)?;
                let prevented = self.request_quit();
                Ok(json!({ "prevented": prevented }))
            }
            "authorize-smoke-resource" => self.authorize_resource(&params).await,
            "backend-debug-rpc" => self.backend_debug_rpc(&params).await,
            "html-overlay-stats" => {
                no_params(command, &params)?;
                if self.config.packaged {
                    return Err("HTML overlay stats are unavailable in this app mode.".into());
                }
                // Plan 260 P5-D10: the Chromium page host reports here when
                // it lands. Until then the GPUI app has no host, so stats
                // are null (Electron answers the same before the first target).
                Ok(json!({ "stats": null }))
            }
            "import-smoke-background" => self.import_background(&params).await,
            "import-smoke-scheduled-thumbnail" => self.import_scheduled_thumbnail(&params).await,
            "import-takeover-image" => self.import_takeover(&params).await,
            "inspect-backend-state-isolation" => self.inspect_isolation(&params).await,
            "inspect-packaged-bundled-background" => {
                self.inspect_packaged_bundled_background(&params).await
            }
            other => Err(not_supported_message(other)),
        }
    }

    /// `inspect-packaged-bundled-background`, as Electron main answers it:
    /// only in a packaged app (whose server runs only for its harness), with
    /// no params. The first bundled preset is registered with the backend
    /// under its id (`resource.capability.register_background`), then
    /// decoded with the codecs the app draws pictures with, which proves
    /// the package carries a picture the app can show.
    async fn inspect_packaged_bundled_background(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, String> {
        if !self.config.packaged || !params.is_empty() {
            return Err(
                "Packaged bundled-background inspection is unavailable in this app mode.".into(),
            );
        }
        let dir = crate::bundled::current().backgrounds.clone();
        let (id, file, path) = first_bundled_background(&dir)
            .ok_or("The packaged app contains no bundled background assets.")?;
        self.admin
            .request(
                "resource.capability.register_background",
                json!({ "assetId": id, "path": path.to_string_lossy() }),
                ADMIN_TIMEOUT,
            )
            .await?;
        let decode_path = path.clone();
        let (width, height) = tokio::task::spawn_blocking(move || decoded_size(&decode_path))
            .await
            .map_err(|error| format!("The bundled background decode stopped: {error}"))??;
        Ok(json!({
            "id": id,
            "name": crate::scenes::background::bundled_background_name(id).unwrap_or(id),
            "fileName": file,
            "managedAssetPath": path.to_string_lossy(),
            "assetUrl": managed_background_asset_url(file),
            "decodedWidth": width,
            "decodedHeight": height,
        }))
    }

    /// `authorizeSmokeResource`: the pickers' own issue
    /// (`issueResourceCapability`, five minutes and one use) on the admin
    /// credential, checked as main checks it.
    async fn authorize_resource(&self, params: &Map<String, Value>) -> Result<Value, String> {
        if self.config.packaged {
            return Err("Smoke resource authorization is unavailable in this app mode.".into());
        }
        let grant =
            validate_smoke_resource_authorization(params, self.config.state_directory.as_deref())?;
        let kind = grant.kind.as_str();
        let answer = self
            .admin
            .request(
                "resource.capability.issue",
                json!({
                    "path": grant.path.to_string_lossy(),
                    "kind": kind,
                    "ttlMs": RESOURCE_TTL_MS,
                    "useCount": RESOURCE_USES,
                }),
                ADMIN_TIMEOUT,
            )
            .await?;
        if answer.get("kind").and_then(Value::as_str) != Some(kind) {
            return Err(
                "Backend resource capability kind did not match the picker request.".into(),
            );
        }
        let capability_id = answer
            .get("capabilityId")
            .and_then(Value::as_str)
            .filter(|id| resource_capability_id_valid(id))
            .ok_or("Backend returned an invalid resource capability id.")?;
        Ok(json!({
            "capabilityId": capability_id,
            "kind": kind,
            "displayName": display_name(&grant.path),
        }))
    }

    /// `import-smoke-background {path}`: a background image inside the smoke's
    /// state directory, imported as the Images page imports one (the
    /// backend's `backgrounds.import` copies it into app storage), answered
    /// as Electron's main answers it.
    async fn import_background(&self, params: &Map<String, Value>) -> Result<Value, String> {
        const UNAVAILABLE: &str =
            "Smoke background import is unavailable or invalid in this app mode.";
        if self.config.packaged || params.len() != 1 {
            return Err(UNAVAILABLE.into());
        }
        let path = params.get("path").cloned().ok_or(UNAVAILABLE)?;
        let mut check = Map::new();
        check.insert("path".into(), path);
        check.insert("kind".into(), json!("input-file"));
        let grant =
            validate_smoke_resource_authorization(&check, self.config.state_directory.as_deref())?;
        let imported = self
            .admin
            .request(
                "backgrounds.import",
                json!({ "path": grant.path.to_string_lossy() }),
                IMAGE_IMPORT_TIMEOUT,
            )
            .await?;
        background_import_answer(&grant.path, &imported)
    }

    /// `import-smoke-scheduled-thumbnail {path}`: a livestream thumbnail inside
    /// the smoke's state directory, imported as Schedule's Choose thumbnail…
    /// imports one (the backend's `scheduledThumbnail.import` checks, fits,
    /// stores and registers it). Answered with the backend's own answer, as
    /// Electron's main answers it.
    async fn import_scheduled_thumbnail(
        &self,
        params: &Map<String, Value>,
    ) -> Result<Value, String> {
        const UNAVAILABLE: &str = "Thumbnail smoke import unavailable.";
        if self.config.packaged || params.len() != 1 {
            return Err(UNAVAILABLE.into());
        }
        let path = params.get("path").cloned().ok_or(UNAVAILABLE)?;
        let mut check = Map::new();
        check.insert("path".into(), path);
        check.insert("kind".into(), json!("input-file"));
        let grant =
            validate_smoke_resource_authorization(&check, self.config.state_directory.as_deref())?;
        self.admin
            .request(
                "scheduledThumbnail.import",
                json!({ "path": grant.path.to_string_lossy() }),
                IMAGE_IMPORT_TIMEOUT,
            )
            .await
    }

    /// `import-takeover-image {path}`: a takeover image inside the smoke's
    /// state directory, imported as the Images page imports one (the
    /// backend's `screens.importImage` copies it into Screens storage).
    /// Answered as Electron's Assets UI does after the picker finishes:
    /// every listed takeover id, and the ones whose thumbnail is ready.
    async fn import_takeover(&self, params: &Map<String, Value>) -> Result<Value, String> {
        const UNAVAILABLE: &str = "Takeover smoke import unavailable.";
        if self.config.packaged || params.len() != 1 {
            return Err(UNAVAILABLE.into());
        }
        let path = params.get("path").cloned().ok_or(UNAVAILABLE)?;
        let mut check = Map::new();
        check.insert("path".into(), path);
        check.insert("kind".into(), json!("input-file"));
        let grant =
            validate_smoke_resource_authorization(&check, self.config.state_directory.as_deref())?;
        // A file the backend refuses (not an image) is the Images page's
        // error toast, not a failed command: Electron's handler resolves once
        // the import button is enabled again. The answer names the refusal.
        let (imported_id, import_error) = match self
            .admin
            .request(
                "screens.importImage",
                json!({ "path": grant.path.to_string_lossy() }),
                IMAGE_IMPORT_TIMEOUT,
            )
            .await
        {
            Ok(imported) => (
                Some(
                    imported
                        .get("id")
                        .and_then(Value::as_str)
                        .ok_or("The backend's takeover import gave no id.")?
                        .to_string(),
                ),
                None,
            ),
            Err(error) => (None, Some(error)),
        };
        let list = self
            .admin
            .request("screens.list", json!({}), ADMIN_TIMEOUT)
            .await?;
        let screens = list
            .as_array()
            .ok_or("screens.list did not return an array.")?;
        let mut ids = Vec::with_capacity(screens.len());
        let mut ready_ids = Vec::with_capacity(screens.len());
        for screen in screens {
            let Some(id) = screen.get("id").and_then(Value::as_str) else {
                continue;
            };
            ids.push(id.to_string());
            // Electron's readyIds are tiles whose <img> decoded. On GPUI the
            // Images page has no thumbnail decode gate yet; a listed screen
            // after a successful import is ready for the smoke.
            let status = screen.get("status").and_then(Value::as_str);
            if status != Some("missing") {
                ready_ids.push(id.to_string());
            }
        }
        if let Some(imported_id) = &imported_id
            && !ids.iter().any(|id| id == imported_id)
        {
            return Err(format!(
                "Takeover import published {imported_id} but screens.list does not include it."
            ));
        }
        let mut answer = json!({ "ids": ids, "readyIds": ready_ids });
        if let Some(error) = import_error {
            answer["importError"] = json!(error);
        }
        Ok(answer)
    }

    async fn backend_debug_rpc(&self, params: &Map<String, Value>) -> Result<Value, String> {
        // The bearer is only the first boundary: the backend also needs the
        // admin credential, a debug build and VIDEORC_ENABLE_SMOKE_RPC=1.
        if self.config.packaged {
            return Err("Backend debug RPC bridge is unavailable in this app mode.".into());
        }
        let request = validate_smoke_backend_rpc_request(params)
            .ok_or("Invalid or unallowlisted backend debug RPC request.")?;
        self.admin
            .request(
                &request.method,
                Value::Object(request.params),
                Duration::from_millis(request.timeout_ms),
            )
            .await
    }

    async fn inspect_isolation(&self, params: &Map<String, Value>) -> Result<Value, String> {
        if self.config.packaged || !params.is_empty() {
            return Err(
                "Backend state isolation inspection is unavailable in this app mode.".into(),
            );
        }
        let root = self
            .config
            .state_directory
            .as_deref()
            .or(self.config.output_directory.as_deref());
        let (Some(root), Some(isolated)) = (root, self.config.isolated_backend.as_ref()) else {
            return Ok(json!({
                "isolated": false,
                "databaseInsideSmokeState": false,
                "secretsInsideSmokeState": false,
                "recordingsInsideSmokeState": false,
                "backendUsesConfiguredDatabase": false,
            }));
        };
        let root = lexical_absolute(Path::new(root));
        let expected_database = lexical_absolute(&isolated.database);
        let database_inside = path_inside(&expected_database, &root);
        let secrets_inside = path_inside(&lexical_absolute(&isolated.secrets), &root);
        let recordings_inside = path_inside(&lexical_absolute(&isolated.recordings), &root);
        let health = self
            .admin
            .request("health.ping", json!({}), ADMIN_TIMEOUT)
            .await?;
        let uses_database = health
            .get("databasePath")
            .and_then(Value::as_str)
            .is_some_and(|path| lexical_absolute(Path::new(path)) == expected_database);
        Ok(json!({
            "isolated": database_inside && secrets_inside && recordings_inside && uses_database,
            "databaseInsideSmokeState": database_inside,
            "secretsInsideSmokeState": secrets_inside,
            "recordingsInsideSmokeState": recordings_inside,
            "backendUsesConfiguredDatabase": uses_database,
            // Where the isolated backend keeps its database (and beside it its
            // caches and recovery records), for a smoke that seeds or reads
            // them; only ever a path inside the smoke's own state folder.
            "databasePath": (database_inside && uses_database)
                .then(|| expected_database.to_string_lossy().into_owned()),
        }))
    }
}

impl SmokeCommandRunner for AppSmokeCommands {
    fn run<'a>(&'a self, command: &'a str, params: Map<String, Value>) -> CommandFuture<'a> {
        Box::pin(self.dispatch(command, params))
    }
}

/// Electron's capability: five minutes, one use.
const RESOURCE_TTL_MS: u64 = 5 * 60_000;
const RESOURCE_USES: u32 = 1;

/// `path.basename`, or the whole path when it has none.
fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn no_params(command: &str, params: &Map<String, Value>) -> Result<(), String> {
    if params.is_empty() {
        Ok(())
    } else {
        Err(format!("{command} takes no parameters."))
    }
}

/// `path.resolve`: absolute, with `.` and `..` folded, no links followed.
fn lexical_absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `isPathInsideRoot`: a strict child.
fn path_inside(candidate: &Path, root: &Path) -> bool {
    candidate != root && candidate.starts_with(root)
}

/// Whether the core runs `command` (anything else Electron knows is a
/// handler's or "not supported"; anything Electron does not know never
/// reaches the runner).
pub fn implemented(command: &str) -> bool {
    IMPLEMENTED_COMMANDS.contains(&command)
}

/// How long the backend may take to copy and tile an imported image.
const IMAGE_IMPORT_TIMEOUT: Duration = Duration::from_secs(60);

/// A managed background's URL (`managedBackgroundAssetUrl`).
pub fn managed_background_asset_url(file_name: &str) -> String {
    let mut encoded = String::new();
    for byte in file_name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("videorc-asset://background/{encoded}")
}

/// `bundledBackgroundAssetsInternal()[0]`: the first preset, in manifest
/// order, whose file is in `dir`, as `(assetId, fileName, path)`.
fn first_bundled_background(dir: &Path) -> Option<(&'static str, &'static str, PathBuf)> {
    crate::scenes::background::BUNDLED_BACKGROUNDS
        .iter()
        .map(|(id, file)| (*id, *file, dir.join(file)))
        .find(|(_, _, path)| path.is_file())
}

/// A picture's size after a full decode (the renderer's `naturalWidth` and
/// `naturalHeight` once the image loaded).
fn decoded_size(path: &Path) -> Result<(u32, u32), String> {
    let picture = image::open(path).map_err(|error| {
        format!(
            "The bundled background {} does not decode: {error}",
            path.display()
        )
    })?;
    if picture.width() == 0 || picture.height() == 0 {
        return Err(format!(
            "The bundled background {} is empty.",
            path.display()
        ));
    }
    Ok((picture.width(), picture.height()))
}

/// `importBackgroundImageFromPath`'s answer from `backgrounds.import`'s.
fn background_import_answer(source: &std::path::Path, imported: &Value) -> Result<Value, String> {
    let id = imported
        .get("id")
        .and_then(Value::as_str)
        .ok_or("The backend's background import gave no id.")?;
    let asset = imported
        .get("assetFileName")
        .and_then(Value::as_str)
        .ok_or("The backend's background import gave no file.")?;
    let thumbnail = imported
        .get("thumbnailFileName")
        .and_then(Value::as_str)
        .unwrap_or(asset);
    let file_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = source
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.clone());
    Ok(json!({
        "id": id,
        "name": name,
        "assetPath": managed_background_asset_url(asset),
        "thumbnailPath": managed_background_asset_url(thumbnail),
        "fileName": file_name,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::smoke::admin::AdminFuture;
    use crate::smoke::security;

    #[cfg(debug_assertions)]
    #[test]
    fn studio_watchdog_seed_is_debug_only_unpackaged_command() {
        let name = "studio-watchdog-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_watchdog_seed_command() {
        let name = "studio-watchdog-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    /// `smoke:rnnoise`'s hold on the live audio sync: a debug build's own,
    /// and never in a packaged app's harness.
    #[cfg(debug_assertions)]
    #[test]
    fn studio_live_audio_hold_is_debug_only_unpackaged_command() {
        let name = "studio-live-audio-hold";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(crate::smoke::STUDIO_SMOKE_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    /// Run with `cargo test --release -p videorc-app-core --lib`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_live_audio_hold_command() {
        let name = "studio-live-audio-hold";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!crate::smoke::STUDIO_SMOKE_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_live_sources_seed_is_debug_only_unpackaged_command() {
        let name = "studio-live-sources-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_live_sources_seed_command() {
        let name = "studio-live-sources-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    /// The Notes capture-protection seam is a debug build's own: allowed, a window command, and never in a packaged app's
    /// harness.
    #[cfg(debug_assertions)]
    #[test]
    fn the_notes_capture_protection_seam_is_a_debug_only_unpackaged_command() {
        let name = "notes-window-set-capture-protection";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    /// A release build has no such command: the name is in no list, so the server refuses it before any handler (and
    /// the handler itself is compiled out). Run with `cargo test --release -p videorc-app-core --lib`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_release_build_has_no_notes_capture_protection_seam() {
        let name = "notes-window-set-capture-protection";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn minimizing_notes_is_a_debug_only_unpackaged_command() {
        let name = "notes-window-set-minimized";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn notes_window_parity_seed_is_debug_only_unpackaged_command() {
        let name = "notes-window-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_notes_window_parity_seed_command() {
        let name = "notes-window-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    /// The menu bar item's read-back and click are a debug build's own: allowed, window commands, and never in a
    /// packaged app's harness.
    #[cfg(debug_assertions)]
    #[test]
    fn the_status_item_commands_are_debug_only_unpackaged_window_commands() {
        for name in ["status-item-state", "status-item-activate"] {
            assert!(security::is_smoke_command(name), "{name}");
            assert!(APP_WINDOW_COMMANDS.contains(&name), "{name}");
            assert!(!STUDIO_COMMANDS.contains(&name), "{name}");
            assert!(
                !security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name),
                "{name}"
            );
        }
    }

    /// A release build has no menu bar item commands: the server refuses them before any handler. Run with
    /// `cargo test --release -p videorc-app-core --lib smoke::`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_release_build_has_no_status_item_commands() {
        for name in ["status-item-state", "status-item-activate"] {
            assert!(!security::is_smoke_command(name), "{name}");
            assert!(!APP_WINDOW_COMMANDS.contains(&name), "{name}");
            assert!(
                !security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name),
                "{name}"
            );
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn shell_dialogs_parity_seed_is_debug_only_unpackaged_command() {
        let name = "shell-dialogs-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_shell_dialogs_parity_seed_command() {
        let name = "shell-dialogs-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn stream_manager_cards_composer_seed_is_debug_only_unpackaged_command() {
        let name = "stream-manager-cards-composer-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_stream_manager_cards_composer_seed_command() {
        let name = "stream-manager-cards-composer-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_camera_state_seed_is_debug_only_unpackaged_command() {
        let name = "studio-camera-state-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_camera_state_seed_command() {
        let name = "studio-camera-state-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_chat_seed_is_debug_only_unpackaged_command() {
        let name = "studio-chat-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_chat_seed_command() {
        let name = "studio-chat-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_notices_seed_is_debug_only_unpackaged_command() {
        let name = "studio-notices-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_notices_seed_command() {
        let name = "studio-notices-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_screen_privacy_seed_is_debug_only_unpackaged_command() {
        let name = "studio-screen-privacy-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_screen_privacy_seed_command() {
        let name = "studio-screen-privacy-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_destinations_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-destinations-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_destinations_parity_seed_command() {
        let name = "studio-destinations-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_discord_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-discord-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_discord_parity_seed_command() {
        let name = "studio-discord-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_stream_manager_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-stream-manager-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_stream_manager_parity_seed_command() {
        let name = "studio-stream-manager-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_cohost_parity_commands_are_debug_only_unpackaged() {
        for name in ["studio-cohost-parity-seed", "studio-cohost-parity-calls"] {
            assert!(security::is_smoke_command(name));
            assert!(STUDIO_COMMANDS.contains(&name));
            assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
        }
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_cohost_parity_commands() {
        for name in ["studio-cohost-parity-seed", "studio-cohost-parity-calls"] {
            assert!(!security::is_smoke_command(name));
            assert!(!STUDIO_COMMANDS.contains(&name));
            assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_library_cloud_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-library-cloud-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_library_cloud_parity_seed_command() {
        let name = "studio-library-cloud-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_avatar_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-avatar-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_avatar_parity_seed_command() {
        let name = "studio-avatar-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_scene_banners_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-scene-banners-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_scene_banners_parity_seed_command() {
        let name = "studio-scene-banners-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!STUDIO_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn scene_stage_parity_seed_is_debug_only_unpackaged_command() {
        let name = "scene-stage-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_scene_stage_parity_seed_command() {
        let name = "scene-stage-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_room_picker_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-room-picker-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_room_picker_parity_seed_command() {
        let name = "studio-room-picker-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn guests_page_offline_is_debug_only_unpackaged_command() {
        let name = "guests-page-offline";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_guests_page_offline_command() {
        let name = "guests-page-offline";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn studio_soundboard_parity_seed_is_debug_only_unpackaged_command() {
        let name = "studio-soundboard-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_studio_soundboard_parity_seed_command() {
        let name = "studio-soundboard-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn os_integration_parity_seed_is_debug_only_unpackaged_command() {
        let name = "os-integration-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_os_integration_parity_seed_command() {
        let name = "os-integration-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn os_integration_2_parity_seed_is_debug_only_unpackaged_command() {
        let name = "os-integration-2-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_os_integration_2_parity_seed_command() {
        let name = "os-integration-2-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn destinations_upcoming_parity_seed_is_debug_only_unpackaged_command() {
        let name = "destinations-upcoming-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn preview_parity_seed_is_debug_only_unpackaged_command() {
        let name = "preview-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_preview_parity_seed_command() {
        let name = "preview-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn health_alerts_parity_seed_is_debug_only_unpackaged_command() {
        let name = "health-alerts-parity-seed";
        assert!(security::is_smoke_command(name));
        assert!(APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_health_alerts_parity_seed_command() {
        let name = "health-alerts-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn release_build_has_no_destinations_upcoming_parity_seed_command() {
        let name = "destinations-upcoming-parity-seed";
        assert!(!security::is_smoke_command(name));
        assert!(!APP_WINDOW_COMMANDS.contains(&name));
        assert!(!security::PACKAGED_SMOKE_COMMAND_NAMES.contains(&name));
    }

    #[test]
    fn every_command_has_one_home_or_is_named_as_not_supported() {
        for name in IMPLEMENTED_COMMANDS.iter().chain(STUDIO_COMMANDS) {
            assert!(security::is_smoke_command(name), "{name}");
        }
        // The Rust app's own names run in the core, the Studio or a window.
        for name in security::RUST_SMOKE_COMMAND_NAMES {
            assert!(
                implemented(name)
                    || STUDIO_COMMANDS.contains(name)
                    || APP_WINDOW_COMMANDS.contains(name),
                "{name}"
            );
        }
        for name in APP_WINDOW_COMMANDS {
            assert!(security::is_smoke_command(name), "{name}");
            assert!(!implemented(name), "{name}");
            assert!(!STUDIO_COMMANDS.contains(name), "{name}");
        }
        for name in STUDIO_COMMANDS {
            assert!(!implemented(name), "{name}");
        }
        for list in [APP_WINDOW_COMMANDS, STUDIO_COMMANDS, IMPLEMENTED_COMMANDS] {
            let mut sorted = list.to_vec();
            sorted.sort_unstable();
            assert_eq!(sorted, list, "kept sorted");
        }
        // The UI driver's commands are a window's.
        for driven in security::UI_DRIVER_COMMAND_NAMES.iter().chain(&[
            "capture-page",
            "capture-page-alpha",
            "resize-window",
        ]) {
            assert!(APP_WINDOW_COMMANDS.contains(driven), "{driven}");
        }
        let message = not_supported_message("eval-js");
        assert!(message.contains("eval-js"), "{message}");
        // The renderer's commands stay not supported.
        for not_yet in ["eval-js", "set-page-zoom"] {
            assert!(!implemented(not_yet), "{not_yet}");
            assert!(!APP_WINDOW_COMMANDS.contains(&not_yet), "{not_yet}");
            assert!(!STUDIO_COMMANDS.contains(&not_yet), "{not_yet}");
        }
    }

    #[test]
    fn an_imported_background_answers_as_electron_main_does() {
        let answer = background_import_answer(
            std::path::Path::new("/tmp/smoke/solid background.png"),
            &json!({"id": "bg-1", "assetFileName": "a b.png", "thumbnailFileName": null}),
        )
        .unwrap();
        assert_eq!(answer["id"], "bg-1");
        assert_eq!(answer["name"], "solid background");
        assert_eq!(answer["assetPath"], "videorc-asset://background/a%20b.png");
        assert_eq!(
            answer["thumbnailPath"],
            "videorc-asset://background/a%20b.png"
        );
        assert_eq!(answer["fileName"], "solid background.png");
        assert!(background_import_answer(std::path::Path::new("/x.png"), &json!({})).is_err());
    }

    #[test]
    fn the_quit_guard_prevents_only_while_the_probe_has_not_allowed_a_quit() {
        let armed = QuitGuard::new(true);
        assert!(armed.should_prevent_quit());
        armed.allow_quit();
        assert!(!armed.should_prevent_quit());
        assert!(!QuitGuard::new(false).should_prevent_quit());
        let config = AppSmokeConfig::from_env(
            |name| (name == vars::PREVIEW_LIFECYCLE_PROBE).then(|| "1".to_string()),
            false,
            None,
        );
        assert!(config.lifecycle_probe);
        assert!(!AppSmokeConfig::from_env(|_| None, false, None).lifecycle_probe);
    }

    #[test]
    fn isolation_paths_resolve_like_node() {
        let cwd = std::env::current_dir().unwrap();
        let root = cwd.join("a");
        assert_eq!(lexical_absolute(&root.join("b/../c/./d")), root.join("c/d"));
        assert_eq!(
            lexical_absolute(Path::new("a/b/../c/./d")),
            root.join("c/d")
        );
        assert!(path_inside(&root.join("b/c"), &root.join("b")));
        assert!(!path_inside(&root.join("b"), &root.join("b")));
        assert!(!path_inside(&root.join("bc"), &root.join("b")));
        assert!(!path_inside(&root, &root.join("b")));
        assert_eq!(display_name(&root.join("clip.mp4")), "clip.mp4");
    }

    /// A backend that answers from a table and records each request.
    #[derive(Default)]
    struct FakeAdmin {
        calls: Mutex<Vec<(String, Value)>>,
        answers: Vec<(&'static str, Value)>,
    }

    impl AdminRpc for FakeAdmin {
        fn request<'a>(
            &'a self,
            method: &'a str,
            params: Value,
            _timeout: Duration,
        ) -> AdminFuture<'a> {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), params));
            let answer = self
                .answers
                .iter()
                .find(|(name, _)| *name == method)
                .map(|(_, answer)| answer.clone());
            Box::pin(async move { answer.ok_or_else(|| format!("no answer for {method}")) })
        }
    }

    struct Echo;

    impl SmokeCommandHandler for Echo {
        fn handles(&self, command: &str) -> bool {
            command == "ui-tree"
        }
        fn run<'a>(&'a self, command: &'a str, params: Map<String, Value>) -> CommandFuture<'a> {
            Box::pin(async move { Ok(json!({ "ran": command, "params": params })) })
        }
    }

    fn runner(admin: Arc<FakeAdmin>, config: AppSmokeConfig) -> AppSmokeCommands {
        AppSmokeCommands::new(admin, config, Arc::new(|| {}))
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[tokio::test]
    async fn a_handler_runs_its_commands_and_the_rest_say_not_supported() {
        let commands =
            runner(Arc::default(), AppSmokeConfig::default()).with_handler(Arc::new(Echo));
        assert_eq!(
            commands.dispatch("ui-tree", Map::new()).await.unwrap()["ran"],
            "ui-tree"
        );
        assert_eq!(
            commands.dispatch("studio-state", Map::new()).await,
            Err(not_supported_message("studio-state"))
        );
        assert_eq!(
            commands
                .dispatch("preview-lifecycle-allow-app-quit", Map::new())
                .await
                .unwrap(),
            json!({ "allowed": true })
        );
    }

    #[tokio::test]
    async fn the_debug_bridge_takes_only_allowlisted_rpcs_and_never_in_a_packaged_app() {
        let admin = Arc::new(FakeAdmin {
            answers: vec![("diagnostics.stats", json!({ "frames": 3 }))],
            ..FakeAdmin::default()
        });
        let commands = runner(admin.clone(), AppSmokeConfig::default());
        let asked = object(json!({ "method": "diagnostics.stats", "params": {} }));
        assert_eq!(
            commands
                .dispatch("backend-debug-rpc", asked.clone())
                .await
                .unwrap(),
            json!({ "frames": 3 })
        );
        assert!(
            commands
                .dispatch(
                    "backend-debug-rpc",
                    object(json!({ "method": "recording.stop", "params": {} }))
                )
                .await
                .is_err()
        );
        assert_eq!(admin.calls.lock().unwrap().len(), 1);
        let packaged = runner(
            admin.clone(),
            AppSmokeConfig {
                packaged: true,
                ..AppSmokeConfig::default()
            },
        );
        assert!(packaged.dispatch("backend-debug-rpc", asked).await.is_err());
        assert_eq!(admin.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn isolation_without_a_state_directory_says_not_isolated() {
        let commands = runner(Arc::default(), AppSmokeConfig::default());
        let answer = commands
            .dispatch("inspect-backend-state-isolation", Map::new())
            .await
            .unwrap();
        assert_eq!(answer["isolated"], false);
        assert!(
            commands
                .dispatch("inspect-backend-state-isolation", object(json!({ "x": 1 })))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_packaged_app_registers_and_decodes_its_first_bundled_background() {
        let admin = Arc::new(FakeAdmin {
            answers: vec![("resource.capability.register_background", json!({}))],
            ..FakeAdmin::default()
        });
        let packaged = runner(
            admin.clone(),
            AppSmokeConfig {
                packaged: true,
                ..AppSmokeConfig::default()
            },
        );
        let answer = packaged
            .dispatch("inspect-packaged-bundled-background", Map::new())
            .await
            .unwrap();
        let path = crate::bundled::current().backgrounds.join("code-demo.webp");
        assert_eq!(answer["id"], "builtin-bg-01");
        assert_eq!(answer["name"], "Code Demo");
        assert_eq!(answer["fileName"], "code-demo.webp");
        assert_eq!(answer["managedAssetPath"], json!(path.to_string_lossy()));
        assert_eq!(
            answer["assetUrl"],
            "videorc-asset://background/code-demo.webp"
        );
        assert!(answer["decodedWidth"].as_u64().unwrap() > 0);
        assert!(answer["decodedHeight"].as_u64().unwrap() > 0);
        assert_eq!(
            admin.calls.lock().unwrap().as_slice(),
            &[(
                "resource.capability.register_background".to_string(),
                json!({ "assetId": "builtin-bg-01", "path": path.to_string_lossy() })
            )]
        );
    }

    #[tokio::test]
    async fn bundled_background_inspection_is_packaged_only_and_takes_no_params() {
        let admin = Arc::new(FakeAdmin::default());
        let development = runner(admin.clone(), AppSmokeConfig::default());
        assert!(
            development
                .dispatch("inspect-packaged-bundled-background", Map::new())
                .await
                .unwrap_err()
                .contains("unavailable in this app mode")
        );
        let packaged = runner(
            admin.clone(),
            AppSmokeConfig {
                packaged: true,
                ..AppSmokeConfig::default()
            },
        );
        assert!(
            packaged
                .dispatch(
                    "inspect-packaged-bundled-background",
                    object(json!({ "x": 1 }))
                )
                .await
                .is_err()
        );
        assert!(admin.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_first_present_preset_is_inspected_and_a_broken_picture_fails() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(first_bundled_background(dir.path()), None);
        std::fs::write(dir.path().join("tutorial.webp"), b"not a picture").unwrap();
        let (id, file, path) = first_bundled_background(dir.path()).unwrap();
        assert_eq!((id, file), ("builtin-bg-03", "tutorial.webp"));
        assert!(decoded_size(&path).unwrap_err().contains("does not decode"));
    }
}

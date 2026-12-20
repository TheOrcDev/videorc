//! The smoke command server and the UI driver in the GPUI app (plan 260
//! S2.5, L6). The smokes drive this app the way they drive Electron, with
//! `VIDEORC_APP=gpui` (`scripts/lib/app-launcher.mjs`) and the one driver
//! (`scripts/lib/ui-driver.mjs`).
//!
//! The server, its policy and the core's commands are
//! `videorc_app_core::smoke`'s. This module adds what needs GPUI:
//!
//! - [`UiThread`]: one hop from the server's tokio task to GPUI's
//!   foreground, where every window command runs.
//! - [`driver`]: `ui-tree`, `ui-find`, `ui-click`, `ui-drag`, `ui-focus`,
//!   `ui-hover`, `ui-type`, `ui-key`, `ui-scroll`, `ui-set-value`,
//!   `ui-appearance`, `ui-toast` and
//!   `resize-window` over each window's AccessKit tree.
//! - [`windows`]: the Notes and Stream Manager windows' commands and
//!   `raise-window`.
//! - [`activate`]: turns GPUI's accessibility on for a smoke run, as a
//!   screen reader would, so the tree exists without one.
//!
//! # The seam with the shell (S2.1, L4)
//!
//! `main.rs` starts the server once the main window exists, and
//! [`shell::ShellWindows`] answers for it. In outline:
//!
//! ```ignore
//! smoke::start(cx, smoke::SmokeStart {
//!     runtime: runtime.handle().clone(),
//!     backend: supervisor.state(),
//!     isolated_backend,
//!     packaged,
//!     quit: Arc::new(move || quit_tx.send(()).ok()),
//!     studio: None, // S1.6a's Studio handler (L7), when it lands
//!     shell: Rc::new(ShellWindows { .. }),
//! });
//! ```
//!
//! and implements [`ShellSmoke`]: which window a command names, the forced
//! look a screenshot needs, and a toast through the app's toast path. More
//! window commands (`open-tab`, `main-window-*`, the preview's) come as
//! further [`SmokeCommandHandler`]s from the slices that own them, handed to
//! [`SmokeStart`] the same way as `studio`.

pub mod activate;
pub mod capture;
pub mod driver;
#[cfg(test)]
mod kit_accessibility_tests;
pub mod obs_import;
mod preview_drain;
pub mod runtime_info;
pub mod shell;
pub mod windows;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyWindowHandle, App, Global};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use videorc_app_core::nav::PageId;
use videorc_app_core::process::IsolatedBackendPaths;
use videorc_app_core::smoke::security::{UiAppearanceRequest, UiToastRequest, UiWindow};
use videorc_app_core::smoke::{
    AppSmokeCommands, AppSmokeConfig, QuitHook, SmokeCommandHandler, SmokeServer, SmokeSwitch,
    SupervisorAdmin, print_backend_ready_requested, spawn_backend_ready_markers,
};
use videorc_app_core::supervisor::BackendState;

/// Electron's `MAIN_WINDOW_NOT_READY`: the smoke client retries on it.
pub const MAIN_WINDOW_NOT_READY: &str = "Main window is not ready for preview motion smoke.";

/// What the shell answers for the driver, on GPUI's foreground.
pub trait ShellSmoke: 'static {
    /// The open window a command names (`main`, `preview`,
    /// `stream-manager`, `captions`, `notes`), or `None` while it is closed.
    fn window(&self, which: UiWindow, cx: &App) -> Option<AnyWindowHandle>;
    /// `ui-appearance`: forces the theme, Increase contrast and Reduce
    /// motion on every window (never the OS's setting); answers what holds.
    fn appearance(&self, request: UiAppearanceRequest, cx: &mut App) -> Result<Value, String>;
    /// `ui-toast`: a toast in the main window through the app's toast path.
    fn toast(&self, request: &UiToastRequest, cx: &mut App) -> Result<Value, String>;
    /// Current bell entries and actually mounted toasts; never marks them read.
    fn notifications(&self, cx: &mut App) -> Result<Value, String>;
    /// `window-theme-tokens`: the text and ground tokens the main window
    /// draws with now, for probes that measure captured pixels against them.
    fn window_theme_tokens(&self, cx: &mut App) -> Result<Value, String>;
    /// `first-run-state`: where first-run setup is and what its backdrop does.
    fn first_run_state(&self, cx: &mut App) -> Result<Value, String>;
    /// `open-tab`: the main window shows `page`, as its sidebar row would,
    /// on `open`'s sub-tab with its dialog over it.
    fn open_page(&self, page: PageId, open: OpenTab, cx: &mut App) -> Result<(), String>;
    /// Gallery: Studio with the Vertical stream panel scrolled into view.
    fn reveal_studio_vertical_stream(&self, cx: &mut App) -> Result<(), String>;
    /// The preview's commands ([`PREVIEW_COMMANDS`]): its state, its own
    /// window opened, closed or toggled, and Retry preview.
    fn preview(&self, command: &str, cx: &mut App) -> Result<Value, String>;
    /// The preview, once the main window started it (`preview-surface-sample`).
    fn preview_entity(&self) -> Option<gpui::Entity<crate::preview::Preview>>;
    /// `scene-stage-state`: the Scene canvas editor's stage (its canvas in
    /// window points, each item and source in canvas fractions, the
    /// selection, the phase and a gesture's ghost).
    fn scene_stage(&self, cx: &mut App) -> Result<Value, String>;
    /// `scene-stage-select`: a stage item's chip clicked, by its stage id.
    fn scene_select(&self, stage_id: &str, cx: &mut App) -> Result<Value, String>;
    /// `room-switch-set`: one of the open room's switches, through the code
    /// its control runs ([`ROOM_SWITCHES`]).
    fn room_switch(&self, switch: &str, enabled: bool, cx: &mut App) -> Result<Value, String>;
    /// Debug-only parity seed (`shell-dialogs-parity-seed`) for global dialogs
    /// and shell error panels.
    #[cfg(debug_assertions)]
    fn dialogs_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only parity seed (`scene-stage-parity-seed`) for Resolve scene
    /// sources and layout-only stage states.
    #[cfg(debug_assertions)]
    fn scene_stage_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only parity seed (`studio-room-picker-parity-seed`) for Studio
    /// Room sounds/routing and Picker/On-stream device states.
    #[cfg(debug_assertions)]
    fn room_picker_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only (`studio-soundboard-parity-seed` `pageOffline`): the
    /// Sounds page reads as offline (P1309).
    #[cfg(debug_assertions)]
    fn sounds_page_offline(&self, offline: bool, cx: &mut App) -> Result<(), String>;
    /// Debug-only (`guests-page-offline {offline}`): the Guests page reads as
    /// offline (P896).
    #[cfg(debug_assertions)]
    fn guests_page_offline(&self, offline: bool, cx: &mut App) -> Result<(), String>;
    /// `main-window-state`: live main-window visibility, page, and aux windows.
    fn main_window_state(&self, cx: &mut App) -> Result<Value, String>;
    /// Debug-only parity seed (`os-integration-parity-seed`) for macOS OS
    /// integration parity verification.
    #[cfg(debug_assertions)]
    fn os_integration_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only parity seed (`os-integration-2-parity-seed`) for macOS OS
    /// integration part 2 parity verification (`P1538`-`P1559`).
    #[cfg(debug_assertions)]
    fn os_integration_2_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only parity seed (`destinations-upcoming-parity-seed`) for
    /// Destinations -> Upcoming parity verification (`P842`, `P844`, `P846`-`P859`).
    #[cfg(debug_assertions)]
    fn destinations_upcoming_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
    /// Debug-only parity seed (`health-alerts-parity-seed`) for Health's
    /// Alerts group (`P082`): fake `watchdog-*` events for the log's session.
    #[cfg(debug_assertions)]
    fn health_alerts_parity_seed(
        &self,
        params: &serde_json::Map<String, Value>,
        cx: &mut App,
    ) -> Result<Value, String>;
}

/// The preview's commands on the GPUI app. The preview draws in the main
/// window (docked) or its own (floating, macOS). Host placement stays with
/// the GPUI element; the drain awaits its own feed.
pub const PREVIEW_COMMANDS: &[&str] = &[
    "inspect-native-preview-live-background",
    "inspect-native-preview-runtime",
    // What the element presents (`presentedFrameId`), live.
    "native-preview-surface-status",
    // GPUI only: Retry preview (`Preview::retry`), answered with the state
    // and whether it ran; the phase goes back to starting.
    "preview-retry",
    // GPUI only: Window → Preview / ⌘P, the `TogglePreview` action itself.
    "preview-toggle-open",
    "preview-window-close",
    "preview-window-open",
    // The Preview window closed as its close button closes it (the app's
    // should-close path): the Preview is then closed (P131).
    "preview-window-os-close",
    // The Preview window moved and sized (`{x?, y?, width?, height?}`, top-left
    // screen points), as a window manager or the person would.
    "preview-window-set-bounds",
    "preview-window-state",
    "preview-window-toggle",
];

/// A dialog `open-tab` puts over the page (GPUI only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmokeDialog {
    /// The Go Live confirmation, as the Studio's Go Live button opens it.
    GoLive,
    /// The command palette (⌘K).
    Palette,
    /// First-run setup at `step` (the first step there is for `goal`).
    FirstRun {
        step: videorc_app_core::first_run::Step,
        goal: Option<videorc_app_core::first_run::Goal>,
        /// Drawn as if the engine were reconnecting (`offline: true`).
        offline: bool,
    },
}

/// `open-tab`'s GPUI extras, for the screen gallery
/// (`scripts/gpui-gallery.mjs`): `subTab` (Settings, Sidekick and Avatar
/// tab ids, `nav::sub_tabs`) and `dialog` (`go-live`, `palette`, or
/// `first-run` with `step` and `goal`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenTab {
    pub sub_tab: Option<String>,
    pub dialog: Option<SmokeDialog>,
}

impl OpenTab {
    pub fn from_params(params: &serde_json::Map<String, Value>) -> Result<Self, String> {
        use videorc_app_core::first_run::{Goal, Step};
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        let dialog = match text("dialog") {
            None => None,
            Some("go-live") => Some(SmokeDialog::GoLive),
            Some("palette") => Some(SmokeDialog::Palette),
            Some("first-run") => {
                let step = match text("step") {
                    None => Step::Permissions,
                    Some(id) => Step::parse(id)
                        .ok_or_else(|| format!("open-tab: no first-run step is called {id:?}."))?,
                };
                let goal =
                    match text("goal") {
                        None => None,
                        Some(id) => Some(Goal::parse(id).ok_or_else(|| {
                            format!("open-tab: no first-run goal is called {id:?}.")
                        })?),
                    };
                let offline = match params.get("offline") {
                    None => false,
                    Some(value) => value
                        .as_bool()
                        .ok_or("open-tab: first-run's offline must be a bool.")?,
                };
                Some(SmokeDialog::FirstRun {
                    step,
                    goal,
                    offline,
                })
            }
            Some(other) => return Err(format!("open-tab: no dialog is called {other:?}.")),
        };
        Ok(Self {
            sub_tab: text("subTab").map(str::to_string),
            dialog,
        })
    }
}

/// The menu bar item's read-back and click (plan 265), debug builds only:
/// `status-item-state` (no parameters) and `status-item-activate`
/// (`{ "title": "Start recording", "phase": "open" | "pick" }`; without a
/// phase the menu opens and the entry is picked at once).
const STATUS_ITEM_COMMANDS: [&str; 2] = ["status-item-activate", "status-item-state"];

/// How much of a click `status-item-activate` does: an open menu whose
/// session changes before the pick is two calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusItemClickPhase {
    Open,
    Pick,
    Whole,
}

/// `status-item-activate`'s parameters: the entry's words, and the phase.
fn status_item_activate_params(
    params: &serde_json::Map<String, Value>,
) -> Result<(String, StatusItemClickPhase), String> {
    if let Some(key) = params
        .keys()
        .find(|key| !["title", "phase"].contains(&key.as_str()))
    {
        return Err(format!(
            "status-item-activate takes only title and phase, not {key:?}."
        ));
    }
    let phase = match params.get("phase").map(Value::as_str) {
        None => StatusItemClickPhase::Whole,
        Some(Some("open")) => StatusItemClickPhase::Open,
        Some(Some("pick")) => StatusItemClickPhase::Pick,
        Some(_) => return Err("status-item-activate's phase is open or pick.".into()),
    };
    params
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .map(|title| (title.to_string(), phase))
        .ok_or_else(|| "status-item-activate needs title (an entry's words).".into())
}

/// `open-tab {tab, waitFor?, subTab?, dialog?}` on the main window. `tab` is
/// Electron's trigger id (`studio`, `sources`, `layout`, `streaming`, …) or a
/// page's own id. `waitFor` is a CSS selector on Electron; the GPUI page is
/// drawn in the same frame, so it is not needed here and is ignored.
/// `subTab` and `dialog` are [`OpenTab`]'s.
pub struct ShellCommands {
    ui: UiThread,
}

impl SmokeCommandHandler for ShellCommands {
    fn handles(&self, command: &str) -> bool {
        command == "drain-native-preview-host-commands"
            || command == "first-run-state"
            || command == "window-theme-tokens"
            || command == "notifications-state"
            || (cfg!(debug_assertions) && command == FORCE_APP_PANIC)
            || command == "open-tab"
            || command == "main-window-id"
            || command == "main-window-state"
            || command == "app-menu"
            || command == "app-menu-activate"
            || command == "app-menu-key"
            || (cfg!(debug_assertions) && STATUS_ITEM_COMMANDS.contains(&command))
            || command == "global-shortcuts-state"
            || command == "global-shortcuts-recorder"
            || command == "deep-link-apple-event"
            || command == "deep-links-state"
            || command == "global-shortcuts-fire"
            || command == "permissions-state"
            || command == "permissions-request"
            || command == "permissions-recheck"
            || command == "permissions-relaunch"
            || command == "camera-extension-request"
            || command == "studio-reveal-vertical-stream"
            || command == "scene-stage-state"
            || command == "scene-stage-gesture"
            || command == "scene-stage-select"
            || (cfg!(debug_assertions) && command == "scene-stage-parity-seed")
            || (cfg!(debug_assertions) && command == "studio-room-picker-parity-seed")
            || (cfg!(debug_assertions) && command == "studio-soundboard-parity-seed")
            || (cfg!(debug_assertions) && command == "guests-page-offline")
            || (cfg!(debug_assertions) && command == "os-integration-parity-seed")
            || (cfg!(debug_assertions) && command == "os-integration-2-parity-seed")
            || (cfg!(debug_assertions) && command == "destinations-upcoming-parity-seed")
            || (cfg!(debug_assertions) && command == "health-alerts-parity-seed")
            || (cfg!(debug_assertions) && command == "preview-parity-seed")
            || command == "room-switch-set"
            || (cfg!(debug_assertions) && command == "shell-dialogs-parity-seed")
            || PREVIEW_COMMANDS.contains(&command)
    }

    fn run<'a>(
        &'a self,
        command: &'a str,
        params: serde_json::Map<String, Value>,
    ) -> videorc_app_core::smoke::CommandFuture<'a> {
        Box::pin(async move {
            if command == "preview-window-set-bounds" {
                return self
                    .ui
                    .run(move |cx| set_preview_window_bounds(&params, cx))
                    .await?;
            }
            if command == "drain-native-preview-host-commands" {
                if !params.is_empty() {
                    return Err("drain-native-preview-host-commands takes no parameters.".into());
                }
                let answer = self
                    .ui
                    .run(|cx| {
                        let preview = shell(cx)?.preview_entity().ok_or(MAIN_WINDOW_NOT_READY)?;
                        preview.read(cx).smoke_drain_host_commands()
                    })
                    .await??;
                let count = preview_drain::wait_for_drain(answer).await?;
                return self
                    .ui
                    .run(move |cx| {
                        let mut status = shell(cx)?.preview("native-preview-surface-status", cx)?;
                        status["drainedCommandCount"] = serde_json::json!(count);
                        Ok(status)
                    })
                    .await?;
            }
            if PREVIEW_COMMANDS.contains(&command) {
                let command = command.to_string();
                return self
                    .ui
                    .run(move |cx| shell(cx)?.preview(&command, cx))
                    .await?;
            }
            if command == "window-theme-tokens" {
                if !params.is_empty() {
                    return Err("window-theme-tokens takes no parameters.".into());
                }
                return self.ui.run(|cx| shell(cx)?.window_theme_tokens(cx)).await?;
            }
            if command == "first-run-state" {
                if !params.is_empty() {
                    return Err("first-run-state takes no parameters.".into());
                }
                return self.ui.run(|cx| shell(cx)?.first_run_state(cx)).await?;
            }
            if command == "notifications-state" {
                if !params.is_empty() {
                    return Err("notifications-state takes no parameters.".into());
                }
                return self.ui.run(|cx| shell(cx)?.notifications(cx)).await?;
            }
            #[cfg(debug_assertions)]
            if command == FORCE_APP_PANIC {
                return force_app_panic(&self.ui, &params);
            }
            #[cfg(debug_assertions)]
            if command == "shell-dialogs-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.dialogs_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "scene-stage-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.scene_stage_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "studio-room-picker-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.room_picker_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "guests-page-offline" {
                return self
                    .ui
                    .run(move |cx| {
                        let offline = params
                            .get("offline")
                            .and_then(Value::as_bool)
                            .ok_or("guests-page-offline: offline is true or false.")?;
                        shell(cx)?.guests_page_offline(offline, cx)?;
                        cx.refresh_windows();
                        Ok(serde_json::json!({ "offline": offline }))
                    })
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "studio-soundboard-parity-seed" {
                return self
                    .ui
                    .run(move |cx| {
                        // `pageOffline` is the Sounds page's, alone in its call.
                        if let Some(offline) = params.get("pageOffline") {
                            let offline = offline.as_bool().ok_or(
                                "studio-soundboard-parity-seed: pageOffline is true or false.",
                            )?;
                            if params.len() > 1 {
                                return Err(
                                    "studio-soundboard-parity-seed: pageOffline goes alone."
                                        .to_string(),
                                );
                            }
                            shell(cx)?.sounds_page_offline(offline, cx)?;
                            cx.refresh_windows();
                            return Ok(serde_json::json!({ "pageOffline": offline }));
                        }
                        let soundboard = crate::screens::studio::soundboard::shared(cx)
                            .ok_or("studio-soundboard-parity-seed: soundboard is not mounted.")?;
                        let result = soundboard
                            .update(cx, |section, cx| section.smoke_seed_soundboard(&params, cx));
                        cx.refresh_windows();
                        result
                    })
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "os-integration-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.os_integration_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "os-integration-2-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.os_integration_2_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "preview-parity-seed" {
                return self
                    .ui
                    .run(move |cx| preview_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "health-alerts-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.health_alerts_parity_seed(&params, cx))
                    .await?;
            }
            #[cfg(debug_assertions)]
            if command == "destinations-upcoming-parity-seed" {
                return self
                    .ui
                    .run(move |cx| shell(cx)?.destinations_upcoming_parity_seed(&params, cx))
                    .await?;
            }
            if command == "permissions-state" {
                return self
                    .ui
                    .run(|cx| {
                        let perms = cx
                            .try_global::<crate::app::permissions::PermissionsGlobal>()
                            .ok_or("Permissions are not installed.")?
                            .0
                            .clone();
                        let snap = perms.snapshot();
                        #[cfg(debug_assertions)]
                        let (deferred, ov_counts) = {
                            let ov = perms.smoke_override_snapshot();
                            (
                                perms.smoke_deferred_reason(),
                                serde_json::json!({
                                    "screenRequestCount": ov.screen_request_count,
                                    "promptRequestCount": ov.prompt_request_count,
                                    "relaunchInterceptedCount": ov.relaunch_intercepted_count,
                                }),
                            )
                        };
                        #[cfg(not(debug_assertions))]
                        let (deferred, ov_counts): (Option<String>, Value) =
                            (None, serde_json::Value::Null);
                        Ok(serde_json::json!({
                            "screen": snap.screen.as_str(),
                            "camera": snap.camera.as_str(),
                            "microphone": snap.microphone.as_str(),
                            "deferredReason": deferred,
                            "smoke": ov_counts,
                        }))
                    })
                    .await?;
            }
            if command == "permissions-recheck" {
                return self
                    .ui
                    .run(|cx| {
                        let perms = cx
                            .try_global::<crate::app::permissions::PermissionsGlobal>()
                            .ok_or("Permissions are not installed.")?
                            .0
                            .clone();
                        perms.recheck();
                        Ok(serde_json::json!({ "rechecked": true }))
                    })
                    .await?;
            }
            if command == "permissions-request" {
                use videorc_app_core::desktop::permissions::SystemPermissionPane;
                let pane_name = params
                    .get("pane")
                    .and_then(Value::as_str)
                    .ok_or("permissions-request needs pane.")?
                    .to_string();
                let pane = match pane_name.as_str() {
                    "camera" => SystemPermissionPane::Camera,
                    "microphone" => SystemPermissionPane::Microphone,
                    "screen" | "screen-recording" => SystemPermissionPane::ScreenRecording,
                    "privacy" | "accessibility" => SystemPermissionPane::Privacy,
                    other => return Err(format!("permissions-request: unknown pane {other:?}.")),
                };
                let open_settings = params.get("openSettings") == Some(&Value::Bool(true));
                if open_settings {
                    return self
                        .ui
                        .run(move |cx| {
                            let perms = cx
                                .try_global::<crate::app::permissions::PermissionsGlobal>()
                                .ok_or("Permissions are not installed.")?
                                .0
                                .clone();
                            perms.open_settings(cx, pane)?;
                            Ok(serde_json::json!({ "openedSettings": true, "pane": pane_name }))
                        })
                        .await?;
                }
                let (tx, rx) = oneshot::channel::<Result<bool, String>>();
                self.ui
                    .run(move |cx| {
                        let perms = cx
                            .try_global::<crate::app::permissions::PermissionsGlobal>()
                            .ok_or("Permissions are not installed.")?
                            .0
                            .clone();
                        let task = perms.request(cx, pane);
                        cx.spawn(async move |_| {
                            let _ = tx.send(task.await);
                        })
                        .detach();
                        Ok::<(), String>(())
                    })
                    .await??;
                let granted = rx
                    .await
                    .map_err(|_| "permissions-request task dropped.".to_string())??;
                return Ok(serde_json::json!({ "pane": pane_name, "granted": granted }));
            }
            if command == "permissions-relaunch" {
                let (tx, rx) = oneshot::channel::<Result<bool, String>>();
                self.ui
                    .run(move |cx| {
                        let perms = cx
                            .try_global::<crate::app::permissions::PermissionsGlobal>()
                            .ok_or("Permissions are not installed.")?
                            .0
                            .clone();
                        let task = perms.relaunch(cx);
                        cx.spawn(async move |_| {
                            let _ = tx.send(task.await);
                        })
                        .detach();
                        Ok::<(), String>(())
                    })
                    .await??;
                let relaunched = rx
                    .await
                    .map_err(|_| "permissions-relaunch task dropped.".to_string())??;
                return Ok(serde_json::json!({ "relaunched": relaunched }));
            }
            if command == "camera-extension-request" {
                let camera = self
                    .ui
                    .run(|cx| {
                        cx.try_global::<crate::app::camera::CameraGlobal>()
                            .map(|g| g.0.clone())
                            .ok_or_else(|| "Camera controller is not installed.".to_string())
                    })
                    .await??;
                #[cfg(debug_assertions)]
                if let Some(phase_name) = params.get("phase").and_then(Value::as_str) {
                    use videorc_app_core::desktop::camera_extension::CameraExtensionPhase;
                    let phase = match phase_name {
                        "idle" => CameraExtensionPhase::Idle,
                        "activating" => CameraExtensionPhase::Activating,
                        "needs-approval" => CameraExtensionPhase::NeedsApproval,
                        "replacing" => CameraExtensionPhase::Replacing,
                        "active" => CameraExtensionPhase::Active,
                        "reboot-required" => CameraExtensionPhase::RebootRequired,
                        "deactivating" => CameraExtensionPhase::Deactivating,
                        "removed" => CameraExtensionPhase::Removed,
                        "failed" => CameraExtensionPhase::Failed,
                        "unavailable" => CameraExtensionPhase::Unavailable,
                        other => {
                            return Err(format!(
                                "camera-extension-request: unknown phase {other:?}."
                            ));
                        }
                    };
                    let detail = params
                        .get("detail")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let report = camera.smoke_report_phase(phase, detail).await?;
                    return Ok(serde_json::json!({ "reported": report }));
                }
                let state = camera.state();
                return serde_json::to_value(&state)
                    .map_err(|error| format!("camera-extension-request serialize: {error}"));
            }
            if command == "main-window-id" {
                return self.ui.run(main_window_id).await?;
            }
            if command == "main-window-state" {
                return self.ui.run(|cx| shell(cx)?.main_window_state(cx)).await?;
            }
            if command == "app-menu" {
                #[cfg(target_os = "macos")]
                return self
                    .ui
                    .run_on_main(crate::platform::macos::menu_inspect::snapshot_main_menu)
                    .await?;
                #[cfg(not(target_os = "macos"))]
                return Err("app-menu is only available on macOS.".into());
            }
            if command == "app-menu-activate" {
                let path: Vec<String> = params
                    .get("path")
                    .and_then(Value::as_array)
                    .ok_or("app-menu-activate needs path (array of menu titles).")?
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| "app-menu-activate path entries must be strings.".into())
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                #[cfg(target_os = "macos")]
                return self
                    .ui
                    .run_on_main(move || {
                        crate::platform::macos::menu_inspect::activate_menu_item(&path)
                    })
                    .await?;
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = path;
                    return Err("app-menu-activate is only available on macOS.".into());
                }
            }
            if command == "status-item-state" {
                if !params.is_empty() {
                    return Err("status-item-state takes no parameters.".into());
                }
                #[cfg(target_os = "macos")]
                return self
                    .ui
                    .run_on_main(crate::platform::macos::status_item::state_json)
                    .await?;
                #[cfg(not(target_os = "macos"))]
                return Err("status-item-state is only available on macOS.".into());
            }
            if command == "status-item-activate" {
                let (title, phase) = status_item_activate_params(&params)?;
                #[cfg(target_os = "macos")]
                return self
                    .ui
                    .run_on_main(move || {
                        crate::platform::macos::status_item::activate(&title, phase)
                    })
                    .await?;
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = (title, phase);
                    return Err("status-item-activate is only available on macOS.".into());
                }
            }
            if command == "app-menu-key" {
                let key = params
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or("app-menu-key needs key.")?
                    .to_string();
                let modifiers: Vec<String> = match params.get("modifiers") {
                    None => Vec::new(),
                    Some(Value::Array(items)) => items
                        .iter()
                        .map(|item| {
                            item.as_str()
                                .map(str::to_string)
                                .ok_or_else(|| "app-menu-key modifiers must be strings.".into())
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                    Some(_) => return Err("app-menu-key modifiers must be an array.".into()),
                };
                #[cfg(target_os = "macos")]
                return self
                    .ui
                    .run_on_main(move || {
                        crate::platform::macos::menu_inspect::perform_menu_key(&key, &modifiers)
                    })
                    .await?;
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = (key, modifiers);
                    return Err("app-menu-key is only available on macOS.".into());
                }
            }
            if command == "global-shortcuts-recorder" {
                let armed = params.get("armed").and_then(Value::as_bool);
                #[cfg(debug_assertions)]
                let expire_idle = params.get("expireIdle") == Some(&Value::Bool(true));
                return self
                    .ui
                    .run(move |cx| {
                        let keys = cx
                            .try_global::<crate::app::hotkeys::HotkeysGlobal>()
                            .ok_or("The global shortcuts are not installed.")?;
                        if let Some(armed) = armed {
                            keys.0.set_recorder_armed(armed);
                        }
                        #[cfg(debug_assertions)]
                        if expire_idle {
                            keys.0.smoke_expire_recorder_idle();
                        }
                        Ok(serde_json::json!({
                            "armed": keys.0.is_recorder_armed(),
                            "registration": keys.0.registration(),
                        }))
                    })
                    .await?;
            }
            // The global shortcuts as registered (each action's key taken
            // or not, why none can be), and one action run as its key press
            // runs it (P1526–P1537).
            if command == "global-shortcuts-state" {
                return self
                    .ui
                    .run(|cx| {
                        let keys = cx
                            .try_global::<crate::app::hotkeys::HotkeysGlobal>()
                            .ok_or("The global shortcuts are not installed.")?;
                        serde_json::to_value(keys.0.registration()).map_err(|e| e.to_string())
                    })
                    .await?;
            }
            // A link as the open-URL Apple Event delivers it (the real path's
            // `links::receive`), and what the links did (P1516–P1521).
            if command == "deep-link-apple-event" {
                let url = params
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or("deep-link-apple-event needs a url.")?
                    .to_string();
                return self
                    .ui
                    .run(move |cx| {
                        let links = cx
                            .try_global::<crate::app::links::LinksGlobal>()
                            .ok_or("The links are not installed.")?;
                        crate::app::links::receive(
                            &links.0,
                            &[url],
                            videorc_app_core::desktop::deep_link::LinkSource::AppleEvent,
                        );
                        Ok(serde_json::json!({ "delivered": true }))
                    })
                    .await?;
            }
            if command == "deep-links-state" {
                return self
                    .ui
                    .run(|cx| {
                        let links = cx
                            .try_global::<crate::app::links::LinksGlobal>()
                            .ok_or("The links are not installed.")?;
                        serde_json::to_value(links.0.snapshot()).map_err(|e| e.to_string())
                    })
                    .await?;
            }
            if command == "global-shortcuts-fire" {
                let action = params
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or("global-shortcuts-fire needs an action.")?
                    .to_string();
                return self
                    .ui
                    .run(move |cx| {
                        let keys = cx
                            .try_global::<crate::app::hotkeys::HotkeysGlobal>()
                            .ok_or("The global shortcuts are not installed.")?;
                        if keys.0.run_action(&action) {
                            Ok(serde_json::json!({ "fired": action }))
                        } else {
                            Err(format!("The app can't run {action} from a key."))
                        }
                    })
                    .await?;
            }
            if command == "scene-stage-gesture" {
                let (action, at, modifiers) = stage_gesture_params(&params)?;
                return self
                    .ui
                    .run(move |cx| stage_gesture(action, at, modifiers, cx))
                    .await?;
            }
            if command == "scene-stage-select" {
                if params.keys().any(|key| key != "id") {
                    return Err("scene-stage-select takes the stage id only (id).".into());
                }
                let id = params
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("scene-stage-select needs id (a stage id).")?
                    .to_string();
                return self
                    .ui
                    .run(move |cx| shell(cx)?.scene_select(&id, cx))
                    .await?;
            }
            if command == "scene-stage-state" {
                if !params.is_empty() {
                    return Err("scene-stage-state takes no parameters.".into());
                }
                return self.ui.run(|cx| shell(cx)?.scene_stage(cx)).await?;
            }
            if command == "room-switch-set" {
                let (switch, enabled) = room_switch_params(&params)?;
                return self
                    .ui
                    .run(move |cx| shell(cx)?.room_switch(switch, enabled, cx))
                    .await?;
            }
            if command == "studio-reveal-vertical-stream" {
                return self
                    .ui
                    .run(move |cx| {
                        shell(cx)?.reveal_studio_vertical_stream(cx)?;
                        Ok(serde_json::json!({ "revealed": "vertical-stream" }))
                    })
                    .await?;
            }
            let tab = params
                .get("tab")
                .and_then(Value::as_str)
                .unwrap_or("studio")
                .to_string();
            let page = PageId::from_tab_param(&tab)
                .ok_or_else(|| format!("open-tab: no page is called {tab:?}."))?;
            let open = OpenTab::from_params(&params)?;
            let sub_tab = open.sub_tab.clone();
            self.ui
                .run(move |cx| shell(cx)?.open_page(page, open, cx))
                .await??;
            Ok(serde_json::json!({ "activeTab": tab, "subTab": sub_tab }))
        })
    }
}

/// `main-window-id`: the OS capture id and bounds, as Electron's
/// `getMediaSourceId` / `getBounds` answer them. Bounds are top-left screen
/// points. `capture-page` stays refused (gap 3).
fn main_window_id(cx: &mut App) -> Result<Value, String> {
    use crate::platform::{self, ScreenFrame};
    let handle = shell(cx)?
        .window(videorc_app_core::smoke::security::UiWindow::Main, cx)
        .ok_or_else(|| MAIN_WINDOW_NOT_READY.to_string())?;
    handle
        .update(cx, |_, window, cx| {
            let bounds = window.bounds();
            // The window's display in pixels, as the Output page's "Check this
            // computer" reads it for the performance check's ceiling
            // (Electron's `screen.width * devicePixelRatio`).
            let scale = window.scale_factor();
            let display = window.display(cx).map(|display| {
                let size = display.bounds().size;
                serde_json::json!({
                    "width": (f32::from(size.width) * scale).round() as u32,
                    "height": (f32::from(size.height) * scale).round() as u32,
                })
            });
            let frame = ScreenFrame {
                x: f64::from(f32::from(bounds.origin.x)),
                y: f64::from(f32::from(bounds.origin.y)),
                width: f64::from(f32::from(bounds.size.width)),
                height: f64::from(f32::from(bounds.size.height)),
            };
            Ok(serde_json::json!({
                "windowId": platform::current().capture_window_id(window),
                "bounds": {
                    "x": frame.x,
                    "y": frame.y,
                    "width": frame.width,
                    "height": frame.height,
                },
                "display": display,
            }))
        })
        .map_err(|_| MAIN_WINDOW_NOT_READY.to_string())?
}

/// Debug-only `preview-parity-seed {phase?, native?, permission?}`: holds
/// what the Studio's stage reads from the Preview (`preview::ParitySeed`),
/// for the parity proof's preview states (P135, P137, P141, P145). `phase`
/// is an element phase (`starting`, `healing`, `fallback`, `stalled`,
/// `presenting`, `disconnected`), `native` the surface as the stage sees it,
/// `permission` `screen`, `camera` or `unknown`. A key left out or `null`
/// lets that read go; no keys let them all go. Answers the Preview's state.
#[cfg(debug_assertions)]
fn preview_parity_seed(
    params: &serde_json::Map<String, Value>,
    cx: &mut App,
) -> Result<Value, String> {
    use videorc_preview::element::Phase;
    use videorc_preview::lifecycle::PermissionStatus;
    const NAME: &str = "preview-parity-seed";
    if let Some(key) = params
        .keys()
        .find(|key| !["phase", "native", "permission"].contains(&key.as_str()))
    {
        return Err(format!("{NAME}: unknown key {key}."));
    }
    let text = |key: &str| -> Result<Option<&str>, String> {
        match params.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.as_str())),
            Some(other) => Err(format!(
                "{NAME}: {key} must be a string or null (got {other})."
            )),
        }
    };
    let phase = text("phase")?
        .map(|phase| match phase {
            "disconnected" => Ok(Phase::Disconnected),
            "starting" => Ok(Phase::Starting),
            "presenting" => Ok(Phase::Presenting),
            "healing" => Ok(Phase::Healing),
            "stalled" => Ok(Phase::Stalled),
            "fallback" => Ok(Phase::Fallback),
            other => Err(format!("{NAME}: phase {other} is not an element phase.")),
        })
        .transpose()?;
    let native = match params.get("native") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(native)) => Some(*native),
        Some(other) => {
            return Err(format!(
                "{NAME}: native must be true, false or null (got {other})."
            ));
        }
    };
    let permission = text("permission")?
        .map(|permission| match permission {
            "screen" => Ok(PermissionStatus::ScreenRecordingRequired),
            "camera" => Ok(PermissionStatus::CameraRequired),
            "unknown" => Ok(PermissionStatus::Unknown),
            other => Err(format!(
                "{NAME}: permission must be screen, camera or unknown (got {other})."
            )),
        })
        .transpose()?;
    let preview = shell(cx)?
        .preview_entity()
        .ok_or_else(|| MAIN_WINDOW_NOT_READY.to_string())?;
    crate::preview::set_parity_seed(crate::preview::ParitySeed {
        phase,
        native,
        permission,
    });
    preview.update(cx, |preview, cx| {
        preview.parity_seed_changed();
        cx.notify();
    });
    cx.refresh_windows();
    Ok(preview.read(cx).smoke_state())
}

/// `preview-window-set-bounds {x?, y?, width?, height?}`: the Preview
/// window's frame in top-left screen points, each side not given kept; its
/// state after (the layer follows at the window's next layout).
fn set_preview_window_bounds(
    params: &serde_json::Map<String, Value>,
    cx: &mut App,
) -> Result<Value, String> {
    use crate::platform::{self, ScreenFrame};
    let preview = shell(cx)?
        .preview_entity()
        .ok_or_else(|| MAIN_WINDOW_NOT_READY.to_string())?;
    let handle = preview
        .read(cx)
        .floating_window()
        .ok_or("preview-window-set-bounds: the Preview window is not open.")?;
    handle
        .update(cx, |_, window, cx| {
            let bounds = window.bounds();
            let side = |key: &str, current: gpui::Pixels| {
                params
                    .get(key)
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::from(f32::from(current)))
            };
            let frame = ScreenFrame {
                x: side("x", bounds.origin.x),
                y: side("y", bounds.origin.y),
                width: side("width", bounds.size.width),
                height: side("height", bounds.size.height),
            };
            // setFrame runs inside GPUI's update, where AppKit's synchronous
            // resize callback cannot re-enter this window. Synchronize GPUI's
            // cached viewport_size and schedule a redraw immediately after
            // applying the frame, matching smoke/windows.rs::place.
            platform::current().set_window_frame(window, frame)?;
            window.bounds_changed(cx);
            Ok::<_, String>(())
        })
        .map_err(|_| "preview-window-set-bounds: the Preview window closed.".to_string())??;
    #[cfg(target_os = "macos")]
    preview.update(cx, |preview, cx| preview.sync_floating_bounds(cx));
    let mut state = preview.read(cx).smoke_state();
    let bounds = handle
        .update(cx, |_, window, _| window.bounds())
        .ok()
        .map(|bounds| {
            serde_json::json!({
                "x": f32::from(bounds.origin.x),
                "y": f32::from(bounds.origin.y),
                "width": f32::from(bounds.size.width),
                "height": f32::from(bounds.size.height),
            })
        });
    state["bounds"] = bounds.unwrap_or(Value::Null);
    Ok(state)
}

/// The shell's answers, where the driver's foreground jobs find them.
struct ShellSlot(Rc<dyn ShellSmoke>);

impl Global for ShellSlot {}

/// The shell's [`ShellSmoke`], or the sentence the client retries on.
pub(crate) fn shell(cx: &App) -> Result<Rc<dyn ShellSmoke>, String> {
    cx.try_global::<ShellSlot>()
        .map(|slot| slot.0.clone())
        .ok_or_else(|| MAIN_WINDOW_NOT_READY.to_string())
}

/// `scene-stage-gesture`'s steps: Electron's scene-item-drag smoke sends
/// trusted pointer events one at a time over CDP and reads the stage and the
/// backend between them; this is the same, through the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageGestureAction {
    Press,
    Move,
    Release,
}

/// `{action: "press" | "move" | "release", x, y, modifiers?: ["shift" | "alt" | ...]}`,
/// main-window points.
fn stage_gesture_params(
    params: &serde_json::Map<String, Value>,
) -> Result<(StageGestureAction, (f64, f64), gpui::Modifiers), String> {
    if let Some(key) = params
        .keys()
        .find(|key| !matches!(key.as_str(), "action" | "x" | "y" | "modifiers"))
    {
        return Err(format!(
            "scene-stage-gesture takes action, x, y and optional modifiers, not {key:?}."
        ));
    }
    let action = match params.get("action").and_then(Value::as_str) {
        Some("press") => StageGestureAction::Press,
        Some("move") => StageGestureAction::Move,
        Some("release") => StageGestureAction::Release,
        _ => return Err("scene-stage-gesture's action is press, move or release.".into()),
    };
    let number = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("scene-stage-gesture needs {key} in main-window points."))
    };
    let mut modifiers = gpui::Modifiers::none();
    if let Some(raw) = params.get("modifiers") {
        let Some(items) = raw.as_array() else {
            return Err(
                "scene-stage-gesture's modifiers must be an array of modifier names.".into(),
            );
        };
        for item in items {
            match item.as_str() {
                Some("shift") => modifiers.shift = true,
                Some("alt") => modifiers.alt = true,
                Some("control") => modifiers.control = true,
                Some("command" | "meta") => modifiers.platform = true,
                _ => {
                    return Err(format!("scene-stage-gesture: unknown modifier {item:?}."));
                }
            }
        }
    }
    Ok((action, (number("x")?, number("y")?), modifiers))
}

/// One pointer step on the main window, between two frames: the one it hits
/// against and the one it paints (the stage's ghost and its draft follow
/// that frame, as a real pointer's do).
fn stage_gesture(
    action: StageGestureAction,
    at: (f64, f64),
    modifiers: gpui::Modifiers,
    cx: &mut App,
) -> Result<Value, String> {
    let handle = shell(cx)?
        .window(UiWindow::Main, cx)
        .ok_or(MAIN_WINDOW_NOT_READY)?;
    handle
        .update(cx, |_, window, cx| {
            // Hit-testing reads the last frame's hitboxes: draw the page as it
            // is now first (a scroll or a selection may not have painted yet).
            window.refresh();
            window.draw(cx).clear(cx);
            match action {
                StageGestureAction::Press => driver::pointer_press(at, modifiers, window, cx),
                StageGestureAction::Move => driver::pointer_move(at, modifiers, window, cx),
                StageGestureAction::Release => driver::pointer_release(at, modifiers, window, cx),
            }
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .map_err(|_| MAIN_WINDOW_NOT_READY.to_string())?;
    Ok(serde_json::json!({ "action": format!("{action:?}").to_lowercase(), "x": at.0, "y": at.1 }))
}

/// `room-switch-set`'s switches (Electron's `roomSounds`, `roomScenes`,
/// `roomGraphics`, `roomAvatar`, `roomAvatarGuests`).
pub const ROOM_SWITCHES: &[&str] = &["sounds", "scenes", "graphics", "avatar", "avatarGuests"];

/// `{switch, enabled}`.
fn room_switch_params(
    params: &serde_json::Map<String, Value>,
) -> Result<(&'static str, bool), String> {
    if let Some(key) = params
        .keys()
        .find(|key| !matches!(key.as_str(), "switch" | "enabled"))
    {
        return Err(format!(
            "room-switch-set takes switch and enabled, not {key:?}."
        ));
    }
    let named = params
        .get("switch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let switch = ROOM_SWITCHES
        .iter()
        .copied()
        .find(|known| *known == named)
        .ok_or_else(|| format!("room-switch-set's switch is one of {ROOM_SWITCHES:?}."))?;
    let enabled = params
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or("room-switch-set needs enabled (true or false).")?;
    Ok((switch, enabled))
}

enum UiJob {
    WithApp(Box<dyn FnOnce(&mut App) + Send>),
    /// Runs directly on the foreground executor without borrowing `App`, so
    /// AppKit callbacks such as `validateMenuItem:` and `on_app_menu_action`
    /// can borrow `App` re-entrantly without panicking.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OnMain(Box<dyn FnOnce() + Send>),
}

/// `force-app-panic`: a panic on GPUI's foreground, as a bug in a UI
/// callback would raise one, for `smoke:gpui-app-crash-survival`'s panic mode
/// (S4.M1 with S4.M2's crash log and notice). It answers first; the panic
/// runs on the next foreground turn. Compiled into debug builds only (a
/// release build neither handles nor contains it), and reachable only through
/// the smoke command server, which runs only in smoke mode.
pub const FORCE_APP_PANIC: &str = "force-app-panic";
#[cfg(debug_assertions)]
pub const FORCE_APP_PANIC_MESSAGE: &str = "forced app crash via the smoke command force-app-panic";

#[cfg(debug_assertions)]
fn force_app_panic(
    ui: &UiThread,
    params: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    if !params.is_empty() {
        return Err(format!("{FORCE_APP_PANIC} takes no parameters."));
    }
    ui.post(|_| panic!("{FORCE_APP_PANIC_MESSAGE}"))?;
    Ok(serde_json::json!({ "panicking": true }))
}

/// A handle the server's tasks use to run work on GPUI's foreground.
#[derive(Clone)]
pub struct UiThread {
    jobs: mpsc::UnboundedSender<UiJob>,
}

impl UiThread {
    /// Starts the foreground loop that runs each job with the app.
    pub fn install(cx: &mut App) -> Self {
        let (jobs, mut queue) = mpsc::unbounded_channel::<UiJob>();
        cx.spawn(async move |cx| {
            while let Some(job) = queue.recv().await {
                match job {
                    UiJob::WithApp(work) => {
                        cx.update(work);
                    }
                    UiJob::OnMain(work) => work(),
                }
            }
        })
        .detach();
        Self { jobs }
    }

    /// Queues `work` on the foreground without waiting for it.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn post(&self, work: impl FnOnce(&mut App) + Send + 'static) -> Result<(), String> {
        self.jobs
            .send(UiJob::WithApp(Box::new(work)))
            .map_err(|_| "The app's UI thread has stopped.".to_string())
    }

    /// Runs `work` on the foreground and hands back its answer.
    pub async fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut App) -> R + Send + 'static,
    ) -> Result<R, String> {
        let (answer, answered) = oneshot::channel();
        self.jobs
            .send(UiJob::WithApp(Box::new(move |cx| {
                let _ = answer.send(work(cx));
            })))
            .map_err(|_| "The app's UI thread has stopped.".to_string())?;
        answered
            .await
            .map_err(|_| "The app's UI thread dropped the command.".to_string())
    }

    /// Runs `work` on the foreground thread with no `App` borrow held.
    #[cfg(target_os = "macos")]
    pub async fn run_on_main<R: Send + 'static>(
        &self,
        work: impl FnOnce() -> R + Send + 'static,
    ) -> Result<R, String> {
        let (answer, answered) = oneshot::channel();
        self.jobs
            .send(UiJob::OnMain(Box::new(move || {
                let _ = answer.send(work());
            })))
            .map_err(|_| "The app's UI thread has stopped.".to_string())?;
        answered
            .await
            .map_err(|_| "The app's UI thread dropped the command.".to_string())
    }
}

/// What [`start`] needs from the shell.
pub struct SmokeStart {
    /// The runtime the backend client and the supervisor run on.
    pub runtime: tokio::runtime::Handle,
    pub backend: watch::Receiver<BackendState>,
    /// Where the isolated backend keeps its data, `None` for real data.
    pub isolated_backend: Option<IsolatedBackendPaths>,
    pub packaged: bool,
    /// The app's quit, as `app-quit` asks for it.
    pub quit: QuitHook,
    /// S1.6a's Studio commands (`STUDIO_COMMANDS`), when the Studio exists.
    pub studio: Option<Arc<dyn SmokeCommandHandler>>,
    /// Further window commands from the slices that own them.
    pub windows: Vec<Arc<dyn SmokeCommandHandler>>,
    pub shell: Rc<dyn ShellSmoke>,
}

/// Starts the server when the switch is on (Electron's
/// `smokeCommandServerEnabled`): binds loopback on the runtime and prints
/// `[smoke] preview-motion-ready …` (and `[smoke] backend-ready …` on each
/// backend generation when asked). Off, it does nothing at all.
pub fn start(cx: &mut App, start: SmokeStart) -> bool {
    let env = |name: &str| std::env::var(name).ok();
    let Some(switch) = SmokeSwitch::resolve(env, start.packaged) else {
        return false;
    };
    cx.set_global(ShellSlot(start.shell));
    let ui = UiThread::install(cx);
    let output_dir = std::env::var_os(videorc_app_core::smoke::vars::OUTPUT_DIR)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let mut commands = AppSmokeCommands::new(
        Arc::new(SupervisorAdmin::new(start.backend.clone())),
        AppSmokeConfig::from_env(env, start.packaged, start.isolated_backend),
        start.quit,
    )
    .with_handler(Arc::new(capture::CaptureCommands::new(
        ui.clone(),
        output_dir.clone(),
    )))
    .with_handler(Arc::new(driver::UiDriver::new(ui.clone(), output_dir)))
    .with_handler(Arc::new(windows::WindowCommands::new(ui.clone())))
    .with_handler(Arc::new(ShellCommands { ui }))
    .with_handler(Arc::new(obs_import::ObsImportCommand::new(
        start.backend.clone(),
    )));
    if let Some(studio) = start.studio {
        commands = commands.with_handler(studio);
    }
    for windows in start.windows {
        commands = commands.with_handler(windows);
    }
    let backend = start.backend;
    start.runtime.spawn(async move {
        match SmokeServer::bind_loopback(switch.options(), Arc::new(commands)).await {
            Ok(server) => {
                println!(
                    "{}",
                    switch.ready_marker(server.local_addr(), std::process::id())
                );
                if print_backend_ready_requested(|name| std::env::var(name).ok()) {
                    spawn_backend_ready_markers(backend, |line| println!("{line}"));
                }
                // The server lives as long as the app (dropping it stops it).
                std::future::pending::<()>().await;
                drop(server);
            }
            Err(error) => eprintln!("[smoke] the command server did not start: {error:#}"),
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::{
        OpenTab, STATUS_ITEM_COMMANDS, SmokeDialog, StageGestureAction, StatusItemClickPhase,
        room_switch_params, stage_gesture_params, status_item_activate_params,
    };
    use serde_json::{Map, Value, json};
    use videorc_app_core::first_run::{Goal, Step};

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_stage_gesture_is_one_pointer_step_in_window_points() {
        assert_eq!(
            stage_gesture_params(&params(json!({ "action": "press", "x": 10.5, "y": 20 }))),
            Ok((
                StageGestureAction::Press,
                (10.5, 20.0),
                gpui::Modifiers::none()
            ))
        );
        assert_eq!(
            stage_gesture_params(&params(json!({
                "action": "move",
                "x": 12,
                "y": 24,
                "modifiers": ["shift", "alt"]
            }))),
            Ok((
                StageGestureAction::Move,
                (12.0, 24.0),
                gpui::Modifiers {
                    shift: true,
                    alt: true,
                    ..gpui::Modifiers::none()
                }
            ))
        );
        assert_eq!(
            stage_gesture_params(&params(json!({ "action": "release", "x": 0, "y": 0 }))),
            Ok((
                StageGestureAction::Release,
                (0.0, 0.0),
                gpui::Modifiers::none()
            ))
        );
        assert!(
            stage_gesture_params(&params(json!({ "action": "tap", "x": 1, "y": 2 })))
                .unwrap_err()
                .contains("press, move or release")
        );
        assert!(
            stage_gesture_params(&params(json!({ "action": "move", "x": 1 })))
                .unwrap_err()
                .contains("needs y")
        );
        assert!(
            stage_gesture_params(&params(
                json!({ "action": "move", "x": 1, "y": 2, "steps": 3 })
            ))
            .unwrap_err()
            .contains("\"steps\"")
        );
        assert!(
            stage_gesture_params(&params(
                json!({ "action": "move", "x": 1, "y": 2, "modifiers": ["bogus"] })
            ))
            .unwrap_err()
            .contains("unknown modifier")
        );
    }

    #[test]
    fn status_item_activate_takes_a_title_and_a_phase() {
        let read = |value| status_item_activate_params(&params(value));
        for (value, phase) in [
            (json!({ "title": "Stop" }), StatusItemClickPhase::Whole),
            (
                json!({ "title": "Stop", "phase": "open" }),
                StatusItemClickPhase::Open,
            ),
            (
                json!({ "title": "Stop", "phase": "pick" }),
                StatusItemClickPhase::Pick,
            ),
        ] {
            assert_eq!(read(value), Ok(("Stop".to_string(), phase)));
        }
        for (value, why) in [
            (json!({}), "needs title"),
            (json!({ "title": "  " }), "needs title"),
            (json!({ "title": "Quit Videorc", "x": 1 }), "\"x\""),
            (json!({ "title": "Stop", "phase": "close" }), "open or pick"),
            (json!({ "title": "Stop", "phase": 1 }), "open or pick"),
        ] {
            let refused = read(value).unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
    }

    /// Debug-only, and only where the server admits them as window
    /// commands (`smoke::security`, `smoke::commands`).
    #[test]
    fn the_status_item_commands_are_debug_window_commands() {
        use videorc_app_core::smoke::APP_WINDOW_COMMANDS;
        use videorc_app_core::smoke::security::is_smoke_command;
        for name in STATUS_ITEM_COMMANDS {
            assert_eq!(
                APP_WINDOW_COMMANDS.contains(&name),
                cfg!(debug_assertions),
                "{name}"
            );
            assert_eq!(is_smoke_command(name), cfg!(debug_assertions), "{name}");
        }
    }

    #[test]
    fn a_room_switch_names_one_of_the_room_switches() {
        assert_eq!(
            room_switch_params(&params(json!({ "switch": "sounds", "enabled": true }))),
            Ok(("sounds", true))
        );
        assert_eq!(
            room_switch_params(&params(
                json!({ "switch": "avatarGuests", "enabled": false })
            )),
            Ok(("avatarGuests", false))
        );
        assert!(
            room_switch_params(&params(json!({ "switch": "lights", "enabled": true })))
                .unwrap_err()
                .contains("one of")
        );
        assert!(
            room_switch_params(&params(json!({ "switch": "scenes" })))
                .unwrap_err()
                .contains("needs enabled")
        );
        assert!(
            room_switch_params(&params(
                json!({ "switch": "scenes", "enabled": true, "x": 1 })
            ))
            .unwrap_err()
            .contains("\"x\"")
        );
    }

    #[test]
    fn open_tab_reads_its_sub_tab_and_dialog() {
        assert_eq!(
            OpenTab::from_params(&params(json!({ "tab": "settings" }))),
            Ok(OpenTab::default())
        );
        assert_eq!(
            OpenTab::from_params(&params(json!({ "subTab": "voice", "dialog": "palette" }))),
            Ok(OpenTab {
                sub_tab: Some("voice".into()),
                dialog: Some(SmokeDialog::Palette),
            })
        );
        assert_eq!(
            OpenTab::from_params(&params(
                json!({ "dialog": "first-run", "step": "look", "goal": "stream" })
            ))
            .map(|open| open.dialog),
            Ok(Some(SmokeDialog::FirstRun {
                step: Step::Look,
                goal: Some(Goal::Stream),
                offline: false,
            }))
        );
        assert_eq!(
            OpenTab::from_params(&params(json!({
                "dialog": "first-run",
                "step": "destinations",
                "goal": "stream",
                "offline": true
            })))
            .map(|open| open.dialog),
            Ok(Some(SmokeDialog::FirstRun {
                step: Step::Destinations,
                goal: Some(Goal::Stream),
                offline: true,
            }))
        );
    }

    #[test]
    fn open_tab_names_what_it_does_not_know() {
        for bad in [
            json!({ "dialog": "settings" }),
            json!({ "dialog": "first-run", "step": "welcome" }),
            json!({ "dialog": "first-run", "goal": "podcast" }),
            json!({ "dialog": "first-run", "offline": "yes" }),
        ] {
            assert!(OpenTab::from_params(&params(bad)).is_err());
        }
    }
}

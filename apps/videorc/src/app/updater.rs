//! The updater in the app (plan 260, L4): the core's [`Updater`] for the
//! sidebar's update chip (P021) and Settings → About's update row (P1430,
//! P1431). The window redraws when the status changes, so both read it as
//! they draw.
//!
//! A downloaded update also says so once in a system notification (P1554,
//! `updateReadyNotification`), never while Videorc records or is on air.
//!
//! The driver is [`super::update_feed`]'s (plan 260 S5.2, L2): the GPUI
//! app's own feed on macOS, the changelog notice on Linux, and on a build
//! that can't update itself `NoFeed` (no request, no download, and the row
//! says so).

use std::sync::Arc;

use gpui::{App, Global, SystemNotification};
use tokio::sync::watch;
use videorc_app_core::log::Logger;
use videorc_app_core::studio::scenes_section::session_active;
use videorc_app_core::supervisor::SupervisorRestart;
use videorc_app_core::updater::{UpdateStatus, Updater, update_ready_notification};

use videorc_app_core::{BackendClient, BackendState, Studio};

/// The update-ready notice's tag: a newer one replaces it.
const UPDATE_READY_TAG: &str = "videorc-update-ready";

/// Debug-only system notification capture so `P1554` (update-ready banner) and
/// `P1558` (watchdog alert banner) can be verified without popping host banners.
#[cfg(debug_assertions)]
#[derive(Default, Clone)]
pub struct CapturedSystemNotification {
    pub tag: String,
    pub title: String,
    pub body: String,
}

#[cfg(debug_assertions)]
#[derive(Default)]
struct SmokeSystemNotifications {
    intercept: bool,
    captured: Vec<CapturedSystemNotification>,
}

#[cfg(debug_assertions)]
fn smoke_notif_slot() -> &'static std::sync::Mutex<SmokeSystemNotifications> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<SmokeSystemNotifications>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(SmokeSystemNotifications::default()))
}

#[cfg(debug_assertions)]
pub fn smoke_set_intercept_notifications(intercept: bool) {
    let mut slot = smoke_notif_slot().lock().unwrap_or_else(|p| p.into_inner());
    slot.intercept = intercept;
    if intercept {
        slot.captured.clear();
    }
}

#[cfg(debug_assertions)]
pub fn smoke_captured_notifications() -> Vec<CapturedSystemNotification> {
    smoke_notif_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .captured
        .clone()
}

/// Posts a system notification through GPUI, or records it when debug
/// notification interception is armed.
pub fn show_system_notification_or_capture(notification: SystemNotification, cx: &mut App) {
    #[cfg(debug_assertions)]
    {
        let mut slot = smoke_notif_slot().lock().unwrap_or_else(|p| p.into_inner());
        if slot.intercept {
            slot.captured.push(CapturedSystemNotification {
                tag: notification.tag.to_string(),
                title: notification.title.to_string(),
                body: notification.body.to_string(),
            });
            return;
        }
    }
    cx.show_system_notification(notification);
}

#[cfg(debug_assertions)]
fn smoke_status_slot() -> &'static std::sync::Mutex<Option<UpdateStatus>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Option<UpdateStatus>>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(None))
}

#[cfg(debug_assertions)]
fn smoke_install_attempts_slot() -> &'static std::sync::Mutex<Vec<bool>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<Vec<bool>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(debug_assertions)]
pub fn smoke_set_status(next: Option<UpdateStatus>, cx: &mut App) {
    *smoke_status_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = next.clone();
    if next.is_none() {
        smoke_install_attempts_slot()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
    if let Some(UpdateStatus::Downloaded { version }) = &next
        && let Some(notice) = update_ready_notification(version, capture_active(cx))
    {
        show_system_notification_or_capture(
            SystemNotification {
                tag: UPDATE_READY_TAG.into(),
                title: notice.title.into(),
                body: notice.body.into(),
                actions: Vec::new(),
            },
            cx,
        );
    }
    cx.refresh_windows();
}

#[cfg(debug_assertions)]
pub fn smoke_install_attempts() -> Vec<bool> {
    smoke_install_attempts_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// What the chip and the row reach the updater through.
#[derive(Clone)]
pub struct Shared {
    pub updater: Arc<Updater>,
    pub studio: Arc<Studio<BackendClient>>,
}

impl Global for Shared {}

/// The app's updater: this build's driver and its silent checks
/// ([`super::update_feed::start`]). A build that can't update says so at
/// once, as Electron's unpackaged builds do.
pub fn start(
    runtime: &tokio::runtime::Handle,
    user_data_dir: &std::path::Path,
    restart: SupervisorRestart,
    backend: watch::Receiver<BackendState>,
    packaged: bool,
    logger: &Logger,
) -> Arc<Updater> {
    super::update_feed::start(runtime, user_data_dir, restart, backend, packaged, logger)
}

/// Makes the updater reachable from the chip and Settings, and redraws the
/// windows when its status changes.
pub fn install(cx: &mut App, updater: Arc<Updater>, studio: Arc<Studio<BackendClient>>) {
    let mut status = updater.watch();
    cx.set_global(Shared { updater, studio });
    // Restart & install, once the backend admitted it: the app quits the
    // normal way and the platform installer runs at the quit.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(mut quit) = super::update_feed::quit_requests() {
        cx.spawn(async move |cx| {
            while quit.changed().await.is_ok() {
                if *quit.borrow_and_update() {
                    cx.update(super::exit::ExitGuard::quit_unasked);
                    break;
                }
            }
        })
        .detach();
    }
    cx.spawn(async move |cx| {
        let mut announced: Option<String> = None;
        while status.changed().await.is_ok() {
            let now = status.borrow_and_update().clone();
            cx.update(|cx| {
                // P1554: once per downloaded version, never while capturing.
                if let UpdateStatus::Downloaded { version } = &now
                    && announced.as_ref() != Some(version)
                {
                    announced = Some(version.clone());
                    if let Some(notice) = update_ready_notification(version, capture_active(cx)) {
                        show_system_notification_or_capture(
                            SystemNotification {
                                tag: UPDATE_READY_TAG.into(),
                                title: notice.title.into(),
                                body: notice.body.into(),
                                actions: Vec::new(),
                            },
                            cx,
                        );
                    }
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// The status now; unsupported before the updater is installed.
pub fn status(cx: &App) -> UpdateStatus {
    #[cfg(debug_assertions)]
    if let Some(overridden) = smoke_status_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
    {
        return overridden;
    }
    cx.try_global::<Shared>()
        .map(|shared| shared.updater.status())
        .unwrap_or(UpdateStatus::Unsupported { reason: None })
}

/// Whether Videorc records or is on air (or starts or stops): an update
/// never installs then.
pub fn capture_active(cx: &App) -> bool {
    cx.try_global::<Shared>()
        .is_some_and(|shared| session_active(&shared.studio.snapshot()))
}

/// Check for updates, Check again, Try again.
pub fn check(cx: &mut App) {
    if let Some(shared) = cx.try_global::<Shared>() {
        shared.updater.check();
    }
}

/// Restart & install, and the chip's Restart to update.
pub fn install_update(cx: &mut App) {
    let capture = capture_active(cx);
    #[cfg(debug_assertions)]
    if smoke_status_slot()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_some()
    {
        let allowed = videorc_app_core::updater::is_update_installable(&status(cx), capture);
        smoke_install_attempts_slot()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(allowed);
        return;
    }
    if let Some(shared) = cx.try_global::<Shared>() {
        shared.updater.install(capture);
    }
}

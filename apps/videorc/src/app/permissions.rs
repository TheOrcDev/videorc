//! Camera, microphone and screen permissions, and Reopen Videorc (plan 260
//! S2.6a part 3): the app's half of the core's
//! `desktop::{permissions, grant_watch, permission_restart}`, as
//! videorc-rust's `desktop/permissions.rs` runs them, with the OS calls
//! behind [`crate::platform`].
//!
//! - **The grants** are read and asked for through the platform:
//!   AVFoundation and CoreGraphics on macOS; `unknown` / `not-applicable`
//!   elsewhere, by name. The core asks only a never-asked computer; a
//!   denial's only door is System Settings.
//! - **A fresh grant** restarts the backend once (the supervisor's restart
//!   under the backend's interruption lease), deferred while capture is
//!   active or unknown and run when it goes idle. The grant watcher notices
//!   a grant made in System Settings; the main window coming to the front
//!   re-checks it.
//! - **Reopen Videorc** quits the normal way (the backend stops) and, after
//!   the shutdown, starts the app again with this launch's arguments
//!   ([`RELAUNCHED_ARG`] added, the links left out), refused while a session
//!   runs. The new process waits for this one's single-instance lock.
//!
//! Settings → Permissions, setup and the Sources page's alerts call
//! [`Permissions::request`], [`Permissions::open_settings`] and
//! [`Permissions::relaunch`] when they land (Phase 3); until then the
//! launch log, the watcher and the deferred restart run on their own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{App, Task};
use tokio::runtime::Handle;
use tokio::sync::watch;
use videorc_app_core::desktop::capture_state::MainCaptureState;
use videorc_app_core::desktop::grant_watch::{
    DEFAULT_INTERVAL, DEFAULT_MAX_CHECKS, GrantWatcher, WatchLog,
};
use videorc_app_core::desktop::permission_restart::{PermissionRestarts, SupervisorRestarter};
use videorc_app_core::desktop::permissions::{
    MediaAccessDeps, MediaAccessPermission, MediaAccessRestartResult, MediaAccessSnapshot,
    MediaAccessStatus, MediaPane, PermissionFuture, PermissionPlatform, RelaunchRefusal,
    SystemPermissionPane, pane_restart_reason, permission_shortcut_supported,
    permission_url_for_pane, relaunch_args, request_media_access_with_restart,
    request_screen_access_with_watch,
};
use videorc_app_core::desktop::system_access::copy;
use videorc_app_core::interruption::LoopbackHttp;
use videorc_app_core::supervisor::SupervisorRestart;
use videorc_app_core::{Level, Logger};

use crate::platform;

/// What Reopen Videorc starts the new process with: it waits for this
/// one's single-instance lock (`single_instance::acquire_after_relaunch`)
/// instead of handing its links to the instance that is going away.
pub const RELAUNCHED_ARG: &str = "--relaunched";

/// The one controller as a window global, for a screen that isn't handed it
/// (the scene picker's Screen Recording alert, shared by Studio and Scene).
pub struct PermissionsGlobal(pub Arc<Permissions>);

impl gpui::Global for PermissionsGlobal {}

/// How often the cached grants are read again, off the main thread: a grant
/// made in System Settings, a device that came or went, a prompt answered
/// elsewhere all show within this. The main window coming to the front and
/// a prompt's answer read at once.
pub const GRANT_REFRESH: Duration = Duration::from_secs(3);

/// The grants as last read, and whether a read is on its way. Reading a
/// grant is a synchronous round trip to the OS (`TCCAccessPreflight`, to
/// tccd), which a busy Mac holds for seconds: it never runs on the main
/// thread, and the pages read this copy (L6, 2324f3f09: the Sources page read
/// the three grants on the main thread on every meter tick and the UI hung).
pub struct GrantCache {
    snapshot: Mutex<MediaAccessSnapshot>,
    reading: AtomicBool,
    /// Every finished read that changed the grants, for whoever follows them
    /// off the pages: the Studio's standing-by microphone and Clips ring.
    changes: watch::Sender<MediaAccessSnapshot>,
}

impl GrantCache {
    pub fn new(initial: MediaAccessSnapshot) -> Self {
        Self {
            snapshot: Mutex::new(initial),
            reading: AtomicBool::new(false),
            changes: watch::channel(initial).0,
        }
    }

    /// The grants from now on: a new value each time a finished read changes
    /// them (the timer's, the main window coming to the front, a prompt's
    /// answer).
    pub fn subscribe(&self) -> watch::Receiver<MediaAccessSnapshot> {
        self.changes.subscribe()
    }

    /// The grants as last read: no OS call.
    pub fn get(&self) -> MediaAccessSnapshot {
        *self
            .snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Claims the next read; false while one is on its way (they coalesce).
    pub fn begin_read(&self) -> bool {
        !self.reading.swap(true, Ordering::AcqRel)
    }

    /// The read is in: the pages see it from now, and the followers hear of
    /// it when it changed something.
    pub fn finish_read(&self, snapshot: MediaAccessSnapshot) {
        *self
            .snapshot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = snapshot;
        self.reading.store(false, Ordering::Release);
        self.changes.send_if_modified(|current| {
            let changed = *current != snapshot;
            *current = snapshot;
            changed
        });
    }
}

/// Debug-only smoke override so `P1538`-`P1542` can exercise the real
/// `GrantWatcher`, `PermissionRestarts`, and `relaunch` flows without ever
/// showing a real macOS TCC dialog or killing the smoke process.
#[cfg(debug_assertions)]
#[derive(Default, Clone)]
pub struct SmokePermissionsOverride {
    pub screen: Option<MediaAccessStatus>,
    pub camera: Option<MediaAccessStatus>,
    pub microphone: Option<MediaAccessStatus>,
    pub prompt_result: Option<bool>,
    pub screen_request_count: u32,
    pub prompt_request_count: u32,
    pub intercept_relaunch: bool,
    pub relaunch_intercepted_count: u32,
}

#[cfg(debug_assertions)]
impl SmokePermissionsOverride {
    fn status(&self, permission: MediaAccessPermission) -> Option<MediaAccessStatus> {
        match permission {
            MediaAccessPermission::Screen => self.screen,
            MediaAccessPermission::Camera => self.camera,
            MediaAccessPermission::Microphone => self.microphone,
        }
    }
}

/// The grants, the watcher, the deferred restart and Reopen Videorc.
pub struct Permissions {
    /// The grants the pages read ([`Self::snapshot`]), refreshed off the
    /// main thread.
    grants: GrantCache,
    platform: PermissionPlatform,
    restarts: Arc<PermissionRestarts>,
    watcher: GrantWatcher,
    runtime: Handle,
    logger: Logger,
    /// Reopen Videorc was admitted: the app starts again after the shutdown.
    relaunch: AtomicBool,
    #[cfg(debug_assertions)]
    smoke: Arc<Mutex<SmokePermissionsOverride>>,
}

impl Permissions {
    /// Sets everything up on the core's runtime: the deferred restart
    /// follows main's capture state from here on.
    pub fn install(
        runtime: &Handle,
        restart: SupervisorRestart,
        mut capture: watch::Receiver<MainCaptureState>,
        logger: Logger,
    ) -> Arc<Self> {
        let log: WatchLog = {
            let logger = logger.clone();
            Arc::new(move |level, message| logger.log(level, &format!("[permissions] {message}")))
        };
        let restarts = Arc::new(PermissionRestarts::new(
            Arc::new(SupervisorRestarter {
                restart,
                transport: Arc::new(LoopbackHttp),
            }),
            log.clone(),
        ));
        #[cfg(debug_assertions)]
        let smoke = Arc::new(Mutex::new(SmokePermissionsOverride::default()));
        let watcher = {
            let restarts = restarts.clone();
            #[cfg(debug_assertions)]
            let smoke_for_watch = smoke.clone();
            GrantWatcher::new(
                Arc::new(move |permission: MediaAccessPermission| {
                    #[cfg(debug_assertions)]
                    if let Some(status) = smoke_for_watch
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .status(permission)
                    {
                        return Ok(status);
                    }
                    platform::current().media_access(permission)
                }),
                Arc::new(move |reason| {
                    let restarts = restarts.clone();
                    Box::pin(async move { restarts.request(reason).await.map(|_| ()) })
                }),
                log,
                DEFAULT_INTERVAL,
                DEFAULT_MAX_CHECKS,
            )
        };
        let permissions = Arc::new(Self {
            // One read at launch, before the first window draws.
            grants: GrantCache::new(read_grants(&logger)),
            platform: PermissionPlatform::current(),
            restarts,
            watcher,
            runtime: runtime.clone(),
            logger,
            relaunch: AtomicBool::new(false),
            #[cfg(debug_assertions)]
            smoke,
        });
        permissions.log_launch_grant();

        // The grants are read again on a slow timer, on the core's runtime
        // (never per page wake or meter tick).
        let refresher = Arc::downgrade(&permissions);
        runtime.spawn(async move {
            let mut ticks = tokio::time::interval(GRANT_REFRESH);
            ticks.tick().await;
            loop {
                ticks.tick().await;
                let Some(permissions) = refresher.upgrade() else {
                    break;
                };
                permissions.refresh();
            }
        });

        // A restart a grant asked for while capture was busy runs once
        // capture is idle.
        let follower = permissions.clone();
        runtime.spawn(async move {
            loop {
                let state = *capture.borrow_and_update();
                if let Some(reason) = follower.restarts.capture_changed(state) {
                    let runner = follower.clone();
                    tokio::spawn(async move {
                        if let Err(error) = runner.restarts.run(reason).await {
                            runner.logger.warn(format!(
                                "[permissions] Could not run the deferred permission restart: {error}"
                            ));
                        }
                    });
                }
                if capture.changed().await.is_err() {
                    break;
                }
            }
        });
        permissions
    }

    /// Grants nobody knows and a backend nobody restarts, for a screen that
    /// needs one in a test: nothing asks the OS.
    #[cfg(test)]
    pub(crate) fn for_tests(runtime: &Handle) -> Arc<Self> {
        use videorc_app_core::desktop::permission_restart::BackendRestarter;
        use videorc_app_core::desktop::permissions::BackendRestartBoundary;
        use videorc_app_core::interruption::{InterruptionAction, Lease};

        struct NoBackend;
        impl BackendRestarter for NoBackend {
            fn boundary(&self) -> Option<BackendRestartBoundary> {
                None
            }
            fn backend_connected(&self) -> bool {
                false
            }
            fn acquire(
                &self,
                _: InterruptionAction,
                _: String,
            ) -> PermissionFuture<'_, Result<Option<Arc<dyn Lease>>, String>> {
                Box::pin(async { Ok(None) })
            }
            fn restart(&self, _: String) -> PermissionFuture<'_, Result<(), String>> {
                Box::pin(async { Ok(()) })
            }
        }

        let log: WatchLog = Arc::new(|_, _| {});
        let unknown = MediaAccessStatus::Unknown;
        Arc::new(Self {
            grants: GrantCache::new(MediaAccessSnapshot {
                camera: unknown,
                microphone: unknown,
                screen: unknown,
            }),
            platform: PermissionPlatform::current(),
            restarts: Arc::new(PermissionRestarts::new(Arc::new(NoBackend), log.clone())),
            watcher: GrantWatcher::new(
                Arc::new(|_| Ok(MediaAccessStatus::Unknown)),
                Arc::new(|_| Box::pin(async { Ok(()) })),
                log,
                DEFAULT_INTERVAL,
                DEFAULT_MAX_CHECKS,
            ),
            runtime: runtime.clone(),
            logger: Logger::new(None, false),
            relaunch: AtomicBool::new(false),
            #[cfg(debug_assertions)]
            smoke: Arc::default(),
        })
    }

    /// The OS's exact grants as last read, for the permission rows and the
    /// Clips ring. Never an OS call: safe from a render or a page's wake.
    pub fn snapshot(&self) -> MediaAccessSnapshot {
        self.grants.get()
    }

    /// The grants each time a finished read changes them ([`Self::refresh`]
    /// lands later than the call that started it).
    pub fn subscribe(&self) -> watch::Receiver<MediaAccessSnapshot> {
        self.grants.subscribe()
    }

    /// Reads the grants again, off the main thread (a blocking task on the
    /// core's runtime); a read already on its way covers this one.
    pub fn refresh(self: &Arc<Self>) {
        if !self.grants.begin_read() {
            return;
        }
        let permissions = self.clone();
        self.runtime.spawn_blocking(move || {
            #[cfg_attr(not(debug_assertions), allow(unused_mut))]
            let mut snapshot = read_grants(&permissions.logger);
            #[cfg(debug_assertions)]
            {
                let ov = permissions.smoke.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(screen) = ov.screen {
                    snapshot.screen = screen;
                }
                if let Some(camera) = ov.camera {
                    snapshot.camera = camera;
                }
                if let Some(microphone) = ov.microphone {
                    snapshot.microphone = microphone;
                }
            }
            permissions.grants.finish_read(snapshot);
        });
    }

    #[cfg(debug_assertions)]
    pub fn smoke_update_override(&self, f: impl FnOnce(&mut SmokePermissionsOverride)) {
        {
            let mut ov = self.smoke.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut ov);
        }
        let mut snapshot = self.grants.get();
        {
            let ov = self.smoke.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(screen) = ov.screen {
                snapshot.screen = screen;
            }
            if let Some(camera) = ov.camera {
                snapshot.camera = camera;
            }
            if let Some(microphone) = ov.microphone {
                snapshot.microphone = microphone;
            }
        }
        self.grants.finish_read(snapshot);
    }

    #[cfg(debug_assertions)]
    pub fn smoke_override_snapshot(&self) -> SmokePermissionsOverride {
        self.smoke.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    #[cfg(debug_assertions)]
    pub fn smoke_deferred_reason(&self) -> Option<String> {
        self.restarts.pending_reason()
    }

    /// `primeScreenCapturePermission`: launch only logs the screen grant.
    fn log_launch_grant(&self) {
        if self.platform != PermissionPlatform::MacOs {
            return;
        }
        match platform::current().media_access(MediaAccessPermission::Screen) {
            Ok(MediaAccessStatus::Granted) => {}
            Ok(status) => {
                let asked = status != MediaAccessStatus::NotDetermined;
                self.logger.log(
                    if asked { Level::Warn } else { Level::Info },
                    &format!(
                        "[permissions] Screen Recording permission is {} for Videorc; capture runs in videorc-backend. {}",
                        status.as_str(),
                        if asked {
                            "Grant it in System Settings."
                        } else {
                            "Setup asks in place."
                        }
                    ),
                );
            }
            Err(error) => self.logger.warn(format!(
                "[permissions] Could not read Screen Recording permission: {error}"
            )),
        }
    }

    /// `handleSystemPermission`'s prompt: the OS's own camera or microphone
    /// prompt, or the screen asked in place (plan 203 S2). True when the
    /// grant is there now; a fresh one restarts the backend once.
    pub fn request(
        self: &Arc<Self>,
        cx: &App,
        pane: SystemPermissionPane,
    ) -> Task<Result<bool, String>> {
        let permissions = self.clone();
        let job = self.runtime.spawn(async move {
            let deps: &dyn MediaAccessDeps = &*permissions;
            match pane {
                SystemPermissionPane::Camera => {
                    request_media_access_with_restart(deps, MediaPane::Camera)
                        .await
                        .map(|result| result.granted)
                }
                SystemPermissionPane::Microphone => {
                    request_media_access_with_restart(deps, MediaPane::Microphone)
                        .await
                        .map(|result| result.granted)
                }
                SystemPermissionPane::ScreenRecording => {
                    request_screen_access_with_watch(deps, permissions.platform)
                        .await
                        .map(|result| result.granted)
                }
                SystemPermissionPane::Privacy => {
                    Err("The privacy pane has no prompt; open System Settings.".to_string())
                }
            }
        });
        let refresher = self.clone();
        cx.spawn(async move |_| {
            let answer = job.await.map_err(|error| error.to_string())?;
            // The prompt's answer shows at once.
            refresher.refresh();
            answer
        })
    }

    /// `openSystemPermissions`: the OS settings page for `pane`, the grant
    /// watched from now (opening it is navigation, never a grant).
    pub fn open_settings(&self, cx: &App, pane: SystemPermissionPane) -> Result<(), String> {
        permission_shortcut_supported(self.platform)?;
        {
            // The watcher's polling task runs on the core's runtime.
            let _runtime = self.runtime.enter();
            self.watcher.watch(pane, &pane_restart_reason(pane));
        }
        crate::app::menus::open_url_or_capture(permission_url_for_pane(pane, self.platform), cx);
        Ok(())
    }

    /// `recheckPermissionGrants`: the main window came to the front, maybe
    /// from System Settings with the grant made.
    pub fn recheck(self: &Arc<Self>) {
        self.refresh();
        let permissions = self.clone();
        self.runtime.spawn(async move {
            permissions.watcher.recheck().await;
        });
    }

    /// Reopen Videorc: refused while a session runs (or isn't known to be
    /// idle) and when the backend won't admit it; otherwise the app quits
    /// the normal way and [`Self::relaunch_if_requested`] starts it again.
    /// True when the quit is under way.
    pub fn relaunch(self: &Arc<Self>, cx: &App) -> Task<Result<bool, String>> {
        let permissions = self.clone();
        #[cfg(debug_assertions)]
        let smoke = self.smoke.clone();
        let job = self.runtime.spawn(async move {
            let flag = &permissions.relaunch;
            permissions
                .restarts
                .relaunch(|| flag.store(true, Ordering::SeqCst))
                .await
        });
        let logger = self.logger.clone();
        cx.spawn(async move |cx| {
            let result = job.await.map_err(|error| error.to_string())??;
            if result.relaunched {
                #[cfg(debug_assertions)]
                {
                    let mut ov = smoke.lock().unwrap_or_else(|p| p.into_inner());
                    if ov.intercept_relaunch {
                        ov.relaunch_intercepted_count += 1;
                        return Ok(true);
                    }
                }
                eprintln!("[videorc-app] reopening Videorc after a permission grant");
                // Refused while capturing; never the person's quit.
                cx.update(super::exit::ExitGuard::quit_unasked);
                return Ok(true);
            }
            let description = if result.reason == Some(RelaunchRefusal::BackendBusy) {
                copy::RELAUNCH_REFUSED_BUSY
            } else {
                copy::RELAUNCH_REFUSED_CAPTURE_ACTIVE
            };
            logger.warn(format!(
                "[permissions] {}: {}",
                copy::RELAUNCH_REFUSED_TITLE,
                description
            ));
            cx.update(|cx| {
                if let Some(shared) = cx.try_global::<crate::app::updater::Shared>() {
                    shared.studio.post_press_answers(vec![
                        videorc_app_core::notices::NoticeCommand::Show(
                            videorc_app_core::notices::Notice {
                                id: Some("permission-relaunch-refused".to_string()),
                                kind: videorc_app_core::notices::NoticeKind::Warning,
                                title: copy::RELAUNCH_REFUSED_TITLE.to_string(),
                                description: Some(description.to_string()),
                                action: None,
                                cancel: None,
                                lifetime: videorc_app_core::notices::NoticeLifetime::For(
                                    Duration::from_secs(6),
                                ),
                                on_close: None,
                                answers_press: true,
                            },
                        ),
                    ]);
                }
            });
            Ok(false)
        })
    }

    /// After the shutdown: when Reopen Videorc was admitted, the app starts
    /// again with this launch's arguments (the links and any old marker left
    /// out, [`RELAUNCHED_ARG`] added) and environment.
    pub fn relaunch_if_requested(&self) {
        if !self.relaunch.load(Ordering::SeqCst) {
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("[videorc-app] cannot reopen Videorc: {error}");
                return;
            }
        };
        let mut args: Vec<_> = relaunch_args(&std::env::args_os().skip(1).collect::<Vec<_>>())
            .into_iter()
            .filter(|arg| arg != RELAUNCHED_ARG)
            .collect();
        args.push(RELAUNCHED_ARG.into());
        match std::process::Command::new(&exe).args(&args).spawn() {
            Ok(child) => eprintln!(
                "[videorc-app] reopened Videorc as pid {} ({})",
                child.id(),
                exe.display()
            ),
            Err(error) => eprintln!("[videorc-app] cannot reopen Videorc: {error}"),
        }
    }
}

/// What the core's request flows need: the platform's grants and prompts,
/// the watcher, and the restart.
impl MediaAccessDeps for Permissions {
    fn get_status(&self, permission: MediaAccessPermission) -> Result<MediaAccessStatus, String> {
        #[cfg(debug_assertions)]
        if let Some(status) = self
            .smoke
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .status(permission)
        {
            return Ok(status);
        }
        platform::current().media_access(permission)
    }

    fn ask_for_access(&self, pane: MediaPane) -> PermissionFuture<'_, Result<bool, String>> {
        #[cfg(debug_assertions)]
        {
            let mut ov = self.smoke.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(granted) = ov.prompt_result {
                ov.prompt_request_count += 1;
                let next = if granted {
                    MediaAccessStatus::Granted
                } else {
                    MediaAccessStatus::Denied
                };
                match pane {
                    MediaPane::Camera => ov.camera = Some(next),
                    MediaPane::Microphone => ov.microphone = Some(next),
                }
                return Box::pin(async move { Ok(granted) });
            }
        }
        platform::current().ask_media_access(pane)
    }

    fn request_screen_access(&self) -> PermissionFuture<'_, Result<(), String>> {
        #[cfg(debug_assertions)]
        {
            let mut ov = self.smoke.lock().unwrap_or_else(|p| p.into_inner());
            if ov.screen.is_some() {
                ov.screen_request_count += 1;
                if ov.screen == Some(MediaAccessStatus::NotDetermined) {
                    ov.screen = Some(MediaAccessStatus::Denied);
                }
                return Box::pin(async { Ok(()) });
            }
        }
        let requested = platform::current().request_screen_access();
        Box::pin(async move { requested })
    }

    fn watch_grant(&self, pane: SystemPermissionPane, reason: &str) {
        self.watcher.watch(pane, reason);
    }

    fn restart_backend(
        &self,
        reason: String,
    ) -> PermissionFuture<'_, Result<MediaAccessRestartResult, String>> {
        Box::pin(self.restarts.request(reason))
    }

    fn stop_grant_watcher(&self) {
        self.watcher.stop();
    }

    fn log(&self, level: Level, message: String) {
        self.logger.log(level, &format!("[permissions] {message}"));
    }
}

/// The OS's grants now, `unknown` (logged) for one that can't be read.
/// Synchronous OS calls: only at launch and from [`Permissions::refresh`]'s
/// blocking task.
fn read_grants(logger: &Logger) -> MediaAccessSnapshot {
    let status = |permission: MediaAccessPermission| {
        platform::current()
            .media_access(permission)
            .unwrap_or_else(|error| {
                logger.warn(format!(
                    "[permissions] Could not read {} access status: {error}",
                    permission.as_str()
                ));
                MediaAccessStatus::Unknown
            })
    };
    MediaAccessSnapshot {
        camera: status(MediaAccessPermission::Camera),
        microphone: status(MediaAccessPermission::Microphone),
        screen: status(MediaAccessPermission::Screen),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grants(camera: MediaAccessStatus) -> MediaAccessSnapshot {
        MediaAccessSnapshot {
            camera,
            microphone: MediaAccessStatus::Granted,
            screen: MediaAccessStatus::Granted,
        }
    }

    #[test]
    fn the_pages_read_the_cached_grants_until_a_read_lands() {
        let cache = GrantCache::new(grants(MediaAccessStatus::NotDetermined));
        assert_eq!(cache.get().camera, MediaAccessStatus::NotDetermined);
        assert!(cache.begin_read());
        // Still the last read while the new one is on its way.
        assert_eq!(cache.get().camera, MediaAccessStatus::NotDetermined);
        cache.finish_read(grants(MediaAccessStatus::Granted));
        assert_eq!(cache.get().camera, MediaAccessStatus::Granted);
    }

    #[test]
    fn reads_coalesce_while_one_is_on_its_way() {
        let cache = GrantCache::new(grants(MediaAccessStatus::Denied));
        assert!(cache.begin_read());
        assert!(!cache.begin_read(), "a second read waits for the first");
        assert!(!cache.begin_read());
        cache.finish_read(grants(MediaAccessStatus::Granted));
        assert!(cache.begin_read(), "the next read after it lands");
    }
}

#[cfg(test)]
mod grant_cache_tests {
    use super::*;

    fn grants(microphone: MediaAccessStatus) -> MediaAccessSnapshot {
        MediaAccessSnapshot {
            camera: MediaAccessStatus::NotDetermined,
            microphone,
            screen: MediaAccessStatus::NotDetermined,
        }
    }

    /// A refresh lands after the call that started it (the main window coming
    /// to the front): its finished read reaches the followers, so a grant made
    /// in System Settings arms the standing-by microphone without another
    /// activation, and a revoked one disarms it.
    #[test]
    fn a_finished_read_that_changes_the_grants_notifies_the_followers() {
        let cache = GrantCache::new(grants(MediaAccessStatus::NotDetermined));
        let mut followers = cache.subscribe();
        assert!(!followers.has_changed().unwrap());

        assert!(cache.begin_read());
        cache.finish_read(grants(MediaAccessStatus::Granted));
        assert!(followers.has_changed().unwrap());
        assert_eq!(
            followers.borrow_and_update().microphone,
            MediaAccessStatus::Granted
        );
        assert_eq!(cache.get().microphone, MediaAccessStatus::Granted);

        // The same grants again: nothing to hear.
        assert!(cache.begin_read());
        cache.finish_read(grants(MediaAccessStatus::Granted));
        assert!(!followers.has_changed().unwrap());

        // Revoked: heard.
        assert!(cache.begin_read());
        cache.finish_read(grants(MediaAccessStatus::Denied));
        assert!(followers.has_changed().unwrap());
        assert_eq!(
            followers.borrow_and_update().microphone,
            MediaAccessStatus::Denied
        );
    }
}

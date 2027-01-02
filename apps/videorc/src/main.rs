//! The `Videorc` binary on GPUI: windows, screens, the preview element's GPUI
//! side, OS integration, the smoke UI driver. It replaces the Electron shell
//! (`apps/desktop`) on macOS, Windows and Linux at the switch (D8).
//!
//! Plan 260 S2.1 (lane L4): the app starts. One instance per data
//! directory, the app log, the backend under the supervisor (its ownership
//! token and the backend's registry lock refuse a second owner; crashes go
//! to the crash log and restart with backoff), the typed client on the
//! backend's socket, and the store bridge into a main window with the
//! sidebar and empty pages. The status bar and stderr say where the backend
//! is (`[videorc-app] backend: …`, `[videorc-app] backend.ready …`) so a
//! script reads what the window says.
//!
//! Plan 260 S2.4 (lane L7): the Studio driver runs on the client, and the
//! Studio page records, shows the clock, stops, and goes live to the saved
//! destinations through it.
//!
//! ```text
//! cargo run -p videorc-app -- --profile /tmp/videorc-profile
//! ```
//!
//! Without `--profile` (or `VIDEORC_USER_DATA_DIR` / `VIDEORC_APP_DATA_DIR`)
//! the app uses the owner's real Videorc data directory, as the shipped app
//! will.
//!
//! On Windows a release build is a GUI-subsystem binary (W199): a console
//! binary opened an empty console window and a second taskbar button beside
//! the app. A parent that hands it pipes (the smokes, `Start-Process
//! -RedirectStandardOutput`) still reads its stdout and stderr; started from
//! Explorer it has none, and writes to them are dropped. Its console children
//! start with `CREATE_NO_WINDOW` (`videorc_app_core::process`). Debug builds
//! keep the console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// `secondary-` for a static key binding: ⌘ on macOS, Ctrl elsewhere.
/// gpui-pre 0.3.14's `KeyBinding::new` parses only explicit modifiers (its
/// `secondary-` needs the host OS, `KeyBinding::load`), and panics on
/// anything else, so `KeyBinding::new("secondary-k", …)` aborted the app at
/// launch. `secondary!("k")` is `"cmd-k"` or `"ctrl-k"`, decided where it
/// was compiled, which is where it runs.
#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($keys:literal) => {
        concat!("cmd-", $keys)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($keys:literal) => {
        concat!("ctrl-", $keys)
    };
}

mod app;
mod blind_spots;
mod cameras;
mod focus_zoom;
mod platform;
mod point;

/// The version this build is released as: apps/desktop/package.json's, the
/// one a release bumps (build.rs). The backend's `Videorc-Desktop/<version>`,
/// the About page, the update check and the release notes all read it.
pub const APP_VERSION: &str = env!("VIDEORC_APP_VERSION");
mod preview;
mod ring_light;
mod screens;
// Plan 260 S2.5 (L6): the smoke command server and the UI driver, started
// once the main window is up when a smoke asks for it. Some of the driver's
// parts wait for GPUI gaps (docs/gpui/ui-driver.md) and are not called yet.
#[allow(dead_code)]
mod smoke;
#[cfg(test)]
mod test_backend;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use gpui::{App, AppContext, WindowOptions};
use videorc_app_core::StopOrigin;
use videorc_app_core::desktop::deep_link::{DeepLinks, LinkSource};
use videorc_app_core::desktop::exit_guard::AppExitKind;
use videorc_app_core::desktop::global_shortcuts::GlobalShortcutsConfig;
use videorc_app_core::desktop::single_instance::{
    self, Acquired, HANDOFF_WAIT, RELAUNCH_LOCK_WAIT,
};
use videorc_app_core::nav::{self, PageId};
use videorc_app_core::studio::STUDIO_EVENTS;
use videorc_app_core::supervisor::STOP_GRACE;
use videorc_app_core::{
    BackendClient, BackendLaunch, ClientConfig, ConnectionState, EventFilter, Isolation, Level,
    LogFileLimits, Logger, RotatingLogFile, Studio, StudioConfig, Supervisor, SupervisorConfig,
};

use app::args;
use app::bridge;
use app::exit::ExitGuard;
use app::hide::HideFromStream;
use app::permissions::Permissions;
use app::shell::{Shell, StatusLine, connection_text};
use app::{camera, capture, hotkeys, links, menus, sleep};
use screens::destinations::DestinationsPanel;
use screens::first_run::FirstRunScreen;
use screens::go_live::GoLiveDialog;
use screens::guests::GuestsPanel;
use screens::images_sounds::{ImagesPanel, SoundsPanel};
use screens::notes::frame::NotesFrame;
use screens::output::OutputPanel;
use screens::sources::SourcesPanel;
use screens::stream_manager::frame::StreamManagerFrame;
use screens::studio::{
    self as studio_screen, StudioPage,
    scenes::ScenesSection,
    session::SessionSection,
    takeover::{TakeoverLink, TakeoverSection},
    transport::{SessionControls, Transport},
};

/// Electron's app id (`electron-builder.yml`), kept on every platform: the
/// macOS bundle id, Videorc Camera's host, Linux's desktop entry and the
/// portal app id. A new id would lose the TCC grants, the portal's
/// permissions and shortcuts, and the `videorc://` handler at the crossover
/// (S5.0 keeps every grant). Coordinator decision, 2026-11-24.
const APP_ID: &str = "dev.theorcdev.videorc";

fn main() -> Result<()> {
    // Start-up timing: the main window's first frame is logged against this
    // (issue #2786 item 4, first paint within 100 ms of the window opening).
    let main_started = std::time::Instant::now();
    #[cfg(target_os = "windows")]
    let before_main_ms = platform::windows::process_age_ms();
    #[cfg(not(target_os = "windows"))]
    let before_main_ms: Option<f64> = None;
    // X11's one scale: Xft.dpi or GDK_SCALE, else 1, not the panel's
    // physical DPI (platform/linux/x11_scale.rs). First, before any thread.
    #[cfg(target_os = "linux")]
    platform::linux::x11_scale::apply();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    platform::linux::memory::return_large_blocks();
    // Windows: set Electron's AppUserModelID and strip any operator pilot
    // bearer from the process env before spawning the backend or any helper.
    #[cfg(target_os = "windows")]
    {
        // #3113: plain HWND swap chains instead of DirectComposition, so DWM
        // does not blend opaque windows. First, before any thread.
        platform::windows::prefer_hwnd_swap_chains();
        // P1522: below Windows 11, Electron's error dialog, then quit, before
        // any thread, window or backend.
        if platform::windows::enforce_windows_floor() {
            return Ok(());
        }
        platform::windows::set_app_user_model_id(APP_ID);
        // The toast identity's name and icon, before any toast (the installer
        // writes them; an older install gets them here).
        platform::windows::ensure_toast_identity(APP_ID);
        app::update_feed::capture_startup_env();
    }
    // A launch as the update helper (plan 260 S5.2) installs the update the
    // app left ready once the app is gone, and does nothing else.
    #[cfg(target_os = "macos")]
    if let Some(code) = app::update_feed::run_helper_if_asked() {
        std::process::exit(code);
    }
    // A smoke that launched this app through LaunchServices learns its exact
    // PID from this file (Electron publishes it at main's load); a malformed
    // request fails the launch closed.
    if let Err(error) = videorc_app_core::smoke::ownership::publish(
        |name| std::env::var(name).ok(),
        std::process::id(),
        // Read only when a smoke asked: an empty path fails its publish.
        &std::env::current_exe().unwrap_or_default(),
    ) {
        eprintln!("[videorc-app] {error}");
        std::process::exit(1);
    }
    // Dates read the way this computer writes them (Electron's `Intl` with
    // the system locale), before any page formats one.
    if let Some(style) = platform::system_date_style() {
        videorc_app_core::format::set_date_style(style);
    }
    let args = args::parse()?;
    // A package's resources (Electron's `process.resourcesPath`), when the
    // app runs from one: the bundled pictures, pet packs and starter sounds
    // load from there, and the run needs no checkout.
    let exe = std::env::current_exe().context("this app's executable")?;
    let resources =
        videorc_app_core::bundled::packaged_resources_dir(&exe, |name| std::env::var(name).ok());
    // A package never adopts a checkout it merely finds (it would share a
    // dev app's owned-process ledger); see `bundled::run_root`.
    let root = videorc_app_core::bundled::run_root(
        args::explicit_workspace_root(args.workspace.clone()),
        resources.as_deref(),
        &exe,
        args::discovered_workspace_root,
    )
    .ok_or_else(|| anyhow::anyhow!("could not find the workspace root; pass --workspace"))?;
    let paths = args::app_paths(&args);
    std::fs::create_dir_all(&paths.user_data_dir)
        .with_context(|| format!("could not create {}", paths.user_data_dir.display()))?;

    // One instance per data directory, before any window: a second launch
    // hands its links to the first (which brings its window up) and exits,
    // as Electron's `second-instance`. A launch Reopen Videorc started waits
    // for the old instance to let go instead.
    let acquired = if args.relaunched {
        single_instance::acquire_after_relaunch(&paths.user_data_dir, RELAUNCH_LOCK_WAIT)
    } else {
        single_instance::acquire(&paths.user_data_dir)
    };
    let mut instance = match acquired {
        Ok(Acquired::Primary(primary)) => Some(primary),
        Ok(Acquired::Secondary(second)) => {
            #[cfg(target_os = "windows")]
            let handoff = second.hand_off_before_send(
                &args.links,
                HANDOFF_WAIT,
                platform::windows::allow_handoff_focus,
            );
            #[cfg(not(target_os = "windows"))]
            let handoff = second.hand_off(&args.links, HANDOFF_WAIT);
            match handoff {
                Ok(pid) => {
                    eprintln!(
                        "[videorc-app] Videorc is already running for {} (pid {pid}); handed it {} link(s), exiting.",
                        paths.user_data_dir.display(),
                        args.links.len()
                    );
                    std::process::exit(0);
                }
                Err(error) => {
                    eprintln!(
                        "[videorc-app] another Videorc holds {} but did not answer ({error}); exiting rather than running twice.",
                        paths.user_data_dir.display()
                    );
                    std::process::exit(1);
                }
            }
        }
        Err(error) => {
            eprintln!(
                "[videorc-app] the single-instance lock is unavailable ({error}); running without it"
            );
            None
        }
    };
    let (handoff_tx, mut handoff_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<String>>();
    if let Some(primary) = instance.as_mut()
        && let Err(error) = primary.serve(move |links| {
            let _ = handoff_tx.send(links);
        })
    {
        eprintln!("[videorc-app] second launches can't hand over ({error})");
    }

    // Once, before this start writes its first line, and only as the one
    // running instance.
    if instance.is_some()
        && let Err(error) = videorc_app_core::log_tidy::tidy_once(&paths)
    {
        eprintln!("[videorc-app] the older log files were not tidied: {error:#}");
    }
    // The app log: every backend stderr line and supervisor line, rotated.
    let logger = Logger::new(
        Some(RotatingLogFile::new(
            paths.backend_log_file(),
            LogFileLimits::from_env(|name| std::env::var(name).ok()),
        )),
        !args.quiet,
    );
    // Plan 260 S4.M2: record unexpected app panics to `userData/app-crashes.json`
    // and surface the newest unnotified crash behind the bell on the next launch.
    // Installed after single-instance primary acquisition so secondary handoffs
    // never consume the primary instance's crash notice.
    videorc_app_core::app_crash_log::install_panic_hook(
        paths.app_crash_log_file(),
        APP_VERSION.to_string(),
    );
    #[cfg(debug_assertions)]
    if !smoke::shell::packaged()
        && std::env::var_os("VIDEORC_TEST_FORCE_PANIC").as_deref()
            == Some(std::ffi::OsStr::new("1"))
    {
        panic!("forced app crash via VIDEORC_TEST_FORCE_PANIC");
    }
    let previous_app_crash =
        videorc_app_core::app_crash_log::take_unnotified_app_crash(&paths.app_crash_log_file());
    if let Some(crash) = &previous_app_crash {
        logger.log(
            Level::Warn,
            &format!(
                "[videorc-app] previous app crash recorded at {}: {}",
                crash.at,
                videorc_app_core::app_crash_log::describe_app_crash_record(crash)
            ),
        );
    }
    // W118: an update the installer could not finish says so, once. Only the
    // installed app reads it, never a development run on the same computer.
    #[cfg(target_os = "windows")]
    let failed_update = app::update_feed::installed_version()
        .and_then(|current| platform::windows::take_failed_update(&current));
    #[cfg(target_os = "macos")]
    let failed_update = app::update_feed::take_failed_update(&paths.user_data_dir);
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    if let Some(failed) = &failed_update {
        logger.log(
            Level::Warn,
            &format!(
                "[updater] {} was not installed, {} kept: {:?}",
                failed.version, failed.current, failed.because
            ),
        );
    }
    eprintln!(
        "[videorc-app] pid {} · data {} ({}) · log {}",
        std::process::id(),
        paths.user_data_dir.display(),
        match paths.isolation {
            Isolation::Profile => "isolated profile",
            Isolation::RealUserData => "real user data",
        },
        paths.backend_log_file().display()
    );

    // Connect an agent's bridge (`videorc-mcp`) ships beside the backend.
    let mut bridge_dir = root.join("target").join(args::build_profile_dir());
    let mut launch = if args.cargo_run {
        BackendLaunch::cargo_run(&root, paths.user_data_dir.clone())
    } else {
        let backend = args
            .backend
            .clone()
            .or_else(|| {
                // Published sentinel pairs and packaged apps keep their
                // backend beside the app, independent of the build checkout.
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| {
                        exe.parent()
                            .map(|dir| dir.join(videorc_app_core::process::backend_binary_name()))
                    })
                    .filter(|path| path.is_file())
            })
            .unwrap_or_else(|| {
                root.join("target")
                    .join(args::build_profile_dir())
                    .join(videorc_app_core::process::backend_binary_name())
            });
        if !backend.is_file() {
            bail!(
                "backend binary {} is missing; build it with `cargo build -p videorc-backend`, pass --backend, or use --cargo-run",
                backend.display()
            );
        }
        if let Some(dir) = backend.parent() {
            bridge_dir = dir.to_path_buf();
        }
        BackendLaunch::binary(backend, &root, paths.user_data_dir.clone())
    };
    launch.isolation = paths.isolation;
    launch.app_version = Some(app::update_feed::running_version());
    // Electron's `extraResources` (preset pictures and live posters, pet
    // packs, starter sounds): this checkout's in a dev build, the package's
    // resources once there is one. The backend gets the managed roots
    // Electron's main sets, so bundled and imported pictures resolve.
    let bundled = videorc_app_core::bundled::init(
        videorc_app_core::bundled::BundledAssets::locate(&root, resources.as_deref()),
    );
    launch
        .extra_env
        .extend(bundled.backend_env(&paths.user_data_dir));
    // A package's own FFmpeg (S5.1a), as Electron's main hands it over: the
    // binary named, and its folder first on PATH. A dev build on Windows
    // takes the checkout's pinned vendor FFmpeg the same way, as Electron's
    // dev main does; macOS and Linux dev keep the one on PATH.
    let bundled_ffmpeg = match resources.as_deref() {
        Some(resources) => videorc_app_core::bundled::bundled_ffmpeg(resources),
        None => videorc_app_core::bundled::workspace_ffmpeg(&root),
    };
    if let Some(ffmpeg) = &bundled_ffmpeg {
        launch.extra_env.push((
            videorc_app_core::bundled::BUNDLED_FFMPEG_PATH_ENV.to_string(),
            ffmpeg.to_string_lossy().into_owned(),
        ));
    }
    // Plan 255: the package's libsrt for the SRT Camera, as Electron's main
    // hands it over; a release backend tries no other path.
    if let Some(libsrt) = resources
        .as_deref()
        .and_then(videorc_app_core::bundled::bundled_libsrt)
    {
        launch.extra_env.push((
            videorc_app_core::bundled::BUNDLED_LIBSRT_PATH_ENV.to_string(),
            libsrt.to_string_lossy().into_owned(),
        ));
    }
    // Plan 278 F3a: the package's ONNX Runtime, by its exact path (the
    // backend never loads one by name); a debug backend finds the checkout's.
    if let Some(library) = resources
        .as_deref()
        .and_then(videorc_app_core::bundled::bundled_onnxruntime)
    {
        launch.extra_env.push((
            videorc_app_core::bundled::BUNDLED_ONNXRUNTIME_PATH_ENV.to_string(),
            library.to_string_lossy().into_owned(),
        ));
    }
    launch.path_prepend = bundled_ffmpeg
        .as_deref()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf)
        .into_iter()
        .chain([videorc_app_core::paths::cargo_bin_dir()])
        .collect();
    let stderr_logger = logger.clone();
    launch.stderr_sink = Some(std::sync::Arc::new(move |line: &str| {
        stderr_logger.log(Level::infer(line), line);
    }));

    // The smoke command server's switch (Electron's
    // `smokeCommandServerEnabled`), read once here: a smoke run keeps the
    // Studio from picking devices for it.
    let smoke_packaged = smoke::shell::packaged();
    let smoke_switch = videorc_app_core::smoke::SmokeSwitch::resolve(
        |name| std::env::var(name).ok(),
        smoke_packaged,
    );
    let smoke_run = smoke_switch.is_some();
    // Any smoke launcher run (VIDEORC_SMOKE_RUN=1, debug builds) withholds
    // the first camera and microphone too, server or not (#2999 review).
    let device_defaults = videorc_app_core::smoke::fixture_devices::smoke_device_defaults(
        smoke_run,
        std::env::var(videorc_app_core::smoke::fixture_devices::SMOKE_RUN_ENV)
            .ok()
            .as_deref(),
        cfg!(debug_assertions),
        cfg!(target_os = "windows"),
    );
    // Electron's main sets VIDEORC_ENABLE_SMOKE_RPC=1 for its backend when
    // the smoke server is on in a dev app (the smokes' backend RPCs, the
    // recording matrix's FFmpeg tone); the launch's default is 0.
    if smoke_switch.is_some_and(|switch| switch.backend_smoke_rpc()) {
        launch.extra_env.push((
            videorc_app_core::smoke::vars::BACKEND_SMOKE_RPC.to_string(),
            "1".to_string(),
        ));
    }

    // The core's own runtime: two workers, beside GPUI's executor. The core
    // keeps running with every window closed.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("videorc-core")
        .build()
        .context("tokio runtime")?;
    let _enter = runtime.enter();
    let supervisor = Supervisor::start(SupervisorConfig {
        launch,
        paths: paths.clone(),
        workspace_root: root.clone(),
        logger: logger.clone(),
        stop_grace: STOP_GRACE,
    });

    // The typed client on the backend's socket. Its event filter grows as
    // the screens land: `backend.ready` always arrives; S2.4 reads the
    // Studio's events; the sleep guard, the permission restarts and the quit
    // while on air read `recording.status` (one of them); the quit also reads
    // the talk show room's `cloud.state`; Videorc Camera's extension follows
    // `virtualCamera.changed`.
    let (client, events) = BackendClient::start(
        supervisor.state(),
        ClientConfig {
            filter: EventFilter::include(backend_events()),
            logger: logger.clone(),
            ..ClientConfig::default()
        },
    );
    let client = Arc::new(client);
    // The capture state's own receiver, taken before the runtime runs
    // anything, so the Studio keeps the first one (it must see
    // `backend.ready`).
    let capture_events = client.subscribe();
    let library_events = client.subscribe();
    let library_files = screens::library::files::Files::new(supervisor.state());
    let library = Arc::new(screens::library::Core::new(
        client.clone(),
        library_files.clone(),
    ));
    // Subscribe first, then recover Ready if the client connected before
    // the Library was installed. Reconnects are driven by this same receiver.
    if let ConnectionState::Connected { ready, .. } = &*client.state().borrow() {
        library.on_event(videorc_app_core::BackendEvent::Ready(ready.clone()));
    }
    runtime.spawn(library.clone().drive(library_events));

    // S2.4: the Studio driver on the client (the session, the settings, the
    // sources), fed by the client's events on the core's runtime. The views
    // read its snapshot through the store bridge and call it there.
    let studio = Arc::new(Studio::new(
        client.clone(),
        StudioConfig {
            logger: logger.clone(),
            settings_journal: Some(paths.ui_settings_journal_file()),
            // An Electron release before 0.38 left its scenes and settings
            // here; until its migration ran, settings writes stay in memory.
            electron_local_storage: Some(
                videorc_app_core::studio::settings::electron_local_storage_dir(
                    &paths.user_data_dir,
                ),
            ),
            app_version: Some(app::update_feed::running_version()),
            // The app picks a first device for a slot nobody chose, as
            // Electron does; a smoke run keeps it off.
            withhold_device_defaults: device_defaults.withhold,
            // A Windows display needs no OS grant, unlike macOS Screen
            // Recording or a Linux portal share. A smoke run still takes the
            // first display: the D3D11 session draws the committed scene,
            // and a screenless one records black (#2786).
            allow_default_screen: device_defaults.allow_default_screen,
            ..StudioConfig::default()
        },
    ));
    // #1874: authorize a user-chosen recordings folder on the ready backend;
    // Clips media grants are set once Permissions is installed below.
    studio.set_output_authorizer(videorc_app_core::resources::output_directory_authorizer(
        supervisor.state(),
    ));
    runtime.spawn(studio.clone().drive(events));

    // What the window says, on stderr too, for scripts and the build pass.
    let mut backend_lines = supervisor.state();
    runtime.spawn(async move {
        loop {
            let line = backend_lines.borrow_and_update().status_text();
            eprintln!("[videorc-app] backend: {line}");
            if backend_lines.changed().await.is_err() {
                break;
            }
        }
    });
    // B8: Windows ended the backend for a sign-out. If the person cancels,
    // the session it ended is reported as Windows' doing, not a surprise.
    runtime.spawn(studio.clone().follow_session_end(supervisor.state()));
    let mut connection_lines = client.state();
    runtime.spawn(async move {
        loop {
            let ready = match &*connection_lines.borrow_and_update() {
                ConnectionState::Connected { generation, ready } => Some((*generation, ready.pid)),
                _ => None,
            };
            if let Some((generation, pid)) = ready {
                eprintln!("[videorc-app] backend.ready (generation {generation}, pid {pid})");
            }
            if connection_lines.changed().await.is_err() {
                break;
            }
        }
    });

    // S2.6a: the display stays awake while a session runs, a permission
    // grant restarts the backend once capture is idle, and links reach the
    // core from the command line, the Apple Event and a second launch.
    let capture_state = capture::follow(runtime.handle(), capture_events);
    let sleep_guard = sleep::follow(runtime.handle(), capture_state.clone(), logger.clone());
    // Plan 263 R5: the ring light's auto-on follows the session too.
    let ring_light_capture = capture_state.clone();
    // Plan 283: Blind spots shows while it runs.
    let blind_spots_session = capture_state.clone();
    let permissions = Permissions::install(
        runtime.handle(),
        supervisor.restarter(),
        capture_state,
        logger.clone(),
    );
    studio.set_clips_media_access(Some(permissions.snapshot()));
    // Every finished grant read reaches the Studio: the standing-by
    // microphone and the Clips ring read the grant it holds, and a refresh
    // (the timer's, or the main window coming to the front) lands after the
    // call that started it.
    {
        let studio = studio.clone();
        let mut grants = permissions.subscribe();
        runtime.spawn(async move {
            while grants.changed().await.is_ok() {
                let snapshot = *grants.borrow_and_update();
                studio.set_clips_media_access(Some(snapshot));
            }
        });
    }
    // Electron's `replayAutoPreviewStarts`: the Clips ring waits for the
    // screen and camera previews' first frames only when the app starts
    // those previews itself. This app starts them at launch only once a
    // saved scene, the device list and the workspace are ready
    // (`Studio::follow_launch_captures`), so a ring that waited could wait
    // for good ("Waiting for the screen preview to start."), as in Electron
    // with VIDEORC_DISABLE_AUTO_PREVIEW=1.
    studio.set_clips_auto_preview(false);
    // Keep the Clips ring's start gates in step with `StartGates::of_snapshot`
    // (entitlements + destination readiness) whenever Studio snapshots change.
    {
        let initial_gates =
            videorc_app_core::studio::inspector::StartGates::of_snapshot(&studio.snapshot());
        studio.set_clips_start_gates(initial_gates.clone());
        let clips_studio = studio.clone();
        let mut snapshots = studio.watch();
        runtime.handle().spawn(async move {
            let mut last = initial_gates;
            while snapshots.changed().await.is_ok() {
                let next = videorc_app_core::studio::inspector::StartGates::of_snapshot(
                    &snapshots.borrow_and_update(),
                );
                if next != last {
                    last = next.clone();
                    clips_studio.set_clips_start_gates(next);
                }
            }
        });
    }
    // The bundled and imported pictures, registered with the backend at
    // every READY (plan 264 C1: imports too, for the camera background).
    app::bundled_backgrounds::install(
        runtime.handle(),
        supervisor.state(),
        logger.clone(),
        &paths.user_data_dir,
        {
            let snapshots = studio.watch();
            move || {
                let snapshot = snapshots.borrow();
                let background = snapshot.scenes.working_background.as_ref()?;
                Some(background.get("assetId")?.as_str()?.to_string())
            }
        },
    );
    // Videorc Camera's extension: activated when the backend's switch is on.
    let camera_controller = camera::Camera::install(
        runtime.handle(),
        supervisor.state(),
        client.subscribe(),
        logger.clone(),
    );
    let smoke_camera = camera_controller.clone();
    let deep_links: links::Links = Arc::new(DeepLinks::new(client.clone(), logger.clone()));
    // An AppImage installs no desktop entry: this launch writes the user's
    // (`videorc.desktop`, `x-scheme-handler/videorc`) so a browser's
    // `videorc://` links reach the app. Only a packaged AppImage run does.
    #[cfg(target_os = "linux")]
    platform::linux::desktop::register_in_background(logger.clone());
    // S1.6f (L4): the Videorc account. `videorc://account/callback` goes to
    // the sign-in this app started; any other is refused by name.
    let accounts = app::accounts::start(
        runtime.handle(),
        client.clone(),
        supervisor.state(),
        studio.clone(),
    );
    deep_links.set_account_sink(accounts.clone());
    // Plan 285: a person's own AI keys go to every engine that comes up. While
    // they are switched off the system's key store is never opened.
    app::ai_keys::start(runtime.handle(), supervisor.state());
    // The updater (plan 260 S5.2, WC-4.2): the GPUI app's own feed on macOS
    // and Windows, the changelog notice on Linux; a dev run doesn't update itself.
    let updater = app::updater::start(
        runtime.handle(),
        &paths.user_data_dir,
        supervisor.restarter(),
        supervisor.state(),
        smoke::shell::packaged(),
        &logger,
    );
    // Where Connect an agent's bridge lives; after an update a copy the
    // streamer already has is refreshed (`refreshAgentBridgeCopy`).
    let agent_bridge = videorc_app_core::desktop::agent_bridge::BridgeLocation {
        packaged: smoke::shell::packaged(),
        platform: videorc_app_core::desktop::agent_bridge::BridgePlatform::current(),
        bundled_dir: videorc_app_core::desktop::agent_bridge::bundled_dir(
            &bridge_dir,
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(std::path::Path::parent),
            videorc_app_core::desktop::agent_bridge::BridgePlatform::current(),
        ),
        home_dir: videorc_app_core::paths::home_dir(),
        local_app_data: std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from),
        app_executable: std::env::current_exe().ok(),
    };
    let refresh_bridge = agent_bridge.clone();
    // Tokio keeps the blocking refresh running after its handle is dropped.
    drop(runtime.spawn_blocking(move || {
        videorc_app_core::desktop::agent_bridge::refresh_copy(&refresh_bridge)
    }));
    // P1519, P1520: subscribe to link effects before receiving CLI links so
    // a cold-launch link never drops its effect with zero subscribers.
    let mut link_effects = deep_links.effects();
    links::receive(&deep_links, &args.links, LinkSource::CommandLine);

    let backend_state = supervisor.state();
    // The backend's Screens, Banners and support-bundles folders (not the
    // app's data folder on Linux).
    let managed_folders = app::managed_folders::ManagedFolders::new(
        backend_state.clone(),
        paths.user_data_dir.clone(),
    );
    let connection_state = client.state();
    // P1517: resume any waiting OAuth/deep-link completions once the backend connects.
    {
        let mut resume_conn = client.state();
        let resume_links = deep_links.clone();
        runtime.spawn(async move {
            loop {
                if resume_conn.changed().await.is_err() {
                    break;
                }
                if matches!(
                    *resume_conn.borrow_and_update(),
                    videorc_app_core::ConnectionState::Connected { .. }
                ) {
                    resume_links.resume_waiting();
                }
            }
        });
    }
    // The preview (plan 260 S2.3a, L1): started in the main window, stopped
    // before the backend at quit.
    let preview_runtime = runtime.handle().clone();
    let preview_logger = logger.clone();
    let preview_slot: Rc<RefCell<Option<gpui::Entity<preview::Preview>>>> =
        Rc::new(RefCell::new(None));
    let quit_preview = preview_slot.clone();
    let smoke_preview = preview_slot.clone();
    let remote_preview = preview_slot.clone();
    let studio_state = studio.watch();
    // B8: Windows' session end reaches the supervisor's hold.
    #[cfg(target_os = "windows")]
    let session_end = supervisor.session_end();
    // Taken by the quit: the shutdown handshake runs once.
    let supervisor = Rc::new(RefCell::new(Some(supervisor)));
    let quit_supervisor = supervisor.clone();
    // What the quit sent and Linux still waits for, after its windows closed.
    let sent_at_quit = Rc::new(RefCell::new(app::undo::Sent::default()));
    let quit_sent = sent_at_quit.clone();
    let runtime_handle = runtime.handle().clone();
    let core_handle = runtime.handle().clone();
    let quit_after = args.quit_after;
    // The main window's frame, saved in the data directory.
    let stream_manager_frame = StreamManagerFrame::new(&paths.user_data_dir, logger.clone());
    let notes_frame = NotesFrame::new(&paths.user_data_dir, logger.clone());
    let preview_frame = preview::frame::PreviewFrame::new(&paths.user_data_dir, logger.clone());
    let captions_frame =
        screens::captions::reader::CaptionsFrame::new(&paths.user_data_dir, logger.clone());
    let quit_guard = sleep_guard.clone();
    let quit_permissions = permissions.clone();
    let focus_permissions = permissions.clone();
    let settings_permissions = permissions.clone();
    // The single-instance lock goes before a relaunch starts the new app.
    let instance = Rc::new(RefCell::new(instance));
    let quit_instance = instance.clone();
    let hotkey_logger = logger.clone();
    let follow_logger = logger.clone();
    let health_logger = logger.clone();
    let first_run_logger = logger.clone();
    let startup_logger = logger.clone();
    let handoff_links = deep_links.clone();
    // The quit while on air: the guard follows the backend's events.
    let exit_events = client.subscribe();
    let exit_runtime = runtime.handle().clone();

    // Before the app finishes launching: the View menu's only full screen
    // item is the app's own (release check e24c).
    #[cfg(target_os = "macos")]
    platform::macos::hide_automatic_full_screen_item();
    let application = gpui_platform::application();
    // Registered before `run`, so a link that starts the app is not lost.
    let apple_links = deep_links.clone();
    let smoke_links = deep_links.clone();
    application.on_open_urls(move |urls| {
        links::receive(&apple_links, &urls, LinkSource::AppleEvent);
    });
    let permissions_after_run = permissions.clone();
    // The Dock's click with no window showing brings the main window back
    // (macOS keeps the app running when it closes, `app::exit`).
    application.on_reopen(ExitGuard::show_main_window);
    application.run(move |cx: &mut App| {
        // GPUI needs the identity as well as the process AUMID to create its
        // WinRT toast notifier and deliver clicks to the notices hub.
        #[cfg(target_os = "windows")]
        cx.set_app_identity(APP_ID, "Videorc");
        cx.set_global(app::links::LinksGlobal(smoke_links.clone()));
        cx.set_global(app::camera::CameraGlobal(smoke_camera.clone()));
        // The scene picker's Screen Recording alert reads it (P488).
        cx.set_global(app::permissions::PermissionsGlobal(settings_permissions.clone()));
        videorc_kit::init(cx);
        // Increase Contrast from the OS, before the first window draws (#2990).
        app::contrast::install(cx);
        // Tab and Shift-Tab move the focus in every window (#2649).
        app::tab_focus::init(cx);
        // Tab accepts the selected Stream Manager chat completion when open (#2725).
        screens::stream_manager::chat::init_composer_keys(cx);
        // P1510: the platform's spelling for every text field's right-click menu.
        #[cfg(target_os = "macos")]
        videorc_kit::input::text_menu::set_spelling(Rc::new(platform::macos::spelling::MacSpelling), cx);
        // P1510 on Windows (#3076): the Windows Spell Checking API.
        #[cfg(target_os = "windows")]
        videorc_kit::input::text_menu::set_spelling(
            Rc::new(platform::windows::spelling::WindowsSpelling::new()),
            cx,
        );
        // Classic scroll bars take a gutter, as the native ones do in
        // Electron; overlay ones (the default) don't.
        #[cfg(target_os = "macos")]
        videorc_kit::set_scrollbar_style(platform::macos::system_scrollbar_style(), cx);
        // The menu bar from the core's template, and the keys it names.
        ExitGuard::install(cx, &exit_runtime, exit_events);
        // The question is the Studio's stop request (Quit or Close Window as
        // its origin), which the shell's End livestream dialog shows; its yes
        // lets the exit through (`screens::dialogs::end_livestream`).
        let answer_studio = studio.clone();
        let answer_runtime = exit_runtime.clone();
        ExitGuard::set_answerer(
            Rc::new(move |kind, _| {
                let origin = match kind {
                    AppExitKind::Quit => StopOrigin::Quit,
                    AppExitKind::Close => StopOrigin::CloseWindow,
                };
                let studio = answer_studio.clone();
                answer_runtime.spawn(async move {
                    let outcome = studio.request_stop(origin).await;
                    eprintln!("[videorc-app] {origin:?} while on air: {outcome:?}");
                });
            }),
            cx,
        );
        // Windows: Cancel on its sign-out screen takes back the quit question
        // the sign-out raised, only while it is still that question (gap M8).
        #[cfg(target_os = "windows")]
        {
            ExitGuard::set_session_end(session_end.clone(), cx);
            let withdraw_studio = studio.clone();
            ExitGuard::set_withdrawer(
                Rc::new(move |kind, _| {
                    let origin = match kind {
                        AppExitKind::Quit => StopOrigin::Quit,
                        AppExitKind::Close => StopOrigin::CloseWindow,
                    };
                    if withdraw_studio.cancel_stop_from(origin) {
                        eprintln!("[videorc-app] the sign-out was cancelled: question withdrawn");
                    }
                }),
                cx,
            );
        }
        menus::install(cx);
        app::updater::install(cx, updater.clone(), studio.clone());
        cx.set_global(screens::settings::connect_agent::AgentBridge(
            agent_bridge.clone(),
        ));
        app::accounts::install(
            cx,
            app::accounts::Shared {
                accounts: accounts.clone(),
                studio: studio.clone(),
                runtime: core_handle.clone(),
                web: app::accounts::web_links(cfg!(debug_assertions)),
                development: cfg!(debug_assertions),
            },
        );
        studio_screen::bind_keys(cx);
        screens::sources::bind_keys(cx);
        screens::scene::bind_keys(cx);
        screens::notifications::install_keys(cx);
        let notices = cx.new(|cx| {
            screens::notifications::Hub::new(
                studio.clone(),
                core_handle.clone(),
                backend_state.clone(),
                previous_app_crash.clone(),
                cx,
            )
        });
        notices.update(cx, |hub, cx| hub.attach_library(library.notices(), cx));
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if let Some(failed) = &failed_update {
            notices.update(cx, |hub, cx| hub.update_not_installed(failed, cx));
        }
        cx.set_global(screens::notifications::Shared(notices.clone()));

        // Hide from stream: content protection and the capture filter's
        // list, which the Studio sends with each screen capture start and
        // to a running capture when it changes (Electron's renderer re-send).
        let app::hide::ProtectedList {
            ids: mut capture_filter_ids,
            armed: capture_armed,
        } = HideFromStream::install(cx);
        // First the word, which the backend answers at once: a hidden window
        // waits for it before it shows (`hide::when_armed`). On its own loop,
        // so a filter that is slow to change never holds it up. Only a Mac's
        // capture leaves windows out by number.
        if cfg!(target_os = "macos") {
            let studio = studio.clone();
            let mut ids = capture_filter_ids.clone();
            core_handle.spawn(async move {
                loop {
                    let list = ids.borrow_and_update().clone();
                    if studio.declare_protected_windows(list.clone()).await {
                        capture_armed.send_replace(list);
                        if ids.changed().await.is_err() {
                            break;
                        }
                    } else {
                        // Not reachable now: again soon, with what is wanted then.
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                }
            });
        }
        {
            let studio = studio.clone();
            core_handle.spawn(async move {
                loop {
                    let ids = capture_filter_ids.borrow_and_update().clone();
                    studio.set_protected_overlay_window_ids(ids).await;
                    if capture_filter_ids.changed().await.is_err() {
                        break;
                    }
                }
            });
        }

        // Ring light (plan 263): off until the streamer turns it on, and only
        // while the main window is open (`ExitGuard::close_main`, quit).
        let ring_light = ring_light::install(paths.user_data_dir.clone(), cx);
        ring_light::follow_studio(&ring_light, studio.clone(), &core_handle, cx);
        ring_light::follow_shortcut_and_session(&ring_light, ring_light_capture.clone(), cx);
        // Focus zoom (plan 269): the backend holds it; the control follows.
        focus_zoom::install(studio.clone(), &core_handle, cx);
        // Point (plan 274): the backend holds it; the control follows.
        point::install(studio.clone(), &core_handle, cx);
        // Several cameras (plan 279): the strip and Sources' ready list.
        cameras::install(studio.clone(), &core_handle, cx);
        // Blind spots (plan 283): what the camera covers, outlined on the
        // real screen while recording or live.
        blind_spots::install(
            paths.user_data_dir.clone(),
            studio.clone(),
            blind_spots_session.clone(),
            &core_handle,
            cx,
        );

        // Only Studio-owned actions register; Settings keeps the bindings current.
        let global_keys = hotkeys::Hotkeys::install(
            cx,
            Rc::new(hotkeys::StudioActions {
                studio: studio.clone(),
                runtime: core_handle.clone(),
            }),
            hotkey_logger,
        );
        global_keys.apply(&GlobalShortcutsConfig::default(), hotkeys::node_platform());
        // P1536: the registration's problems go behind the bell.
        if let Some(registration) = global_keys.take_notices() {
            notices.update(cx, |hub, cx| hub.attach_shortcuts(registration, cx));
        }
        cx.set_global(hotkeys::HotkeysGlobal(global_keys.clone()));
        let quit_keys = global_keys.clone();

        // The backend stops with the shutdown handshake before the app goes.
        // GPUI gives quit observers a short deadline, so the wait happens
        // here, on the main thread, as Electron's `before-quit` holds the
        // quit until the backend confirms.
        cx.on_app_quit(move |cx| {
            // A removal still waiting for its Undo goes out while the
            // backend can take it; the answer is waited for without windows.
            let sent = app::undo::send_waiting(cx);
            // The ring light's panel goes at once, before anything slower.
            ring_light::quit(cx);
            blind_spots::quit(cx);
            // The backend may take some seconds (a take to finalize, a stream
            // report to send), and this thread waits for it: no window stays
            // on screen frozen meanwhile. On Linux GPUI closes the windows
            // when these observers return, so the wait comes after the run
            // loop, below (a Wayland client can't hide a window itself).
            app::exit::hide_windows_for_quit(cx);
            // The preview releases its lease and destroys its surface while
            // the backend still answers.
            app::remote_keys::stop_taken_preview(&quit_preview, |preview| {
                preview.update(cx, |preview, cx| preview.stop(cx));
            });
            quit_keys.release_all();
            // The menu bar item goes with the process, never through
            // `removeStatusItem:`, which would forget its ⌘-drag position
            // (plan 265).
            sleep::release(&quit_guard);
            if cfg!(target_os = "linux") {
                *quit_sent.borrow_mut() = sent;
            } else {
                sent.wait(&runtime_handle);
                let backend_stopped = stop_backend(&quit_supervisor, &runtime_handle);
                quit_instance.borrow_mut().take();
                quit_permissions.relaunch_if_requested();
                // A ready update installs once the app is gone, and never
                // over a backend that didn't confirm its stop.
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                app::update_feed::apply_at_quit(backend_stopped);
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let _ = backend_stopped;
            }
            async {}
        })
        .detach();

        let status = bridge::mirror(cx, backend_state.clone(), StatusLine::of);
        let connection = bridge::mirror(cx, connection_state.clone(), connection_text);
        let controls = bridge::mirror(cx, studio_state.clone(), SessionControls::of);
        let talk_show =
            bridge::mirror(cx, studio.cloud(), screens::studio::transport::talk_show_of);
        let takeover_link = bridge::mirror(cx, studio_state.clone(), TakeoverLink::of);
        let transport = cx.new(|cx| {
            Transport::new(
                studio.clone(),
                core_handle.clone(),
                controls.clone(),
                talk_show.clone(),
                cx,
            )
        });
        let sources = cx.new(|cx| {
            SourcesPanel::new(
                studio.clone(),
                permissions.clone(),
                core_handle.clone(),
                paths.user_data_dir.clone(),
                cx,
            )
        });
        // Captions ⌘4 and the reader share one caption feed (plan 260, L2);
        // Output's quality lock reads its entitlements, so it comes first.
        screens::captions::install(studio.clone(), core_handle.clone(), cx);
        let output = cx.new(|cx| {
            OutputPanel::new(
                studio.clone(),
                core_handle.clone(),
                global_keys.clone(),
                cx,
            )
        });
        let destinations = cx.new(|cx| {
            DestinationsPanel::new(
                studio.clone(),
                core_handle.clone(),
                backend_state.clone(),
                paths.user_data_dir.clone(),
                cx,
            )
        });
        let guests = cx.new(|cx| GuestsPanel::new(studio.clone(), core_handle.clone(), cx));
        // One poster cache for the Library and Clean cut (plan 260 L3),
        // before Sidekick, which observes it.
        app::posters::install(library.clone(), core_handle.clone(), cx);
        let sidekick = cx.new(|cx| {
            screens::sidekick::SidekickScreen::new(
                studio.clone(),
                core_handle.clone(),
                paths.user_data_dir.clone(),
                library_files.backend.clone(),
                cx,
            )
        });
        let avatar = cx.new(|cx| {
            screens::avatar::AvatarScreen::new(
                studio.clone(),
                core_handle.clone(),
                backend_state.clone(),
                paths.user_data_dir.clone(),
                cx,
            )
        });
        let images = cx.new(|cx| {
            ImagesPanel::new(
                studio.clone(),
                core_handle.clone(),
                backend_state.clone(),
                paths.user_data_dir.clone(),
                cx,
            )
        });
        let go_live = cx.new(|cx| GoLiveDialog::new(studio.clone(), core_handle.clone(), cx));
        let first_run = cx.new(|cx| {
            FirstRunScreen::new(
                studio.clone(),
                permissions.clone(),
                core_handle.clone(),
                first_run_logger.clone(),
                cx,
            )
        });
        let settings = cx.new(|cx| {
            screens::settings::SettingsScreen::new(
                studio.clone(),
                backend_state.clone(),
                global_keys.clone(),
                core_handle.clone(),
                settings_permissions.clone(),
                paths.user_data_dir.clone(),
                cx,
            )
        });
        let health = cx.new(|cx| {
            screens::health::HealthScreen::new(
                studio.clone(),
                core_handle.clone(),
                health_logger.clone(),
                paths.clone(),
                managed_folders.clone(),
                settings_permissions.clone(),
                camera_controller.clone(),
                cx,
            )
        });
        // Electron's main window (P043, P1553): 1180×780 every launch (its
        // frame is never saved), at least 960×660, clamped to the display's
        // work area (minus the taskbar) at every scale.
        let (window_bounds, window_min_size) =
            app::frames::initial_bounds_and_min_size((1180.0, 780.0), (960.0, 660.0), cx);
        let window_opening = std::time::Instant::now();
        // The main window's dialogs, for the menu bar item's refused start.
        let status_item_dialogs = app::status_item::DialogsSlot::default();
        let status_item_files = library_files.clone();
        let opened = cx.open_window(
            WindowOptions {
                app_id: Some(APP_ID.into()),
                window_min_size: Some(window_min_size),
                ..videorc_kit::window::options(nav::window_title(PageId::Studio), window_bounds)
            },
            |window, cx| {
                let startup_logger = startup_logger.clone();
                window.on_next_frame(move |_, _| {
                    startup_logger.info(app::startup::first_frame_line(
                        main_started.elapsed(),
                        window_opening.elapsed(),
                        before_main_ms,
                    ));
                });
                platform::install_title_bar_appearance_sync(window, cx);
                let preview = preview::Preview::new(
                    preview::PreviewSetup {
                        runtime: preview_runtime.clone(),
                        backend: backend_state.clone(),
                        logger: preview_logger.clone(),
                        studio: studio.clone(),
                    },
                    window,
                    cx,
                );
                preview.update(cx, |preview, _| {
                    preview.remember_window(preview_frame.clone())
                });
                // Linux: the docked child sits above the window's drawing,
                // so it hides under first run's full-window overlay and the
                // Go Live confirmation: neither holds focus as it opens,
                // which is how the Preview sees every other dialog.
                #[cfg(target_os = "linux")]
                {
                    let first_run = first_run.clone();
                    let go_live = go_live.clone();
                    preview.update(cx, |preview, cx| {
                        preview.set_cover_probe(move |cx| {
                            first_run.read(cx).is_open() || go_live.read(cx).is_showing()
                        });
                        preview.sync_cover_probe(cx);
                    });
                }
                // A started element commits the scene and the launch task
                // starts its captures, on every platform (W175). On Windows,
                // if the element failed, the follower does both. Captures
                // wait for the workspace.
                {
                    let (first_run_tx, first_run_rx) =
                        tokio::sync::watch::channel(first_run.read(cx).shell_surface());
                    cx.observe(&first_run, move |first_run, cx| {
                        first_run_tx.send_if_modified(|surface| {
                            let next = first_run.read(cx).shell_surface();
                            let changed = *surface != next;
                            *surface = next;
                            changed
                        });
                    })
                    .detach();
                    match preview::scene_committer(preview::PreviewLife::at_start(
                        preview.read(cx).element_started(),
                    )) {
                        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                        Some(preview::SceneCommitter::Follower) => {
                            preview::follow_scene_without_preview(
                                &studio,
                                &preview_runtime,
                                preview_logger.clone(),
                                first_run_rx,
                            );
                        }
                        Some(preview::SceneCommitter::Element) => {
                            preview::start_scene_captures_at_launch(
                                &studio,
                                &preview_runtime,
                                first_run_rx,
                            );
                        }
                        _ => {}
                    }
                }
                *preview_slot.borrow_mut() = Some(preview.clone());
                let session = cx.new(|cx| {
                    SessionSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        studio.telemetry(),
                        cx,
                    )
                });
                let audio = cx.new(|cx| {
                    screens::studio::audio::AudioSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        studio.mic_levels(),
                        studio.cloud(),
                        cx,
                    )
                });
                let chat = cx.new(|cx| {
                    screens::studio::chat::ChatSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        studio.live_chat(),
                        cx,
                    )
                });
                let quick_settings = cx.new(|cx| {
                    screens::studio::quick_settings::QuickSettingsSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        studio.telemetry(),
                        studio.live_chat(),
                        cx,
                    )
                });
                let takeover = cx.new(|cx| {
                    TakeoverSection::new(
                        studio.clone(),
                        studio.backend().clone(),
                        core_handle.clone(),
                        takeover_link.clone(),
                        cx,
                    )
                });
                let scenes = cx.new(|cx| {
                    ScenesSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        talk_show.clone(),
                        global_keys.clone(),
                        permissions.clone(),
                        window,
                        cx,
                    )
                });
                let soundboard = cx.new(|cx| {
                    screens::studio::soundboard::SoundboardSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        talk_show.clone(),
                        cx,
                    )
                });
                let cloud_resume = cx.new(|cx| {
                    screens::studio::alerts::CloudResumeSlot::new(
                        studio.clone(),
                        core_handle.clone(),
                        cx,
                    )
                });
                let vertical_stream = cx.new(|cx| {
                    screens::studio::vertical_stream::VerticalStreamSection::new(
                        studio.clone(),
                        core_handle.clone(),
                        studio_state.clone(),
                        cx,
                    )
                });
                let show_stage = cx.new(|cx| {
                    screens::studio::show_stage::ShowStage::new(
                        studio.clone(),
                        core_handle.clone(),
                        talk_show.clone(),
                        cx,
                    )
                });
                let talk_show_host = cx.new(|cx| {
                    screens::studio::talk_show_host::TalkShowRoomHost::new(
                        studio.clone(),
                        core_handle.clone(),
                        talk_show.clone(),
                        paths.user_data_dir.clone(),
                        managed_folders.clone(),
                        cx,
                    )
                });
                // Guests → Room's "On the program" and the people's pictures.
                guests.update(cx, |panel, cx| panel.bind_room_host(talk_show_host.clone(), cx));
                let studio_page = cx.new(|cx| {
                    StudioPage::new(
                        transport.clone(),
                        preview.clone(),
                        cloud_resume.clone(),
                        session,
                        chat,
                        audio,
                        quick_settings,
                        takeover,
                        scenes,
                        soundboard,
                        vertical_stream,
                        show_stage,
                        talk_show_host,
                        window,
                        cx,
                    )
                });
                let library_page = cx.new(|cx| {
                    screens::library::LibraryScreen::new(
                        library.clone(),
                        library_files.clone(),
                        studio.clone(),
                        core_handle.clone(),
                        preview_logger.clone(),
                        window,
                        cx,
                    )
                });
                let palette = cx.new(|cx| {
                    screens::command_palette::CommandPalette::new(
                        studio.clone(),
                        core_handle.clone(),
                        window,
                        cx,
                    )
                });
                let dialogs = cx.new(|cx| {
                    screens::dialogs::DialogsHost::new(
                        studio.clone(),
                        core_handle.clone(),
                        controls.clone(),
                        cx,
                    )
                });
                palette.update(cx, |palette, _| palette.bind_dialogs(dialogs.clone()));
                *status_item_dialogs.borrow_mut() = Some(dialogs.downgrade());
                cloud_resume.update(cx, |slot, _| slot.bind_dialogs(dialogs.clone()));
                let sounds = cx.new(|cx| {
                    SoundsPanel::new(
                        studio.clone(),
                        core_handle.clone(),
                        backend_state.clone(),
                        window,
                        cx,
                    )
                });
                // Plan 260 Phase 3 (L1): the Scene page ⌘3.
                let scene = cx.new(|cx| {
                    screens::scene::ScenePage::new(
                        studio.clone(),
                        core_handle.clone(),
                        global_keys.clone(),
                        preview.clone(),
                        managed_folders.clone(),
                        window,
                        cx,
                    )
                });
                cx.new(|cx| {
                    Shell::new(
                        status.clone(),
                        connection.clone(),
                        studio_page,
                        preview,
                        sources.clone(),
                        output.clone(),
                        destinations.clone(),
                        guests.clone(),
                        avatar.clone(),
                        sidekick.clone(),
                        images.clone(),
                        sounds,
                        go_live.clone(),
                        first_run.clone(),
                        settings.clone(),
                        health.clone(),
                        library_page,
                        palette,
                        dialogs,
                        notices.clone(),
                        scene,
                        window,
                        cx,
                    )
                })
            },
        );
        let main_window = match opened {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("[videorc-app] the main window did not open: {error:#}");
                ExitGuard::quit_unasked(cx);
                return;
            }
        };
        cx.activate(true);
        // The menu bar item (plan 265): Start and stop recording with the
        // window closed, on Show Videorc in the menu bar.
        app::status_item::install(
            app::status_item::Setup {
                studio: studio.clone(),
                runtime: core_handle.clone(),
                dialogs: status_item_dialogs,
                files: status_item_files,
            },
            cx,
        );
        // The Stream Manager's menu command and keys, and the window when it
        // was open at the last quit.
        screens::stream_manager::window::install(
            cx,
            stream_manager_frame,
            APP_ID,
            studio.dashboard(),
            studio.clone(),
            core_handle.clone(),
        );
        screens::notes::window::install(cx, notes_frame.clone(), APP_ID);
        screens::notes::phone::install(cx, notes_frame, studio.clone(), core_handle.clone());
        // Stream Deck and the phone's window keys, and what they see of the
        // app's windows (plan 260, L7).
        app::remote_keys::install(cx, studio.clone(), remote_preview.clone());
        // Agent Library actions (`delete_recording`, `export_recording`, and
        // `rename_recording` refresh; plan 209 S15).
        app::agent_library::install(&core_handle, studio.clone(), library.clone());

        // Follow the app in front and the password-manager hide (plan 210
        // D10/D11): the core's follower, fed by the platform's front-app
        // watcher (NSWorkspace on macOS; WinEvent / GetForegroundWindow on
        // Windows; _NET_ACTIVE_WINDOW on Linux X11; Wayland named no-op).
        {
            let mut self_ids = vec![APP_ID.to_string()];
            #[cfg(target_os = "macos")]
            self_ids.extend(platform::macos::front_app::self_bundle_id());
            #[cfg(target_os = "windows")]
            self_ids.extend(platform::windows::front_app::self_bundle_id());
            #[cfg(target_os = "linux")]
            self_ids.extend(platform::linux::front_app::self_bundle_id());
            let feed = videorc_app_core::studio::follow_runner::start(
                &core_handle,
                studio.clone(),
                self_ids,
                follow_logger.clone(),
            );
            let started = {
                #[cfg(target_os = "macos")]
                {
                    platform::macos::front_app::start(feed.sender.clone())
                }
                #[cfg(target_os = "windows")]
                {
                    platform::windows::front_app::start(feed.sender.clone())
                }
                #[cfg(target_os = "linux")]
                {
                    platform::linux::front_app::start(feed.sender.clone())
                }
                #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
                {
                    let _ = &feed;
                    false
                }
            };
            if started {
                let watch = feed.watch_windows.clone();
                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(500))
                            .await;
                        // Always poll on Windows/Linux (event hooks miss
                        // same-app window swaps); on macOS only while Follow
                        // asks for the front-window watch.
                        let want = {
                            #[cfg(target_os = "macos")]
                            {
                                watch.load(std::sync::atomic::Ordering::Relaxed)
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                let _ = &watch;
                                true
                            }
                        };
                        if want {
                            cx.update(|_| {
                                #[cfg(target_os = "macos")]
                                platform::macos::front_app::poll();
                                #[cfg(target_os = "windows")]
                                platform::windows::front_app::poll();
                                #[cfg(target_os = "linux")]
                                platform::linux::front_app::poll();
                            });
                        }
                    }
                })
                .detach();
            } else {
                drop(feed);
                #[cfg(target_os = "linux")]
                {
                    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                        follow_logger.info(platform::linux::front_app::WAYLAND_NO_WATCHER);
                    } else {
                        follow_logger.warn(
                            "Follow the app in front: the X11 front-app watcher did not start; Follow and the password-manager hide stay off.",
                        );
                    }
                }
                #[cfg(not(target_os = "linux"))]
                follow_logger.warn(
                    "Follow the app in front: the front-app watcher did not start; Follow and the password-manager hide stay off.",
                );
            }
        }
        // P1549: a Preview left floating floats again once the workspace
        // shows (Electron's `restorePreviewWindowOnLaunch`, held while
        // first-run setup fills the window).
        if let Some(preview) = preview_slot.borrow().clone() {
            if first_run.read(cx).is_open() {
                let pending = std::cell::Cell::new(true);
                cx.observe(&first_run, move |first_run, cx| {
                    if !first_run.read(cx).is_open() && pending.replace(false) {
                        preview.update(cx, |preview, cx| preview.restore_at_launch(cx));
                    }
                })
                .detach();
            } else {
                preview.update(cx, |preview, cx| preview.restore_at_launch(cx));
            }
        }
        screens::captions::reader::install(cx, captions_frame, APP_ID);

        // The smoke command server and the UI driver (plan 260 S2.5), when a
        // smoke asked for them; off, this does nothing. `app-quit` reaches
        // the app's own quit on the foreground.
        let (smoke_quit_tx, mut smoke_quit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        smoke::start(
            cx,
            smoke::SmokeStart {
                runtime: core_handle.clone(),
                backend: backend_state.clone(),
                isolated_backend: (paths.isolation == Isolation::Profile).then(|| {
                    videorc_app_core::process::IsolatedBackendPaths::under(&paths.user_data_dir)
                }),
                packaged: smoke_packaged,
                quit: Arc::new(move || {
                    let _ = smoke_quit_tx.send(());
                }),
                // The Studio's commands: the test pattern, its state, Record
                // and Stop (the rest answer "not supported" by name).
                studio: Some(Arc::new(
                    videorc_app_core::smoke::StudioSmoke::new(studio.clone())
                        .with_windows_live_audio(
                            std::env::var(videorc_app_core::smoke::vars::WINDOWS_LIVE_AUDIO)
                                .as_deref()
                                == Ok("1"),
                        ),
                )),
                // `runtime-info`: the support bundle's `runtimeInfo`, crash
                // records included.
                windows: vec![Arc::new(smoke::runtime_info::RuntimeInfoCommand::new(
                    paths.backend_crash_log_file(),
                    paths.app_crash_log_file(),
                ))],
                shell: Rc::new(smoke::shell::ShellWindows::new(
                    main_window,
                    notices.clone(),
                    smoke_preview.clone(),
                )),
            },
        );
        cx.spawn(async move |cx| {
            if smoke_quit_rx.recv().await.is_some() {
                cx.update(ExitGuard::quit_unasked);
            }
        })
        .detach();
        // Global `cx.on_action` listeners run inside GPUI's
        // `active_window.update(...)` during `dispatch_action_on_node`, while
        // `main_window` is already borrowed. Deferring lets `main_window.update`
        // run immediately after the action dispatch releases the window borrow.
        cx.on_action(move |_: &menus::ShowSettings, cx| {
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    shell.open_settings(None, window, cx)
                });
            });
        });
        cx.on_action(move |_: &menus::ShowShortcuts, cx| {
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    shell.open_settings(
                        Some(videorc_app_core::settings_page::SettingsTab::Shortcuts),
                        window,
                        cx,
                    )
                });
            });
        });
        // About Videorc (P1494): macOS's own About panel, as Electron's
        // `about` role; elsewhere (no menu bar) Settings → About.
        cx.on_action(move |_: &menus::About, cx| {
            #[cfg(target_os = "macos")]
            {
                cx.activate(true);
                platform::macos::show_about_panel();
            }
            #[cfg(not(target_os = "macos"))]
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    shell.open_settings(
                        Some(videorc_app_core::settings_page::SettingsTab::About),
                        window,
                        cx,
                    )
                });
            });
        });
        // Window → Preview and ⌘P (P1506, P052): an open Preview closes, a
        // closed one opens where it was; the main window comes up for it.
        // Every platform: without a floating window (Windows today) it still
        // toggles the closed state, and `toggle_open` docks it.
        let toggle_preview = preview_slot.clone();
        cx.on_action(move |_: &menus::TogglePreview, cx| {
            let Some(preview) = toggle_preview.borrow().clone() else {
                return;
            };
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                preview.update(cx, |preview, cx| preview.toggle_open(cx));
            });
        });
        cx.on_action(move |_: &menus::ShowImages, cx| {
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    shell.open_page(PageId::Assets, window, cx);
                    window.activate_window();
                });
            });
        });
        cx.on_action(move |_: &menus::ShowSounds, cx| {
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    shell.open_page(PageId::Sounds, window, cx);
                    window.activate_window();
                });
            });
        });
        // View → the pages and ⌘1–⌘0 (P1499–P1503, P1559): the page as its
        // sidebar row opens it, from any window; the main window comes up.
        let show_page = move |key: videorc_app_core::desktop::menu::PageKey, cx: &mut App| {
            cx.defer(move |cx| {
                ExitGuard::show_main_window(cx);
                let _ = main_window.update(cx, |shell, window, cx| {
                    let Some(page) = PageId::from_menu_key(key, shell.guests_shown(cx)) else {
                        return;
                    };
                    shell.open_page(page, window, cx);
                    window.activate_window();
                });
            });
        };
        {
            use videorc_app_core::desktop::menu::PageKey::Digit;
            cx.on_action(move |_: &menus::ShowPage1, cx| show_page(Digit(1), cx));
            cx.on_action(move |_: &menus::ShowPage2, cx| show_page(Digit(2), cx));
            cx.on_action(move |_: &menus::ShowPage3, cx| show_page(Digit(3), cx));
            cx.on_action(move |_: &menus::ShowPage4, cx| show_page(Digit(4), cx));
            cx.on_action(move |_: &menus::ShowPage5, cx| show_page(Digit(5), cx));
            cx.on_action(move |_: &menus::ShowPage6, cx| show_page(Digit(6), cx));
            cx.on_action(move |_: &menus::ShowPage7, cx| show_page(Digit(7), cx));
            cx.on_action(move |_: &menus::ShowPage8, cx| show_page(Digit(8), cx));
            cx.on_action(move |_: &menus::ShowPage9, cx| show_page(Digit(9), cx));
            cx.on_action(move |_: &menus::ShowPage0, cx| show_page(Digit(0), cx));
        }

        // The main window coming to the front re-checks a grant System
        // Settings may have made meanwhile.
        let _ = main_window.update(cx, |_shell, window, cx| {
            let shell_weak = cx.weak_entity();
            sources.update(cx, |panel, _| panel.bind_shell(shell_weak.clone()));
            output.update(cx, |panel, _| panel.bind_shell(shell_weak.clone()));
            images.update(cx, |panel, _| panel.bind_shell(shell_weak));
            ExitGuard::watch_main_window(window, cx);
            cx.observe_window_activation(window, move |_, window, cx| {
                if window.is_window_active() {
                    // A hidden main window brought back by any route (the
                    // Dock, a page key, a link): the ring light may turn on.
                    ring_light::main_window_shown(cx);
                    focus_permissions.recheck();
                    settings.update(cx, |settings, cx| settings.refresh(cx));
                } else {
                    settings.update(cx, |settings, cx| settings.disarm_shortcut(cx));
                }
            })
            .detach();
        });

        // Closing the last window quits, as Electron does on Windows and
        // Linux. On macOS the main window hides instead of closing, so the
        // app stays in the Dock (`ExitGuard::close_main`).
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        // Electron's `showMainWindow` and `sendBuddyNavigation`: a link
        // brings the window up, and a Sidekick link opens the Avatar page.
        cx.spawn(async move |cx| {
            use videorc_app_core::desktop::deep_link::LinkEffect;
            loop {
                let effect = match link_effects.recv().await {
                    Ok(effect) => effect,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                cx.update(|cx| {
                    ExitGuard::show_main_window(cx);
                    let _ = main_window.update(cx, |shell, window, cx| match effect {
                        LinkEffect::ShowMainWindow => window.activate_window(),
                        LinkEffect::ShowBuddy { open_creator } => {
                            shell.show_buddy_link(open_creator, window, cx)
                        }
                    });
                    cx.activate(true);
                });
            }
        })
        .detach();

        // A second launch brings the window up.
        cx.spawn(async move |cx| {
            while let Some(handed_links) = handoff_rx.recv().await {
                eprintln!(
                    "[videorc-app] a second launch handed over {} link(s)",
                    handed_links.len()
                );
                links::receive(&handoff_links, &handed_links, LinkSource::SecondInstance);
                while let Ok(more_links) = handoff_rx.try_recv() {
                    eprintln!(
                        "[videorc-app] a second launch handed over {} link(s)",
                        more_links.len()
                    );
                    links::receive(&handoff_links, &more_links, LinkSource::SecondInstance);
                }
                cx.update(|cx| {
                    ExitGuard::show_main_window(cx);
                });
            }
        })
        .detach();

        if let Some(seconds) = quit_after {
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_secs_f64(seconds))
                    .await;
                cx.update(ExitGuard::quit_unasked);
            })
            .detach();
        }
    });

    // Where the platform's run loop returns (not on macOS, which exits from
    // `terminate:`), stop the backend if the quit hook didn't.
    sleep::release(&sleep_guard);
    sent_at_quit.take().wait(runtime.handle());
    let backend_stopped = stop_backend(&supervisor, runtime.handle());
    instance.borrow_mut().take();
    permissions_after_run.relaunch_if_requested();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    app::update_feed::apply_at_quit(backend_stopped);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = backend_stopped;
    Ok(())
}

/// The shutdown handshake, once: waits up to the stop grace (and a margin)
/// for the backend to confirm, and says if an owned process outlived it.
/// `true` when nothing of the backend is left running: it confirmed its stop
/// with no stray process, or there was nothing to stop (a ready update may
/// install then).
fn stop_backend(
    supervisor: &Rc<RefCell<Option<Supervisor>>>,
    runtime: &tokio::runtime::Handle,
) -> bool {
    let Some(supervisor) = supervisor.borrow_mut().take() else {
        return true;
    };
    let (done_tx, done_rx) = mpsc::channel();
    runtime.spawn(async move {
        let _ = done_tx.send(supervisor.stop().await);
    });
    match done_rx.recv_timeout(STOP_GRACE + Duration::from_secs(5)) {
        Ok(outcome) if outcome.stray_pids.is_empty() => {
            eprintln!("[videorc-app] backend stopped");
            true
        }
        Ok(outcome) => {
            eprintln!(
                "[videorc-app] backend stopped, but owned pid(s) {:?} are still running",
                outcome.stray_pids
            );
            false
        }
        Err(_) => {
            eprintln!("[videorc-app] the backend did not confirm its stop in time");
            false
        }
    }
}

/// Every backend event this app reads (the socket's include filter): an
/// event missing here never arrives, so whatever waits on it stays blank.
fn backend_events() -> Vec<&'static str> {
    STUDIO_EVENTS
        .into_iter()
        .chain([camera::VIRTUAL_CAMERA_CHANGED, app::exit::CLOUD_STATE])
        .chain(screens::settings::EVENTS)
        .chain(screens::captions::EVENTS)
        .chain(screens::avatar::EVENTS)
        .chain(screens::sidekick::EVENTS)
        .chain(screens::studio::chat::EVENTS)
        // The Stream Manager's Sidekick and Chat panes: the avatar's state
        // and bubble (`cohost.buddy.state`) and a voice marker's status
        // (`session.marker.voice.status`) were in no other list.
        .chain(screens::stream_manager::cohost::PANE_EVENTS.iter().copied())
        .chain(screens::stream_manager::chat::ON_EVENT_NAMES)
        .chain(screens::studio::soundboard::EVENTS)
        // The talk show room's media for the Show stage, the guest tiles and
        // the Program monitor, and the agents in the Studio's session.
        .chain(screens::studio::talk_show_host::EVENTS)
        .chain(screens::studio::session::EVENTS)
        .chain(videorc_app_core::library::LIBRARY_EVENTS)
        .chain([videorc_app_core::library::cloud_markers::CREATED_EVENT])
        .chain(["session.log"])
        // The hide state: Follow the app in front, and Studio's
        // Scenes section (Hide screen).
        .chain(["screen.privacy.changed"])
        // Plan 269: Focus zoom's state, including the backend's own changes.
        .chain(focus_zoom::EVENTS)
        // Plan 274 S2: Point's state and its private "Didn't find" line.
        .chain(point::EVENTS)
        // Plan 283: what the camera covers, as it changes.
        .chain(blind_spots::EVENTS)
        // Plan 279: the ready cameras, as they change.
        .chain(cameras::EVENTS)
        // The Videorc account and its plan (S1.6f).
        .chain(videorc_app_core::accounts::EVENTS)
        // The notification bell's own reads (a failed YouTube thumbnail,
        // Clips, agents, Clean cut, the performance check).
        .chain(screens::notifications::HUB_EVENTS)
        .collect()
}

#[cfg(test)]
mod backend_event_filter_tests {
    /// The talk show's Show stage stayed empty while the room was live: the
    /// filter left `cloud.room.presentation` out, so the backend never sent
    /// it to this app (2026-11-28). The same for `agents.status`.
    #[test]
    fn the_filter_takes_the_room_presentation_and_agents_status() {
        let events = super::backend_events();
        for wanted in [
            "cloud.room.presentation",
            "agents.status",
            "cloud.state",
            "session.log",
            "cohost.act.result",
            "srtInput.changed",
            "models.changed",
            // Library -> Cloud -> Separate files' progress (bug hunt 3.1).
            "cloud.iso.import",
            "focusZoom.changed",
            "blindSpots.changed",
        ] {
            assert!(
                events.contains(&wanted),
                "{wanted} is not in the event filter"
            );
        }
    }

    /// Bug hunt 2026-12-19 #12 (#3248 review): the bell read
    /// `streamTargets.youtube.thumbnail`, but the filter left it out, so
    /// "Thumbnail not set on YouTube" never arrived. Every event the bell
    /// reads is in the filter.
    #[test]
    fn the_filter_takes_every_event_the_bell_reads() {
        let events = super::backend_events();
        assert!(events.contains(&"streamTargets.youtube.thumbnail"));
        for wanted in crate::screens::notifications::HUB_EVENTS {
            assert!(
                events.contains(&wanted),
                "{wanted} is not in the event filter"
            );
        }
    }

    /// The Sidekick pane's avatar bubble and outputs never updated: its loop
    /// forwards `cohost.buddy.state`, but the filter left it out, so the
    /// backend never sent it (#3066 review). The Chat pane's voice marker
    /// status was missing the same way. Every event a Stream Manager pane's
    /// loop forwards is in the filter.
    #[test]
    fn the_filter_takes_every_event_the_stream_manager_panes_read() {
        use crate::screens::stream_manager::{chat, cohost};

        let events = super::backend_events();
        for wanted in cohost::PANE_EVENTS
            .iter()
            .chain(&chat::ON_EVENT_NAMES)
            .chain(&["cohost.buddy.state", "session.marker.voice.status"])
        {
            assert!(
                events.contains(wanted),
                "{wanted} is not in the event filter"
            );
        }
    }
}

#[cfg(test)]
mod app_version_tests {
    /// The app reports the release's version (apps/desktop/package.json's),
    /// never the crate's own: below 0.26.0 videorc.com refuses managed shows
    /// and hand-off (`Videorc-Desktop/0.1.0`, 2026-11-28).
    #[test]
    fn the_app_reports_the_release_version() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../desktop/package.json");
        let package: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(super::APP_VERSION, package["version"].as_str().unwrap());
    }
}

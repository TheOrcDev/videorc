//! Quitting or closing the main window while on air asks first (plan 260
//! S2.6a part 7): the core's [`LiveExitGuard`] (Electron's
//! `main/exit-guard.ts`, plan 174 S3.1 D2) on the backend's events, holding
//! the exits this app can hold.
//!
//! - **Held:** the app's Quit (⌘Q and the menu), the main window's close
//!   button, Close Window (⌘W) on the main window, and on macOS the Dock's
//!   Quit, a logout and a restart (`NSApplication terminate:`, answered by
//!   `platform::macos::terminate`). On Windows a sign-out, shutdown or
//!   restart (Windows Update's too) waits while on air: the main window
//!   carries the reason Windows shows on its "Videorc is preventing you from
//!   signing out" screen, and the question goes up behind it
//!   (`platform::windows::window_hooks`, gap M8).
//! - **Asked by:** whatever shows the End livestream question, registered
//!   with [`ExitGuard::set_answerer`] (`main.rs`: the Studio's stop
//!   request, which the shell's End livestream dialog shows). It ends the
//!   livestream (or hands a managed show off) and answers with
//!   [`ExitGuard::exit_after_livestream_ended`], which lets that one exit
//!   through. With nothing registered, or the main window gone, an exit
//!   proceeds as it always did, as Electron's does without a renderer.
//! - **Never held:** a quit that isn't the person's ([`ExitGuard::quit_unasked`]:
//!   a smoke run's `--quit-after`, Reopen Videorc, a main window that never
//!   opened), as Electron allows those up front.
//!
//! A recording quits as it always did: the backend's shutdown drains its
//! finalization.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{AnyWindowHandle, App, Global, Window};
use tokio::sync::broadcast;
use videorc_app_core::BackendEvent;
use videorc_app_core::desktop::exit_guard::{AppExitKind, LiveExitGuard};
use videorc_app_core::studio::session::StopExit;

/// The `cloud.state` event a hosted talk show's room arrives on.
pub const CLOUD_STATE: &str = "cloud.state";

/// Shows the End livestream question for an exit.
pub type Answerer = Rc<dyn Fn(AppExitKind, &mut App)>;

/// The exit a confirmed stop continues with (`StopExit`), as the guard's kind.
pub fn exit_kind(exit: StopExit) -> AppExitKind {
    match exit {
        StopExit::Quit => AppExitKind::Quit,
        StopExit::Close => AppExitKind::Close,
    }
}

/// The guard, the main window and whoever asks.
pub struct ExitGuard {
    guard: Arc<Mutex<LiveExitGuard>>,
    /// Windows: whether a livestream is on air, as the guard last read it,
    /// for the main window's sign-out reason (gap M8).
    #[cfg(target_os = "windows")]
    on_air: Arc<tokio::sync::watch::Sender<bool>>,
    answerer: Option<Answerer>,
    /// Windows: takes back the question a sign-out raised when the person
    /// pressed Cancel on Windows' screen (`main.rs`: the Studio's stop
    /// request, withdrawn only while it is still that exit's).
    #[cfg(target_os = "windows")]
    withdrawer: Option<Answerer>,
    /// Windows (B8): the supervisor's hold, told about every session end
    /// straight from the window procedure.
    #[cfg(target_os = "windows")]
    session_end: Option<videorc_app_core::SupervisorSessionEnd>,
    main_window: Option<AnyWindowHandle>,
}

impl Global for ExitGuard {}

impl ExitGuard {
    /// Follows `recording.status`, `cloud.state` and the connection on the
    /// core's runtime.
    pub fn install(
        cx: &mut App,
        runtime: &tokio::runtime::Handle,
        mut events: broadcast::Receiver<BackendEvent>,
    ) {
        let guard = Arc::new(Mutex::new(LiveExitGuard::default()));
        let follower = guard.clone();
        #[cfg(target_os = "windows")]
        let on_air = Arc::new(tokio::sync::watch::Sender::new(false));
        #[cfg(target_os = "windows")]
        let on_air_follower = on_air.clone();
        runtime.spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let mut guard = follower.lock().unwrap_or_else(|p| p.into_inner());
                match event {
                    BackendEvent::RecordingStatus(status) => {
                        guard.observe_recording_status(&status)
                    }
                    BackendEvent::Untyped { event, payload } if event == CLOUD_STATE => {
                        guard.observe_cloud_status(&payload)
                    }
                    BackendEvent::ConnectionClosed { .. } => guard.transport_lost(),
                    _ => {}
                }
                #[cfg(target_os = "windows")]
                publish_on_air(&on_air_follower, &guard);
            }
        });
        cx.set_global(Self {
            guard,
            #[cfg(target_os = "windows")]
            on_air,
            answerer: None,
            #[cfg(target_os = "windows")]
            withdrawer: None,
            #[cfg(target_os = "windows")]
            session_end: None,
            main_window: None,
        });
        // The Dock's Quit, a logout and a restart ask the same question.
        #[cfg(target_os = "macos")]
        {
            let app = cx.to_async();
            let held = crate::platform::macos::terminate::hold_terminate(Box::new(move || {
                app.update(|cx| Self::may_exit(AppExitKind::Quit, cx))
            }));
            if let Err(error) = held {
                eprintln!("[videorc-app] the Dock's Quit can't ask first: {error}");
            }
        }
    }

    /// The main window: its close button asks while on air, and on macOS
    /// it hides instead of closing ([`Self::close_main`]).
    pub fn watch_main_window(window: &Window, cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let main = window.window_handle();
        cx.global_mut::<Self>().main_window = Some(main);
        #[cfg(target_os = "windows")]
        Self::hold_session_end(window, cx);
        window.on_window_should_close(cx, move |_, cx| {
            if !Self::may_exit(AppExitKind::Close, cx) {
                return false;
            }
            if cfg!(target_os = "macos") {
                // Not inside the window's own close: the other windows and
                // this one go once the callback returns.
                cx.defer(move |cx| Self::close_main(main, cx));
                return false;
            }
            // Elsewhere the Studio closes and takes the other windows with
            // it, as Electron's Studio `closed` handler closes the detached
            // ones (#978); the last window closing then quits (`main.rs`).
            // Without this an open Stream Manager or Notes kept the app
            // running with no Studio.
            cx.defer(move |cx| Self::close_others(main, cx));
            true
        });
    }

    /// Windows (gap M8): while on air the main window holds a sign-out,
    /// shutdown or restart with the reason Windows shows, and the End
    /// livestream question goes up behind Windows' screen, as a quit's does.
    /// Windows asks inside its own message, so the hook only sends; the
    /// question goes up on the app's next turn. Cancel on Windows' screen
    /// takes that question back, so a later "End livestream and quit" never
    /// quits after a sign-out the person called off.
    ///
    /// B8: Windows ends the backend before it asks, so every query and its
    /// answer also go straight to the supervisor, which holds restarts
    /// until Windows answers (a send, safe inside the window procedure).
    #[cfg(target_os = "windows")]
    fn hold_session_end(window: &Window, cx: &mut App) {
        use crate::platform::windows::window_hooks::{self, SessionEnd};
        use videorc_app_core::session_end::SessionEndSignal;
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel::<SessionEnd>();
        let supervisor = cx.global::<Self>().session_end.clone();
        let held = window_hooks::hold_session_end(
            window,
            Box::new(move |event| {
                let signal = match event {
                    SessionEnd::Query => Some(SessionEndSignal::Query),
                    SessionEnd::End { ending } => Some(SessionEndSignal::End { ending }),
                    SessionEnd::Asked | SessionEnd::Cancelled => None,
                };
                if let (Some(supervisor), Some(signal)) = (&supervisor, signal) {
                    supervisor.signal(signal);
                }
                let _ = events.send(event);
            }),
        );
        if let Err(error) = held {
            eprintln!("[videorc-app] a sign-out while live can't ask first: {error}");
        }
        cx.spawn(async move |cx| {
            while let Some(event) = received.recv().await {
                cx.update(|cx| match event {
                    SessionEnd::Asked => {
                        Self::may_exit(AppExitKind::Quit, cx);
                    }
                    SessionEnd::Cancelled => Self::withdraw_question(AppExitKind::Quit, cx),
                    // The supervisor heard these in the window procedure.
                    SessionEnd::Query | SessionEnd::End { .. } => {}
                });
            }
        })
        .detach();
        let mut on_air = cx.global::<Self>().on_air.subscribe();
        cx.spawn(async move |_| {
            loop {
                let now = *on_air.borrow_and_update();
                if let Err(error) = window_hooks::set_on_air(now) {
                    eprintln!(
                        "[videorc-app] the sign-out reason didn't follow the livestream: {error}"
                    );
                }
                if on_air.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Every window but the main one closes.
    fn close_others(main: AnyWindowHandle, cx: &mut App) {
        for other in cx.windows() {
            if other != main {
                let _ = other.update(cx, |_, window, _| window.remove_window());
            }
        }
    }

    /// The main window goes (P1513, P1514): Close Window (⌘W), "End
    /// livestream, then close" ([`Self::exit_after_livestream_ended`]), and
    /// on macOS the close button. On every platform the other windows close
    /// with it, as Electron's Studio `closed` handler closes the detached
    /// ones (#978). On macOS the app stays in the Dock, as Electron's does
    /// (`window-all-closed` quits only elsewhere): the main window hides
    /// until the Dock brings it back ([`Self::show_main_window`]). Elsewhere
    /// it closes too, and the last window closing quits (`main.rs`); without
    /// the others going first, an open Stream Manager or Notes kept the app
    /// running with no Studio (review I19).
    fn close_main(main: AnyWindowHandle, cx: &mut App) {
        // The ring light lives only while the main window is open (plan
        // 263, Q2); on macOS the window hides here rather than closing.
        crate::ring_light::main_window_closed(cx);
        Self::close_others(main, cx);
        #[cfg(target_os = "macos")]
        let _ = main.update(cx, |_, window, _| {
            crate::platform::macos::hide_window(window)
        });
        #[cfg(not(target_os = "macos"))]
        let _ = main.update(cx, |_, window, _| window.remove_window());
    }

    /// Debug smokes (`main-window-close`, plan 263): the main window goes
    /// the way its close button takes it, without the live question (a
    /// smoke never runs live here). A smoke-launched app may have no active
    /// window, so Close Window from the menu can't stand in for this.
    #[cfg(debug_assertions)]
    pub fn smoke_close_main(cx: &mut App) -> bool {
        let Some(main) = Self::main_window(cx) else {
            return false;
        };
        Self::close_main(main, cx);
        true
    }

    /// Electron's `watchdogLive`: the session streams, or this computer's
    /// cloud room is on air (a talk show has no local session).
    pub fn livestream_on_air(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|this| this.lock().livestream_on_air())
    }

    /// The main window, once it is open.
    pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
        cx.try_global::<Self>().and_then(|this| this.main_window)
    }

    /// The Dock's click with no window showing (Electron's `activate`,
    /// P1513): the main window comes back where it was, deminiaturized if
    /// minimized in the Dock.
    pub fn show_main_window(cx: &mut App) {
        let main = cx
            .has_global::<Self>()
            .then(|| cx.global::<Self>().main_window)
            .flatten();
        if let Some(main) = main {
            let _ = main.update(cx, |_, window, _| {
                let _ = crate::platform::current().show_window(window, true);
            });
            cx.activate(true);
            // The ring light may be turned on again (plan 263, Q2).
            crate::ring_light::main_window_shown(cx);
        }
    }

    /// Debug-only smoke seam: overrides livestream on-air status in
    /// `LiveExitGuard` so Close/Quit-while-live (`P1496`, `P1515`) can be
    /// exercised without going live on any real platform.
    #[cfg(debug_assertions)]
    pub fn smoke_set_livestream_on_air(on_air: bool, cx: &mut App) {
        if let Some(this) = cx.try_global::<Self>() {
            let mut guard = this.lock();
            if on_air {
                guard.observe_recording_status(&videorc_protocol::RecordingStatus {
                    state: videorc_protocol::RecordingState::Recording,
                    session_id: Some("smoke-live-session".to_string()),
                    output_path: None,
                    stream_url: Some("rtmp://smoke.invalid/live".to_string()),
                    started_at: Some("2026-11-30T00:00:00Z".to_string()),
                    audio_tracks: Vec::new(),
                    pipeline: None,
                    duration_ms: Some(5_000),
                    message: None,
                    replay_only: false,
                    accepts_live_scene_edits: Some(true),
                });
            } else {
                guard.transport_lost();
            }
            #[cfg(target_os = "windows")]
            publish_on_air(&this.on_air, &guard);
        }
    }

    /// Windows: what takes back the question a cancelled sign-out raised.
    #[cfg(target_os = "windows")]
    pub fn set_withdrawer(withdrawer: Answerer, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().withdrawer = Some(withdrawer);
        }
    }

    /// Windows (B8): the supervisor's hold. Set before the main window opens.
    #[cfg(target_os = "windows")]
    pub fn set_session_end(session_end: videorc_app_core::SupervisorSessionEnd, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().session_end = Some(session_end);
        }
    }

    /// Windows: the sign-out that asked was cancelled; its question goes.
    #[cfg(target_os = "windows")]
    fn withdraw_question(kind: AppExitKind, cx: &mut App) {
        let withdrawer = cx
            .try_global::<Self>()
            .and_then(|this| this.withdrawer.clone());
        if let Some(withdrawer) = withdrawer {
            withdrawer(kind, cx);
        }
    }

    /// The End livestream question's owner (the Studio's stop request).
    pub fn set_answerer(answerer: Answerer, cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global_mut::<Self>().answerer = Some(answerer);
        }
    }

    /// `exitAfterLivestreamEnded`: the question was answered (the
    /// livestream ended, or the show was handed off); this exit goes.
    pub fn exit_after_livestream_ended(kind: AppExitKind, cx: &mut App) {
        let main = cx.has_global::<Self>().then(|| {
            let this = cx.global_mut::<Self>();
            // On macOS, Close hides the main window directly via `orderOut:`
            // without firing `on_window_should_close`, so setting `allow(Close)`
            // would leak and skip the live guard on the next close attempt.
            if kind == AppExitKind::Quit || !cfg!(target_os = "macos") {
                this.lock().allow(kind);
            }
            this.main_window
        });
        match kind {
            AppExitKind::Quit => cx.quit(),
            AppExitKind::Close => {
                if let Some(main) = main.flatten() {
                    Self::close_main(main, cx);
                }
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LiveExitGuard> {
        self.guard.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether `kind` may go now. While on air, with someone to ask and
    /// the main window there, it waits: the main window comes to the front
    /// and the question goes up.
    pub fn may_exit(kind: AppExitKind, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return true;
        }
        let (answerer, main) = {
            let this = cx.global::<Self>();
            (this.answerer.clone(), this.main_window)
        };
        // `cx.windows()` still contains `main` while `main` is temporarily
        // taken out during `on_window_should_close` or action dispatch, where
        // `main.update(...)` would return Err and wrongly skip the live guard.
        let main_open = main.is_some_and(|main| cx.windows().contains(&main));
        let can_answer = answerer.is_some() && main_open;
        if !cx.global::<Self>().lock().should_ask(kind, can_answer) {
            return true;
        }
        cx.defer(|cx| {
            Self::show_main_window(cx);
        });
        if let Some(answerer) = answerer {
            answerer(kind, cx);
        }
        false
    }

    /// The app's Quit (⌘Q, the menu).
    pub fn request_quit(cx: &mut App) {
        if Self::may_exit(AppExitKind::Quit, cx) {
            cx.quit();
        }
    }

    /// A quit that isn't the person's: allowed up front, never asks.
    pub fn quit_unasked(cx: &mut App) {
        if cx.has_global::<Self>() {
            cx.global::<Self>().lock().allow(AppExitKind::Quit);
        }
        cx.quit();
    }

    /// Close Window (⌘W): the main window asks first and goes as its close
    /// button does ([`Self::close_main`]); any other window closes.
    pub fn close_active_window(cx: &mut App) {
        let Some(active) = cx.active_window() else {
            return;
        };
        let is_main = cx.has_global::<Self>() && cx.global::<Self>().main_window == Some(active);
        if is_main {
            if Self::may_exit(AppExitKind::Close, cx) {
                Self::close_main(active, cx);
            }
            return;
        }
        let _ = active.update(cx, |_, window, _| window.remove_window());
    }
}

/// Windows: the guard's on-air reading, sent only when it changed.
#[cfg(target_os = "windows")]
fn publish_on_air(on_air: &tokio::sync::watch::Sender<bool>, guard: &LiveExitGuard) {
    let now = guard.livestream_on_air();
    on_air.send_if_modified(|was| std::mem::replace(was, now) != now);
}

/// Takes every window off screen, for a quit that is certain: the main thread
/// then waits for the backend to stop. Hidden, not closed: the windows' own
/// quit observers still save what was open. Linux needs none of it
/// (`main.rs` waits after GPUI closed the windows).
pub fn hide_windows_for_quit(cx: &mut App) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        for window in cx.windows() {
            let _ = window.update(cx, |_, window, _| {
                #[cfg(target_os = "macos")]
                crate::platform::macos::hide_window(window);
                #[cfg(target_os = "windows")]
                crate::platform::windows::hide_window(window);
            });
        }
        #[cfg(target_os = "macos")]
        crate::platform::macos::flush_window_changes();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = cx;
}

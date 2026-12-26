//! Global shortcuts (plan 260 S2.6a, part 2; S2.6c): the core's gate
//! (`desktop::global_shortcuts::GlobalShortcutGate`, Electron's
//! `global-shortcut-lifecycle.ts`) over the `global-hotkey` crate (Carbon
//! `RegisterEventHotKey` on macOS, which needs no Accessibility permission;
//! `RegisterHotKey` on Windows; X11 on Linux), and on Linux Wayland over the
//! xdg-desktop-portal `GlobalShortcuts` interface
//! (`platform::linux::shortcuts::PortalShortcutsHandle`).
//!
//! Only an action the app can run registers ([`ShortcutActions`]): a global
//! key is never taken from every app for nothing. Each key goes to the OS
//! in its one spelling (`desktop::accelerator::normalize_accelerator`).
//! While the shortcut recorder is armed every app-owned key is released, a
//! change waits for the disarm, and 30 seconds without a disarm hand the
//! keys back (Electron main's rule).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::str::FromStr;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::App;
use videorc_app_core::Logger;
use videorc_app_core::desktop::accelerator::normalize_accelerator;
use videorc_app_core::desktop::global_shortcuts::{
    GlobalShortcutGate, GlobalShortcutsConfig, GlobalShortcutsResult,
    REGISTRATION_BROKE_DESCRIPTION, REGISTRATION_BROKE_TITLE, RegistrationNotice, ShortcutRegistry,
    global_shortcut_entries, global_shortcut_label, registration_notice, unavailable_reason,
};
#[cfg(target_os = "linux")]
use videorc_app_core::desktop::linux::portal_shortcuts::PORTAL_FAILED_REASON;
use videorc_app_core::desktop::linux::portal_shortcuts::{PortalShortcut, PortalShortcutsResult};

#[cfg(target_os = "linux")]
use crate::platform::linux::shortcuts::{PortalEvent, PortalShortcutsHandle};

/// `SHORTCUT_RECORDER_IDLE_MS`: an armed recorder with no disarm hands the
/// keys back after this long.
const RECORDER_IDLE: Duration = Duration::from_secs(30);

/// Node's name for this platform (`process.platform`), which the core's
/// key spellings follow.
pub fn node_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    }
}

/// What the app can run when a global key fires. The Studio implements it
/// (Record, Go Live, Hide screen, the microphone, the scenes, the clips) as
/// it lands in the app; until then nothing registers.
pub trait ShortcutActions {
    /// Whether the app runs `action` now.
    fn supported(&self, action: &str) -> bool;
    /// `executeGlobalShortcut`.
    fn run(&self, action: &str);
}

/// Actions the Studio runs: Record, Go Live, Hide screen, mic, scenes, clips.
pub struct StudioActions {
    pub studio: std::sync::Arc<videorc_app_core::Studio<videorc_app_core::BackendClient>>,
    pub runtime: tokio::runtime::Handle,
}
pub fn supported(action: &str) -> bool {
    matches!(
        action,
        "record-toggle"
            | "stream-toggle"
            | "screen-hide-toggle"
            | "mic-toggle"
            | "system-audio-toggle"
            | "clip-mark"
            | "clip-mark-long"
            | "layout-next"
            | "layout-previous"
            | videorc_app_core::desktop::global_shortcuts::RING_LIGHT_TOGGLE
    )
        // Plan 279 M3: a cut to the camera at that place on the strip.
        || videorc_app_core::desktop::global_shortcuts::camera_cut_position(action).is_some()
        || action.starts_with("scene:")
        // Plan 269 S1/S6: only where the backend can read the pointer, so
        // the key is never taken from every app for nothing. Point here
        // (plan 274 S1) reads it the same way.
        || ((action == videorc_app_core::desktop::global_shortcuts::FOCUS_ZOOM_TOGGLE
            || action == videorc_app_core::desktop::global_shortcuts::POINT_HERE)
            && pointer_readable())
        // Plan 283: only where the outline can be drawn.
        || (action == videorc_app_core::desktop::global_shortcuts::BLIND_SPOTS_PEEK
            && crate::blind_spots::supported())
        || videorc_app_core::desktop::global_shortcuts::scene_slot_position(action).is_some()
}
/// Plan 269 S6: where the backend can read the pointer: macOS, Windows and
/// a Linux X11 session (Wayland shares none, even with Xwayland's DISPLAY).
fn pointer_readable() -> bool {
    pointer_readable_on(std::env::consts::OS, &|key| {
        std::env::var(key).ok().filter(|value| !value.is_empty())
    })
}

fn pointer_readable_on(os: &str, env: &dyn Fn(&str) -> Option<String>) -> bool {
    match os {
        "macos" | "windows" => true,
        "linux" => {
            env("WAYLAND_DISPLAY").is_none()
                && !env("XDG_SESSION_TYPE").is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
                && env("DISPLAY").is_some()
        }
        _ => false,
    }
}

impl ShortcutActions for StudioActions {
    fn supported(&self, action: &str) -> bool {
        supported(action)
    }
    fn run(&self, action: &str) {
        // Plan 263 R5: the ring light lives on GPUI's thread; the press
        // hops there (`ring_light::request_toggle`).
        if action == videorc_app_core::desktop::global_shortcuts::RING_LIGHT_TOGGLE {
            crate::ring_light::request_toggle();
            return;
        }
        // Plan 279 M3: the strip's order lives on GPUI's thread.
        if let Some(position) =
            videorc_app_core::desktop::global_shortcuts::camera_cut_position(action)
        {
            crate::cameras::request_cut(position);
            return;
        }
        // Plan 283: the outline lives on GPUI's thread, as the ring light.
        if action == videorc_app_core::desktop::global_shortcuts::BLIND_SPOTS_PEEK {
            crate::blind_spots::request_peek();
            return;
        }
        // Plan 269 S1: Focus zoom is the backend's; the key only asks it.
        if action == videorc_app_core::desktop::global_shortcuts::FOCUS_ZOOM_TOGGLE {
            let studio = self.studio.clone();
            self.runtime.spawn(async move {
                if let Err(error) = studio.toggle_focus_zoom().await {
                    eprintln!("[videorc-app] Focus zoom key: {error}");
                }
            });
            return;
        }
        // Plan 274 S1: Point here is the backend's; the key only asks it.
        // A refusal (Hide screen, no screen in the scene) draws nothing.
        if action == videorc_app_core::desktop::global_shortcuts::POINT_HERE {
            let studio = self.studio.clone();
            self.runtime.spawn(async move {
                if let Err(error) = studio.point_here().await {
                    eprintln!("[videorc-app] Point here key: {error}");
                }
            });
            return;
        }
        let studio = self.studio.clone();
        let action = action.to_string();
        let privacy_turn = (action == "screen-hide-toggle").then(|| studio.screen_privacy_turn());
        self.runtime.spawn(async move {
            use videorc_app_core::studio::MicrophoneMode;
            use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
            use videorc_app_core::{SessionPhase, StopOrigin};
            let snapshot = studio.snapshot();
            let replay_only = snapshot.session.status.replay_only;
            match action.as_str() {
                "record-toggle" => {
                    // In an open talk-show room Record is the cloud
                    // recording (plan 224 D10): the toggle stops it while it
                    // runs, and starts it otherwise.
                    let room = videorc_app_core::studio::screen_views::talk_show_room_in(
                        &studio.cloud_now(),
                    );
                    if room.open {
                        if room.recording {
                            studio.stop_cloud_recording().await;
                        } else {
                            studio.start_recording().await;
                        }
                    } else if replay_only {
                        studio.start_recording().await;
                    } else {
                        match snapshot.session.phase {
                            SessionPhase::Idle | SessionPhase::Failed => {
                                studio.start_recording().await;
                            }
                            SessionPhase::Recording => {
                                studio.request_stop(StopOrigin::GlobalHotkey).await;
                            }
                            _ => {}
                        }
                    }
                }
                // Electron `executeGlobalShortcut('stream-toggle')`: end any
                // active session, otherwise open Go Live (plan 174 S3.1).
                "stream-toggle" => {
                    if snapshot.session.owns_transport() {
                        studio.request_stop(StopOrigin::GlobalHotkey).await;
                    } else {
                        studio.open_go_live().await;
                    }
                }
                // Electron `toggleScreenHidden`: read `screen.privacy.get`,
                // then `screen.hide` / `screen.show`.
                "screen-hide-toggle" => {
                    if let Some(turn) = privacy_turn {
                        let _ = studio
                            .press_screen_privacy(turn, ScreenPrivacyPress::Toggle)
                            .await;
                    }
                }
                "mic-toggle" => {
                    studio.set_microphone_muted(MicrophoneMode::Toggle).await;
                }
                // Electron `toggleSystemAudio`: the mixer's switch as shown,
                // flipped only when the device can run; else say why once
                // (P1530).
                "system-audio-toggle" => {
                    use videorc_app_core::notices::NoticeCommand;
                    use videorc_app_core::studio::audio_mixer;
                    let (status, shown) = videorc_app_core::studio::remote::system_audio(&snapshot);
                    match audio_mixer::system_audio_target("toggle", status.as_ref(), shown) {
                        Some(target) => studio.set_system_audio_enabled(target).await,
                        None => studio.post_press_answers(vec![NoticeCommand::Show(
                            audio_mixer::system_audio_key_refusal(status.as_ref()),
                        )]),
                    }
                }
                "clip-mark" => {
                    studio.mark_clip(Some(30)).await;
                }
                "clip-mark-long" => {
                    studio.mark_clip(Some(60)).await;
                }
                _ => {
                    let ids: Vec<&str> = snapshot
                        .scenes
                        .scenes
                        .iter()
                        .map(|s| s.id.as_str())
                        .collect();
                    let id = videorc_app_core::desktop::global_shortcuts::scene_for_action(
                        &action,
                        &ids,
                        snapshot.scenes.on_stream_id.as_deref(),
                    );
                    if let Some(id) = id {
                        studio.apply_saved_scene_by_id(&id).await;
                    }
                }
            }
        });
    }
}

/// An accelerator as `global-hotkey` reads it: Electron's spelling, with the
/// numpad operators by their full names.
fn to_hotkey(accelerator: &str) -> Result<HotKey, String> {
    let parts: Vec<&str> = accelerator
        .split('+')
        .map(|part| match part {
            "numsub" => "NumpadSubtract",
            "nummult" => "NumpadMultiply",
            "numdiv" => "NumpadDivide",
            "numdec" => "NumpadDecimal",
            other => other,
        })
        .collect();
    if parts.last() == Some(&"Plus") {
        return Err("the Plus key cannot be held globally".into());
    }
    HotKey::from_str(&parts.join("+")).map_err(|error| error.to_string())
}

/// The OS registry, as the core's gate drives it.
pub struct HotkeyRegistry {
    manager: GlobalHotKeyManager,
    /// accelerator → (the OS's key, the action)
    active: BTreeMap<String, (HotKey, String)>,
    logger: Logger,
}

impl ShortcutRegistry for HotkeyRegistry {
    fn register(&mut self, accelerator: &str, action: &str) -> Result<bool, String> {
        let hotkey = to_hotkey(accelerator)?;
        match self.manager.register(hotkey) {
            Ok(()) => {
                self.active
                    .insert(accelerator.to_string(), (hotkey, action.to_string()));
                Ok(true)
            }
            Err(error) => {
                self.logger.warn(format!(
                    "[shortcuts] {accelerator} for {action} was refused: {error}"
                ));
                Ok(false)
            }
        }
    }

    fn unregister(&mut self, accelerator: &str) {
        if let Some((hotkey, _)) = self.active.remove(accelerator) {
            let _ = self.manager.unregister(hotkey);
        }
    }
}

/// Which global-shortcut backend owns registrations for this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShortcutBackendKind {
    /// Carbon on macOS, RegisterHotKey on Windows, X11 on Linux.
    GlobalHotkey,
    /// Linux Wayland: xdg-desktop-portal `GlobalShortcuts`.
    WaylandPortal,
}

fn shortcut_backend_kind(is_linux: bool, wayland: bool) -> ShortcutBackendKind {
    if is_linux && wayland {
        ShortcutBackendKind::WaylandPortal
    } else {
        ShortcutBackendKind::GlobalHotkey
    }
}

/// Converts the requested `(action, accelerator)` pairs into portal bind
/// entries, skipping unassigned/blank actions so an empty config does not open
/// a bind dialog while still letting the portal probe version support.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn to_portal_shortcuts(requested: &[(String, Option<String>)]) -> Vec<PortalShortcut> {
    requested
        .iter()
        .filter_map(|(action, value)| {
            let accelerator = value
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty())?
                .to_string();
            Some(PortalShortcut {
                id: action.clone(),
                description: global_shortcut_label(action),
                accelerator: Some(accelerator),
            })
        })
        .collect()
}

/// Maps the portal client's binding outcome onto the cross-platform
/// [`GlobalShortcutsResult`] shape consumed by Settings and the bell hub.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn portal_result_to_global(result: PortalShortcutsResult, deferred: bool) -> GlobalShortcutsResult {
    GlobalShortcutsResult {
        registered: result.registered,
        deferred,
        unavailable: result.unavailable,
    }
}

fn publish_registration_notice(
    config: &GlobalShortcutsConfig,
    result: &GlobalShortcutsResult,
    logger: &Logger,
    notices: &tokio::sync::mpsc::UnboundedSender<RegistrationNotice>,
) {
    if let Some(notice) = registration_notice(config, result) {
        if let RegistrationNotice::Problem { title, description } = &notice {
            logger.warn(format!("[shortcuts] {title}: {description}"));
        }
        // No reader (a smoke without the hub) is not an error.
        let _ = notices.send(notice);
    }
}

struct State {
    gate: Option<GlobalShortcutGate<HotkeyRegistry>>,
    #[cfg(target_os = "linux")]
    portal: Option<PortalShortcutsHandle>,
    #[cfg(target_os = "linux")]
    portal_requested: Vec<PortalShortcut>,
    #[cfg(target_os = "linux")]
    portal_dirty: bool,
    #[cfg(target_os = "linux")]
    portal_unavailable: Option<String>,
    actions: Rc<dyn ShortcutActions>,
    armed_at: Option<Instant>,
    armed_tx: tokio::sync::watch::Sender<Option<Instant>>,
    result: GlobalShortcutsResult,
    logger: Logger,
    last_config: GlobalShortcutsConfig,
    /// What goes behind the bell after each apply (plan 250, P1536): the
    /// notifications hub reads it ([`Hotkeys::take_notices`]).
    notices: tokio::sync::mpsc::UnboundedSender<RegistrationNotice>,
    notices_rx: Option<tokio::sync::mpsc::UnboundedReceiver<RegistrationNotice>>,
}

/// The app's [`Hotkeys`], for the smoke's `global-shortcuts-*` commands.
pub struct HotkeysGlobal(pub Hotkeys);
impl gpui::Global for HotkeysGlobal {}

/// The app's global shortcuts, on the main thread.
#[derive(Clone)]
pub struct Hotkeys {
    state: Rc<RefCell<State>>,
}

impl Hotkeys {
    #[cfg(test)]
    pub(crate) fn noop_for_test(logger: Logger) -> Self {
        struct NoopActions;
        impl ShortcutActions for NoopActions {
            fn supported(&self, _: &str) -> bool {
                false
            }
            fn run(&self, _: &str) {}
        }
        let (notices, notices_rx) = tokio::sync::mpsc::unbounded_channel();
        let (armed_tx, _) = tokio::sync::watch::channel(None);
        Self {
            state: Rc::new(RefCell::new(State {
                gate: None,
                #[cfg(target_os = "linux")]
                portal: None,
                #[cfg(target_os = "linux")]
                portal_requested: Vec::new(),
                #[cfg(target_os = "linux")]
                portal_dirty: false,
                #[cfg(target_os = "linux")]
                portal_unavailable: None,
                actions: Rc::new(NoopActions),
                armed_at: None,
                armed_tx,
                result: Default::default(),
                logger,
                last_config: GlobalShortcutsConfig::default(),
                notices,
                notices_rx: Some(notices_rx),
            })),
        }
    }

    /// Creates the OS registry and reads the key presses on the main thread.
    pub fn install(cx: &mut App, actions: Rc<dyn ShortcutActions>, logger: Logger) -> Self {
        let wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();
        let backend = shortcut_backend_kind(cfg!(target_os = "linux"), wayland);
        #[cfg(target_os = "linux")]
        let (portal, portal_events, portal_unavailable) =
            if backend == ShortcutBackendKind::WaylandPortal {
                match crate::platform::linux::platform().portal_shortcuts() {
                    Ok(mut handle) => {
                        let events = handle.take_events();
                        (Some(handle), events, None)
                    }
                    Err(error) => {
                        logger.warn(format!(
                            "[shortcuts] GlobalShortcuts portal didn't start: {error}"
                        ));
                        (None, None, Some(PORTAL_FAILED_REASON.to_string()))
                    }
                }
            } else {
                (None, None, None)
            };
        let gate = if backend == ShortcutBackendKind::GlobalHotkey {
            let unavailable =
                unavailable_reason(cfg!(target_os = "linux"), false).map(str::to_string);
            match GlobalHotKeyManager::new() {
                Ok(manager) => Some(GlobalShortcutGate::new(
                    HotkeyRegistry {
                        manager,
                        active: BTreeMap::new(),
                        logger: logger.clone(),
                    },
                    unavailable,
                )),
                Err(error) => {
                    logger.warn(format!("[shortcuts] no global shortcuts here: {error}"));
                    None
                }
            }
        } else {
            None
        };
        let has_gate = gate.is_some();
        let (notices, notices_rx) = tokio::sync::mpsc::unbounded_channel();
        let (armed_tx, mut armed_rx) = tokio::sync::watch::channel(None);
        let hotkeys = Self {
            state: Rc::new(RefCell::new(State {
                gate,
                #[cfg(target_os = "linux")]
                portal,
                #[cfg(target_os = "linux")]
                portal_requested: Vec::new(),
                #[cfg(target_os = "linux")]
                portal_dirty: false,
                #[cfg(target_os = "linux")]
                portal_unavailable,
                actions,
                armed_at: None,
                armed_tx,
                result: Default::default(),
                logger,
                last_config: GlobalShortcutsConfig::default(),
                notices,
                notices_rx: Some(notices_rx),
            })),
        };
        if has_gate {
            // One parked thread blocks on the global-hotkey crossbeam receiver
            // and forwards Pressed events into an async channel so the GPUI
            // main thread wakes only when an actual global key fires (0 Hz
            // while idle instead of a 30 ms poll).
            let (pressed_tx, mut pressed_rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
            let _ = std::thread::Builder::new()
                .name("videorc-hotkey-rx".into())
                .spawn(move || {
                    let receiver = GlobalHotKeyEvent::receiver();
                    while let Ok(event) = receiver.recv() {
                        if event.state == HotKeyState::Pressed && pressed_tx.send(event.id).is_err()
                        {
                            break;
                        }
                    }
                });
            let pump = hotkeys.clone();
            cx.spawn(async move |_| {
                while let Some(id) = pressed_rx.recv().await {
                    pump.fire(id);
                }
            })
            .detach();
        }
        #[cfg(target_os = "linux")]
        if let Some(mut portal_events) = portal_events {
            // The shortcuts portal thread pushes binding outcomes and key
            // activations over an async channel so Wayland stays at 0 Hz when
            // idle instead of waking the main thread on a 30 ms timer.
            let pump_portal = hotkeys.clone();
            cx.spawn(async move |_| {
                while let Some(event) = portal_events.recv().await {
                    pump_portal.handle_portal_event(event);
                }
            })
            .detach();
        }
        // The idle-disarm timer sleeps on the watch while disarmed and only
        // arms a 30 s timer while the Settings shortcut recorder is armed.
        let pump_idle = hotkeys.clone();
        cx.spawn(async move |cx| {
            loop {
                let armed_at = *armed_rx.borrow_and_update();
                let Some(at) = armed_at else {
                    if armed_rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                };
                let remaining = RECORDER_IDLE.saturating_sub(at.elapsed());
                if remaining.is_zero() {
                    pump_idle.disarm_if_idle();
                    if armed_rx.changed().await.is_err() {
                        break;
                    }
                    continue;
                }
                tokio::select! {
                    changed = armed_rx.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    _ = cx.background_executor().timer(remaining) => {
                        pump_idle.disarm_if_idle();
                    }
                }
            }
        })
        .detach();
        hotkeys
    }

    /// The registration notices, once: the notifications hub puts each
    /// behind the bell (a problem with Open Shortcuts, resolved or withdrawn
    /// by a later apply).
    pub fn take_notices(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<RegistrationNotice>> {
        self.state.borrow_mut().notices_rx.take()
    }

    /// The streamer's keys (`settings.globalShortcuts`), again on every
    /// change. `platform` is Node's name (`darwin`, `win32`, `linux`).
    pub fn apply(&self, config: &GlobalShortcutsConfig, platform: &str) {
        let mut state = self.state.borrow_mut();
        state.last_config = config.clone();
        let mut requested = Vec::new();
        for (action, value) in global_shortcut_entries(config, Some(platform)) {
            let value = value
                .map(|value| normalize_accelerator(Some(&value), Some(platform)).unwrap_or(value));
            if state.actions.supported(&action) {
                requested.push((action, value));
            } else if let Some(key) = value.filter(|key| !key.trim().is_empty()) {
                state.logger.info(format!(
                    "[shortcuts] {key} for {} is left unregistered: the app can't run it yet",
                    global_shortcut_label(&action)
                ));
            }
        }
        #[cfg(target_os = "linux")]
        {
            let shortcuts = to_portal_shortcuts(&requested);
            let State {
                portal,
                portal_requested,
                portal_dirty,
                portal_unavailable,
                armed_at,
                result: last_result,
                logger,
                notices,
                ..
            } = &mut *state;
            if let Some(portal) = portal.as_ref() {
                *portal_requested = shortcuts.clone();
                if armed_at.is_some() {
                    *portal_dirty = true;
                    *last_result = GlobalShortcutsResult {
                        deferred: true,
                        ..GlobalShortcutsResult::default()
                    };
                } else {
                    *portal_dirty = false;
                    portal.apply(shortcuts);
                }
                return;
            }
            if let Some(reason) = portal_unavailable.clone() {
                let result = GlobalShortcutsResult {
                    registered: shortcuts.into_iter().map(|s| (s.id, false)).collect(),
                    deferred: armed_at.is_some(),
                    unavailable: Some(reason),
                };
                *last_result = result.clone();
                publish_registration_notice(config, &result, logger, notices);
                return;
            }
        }
        let State {
            gate,
            logger,
            result: last_result,
            notices,
            ..
        } = &mut *state;
        let Some(gate) = gate.as_mut() else {
            // No registry at all: the keys can't work, and that is said
            // (`REGISTRATION_BROKE_*`, as Electron's failed IPC).
            last_result.unavailable = Some(REGISTRATION_BROKE_TITLE.into());
            let _ = notices.send(RegistrationNotice::Problem {
                title: REGISTRATION_BROKE_TITLE.into(),
                description: REGISTRATION_BROKE_DESCRIPTION.into(),
            });
            return;
        };
        let result = gate.apply(requested);
        *last_result = result.clone();
        publish_registration_notice(config, &result, logger, notices);
    }

    /// The Settings recorder armed (`true`) or disarmed: while armed every
    /// app-owned key is released so the recorder hears the combination.
    /// Settings → Shortcuts' recorder calls it when that page lands.
    #[allow(dead_code)]
    pub fn set_recorder_armed(&self, armed: bool) {
        let mut state = self.state.borrow_mut();
        #[cfg(target_os = "linux")]
        if state.portal.is_some() || state.portal_unavailable.is_some() {
            let State {
                portal,
                portal_requested,
                portal_dirty,
                armed_at,
                armed_tx,
                result,
                ..
            } = &mut *state;
            if armed {
                if armed_at.is_none() {
                    let now = Instant::now();
                    *armed_at = Some(now);
                    let _ = armed_tx.send(Some(now));
                }
            } else if armed_at.take().is_some() {
                let _ = armed_tx.send(None);
                let dirty = std::mem::take(portal_dirty);
                result.deferred = false;
                if dirty && let Some(portal) = portal.as_ref() {
                    portal.apply(portal_requested.clone());
                }
            }
            return;
        }
        let State {
            gate,
            armed_at,
            armed_tx,
            result: last_result,
            last_config,
            logger,
            notices,
            ..
        } = &mut *state;
        let Some(gate) = gate.as_mut() else {
            return;
        };
        if armed {
            gate.arm();
            let now = Instant::now();
            *armed_at = Some(now);
            let _ = armed_tx.send(Some(now));
        } else {
            let result = gate.disarm();
            *armed_at = None;
            let _ = armed_tx.send(None);
            if let Some(result) = result {
                *last_result = result.clone();
                publish_registration_notice(last_config, &result, logger, notices);
            }
        }
    }

    /// Re-asks the Wayland GlobalShortcuts portal to bind the current list
    /// (for example after a cancelled bind dialog or a closed portal session).
    #[allow(dead_code)]
    pub fn retry_portal(&self) {
        #[cfg(target_os = "linux")]
        if let Some(portal) = self.state.borrow().portal.as_ref() {
            portal.retry();
        }
    }

    /// Whether the shortcut recorder is currently armed (global keys suspended, P1537).
    pub fn is_recorder_armed(&self) -> bool {
        self.state.borrow().armed_at.is_some()
    }

    /// Debug-only smoke seam (`os-integration-parity-seed`): publishes a
    /// registration problem or resolution notice through the same channel
    /// `apply()` uses (`P1536`).
    #[cfg(debug_assertions)]
    pub fn smoke_send_registration_notice(&self, notice: RegistrationNotice) {
        let _ = self.state.borrow().notices.send(notice);
    }

    /// Debug-only smoke seam (`global-shortcuts-recorder`): simulates the 30s
    /// idle timeout so `disarm_if_idle()` can be verified immediately (`P1537`).
    #[cfg(debug_assertions)]
    pub fn smoke_expire_recorder_idle(&self) {
        {
            let mut state = self.state.borrow_mut();
            if state.armed_at.is_some() {
                state.armed_at = Instant::now().checked_sub(RECORDER_IDLE + Duration::from_secs(1));
            }
        }
        self.disarm_if_idle();
    }

    pub fn registration(&self) -> GlobalShortcutsResult {
        self.state.borrow().result.clone()
    }

    /// Runs `action` as its key press would (the smoke's
    /// `global-shortcuts-fire`). False when the app can't run it.
    pub fn run_action(&self, action: &str) -> bool {
        let actions = self.state.borrow().actions.clone();
        if !actions.supported(action) {
            return false;
        }
        actions.run(action);
        true
    }

    /// At quit: every key goes back to the OS (and any Wayland portal session
    /// closes cleanly).
    pub fn release_all(&self) {
        let mut state = self.state.borrow_mut();
        if let Some(gate) = state.gate.as_mut() {
            gate.release_all();
        }
        #[cfg(target_os = "linux")]
        {
            state.portal.take();
        }
    }

    #[cfg(target_os = "linux")]
    fn handle_portal_event(&self, event: PortalEvent) {
        match event {
            PortalEvent::Result(portal_result) => {
                let mut state = self.state.borrow_mut();
                let State {
                    armed_at,
                    result: last_result,
                    last_config,
                    logger,
                    notices,
                    ..
                } = &mut *state;
                let mapped = portal_result_to_global(portal_result, armed_at.is_some());
                *last_result = mapped.clone();
                publish_registration_notice(last_config, &mapped, logger, notices);
            }
            PortalEvent::Action(action) => {
                // Run outside the borrow: an action may change the keys. While
                // the recorder is armed, portal activations are suppressed so
                // recording a key never triggers the old action.
                let armed = self.state.borrow().armed_at.is_some();
                if !armed {
                    self.run_action(&action);
                }
            }
        }
    }

    fn disarm_if_idle(&self) {
        let idle = self
            .state
            .borrow()
            .armed_at
            .is_some_and(|at| at.elapsed() >= RECORDER_IDLE);
        if idle {
            self.set_recorder_armed(false);
        }
    }

    fn fire(&self, id: u32) {
        let (action, actions) = {
            let state = self.state.borrow();
            let action = state.gate.as_ref().and_then(|gate| {
                gate.registry()
                    .active
                    .values()
                    .find(|(hotkey, _)| hotkey.id() == id)
                    .map(|(_, action)| action.clone())
            });
            (action, state.actions.clone())
        };
        // Run outside the borrow: an action may change the keys.
        if let Some(action) = action {
            actions.run(&action);
        }
    }
}

#[cfg(test)]
mod tests {

    /// Plan 263 R5: the ring light's key is one the app runs.
    #[test]
    fn the_ring_light_toggle_is_supported() {
        assert!(super::supported(
            videorc_app_core::desktop::global_shortcuts::RING_LIGHT_TOGGLE
        ));
        assert!(!super::supported("ring-light"));
    }

    /// Plan 283: the key is taken only where there is an outline to show.
    #[test]
    fn show_blind_spots_is_supported_where_it_can_be_drawn() {
        assert_eq!(
            super::supported(videorc_app_core::desktop::global_shortcuts::BLIND_SPOTS_PEEK),
            crate::blind_spots::supported()
        );
    }

    /// Plan 274 S1 and plan 269 S6: Point here and Focus zoom's key, where
    /// the pointer can be read.
    #[test]
    fn the_pointer_keys_are_supported_where_the_pointer_is_read() {
        for action in [
            videorc_app_core::desktop::global_shortcuts::POINT_HERE,
            videorc_app_core::desktop::global_shortcuts::FOCUS_ZOOM_TOGGLE,
        ] {
            assert_eq!(
                super::supported(action),
                super::pointer_readable(),
                "{action}"
            );
        }
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, value)| *name == key && !value.is_empty())
                    .map(|(_, value)| value.to_string())
            }
        };
        assert!(super::pointer_readable_on("macos", &env(&[])));
        assert!(super::pointer_readable_on("windows", &env(&[])));
        assert!(super::pointer_readable_on(
            "linux",
            &env(&[("DISPLAY", ":0")])
        ));
        assert!(!super::pointer_readable_on(
            "linux",
            &env(&[("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-1")])
        ));
        assert!(!super::pointer_readable_on(
            "linux",
            &env(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "wayland")])
        ));
        assert!(!super::pointer_readable_on("linux", &env(&[])));
        assert!(!super::pointer_readable_on(
            "freebsd",
            &env(&[("DISPLAY", ":0")])
        ));
    }

    use std::collections::BTreeMap;

    use videorc_app_core::desktop::linux::portal_shortcuts::{
        PORTAL_MISSING_REASON, PortalShortcutsResult,
    };

    use super::{
        ShortcutBackendKind, portal_result_to_global, shortcut_backend_kind, to_hotkey,
        to_portal_shortcuts,
    };

    #[test]
    fn electron_spellings_reach_the_os_registry() {
        assert!(to_hotkey("Cmd+Shift+R").is_ok());
        assert!(to_hotkey("Ctrl+Alt+Shift+1").is_ok());
        assert!(to_hotkey("F13").is_ok());
        assert!(to_hotkey("Ctrl+numsub").is_ok());
        assert!(to_hotkey("Ctrl+Plus").is_err());
    }

    #[test]
    fn wayland_on_linux_picks_portal_while_x11_macos_and_windows_keep_global_hotkey() {
        assert_eq!(
            shortcut_backend_kind(true, true),
            ShortcutBackendKind::WaylandPortal
        );
        assert_eq!(
            shortcut_backend_kind(true, false),
            ShortcutBackendKind::GlobalHotkey
        );
        assert_eq!(
            shortcut_backend_kind(false, false),
            ShortcutBackendKind::GlobalHotkey
        );
        assert_eq!(
            shortcut_backend_kind(false, true),
            ShortcutBackendKind::GlobalHotkey
        );
    }

    #[test]
    fn portal_shortcuts_conversion_skips_blank_keys_and_preserves_labels() {
        let requested = vec![
            ("record-toggle".to_string(), Some("Ctrl+Alt+R".to_string())),
            ("mic-toggle".to_string(), Some("   ".to_string())),
            ("stream-toggle".to_string(), None),
            (
                "screen-hide-toggle".to_string(),
                Some("  Ctrl+Alt+H ".to_string()),
            ),
        ];
        let converted = to_portal_shortcuts(&requested);
        assert_eq!(converted.len(), 2);
        assert_eq!(converted[0].id, "record-toggle");
        assert_eq!(converted[0].description, "Record / stop recording");
        assert_eq!(converted[0].accelerator.as_deref(), Some("Ctrl+Alt+R"));
        assert_eq!(converted[1].id, "screen-hide-toggle");
        assert_eq!(converted[1].description, "Hide screen");
        assert_eq!(converted[1].accelerator.as_deref(), Some("Ctrl+Alt+H"));
    }

    #[test]
    fn portal_result_maps_registered_unavailable_and_deferred_to_global_result() {
        let bound = PortalShortcutsResult {
            registered: BTreeMap::from([
                ("record-toggle".into(), true),
                ("mic-toggle".into(), false),
            ]),
            triggers: BTreeMap::from([("record-toggle".into(), "CTRL+ALT+r".into())]),
            unavailable: None,
            cancelled: false,
        };
        let mapped = portal_result_to_global(bound, false);
        assert_eq!(mapped.registered.get("record-toggle"), Some(&true));
        assert_eq!(mapped.registered.get("mic-toggle"), Some(&false));
        assert!(!mapped.deferred);
        assert_eq!(mapped.unavailable, None);

        let missing = PortalShortcutsResult {
            registered: BTreeMap::from([("record-toggle".into(), false)]),
            triggers: BTreeMap::new(),
            unavailable: Some(PORTAL_MISSING_REASON.into()),
            cancelled: false,
        };
        let mapped_missing = portal_result_to_global(missing, true);
        assert_eq!(mapped_missing.registered.get("record-toggle"), Some(&false));
        assert!(mapped_missing.deferred);
        assert_eq!(
            mapped_missing.unavailable.as_deref(),
            Some(PORTAL_MISSING_REASON)
        );
    }
}

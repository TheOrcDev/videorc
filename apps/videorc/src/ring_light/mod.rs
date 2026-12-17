//! Ring light (plan 263 R2): the controller that drives one platform
//! presenter from the core's model (`videorc_app_core::ring_light`).
//!
//! - **The main window owns the light.** It is on only while the main
//!   window is open (owner, Q2): closing it (on macOS it hides, `app::exit`)
//!   or quitting turns it off, and it always starts off (Q3).
//! - **One presenter per platform** behind [`Presenter`]: on macOS a native
//!   `NSPanel` of Core Animation layers ([`macos`]); on Linux GPUI windows,
//!   layer shell on Wayland and override-redirect on X11 (`linux`, R6);
//!   elsewhere the control is disabled with its reason (Windows stays on
//!   Electron, plan 262 D18).
//! - **Settings** live in `ui-local.json` as one string
//!   ([`RingLightSettings::to_stored`]); the on state is never stored.
//!
//! [`Core`] holds the rules without GPUI, so they are tested with a fake
//! presenter; [`RingLightController`] is its GPUI entity (the arming timer,
//! the fade, the screen observer, the views that follow it).

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod ui;
#[cfg(target_os = "windows")]
pub mod windows;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde_json::{Map, Value, json};
use videorc_app_core::BackendClient;
use videorc_app_core::Studio;
use videorc_app_core::desktop::capture_protection::WindowRole;
use videorc_app_core::desktop::capture_state::MainCaptureState;
use videorc_app_core::ring_light::settings::UI_LOCAL_KEY;
use videorc_app_core::ring_light::{
    AutoOn, AutoOnStep, DisplayId, Edge, Edges, Exclusion, FADE, Look, RingLight,
    RingLightSettings, RingLightState, ScreenInfo, Target, target_display,
};
use videorc_app_core::studio::remote_app::RingLightVerb;
use videorc_app_core::studio::ui_local::UiLocal;

/// The control's disabled reason where no presenter exists yet.
#[cfg(any(
    not(any(target_os = "macos", target_os = "linux", target_os = "windows")),
    test
))]
pub const UNAVAILABLE_ELSEWHERE: &str = "The ring light isn't available on this system yet.";

type AppStudio = Studio<BackendClient>;

/// The capture filter's key for the light's panel
/// (`HideFromStream::register_native`).
pub const FILTER_KEY: &str = "ring-light";

/// Q5's line, when Videorc's capture can't be shown to leave it out.
pub const SHOWS_IN_CAPTURE: &str = "The ring light shows in your screen capture.";

/// What Videorc's own running capture means for the light (plan 263 R3).
/// `status` is the last `preview.screen.status`; `light_source` the capture
/// source id of the light's screen (`screen:screencapturekit:<n>` on
/// macOS), `None` when it can't be named; `window` the panel's number.
///
/// - No capture, a window source, or another screen: nothing to leave out.
/// - A capture of the light's screen (or one that can't be told apart):
///   confirmed only when the filter's matched ids hold the panel's number,
///   never from the request.
pub fn exclusion_from_capture(
    status: Option<&Value>,
    light_source: Option<&str>,
    window: Option<u32>,
) -> Exclusion {
    let Some(status) = status else {
        return Exclusion::NotNeeded;
    };
    let running = status
        .get("state")
        .and_then(Value::as_str)
        .is_some_and(|state| matches!(state, "live" | "starting"));
    let screen = status.get("sourceKind").and_then(Value::as_str) == Some("screen");
    if !running || !screen {
        return Exclusion::NotNeeded;
    }
    let source = status.get("sourceId").and_then(Value::as_str);
    if let (Some(light), Some(source)) = (light_source, source)
        && light != source
    {
        return Exclusion::NotNeeded;
    }
    let matched = status
        .get("matchedProtectedWindowIds")
        .and_then(Value::as_array)
        .is_some_and(|ids| {
            window.is_some_and(|window| ids.iter().any(|id| id.as_u64() == Some(u64::from(window))))
        });
    if matched {
        Exclusion::Confirmed
    } else {
        Exclusion::Unconfirmed
    }
}

/// The ring light's smoke marker (`WindowRole::RingLight.smoke_marker()`)
/// as sRGB channels.
fn marker_rgb() -> [f32; 3] {
    let hex = WindowRole::RingLight.smoke_marker().trim_start_matches('#');
    let channel = |at: usize| {
        f32::from(u8::from_str_radix(hex.get(at..at + 2).unwrap_or("00"), 16).unwrap_or(0)) / 255.0
    };
    [channel(0), channel(2), channel(4)]
}

/// Debug builds: the negative control of `smoke:ring-light-capture`. With
/// this in the launch env the panel stays out of Videorc's capture filter,
/// so the same run must find the light in its capture (or the check proves
/// nothing).
pub const NO_EXCLUSION_ENV: &str = "VIDEORC_RING_LIGHT_NO_EXCLUSION";

fn exclusion_withheld() -> bool {
    cfg!(debug_assertions) && std::env::var(NO_EXCLUSION_ENV).is_ok_and(|value| value == "1")
}

/// The launch env that makes a smoke run draw the light (attended only).
pub const VISIBLE_ENV: &str = "VIDEORC_RING_LIGHT_VISIBLE";

/// How the light is presented (plan 263, "Smoke presentation").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    /// Production: the light is drawn.
    Visible,
    /// A smoke run: the panel is built, framed and shown with every flag,
    /// at `alphaValue` 1.0, its layers held at opacity 0, so an unattended
    /// run never lights the owner's screen.
    Invisible,
}

impl Presentation {
    /// Every smoke launcher run (`VIDEORC_SMOKE_RUN=1`) is invisible unless
    /// its launch env has `VIDEORC_RING_LIGHT_VISIBLE=1` (a value exported in
    /// the shell does not reach the app; such a run is attended). A shipped
    /// app ignores both. A cargo `target/release` binary is not shipped: the
    /// perf bench runs one as a smoke, and it must stay invisible.
    pub fn from_env(packaged: bool, smoke_run: bool, visible: bool) -> Self {
        if !packaged && smoke_run && !visible {
            Presentation::Invisible
        } else {
            Presentation::Visible
        }
    }

    /// This launch's, from its env.
    pub fn of_launch() -> Self {
        let set = |name: &str| std::env::var(name).is_ok_and(|value| value == "1");
        Self::from_env(
            crate::smoke::shell::packaged(),
            set(videorc_app_core::smoke::fixture_devices::SMOKE_RUN_ENV),
            set(VISIBLE_ENV),
        )
    }

    pub fn id(self) -> &'static str {
        match self {
            Presentation::Visible => "visible",
            Presentation::Invisible => "invisible",
        }
    }
}

/// One platform's way of drawing the light. Every call runs on the main
/// thread.
pub trait Presenter {
    /// Why this platform can't draw over other apps, if it can't.
    fn unavailable_reason(&self) -> Option<String>;
    /// Reads the connected screens again (a display came or went).
    fn refresh_screens(&mut self);
    /// The connected screens, as last read.
    fn screens(&self) -> Vec<ScreenInfo>;
    /// Puts the panel on `display` (built on first use, re-framed when the
    /// screen moved or resized) with `look`. `lit` false keeps the panel on
    /// screen with its light clear (arming, or a smoke's invisible mode).
    fn show(&mut self, display: &DisplayId, look: &Look, lit: bool) -> Result<(), String>;
    /// Starts the fade out; [`Presenter::finish_hide`] takes the panel away
    /// once the fade is over, unless it was shown again meanwhile.
    fn fade_out(&mut self);
    fn finish_hide(&mut self);
    /// Takes the panel away at once (quit).
    fn close_now(&mut self) {
        self.fade_out();
        self.finish_hide();
    }
    /// Whether a panel exists (shown, or fading out).
    fn has_panel(&self) -> bool;
    /// The panel's number in the OS's capture APIs, while it exists.
    fn window_number(&self) -> Option<u32>;
    /// The panel's properties as the OS reports them, for the smokes.
    fn read_back(&self) -> Value;
    /// Debug smokes: lets the OS's own window capture see the panel, so an
    /// attended check can take its picture.
    fn set_capturable(&mut self, _capturable: bool) {}
    /// The id Videorc's screen capture gives `display`'s screen, to tell
    /// whether the running capture shows it; `None` when unknown.
    fn capture_source_id(&self, _display: &DisplayId) -> Option<String> {
        None
    }
    /// Plan 263 R8: a platform that keeps the light out of every capture
    /// itself (Windows' `WDA_EXCLUDEFROMCAPTURE`) says whether that held;
    /// `None` where Videorc's own filter decides (macOS).
    fn self_excluded(&self) -> Option<bool> {
        None
    }
    /// A line the popover shows under Screen when this platform can't keep
    /// the light out of a capture at all (Linux's portal has no exclusion).
    fn capture_note(&self) -> Option<&'static str> {
        None
    }
}

/// A platform without a presenter: the control is disabled with a reason.
#[cfg(any(
    not(any(target_os = "macos", target_os = "linux", target_os = "windows")),
    test
))]
pub struct Unsupported {
    reason: String,
}

#[cfg(any(
    not(any(target_os = "macos", target_os = "linux", target_os = "windows")),
    test
))]
impl Unsupported {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

#[cfg(any(
    not(any(target_os = "macos", target_os = "linux", target_os = "windows")),
    test
))]
impl Presenter for Unsupported {
    fn unavailable_reason(&self) -> Option<String> {
        Some(self.reason.clone())
    }
    fn refresh_screens(&mut self) {}
    fn screens(&self) -> Vec<ScreenInfo> {
        Vec::new()
    }
    fn show(&mut self, _: &DisplayId, _: &Look, _: bool) -> Result<(), String> {
        Err(self.reason.clone())
    }
    fn fade_out(&mut self) {}
    fn finish_hide(&mut self) {}
    fn has_panel(&self) -> bool {
        false
    }
    fn window_number(&self) -> Option<u32> {
        None
    }
    fn read_back(&self) -> Value {
        Value::Null
    }
}

/// This platform's presenter.
fn platform_presenter(cx: &mut App) -> Box<dyn Presenter> {
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        Box::new(macos::MacPresenter::new())
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxPresenter::new(cx))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = cx;
        Box::new(windows::WinPresenter::new())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = cx;
        Box::new(Unsupported::new(UNAVAILABLE_ELSEWHERE))
    }
}

/// The rules without GPUI: the machine, the settings and the presenter.
pub struct Core {
    light: RingLight,
    settings: RingLightSettings,
    presenter: Box<dyn Presenter>,
    /// Whether the Studio's camera is built in (`Device.builtin`, R3);
    /// `None` while not known.
    camera_builtin: Option<bool>,
    /// Fixed at launch ([`Presentation::of_launch`]).
    presentation: Presentation,
    /// The last presenter error, for the smoke read-back and the log.
    last_error: Option<String>,
    /// The last `preview.screen.status` (plan 263 R3).
    capture: Option<Value>,
    /// Debug smokes (`smoke:ring-light-capture`): the light in the ring
    /// light's marker colour, so a capture can be searched for it.
    marker: bool,
    /// Every screen's name seen this run, so a disconnected one is still
    /// named ("Studio Display was disconnected.").
    known_names: BTreeMap<DisplayId, String>,
}

impl Core {
    pub fn new(settings: RingLightSettings, mut presenter: Box<dyn Presenter>) -> Self {
        presenter.refresh_screens();
        let known_names = presenter
            .screens()
            .into_iter()
            .map(|screen| (screen.id, screen.name))
            .collect();
        let mut light = RingLight::default();
        if let Some(reason) = presenter.unavailable_reason() {
            light.set_unavailable(reason);
        }
        Self {
            light,
            settings,
            presenter,
            camera_builtin: None,
            presentation: Presentation::Visible,
            last_error: None,
            capture: None,
            marker: false,
            known_names,
        }
    }

    pub fn state(&self) -> &RingLightState {
        self.light.state()
    }

    pub fn settings(&self) -> &RingLightSettings {
        &self.settings
    }

    pub fn screens(&self) -> Vec<ScreenInfo> {
        self.presenter.screens()
    }

    pub fn capture_note(&self) -> Option<&'static str> {
        self.presenter.capture_note()
    }

    pub fn camera_builtin(&self) -> Option<bool> {
        self.camera_builtin
    }

    /// The screen a turn on would light now.
    pub fn target(&self) -> Target {
        target_display(
            &self.presenter.screens(),
            self.settings.display.as_ref(),
            self.camera_builtin,
        )
    }

    pub fn toggle(&mut self, now: Instant) -> bool {
        let target = self.target();
        self.light.toggle(target, now)
    }

    pub fn set_on(&mut self, on: bool, now: Instant) -> bool {
        if on {
            let target = self.target();
            self.light.turn_on(target, now)
        } else {
            self.light.turn_off(now)
        }
    }

    pub fn main_window_closed(&mut self) -> bool {
        self.light.main_window_closed()
    }

    pub fn main_window_shown(&mut self) {
        self.light.main_window_shown();
    }

    pub fn main_window_open(&self) -> bool {
        self.light.main_window_open()
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        self.light.tick(now)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.light.deadline()
    }

    /// New settings (clamped). A different screen picked while on arms
    /// there.
    pub fn set_settings(&mut self, settings: RingLightSettings, now: Instant) -> bool {
        let settings = settings.clamped();
        if settings == self.settings {
            return false;
        }
        let display_changed = settings.display != self.settings.display;
        self.settings = settings;
        if display_changed {
            let target = self.target();
            self.light.retarget(target, now);
        }
        true
    }

    pub fn set_camera_builtin(&mut self, builtin: Option<bool>) {
        self.camera_builtin = builtin;
    }

    pub fn set_presentation(&mut self, presentation: Presentation) {
        self.presentation = presentation;
    }

    fn invisible(&self) -> bool {
        self.presentation == Presentation::Invisible
    }

    /// Videorc's capture confirmed it leaves the light out, or no capture
    /// shows its screen (slice R3 wires these).
    pub fn exclusion(&mut self, exclusion: Exclusion) -> bool {
        match exclusion {
            Exclusion::Confirmed => self.light.exclusion_confirmed(),
            Exclusion::NotNeeded => self.light.exclusion_not_needed(),
            Exclusion::Unconfirmed => self.light.exclusion_lost(),
        }
    }

    pub fn set_marker(&mut self, marker: bool) {
        self.marker = marker;
    }

    /// A new `preview.screen.status`.
    pub fn set_capture_status(&mut self, status: Option<Value>) {
        self.capture = status;
    }

    /// What the running capture means for the light now, applied: a
    /// confirmation or "no capture shows it" settles `Arming`; a capture that
    /// stopped holding it puts the line back. Answers whether the state
    /// changed.
    pub fn settle_exclusion(&mut self) -> bool {
        let Some(display) = self.light.state().display().cloned() else {
            return false;
        };
        if !self.light.state().panel_shown() {
            return false;
        }
        if let Some(excluded) = self.presenter.self_excluded() {
            return self.exclusion(if excluded {
                Exclusion::Confirmed
            } else {
                Exclusion::Unconfirmed
            });
        }
        let source = self.presenter.capture_source_id(&display);
        let exclusion = exclusion_from_capture(
            self.capture.as_ref(),
            source.as_deref(),
            self.presenter.window_number(),
        );
        // A platform that can't leave it out of a capture (Linux) settles
        // at once rather than waiting out the arming second for nothing.
        if self.presenter.capture_note().is_some() && exclusion != Exclusion::NotNeeded {
            return self.light.exclusion_impossible();
        }
        self.exclusion(exclusion)
    }

    /// The screens changed: read them again and apply the display rules.
    pub fn screens_changed(&mut self, now: Instant) -> bool {
        self.presenter.refresh_screens();
        let screens = self.presenter.screens();
        for screen in &screens {
            self.known_names
                .insert(screen.id.clone(), screen.name.clone());
        }
        self.light.screens_changed(
            &screens,
            self.settings.display.as_ref(),
            self.camera_builtin,
            now,
        )
    }

    /// Makes the presenter match the state. Answers whether a fade out
    /// started (the caller finishes it after [`FADE`]).
    pub fn sync(&mut self) -> bool {
        let state = self.light.state().clone();
        if let (true, Some(display)) = (state.panel_shown(), state.display()) {
            let lit = state.lit() && !self.invisible();
            let mut look = Look::of(&self.settings);
            if self.marker {
                look.rgb = marker_rgb();
                look.brightness = 1.0;
                look.boost = false;
            }
            match self.presenter.show(display, &look, lit) {
                Ok(()) => self.last_error = None,
                Err(error) => {
                    // Neon review 7: nothing is drawn, so it is not on.
                    self.last_error = Some(error);
                    self.light.failed_to_show();
                    self.presenter.close_now();
                }
            }
            return false;
        }
        if self.presenter.has_panel() {
            self.presenter.fade_out();
            true
        } else {
            false
        }
    }

    pub fn finish_hide(&mut self) {
        if !self.light.state().panel_shown() {
            self.presenter.finish_hide();
        }
    }

    pub fn close_now(&mut self) {
        self.light.main_window_closed();
        self.presenter.close_now();
    }

    pub fn window_number(&self) -> Option<u32> {
        self.presenter.window_number()
    }

    pub fn set_capturable(&mut self, capturable: bool) {
        self.presenter.set_capturable(capturable);
    }

    /// The name of the screen it is lost from, as last seen this run.
    pub fn lost_display_name(&self) -> Option<String> {
        let display = self.light.state().display()?;
        self.known_names.get(display).cloned()
    }

    /// The name of the screen it is on or lost from.
    pub fn display_name(&self) -> Option<String> {
        let display = self.light.state().display()?;
        self.presenter
            .screens()
            .into_iter()
            .find(|screen| &screen.id == display)
            .map(|screen| screen.name)
    }

    /// `ring-light-state`: the machine, the settings, the screens and the
    /// panel as the OS reports it (`null` while there is none).
    pub fn snapshot(&self) -> Value {
        let state = self.light.state();
        let exclusion = match state {
            RingLightState::On { exclusion, .. } => Some(match exclusion {
                Exclusion::Confirmed => "confirmed",
                Exclusion::NotNeeded => "not-needed",
                Exclusion::Unconfirmed => "unconfirmed",
            }),
            _ => None,
        };
        let reason = match state {
            RingLightState::Unavailable { reason } => Some(reason.as_str()),
            _ => None,
        };
        let target = match self.target() {
            Target::Screen(id) => json!({ "screen": id.as_str() }),
            Target::Missing(id) => json!({ "missing": id.as_str() }),
            Target::NoScreens => json!({ "none": true }),
        };
        let screens: Vec<Value> = self
            .presenter
            .screens()
            .iter()
            .map(|screen| {
                json!({
                    "id": screen.id.as_str(),
                    "name": screen.name,
                    "builtin": screen.builtin,
                    "main": screen.main,
                    "size": [screen.size.0, screen.size.1],
                    "scale": screen.scale,
                    "headroom": screen.headroom,
                })
            })
            .collect();
        json!({
            "state": state.id(),
            "on": state.is_on(),
            "lit": state.lit() && !self.invisible(),
            "display": state.display().map(DisplayId::as_str),
            "displayName": self.display_name(),
            "exclusion": exclusion,
            "showsInCapture": state.shows_in_capture(),
            "unavailableReason": reason,
            "presentation": self.presentation.id(),
            "marker": self.marker,
            "capture": self.capture,
            "captureSourceId": state
                .display()
                .and_then(|display| self.presenter.capture_source_id(display)),
            "cameraBuiltin": self.camera_builtin,
            "settings": serde_json::from_str::<Value>(&self.settings.to_stored())
                .unwrap_or(Value::Null),
            "target": target,
            "screens": screens,
            "panel": if self.presenter.has_panel() {
                self.presenter.read_back()
            } else {
                Value::Null
            },
            "lastError": self.last_error,
        })
    }
}

/// The GPUI entity around [`Core`].
pub struct RingLightController {
    core: Core,
    /// Plan 263 R5: "Turn on when I record or go live".
    auto_on: AutoOn,
    /// ⌘K's "Ring light settings": the Studio's control opens its popover.
    settings_requested: bool,
    local_dir: PathBuf,
    arming: Option<Task<()>>,
    fade: Option<Task<()>>,
    /// The macOS screen observer, kept for the app's life.
    #[cfg(target_os = "macos")]
    _screens: Option<macos::ScreenObserver>,
}

impl RingLightController {
    fn new(local_dir: PathBuf, presenter: Box<dyn Presenter>, cx: &mut Context<Self>) -> Self {
        let stored = UiLocal::in_dir(&local_dir)
            .get(UI_LOCAL_KEY)
            .map(str::to_string);
        let mut core = Core::new(RingLightSettings::from_stored(stored.as_deref()), presenter);
        core.set_presentation(Presentation::of_launch());
        #[cfg(target_os = "macos")]
        let screens = {
            let (changed, mut changes) = tokio::sync::mpsc::unbounded_channel::<()>();
            let observer = macos::ScreenObserver::start(move || {
                let _ = changed.send(());
            });
            cx.spawn(async move |this, cx| {
                while changes.recv().await.is_some() {
                    // A burst of notifications (a rearrangement sends
                    // several) reads the screens once.
                    while changes.try_recv().is_ok() {}
                    if this
                        .update(cx, |this, cx| this.screens_changed(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            observer
        };
        #[cfg(not(target_os = "macos"))]
        let _ = &cx;
        Self {
            core,
            auto_on: AutoOn::default(),
            settings_requested: false,
            local_dir,
            arming: None,
            fade: None,
            #[cfg(target_os = "macos")]
            _screens: screens,
        }
    }

    pub fn core(&self) -> &Core {
        &self.core
    }

    /// Plan 263 R5: the session's state, for auto-on.
    pub fn capture_state_changed(&mut self, state: MainCaptureState, cx: &mut Context<Self>) {
        let enabled = self.core.settings().auto_on_session;
        let on = self.core.state().is_on();
        match self.auto_on.observe(state, enabled, on) {
            Some(AutoOnStep::TurnOn) => {
                self.switch(true, cx);
                if !self.core.state().is_on() {
                    self.auto_on.turn_on_refused();
                }
            }
            Some(AutoOnStep::TurnOff) => {
                self.switch(false, cx);
            }
            None => {}
        }
    }

    /// ⌘K's "Ring light settings".
    pub fn request_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_requested = true;
        cx.notify();
    }

    pub fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    pub fn state(&self) -> &RingLightState {
        self.core.state()
    }

    pub fn settings(&self) -> &RingLightSettings {
        self.core.settings()
    }

    /// One press of the toggle by the streamer (the button, ⌘K, the
    /// shortcut, a remote key): the light is theirs, not auto-on's.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.read_screens_before_turning_on(cx);
        if self.core.toggle(Instant::now()) {
            self.auto_on.user_changed();
            self.changed(cx);
        }
    }

    /// On or off by the streamer (see [`Self::toggle`]).
    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.switch(on, cx) {
            self.auto_on.user_changed();
        }
    }

    /// On or off, whoever asked. Answers whether it changed.
    fn switch(&mut self, on: bool, cx: &mut Context<Self>) -> bool {
        if on {
            self.read_screens_before_turning_on(cx);
        }
        if self.core.set_on(on, Instant::now()) {
            self.changed(cx);
            true
        } else {
            false
        }
    }

    /// The main window is back (macOS's Dock): the light may be turned on
    /// again; it stays off until it is.
    pub fn main_window_shown(&mut self, cx: &mut Context<Self>) {
        self.core.main_window_shown();
        cx.notify();
    }

    /// Windows has no display observer yet (plan 263 R8): the screens are
    /// read again each time the light is turned on, so a monitor plugged in
    /// since is lit and listed. macOS and Linux follow their displays.
    fn read_screens_before_turning_on(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "windows")]
        if !self.core.state().is_on() {
            self.screens_changed(cx);
        }
        #[cfg(not(target_os = "windows"))]
        let _ = cx;
    }

    /// The main window closed: off, with its fade.
    pub fn main_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.core.main_window_closed() {
            self.changed(cx);
        }
    }

    /// New settings, saved on this device and applied at once.
    pub fn set_settings(&mut self, settings: RingLightSettings, cx: &mut Context<Self>) {
        if !self.core.set_settings(settings, Instant::now()) {
            return;
        }
        if let Err(error) =
            UiLocal::in_dir(&self.local_dir).set(UI_LOCAL_KEY, &self.core.settings().to_stored())
        {
            eprintln!("[videorc-app] ring light settings not saved: {error}");
        }
        self.changed(cx);
    }

    /// One setting changed through `update`.
    pub fn update_settings(
        &mut self,
        update: impl FnOnce(&mut RingLightSettings),
        cx: &mut Context<Self>,
    ) {
        let mut next = self.core.settings().clone();
        update(&mut next);
        self.set_settings(next, cx);
    }

    fn screens_changed(&mut self, cx: &mut Context<Self>) {
        self.core.screens_changed(Instant::now());
        // A screen that stayed may have moved or resized: re-frame it.
        self.changed(cx);
    }

    /// A new `preview.screen.status` or camera from the Studio.
    pub fn studio_changed(
        &mut self,
        capture: Option<Value>,
        camera_builtin: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.core.set_camera_builtin(camera_builtin);
        self.core.set_capture_status(capture);
        if self.core.settle_exclusion() {
            self.changed(cx);
        } else {
            cx.notify();
        }
    }

    /// The panel's number in Videorc's capture filter while it exists, out
    /// of it once it is gone (plan 263 R3).
    fn sync_filter(&self, cx: &mut App) {
        if exclusion_withheld() {
            crate::app::hide::HideFromStream::unregister_native(FILTER_KEY, cx);
            return;
        }
        match self.core.window_number() {
            Some(number) => {
                crate::app::hide::HideFromStream::register_native(
                    FILTER_KEY,
                    number,
                    WindowRole::RingLight,
                    cx,
                );
            }
            None => crate::app::hide::HideFromStream::unregister_native(FILTER_KEY, cx),
        }
    }

    /// After any change: the arming timer, the presenter, the filter, the
    /// views.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.arming = self.core.deadline().map(|deadline| {
            let wait = deadline.saturating_duration_since(Instant::now());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    if this.core.tick(Instant::now()) {
                        this.changed(cx);
                    }
                });
            })
        });
        if self.core.sync() {
            self.fade = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(FADE + Duration::from_millis(20))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.core.finish_hide();
                    this.sync_filter(cx);
                });
            }));
        }
        self.sync_filter(cx);
        // A capture that doesn't show this screen settles arming at once.
        if self.core.settle_exclusion() {
            self.core.sync();
            self.arming = None;
        }
        mirror_for_palette(self.core.state());
        cx.notify();
    }
}

pub struct RingLightGlobal {
    pub controller: Entity<RingLightController>,
    pub panels: ui::Panels,
}

impl Global for RingLightGlobal {}

/// What ⌘K reads (its rows are built without a GPUI context): off, on, or
/// unavailable, mirrored on every change.
static PALETTE_STATE: AtomicU8 = AtomicU8::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteState {
    Off,
    On,
    Unavailable,
}

fn mirror_for_palette(state: &RingLightState) {
    let value = match state {
        RingLightState::Unavailable { .. } => 2,
        state if state.is_on() => 1,
        _ => 0,
    };
    PALETTE_STATE.store(value, Ordering::Relaxed);
}

pub fn palette_state() -> PaletteState {
    match PALETTE_STATE.load(Ordering::Relaxed) {
        1 => PaletteState::On,
        2 => PaletteState::Unavailable,
        _ => PaletteState::Off,
    }
}

/// Sets the ring light up for the app's life; it starts off.
pub fn install(local_dir: PathBuf, cx: &mut App) -> Entity<RingLightController> {
    let presenter = platform_presenter(cx);
    let controller = cx.new(|cx| RingLightController::new(local_dir, presenter, cx));
    mirror_for_palette(controller.read(cx).state());
    let panels = ui::Panels::new(&controller, cx);
    cx.set_global(RingLightGlobal {
        controller: controller.clone(),
        panels,
    });
    controller
}

pub fn controller(cx: &App) -> Option<Entity<RingLightController>> {
    cx.try_global::<RingLightGlobal>()
        .map(|g| g.controller.clone())
}

/// The control under the Preview.
pub fn studio_control(cx: &App) -> Option<Entity<ui::RingLightPanel>> {
    cx.try_global::<RingLightGlobal>()
        .map(|g| g.panels.studio.clone())
}

/// The status bar chip (it draws nothing while the light is off).
pub fn status_chip(cx: &App) -> Option<Entity<ui::RingLightPanel>> {
    cx.try_global::<RingLightGlobal>()
        .map(|g| g.panels.status_bar.clone())
}

/// Plan 263 R5: the global shortcut's presses, from the core's runtime
/// (where `StudioActions` runs) to GPUI's.
static SHORTCUT_TOGGLES: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<()>> =
    std::sync::OnceLock::new();

/// The global shortcut fired: one toggle, through the flash limiter.
/// False before the ring light is installed.
pub fn request_toggle() -> bool {
    SHORTCUT_TOGGLES
        .get()
        .is_some_and(|toggles| toggles.send(()).is_ok())
}

/// Hands the shortcut's presses and the session's state to the controller.
pub fn follow_shortcut_and_session(
    controller: &Entity<RingLightController>,
    mut capture: tokio::sync::watch::Receiver<MainCaptureState>,
    cx: &mut App,
) {
    let (toggles, mut presses) = tokio::sync::mpsc::unbounded_channel();
    let _ = SHORTCUT_TOGGLES.set(toggles);
    let pressed = controller.downgrade();
    cx.spawn(async move |cx| {
        while presses.recv().await.is_some() {
            if pressed.update(cx, |this, cx| this.toggle(cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    let session = controller.downgrade();
    cx.spawn(async move |cx| {
        loop {
            let state = *capture.borrow_and_update();
            if session
                .update(cx, |this, cx| this.capture_state_changed(state, cx))
                .is_err()
            {
                break;
            }
            if capture.changed().await.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// ⌘K: on or off through the toggle's path.
pub fn set_on(on: bool, cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.set_on(on, cx));
    }
}

/// A remote key's refusal when it came inside the flash limit.
pub const PRESSED_TOO_FAST: &str = "Pressed too fast. Press again in a moment.";
/// A remote key's refusal with no screen connected.
pub const NO_SCREEN: &str = "There's no screen to light.";
/// A remote key's refusal while Videorc's main window is closed (Q2).
pub const WINDOW_CLOSED: &str = "Open Videorc's window to use the ring light.";

/// What a remote key asks for, from the state the light is in.
fn remote_wants(verb: RingLightVerb, on: bool) -> bool {
    match verb {
        RingLightVerb::On => true,
        RingLightVerb::Off => false,
        RingLightVerb::Toggle => !on,
    }
}

/// Plan 263 R7: a Stream Deck, phone or agent key, through the toggle's
/// own path (the flash limit included). Answers accepted, or why not; it
/// says nothing about the screens (the leak argument in
/// docs/remote-control.md).
pub fn remote(
    verb: RingLightVerb,
    cx: &mut App,
) -> videorc_app_core::studio::remote::IntentOutcome {
    use videorc_app_core::studio::remote::{accepted, copy, refused};
    let Some(controller) = controller(cx) else {
        return refused(copy::UNSUPPORTED);
    };
    controller.update(cx, |this, cx| {
        if let RingLightState::Unavailable { reason } = this.state() {
            return refused(reason.clone());
        }
        let want = remote_wants(verb, this.state().is_on());
        if want && !this.core.main_window_open() {
            return refused(WINDOW_CLOSED);
        }
        if this.state().is_on() != want {
            this.set_on(want, cx);
        }
        if this.state().is_on() == want {
            accepted()
        } else if want && this.core.target() == Target::NoScreens {
            refused(NO_SCREEN)
        } else {
            refused(PRESSED_TOO_FAST)
        }
    })
}

/// Plan 266 M5: an agent's Ring light settings (brightness in percent,
/// width in thousandths of the short side, warmth in kelvin), clamped to
/// the popover's ranges, saved and applied like the popover's own.
pub fn agent_settings(
    brightness_percent: Option<u32>,
    width_permille: Option<u32>,
    warmth_kelvin: Option<u32>,
    cx: &mut App,
) -> videorc_app_core::studio::remote::IntentOutcome {
    use videorc_app_core::studio::remote::{accepted, copy, refused};
    let Some(controller) = controller(cx) else {
        return refused(copy::UNSUPPORTED);
    };
    controller.update(cx, |this, cx| {
        if let RingLightState::Unavailable { reason } = this.state() {
            return refused(reason.clone());
        }
        let mut settings = this.core.settings().clone();
        if let Some(percent) = brightness_percent {
            settings.brightness = (percent.clamp(10, 100) as f32) / 100.0;
        }
        if let Some(permille) = width_permille {
            settings.width = (permille.clamp(20, 250) as f32) / 1000.0;
        }
        if let Some(kelvin) = warmth_kelvin {
            settings.warmth_kelvin = kelvin.clamp(2700, 6500);
        }
        this.set_settings(settings, cx);
        accepted()
    })
}

/// The main window is shown again (`ExitGuard::show_main_window`).
pub fn main_window_shown(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.main_window_shown(cx));
    }
}

/// ⌘K's "Ring light settings": the Studio's control opens its popover.
pub fn request_settings(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.request_settings(cx));
    }
}

/// The main window closed (`ExitGuard::close_main`): the light goes off.
pub fn main_window_closed(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.main_window_closed(cx));
    }
}

/// The app quits: the panel goes at once, with no fade.
pub fn quit(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| {
            this.core.close_now();
            this.sync_filter(cx);
        });
    }
}

/// What the light reads from the Studio: the running screen capture's
/// status (only the fields it decides by, so a frame count never wakes it)
/// and whether the Studio's camera is built in.
fn studio_view(
    telemetry: &videorc_app_core::studio::health::HealthTelemetry,
    snapshot: &videorc_app_core::StudioSnapshot,
) -> (Option<Value>, Option<bool>) {
    let capture = telemetry.preview_screen.as_ref().map(|status| {
        json!({
            "state": status.get("state"),
            "sourceKind": status.get("sourceKind"),
            "sourceId": status.get("sourceId"),
            "matchedProtectedWindowIds": status.get("matchedProtectedWindowIds"),
        })
    });
    let camera = snapshot.settings.capture.sources.camera_id.as_deref();
    let builtin = camera.and_then(|id| {
        snapshot
            .sources
            .devices
            .devices
            .iter()
            .find(|device| device.id == id)
            .and_then(|device| device.builtin)
    });
    (capture, builtin)
}

/// Follows the Studio (on the core's runtime) and hands each change to the
/// controller (on GPUI's).
pub fn follow_studio(
    controller: &Entity<RingLightController>,
    studio: Arc<AppStudio>,
    runtime: &tokio::runtime::Handle,
    cx: &mut App,
) {
    let (send, mut changes) = tokio::sync::mpsc::unbounded_channel();
    runtime.spawn(async move {
        let mut telemetry = studio.telemetry();
        let mut snapshots = studio.watch();
        let mut last = None;
        loop {
            let view = studio_view(
                &telemetry.borrow_and_update(),
                &snapshots.borrow_and_update(),
            );
            if last.as_ref() != Some(&view) {
                last = Some(view.clone());
                if send.send(view).is_err() {
                    break;
                }
            }
            tokio::select! {
                changed = telemetry.changed() => if changed.is_err() { break },
                changed = snapshots.changed() => if changed.is_err() { break },
            }
        }
    });
    let controller = controller.downgrade();
    cx.spawn(async move |cx| {
        while let Some((capture, builtin)) = changes.recv().await {
            if controller
                .update(cx, |this, cx| this.studio_changed(capture, builtin, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// `ring-light-state`.
pub fn smoke_state(cx: &App) -> Result<Value, String> {
    let controller = controller(cx).ok_or("The ring light is not installed.")?;
    Ok(controller.read(cx).core.snapshot())
}

/// The keys `ring-light-set` takes.
const SET_KEYS: &[&str] = &[
    "on",
    "marker",
    "capturable",
    "display",
    "brightness",
    "width",
    "warmthKelvin",
    "edges",
    "autoOnSession",
];

/// `ring-light-set`: settings through the popover's own path, then on or
/// off through the toggle's path. The presentation is the launch's and never
/// changes here: a smoke can't make the light visible. Answers
/// `ring-light-state`.
pub fn smoke_set(params: &Map<String, Value>, cx: &mut App) -> Result<Value, String> {
    if let Some(key) = params.keys().find(|key| !SET_KEYS.contains(&key.as_str())) {
        return Err(format!("ring-light-set: unknown parameter {key}."));
    }
    let controller = controller(cx).ok_or("The ring light is not installed.")?;
    let bool_param = |key: &str| -> Result<Option<bool>, String> {
        match params.get(key) {
            None => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(*value)),
            Some(_) => Err(format!("ring-light-set: {key} is true or false.")),
        }
    };
    let number_param = |key: &str| -> Result<Option<f64>, String> {
        match params.get(key) {
            None => Ok(None),
            Some(value) => value
                .as_f64()
                .map(Some)
                .ok_or_else(|| format!("ring-light-set: {key} is a number.")),
        }
    };
    let on = bool_param("on")?;
    let capturable = bool_param("capturable")?;
    let marker = bool_param("marker")?;
    if marker == Some(true) && !cfg!(debug_assertions) {
        return Err("ring-light-set: marker is a debug build's.".into());
    }
    let auto_on = bool_param("autoOnSession")?;
    let brightness = number_param("brightness")?;
    let width = number_param("width")?;
    let warmth = number_param("warmthKelvin")?;
    let display = match params.get("display") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(id)) => Some(Some(DisplayId::new(id.clone()))),
        Some(_) => return Err("ring-light-set: display is a screen id or null.".into()),
    };
    let edges = match params.get("edges") {
        None => None,
        Some(Value::Array(names)) => {
            let named = names
                .iter()
                .map(|name| name.as_str().and_then(Edge::from_id))
                .collect::<Option<Vec<Edge>>>()
                .ok_or("ring-light-set: edges are top, left, right or bottom.")?;
            let edges = Edges {
                top: named.contains(&Edge::Top),
                left: named.contains(&Edge::Left),
                right: named.contains(&Edge::Right),
                bottom: named.contains(&Edge::Bottom),
            };
            if edges.is_empty() {
                return Err("ring-light-set: at least one edge.".into());
            }
            Some(edges)
        }
        Some(_) => return Err("ring-light-set: edges is a list.".into()),
    };
    controller.update(cx, |this, cx| {
        this.update_settings(
            |settings| {
                if let Some(display) = display {
                    settings.display = display;
                }
                if let Some(value) = brightness {
                    settings.brightness = value as f32;
                }
                if let Some(value) = width {
                    settings.width = value as f32;
                }
                if let Some(value) = warmth {
                    settings.warmth_kelvin = value.round().clamp(0.0, 100_000.0) as u32;
                }
                if let Some(edges) = edges {
                    settings.edges = edges;
                }
                if let Some(value) = auto_on {
                    settings.auto_on_session = value;
                }
            },
            cx,
        );
        if let Some(capturable) = capturable {
            this.core.set_capturable(capturable);
        }
        if let Some(marker) = marker {
            this.core.set_marker(marker);
            this.changed(cx);
        }
        if let Some(on) = on {
            this.set_on(on, cx);
        }
    });
    smoke_state(cx)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// What the fake presenter was asked to do.
    #[derive(Debug, Default)]
    struct Calls {
        shown: Vec<(DisplayId, bool)>,
        fades: usize,
        hides: usize,
    }

    /// A presenter over a screen list the test changes.
    struct Fake {
        screens: Rc<RefCell<Vec<ScreenInfo>>>,
        current: Vec<ScreenInfo>,
        calls: Rc<RefCell<Calls>>,
        panel: bool,
    }

    impl Presenter for Fake {
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
        fn refresh_screens(&mut self) {
            self.current = self.screens.borrow().clone();
        }
        fn screens(&self) -> Vec<ScreenInfo> {
            self.current.clone()
        }
        fn show(&mut self, display: &DisplayId, _: &Look, lit: bool) -> Result<(), String> {
            self.panel = true;
            self.calls.borrow_mut().shown.push((display.clone(), lit));
            Ok(())
        }
        fn fade_out(&mut self) {
            self.calls.borrow_mut().fades += 1;
        }
        fn finish_hide(&mut self) {
            self.panel = false;
            self.calls.borrow_mut().hides += 1;
        }
        fn has_panel(&self) -> bool {
            self.panel
        }
        fn window_number(&self) -> Option<u32> {
            self.panel.then_some(42)
        }
        fn read_back(&self) -> Value {
            json!({ "windowNumber": 42 })
        }
    }

    fn screen(id: &str, builtin: bool, main: bool) -> ScreenInfo {
        ScreenInfo {
            id: DisplayId::new(id),
            name: format!("{id} display"),
            builtin,
            main,
            size: (1512.0, 982.0),
            scale: 2.0,
            headroom: 1.0,
        }
    }

    type Shared<T> = Rc<RefCell<T>>;

    fn core_with(
        screens: Vec<ScreenInfo>,
        settings: RingLightSettings,
    ) -> (Core, Shared<Vec<ScreenInfo>>, Shared<Calls>) {
        let list = Rc::new(RefCell::new(screens));
        let calls = Rc::new(RefCell::new(Calls::default()));
        let fake = Fake {
            screens: list.clone(),
            current: Vec::new(),
            calls: calls.clone(),
            panel: false,
        };
        (Core::new(settings, Box::new(fake)), list, calls)
    }

    #[test]
    fn a_screen_list_without_the_lit_display_is_lost_and_with_it_again_arming() {
        let pick = RingLightSettings {
            display: Some(DisplayId::new("studio")),
            ..RingLightSettings::default()
        };
        let (mut core, list, calls) = core_with(
            vec![screen("laptop", true, true), screen("studio", false, false)],
            pick,
        );
        let now = Instant::now();
        assert!(core.set_on(true, now));
        core.sync();
        assert_eq!(core.state().id(), "arming");
        assert_eq!(
            calls.borrow().shown.last(),
            Some(&(DisplayId::new("studio"), false)),
            "arming shows the panel clear"
        );
        assert!(core.exclusion(Exclusion::NotNeeded));
        core.sync();
        assert_eq!(
            calls.borrow().shown.last(),
            Some(&(DisplayId::new("studio"), true))
        );

        *list.borrow_mut() = vec![screen("laptop", true, true)];
        assert!(core.screens_changed(now));
        assert_eq!(
            core.state(),
            &RingLightState::Lost {
                display: DisplayId::new("studio")
            }
        );
        assert!(core.sync(), "the panel fades out while lost");
        core.finish_hide();
        assert!(!core.presenter.has_panel());

        *list.borrow_mut() = vec![screen("laptop", true, true), screen("studio", false, false)];
        let later = now + Duration::from_secs(10);
        assert!(core.screens_changed(later));
        assert_eq!(
            core.state(),
            &RingLightState::Arming {
                display: DisplayId::new("studio"),
                since: later
            }
        );
    }

    #[test]
    fn the_invisible_mode_shows_the_panel_with_its_light_clear() {
        let (mut core, _, calls) = core_with(
            vec![screen("laptop", true, true)],
            RingLightSettings::default(),
        );
        core.set_presentation(Presentation::Invisible);
        let now = Instant::now();
        core.set_on(true, now);
        core.tick(now + Duration::from_secs(2));
        assert!(core.state().lit());
        core.sync();
        assert_eq!(
            calls.borrow().shown.last(),
            Some(&(DisplayId::new("laptop"), false))
        );
        assert_eq!(core.snapshot()["lit"], json!(false));
        assert_eq!(core.snapshot()["showsInCapture"], json!(true));
    }

    #[test]
    fn closing_the_main_window_takes_the_panel_away() {
        let (mut core, _, calls) = core_with(
            vec![screen("laptop", true, true)],
            RingLightSettings::default(),
        );
        let now = Instant::now();
        core.set_on(true, now);
        core.sync();
        assert!(core.main_window_closed());
        assert!(core.sync());
        core.finish_hide();
        assert_eq!(calls.borrow().hides, 1);
        assert_eq!(core.snapshot()["panel"], Value::Null, "no panel");
        assert_eq!(core.snapshot()["state"], json!("off"));
    }

    #[test]
    fn a_hide_is_not_finished_once_it_is_shown_again() {
        let (mut core, _, calls) = core_with(
            vec![screen("laptop", true, true)],
            RingLightSettings::default(),
        );
        let now = Instant::now();
        core.set_on(true, now);
        core.sync();
        core.set_on(false, now + Duration::from_millis(10));
        assert!(core.sync());
        core.set_on(true, now + Duration::from_millis(20));
        core.sync();
        core.finish_hide();
        assert_eq!(calls.borrow().hides, 0);
    }

    #[test]
    fn picking_another_screen_while_on_arms_there() {
        let (mut core, _, _) = core_with(
            vec![screen("laptop", true, true), screen("studio", false, false)],
            RingLightSettings::default(),
        );
        let now = Instant::now();
        core.set_on(true, now);
        assert_eq!(core.state().display(), Some(&DisplayId::new("laptop")));
        let next = RingLightSettings {
            display: Some(DisplayId::new("studio")),
            ..core.settings().clone()
        };
        assert!(core.set_settings(next.clone(), now));
        assert_eq!(core.state().display(), Some(&DisplayId::new("studio")));
        assert!(!core.set_settings(next, now), "unchanged");
    }

    #[test]
    fn a_smoke_run_is_invisible_unless_its_launch_asks_and_a_shipped_app_ignores_both() {
        use Presentation::{Invisible, Visible};
        assert_eq!(Presentation::from_env(false, true, false), Invisible);
        assert_eq!(Presentation::from_env(false, true, true), Visible);
        assert_eq!(Presentation::from_env(false, false, false), Visible);
        assert_eq!(Presentation::from_env(false, false, true), Visible);
        for smoke_run in [false, true] {
            for visible in [false, true] {
                assert_eq!(Presentation::from_env(true, smoke_run, visible), Visible);
            }
        }
    }

    fn screen_status(source: &str, matched: Option<Vec<u32>>) -> Value {
        let mut status = json!({
            "state": "live",
            "sourceId": source,
            "sourceKind": if source.starts_with("window:") { "window" } else { "screen" },
        });
        if let Some(matched) = matched {
            status["matchedProtectedWindowIds"] = json!(matched);
        }
        status
    }

    #[test]
    fn the_capture_confirms_only_with_the_panel_in_its_matched_ids() {
        let light = Some("screen:screencapturekit:2");
        let ours = screen_status("screen:screencapturekit:2", Some(vec![5, 977]));
        assert_eq!(
            exclusion_from_capture(Some(&ours), light, Some(977)),
            Exclusion::Confirmed
        );
        let missed = screen_status("screen:screencapturekit:2", Some(vec![5]));
        assert_eq!(
            exclusion_from_capture(Some(&missed), light, Some(977)),
            Exclusion::Unconfirmed
        );
        let older_backend = screen_status("screen:screencapturekit:2", None);
        assert_eq!(
            exclusion_from_capture(Some(&older_backend), light, Some(977)),
            Exclusion::Unconfirmed,
            "a status without matched ids never confirms"
        );
        assert_eq!(
            exclusion_from_capture(Some(&ours), None, Some(977)),
            Exclusion::Confirmed,
            "an unnamed screen still needs the match"
        );
        assert_eq!(
            exclusion_from_capture(Some(&missed), None, Some(977)),
            Exclusion::Unconfirmed
        );
    }

    #[test]
    fn no_capture_of_the_lights_screen_needs_nothing() {
        let light = Some("screen:screencapturekit:2");
        assert_eq!(
            exclusion_from_capture(None, light, Some(1)),
            Exclusion::NotNeeded
        );
        let other = screen_status("screen:screencapturekit:1", Some(vec![]));
        assert_eq!(
            exclusion_from_capture(Some(&other), light, Some(1)),
            Exclusion::NotNeeded
        );
        let window = screen_status("window:screencapturekit:88", None);
        assert_eq!(
            exclusion_from_capture(Some(&window), light, Some(1)),
            Exclusion::NotNeeded
        );
        let stopped = json!({ "state": "source-missing", "sourceKind": "screen" });
        assert_eq!(
            exclusion_from_capture(Some(&stopped), light, Some(1)),
            Exclusion::NotNeeded
        );
    }

    #[test]
    fn a_capture_that_stops_holding_the_panel_puts_the_line_back() {
        let (mut core, _, _) = core_with(
            vec![screen("laptop", true, true)],
            RingLightSettings::default(),
        );
        let now = Instant::now();
        core.set_on(true, now);
        core.sync();
        // The fake presenter names no capture source: any screen capture
        // must match its number (42).
        core.set_capture_status(Some(screen_status(
            "screen:screencapturekit:1",
            Some(vec![42]),
        )));
        assert!(core.settle_exclusion());
        assert_eq!(core.snapshot()["exclusion"], json!("confirmed"));
        core.set_capture_status(Some(screen_status(
            "screen:screencapturekit:1",
            Some(vec![]),
        )));
        assert!(core.settle_exclusion());
        assert_eq!(core.snapshot()["showsInCapture"], json!(true));
        core.set_capture_status(None);
        assert!(core.settle_exclusion());
        assert_eq!(core.snapshot()["exclusion"], json!("not-needed"));
    }

    #[test]
    fn a_remote_key_wants_its_verb_or_the_other_state() {
        assert!(remote_wants(RingLightVerb::On, true));
        assert!(remote_wants(RingLightVerb::On, false));
        assert!(!remote_wants(RingLightVerb::Off, true));
        assert!(remote_wants(RingLightVerb::Toggle, false));
        assert!(!remote_wants(RingLightVerb::Toggle, true));
    }

    #[test]
    fn the_marker_is_the_ring_lights_smoke_colour() {
        let [red, green, blue] = marker_rgb();
        assert!((red - 224.0 / 255.0).abs() < 1e-6);
        assert!((green - 176.0 / 255.0).abs() < 1e-6);
        assert!((blue - 32.0 / 255.0).abs() < 1e-6);
    }

    /// A presenter that lists one screen and can never draw.
    struct Refusing {
        screens: Vec<ScreenInfo>,
        closed: Rc<RefCell<bool>>,
    }

    impl Presenter for Refusing {
        fn unavailable_reason(&self) -> Option<String> {
            None
        }
        fn refresh_screens(&mut self) {}
        fn screens(&self) -> Vec<ScreenInfo> {
            self.screens.clone()
        }
        fn show(&mut self, _: &DisplayId, _: &Look, _: bool) -> Result<(), String> {
            Err("The ring light's window was refused.".into())
        }
        fn fade_out(&mut self) {}
        fn finish_hide(&mut self) {}
        fn close_now(&mut self) {
            *self.closed.borrow_mut() = true;
        }
        fn has_panel(&self) -> bool {
            false
        }
        fn window_number(&self) -> Option<u32> {
            None
        }
        fn read_back(&self) -> Value {
            Value::Null
        }
    }

    /// Neon review 7: a panel that can't be drawn leaves the light off,
    /// never "on" with nothing on screen, and says why.
    #[test]
    fn a_presenter_that_cannot_draw_leaves_the_light_off() {
        let closed = Rc::new(RefCell::new(false));
        let mut core = Core::new(
            RingLightSettings::default(),
            Box::new(Refusing {
                screens: vec![screen("laptop", true, true)],
                closed: closed.clone(),
            }),
        );
        let now = Instant::now();
        assert!(core.set_on(true, now));
        core.sync();
        assert_eq!(core.state(), &RingLightState::Off);
        assert!(*closed.borrow(), "any half-made panel goes");
        assert!(!core.settle_exclusion());
        assert_eq!(core.snapshot()["state"], json!("off"));
        assert_eq!(
            core.snapshot()["lastError"],
            json!("The ring light's window was refused.")
        );
    }

    /// Neon review 3: closed, nothing turns it on until the window is back.
    #[test]
    fn a_closed_main_window_refuses_a_turn_on() {
        let (mut core, _, _) = core_with(
            vec![screen("laptop", true, true)],
            RingLightSettings::default(),
        );
        let now = Instant::now();
        core.main_window_closed();
        assert!(!core.set_on(true, now));
        assert!(!core.toggle(now));
        core.main_window_shown();
        assert!(core.set_on(true, now));
    }

    #[test]
    fn no_presenter_is_unavailable_with_its_reason() {
        let core = Core::new(
            RingLightSettings::default(),
            Box::new(Unsupported::new(UNAVAILABLE_ELSEWHERE)),
        );
        assert_eq!(
            core.state(),
            &RingLightState::Unavailable {
                reason: UNAVAILABLE_ELSEWHERE.into()
            }
        );
        assert_eq!(
            core.snapshot()["unavailableReason"],
            json!(UNAVAILABLE_ELSEWHERE)
        );
    }
}

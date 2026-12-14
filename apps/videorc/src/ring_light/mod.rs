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

// The control (R4), the shortcut and auto-on (R5) and the exclusion (R3)
// call the rest of the controller; until they land, parts of it are unused.
#![allow(dead_code)]

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde_json::{Map, Value, json};
use videorc_app_core::ring_light::settings::UI_LOCAL_KEY;
use videorc_app_core::ring_light::{
    DisplayId, Edge, Edges, Exclusion, FADE, Look, RingLight, RingLightSettings, RingLightState,
    ScreenInfo, Target, target_display,
};
use videorc_app_core::studio::ui_local::UiLocal;

/// The control's disabled reason where no presenter exists yet.
pub const UNAVAILABLE_ELSEWHERE: &str = "The ring light isn't available on this system yet.";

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
}

/// A platform without a presenter: the control is disabled with a reason.
pub struct Unsupported {
    reason: String,
}

impl Unsupported {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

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
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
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
}

impl Core {
    pub fn new(settings: RingLightSettings, mut presenter: Box<dyn Presenter>) -> Self {
        presenter.refresh_screens();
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

    pub fn presentation(&self) -> Presentation {
        self.presentation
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

    /// The screens changed: read them again and apply the display rules.
    pub fn screens_changed(&mut self, now: Instant) -> bool {
        self.presenter.refresh_screens();
        let screens = self.presenter.screens();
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
            match self.presenter.show(display, &Look::of(&self.settings), lit) {
                Ok(()) => self.last_error = None,
                Err(error) => self.last_error = Some(error),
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

    pub fn state(&self) -> &RingLightState {
        self.core.state()
    }

    pub fn settings(&self) -> &RingLightSettings {
        self.core.settings()
    }

    /// One press of the toggle (the button, ⌘K, the shortcut).
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.core.toggle(Instant::now()) {
            self.changed(cx);
        }
    }

    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.core.set_on(on, Instant::now()) {
            self.changed(cx);
        }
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

    pub fn set_camera_builtin(&mut self, builtin: Option<bool>, cx: &mut Context<Self>) {
        if self.core.camera_builtin() != builtin {
            self.core.set_camera_builtin(builtin);
            cx.notify();
        }
    }

    pub fn exclusion(&mut self, exclusion: Exclusion, cx: &mut Context<Self>) {
        if self.core.exclusion(exclusion) {
            self.changed(cx);
        }
    }

    fn screens_changed(&mut self, cx: &mut Context<Self>) {
        self.core.screens_changed(Instant::now());
        // A screen that stayed may have moved or resized: re-frame it.
        self.changed(cx);
    }

    /// After any change: the arming timer, the presenter, the views.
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
                let _ = this.update(cx, |this, _| this.core.finish_hide());
            }));
        }
        cx.notify();
    }
}

pub struct RingLightGlobal(pub Entity<RingLightController>);

impl Global for RingLightGlobal {}

/// Sets the ring light up for the app's life; it starts off.
pub fn install(local_dir: PathBuf, cx: &mut App) -> Entity<RingLightController> {
    let presenter = platform_presenter(cx);
    let controller = cx.new(|cx| RingLightController::new(local_dir, presenter, cx));
    cx.set_global(RingLightGlobal(controller.clone()));
    controller
}

pub fn controller(cx: &App) -> Option<Entity<RingLightController>> {
    cx.try_global::<RingLightGlobal>().map(|g| g.0.clone())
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
        controller.update(cx, |this, _| this.core.close_now());
    }
}

/// `ring-light-state`.
pub fn smoke_state(cx: &App) -> Result<Value, String> {
    let controller = controller(cx).ok_or("The ring light is not installed.")?;
    Ok(controller.read(cx).core.snapshot())
}

/// The keys `ring-light-set` takes.
const SET_KEYS: &[&str] = &[
    "on",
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
        }
    }

    type Screens = Rc<RefCell<Vec<ScreenInfo>>>;

    fn core_with(
        screens: Vec<ScreenInfo>,
        settings: RingLightSettings,
    ) -> (Core, Screens, Rc<RefCell<Calls>>) {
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

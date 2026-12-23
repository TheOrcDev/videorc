//! Blind spots (plan 283): the controller between the backend, which says
//! what the camera covers, the core's rules
//! (`videorc_app_core::blind_spots::Model`) and one platform's window.
//!
//! - **Fails closed.** The window lights only while the model says the running
//!   capture leaves it out, and every change goes through [`Controller::sync`].
//! - **Stays until it is turned off.** Not the recording, the page or the main
//!   window ends it: only the switch does (and the app quitting).
//! - **Costs nothing off, and next to nothing on.** Off: no window, no timer,
//!   and the backend is told to stop looking. On and unchanged: no timer and no
//!   redraw here; the backend looks and says nothing.
//! - The switch is remembered in `ui-local.json`, so what stays on until it is
//!   turned off is still on after a restart; it starts off.
//!
//! macOS and Windows; on Linux [`install`] sets nothing up, so there is no
//! control, no ⌘K row and no shortcut.

#[cfg(target_os = "macos")]
mod macos;
pub mod ui;
#[cfg(target_os = "windows")]
mod windows;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast::error::RecvError;
use videorc_app_core::blind_spots::model::{LOOK_LONG, LOOK_SHORT, WindowView};
use videorc_app_core::blind_spots::{
    BlindSpot, BlindSpotsStatus, CHANGED_EVENT, CaptureView, Model, UI_LOCAL_KEY, drawn_on,
    from_stored, parse_status, scene_shows_screen, stored,
};
use videorc_app_core::client::BackendEvent;
use videorc_app_core::desktop::capture_protection::WindowRole;
use videorc_app_core::desktop::permissions::PermissionPlatform;
use videorc_app_core::studio::backend::StudioBackend;
use videorc_app_core::studio::health::PREVIEW_SCREEN_STATUS_EVENT;
use videorc_app_core::studio::ui_local::UiLocal;
use videorc_app_core::{BackendClient, Studio};

use crate::app::hide::HideFromStream;

type AppStudio = Studio<BackendClient>;

/// The events this control listens to; `main.rs`'s include list takes them.
pub const EVENTS: [&str; 1] = [CHANGED_EVENT];
/// The capture filter's key for the outline's panel.
const FILTER_KEY: &str = "blind-spots";

/// Debug builds, `smoke:blind-spots-capture`: the outline as a solid block, so
/// a recording can be searched for it (thin lines blur away in H.264).
pub const MARKER_ENV: &str = "VIDEORC_BLIND_SPOTS_MARKER";
/// Debug builds, the same check: a window any capture can read, so that only
/// Videorc's own filter can keep it out.
#[cfg(target_os = "macos")]
pub const READABLE_ENV: &str = "VIDEORC_BLIND_SPOTS_READABLE";
/// Debug builds, its negative control: never named to the capture, and lit as
/// if it were. The check must find it then, or it proves nothing.
pub const NO_EXCLUSION_ENV: &str = "VIDEORC_BLIND_SPOTS_NO_EXCLUSION";
/// Debug builds, the same check: the app never says that its outline is dark,
/// so a session that has to wait for that word must refuse to start.
pub const NO_ANSWER_ENV: &str = "VIDEORC_BLIND_SPOTS_NO_ANSWER";
/// The launch env that lets a smoke run draw on the screen (attended only).
pub const VISIBLE_ENV: &str = "VIDEORC_BLIND_SPOTS_VISIBLE";
/// Debug builds: the control where no outline can be drawn, for checks of the
/// Studio's own UI.
pub const CONTROL_ENV: &str = "VIDEORC_BLIND_SPOTS_CONTROL";

fn set_in_env(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| value == "1")
}

fn debug_switch(name: &str) -> bool {
    cfg!(debug_assertions) && set_in_env(name)
}

/// What is drawn over a spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    Outline,
    /// The whole covered area in one colour ([`MARKER_ENV`]).
    Marker([f64; 3]),
}

fn marker_rgb() -> [f64; 3] {
    let hex = WindowRole::BlindSpots
        .smoke_marker()
        .trim_start_matches('#');
    [0, 2, 4].map(|at| {
        let channel = hex.get(at..at + 2).unwrap_or("00");
        f64::from(u8::from_str_radix(channel, 16).unwrap_or(0)) / 255.0
    })
}

/// One platform's window. Every call runs on the main thread.
pub trait Presenter {
    /// The window up (made on first use), over `spots`; its lines show only
    /// when `lit`. With no spots it is up too, clear: on a Mac it has to be in
    /// the capture's filter before a recording starts.
    fn show(&mut self, spots: &[BlindSpot], style: Style, lit: bool) -> Result<(), String>;
    /// The window goes.
    fn close(&mut self);
    fn window(&self) -> WindowView;
    /// The window's properties as the system reports them, for the smokes.
    fn read_back(&self) -> Value;
}

/// [`CONTROL_ENV`]: a window that never exists.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct NoWindow;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl Presenter for NoWindow {
    fn show(&mut self, _: &[BlindSpot], _: Style, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self) {}
    fn window(&self) -> WindowView {
        WindowView::default()
    }
    fn read_back(&self) -> Value {
        Value::Null
    }
}

fn platform_presenter() -> Option<Box<dyn Presenter>> {
    #[cfg(target_os = "macos")]
    {
        Some(Box::new(macos::MacPresenter::new(debug_switch(
            READABLE_ENV,
        ))))
    }
    #[cfg(target_os = "windows")]
    {
        Some(Box::new(windows::WinPresenter::new(!debug_switch(
            NO_EXCLUSION_ENV,
        ))))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        debug_switch(CONTROL_ENV).then(|| Box::new(NoWindow) as Box<dyn Presenter>)
    }
}

/// Whether this computer can draw the outline (the shortcut asks too).
pub fn supported() -> bool {
    drawn_on(PermissionPlatform::current().as_str()) || debug_switch(CONTROL_ENV)
}

/// The model and its window without GPUI, so the order of things is tested
/// with a fake window.
struct Core {
    model: Model,
    presenter: Box<dyn Presenter>,
    style: Style,
    /// A smoke run draws nothing unless its launch asks for it.
    invisible: bool,
    /// [`NO_EXCLUSION_ENV`].
    exclusion_withheld: bool,
    /// [`NO_ANSWER_ENV`].
    answer_withheld: bool,
    lit: bool,
    follow: bool,
    /// A session's hold this outline is dark for: the backend waits to hear.
    cleared: Option<u32>,
    last_error: Option<String>,
}

impl Core {
    fn new(on: bool, presenter: Box<dyn Presenter>) -> Self {
        Self {
            model: Model::new(on),
            presenter,
            style: Style::Outline,
            invisible: false,
            exclusion_withheld: false,
            answer_withheld: false,
            lit: false,
            follow: false,
            cleared: None,
            last_error: None,
        }
    }

    /// Brings the window in line with the model; the filter entry it should
    /// have. A new window's number is told before anything lights: the plan is
    /// made from the window as it was, and made again with the new one.
    fn sync(&mut self, now: Instant) -> Option<u32> {
        let number = self.bring_in_line(now);
        // Only now is it dark: `lit` can't be true under a hold.
        let dark = !self.lit && !self.answer_withheld;
        self.cleared = self.model.status().hold.filter(|_| dark);
        number
    }

    fn bring_in_line(&mut self, now: Instant) -> Option<u32> {
        for _ in 0..2 {
            let before = self.window_view();
            self.model.set_window(before);
            let plan = self.model.plan(now);
            self.follow = plan.up;
            self.lit = plan.lit;
            if !plan.up {
                self.presenter.close();
                self.last_error = None;
                return None;
            }
            let lit = plan.lit && !self.invisible;
            match self.presenter.show(&plan.spots, self.style, lit) {
                Ok(()) => self.last_error = None,
                Err(error) => {
                    self.presenter.close();
                    self.lit = false;
                    self.last_error = Some(error);
                    return None;
                }
            }
            if self.window_view() == before {
                break;
            }
        }
        self.presenter.window().number
    }

    fn window_view(&self) -> WindowView {
        let window = self.presenter.window();
        WindowView {
            hidden_by_system: window.hidden_by_system || self.exclusion_withheld,
            ..window
        }
    }

    fn quit(&mut self) {
        self.model.set_on(false);
        self.lit = false;
        self.follow = false;
        self.presenter.close();
    }

    fn snapshot(&self) -> Value {
        json!({
            "on": self.model.is_on(),
            "lit": self.lit && !self.invisible,
            "wouldBeLit": self.lit,
            "following": self.follow,
            "marker": self.style != Style::Outline,
            "invisible": self.invisible,
            "exclusionWithheld": self.exclusion_withheld,
            "capture": {
                "live": self.model.capture().live,
                "sourceId": self.model.capture().source_id,
                "leftOut": self.model.capture().left_out,
            },
            "canLook": self.model.can_look(),
            "cleared": self.cleared,
            "status": self.model.status(),
            "line": videorc_app_core::blind_spots::copy::status_line(&self.model, self.lit),
            "window": self.presenter.read_back(),
            "lastError": self.last_error,
        })
    }
}

pub struct Controller {
    core: Core,
    /// ⌘K's "Blind spots settings": the Studio's control opens its popover.
    settings_requested: bool,
    local_dir: PathBuf,
    /// What the backend was last asked for; its own task sends it, so the
    /// last word always wins.
    follow: tokio::sync::watch::Sender<bool>,
    /// The hold the backend is told is clear, the same way.
    cleared: tokio::sync::watch::Sender<Option<u32>>,
    timer: Option<Task<()>>,
}

impl Controller {
    pub fn model(&self) -> &Model {
        &self.core.model
    }

    pub fn is_lit(&self) -> bool {
        self.core.lit
    }

    pub fn set_on(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.core.model.is_on() == on {
            return;
        }
        self.core.model.set_on(on);
        if let Err(error) = UiLocal::in_dir(&self.local_dir).set(UI_LOCAL_KEY, stored(on)) {
            eprintln!("[videorc-app] Blind spots switch not saved: {error}");
        }
        self.sync(cx);
    }

    /// Shows it for `time`; what is turned on stays on after it.
    pub fn look(&mut self, time: Duration, cx: &mut Context<Self>) {
        self.core.model.look(time, Instant::now());
        self.sync(cx);
    }

    fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    fn heard(&mut self, news: News, cx: &mut Context<Self>) {
        match news {
            News::Capture(capture) => self.core.model.set_capture(capture),
            News::Status(status) => self.core.model.set_status(status),
            News::SceneShowsScreen(shows) => self.core.model.set_scene_shows_screen(shows),
            News::Look => self.core.model.look(LOOK_SHORT, Instant::now()),
        }
        self.sync(cx);
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let number = self.core.sync(now);
        match number.filter(|_| !self.core.exclusion_withheld) {
            Some(number) => {
                HideFromStream::register_native(FILTER_KEY, number, WindowRole::BlindSpots, cx);
            }
            None => HideFromStream::unregister_native(FILTER_KEY, cx),
        }
        let follow = self.core.follow;
        self.follow.send_if_modified(|last| {
            let changed = *last != follow;
            *last = follow;
            changed
        });
        let cleared = self.core.cleared;
        self.cleared.send_if_modified(|last| {
            let changed = *last != cleared;
            *last = cleared;
            changed
        });
        self.timer = self.core.model.deadline(now).map(|deadline| {
            let wait = deadline.saturating_duration_since(now);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| this.sync(cx));
            })
        });
        PALETTE_ON.store(1 + u8::from(self.core.model.is_on()), Ordering::Relaxed);
        cx.notify();
    }
}

struct BlindSpotsGlobal {
    controller: Entity<Controller>,
    studio: Entity<ui::Panel>,
}

impl Global for BlindSpotsGlobal {}

/// What ⌘K reads (its rows are built without a GPUI context): 0 not on this
/// computer, 1 off, 2 on.
static PALETTE_ON: AtomicU8 = AtomicU8::new(0);

/// Whether the switch is on; `None` where there is none.
pub fn palette_state() -> Option<bool> {
    match PALETTE_ON.load(Ordering::Relaxed) {
        0 => None,
        value => Some(value == 2),
    }
}

/// What the controller hears from the core's runtime.
enum News {
    Capture(CaptureView),
    Status(BlindSpotsStatus),
    /// Whether the scene on stream shows a screen or a window.
    SceneShowsScreen(bool),
    Look,
}

type NewsSender = tokio::sync::mpsc::UnboundedSender<News>;

/// The shortcut's presses, from the core's runtime to GPUI's.
static LOOKS: std::sync::OnceLock<NewsSender> = std::sync::OnceLock::new();

/// The global shortcut fired. False where there is no outline.
pub fn request_look() -> bool {
    LOOKS
        .get()
        .is_some_and(|looks| looks.send(News::Look).is_ok())
}

/// Sets Blind spots up for the app's life, where the outline can be drawn.
pub fn install(
    local_dir: PathBuf,
    studio: Arc<AppStudio>,
    runtime: &tokio::runtime::Handle,
    cx: &mut App,
) {
    let Some(presenter) = platform_presenter() else {
        return;
    };
    let on = from_stored(UiLocal::in_dir(&local_dir).get(UI_LOCAL_KEY));
    let mut core = Core::new(on, presenter);
    core.invisible = !crate::smoke::shell::packaged()
        && set_in_env(videorc_app_core::smoke::fixture_devices::SMOKE_RUN_ENV)
        && !set_in_env(VISIBLE_ENV);
    core.exclusion_withheld = debug_switch(NO_EXCLUSION_ENV);
    core.answer_withheld = debug_switch(NO_ANSWER_ENV);
    if debug_switch(MARKER_ENV) {
        core.style = Style::Marker(marker_rgb());
    }
    let (follow, wanted) = tokio::sync::watch::channel(false);
    let (cleared, clear) = tokio::sync::watch::channel(None);
    let controller = cx.new(|_| Controller {
        core,
        settings_requested: false,
        local_dir,
        follow,
        cleared,
        timer: None,
    });
    let panel = cx.new(|cx| ui::Panel::new(controller.clone(), cx));
    cx.set_global(BlindSpotsGlobal {
        controller: controller.clone(),
        studio: panel,
    });
    PALETTE_ON.store(1 + u8::from(on), Ordering::Relaxed);

    let (news, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let _ = LOOKS.set(news.clone());
    runtime.spawn(answer_holds(studio.clone(), clear));
    runtime.spawn(follow_scene(studio.clone(), news.clone()));
    runtime.spawn(follow_backend(studio, wanted, news));
    let controller = controller.downgrade();
    cx.spawn(async move |cx| {
        while let Some(news) = heard.recv().await {
            if controller
                .update(cx, |this, cx| this.heard(news, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// Tells the backend each time the outline went dark for a session's own grab
/// of the screen, which waits for it. A task of its own: nothing else that is
/// asked of the backend may hold that word up.
async fn answer_holds(
    studio: Arc<AppStudio>,
    mut clear: tokio::sync::watch::Receiver<Option<u32>>,
) {
    while clear.changed().await.is_ok() {
        let hold = *clear.borrow_and_update();
        if let Some(hold) = hold
            && let Err(error) = studio.blind_spots_cleared(hold).await
        {
            eprintln!("[videorc-app] Blind spots: {error}");
        }
    }
}

/// Says whether the scene on stream shows a screen, each time that changes.
async fn follow_scene(studio: Arc<AppStudio>, news: NewsSender) {
    let mut snapshots = studio.watch();
    let mut last = None;
    loop {
        let shows = scene_shows_screen(&snapshots.borrow_and_update().settings.capture_doc);
        if last != Some(shows) {
            last = Some(shows);
            if news.send(News::SceneShowsScreen(shows)).is_err() {
                break;
            }
        }
        if snapshots.changed().await.is_err() {
            break;
        }
    }
}

/// What one backend event means here.
#[derive(Debug, PartialEq)]
enum Heard {
    Status(BlindSpotsStatus),
    Capture(CaptureView),
    /// The backend is gone: nothing it said holds any more.
    Gone,
    /// A new backend, or events were lost: the same, and ask again.
    AskAgain,
    Nothing,
}

fn read_event(event: Result<BackendEvent, RecvError>) -> Option<Heard> {
    Some(match event {
        Ok(BackendEvent::Untyped { event, payload }) if event == CHANGED_EVENT => {
            parse_status(&payload).map_or(Heard::Nothing, Heard::Status)
        }
        Ok(BackendEvent::Untyped { event, payload }) if event == PREVIEW_SCREEN_STATUS_EVENT => {
            Heard::Capture(CaptureView::of(Some(&payload)))
        }
        Ok(BackendEvent::ConnectionClosed { .. }) => Heard::Gone,
        Ok(
            BackendEvent::Ready(_)
            | BackendEvent::EventsLagged(_)
            | BackendEvent::ClientLagged { .. },
        )
        | Err(RecvError::Lagged(_)) => Heard::AskAgain,
        Ok(_) => Heard::Nothing,
        Err(RecvError::Closed) => return None,
    })
}

/// Tells the backend whether to look, and hands on what it finds and what the
/// running screen capture leaves out. Both come from the one stream of events,
/// in their order: the Studio's own telemetry keeps the last status of a
/// backend that is gone, which would vouch for a capture that no longer runs.
async fn follow_backend(
    studio: Arc<AppStudio>,
    mut wanted: tokio::sync::watch::Receiver<bool>,
    news: NewsSender,
) {
    let mut events = studio.backend().subscribe();
    let mut capture = CaptureView::default();
    let mut heard = Heard::AskAgain;
    loop {
        let mut ask = false;
        let mut seen = None;
        match heard {
            Heard::Status(status) => {
                if *wanted.borrow() {
                    let _ = news.send(News::Status(status));
                }
            }
            Heard::Capture(view) => seen = Some(view),
            Heard::Gone | Heard::AskAgain => {
                ask = heard == Heard::AskAgain;
                capture = CaptureView::default();
                let _ = news.send(News::Capture(capture.clone()));
                let _ = news.send(News::Status(BlindSpotsStatus::default()));
                if ask {
                    let status = studio
                        .backend()
                        .telemetry_read(PREVIEW_SCREEN_STATUS_EVENT)
                        .await;
                    seen = status.ok().map(|status| CaptureView::of(Some(&status)));
                }
            }
            Heard::Nothing => {}
        }
        // The status repeats with every frame count; only a fact counts.
        if let Some(view) = seen.filter(|view| *view != capture) {
            capture = view;
            let _ = news.send(News::Capture(capture.clone()));
        }
        if ask && *wanted.borrow() {
            follow(&studio, true, &news).await;
        }
        heard = tokio::select! {
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
                let want = *wanted.borrow_and_update();
                follow(&studio, want, &news).await;
                Heard::Nothing
            }
            event = events.recv() => match read_event(event) {
                Some(heard) => heard,
                None => break,
            },
        };
    }
}

async fn follow(studio: &AppStudio, want: bool, news: &NewsSender) {
    match studio.set_blind_spots(want).await {
        Ok(status) if want => {
            let _ = news.send(News::Status(status));
        }
        Ok(_) => {}
        // Not reachable now: a new backend says Ready, and is told then.
        Err(error) => eprintln!("[videorc-app] Blind spots: {error}"),
    }
}

fn controller(cx: &App) -> Option<Entity<Controller>> {
    cx.try_global::<BlindSpotsGlobal>()
        .map(|global| global.controller.clone())
}

/// The control under the Preview; none where there is no outline.
pub fn studio_control(cx: &App) -> Option<Entity<ui::Panel>> {
    cx.try_global::<BlindSpotsGlobal>()
        .map(|global| global.studio.clone())
}

/// ⌘K: on or off.
pub fn set_on(on: bool, cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.set_on(on, cx));
    }
}

/// ⌘K's "Show blind spots for 10 seconds", and for 3.
pub fn look(time: Duration, cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| this.look(time, cx));
    }
}

/// ⌘K's "Blind spots settings".
pub fn request_settings(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, cx| {
            this.settings_requested = true;
            cx.notify();
        });
    }
}

/// The app quits: the window goes at once. The switch stays as it was.
pub fn quit(cx: &mut App) {
    if let Some(controller) = controller(cx) {
        controller.update(cx, |this, _| {
            this.timer = None;
            this.core.quit();
        });
    }
}

const NOT_HERE: &str = "Blind spots is not installed.";

/// `blind-spots-state`.
pub fn smoke_state(cx: &App) -> Result<Value, String> {
    let controller = controller(cx).ok_or(NOT_HERE)?;
    Ok(controller.read(cx).core.snapshot())
}

/// `blind-spots-set`: `on` through the switch's own path, `look3` and `look10`
/// through the buttons'. It never makes a smoke's outline visible.
pub fn smoke_set(params: &Map<String, Value>, cx: &mut App) -> Result<Value, String> {
    let controller = controller(cx).ok_or(NOT_HERE)?;
    for (key, value) in params {
        let value = value
            .as_bool()
            .ok_or_else(|| format!("blind-spots-set: {key} is true or false."))?;
        controller.update(cx, |this, cx| match key.as_str() {
            "on" => {
                this.set_on(value, cx);
                Ok(())
            }
            "look3" | "look10" => {
                if value {
                    let long = key == "look10";
                    this.look(if long { LOOK_LONG } else { LOOK_SHORT }, cx);
                }
                Ok(())
            }
            _ => Err(format!("blind-spots-set: unknown parameter {key}.")),
        })?;
    }
    smoke_state(cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use videorc_app_core::blind_spots::model::SETTLE;
    use videorc_app_core::blind_spots::{BlindSpotRect, BlindSpotShape};

    const SCREEN: &str = "screen:screencapturekit:1";

    #[derive(Default)]
    struct Window {
        number: Option<u32>,
        next: u32,
        lit: bool,
        /// Each `show`: whether it was lit, and the window's number then.
        shown: Vec<(bool, Option<u32>)>,
        fails: bool,
    }

    struct Fake(Rc<RefCell<Window>>);

    impl Presenter for Fake {
        fn show(&mut self, _: &[BlindSpot], _: Style, lit: bool) -> Result<(), String> {
            let mut window = self.0.borrow_mut();
            if window.fails {
                return Err("refused".into());
            }
            let before = window.number;
            window.shown.push((lit, before));
            window.lit = lit;
            if window.number.is_none() {
                window.next += 1;
                window.number = Some(window.next);
            }
            Ok(())
        }
        fn close(&mut self) {
            let mut window = self.0.borrow_mut();
            window.number = None;
            window.lit = false;
        }
        fn window(&self) -> WindowView {
            WindowView {
                number: self.0.borrow().number,
                hidden_by_system: false,
            }
        }
        fn read_back(&self) -> Value {
            Value::Null
        }
    }

    fn capture(left_out: &[u32]) -> CaptureView {
        CaptureView {
            live: true,
            source_id: Some(SCREEN.into()),
            one_window: false,
            left_out: left_out.to_vec(),
        }
    }

    fn turned_on() -> (Core, Rc<RefCell<Window>>) {
        let window = Rc::new(RefCell::new(Window::default()));
        let mut core = Core::new(true, Box::new(Fake(window.clone())));
        let rect = BlindSpotRect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        };
        core.model.set_capture(capture(&[]));
        core.model.set_status(BlindSpotsStatus {
            enabled: true,
            source_id: Some(SCREEN.into()),
            spots: vec![BlindSpot {
                frame: rect,
                covered: rect,
                shape: BlindSpotShape::Circle,
            }],
            hold: None,
        });
        (core, window)
    }

    #[test]
    fn a_new_window_is_named_to_the_capture_before_it_lights() {
        let now = Instant::now();
        let (mut core, window) = turned_on();
        assert_eq!(core.sync(now), Some(1), "its number, for the filter");
        assert!(!window.borrow().lit);
        core.sync(now + Duration::from_secs(5));
        assert!(!window.borrow().lit, "never while the filter lacks it");
        core.model.set_capture(capture(&[1]));
        let taken = now + Duration::from_secs(6);
        core.sync(taken);
        assert!(!window.borrow().lit, "not yet settled");
        core.sync(taken + SETTLE);
        assert!(window.borrow().lit);
        assert!(
            window
                .borrow()
                .shown
                .iter()
                .all(|(lit, number)| !lit || number.is_some()),
            "a window without a number was lit"
        );
    }

    /// Neon's review: the old backend's word must not light the outline over
    /// the new one's capture.
    #[test]
    fn a_backend_that_goes_takes_its_word_with_it() {
        let closed = BackendEvent::ConnectionClosed {
            reason: "gone".into(),
        };
        assert_eq!(read_event(Ok(closed)), Some(Heard::Gone));
        assert_eq!(
            read_event(Ok(BackendEvent::ClientLagged { skipped: 3 })),
            Some(Heard::AskAgain)
        );
        assert_eq!(read_event(Err(RecvError::Lagged(3))), Some(Heard::AskAgain));
        assert_eq!(read_event(Err(RecvError::Closed)), None);
        let status = json!({
            "state": "live", "sourceKind": "screen", "sourceId": SCREEN,
            "matchedProtectedWindowIds": [1],
        });
        let heard = read_event(Ok(BackendEvent::Untyped {
            event: PREVIEW_SCREEN_STATUS_EVENT.into(),
            payload: status,
        }));
        assert_eq!(heard, Some(Heard::Capture(capture(&[1]))));

        // What `Gone` hands on, then the new backend's spots and no capture.
        let now = Instant::now();
        let (mut core, window) = turned_on();
        core.sync(now);
        core.model.set_capture(capture(&[1]));
        core.sync(now);
        core.sync(now + SETTLE);
        assert!(window.borrow().lit);
        let spots = core.model.status().clone();
        core.model.set_capture(CaptureView::default());
        core.model.set_status(BlindSpotsStatus::default());
        core.sync(now + SETTLE);
        core.model.set_status(spots);
        core.sync(now + Duration::from_secs(9));
        assert!(!window.borrow().lit);
    }

    /// Before Record, with no camera over the screen yet: the window is up
    /// and named, so nothing joins the filter mid-recording.
    #[test]
    fn the_window_is_up_before_anything_is_covered() {
        let window = Rc::new(RefCell::new(Window::default()));
        let mut core = Core::new(true, Box::new(Fake(window.clone())));
        assert_eq!(core.sync(Instant::now()), Some(1));
        assert!(!window.borrow().lit);
    }

    #[test]
    fn losing_the_filter_darkens_it_and_keeps_the_window() {
        let now = Instant::now();
        let (mut core, window) = turned_on();
        core.sync(now);
        core.model.set_capture(capture(&[1]));
        core.sync(now);
        core.sync(now + SETTLE);
        assert!(window.borrow().lit);
        core.model.set_capture(capture(&[]));
        assert_eq!(core.sync(now + SETTLE), Some(1), "still asked for");
        assert!(!window.borrow().lit);
    }

    /// FFmpeg's own grab of the screen waits for this word: it is given only
    /// for a dark outline, and once for each hold.
    #[test]
    fn a_hold_is_answered_only_once_the_outline_is_dark() {
        let now = Instant::now();
        let (mut core, window) = turned_on();
        core.sync(now);
        core.model.set_capture(capture(&[1]));
        core.sync(now);
        core.sync(now + SETTLE);
        assert!(window.borrow().lit);
        assert_eq!(core.cleared, None);
        let spots = core.model.status().clone();
        core.model.set_status(BlindSpotsStatus {
            hold: Some(7),
            ..spots.clone()
        });
        core.sync(now + SETTLE);
        assert!(!window.borrow().lit);
        assert_eq!(core.cleared, Some(7));
        core.answer_withheld = true;
        core.sync(now + SETTLE);
        assert_eq!(core.cleared, None);
        core.answer_withheld = false;
        core.model.set_status(spots);
        core.sync(now + SETTLE);
        assert!(window.borrow().lit, "back when the session is over");
        assert_eq!(core.cleared, None);
    }

    #[test]
    fn off_and_quit_leave_no_window() {
        let now = Instant::now();
        let (mut core, window) = turned_on();
        core.sync(now);
        core.model.set_on(false);
        assert_eq!(core.sync(now), None);
        assert_eq!(window.borrow().number, None);
        assert!(!core.follow, "the backend is told to stop");
        core.model.set_on(true);
        let (mut core, window) = turned_on();
        core.sync(now);
        core.quit();
        assert_eq!(window.borrow().number, None);
    }

    #[test]
    fn a_smoke_run_never_lights_the_screen_unasked() {
        let now = Instant::now();
        let (mut core, window) = turned_on();
        core.invisible = true;
        core.sync(now);
        core.model.set_capture(capture(&[1]));
        core.sync(now);
        core.sync(now + SETTLE);
        assert!(core.lit && !window.borrow().lit);
        assert_eq!(core.snapshot()["lit"], json!(false));
        assert_eq!(core.snapshot()["wouldBeLit"], json!(true));
    }

    #[test]
    fn a_refused_window_is_no_window() {
        let (mut core, window) = turned_on();
        window.borrow_mut().fails = true;
        assert_eq!(core.sync(Instant::now()), None);
        assert!(!core.lit);
        assert_eq!(core.last_error.as_deref(), Some("refused"));
    }

    #[test]
    fn the_marker_is_the_roles_own_colour() {
        let [red, green, blue] = marker_rgb().map(|channel| (channel * 255.0).round() as u8);
        assert_eq!(
            format!("#{red:02x}{green:02x}{blue:02x}"),
            WindowRole::BlindSpots.smoke_marker()
        );
    }
}

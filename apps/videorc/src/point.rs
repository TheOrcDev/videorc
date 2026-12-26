//! Point's control (plan 274 S2): one controller, drawn in three places, like
//! Focus zoom's (`focus_zoom.rs`).
//!
//! - **Under the Preview** ([`Placement::Studio`]): the Point toggle (on the
//!   chrome plate while on) and a caret, "Point settings", that opens a
//!   320 px popover: the honest lines (why a mark can't show, why saying it
//!   can't work, with "View Premium" for Premium), Look, Hold, Listen for and
//!   "What you can say".
//! - **Under that row** ([`Placement::UnderStage`]): the private line on why
//!   a name marked nothing, for a few seconds (never on stream, no toast).
//! - **In the status bar** ([`Placement::StatusBar`]): "Pointing", only while
//!   a mark is up; a click takes the mark away.
//!
//! The backend holds the state; the controller shows what its
//! `point.changed` events say. The Preview is the confirmation, so nothing
//! toasts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Render, Role,
    Styled, Subscription, Task, Window, div, prelude::*, px, relative,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;
use videorc_app_core::client::BackendEvent;
use videorc_app_core::studio::point::{
    CHANGED_EVENT, CHIP_LABEL, HAND_OVER_RETRY, HOLD_LABEL, HOLDS_MS, LISTEN_LABEL, LOOK_LABEL,
    LOOKS, Missed, NAME, NAMES_LATER_LINE, NAMES_MODEL, NOT_FOUND_EVENT, PointListen, PointLook,
    PointPrefs, PointStatus, SAY_EXAMPLES, SAY_LABEL, SETTINGS_LABEL, TOGGLE_LABEL, VIEW_PREMIUM,
    ends_missed, hold_label, look_label, names_available, names_download, names_model_line,
    needs_premium, parse_missed, parse_status, status_lines, tooltip_words,
};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::popover::Popover;
use videorc_kit::status_bar_action::StatusBarAction;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};
use videorc_kit::tokens::text;
use videorc_protocol::ModelRow;

type AppStudio = Studio<BackendClient>;

/// The events this control listens to; `main.rs`'s include list takes them.
pub const EVENTS: [&str; 2] = [CHANGED_EVENT, NOT_FOUND_EVENT];
/// Already on the include list for the Studio's Hide screen.
const SCREEN_PRIVACY_CHANGED: &str = "screen.privacy.changed";
/// Where "View Premium" goes (as the Avatar page's gate).
const PREMIUM_URL: &str = "https://videorc.com/premium";

/// How long the backend has to take a switch-off before the button shows that
/// Point is still on: until the first retry.
const SWITCH_TIME: Duration = HAND_OVER_RETRY;

/// What the controller hears from the core's runtime.
enum Change {
    Status(Option<PointStatus>),
    Prefs(PointPrefs),
    Missed(Missed),
    /// Linux: what names are read with, and whether it is here.
    Model(Option<ModelRow>),
}

pub struct PointController {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    /// Asks for the settings to be handed to the backend.
    hand_over: Arc<Notify>,
    status: Option<PointStatus>,
    prefs: PointPrefs,
    /// Point was switched on or off less than [`SWITCH_TIME`] ago.
    switching: Option<Task<()>>,
    /// The private line on why a name marked nothing, and when it goes.
    missed: Option<(Missed, Instant)>,
    model: Option<ModelRow>,
    /// ⌘K's "Point settings" asks the Studio's control to open.
    settings_requested: bool,
}

impl PointController {
    pub fn status(&self) -> Option<&PointStatus> {
        self.status.as_ref()
    }

    pub fn prefs(&self) -> PointPrefs {
        self.prefs
    }

    /// Whether the button reads on: the backend has Point on, or was asked to
    /// and still will be, until it does (Neon review). So a click on a
    /// button that reads on always asks for off, a refused off and a slow on
    /// alike. For a moment after a click it is the click alone, so a second
    /// one undoes the first however slow the backend is.
    fn on(&self) -> bool {
        let backend_on = self.status.as_ref().is_some_and(|status| status.enabled);
        self.prefs.enabled || (self.switching.is_none() && backend_on)
    }

    /// The button: from what it shows now, not from what it last drew.
    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_enabled(!self.on(), cx);
    }

    fn marking(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.marking)
    }

    fn available(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.available)
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let prefs = PointPrefs {
            enabled,
            ..self.prefs
        };
        self.set_prefs(prefs, cx);
    }

    pub fn set_prefs(&mut self, prefs: PointPrefs, cx: &mut Context<Self>) {
        // Kept here, not in a task: a later click must never be overtaken by
        // an earlier one. It asks for the hand-over too, whatever the save
        // answers.
        if let Err(error) = self.studio.keep_point_prefs(prefs, &self.hand_over) {
            eprintln!("[videorc-app] Point settings: {error}");
        }
        // What is kept, also when these were refused.
        let was = self.prefs.enabled;
        self.keep_prefs(self.studio.point_prefs());
        if self.prefs.enabled != was {
            self.switching = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SWITCH_TIME).await;
                let _ = this.update(cx, |this, cx| {
                    this.switching = None;
                    mirror_for_palette(this);
                    cx.notify();
                });
            }));
        }
        mirror_for_palette(self);
        cx.notify();
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.flush_settings().await {
                eprintln!("[videorc-app] Point settings: {error}");
            }
        });
    }

    /// With names off, the private line about one goes too.
    fn keep_prefs(&mut self, prefs: PointPrefs) {
        self.prefs = prefs;
        if !prefs.wants_names() {
            self.missed = None;
        }
    }

    /// Downloads what names are read with; its line shows how it goes.
    fn download_names_model(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.ensure_model(NAMES_MODEL).await {
                eprintln!("[videorc-app] Point names: {error}");
            }
        });
    }

    fn clear(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.clear_point().await {
                eprintln!("[videorc-app] Point clear: {error}");
            }
        });
    }

    fn point_here(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.point_here().await {
                eprintln!("[videorc-app] Point here: {error}");
            }
        });
    }

    fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    fn missed_now(&self, now: Instant) -> Option<&Missed> {
        self.missed
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(missed, _)| missed)
    }

    fn changed(&mut self, change: Change, cx: &mut Context<Self>) {
        match change {
            Change::Status(status) => {
                if ends_missed(status.as_ref()) {
                    self.missed = None;
                }
                self.status = status;
            }
            Change::Prefs(prefs) => self.keep_prefs(prefs),
            Change::Model(model) => self.model = model,
            // Names went off while it was on its way.
            Change::Missed(_) if !self.prefs.wants_names() => return,
            Change::Missed(missed) => {
                let shown_for = Duration::from_secs(missed.seconds());
                self.missed = Some((missed, Instant::now() + shown_for));
                // Redraw once it has gone.
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(shown_for + Duration::from_millis(20))
                        .await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
        mirror_for_palette(self);
        cx.notify();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Studio,
    /// The private line under the row that holds the Studio control.
    UnderStage,
    StatusBar,
}

/// Where Point's control starts in that row: past the Ring light and Focus
/// zoom ones.
const CONTROL_START: f32 = 140.;

pub struct PointPanel {
    controller: Entity<PointController>,
    placement: Placement,
    open: bool,
    _observe: Subscription,
}

/// A Linux Wayland session never shares where the pointer is.
fn wayland_session() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind == "wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some())
}

/// A look as a toggle value ("circle", "highlight", "zoom").
fn look_value(look: PointLook) -> &'static str {
    match look {
        PointLook::Circle => "circle",
        PointLook::Highlight => "highlight",
        PointLook::Zoom => "zoom",
    }
}

fn parse_look(value: &str) -> Option<PointLook> {
    LOOKS.into_iter().find(|look| look_value(*look) == value)
}

fn parse_hold(value: &str) -> Option<u32> {
    let hold: u32 = value.parse().ok()?;
    HOLDS_MS.contains(&hold).then_some(hold)
}

impl PointPanel {
    fn new(
        controller: Entity<PointController>,
        placement: Placement,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&controller, |this, controller, cx| {
            if this.placement == Placement::Studio
                && controller.update(cx, |controller, _| controller.take_settings_request())
            {
                this.open = true;
            }
            cx.notify();
        });
        Self {
            controller,
            placement,
            open: false,
            _observe: observe,
        }
    }

    fn popover(&self, caret: Button, cx: &mut Context<Self>) -> Popover {
        let entity = cx.entity().downgrade();
        let content = cx.entity().downgrade();
        Popover::new("point-settings-popover")
            .open(self.open)
            .width(320.)
            .on_open_change(move |open, _, cx| {
                let _ = entity.update(cx, |panel, cx| {
                    panel.open = open;
                    cx.notify();
                });
            })
            .content(move |window, cx| {
                content
                    .update(cx, |panel, cx| panel.content(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .trigger(caret)
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let foreground = hsla(t.foreground);
        let controller = self.controller.read(cx);
        let prefs = controller.prefs();
        let lines = status_lines(controller.status(), wayland_session());
        let premium = needs_premium(controller.status());
        let line = move |id: gpui::ElementId, words: String| {
            div()
                .id(id)
                .type_scale(text::META)
                .text_color(muted)
                .child(words)
        };
        let label = move |words: &'static str| {
            div()
                .type_scale(text::LABEL)
                .text_color(foreground)
                .child(words)
        };
        let section = |children: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(children)
                .into_any_element()
        };

        let mut looks = ToggleGroup::new("point-look")
            .xs(true)
            .accessibility_label(LOOK_LABEL)
            .value([look_value(prefs.look)]);
        for look in LOOKS {
            looks = looks.item(ToggleItem::new(look_value(look), look_label(look)));
        }
        let look_writer = self.controller.clone();
        let looks = looks.on_change(move |values, _, cx| {
            let Some(look) = values.first().and_then(|value| parse_look(value)) else {
                return;
            };
            look_writer.update(cx, |controller, cx| {
                let prefs = PointPrefs {
                    look,
                    ..controller.prefs()
                };
                controller.set_prefs(prefs, cx);
            });
        });

        let mut holds = ToggleGroup::new("point-hold")
            .xs(true)
            .accessibility_label(HOLD_LABEL)
            .value([prefs.hold_ms.to_string()]);
        for hold in HOLDS_MS {
            holds = holds.item(ToggleItem::new(hold.to_string(), hold_label(hold)));
        }
        let hold_writer = self.controller.clone();
        let holds = holds.on_change(move |values, _, cx| {
            let Some(hold_ms) = values.first().and_then(|value| parse_hold(value)) else {
                return;
            };
            hold_writer.update(cx, |controller, cx| {
                let prefs = PointPrefs {
                    hold_ms,
                    ..controller.prefs()
                };
                controller.set_prefs(prefs, cx);
            });
        });

        // Plan 274 S4: names where this computer reads the screen (macOS);
        // elsewhere "Pointing and names" is shown, not offered.
        let names_available = names_available(controller.status());
        let listen_value = if names_available {
            prefs.listen
        } else {
            PointListen::Pointing
        };
        let names = ToggleItem::new(
            PointListen::PointingAndNames.value(),
            PointListen::PointingAndNames.label(),
        );
        let names = if names_available {
            match names_download(controller.model.as_ref()) {
                Some(words) => names.tooltip(words),
                None => names,
            }
        } else {
            names.disabled(true).tooltip(NAMES_LATER_LINE)
        };
        let listen_writer = self.controller.clone();
        let listen = ToggleGroup::new("point-listen")
            .xs(true)
            .accessibility_label(LISTEN_LABEL)
            .value([listen_value.value()])
            .item(ToggleItem::new(
                PointListen::Pointing.value(),
                PointListen::Pointing.label(),
            ))
            .item(names)
            .on_change(move |values, _, cx| {
                let Some(listen) = values
                    .first()
                    .and_then(|value| PointListen::from_value(value))
                else {
                    return;
                };
                listen_writer.update(cx, |controller, cx| {
                    let prefs = PointPrefs {
                        listen,
                        ..controller.prefs()
                    };
                    controller.set_prefs(prefs, cx);
                    // Choosing names is their first use.
                    if listen == PointListen::PointingAndNames
                        && names_download(controller.model.as_ref()).is_some()
                    {
                        controller.download_names_model();
                    }
                });
            });
        let model = names_model_line(listen_value, controller.model.as_ref()).map(|model| {
            let download = self.controller.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(line("point-names-model".into(), model.words))
                .children(model.action.map(|label| {
                    Button::new("point-names-download")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .label(label)
                        .on_click(move |_, _, cx| download.read(cx).download_names_model())
                }))
                .into_any_element()
        });

        let say = SAY_EXAMPLES
            .iter()
            .enumerate()
            .map(|(index, (phrase, what))| {
                div()
                    .id(("point-say", index))
                    .flex()
                    .gap(px(6.))
                    .type_scale(text::META)
                    .child(div().flex_none().text_color(foreground).child(*phrase))
                    // Wraps: a long one was cut off at the popover's edge.
                    .child(div().flex_1().min_w_0().text_color(muted).child(*what))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        div()
            .id("point-settings")
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .child(
                div()
                    .type_scale(text::SECTION)
                    .text_color(foreground)
                    .child(NAME),
            )
            .children(
                lines
                    .into_iter()
                    .enumerate()
                    .map(|(index, words)| line(("point-line", index).into(), words)),
            )
            .children(premium.then(|| {
                Button::new("point-view-premium")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Xs)
                    .label(VIEW_PREMIUM)
                    .on_click(|_, _, cx| crate::app::accounts::open_videorc_page(PREMIUM_URL, cx))
            }))
            .child(section(vec![
                label(LOOK_LABEL).into_any_element(),
                looks.into_any_element(),
            ]))
            .child(section(vec![
                label(HOLD_LABEL).into_any_element(),
                holds.into_any_element(),
            ]))
            .child(section(
                [
                    label(LISTEN_LABEL).into_any_element(),
                    listen.into_any_element(),
                ]
                .into_iter()
                .chain(model)
                .collect(),
            ))
            .child(section(
                std::iter::once(label(SAY_LABEL).into_any_element())
                    .chain(say)
                    .collect(),
            ))
            .into_any_element()
    }
}

impl Render for PointPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let controller = self.controller.read(cx);
        let enabled = controller.on();
        match self.placement {
            Placement::UnderStage => {
                let Some(line) = controller.missed_now(Instant::now()).map(Missed::line) else {
                    // Out of the row too: one more item adds its gap (Neon
                    // review, #3311).
                    return div().absolute().into_any_element();
                };
                // In the gap under the foot row, so nothing moves and the
                // row's buttons keep their room. It starts under Point's
                // control, further left in a narrow window.
                div()
                    .absolute()
                    .top(relative(1.))
                    .left(px(0.))
                    .right(px(0.))
                    .flex()
                    .child(div().w(px(CONTROL_START)).min_w(px(0.)).flex_shrink(1.))
                    .child(
                        div()
                            .id("point-not-found")
                            .debug_selector(|| "point-line-text".into())
                            .role(Role::Status)
                            .aria_label(line.clone())
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(line),
                    )
                    .into_any_element()
            }
            Placement::StatusBar => {
                if !controller.marking() {
                    return div().into_any_element();
                }
                let clear = self.controller.clone();
                StatusBarAction::new("point-chip", NAME)
                    .icon(icon(IconName::Crosshair, 14., hsla(t.muted_foreground)))
                    .text(CHIP_LABEL)
                    .tooltip("Take the mark away", None)
                    .on_click(move |_, _, cx| clear.read(cx).clear())
                    .into_any_element()
            }
            Placement::Studio => {
                let toggle = self.controller.clone();
                let item = ToggleItem::new("on", TOGGLE_LABEL)
                    .child(icon(IconName::Crosshair, 16., hsla(t.foreground)))
                    .tooltip(tooltip_words(PointPrefs {
                        enabled,
                        ..controller.prefs()
                    }));
                let group = ToggleGroup::new("point-toggle")
                    .accessibility_label(NAME)
                    .value(if enabled { vec!["on"] } else { Vec::new() })
                    .item(item)
                    .on_change(move |_, _, cx| {
                        toggle.update(cx, |controller, cx| controller.toggle(cx));
                    });
                let caret = Button::new("point-settings-button")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .icon(IconName::CaretDown)
                    .accessibility_label(SETTINGS_LABEL)
                    .tooltip(SETTINGS_LABEL);
                div()
                    .id("point-control")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(group)
                    .child(self.popover(caret, cx))
                    .into_any_element()
            }
        }
    }
}

struct PointGlobal {
    controller: Entity<PointController>,
    studio: Entity<PointPanel>,
    under_stage: Entity<PointPanel>,
    status_bar: Entity<PointPanel>,
}

impl Global for PointGlobal {}

/// What ⌘K reads (its rows are built without a GPUI context): bit 0 Point
/// on, bit 1 a mark could show now (the Point here row).
static PALETTE_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteState {
    pub on: bool,
    pub can_mark: bool,
}

fn mirror_for_palette(controller: &PointController) {
    let value = u8::from(controller.on()) | (u8::from(controller.available()) << 1);
    PALETTE_STATE.store(value, std::sync::atomic::Ordering::Relaxed);
}

pub fn palette_state() -> PaletteState {
    let value = PALETTE_STATE.load(std::sync::atomic::Ordering::Relaxed);
    PaletteState {
        on: value & 1 != 0,
        can_mark: value & 2 != 0,
    }
}

/// Events after which the control asks the backend again. A (re)connect
/// hands the backend the Studio's prefs, since a restarted backend starts
/// with Point off. A sign-in, a sign-out or a plan change hands them over
/// too (Neon review, #3279): whether saying it works follows the account,
/// and the backend keeps no consent while signed out.
fn wants_fresh_status(event: &BackendEvent) -> Option<Fresh> {
    match event {
        BackendEvent::Ready(_) => Some(Fresh::Sync),
        BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. } => Some(Fresh::Ask),
        BackendEvent::Untyped { event, .. } if event == SCREEN_PRIVACY_CHANGED => Some(Fresh::Ask),
        BackendEvent::Untyped { event, .. }
            if videorc_app_core::accounts::EVENTS.contains(&event.as_str()) =>
        {
            Some(Fresh::Sync)
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fresh {
    /// Hand over the prefs (the answer is the status).
    Sync,
    /// Only ask.
    Ask,
}

/// The backend's status, for the control to show. One that has Point on
/// while the switch was left off (or the other way round) asks for the
/// settings to be handed over again: an older request landed last.
fn take_status(
    studio: &AppStudio,
    status: PointStatus,
    changes: &UnboundedSender<Change>,
    hand_over: &Notify,
) {
    if !studio.point_is_as_left(&status) {
        hand_over.notify_one();
    }
    let _ = changes.send(Change::Status(Some(status)));
}

/// What the backend holds now ([`take_status`]).
async fn ask(studio: &AppStudio, changes: &UnboundedSender<Change>, hand_over: &Notify) {
    if let Ok(status) = studio.point_status().await {
        take_status(studio, status, changes, hand_over);
    }
}

/// Sets Point's control up for the app's life and follows the backend.
pub fn install(studio: Arc<AppStudio>, runtime: &tokio::runtime::Handle, cx: &mut App) {
    PALETTE_STATE.store(0, std::sync::atomic::Ordering::Relaxed);
    // Read before the first sync below, so it carries the system's value.
    if let Some(on) = crate::platform::reduce_motion_now() {
        videorc_app_core::studio::point::set_reduce_motion(on);
    }
    let prefs = studio.point_prefs();
    let (send, mut changes) = tokio::sync::mpsc::unbounded_channel();
    let hand_over = Arc::new(Notify::new());
    let controller = cx.new(|_| PointController {
        studio: studio.clone(),
        runtime: runtime.clone(),
        hand_over: hand_over.clone(),
        status: None,
        prefs,
        switching: None,
        missed: None,
        model: None,
        settings_requested: false,
    });
    let studio_panel = cx.new(|cx| PointPanel::new(controller.clone(), Placement::Studio, cx));
    let under_stage = cx.new(|cx| PointPanel::new(controller.clone(), Placement::UnderStage, cx));
    let status_bar = cx.new(|cx| PointPanel::new(controller.clone(), Placement::StatusBar, cx));
    cx.set_global(PointGlobal {
        controller: controller.clone(),
        studio: studio_panel,
        under_stage,
        status_bar,
    });

    // The one place the settings go to the backend from: one at a time, so
    // an older one never lands last, and until the backend has them.
    let sync_studio = studio.clone();
    let asked = hand_over.clone();
    let look = Arc::new(Notify::new());
    let handed_over = look.clone();
    let control = send.clone();
    runtime.spawn(async move {
        let hand_overs = async {
            loop {
                asked.notified().await;
                sync_studio.hand_over_point(&asked).await;
                handed_over.notify_one();
            }
        };
        tokio::select! {
            () = control.closed() => {}
            () = hand_overs => {}
        }
    });
    // The one place the backend's status is read, in the order it came.
    let events_studio = studio.clone();
    let event_send = send.clone();
    let event_hand_over = hand_over.clone();
    let look_again = look.clone();
    runtime.spawn(async move {
        let mut events = events_studio.backend().subscribe();
        event_hand_over.notify_one();
        loop {
            let event = tokio::select! {
                // What already came is older than what a look would read.
                biased;
                event = events.recv() => event,
                () = look_again.notified() => {
                    ask(&events_studio, &event_send, &event_hand_over).await;
                    continue;
                }
            };
            match event {
                Ok(BackendEvent::Untyped { event, payload }) if event == CHANGED_EVENT => {
                    if let Some(status) = parse_status(&payload) {
                        take_status(&events_studio, status, &event_send, &event_hand_over);
                    }
                }
                Ok(BackendEvent::Untyped { event, payload }) if event == NOT_FOUND_EVENT => {
                    if let Some(missed) = parse_missed(&payload) {
                        let _ = event_send.send(Change::Missed(missed));
                    }
                }
                Ok(BackendEvent::ConnectionClosed { .. }) => {
                    let _ = event_send.send(Change::Status(None));
                }
                Ok(event) => match wants_fresh_status(&event) {
                    Some(Fresh::Sync) => event_hand_over.notify_one(),
                    Some(Fresh::Ask) => {
                        ask(&events_studio, &event_send, &event_hand_over).await;
                    }
                    None => {}
                },
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    ask(&events_studio, &event_send, &event_hand_over).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    // The scene on stream decides whether a mark can show, and the cloud AI
    // consent whether saying it can work: hand them over again when they
    // change (cheap, one small answer).
    let watch_studio = studio.clone();
    runtime.spawn(async move {
        let mut snapshots = watch_studio.watch();
        let mut last_prefs = None;
        let mut last_scene = None;
        let mut last_consent = None;
        let mut last_model = None;
        let mut was_hydrated = false;
        let mut last_connection = None;
        loop {
            let (prefs, scene, hydrated, connection, model) = {
                let snapshot = snapshots.borrow_and_update();
                (
                    PointPrefs::from_studio(&snapshot.settings.studio),
                    snapshot.scenes.on_stream_id.clone(),
                    snapshot.settings.hydrated,
                    (snapshot.connection.clone(), snapshot.connection_generation),
                    snapshot
                        .models
                        .iter()
                        .flat_map(|state| &state.models)
                        .find(|model| model.id == NAMES_MODEL)
                        .cloned(),
                )
            };
            if last_model != model {
                last_model.clone_from(&model);
                if send.send(Change::Model(model)).is_err() {
                    break;
                }
            }
            let consent =
                watch_studio.read_ui_settings(videorc_app_core::studio::families::ai_consent);
            let new_prefs = last_prefs != Some(prefs);
            if new_prefs {
                last_prefs = Some(prefs);
                if send.send(Change::Prefs(prefs)).is_err() {
                    break;
                }
            }
            // Neon review (#3279): the saved settings just came in, so the
            // backend gets them now, not the defaults an earlier sync saw.
            let just_hydrated = hydrated && !was_hydrated;
            was_hydrated = hydrated;
            // The Studio knows the connection a moment after the event that
            // brings it; the hand-over waits for the Studio.
            let new_connection = last_connection.as_ref() != Some(&connection);
            last_connection = Some(connection);
            let new_scene = last_scene.as_ref() != Some(&scene);
            if new_prefs
                || just_hydrated
                || new_connection
                || last_consent.is_some_and(|last| last != consent)
            {
                hand_over.notify_one();
            } else if new_scene {
                look.notify_one();
            }
            last_consent = Some(consent);
            last_scene = Some(scene);
            if snapshots.changed().await.is_err() {
                break;
            }
        }
    });
    let controller = controller.downgrade();
    cx.spawn(async move |cx| {
        while let Some(change) = changes.recv().await {
            if controller
                .update(cx, |this, cx| {
                    // Settings seen a moment ago never undo a click since.
                    let change = match change {
                        Change::Prefs(_) => Change::Prefs(this.studio.point_prefs()),
                        change => change,
                    };
                    this.changed(change, cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// The system's display options changed (macOS posts one notification for
/// all of them, `app::contrast` follows it on the main thread): read Reduce
/// Motion again and, when it changed, hand Point its settings again, so a
/// Zoom mark cuts in and out instead of easing.
pub fn display_options_changed(cx: &mut App) {
    let Some(on) = crate::platform::reduce_motion_now() else {
        return;
    };
    if !videorc_app_core::studio::point::set_reduce_motion(on) {
        return;
    }
    let Some(global) = cx.try_global::<PointGlobal>() else {
        return;
    };
    global.controller.read(cx).hand_over.notify_one();
}

/// The control under the Preview.
pub fn studio_control(cx: &App) -> Option<Entity<PointPanel>> {
    cx.try_global::<PointGlobal>().map(|g| g.studio.clone())
}

/// The private line on why a name marked nothing, under the row that holds
/// [`studio_control`] (it draws nothing when there is none).
pub fn missed_line(cx: &App) -> Option<Entity<PointPanel>> {
    cx.try_global::<PointGlobal>()
        .map(|g| g.under_stage.clone())
}

/// Whether [`missed_line`] shows now: it reaches below its row.
pub fn missed_shows(cx: &App) -> bool {
    cx.try_global::<PointGlobal>()
        .is_some_and(|g| g.controller.read(cx).missed_now(Instant::now()).is_some())
}

/// The status bar chip (it draws nothing while no mark is up).
pub fn status_chip(cx: &App) -> Option<Entity<PointPanel>> {
    cx.try_global::<PointGlobal>().map(|g| g.status_bar.clone())
}

/// ⌘K's "Turn Point on" / "Turn Point off".
pub fn set_enabled(enabled: bool, cx: &mut App) {
    if let Some(global) = cx.try_global::<PointGlobal>() {
        let controller = global.controller.clone();
        controller.update(cx, |controller, cx| controller.set_enabled(enabled, cx));
    }
}

/// ⌘K's "Point here".
pub fn point_here(cx: &mut App) {
    if let Some(global) = cx.try_global::<PointGlobal>() {
        global.controller.read(cx).point_here();
    }
}

/// ⌘K's "Point settings": the Studio's control opens its popover.
pub fn request_settings(cx: &mut App) {
    if let Some(global) = cx.try_global::<PointGlobal>() {
        let controller = global.controller.clone();
        controller.update(cx, |controller, cx| {
            controller.settings_requested = true;
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reconnect_hands_the_prefs_over_and_a_lag_or_hide_screen_asks() {
        assert_eq!(
            wants_fresh_status(&BackendEvent::ClientLagged { skipped: 3 }),
            Some(Fresh::Ask)
        );
        assert_eq!(
            wants_fresh_status(&BackendEvent::Untyped {
                event: SCREEN_PRIVACY_CHANGED.into(),
                payload: serde_json::json!({}),
            }),
            Some(Fresh::Ask)
        );
        // Neon review (#3279): a sign-in, sign-out or plan change hands the
        // prefs over again, so the popover never stays on "Sign in" or
        // "Premium" after one.
        for event in ["account.changed", "entitlements.updated"] {
            assert_eq!(
                wants_fresh_status(&BackendEvent::Untyped {
                    event: event.into(),
                    payload: serde_json::json!({}),
                }),
                Some(Fresh::Sync),
                "{event}"
            );
        }
        assert_eq!(
            wants_fresh_status(&BackendEvent::Untyped {
                event: "session.log".into(),
                payload: serde_json::json!({}),
            }),
            None
        );
        assert_eq!(
            wants_fresh_status(&BackendEvent::ConnectionClosed {
                reason: "gone".into(),
            }),
            None
        );
    }

    /// Point goes off while the backend refuses, and the settings can't be
    /// saved either: the app hands "off" over until the backend has it. One
    /// failed request used to be the last one: the button read off while the
    /// microphone went on to the service.
    #[gpui::test]
    fn a_refused_off_is_handed_over_until_the_backend_has_it(cx: &mut gpui::TestAppContext) {
        use std::sync::Mutex;

        use serde_json::{Value, json};
        use videorc_app_core::studio::{StudioConfig, keys};
        use videorc_app_core::{BackendState, ClientConfig};

        use crate::test_backend;

        const REFUSALS: usize = 2;
        /// What the backend holds, and how often it was told to stop.
        #[derive(Default)]
        struct Held {
            enabled: bool,
            offs: usize,
        }

        cx.executor().allow_parking();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let held = Arc::new(Mutex::new(Held::default()));
        let backend = held.clone();
        let bootstrap = runtime.block_on(test_backend::start(Arc::new(Mutex::new(
            move |method: &str, params: &Value| {
                let mut held = backend.lock().unwrap();
                match method {
                    "ui.settings.get" => {
                        return Ok(json!({
                            "revision": 1,
                            "localStorageMigrated": true,
                            "entries": { keys::SETTINGS: r#"{"point":{"enabled":true}}"# },
                        }));
                    }
                    "point.set" if params["enabled"] == json!(false) => {
                        held.offs += 1;
                        if held.offs <= REFUSALS {
                            return Err(json!({
                                "code": "command-expired-before-dispatch",
                                "message": "Not applied.",
                            }));
                        }
                        held.enabled = false;
                    }
                    "point.set" => held.enabled = true,
                    "point.get" => {}
                    // `ui.settings.set` too: the save never lands.
                    _ => return Err(test_backend::not_here()),
                }
                Ok(json!({
                    "enabled": held.enabled,
                    "look": "circle",
                    "holdMs": 3000,
                    "reduceMotion": false,
                    "available": true,
                    "marking": false,
                    "hearing": { "on": held.enabled },
                }))
            },
        ))));
        let (_backend, state) = tokio::sync::watch::channel(BackendState::Ready {
            generation: 1,
            bootstrap,
        });
        let (client, events) = BackendClient::start(state, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        runtime.spawn(studio.clone().drive(events));
        cx.update(|cx| install(studio.clone(), runtime.handle(), cx));

        let controller = cx.update(|cx| cx.global::<PointGlobal>().controller.clone());
        let until = |what: &str, on: bool| {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                cx.run_until_parked();
                let (shown, button) = controller.read_with(cx, |controller, _| {
                    let shown = controller.status().map(|status| status.enabled);
                    (shown, controller.on())
                });
                let left = studio.point_prefs().enabled;
                let (enabled, offs) = {
                    let held = held.lock().unwrap();
                    (held.enabled, held.offs)
                };
                if enabled == on && shown == Some(on) && left == on && button == on {
                    return offs;
                }
                assert!(
                    Instant::now() < deadline,
                    "{what}: the button says {button} and was left {left}, the backend \
                     has {enabled}, told to stop {offs} times"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(until("Point is on", true), 0);
        cx.update(|cx| set_enabled(false, cx));
        assert!(until("Point is off", false) > REFUSALS);

        // It has it: once what was on its way is through, nothing more is
        // sent.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let offs = until("Point is still off", false);
            std::thread::sleep(videorc_app_core::studio::point::HAND_OVER_RETRY * 2);
            if held.lock().unwrap().offs == offs {
                break;
            }
            assert!(Instant::now() < deadline, "\"off\" is sent on and on");
        }

        // Quick clicks: the last one wins, never one overtaken on its way.
        for round in 0..200 {
            for on in [true, false] {
                cx.update(|cx| set_enabled(on, cx));
                assert_eq!(studio.point_prefs().enabled, on, "round {round}");
            }
        }
        until("Point is off after quick clicks", false);
        std::thread::sleep(Duration::from_millis(200));
        until("Point stays off", false);
    }

    /// What a backend with Point on or off says.
    fn told(enabled: bool) -> serde_json::Value {
        serde_json::json!({
            "enabled": enabled,
            "look": "circle",
            "holdMs": 3000,
            "reduceMotion": false,
            "available": true,
            "marking": false,
            "hearing": { "on": enabled },
        })
    }

    /// The saved settings, with Point off.
    fn saved_off() -> serde_json::Value {
        serde_json::json!({
            "revision": 1,
            "localStorageMigrated": true,
            "entries": {
                videorc_app_core::studio::keys::SETTINGS: r#"{"point":{"enabled":false}}"#
            },
        })
    }

    /// The control on `runtime`, over a backend that gives `answers` and
    /// tells what is sent to the last one.
    #[allow(clippy::type_complexity)]
    fn installed(
        runtime: &tokio::runtime::Runtime,
        answers: impl FnMut(&str, &serde_json::Value) -> Result<serde_json::Value, serde_json::Value>
        + Send
        + 'static,
        cx: &mut gpui::TestAppContext,
    ) -> (
        Arc<AppStudio>,
        Entity<PointController>,
        tokio::sync::watch::Sender<videorc_app_core::BackendState>,
        tokio::sync::broadcast::Sender<serde_json::Value>,
    ) {
        use videorc_app_core::studio::StudioConfig;
        use videorc_app_core::{BackendState, ClientConfig};
        cx.executor().allow_parking();
        let (tell, _) = tokio::sync::broadcast::channel(8);
        let bootstrap = runtime.block_on(crate::test_backend::start_telling(
            Arc::new(std::sync::Mutex::new(answers)),
            tell.clone(),
        ));
        let (backend, state) = tokio::sync::watch::channel(BackendState::Ready {
            generation: 1,
            bootstrap,
        });
        let (client, events) = BackendClient::start(state, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        runtime.spawn(studio.clone().drive(events));
        cx.update(|cx| install(studio.clone(), runtime.handle(), cx));
        let controller = cx.update(|cx| cx.global::<PointGlobal>().controller.clone());
        (studio, controller, backend, tell)
    }

    /// Both sides run until `done`: `runtime` only while it is driven here.
    fn run_until(
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::TestAppContext,
        what: &str,
        mut done: impl FnMut(&mut gpui::TestAppContext) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            runtime.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            assert!(Instant::now() < deadline, "not in time: {what}");
        }
    }

    /// Both sides run until `count` stays the same for 60 rounds.
    fn run_until_quiet(
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::TestAppContext,
        count: impl Fn() -> usize,
    ) {
        let (mut last, mut same) = (0, 0);
        run_until(runtime, cx, "nothing more is sent", |_| {
            let now = count();
            same = if now > 0 && now == last { same + 1 } else { 0 };
            last = now;
            same >= 60
        });
    }

    /// On and then Off, both before the snapshot's follower looks, with
    /// a hand-over reading the On in between. The follower sees Off as
    /// before, and asked for nothing: the button said off and the backend
    /// kept listening. Every click asks itself.
    #[gpui::test]
    fn an_on_sent_between_two_clicks_is_taken_back(cx: &mut gpui::TestAppContext) {
        // Runs nothing by itself, and what it was given in the order given.
        let runtime = runtime();
        let _entered = runtime.enter();
        let sent = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let wrote = sent.clone();
        let (studio, controller, _backend, _tell) = installed(
            &runtime,
            move |method, params| match method {
                "ui.settings.get" => Ok(saved_off()),
                "point.set" => {
                    let on = params["enabled"].as_bool().unwrap();
                    wrote.lock().unwrap().push(on);
                    Ok(told(on))
                }
                // `point.get` too, so only the clicks can bring it right.
                _ => Err(crate::test_backend::not_here()),
            },
            cx,
        );
        run_until_quiet(&runtime, cx, || sent.lock().unwrap().len());
        assert_eq!(sent.lock().unwrap().last(), Some(&false), "settled, off");
        sent.lock().unwrap().clear();

        let hand_over = controller.read_with(cx, |controller, _| controller.hand_over.clone());
        let on = PointPrefs {
            enabled: true,
            ..studio.point_prefs()
        };
        let off = studio.point_prefs();
        // Three wake-ups in this order: the hand-over, the second click, the
        // follower. The hand-over reads what is kept by then: On.
        hand_over.notify_one();
        let (second, asked) = (studio.clone(), hand_over.clone());
        runtime.spawn(async move { second.keep_point_prefs(off, &asked).unwrap() });
        studio.keep_point_prefs(on, &hand_over).unwrap();

        run_until_quiet(&runtime, cx, || sent.lock().unwrap().len());
        let sent = sent.lock().unwrap().clone();
        assert_eq!(sent.first(), Some(&true), "the order wasn't forced");
        assert_eq!(sent.last(), Some(&false), "the last click lost: {sent:?}");
        assert!(!controller.read_with(cx, |controller, _| controller.on()));
    }

    /// A second click undoes the first, before the backend has said a word:
    /// from off and from on. The button read what the backend still did, so
    /// the second click asked for the same again.
    #[gpui::test]
    fn a_second_click_undoes_the_first(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let sent = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let wrote = sent.clone();
        let (studio, controller, _backend, _tell) = installed(
            &runtime,
            move |method, params| match method {
                "ui.settings.get" => Ok(saved_off()),
                "point.set" => {
                    let on = params["enabled"].as_bool().unwrap();
                    wrote.lock().unwrap().push(on);
                    Ok(told(on))
                }
                "point.get" => Ok(told(wrote.lock().unwrap().last() == Some(&true))),
                _ => Err(crate::test_backend::not_here()),
            },
            cx,
        );
        for start in [false, true] {
            run_until(&runtime, cx, "the backend has it", |cx| {
                let status = controller.read_with(cx, |controller, _| controller.status().cloned());
                status.is_some_and(|status| status.enabled == start)
            });
            run_until_quiet(&runtime, cx, || sent.lock().unwrap().len());
            cx.executor().advance_clock(SWITCH_TIME);
            cx.run_until_parked();

            // `runtime` stands still: nothing is sent or answered.
            for want in [!start, start] {
                controller.update(cx, |controller, cx| controller.toggle(cx));
                assert_eq!(studio.point_prefs().enabled, want, "from {start}");
                assert_eq!(controller.read_with(cx, |it, _| it.on()), want);
            }
            run_until_quiet(&runtime, cx, || sent.lock().unwrap().len());
            assert_eq!(sent.lock().unwrap().last(), Some(&start));

            // Once more, to start from on.
            if !start {
                controller.update(cx, |controller, cx| controller.toggle(cx));
            }
        }
    }

    /// The backend refuses to switch on. The button reads on for as long as
    /// that is asked for, nothing says that Point listens, and a press on
    /// the button ends it. The button went back to off while the asking went
    /// on, and every press asked for on.
    #[gpui::test]
    fn a_refused_on_can_be_taken_back(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let sent = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let wrote = sent.clone();
        let (studio, controller, _backend, _tell) = installed(
            &runtime,
            move |method, params| match method {
                "ui.settings.get" => Ok(saved_off()),
                "point.set" => {
                    let on = params["enabled"].as_bool().unwrap();
                    wrote.lock().unwrap().push(on);
                    if on {
                        return Err(serde_json::json!({
                            "code": "command-expired-before-dispatch",
                            "message": "Not applied.",
                        }));
                    }
                    Ok(told(false))
                }
                "point.get" => Ok(told(false)),
                _ => Err(crate::test_backend::not_here()),
            },
            cx,
        );
        let ons = || sent.lock().unwrap().iter().filter(|on| **on).count();
        run_until_quiet(&runtime, cx, || sent.lock().unwrap().len());
        controller.update(cx, |controller, cx| controller.toggle(cx));
        run_until(&runtime, cx, "it is asked for again", |_| ons() > 1);
        cx.executor().advance_clock(SWITCH_TIME);
        cx.run_until_parked();
        controller.read_with(cx, |controller, _| {
            assert!(controller.on(), "nobody could take the On back");
            let lines = status_lines(controller.status(), false);
            assert!(lines.is_empty(), "it doesn't listen: {lines:?}");
        });

        controller.update(cx, |controller, cx| controller.toggle(cx));
        assert!(!studio.point_prefs().enabled);
        run_until(&runtime, cx, "the Off goes out", |_| {
            sent.lock().unwrap().last() == Some(&false)
        });
        let before = ons();
        let since = Instant::now();
        run_until(&runtime, cx, "two retries' time", |_| {
            since.elapsed() > HAND_OVER_RETRY * 2
        });
        assert_eq!(ons(), before, "On is still asked for");
        cx.executor().advance_clock(SWITCH_TIME);
        cx.run_until_parked();
        assert!(!controller.read_with(cx, |controller, _| controller.on()));
    }

    /// A backend that takes "off" and says it is on is asked again, with a
    /// pause each time, whatever it says in between.
    #[gpui::test]
    fn a_backend_that_ignores_off_is_asked_with_a_pause(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let offs = Arc::new(std::sync::Mutex::new(0));
        let counted = offs.clone();
        let (_studio, controller, _backend, tell) = installed(
            &runtime,
            move |method, _| match method {
                "ui.settings.get" => Ok(saved_off()),
                "point.set" => {
                    *counted.lock().unwrap() += 1;
                    Ok(told(true))
                }
                "point.get" => Ok(told(true)),
                _ => Err(crate::test_backend::not_here()),
            },
            cx,
        );
        run_until(&runtime, cx, "it is asked", |_| *offs.lock().unwrap() > 0);
        let (first, since) = (*offs.lock().unwrap(), Instant::now());
        run_until(&runtime, cx, "it is asked twice more", |_| {
            let _ = tell.send(serde_json::json!({ "event": CHANGED_EVENT, "payload": told(true) }));
            *offs.lock().unwrap() >= first + 2
        });
        assert!(
            since.elapsed() > HAND_OVER_RETRY,
            "it is asked without a pause"
        );
        assert!(controller.read_with(cx, |controller, _| controller.on()));
    }

    /// A switch-on that got no answer lands after the switch-off that
    /// followed it. The button says what the backend does, and Point goes
    /// off again without another click.
    #[gpui::test]
    fn an_on_that_lands_late_is_taken_back(cx: &mut gpui::TestAppContext) {
        #[derive(Default)]
        struct Held {
            enabled: bool,
            refuse_off: bool,
            ons: usize,
            offs: usize,
        }
        let runtime = runtime();
        let _entered = runtime.enter();
        let held = Arc::new(std::sync::Mutex::new(Held::default()));
        let backend = held.clone();
        let refusal = |code: &str| {
            let message = "Not in time.";
            Err(serde_json::json!({ "code": code, "message": message }))
        };
        let (studio, controller, _backend, tell) = installed(
            &runtime,
            move |method, params| {
                let mut held = backend.lock().unwrap();
                match method {
                    "ui.settings.get" => return Ok(saved_off()),
                    // Not done yet; it lands when the test says so.
                    "point.set" if params["enabled"] == serde_json::json!(true) => {
                        held.ons += 1;
                        return refusal("request-outcome-unknown");
                    }
                    "point.set" => {
                        held.offs += 1;
                        if held.refuse_off {
                            return refusal("command-expired-before-dispatch");
                        }
                        held.enabled = false;
                    }
                    "point.get" => {}
                    _ => return Err(crate::test_backend::not_here()),
                }
                Ok(told(held.enabled))
            },
            cx,
        );
        let button = |cx: &mut gpui::TestAppContext| {
            controller.read_with(cx, |controller, _| controller.on())
        };
        run_until_quiet(&runtime, cx, || held.lock().unwrap().offs);
        controller.update(cx, |controller, cx| controller.toggle(cx));
        run_until(&runtime, cx, "the On goes out", |_| {
            held.lock().unwrap().ons > 0
        });
        cx.executor().advance_clock(SWITCH_TIME);
        cx.run_until_parked();
        // It is still asked for, so the button says so, and a click ends it.
        assert!(button(cx), "nobody could take the On back");
        controller.update(cx, |controller, cx| controller.toggle(cx));
        assert!(!studio.point_prefs().enabled);
        run_until_quiet(&runtime, cx, || held.lock().unwrap().offs);
        cx.executor().advance_clock(SWITCH_TIME);
        cx.run_until_parked();
        assert!(!button(cx));

        // The On lands, and the backend refuses to stop for now.
        let before = {
            let mut held = held.lock().unwrap();
            held.enabled = true;
            held.refuse_off = true;
            held.offs
        };
        tell.send(serde_json::json!({ "event": CHANGED_EVENT, "payload": told(true) }))
            .unwrap();
        run_until(&runtime, cx, "the button says that Point is on", button);
        run_until(&runtime, cx, "someone takes it back", |_| {
            held.lock().unwrap().offs > before
        });
        assert!(button(cx), "it is still on");
        // Pressed again while it reads on: that asks for off, never for on.
        controller.update(cx, |controller, cx| controller.toggle(cx));
        assert!(!studio.point_prefs().enabled);
        assert!(button(cx), "it is still on");

        held.lock().unwrap().refuse_off = false;
        run_until(&runtime, cx, "Point goes off", |cx| {
            !held.lock().unwrap().enabled && !button(cx)
        });
    }

    #[test]
    fn look_values_are_the_wire_names() {
        for look in LOOKS {
            assert_eq!(
                serde_json::to_value(look).unwrap(),
                serde_json::json!(look_value(look))
            );
        }
        assert_eq!(parse_look("circle"), Some(PointLook::Circle));
        assert_eq!(parse_look("highlight"), Some(PointLook::Highlight));
        assert_eq!(parse_look("zoom"), Some(PointLook::Zoom));
        assert_eq!(parse_look("sparkle"), None);
    }

    #[test]
    fn hold_values_round_trip() {
        for hold in HOLDS_MS {
            assert_eq!(parse_hold(&hold.to_string()), Some(hold));
        }
        assert_eq!(parse_hold("4000"), None);
        assert_eq!(parse_hold("soon"), None);
    }

    #[test]
    fn the_palette_mirror_reads_back() {
        PALETTE_STATE.store(3, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            palette_state(),
            PaletteState {
                on: true,
                can_mark: true
            }
        );
        PALETTE_STATE.store(0, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            palette_state(),
            PaletteState {
                on: false,
                can_mark: false
            }
        );
    }

    /// A controller with names on, on a Studio whose backend never starts.
    fn with_names(
        runtime: &tokio::runtime::Runtime,
        cx: &mut gpui::TestAppContext,
    ) -> Entity<PointController> {
        use videorc_app_core::studio::StudioConfig;
        use videorc_app_core::{BackendState, ClientConfig};
        cx.update(videorc_kit::init);
        let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(backend, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        let runtime = runtime.handle().clone();
        cx.new(|_| PointController {
            studio,
            runtime,
            hand_over: Arc::default(),
            status: None,
            prefs: names_on(),
            switching: None,
            missed: None,
            model: None,
            settings_requested: false,
        })
    }

    fn names_on() -> PointPrefs {
        PointPrefs {
            enabled: true,
            listen: PointListen::PointingAndNames,
            ..PointPrefs::default()
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    const TOO_MUCH: Change = Change::Missed(Missed::OutOfTime { say_where: true });

    fn status(available: bool, reason: Option<&str>, marking: bool) -> Change {
        Change::Status(parse_status(&serde_json::json!({
            "enabled": true,
            "look": "circle",
            "holdMs": 3000,
            "reduceMotion": false,
            "available": available,
            "unavailableReason": reason,
            "marking": marking,
            "hearing": { "on": true },
            "listen": "pointing-and-names",
            "namesAvailable": true,
        })))
    }

    /// Neon review (#3311): the line stayed up for its 6 s beside the mark
    /// that followed its tip, and after Point or names were turned off.
    #[gpui::test]
    fn the_private_line_goes_once_it_is_no_longer_true(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let controller = with_names(&runtime, cx);
        let hidden = Some("Point is off while the screen is hidden.");
        let wayland = Some(videorc_app_core::studio::point::PLATFORM_REASON);
        let pointing_only = PointPrefs {
            listen: PointListen::Pointing,
            ..names_on()
        };
        let off = PointPrefs {
            enabled: false,
            ..names_on()
        };
        let cases = [
            ("no mark yet", status(true, None, false), true),
            ("no pointer on Wayland", status(false, wayland, false), true),
            ("another setting", Change::Prefs(names_on()), true),
            ("a mark came", status(true, None, true), false),
            ("the screen is hidden", status(false, hidden, false), false),
            ("the backend is gone", Change::Status(None), false),
            ("names went off", Change::Prefs(pointing_only), false),
            ("Point went off", Change::Prefs(off), false),
        ];
        for (what, change, stays) in cases {
            controller.update(cx, |it, cx| {
                it.changed(Change::Prefs(names_on()), cx);
                it.changed(TOO_MUCH, cx);
                assert!(it.missed_now(Instant::now()).is_some(), "{what}");
                it.changed(change, cx);
                assert_eq!(it.missed_now(Instant::now()).is_some(), stays, "{what}");
            });
        }
        // The control's own switch, before the backend answers; and a line
        // that was still on its way then.
        controller.update(cx, |it, cx| {
            it.changed(Change::Prefs(names_on()), cx);
            it.changed(TOO_MUCH, cx);
            it.set_enabled(false, cx);
            assert!(it.missed_now(Instant::now()).is_none());
            it.changed(TOO_MUCH, cx);
            assert!(it.missed_now(Instant::now()).is_none());
        });
    }

    /// The row under the Preview, as `stage_foot` lays it out: something that
    /// takes the room, a button at the end, and the private line.
    struct Foot(Entity<PointPanel>);

    impl Render for Foot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .debug_selector(|| "foot".into())
                .relative()
                .w(px(600.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().flex().justify_end().child(
                        div()
                            .debug_selector(|| "close".into())
                            .w(px(24.))
                            .h(px(24.)),
                    ),
                )
                .child(self.0.clone())
        }
    }

    /// Neon review (#3311): with no line to show, the empty item still added
    /// its gap, so Pop out and Close stepped aside whenever one showed.
    #[gpui::test]
    fn nothing_moves_when_the_private_line_shows(cx: &mut gpui::TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let controller = with_names(&runtime, cx);
        let shown = controller.clone();
        let (_, window) = cx.add_window_view(|_, cx| {
            Foot(cx.new(|cx| PointPanel::new(controller, Placement::UnderStage, cx)))
        });
        window.run_until_parked();
        let places = |window: &mut gpui::VisualTestContext| {
            let foot = window.debug_bounds("foot").expect("the row was drawn");
            let close = window.debug_bounds("close").expect("the button was drawn");
            (foot, close)
        };
        let (foot, close) = places(window);
        assert_eq!(close.right(), foot.right(), "the button ends the row");
        assert!(window.debug_bounds("point-line-text").is_none());
        window.update(|_, cx| shown.update(cx, |it, cx| it.changed(TOO_MUCH, cx)));
        window.run_until_parked();
        let line = window
            .debug_bounds("point-line-text")
            .expect("the line was drawn");
        assert!(line.top() >= foot.bottom(), "{line:?} is in the row");
        assert_eq!(places(window), (foot, close));
    }
}

//! Focus zoom's control (plan 269 S2): one controller, drawn in two places
//! like the ring light's (`ring_light/ui.rs`).
//!
//! - **Under the Preview** ([`Placement::Studio`]): the Zoom toggle (pressed
//!   on the chrome plate while zoomed) and a caret, "Focus zoom settings",
//!   that opens a 320 px popover below it: Zoom (1.5×, 2×, 3×), Follow (Calm,
//!   Tight) and the line saying why it can't run, when it can't.
//! - **In the status bar** ([`Placement::StatusBar`]): "Zoom 2×", only while
//!   zoomed, on every page; a click opens the same popover.
//!
//! The backend holds the state; the controller shows what its
//! `focusZoom.changed` events say. The Preview is the confirmation, so
//! nothing toasts.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Render,
    Styled, Subscription, Window, div, prelude::*, px,
};
use videorc_app_core::client::BackendEvent;
use videorc_app_core::studio::focus_zoom::{
    CALM_LABEL, CHANGED_EVENT, FOLLOW_LABEL, FocusZoomFollow, FocusZoomPrefs, FocusZoomStatus,
    LEVEL_LABEL, LEVELS, NAME, SETTINGS_LABEL, TIGHT_LABEL, TOGGLE_LABEL, chip_label, follow_line,
    level_label, parse_status, tooltip_words,
};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::popover::Popover;
use videorc_kit::status_bar_action::StatusBarAction;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};
use videorc_kit::tokens::text;

type AppStudio = Studio<BackendClient>;

/// The events this control listens to; `main.rs`'s include list takes them.
pub const EVENTS: [&str; 1] = [CHANGED_EVENT];
/// Already on the include list for the Studio's Hide screen.
const SCREEN_PRIVACY_CHANGED: &str = "screen.privacy.changed";

/// What the controller hears from the core's runtime.
enum Change {
    Status(Option<FocusZoomStatus>),
    Prefs(FocusZoomPrefs),
}

pub struct FocusZoomController {
    studio: Arc<AppStudio>,
    runtime: tokio::runtime::Handle,
    status: Option<FocusZoomStatus>,
    prefs: FocusZoomPrefs,
    /// ⌘K's "Focus zoom settings" asks the Studio's control to open.
    settings_requested: bool,
}

impl FocusZoomController {
    pub fn status(&self) -> Option<&FocusZoomStatus> {
        self.status.as_ref()
    }

    pub fn prefs(&self) -> FocusZoomPrefs {
        self.prefs
    }

    pub fn is_on(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.on)
    }

    fn available(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.available)
    }

    pub fn set_on(&self, on: bool) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.set_focus_zoom(on).await {
                eprintln!("[videorc-app] Focus zoom: {error}");
            }
        });
    }

    pub fn set_prefs(&mut self, prefs: FocusZoomPrefs, cx: &mut Context<Self>) {
        self.prefs = prefs;
        cx.notify();
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            if let Err(error) = studio.set_focus_zoom_prefs(prefs).await {
                eprintln!("[videorc-app] Focus zoom settings: {error}");
            }
        });
    }

    fn take_settings_request(&mut self) -> bool {
        std::mem::take(&mut self.settings_requested)
    }

    fn changed(&mut self, change: Change, cx: &mut Context<Self>) {
        match change {
            Change::Status(status) => self.status = status,
            Change::Prefs(prefs) => self.prefs = prefs,
        }
        mirror_for_palette(self);
        cx.notify();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Studio,
    StatusBar,
}

pub struct FocusZoomPanel {
    controller: Entity<FocusZoomController>,
    placement: Placement,
    open: bool,
    _observe: Subscription,
}

impl FocusZoomPanel {
    fn new(
        controller: Entity<FocusZoomController>,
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

    fn popover(&self, id: &'static str, trigger: Trigger, cx: &mut Context<Self>) -> Popover {
        let entity = cx.entity().downgrade();
        let content = cx.entity().downgrade();
        let popover = Popover::new(id)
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
            });
        match trigger {
            Trigger::Caret(button) => popover.trigger(button),
            Trigger::Chip(chip) => popover.trigger_with(move |_, _, _| chip),
        }
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let controller = self.controller.read(cx);
        let prefs = controller.prefs();
        let reason = controller
            .status()
            .filter(|status| !status.available)
            .and_then(|status| status.unavailable_reason.clone());
        let line = |id: &'static str, words: String| {
            div()
                .id(id)
                .type_scale(text::META)
                .text_color(muted)
                .child(words)
        };
        let label = |words: &'static str| {
            div()
                .type_scale(text::LABEL)
                .text_color(hsla(t.foreground))
                .child(words)
        };

        let mut levels = ToggleGroup::new("focus-zoom-level")
            .xs(true)
            .accessibility_label(LEVEL_LABEL)
            .value([level_value(prefs.level)]);
        for level in LEVELS {
            levels = levels.item(ToggleItem::new(level_value(level), level_label(level)));
        }
        let level_writer = self.controller.clone();
        let levels = levels.on_change(move |values, _, cx| {
            // A press on the level already on gives no value: keep it.
            let Some(level) = values.first().and_then(|value| parse_level(value)) else {
                return;
            };
            level_writer.update(cx, |controller, cx| {
                let prefs = FocusZoomPrefs {
                    level,
                    ..controller.prefs()
                };
                controller.set_prefs(prefs, cx);
            });
        });

        let follow_value = follow_value(prefs.follow);
        let follow_writer = self.controller.clone();
        let follow = ToggleGroup::new("focus-zoom-follow")
            .xs(true)
            .accessibility_label(FOLLOW_LABEL)
            .value([follow_value])
            .item(ToggleItem::new("calm", CALM_LABEL))
            .item(ToggleItem::new("tight", TIGHT_LABEL))
            .on_change(move |values, _, cx| {
                let follow = match values.first().map(|value| value.as_ref()) {
                    Some("calm") => FocusZoomFollow::Calm,
                    Some("tight") => FocusZoomFollow::Tight,
                    _ => return,
                };
                follow_writer.update(cx, |controller, cx| {
                    let prefs = FocusZoomPrefs {
                        follow,
                        ..controller.prefs()
                    };
                    controller.set_prefs(prefs, cx);
                });
            });

        div()
            .id("focus-zoom-settings")
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .child(
                div()
                    .type_scale(text::SECTION)
                    .text_color(hsla(t.foreground))
                    .child(NAME),
            )
            .children(reason.map(|reason| line("focus-zoom-unavailable", reason)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label(LEVEL_LABEL))
                    .child(levels),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(label(FOLLOW_LABEL))
                    .child(follow)
                    .child(line(
                        "focus-zoom-follow-line",
                        follow_line(prefs.follow).into(),
                    )),
            )
            .into_any_element()
    }
}

/// A level as a toggle value ("1.5", "2", "3").
fn level_value(level: f64) -> String {
    level_label(level).trim_end_matches('×').to_string()
}

fn parse_level(value: &str) -> Option<f64> {
    let level: f64 = value.parse().ok()?;
    LEVELS
        .iter()
        .copied()
        .find(|offered| (offered - level).abs() < 1e-9)
}

fn follow_value(follow: FocusZoomFollow) -> &'static str {
    match follow {
        FocusZoomFollow::Calm => "calm",
        FocusZoomFollow::Tight => "tight",
    }
}

enum Trigger {
    Caret(Button),
    Chip(StatusBarAction),
}

impl Render for FocusZoomPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let controller = self.controller.read(cx);
        let on = controller.is_on();
        let available = controller.available();
        let tooltip = tooltip_words(controller.status());
        let level = controller
            .status()
            .map(|status| status.level)
            .unwrap_or(controller.prefs().level);
        match self.placement {
            Placement::StatusBar => {
                if !on {
                    self.open = false;
                    return div().into_any_element();
                }
                let chip = StatusBarAction::new("focus-zoom-chip", NAME)
                    .icon(icon(
                        IconName::MagnifyingGlassPlus,
                        14.,
                        hsla(t.muted_foreground),
                    ))
                    .text(chip_label(level))
                    .pressed(self.open)
                    .tooltip(tooltip, None)
                    .on_click(|_, _, _| {});
                self.popover("focus-zoom-chip-popover", Trigger::Chip(chip), cx)
                    .into_any_element()
            }
            Placement::Studio => {
                let toggle = self.controller.clone();
                let item = ToggleItem::new("on", TOGGLE_LABEL)
                    .child(icon(IconName::MagnifyingGlassPlus, 16., hsla(t.foreground)))
                    .disabled(!available && !on)
                    .tooltip(tooltip);
                let group = ToggleGroup::new("focus-zoom-toggle")
                    .accessibility_label(NAME)
                    .disabled(!available && !on)
                    .value(if on { vec!["on"] } else { Vec::new() })
                    .item(item)
                    .on_change(move |values, _, cx| {
                        let want = !values.is_empty();
                        toggle.read(cx).set_on(want);
                    });
                let caret = Button::new("focus-zoom-settings-button")
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::IconXs)
                    .icon(IconName::CaretDown)
                    .accessibility_label(SETTINGS_LABEL)
                    .tooltip(SETTINGS_LABEL);
                div()
                    .id("focus-zoom-control")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(group)
                    .child(self.popover("focus-zoom-settings-popover", Trigger::Caret(caret), cx))
                    .into_any_element()
            }
        }
    }
}

struct FocusZoomGlobal {
    controller: Entity<FocusZoomController>,
    studio: Entity<FocusZoomPanel>,
    status_bar: Entity<FocusZoomPanel>,
}

impl Global for FocusZoomGlobal {}

/// What ⌘K reads (its rows are built without a GPUI context).
/// Unavailable until the backend says otherwise.
static PALETTE_STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteState {
    Off,
    On,
    Unavailable,
}

fn mirror_for_palette(controller: &FocusZoomController) {
    let value = if controller.is_on() {
        1
    } else if controller.available() {
        0
    } else {
        2
    };
    PALETTE_STATE.store(value, std::sync::atomic::Ordering::Relaxed);
}

pub fn palette_state() -> PaletteState {
    match PALETTE_STATE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => PaletteState::On,
        0 => PaletteState::Off,
        _ => PaletteState::Unavailable,
    }
}

/// Events after which the control asks the backend again: a (re)connect or
/// a lag, after which it may hold anything (Neon review, #3254: the control
/// stayed off after a backend restart), and Hide screen or Show, which
/// change whether a zoom can run.
fn wants_fresh_status(event: &BackendEvent) -> bool {
    match event {
        BackendEvent::Ready(_)
        | BackendEvent::EventsLagged(_)
        | BackendEvent::ClientLagged { .. } => true,
        BackendEvent::Untyped { event, .. } => event == SCREEN_PRIVACY_CHANGED,
        _ => false,
    }
}

/// Sets Focus zoom's control up for the app's life and follows the backend.
pub fn install(studio: Arc<AppStudio>, runtime: &tokio::runtime::Handle, cx: &mut App) {
    PALETTE_STATE.store(2, std::sync::atomic::Ordering::Relaxed);
    let prefs = FocusZoomPrefs::from_studio(&studio.snapshot().settings.studio);
    let controller = cx.new(|_| FocusZoomController {
        studio: studio.clone(),
        runtime: runtime.clone(),
        status: None,
        prefs,
        settings_requested: false,
    });
    let studio_panel = cx.new(|cx| FocusZoomPanel::new(controller.clone(), Placement::Studio, cx));
    let status_bar = cx.new(|cx| FocusZoomPanel::new(controller.clone(), Placement::StatusBar, cx));
    cx.set_global(FocusZoomGlobal {
        controller: controller.clone(),
        studio: studio_panel,
        status_bar,
    });

    let (send, mut changes) = tokio::sync::mpsc::unbounded_channel();
    let events_studio = studio.clone();
    let status_send = send.clone();
    runtime.spawn(async move {
        let mut events = events_studio.backend().subscribe();
        if let Ok(status) = events_studio.focus_zoom_status().await {
            let _ = status_send.send(Change::Status(Some(status)));
        }
        loop {
            match events.recv().await {
                Ok(BackendEvent::Untyped { event, payload }) if event == CHANGED_EVENT => {
                    if let Some(status) = parse_status(&payload) {
                        let _ = status_send.send(Change::Status(Some(status)));
                    }
                }
                Ok(event) if wants_fresh_status(&event) => {
                    if let Ok(status) = events_studio.focus_zoom_status().await {
                        let _ = status_send.send(Change::Status(Some(status)));
                    }
                }
                Ok(BackendEvent::ConnectionClosed { .. }) => {
                    let _ = status_send.send(Change::Status(None));
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if let Ok(status) = events_studio.focus_zoom_status().await {
                        let _ = status_send.send(Change::Status(Some(status)));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    // The scene on stream decides whether a zoom can run: ask again after
    // each Studio change that could change it (cheap, one small answer).
    let watch_studio = studio.clone();
    runtime.spawn(async move {
        let mut snapshots = watch_studio.watch();
        let mut last_prefs = None;
        let mut last_scene = None;
        loop {
            let (prefs, scene) = {
                let snapshot = snapshots.borrow_and_update();
                (
                    FocusZoomPrefs::from_studio(&snapshot.settings.studio),
                    snapshot.scenes.on_stream_id.clone(),
                )
            };
            if last_prefs != Some(prefs) {
                last_prefs = Some(prefs);
                if send.send(Change::Prefs(prefs)).is_err() {
                    break;
                }
            }
            if last_scene.as_ref() != Some(&scene) {
                last_scene = Some(scene);
                if let Ok(status) = watch_studio.focus_zoom_status().await
                    && send.send(Change::Status(Some(status))).is_err()
                {
                    break;
                }
            }
            if snapshots.changed().await.is_err() {
                break;
            }
        }
    });
    let controller = controller.downgrade();
    cx.spawn(async move |cx| {
        while let Some(change) = changes.recv().await {
            if controller
                .update(cx, |this, cx| this.changed(change, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

/// The control under the Preview.
pub fn studio_control(cx: &App) -> Option<Entity<FocusZoomPanel>> {
    cx.try_global::<FocusZoomGlobal>().map(|g| g.studio.clone())
}

/// The status bar chip (it draws nothing while not zoomed).
pub fn status_chip(cx: &App) -> Option<Entity<FocusZoomPanel>> {
    cx.try_global::<FocusZoomGlobal>()
        .map(|g| g.status_bar.clone())
}

/// ⌘K's "Focus zoom in" / "Focus zoom out".
pub fn set_on(on: bool, cx: &mut App) {
    if let Some(global) = cx.try_global::<FocusZoomGlobal>() {
        global.controller.read(cx).set_on(on);
    }
}

/// ⌘K's "Focus zoom settings": the Studio's control opens its popover.
pub fn request_settings(cx: &mut App) {
    if let Some(global) = cx.try_global::<FocusZoomGlobal>() {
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
    fn a_lag_or_hide_screen_asks_again_and_other_events_do_not() {
        assert!(wants_fresh_status(&BackendEvent::ClientLagged {
            skipped: 3
        }));
        assert!(wants_fresh_status(&BackendEvent::Untyped {
            event: SCREEN_PRIVACY_CHANGED.into(),
            payload: serde_json::json!({}),
        }));
        assert!(!wants_fresh_status(&BackendEvent::Untyped {
            event: "session.log".into(),
            payload: serde_json::json!({}),
        }));
        assert!(!wants_fresh_status(&BackendEvent::ConnectionClosed {
            reason: "gone".into(),
        }));
    }

    #[test]
    fn level_values_round_trip() {
        for level in LEVELS {
            assert_eq!(parse_level(&level_value(level)), Some(level));
        }
        assert_eq!(level_value(1.5), "1.5");
        assert_eq!(level_value(2.0), "2");
        assert_eq!(parse_level("2.5"), None);
        assert_eq!(parse_level("zoom"), None);
    }

    #[test]
    fn follow_values_are_the_wire_names() {
        for follow in [FocusZoomFollow::Calm, FocusZoomFollow::Tight] {
            assert_eq!(
                serde_json::to_value(follow).unwrap(),
                serde_json::json!(follow_value(follow))
            );
        }
    }
}

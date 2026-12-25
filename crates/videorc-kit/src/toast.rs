//! Toasts (`components/ui/sonner.tsx`, the skill's Toast discipline):
//! gpui-base's ToastManager and ToastStack for the queue, the timing and the
//! stacking motion, with polite status semantics (`Role::Status`, matching
//! Sonner's `aria-live="polite"`); every toast is the same neutral float
//! glass, and its type colours its icon only (owner call 2026-09-29; a design
//! guard holds it).
//!
//! - One id per kind of toast: a newer one replaces the older.
//! - At most three show, each dismissible, above the status bar.
//! - A one-line toast stays 4 s; one with a description at least 8 s; one
//!   with an action or cancel until it is acted on or closed.
//!
//! Layout matches sonner 2.0.7 (L7 design-parity K1–K9): 16 px pad, centred
//! icon row, description near-title strength, close as a 20 px circle on the
//! top-left corner, inverted action chip, optional cancel before the action.
//!
//! A window hosts one `Toaster` entity and calls `show`. The toasts draw
//! over everything in the window, an open dialog and its scrim included
//! (Sonner's z-index over the dialog's), and stay clickable there.

use std::{collections::BTreeSet, rc::Rc, time::Duration};

use gpui::{
    Anchor, AnyElement, App, Context, FocusHandle, FontWeight, IntoElement, Render, Role,
    SharedString, Subscription, Window, anchored, deferred, div, point, prelude::*, px,
};
use gpui_base::{
    POPUP_PRIORITY, ToastManager, ToastMotion, ToastOptions, ToastStack, ToastStackState,
    ToastTransitionStatus,
};

use crate::{
    icon::{IconName, icon},
    popover::popup_surface,
    theme::{Appearance, FONT, current, hsla, is_dark, motion, with_alpha},
    tokens::{Color, Theme, size},
};

/// What the toast says by its icon's colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    /// No icon.
    #[default]
    Plain,
    /// Async work that finished out of view; a destructive confirmation.
    Success,
    /// Neutral news, or a step to take in the browser.
    Info,
    /// It can't happen now, or it is degraded.
    Warning,
    /// It failed and needs you.
    Error,
}

/// A click handler: a toast's action, cancel, or its close button.
pub type ActionHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// One toast's words and its optional action / cancel.
#[derive(Clone)]
pub struct ToastData {
    pub kind: ToastKind,
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub action: Option<(SharedString, ActionHandler)>,
    /// Drawn before the action (Electron sonner cancel / Copy beside Retry).
    pub cancel: Option<(SharedString, ActionHandler)>,
    /// None uses the defaults; Some(None) waits until explicitly dismissed.
    pub timeout: Option<Option<Duration>>,
    /// Only a manual close; expiry and programmatic dismissal do not read news.
    pub on_close: Option<ActionHandler>,
    /// The timed toast actually left, after its exit animation. Not called
    /// by replacement, an action or programmatic/manual dismissal.
    pub on_auto_close: Option<ActionHandler>,
}

impl ToastData {
    pub fn new(kind: ToastKind, title: impl Into<SharedString>) -> Self {
        ToastData {
            kind,
            title: title.into(),
            description: None,
            action: None,
            cancel: None,
            timeout: None,
            on_close: None,
            on_auto_close: None,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(handler)));
        self
    }

    /// Cancel / secondary chip drawn before the action (Copy beside Retry).
    pub fn cancel(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.cancel = Some((label.into(), Rc::new(handler)));
        self
    }

    /// `defaultToastDuration`: an action or cancel waits for the streamer; a
    /// description gets time to be read.
    fn timeout(&self) -> Option<Duration> {
        if let Some(timeout) = self.timeout {
            return timeout;
        }
        if self.action.is_some() || self.cancel.is_some() {
            None
        } else if self.description.is_some() {
            Some(Duration::from_secs(8))
        } else {
            Some(Duration::from_secs(4))
        }
    }
}

/// How often the queue advances while a toast waits for time to pass.
const TICK: Duration = Duration::from_millis(50);
/// Each window shows at most three.
const VISIBLE: usize = 3;

/// Sonner's `--width`.
const WIDTH: f32 = 356.0;

/// Above every dialog (`10 + layer`) and every popup (`POPUP_PRIORITY`).
pub const TOAST_PRIORITY: usize = POPUP_PRIORITY + 10;

/// The stack's width in a window this wide: Sonner's 356 px, 16 px clear of
/// each side in a narrow window (Stream Manager down to 320 px cut off the
/// close button and the icon), and never under 200 px.
fn stack_width(viewport_width: f32) -> f32 {
    (viewport_width - 32.0).clamp(200.0, WIDTH)
}

/// Sonner's `[data-button]` radius for the action and cancel chips: 4 px,
/// below the stylesheet's radius tiers, so it lives here rather than in the
/// generated tokens.
const ACTION_RADIUS: f32 = 4.0;

/// Sonner description ink: near-title strength (not muted-foreground).
/// Light `#3f3f3f`, dark hsl(0 0% 91%). Allowlisted in design guards.
const DESC_LIGHT: Color = 0x3f3f3fff;
const DESC_DARK: Color = 0xe8e8e8ff;

/// Close-button rim / glyph (sonner light gray scale).
const CLOSE_BORDER_LIGHT: Color = 0xedededff;
const CLOSE_GLYPH_LIGHT: Color = 0x171717ff;
const CLOSE_HOVER_BG_LIGHT: Color = 0xf8f8f8ff;
const CLOSE_HOVER_BORDER_LIGHT: Color = 0xe8e8e8ff;
const CLOSE_HOVER_BG_DARK: Color = 0x1f1f1fff;
const CLOSE_HOVER_BORDER_DARK: Color = 0x404040ff;

pub struct Toaster {
    toasts: ToastManager<SharedString, ToastData>,
    stack: ToastStackState,
    focus: FocusHandle,
    ticking: bool,
    /// Starts the queue again when the window is back on screen.
    visibility: Option<Subscription>,
    expiring: BTreeSet<SharedString>,
}

impl Toaster {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Toaster {
            toasts: ToastManager::new(ToastMotion::sonner()),
            stack: ToastStackState::default(),
            focus: cx.focus_handle(),
            ticking: false,
            visibility: None,
            expiring: BTreeSet::new(),
        }
    }

    /// Shows `toast` under `id`, replacing the one already there.
    pub fn show(
        &mut self,
        id: impl Into<SharedString>,
        toast: ToastData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = ToastOptions {
            timeout: toast.timeout(),
        };
        let id = id.into();
        self.expiring.remove(&id);
        let now = cx.background_executor().now();
        self.toasts.push(id, toast, options, now);
        self.tick(window, cx);
        cx.notify();
    }

    /// Whether a recovery still has a visible, active toast to replace.
    pub fn contains(&self, id: &SharedString) -> bool {
        self.toasts
            .visible(VISIBLE)
            .any(|(shown, _, phase)| shown == id && phase != ToastTransitionStatus::Ending)
    }

    pub fn dismiss(&mut self, id: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.expiring.remove(id);
        if self.toasts.dismiss(id, cx.background_executor().now()) {
            self.tick(window, cx);
            cx.notify();
        }
    }

    /// Whether time alone can change the queue: a toast comes or goes, or
    /// its time runs in a window that is on screen. One that waits to be
    /// pressed, or behind a covered or minimised window, needs no timer.
    fn waits_for_time(&self, window: &Window) -> bool {
        self.toasts.iter().any(|(_, toast, phase)| match phase {
            ToastTransitionStatus::Present => window.is_visible() && toast.timeout().is_some(),
            _ => true,
        })
    }

    /// Advances the queue while time can change it, then stops: an idle
    /// window runs no timer. The window coming back on screen starts it
    /// again, and a toast then has the time it had left.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.visibility.is_none() {
            self.visibility = Some(cx.observe_window_visibility(
                window,
                |this, visibility, window, cx| {
                    if visibility.is_visible() {
                        this.tick(window, cx);
                    }
                },
            ));
        }
        if self.ticking {
            return;
        }
        // The time the queue stood still counts for no toast.
        self.toasts.advance(cx.background_executor().now(), true);
        if !self.waits_for_time(window) {
            return;
        }
        self.ticking = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    let paused = this.stack.is_expanded() || !window.is_visible();
                    let now = cx.background_executor().now();
                    let changes = this.toasts.advance(now, paused);
                    this.expiring.extend(changes.ending);
                    let callbacks = changes
                        .removed
                        .into_iter()
                        .filter_map(|(id, toast)| {
                            this.expiring
                                .remove(&id)
                                .then_some(toast.on_auto_close)
                                .flatten()
                        })
                        .collect::<Vec<_>>();
                    // Call outside this entity's update, so a callback may
                    // safely publish another toast. Undo remains usable for
                    // the whole exit animation, until the toast is removed.
                    if !callbacks.is_empty() {
                        window.defer(cx, move |window, cx| {
                            for callback in callbacks {
                                callback(window, cx);
                            }
                        });
                    }
                    if changes.changed {
                        cx.notify();
                    }
                    let alive = this.waits_for_time(window);
                    this.ticking = alive;
                    alive
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// A kind's icon and the tone that colours it: the one place a toast's
/// type paints.
fn kind_icon(kind: ToastKind, t: &Theme) -> Option<(IconName, Color)> {
    match kind {
        ToastKind::Plain => None,
        ToastKind::Success => Some((IconName::CheckCircle, t.success)),
        ToastKind::Info => Some((IconName::Info, t.info)),
        ToastKind::Warning => Some((IconName::Warning, t.warning)),
        ToastKind::Error => Some((IconName::XCircle, t.destructive)),
    }
}

fn description_color(t: &Theme) -> Color {
    if is_dark(t) { DESC_DARK } else { DESC_LIGHT }
}

/// Sonner `[data-button]`: inverted chip (popover-foreground on glass-float).
fn toast_action_chip(
    id: SharedString,
    label: SharedString,
    handler: ActionHandler,
    t: &Theme,
) -> AnyElement {
    let ring = gpui::BoxShadow {
        inset: false,
        ..crate::chrome::focus_ring(t)
    };
    gpui_base::Button::new(id)
        .accessibility_label(label.clone())
        .flex_none()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(ACTION_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .bg(hsla(t.popover_foreground))
        .text_color(hsla(t.glass_float))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        // A pointer press should leave the current editor or control focused.
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .focus_visible(move |style| style.shadow(vec![ring]))
        .on_click(move |_, window, cx| handler(window, cx))
        .child(label)
        .into_any_element()
}

/// Sonner `[data-cancel]`: same height, quiet fill.
fn toast_cancel_chip(
    id: SharedString,
    label: SharedString,
    handler: ActionHandler,
    t: &Theme,
) -> AnyElement {
    let fill = if is_dark(t) {
        with_alpha(0xffffffff, 0.3)
    } else {
        with_alpha(0x000000ff, 0.08)
    };
    let ring = gpui::BoxShadow {
        inset: false,
        ..crate::chrome::focus_ring(t)
    };
    // A Tab stop, as the action is (it was a bare clickable box).
    gpui_base::Button::new(id)
        .accessibility_label(label.clone())
        .flex_none()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(ACTION_RADIUS))
        .flex()
        .items_center()
        .justify_center()
        .bg(hsla(fill))
        .text_color(hsla(t.popover_foreground))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .focus_visible(move |style| style.shadow(vec![ring]))
        .on_click(move |_, window, cx| handler(window, cx))
        .child(label)
        .into_any_element()
}

/// Sonner close: 20×20 circle on the card's top-left corner.
fn toast_close(id: SharedString, on_close: ActionHandler, t: &Theme) -> AnyElement {
    let dark = is_dark(t);
    let border = if dark {
        t.glass_float_rim
    } else {
        CLOSE_BORDER_LIGHT
    };
    let glyph = if dark {
        t.popover_foreground
    } else {
        CLOSE_GLYPH_LIGHT
    };
    let hover_bg = if dark {
        CLOSE_HOVER_BG_DARK
    } else {
        CLOSE_HOVER_BG_LIGHT
    };
    let hover_border = if dark {
        CLOSE_HOVER_BORDER_DARK
    } else {
        CLOSE_HOVER_BORDER_LIGHT
    };
    let ring = gpui::BoxShadow {
        inset: false,
        ..crate::chrome::focus_ring(t)
    };
    // A Tab stop, as the action is (it was a bare clickable box).
    gpui_base::Button::new(id)
        .accessibility_label("Dismiss notification")
        .absolute()
        .top(px(-7.0))
        .left(px(-7.0))
        .size(px(20.0))
        .rounded_full()
        .border_1()
        .border_color(hsla(border))
        .bg(hsla(t.glass_float))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(hsla(hover_bg)).border_color(hsla(hover_border)))
        // Half of it stands outside the card, past the card's own block: a
        // press there also reached an open dialog's backdrop and closed it.
        .occlude()
        .capture_any_mouse_down(|_, window, _| window.prevent_default())
        .focus_visible(move |style| style.shadow(vec![ring]))
        .on_click(move |_, window, cx| on_close(window, cx))
        .child(icon(IconName::X, 14.0, hsla(glyph)))
        .into_any_element()
}

/// One toast card: the float glass, the tinted icon, the words, cancel,
/// action and the close button. Public so the gallery can show each kind still.
pub fn toast_card(
    t: &'static Theme,
    id: SharedString,
    toast: &ToastData,
    on_close: Option<ActionHandler>,
    _appearance: Option<Appearance>,
) -> AnyElement {
    let tone = kind_icon(toast.kind, t);
    let words = div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(13.0))
                .line_height(px(19.5))
                .font_weight(FontWeight::MEDIUM)
                .child(crate::label::static_text_with_id(
                    SharedString::from(format!("{id}-title")),
                    toast.title.clone(),
                )),
        )
        .children(toast.description.clone().map(|description| {
            div()
                .text_size(px(13.0))
                .line_height(px(18.2))
                .text_color(hsla(description_color(t)))
                .child(crate::label::static_text_with_id(
                    SharedString::from(format!("{id}-description")),
                    description,
                ))
        }));

    let cancel = toast.cancel.clone().map(|(label, handler)| {
        toast_cancel_chip(
            SharedString::from(format!("{id}-cancel")),
            label,
            handler,
            t,
        )
    });
    let action = toast.action.clone().map(|(label, handler)| {
        toast_action_chip(
            SharedString::from(format!("{id}-action")),
            label,
            handler,
            t,
        )
    });
    let close = on_close
        .map(|on_close| toast_close(SharedString::from(format!("{id}-close")), on_close, t));

    popup_surface(t)
        .relative()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .p(px(16.0))
        .font_family(FONT)
        .children(tone.map(|(name, tone)| {
            // Sonner icon margins: -3 start, +4 end (gap already 6).
            div()
                .flex_none()
                .ml(px(-3.0))
                .mr(px(4.0))
                .child(icon(name, 16.0, hsla(tone)))
        }))
        .child(words)
        .child(
            div()
                .flex_none()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(cancel)
                .children(action),
        )
        .children(close)
        .into_any_element()
}

/// Moves the focus out of the toasts before one leaves: a pressed Tab stop
/// (action, cancel, close) dismissed with its toast held the focus on
/// nothing. Steps back past the toast's other stops too: Close comes after
/// Cancel and the action.
fn leave_toasts(focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    for _ in 0..8 {
        if !focus.contains_focused(window, cx) {
            return;
        }
        window.focus_prev(cx);
    }
}

impl Render for Toaster {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = current(window, cx).theme();
        let this = cx.entity().downgrade();
        let items: Vec<(SharedString, AnyElement)> = self
            .toasts
            .visible(VISIBLE)
            .map(|(id, toast, status)| {
                let close_id = id.clone();
                let this = this.clone();
                let closed = toast.on_close.clone();
                let focus = self.focus.clone();
                let on_close: ActionHandler = Rc::new(move |window, cx| {
                    leave_toasts(&focus, window, cx);
                    if let Some(closed) = &closed {
                        closed(window, cx);
                    }
                    let _ = this.update(cx, |toaster, cx| toaster.dismiss(&close_id, window, cx));
                });
                let mut data = toast.clone();
                // Action and cancel both dismiss, then run the handler.
                if let Some((label, action)) = data.action.take() {
                    let entity = cx.entity().downgrade();
                    let action_id = id.clone();
                    let focus = self.focus.clone();
                    data.action = Some((
                        label,
                        Rc::new(move |window, cx| {
                            // Leave the toast's tab stop before it is dismissed.
                            // The action can still move focus to its own control.
                            leave_toasts(&focus, window, cx);
                            let _ = entity
                                .update(cx, |toaster, cx| toaster.dismiss(&action_id, window, cx));
                            action(window, cx);
                        }),
                    ));
                }
                if let Some((label, cancel)) = data.cancel.take() {
                    let entity = cx.entity().downgrade();
                    let cancel_id = id.clone();
                    let focus = self.focus.clone();
                    data.cancel = Some((
                        label,
                        Rc::new(move |window, cx| {
                            leave_toasts(&focus, window, cx);
                            let _ = entity
                                .update(cx, |toaster, cx| toaster.dismiss(&cancel_id, window, cx));
                            cancel(window, cx);
                        }),
                    ));
                }
                // Sonner announces toasts politely (`aria-live="polite"`), not
                // assertively like gpui-base::Toast's hardcoded `Role::Alert`.
                let _ = status;
                let card = div()
                    .id(id.clone())
                    .debug_selector(|| "toast-card".into())
                    .role(toast_live_role())
                    .occlude()
                    .w_full()
                    .child(toast_card(t, id.clone(), &data, Some(on_close), None));
                (id.clone(), card.into_any_element())
            })
            .collect();
        let stack_motion = toast_stack_motion(items.len(), motion(cx));
        let viewport = window.viewport_size();
        let stack = items
            .into_iter()
            .fold(
                ToastStack::new("toasts", self.stack.clone()).motion(stack_motion),
                |stack, (id, item)| stack.item(id, item),
            )
            .placement(Anchor::BottomRight)
            .focus_handle(self.focus.clone())
            .flex()
            .flex_col()
            .w(px(stack_width(f32::from(viewport.width))))
            .absolute()
            .right(px(16.0))
            .bottom(px(size::STATUS_BAR + 12.0));
        // Deferred over the window's other layers: a dialog is deferred, and
        // a deferred layer draws and takes the pointer over everything that
        // is not, so a toast fired under an open dialog sat behind its scrim,
        // dimmed, its Retry and close unclickable. The window-sized box
        // takes no pointer itself; each card blocks it.
        div().child(
            deferred(
                anchored()
                    .position(point(px(0.0), px(0.0)))
                    .child(div().w(viewport.width).h(viewport.height).child(stack)),
            )
            .with_priority(TOAST_PRIORITY),
        )
    }
}

/// The toast stack's layout motion: zero under Reduce Motion or with 0–1
/// toasts (no stack reflow to animate, and springing an empty or single-toast
/// wrapper drives ~140 uncapped 120 Hz whole-window redraws per toast; plan
/// 261 S1), and Sonner's stack spring when two or more toasts overlap.
pub fn toast_stack_motion(item_count: usize, allow_motion: bool) -> ToastMotion {
    let base = ToastMotion::sonner();
    if !allow_motion || item_count <= 1 {
        ToastMotion {
            duration: Duration::ZERO,
            ..base
        }
    } else {
        base
    }
}

/// Live-region role for toasts: polite `Role::Status` matching Sonner's
/// `aria-live="polite"`, so screen readers announce toasts without interrupting.
pub fn toast_live_role() -> Role {
    Role::Status
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with an open modal dialog (gpui-base's, which the kit's
    /// Dialog hosts: a deferred, pointer-eating scrim) and the toaster.
    struct Page {
        toaster: gpui::Entity<Toaster>,
        /// An open dialog under the toasts, or none.
        dialog: bool,
        /// How often the dialog asked to close.
        dialog_closes: Rc<std::cell::Cell<usize>>,
        /// A Tab stop on the page, before the toasts.
        before: FocusHandle,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let closes = self.dialog_closes.clone();
            div()
                .size_full()
                .child(
                    gpui_base::Button::new("before")
                        .track_focus(&self.before)
                        .child("Before"),
                )
                .when(self.dialog, |page| {
                    page.child(
                        gpui_base::Dialog::new(cx)
                            .backdrop(div().size_full())
                            .popup(div().w(px(200.0)).h(px(100.0)))
                            .on_open_change(move |open, _, _, _| {
                                if !open {
                                    closes.set(closes.get() + 1);
                                }
                            }),
                    )
                })
                .child(self.toaster.clone())
        }
    }

    fn page(
        cx: &mut gpui::TestAppContext,
        dialog: bool,
    ) -> (gpui::Entity<Page>, &mut gpui::VisualTestContext) {
        use gpui::size;

        cx.update(gpui_base::init);
        let (page, window) = cx.add_window_view(|_, cx| Page {
            toaster: cx.new(Toaster::new),
            dialog,
            dialog_closes: Rc::new(std::cell::Cell::new(0)),
            before: cx.focus_handle(),
        });
        window.simulate_resize(size(px(800.0), px(600.0)));
        window.run_until_parked();
        (page, window)
    }

    fn show(page: &gpui::Entity<Page>, window: &mut gpui::VisualTestContext, toast: ToastData) {
        let toaster = page.read_with(window, |page, _| page.toaster.clone());
        window.update(|window, cx| {
            toaster.update(cx, |toaster, cx| toaster.show("toast", toast, window, cx));
        });
        window.run_until_parked();
    }

    fn showing(page: &gpui::Entity<Page>, window: &mut gpui::VisualTestContext) -> bool {
        page.read_with(window, |page, cx| {
            page.toaster.read(cx).contains(&"toast".into())
        })
    }

    fn ticking(page: &gpui::Entity<Page>, window: &mut gpui::VisualTestContext) -> bool {
        page.read_with(window, |page, cx| page.toaster.read(cx).ticking)
    }

    /// Lets `time` pass, one tick of the queue after the other.
    fn pass(window: &mut gpui::VisualTestContext, time: Duration) {
        for _ in 0..time.as_millis() / TICK.as_millis() {
            window.executor().advance_clock(TICK);
            window.run_until_parked();
        }
    }

    /// A one-second toast, and how often it closed by itself.
    fn one_second() -> (ToastData, Rc<std::cell::Cell<usize>>) {
        let closed = Rc::new(std::cell::Cell::new(0));
        let count = closed.clone();
        let mut toast = ToastData::new(ToastKind::Info, "Saved");
        toast.timeout = Some(Some(Duration::from_secs(1)));
        toast.on_auto_close = Some(Rc::new(move |_, _| count.set(count.get() + 1)));
        (toast, closed)
    }

    /// A window behind another one: the timer ran 20 times a second for as
    /// long as the toast stayed, hours behind a game.
    #[gpui::test]
    fn a_covered_windows_toast_rests_and_then_has_the_time_it_had_left(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::WindowVisibility;

        let (page, window) = page(cx, false);
        let (toast, closed) = one_second();
        show(&page, window, toast);
        // 400 ms to come in, then half of its second.
        pass(window, Duration::from_millis(900));
        window.simulate_visibility_change(WindowVisibility::Hidden);
        pass(window, TICK * 2);
        assert!(!ticking(&page, window), "nothing to wait for");
        window.executor().advance_clock(Duration::from_secs(3600));
        window.run_until_parked();
        assert!(showing(&page, window), "nobody saw the rest of it yet");

        window.simulate_visibility_change(WindowVisibility::Visible);
        window.run_until_parked();
        assert!(ticking(&page, window));
        pass(window, Duration::from_millis(350));
        assert!(
            showing(&page, window),
            "the hour away took none of its time"
        );
        pass(window, Duration::from_millis(500));
        assert!(!showing(&page, window));
        assert_eq!(closed.get(), 1);
        assert!(!ticking(&page, window));
    }

    #[gpui::test]
    fn a_toast_raised_behind_a_window_shows_its_whole_time_later(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility;

        let (page, window) = page(cx, false);
        window.simulate_visibility_change(WindowVisibility::Hidden);
        let (toast, closed) = one_second();
        show(&page, window, toast);
        pass(window, Duration::from_secs(5));
        assert!(!ticking(&page, window));
        assert!(showing(&page, window));

        window.simulate_visibility_change(WindowVisibility::Visible);
        pass(window, Duration::from_millis(900));
        assert!(showing(&page, window));
        assert_eq!(closed.get(), 0);
        pass(window, Duration::from_millis(400));
        assert!(!showing(&page, window));
        assert_eq!(closed.get(), 1);
    }

    /// One with a button stays until it is pressed: no timer meanwhile, and
    /// a timed toast beside it still goes on its own.
    #[gpui::test]
    fn a_toast_that_waits_for_a_press_runs_no_timer(cx: &mut gpui::TestAppContext) {
        let (page, window) = page(cx, false);
        let toaster = page.read_with(window, |page, _| page.toaster.clone());
        window.update(|window, cx| {
            let undo = ToastData::new(ToastKind::Info, "Hidden").action("Undo", |_, _| {});
            toaster.update(cx, |toaster, cx| toaster.show("undo", undo, window, cx));
        });
        pass(window, Duration::from_secs(1));
        assert!(!ticking(&page, window));
        window.executor().advance_clock(Duration::from_secs(60));

        let (toast, closed) = one_second();
        show(&page, window, toast);
        pass(window, Duration::from_millis(1200));
        assert!(showing(&page, window));
        pass(window, Duration::from_millis(600));
        assert!(!showing(&page, window));
        assert_eq!(closed.get(), 1);

        let undo_shows = |window: &mut gpui::VisualTestContext| {
            toaster.read_with(window, |toaster, _| toaster.contains(&"undo".into()))
        };
        assert!(undo_shows(window));
        assert!(!ticking(&page, window));
        window.update(|window, cx| {
            toaster.update(cx, |toaster, cx| {
                toaster.dismiss(&"undo".into(), window, cx);
            });
        });
        pass(window, Duration::from_millis(400));
        assert!(!undo_shows(window));
        assert!(toaster.read_with(window, |toaster, _| toaster.toasts.is_empty()));
        assert!(!ticking(&page, window));
    }

    /// Tabs from the page's stop to the toast's first button, and presses
    /// it with Enter (key down, then the key up its click fires on).
    fn tab_in_and_press(page: &gpui::Entity<Page>, window: &mut gpui::VisualTestContext) {
        let (before, toasts) = page.read_with(window, |page, cx| {
            (page.before.clone(), page.toaster.read(cx).focus.clone())
        });
        window.update(|window, cx| before.focus(window, cx));
        window.run_until_parked();
        for _ in 0..4 {
            window.update(|window, cx| window.focus_next(cx));
            window.run_until_parked();
            let on_a_button = window.update(|window, cx| {
                toasts.contains_focused(window, cx) && !toasts.is_focused(window)
            });
            if on_a_button {
                break;
            }
        }
        window.simulate_keystrokes("enter");
        window.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        window.run_until_parked();
    }

    fn focus_on_the_page(page: &gpui::Entity<Page>, window: &mut gpui::VisualTestContext) -> bool {
        let before = page.read_with(window, |page, _| page.before.clone());
        window.update(|window, _| before.is_focused(window))
    }

    /// Review of #3250: half of the close button stands outside the card,
    /// and a press there closed the dialog under the toast as well.
    #[gpui::test]
    fn closing_a_toast_over_a_dialog_leaves_the_dialog(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, point};

        let (page, window) = page(cx, true);
        show(&page, window, ToastData::new(ToastKind::Info, "Copied"));
        let card = window.debug_bounds("toast-card").expect("the toast");
        // The close button's half outside the card's top-left corner.
        window.simulate_click(
            point(card.left() - px(4.0), card.top() - px(4.0)),
            Modifiers::none(),
        );
        window.run_until_parked();
        assert!(!showing(&page, window), "the toast closed");
        let closes = page.read_with(window, |page, _| page.dialog_closes.get());
        assert_eq!(closes, 0, "the dialog stayed");
    }

    /// Review of #3250: Enter on Cancel dismissed the toast with the focus
    /// still on its button, on nothing.
    #[gpui::test]
    fn cancel_by_keyboard_hands_the_focus_back(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;

        let (page, window) = page(cx, false);
        let cancelled = Rc::new(Cell::new(0));
        let count = cancelled.clone();
        show(
            &page,
            window,
            ToastData::new(ToastKind::Error, "Upload failed")
                .cancel("Copy", move |_, _| count.set(count.get() + 1)),
        );
        tab_in_and_press(&page, window);
        assert_eq!(cancelled.get(), 1, "Enter pressed Cancel");
        assert!(!showing(&page, window));
        assert!(
            focus_on_the_page(&page, window),
            "the focus is back on the page"
        );
    }

    /// Review of #3250: the same for the close button.
    #[gpui::test]
    fn close_by_keyboard_hands_the_focus_back(cx: &mut gpui::TestAppContext) {
        let (page, window) = page(cx, false);
        show(&page, window, ToastData::new(ToastKind::Info, "Copied"));
        tab_in_and_press(&page, window);
        assert!(!showing(&page, window), "Enter pressed Close");
        assert!(
            focus_on_the_page(&page, window),
            "the focus is back on the page"
        );
    }

    /// The bug hunt (visual #4): a toast fired under an open dialog drew
    /// behind its scrim, and its Retry did nothing.
    #[gpui::test]
    fn a_toast_over_an_open_dialog_takes_its_press(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;

        use gpui::{Modifiers, point};

        let (page, window) = page(cx, true);
        let retried = Rc::new(Cell::new(0));
        let toaster = page.read_with(window, |page, _| page.toaster.clone());
        window.update(|window, cx| {
            let retried = retried.clone();
            let toast = ToastData::new(ToastKind::Error, "Upload failed")
                .action("Retry", move |_, _| retried.set(retried.get() + 1));
            toaster.update(cx, |toaster, cx| toaster.show("upload", toast, window, cx));
        });
        window.run_until_parked();
        let card = window.debug_bounds("toast-card").expect("the toast");
        // The Retry chip ends 17 px in from the card's right edge.
        window.simulate_click(
            point(card.right() - px(30.0), card.center().y),
            Modifiers::none(),
        );
        window.run_until_parked();
        assert_eq!(retried.get(), 1, "Retry ran over the dialog");
    }

    #[test]
    fn the_stack_fits_a_narrow_window() {
        assert_eq!(stack_width(1280.0), WIDTH);
        // Stream Manager at its 320 px minimum: 16 px each side.
        assert_eq!(stack_width(320.0), 288.0);
        assert_eq!(stack_width(100.0), 200.0);
    }

    #[test]
    fn toasts_use_polite_status_role_like_sonner() {
        assert_eq!(toast_live_role(), Role::Status);
    }

    #[test]
    fn stack_motion_is_instant_for_zero_or_one_toast_and_reduce_motion() {
        assert_eq!(toast_stack_motion(0, true).duration, Duration::ZERO);
        assert_eq!(toast_stack_motion(1, true).duration, Duration::ZERO);
        assert_eq!(toast_stack_motion(2, false).duration, Duration::ZERO);
        assert_eq!(
            toast_stack_motion(2, true).duration,
            ToastMotion::sonner().duration
        );
    }
}

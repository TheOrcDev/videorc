//! Dialog (`components/ui/dialog.tsx`): gpui-base's modal host for the
//! behaviour (focus trap, Escape cancels, a backdrop press dismisses the
//! topmost dialog, the AccessKit dialog role; Enter belongs to the focused
//! control), the dialog tier of the float glass: the panel radius, p-5,
//! flat and opaque, four widths, never wider or taller than the window less
//! 16 px on each side, the body scrolling.
//!
//! The screen holds a `DialogHandle` and opens it with
//! `handle.open(window, cx)`; focus moves into the dialog as it opens.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Div, ElementId, FocusHandle, FontWeight, IntoElement, ParentElement,
    Pixels, ScrollHandle, SharedString, Stateful, Window, WindowControlArea, canvas, div,
    prelude::*, px,
};
pub use gpui_base::{DialogChangeReason, DialogHandle};
use smallvec::SmallVec;

use crate::{
    chrome::SCRIM,
    icon::{IconName, icon},
    motion::{Glass, floating, presence},
    theme::{Appearance, FONT, hsla, resolve, with_alpha},
    tokens::{radius, size},
};

type OpenChange = Rc<dyn Fn(bool, DialogChangeReason, &mut Window, &mut App)>;

/// The four widths: sm 384 px (a rename, one question), md 448 px (the
/// default: confirmations, short forms), lg 576 px (forms, pickers, setup),
/// xl 768 px (review and media).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogSize {
    Sm,
    #[default]
    Md,
    Lg,
    Xl,
}

impl DialogSize {
    fn width(self) -> f32 {
        match self {
            DialogSize::Sm => 384.0,
            DialogSize::Md => 448.0,
            DialogSize::Lg => 576.0,
            DialogSize::Xl => 768.0,
        }
    }
}

#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    handle: DialogHandle,
    title: SharedString,
    description: Option<SharedString>,
    body: SmallVec<[AnyElement; 2]>,
    footer: SmallVec<[AnyElement; 2]>,
    size: DialogSize,
    /// Stacking index: a confirm over a card uses `1` so both stay open (L3 Forget).
    layer: usize,
    close_button: bool,
    /// An AlertDialog: answered only by its buttons or Escape.
    alert: bool,
    palette: bool,
    appearance: Option<Appearance>,
    initial_focus: Option<FocusHandle>,
    scroll: Option<ScrollHandle>,
    hold_top: bool,
    on_open_change: Option<OpenChange>,
}

impl Dialog {
    pub fn new(
        id: impl Into<ElementId>,
        handle: &DialogHandle,
        title: impl Into<SharedString>,
    ) -> Self {
        Dialog {
            id: id.into(),
            handle: handle.clone(),
            title: title.into(),
            description: None,
            body: SmallVec::new(),
            footer: SmallVec::new(),
            size: DialogSize::Md,
            layer: 0,
            close_button: true,
            alert: false,
            palette: false,
            appearance: None,
            initial_focus: None,
            scroll: None,
            hold_top: false,
            on_open_change: None,
        }
    }

    /// Stack above another open dialog without closing it. `0` is the default
    /// card; a Forget confirm over a person card uses `1` (L3). Escape and the
    /// backdrop hit the topmost layer first.
    pub fn layer(mut self, layer: usize) -> Self {
        self.layer = layer;
        self
    }

    /// Every real open/close, including Escape, backdrop and the close button.
    /// The shared focus restoration runs before this owner lifecycle callback.
    pub fn on_open_change(
        mut self,
        handler: impl Fn(bool, DialogChangeReason, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(handler));
        self
    }

    /// Where focus goes as the dialog opens (Radix's first field, or an
    /// `autoFocus`): a field inside it. Without one, the dialog itself.
    pub fn initial_focus(mut self, focus: FocusHandle) -> Self {
        self.initial_focus = Some(focus);
        self
    }

    /// Scrolls the body with this handle (a field in it that keeps its caret
    /// in view, [`Textarea::page`](crate::textarea::Textarea::page)).
    pub fn scroll_handle(mut self, handle: &ScrollHandle) -> Self {
        self.scroll = Some(handle.clone());
        self
    }

    /// Keeps the top edge where it is from the first key or press inside: a
    /// field that grows takes the space below it, then the body scrolls, and
    /// nothing moves under the person typing. Centred until then, and again
    /// when the window's height changes.
    pub fn hold_top(mut self) -> Self {
        self.hold_top = true;
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn size(mut self, size: DialogSize) -> Self {
        self.size = size;
        self
    }

    /// The footer's buttons, right-aligned, the primary last.
    pub fn footer(mut self, button: impl IntoElement) -> Self {
        self.footer.push(button.into_any_element());
        self
    }

    /// Hides the close button (an AlertDialog has none).
    pub fn close_button(mut self, shown: bool) -> Self {
        self.close_button = shown;
        self
    }

    /// An AlertDialog (`alert-dialog.tsx`, Base UI's): no close button, and
    /// a press on the backdrop leaves it open, so a stray click never drops
    /// a Delete or End-livestream question. Its buttons and Escape answer it.
    pub fn alert(mut self) -> Self {
        self.alert = true;
        self.close_button = false;
        self
    }

    /// CommandDialog owns its header, rows and footer on this one surface.
    pub(crate) fn palette(mut self) -> Self {
        self.palette = true;
        self.close_button = false;
        self.size = DialogSize::Lg;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl ParentElement for Dialog {
    /// The body, between the header and the footer; it scrolls.
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        // One focus handle per dialog, kept while it is rendered: focus goes
        // in when it opens and back where it was when it closes.
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| DialogFocus {
            inside: cx.focus_handle(),
            before: None,
            focused_open: false,
            initial_pending: false,
            top: None,
            held: None,
        });
        let focus = state.read(cx).inside.clone();
        let open = self.handle.is_open();
        // A dialog that mounts already open (for example `ConfirmDialog`,
        // which only mounts once a question is set) never sees a closed-to-open
        // `on_open_change` edge; move focus in on its first open frame so
        // Tab stays trapped inside the dialog and Escape dismisses it.
        if open && !state.read(cx).focused_open {
            let before = window.focused(cx);
            let inside = state.update(cx, |state, _| {
                state.before = before;
                state.focused_open = true;
                (state.top, state.held) = (None, None);
                state.inside.clone()
            });
            let target = self.initial_focus.clone().unwrap_or(inside);
            window.defer(cx, move |window, cx| target.focus(window, cx));
        } else if open && state.read(cx).initial_pending {
            // Opened through the handle: focus went to the dialog at once;
            // the field it starts on is this render's (the owner may have
            // built the field just before opening).
            state.update(cx, |state, _| state.initial_pending = false);
            if let Some(target) = self.initial_focus.clone() {
                window.defer(cx, move |window, cx| target.focus(window, cx));
            }
        } else if !open && state.read(cx).focused_open {
            let before = state.update(cx, |state, _| {
                state.focused_open = false;
                state.initial_pending = false;
                state.before.take()
            });
            if let Some(before) = before {
                window.defer(cx, move |window, cx| before.focus(window, cx));
            }
        }
        let shown = presence(
            SharedString::from(format!("{}/motion", self.id)),
            open,
            window,
            cx,
        );
        let progress = shown.progress;
        let viewport_height = window.viewport_size().height;
        // Another window height centres it again, for good.
        if state
            .read(cx)
            .held
            .is_some_and(|(_, height)| height != viewport_height)
        {
            state.update(cx, |state, _| state.held = None);
        }
        let held = state
            .read(cx)
            .held
            .filter(|_| self.hold_top)
            .map(|(top, _)| top);
        let max_height =
            (f32::from(viewport_height) - 16.0 - held.map_or(16.0, f32::from)).max(0.0);
        // `max-w-[calc(100%-2rem)]`: a narrow window (Stream Manager down to
        // 320 px) keeps the card, its close button and its footer inside.
        let width = surface_width(self.size, f32::from(window.viewport_size().width));

        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(6.0))
            .pr(px(if self.close_button { 28.0 } else { 0.0 }))
            .child(
                gpui_base::DialogTitle::new()
                    .text_size(px(16.0))
                    .line_height(px(16.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(t.foreground))
                    .child(self.title.clone()),
            )
            .children(self.description.map(|description| {
                gpui_base::DialogDescription::new()
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(hsla(t.muted_foreground))
                    // A text node, so a screen reader reads it.
                    .child(crate::label::static_text_with_id(
                        "dialog-description",
                        description,
                    ))
            }));
        let body = div()
            .id("dialog-body")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .when_some(self.scroll.as_ref(), |body, scroll| {
                body.track_scroll(scroll)
            })
            .flex()
            .flex_col()
            .gap(px(if self.palette { 0.0 } else { 12.0 }))
            .children(self.body);
        let footer = div()
            .flex()
            .flex_none()
            .justify_end()
            .gap(px(8.0))
            .children(self.footer);
        let close = self.close_button.then(|| {
            div()
                .absolute()
                .top(px(12.0))
                .right(px(12.0))
                .opacity(progress)
                .child(gpui_base::DialogClose::new().trigger(move |button| {
                    button
                        .size(px(size::CONTROL))
                        .rounded(px(radius::CHIP))
                        .hover(|style| style.bg(hsla(t.muted)))
                        .accessibility_label("Close")
                        .child(icon(IconName::X, 16.0, hsla(t.muted_foreground)))
                }))
        });
        let glass = Glass {
            fill: t.glass_float_dialog,
            rim: t.glass_float_rim,
            drop: t.glass_float_dialog_drop,
            radius: radius::PANEL,
        };
        let surface = floating(
            glass,
            progress,
            div()
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .gap(px(if self.palette { 0.0 } else { 20.0 }))
                .when(!self.palette, |surface| surface.child(header))
                .child(body)
                .child(footer),
        )
        .id("dialog-surface")
        .map(|surface| modal(surface, open))
        .occlude()
        .w(px(width))
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .p(px(if self.palette { 0.0 } else { 20.0 }))
        .font_family(FONT)
        .text_size(px(14.0))
        .text_color(hsla(t.popover_foreground))
        .when_some(held, |surface, top| surface.mt(top))
        .when(self.hold_top, |surface| {
            let (seen, key, press) = (state.clone(), state.clone(), state.clone());
            surface
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds: Bounds<Pixels>, _, window, cx| {
                            let height = window.viewport_size().height;
                            seen.update(cx, |state, _| state.top = Some((bounds.top(), height)));
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .capture_key_down(move |_, window, cx| {
                    key.update(cx, |state, _| state.hold(window.viewport_size().height));
                })
                .capture_any_mouse_down(move |_, window, cx| {
                    press.update(cx, |state, _| state.hold(window.viewport_size().height));
                })
        })
        .children(close);

        // Every open dialog takes its own backdrop press. A stacked dialog's
        // backdrop covers the one below and stops the press, so only the
        // topmost closes (a layer-0 dialog passed `false` here, and no plain
        // dialog, the Command Palette included, closed from its backdrop).
        let dialog = gpui_base::Dialog::new(cx)
            .focus_handle(focus)
            .accessibility_label(self.title)
            .layer(self.layer, true)
            // Enter is the focused control's, as in Radix: gpui-base's Confirm
            // closed the dialog on key down, so a focused footer button
            // ("End livestream", "Delete") cancelled instead of acting. The
            // Confirm goes on to the focused button, which arms its own
            // Enter click; a field's dialog answers it (`submit_on_enter`).
            .on_ok(|_, _, cx| {
                cx.propagate();
                false
            })
            // The toolbar band stays the window's drag area under the scrim.
            .dismiss_below_y(px(size::TOOLBAR))
            .backdrop(
                div()
                    .size_full()
                    .bg(hsla(with_alpha(SCRIM, progress)))
                    .window_control_area(WindowControlArea::Drag),
            )
            .when(held.is_some(), |dialog| dialog.items_start())
            .popup(surface);
        if open || !shown.should_render() {
            dialog
                .close_on_backdrop_press(!self.alert)
                .handle(self.handle)
                .on_open_change(move |open, reason, window, cx| {
                    if open {
                        let before = window.focused(cx);
                        let inside = state.update(cx, |state, _| {
                            if !state.focused_open {
                                state.before = before;
                                state.focused_open = true;
                                state.initial_pending = true;
                                (state.top, state.held) = (None, None);
                            }
                            state.inside.clone()
                        });
                        inside.focus(window, cx);
                    } else if let Some(before) = state.update(cx, |state, _| {
                        state.focused_open = false;
                        state.initial_pending = false;
                        state.before.take()
                    }) {
                        before.focus(window, cx);
                    }
                    if let Some(handler) = &self.on_open_change {
                        handler(open, reason, window, cx);
                    }
                })
        } else {
            // Closed, fading out: gpui-base would drop it this frame, so it
            // stays up, open, for the exit, and takes no Escape or backdrop.
            dialog
                .open(true)
                .close_on_escape(false)
                .close_on_backdrop_press(false)
        }
    }
}

/// A dialog's width in a window this wide: its size, never closer than
/// 16 px to either side, and never under 200 px.
fn surface_width(size: DialogSize, viewport_width: f32) -> f32 {
    size.width().min((viewport_width - 32.0).max(200.0))
}

/// The page behind an open dialog is left out of the accessibility tree, as
/// Radix's `aria-hidden` on the rest of the page. `aria_modal` is Videorc's
/// gpui-pre patch, which this repo does not build with: the kit's
/// `aria-modal` feature turns it on where the patch is (Videorc's kit).
#[cfg(feature = "aria-modal")]
fn modal(surface: Stateful<Div>, open: bool) -> Stateful<Div> {
    surface.when(open, |surface| surface.aria_modal())
}

#[cfg(not(feature = "aria-modal"))]
fn modal(surface: Stateful<Div>, _open: bool) -> Stateful<Div> {
    surface
}

/// A dialog's focus: its own handle, what had focus before it opened,
/// whether this open cycle already moved focus in, and whether its
/// `initial_focus` field still has to take it (opened through the handle).
/// And its top edge at this open's last frame, with the one
/// [`Dialog::hold_top`] keeps, each with the window height it was taken at.
struct DialogFocus {
    inside: FocusHandle,
    before: Option<FocusHandle>,
    focused_open: bool,
    initial_pending: bool,
    top: Option<(Pixels, Pixels)>,
    held: Option<(Pixels, Pixels)>,
}

impl DialogFocus {
    /// Keeps the top edge the person sees; before a frame at this window
    /// height has shown one there is none to keep.
    fn hold(&mut self, viewport_height: Pixels) {
        if self.held.is_none()
            && let Some((top, height)) = self.top
            && height == viewport_height
        {
            self.held = Some((top.max(px(16.0)), height));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, Entity, FocusHandle, IntoElement, KeyUpEvent, Keystroke, Modifiers, ParentElement,
        Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px, size,
    };

    use super::{Dialog, DialogHandle, DialogSize};

    /// One dialog (Md, 448 px), its footer button counting presses, and
    /// optionally a second dialog stacked on it.
    struct Page {
        handle: DialogHandle,
        stacked: DialogHandle,
        button: FocusHandle,
        presses: usize,
        alert: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let press = cx.listener(|page, _: &gpui::ClickEvent, _, cx| {
                page.presses += 1;
                cx.notify();
            });
            let first = Dialog::new("first", &self.handle, "End livestream?").footer(
                gpui_base::Button::new("end")
                    .track_focus(&self.button)
                    .on_click(press)
                    .child("End livestream"),
            );
            div()
                .size_full()
                .child(if self.alert { first.alert() } else { first })
                .child(
                    Dialog::new("second", &self.stacked, "Forget?")
                        .size(DialogSize::Sm)
                        .layer(1),
                )
        }
    }

    fn open(cx: &mut TestAppContext, width: f32) -> (Entity<Page>, &mut VisualTestContext) {
        cx.update(gpui_base::init);
        let (page, window) = cx.add_window_view(|_, cx| Page {
            handle: DialogHandle::new(false),
            stacked: DialogHandle::new(false),
            button: cx.focus_handle(),
            presses: 0,
            alert: false,
        });
        window.simulate_resize(size(px(width), px(600.0)));
        window.run_until_parked();
        let handle = page.read_with(window, |page, _| page.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        window.run_until_parked();
        (page, window)
    }

    fn is_open(page: &Entity<Page>, window: &mut VisualTestContext) -> (bool, bool) {
        page.read_with(window, |page, _| {
            (page.handle.is_open(), page.stacked.is_open())
        })
    }

    /// The bug hunt (visual #1): a press on the scrim never closed a plain
    /// (layer 0) dialog, the Command Palette included.
    #[gpui::test]
    fn a_backdrop_press_closes_a_plain_dialog(cx: &mut TestAppContext) {
        let (page, window) = open(cx, 800.0);
        assert_eq!(is_open(&page, window), (true, false));
        // Below the 40 px toolbar band, well outside the centred card.
        window.simulate_click(point(px(20.0), px(560.0)), Modifiers::none());
        window.run_until_parked();
        assert_eq!(is_open(&page, window), (false, false));
    }

    /// Over a stacked dialog, the press closes only the topmost.
    #[gpui::test]
    fn a_backdrop_press_closes_only_the_topmost_dialog(cx: &mut TestAppContext) {
        let (page, window) = open(cx, 800.0);
        let stacked = page.read_with(window, |page, _| page.stacked.clone());
        window.update(|window, cx| stacked.open(window, cx));
        window.run_until_parked();
        assert_eq!(is_open(&page, window), (true, true));
        window.simulate_click(point(px(20.0), px(560.0)), Modifiers::none());
        window.run_until_parked();
        assert_eq!(is_open(&page, window), (true, false));
    }

    /// An AlertDialog (Delete, End livestream) stays for its answer, as
    /// Base UI's does: a backdrop press leaves it open.
    #[gpui::test]
    fn a_backdrop_press_leaves_an_alert_dialog_open(cx: &mut TestAppContext) {
        let (page, window) = open(cx, 800.0);
        page.update(window, |page, cx| {
            page.alert = true;
            cx.notify();
        });
        window.run_until_parked();
        window.simulate_click(point(px(20.0), px(560.0)), Modifiers::none());
        window.run_until_parked();
        assert_eq!(is_open(&page, window), (true, false));
    }

    /// The bug hunt (visual #2): Enter on a focused footer button closed the
    /// dialog on key down, so "End livestream" cancelled instead of acting.
    #[gpui::test]
    fn enter_on_a_focused_button_presses_it(cx: &mut TestAppContext) {
        let (page, window) = open(cx, 800.0);
        let button = page.read_with(window, |page, _| page.button.clone());
        window.update(|window, cx| button.focus(window, cx));
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
        window.run_until_parked();
        let presses = page.read_with(window, |page, _| page.presses);
        assert_eq!(presses, 1, "Enter pressed the focused button once");
        assert_eq!(is_open(&page, window), (true, false));
    }

    /// A dialog that holds its top, its body as tall as `height`.
    struct Growing {
        handle: DialogHandle,
        height: f32,
    }

    impl Render for Growing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                Dialog::new("growing", &self.handle, "Go live")
                    .hold_top()
                    .child(div().h(px(self.height)).flex_none()),
            )
        }
    }

    /// W404: a centred dialog moved up under the person typing whenever its
    /// text field grew a row.
    #[gpui::test]
    fn a_dialog_that_holds_its_top_grows_downwards(cx: &mut TestAppContext) {
        cx.update(gpui_base::init);
        let (page, window) = cx.add_window_view(|_, _| Growing {
            handle: DialogHandle::new(false),
            height: 100.0,
        });
        window.simulate_resize(size(px(800.0), px(600.0)));
        window.run_until_parked();
        let handle = page.read_with(window, |page, _| page.handle.clone());
        window.update(|window, cx| handle.open(window, cx));
        window.run_until_parked();
        let grow = |height: f32, window: &mut VisualTestContext| {
            page.update(window, |page, cx| {
                page.height = height;
                cx.notify();
            });
            window.run_until_parked();
            window
                .executor()
                .advance_clock(std::time::Duration::from_secs(1));
            window.update(|window, _| window.refresh());
            window.run_until_parked();
            window
                .debug_bounds("floating-glass")
                .expect("the dialog's glass")
        };
        // Until something is pressed it stays centred, whatever arrives.
        let short = grow(100.0, window);
        let opened = grow(140.0, window);
        assert!(opened.top() < short.top());
        window.simulate_click(opened.center(), Modifiers::none());
        let taller = grow(180.0, window);
        assert_eq!(taller.top(), opened.top());
        assert_eq!(taller.bottom(), opened.bottom() + px(40.0));
        // As far as the window goes; then the body scrolls.
        let full = grow(2000.0, window);
        assert_eq!(full.top(), opened.top());
        assert_eq!(full.bottom(), px(600.0 - 16.0));
        // Shorter again: still no move.
        assert_eq!(grow(100.0, window).top(), opened.top());
        // Another window height centres it again.
        window.simulate_resize(size(px(800.0), px(500.0)));
        let resized = grow(100.0, window);
        assert_eq!(resized.center().y, px(250.0));
        // And back at the first height the old edge is not taken up again.
        window.simulate_resize(size(px(800.0), px(600.0)));
        assert_eq!(grow(100.0, window).center().y, px(300.0));
        // Nor by the next opening, which holds its own.
        window.simulate_click(opened.center(), Modifiers::none());
        let kept = grow(180.0, window);
        assert_ne!(kept.center().y, px(300.0));
        window.update(|window, cx| handle.close(window, cx));
        for _ in 0..3 {
            window.run_until_parked();
            window
                .executor()
                .advance_clock(std::time::Duration::from_secs(1));
            window.update(|window, _| window.refresh());
        }
        window.update(|window, cx| handle.open(window, cx));
        assert_eq!(grow(100.0, window).center().y, px(300.0));
    }

    /// The bug hunt (visual #3): a 448 px dialog in a 320 px Stream Manager
    /// ran past both sides, its close button and footer cut off.
    #[gpui::test]
    fn a_dialog_stays_inside_a_narrow_window(cx: &mut TestAppContext) {
        let (_, window) = open(cx, 320.0);
        let glass = window
            .debug_bounds("floating-glass")
            .expect("the dialog's glass");
        // The glass grows from 98 % as it enters: allow its 1 % inset.
        assert!(
            glass.left() >= px(14.0) && glass.right() <= px(306.0),
            "the card keeps 16 px from each side: {glass:?}"
        );
    }
}

//! Textarea (`components/ui/textarea.tsx`): gpui-base's multi-line editor for
//! the behaviour (editing, selection, IME, undo, copy and paste, soft wrap,
//! the AccessKit text role), the desktop control look: 14 px text at every
//! width, a recessed fill, the chip radius, a 64 px minimum height and a
//! 3 px focus ring.
//!
//! The text lives in a `TextareaState` entity the screen owns
//! (`cx.new(|cx| TextareaState::new(window, cx).placeholder("Notes"))`),
//! which emits `InputEvent::Change`, `PressEnter`, `Focus` and `Blur`.
//!
//! Notes and other full-bleed surfaces call [`Textarea::plain`] to drop the
//! fill, rim and ring (Electron's `bg-transparent border-0 focus-visible:ring-0`).
//!
//! A right-click opens the same menu as [`Input`](crate::input::Input)'s
//! (`text_menu`): spelling suggestions, then Cut, Copy, Paste and Select All,
//! as the browser's native menu did on Electron's `<textarea>`.
//!
//! A long text: [`Textarea::grow`] sizes the field by its rows between two
//! limits, [`Textarea::resizable`] adds a handle at the bottom edge, and
//! [`Textarea::page`] names the pane around the field, so the caret's line
//! stays in view when the field reaches past it. Every multi-line field keeps
//! still under the pointer: gpui-base scrolls while the button is down within
//! 16 px *inside* an edge, at 750 px a second and more, which in a field of a
//! few rows is nearly everywhere. The kit scrolls only once the pointer has
//! left the text, slowly at first ([`select_speed`]).

use std::{collections::HashMap, time::Duration};

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, ElementId, Entity, Focusable, Hitbox, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, ScrollHandle, SharedString, Size, Task, Window, canvas, div, point, prelude::*,
    px,
};
pub use gpui_base::input::TextareaState;
use gpui_base::input::{InputAccessibility, InputEditorStyle};

use crate::{
    chrome::ring_outline,
    theme::{Appearance, FONT, faded_over, ground, hsla, resolve, with_alpha},
    tokens::{Color, radius},
};

/// Default text size: React's `text-sm`.
const TEXT: f32 = 14.0;
/// React's `min-h-16`.
const MIN_HEIGHT: f32 = 64.0;
/// A row of 14 px text.
const ROW: f32 = 20.0;
/// The field's padding and border above and below its text.
const FRAME: f32 = 18.0;
/// The most of the window a field takes by growing, and by its handle.
const GROW_SHARE: f32 = 0.4;
const DRAG_SHARE: f32 = 0.6;
/// The room under a field for the line that says what is wrong with it.
const MESSAGE: f32 = 36.0;
/// How far inside its edges gpui-base's editor starts to scroll while the
/// button is down (`AutoScroll::compute_delta`'s `INNER_ZONE`).
const EDITOR_EDGE: f32 = 16.0;
/// One step of the kit's own scrolling while selecting.
const SELECT_TICK: Duration = Duration::from_millis(16);

/// The height of a field that grows with its text: its rows between the two
/// limits, and never more than its share of the window (but its least rows).
fn grown_height(rows: usize, (least, most): (usize, usize), window_height: f32) -> f32 {
    let fits = ((window_height * GROW_SHARE - FRAME) / ROW).floor() as usize;
    let most = most.min(fits).max(least);
    rows.clamp(least, most) as f32 * ROW + FRAME
}

/// The height the handle gives: at least the plain field's, at most its share
/// of the window.
fn dragged_height(height: f32, window_height: f32) -> f32 {
    let most = (window_height * DRAG_SHARE).max(MIN_HEIGHT);
    height.clamp(MIN_HEIGHT, most)
}

/// How far the text scrolls in one [`SELECT_TICK`] with the pointer this far
/// outside it: eight rows a second at the edge, sixty at most.
fn select_speed(distance: f32) -> f32 {
    let a_second = (160.0 + distance * 8.0).min(1200.0);
    a_second * SELECT_TICK.as_secs_f32()
}

/// The heights people gave their fields, by field, while the app is open.
#[derive(Default)]
struct Heights(HashMap<ElementId, f32>);

impl gpui::Global for Heights {}

impl Hold {
    fn release(&mut self) {
        self.selecting = false;
        self.scrolling = None;
    }

    /// The pointer went down: what a later [`Hold::check`] compares with.
    fn press(&mut self, window: &Window) {
        self.window = (window.is_window_active(), window.viewport_size());
    }

    /// Ends what the button holds once its release may never be heard here:
    /// the window went inactive or changed its size, or the text lost the
    /// focus (the handle needs none). The editor ends its own gesture then.
    fn check(&mut self, focused: bool, window: &Window) {
        let (active, size) = self.window;
        self.press(window);
        let left = (active && !window.is_window_active()) || size != window.viewport_size();
        if left {
            self.resizing = None;
        }
        if left || !focused {
            self.release();
        }
    }
}

/// Whether the field's text, or a selection in it, has the focus.
fn has_focus(state: &Entity<TextareaState>, window: &Window, cx: &App) -> bool {
    let state = state.read(cx);
    state.focus_handle(cx).is_focused(window) || state.has_selection_focus(window, cx)
}

/// What a field remembers between its frames.
#[derive(Default)]
struct Hold {
    /// The button went down on the text and has not come up.
    selecting: bool,
    /// Where the pointer really is while the text scrolls after it.
    pointer: Option<MouseMoveEvent>,
    /// The kit's own move event is on its way to the editor.
    replaying: bool,
    scrolling: Option<Task<()>>,
    /// The text's length and the caret at the last frame.
    seen: Option<(usize, usize)>,
    /// Frames left to bring the caret's line into view after a change.
    reveal: u8,
    /// The handle is held: from the pointer to the field's bottom edge, and
    /// where the pointer is.
    resizing: Option<(Pixels, Pixels)>,
    /// The field's bottom edge at the last frame.
    bottom: Pixels,
    /// Whether the window was active, and its size, at the last look.
    window: (bool, Size<Pixels>),
}

#[derive(IntoElement)]
pub struct Textarea {
    id: ElementId,
    state: Entity<TextareaState>,
    disabled: bool,
    invalid: bool,
    plain: bool,
    text_size: Option<Pixels>,
    /// A call site's `min-h-*` over the 64 px default.
    min_height: Option<f32>,
    /// The least and most rows it grows between.
    grow: Option<(usize, usize)>,
    resizable: bool,
    page: Option<ScrollHandle>,
    ground: Option<Color>,
    accessibility_label: Option<SharedString>,
    appearance: Option<Appearance>,
}

impl Textarea {
    pub fn new(id: impl Into<ElementId>, state: &Entity<TextareaState>) -> Self {
        Textarea {
            id: id.into(),
            state: state.clone(),
            disabled: false,
            invalid: false,
            plain: false,
            text_size: None,
            min_height: None,
            grow: None,
            resizable: false,
            page: None,
            ground: None,
            accessibility_label: None,
            appearance: None,
        }
    }

    /// The least height instead of `min-h-16` (Stream details' description
    /// is `min-h-20`: 80).
    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = Some(height);
        self
    }

    /// As tall as its text between `least` and `most` rows, and at most 40 %
    /// of the window; a longer text scrolls inside.
    pub fn grow(mut self, least: usize, most: usize) -> Self {
        self.grow = Some((least, most.max(least)));
        self
    }

    /// A handle at the bottom edge drags the field taller or shorter. The
    /// height stays while the app is open, by the field's id.
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    /// The pane the field scrolls in: it follows the caret when an edit or a
    /// key takes the caret's line past the pane's edge.
    pub fn page(mut self, page: &ScrollHandle) -> Self {
        self.page = Some(page.clone());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `aria-invalid`: the destructive rim and ring.
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// No recessed fill, rim or focus ring: a teleprompter or other full-bleed
    /// surface (Notes). Padding and type size stay with the caller or
    /// [`Textarea::text_size`].
    pub fn plain(mut self, plain: bool) -> Self {
        self.plain = plain;
        self
    }

    /// Overrides the default 14 px text (Notes' sm / md / lg scales).
    pub fn text_size(mut self, size: impl Into<Pixels>) -> Self {
        self.text_size = Some(size.into());
        self
    }

    /// The colour the field sits on, for the disabled pre-blend.
    pub fn ground(mut self, ground: Color) -> Self {
        self.ground = Some(ground);
        self
    }

    /// The name a screen reader reads when no label names the field.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Textarea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let ground = ground(self.ground, t);
        let disabled = self.disabled;
        let plain = self.plain;
        let fade = |color: Color| {
            if disabled {
                faded_over(color, ground, 0.5)
            } else {
                color
            }
        };
        let text_size = self.text_size.unwrap_or(px(TEXT));
        let line_height = if plain { text_size * 1.45 } else { px(20.0) };
        let focused = has_focus(&self.state, window, cx);
        let window_height = f32::from(window.viewport_size().height);
        let rows = self.state.read(cx).display_map().wrap_row_count();
        let height = self
            .resizable
            .then(|| cx.try_global::<Heights>()?.0.get(&self.id).copied())
            .flatten()
            .map(|height| dragged_height(height, window_height))
            .or_else(|| {
                self.grow
                    .map(|limits| grown_height(rows, limits, window_height))
            });
        let hold = window.use_keyed_state(
            SharedString::from(format!("{}/hold", self.id)),
            cx,
            |_, _| Hold::default(),
        );
        if hold.read(cx).selecting || hold.read(cx).resizing.is_some() {
            hold.update(cx, |hold, _| {
                hold.check(focused, window);
                if disabled {
                    hold.release();
                    hold.resizing = None;
                }
            });
        }
        self.state.update(cx, |state, cx| {
            // The editor keeps a row clear above the caret, so typing in the
            // first row on screen moved the text down under it.
            state.set_cursor_surrounding_lines(Some(0), window, cx);
            if state.presentation().is_disabled() != disabled {
                state.set_disabled(disabled, cx);
            }
            state.set_editor_style(InputEditorStyle {
                foreground: hsla(fade(t.foreground)),
                muted_foreground: hsla(fade(t.muted_foreground)),
                background: gpui::transparent_black(),
                border: gpui::transparent_black(),
                selection: hsla(with_alpha(t.foreground, 0.2)),
                caret: hsla(t.foreground),
                ..Default::default()
            });
        });
        let (rim, focus_rim, focus_ring) = if plain {
            (
                with_alpha(t.border, 0.0),
                with_alpha(t.border, 0.0),
                with_alpha(t.border, 0.0),
            )
        } else if self.invalid {
            (t.destructive, t.destructive, with_alpha(t.destructive, 0.2))
        } else {
            (with_alpha(t.border, 0.0), t.ring, with_alpha(t.ring, 0.3))
        };
        let fill = if plain {
            gpui::transparent_black()
        } else {
            hsla(fade(with_alpha(t.input, 0.5)))
        };
        let menu_id = SharedString::from(format!("{}/text-menu", self.id));
        let id = self.id.clone();
        let mut frame = gpui_base::InputBase::new(self.id)
            .semantic_owner(self.state.entity_id())
            .focused(focused)
            .disabled(disabled)
            .role(gpui_base::RoleOverride::Presentational)
            .flex()
            .relative()
            .w_full()
            .min_w(px(0.0))
            .when(plain, |frame| frame.flex_1().h_full().min_h(px(0.0)))
            .when(!plain, |frame| {
                frame.min_h(px(self.min_height.unwrap_or(MIN_HEIGHT)))
            })
            // In a dialog or a page's column the field keeps its height; the
            // pane around it scrolls.
            .when_some(height, |frame, height| {
                frame.h(px(height)).min_h(px(height)).flex_none()
            })
            .px(if plain { px(0.0) } else { px(10.0) })
            .py(if plain { px(0.0) } else { px(8.0) })
            .rounded(if plain { px(0.0) } else { px(radius::CHIP) })
            .border_1()
            .border_color(hsla(rim))
            .bg(fill)
            .font_family(FONT)
            .text_size(text_size)
            .line_height(line_height)
            .text_color(hsla(fade(t.foreground)))
            .styles(|styles| styles.focused(|style| style.border_color(hsla(focus_rim))));
        if focused && !plain {
            frame = frame.child(ring_outline(focus_ring, radius::CHIP));
        }
        // The editor only reaches the accessibility tree once it is given its semantics (as `Input` does): without this
        // a multi-line field has no node, no name and no text for a screen reader or the UI driver (the Notes window's
        // editor, P1038). The label is the field's own, set by the call site.
        let semantics = InputAccessibility::new(Some(gpui::Role::MultilineTextInput))
            .with_label(self.accessibility_label.clone());
        self.state
            .update(cx, |state, _| state.set_accessibility(semantics));
        if let Some(label) = self.accessibility_label {
            frame = frame.accessibility_label(label);
        }
        // The field's right-click menu (`text_menu`), as `Input`'s: a
        // right-click focuses the field first, so the menu's rows act on it
        // and focus comes back to it. A disabled field offers none.
        if !disabled {
            let focus = self.state.read(cx).focus_handle(cx);
            frame = frame.on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| {
                focus.focus(window, cx);
            });
            let state = self.state.clone();
            frame = crate::context_menu::attach(
                frame,
                menu_id,
                move |window, cx| crate::input::build_text_menu(&state, window, cx),
                window,
                cx,
            );
        }
        // Before the editor, so its capture listener hears the pointer first.
        frame = frame
            .children((!disabled).then(|| hold_still(&self.state, &hold)))
            .child(self.state.clone())
            .child(keep_in_view(
                &self.state,
                &hold,
                self.page,
                self.grow.map(|_| rows),
            ));
        if self.resizable && !disabled {
            frame = frame
                .child(follow_handle(id, &hold))
                .child(resize_handle(&hold, hsla(t.muted_foreground)));
        }
        frame
    }
}

/// Moves the pointer the editor hears of out of its scrolling edges, and
/// scrolls here once the pointer is outside the text.
fn hold_still(state: &Entity<TextareaState>, hold: &Entity<Hold>) -> impl IntoElement {
    let (state, hold) = (state.clone(), hold.clone());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox: Hitbox, window, _| {
            window.on_mouse_event({
                let (state, hold) = (state.clone(), hold.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        hold.update(cx, |hold, _| hold.release());
                    } else if event.button == MouseButton::Left
                        // Heard after the editor: a press its scrollbar takes
                        // stops there.
                        && hitbox.is_hovered(window)
                        && state.read(cx).input_bounds().contains(&event.position)
                    {
                        hold.update(cx, |hold, _| {
                            hold.press(window);
                            hold.selecting = true;
                        });
                    }
                }
            });
            // Up, or out of the window: the editor ends its selecting too.
            window.on_mouse_event({
                let hold = hold.clone();
                move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        hold.update(cx, |hold, _| hold.release());
                    }
                }
            });
            window.on_mouse_event({
                let hold = hold.clone();
                move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        hold.update(cx, |hold, _| hold.release());
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || !hold.read(cx).selecting
                    || hold.read(cx).replaying
                {
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    hold.update(cx, |hold, _| hold.release());
                } else {
                    hold.update(cx, |hold, _| hold.pointer = Some(event.clone()));
                    let outside = select_step(&state, &hold, window, cx);
                    if !outside {
                        hold.update(cx, |hold, _| hold.scrolling = None);
                    } else if hold.read(cx).scrolling.is_none() {
                        let task = window.spawn(cx, {
                            let (state, hold) = (state.downgrade(), hold.downgrade());
                            async move |cx| {
                                loop {
                                    cx.background_executor().timer(SELECT_TICK).await;
                                    let (Some(state), Some(hold)) =
                                        (state.upgrade(), hold.upgrade())
                                    else {
                                        break;
                                    };
                                    let on = cx.update(|window, cx| {
                                        let focused = has_focus(&state, window, cx);
                                        hold.update(cx, |hold, _| hold.check(focused, window));
                                        hold.read(cx).selecting
                                            && select_step(&state, &hold, window, cx)
                                    });
                                    if !on.unwrap_or(false) {
                                        break;
                                    }
                                }
                            }
                        });
                        hold.update(cx, |hold, _| hold.scrolling = Some(task));
                    }
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// One step of selecting with the pointer held down: scrolls when it is
/// outside the text, then tells the editor of a pointer at the same row away
/// from its scrolling edges. Returns whether the pointer is outside.
fn select_step(
    state: &Entity<TextareaState>,
    hold: &Entity<Hold>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(mut event) = hold.read(cx).pointer.clone() else {
        return false;
    };
    let text = state.read(cx).input_bounds();
    let row = f64::from(state.read(cx).line_height().map_or(ROW, f32::from));
    let (y, height) = (
        f32::from(event.position.y - text.top()),
        f32::from(text.size.height),
    );
    let (above, below) = (-y, y - height);
    let scroll = if above > 0.0 {
        f64::from(select_speed(above))
    } else if below > 0.0 {
        -f64::from(select_speed(below))
    } else {
        // A row the edge cuts comes whole into view, as a press on it does.
        let offset = state.read(cx).scroll_y_f64();
        let top = ((f64::from(y) - offset) / row).floor() * row + offset;
        let bottom = top + row - f64::from(height);
        if top < 0.0 && f64::from(height) >= row {
            -top
        } else if bottom > 0.0 && f64::from(height) >= row {
            -bottom
        } else {
            0.0
        }
    };
    if scroll != 0.0 {
        state.update(cx, |state, cx| state.scroll_by_y_f64(scroll, cx));
    }
    let edge = EDITOR_EDGE.min(height / 2.0);
    event.position.y = text.top() + px(y.clamp(edge, height - edge));
    let hold = hold.clone();
    // An event inside an event finds no listeners: after this one.
    window.defer(cx, move |window, cx| {
        if !hold.read(cx).selecting {
            return;
        }
        hold.update(cx, |hold, _| hold.replaying = true);
        window.dispatch_event(PlatformInput::MouseMove(event), cx);
        hold.update(cx, |hold, _| hold.replaying = false);
    });
    above > 0.0 || below > 0.0
}

/// After an edit or a key: the caret's line in view in the field, then in its
/// pane, where the whole field comes with it when it fits, so a line under it
/// that says what is wrong shows too. gpui-base aims a paste at the
/// height the text had before it, so a long one left the caret out of sight
/// until the next key. Only a change does this: a wheel in between is left
/// alone.
fn keep_in_view(
    state: &Entity<TextareaState>,
    hold: &Entity<Hold>,
    page: Option<ScrollHandle>,
    rows: Option<usize>,
) -> impl IntoElement {
    let (state, hold) = (state.clone(), hold.clone());
    canvas(
        |_, _, _| (),
        move |frame: Bounds<Pixels>, _, window, cx| {
            let field = state.read(cx);
            // The first layout, or a new width, wrapped to another count.
            let rewrapped = rows.is_some_and(|rows| rows != field.display_map().wrap_row_count());
            let now = (field.text().len(), field.cursor());
            let focused = field.focus_handle(cx).is_focused(window);
            // Select All moves nothing, as in the editor.
            let all = field.selected_range().len() == field.text().len() && now.0 > 0;
            let caret = field.prepaint_caret_geometry();
            let offset = field.scroll_y_f64();
            if rewrapped {
                window.defer(cx, |window, _| window.refresh());
            }
            let reveal = hold.update(cx, |hold, _| {
                let changed = hold.seen.is_some_and(|seen| seen != now);
                hold.seen = Some(now);
                if !focused || hold.selecting || all {
                    hold.reveal = 0;
                } else if changed {
                    hold.reveal = 3;
                }
                hold.reveal
            });
            let (true, Some(caret)) = (reveal > 0, caret) else {
                return;
            };
            let (line, text) = (caret.cursor_bounds(), caret.input_bounds());
            let line = Bounds::new(
                point(line.left(), line.center().y - caret.line_height() / 2.0),
                gpui::size(line.size.width, caret.line_height()),
            );
            let left = if let Some(delta) = into_view(line, text) {
                let state = state.clone();
                window.defer(cx, move |_, cx| {
                    state.update(cx, |state, cx| {
                        state.set_scroll_y_f64(offset + f64::from(delta), cx)
                    })
                });
                reveal - 1
            } else {
                if let Some(page) = page
                    && let Some(delta) = into_view(line.dilate(px(8.0)), page.bounds())
                {
                    let mut whole = frame.dilate(px(8.0));
                    whole.size.height += px(MESSAGE);
                    let fits = whole.size.height <= page.bounds().size.height;
                    let delta = fits
                        .then(|| into_view(whole, page.bounds()))
                        .flatten()
                        .unwrap_or(delta);
                    let at = page.offset();
                    page.set_offset(point(at.x, at.y + px(delta)));
                    window.defer(cx, |window, _| window.refresh());
                }
                0
            };
            hold.update(cx, |hold, _| hold.reveal = left);
        },
    )
    .absolute()
    .inset_0()
}

/// How far `line` has to move to lie inside `view`; `None` when it does.
fn into_view(line: Bounds<Pixels>, view: Bounds<Pixels>) -> Option<f32> {
    let (above, below) = (
        f32::from(view.top() - line.top()),
        f32::from(line.bottom() - view.bottom()),
    );
    // Half a pixel is layout's rounding.
    if above > 0.5 {
        Some(above)
    } else if below > 0.5 {
        Some(-below)
    } else {
        None
    }
}

/// The handle in the field's bottom padding: a short bar that follows the
/// pointer. A press on it leaves the focus and the selection alone.
fn resize_handle(hold: &Entity<Hold>, color: gpui::Hsla) -> impl IntoElement {
    let hold = hold.clone();
    div()
        .group(RESIZE_GROUP)
        .debug_selector(|| "textarea-resize".into())
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(-3.0))
        .h(px(11.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor(CursorStyle::ResizeUpDown)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            hold.update(cx, |hold, _| {
                hold.press(window);
                let grab = hold.bottom - event.position.y;
                hold.resizing = Some((grab, event.position.y));
            });
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            div()
                .w(px(32.0))
                .h(px(3.0))
                .rounded_full()
                .bg(color.opacity(0.4))
                .group_hover(RESIZE_GROUP, move |style| style.bg(color.opacity(0.9))),
        )
}

const RESIZE_GROUP: &str = "textarea-resize";

/// Gives the field the height the handle's pointer asks for. A dialog keeps
/// itself centred, so its field's top moves while it grows: the height is
/// measured again on every frame until the edge is under the pointer.
fn follow_handle(id: ElementId, hold: &Entity<Hold>) -> impl IntoElement {
    let hold = hold.clone();
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, cx| {
            // `inset_0` lies inside the 1 px border.
            let (top, bottom) = (bounds.top() - px(1.0), bounds.bottom() + px(1.0));
            hold.update(cx, |hold, _| hold.bottom = bottom);
            if let Some((grab, pointer)) = hold.read(cx).resizing {
                window.set_window_cursor_style(CursorStyle::ResizeUpDown);
                let height = dragged_height(
                    f32::from(pointer + grab - top),
                    f32::from(window.viewport_size().height),
                );
                if (height - f32::from(bottom - top)).abs() > 0.5 {
                    cx.default_global::<Heights>().0.insert(id, height);
                    window.defer(cx, |window, _| window.refresh());
                }
            }
            window.on_mouse_event({
                let hold = hold.clone();
                move |_: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hold.read(cx).resizing.is_some() {
                        hold.update(cx, |hold, _| hold.resizing = None);
                        window.refresh();
                    }
                }
            });
            window.on_mouse_event({
                let hold = hold.clone();
                move |_: &MouseExitEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && hold.read(cx).resizing.is_some() {
                        hold.update(cx, |hold, _| hold.resizing = None);
                        window.refresh();
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || hold.read(cx).resizing.is_none() {
                    return;
                }
                let held = event.pressed_button == Some(MouseButton::Left);
                hold.update(cx, |hold, _| {
                    hold.resizing = hold
                        .resizing
                        .filter(|_| held)
                        .map(|(grab, _)| (grab, event.position.y));
                });
                window.refresh();
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{
        AppContext, Bounds, Context, Entity, Focusable, InteractiveElement, IntoElement, Modifiers,
        MouseButton, ParentElement, Pixels, Point, Render, ScrollDelta, ScrollEvent, ScrollHandle,
        StatefulInteractiveElement, Styled, TestAppContext, Window, div, point, px, size,
    };

    use super::{MESSAGE, SELECT_TICK, Textarea, TextareaState, dragged_height, grown_height};

    struct Host {
        state: Entity<TextareaState>,
        disabled: bool,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(Textarea::new("notes", &self.state).disabled(self.disabled))
        }
    }

    fn mount<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
        disabled: bool,
    ) -> (Entity<Host>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_base::LayoutDirection::Ltr.set_global(cx);
            gpui_base::init(cx);
        });
        let text = text.to_string();
        let (view, window) = cx.add_window_view(|window, cx| {
            let state = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
            Host { state, disabled }
        });
        window.run_until_parked();
        (view, window)
    }

    #[gpui::test]
    fn right_click_opens_text_menu_and_select_all_acts_on_textarea(cx: &mut TestAppContext) {
        let text = "hello\nworld";
        let (view, window) = mount(cx, text, false);
        let state = view.read_with(window, |host, _| host.state.clone());
        let field_focus = state.read_with(window, |state, cx| state.focus_handle(cx));

        // Right-clicking focuses the field first, then opens the context menu
        // (moving focus onto the menu panel).
        let pos = point(px(20.0), px(20.0));
        window.simulate_mouse_down(pos, MouseButton::Right, Modifiers::none());
        window.run_until_parked();
        window.update(|window, cx| {
            assert!(
                window.focused(cx).is_some(),
                "context menu should hold focus after right-click"
            );
            assert!(
                !field_focus.is_focused(window),
                "menu panel should take focus from the textarea while open"
            );
        });

        // Escape closes the menu and returns focus to the textarea.
        window.simulate_keystrokes("escape");
        window.run_until_parked();
        window.update(|window, _| {
            assert!(
                field_focus.is_focused(window),
                "closing the menu should return focus to the textarea"
            );
        });

        // Re-open the menu and choose Select All (the last row) via keyboard.
        window.update(|window, cx| window.blur(cx));
        window.run_until_parked();
        window.simulate_mouse_down(pos, MouseButton::Right, Modifiers::none());
        window.run_until_parked();
        window.simulate_keystrokes("end");
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();

        state.read_with(window, |state, _| {
            assert_eq!(state.selected_range(), 0..text.len());
        });
    }

    #[gpui::test]
    fn disabled_textarea_offers_no_right_click_menu(cx: &mut TestAppContext) {
        let (view, window) = mount(cx, "locked", true);
        let state = view.read_with(window, |host, _| host.state.clone());
        let field_focus = state.read_with(window, |state, cx| state.focus_handle(cx));

        window.simulate_mouse_down(
            point(px(20.0), px(20.0)),
            MouseButton::Right,
            Modifiers::none(),
        );
        window.run_until_parked();
        window.update(|window, cx| {
            assert!(
                window.focused(cx).is_none() || field_focus.is_focused(window),
                "disabled textarea must not open a context menu on right-click"
            );
        });
        window.simulate_keystrokes("end");
        window.run_until_parked();
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        state.read_with(window, |state, _| {
            assert!(
                state.selected_range().is_empty(),
                "disabled textarea has no menu to run Select All"
            );
        });
    }

    /// Forty lines, some of them empty: more than any field shows.
    fn long_text() -> String {
        (1..=40)
            .map(|line| match line % 7 {
                0 => String::new(),
                _ => format!("line {line}"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A page that scrolls, a field in it and a tall rest below.
    struct Page {
        state: Entity<TextareaState>,
        page: ScrollHandle,
        field: fn(Textarea, &ScrollHandle) -> Textarea,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            // A column, as the app's panes are: the editor fills its field.
            div()
                .id("page")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.page)
                .child(div().h(px(100.0)).flex_none())
                .child((self.field)(
                    Textarea::new("field", &self.state),
                    &self.page,
                ))
                .child(div().h(px(2000.0)).flex_none())
        }
    }

    /// The page with its field focused on `text`, the caret at its start.
    fn page<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
        field: fn(Textarea, &ScrollHandle) -> Textarea,
    ) -> (
        Entity<TextareaState>,
        ScrollHandle,
        &'a mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_base::LayoutDirection::Ltr.set_global(cx);
            gpui_base::init(cx);
        });
        let text = text.to_string();
        let (view, window) = cx.add_window_view(|window, cx| Page {
            state: cx.new(|cx| TextareaState::new(window, cx).default_value(text)),
            page: ScrollHandle::new(),
            field,
        });
        window.simulate_resize(size(px(600.0), px(700.0)));
        let (state, page) =
            view.read_with(window, |page, _| (page.state.clone(), page.page.clone()));
        window.update(|window, cx| {
            let focus = state.read(cx).focus_handle(cx);
            focus.focus(window, cx);
            state.update(cx, |state, cx| state.set_selected_range(0..0, cx));
        });
        settle(window);
        (state, page, window)
    }

    /// The key that goes to the text's end.
    const TO_END: &str = if cfg!(target_os = "macos") {
        "cmd-down"
    } else {
        "ctrl-end"
    };

    /// The frames a change takes to come to rest.
    fn settle(window: &mut gpui::VisualTestContext) {
        for _ in 0..4 {
            window.run_until_parked();
            window.update(|window, _| window.refresh());
        }
        window.run_until_parked();
    }

    fn offset(state: &Entity<TextareaState>, window: &mut gpui::VisualTestContext) -> f64 {
        state.read_with(window, |state, _| state.scroll_y_f64())
    }

    /// Whether the caret's row lies inside the text's part of the field.
    fn caret_shown(state: &Entity<TextareaState>, window: &mut gpui::VisualTestContext) -> bool {
        state.read_with(window, |state, _| {
            let caret = state.prepaint_caret_geometry().expect("a caret");
            let (line, text) = (caret.cursor_bounds(), caret.input_bounds());
            line.center().y > text.top() && line.center().y < text.bottom()
        })
    }

    fn text_area(
        state: &Entity<TextareaState>,
        window: &mut gpui::VisualTestContext,
    ) -> Bounds<Pixels> {
        state.read_with(window, |state, _| state.input_bounds())
    }

    fn wheel(window: &mut gpui::VisualTestContext, at: Point<Pixels>, rows: f32) {
        window.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0.0, -rows)),
            ..Default::default()
        });
        window.run_until_parked();
    }

    /// W404: the field's text flew away under a selection: the editor scrolls
    /// within 16 px inside an edge, most of a field of three rows.
    #[gpui::test]
    fn selecting_on_the_rows_at_the_edges_keeps_the_text_still(cx: &mut TestAppContext) {
        let (state, _, window) = page(cx, &long_text(), |field, _| field);
        let text = text_area(&state, window);
        assert_eq!(text.size.height, px(46.0), "the plain field's text");
        wheel(window, text.center(), 9.0);
        let before = offset(&state, window);
        assert!(before < -100.0, "the wheel scrolls the text: {before}");
        for y in [text.top() + px(3.0), text.bottom() - px(3.0)] {
            window.simulate_mouse_down(
                point(text.left() + px(4.0), y),
                MouseButton::Left,
                Modifiers::none(),
            );
            window.run_until_parked();
            let pressed = offset(&state, window);
            for step in 1..=5 {
                let at = point(text.left() + px(4.0 + 8.0 * step as f32), y);
                window.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
                window.executor().advance_clock(Duration::from_millis(100));
                window.run_until_parked();
                assert_eq!(offset(&state, window), pressed, "step {step} at {y:?}");
            }
            let selected = state.read_with(window, |state, _| state.selected_value().to_string());
            assert!(
                !selected.is_empty() && !selected.contains('\n'),
                "the drag selects within its row: {selected:?}"
            );
            window.simulate_mouse_up(
                point(text.left() + px(44.0), y),
                MouseButton::Left,
                Modifiers::none(),
            );
        }
    }

    #[gpui::test]
    fn selecting_past_the_edge_scrolls_calmly_until_the_button_is_up(cx: &mut TestAppContext) {
        let (state, _, window) = page(cx, &long_text(), |field, _| field);
        let text = text_area(&state, window);
        window.simulate_mouse_down(text.center(), MouseButton::Left, Modifiers::none());
        let below = point(text.center().x, text.bottom() + px(4.0));
        window.simulate_mouse_move(below, MouseButton::Left, Modifiers::none());
        for _ in 0..30 {
            window.executor().advance_clock(SELECT_TICK);
            window.run_until_parked();
        }
        let scrolled = -offset(&state, window);
        // Half a second: a few rows, where the editor's own took 30.
        assert!((40.0..200.0).contains(&scrolled), "scrolled {scrolled} px");
        assert!(
            caret_shown(&state, window),
            "the selection's end is in view"
        );
        window.simulate_mouse_up(below, MouseButton::Left, Modifiers::none());
        let released = offset(&state, window);
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        assert_eq!(offset(&state, window), released);
    }

    /// Half a second of a selection held below the field, and where it is.
    fn hold_below(
        state: &Entity<TextareaState>,
        window: &mut gpui::VisualTestContext,
    ) -> Point<Pixels> {
        let text = text_area(state, window);
        window.simulate_mouse_down(text.center(), MouseButton::Left, Modifiers::none());
        let below = point(text.center().x, text.bottom() + px(4.0));
        window.simulate_mouse_move(below, MouseButton::Left, Modifiers::none());
        ticks(window, 30);
        below
    }

    fn ticks(window: &mut gpui::VisualTestContext, count: usize) {
        for _ in 0..count {
            window.executor().advance_clock(SELECT_TICK);
            window.run_until_parked();
        }
    }

    /// The button comes up in another window, or under a dialog: nobody here
    /// hears it, and the text must not scroll on.
    #[gpui::test]
    fn a_selection_stops_scrolling_without_its_window_or_focus(cx: &mut TestAppContext) {
        let (state, _, window) = page(cx, &long_text(), |field, _| field);
        window.update(|window, _| window.activate_window());
        window.run_until_parked();
        hold_below(&state, window);
        let away = offset(&state, window);
        assert!(away < 0.0);
        window.deactivate_window();
        ticks(window, 30);
        let gone = offset(&state, window);
        assert!(away - gone < 10.0, "at most the tick under way: {gone}");

        window.update(|window, _| window.activate_window());
        window.run_until_parked();
        hold_below(&state, window);
        let before = offset(&state, window);
        assert!(before < gone, "a new press scrolls again");
        window.update(|window, cx| window.blur(cx));
        ticks(window, 30);
        assert!(before - offset(&state, window) < 10.0);
    }

    /// The editor's scrollbar lies inside the text's bounds: its thumb is
    /// not a selection, and reaches both ends.
    #[gpui::test]
    fn the_scrollbar_drags_to_both_ends(cx: &mut TestAppContext) {
        let (state, _, window) = page(cx, &long_text(), |field, _| field.grow(8, 16));
        let text = text_area(&state, window);
        for _ in 0..30 {
            wheel(window, text.center(), 3.0);
        }
        let end = offset(&state, window);
        for _ in 0..30 {
            wheel(window, text.center(), -3.0);
        }
        settle(window);
        let x = text.right() - px(6.0);
        let grab = point(x, text.top() + px(10.0));
        window.simulate_mouse_move(grab, None, Modifiers::none());
        settle(window);
        window.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
        settle(window);
        let mut drag = |y: Pixels| {
            window.simulate_mouse_move(point(x, y), MouseButton::Left, Modifiers::none());
            // Longer than the scrollbar's own pause between two moves.
            window.executor().advance_clock(Duration::from_millis(100));
            window.simulate_mouse_move(point(x, y), MouseButton::Left, Modifiers::none());
            settle(window);
            offset(&state, window)
        };
        assert!((drag(text.bottom() - px(1.0)) - end).abs() < 1.0, "the end");
        assert!(drag(text.top() + px(1.0)).abs() < 1.0, "the start");
        let selected = state.read_with(window, |state, _| state.selected_range());
        assert!(selected.is_empty(), "nothing is selected: {selected:?}");
    }

    #[gpui::test]
    fn select_all_moves_nothing(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, &long_text(), |field, page| {
            field.min_height(900.0).page(page)
        });
        window.simulate_keystrokes("secondary-a");
        settle(window);
        let selected = state.read_with(window, |state, _| state.selected_range());
        assert_eq!(selected, 0..long_text().len());
        assert_eq!((offset(&state, window), page.offset().y), (0.0, px(0.0)));
    }

    /// W404: a long paste left the text at its start and the caret out of
    /// sight, and the next key jumped to it.
    #[gpui::test]
    fn a_long_paste_ends_with_the_caret_in_view(cx: &mut TestAppContext) {
        let (state, _, window) = page(cx, "", |field, _| field);
        window.write_to_clipboard(gpui::ClipboardItem::new_string(long_text()));
        window.simulate_keystrokes("secondary-v");
        settle(window);
        assert!(caret_shown(&state, window));
        let pasted = offset(&state, window);
        assert!(pasted < 0.0);
        window.simulate_input("x");
        settle(window);
        assert_eq!(offset(&state, window), pasted, "the next key moves nothing");
    }

    #[gpui::test]
    fn typing_in_the_first_row_on_screen_moves_nothing(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, &long_text(), |field, _| field);
        let text = text_area(&state, window);
        wheel(window, text.center(), 9.0);
        window.simulate_click(
            point(text.left() + px(4.0), text.top() + px(10.0)),
            Modifiers::none(),
        );
        settle(window);
        let before = offset(&state, window);
        window.simulate_input("xyz");
        settle(window);
        assert_eq!(offset(&state, window), before);
        assert_eq!(page.offset().y, px(0.0));
        // And without any input, no frame moves it.
        settle(window);
        assert_eq!(offset(&state, window), before);
    }

    #[gpui::test]
    fn the_wheel_stays_in_a_long_text_and_passes_a_short_one(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, &long_text(), |field, _| field.grow(8, 16));
        let at = text_area(&state, window).center();
        for _ in 0..30 {
            wheel(window, at, 3.0);
        }
        let end = offset(&state, window);
        assert!(end < 0.0);
        wheel(window, at, 3.0);
        assert_eq!((offset(&state, window), page.offset().y), (end, px(0.0)));
        for _ in 0..30 {
            wheel(window, at, -3.0);
        }
        assert_eq!((offset(&state, window), page.offset().y), (0.0, px(0.0)));
        window.update(|window, cx| {
            state.update(cx, |state, cx| state.set_value("two\nlines", window, cx));
        });
        settle(window);
        wheel(window, at, 3.0);
        assert!(page.offset().y < px(0.0), "the page scrolls");
        assert_eq!(offset(&state, window), 0.0);
    }

    #[test]
    fn a_growing_field_keeps_between_its_limits() {
        // Empty, twelve rows, a long text, and a low window.
        assert_eq!(grown_height(0, (8, 16), 900.0), 178.0);
        assert_eq!(grown_height(12, (8, 16), 900.0), 258.0);
        assert_eq!(grown_height(40, (8, 16), 900.0), 338.0);
        assert_eq!(grown_height(40, (8, 16), 660.0), 258.0);
        assert_eq!(grown_height(40, (8, 16), 300.0), 178.0);
        assert!((dragged_height(500.0, 660.0) - 396.0).abs() < 0.01);
        assert_eq!(dragged_height(10.0, 660.0), 64.0);
    }

    #[gpui::test]
    fn a_field_grows_row_by_row_with_its_text_still(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, "one", |field, page| field.grow(3, 6).page(page));
        let first = text_area(&state, window);
        assert_eq!(first.size.height, px(60.0));
        window.simulate_keystrokes("end");
        for rows in 2..=8 {
            window.simulate_keystrokes("enter");
            settle(window);
            let now = text_area(&state, window);
            assert_eq!(now.size.height, px(rows.clamp(3, 6) as f32 * 20.0));
            assert_eq!(now.top(), first.top());
            assert_eq!(offset(&state, window), -20.0 * (rows - 6).max(0) as f64);
        }
        assert_eq!(page.offset().y, px(0.0));
    }

    /// A field that grew past the window's edge would hide the row typed in.
    #[gpui::test]
    fn the_page_follows_the_caret_past_its_edge(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, &long_text(), |field, page| {
            field.min_height(900.0).page(page)
        });
        assert_eq!(page.offset().y, px(0.0));
        window.simulate_keystrokes(TO_END);
        settle(window);
        let caret = state.read_with(window, |state, _| {
            state.prepaint_caret_geometry().unwrap().cursor_bounds()
        });
        assert!(page.offset().y < px(0.0));
        assert!(caret.bottom() <= page.bounds().bottom());
        // A wheel away from it stays where it went.
        page.set_offset(point(px(0.0), px(0.0)));
        settle(window);
        assert_eq!(page.offset().y, px(0.0));
    }

    /// A low window: the line under the field that says what is wrong with it
    /// would stay below the edge.
    #[gpui::test]
    fn the_page_brings_the_whole_field_when_it_fits(cx: &mut TestAppContext) {
        let (state, page, window) =
            page(cx, &long_text(), |field, page| field.grow(8, 16).page(page));
        window.simulate_resize(size(px(600.0), px(240.0)));
        settle(window);
        assert_eq!(page.offset().y, px(0.0));
        window.simulate_keystrokes(TO_END);
        settle(window);
        let text = text_area(&state, window);
        assert!(text.bottom() + px(9.0 + MESSAGE) <= page.bounds().bottom());
        assert!(text.top() >= page.bounds().top());
        let moved = page.offset().y;
        window.simulate_input("x");
        settle(window);
        assert_eq!(page.offset().y, moved);
    }

    #[gpui::test]
    fn the_handle_sets_a_height_that_stays(cx: &mut TestAppContext) {
        let (state, page, window) = page(cx, "short", |field, page| {
            field.grow(3, 6).resizable(true).page(page)
        });
        let before = text_area(&state, window).size.height;
        let grip = window
            .debug_bounds("textarea-resize")
            .expect("a handle")
            .center();
        window.simulate_mouse_down(grip, MouseButton::Left, Modifiers::none());
        let to = point(grip.x, grip.y + px(100.0));
        window.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        settle(window);
        window.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        settle(window);
        assert_eq!(
            text_area(&state, window).size.height,
            before + px(100.0),
            "the edge follows the pointer"
        );
        window.update(|window, cx| {
            assert!(state.read(cx).focus_handle(cx).is_focused(window));
            state.update(cx, |state, cx| state.set_value(long_text(), window, cx));
        });
        settle(window);
        assert_eq!(text_area(&state, window).size.height, before + px(100.0));
        assert_eq!(page.offset().y, px(0.0));
    }
}

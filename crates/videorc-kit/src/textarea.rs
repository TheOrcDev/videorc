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

use gpui::{
    App, ElementId, Entity, Focusable, IntoElement, Pixels, SharedString, Window, prelude::*, px,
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
        let focused = {
            let state = self.state.read(cx);
            state.focus_handle(cx).is_focused(window) || state.has_selection_focus(window, cx)
        };
        self.state.update(cx, |state, cx| {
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
        let mut frame = gpui_base::InputBase::new(self.id)
            .semantic_owner(self.state.entity_id())
            .focused(focused)
            .disabled(disabled)
            .role(gpui_base::RoleOverride::Presentational)
            .flex()
            .w_full()
            .min_w(px(0.0))
            .when(plain, |frame| frame.flex_1().h_full().min_h(px(0.0)))
            .when(!plain, |frame| {
                frame.min_h(px(self.min_height.unwrap_or(MIN_HEIGHT)))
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
            frame = frame
                .relative()
                .child(ring_outline(focus_ring, radius::CHIP));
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
        frame.child(self.state.clone())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        AppContext, Context, Entity, Focusable, IntoElement, Modifiers, MouseButton, ParentElement,
        Render, Styled, TestAppContext, Window, div, point, px,
    };

    use super::{Textarea, TextareaState};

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
}

//! Label (`components/ui/label.tsx`): 14 px / 500 words that name a
//! control. Disabled peers dim it; the cursor stays the arrow (desktop
//! controls never take not-allowed).

use gpui::{
    App, ElementId, FontWeight, IntoElement, SharedString, Text, Window, div, prelude::*, px,
};

use crate::theme::{Appearance, hsla, resolve};

/// Words a screen reader can read: GPUI draws a plain string without telling
/// assistive technology about it, so static text has no node in the
/// accessibility tree. This is the same string as an accessible label node
/// (`Role::Label`, its words as its name). The id comes from the words, so a
/// call site needs none; give two equal strings in one parent different ids
/// with [`static_text_with_id`].
pub fn static_text(words: impl Into<SharedString>) -> Text {
    let words = words.into();
    Text::new(ElementId::Name(format!("text:{words}").into()), words)
}

/// [`static_text`] with an id of the caller's choosing.
pub fn static_text_with_id(id: impl Into<ElementId>, words: impl Into<SharedString>) -> Text {
    Text::new(id.into(), words.into())
}

#[derive(IntoElement)]
pub struct Label {
    words: SharedString,
    disabled: bool,
    appearance: Option<Appearance>,
}

impl Label {
    pub fn new(words: impl Into<SharedString>) -> Self {
        Label {
            words: words.into(),
            disabled: false,
            appearance: None,
        }
    }

    /// Dim when the control it names is off.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for Label {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(hsla(t.foreground))
            .when(self.disabled, |label| label.opacity(0.5))
            .child(static_text(self.words))
    }
}

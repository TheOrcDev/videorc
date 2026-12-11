//! SectionLabel: the one recipe for the small name over a group of rows or
//! fields (`components/section-label.tsx`), 11 px at 600 in the tertiary
//! tier: the sidebar's groups, a grouped list's label, a block of fields.

use gpui::{App, Div, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::{
    tabular_nums::TabularNums,
    theme::{Appearance, TypeScale, hsla, resolve},
    tokens::text,
};

#[derive(IntoElement)]
pub struct SectionLabel {
    words: SharedString,
    /// " · n" after the words at normal weight (Reports' "Moments · 1").
    count: Option<SharedString>,
    appearance: Option<Appearance>,
    truncate: bool,
}

impl SectionLabel {
    pub fn new(words: impl Into<SharedString>) -> Self {
        SectionLabel {
            words: words.into(),
            count: None,
            appearance: None,
            truncate: false,
        }
    }

    /// `className="min-w-0 truncate"`: in a row that runs out of room the
    /// words shrink to an ellipsis first, so what sits beside them (a
    /// header's badges) keeps its full size. Off by default.
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }

    /// A count after the words, `<span className="font-normal tabular-nums">
    /// · {n}</span>`: the same colour, normal weight.
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for SectionLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        div()
            .flex()
            .type_scale(text::LABEL)
            .text_color(hsla(t.subtle))
            .when(self.truncate, |label| {
                label.min_w(px(0.0)).overflow_hidden()
            })
            .child(if self.truncate {
                truncated_words(self.words).into_any_element()
            } else {
                crate::label::static_text(self.words).into_any_element()
            })
            .children(self.count.map(|count| {
                div()
                    .font_weight(gpui::FontWeight::NORMAL)
                    .tabular_nums()
                    .child(SharedString::from(format!("\u{a0}· {count}")))
            }))
    }
}

/// The words' own box when truncating: `min-w-0 truncate` on the text's
/// parent, so a nowrap line can be narrower than its words and ends in an
/// ellipsis instead of being clipped (a wrapper around the label cannot do
/// it: inside the label's flex row the words would keep their full width).
fn truncated_words(words: SharedString) -> Div {
    div()
        .min_w(px(0.0))
        .truncate()
        .child(crate::label::static_text(words))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Length, Overflow, TextOverflow, WhiteSpace};

    #[test]
    fn truncate_is_off_by_default_and_opt_in() {
        assert!(!SectionLabel::new("Program preview").truncate);
        assert!(SectionLabel::new("Program preview").truncate().truncate);
    }

    #[test]
    fn truncated_words_can_shrink_and_end_in_an_ellipsis() {
        let mut words = truncated_words("Program preview".into());
        let style = words.style();
        assert_eq!(style.min_size.width, Some(Length::from(px(0.0))));
        assert_eq!(style.overflow.x, Some(Overflow::Hidden));
        assert_eq!(style.text.white_space, Some(WhiteSpace::Nowrap));
        assert!(matches!(
            style.text.text_overflow,
            Some(TextOverflow::Truncate(_))
        ));
    }
}

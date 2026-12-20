//! HoverCard (`components/ui/hover-card.tsx`): gpui-base's HoverCard for
//! the behaviour (it opens 600 ms after the pointer rests on the trigger and
//! closes 300 ms after the pointer leaves both, Base UI's delays; a tap
//! opens it on touch), the popup tier of the float glass: 288 px wide, the
//! popup radius, p-3, 14 px words, 4 px from the trigger on whichever side
//! it opens, never wider than the window less 8 px each side. It fades and
//! grows in over 100 ms (`motion.rs`).

use gpui::{
    Anchor, AnyElement, App, ElementId, IntoElement, SharedString, Window, div, prelude::*, px,
};

use crate::{
    motion::{floating, presence},
    popover::popup_glass,
    theme::{Appearance, hsla, resolve},
};

type Content = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
pub struct HoverCard {
    id: ElementId,
    trigger: Option<AnyElement>,
    content: Option<Content>,
    anchor: Anchor,
    width: f32,
    padding: f32,
    appearance: Option<Appearance>,
}

impl HoverCard {
    pub fn new(id: impl Into<ElementId>) -> Self {
        HoverCard {
            id: id.into(),
            trigger: None,
            content: None,
            anchor: Anchor::TopCenter,
            width: 288.0,
            padding: 12.0,
            appearance: None,
        }
    }

    /// What the pointer rests on.
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    /// What it holds, built while it shows.
    pub fn content<E: IntoElement>(
        mut self,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Box::new(move |window, cx| {
            content(window, cx).into_any_element()
        }));
        self
    }

    /// Which point of the card meets the trigger; its top centre by default
    /// (below the trigger, centred).
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// 288 px by default (`w-72`).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// 12 px by default (`p-3`); a compact card of short lines takes 8.
    pub fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// Draws in this appearance instead of the window's (the gallery).
    pub fn appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }
}

impl RenderOnce for HoverCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = resolve(self.appearance, window, cx);
        let key = SharedString::from(format!("{}/motion", self.id));
        let open = window.use_keyed_state(key.clone(), cx, |_, _| false);
        let shown = presence(key, *open.read(cx), window, cx);
        let progress = shown.progress;
        let (padding, content, anchor) = (self.padding, self.content, self.anchor);
        let width = card_width(self.width, f32::from(window.viewport_size().width));
        let mut card = gpui_base::HoverCard::new(self.id)
            .anchor(self.anchor)
            .on_open_change(move |now_open, _, cx| {
                let now_open = *now_open;
                open.update(cx, |open, cx| {
                    *open = now_open;
                    cx.notify();
                });
            })
            .content(move |_, window, cx| {
                floating(
                    popup_glass(t),
                    progress,
                    div()
                        .flex()
                        .flex_col()
                        .children(content.map(|content| content(window, cx))),
                )
                .id("hover-card-surface")
                .map(|surface| gap_toward_trigger(surface, anchor))
                .w(px(width))
                .p(px(padding))
                .text_size(px(14.0))
                .text_color(hsla(t.popover_foreground))
                .occlude()
            });
        if let Some(trigger) = self.trigger {
            card = card.trigger(trigger);
        }
        card
    }
}

/// The 4 px between the card and its trigger, on the card's side that
/// faces it: a card above its trigger (a status-bar pill's) sat flush on it
/// with 4 px of nothing over its top.
fn gap_toward_trigger<E: Styled>(surface: E, anchor: Anchor) -> E {
    let gap = px(4.0);
    match anchor {
        Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => surface.mt(gap),
        Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => surface.mb(gap),
        Anchor::LeftCenter => surface.ml(gap),
        Anchor::RightCenter => surface.mr(gap),
    }
}

/// The card's width in a window this wide: 8 px clear of each side (a
/// 320 px card in a 320 px Stream Manager ran 8 px off), never under 180 px.
fn card_width(width: f32, viewport_width: f32) -> f32 {
    width.min((viewport_width - 16.0).max(180.0))
}

#[cfg(test)]
mod tests {
    use gpui::{Anchor, Styled, div, px};

    use super::{card_width, gap_toward_trigger};

    #[test]
    fn the_gap_faces_the_trigger() {
        let style = |anchor| {
            let mut surface = gap_toward_trigger(div(), anchor);
            surface.style().clone()
        };
        assert_eq!(style(Anchor::TopLeft).margin.top, Some(px(4.0).into()));
        assert_eq!(
            style(Anchor::BottomLeft).margin.bottom,
            Some(px(4.0).into())
        );
        assert_eq!(style(Anchor::BottomLeft).margin.top, None);
        assert_eq!(style(Anchor::LeftCenter).margin.left, Some(px(4.0).into()));
        assert_eq!(
            style(Anchor::RightCenter).margin.right,
            Some(px(4.0).into())
        );
    }

    #[test]
    fn the_card_fits_a_narrow_window() {
        assert_eq!(card_width(288.0, 1280.0), 288.0);
        // Stream Manager's session alert (320 px) at the window's 320 px.
        assert_eq!(card_width(320.0, 320.0), 304.0);
        assert_eq!(card_width(288.0, 100.0), 180.0);
    }
}

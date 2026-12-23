//! Blind spots' control under the Preview (plan 283), beside the ring light,
//! Focus zoom and Point and built like theirs: the switch, and a caret that
//! opens what it does, what it is doing now, and three buttons: Turn on (the
//! same switch, which then says Turn off) and the two looks.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window,
    div, prelude::*, px,
};
use videorc_app_core::blind_spots::{copy, model};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::popover::Popover;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::toggle_group::{ToggleGroup, ToggleItem};
use videorc_kit::tokens::text;

use super::Controller;

pub struct Panel {
    controller: Entity<Controller>,
    open: bool,
    _observe: Subscription,
}

impl Panel {
    pub(super) fn new(controller: Entity<Controller>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&controller, |this, controller, cx| {
            if controller.update(cx, |controller, _| controller.take_settings_request()) {
                this.open = true;
            }
            cx.notify();
        });
        Self {
            controller,
            open: false,
            _observe: observe,
        }
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let line = |id: &'static str, words: &'static str| {
            div()
                .id(id)
                .type_scale(text::META)
                .text_color(muted)
                .child(words)
        };
        let controller = self.controller.read(cx);
        let can_show = controller.model().capture().live;
        let now = copy::status_line(controller.model(), controller.is_lit());
        let on = controller.model().is_on();
        let switch = self.controller.clone();
        // The switch alone always works. A look has nothing to add to an
        // outline that stays; the line above says that it does.
        let look = |id: &'static str, words: &'static str, time: Duration| {
            let controller = self.controller.clone();
            Button::new(id)
                .variant(ButtonVariant::Secondary)
                .size(ButtonSize::Xs)
                .label(words)
                .disabled(on || !can_show)
                .on_click(move |_, _, cx| {
                    controller.update(cx, |controller, cx| controller.look(time, cx));
                })
        };
        div()
            .id("blind-spots-settings")
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .child(
                div()
                    .type_scale(text::SECTION)
                    .text_color(hsla(t.foreground))
                    .child(copy::NAME),
            )
            .child(line("blind-spots-what", copy::WHAT_LINE))
            .child(line("blind-spots-now", now))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        Button::new("blind-spots-switch")
                            .variant(if on {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Default
                            })
                            .size(ButtonSize::Xs)
                            .label(if on { copy::TURN_OFF } else { copy::TURN_ON })
                            .on_click(move |_, _, cx| {
                                switch.update(cx, |controller, cx| controller.set_on(!on, cx));
                            }),
                    )
                    .child(look(
                        "blind-spots-look-long",
                        copy::LOOK_LONG_BUTTON,
                        model::LOOK_LONG,
                    ))
                    .child(look(
                        "blind-spots-peek",
                        copy::LOOK_SHORT_BUTTON,
                        model::LOOK_SHORT,
                    )),
            )
            .when(cfg!(target_os = "macos"), |content| {
                content.child(line("blind-spots-other-apps", copy::OTHER_APPS_LINE))
            })
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::resolve(None, window, cx);
        let on = self.controller.read(cx).model().is_on();
        let switch = self.controller.clone();
        let group = ToggleGroup::new("blind-spots-toggle")
            .accessibility_label(copy::NAME)
            .value(if on { vec!["on"] } else { Vec::new() })
            .item(
                ToggleItem::new("on", copy::NAME)
                    .child(icon(IconName::FrameCorners, 16., hsla(t.foreground)))
                    .tooltip(copy::tooltip(on)),
            )
            .on_change(move |values, _, cx| {
                let want = !values.is_empty();
                switch.update(cx, |controller, cx| controller.set_on(want, cx));
            });
        let caret = Button::new("blind-spots-settings-button")
            .variant(ButtonVariant::Ghost)
            .size(ButtonSize::IconXs)
            .icon(IconName::CaretDown)
            .accessibility_label(copy::SETTINGS_LABEL)
            .tooltip(copy::SETTINGS_LABEL);
        let opener = cx.entity().downgrade();
        let content = cx.entity().downgrade();
        let popover = Popover::new("blind-spots-settings-popover")
            .open(self.open)
            // Wide enough for the three buttons in one row.
            .width(380.)
            .on_open_change(move |open, _, cx| {
                let _ = opener.update(cx, |panel, cx| {
                    panel.open = open;
                    cx.notify();
                });
            })
            .content(move |window, cx| {
                content
                    .update(cx, |panel, cx| panel.content(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .trigger(caret);
        div()
            .id("blind-spots-control")
            .flex()
            .items_center()
            .gap(px(4.))
            .child(group)
            .child(popover)
    }
}

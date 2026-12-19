//! Audit U20: the docked Preview's empty state. A scene whose every source
//! is turned off has nothing to show, and the Preview was a black box with
//! the reason in small text under Record. The slot now says why itself, with
//! Open Sources, and the transport leaves that line out while it does.
//!
//! The words are app-core's (`inspector::preview_empty_reason`): only while
//! nothing runs and the layout shows nothing that is on, so the card never
//! covers a picture and never stands in for the program during a session.
//! It draws over the slot only while the docked Preview is open with its
//! native path up and no failure or permission wait of its own (those keep
//! their words and fixes). On macOS and the CPU routes GPUI draws it over
//! the slot's video, as the startup card; Linux's child surface sits above
//! the window's drawing, so the Preview covers it while the card shows
//! ([`Preview::set_empty_cover`]).

use std::sync::Arc;

use gpui::{Context, Entity, EventEmitter, IntoElement, Render, Window, div, prelude::*, px};
use videorc_app_core::nav::PageId;
use videorc_app_core::studio::inspector::preview_empty_reason;
use videorc_app_core::studio::preview_startup::OPEN_SOURCES_LABEL;
use videorc_kit::theme::{self, Appearance, hsla};
use videorc_kit::tokens::radius;
use videorc_kit::{Button, ButtonVariant, Empty};
use videorc_preview::lifecycle::WindowMode;
use videorc_preview::words;

use crate::preview::Preview;

use super::transport::{AppStudio, OpenPage, Transport};

/// The docked slot is up and has no words of its own beyond "Opening
/// preview…": open, docked, its native path running, no failure, no
/// permission wait. The empty state may stand over it.
fn docked_slot_up(preview: &Preview) -> bool {
    preview.mode() == WindowMode::Docked
        && !preview.is_closed()
        && matches!(preview.docked_words(), None | Some(words::OPENING))
}

pub struct PreviewEmpty {
    preview: Entity<Preview>,
    transport: Entity<Transport>,
    /// Why the scene shows nothing, from the snapshot.
    reason: Option<String>,
    /// What the card says now: the reason while the docked slot is up and
    /// the Show stage does not replace it.
    shown: Option<String>,
}

impl EventEmitter<OpenPage> for PreviewEmpty {}

impl PreviewEmpty {
    pub fn new(
        studio: Arc<AppStudio>,
        preview: Entity<Preview>,
        transport: Entity<Transport>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&preview, |card, _, cx| card.recompute(cx))
            .detach();
        cx.observe(&transport, |card, _, cx| card.recompute(cx))
            .detach();
        let mut snapshot = studio.watch();
        let reason = preview_empty_reason(&snapshot.borrow());
        cx.spawn(async move |this, cx| {
            loop {
                if snapshot.changed().await.is_err() {
                    break;
                }
                let reason = preview_empty_reason(&snapshot.borrow_and_update());
                let alive = this.update(cx, |card, cx| {
                    if card.reason != reason {
                        card.reason = reason;
                        card.recompute(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut card = Self {
            preview,
            transport,
            reason,
            shown: None,
        };
        card.recompute(cx);
        card
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let slot_up = docked_slot_up(self.preview.read(cx))
            && !self.transport.read(cx).talk_show(cx).preview_replaced;
        let shown = self.reason.clone().filter(|_| slot_up);
        if shown == self.shown {
            return;
        }
        self.shown = shown;
        let in_preview = self.shown.clone();
        self.transport.update(cx, |transport, cx| {
            transport.set_reason_in_preview(in_preview, cx)
        });
        let cover = self.shown.is_some();
        self.preview
            .update(cx, |preview, _| preview.set_empty_cover(cover));
        cx.notify();
    }
}

impl Render for PreviewEmpty {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(reason) = self.shown.clone() else {
            return div().id("preview-empty").absolute().into_any_element();
        };
        // The stage is a dark video ground in both themes, so the card
        // scopes the dark tokens to itself, as the startup card does.
        let dark = Appearance {
            dark: true,
            ..theme::current(window, cx)
        };
        let t = dark.theme();
        div()
            .id("preview-empty")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .rounded(px(radius::PANEL))
            .bg(hsla(t.video_ground))
            .flex()
            .items_center()
            .justify_center()
            .child(
                Empty::new().appearance(dark).description(reason).child(
                    Button::new("preview-empty-open-sources")
                        .label(OPEN_SOURCES_LABEL)
                        .variant(ButtonVariant::Outline)
                        .appearance(dark)
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(OpenPage::of(PageId::Sources))),
                        ),
                ),
            )
            .into_any_element()
    }
}

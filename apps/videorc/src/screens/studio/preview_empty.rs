//! Audit U20: the docked Preview's empty state. A scene whose every source
//! is turned off has nothing to show, and the Preview was a black box with
//! the reason in small text under Record. The slot now says why itself, with
//! Open Sources, and the transport leaves that line out while it does.
//!
//! The words are app-core's (`inspector::preview_empty_reason`): only while
//! nothing runs and the program would draw nothing the streamer put there
//! (no source on, no background picture, no takeover, no banner; anything
//! unknown counts as drawn), so the card never covers a picture and never
//! stands in for the program during a session. It draws over the slot only
//! while the Studio page shows, with the docked Preview open, its native
//! path up and no failure or permission wait of its own (those keep their
//! words and fixes). On macOS and the CPU routes GPUI draws it over the
//! slot's video, as the startup card; Linux's child surface sits above the
//! window's drawing, so the Preview covers it while the card shows
//! ([`Preview::set_empty_cover`]). The cover follows the card exactly, so the
//! Scene page, which hosts the same docked Preview and draws no card, never
//! loses its picture.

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

/// What the card says, if anything: the reason, only while the Studio page
/// shows, the docked slot is up and the Show stage does not replace it. The
/// Linux cover follows this exactly.
fn card_reason(
    reason: Option<&str>,
    studio_shown: bool,
    slot_up: bool,
    preview_replaced: bool,
) -> Option<String> {
    reason
        .filter(|_| studio_shown && slot_up && !preview_replaced)
        .map(str::to_string)
}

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
    /// What the card says now ([`card_reason`]).
    shown: Option<String>,
    /// The Studio page is the one showing (the Shell's `set_active`). The
    /// Scene page hosts the same docked Preview and draws no card.
    studio_shown: bool,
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
        // The snapshot says what the scene shows; the overlays what the
        // program draws past it (a takeover, a banner). Either changing
        // reads the reason again.
        let mut snapshot = studio.watch();
        let mut overlays = studio.program_overlays();
        let reason = preview_empty_reason(&snapshot.borrow(), *overlays.borrow());
        cx.spawn(async move |this, cx| {
            loop {
                let open = tokio::select! {
                    changed = snapshot.changed() => changed.is_ok(),
                    changed = overlays.changed() => changed.is_ok(),
                };
                if !open {
                    break;
                }
                let reason = preview_empty_reason(
                    &snapshot.borrow_and_update(),
                    *overlays.borrow_and_update(),
                );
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
            studio_shown: true,
        };
        card.recompute(cx);
        card
    }

    /// The Shell's page switch (through `StudioPage::set_active`).
    pub fn set_studio_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.studio_shown != shown {
            self.studio_shown = shown;
            self.recompute(cx);
        }
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let shown = card_reason(
            self.reason.as_deref(),
            self.studio_shown,
            docked_slot_up(self.preview.read(cx)),
            self.transport.read(cx).talk_show(cx).preview_replaced,
        );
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

#[cfg(test)]
mod tests {
    use super::card_reason;

    const WHY: &str =
        "This scene shows a screen and a camera, but both are off. Choose them in Sources.";

    /// Review of #3227: the card, and with it the Linux cover, only while the
    /// Studio page shows it. The Scene page shares the docked Preview and
    /// draws no card, so it never loses its picture.
    #[test]
    fn the_card_and_its_cover_only_stand_on_the_studio_page() {
        assert_eq!(
            card_reason(Some(WHY), true, true, false).as_deref(),
            Some(WHY)
        );
        // Another page (the Scene page hosting the docked Preview).
        assert_eq!(card_reason(Some(WHY), false, true, false), None);
        // The slot is not up (closed, floating, failed, waiting for a grant).
        assert_eq!(card_reason(Some(WHY), true, false, false), None);
        // The Show stage replaces the Preview.
        assert_eq!(card_reason(Some(WHY), true, true, true), None);
        // Nothing to say.
        assert_eq!(card_reason(None, true, true, false), None);
    }
}

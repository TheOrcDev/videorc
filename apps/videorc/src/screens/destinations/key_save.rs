//! Save key / Save URL (P712, `destination-card.tsx` `requestManualKeySave`):
//! a key that replaces a saved one, or a paste that looks like another
//! platform's, asks first ("Replace the Twitch stream key?", "Save this
//! stream key to Kick?"); anything else saves at once. What is typed is
//! dropped only once the key is truly stored.
//!
//! The key and full URL boxes feed the page's memory as they change, so
//! Save key / Save URL show once something is typed, and Return saves as the
//! button does. A server URL (not a full one) is the destination's: it is
//! saved when its box is left or Return is pressed.

use gpui::{AnyElement, Context, Entity, Window, div, prelude::*};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::setup::{self, Question};
use videorc_app_core::livestream::targets::{self, Target};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::dialog::Dialog;
use videorc_kit::input::InputState;
use videorc_kit::label::static_text_with_id;

use super::DestinationsPanel;
use crate::screens::dialogs::after_open_change;

/// Which of a manual destination's boxes an event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ManualField {
    /// The stream key box.
    Key,
    /// The server URL box, which holds the whole URL in full-URL mode.
    Server,
}

/// What an event in a manual destination's box does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ManualInput {
    /// Remember what is typed (a key, or a full URL), so Save shows.
    Draft,
    /// Save it, asking first when it replaces a key or looks wrong.
    RequestSave {
        full_url: bool,
    },
    /// Save the server URL (not a key) if it changed, and check it from now
    /// on (D-19).
    CommitServer,
    Nothing,
}

/// The rule: a key box drafts and saves on Return; a full URL box is a key
/// too; a server URL is the destination's, saved when left or on Return.
pub(super) fn manual_input(field: ManualField, full_url: bool, event: &InputEvent) -> ManualInput {
    match (field, event) {
        (ManualField::Key, InputEvent::Change) => ManualInput::Draft,
        (ManualField::Key, InputEvent::PressEnter { .. }) => {
            ManualInput::RequestSave { full_url: false }
        }
        (ManualField::Server, InputEvent::Change) if full_url => ManualInput::Draft,
        (ManualField::Server, InputEvent::PressEnter { .. }) if full_url => {
            ManualInput::RequestSave { full_url: true }
        }
        (ManualField::Server, InputEvent::PressEnter { .. } | InputEvent::Blur) if !full_url => {
            ManualInput::CommitServer
        }
        _ => ManualInput::Nothing,
    }
}

impl DestinationsPanel {
    fn manual_target(&self, id: &str) -> Option<Target> {
        let capture = self.studio.snapshot().settings.capture_doc;
        targets::targets(&capture).into_iter().find(|t| t.id == id)
    }

    /// Feeds a manual destination's box into the page (see the module).
    pub(super) fn watch_manual_input(
        &self,
        id: String,
        field: ManualField,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            input,
            window,
            move |this, state, event: &InputEvent, window, cx| {
                let Some(target) = this.manual_target(&id) else {
                    return;
                };
                let value = state.read(cx).value().to_string();
                match manual_input(field, target.full_url(), event) {
                    ManualInput::Draft => {
                        match field {
                            ManualField::Key => {
                                this.memory.key_drafts.insert(id.clone(), value);
                            }
                            ManualField::Server => this.memory.server_edited(&target, &value),
                        }
                        this.rebuild(cx);
                    }
                    ManualInput::RequestSave { full_url } => {
                        this.request_key_save(id.clone(), value, full_url, window, cx)
                    }
                    ManualInput::CommitServer => {
                        if value != target.server_url {
                            this.save_manual_url(id.clone(), value);
                        }
                        if this.memory.url_checked.insert(id.clone()) {
                            this.rebuild(cx);
                        }
                    }
                    ManualInput::Nothing => {}
                }
            },
        )
        .detach();
    }

    /// `requestManualKeySave`: Save key, Save URL or Return.
    pub(super) fn request_key_save(
        &mut self,
        id: String,
        value: String,
        full_url: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.manual_target(&id) else {
            return;
        };
        match setup::request_key_save(&target, &value, full_url) {
            Err(None) => {}
            Err(Some(issue)) => {
                self.memory.full_url_issue.insert(id, issue);
                self.rebuild(cx);
            }
            Ok(None) => self.save_and_clear_draft(id, value, full_url, window, cx),
            Ok(Some(question)) => {
                self.key_save = Some(question);
                self.key_save_confirm.open(window, cx);
                cx.notify();
            }
        }
    }

    /// `saveAndClearDraft`: what is typed goes only once the key is stored.
    fn save_and_clear_draft(
        &mut self,
        id: String,
        value: String,
        full_url: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let studio = self.studio.clone();
        let job = self.runtime.spawn({
            let id = id.clone();
            async move { studio.save_manual_stream_key(&id, &value).await }
        });
        cx.spawn_in(window, async move |this, cx| {
            if matches!(job.await, Ok(true)) {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.clear_manual_draft(&id, Some(full_url), window, cx)
                });
            }
        })
        .detach();
    }

    /// Empties a manual destination's typed key (`Some(false)`), full URL
    /// (`Some(true)`) or both (`None`, Clear), in the boxes and the memory.
    pub(super) fn clear_manual_draft(
        &mut self,
        id: &str,
        full_url: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if full_url != Some(true) {
            if let Some(input) = self.manual_key_drafts.get(id) {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            self.memory.key_drafts.insert(id.to_string(), String::new());
        }
        if full_url != Some(false) {
            if let Some(input) = self.manual_url_drafts.get(id) {
                input.update(cx, |state, cx| state.set_value("", window, cx));
            }
            if let Some(target) = self.manual_target(id).filter(Target::full_url) {
                self.memory.server_edited(&target, "");
            }
        }
        self.rebuild(cx);
    }

    fn close_key_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.key_save = None;
        if self.key_save_confirm.is_open() {
            self.key_save_confirm.close(window, cx);
        }
        cx.notify();
    }

    fn confirm_key_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.key_save.take();
        if self.key_save_confirm.is_open() {
            self.key_save_confirm.close(window, cx);
        }
        if let Some(Question::SaveKey {
            target_id,
            value,
            full_url,
            ..
        }) = pending
        {
            self.save_and_clear_draft(target_id, value, full_url, window, cx);
        }
        cx.notify();
    }

    /// The ConfirmDialog: "Replace the Twitch stream key?" with Replace
    /// stream key, or "Save this stream key to Kick?" with Save stream key.
    /// A paste that looks like another platform's says so in a warning, and
    /// its confirm turns destructive.
    pub(super) fn key_save_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(question) = &self.key_save else {
            return div().into_any_element();
        };
        if !self.key_save_confirm.is_open() {
            return div().into_any_element();
        }
        let capture = self.studio.snapshot().settings.capture_doc;
        let list = targets::targets(&capture);
        let Some(words) = setup::question_view(question, &list) else {
            return div().into_any_element();
        };
        let entity = cx.entity();
        Dialog::new("dest-key-save", &self.key_save_confirm, words.title)
            .description(words.description)
            .close_button(false)
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_key_save(window, cx)
                        });
                    }
                }
            })
            .children(words.warning.map(|warning| {
                // The warning's words are a node of their own (as the
                // compatibility alert's, #2828), so a screen reader reads them.
                Alert::new("dest-key-save-warning")
                    .variant(AlertVariant::Warning)
                    .role(gpui::Role::Alert)
                    .description(static_text_with_id("dest-key-save-warning-text", warning))
            }))
            .footer(
                Button::new("dest-key-save-cancel")
                    .label(page_copy::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_key_save(window, cx));
                        }
                    }),
            )
            .footer(
                Button::new("dest-key-save-confirm")
                    .label(words.confirm)
                    .variant(if words.destructive {
                        ButtonVariant::Destructive
                    } else {
                        ButtonVariant::Default
                    })
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.confirm_key_save(window, cx));
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTER: InputEvent = InputEvent::PressEnter {
        secondary: false,
        shift: false,
    };

    #[test]
    fn a_key_box_drafts_and_saves_on_return() {
        assert_eq!(
            manual_input(ManualField::Key, false, &InputEvent::Change),
            ManualInput::Draft
        );
        assert_eq!(
            manual_input(ManualField::Key, false, &ENTER),
            ManualInput::RequestSave { full_url: false }
        );
        assert_eq!(
            manual_input(ManualField::Key, false, &InputEvent::Blur),
            ManualInput::Nothing
        );
    }

    #[test]
    fn a_full_url_is_a_key_and_a_server_url_is_saved_when_left() {
        assert_eq!(
            manual_input(ManualField::Server, true, &InputEvent::Change),
            ManualInput::Draft
        );
        assert_eq!(
            manual_input(ManualField::Server, true, &ENTER),
            ManualInput::RequestSave { full_url: true }
        );
        assert_eq!(
            manual_input(ManualField::Server, true, &InputEvent::Blur),
            ManualInput::Nothing
        );
        assert_eq!(
            manual_input(ManualField::Server, false, &InputEvent::Change),
            ManualInput::Nothing
        );
        assert_eq!(
            manual_input(ManualField::Server, false, &InputEvent::Blur),
            ManualInput::CommitServer
        );
        assert_eq!(
            manual_input(ManualField::Server, false, &ENTER),
            ManualInput::CommitServer
        );
    }
}

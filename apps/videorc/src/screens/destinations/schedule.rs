//! Schedule / Edit dialog (`ScheduleStreamDialog`, P860–P876).

use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AnyElement, Context, Entity, SharedString, Window, div, prelude::*, px};
use videorc_app_core::livestream::scheduled::{self, Event, Requested};
use videorc_app_core::livestream::scheduled_copy as copy;
use videorc_app_core::studio::scheduled::ScheduleSubmission;
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::field::Field as KitField;
use videorc_kit::input::{Input, InputState};
use videorc_kit::select::Select;
use videorc_kit::textarea::{Textarea, TextareaState};
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::DestinationsPanel;
use crate::screens::dialogs::after_open_change;

/// Each submit's token, unique for the process: a finished save answers only
/// the editor still waiting on that token, even after the same event was
/// closed and opened again.
static SUBMISSIONS: AtomicU64 = AtomicU64::new(1);

/// What a finished submit does to the dialog.
#[derive(Debug, PartialEq)]
enum SubmitOutcome {
    /// Its dialog closed, or a newer submit or dialog took its place.
    Stale,
    /// Saved and scheduled: the dialog closes.
    Saved,
    /// The form's sentence, and the event's revision and published state as
    /// the backend now holds them, when it could be read back.
    Failed {
        message: String,
        saved: Option<(u64, bool)>,
    },
}

/// A submit's answer: the form's sentence and, when it could be read back,
/// the event's revision and published state.
type SubmitResult = Result<(), (String, Option<(u64, bool)>)>;

/// `waiting`: the token the open editor waits on, if any. `result`'s outer
/// `Err` is a job the runtime lost (the backend went away).
fn submit_outcome(
    waiting: Option<u64>,
    token: u64,
    result: Result<SubmitResult, ()>,
) -> SubmitOutcome {
    if waiting != Some(token) {
        return SubmitOutcome::Stale;
    }
    match result {
        Ok(Ok(())) => SubmitOutcome::Saved,
        Ok(Err((message, saved))) => SubmitOutcome::Failed { message, saved },
        Err(()) => SubmitOutcome::Failed {
            message: copy::RECONNECTING.to_string(),
            saved: None,
        },
    }
}

/// `BroadcastInfoFields`' privacy choices, in Electron's order.
const PRIVACY_ITEMS: [(&str, &str); 3] = [
    ("private", "Private"),
    ("unlisted", "Unlisted"),
    ("public", "Public"),
];

/// `AUDIENCE_ITEMS`.
const AUDIENCE_ITEMS: [(&str, &str); 2] = [
    ("false", "No, not made for kids"),
    ("true", "Yes, made for kids"),
];

/// `broadcastPrivacyHint`.
fn privacy_hint(privacy: &str) -> &'static str {
    match privacy {
        "public" => "Anyone can find it on YouTube.",
        "unlisted" => "Only people with the link can watch it on YouTube.",
        _ => "Only you can watch it on YouTube.",
    }
}

pub(super) struct ScheduleEditor {
    pub provider: String,
    /// Opened from an existing event (Edit), not Schedule.
    pub editing: bool,
    /// A new event's id is made when the dialog opens, so a retry after a
    /// failed schedule saves the same draft instead of making another.
    pub event_id: String,
    pub revision: u64,
    /// On its platform already: a save is an update.
    pub published: bool,
    pub account_id: String,
    /// The fields this dialog doesn't edit (zone, offset choice, thumbnail,
    /// X's planned end and replay) as the event or a fresh one has them.
    pub metadata: Requested,
    pub privacy: String,
    /// `None` until chosen: YouTube asks every stream (as Electron's
    /// "Choose audience").
    pub made_for_kids: Option<bool>,
    pub title: Entity<InputState>,
    pub description: Entity<TextareaState>,
    pub start: Entity<InputState>,
    pub dialog: DialogHandle,
    pub saving: bool,
    /// The submit this editor waits on ([`SUBMISSIONS`]).
    pub submission: Option<u64>,
    pub error: Option<String>,
}

impl DestinationsPanel {
    pub(super) fn open_schedule(
        &mut self,
        provider: String,
        event: Option<Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let description = cx.new(|cx| TextareaState::new(window, cx));
        let start = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DDTHH:MM"));
        let default_account = self
            .studio
            .platforms_now()
            .account(&provider)
            .map(|a| a.account_id.clone())
            .unwrap_or_default();
        let editing = event.is_some();
        let (event_id, revision, published, account_id, metadata, made_for_kids) = match &event {
            Some(event) => (
                event.id.clone(),
                event.revision.as_u64().unwrap_or(0),
                event.provider_event_id.is_some(),
                event
                    .account_id
                    .clone()
                    .unwrap_or_else(|| default_account.clone()),
                event.requested.clone(),
                Some(event.requested.made_for_kids),
            ),
            None => (
                uuid::Uuid::new_v4().to_string(),
                0,
                false,
                default_account,
                // Issue 2663: the wall clock and the zone it is in come from
                // the same place, this computer's zone.
                scheduled::fresh_metadata(
                    &provider,
                    chrono::Utc::now(),
                    &scheduled::system_time_zone(),
                ),
                None,
            ),
        };
        title.update(cx, |input, cx| {
            input.set_value(metadata.title.clone(), window, cx);
        });
        description.update(cx, |input, cx| {
            input.set_value(metadata.description.clone(), window, cx);
        });
        start.update(cx, |input, cx| {
            input.set_value(metadata.local_start.clone(), window, cx);
        });
        let privacy = if metadata.privacy.is_empty() {
            "private".to_string()
        } else {
            metadata.privacy.clone()
        };
        let dialog = DialogHandle::new(false);
        dialog.open(window, cx);
        self.schedule = Some(ScheduleEditor {
            provider,
            editing,
            event_id,
            revision,
            published,
            account_id,
            metadata,
            privacy,
            made_for_kids,
            title,
            description,
            start,
            dialog,
            saving: false,
            submission: None,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn close_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Take first so Escape/`on_open_change` re-entry is a no-op.
        let Some(editor) = self.schedule.take() else {
            return;
        };
        editor.dialog.close(window, cx);
        cx.notify();
    }

    pub(super) fn schedule_dialog(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = &self.schedule else {
            return div().into_any_element();
        };
        if !editor.dialog.is_open() {
            return div().into_any_element();
        }
        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        let label = scheduled::provider_label(&editor.provider);
        let noun = scheduled::provider_noun(&editor.provider);
        let heading = if editor.editing {
            copy::edit_title(label, noun)
        } else {
            copy::schedule_on(label)
        };
        let description = if editor.provider == "x" {
            "Your broadcast appears on X. Start it manually from Videorc."
        } else {
            "Your event appears on YouTube. Start it manually from Videorc."
        };

        let platforms = self.studio.platforms_now();
        let accounts: Vec<_> = platforms
            .accounts
            .iter()
            .filter(|a| a.platform == editor.provider)
            .map(|a| (a.account_id.clone(), a.account_label.clone()))
            .collect();

        // Electron's `ScheduleStreamDialog` is a FieldGroup of plain Fields:
        // each label above its control. As SettingsRows the inputs took the
        // dialog's width and squeezed their labels to one letter a line (the
        // Add command dialog's bug, #2563).
        let body = div().flex().flex_col().gap(px(16.)).child(
            KitField::new("schedule-account")
                .label(if editor.provider == "x" {
                    "Account"
                } else {
                    "Channel"
                })
                .child({
                    let mut select = Select::new("schedule-account")
                        .accessibility_label("Channel")
                        .disabled(editor.editing || editor.revision > 0 || accounts.is_empty())
                        .width(220.0)
                        .value(Some(SharedString::from(editor.account_id.clone())))
                        .on_change({
                            let entity = entity.clone();
                            move |value: SharedString, _, cx| {
                                entity.update(cx, |this, cx| {
                                    if let Some(editor) = this.schedule.as_mut() {
                                        editor.account_id = value.to_string();
                                    }
                                    cx.notify();
                                });
                            }
                        });
                    for (id, account_label) in &accounts {
                        select = select.option(id.clone(), account_label.clone());
                    }
                    select
                }),
        );
        let mut body = body
            .child(
                KitField::new("schedule-title").label("Title").child(
                    Input::new("schedule-title-input", &editor.title)
                        .accessibility_label("Title")
                        .disabled(editor.saving),
                ),
            )
            .child(
                KitField::new("schedule-description")
                    .label("Description")
                    .child(
                        Textarea::new("schedule-description-input", &editor.description)
                            .accessibility_label("Description")
                            .disabled(editor.saving),
                    ),
            );
        // X broadcasts are always public, so only YouTube asks.
        if editor.provider != "x" {
            body = body.child(
                KitField::new("schedule-privacy")
                    .label("Privacy")
                    .description(privacy_hint(&editor.privacy))
                    .child({
                        let mut select = Select::new("schedule-privacy-select")
                            .accessibility_label("Privacy")
                            .disabled(editor.saving)
                            .width(220.0)
                            .value(Some(SharedString::from(editor.privacy.clone())))
                            .on_change({
                                let entity = entity.clone();
                                move |value: SharedString, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        if let Some(editor) = this.schedule.as_mut() {
                                            editor.privacy = value.to_string();
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        for (value, item) in PRIVACY_ITEMS {
                            select = select.option(value, item);
                        }
                        select
                    }),
            );
        }
        body = body.child(
            KitField::new("schedule-start")
                .label("Date and time")
                .description(scheduled::time_zone_label(
                    &editor.metadata.time_zone,
                    chrono::Utc::now(),
                ))
                .child(
                    Input::new("schedule-start-input", &editor.start)
                        .accessibility_label("Date and time")
                        .disabled(editor.saving),
                ),
        );
        if editor.provider != "x" {
            body = body.child(
                KitField::new("schedule-audience")
                    .label("Made for kids")
                    .description(if editor.published {
                        "Change audience in YouTube Studio, then refresh."
                    } else {
                        "YouTube asks every stream to say whether it's made for kids."
                    })
                    .child({
                        let mut select = Select::new("schedule-audience-select")
                            .accessibility_label("Made for kids")
                            .placeholder("Choose audience")
                            .disabled(editor.saving || editor.published)
                            .width(220.0)
                            .value(
                                editor
                                    .made_for_kids
                                    .map(|kids| SharedString::from(kids.to_string())),
                            )
                            .on_change({
                                let entity = entity.clone();
                                move |value: SharedString, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        if let Some(editor) = this.schedule.as_mut() {
                                            editor.made_for_kids = Some(value.as_ref() == "true");
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        for (value, item) in AUDIENCE_ITEMS {
                            select = select.option(value, item);
                        }
                        select
                    }),
            );
        }

        let mut dialog = Dialog::new("schedule-stream", &editor.dialog, heading)
            .size(DialogSize::Lg)
            .description(description)
            .child(body);
        if let Some(error) = &editor.error {
            dialog = dialog.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.destructive))
                    .child(error.clone()),
            );
        }
        let submit_label = if editor.published {
            copy::update_noun(noun)
        } else {
            copy::schedule_on(label)
        };
        dialog
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        // Escape / backdrop / X — same as Cancel.
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_schedule(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("schedule-cancel")
                    .label(copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .disabled(editor.saving)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_schedule(window, cx));
                        }
                    }),
            )
            .footer(
                Button::new("schedule-submit")
                    .label(submit_label)
                    .variant(ButtonVariant::Default)
                    .disabled(editor.saving)
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| this.submit_schedule(cx));
                        }
                    }),
            )
            .into_any_element()
    }

    /// Issue 2663: the form's metadata, whole, through `saveDraft` (or
    /// `update`) and then `schedule`, as Electron's dialog sends it.
    fn submit_schedule(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.schedule.as_mut() else {
            return;
        };
        let title = editor.title.read(cx).value().to_string();
        let description = editor.description.read(cx).value().to_string();
        let audience = editor
            .made_for_kids
            .map(|kids| kids.to_string())
            .unwrap_or_default();
        if let Some(reason) = scheduled::schedule_blocked_reason(&scheduled::ScheduleForm {
            provider: &editor.provider,
            account_id: &editor.account_id,
            title: &title,
            description: &description,
            audience: &audience,
            // The dialog has no end field: the submission moves an end the
            // start passed (`submission_metadata`).
            planned_end_error: None,
            time_error: None,
            resolving: false,
        }) {
            editor.error = Some(reason);
            cx.notify();
            return;
        }
        let metadata = Requested {
            title,
            description,
            local_start: editor.start.read(cx).value().trim().to_string(),
            privacy: editor.privacy.clone(),
            made_for_kids: editor.made_for_kids.unwrap_or(false),
            ..editor.metadata.clone()
        };
        let token = SUBMISSIONS.fetch_add(1, Ordering::Relaxed);
        let submission = ScheduleSubmission {
            provider: editor.provider.clone(),
            account_id: editor.account_id.clone(),
            event_id: editor.event_id.clone(),
            expected_revision: editor.revision,
            published: editor.published,
            metadata,
        };
        editor.saving = true;
        editor.submission = Some(token);
        editor.error = None;
        cx.notify();
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            match studio.scheduled_submit(submission).await {
                Ok(()) => Ok(()),
                // The event as saved so far: a retry carries on with its
                // revision and, once published, updates it.
                Err(failure) => {
                    let latest = studio.scheduled_event(&failure.event_id).await.ok();
                    let saved = latest.map(|event| {
                        (
                            event.revision.as_u64().unwrap_or(0),
                            event.provider_event_id.is_some(),
                        )
                    });
                    Err((failure.message, saved))
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                // Escape, the backdrop and the close button still dismiss the
                // dialog during a save: a result belongs only to the editor
                // still waiting on its submit, never to one opened since,
                // even for the same event.
                let waiting = this.schedule.as_ref().and_then(|editor| editor.submission);
                match submit_outcome(waiting, token, result.map_err(|_| ())) {
                    SubmitOutcome::Stale => return,
                    SubmitOutcome::Saved => this.schedule = None,
                    SubmitOutcome::Failed { message, saved } => {
                        if let Some(editor) = this.schedule.as_mut() {
                            editor.saving = false;
                            editor.submission = None;
                            editor.error = Some(message);
                            if let Some((revision, published)) = saved {
                                editor.revision = revision;
                                editor.published = published;
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_submit_answers_only_the_editor_waiting_on_it() {
        // The same event closed and opened again, and submitted again while
        // the first save finished: the old success and the old failure both
        // leave the newer editor alone.
        assert_eq!(submit_outcome(Some(8), 7, Ok(Ok(()))), SubmitOutcome::Stale);
        assert_eq!(
            submit_outcome(
                Some(8),
                7,
                Ok(Err(("Couldn't save.".into(), Some((3, true)))))
            ),
            SubmitOutcome::Stale
        );
        // Dismissed, or opened again without a submit yet.
        assert_eq!(submit_outcome(None, 7, Ok(Ok(()))), SubmitOutcome::Stale);
        assert_eq!(submit_outcome(None, 7, Err(())), SubmitOutcome::Stale);

        assert_eq!(submit_outcome(Some(7), 7, Ok(Ok(()))), SubmitOutcome::Saved);
        assert_eq!(
            submit_outcome(
                Some(7),
                7,
                Ok(Err(("Couldn't save.".into(), Some((3, true)))))
            ),
            SubmitOutcome::Failed {
                message: "Couldn't save.".into(),
                saved: Some((3, true)),
            }
        );
        assert_eq!(
            submit_outcome(Some(7), 7, Err(())),
            SubmitOutcome::Failed {
                message: copy::RECONNECTING.to_string(),
                saved: None,
            }
        );
    }
}

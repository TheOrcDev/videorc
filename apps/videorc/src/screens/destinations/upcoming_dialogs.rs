//! Upcoming's three questions (`scheduled-streams.tsx`): "Cancel this … ?" /
//! "Move draft to Past?" (P856), "Find the … created" with its candidate
//! select (P857), and "Use this … for Go Live" with its destination select
//! and the "No … destination signs in as …" alert (P858, P859).

use gpui::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use serde_json::{Value, json};
use videorc_app_core::livestream::scheduled::{self, Event};
use videorc_app_core::livestream::scheduled_copy as copy;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::Dialog;
use videorc_kit::label::static_text_with_id;
use videorc_kit::select::Select;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::DestinationsPanel;
use crate::screens::dialogs::after_open_change;

/// One thing a recovery can pick (`ScheduledStreamCandidate`).
#[derive(Clone, Debug)]
pub(super) struct Candidate {
    pub id: String,
    pub kind: Option<String>,
    pub label: String,
}

impl Candidate {
    /// `title · when-or-profile · id`, as the Electron select writes it.
    pub(super) fn from_json(value: &Value) -> Option<Self> {
        let id = value.get("id")?.as_str()?.to_string();
        let kind = value
            .get("candidateKind")
            .and_then(Value::as_str)
            .map(str::to_string);
        let title = value
            .pointer("/snippet/title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let detail = if kind.as_deref() == Some("ingest") {
            let resolution = value
                .pointer("/profile/resolution")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let rate = value
                .pointer("/profile/frameRate")
                .and_then(Value::as_str)
                .unwrap_or_default();
            format!("{resolution} / {rate}")
        } else {
            value
                .pointer("/snippet/scheduledStartTime")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Some(Self {
            label: format!("{title} · {detail} · {id}"),
            id,
            kind,
        })
    }
}

pub(super) struct Recovering {
    pub event: Event,
    pub candidates: Vec<Candidate>,
    pub selected: Option<String>,
}

pub(super) struct Starting {
    pub event: Event,
    pub target_id: Option<String>,
    pub error: Option<String>,
}

impl DestinationsPanel {
    // --- Cancel / Move to Past ---

    pub(super) fn ask_cancel(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_target = Some(event);
        self.cancel_dialog.open(window, cx);
        cx.notify();
    }

    fn close_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_target.take().is_none() {
            return;
        }
        if self.cancel_dialog.is_open() {
            self.cancel_dialog.close(window, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_dialog_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(event) = &self.cancel_target else {
            return div().into_any_element();
        };
        if !self.cancel_dialog.is_open() {
            return div().into_any_element();
        }
        let label = scheduled::provider_label(event.provider());
        let noun = scheduled::provider_noun(event.provider());
        let on_platform = event.provider_event_id.is_some();
        let (title, description, keep, confirm) = if on_platform {
            (
                copy::cancel_title(label, noun),
                copy::cancel_description(label),
                copy::KEEP_EVENT,
                copy::CANCEL_EVENT,
            )
        } else {
            (
                copy::MOVE_DRAFT_TO_PAST.to_string(),
                copy::draft_description(label),
                copy::KEEP_DRAFT,
                copy::MOVE_TO_PAST,
            )
        };
        let entity = cx.entity();
        #[cfg(debug_assertions)]
        let pending_any = self
            .smoke_upcoming
            .as_ref()
            .map(|ov| !ov.state.pending.is_empty())
            .unwrap_or_else(|| !self.scheduled.pending.is_empty());
        #[cfg(not(debug_assertions))]
        let pending_any = !self.scheduled.pending.is_empty();
        let busy = self.question_busy || pending_any;
        Dialog::new("scheduled-cancel", &self.cancel_dialog, title)
            .description(description)
            .close_button(false)
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_cancel(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("scheduled-cancel-keep")
                    .label(keep)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_cancel(window, cx))
                        }
                    }),
            )
            .footer(
                Button::new("scheduled-cancel-confirm")
                    .label(confirm)
                    .variant(ButtonVariant::Destructive)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.confirm_cancel(window, cx))
                    }),
            )
            .into_any_element()
    }

    fn confirm_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self.cancel_target.clone() else {
            return;
        };
        // Pending before anything is spawned: a double-click sends one Cancel.
        if self.question_busy {
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            ov.actions.push(format!("cancel:{}", event.id));
            if let Some(row) = ov.state.events.iter_mut().find(|e| e.id == event.id) {
                row.lifecycle = "canceled".to_string();
                row.error = None;
            }
            self.cancel_target = None;
            if self.cancel_dialog.is_open() {
                self.cancel_dialog.close(window, cx);
            }
            cx.notify();
            return;
        }
        self.question_busy = true;
        cx.notify();
        let studio = self.studio.clone();
        let params = json!({ "eventId": event.id, "expectedRevision": event.revision });
        let job = self
            .runtime
            .spawn(async move { studio.scheduled_mutate("cancel", params).await });
        cx.spawn_in(window, async move |this, cx| {
            let ok = matches!(job.await, Ok(Ok(_)));
            let _ = this.update_in(cx, |this, window, cx| {
                this.question_busy = false;
                if ok {
                    this.cancel_target = None;
                    this.cancel_dialog.close(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Recover ---

    /// Recover: an event Videorc made on the platform is checked again; one
    /// that may not exist yet (or a stream the platform may have made) asks
    /// which candidate is it.
    pub(super) fn recover_event(
        &mut self,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let creating_stream = event
            .preparation
            .as_ref()
            .and_then(|p| p.get("phase"))
            .and_then(Value::as_str)
            == Some("creating-stream");
        if event.provider_event_id.is_some() && !creating_stream {
            self.event_action("recover", &event, cx);
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            let id = event.id.clone();
            self.repairs.remove(&id);
            ov.actions.push(format!("candidates:{id}"));
            if let Some(error) = ov.candidates_error.clone() {
                self.repairs.insert(
                    id,
                    super::upcoming::RepairUi {
                        fixing: false,
                        error: Some(error),
                    },
                );
            } else {
                let candidates = ov.candidates.get(&id).cloned().unwrap_or_default();
                self.recovering = Some(Recovering {
                    event,
                    candidates,
                    selected: None,
                });
                self.recover_dialog.open(window, cx);
            }
            cx.notify();
            return;
        }
        let studio = self.studio.clone();
        let id = event.id.clone();
        self.repairs.remove(&id);
        let job = self.runtime.spawn(async move {
            studio
                .scheduled_request("candidates", json!({ "eventId": id }))
                .await
                .map_err(|error| {
                    videorc_app_core::studio::scheduled::scheduled_user_error(
                        &error,
                        "recover",
                        "the event",
                    )
                })
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match answer {
                    Ok(Ok(Value::Array(rows))) => {
                        let candidates = rows.iter().filter_map(Candidate::from_json).collect();
                        this.recovering = Some(Recovering {
                            event,
                            candidates,
                            selected: None,
                        });
                        this.recover_dialog.open(window, cx);
                    }
                    // The request failed: the row says so, in the streamer's
                    // words (Electron's toastUserError; no toast for a press).
                    Ok(Err(words)) => {
                        this.repairs.insert(
                            event.id.clone(),
                            super::upcoming::RepairUi {
                                fixing: false,
                                error: Some(words),
                            },
                        );
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close_recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recovering.take().is_none() {
            return;
        }
        if self.recover_dialog.is_open() {
            self.recover_dialog.close(window, cx);
        }
        cx.notify();
    }

    pub(super) fn recover_dialog_element(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(recovering) = &self.recovering else {
            return div().into_any_element();
        };
        if !self.recover_dialog.is_open() {
            return div().into_any_element();
        }
        let event = &recovering.event;
        let label = scheduled::provider_label(event.provider());
        let noun = scheduled::provider_noun(event.provider());
        let site = scheduled::provider_site(event.provider());
        let creating_stream = event
            .preparation
            .as_ref()
            .and_then(|p| p.get("phase"))
            .and_then(Value::as_str)
            == Some("creating-stream");
        let (title, description, aria) = if creating_stream {
            (
                copy::find_stream_created(label),
                copy::FIND_STREAM_DESCRIPTION.to_string(),
                copy::INGEST_TO_RECOVER,
            )
        } else {
            (
                copy::find_created(noun, label),
                copy::find_description(label, site),
                copy::EVENT_TO_RECOVER,
            )
        };
        let entity = cx.entity();
        let mut select = Select::new("scheduled-recover-candidate")
            .accessibility_label(aria)
            .placeholder(if recovering.candidates.is_empty() {
                copy::NOTHING_MATCHES
            } else {
                copy::CHOOSE_MATCHING
            })
            .disabled(recovering.candidates.is_empty())
            .full_width(true)
            .value(recovering.selected.clone().map(SharedString::from))
            .on_change({
                let entity = entity.clone();
                move |value: SharedString, _, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(recovering) = this.recovering.as_mut() {
                            recovering.selected = Some(value.to_string());
                        }
                        cx.notify();
                    });
                }
            });
        for candidate in &recovering.candidates {
            select = select.option(candidate.id.clone(), candidate.label.clone());
        }
        #[cfg(debug_assertions)]
        let pending_any = self
            .smoke_upcoming
            .as_ref()
            .map(|ov| !ov.state.pending.is_empty())
            .unwrap_or_else(|| !self.scheduled.pending.is_empty());
        #[cfg(not(debug_assertions))]
        let pending_any = !self.scheduled.pending.is_empty();
        let busy = self.question_busy || pending_any;
        let chosen = recovering.selected.is_some();
        Dialog::new("scheduled-recover", &self.recover_dialog, title)
            .description(description)
            .child(select)
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_recover(window, cx)
                        });
                    }
                }
            })
            .footer(
                Button::new("scheduled-recover-close")
                    .label(copy::CLOSE)
                    .variant(ButtonVariant::Ghost)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_recover(window, cx))
                        }
                    }),
            )
            .footer(
                Button::new("scheduled-recover-use")
                    .label(copy::USE_SELECTED)
                    .variant(ButtonVariant::Default)
                    .disabled(!chosen || busy)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.confirm_recover(window, cx))
                    }),
            )
            .into_any_element()
    }

    fn confirm_recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recovering) = &self.recovering else {
            return;
        };
        let Some(selected) = recovering.selected.clone() else {
            return;
        };
        if self.question_busy {
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut() {
            let event_id = recovering.event.id.clone();
            ov.actions.push(format!("recover:{event_id}:{selected}"));
            if let Some(row) = ov.state.events.iter_mut().find(|e| e.id == event_id) {
                row.create_uncertain = false;
                row.preparation = None;
                row.operation_state = Some("idle".to_string());
                row.error = None;
                if row.provider_event_id.is_none() {
                    row.provider_event_id = Some(selected.clone());
                }
            }
            self.recovering = None;
            if self.recover_dialog.is_open() {
                self.recover_dialog.close(window, cx);
            }
            cx.notify();
            return;
        }
        self.question_busy = true;
        cx.notify();
        let kind = recovering
            .candidates
            .iter()
            .find(|candidate| candidate.id == selected)
            .and_then(|candidate| candidate.kind.clone());
        let event = recovering.event.clone();
        let studio = self.studio.clone();
        let params = json!({
            "eventId": event.id,
            "expectedRevision": event.revision,
            "candidateId": selected,
            "candidateKind": kind,
        });
        let job = self
            .runtime
            .spawn(async move { studio.scheduled_mutate("recover", params).await });
        cx.spawn_in(window, async move |this, cx| {
            let ok = matches!(job.await, Ok(Ok(_)));
            let _ = this.update_in(cx, |this, window, cx| {
                this.question_busy = false;
                if ok {
                    this.recovering = None;
                    this.recover_dialog.close(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Use for Go Live ---

    pub(super) fn start_event(
        &mut self,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.starting = Some(Starting {
            event,
            target_id: None,
            error: None,
        });
        self.start_dialog.open(window, cx);
        cx.notify();
    }

    fn close_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.starting.take().is_none() {
            return;
        }
        if self.start_dialog.is_open() {
            self.start_dialog.close(window, cx);
        }
        cx.notify();
    }

    /// The destinations that sign in as the event's own account
    /// (`startTargets`): the platform's OAuth destinations of that account.
    fn start_targets(&self, event: &Event) -> Vec<(String, String)> {
        #[cfg(debug_assertions)]
        if let Some(targets) = self
            .smoke_upcoming
            .as_ref()
            .and_then(|ov| ov.start_targets.as_ref())
        {
            return matching_start_targets(&json!({ "streaming": { "targets": targets } }), event);
        }
        let doc = self.studio.snapshot().settings.capture_doc;
        matching_start_targets(&doc, event)
    }

    pub(super) fn start_dialog_element(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(starting) = &self.starting else {
            return div().into_any_element();
        };
        if !self.start_dialog.is_open() {
            return div().into_any_element();
        }
        let t = theme::current(window, cx).theme();
        let event = &starting.event;
        let label = scheduled::provider_label(event.provider());
        let noun = scheduled::provider_noun(event.provider());
        let targets = self.start_targets(event);
        let entity = cx.entity();
        let body: AnyElement = if targets.is_empty() {
            // The select used to open empty and say nothing (D-32).
            let account = if event.account_label.is_empty() {
                copy::THIS_ACCOUNT.to_string()
            } else {
                event.account_label.clone()
            };
            Alert::new("upcoming-no-destination")
                .variant(AlertVariant::Quiet)
                .title(copy::no_destination_signs_in(label, &account))
                .description(static_text_with_id(
                    "upcoming-no-destination-description",
                    copy::NO_DESTINATION_HOWTO,
                ))
                .action(
                    Button::new("upcoming-open-setup")
                        .label(copy::OPEN_SETUP)
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Outline)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.close_start(window, cx);
                                    this.set_tab(super::DestinationsTab::Setup, cx);
                                })
                            }
                        }),
                )
                .into_any_element()
        } else {
            let mut select = Select::new("scheduled-start-target")
                .accessibility_label(copy::LIVESTREAM_DESTINATION)
                .placeholder(copy::choose_destination(label))
                .full_width(true)
                .value(starting.target_id.clone().map(SharedString::from))
                .on_change({
                    let entity = entity.clone();
                    move |value: SharedString, _, cx| {
                        entity.update(cx, |this, cx| {
                            if let Some(starting) = this.starting.as_mut() {
                                starting.target_id = Some(value.to_string());
                                starting.error = None;
                            }
                            cx.notify();
                        });
                    }
                });
            for (id, name) in &targets {
                select = select.option(id.clone(), name.clone());
            }
            let mut column = div().flex().flex_col().gap(px(8.)).child(select);
            if let Some(error) = &starting.error {
                column = column.child(
                    div()
                        .id("scheduled-start-error")
                        .role(gpui::Role::Alert)
                        .aria_label(error.clone())
                        .type_scale(text::META)
                        .text_color(hsla(t.destructive))
                        .child(static_text_with_id(
                            "scheduled-start-error-text",
                            error.clone(),
                        )),
                );
            }
            column.into_any_element()
        };
        let chosen = starting.target_id.is_some() && !self.question_busy;
        Dialog::new(
            "scheduled-start",
            &self.start_dialog,
            copy::use_title(label, noun),
        )
        .description(copy::use_description(
            &event.requested.title,
            &event.account_label,
        ))
        .child(body)
        .on_open_change({
            let entity = entity.clone();
            move |open, _, window, cx| {
                if !open {
                    after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                        this.close_start(window, cx)
                    });
                }
            }
        })
        .footer(
            Button::new("scheduled-start-cancel")
                .label(copy::CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| entity.update(cx, |this, cx| this.close_start(window, cx))
                }),
        )
        .footer(
            Button::new("scheduled-start-use")
                .label(copy::USE_SAVED_EVENT)
                .variant(ButtonVariant::Default)
                .disabled(!chosen)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.confirm_start(window, cx))
                }),
        )
        .into_any_element()
    }

    fn confirm_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(starting) = &self.starting else {
            return;
        };
        let Some(target_id) = starting.target_id.clone() else {
            return;
        };
        if self.question_busy {
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(ov) = self.smoke_upcoming.as_mut()
            && ov.start_targets.is_some()
        {
            let event_id = starting.event.id.clone();
            ov.actions.push(format!("start:{event_id}:{target_id}"));
            self.starting = None;
            if self.start_dialog.is_open() {
                self.start_dialog.close(window, cx);
            }
            cx.notify();
            return;
        }
        self.question_busy = true;
        cx.notify();
        let event = starting.event.clone();
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.use_scheduled_for_go_live(&target_id, &event).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.question_busy = false;
                match result {
                    Ok(Ok(())) => {
                        this.starting = None;
                        if this.start_dialog.is_open() {
                            this.start_dialog.close(window, cx);
                        }
                    }
                    Ok(Err(message)) => {
                        if let Some(starting) = this.starting.as_mut() {
                            starting.error = Some(message);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn matching_start_targets(doc: &Value, event: &Event) -> Vec<(String, String)> {
    let Some(account_id) = event.account_id.as_deref().filter(|id| !id.is_empty()) else {
        return Vec::new();
    };
    doc["streaming"]["targets"]
        .as_array()
        .map(|targets| {
            targets
                .iter()
                .filter(|target| {
                    target["platform"] == event.provider()
                        && target["authMode"] == "oauth"
                        && target["accountId"].as_str() == Some(account_id)
                })
                .filter_map(|target| {
                    Some((
                        target["id"].as_str()?.to_string(),
                        target["label"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_targets_never_matches_unlinked_account_none_to_none() {
        let doc = json!({
            "streaming": {
                "targets": [
                    { "id": "yt-unlinked", "label": "YouTube (unlinked)", "platform": "youtube", "authMode": "oauth" },
                    { "id": "yt-linked", "label": "YouTube Main", "platform": "youtube", "authMode": "oauth", "accountId": "acct-1" },
                    { "id": "yt-rtmp", "label": "YouTube RTMP", "platform": "youtube", "authMode": "rtmp", "accountId": "acct-1" },
                    { "id": "x-linked", "label": "X Main", "platform": "x", "authMode": "oauth", "accountId": "acct-1" }
                ]
            }
        });
        let unlinked_event = Event {
            id: "ev-none".into(),
            provider: Some("youtube".into()),
            account_id: None,
            ..Event::default()
        };
        assert!(matching_start_targets(&doc, &unlinked_event).is_empty());

        let linked_event = Event {
            id: "ev-linked".into(),
            provider: Some("youtube".into()),
            account_id: Some("acct-1".into()),
            ..Event::default()
        };
        assert_eq!(
            matching_start_targets(&doc, &linked_event),
            vec![("yt-linked".to_string(), "YouTube Main".to_string())]
        );
    }
}

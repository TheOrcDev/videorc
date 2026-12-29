//! Stream details basics on Setup (`MetadataEditor` title/description/privacy/save).

use gpui::{AnyElement, Context, Entity, Focusable, Role, Window, div, prelude::*, px};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::details;
use videorc_app_core::livestream::{DetailsState, details as details_mod};
use videorc_kit::StatusBadge;
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::InputState;
use videorc_kit::panel_section::PanelSection;
use videorc_kit::status_dot::StatusTone;
use videorc_kit::textarea::TextareaState;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::DestinationsPanel;

pub(super) struct DetailsInputs {
    pub title: Entity<InputState>,
    pub description: Entity<TextareaState>,
    seeded_at: Option<String>,
}

impl DestinationsPanel {
    pub(super) fn ensure_details_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.details_inputs.is_some() {
            return;
        }
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(page_copy::UNTITLED));
        let description =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(page_copy::OPTIONAL));
        cx.subscribe(&title, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                this.studio.patch_metadata_draft(|draft| {
                    draft.title = value;
                });
                this.details_dirty = true;
                this.title_checked = true;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&description, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                this.studio.patch_metadata_draft(|draft| {
                    draft.description = value;
                });
                this.details_dirty = true;
                cx.notify();
            }
        })
        .detach();
        self.details_inputs = Some(DetailsInputs {
            title,
            description,
            seeded_at: None,
        });
    }

    pub(super) fn sync_details_inputs(
        &mut self,
        state: &DetailsState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(inputs) = self.details_inputs.as_mut() else {
            return;
        };
        let Some(draft) = state.draft.as_ref() else {
            return;
        };
        // A save (a new `updatedAt`) refills both fields and is clean.
        if inputs.seeded_at.as_deref() != Some(draft.updated_at.as_str()) {
            inputs.title.update(cx, |input, cx| {
                input.set_value(draft.title.clone(), window, cx);
            });
            inputs.description.update(cx, |input, cx| {
                input.set_value(draft.description.clone(), window, cx);
            });
            inputs.seeded_at = Some(draft.updated_at.clone());
            self.details_dirty = false;
            return;
        }
        // The draft changed elsewhere (Go live's fields, then Cancel or
        // not): Electron has one draft, so a field nobody is typing in
        // follows it, and the edit is unsaved here too.
        let mut followed = false;
        let title = inputs.title.clone();
        if !title.read(cx).focus_handle(cx).is_focused(window)
            && title.read(cx).value().as_ref() != draft.title.as_str()
        {
            title.update(cx, |input, cx| {
                input.set_value(draft.title.clone(), window, cx)
            });
            followed = true;
        }
        let description = inputs.description.clone();
        if !description.read(cx).focus_handle(cx).is_focused(window)
            && description.read(cx).value().as_ref() != draft.description.as_str()
        {
            description.update(cx, |input, cx| {
                input.set_value(draft.description.clone(), window, cx)
            });
            followed = true;
        }
        if followed {
            self.details_dirty = true;
        }
    }

    pub(super) fn details_section(
        &mut self,
        state: &DetailsState,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        if state.draft.is_none() {
            return PanelSection::new("destinations-details")
                .title(page_copy::STREAM_DETAILS)
                .child(
                    div()
                        .id("stream-details-loading")
                        .role(Role::Status)
                        .aria_label(page_copy::LOADING_DETAILS)
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(page_copy::LOADING_DETAILS),
                )
                .into_any_element();
        }

        let dirty = self.details_dirty;
        let status = details_mod::details_status(dirty, state.validation.as_ref());
        let mut section = PanelSection::new("destinations-details")
            .title(page_copy::STREAM_DETAILS)
            .icon(icon(IconName::TextAa, 16., hsla(t.muted_foreground)));
        // The header's end: the status, then Save (`variant="secondary"`).
        let mut action = div().flex().items_center().gap(px(8.));
        // `StatusBadge` (the tone's dot and the words).
        if let Some((tone, label)) = status {
            let tone = match tone {
                "good" => StatusTone::Good,
                "warn" => StatusTone::Warn,
                _ => StatusTone::Neutral,
            };
            action = action.child(StatusBadge::new(label).tone(tone));
        }
        action = action.child(
            Button::new("stream-details-save")
                .label(if state.save_pending {
                    page_copy::SAVING
                } else {
                    page_copy::SAVE
                })
                .variant(ButtonVariant::Secondary)
                .icon(IconName::FloppyDisk)
                .disabled(disabled || state.save_pending)
                .on_click({
                    let entity = entity.clone();
                    move |_, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.title_checked = true;
                            this.save_details();
                            cx.notify();
                        })
                    }
                }),
        );
        section = section.action(action);

        let Some(inputs) = &self.details_inputs else {
            return section.into_any_element();
        };

        // Electron's `titleRequired={titleChecked}`: an empty title is no
        // error until the streamer has edited it or pressed Save (V-3).
        let title_empty = state
            .draft
            .as_ref()
            .is_none_or(|draft| draft.title.trim().is_empty());
        // `BroadcastInfoFields` judges the typed words itself
        // (`broadcastInfoIssues`): an edit drops the backend's validation
        // until the draft is checked again, and the emptied title must still
        // say so (P749). The backend's own issue stays the fallback.
        let (local_title, local_description) = state
            .draft
            .as_ref()
            .map(|draft| details::info_issues(&draft.title, &draft.description, self.title_checked))
            .unwrap_or_default();
        let title_issue = local_title.or_else(|| {
            state
                .validation
                .as_ref()
                .and_then(|v| v.issue("title", None))
                .filter(|_| self.title_checked || !title_empty)
                .map(|i| i.message.clone())
        });
        let description_issue = local_description.or_else(|| {
            state
                .validation
                .as_ref()
                .and_then(|v| v.issue("description", None))
                .map(|i| i.message.clone())
        });

        // `BroadcastInfoFields`: privacy is YouTube's, drawn while a YouTube
        // destination is on.
        let capture = self.studio.snapshot().settings.capture_doc.clone();
        let youtube_on = videorc_app_core::livestream::targets::targets(&capture)
            .iter()
            .any(|target| target.enabled && target.platform == "youtube");
        let draft_now = state.draft.as_ref();
        section = section.child(crate::screens::broadcast_fields::broadcast_info_fields(
            t,
            crate::screens::broadcast_fields::Fields {
                id: "stream",
                title: &inputs.title,
                title_counter: details::title_counter(
                    &draft_now.map(|d| d.title.clone()).unwrap_or_default(),
                ),
                title_error: title_issue,
                description: &inputs.description,
                description_error: description_issue,
                page: &self.setup_scroll,
                privacy: youtube_on
                    .then(|| draft_now.map(|d| d.default_privacy).unwrap_or_default()),
                disabled: disabled || state.save_pending,
            },
            {
                let entity = entity.clone();
                move |privacy, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.studio.patch_metadata_draft(|draft| {
                            draft.default_privacy = privacy;
                        });
                        this.details_dirty = true;
                        cx.notify();
                    });
                }
            },
        ));

        let youtube_signed_in = self
            .studio
            .platforms_now()
            .account("youtube")
            .is_some_and(|a| !a.account_id.is_empty());
        let draft = state.draft.as_ref();
        let thumbnail_asset_id = draft.and_then(|d| d.thumbnail_asset_id.as_deref());
        self.sync_thumbnail_preview(thumbnail_asset_id);
        // P737 (`ThumbnailField`): only while a YouTube destination is on,
        // and off until the YouTube account is signed in (a stream key
        // can't take a thumbnail; the hint says so).
        if youtube_on {
            section = section.child(self.thumbnail_row(
                thumbnail_asset_id,
                youtube_signed_in,
                disabled || state.save_pending || !youtube_signed_in,
                window,
                cx,
            ));
        }

        // P738–P746: the rows for each destination (its categories,
        // language, X's announcement and Made for kids live inside them).
        if let Some(draft) = state.draft.as_ref() {
            section = section.child(self.details_for_each(
                draft,
                state.validation.as_ref(),
                disabled || state.save_pending,
                t,
                window,
                cx,
            ));
        }

        section.into_any_element()
    }

    fn save_details(&self) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.save_metadata_draft().await;
        });
    }
}

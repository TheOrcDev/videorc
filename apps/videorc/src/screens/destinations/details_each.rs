//! Stream details → "Details for each destination" (P738–P746,
//! `streaming-tab.tsx` `Accordion` + `MetadataOverride`): one row per native
//! destination in use (YouTube, Twitch, Kick, X), in Destinations order.
//! Closed, a row is its label and a one-line summary; open, it holds that
//! destination's own settings: the custom title switch (and its title,
//! YouTube's description and privacy), Made for kids, the categories,
//! Twitch's language and X's announcement. A row whose title has an issue
//! stays open, with a Needs attention mark, so the warning is never hidden.
//! With no native destination on, one line says how to get rows.

use gpui::{AnyElement, Context, Entity, Focusable, SharedString, Window, div, prelude::*, px};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::details::{
    self, MetadataDraft, Privacy, TargetDraft, Validation,
};
use videorc_kit::collapsible::Collapsible;
use videorc_kit::field::{Field, FieldError};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::select::Select;
use videorc_kit::settings_row::SettingsRow;
use videorc_kit::switch::Switch;
use videorc_kit::textarea::TextareaState;
use videorc_kit::theme::{TypeScale, hsla};
use videorc_kit::tokens::{Theme, radius, text};

use super::DestinationsPanel;
use crate::screens::broadcast_fields::{description_box, privacy_from_value, privacy_value};

/// A destination's own title (and YouTube's description) boxes.
pub(super) struct OverrideInputs {
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    /// The placeholders last set (the shared title and description), so a
    /// render sets them only when they change.
    title_placeholder: String,
    description_placeholder: String,
}

/// Which rows are open: the ones the streamer opened, and every row whose
/// title has an issue (`accordionValue`).
pub(super) fn row_open(
    opened: &std::collections::BTreeSet<String>,
    platform: &str,
    issue: bool,
) -> bool {
    issue || opened.contains(platform)
}

/// The row's spoken name: its label and its summary, as the trigger reads.
pub(super) fn row_name(label: &str, summary: &str, issue: bool) -> String {
    if issue {
        format!("{label}, {summary}, {}", page_copy::NEEDS_ATTENTION)
    } else {
        format!("{label}, {summary}")
    }
}

/// Electron's field descriptions under a custom title.
fn title_description(platform: &str) -> Option<&'static str> {
    match platform {
        "twitch" => Some(page_copy::TWITCH_SUPPORTS),
        "x" => Some(page_copy::X_TITLE_IS_POST),
        _ => None,
    }
}

impl DestinationsPanel {
    /// The accordion, or the line that says how to get one (P739).
    pub(super) fn details_for_each(
        &mut self,
        draft: &MetadataDraft,
        validation: Option<&Validation>,
        disabled: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let capture = self.studio.snapshot().settings.capture_doc.clone();
        let targets = videorc_app_core::livestream::targets::targets(&capture);
        let visible = details::visible_overrides(&targets, &draft.target_overrides);
        if visible.is_empty() {
            return div()
                .id("stream-details-turn-on")
                .role(gpui::Role::Label)
                .aria_label(SharedString::from(page_copy::TURN_ON_FOR_DETAILS))
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(page_copy::TURN_ON_FOR_DETAILS)
                .into_any_element();
        }
        let count = visible.len();
        let mut group = div()
            .id("stream-details-for-each")
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(page_copy::DETAILS_FOR_EACH))
            .flex()
            .flex_col();
        for (index, (target, label)) in visible.into_iter().enumerate() {
            let row = self.details_row(&target, &label, draft, validation, disabled, t, window, cx);
            group = group.child(
                div()
                    .when(index + 1 < count, |item| {
                        item.border_b_1().border_color(hsla(t.border))
                    })
                    .child(row),
            );
        }
        group.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn details_row(
        &mut self,
        target: &TargetDraft,
        label: &str,
        draft: &MetadataDraft,
        validation: Option<&Validation>,
        disabled: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let platform = target.platform.clone();
        let issue = validation.and_then(|v| v.issue("title", Some(&platform)));
        let open = row_open(&self.details_open, &platform, issue.is_some());
        let summary = details::override_summary(draft.default_privacy, target);
        // `AccordionTrigger`: glyph, label, the summary in small secondary
        // text, and the Needs attention mark.
        let trigger = div()
            .w_full()
            .min_h(px(44.))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .child(crate::screens::platform_glyph(&platform))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_baseline()
                    .gap(px(8.))
                    .child(div().truncate().child(label.to_string()))
                    .child(
                        div()
                            .truncate()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(summary.clone()),
                    ),
            )
            .when(issue.is_some(), |row| {
                row.child(icon(IconName::WarningFill, 16., hsla(t.warning)))
            });
        let entity = cx.entity();
        let mut row = Collapsible::new(SharedString::from(format!("stream-details-{platform}")))
            .unstyled(true)
            .header_radius(radius::ROW)
            .open(open)
            .accessibility_label(row_name(label, &summary, issue.is_some()))
            .trigger(trigger)
            .on_toggle({
                let platform = platform.clone();
                move |now, _, cx| {
                    entity.update(cx, |this, cx| {
                        if now {
                            this.details_open.insert(platform.clone());
                        } else {
                            this.details_open.remove(&platform);
                        }
                        cx.notify();
                    })
                }
            });
        if open {
            let body = self.override_body(
                target,
                label,
                draft,
                issue.map(|i| i.message.clone()),
                disabled,
                t,
                window,
                cx,
            );
            row = row.content(body);
        }
        row.into_any_element()
    }

    fn ensure_override_inputs(
        &mut self,
        target: &TargetDraft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<TextareaState>) {
        let platform = target.platform.clone();
        if !self.override_inputs.contains_key(&platform) {
            let title = cx.new(|cx| {
                let mut state = InputState::new(window, cx);
                state.set_value(target.title.clone(), window, cx);
                state
            });
            let description = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx);
                state.set_value(target.description.clone(), window, cx);
                state
            });
            cx.subscribe(&title, {
                let platform = platform.clone();
                move |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = state.read(cx).value().to_string();
                        this.studio
                            .patch_target_metadata_draft(&platform, |draft| draft.title = value);
                        this.details_dirty = true;
                        cx.notify();
                    }
                }
            })
            .detach();
            cx.subscribe(&description, {
                let platform = platform.clone();
                move |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = state.read(cx).value().to_string();
                        this.studio.patch_target_metadata_draft(&platform, |draft| {
                            draft.description = value
                        });
                        this.details_dirty = true;
                        cx.notify();
                    }
                }
            })
            .detach();
            self.override_inputs.insert(
                platform.clone(),
                OverrideInputs {
                    title,
                    description,
                    title_placeholder: String::new(),
                    description_placeholder: String::new(),
                },
            );
        }
        let inputs = &self.override_inputs[&platform];
        let (title, description) = (inputs.title.clone(), inputs.description.clone());
        // A box nobody is typing in follows the draft (a save, a reload).
        if !title.read(cx).focus_handle(cx).is_focused(window)
            && title.read(cx).value().as_ref() != target.title.as_str()
        {
            let value = target.title.clone();
            title.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        if !description.read(cx).focus_handle(cx).is_focused(window)
            && description.read(cx).value().as_ref() != target.description.as_str()
        {
            let value = target.description.clone();
            description.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        (title, description)
    }

    /// `MetadataOverride`.
    #[allow(clippy::too_many_arguments)]
    fn override_body(
        &mut self,
        target: &TargetDraft,
        label: &str,
        draft: &MetadataDraft,
        title_issue: Option<String>,
        disabled: bool,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let platform = target.platform.clone();
        let youtube = platform == "youtube";
        let entity = cx.entity();
        let patch = {
            let entity = entity.clone();
            let platform = platform.clone();
            move |edit: Box<dyn FnOnce(&mut TargetDraft)>, cx: &mut gpui::App| {
                entity.update(cx, |this, cx| {
                    this.studio.patch_target_metadata_draft(&platform, edit);
                    this.details_dirty = true;
                    cx.notify();
                })
            }
        };
        let mut body = div().flex().flex_col().gap(px(12.)).px(px(12.)).pb(px(12.));

        // P740: the switch gates custom text only; the platform's settings
        // below it always apply.
        body = body.child(
            SettingsRow::new(
                SharedString::from(format!("{platform}-metadata-customize-row")),
                page_copy::CUSTOM_TITLE,
            )
            .flush(true)
            .description_balanced(details::custom_text_hint(target.customize, youtube, label))
            .child(
                Switch::new(SharedString::from(format!("{platform}-metadata-customize")))
                    .accessibility_label(page_copy::custom_title_for(label))
                    .checked(target.customize)
                    .disabled(disabled)
                    .on_change({
                        let patch = patch.clone();
                        move |customize, _, cx| {
                            patch(Box::new(move |draft| draft.customize = customize), cx)
                        }
                    }),
            ),
        );

        if target.customize {
            let (title, description) = self.ensure_override_inputs(target, window, cx);
            let placeholder = if draft.title.trim().is_empty() {
                page_copy::UNTITLED.to_string()
            } else {
                draft.title.clone()
            };
            if let Some(inputs) = self.override_inputs.get_mut(&platform)
                && inputs.title_placeholder != placeholder
            {
                inputs.title_placeholder = placeholder.clone();
                title.update(cx, |state, cx| {
                    state.set_placeholder(placeholder, window, cx)
                });
            }
            let mut field = Field::new(SharedString::from(format!(
                "{platform}-metadata-title-field"
            )))
            .label(page_copy::TITLE)
            .child(
                Input::new(
                    SharedString::from(format!("{platform}-metadata-title")),
                    &title,
                )
                .accessibility_label(format!("{label} {}", page_copy::TITLE))
                .disabled(disabled)
                .invalid(title_issue.is_some()),
            );
            if let Some(issue) = title_issue {
                field = field.label_after(FieldError::new(issue));
            }
            if let Some(note) = title_description(&platform) {
                field = field.description(note);
            }
            body = body.child(field);
            if youtube {
                let placeholder = if draft.description.trim().is_empty() {
                    page_copy::OPTIONAL.to_string()
                } else {
                    draft.description.clone()
                };
                if let Some(inputs) = self.override_inputs.get_mut(&platform)
                    && inputs.description_placeholder != placeholder
                {
                    inputs.description_placeholder = placeholder.clone();
                    description.update(cx, |state, cx| {
                        state.set_placeholder(placeholder, window, cx)
                    });
                }
                body = body.child(
                    Field::new("youtube-metadata-description-field")
                        .label(page_copy::DESCRIPTION)
                        .child(
                            description_box(
                                "youtube-metadata-description",
                                &description,
                                &self.setup_scroll,
                            )
                            .accessibility_label(format!("{label} {}", page_copy::DESCRIPTION))
                            .disabled(disabled),
                        ),
                );
                let mut privacy = SegmentedControl::new("youtube-metadata-privacy")
                    .full(true)
                    .accessibility_label(format!("{label} {}", page_copy::PRIVACY))
                    .disabled(disabled)
                    .value(Some(SharedString::from(privacy_value(target.privacy))))
                    .on_change({
                        let patch = patch.clone();
                        move |value: SharedString, _, cx| {
                            let privacy: Privacy = privacy_from_value(value.as_ref());
                            patch(Box::new(move |draft| draft.privacy = privacy), cx)
                        }
                    });
                for option in Privacy::ALL {
                    privacy = privacy.option(Segment::new(privacy_value(option), option.label()));
                }
                body = body.child(
                    Field::new("youtube-metadata-privacy-field")
                        .label(page_copy::PRIVACY)
                        .child(privacy),
                );
            }
        }

        match platform.as_str() {
            // P744: a boolean is a Switch (plan 174 S1.7).
            "youtube" => {
                body = body.child(
                    SettingsRow::new(
                        "youtube-metadata-made-for-kids-row",
                        page_copy::MADE_FOR_KIDS,
                    )
                    .flush(true)
                    .child(
                        Switch::new("youtube-metadata-made-for-kids")
                            .accessibility_label(page_copy::MADE_FOR_KIDS)
                            .checked(target.youtube_made_for_kids == Some(true))
                            .disabled(disabled)
                            .on_change({
                                let patch = patch.clone();
                                move |kids, _, cx| {
                                    patch(
                                        Box::new(move |draft| {
                                            draft.youtube_made_for_kids = Some(kids)
                                        }),
                                        cx,
                                    )
                                }
                            }),
                    ),
                );
            }
            "twitch" => {
                if self.studio.platforms_now().account("twitch").is_some() {
                    body = body.child(self.category_row(
                        "twitch",
                        page_copy::TWITCH_CATEGORY,
                        target.twitch_category_id.as_deref(),
                        target.twitch_category_name.as_deref(),
                        disabled,
                        window,
                        cx,
                    ));
                }
                // P746: Twitch's language.
                let current = target
                    .twitch_language
                    .as_deref()
                    .map(|l| l.trim().to_lowercase());
                let mut select = Select::new("twitch-language")
                    .accessibility_label(format!("Twitch {}", page_copy::LANGUAGE))
                    .full_width(true)
                    .placeholder(page_copy::CHOOSE_LANGUAGE)
                    .disabled(disabled)
                    .value(
                        current
                            .clone()
                            .filter(|c| !c.is_empty())
                            .map(SharedString::from),
                    )
                    .on_change({
                        let patch = patch.clone();
                        move |value: SharedString, _, cx| {
                            let language = value.to_string();
                            patch(
                                Box::new(move |draft| draft.twitch_language = Some(language)),
                                cx,
                            )
                        }
                    });
                for (code, name) in details::language_options(current.as_deref()) {
                    select = select.option(code, name);
                }
                body = body.child(
                    Field::new("twitch-language-field")
                        .label(page_copy::LANGUAGE)
                        .child(select),
                );
            }
            "kick" => {
                if self.studio.platforms_now().account("kick").is_some() {
                    let kick_id = target.kick_category_id.map(|id| id.to_string());
                    body = body.child(self.category_row(
                        "kick",
                        page_copy::KICK_CATEGORY,
                        kick_id.as_deref(),
                        target.kick_category_name.as_deref(),
                        disabled,
                        window,
                        cx,
                    ));
                    body = body.child(
                        div()
                            .type_scale(text::META)
                            .text_color(hsla(t.muted_foreground))
                            .child(page_copy::KICK_NEEDS_CATEGORY),
                    );
                }
            }
            "x" => {
                body = body.child(self.x_details_rows(
                    target.x_category_id.as_deref(),
                    target.x_category_name.as_deref(),
                    target.x_announce,
                    disabled,
                    window,
                    cx,
                ));
            }
            _ => {}
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_with_a_title_issue_stays_open() {
        let mut opened = std::collections::BTreeSet::new();
        assert!(!row_open(&opened, "youtube", false));
        assert!(row_open(&opened, "youtube", true));
        opened.insert("twitch".to_string());
        assert!(row_open(&opened, "twitch", false));
        assert!(!row_open(&opened, "kick", false));
    }

    #[test]
    fn the_row_says_its_summary_and_needs_attention() {
        assert_eq!(
            row_name("YouTube", "Shared title · Unlisted", false),
            "YouTube, Shared title · Unlisted"
        );
        assert_eq!(
            row_name("Twitch", "Own title", true),
            "Twitch, Own title, Needs attention"
        );
        assert_eq!(
            title_description("twitch"),
            Some("Twitch supports title, category, and language.")
        );
        assert_eq!(title_description("youtube"), None);
    }
}

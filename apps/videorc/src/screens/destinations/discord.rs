//! Discord announcements tab (P877-P895).

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, KeyDownEvent, SharedString, Window, div,
    prelude::*, px,
};
use gpui_base::input::InputEvent;
use serde_json::json;
use videorc_app_core::livestream::copy as page_copy;
use videorc_app_core::livestream::discord::{self, DiscordView, Test};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::Dialog;
use videorc_kit::field::{Field as KitField, FieldError};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::select::Select;
use videorc_kit::settings_row::{SettingsGroup, SettingsRow};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;

use super::DestinationsPanel;
use crate::screens::dialogs::after_open_change;

/// Inline editor state for a single destination link row (`P893`).
pub(super) struct DiscordLinkEdit {
    pub target_id: String,
    pub input: Entity<InputState>,
}

/// Dialog title for removing a Discord webhook (`P895`, `discord-section.tsx:373`).
pub(crate) fn remove_webhook_title(name: Option<&str>) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => page_copy::remove_named_webhook(name),
        None => page_copy::REMOVE_DISCORD_WEBHOOK.to_string(),
    }
}

impl DestinationsPanel {
    pub(super) fn ensure_discord_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.discord_paste.is_some() {
            return;
        }
        let paste =
            cx.new(|cx| InputState::new(window, cx).placeholder(page_copy::WEBHOOK_PLACEHOLDER));
        cx.subscribe_in(
            &paste,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.discord_memory.paste = state.read(cx).value().to_string();
                    this.discord_memory.refusal = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let value = state.read(cx).value().to_string();
                    if !this.discord_memory.paste_pending
                        && !value.trim().is_empty()
                        && discord::webhook_format_error(&value).is_none()
                    {
                        this.discord_memory.paste = value;
                        this.connect_webhook(window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        self.discord_paste = Some(paste);
    }

    pub(super) fn discord_body(
        &self,
        view: &DiscordView,
        session_active: bool,
        smoke_connecting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        let column = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .id("discord-heading")
                    .role(gpui::Role::Heading)
                    .type_scale(text::LABEL)
                    .child(static_text_with_id(
                        "discord-heading-text",
                        page_copy::DISCORD,
                    )),
            )
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "discord-description",
                        view.description.clone(),
                    )),
            );

        if view.loading {
            return column
                .child(
                    div()
                        .id("discord-loading")
                        .role(gpui::Role::Status)
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            "discord-loading-text",
                            page_copy::LOADING_DISCORD,
                        )),
                )
                .into_any_element();
        }
        if !view.connected
            && let Some(error) = &view.error
        {
            return column
                .child(
                    Alert::new("discord-error")
                        .variant(AlertVariant::Destructive)
                        .title(error.clone()),
                )
                .into_any_element();
        }

        let mut section = PanelSection::new("discord-settings").last(true);
        let connecting = self.discord_memory.paste_pending || smoke_connecting;

        let build_paste = || -> Option<AnyElement> {
            if !view.paste_shown {
                return None;
            }
            let paste = self.discord_paste.as_ref()?;
            let paste_cancel = view.paste_cancel;
            let can_connect = !connecting
                && !self.discord_memory.paste.trim().is_empty()
                && view.paste_error.is_none();
            let mut controls = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new("discord-webhook-input", paste)
                            .accessibility_label(view.paste_label.clone())
                            .disabled(connecting)
                            .invalid(view.paste_error.is_some()),
                    ),
                )
                .child(
                    Button::new("discord-webhook-connect")
                        .label(if connecting {
                            page_copy::CONNECTING
                        } else {
                            page_copy::CONNECT
                        })
                        .variant(ButtonVariant::Secondary)
                        .disabled(!can_connect)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.connect_webhook(window, cx))
                            }
                        }),
                );
            if paste_cancel {
                controls = controls.child(
                    Button::new("discord-webhook-add-cancel")
                        .label(page_copy::CANCEL)
                        .variant(ButtonVariant::Ghost)
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.cancel_add_webhook(window, cx));
                            }
                        }),
                );
            }
            let mut field = KitField::new("discord-webhook")
                .label(view.paste_label.clone())
                .footer(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            "discord-webhook-howto",
                            page_copy::WEBHOOK_HOWTO,
                        )),
                )
                .child(controls);
            if let Some(error) = &view.paste_error {
                field = field.error(error.clone());
            }
            let mut wrap = div().flex().flex_col().gap(px(4.)).child(field);
            if paste_cancel {
                let entity = entity.clone();
                wrap = wrap.on_key_down(move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        entity.update(cx, |this, cx| this.cancel_add_webhook(window, cx));
                    }
                });
            }
            Some(wrap.into_any_element())
        };

        if view.webhooks.is_empty() {
            if let Some(paste_el) = build_paste() {
                section = section.child(paste_el);
            }
            return column.child(section).into_any_element();
        }

        let mut list = GroupedList::new();
        for webhook in &view.webhooks {
            let id = webhook.id.clone();
            let mut info = div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(19.25))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla(t.foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("discord-webhook-name-{id}")),
                            webhook.name.clone(),
                        )),
                )
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("discord-webhook-hint-{id}")),
                            webhook.line.clone(),
                        )),
                );
            if let Some(last) = &webhook.last_post {
                let mut last_row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("discord-last-post-{id}")),
                        last.clone(),
                    ));
                if let Some(url) = &webhook.view_url {
                    let url = url.clone();
                    last_row = last_row.child(
                        Button::new(format!("discord-view-{id}"))
                            .label(page_copy::VIEW_IN_DISCORD)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .child(div().pl(px(4.)).child(icon(
                                IconName::ArrowSquareOut,
                                12.,
                                hsla(t.muted_foreground),
                            )))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                info = info.child(last_row);
            } else if let Some(url) = &webhook.view_url
                && webhook.test_line.is_none()
            {
                let url = url.clone();
                info = info.child(
                    Button::new(format!("discord-view-{id}"))
                        .label(page_copy::VIEW_IN_DISCORD)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .child(div().pl(px(4.)).child(icon(
                            IconName::ArrowSquareOut,
                            12.,
                            hsla(t.muted_foreground),
                        )))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            if let Some(line) = &webhook.test_line {
                let mut test_row = div()
                    .id(SharedString::from(format!("discord-test-status-{id}")))
                    .role(gpui::Role::Status)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        SharedString::from(format!("discord-test-line-{id}")),
                        line.clone(),
                    ));
                if webhook.last_post.is_none()
                    && let Some(url) = &webhook.view_url
                {
                    let url = url.clone();
                    test_row = test_row.child(
                        Button::new(format!("discord-view-{id}"))
                            .label(page_copy::VIEW_IN_DISCORD)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .child(div().pl(px(4.)).child(icon(
                                IconName::ArrowSquareOut,
                                12.,
                                hsla(t.muted_foreground),
                            )))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                info = info.child(test_row);
            }
            if let Some(reason) = &webhook.test_reason {
                info = info.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            SharedString::from(format!("discord-test-reason-{id}")),
                            reason.clone(),
                        )),
                );
            }
            for error in &webhook.errors {
                info = info.child(FieldError::new(error.clone()));
            }

            let buttons = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(format!("discord-test-{id}"))
                        .label(webhook.test_label.clone())
                        .icon(IconName::PaperPlaneRight)
                        .variant(ButtonVariant::Outline)
                        .disabled(!webhook.test_enabled)
                        .on_click({
                            let entity = entity.clone();
                            let id = id.clone();
                            move |_, _, cx| {
                                entity.update(cx, |this, cx| this.test_webhook(id.clone(), cx))
                            }
                        }),
                )
                .child(
                    Button::new(format!("discord-remove-{id}"))
                        .label(page_copy::REMOVE)
                        .variant(ButtonVariant::Outline)
                        .on_click({
                            let entity = entity.clone();
                            let id = id.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.ask_remove_webhook(id.clone(), window, cx)
                                })
                            }
                        }),
                );

            let row = div()
                .id(SharedString::from(format!("discord-webhook-row-{id}")))
                .role(gpui::Role::Group)
                .aria_label(webhook.name.clone())
                .flex()
                .w_full()
                .items_center()
                .gap(px(12.))
                .px(px(12.))
                .py(px(10.))
                .child(info)
                .child(buttons);
            list = list.item(row);
        }
        section = section.child(list);

        if let Some(paste_el) = build_paste() {
            section = section.child(paste_el);
        } else {
            let mut add_row = div().flex().flex_wrap().items_center().gap(px(8.)).child(
                Button::new("discord-add-webhook")
                    .label(page_copy::ADD_WEBHOOK)
                    .variant(ButtonVariant::Outline)
                    .disabled(!view.add_enabled)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.start_add_webhook(window, cx));
                        }
                    }),
            );
            if let Some(reason) = &view.add_reason {
                add_row = add_row.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id("discord-add-reason", reason.clone())),
                );
            }
            section = section.child(add_row);
        }

        section = section.child(
            SettingsGroup::new()
                .row(
                    SettingsRow::new("discord-announce", page_copy::ANNOUNCE_WHEN_LIVE)
                        .description(page_copy::ANNOUNCE_DESCRIPTION)
                        .child(
                            Switch::new("discord-enabled")
                                .accessibility_label(page_copy::ANNOUNCE_WHEN_LIVE)
                                .checked(view.enabled)
                                .on_change({
                                    let entity = entity.clone();
                                    move |value, _, cx| {
                                        entity.update(cx, |this, _| {
                                            this.discord_patch(json!({ "enabled": value }))
                                        })
                                    }
                                }),
                        ),
                )
                .row(
                    SettingsRow::new("discord-post-as-row", page_copy::POST_AS)
                        .description(page_copy::POST_AS_DESCRIPTION)
                        .child({
                            let selected = view
                                .post_as
                                .get(view.post_as_selected.max(0) as usize)
                                .map(|(value, _)| value.clone());
                            let mut select = Select::new("discord-post-as-select")
                                .accessibility_label(page_copy::POST_AS)
                                .width(224.0)
                                .value(selected.map(SharedString::from))
                                .on_change({
                                    let entity = entity.clone();
                                    move |value: SharedString, _, cx| {
                                        entity.update(cx, |this, _| {
                                            this.discord_patch(json!({
                                                "postAs": discord::post_as_from_key(value.as_ref())
                                            }))
                                        })
                                    }
                                });
                            for (value, label) in &view.post_as {
                                select = select.option(value.clone(), label.clone());
                            }
                            select
                        }),
                )
                .row(
                    SettingsRow::new("discord-ping-row", page_copy::PING)
                        .description(page_copy::PING_DESCRIPTION)
                        .child({
                            let value = match view.ping {
                                1 => "here",
                                2 => "everyone",
                                _ => "none",
                            };
                            SegmentedControl::new("discord-ping-control")
                                .fit(true)
                                .accessibility_label(page_copy::PING)
                                .value(Some(SharedString::from(value)))
                                .option(Segment::new("none", page_copy::NO_PING))
                                .option(Segment::new("here", page_copy::PING_HERE))
                                .option(Segment::new("everyone", page_copy::PING_EVERYONE))
                                .on_change({
                                    let entity = entity.clone();
                                    move |value, _, cx| {
                                        let ping = match value.as_ref() {
                                            "here" => "here",
                                            "everyone" => "everyone",
                                            _ => "off",
                                        };
                                        entity.update(cx, |this, _| {
                                            this.discord_patch(json!({ "ping": ping }))
                                        })
                                    }
                                })
                        }),
                )
                .row(
                    SettingsRow::new("discord-footer", page_copy::VIDEORC_FOOTER)
                        .description(page_copy::FOOTER_DESCRIPTION)
                        .child(
                            Switch::new("discord-branding")
                                .accessibility_label(page_copy::VIDEORC_FOOTER)
                                .checked(view.branding)
                                .on_change({
                                    let entity = entity.clone();
                                    move |value, _, cx| {
                                        entity.update(cx, |this, _| {
                                            this.discord_patch(json!({ "branding": value }))
                                        })
                                    }
                                }),
                        ),
                ),
        );

        if !view.links.is_empty() {
            let capture = self.studio.snapshot().settings.capture_doc;
            let platform_by_id: HashMap<String, String> =
                videorc_app_core::livestream::targets::targets(&capture)
                    .into_iter()
                    .map(|target| (target.id, target.platform))
                    .collect();
            let mut links = GroupedList::new();
            for link in &view.links {
                let id = link.target_id.clone();
                let label = link.label.clone();
                let editing_this = self
                    .discord_link_edit
                    .as_ref()
                    .filter(|edit| edit.target_id == id);

                let mut row = ListRow::new(format!("discord-link-{id}"), label.clone());
                if let Some(platform) = platform_by_id.get(&id) {
                    row = row.icon(crate::screens::platform_glyph(platform));
                }
                if editing_this.is_none() && !link.context.is_empty() {
                    row = row.context(link.context.clone());
                }

                if let Some(edit) = editing_this {
                    let input = edit.input.clone();
                    let save_entity = entity.clone();
                    let save_id = id.clone();
                    let save_input = input.clone();
                    let cancel_entity = entity.clone();
                    let esc_entity = entity.clone();
                    row = row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    esc_entity.update(cx, |this, cx| {
                                        this.cancel_discord_link_edit(cx);
                                    });
                                }
                            })
                            .child(
                                div().w(px(240.)).child(
                                    Input::new(format!("discord-link-input-{id}"), &input)
                                        .accessibility_label(page_copy::link_of(&label)),
                                ),
                            )
                            .child(
                                Button::new(format!("discord-link-save-{id}"))
                                    .label(page_copy::SAVE)
                                    .variant(ButtonVariant::Secondary)
                                    .size(ButtonSize::Xs)
                                    .on_click(move |_, _, cx| {
                                        let draft = save_input.read(cx).value().to_string();
                                        save_entity.update(cx, |this, cx| {
                                            this.save_discord_link(
                                                save_id.clone(),
                                                Some(draft),
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .child(
                                Button::new(format!("discord-link-cancel-{id}"))
                                    .label(page_copy::CANCEL)
                                    .variant(ButtonVariant::Ghost)
                                    .size(ButtonSize::Xs)
                                    .on_click(move |_, _, cx| {
                                        cancel_entity.update(cx, |this, cx| {
                                            this.cancel_discord_link_edit(cx);
                                        });
                                    }),
                            ),
                    );
                } else if link.kind == "none" {
                    let entity = entity.clone();
                    let id = id.clone();
                    row = row.child(
                        Button::new(format!("discord-link-add-{id}"))
                            .label(page_copy::ADD_LINK)
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.start_discord_link_edit(
                                        id.clone(),
                                        String::new(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );
                } else {
                    let initial = if matches!(link.kind.as_str(), "typed" | "auto") {
                        link.link.clone().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let edit_entity = entity.clone();
                    let edit_id = id.clone();
                    let mut action_group = div().flex().items_center().gap(px(4.)).child(
                        Button::new(format!("discord-link-edit-{id}"))
                            .icon(IconName::PencilSimple)
                            .accessibility_label(page_copy::type_a_link(&label))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::IconXs)
                            .on_click(move |_, window, cx| {
                                edit_entity.update(cx, |this, cx| {
                                    this.start_discord_link_edit(
                                        edit_id.clone(),
                                        initial.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    );
                    if link.kind == "typed" {
                        let remove_entity = entity.clone();
                        let remove_id = id.clone();
                        action_group = action_group.child(
                            Button::new(format!("discord-link-remove-{id}"))
                                .icon(IconName::X)
                                .accessibility_label(page_copy::remove_typed_link(&label))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::IconXs)
                                .on_click(move |_, _, cx| {
                                    remove_entity.update(cx, |this, cx| {
                                        this.save_discord_link(remove_id.clone(), None, cx);
                                    });
                                }),
                        );
                    }
                    row = row.child(action_group);
                }

                row = row.child(
                    Switch::new(format!("discord-link-include-{id}"))
                        .accessibility_label(page_copy::link_in_post(&label))
                        .checked(link.included)
                        .disabled(!link.linkable)
                        .on_change({
                            let entity = entity.clone();
                            let id = id.clone();
                            move |value, _, cx| {
                                entity.update(cx, |this, _| {
                                    this.toggle_discord_link(id.clone(), value)
                                })
                            }
                        }),
                );

                links = links.item(row);
            }

            let mut links_section = PanelSection::new("discord-links")
                .title(page_copy::LINKS_IN_THE_POST)
                .child(links);
            if let Some((err_target, err_message)) = &self.discord_link_error {
                let prefix = view
                    .links
                    .iter()
                    .find(|l| &l.target_id == err_target)
                    .map(|l| format!("{}: ", l.label))
                    .unwrap_or_default();
                links_section =
                    links_section.child(FieldError::new(format!("{prefix}{err_message}")));
            }
            section = section.child(links_section);
        }

        if let Some(error) = &view.error {
            section = section.child(FieldError::new(error.clone()));
        }
        if session_active {
            section = section.child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "discord-live-notice",
                        page_copy::NEXT_STREAM,
                    )),
            );
        }

        column.child(section).into_any_element()
    }

    pub(super) fn discord_remove_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(webhook_id) = self.discord_memory.confirm_remove.clone() else {
            return div().into_any_element();
        };
        if !self.discord_remove_confirm.is_open() {
            return div().into_any_element();
        }
        let webhook_name = self.studio.details_now().discord.and_then(|snap| {
            snap.webhooks
                .into_iter()
                .find(|w| w.id == webhook_id)
                .and_then(|w| w.name)
        });
        let title = remove_webhook_title(webhook_name.as_deref());
        let entity = cx.entity();
        Dialog::new("discord-remove-dialog", &self.discord_remove_confirm, title)
            .description(page_copy::REMOVE_WEBHOOK_DESCRIPTION)
            .close_button(false)
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_remove_webhook(window, cx);
                        });
                    }
                }
            })
            .footer(
                Button::new("discord-remove-cancel")
                    .label(page_copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_remove_webhook(window, cx));
                        }
                    }),
            )
            .footer(
                Button::new("discord-remove-confirm")
                    .label(page_copy::REMOVE_WEBHOOK)
                    .variant(ButtonVariant::Destructive)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.confirm_remove_webhook(window, cx));
                    }),
            )
            .into_any_element()
    }

    fn start_add_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discord_memory.adding = true;
        self.discord_memory.refusal = None;
        if let Some(paste) = &self.discord_paste {
            paste.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn cancel_add_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discord_memory.adding = false;
        self.discord_memory.paste.clear();
        self.discord_memory.refusal = None;
        if let Some(paste) = &self.discord_paste {
            paste.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    fn ask_remove_webhook(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.discord_memory.confirm_remove = Some(id);
        self.discord_remove_confirm.open(window, cx);
        cx.notify();
    }

    fn close_remove_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discord_memory.confirm_remove = None;
        if self.discord_remove_confirm.is_open() {
            self.discord_remove_confirm.close(window, cx);
        }
        cx.notify();
    }

    fn confirm_remove_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.discord_memory.confirm_remove.take() {
            self.discord_memory.tests.remove(&id);
            self.remove_webhook(id);
        }
        if self.discord_remove_confirm.is_open() {
            self.discord_remove_confirm.close(window, cx);
        }
        cx.notify();
    }

    fn start_discord_link_edit(
        &mut self,
        target_id: String,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(page_copy::LINK_PLACEHOLDER);
            state.set_value(initial, window, cx);
            state
        });
        let submit_id = target_id.clone();
        cx.subscribe_in(
            &input,
            window,
            move |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let draft = state.read(cx).value().to_string();
                    this.save_discord_link(submit_id.clone(), Some(draft), cx);
                }
            },
        )
        .detach();
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.discord_link_error = None;
        self.discord_link_edit = Some(DiscordLinkEdit { target_id, input });
        cx.notify();
    }

    fn cancel_discord_link_edit(&mut self, cx: &mut Context<Self>) {
        self.discord_link_edit = None;
        self.discord_link_error = None;
        cx.notify();
    }

    fn save_discord_link(
        &mut self,
        target_id: String,
        link: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = link
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let patch = match trimmed {
            Some(url) => json!({ "linkOverride": { "targetId": target_id, "link": url } }),
            None => json!({ "linkOverride": { "targetId": target_id } }),
        };
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.discord_update(patch).await });
        cx.spawn(async move |this, cx| {
            let refused = job.await.unwrap_or(None);
            let _ = this.update(cx, |this, cx| {
                if let Some(message) = refused {
                    this.discord_link_error = Some((target_id, message));
                } else {
                    this.discord_link_error = None;
                    this.discord_link_edit = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn connect_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.discord_memory.paste_pending {
            return;
        }
        let url = self.discord_memory.paste.clone();
        self.discord_memory.paste_pending = true;
        self.discord_memory.refusal = None;
        cx.notify();
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.discord_save_webhook(&url).await });
        cx.spawn_in(window, async move |this, cx| {
            let refused = job.await.unwrap_or(None);
            let _ = this.update_in(cx, |this, window, cx| {
                this.discord_memory.paste_pending = false;
                if let Some(message) = refused {
                    this.discord_memory.refusal = Some(message);
                } else {
                    // The box empties with the memory: it kept the secret
                    // URL while Connect stayed off (bug hunt 12-19 #11).
                    this.discord_memory.paste.clear();
                    this.discord_memory.adding = false;
                    if let Some(paste) = &this.discord_paste {
                        paste.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_webhook(&self, id: String) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            studio.discord_remove_webhook(&id).await;
        });
    }

    fn test_webhook(&mut self, id: String, cx: &mut Context<Self>) {
        self.discord_memory.tests.insert(id.clone(), Test::Sending);
        cx.notify();
        let studio = self.studio.clone();
        let webhook_id = id.clone();
        let job = self
            .runtime
            .spawn(async move { studio.discord_send_test(&webhook_id).await });
        cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|_| Err("Test failed.".into()));
            let _ = this.update(cx, |this, cx| {
                this.discord_memory.tests.insert(
                    id,
                    match result {
                        Ok(url) => Test::Sent(url),
                        Err(error) => Test::Failed(error),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn discord_patch(&self, patch: serde_json::Value) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let _ = studio.discord_update(patch).await;
        });
    }

    fn toggle_discord_link(&self, target_id: String, included: bool) {
        let studio = self.studio.clone();
        let details = self.studio.details_now();
        let Some(snapshot) = details.discord else {
            return;
        };
        let excluded = discord::next_excluded(&snapshot.excluded_target_ids, &target_id, included);
        self.runtime.spawn(async move {
            let _ = studio
                .discord_update(json!({ "excludedTargetIds": excluded }))
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_webhook_title_names_the_webhook_or_falls_back() {
        assert_eq!(
            remove_webhook_title(Some("Stream Alerts")),
            "Remove the Stream Alerts webhook?"
        );
        assert_eq!(
            remove_webhook_title(Some("   ")),
            "Remove the Discord webhook?"
        );
        assert_eq!(remove_webhook_title(None), "Remove the Discord webhook?");
    }
}

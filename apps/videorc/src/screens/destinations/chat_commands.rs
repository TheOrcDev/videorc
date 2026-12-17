//! Chat commands on Destinations Setup (plan 226, P797-P813).

use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, HighlightStyle, SharedString, StyledText,
    Window, div, prelude::*, px,
};
use gpui_base::input::InputEvent;
use videorc_app_core::livestream::chat_commands::{
    self, ChatCommand, ChatCommandSaveParams, DESCRIPTION_HINT, DESCRIPTION_LABEL,
    DESCRIPTION_PLACEHOLDER, DraftErrors, Field as CommandField, NAME_LABEL, NAME_PLACEHOLDER,
    REPLY_LABEL, REPLY_PLACEHOLDER,
};
use videorc_app_core::studio::chat_commands_store::ChatCommandsStore;
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::button::{Button, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::empty::Empty;
use videorc_kit::field::{Field as KitField, FieldError};
use videorc_kit::icon::{IconName, icon};
use videorc_kit::input::{Input, InputState};
use videorc_kit::input_group::{InputGroup, InputGroupAddon};
use videorc_kit::kebab_menu::{KebabMenu, KebabMenuItem};
use videorc_kit::label::static_text_with_id;
use videorc_kit::list_row::{GroupedList, ListRow};
use videorc_kit::panel_section::PanelSection;
use videorc_kit::settings_row::{SettingsGroup, SettingsRow};
use videorc_kit::switch::Switch;
use videorc_kit::tabular_nums::TabularNums;
use videorc_kit::textarea::{Textarea, TextareaState};
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{radius, text};

use super::DestinationsPanel;
use crate::screens::dialogs::{after_open_change, submit_on_enter};

const SECTION_TITLE: &str = "Chat commands";
const HELP: &str = "Viewers type !name in chat. Videorc answers as you, starting with @their name, in the chat they asked in.";
const LIST_LABEL: &str = "Answer !commands";
const LIST_DESCRIPTION: &str = "Lists your commands in chat.";
const ADD_LABEL: &str = "Add command…";
const NO_COMMANDS: &str = "No commands yet.";
const EDIT: &str = "Edit…";
const DELETE: &str = "Delete";

pub(super) struct CommandEditor {
    pub dialog: DialogHandle,
    pub editing: Option<Option<ChatCommand>>,
    pub name: Entity<InputState>,
    pub description: Entity<InputState>,
    pub reply: Entity<TextareaState>,
    pub enabled: bool,
    pub errors: DraftErrors,
    pub error: Option<String>,
    pub pending: bool,
}

impl DestinationsPanel {
    pub(super) fn ensure_command_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_editor.is_some() {
            return;
        }
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(NAME_PLACEHOLDER));
        let description =
            cx.new(|cx| InputState::new(window, cx).placeholder(DESCRIPTION_PLACEHOLDER));
        let reply = cx.new(|cx| TextareaState::new(window, cx).placeholder(REPLY_PLACEHOLDER));

        cx.subscribe_in(
            &name,
            window,
            // Enter is the dialog's Confirm, answered around the field.
            |this, state, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    let raw = state.read(cx).value().to_string();
                    let stripped = chat_commands::name_input(&raw);
                    if stripped != raw {
                        state.update(cx, |input, cx| input.set_value(stripped, window, cx));
                    }
                    if let Some(editor) = this.command_editor.as_mut() {
                        editor.errors.name = None;
                        editor.error = None;
                    }
                    cx.notify();
                }
            },
        )
        .detach();

        cx.subscribe_in(
            &description,
            window,
            // Enter is the dialog's Confirm, answered around the field.
            |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    if let Some(editor) = this.command_editor.as_mut() {
                        editor.errors.description = None;
                        editor.error = None;
                    }
                    cx.notify();
                }
            },
        )
        .detach();

        cx.subscribe_in(
            &reply,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let raw = state.read(cx).value().to_string();
                    let next = chat_commands::one_line(&raw);
                    if next != raw {
                        state.update(cx, |input, cx| input.set_value(next, window, cx));
                    }
                    if let Some(editor) = this.command_editor.as_mut() {
                        editor.errors.reply = None;
                        editor.error = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter {
                    secondary: true, ..
                } => {
                    this.save_command(window, cx);
                }
                _ => {}
            },
        )
        .detach();

        self.command_editor = Some(CommandEditor {
            dialog: DialogHandle::new(false),
            editing: None,
            name,
            description,
            reply,
            enabled: true,
            errors: DraftErrors::default(),
            error: None,
            pending: false,
        });
    }

    pub(super) fn chat_commands_section(
        &self,
        store: &ChatCommandsStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme::current(window, cx).theme();
        let entity = cx.entity();
        // P797: while Videorc reconnects the section says so, and nothing in
        // it acts (`OfflineAlert`, every control `disabled={offline}`).
        let offline = !self.connected;
        #[cfg(debug_assertions)]
        let offline = offline || store.smoke_offline;
        // The lead column's last section: no hairline under it (`last:border-b-0`).
        let mut section = PanelSection::new("destinations-chat-commands")
            .title(SECTION_TITLE)
            .last(true);

        if offline {
            section = section.child(
                Alert::new("chat-commands-offline")
                    .variant(AlertVariant::Locked)
                    .title(chat_commands::OFFLINE_LOCK),
            );
        }

        if store.load_failed {
            let studio = self.studio.clone();
            let runtime = self.runtime.clone();
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .child(FieldError::new("Couldn't read your chat commands."))
                    .child(
                        Button::new("chat-commands-retry")
                            .label("Try again")
                            .variant(ButtonVariant::Outline)
                            .on_click(move |_, _, _| {
                                let studio = studio.clone();
                                runtime.spawn(async move { studio.reload_chat_commands().await });
                            }),
                    ),
            );
        }

        let Some(state) = store.state.as_ref() else {
            if !store.load_failed && !offline {
                section = section.child(
                    div()
                        .type_scale(text::META)
                        .text_color(hsla(t.muted_foreground))
                        .child(static_text_with_id(
                            "chat-commands-loading",
                            "Loading chat commands…",
                        )),
                );
            }
            return self
                .chat_commands_add(
                    section,
                    chat_commands::add_blocked_reason(offline, false, 0),
                    t,
                    cx,
                )
                .into_any_element();
        };

        section = section.child(
            SettingsGroup::new().row(
                SettingsRow::new("chat-commands-list", LIST_LABEL)
                    .description(LIST_DESCRIPTION)
                    .child(
                        Switch::new("chat-commands-list-enabled")
                            .accessibility_label(LIST_LABEL)
                            .checked(state.list_enabled)
                            .disabled(offline)
                            .on_change({
                                let entity = entity.clone();
                                move |value, _, cx| {
                                    entity.update(cx, |this, _| this.set_list_enabled(value));
                                }
                            }),
                    ),
            ),
        );

        if state.commands.is_empty() {
            section = section.child(Empty::new().description(NO_COMMANDS));
        } else {
            let mut list = GroupedList::new();
            for command in &state.commands {
                let id = command.id.clone();
                let name = command.name.clone();
                let enabled = command.enabled;
                let entity = entity.clone();
                let command_clone = command.clone();
                list = list.item(
                    div().child(
                        ListRow::new(
                            format!("chat-cmd-{}", command.id),
                            format!("!{}", command.name),
                        )
                        .context(command.description.clone())
                        .interactive(!offline)
                        .disabled(offline)
                        .on_click({
                            let entity = entity.clone();
                            let command = command_clone.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    this.open_command_editor(Some(command.clone()), window, cx)
                                })
                            }
                        })
                        .child(
                            Switch::new(format!("chat-cmd-enabled-{}", command.id))
                                .accessibility_label(format!("Answer !{}", command.name))
                                .checked(enabled)
                                .disabled(offline)
                                .on_change({
                                    let entity = entity.clone();
                                    let command = command_clone.clone();
                                    move |value, _, cx| {
                                        entity.update(cx, |this, _| {
                                            this.toggle_command_enabled(command.clone(), value)
                                        })
                                    }
                                }),
                        )
                        .child({
                            let edit_entity = entity.clone();
                            let edit_command = command_clone.clone();
                            let delete_entity = entity.clone();
                            let delete_id = id.clone();
                            let delete_name = name.clone();
                            KebabMenu::new(
                                SharedString::from(format!("chat-cmd-menu-{}", command.id)),
                                vec![
                                    KebabMenuItem::new("edit", EDIT, move |window, cx| {
                                        edit_entity.update(cx, |this, cx| {
                                            this.open_command_editor(
                                                Some(edit_command.clone()),
                                                window,
                                                cx,
                                            )
                                        })
                                    }),
                                    KebabMenuItem::new("delete", DELETE, move |window, cx| {
                                        delete_entity.update(cx, |this, cx| {
                                            this.ask_delete_command(
                                                delete_id.clone(),
                                                delete_name.clone(),
                                                window,
                                                cx,
                                            )
                                        })
                                    })
                                    .destructive(true),
                                ],
                            )
                            .label(format!("Actions for !{}", command.name))
                            .disabled(offline)
                        }),
                    ),
                );
            }
            section = section.child(list);
        }

        let add_blocked = chat_commands::add_blocked_reason(offline, true, state.commands.len());
        self.chat_commands_add(section, add_blocked, t, cx)
            .into_any_element()
    }

    /// Add command… and the line under it: the help, or why Add is off.
    fn chat_commands_add(
        &self,
        section: PanelSection,
        add_blocked: Option<String>,
        t: &videorc_kit::tokens::Theme,
        cx: &mut Context<Self>,
    ) -> PanelSection {
        let entity = cx.entity();
        section
            .child(
                Button::new("chat-commands-add")
                    .label(ADD_LABEL)
                    .variant(ButtonVariant::Outline)
                    .disabled(add_blocked.is_some())
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| this.open_command_editor(None, window, cx))
                    }),
            )
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(add_blocked.unwrap_or_else(|| HELP.to_string())),
            )
    }

    /// Kebab Delete asks first (P806, `ConfirmDialog` "Delete !go?").
    fn ask_delete_command(
        &mut self,
        id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command_delete = Some((id, name));
        self.command_delete_pending = false;
        self.command_delete_confirm.open(window, cx);
        cx.notify();
    }

    fn close_command_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // While Deleting… runs there is no way out (`cancelDisabled`): the
        // kit's Escape or backdrop close is answered by opening it again.
        if self.command_delete_pending {
            if !self.command_delete_confirm.is_open() {
                self.command_delete_confirm.open(window, cx);
            }
            return;
        }
        self.command_delete = None;
        if self.command_delete_confirm.is_open() {
            self.command_delete_confirm.close(window, cx);
        }
        cx.notify();
    }

    /// `deleteCommand`: Deleting… until the backend answers, then the
    /// dialog closes whatever the answer (a failure toasts from the store).
    fn confirm_command_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.command_delete.clone() else {
            return;
        };
        if self.command_delete_pending {
            return;
        }
        self.command_delete_pending = true;
        cx.notify();
        let studio = self.studio.clone();
        // A debug build's parity seed can hold the delete, so "Deleting…"
        // stays up long enough to be proven (never in a release build).
        #[cfg(debug_assertions)]
        let delay_ms = self.chat_commands.smoke_delete_delay_ms;
        #[cfg(not(debug_assertions))]
        let delay_ms = 0u64;
        let job = self.runtime.spawn(async move {
            if delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            studio.delete_chat_command(&id, &name).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let _ = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.command_delete_pending = false;
                this.close_command_delete(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn command_delete_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, name)) = &self.command_delete else {
            return div().into_any_element();
        };
        if !self.command_delete_confirm.is_open() {
            return div().into_any_element();
        }
        let pending = self.command_delete_pending;
        let entity = cx.entity();
        Dialog::new(
            "chat-command-delete",
            &self.command_delete_confirm,
            chat_commands::delete_title(name),
        )
        .description(chat_commands::delete_description(name))
        .close_button(false)
        .on_open_change({
            let entity = entity.clone();
            move |open, _, window, cx| {
                if !open {
                    after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                        this.close_command_delete(window, cx)
                    });
                }
            }
        })
        .footer(
            Button::new("chat-command-delete-cancel")
                .label("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(pending)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| this.close_command_delete(window, cx));
                    }
                }),
        )
        .footer(
            Button::new("chat-command-delete-confirm")
                .label(if pending {
                    chat_commands::DELETING
                } else {
                    chat_commands::DELETE_COMMAND
                })
                .variant(ButtonVariant::Destructive)
                .disabled(pending)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| this.confirm_command_delete(window, cx));
                }),
        )
        .into_any_element()
    }

    pub(super) fn command_dialog_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = self.command_editor.as_mut() else {
            return div().into_any_element();
        };
        if editor.editing.is_none() {
            if editor.dialog.is_open() {
                editor.dialog.close(window, cx);
            }
            return div().into_any_element();
        }
        if !editor.dialog.is_open() {
            // Escape / backdrop / X closed the kit sheet — same as Cancel.
            // Do not reopen: that left the dialog ignoring Escape.
            editor.editing = None;
            return div().into_any_element();
        }
        let title = chat_commands::dialog_title(editor.editing.as_ref().and_then(|c| c.as_ref()));
        let entity = cx.entity();
        let t = theme::current(window, cx).theme();
        let pending = editor.pending;
        let errors = editor.errors.clone();
        let error = editor.error.clone();

        // Electron's `ChatCommandDialog` is a FieldGroup of plain Fields
        // (`gap-4`): each label above its input, the hint under it.
        let reply_value = editor.reply.read(cx).value().to_string();
        let reply_room = chat_commands::room_label(&reply_value);
        let reply_over = chat_commands::reply_over(&reply_value);
        let two_x_posts = chat_commands::needs_two_x_posts(&reply_value);

        // Enter in the name or the description saves, as Save does, and the
        // dialog stays for the answer (Win11 VM grind B1: left to the Dialog,
        // Enter closed the editor and the save found no editor).
        let save_on_enter = |child| {
            let entity = entity.clone();
            submit_on_enter(
                move |_, window, cx| entity.update(cx, |this, cx| this.save_command(window, cx)),
                child,
            )
        };
        let mut name_field = KitField::new("cmd-name")
            .label(NAME_LABEL)
            .child(save_on_enter(
                InputGroup::new("cmd-name-group", &editor.name)
                    .accessibility_label(NAME_LABEL)
                    .disabled(pending)
                    .invalid(errors.name.is_some())
                    .start(
                        InputGroupAddon::start().child(static_text_with_id("cmd-name-prefix", "!")),
                    )
                    .into_any_element(),
            ));
        if let Some(err) = errors.name {
            name_field = name_field.error(err);
        }

        let mut description_field = KitField::new("cmd-description")
            .label(DESCRIPTION_LABEL)
            .footer(
                div()
                    .type_scale(text::META)
                    .text_color(hsla(t.muted_foreground))
                    .child(static_text_with_id(
                        "cmd-description-hint",
                        DESCRIPTION_HINT,
                    )),
            )
            .child(save_on_enter(
                Input::new("cmd-description-input", &editor.description)
                    .accessibility_label(DESCRIPTION_LABEL)
                    .disabled(pending)
                    .invalid(errors.description.is_some())
                    .into_any_element(),
            ));
        if let Some(err) = errors.description {
            description_field = description_field.error(err);
        }

        let mut reply_meta = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .type_scale(text::META)
            .text_color(hsla(t.muted_foreground))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .tabular_nums()
                    .when(reply_over, |row| {
                        row.child(icon(IconName::WarningCircle, 12., hsla(t.destructive)))
                    })
                    .child(static_text_with_id("cmd-reply-room", reply_room)),
            );
        if two_x_posts {
            reply_meta = reply_meta.child("·").child(static_text_with_id(
                "cmd-reply-x-note",
                chat_commands::X_TWO_POSTS_NOTE,
            ));
        }

        let mut reply_field = KitField::new("cmd-reply")
            .label(REPLY_LABEL)
            .footer(reply_meta)
            .child(
                Textarea::new("cmd-reply-input", &editor.reply)
                    .accessibility_label(REPLY_LABEL)
                    .min_height(64.)
                    .disabled(pending)
                    .invalid(reply_over || errors.reply.is_some()),
            );
        if let Some(err) = errors.reply {
            reply_field = reply_field.error(err);
        }

        let preview_text = chat_commands::preview(&reply_value);
        let preview_body = preview_text
            .clone()
            .unwrap_or_else(|| chat_commands::PREVIEW_EMPTY.to_string());
        let preview_a11y = format!("{} {}", chat_commands::PREVIEW_MENTION, preview_body);
        let muted = HighlightStyle {
            color: Some(hsla(t.muted_foreground)),
            ..Default::default()
        };
        let mention_len = chat_commands::PREVIEW_MENTION.len();
        let preview_highlights = if preview_text.is_some() {
            vec![(0..mention_len, muted)]
        } else {
            vec![(0..preview_a11y.len(), muted)]
        };
        let preview_section = div()
            .flex()
            .w_full()
            .min_w(px(0.))
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(19.25))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla(t.foreground))
                    .child(static_text_with_id(
                        "cmd-preview-label",
                        chat_commands::PREVIEW_LABEL,
                    )),
            )
            .child(
                div()
                    .id("cmd-preview")
                    .role(gpui::Role::Group)
                    .aria_label(preview_a11y.clone())
                    .w_full()
                    .min_w(px(0.))
                    .rounded(px(radius::ROW))
                    .bg(hsla(t.inset))
                    .px(px(10.))
                    .py(px(8.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(hsla(t.foreground))
                    .child(
                        StyledText::new(SharedString::from(preview_a11y))
                            .with_highlights(preview_highlights),
                    ),
            );

        let mut body = div().flex().flex_col().gap(px(12.)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(name_field)
                .child(description_field)
                .child(reply_field)
                .child(preview_section),
        );
        if let Some(error) = error {
            body = body.child(FieldError::new(error));
        }

        Dialog::new("chat-command-dialog", &editor.dialog, title)
            .size(DialogSize::Md)
            // The name field takes focus as it opens (Win11 VM grind B2).
            .initial_focus(editor.name.focus_handle(cx))
            .on_open_change({
                let entity = entity.clone();
                move |open, _, window, cx| {
                    if !open {
                        // Escape / backdrop / X — same as Cancel.
                        after_open_change(&entity.downgrade(), window, cx, |this, window, cx| {
                            this.close_command_editor(window, cx)
                        });
                    }
                }
            })
            .child(body)
            .footer(
                Button::new("cmd-cancel")
                    .label(chat_commands::CANCEL)
                    .variant(ButtonVariant::Ghost)
                    .disabled(pending)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.close_command_editor(window, cx))
                        }
                    }),
            )
            // Enter on the focused button saves too (never Cancel).
            .footer(save_on_enter(
                Button::new("cmd-save")
                    .label(if pending {
                        chat_commands::SAVING
                    } else {
                        chat_commands::SAVE
                    })
                    .variant(ButtonVariant::Default)
                    .disabled(pending)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |this, cx| this.save_command(window, cx))
                        }
                    })
                    .into_any_element(),
            ))
            .into_any_element()
    }

    fn open_command_editor(
        &mut self,
        command: Option<ChatCommand>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_command_editor(window, cx);
        let Some(editor) = self.command_editor.as_mut() else {
            return;
        };
        let enabled = command.as_ref().map(|c| c.enabled).unwrap_or(true);
        let name = command.as_ref().map(|c| c.name.clone()).unwrap_or_default();
        let description = command
            .as_ref()
            .map(|c| c.description.clone())
            .unwrap_or_default();
        let reply = command
            .as_ref()
            .map(|c| c.reply.clone())
            .unwrap_or_default();
        editor.name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        editor.description.update(cx, |input, cx| {
            input.set_value(description, window, cx);
        });
        editor.reply.update(cx, |input, cx| {
            input.set_value(reply, window, cx);
        });
        editor.enabled = enabled;
        editor.errors = DraftErrors::default();
        editor.error = None;
        editor.pending = false;
        editor.editing = Some(command);
        editor.dialog.open(window, cx);
        cx.notify();
    }

    fn close_command_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.command_editor.as_mut() else {
            return;
        };
        editor.editing = None;
        editor.errors = DraftErrors::default();
        editor.error = None;
        if editor.dialog.is_open() {
            editor.dialog.close(window, cx);
        }
        cx.notify();
    }

    fn save_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.command_editor.as_mut() else {
            return;
        };
        if editor.pending {
            return;
        }
        let existing = editor.editing.clone().flatten();
        let name = editor.name.read(cx).value().to_string();
        let description = editor.description.read(cx).value().to_string();
        let reply = editor.reply.read(cx).value().to_string();
        let enabled = editor.enabled;
        let mut params = chat_commands::save_params(existing.as_ref(), &name, &description, &reply);
        params.enabled = enabled;
        let store = self.studio.chat_commands_now();
        let existing_list = store
            .state
            .as_ref()
            .map(|s| s.commands.as_slice())
            .unwrap_or(&[]);
        let draft = chat_commands::Draft {
            id: params.id.clone(),
            name: params.name.clone(),
            description: params.description.clone(),
            reply: params.reply.clone(),
        };
        if let Some(errors) = chat_commands::validate_draft(&draft, existing_list) {
            editor.errors = errors;
            editor.error = None;
            cx.notify();
            return;
        }
        editor.errors = DraftErrors::default();
        editor.error = None;
        editor.pending = true;
        cx.notify();
        let studio = self.studio.clone();
        let job = self
            .runtime
            .spawn(async move { studio.save_chat_command(&params).await });
        cx.spawn(async move |this, cx| {
            let refused = job.await.unwrap_or(None);
            let _ = this.update(cx, |this, cx| {
                if let Some(editor) = this.command_editor.as_mut() {
                    editor.pending = false;
                    if let Some(refusal) = refused {
                        editor.errors = DraftErrors::default();
                        match refusal.field {
                            Some(CommandField::Name) => editor.errors.name = Some(refusal.message),
                            Some(CommandField::Description) => {
                                editor.errors.description = Some(refusal.message)
                            }
                            Some(CommandField::Reply) => {
                                editor.errors.reply = Some(refusal.message)
                            }
                            None => editor.error = Some(refusal.message),
                        }
                    } else {
                        editor.editing = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        let _ = window;
    }

    fn set_list_enabled(&self, enabled: bool) {
        let studio = self.studio.clone();
        self.runtime.spawn(async move {
            let _ = studio.set_chat_commands_list_enabled(enabled).await;
        });
    }

    fn toggle_command_enabled(&self, command: ChatCommand, enabled: bool) {
        let studio = self.studio.clone();
        let params = ChatCommandSaveParams {
            id: Some(command.id),
            name: command.name,
            description: command.description,
            reply: command.reply,
            enabled,
        };
        self.runtime.spawn(async move {
            let _ = studio.save_chat_command(&params).await;
        });
    }
}

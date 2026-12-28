//! Settings → AI (plan 285, S8), drawn as the owner approved it. The words
//! and the states are the core's (`settings_page::ai`); the keys' rules are
//! `videorc_app_core::ai_keys`.
//!
//! A typed key lives in one masked field, which never copies its text out
//! and is emptied when its window closes, however it closes.

use std::sync::Arc;

use gpui::{AnyElement, App, ClipboardItem, Context, Entity, Window, div, prelude::*, px};
use gpui_base::input::InputEvent;
use serde_json::{Value, json};
use videorc_app_core::ai_keys::{self as keys, Done, KeyEngine, KeyEntry};
use videorc_app_core::settings_page::ai::{self, KeyRow, Tone, copy};
use videorc_app_core::{BackendClient, Studio};
use videorc_kit::label::static_text;
use videorc_kit::theme::{self, TypeScale as _, hsla};
use videorc_kit::tokens::text;
use videorc_kit::{
    alert::{Alert, AlertVariant},
    badge::{Badge, BadgeVariant},
    button::{Button, ButtonVariant},
    dialog::{Dialog, DialogHandle},
    field::Field,
    input::{Input, InputState},
    list_row::GroupedList,
    page::ConfigGrid,
    panel_section::PanelSection,
    settings_row::SettingsRow,
    status_dot::{StatusDot, StatusTone},
};
use videorc_protocol::ai_keys::{AiKeyCheck, AiKeyProvider, AiKeysStatus};

use crate::app::ai_keys::{Engine, open_vault, store_was_shut};

/// The open window: whose key, and what was typed.
struct Form {
    provider: AiKeyProvider,
    replacing: bool,
    key: Entity<InputState>,
    address: Entity<InputState>,
}

pub struct AiKeysPage {
    studio: Arc<Studio<BackendClient>>,
    engine: Engine,
    runtime: tokio::runtime::Handle,
    status: Option<AiKeysStatus>,
    checks: Vec<AiKeyCheck>,
    checking: Option<AiKeyProvider>,
    form: Option<Form>,
    form_dialog: DialogHandle,
    removing: Option<AiKeyProvider>,
    remove_dialog: DialogHandle,
    /// A save or a removal is on its way.
    pending: bool,
    form_error: Option<String>,
    page_error: Option<String>,
    /// Bumped by every change: an older read never replaces a newer answer.
    revision: u64,
}

impl AiKeysPage {
    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        engine: Engine,
        runtime: tokio::runtime::Handle,
    ) -> Self {
        Self {
            studio,
            engine,
            runtime,
            status: None,
            checks: Vec::new(),
            checking: None,
            form: None,
            form_dialog: DialogHandle::new(false),
            removing: None,
            remove_dialog: DialogHandle::new(false),
            pending: false,
            form_error: None,
            page_error: None,
            revision: 0,
        }
    }

    pub fn shown(&self) -> bool {
        ai::tab_shown(self.status.as_ref())
    }

    /// Reads the status again. While own keys are off this is all that ever
    /// happens here.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let client = self.studio.backend().clone();
        let revision = self.revision;
        let job = self
            .runtime
            .spawn(async move { client.request(keys::STATUS, json!({})).await });
        cx.spawn(async move |this, cx| {
            let status = job
                .await
                .ok()
                .and_then(Result::ok)
                .and_then(|value| serde_json::from_value::<AiKeysStatus>(value).ok());
            let _ = this.update(cx, |this, cx| {
                if this.revision == revision && this.status != status {
                    this.status = status;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_air(&self) -> bool {
        videorc_app_core::studio::scenes_section::session_active(&self.studio.snapshot())
    }

    fn changed(&mut self, done: Done, provider: AiKeyProvider) {
        self.revision += 1;
        self.status = Some(done.status);
        self.page_error = done
            .older_copy_may_remain
            .then(|| copy::OLDER_COPY.to_string());
        self.checks.retain(|check| check.provider != provider);
    }

    fn open_form(
        &mut self,
        provider: AiKeyProvider,
        replacing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(copy::KEY_PLACEHOLDER);
            state.set_masked(true, window, cx);
            state
        });
        let address =
            cx.new(|cx| InputState::new(window, cx).placeholder(copy::ADDRESS_PLACEHOLDER));
        for field in [&key, &address] {
            cx.subscribe_in(
                field,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.form_error = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    _ => {}
                },
            )
            .detach();
        }
        self.form = Some(Form {
            provider,
            replacing,
            key,
            address,
        });
        self.form_error = None;
        self.form_dialog.open(window, cx);
        cx.notify();
    }

    /// Closing drops the fields, and the typed key with them.
    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form_dialog.close(window, cx);
        self.form = None;
        self.form_error = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let provider = form.provider;
        let key = form.key.read(cx).value().to_string();
        let address = form.address.read(cx).value().to_string();
        let dialog = ai::key_dialog(provider, form.replacing, false);
        if self.pending || !ai::can_save(&dialog, &key, &address) {
            return;
        }
        self.pending = true;
        self.form_error = None;
        let entry = KeyEntry::new(key.clone(), dialog.needs_address.then_some(address));
        let engine = self.engine.clone();
        let blocking = self.runtime.clone();
        // The key store may ask for the keyring's password.
        let job = self.runtime.spawn_blocking(move || {
            blocking.block_on(keys::save(&engine, open_vault, provider, entry))
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                match answer {
                    Ok(Ok(done)) => {
                        clear_copied_key(&key, cx);
                        this.changed(done, provider);
                        this.close_form(window, cx);
                        this.check(provider, cx);
                    }
                    Ok(Err(failure)) => {
                        this.form_error = Some(failure.to_string());
                        this.refresh(cx);
                    }
                    Err(_) => {
                        this.form_error = Some("Couldn't save the key. Try again.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn check(&mut self, provider: AiKeyProvider, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        self.checking = Some(provider);
        let engine = self.engine.clone();
        let revision = self.revision;
        let job = self.runtime.spawn(async move {
            engine
                .admin_request(keys::CHECK, json!({ "provider": provider }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let answer: Option<Value> = job.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                this.checking = None;
                let check = answer.and_then(|v| serde_json::from_value::<AiKeyCheck>(v).ok());
                // A key changed meanwhile: that answer is about the old one.
                if this.revision == revision {
                    this.checks.retain(|check| check.provider != provider);
                    this.checks.extend(check);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(provider) = self.removing.take() else {
            return;
        };
        self.remove_dialog.close(window, cx);
        if self.pending {
            return;
        }
        self.pending = true;
        self.page_error = None;
        let engine = self.engine.clone();
        let blocking = self.runtime.clone();
        let job = self
            .runtime
            .spawn_blocking(move || blocking.block_on(keys::remove(&engine, open_vault, provider)));
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match answer {
                    Ok(Ok(done)) => this.changed(done, provider),
                    Ok(Err(failure)) => {
                        this.page_error = Some(failure.to_string());
                        this.refresh(cx);
                    }
                    Err(_) => {
                        this.page_error = Some("Couldn't remove the key. Try again.".to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row(&self, index: usize, row: KeyRow, cx: &mut Context<Self>) -> AnyElement {
        let provider = row.provider;
        let mut line = SettingsRow::new(("ai-key", index), row.name);
        line = match row.tone {
            Tone::Problem => line.error(row.line),
            Tone::Good => line.description(
                StatusDot::new(("ai-key-state", index))
                    .tone(StatusTone::Good)
                    .label(row.line),
            ),
            Tone::Plain => line.description(static_text(row.line)),
        };
        let mut controls = div().flex().flex_wrap().items_center().gap(px(6.));
        if row.recommended {
            controls = controls.child(Badge::new(copy::RECOMMENDED).variant(BadgeVariant::Outline));
        }
        if !row.saved {
            return line
                .child(
                    controls.child(
                        Button::new(("ai-key-add", index))
                            .label(copy::ADD)
                            .accessibility_label(format!("{}: {}", copy::ADD, row.name))
                            .variant(ButtonVariant::Outline)
                            .disabled(self.pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_form(provider, false, window, cx)
                            })),
                    ),
                )
                .into_any_element();
        }
        if row.billing_link {
            controls = controls.child(
                Button::new(("ai-key-billing", index))
                    .label(ai::copy::OPEN_BILLING)
                    .variant(ButtonVariant::Outline)
                    .on_click(|_, _, cx| cx.open_url(ai::NEON_CONSOLE_URL)),
            );
        }
        let checking = self.checking == Some(provider);
        controls = controls
            .child(
                Button::new(("ai-key-check", index))
                    .label(if checking {
                        copy::CHECKING
                    } else {
                        copy::CHECK
                    })
                    .variant(ButtonVariant::Outline)
                    .disabled(self.pending || self.checking.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.check(provider, cx))),
            )
            .child(
                Button::new(("ai-key-replace", index))
                    .label(copy::REPLACE)
                    .variant(ButtonVariant::Outline)
                    .disabled(self.pending)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_form(provider, true, window, cx)
                    })),
            )
            .child(
                Button::new(("ai-key-remove", index))
                    .label(copy::REMOVE)
                    .variant(ButtonVariant::Outline)
                    .disabled(self.pending)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.removing = Some(provider);
                        this.remove_dialog.open(window, cx);
                        cx.notify();
                    })),
            );
        line.child(controls).into_any_element()
    }

    /// The tab's body.
    pub fn body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(status) = self.status.clone().filter(|status| status.enabled) else {
            return div().into_any_element();
        };
        let mut list = GroupedList::new().accessibility_label(copy::KEYS);
        for (index, row) in ai::key_rows(&status, &self.checks).into_iter().enumerate() {
            list = list.item(self.row(index, row, cx));
        }
        let mut saved = PanelSection::new("ai-keys")
            .title(copy::KEYS)
            .description_text(copy::KEYS_DESCRIPTION)
            .child(list);
        let shut = store_was_shut().then(|| copy::STORE_SHUT.to_string());
        if let Some(error) = self.page_error.clone().or(shut) {
            saved = saved.child(
                Alert::new("ai-keys-error")
                    .variant(AlertVariant::Warning)
                    .title(error),
            );
        }
        let mut uses = GroupedList::new().accessibility_label(copy::USES);
        for (index, (name, line)) in ai::uses().into_iter().enumerate() {
            uses = uses.item(
                SettingsRow::new(("ai-use", index), name)
                    .description(static_text(line))
                    .child(static_text(copy::VIDEORC_CLOUD)),
            );
        }
        ConfigGrid::new("settings-ai-grid")
            .pair(true)
            .child(div().child(saved))
            .child(
                div().child(
                    PanelSection::new("ai-uses")
                        .title(copy::USES)
                        .description_text(copy::USES_DESCRIPTION)
                        .child(uses),
                ),
            )
            .into_any_element()
    }

    /// The two windows, drawn over the whole page.
    pub fn dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        div()
            .child(self.form_window(window, cx))
            .child(self.remove_window(cx))
            .into_any_element()
    }

    fn form_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Escape and the backdrop close the window without `close_form`.
        if self.form.is_some() && !self.form_dialog.is_open() {
            self.form = None;
            self.form_error = None;
        }
        let on_air = self.on_air();
        let Some(form) = &self.form else {
            return div().into_any_element();
        };
        let t = theme::current(window, cx).theme();
        let view = ai::key_dialog(form.provider, form.replacing, on_air);
        let ready = ai::can_save(
            &view,
            &form.key.read(cx).value(),
            &form.address.read(cx).value(),
        );
        let note = |words: String| {
            div()
                .type_scale(text::META)
                .text_color(hsla(t.muted_foreground))
                .child(static_text(words))
        };
        let mut body = div().flex().flex_col().gap(px(12.));
        if view.needs_address {
            body = body.child(
                Field::new("ai-key-address").label(copy::ADDRESS).child(
                    Input::new("ai-key-address-input", &form.address)
                        .accessibility_label(copy::ADDRESS)
                        .disabled(self.pending),
                ),
            );
        }
        let mut field = Field::new("ai-key-field").label(copy::KEY).child(
            Input::new("ai-key-input", &form.key)
                .accessibility_label(copy::KEY)
                .disabled(self.pending)
                .invalid(self.form_error.is_some()),
        );
        if let Some(error) = &self.form_error {
            field = field.error(error.clone());
        }
        body = body.child(field).child(note(view.consent.to_string()));
        body = body.children(view.note.map(|words| note(words.to_string())));
        let blocked = view.get_key_blocked.is_some();
        body = body.children(view.get_key_blocked.map(note));
        let url = view.get_key_url;
        Dialog::new("ai-key-form", &self.form_dialog, view.title)
            .child(body)
            .footer(
                Button::new("ai-key-get")
                    .label(copy::GET_KEY)
                    .variant(ButtonVariant::Ghost)
                    .disabled(blocked)
                    .on_click(move |_, _, cx| cx.open_url(url)),
            )
            .footer(
                Button::new("ai-key-cancel")
                    .label(copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, window, cx| this.close_form(window, cx))),
            )
            .footer(
                Button::new("ai-key-save")
                    .label(copy::SAVE)
                    .disabled(self.pending || !ready)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .into_any_element()
    }

    fn remove_window(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(provider) = self.removing else {
            return div().into_any_element();
        };
        let (title, description) = ai::remove_question(provider);
        Dialog::new("ai-key-remove-question", &self.remove_dialog, title)
            .description(description)
            .footer(
                Button::new("ai-key-keep")
                    .label(copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.removing = None;
                        this.remove_dialog.close(window, cx);
                        cx.notify();
                    })),
            )
            .footer(
                Button::new("ai-key-remove-confirm")
                    .label(copy::REMOVE_CONFIRM)
                    .variant(ButtonVariant::Destructive)
                    .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
            )
            .into_any_element()
    }
}

/// A saved key doesn't stay on the clipboard. Anything else there stays.
fn clear_copied_key(key: &str, cx: &mut App) {
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    if copied.is_some_and(|text| text.trim() == key.trim()) {
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
    }
}

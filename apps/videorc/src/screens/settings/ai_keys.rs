//! Settings → AI (plan 285, S8), drawn as the owner approved it. The words
//! and the states are the core's (`settings_page::ai`); the keys' rules are
//! `videorc_app_core::ai_keys`.
//!
//! A typed key lives in one masked field, which never copies its text out
//! and is emptied when its window closes, however it closes.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, Window, div, prelude::*, px,
};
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
    segmented_control::{Segment, SegmentedControl},
    settings_row::SettingsRow,
    status_dot::{StatusDot, StatusTone},
};
use videorc_protocol::ai_keys::{AiKeyCheck, AiKeyCheckState, AiKeyProvider, AiKeysStatus};

use crate::app::ai_keys::{
    Engine, cant_tell, hand_overs, look_after_a_change, look_again, note_cant_tell, note_status,
    open_vault,
};
use crate::screens::dialogs::submit_on_enter;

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
    /// Checks on their way. Only the newest of a company counts, and none
    /// about a key that was replaced meanwhile.
    checking: BTreeMap<AiKeyProvider, u64>,
    check_count: u64,
    form: Option<Form>,
    form_dialog: DialogHandle,
    removing: Option<AiKeyProvider>,
    remove_dialog: DialogHandle,
    /// A save, a removal or another look is on its way.
    pending: bool,
    looking: bool,
    form_error: Option<String>,
    page_error: Option<String>,
    /// The last change couldn't clean up the key store.
    older_copy: bool,
    /// The company asked about in the open question.
    choosing: Option<AiKeyProvider>,
    choose_dialog: DialogHandle,
    /// Bumped by every change: an older read never replaces a newer answer.
    revision: u64,
}

impl AiKeysPage {
    pub fn new(
        studio: Arc<Studio<BackendClient>>,
        engine: Engine,
        runtime: tokio::runtime::Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        // A keyring's password prompt can hold the hand-over back for a while:
        // the page reads again when it is through.
        let mut ended = hand_overs();
        cx.spawn(async move |this, cx| {
            while ended.changed().await.is_ok() {
                let read = |this: &mut Self, cx: &mut Context<Self>| {
                    this.refresh(cx);
                    // What the look found is news even when the keys are the same.
                    cx.notify();
                };
                if this.update(cx, read).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            studio,
            engine,
            runtime,
            status: None,
            checks: Vec::new(),
            checking: BTreeMap::new(),
            check_count: 0,
            form: None,
            form_dialog: DialogHandle::new(false),
            removing: None,
            remove_dialog: DialogHandle::new(false),
            pending: false,
            looking: false,
            form_error: None,
            page_error: None,
            older_copy: false,
            choosing: None,
            choose_dialog: DialogHandle::new(false),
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
                if let Some(status) = status.as_ref().filter(|_| this.revision == revision) {
                    note_status(status);
                }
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
        note_status(&done.status);
        self.status = Some(done.status);
        self.page_error = None;
        self.older_copy = done.older_copy_may_remain;
        if self.older_copy {
            // Every later save has to say so too, until a look settles it.
            note_cant_tell();
        } else if cant_tell() {
            let engine = self.engine.clone();
            let blocking = self.runtime.clone();
            self.runtime
                .spawn_blocking(move || look_after_a_change(&blocking, &engine));
        }
        self.checks.retain(|check| check.provider != provider);
        self.checking.remove(&provider);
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
            cx.subscribe_in(field, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.form_error = None;
                    cx.notify();
                }
            })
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

    /// Save and check, from the button or Enter: only what the button would
    /// take.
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
        let could_look = !cant_tell();
        // The key store may ask for the keyring's password.
        let job = self.runtime.spawn_blocking(move || {
            blocking.block_on(keys::save(&engine, open_vault, provider, entry, could_look))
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
                        this.save_failed(failure.to_string());
                        this.refresh(cx);
                    }
                    Err(_) => this.save_failed("Couldn't save the key. Try again.".to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// In the window while it is open, else on the page: Escape works during
    /// a save, and what went wrong must still be read.
    fn save_failed(&mut self, message: String) {
        if self.form_dialog.is_open() {
            self.form_error = Some(message);
        } else {
            self.page_error = Some(message);
        }
    }

    fn check(&mut self, provider: AiKeyProvider, cx: &mut Context<Self>) {
        self.check_count += 1;
        let count = self.check_count;
        self.checking.insert(provider, count);
        let engine = self.engine.clone();
        let job = self.runtime.spawn(async move {
            engine
                .admin_request(keys::CHECK, json!({ "provider": provider }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let answer: Option<Value> = job.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                if this.checking.get(&provider) != Some(&count) {
                    return;
                }
                this.checking.remove(&provider);
                let check = answer
                    .and_then(|value| serde_json::from_value::<AiKeyCheck>(value).ok())
                    .unwrap_or_else(|| AiKeyCheck {
                        provider,
                        state: AiKeyCheckState::Unknown,
                        problem: None,
                        message: copy::CHECK_FAILED.to_string(),
                    });
                this.checks.retain(|check| check.provider != provider);
                this.checks.push(check);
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

    /// Who answers for Sidekick. A company needs the person's OK first; back
    /// to the cloud needs none.
    fn choose(
        &mut self,
        provider: Option<AiKeyProvider>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        match provider {
            Some(provider) => {
                self.choosing = Some(provider);
                self.choose_dialog.open(window, cx);
                cx.notify();
            }
            None => self.apply_choice(None, cx),
        }
    }

    fn apply_choice(&mut self, provider: Option<AiKeyProvider>, cx: &mut Context<Self>) {
        self.pending = true;
        self.page_error = None;
        let engine = self.engine.clone();
        let job = self
            .runtime
            .spawn(async move { keys::choose_sidekick(&engine, provider).await });
        cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                match answer {
                    Ok(Ok(status)) => {
                        this.revision += 1;
                        note_status(&status);
                        this.status = Some(status);
                    }
                    Ok(Err(failure)) => this.page_error = Some(failure.to_string()),
                    Err(_) => this.page_error = Some(copy::CHOICE_FAILED.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_window(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if !self.choose_dialog.is_open() {
            self.choosing = None;
        }
        let Some(provider) = self.choosing else {
            return div().into_any_element();
        };
        let (title, description) = ai::sidekick_question(provider);
        Dialog::new("ai-choice-question", &self.choose_dialog, title)
            .description(description)
            .footer(
                Button::new("ai-choice-cancel")
                    .label(copy::CANCEL)
                    .variant(ButtonVariant::Outline)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choosing = None;
                        this.choose_dialog.close(window, cx);
                        cx.notify();
                    })),
            )
            .footer(
                Button::new("ai-choice-confirm")
                    .label(ai::your_key(provider).replacen("Your", "Use your", 1))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choosing = None;
                        this.choose_dialog.close(window, cx);
                        this.apply_choice(Some(provider), cx);
                    })),
            )
            .into_any_element()
    }

    /// Looks into the key store again; its own unlock prompt may come up.
    fn try_again(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.looking = true;
        let engine = self.engine.clone();
        let blocking = self.runtime.clone();
        let job = self
            .runtime
            .spawn_blocking(move || look_again(&blocking, &engine));
        cx.spawn(async move |this, cx| {
            let _ = job.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                this.looking = false;
                if !cant_tell() {
                    this.older_copy = false;
                    this.page_error = None;
                }
                this.refresh(cx);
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
        let session_only = row.session_only.then(|| {
            div()
                .px(px(12.))
                .pb(px(8.))
                .type_scale(text::META)
                .child(static_text(copy::SESSION_ONLY))
        });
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
                    // Like "Get a key": Neon's site can show keys and bills.
                    .disabled(self.on_air())
                    .on_click(|_, _, cx| cx.open_url(ai::NEON_CONSOLE_URL)),
            );
        }
        let checking = self.checking.contains_key(&provider);
        controls = controls
            .child(
                Button::new(("ai-key-check", index))
                    .label(if checking {
                        copy::CHECKING
                    } else {
                        copy::CHECK
                    })
                    .variant(ButtonVariant::Outline)
                    .disabled(self.pending || checking)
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
        div()
            .child(line.child(controls))
            .children(session_only)
            .into_any_element()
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
        if self.pending && cfg!(target_os = "linux") {
            saved = saved.child(
                div()
                    .id("ai-keys-waiting")
                    .role(gpui::Role::Status)
                    .type_scale(text::META)
                    .child(static_text(copy::WAITING)),
            );
        }
        if cant_tell() {
            saved = saved.child(
                Alert::new("ai-keys-cant-tell")
                    .variant(AlertVariant::Warning)
                    .title(if self.older_copy {
                        copy::older_copy()
                    } else {
                        copy::cant_tell()
                    })
                    .action(
                        Button::new("ai-keys-try-again")
                            .label(if self.looking {
                                copy::TRYING
                            } else {
                                copy::TRY_AGAIN
                            })
                            .variant(ButtonVariant::Outline)
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, _, cx| this.try_again(cx))),
                    ),
            );
        }
        if let Some(error) = self.page_error.clone() {
            saved = saved.child(
                Alert::new("ai-keys-error")
                    .variant(AlertVariant::Warning)
                    .title(error),
            );
        }
        let mut uses = GroupedList::new().accessibility_label(copy::USES);
        for (index, row) in ai::uses(&status).into_iter().enumerate() {
            let item = SettingsRow::new(("ai-use", index), row.name)
                .description(static_text(row.line.clone()));
            let Some(offered) = row.offered else {
                uses = uses.item(item.child(static_text(copy::VIDEORC_CLOUD)));
                continue;
            };
            const CLOUD: &str = "cloud";
            let entity = cx.entity();
            uses = uses.item(
                item.child(
                    SegmentedControl::new("ai-use-sidekick")
                        .small(true)
                        .accessibility_label("Who answers for Sidekick")
                        // Without its OK nothing is chosen, so the key can be pressed.
                        .value(match row.company {
                            _ if row.needs_ok => None,
                            Some(_) => Some(offered.id()),
                            None => Some(CLOUD),
                        })
                        .disabled(self.pending)
                        .option(Segment::new(CLOUD, copy::VIDEORC_CLOUD))
                        .option(Segment::new(offered.id(), ai::your_key(offered)))
                        .on_change(move |value, window, cx| {
                            let provider = (value.as_ref() != CLOUD).then_some(offered);
                            entity.update(cx, |this, cx| this.choose(provider, window, cx));
                        }),
                ),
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
            .child(self.choose_window(cx))
            .into_any_element()
    }

    fn form_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Escape and the backdrop close the window without `close_form`. A
        // save on its way has its own copy of what was typed.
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
                Field::new("ai-key-address")
                    .label(copy::ADDRESS)
                    .child(submit_on_enter(
                        cx.listener(|this, _, window, cx| this.save(window, cx)),
                        Input::new("ai-key-address-input", &form.address)
                            .accessibility_label(copy::ADDRESS)
                            .disabled(self.pending),
                    )),
            );
        }
        let mut field = Field::new("ai-key-field")
            .label(copy::KEY)
            .child(submit_on_enter(
                cx.listener(|this, _, window, cx| this.save(window, cx)),
                Input::new("ai-key-input", &form.key)
                    .accessibility_label(copy::KEY)
                    .disabled(self.pending)
                    .invalid(self.form_error.is_some()),
            ));
        let first = if view.needs_address {
            &form.address
        } else {
            &form.key
        }
        .focus_handle(cx);
        if let Some(error) = &self.form_error {
            field = field.error(error.clone());
        }
        body = body.child(field).child(note(view.consent.to_string()));
        body = body.children(view.note.map(|words| note(words.to_string())));
        if self.pending && cfg!(target_os = "linux") {
            body = body.child(note(copy::WAITING.to_string()));
        }
        let blocked = view.get_key_blocked.is_some();
        body = body.children(view.get_key_blocked.map(note));
        let url = view.get_key_url;
        Dialog::new("ai-key-form", &self.form_dialog, view.title)
            .initial_focus(first)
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
            .footer(submit_on_enter(
                cx.listener(|this, _, window, cx| this.save(window, cx)),
                Button::new("ai-key-save")
                    .label(copy::SAVE)
                    .disabled(self.pending || !ready)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            ))
            .into_any_element()
    }

    fn remove_window(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if !self.remove_dialog.is_open() {
            self.removing = None;
        }
        let Some(provider) = self.removing else {
            return div().into_any_element();
        };
        let (title, description) = ai::remove_question(provider, cfg!(target_os = "linux"));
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

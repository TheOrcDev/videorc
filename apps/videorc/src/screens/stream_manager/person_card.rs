//! Stream Manager person card host (P1006, Electron's `PersonCardHost` and
//! `PersonCardBody`):
//! - Popover card on the float glass at Wide and Medium (`>= 640 px`).
//! - `"About {name}"` dialog at Narrow (`< 640 px`).
//! - Locked `"Sidekick remembers"` notice with `"View Premium"` when unentitled.
//! - Forget person and Forget memory confirmation dialogs mounted outside the
//!   popover so they outlive its dismissal.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, IntoElement, Pixels, SharedString,
    Window, div, prelude::*, px,
};
use gpui_base::input::InputEvent;
use serde::Deserialize;
use serde_json::json;
use videorc_app_core::buddy::community::{
    self, BUDDY_REMEMBERS_LOCK_REASON, COMMUNITY_UPDATE, RowPerson, X_SELF_LINK_REASON,
    account_label, bot_update_params, forget_copy, forget_memory_label, has_x, link_search_params,
    memory_forget_copy, note_to_save, note_update_params, nothing_remembered_line,
    person_load_failed_line, person_stats_line, support_line,
};
use videorc_app_core::buddy::copy as words;
use videorc_app_core::chat::overlay::monogram_initials;
use videorc_app_core::user_error::{Failure, UserErrorContext, toast_user_error};
use videorc_kit::alert::{Alert, AlertVariant};
use videorc_kit::avatar::Avatar;
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle, DialogSize};
use videorc_kit::icon::IconName;
use videorc_kit::input::{Input, InputState};
use videorc_kit::platform_glyph::PlatformMark;
use videorc_kit::spinner::Spinner;
use videorc_kit::textarea::{Textarea, TextareaState};
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::{radius, text};

use super::SharedStudio;
use super::layout::MEDIUM_MIN;
use super::rows::chat_platform;

const SIDEKICK_REMEMBERS: &str = "Sidekick remembers";
const YOUR_NOTE: &str = "Your note";
const NOTE_PLACEHOLDER: &str = "Only you see this. Sidekick never changes it.";
const SEARCH_PEOPLE: &str = "Search people";
const SAME_PERSON_AS: &str = "Same person as…";
const MARK_AS_BOT: &str = "Mark as bot";
const NOT_A_BOT: &str = "Not a bot";
const WAVE: &str = "Wave";
const WAVED: &str = "Waved";
const REGULAR: &str = "Regular";
const BOT: &str = "Bot";
const TRY_AGAIN: &str = "Try again";
const CANCEL: &str = "Cancel";
const FORGETTING: &str = "Forgetting…";
const PREMIUM_URL: &str = "https://videorc.com/premium";
const WAVED_FOR: Duration = Duration::from_millis(3_000);
/// The popover's gap under the window top (`pt`).
const POPOVER_TOP: f32 = 56.;
/// The popover's tallest, on a window with room for it.
const POPOVER_MAX_H: f32 = 480.;
/// The popover's shortest: below this it scrolls rather than shrink further.
const POPOVER_MIN_H: f32 = 160.;

/// The Wide/Medium popover's height cap: what fits between its top gap and
/// a 16 px bottom margin, so the action row (Wave, Same person as…, Mark as
/// bot, Forget) stays inside a short window and the card scrolls instead.
fn popover_max_height(viewport_height: Pixels) -> f32 {
    (f32::from(viewport_height) - POPOVER_TOP - 16.).clamp(POPOVER_MIN_H, POPOVER_MAX_H)
}

/// Which person the card was opened for (from a chat row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonCardTarget {
    pub platform: String,
    pub author_id: String,
    pub name: String,
}

impl PersonCardTarget {
    pub fn of(person: &RowPerson) -> Self {
        Self {
            platform: person.platform.clone(),
            author_id: person.author_id.clone(),
            name: person.name.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct PersonAccount {
    account_key: String,
    platform: String,
    name: String,
    handle: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonMemory {
    id: String,
    text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonDetail {
    id: String,
    name: String,
    #[serde(default)]
    streams: u64,
    #[serde(default)]
    messages: u64,
    #[serde(default)]
    in_a_row: u64,
    #[serde(default)]
    regular: bool,
    #[serde(default)]
    first_seen_at: Option<String>,
    #[serde(default)]
    support: Option<community::CommunitySupport>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default)]
    accounts: Vec<PersonAccount>,
    #[serde(default)]
    memories: Vec<PersonMemory>,
    #[serde(default)]
    youtube: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonSearchRow {
    id: String,
    name: String,
    #[serde(default)]
    platforms: Vec<String>,
    #[serde(default)]
    streams: u64,
}

/// Hosts the Stream Manager's person card (popover at Wide/Medium, dialog at
/// Narrow `<640 px`) and its Forget confirmation dialogs.
pub struct PersonCardHost {
    studio: SharedStudio,
    runtime: tokio::runtime::Handle,
    target: Option<PersonCardTarget>,
    person: Option<PersonDetail>,
    loading: bool,
    load_failed: bool,
    busy: bool,
    /// Open state for Wide/Medium popover mode (`width >= 640`).
    popover_open: bool,
    /// Open state for Narrow dialog mode (`width < 640`).
    narrow_dialog: DialogHandle,
    /// The Wide/Medium popover's focus, so Escape reaches it.
    popover_focus: FocusHandle,
    /// Where the focus was when the popover opened; it goes back on close.
    focus_before: Option<FocusHandle>,
    /// Inline "Same person as…" search mode inside the card.
    linking: bool,
    link_search: Entity<InputState>,
    link_hits: Vec<PersonSearchRow>,
    note: Entity<TextareaState>,
    note_saved: String,
    pending_note: Option<String>,
    waved: bool,
    wave_epoch: u64,
    /// Forget person confirmation dialog (mounted outside the popover).
    forget_dialog: DialogHandle,
    forgetting: Option<(String, String)>,
    /// Forget memory confirmation dialog (mounted outside the popover).
    memory_forget_dialog: DialogHandle,
    memory_forgetting: Option<(String, PersonMemory)>,
    /// Sequence counter to drop stale responses.
    seq: u64,
}

impl PersonCardHost {
    pub fn new(
        studio: SharedStudio,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let link_search = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PEOPLE));
        let note = cx.new(|cx| TextareaState::new(window, cx).placeholder(NOTE_PLACEHOLDER));
        cx.observe(&link_search, |this, _, cx| {
            this.refresh_link_hits(cx);
        })
        .detach();
        cx.subscribe_in(&note, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                } | InputEvent::Blur
            ) {
                this.save_note(window, cx);
            }
        })
        .detach();
        Self {
            studio,
            runtime,
            target: None,
            person: None,
            loading: false,
            load_failed: false,
            busy: false,
            popover_open: false,
            narrow_dialog: DialogHandle::new(false),
            popover_focus: cx.focus_handle(),
            focus_before: None,
            linking: false,
            link_search,
            link_hits: Vec::new(),
            note,
            note_saved: String::new(),
            pending_note: None,
            waved: false,
            wave_epoch: 0,
            forget_dialog: DialogHandle::new(false),
            forgetting: None,
            memory_forget_dialog: DialogHandle::new(false),
            memory_forgetting: None,
            seq: 0,
        }
    }

    /// Opens the person card for `target` (as a dialog below 640 px, or a
    /// popover card at 640 px and up).
    pub fn open(
        &mut self,
        target: PersonCardTarget,
        start_in_link: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.seq = self.seq.wrapping_add(1);
        self.target = Some(target);
        self.person = None;
        self.loading = true;
        self.load_failed = false;
        self.busy = false;
        self.waved = false;
        self.linking = start_in_link;
        self.link_hits.clear();
        self.note_saved.clear();
        self.pending_note = Some(String::new());
        let narrow = f32::from(window.viewport_size().width) < MEDIUM_MIN;
        if narrow {
            self.popover_open = false;
            self.narrow_dialog.open(window, cx);
        } else {
            self.narrow_dialog.close(window, cx);
            self.open_popover(window, cx);
        }
        self.fetch_person(cx);
        if start_in_link {
            self.refresh_link_hits(cx);
        }
        cx.notify();
    }

    /// Shows the Wide/Medium popover and moves the focus into it (Escape
    /// closes it), keeping where the focus was for [`Self::close`].
    fn open_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.popover_open {
            self.focus_before = window
                .focused(cx)
                .filter(|focused| *focused != self.popover_focus);
        }
        self.popover_open = true;
        self.popover_focus.focus(window, cx);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popover_open {
            let had_focus = self.popover_focus.contains_focused(window, cx);
            if let Some(before) = self.focus_before.take()
                && had_focus
            {
                before.focus(window, cx);
            }
        }
        self.popover_open = false;
        self.narrow_dialog.close(window, cx);
        self.linking = false;
        cx.notify();
    }

    #[cfg(debug_assertions)]
    pub(super) fn parity_seed(
        &mut self,
        params: &serde_json::Map<String, serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(window, cx);
        self.forget_dialog.close(window, cx);
        self.memory_forget_dialog.close(window, cx);
        self.forgetting = None;
        self.memory_forgetting = None;
        let name = params
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Casey")
            .to_string();
        let detail = PersonDetail {
            id: "person-seed-1".to_string(),
            name: name.clone(),
            streams: 12,
            messages: 84,
            in_a_row: 4,
            regular: true,
            first_seen_at: Some("2026-09-01T18:00:00Z".to_string()),
            support: None,
            note: "Always asks great Rust questions.".to_string(),
            status: "active".to_string(),
            platforms: vec!["twitch".to_string()],
            accounts: vec![PersonAccount {
                account_key: "twitch:casey".to_string(),
                platform: "twitch".to_string(),
                name: name.clone(),
                handle: Some("casey_dev".to_string()),
            }],
            memories: vec![PersonMemory {
                id: "mem-seed-1".to_string(),
                text: "Building a GPUI desktop app.".to_string(),
            }],
            youtube: false,
        };
        self.target = Some(PersonCardTarget {
            platform: "twitch".to_string(),
            author_id: "casey".to_string(),
            name: name.clone(),
        });
        self.note_saved = detail.note.clone();
        self.pending_note = Some(detail.note.clone());
        self.person = Some(detail);
        self.loading = false;
        self.load_failed = false;
        if params.get("open").and_then(serde_json::Value::as_bool) == Some(true) {
            let narrow = f32::from(window.viewport_size().width) < MEDIUM_MIN;
            if narrow {
                self.narrow_dialog.open(window, cx);
            } else {
                self.open_popover(window, cx);
            }
        }
        match params.get("forget").and_then(serde_json::Value::as_str) {
            Some("person") => {
                self.forgetting = Some(("person-seed-1".to_string(), name));
                self.forget_dialog.open(window, cx);
            }
            Some("memory") => {
                self.memory_forgetting = Some((
                    name,
                    PersonMemory {
                        id: "mem-seed-1".to_string(),
                        text: "Building a GPUI desktop app.".to_string(),
                    },
                ));
                self.memory_forget_dialog.open(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn fetch_person(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let seq = self.seq;
        self.loading = true;
        self.load_failed = false;
        let backend = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            backend
                .request(
                    "cohost.community.person",
                    json!({
                        "platform": target.platform,
                        "authorId": target.author_id,
                        "name": target.name,
                    }),
                )
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |host, cx| {
                if host.seq != seq {
                    return;
                }
                host.loading = false;
                match result {
                    Ok(Ok(value)) => match serde_json::from_value::<PersonDetail>(value) {
                        Ok(detail) => {
                            host.note_saved = detail.note.clone();
                            host.pending_note = Some(detail.note.clone());
                            host.person = Some(detail);
                            host.load_failed = false;
                        }
                        Err(_) => {
                            host.load_failed = true;
                        }
                    },
                    _ => {
                        host.load_failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_note(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(person_id) = self.person.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let draft = self.note.read(cx).value().to_string();
        let Some(trimmed) = note_to_save(&draft, &self.note_saved) else {
            return;
        };
        let backend = self.studio.backend().clone();
        let studio = self.studio.clone();
        let params = note_update_params(&person_id, &trimmed);
        let job = self
            .runtime
            .spawn(async move { backend.request(COMMUNITY_UPDATE, params).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            // Saved only once the backend took it: a failed save leaves the
            // draft different from `note_saved`, so the next blur tries again.
            if let Ok(Ok(_)) = result {
                let _ = this.update(cx, |host, _| {
                    if host.person.as_ref().is_some_and(|p| p.id == person_id) {
                        host.note_saved = trimmed;
                    }
                });
            } else if let Ok(Err(error)) = result {
                if let Some(cmd) = toast_user_error(
                    Failure::Rpc(&error),
                    UserErrorContext {
                        action: "save the note for",
                        object: "this person",
                    },
                    "community-card",
                ) {
                    studio.post_press_answers(vec![cmd]);
                }
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn wave(&mut self, cx: &mut Context<Self>) {
        let Some(person) = self.person.as_ref() else {
            return;
        };
        let person_id = person.id.clone();
        let backend = self.studio.backend().clone();
        let studio = self.studio.clone();
        let epoch = self.wave_epoch.wrapping_add(1);
        self.wave_epoch = epoch;
        self.waved = true;
        cx.notify();
        let job = self.runtime.spawn(async move {
            backend
                .request("cohost.community.wave", json!({ "personId": person_id }))
                .await
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = job.await
                && let Some(cmd) = toast_user_error(
                    Failure::Rpc(&error),
                    UserErrorContext {
                        action: "wave at",
                        object: "this person",
                    },
                    "community-card",
                )
            {
                studio.post_press_answers(vec![cmd]);
            }
            cx.background_executor().timer(WAVED_FOR).await;
            let _ = this.update(cx, |host, cx| {
                if host.wave_epoch == epoch {
                    host.waved = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_bot(&mut self, cx: &mut Context<Self>) {
        let Some(person) = self.person.as_ref() else {
            return;
        };
        let person_id = person.id.clone();
        let next_bot = person.status != "bot";
        let backend = self.studio.backend().clone();
        let studio = self.studio.clone();
        self.busy = true;
        cx.notify();
        let params = bot_update_params(&person_id, next_bot);
        let job = self
            .runtime
            .spawn(async move { backend.request(COMMUNITY_UPDATE, params).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |host, cx| {
                host.busy = false;
                match result {
                    Ok(Ok(_)) => host.fetch_person(cx),
                    Ok(Err(error)) => {
                        if let Some(cmd) = toast_user_error(
                            Failure::Rpc(&error),
                            // "Couldn't mark this person as a bot" /
                            // "Couldn't clear the bot mark on this person".
                            if next_bot {
                                UserErrorContext {
                                    action: "mark",
                                    object: "this person as a bot",
                                }
                            } else {
                                UserErrorContext {
                                    action: "clear the bot mark on",
                                    object: "this person",
                                }
                            },
                            "community-card",
                        ) {
                            studio.post_press_answers(vec![cmd]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_link_hits(&mut self, cx: &mut Context<Self>) {
        if !self.linking {
            return;
        }
        let params = link_search_params(&self.link_search.read(cx).value(), 12);
        let backend = self.studio.backend().clone();
        let job = self
            .runtime
            .spawn(async move { backend.request("cohost.community.list", params).await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(value)) = job.await else {
                return;
            };
            let rows = value
                .get("people")
                .and_then(|p| serde_json::from_value::<Vec<PersonSearchRow>>(p.clone()).ok())
                .unwrap_or_default();
            let _ = this.update(cx, |host, cx| {
                host.link_hits = rows;
                cx.notify();
            });
        })
        .detach();
    }

    fn link_to(&mut self, other_id: String, cx: &mut Context<Self>) {
        let Some(person_id) = self.person.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let backend = self.studio.backend().clone();
        self.busy = true;
        cx.notify();
        let job = self.runtime.spawn(async move {
            backend
                .request(
                    "cohost.community.link",
                    json!({ "personId": person_id, "otherPersonId": other_id }),
                )
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |host, cx| {
                host.busy = false;
                if matches!(result, Ok(Ok(_))) {
                    host.linking = false;
                    host.fetch_person(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_forget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(person) = self.person.as_ref() else {
            return;
        };
        self.forgetting = Some((person.id.clone(), person.name.clone()));
        self.close(window, cx);
        self.forget_dialog.open(window, cx);
        cx.notify();
    }

    fn confirm_forget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((person_id, _)) = self.forgetting.clone() else {
            return;
        };
        self.busy = true;
        cx.notify();
        let backend = self.studio.backend().clone();
        let studio = self.studio.clone();
        let job = self.runtime.spawn(async move {
            backend
                .request("cohost.community.forget", json!({ "personId": person_id }))
                .await
        });
        let forget_dialog = self.forget_dialog.clone();
        self.forget_dialog.close(window, cx);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |host, cx| {
                host.busy = false;
                match result {
                    Ok(Ok(_)) => {
                        host.forgetting = None;
                        host.person = None;
                        host.target = None;
                    }
                    Ok(Err(error)) => {
                        let _ = forget_dialog;
                        if let Some(cmd) = toast_user_error(
                            Failure::Rpc(&error),
                            UserErrorContext {
                                action: "forget",
                                object: "this person",
                            },
                            "community-card",
                        ) {
                            studio.post_press_answers(vec![cmd]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn request_forget_memory(
        &mut self,
        memory: PersonMemory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self.person.as_ref().map(|p| p.name.clone()) else {
            return;
        };
        self.memory_forgetting = Some((name, memory));
        self.close(window, cx);
        self.memory_forget_dialog.open(window, cx);
        cx.notify();
    }

    fn confirm_forget_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, memory)) = self.memory_forgetting.clone() else {
            return;
        };
        self.busy = true;
        self.memory_forget_dialog.close(window, cx);
        cx.notify();
        let backend = self.studio.backend().clone();
        let studio = self.studio.clone();
        let memory_id = memory.id.clone();
        let job = self.runtime.spawn(async move {
            backend
                .request("cohost.community.memory.delete", json!({ "id": memory_id }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |host, cx| {
                host.busy = false;
                match result {
                    Ok(Ok(_)) => {
                        host.memory_forgetting = None;
                        if let Some(person) = host.person.as_mut() {
                            person.memories.retain(|m| m.id != memory.id);
                        }
                    }
                    Ok(Err(error)) => {
                        if let Some(cmd) = toast_user_error(
                            Failure::Rpc(&error),
                            UserErrorContext {
                                action: "forget",
                                object: "that memory",
                            },
                            "community-card",
                        ) {
                            studio.post_press_answers(vec![cmd]);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn memory_entitled(&self) -> bool {
        self.studio
            .cloud_now()
            .status
            .as_ref()
            .is_some_and(|status| status.entitled)
    }

    fn card_body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let border = hsla(t.border);
        let entity = cx.entity();

        if self.loading {
            return div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(12.))
                .child(Spinner::new("person-card-spinner"))
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(muted)
                        .child("Loading…"),
                )
                .into_any_element();
        }
        if self.load_failed {
            let name = self
                .target
                .as_ref()
                .map(|t| t.name.as_str())
                .unwrap_or("this person");
            return div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(8.))
                .child(
                    div()
                        .type_scale(text::META)
                        .text_color(muted)
                        .child(person_load_failed_line(name)),
                )
                .child(
                    Button::new("person-card-retry")
                        .label(TRY_AGAIN)
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Xs)
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |host, cx| host.fetch_person(cx));
                        }),
                )
                .into_any_element();
        }
        let Some(person) = self.person.as_ref() else {
            return div().into_any_element();
        };

        let name = person.name.clone();
        let is_bot = person.status == "bot";
        let x_account = has_x(person.platforms.iter().map(String::as_str))
            || person.accounts.iter().any(|a| a.platform == "x");
        let stats = person_stats_line(
            person.streams,
            person.first_seen_at.as_deref(),
            person.in_a_row,
            person.messages,
        );
        let support = support_line(person.support.as_ref());

        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(Avatar::new(monogram_initials(&name)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .type_scale(text::LABEL)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(name.clone()),
                            )
                            .when(person.regular && !is_bot, |row| {
                                row.child(Badge::new(REGULAR).variant(BadgeVariant::Chrome))
                            })
                            .when(is_bot, |row| {
                                row.child(Badge::new(BOT).variant(BadgeVariant::Outline))
                            }),
                    )
                    .child(div().type_scale(text::META).text_color(muted).child(stats))
                    .when_some(support, |col, line| {
                        col.child(div().type_scale(text::META).text_color(muted).child(line))
                    }),
            );

        let accounts = (!person.accounts.is_empty()).then(|| {
            let mut list = div().flex().flex_wrap().gap(px(6.));
            for account in &person.accounts {
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            PlatformMark::new(chat_platform(&account.platform))
                                .id(SharedString::from(format!(
                                    "person-card-platform-{}",
                                    account.account_key
                                )))
                                .size(14.),
                        )
                        .child(div().type_scale(text::META).text_color(muted).child(
                            account_label(
                                &account.platform,
                                account.handle.as_deref(),
                                &account.name,
                            ),
                        )),
                );
            }
            list
        });

        let entitled = self.memory_entitled();
        let mut memories = div().flex().flex_col().gap(px(6.)).child(
            div()
                .type_scale(text::META)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(SIDEKICK_REMEMBERS),
        );
        if !entitled {
            memories = memories.child(
                Alert::new("person-card-memory-lock")
                    .variant(AlertVariant::Locked)
                    .title(BUDDY_REMEMBERS_LOCK_REASON)
                    .action(
                        Button::new("person-card-view-premium")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Xs)
                            .label(words::VIEW_PREMIUM)
                            .on_click(|_, _, cx| {
                                crate::app::accounts::open_videorc_page(PREMIUM_URL, cx)
                            }),
                    ),
            );
        } else if person.memories.is_empty() {
            memories = memories.child(
                div()
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(nothing_remembered_line(&name)),
            );
        } else {
            for memory in &person.memories {
                let target = memory.clone();
                let label = forget_memory_label(&memory.text);
                let entity = entity.clone();
                memories = memories.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .type_scale(text::META)
                                .child(memory.text.clone()),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "person-card-forget-memory-{}",
                                memory.id
                            )))
                            .icon(IconName::X)
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::IconXs)
                            .accessibility_label(label)
                            .on_click(move |_, window, cx| {
                                let target = target.clone();
                                entity.update(cx, |host, cx| {
                                    host.request_forget_memory(target, window, cx)
                                });
                            }),
                        ),
                );
            }
        }

        let note_section = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .type_scale(text::META)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(YOUR_NOTE),
            )
            .child(Textarea::new("person-card-note", &self.note).accessibility_label(YOUR_NOTE));

        let link_panel = self.linking.then(|| {
            let current_id = person.id.clone();
            let mut hits = div().flex().flex_col().gap(px(4.));
            for hit in self
                .link_hits
                .iter()
                .filter(|row| row.id != current_id)
                .take(6)
            {
                let other_id = hit.id.clone();
                let entity = entity.clone();
                hits = hits.child(
                    Button::new(SharedString::from(format!("person-link-hit-{}", hit.id)))
                        .label(format!("{} ({} streams)", hit.name, hit.streams))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Xs)
                        .on_click(move |_, _, cx| {
                            let other_id = other_id.clone();
                            entity.update(cx, |host, cx| host.link_to(other_id, cx));
                        }),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(radius::CHIP))
                .border_1()
                .border_color(border)
                // Enter in the search keeps the card's dialog open (left to
                // the Dialog's Confirm, it closed the person card).
                .child(crate::screens::dialogs::hold_on_enter(
                    Input::new("person-card-link-search", &self.link_search)
                        .accessibility_label(SEARCH_PEOPLE),
                ))
                .child(hits)
        });

        let mut same_person_btn = Button::new("person-card-same-person")
            .label(SAME_PERSON_AS)
            .variant(ButtonVariant::Outline)
            .size(ButtonSize::Xs)
            .disabled(x_account || self.busy);
        if x_account {
            same_person_btn = same_person_btn.accessibility_label(X_SELF_LINK_REASON);
        } else {
            let entity = entity.clone();
            same_person_btn = same_person_btn.on_click(move |_, _, cx| {
                entity.update(cx, |host, cx| {
                    host.linking = !host.linking;
                    if host.linking {
                        host.refresh_link_hits(cx);
                    }
                    cx.notify();
                });
            });
        }

        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .pt(px(4.))
            .border_t_1()
            .border_color(border)
            .child(
                Button::new("person-card-wave")
                    .label(if self.waved { WAVED } else { WAVE })
                    .variant(ButtonVariant::Secondary)
                    .size(ButtonSize::Xs)
                    .disabled(self.waved || self.busy)
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| entity.update(cx, |host, cx| host.wave(cx))
                    }),
            )
            .child(same_person_btn)
            .child(
                Button::new("person-card-bot")
                    .label(if is_bot { NOT_A_BOT } else { MARK_AS_BOT })
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Xs)
                    .disabled(self.busy)
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| entity.update(cx, |host, cx| host.toggle_bot(cx))
                    }),
            )
            .child(
                Button::new("person-card-forget")
                    .label(format!("Forget {name}"))
                    .variant(ButtonVariant::Destructive)
                    .size(ButtonSize::Xs)
                    .disabled(self.busy)
                    .on_click({
                        let entity = entity.clone();
                        move |_, window, cx| {
                            entity.update(cx, |host, cx| host.request_forget(window, cx))
                        }
                    }),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(header)
            .children(accounts)
            .child(memories)
            .child(note_section)
            .children(link_panel)
            .child(actions)
            .into_any_element()
    }
}

impl Render for PersonCardHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(value) = self.pending_note.take() {
            self.note
                .update(cx, |state, cx| state.set_value(&value, window, cx));
        }
        let width = f32::from(window.viewport_size().width);
        let narrow = width < MEDIUM_MIN;
        let t = theme::resolve(None, window, cx);
        let border = hsla(t.border);
        let bg = hsla(t.popover);
        let entity = cx.entity();
        let name = self
            .person
            .as_ref()
            .map(|p| p.name.clone())
            .or_else(|| self.target.as_ref().map(|t| t.name.clone()))
            .unwrap_or_default();
        let title = format!("About {name}");

        let body = if self.popover_open || self.narrow_dialog.is_open() {
            Some(self.card_body(window, cx))
        } else {
            None
        };

        let narrow_dialog = Dialog::new("person-card-dialog", &self.narrow_dialog, title.clone())
            .size(DialogSize::Sm)
            .children(body.as_ref().map(|_| self.card_body(window, cx)));

        let viewport = window.viewport_size();
        let popover = (!narrow && self.popover_open).then(|| {
            let close_backdrop = entity.clone();
            let close_backdrop_right = entity.clone();
            let close_escape = entity.clone();
            let close_btn = entity.clone();
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(0.), px(0.)))
                    .child(
                        div()
                            .id("person-card-backdrop")
                            .w(viewport.width)
                            .h(viewport.height)
                            .flex()
                            .items_start()
                            .justify_center()
                            .pt(px(POPOVER_TOP))
                            // Nothing behind the card hovers, scrolls or opens
                            // its right-click menu while it is open.
                            .occlude()
                            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                close_backdrop.update(cx, |host, cx| host.close(window, cx));
                            })
                            .on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| {
                                close_backdrop_right.update(cx, |host, cx| host.close(window, cx));
                            })
                            .child(
                                div()
                                    .id("person-card-popover")
                                    .track_focus(&self.popover_focus)
                                    .occlude()
                                    .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                                        if event.keystroke.key == "escape"
                                            && !event.keystroke.modifiers.modified()
                                        {
                                            cx.stop_propagation();
                                            close_escape
                                                .update(cx, |host, cx| host.close(window, cx));
                                        }
                                    })
                                    .w(px(340.))
                                    .max_h(px(popover_max_height(viewport.height)))
                                    .overflow_y_scroll()
                                    .rounded(px(radius::PANEL))
                                    .border_1()
                                    .border_color(border)
                                    .bg(bg)
                                    .shadow_lg()
                                    .p(px(12.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.))
                                    .aria_label(title.clone())
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .type_scale(text::LABEL)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(title),
                                            )
                                            .child(
                                                Button::new("person-card-close")
                                                    .icon(IconName::X)
                                                    .variant(ButtonVariant::Ghost)
                                                    .size(ButtonSize::IconXs)
                                                    .accessibility_label("Close")
                                                    .on_click(move |_, window, cx| {
                                                        close_btn.update(cx, |host, cx| {
                                                            host.close(window, cx)
                                                        });
                                                    }),
                                            ),
                                    )
                                    .children(body),
                            ),
                    ),
            )
            .with_priority(1)
        });

        let forget_copy_data = self.forgetting.as_ref().map(|(_, name)| forget_copy(name));
        let forget_dialog = Dialog::new(
            "person-forget-dialog",
            &self.forget_dialog,
            forget_copy_data
                .as_ref()
                .map(|c| c.title.clone())
                .unwrap_or_default(),
        )
        .description(
            forget_copy_data
                .as_ref()
                .map(|c| c.description.clone())
                .unwrap_or_default(),
        )
        .alert()
        .footer(
            Button::new("person-forget-cancel")
                .label(CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |host, cx| {
                            host.forgetting = None;
                            host.forget_dialog.close(window, cx);
                            cx.notify();
                        });
                    }
                }),
        )
        .footer(
            Button::new("person-forget-confirm")
                .label(if self.busy {
                    FORGETTING.to_string()
                } else {
                    forget_copy_data
                        .map(|c| c.confirm)
                        .unwrap_or_else(|| "Forget".to_string())
                })
                .variant(ButtonVariant::Destructive)
                .disabled(self.busy)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |host, cx| host.confirm_forget(window, cx));
                    }
                }),
        );

        let memory_copy = self
            .memory_forgetting
            .as_ref()
            .map(|(name, mem)| memory_forget_copy(name, &mem.text));
        let memory_dialog = Dialog::new(
            "person-memory-forget-dialog",
            &self.memory_forget_dialog,
            memory_copy
                .as_ref()
                .map(|c| c.title.clone())
                .unwrap_or_default(),
        )
        .description(
            memory_copy
                .as_ref()
                .map(|c| c.description.clone())
                .unwrap_or_default(),
        )
        .alert()
        .footer(
            Button::new("person-memory-forget-cancel")
                .label(CANCEL)
                .variant(ButtonVariant::Ghost)
                .on_click({
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |host, cx| {
                            host.memory_forgetting = None;
                            host.memory_forget_dialog.close(window, cx);
                            cx.notify();
                        });
                    }
                }),
        )
        .footer(
            Button::new("person-memory-forget-confirm")
                .label(if self.busy {
                    FORGETTING.to_string()
                } else {
                    memory_copy
                        .map(|c| c.confirm)
                        .unwrap_or_else(|| "Forget memory".to_string())
                })
                .variant(ButtonVariant::Destructive)
                .disabled(self.busy)
                .on_click(move |_, window, cx| {
                    entity.update(cx, |host, cx| host.confirm_forget_memory(window, cx));
                }),
        );

        div()
            .children(popover)
            .child(narrow_dialog)
            .child(forget_dialog)
            .child(memory_dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Render, TestAppContext};

    /// Bug hunt 2026-12-19 #12: a fixed 480 px cap under a 56 px gap clipped
    /// the action row below a 536 px window. The cap follows the window,
    /// down to a floor the card scrolls within.
    #[test]
    fn the_popover_height_fits_the_window() {
        assert_eq!(popover_max_height(px(1095.)), POPOVER_MAX_H);
        assert_eq!(popover_max_height(px(360.)), 360. - POPOVER_TOP - 16.);
        assert!(POPOVER_TOP + popover_max_height(px(360.)) <= 360.);
        assert_eq!(popover_max_height(px(200.)), POPOVER_MIN_H);
    }

    /// The Stream Manager row that opens the card, holding the focus.
    struct Host {
        before: FocusHandle,
        card: Entity<PersonCardHost>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().w(px(40.)).h(px(20.)).track_focus(&self.before))
                .child(self.card.clone())
        }
    }

    /// Bug hunt 2026-12-19 #12: the Wide/Medium card took no focus and had
    /// no Escape. It takes the focus when it opens, Escape closes it, and
    /// the focus goes back to where it was.
    #[gpui::test]
    fn escape_closes_the_wide_card_and_gives_the_focus_back(cx: &mut TestAppContext) {
        use std::sync::Arc;
        use videorc_app_core::{BackendClient, BackendState, ClientConfig, Studio, StudioConfig};

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let (_, backend) = tokio::sync::watch::channel(BackendState::Starting {
            generation: 0,
            attempt: None,
        });
        let (client, _) = BackendClient::start(backend, ClientConfig::default());
        let studio = Arc::new(Studio::new(Arc::new(client), StudioConfig::default()));
        let handle = runtime.handle().clone();
        cx.update(videorc_kit::init);
        let (view, window) = cx.add_window_view(|window, cx| {
            let card = cx.new(|cx| PersonCardHost::new(studio, handle, window, cx));
            Host {
                before: cx.focus_handle(),
                card,
            }
        });
        window.run_until_parked();
        let card = view.read_with(window, |host, _| host.card.clone());
        let before = view.read_with(window, |host, _| host.before.clone());
        window.update(|window, cx| {
            assert!(
                f32::from(window.viewport_size().width) >= MEDIUM_MIN,
                "the test window shows the popover, not the Narrow dialog"
            );
            before.focus(window, cx);
            card.update(cx, |card, cx| {
                card.open(
                    PersonCardTarget {
                        platform: "twitch".into(),
                        author_id: "casey".into(),
                        name: "Casey".into(),
                    },
                    false,
                    window,
                    cx,
                );
            });
        });
        window.run_until_parked();
        let (open, card_focused) = window.update(|window, cx| {
            let card = card.read(cx);
            (card.popover_open, card.popover_focus.is_focused(window))
        });
        assert!(open, "the popover opened");
        assert!(card_focused, "the popover took the focus");

        window.simulate_keystrokes("escape");
        window.run_until_parked();
        let (open, before_focused) =
            window.update(|window, cx| (card.read(cx).popover_open, before.is_focused(window)));
        assert!(!open, "Escape closed the popover");
        assert!(before_focused, "the focus went back to the row");
    }
}

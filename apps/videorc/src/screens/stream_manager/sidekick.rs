//! The Sidekick pane (P990–P1006): header with Alpha + Sidekick Live, cards
//! waiting chrome, empty copy, and the avatar talk controls at the foot.
//! Card bodies (removal / utterance / command) land in a later slice once
//! the live drivers are wired; the shell and talk consent are here. The
//! Co-host pane's parts (P1256–P1280) live beside it: `cohost` (state and
//! calls), `cohost_list` and `cohost_avatar` (what they draw).

use std::path::PathBuf;

use gpui::{AnyElement, Context, IntoElement, SharedString, Task, Window, div, prelude::*, px};
use serde_json::json;
use videorc_app_core::BackendEvent;
use videorc_app_core::buddy::copy as words;
use videorc_app_core::stream_manager::buddy::{
    self as buddy, CohostSettingsView, CohostState, TALK_MODES, mode_change_needs_consent,
    posting_consent_sentence, posting_consent_title, talk_hint, talk_label, talk_mode_label,
};
use videorc_app_core::studio::families::{self, write_ai_consent, write_buddy_auto_chat_consent};
use videorc_kit::badge::{Badge, BadgeVariant};
use videorc_kit::button::{Button, ButtonSize, ButtonVariant};
use videorc_kit::dialog::{Dialog, DialogHandle};
use videorc_kit::empty::Empty;
use videorc_kit::icon::{IconName, icon};
use videorc_kit::segmented_control::{Segment, SegmentedControl};
use videorc_kit::switch::Switch;
use videorc_kit::theme::{self, TypeScale, hsla};
use videorc_kit::tokens::text;
use videorc_protocol::cohost::{CohostAutoChat, CohostTalkMode};

use super::SharedStudio;
use super::cohost::{Cohost, PANE_EVENTS};
use super::layout::{SidekickStatus, Unseen};
use super::sidekick_cards::CardsState;

const SIDEKICK_EMPTY: &str =
    "Sidekick reads chat during a live stream: questions, flags and the room's mood.";
const SIDEKICK_PANE: &str = "Sidekick";
const NOT_NOW: &str = "Not now";
const ALLOW: &str = "Allow";

/// The Sidekick pane entity (header, Live, talk, empty / cards chrome).
pub struct SidekickPane {
    pub(super) studio: SharedStudio,
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) state: CohostState,
    pub(super) settings: CohostSettingsView,
    pub(super) consented: bool,
    /// Suggest posting consent (`videorc.buddyAutoChatConsent`).
    posting_consented: bool,
    pending_live: bool,
    pending_talk: Option<CohostTalkMode>,
    live_consent: DialogHandle,
    talk_consent: DialogHandle,
    pub(super) avatar_name: Option<String>,
    /// The Co-host pane's own state (`cohost`).
    pub(super) cohost: Cohost,
    /// Where the streamer's own avatar pictures live (`buddy-assets/`).
    pub(super) user_data_dir: PathBuf,
    /// The cards' own state: the removal ledger, answers on their way.
    pub(super) cards: CardsState,
    /// The Stream Manager window's root focus handle, restored after answering a card.
    pub(super) window_focus: gpui::FocusHandle,
    /// Whether the Sidekick pane is currently visible (for tab unseen badge, P954).
    pane_visible: bool,
    /// Number of cards/alerts seen when the pane was last visible.
    seen_waiting: usize,
    #[cfg(debug_assertions)]
    pub(super) seed_tab_unseen: Option<usize>,
    #[cfg(debug_assertions)]
    pub(super) seed_force_nudge: bool,
    #[cfg(debug_assertions)]
    pub(super) seed_reconnect_platforms: Vec<String>,
    /// What the pane listens to. It ends with the pane: detached, each
    /// opening of the window left its listeners behind, reading every
    /// backend event until one they wanted came.
    pub(super) follows: Vec<Task<()>>,
}

/// Whether a backend event requires re-reading Sidekick settings in the
/// Stream Manager pane (recovering when `SidekickPane::new()` ran before
/// backend connect or after reconnect / event lag).
fn backend_event_triggers_settings_refresh(event: &BackendEvent) -> bool {
    matches!(
        event,
        BackendEvent::Ready(_) | BackendEvent::EventsLagged(_) | BackendEvent::ClientLagged { .. }
    )
}

impl SidekickPane {
    fn refresh_settings(&self, cx: &mut Context<Self>) {
        let studio = self.studio.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let settings = runtime
                .spawn({
                    let studio = studio.clone();
                    async move {
                        studio
                            .backend()
                            .request("cohost.settings.get", json!({}))
                            .await
                            .ok()
                    }
                })
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |pane, cx| {
                if let Some(value) = settings
                    && let Some(settings) = CohostSettingsView::from_json(&value)
                {
                    pane.avatar_name = settings.persona.as_ref().map(|p| p.name.clone());
                    pane.settings = settings;
                }
                pane.consented = pane.studio.read_ui_settings(families::ai_consent);
                pane.posting_consented = pane
                    .studio
                    .read_ui_settings(families::buddy_auto_chat_consent);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn new(
        studio: SharedStudio,
        runtime: tokio::runtime::Handle,
        user_data_dir: PathBuf,
        window_focus: gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let consented = studio.read_ui_settings(families::ai_consent);
        let posting_consented = studio.read_ui_settings(families::buddy_auto_chat_consent);
        let mut events = studio.backend().subscribe();
        let studio_for_events = studio.clone();
        let follow_events = cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    // Only the events it reads hop to the UI thread.
                    Ok(BackendEvent::Untyped { event, payload })
                        if PANE_EVENTS.contains(&event.as_str()) =>
                    {
                        let alive = this.update(cx, |pane, cx| {
                            match event.as_str() {
                                "cohost.state" => {
                                    if let Ok(state) =
                                        serde_json::from_value::<CohostState>(payload.clone())
                                    {
                                        pane.receive_state(state, cx);
                                    }
                                }
                                "cohost.settings.changed" => {
                                    if let Some(settings) = CohostSettingsView::from_json(&payload)
                                    {
                                        pane.avatar_name =
                                            settings.persona.as_ref().map(|p| p.name.clone());
                                        pane.settings = settings;
                                    }
                                    pane.consented =
                                        pane.studio.read_ui_settings(families::ai_consent);
                                    pane.posting_consented = pane
                                        .studio
                                        .read_ui_settings(families::buddy_auto_chat_consent);
                                    cx.notify();
                                }
                                "account.changed" => {
                                    pane.consented =
                                        studio_for_events.read_ui_settings(families::ai_consent);
                                    pane.posting_consented = studio_for_events
                                        .read_ui_settings(families::buddy_auto_chat_consent);
                                    cx.notify();
                                }
                                _ => {}
                            }
                            pane.cohost_event(&event, &payload, cx);
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                    Ok(event) if backend_event_triggers_settings_refresh(&event) => {
                        if this
                            .update(cx, |pane, cx| pane.refresh_settings(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if this
                            .update(cx, |pane, cx| pane.refresh_settings(cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        // The removal ledger: Sidekick's removal cards ask about it.
        let mut moderation = studio.moderation_operations();
        let operations = moderation.borrow().clone();
        let follow_operations = cx.spawn(async move |this, cx| {
            while moderation.changed().await.is_ok() {
                let operations = moderation.borrow().clone();
                let alive = this.update(cx, |pane, cx| {
                    pane.cards.operations = operations;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let cohost = Cohost::new(window, cx);
        let mut pane = Self {
            studio,
            runtime,
            state: CohostState::default(),
            settings: CohostSettingsView::default(),
            consented,
            posting_consented,
            pending_live: false,
            pending_talk: None,
            live_consent: DialogHandle::new(false),
            talk_consent: DialogHandle::new(false),
            avatar_name: None,
            cohost,
            user_data_dir,
            cards: CardsState {
                operations,
                ..CardsState::default()
            },
            window_focus,
            pane_visible: false,
            seen_waiting: 0,
            #[cfg(debug_assertions)]
            seed_tab_unseen: None,
            #[cfg(debug_assertions)]
            seed_force_nudge: false,
            #[cfg(debug_assertions)]
            seed_reconnect_platforms: Vec::new(),
            follows: vec![follow_events, follow_operations],
        };
        pane.refresh_settings(cx);
        pane.cohost_start(cx);
        pane
    }

    /// Whether the Sidekick pane is in view (`cohostPaneOpenRef`).
    pub(super) fn pane_visible(&self) -> bool {
        self.pane_visible
    }

    pub fn set_pane_visible(&mut self, visible: bool) {
        self.pane_visible = visible;
        if visible {
            self.seen_waiting = self.waiting_count();
        }
    }

    fn waiting_count(&self) -> usize {
        self.built_cards().cards.len() + self.state.alerts.len()
    }

    /// Status dot state, active alert count, and unseen badge for the Sidekick tab (P954).
    pub fn tab_status(&self) -> (Option<SidekickStatus>, usize, Unseen) {
        let status = match self.state.status.as_str() {
            "listening" => Some(SidekickStatus::Listening),
            "paused" => Some(SidekickStatus::Paused),
            "error" => Some(SidekickStatus::Error),
            "" => None,
            _ => Some(SidekickStatus::Other),
        };
        let alerts = self.state.alerts.len();
        #[cfg(debug_assertions)]
        if let Some(count) = self.seed_tab_unseen {
            return (
                status,
                alerts,
                Unseen {
                    count,
                    incomplete: false,
                },
            );
        }
        let unseen_count = if self.pane_visible {
            0
        } else {
            self.waiting_count().saturating_sub(self.seen_waiting)
        };
        (
            status,
            alerts,
            Unseen {
                count: unseen_count,
                incomplete: false,
            },
        )
    }

    #[cfg(debug_assertions)]
    pub(super) fn parity_seed(
        &mut self,
        clear: bool,
        sidekick: Option<&serde_json::Map<String, serde_json::Value>>,
        tab_unseen: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        use videorc_app_core::account::entitlements::EntitlementGate;
        use videorc_app_core::stream_manager::buddy::{
            CohostCommand, CohostFlag, CohostLinkMade, CohostQuestion, CohostUtterance,
        };
        use videorc_app_core::stream_manager::removal::ModerationOperation;
        if clear {
            self.seed_tab_unseen = None;
            self.seed_force_nudge = false;
            self.seed_reconnect_platforms.clear();
            self.state = CohostState::default();
            self.cohost.toasts = Default::default();
            self.cards.operations.clear();
            self.cohost.selected = None;
            self.cohost.gate = None;
            self.settings.enabled = false;
        }
        if let Some(count) = tab_unseen {
            self.seed_tab_unseen = Some(count);
        }
        if let Some(cfg) = sidekick {
            let now = chrono::Utc::now();
            let expires = (now + chrono::Duration::seconds(30)).to_rfc3339();
            let now_iso = now.to_rfc3339();
            if let Some(status) = cfg.get("status").and_then(serde_json::Value::as_str) {
                self.state.status = status.to_string();
            }
            if cfg.get("nudge").and_then(serde_json::Value::as_bool) == Some(true) {
                self.seed_force_nudge = true;
            }
            let wants_live = cfg.get("live").and_then(serde_json::Value::as_bool) == Some(true)
                || cfg.get("cards").and_then(serde_json::Value::as_bool) == Some(true)
                || cfg.get("triage").and_then(serde_json::Value::as_bool) == Some(true);
            if wants_live {
                self.state.session_id = Some("seed-session-1".to_string());
                self.settings.enabled = true;
                self.settings.listen = true;
                self.consented = true;
                self.avatar_name = Some("Grum".to_string());
                if self.settings.persona.is_none() {
                    self.settings.persona = serde_json::from_value(json!({
                        "name": "Grum",
                        "avatar": { "kind": "alive", "packId": "grum" }
                    }))
                    .ok();
                }
                self.cohost.gate = Some(EntitlementGate::Allowed);
            }
            if cfg.get("cards").and_then(serde_json::Value::as_bool) == Some(true) {
                self.state.command = serde_json::from_value::<CohostCommand>(json!({
                    "id": "seed-cmd-1",
                    "heard": "highlight the comment from coders",
                    "kind": "highlight",
                    "status": "ambiguous",
                    "message": "Which comment? Say 'the first one' or press 1 or 2.",
                    "candidates": [
                        {
                            "messageId": "seed-msg-1",
                            "platform": "twitch",
                            "authorName": "coders_x",
                            "excerpt": "How do you structure GPUI panes?"
                        },
                        {
                            "messageId": "seed-msg-2",
                            "platform": "youtube",
                            "authorName": "coders_y",
                            "excerpt": "Does keywalk test Shift+Tab too?"
                        }
                    ],
                    "at": now_iso,
                    "expiresAt": expires
                }))
                .ok();
                self.state.utterances = serde_json::from_value::<Vec<CohostUtterance>>(json!([
                    {
                        "id": "seed-utt-1",
                        "trigger": { "kind": "greeting" },
                        "text": "Welcome to the stream, Casey!",
                        "status": "proposed",
                        "state": "talk",
                        "at": now_iso,
                        "expiresAt": expires,
                        "destinationIds": ["dest-twitch"]
                    },
                    {
                        "id": "seed-utt-2",
                        "trigger": { "kind": "milestone" },
                        "text": "50 streams with Casey!",
                        "status": "proposed",
                        "state": "celebrate",
                        "at": now_iso,
                        "expiresAt": expires,
                        "destinationIds": ["dest-twitch"],
                        "milestone": {
                            "messageId": "seed-msg-1",
                            "name": "Casey",
                            "label": "50th stream",
                            "platform": "twitch"
                        }
                    },
                    {
                        "id": "seed-utt-3",
                        "trigger": { "kind": "answer" },
                        "text": "GPUI renders natively via Metal on macOS.",
                        "status": "sent",
                        "state": "talk",
                        "at": now_iso,
                        "destinationIds": ["dest-twitch"]
                    }
                ]))
                .unwrap_or_default();
                self.state.link_made = vec![CohostLinkMade {
                    person_id: "person-seed-1".to_string(),
                    names: ["CaseyTV".to_string(), "CaseyYT".to_string()],
                    platforms: ["twitch".to_string(), "youtube".to_string()],
                    account_key: "youtube:casey".to_string(),
                    at: now_iso.clone(),
                }];
                self.cards.operations = serde_json::from_value::<Vec<ModerationOperation>>(json!([
                    {
                        "operationId": "seed-rem-1",
                        "sessionId": "seed-session-1",
                        "messageId": "seed-msg-flag",
                        "platform": "twitch",
                        "authorName": "quinn_x",
                        "excerpt": "Check out this sketchy link",
                        "reason": "Spam link",
                        "source": "orcle-voice",
                        "phase": "pending-confirm",
                        "confirmMode": "confirm",
                        "requiresExplicitConfirm": true,
                        "confirmBy": expires,
                        "createdAt": now_iso,
                        "updatedAt": now_iso
                    }
                ]))
                .unwrap_or_default();
                self.seed_reconnect_platforms = vec!["twitch".to_string()];
            }
            // A command waiting for a yes (P995): "highlight", "remember" or
            // "act", in place of the chooser.
            if let Some(kind) = cfg
                .get("confirmCommand")
                .and_then(serde_json::Value::as_str)
            {
                self.state.command = serde_json::from_value::<CohostCommand>(json!({
                    "id": "seed-cmd-2",
                    "heard": "show the comment from coders",
                    "kind": kind,
                    "status": "confirm",
                    "message": "Show coders_x's comment?",
                    "target": {
                        "messageId": "seed-msg-1",
                        "platform": "twitch",
                        "authorName": "coders_x",
                        "excerpt": "How do you structure GPUI panes?"
                    },
                    "at": now_iso,
                    "expiresAt": expires
                }))
                .ok();
            }
            if cfg.get("triage").and_then(serde_json::Value::as_bool) == Some(true) {
                self.state.questions = vec![CohostQuestion {
                    id: "seed-q-1".to_string(),
                    text: "What GPU backend does GPUI use on macOS?".to_string(),
                    priority: "high".to_string(),
                    askers: vec!["casey".to_string()],
                    platforms: vec!["twitch".to_string()],
                    message_ids: vec!["seed-msg-1".to_string()],
                    suggested_reply: "GPUI renders directly via Metal on macOS.".to_string(),
                    on_topic: true,
                    from_notes: true,
                    first_seen_at: now_iso.clone(),
                    updated_at: now_iso.clone(),
                }];
                self.state.flags = vec![CohostFlag {
                    message_id: "seed-msg-flag".to_string(),
                    kind: "spam".to_string(),
                    severity: "high".to_string(),
                    reason: "Spam link".to_string(),
                    at: now_iso,
                    confidence: Some(0.95),
                    target: Some("quinn_x".to_string()),
                    action: None,
                    also_kinds: Vec::new(),
                    rule: None,
                }];
                // Select the flagged row so the Remove from chat button with ⇧⌫ renders!
                self.cohost.selected = Some("f:seed-msg-flag".to_string());
            }
            // P944: a `cohost.state` through the real handler, with a new
            // high question, a met promise and a dead-air nudge, so the
            // three toasts show (the question only while the pane is out
            // of view). Fake words only.
            if cfg.get("toasts").and_then(serde_json::Value::as_bool) == Some(true) {
                let stamp = now.timestamp_millis();
                let at = now.to_rfc3339();
                let mut next = self.state.clone();
                next.session_id = Some("seed-session-1".to_string());
                next.status = "listening".to_string();
                next.questions.push(CohostQuestion {
                    id: format!("seed-toast-q-{stamp}"),
                    text: "What keyboard is that?".to_string(),
                    priority: "high".to_string(),
                    askers: vec!["casey".to_string(), "quinn".to_string()],
                    platforms: vec!["twitch".to_string()],
                    message_ids: vec!["seed-msg-toast".to_string()],
                    first_seen_at: at.clone(),
                    updated_at: at.clone(),
                    ..CohostQuestion::default()
                });
                next.promise_reminder = serde_json::from_value(json!({
                    "promiseId": format!("seed-promise-{stamp}"),
                    "text": "show the keyboard after this round",
                    "at": at,
                }))
                .ok();
                next.dead_air_nudge = serde_json::from_value(json!({
                    "key": format!("seed-dead-air-{stamp}"),
                    "text": "Quiet for a minute. Read a comment, or ask chat what's next.",
                    "at": at,
                }))
                .ok();
                self.receive_state(next, cx);
            }
        }
        cx.notify();
    }

    fn enabled(&self) -> bool {
        self.settings.enabled
    }

    fn auto_chat(&self) -> CohostAutoChat {
        self.settings.auto_chat.clone().unwrap_or_default()
    }

    pub(super) fn set_live(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on && !self.may_read_chat() {
            self.pending_live = true;
            self.live_consent.open(window, cx);
            cx.notify();
            return;
        }
        self.apply_live(on, cx);
    }

    fn answer_live_consent(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.live_consent.close(window, cx);
        if !accept {
            self.pending_live = false;
            cx.notify();
            return;
        }
        let studio = self.studio.clone();
        let turn_on = self.pending_live;
        self.pending_live = false;
        let write = self
            .runtime
            .spawn(async move { studio.write_settings(vec![write_ai_consent(true)]).await });
        cx.spawn(async move |this, cx| {
            let _ = write.await;
            let _ = this.update(cx, |pane, cx| {
                pane.consented = true;
                if turn_on {
                    pane.apply_live(true, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_live(&mut self, on: bool, cx: &mut Context<Self>) {
        let backend = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            backend
                .request("cohost.settings.set", json!({ "enabled": on }))
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                if let Ok(Ok(value)) = result {
                    // The remotes' Sidekick key shows it too.
                    pane.studio.note_cohost_settings(&value);
                    if let Some(settings) = CohostSettingsView::from_json(&value) {
                        pane.settings = settings;
                    }
                } else if let Ok(Err(error)) = result {
                    eprintln!("[videorc-app] Stream Manager Sidekick Live: {error}");
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn request_talk(
        &mut self,
        next: CohostTalkMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if next == self.auto_chat().talk() {
            return;
        }
        if mode_change_needs_consent(next, self.posting_consented) {
            self.pending_talk = Some(next);
            self.talk_consent.open(window, cx);
            cx.notify();
            return;
        }
        self.apply_talk(next, cx);
    }

    fn answer_talk_consent(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.pending_talk.take().unwrap_or(CohostTalkMode::Suggest);
        self.talk_consent.close(window, cx);
        if !accept {
            cx.notify();
            return;
        }
        let studio = self.studio.clone();
        let write = self.runtime.spawn(async move {
            studio
                .write_settings(vec![write_buddy_auto_chat_consent()])
                .await
        });
        cx.spawn(async move |this, cx| {
            let _ = write.await;
            let _ = this.update(cx, |pane, cx| {
                pane.posting_consented = true;
                pane.apply_talk(next, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `cohost.settings.set` replaces `autoChat` whole, so read the block the
    /// backend holds now and send it back with only `talk` changed: Greetings,
    /// Answers and Banter stay as the Sidekick page left them.
    fn apply_talk(&mut self, talk: CohostTalkMode, cx: &mut Context<Self>) {
        let backend = self.studio.backend().clone();
        let job = self.runtime.spawn(async move {
            let current = backend.request("cohost.settings.get", json!({})).await?;
            let Some(patch) = buddy::talk_settings_patch(&current, talk) else {
                return Err(videorc_app_core::client::RpcError::new(
                    "cohost.settings.get",
                    "invalid-settings",
                    "the autoChat block does not read; Talk left unchanged",
                ));
            };
            backend.request("cohost.settings.set", patch).await
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pane, cx| {
                if let Ok(Ok(value)) = result {
                    if let Some(settings) = CohostSettingsView::from_json(&value) {
                        pane.settings = settings;
                    }
                } else if let Ok(Err(error)) = result {
                    eprintln!("[videorc-app] Stream Manager talk mode: {error}");
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn header(
        &self,
        muted: gpui::Hsla,
        border: gpui::Hsla,
        status: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = self.enabled();
        let entity = cx.entity();
        div()
            .id("buddy-pane-header")
            .flex()
            .flex_none()
            .h(px(36.))
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .border_b_1()
            .border_color(border)
            .child(icon(IconName::Sparkle, 16.0, muted))
            .child(
                div()
                    .flex_none()
                    .type_scale(text::LABEL)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(words::PAGE_TITLE),
            )
            .child(Badge::new(words::LIVE_SECTION_BADGE).variant(BadgeVariant::Outline))
            .child(div().flex_1())
            .child(status)
            .child(
                Switch::new("sidekick-live")
                    .accessibility_label(words::LIVE_SWITCH_LABEL)
                    .checked(enabled)
                    .on_change(move |value, window, app| {
                        entity.update(app, |pane, cx| pane.set_live(value, window, cx));
                    }),
            )
            .into_any_element()
    }

    fn talk_footer(
        &self,
        muted: gpui::Hsla,
        border: gpui::Hsla,
        identity: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let auto = self.auto_chat();
        let talk = auto.talk();
        let name = self.avatar_name.as_deref();
        let entity = cx.entity();
        let mut control = SegmentedControl::new("buddy-talk")
            .small(true)
            .accessibility_label(talk_label(name))
            .value(Some(SharedString::from(talk_mode_label(talk))));
        for mode in TALK_MODES {
            control = control.option(Segment::new(talk_mode_label(mode), talk_mode_label(mode)));
        }
        control = control.on_change(move |value, window, cx| {
            let next = match value.as_ref() {
                "Off" => CohostTalkMode::Off,
                "Bubble" => CohostTalkMode::Bubble,
                "Suggest" => CohostTalkMode::Suggest,
                _ => return,
            };
            entity.update(cx, |pane, cx| pane.request_talk(next, window, cx));
        });
        let chips = buddy::behaviour_chips(&auto, false);
        let mut chip_row = div()
            .id("buddy-behaviour-chips")
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .aria_label(format!("What {} says", buddy::display_name(name)));
        for chip in chips {
            let behaviour_id = chip.id;
            chip_row = chip_row.child(
                Button::new(SharedString::from(format!(
                    "buddy-behaviour-{behaviour_id}"
                )))
                .label(chip.text)
                .variant(if chip.on {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Outline
                })
                .size(ButtonSize::Xs)
                .accessibility_label(chip.name)
                .on_click(move |_, _, cx| {
                    crate::app::shell::open_buddy_behaviour_in_main(behaviour_id, cx);
                }),
            );
        }
        div()
            .id("buddy-talk-footer")
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .py(px(10.))
            .border_t_1()
            .border_color(border)
            .children(identity)
            .child(
                div()
                    .type_scale(text::LABEL)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(talk_label(name)),
            )
            .child(control)
            .child(
                div()
                    .type_scale(text::META)
                    .text_color(muted)
                    .child(talk_hint(talk, name)),
            )
            .child(chip_row)
            .into_any_element()
    }
}

impl Render for SidekickPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle_say(window, cx);
        let t = theme::resolve(None, window, cx);
        let muted = hsla(t.muted_foreground);
        let border = hsla(t.border);
        let name = self.avatar_name.clone();
        let built = self.built_cards();
        self.announce_cards(&built);
        let reconnect = self.reconnect_platforms();
        let empty = !built.active();
        let status = self.cohost_status(t, cx);
        let listen_prompt = self.cohost_listen_prompt(window, cx);
        let body = self.cohost_body(window, cx).unwrap_or_else(|| {
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .px(px(16.))
                .when(empty, |body| {
                    body.child(Empty::new().description(SIDEKICK_EMPTY))
                })
                .into_any_element()
        });
        let identity = self.cohost_identity(window, cx);
        let say_footer = self.cohost_say_footer(window, cx);
        let cards = self.cards_area(&built, window, cx);
        let reconnect_rows = self.reconnect_rows(&reconnect, window, cx);
        div()
            .id("sidekick-pane")
            .size_full()
            .min_h(px(0.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .aria_label(SIDEKICK_PANE)
            .child(self.header(muted, border, status, cx))
            .children(cards)
            .children(reconnect_rows)
            .children(listen_prompt)
            .child(body)
            .child(self.talk_footer(muted, border, identity, cx))
            .children(say_footer)
            .child(
                Dialog::new(
                    "sidekick-live-consent",
                    &self.live_consent,
                    words::CONSENT_TITLE,
                )
                .description(words::listen_consent_sentence())
                .footer(
                    Button::new("sm-consent-not-now")
                        .label(NOT_NOW)
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.answer_live_consent(false, window, cx)
                        })),
                )
                .footer(Button::new("sm-consent-allow").label(ALLOW).on_click(
                    cx.listener(|this, _, window, cx| this.answer_live_consent(true, window, cx)),
                )),
            )
            .child({
                let this = cx.entity().downgrade();
                Dialog::new(
                    "buddy-talk-consent",
                    &self.talk_consent,
                    posting_consent_title(name.as_deref()),
                )
                .close_button(false)
                .description(posting_consent_sentence(name.as_deref()))
                .on_open_change(move |open, _, _, app| {
                    if !open {
                        let this = this.clone();
                        app.defer(move |cx| {
                            let _ = this.update(cx, |pane, cx| {
                                pane.pending_talk = None;
                                cx.notify();
                            });
                        });
                    }
                })
                .footer(
                    Button::new("talk-consent-not-now")
                        .label(NOT_NOW)
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Default)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.answer_talk_consent(false, window, cx)
                        })),
                )
                .footer(
                    Button::new("talk-consent-allow")
                        .label(ALLOW)
                        .size(ButtonSize::Default)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.answer_talk_consent(true, window, cx)
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use videorc_app_core::BackendEvent;
    use videorc_app_core::client::EventsLagged;
    use videorc_protocol::BackendConnection;

    use super::backend_event_triggers_settings_refresh;
    use crate::screens::stream_manager::cohost::PANE_EVENTS;

    /// The loop's guard hands over what `cohost_event` reads: the avatar's
    /// bubble, its outputs and the message on stream, not only the pane's
    /// own three; and still drops what nothing in the pane reads.
    #[test]
    fn the_pane_loop_hands_over_every_event_the_pane_reads() {
        for event in [
            "cohost.state",
            "cohost.settings.changed",
            "account.changed",
            "cohost.buddy.state",
            "overlays.layout",
            "comments.highlight.status",
        ] {
            assert!(
                PANE_EVENTS.contains(&event),
                "{event} never reaches the pane"
            );
        }
        assert!(!PANE_EVENTS.contains(&"preview.frameReady"));
    }

    #[test]
    fn backend_ready_and_lag_refresh_stream_manager_sidekick_settings() {
        assert!(backend_event_triggers_settings_refresh(
            &BackendEvent::Ready(BackendConnection {
                host: "127.0.0.1".into(),
                port: 12345,
                token: "tok".into(),
                pid: 42,
                parent_pid: None,
            })
        ));
        assert!(backend_event_triggers_settings_refresh(
            &BackendEvent::EventsLagged(EventsLagged {
                skipped: 1,
                occurred_at: "2026-12-01T00:00:00Z".into(),
            })
        ));
        assert!(backend_event_triggers_settings_refresh(
            &BackendEvent::ClientLagged { skipped: 4 }
        ));
        assert!(!backend_event_triggers_settings_refresh(
            &BackendEvent::Untyped {
                event: "chat.message".into(),
                payload: json!({}),
            }
        ));
    }
}

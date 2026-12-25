//! Live chat in the Studio driver (plan 260 S1.6e): folds `liveChat.*`
//! events into [`crate::chat::LiveChat`], exposes a watch for the Stream
//! Manager, and sends through `liveChat.send`.

#[cfg(debug_assertions)]
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::Studio;
use super::backend::StudioBackend;
#[cfg(debug_assertions)]
use crate::chat::model::CommentHighlightState;
use crate::chat::model::{LiveChatMessage, LiveChatProviderState, LiveChatSnapshotWire};
use crate::chat::store::LiveChat;
use crate::chat::view::studio_chat_counts;
use crate::client::RpcError;
use crate::stream_manager::send::{
    CHAT_SEND_MAX_CHARS, CommentsSendOperation, validate_chat_draft, writable_providers,
};

/// `liveChat.message`.
pub const MESSAGE_EVENT: &str = "liveChat.message";
/// `liveChat.snapshot`.
pub const SNAPSHOT_EVENT: &str = "liveChat.snapshot";
/// `liveChat.cleared`.
pub const CLEARED_EVENT: &str = "liveChat.cleared";
/// `liveChat.providerStatus`.
pub const PROVIDER_EVENT: &str = "liveChat.providerStatus";
/// Bootstrap / recover: `liveChat.status`.
pub const STATUS_METHOD: &str = "liveChat.status";
/// Send to every writable destination: `liveChat.send`.
pub const SEND_METHOD: &str = "liveChat.send";

/// Debug-only smoke seed for a highlight failure under a Studio Chat row.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HighlightFailureSeed {
    pub message_id: String,
    pub reason: String,
}

/// Debug-only smoke seed for the Studio Chat highlight state (`On stream` / `Failed`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmokeChatHighlightSeed {
    pub state: Option<CommentHighlightState>,
    pub failure: Option<HighlightFailureSeed>,
}

/// Debug-only smoke seed (`studio-chat-seed`): fake on-air state, chat snapshot,
/// delta message, and highlight state for Studio Chat parity proofs (`P188`-`P199`).
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SmokeChatSeed {
    pub on_air: Option<bool>,
    pub snapshot: Option<LiveChatSnapshotWire>,
    pub message: Option<LiveChatMessage>,
    pub mark_incomplete: bool,
    pub highlight: Option<SmokeChatHighlightSeed>,
    pub clear: bool,
}

impl<B: StudioBackend> Studio<B> {
    /// The live chat as it changes (Stream Manager's chat pane).
    pub fn live_chat(&self) -> watch::Receiver<LiveChat> {
        self.live_chat_tx.subscribe()
    }

    pub fn live_chat_now(&self) -> LiveChat {
        self.live_chat_tx.borrow().clone()
    }

    #[cfg(debug_assertions)]
    pub fn smoke_chat_highlight(&self) -> watch::Receiver<Option<SmokeChatHighlightSeed>> {
        self.smoke_chat_highlight_tx.subscribe()
    }

    /// Debug-only smoke seam (`studio-chat-seed`): seed or clear fake on-air
    /// Studio Chat state, providers, messages, and highlight state.
    #[cfg(debug_assertions)]
    pub fn seed_chat_for_smoke(&self, seed: SmokeChatSeed) {
        if seed.clear {
            self.lock().smoke_on_air_override = false;
            self.publish();
            self.publish_live_chat(LiveChat::default());
            self.smoke_chat_highlight_tx.send_replace(None);
            return;
        }
        if let Some(on_air) = seed.on_air {
            self.lock().smoke_on_air_override = on_air;
            self.publish();
        }
        if let Some(snapshot) = seed.snapshot {
            let mut chat = LiveChat::default();
            chat.apply_snapshot(snapshot, true);
            self.publish_live_chat(chat);
        }
        if let Some(message) = seed.message {
            let mut chat = self.live_chat_tx.borrow().clone();
            let counts = studio_chat_counts(&message);
            chat.apply_message(message, counts);
            self.publish_live_chat(chat);
        }
        if seed.mark_incomplete {
            let mut chat = self.live_chat_tx.borrow().clone();
            chat.mark_incomplete();
            self.publish_live_chat(chat);
        }
        if let Some(highlight) = seed.highlight {
            self.smoke_chat_highlight_tx.send_replace(Some(highlight));
        }
    }

    fn publish_live_chat(&self, chat: LiveChat) {
        self.live_chat_tx.send_replace(chat);
    }

    pub(super) fn handle_live_chat_event(&self, event: &str, payload: &Value) -> bool {
        let mut chat = self.live_chat_tx.borrow().clone();
        let changed = match event {
            MESSAGE_EVENT => match serde_json::from_value::<LiveChatMessage>(payload.clone()) {
                Ok(message) => {
                    let counts = studio_chat_counts(&message);
                    chat.apply_message(message, counts)
                }
                Err(error) => {
                    self.config.logger.warn(format!(
                        "Studio: live chat \"{event}\" did not read ({error})."
                    ));
                    return true;
                }
            },
            SNAPSHOT_EVENT => match serde_json::from_value::<LiveChatSnapshotWire>(payload.clone())
            {
                Ok(snapshot) => {
                    chat.apply_snapshot(snapshot, false);
                    true
                }
                Err(error) => {
                    self.config.logger.warn(format!(
                        "Studio: live chat \"{event}\" did not read ({error})."
                    ));
                    return true;
                }
            },
            CLEARED_EVENT => {
                match serde_json::from_value::<LiveChatSnapshotWire>(payload.clone()) {
                    Ok(snapshot) => {
                        chat.apply_snapshot(snapshot, true);
                        self.clear_moderation_operations();
                        true
                    }
                    Err(error) => {
                        self.config.logger.warn(format!(
                            "Studio: live chat \"{event}\" did not read ({error})."
                        ));
                        return true;
                    }
                }
            }
            PROVIDER_EVENT => {
                match serde_json::from_value::<LiveChatProviderState>(payload.clone()) {
                    Ok(provider) => {
                        chat.apply_provider(provider);
                        true
                    }
                    Err(error) => {
                        self.config.logger.warn(format!(
                            "Studio: live chat \"{event}\" did not read ({error})."
                        ));
                        return true;
                    }
                }
            }
            _ => return false,
        };
        if changed {
            self.publish_live_chat(chat);
        }
        true
    }

    /// Bootstrap / recover: `liveChat.status` replaces the view.
    pub(super) async fn read_live_chat(&self) {
        let answer = self.backend.chat_request(STATUS_METHOD, Value::Null).await;
        let snapshot = match answer {
            Ok(value) => match serde_json::from_value::<LiveChatSnapshotWire>(value) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    self.config
                        .logger
                        .warn(format!("Studio: {STATUS_METHOD} did not read ({error})."));
                    return;
                }
            },
            Err(error) => {
                if error.code != crate::client::codes::NOT_CONNECTED {
                    self.config.logger.warn(format!(
                        "Studio: {STATUS_METHOD} failed ({}).",
                        error.message
                    ));
                }
                return;
            }
        };
        let mut chat = self.live_chat_tx.borrow().clone();
        chat.apply_snapshot(snapshot, true);
        self.publish_live_chat(chat);
        self.read_moderation_operations().await;
    }

    /// Send text to every writable chat destination (`liveChat.send`).
    /// Returns `None` when the draft is empty or over the cap, or when no
    /// livestream session is known yet.
    pub async fn send_chat(&self, text: &str) -> Result<Option<CommentsSendOperation>, RpcError> {
        self.send_chat_to(text, None).await
    }

    /// `liveChat.send` to the composer's picked destinations
    /// (`destinationIds`, as Electron's `To:` picker sends), or to every
    /// writable one when nothing is picked.
    pub async fn send_chat_to(
        &self,
        text: &str,
        destination_ids: Option<Vec<String>>,
    ) -> Result<Option<CommentsSendOperation>, RpcError> {
        let Some(text) = validate_chat_draft(text, CHAT_SEND_MAX_CHARS) else {
            return Ok(None);
        };
        let chat = self.live_chat_now();
        let Some(session_id) = chat.session_id.clone() else {
            return Ok(None);
        };
        if writable_providers(&chat.providers).is_empty() {
            return Ok(None);
        }
        let operation_id = uuid::Uuid::new_v4().to_string();
        let mut params = json!({
            "operationId": operation_id,
            "sessionId": session_id,
            "text": text,
        });
        if let Some(ids) = destination_ids.filter(|ids| !ids.is_empty()) {
            params["destinationIds"] = json!(ids);
        }
        let value = self.backend.chat_request(SEND_METHOD, params).await?;
        match serde_json::from_value::<CommentsSendOperation>(value) {
            Ok(operation) => Ok(Some(operation)),
            Err(error) => Err(RpcError::new(
                SEND_METHOD,
                crate::client::codes::INVALID_RESPONSE,
                format!("The {SEND_METHOD} answer did not read: {error}"),
            )),
        }
    }
}

#[cfg(all(test, debug_assertions))]
mod smoke_seed_tests {
    use std::sync::Arc;

    use super::*;
    use crate::studio::StudioConfig;
    use crate::studio::session::session_is_live;
    use crate::studio::test_support::Silent;

    #[test]
    fn smoke_seed_sets_on_air_snapshot_delta_highlight_and_clears() {
        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        assert!(!session_is_live(&studio.snapshot().session.status));
        assert!(studio.live_chat_now().messages.is_empty());

        let seed: SmokeChatSeed = serde_json::from_value(json!({
            "onAir": true,
            "snapshot": {
                "sessionId": "smoke-live-1",
                "providers": [{
                    "id": "yt-1",
                    "platform": "youtube",
                    "targetId": "yt-1",
                    "state": "connected",
                    "read": "ready",
                    "write": "ready",
                    "message": ""
                }],
                "messages": [{
                    "id": "m1",
                    "platform": "youtube",
                    "sessionId": "smoke-live-1",
                    "authorName": "Ada",
                    "messageText": "Ship it!",
                    "eventType": "message",
                    "publishedAt": "2026-11-29T12:00:00Z",
                    "receivedAt": "2026-11-29T12:00:00Z"
                }]
            },
            "highlight": {
                "failure": {
                    "messageId": "m1",
                    "reason": "The comment didn't reach the stream."
                }
            }
        }))
        .expect("smoke chat seed");
        studio.seed_chat_for_smoke(seed);

        assert!(session_is_live(&studio.snapshot().session.status));
        assert_eq!(studio.live_chat_now().messages.len(), 1);
        assert!(studio.smoke_chat_highlight().borrow().is_some());

        let delta: SmokeChatSeed = serde_json::from_value(json!({
            "message": {
                "id": "m2",
                "platform": "twitch",
                "sessionId": "smoke-live-1",
                "authorName": "Grace",
                "messageText": "Hello chat!",
                "eventType": "message",
                "publishedAt": "2026-11-29T12:00:05Z",
                "receivedAt": "2026-11-29T12:00:05Z"
            }
        }))
        .expect("delta seed");
        studio.seed_chat_for_smoke(delta);
        assert_eq!(studio.live_chat_now().messages.len(), 2);

        studio.seed_chat_for_smoke(SmokeChatSeed {
            clear: true,
            ..SmokeChatSeed::default()
        });
        assert!(!session_is_live(&studio.snapshot().session.status));
        assert!(studio.live_chat_now().messages.is_empty());
        assert!(studio.smoke_chat_highlight().borrow().is_none());
    }
}

#[cfg(test)]
mod in_place_tests {
    use std::sync::Arc;

    use super::*;
    use crate::studio::StudioConfig;
    use crate::studio::test_support::Silent;

    fn studio() -> Studio<Silent> {
        let studio = Studio::new(Arc::new(Silent), StudioConfig::default());
        let snapshot = json!({ "sessionId": "s", "providers": [], "messages": [] });
        assert!(studio.handle_live_chat_event(SNAPSHOT_EVENT, &snapshot));
        studio
    }

    fn message(id: usize) -> Value {
        json!({
            "id": format!("m{id}"),
            "platform": "twitch",
            "sessionId": "s",
            "authorName": "Ada",
            "messageText": "hello",
            "eventType": "message",
            "receivedAt": format!("2026-12-25T10:00:{id:02}Z"),
        })
    }

    /// Where the list and the journal live: a copy lives somewhere else.
    fn places(studio: &Studio<Silent>) -> (usize, usize) {
        let chat = studio.live_chat_tx.borrow();
        (
            Arc::as_ptr(&chat.messages) as usize,
            Arc::as_ptr(&chat.delivery) as usize,
        )
    }

    #[test]
    fn a_message_changes_the_chat_in_place() {
        let studio = studio();
        let before = places(&studio);
        for id in 0..3 {
            assert!(studio.handle_live_chat_event(MESSAGE_EVENT, &message(id)));
        }
        assert_eq!(places(&studio), before, "the kept chat was copied");
        let chat = studio.live_chat_now();
        let ids: Vec<&str> = chat.messages.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["m0", "m1", "m2"]);
        assert_eq!(chat.delivery.sequence, 3);
    }

    /// What someone read before stays as it was.
    #[test]
    fn a_chat_someone_holds_does_not_change_under_them() {
        let studio = studio();
        studio.handle_live_chat_event(MESSAGE_EVENT, &message(0));
        let held = studio.live_chat_now();
        studio.handle_live_chat_event(MESSAGE_EVENT, &message(1));
        assert_eq!(held.messages.len(), 1);
        assert_eq!(held.delivery.sequence, 1);
        assert_eq!(studio.live_chat_now().messages.len(), 2);
    }

    #[test]
    fn only_an_event_that_changed_the_chat_wakes_its_followers() {
        let studio = studio();
        let mut chat = studio.live_chat();
        let mut woken = |event: &str, payload: Value| {
            assert!(studio.handle_live_chat_event(event, &payload));
            let changed = chat.has_changed().unwrap();
            chat.borrow_and_update();
            changed
        };
        assert!(woken(MESSAGE_EVENT, message(0)));
        assert!(!woken(MESSAGE_EVENT, message(0)), "a repeat");
        assert!(!woken(MESSAGE_EVENT, json!({ "id": 7 })), "not a message");
        assert!(woken(
            PROVIDER_EVENT,
            json!({ "id": "yt", "platform": "youtube" })
        ));
        assert!(woken(
            CLEARED_EVENT,
            json!({ "sessionId": "s", "providers": [], "messages": [] })
        ));
        assert!(studio.live_chat_now().messages.is_empty());
        assert!(!studio.handle_live_chat_event("overlays.layout", &json!({})));
    }
}

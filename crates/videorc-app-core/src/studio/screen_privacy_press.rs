//! Hide screen and Show screen act in the order they were pressed, whoever
//! pressed: a button, the shortcut, a remote, an agent, or Follow around a
//! password manager.
//!
//! Each press runs on its own task, so without an order two quick ones could
//! reach the engine the other way round, and a toggle (which reads the state
//! first) could show the screen after a hide pressed while it was reading.
//! A press takes its [`ScreenPrivacyTurn`] as it happens, and sends when the
//! presses before it are sent. It never waits for their answers.

use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use videorc_protocol::{ScreenPrivacy, ScreenPrivacyReason};

use super::Studio;
use super::backend::StudioBackend;
use super::scene_on_stream::{SCREEN_HIDE_METHOD, SCREEN_PRIVACY_GET_METHOD, SCREEN_SHOW_METHOD};
use crate::client::{RpcError, codes};

/// What a press asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenPrivacyPress {
    Hide(ScreenPrivacyReason),
    Show,
    /// Whichever the screen is not when the turn comes. A state that does
    /// not read hides.
    Toggle,
    /// Show screen from a place that showed one hide and may be behind (the
    /// menu bar's open menu): ends only the hide of this generation. One
    /// made since, by anyone, stays.
    ShowGeneration(u64),
    /// Follow, once the password manager is gone: shows the screen only if
    /// it is still hidden for that reason. A hide the streamer pressed in
    /// the meantime stays.
    ShowAfterPasswordManager,
}

impl ScreenPrivacyPress {
    /// The streamer's own press: Hide screen, or Show screen.
    pub fn hidden(hide: bool) -> Self {
        if hide {
            Self::Hide(ScreenPrivacyReason::You)
        } else {
            Self::Show
        }
    }
}

/// The last press taken, for the next one to follow.
#[derive(Debug, Default)]
pub(super) struct ScreenPrivacyPresses {
    last: Mutex<Option<oneshot::Receiver<()>>>,
}

/// A press's place in the order. Dropped (the press is in the engine's queue,
/// or gave up), the next press goes.
#[derive(Debug)]
#[must_use = "take the turn as the press happens, then send with it"]
pub struct ScreenPrivacyTurn {
    before: Option<oneshot::Receiver<()>>,
    _sent: oneshot::Sender<()>,
}

impl<B: StudioBackend> Studio<B> {
    /// The press's place in the order. Call it where the press happens,
    /// before any task is spawned for it.
    pub fn screen_privacy_turn(&self) -> ScreenPrivacyTurn {
        let (sent, next) = oneshot::channel();
        let before = self
            .screen_privacy_presses
            .last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(next);
        ScreenPrivacyTurn {
            before,
            _sent: sent,
        }
    }

    /// Sends the press when its turn comes and answers what the engine said.
    pub async fn press_screen_privacy(
        &self,
        mut turn: ScreenPrivacyTurn,
        press: ScreenPrivacyPress,
    ) -> Result<Value, RpcError> {
        if let Some(before) = turn.before.take() {
            // Sent or given up, either way it is over.
            let _ = before.await;
        }
        let hide = match press {
            ScreenPrivacyPress::Hide(reason) => Some(reason),
            ScreenPrivacyPress::Show => None,
            ScreenPrivacyPress::Toggle => match self.read_screen_privacy().await {
                Ok((_, privacy)) if privacy.hidden => None,
                _ => Some(ScreenPrivacyReason::You),
            },
            ScreenPrivacyPress::ShowGeneration(generation) => {
                let (answer, privacy) = self.read_screen_privacy().await?;
                if !privacy.hidden || privacy.generation != generation {
                    return Ok(answer);
                }
                None
            }
            ScreenPrivacyPress::ShowAfterPasswordManager => {
                let (answer, privacy) = self.read_screen_privacy().await?;
                if !privacy.hidden || privacy.reason != Some(ScreenPrivacyReason::PasswordManager) {
                    return Ok(answer);
                }
                None
            }
        };
        let (method, params) = match hide {
            Some(reason) => (SCREEN_HIDE_METHOD, json!({ "reason": reason })),
            None => (SCREEN_SHOW_METHOD, Value::Null),
        };
        self.backend()
            .scene_request_with_turn(method, params, turn)
            .await
    }

    async fn read_screen_privacy(&self) -> Result<(Value, ScreenPrivacy), RpcError> {
        let answer = self
            .backend()
            .scene_request(SCREEN_PRIVACY_GET_METHOD, Value::Null)
            .await?;
        let privacy = serde_json::from_value(answer.clone()).map_err(|error| {
            RpcError::new(
                SCREEN_PRIVACY_GET_METHOD,
                codes::INVALID_RESPONSE,
                error.to_string(),
            )
        })?;
        Ok((answer, privacy))
    }
}

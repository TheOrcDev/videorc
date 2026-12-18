//! Starting Sidekick with the live chat (owner fix list item 13).
//!
//! Electron's Studio sends `cohost.start` whenever the live chat has a
//! session, Sidekick Live is on and Premium allows it, and again when the
//! cloud-AI consent flips or the backend reconnects (`use-studio.tsx`, the
//! "Start with the live-chat session" effect). The engine starts only on that
//! call. The GPUI app never sent it, so on the owner's stream of 17 Dec the
//! Stream Manager read "Starting…" for the whole show: the pane's starting
//! check (on, allowed, consented, live, engine off) held forever.
//!
//! This machine decides when to send the call and what the pane shows while
//! it waits. A start that neither answers nor shows a running engine within
//! [`START_TIMEOUT`] becomes a failure with a reason and a Retry, never
//! "Starting…" forever. Pure: the app sends the call and feeds the answers
//! and the pushed `cohost.state` back.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::buddy::CohostState;
use crate::client::RpcError;
use crate::user_error::{Failure, UserErrorContext, UserErrorKind, user_error_message};

/// The backend method.
pub const START_METHOD: &str = "cohost.start";

/// How long a start may wait for its answer and a running engine.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);

/// The failure's title on the pane's alert and the status pill.
pub const START_FAILED_TITLE: &str = "Sidekick couldn't start";
/// The status pill while a start failed.
pub const START_FAILED_LABEL: &str = "Couldn't start";
/// The alert's button.
pub const RETRY_LABEL: &str = "Retry";

pub const TIMED_OUT_REASON: &str = "Videorc's backend didn't answer within 20 seconds. Try again, or restart Videorc if it keeps happening.";
pub const PREMIUM_REASON: &str = "Sidekick Live needs Videorc Premium.";
pub const SESSION_CHANGED_REASON: &str =
    "The live chat changed while Sidekick was starting. Try again.";
const NOT_RUNNING_REASON: &str = "Sidekick answered but isn't reading this chat. Try again.";

const START_CONTEXT: UserErrorContext = UserErrorContext {
    action: "start",
    object: "Sidekick",
};

/// What decides whether Sidekick should be running.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartInputs {
    /// The backend is connected.
    pub connected: bool,
    /// The live chat's session (`liveChatSnapshot.sessionId`).
    pub chat_session: Option<String>,
    /// Sidekick Live (`cohost.settings.enabled`).
    pub enabled: bool,
    /// Premium (`liveCohostGate`).
    pub entitled: bool,
    /// Cloud-AI consent. Without it the engine still starts, paused with
    /// `consent-required`; a flip re-sends the call.
    pub consented: bool,
}

/// One wanted start: the chat session and the consent it starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartKey {
    pub session_id: String,
    pub consent: bool,
}

/// `cohost.start` to send now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartCall {
    pub attempt: u64,
    pub key: StartKey,
}

impl StartCall {
    /// The call's params (`CohostStartParams`).
    pub fn params(&self, stream_title: Option<&str>) -> Value {
        let mut params = json!({
            "sessionId": self.key.session_id,
            "consentToProcessChat": self.key.consent,
        });
        if let Some(title) = stream_title
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            params["streamTitle"] = Value::String(title.to_string());
        }
        params
    }
}

/// Where the start stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartPhase {
    /// Nothing wanted: off, locked, or no live chat.
    Idle,
    /// The call is out, or answered and the engine isn't reading yet.
    Starting {
        key: StartKey,
        attempt: u64,
        since: Instant,
    },
    /// The engine runs for this chat session. What it shows next is its own
    /// state's (paused, retrying, stopped); this machine is done.
    Running { key: StartKey },
    /// The call failed or timed out: the reason, and Retry.
    Failed {
        key: StartKey,
        attempt: u64,
        reason: String,
    },
}

/// What the pane shows for the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartPresence {
    /// Nothing of its own: the engine's state speaks.
    None,
    Starting,
    Failed {
        reason: String,
    },
}

/// The start's state machine.
#[derive(Debug, Clone)]
pub struct SidekickStart {
    phase: StartPhase,
    wanted: Option<StartKey>,
    attempt: u64,
}

impl Default for SidekickStart {
    fn default() -> Self {
        Self {
            phase: StartPhase::Idle,
            wanted: None,
            attempt: 0,
        }
    }
}

/// The start Electron's effect would send for these inputs.
pub fn wanted_start(inputs: &StartInputs) -> Option<StartKey> {
    let session_id = inputs
        .chat_session
        .as_deref()
        .map(str::trim)
        .filter(|session| !session.is_empty())?;
    (inputs.connected && inputs.enabled && inputs.entitled).then(|| StartKey {
        session_id: session_id.to_string(),
        consent: inputs.consented,
    })
}

fn running_for(state: &CohostState, key: &StartKey) -> bool {
    state.status != "off" && state.session_id.as_deref() == Some(key.session_id.as_str())
}

/// The reason a refused or broken call gives the streamer.
pub fn start_failure_reason(error: &RpcError) -> String {
    match error.code.as_str() {
        "premium-required" => return PREMIUM_REASON.to_string(),
        "cohost-session-mismatch" => return SESSION_CHANGED_REASON.to_string(),
        _ => {}
    }
    let copy = user_error_message(Failure::Rpc(error), Some(START_CONTEXT));
    match copy.kind {
        UserErrorKind::Unknown if !error.message.trim().is_empty() => {
            error.message.trim().to_string()
        }
        _ => copy.description,
    }
}

impl SidekickStart {
    pub fn phase(&self) -> &StartPhase {
        &self.phase
    }

    /// The inputs changed. Returns the call to send when the wanted start
    /// changed (a new chat session, a consent flip, Sidekick turned on, the
    /// backend back).
    pub fn update(&mut self, inputs: &StartInputs, now: Instant) -> Option<StartCall> {
        let wanted = wanted_start(inputs);
        if wanted == self.wanted {
            return None;
        }
        self.wanted = wanted.clone();
        match wanted {
            None => {
                self.phase = StartPhase::Idle;
                None
            }
            Some(key) => Some(self.send(key, now)),
        }
    }

    /// The backend reconnected: whatever ran is gone, so the next
    /// [`update`](Self::update) sends again (Electron's `wsStatus`
    /// dependency).
    pub fn reconnected(&mut self) {
        self.wanted = None;
        self.phase = StartPhase::Idle;
    }

    fn send(&mut self, key: StartKey, now: Instant) -> StartCall {
        self.attempt += 1;
        self.phase = StartPhase::Starting {
            key: key.clone(),
            attempt: self.attempt,
            since: now,
        };
        StartCall {
            attempt: self.attempt,
            key,
        }
    }

    /// Retry on the failure's alert: the same start, sent again.
    pub fn retry(&mut self, now: Instant) -> Option<StartCall> {
        let StartPhase::Failed { key, .. } = &self.phase else {
            return None;
        };
        if self.wanted.as_ref() != Some(key) {
            return None;
        }
        let key = key.clone();
        Some(self.send(key, now))
    }

    /// The call's answer. A late answer still counts: an attempt that timed
    /// out and then answered with a running engine is running.
    pub fn answered(&mut self, attempt: u64, answer: Result<&CohostState, &RpcError>) {
        let key = match &self.phase {
            StartPhase::Starting {
                key, attempt: sent, ..
            }
            | StartPhase::Failed {
                key, attempt: sent, ..
            } if *sent == attempt => key.clone(),
            _ => return,
        };
        let starting = matches!(self.phase, StartPhase::Starting { .. });
        match answer {
            Ok(state) if running_for(state, &key) => {
                self.phase = StartPhase::Running { key };
            }
            // Answered with the engine off for this chat: say so rather than
            // wait for a push that won't come.
            Ok(_) if starting => {
                self.phase = StartPhase::Failed {
                    key,
                    attempt,
                    reason: NOT_RUNNING_REASON.to_string(),
                };
            }
            Ok(_) => {}
            // Sidekick Live turned off while the call was out: nothing to say.
            Err(error) if error.code == "cohost-disabled" => {
                self.phase = StartPhase::Idle;
            }
            Err(error) if starting => {
                self.phase = StartPhase::Failed {
                    key,
                    attempt,
                    reason: start_failure_reason(error),
                };
            }
            Err(_) => {}
        }
    }

    /// A pushed `cohost.state`: the engine reading this chat ends the wait
    /// (and clears a failure: a start from elsewhere, or a late one, won).
    pub fn observe(&mut self, state: &CohostState) {
        let key = match &self.phase {
            StartPhase::Starting { key, .. } | StartPhase::Failed { key, .. } => key,
            _ => return,
        };
        if running_for(state, key) {
            self.phase = StartPhase::Running { key: key.clone() };
        }
    }

    /// When the wait runs out, while one runs.
    pub fn deadline(&self) -> Option<Instant> {
        match &self.phase {
            StartPhase::Starting { since, .. } => Some(*since + START_TIMEOUT),
            _ => None,
        }
    }

    /// The clock: a start still waiting at its deadline fails. True when it
    /// changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let StartPhase::Starting {
            key,
            attempt,
            since,
        } = &self.phase
        else {
            return false;
        };
        if now.duration_since(*since) < START_TIMEOUT {
            return false;
        }
        self.phase = StartPhase::Failed {
            key: key.clone(),
            attempt: *attempt,
            reason: TIMED_OUT_REASON.to_string(),
        };
        true
    }

    pub fn presence(&self) -> StartPresence {
        match &self.phase {
            StartPhase::Starting { .. } => StartPresence::Starting,
            StartPhase::Failed { reason, .. } => StartPresence::Failed {
                reason: reason.clone(),
            },
            StartPhase::Idle | StartPhase::Running { .. } => StartPresence::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(session: &str) -> StartInputs {
        StartInputs {
            connected: true,
            chat_session: Some(session.to_string()),
            enabled: true,
            entitled: true,
            consented: true,
        }
    }

    fn state(session: &str, status: &str) -> CohostState {
        CohostState {
            session_id: Some(session.to_string()),
            status: status.to_string(),
            ..CohostState::default()
        }
    }

    fn rpc(code: &str, message: &str) -> RpcError {
        RpcError::new(START_METHOD, code, message)
    }

    /// The owner's stream: live chat, Sidekick Live on, Premium, consent.
    /// The app must send the start the engine waits for.
    #[test]
    fn going_live_with_sidekick_on_sends_the_start() {
        let mut start = SidekickStart::default();
        let now = Instant::now();
        let call = start.update(&live("chat-1"), now).expect("a start");
        assert_eq!(call.key.session_id, "chat-1");
        assert!(call.key.consent);
        assert_eq!(
            call.params(Some(" My show ")),
            json!({
                "sessionId": "chat-1",
                "consentToProcessChat": true,
                "streamTitle": "My show",
            })
        );
        assert_eq!(start.presence(), StartPresence::Starting);
        // The same inputs again send nothing.
        assert_eq!(start.update(&live("chat-1"), now), None);
    }

    #[test]
    fn nothing_starts_off_locked_disconnected_or_without_chat() {
        for inputs in [
            StartInputs {
                enabled: false,
                ..live("chat-1")
            },
            StartInputs {
                entitled: false,
                ..live("chat-1")
            },
            StartInputs {
                connected: false,
                ..live("chat-1")
            },
            StartInputs {
                chat_session: None,
                ..live("chat-1")
            },
            StartInputs {
                chat_session: Some("  ".into()),
                ..live("chat-1")
            },
        ] {
            let mut start = SidekickStart::default();
            assert_eq!(start.update(&inputs, Instant::now()), None, "{inputs:?}");
            assert_eq!(start.presence(), StartPresence::None);
        }
    }

    /// Without consent the engine still starts (it pauses itself with
    /// `consent-required`), and a consent flip re-sends, as Electron does.
    #[test]
    fn a_consent_flip_sends_again() {
        let mut start = SidekickStart::default();
        let now = Instant::now();
        let first = start
            .update(
                &StartInputs {
                    consented: false,
                    ..live("chat-1")
                },
                now,
            )
            .expect("a start without consent");
        assert!(!first.key.consent);
        let second = start.update(&live("chat-1"), now).expect("a re-send");
        assert!(second.key.consent);
        assert!(second.attempt > first.attempt);
    }

    #[test]
    fn the_answer_or_a_pushed_state_ends_the_wait() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.answered(call.attempt, Ok(&state("chat-1", "listening")));
        assert_eq!(start.presence(), StartPresence::None);
        assert!(matches!(start.phase(), StartPhase::Running { .. }));

        let mut start = SidekickStart::default();
        start.update(&live("chat-1"), now).unwrap();
        // Another chat's state never ends this wait.
        start.observe(&state("chat-0", "listening"));
        assert_eq!(start.presence(), StartPresence::Starting);
        // Paused (consent, quota) is running too: the engine says why.
        start.observe(&state("chat-1", "paused"));
        assert!(matches!(start.phase(), StartPhase::Running { .. }));
    }

    /// The stuck start: no answer and no state within the timeout fails with
    /// a reason, never "Starting…" forever; Retry sends it again.
    #[test]
    fn a_start_with_no_answer_times_out_and_retries() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        assert_eq!(start.deadline(), Some(now + START_TIMEOUT));
        assert!(!start.tick(now + START_TIMEOUT - Duration::from_millis(1)));
        assert_eq!(start.presence(), StartPresence::Starting);
        assert!(start.tick(now + START_TIMEOUT));
        assert_eq!(
            start.presence(),
            StartPresence::Failed {
                reason: TIMED_OUT_REASON.to_string()
            }
        );
        assert_eq!(start.deadline(), None);
        assert!(!start.tick(now + START_TIMEOUT * 2));

        let later = now + START_TIMEOUT * 2;
        let retry = start.retry(later).expect("Retry sends again");
        assert_eq!(retry.key, call.key);
        assert!(retry.attempt > call.attempt);
        assert_eq!(start.presence(), StartPresence::Starting);
        assert_eq!(start.deadline(), Some(later + START_TIMEOUT));
        // The first attempt's late answer no longer decides anything.
        start.answered(call.attempt, Err(&rpc("cohost-session-mismatch", "x")));
        assert_eq!(start.presence(), StartPresence::Starting);
        start.answered(retry.attempt, Ok(&state("chat-1", "listening")));
        assert!(matches!(start.phase(), StartPhase::Running { .. }));
    }

    #[test]
    fn a_late_answer_after_the_timeout_still_starts() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.tick(now + START_TIMEOUT);
        start.answered(call.attempt, Ok(&state("chat-1", "listening")));
        assert!(matches!(start.phase(), StartPhase::Running { .. }));
        // A failure after the timeout keeps the timeout's reason.
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.tick(now + START_TIMEOUT);
        start.answered(call.attempt, Err(&rpc("internal", "boom")));
        assert_eq!(
            start.presence(),
            StartPresence::Failed {
                reason: TIMED_OUT_REASON.to_string()
            }
        );
    }

    #[test]
    fn a_refused_start_says_why() {
        let now = Instant::now();
        for (error, reason) in [
            (rpc("premium-required", "Premium"), PREMIUM_REASON),
            (
                rpc("cohost-session-mismatch", "mismatch"),
                SESSION_CHANGED_REASON,
            ),
            (
                rpc(
                    "cohost-settings-storage-failed",
                    "The profile is read-only.",
                ),
                "The profile is read-only.",
            ),
        ] {
            let mut start = SidekickStart::default();
            let call = start.update(&live("chat-1"), now).unwrap();
            start.answered(call.attempt, Err(&error));
            assert_eq!(
                start.presence(),
                StartPresence::Failed {
                    reason: reason.to_string()
                },
                "{error:?}"
            );
            assert!(start.retry(now).is_some());
        }
        // Answered with the engine still off for this chat.
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.answered(call.attempt, Ok(&state("chat-1", "off")));
        assert!(matches!(start.presence(), StartPresence::Failed { .. }));
    }

    #[test]
    fn turning_sidekick_off_mid_start_is_not_a_failure() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.answered(call.attempt, Err(&rpc("cohost-disabled", "off")));
        assert_eq!(start.presence(), StartPresence::None);
        let mut start = SidekickStart::default();
        start.update(&live("chat-1"), now).unwrap();
        let off = StartInputs {
            enabled: false,
            ..live("chat-1")
        };
        assert_eq!(start.update(&off, now), None);
        assert_eq!(start.presence(), StartPresence::None);
        assert_eq!(start.retry(now), None);
    }

    /// A pushed state that shows the engine reading this chat clears a
    /// failure (a late start won, or a remote started it).
    #[test]
    fn a_running_engine_clears_a_failure() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        start.update(&live("chat-1"), now).unwrap();
        start.tick(now + START_TIMEOUT);
        start.observe(&state("chat-1", "listening"));
        assert_eq!(start.presence(), StartPresence::None);
    }

    /// A reconnect (the backend restarted) and a new chat session each send
    /// a fresh start.
    #[test]
    fn a_reconnect_or_a_new_chat_sends_again() {
        let now = Instant::now();
        let mut start = SidekickStart::default();
        let call = start.update(&live("chat-1"), now).unwrap();
        start.answered(call.attempt, Ok(&state("chat-1", "listening")));
        start.reconnected();
        assert!(start.update(&live("chat-1"), now).is_some());
        let next = start.update(&live("chat-2"), now).expect("new chat");
        assert_eq!(next.key.session_id, "chat-2");
    }
}

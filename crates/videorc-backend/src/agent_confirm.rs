//! Ask first (plan 266 D2): a call that changes what the public sees, costs
//! something or can't be undone waits for the streamer's Allow in Videorc.
//!
//! The backend admits the call (sets, app, schema, rate), then emits
//! `agent.confirm` to the GPUI Studio, which shows a card naming the agent
//! and the action with Allow and Deny. The Studio answers with
//! `agent.confirm.answer` (renderer-only). The call waits up to
//! [`CONFIRM_TIMEOUT`]; Deny or no answer is a refusal (`denied`,
//! `no-answer`). Stop and Remove close every open card of the agents they
//! cut. Every card that closes, for any reason, is announced with
//! `agent.confirm.closed` so the Studio takes it down.
//!
//! The card never rides the Studio's FIFO intent lane: a card waiting a
//! minute must not hold up the next `switch_scene`. With no GPUI Studio
//! attached the call is refused at once and never runs (STOP rule: an ask
//! tool never runs without a card).

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::agent_call::codes;
use crate::agent_registry::AgentIdentity;
use crate::agent_tools::{AgentApp, AgentTool};
use crate::state::AppState;

/// Plan 266 R6: how long a card waits for the streamer. Under a 60 s client
/// timeout, so `no-answer` reaches the agent before its app gives up; the
/// bridge waits for card plus run on tools that can ask.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(45);

pub const OPEN_VIDEORC_TO_CONFIRM: &str = "Open Videorc to confirm: this needs the streamer's OK in the Studio, and the Studio isn't open.";
pub const CANT_ASK_IN_THIS_APP: &str = "This copy of Videorc can't ask the streamer first. Ask them to turn off Ask first for this agent in Settings, Remote, Agents, or to use the Videorc app on Mac or Linux.";
pub const NO_ANSWER: &str = "The streamer didn't answer in Videorc in time, so that didn't run.";
pub const CANCELLED: &str = "Agents were stopped in Videorc, so that never ran.";

pub const DENIED: &str = "The streamer said no in Videorc, so that didn't run.";

/// The answer an open card got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAnswer {
    Allow,
    Deny,
}

/// One open card, waiting in `AgentMcpRuntime::confirms`.
#[derive(Debug)]
pub struct PendingConfirm {
    pub agent_id: String,
    pub sender: tokio::sync::oneshot::Sender<ConfirmAnswer>,
}

/// Open cards by id, and the test override for the wait.
#[derive(Debug, Default)]
pub struct ConfirmBook {
    pub open: HashMap<String, PendingConfirm>,
    pub next: u64,
    /// Tests shorten the minute; `None` is [`CONFIRM_TIMEOUT`].
    pub wait_override: Option<Duration>,
}

/// Why a call that asks did not run, with its stable code (D8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRefusal {
    pub code: &'static str,
    pub sentence: &'static str,
}

/// `agent.confirm.answer`'s params.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmAnswerParams {
    pub confirm_id: String,
    pub allow: bool,
}

/// Ask the streamer, then wait. `Ok(())` once they allowed it.
pub async fn ask_streamer(
    state: &AppState,
    agent: &AgentIdentity,
    tool: &AgentTool,
    arguments: &serde_json::Value,
) -> Result<(), ConfirmRefusal> {
    match state.agents.studio_app() {
        None => {
            return Err(ConfirmRefusal {
                code: codes::STUDIO_CLOSED,
                sentence: OPEN_VIDEORC_TO_CONFIRM,
            });
        }
        Some(AgentApp::Electron) => {
            return Err(ConfirmRefusal {
                code: codes::NOT_IN_THIS_APP,
                sentence: CANT_ASK_IN_THIS_APP,
            });
        }
        Some(AgentApp::Gpui) => {}
    }
    let sentence = tool
        .fill_ask(&agent.name, arguments)
        .unwrap_or_else(|| format!("{} wants to use {}.", agent.name, tool.title));
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let (confirm_id, wait) = {
        let mut runtime = state.agents.lock();
        let book = &mut runtime.confirms;
        book.next += 1;
        let confirm_id = format!("ac-{}", book.next);
        book.open.insert(
            confirm_id.clone(),
            PendingConfirm {
                agent_id: agent.id.clone(),
                sender,
            },
        );
        (confirm_id, book.wait_override.unwrap_or(CONFIRM_TIMEOUT))
    };
    let deadline_at =
        chrono::Utc::now().timestamp_millis() + i64::try_from(wait.as_millis()).unwrap_or(0);
    state.emit_event(
        "agent.confirm",
        json!({
            "confirmId": confirm_id,
            "agentId": agent.id,
            "agentName": agent.name,
            "tool": tool.name,
            "toolTitle": tool.title,
            "sentence": sentence,
            "deadlineAt": deadline_at,
        }),
    );
    let answer = tokio::time::timeout(wait, receiver).await;
    // Whatever ended it, the card goes. An answered card is already out of
    // the book; a timed-out one is taken out here.
    state.agents.lock().confirms.open.remove(&confirm_id);
    state.emit_event(
        "agent.confirm.closed",
        json!({ "confirmIds": [confirm_id] }),
    );
    match answer {
        Ok(Ok(ConfirmAnswer::Allow)) => Ok(()),
        Ok(Ok(ConfirmAnswer::Deny)) => Err(ConfirmRefusal {
            code: codes::DENIED,
            sentence: DENIED,
        }),
        // The sender went: Stop or Remove closed the card.
        Ok(Err(_)) => Err(ConfirmRefusal {
            code: codes::DENIED,
            sentence: CANCELLED,
        }),
        Err(_) => Err(ConfirmRefusal {
            code: codes::NO_ANSWER,
            sentence: NO_ANSWER,
        }),
    }
}

/// `agent.confirm.answer` (renderer-only): the streamer pressed Allow or
/// Deny. True when a waiting call took it; a late or unknown id is ignored.
pub fn answer(state: &AppState, params: ConfirmAnswerParams) -> bool {
    let pending = state.agents.lock().confirms.open.remove(&params.confirm_id);
    let Some(pending) = pending else {
        return false;
    };
    let answer = if params.allow {
        ConfirmAnswer::Allow
    } else {
        ConfirmAnswer::Deny
    };
    pending.sender.send(answer).is_ok()
}

/// Stop (every agent's but Sidekick's, which never asks here) or Remove
/// (one agent's): its open cards close and their calls are refused.
pub fn close_for(state: &AppState, agent_id: Option<&str>) {
    let closed: Vec<String> = {
        let mut runtime = state.agents.lock();
        let ids: Vec<String> = runtime
            .confirms
            .open
            .iter()
            .filter(|(_, pending)| agent_id.is_none_or(|id| pending.agent_id == id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            // Dropping the sender refuses the waiting call (CANCELLED).
            runtime.confirms.open.remove(id);
        }
        ids
    };
    if !closed.is_empty() {
        state.emit_event("agent.confirm.closed", json!({ "confirmIds": closed }));
    }
}

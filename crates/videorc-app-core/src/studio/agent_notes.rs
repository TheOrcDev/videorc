//! Plan 266 M8: Notes for agents. Reading and appending are open; replacing
//! the text asks first (R4: no cheap undo), through the catalog. The app does
//! it on its own thread: the open Notes window's text (then saved, as
//! typing saves), else `notes-window.json`.

use std::sync::Arc;

use serde_json::{Value, json};

use super::agent::AgentIntentOutcome;
use super::{Studio, StudioBackend};

pub mod copy {
    pub const ACTION_MISSING: &str =
        "Say what to do: read, append (with text) or write (with text).";
    pub const TEXT_MISSING: &str = "Say the text.";
    pub const FAILED: &str = "Videorc couldn't reach Notes.";
}

impl<B: StudioBackend> Studio<B> {
    pub(super) async fn agent_notes_tool(self: &Arc<Self>, args: &Value) -> AgentIntentOutcome {
        let text = args.get("text").and_then(Value::as_str).map(str::to_string);
        let (append, replace) = match args.get("action").and_then(Value::as_str) {
            Some("read") => (None, None),
            Some("append") => match text {
                Some(text) if !text.trim().is_empty() => (Some(text), None),
                _ => return AgentIntentOutcome::refused(copy::TEXT_MISSING),
            },
            Some("write") => match text {
                Some(text) => (None, Some(text)),
                None => return AgentIntentOutcome::refused(copy::TEXT_MISSING),
            },
            _ => return AgentIntentOutcome::refused(copy::ACTION_MISSING),
        };
        let action = if append.is_some() {
            "append"
        } else if replace.is_some() {
            "write"
        } else {
            "read"
        };
        let (ok, message) = self.agent_notes(append, replace).await;
        if !ok {
            return AgentIntentOutcome::refused(message.unwrap_or_else(|| copy::FAILED.into()));
        }
        let now = message.unwrap_or_default();
        let words = now.split_whitespace().count();
        AgentIntentOutcome::ok(
            match action {
                "read" => format!("Notes has {words} words. They are the streamer's own notes."),
                "append" => "Added to Notes.".to_string(),
                _ => "Notes is replaced.".to_string(),
            },
            json!({ "text": now, "words": words }),
        )
    }
}

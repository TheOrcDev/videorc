//! Plan 266 M7: before and around the show. Chat commands through the same
//! functions the Chat commands page calls (`chat_commands::list`, `save`,
//! `delete`, `set_list_enabled`). Saving a reply asks under the switch (a
//! reply is posted publicly, as the streamer, each time a viewer types the
//! command: R3); deleting one always asks.

use serde_json::{Value, json};

use crate::agent_call::{ToolOutcome, codes};
use crate::agent_registry::AgentIdentity;
use crate::chat_commands::{ChatCommand, ChatCommandSaveParams, ChatCommandsState};
use crate::state::AppState;

pub mod copy {
    pub const NO_COMMAND: &str =
        "There's no chat command by that name. Call manage_chat_commands with action list.";
    pub const SAVE_NEEDS: &str = "Say the command and its reply.";
    pub const FAILED: &str = "Videorc couldn't save the chat commands.";
}

fn command_projection(command: &ChatCommand) -> Value {
    json!({
        "id": command.id,
        "command": format!("!{}", command.name),
        "description": command.description,
        "reply": command.reply,
        "enabled": command.enabled,
    })
}

fn state_projection(state: &ChatCommandsState) -> Value {
    json!({
        "commands": state.commands.iter().map(command_projection).collect::<Vec<_>>(),
        "listEnabled": state.list_enabled,
    })
}

fn find<'a>(state: &'a ChatCommandsState, name: &str) -> Option<&'a ChatCommand> {
    let wanted = crate::chat_commands::normalize_name(name);
    state.commands.iter().find(|command| command.name == wanted)
}

/// `manage_chat_commands`: list, save (add or change), delete, and turn the
/// built-in `!commands` list on or off.
pub async fn manage_chat_commands(
    state: &AppState,
    _agent: &AgentIdentity,
    args: Value,
) -> ToolOutcome {
    let current = match crate::chat_commands::list(state) {
        Ok(current) => current,
        Err(_) => return ToolOutcome::failed(copy::FAILED),
    };
    let name = args
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let answer = |next: anyhow::Result<ChatCommandsState>, said: String| match next {
        Ok(next) => ToolOutcome::ok(said, Some(state_projection(&next))),
        Err(error) => ToolOutcome::refused_with(codes::INVALID, error.to_string()),
    };
    match args.get("action").and_then(Value::as_str).unwrap_or("list") {
        "save" => {
            let reply = args
                .get("reply")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if name.trim().is_empty() || reply.trim().is_empty() {
                return ToolOutcome::refused_with(codes::INVALID, copy::SAVE_NEEDS);
            }
            let existing = find(&current, name);
            let params = ChatCommandSaveParams {
                id: existing.map(|command| command.id.clone()),
                name: name.to_string(),
                description: args
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| existing.map(|command| command.description.clone()))
                    .unwrap_or_default(),
                reply: reply.to_string(),
                enabled: args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .or_else(|| existing.map(|command| command.enabled))
                    .unwrap_or(true),
            };
            let normalized = crate::chat_commands::normalize_name(name);
            answer(
                crate::chat_commands::save(state, &params),
                format!("Saved !{normalized}. A viewer who types it gets the reply."),
            )
        }
        "delete" => {
            let Some(command) = find(&current, name) else {
                return ToolOutcome::refused_with(codes::NOT_FOUND, copy::NO_COMMAND);
            };
            let said = format!("Deleted !{}.", command.name);
            answer(crate::chat_commands::delete(state, &command.id), said)
        }
        "list-on" => answer(
            crate::chat_commands::set_list_enabled(state, true),
            "!commands lists the commands in chat.".to_string(),
        ),
        "list-off" => answer(
            crate::chat_commands::set_list_enabled(state, false),
            "!commands is off.".to_string(),
        ),
        _ => {
            let count = current.commands.len();
            ToolOutcome::ok(
                match count {
                    0 => "No chat commands yet.".to_string(),
                    1 => "1 chat command.".to_string(),
                    count => format!("{count} chat commands."),
                },
                Some(state_projection(&current)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::test_support::{connect_agent, test_state};

    #[tokio::test]
    async fn an_agent_saves_lists_and_deletes_a_chat_command() {
        let state = test_state();
        let (agent, _) = connect_agent(&state, "Cursor");
        let saved = manage_chat_commands(
            &state,
            &agent,
            json!({ "action": "save", "command": "!Discord", "reply": "Join us: discord.gg/videorc" }),
        )
        .await;
        assert_eq!(
            saved.outcome,
            crate::storage::AgentActivityOutcome::Ok,
            "{}",
            saved.text
        );
        let listed = manage_chat_commands(&state, &agent, json!({ "action": "list" })).await;
        let commands = listed.structured.unwrap()["commands"].clone();
        assert_eq!(commands[0]["command"], "!discord");
        assert_eq!(commands[0]["reply"], "Join us: discord.gg/videorc");
        let missing = manage_chat_commands(
            &state,
            &agent,
            json!({ "action": "delete", "command": "nope" }),
        )
        .await;
        assert_eq!(missing.text, copy::NO_COMMAND);
        let deleted = manage_chat_commands(
            &state,
            &agent,
            json!({ "action": "delete", "command": "discord" }),
        )
        .await;
        assert_eq!(deleted.text, "Deleted !discord.");
        let empty =
            manage_chat_commands(&state, &agent, json!({ "action": "save", "command": "x" })).await;
        assert_eq!(empty.text, copy::SAVE_NEEDS);
    }
}

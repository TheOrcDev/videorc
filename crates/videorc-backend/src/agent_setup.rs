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
    pub const ANNOUNCE_EMPTY: &str = "Say what to change for Discord: on, ping or branding.";
    pub const REPORT_EMPTY: &str = "Say what to change: email, history or sendLast.";
    pub const SRT_EMPTY: &str = "Say what to change: on, port or renewPassphrase.";
    pub const SRT_FAILED: &str = "Videorc couldn't change the SRT Camera.";
    pub const SRT_UNSUPPORTED: &str = "The SRT Camera isn't in this copy of Videorc.";
    pub const ALERTS_EMPTY: &str =
        "Say what to change: checks, micMutedAfterSeconds, systemNotifications or phonePush.";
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

/// `set_alerts`: the stream watchdog's settings, as Settings shows them:
/// each check on or off, how long a muted microphone waits, system
/// notifications and phone pushes. "AI reads chat" stays the streamer's
/// (it sends chat to Cloud AI).
pub async fn set_alerts(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let checks = args.get("checks").and_then(Value::as_object).map(|checks| {
        checks
            .iter()
            .filter_map(|(id, on)| {
                on.as_bool().map(|enabled| {
                    (
                        id.clone(),
                        crate::watchdog::settings::CheckSetting { enabled },
                    )
                })
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    });
    let patch = crate::watchdog::settings::WatchdogSettingsPatch {
        checks,
        mic_muted_after_seconds: args
            .get("micMutedAfterSeconds")
            .and_then(Value::as_u64)
            .map(|seconds| seconds as u32),
        system_notifications: args.get("systemNotifications").and_then(Value::as_bool),
        phone_push: args.get("phonePush").and_then(Value::as_bool),
        ai_chat_read: None,
    };
    if patch.checks.is_none()
        && patch.mic_muted_after_seconds.is_none()
        && patch.system_notifications.is_none()
        && patch.phone_push.is_none()
    {
        return ToolOutcome::refused_with(codes::INVALID, copy::ALERTS_EMPTY);
    }
    match crate::watchdog::set_settings(state, patch) {
        Ok(settings) => {
            let checks: serde_json::Map<String, Value> = settings
                .checks
                .iter()
                .map(|(id, setting)| (id.clone(), json!(setting.enabled)))
                .collect();
            ToolOutcome::ok(
                "The watchdog's settings are saved.",
                Some(json!({
                    "checks": checks,
                    "micMutedAfterSeconds": settings.mic_muted_after_seconds,
                    "systemNotifications": settings.system_notifications,
                    "phonePush": settings.phone_push,
                })),
            )
        }
        Err(sentence) => ToolOutcome::refused_with(codes::INVALID, sentence),
    }
}

/// Plan 266 M5: the SRT Camera (always asks first). On or off, its port,
/// or a new passphrase, through the SRT Camera setting's own functions.
/// The answer never carries the passphrase or an address (STOP rule).
pub async fn set_srt_camera(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let vault = crate::srt_camera::settings::SecretStoreVault;
    let enabled = args.get("on").and_then(Value::as_bool);
    let port = args
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok());
    let renew = args.get("renewPassphrase").and_then(Value::as_bool) == Some(true);
    if enabled.is_none() && port.is_none() && !renew {
        return ToolOutcome::refused_with(codes::INVALID, copy::SRT_EMPTY);
    }
    let mut srt = None;
    if enabled.is_some() || port.is_some() {
        let params = videorc_protocol::SrtInputSetParams {
            enabled,
            port,
            connection: None,
        };
        match crate::srt_camera::apply(&state.database, &vault, &params) {
            Ok(next) => srt = Some(next),
            Err(error) => return ToolOutcome::refused_with(codes::INVALID, error.to_string()),
        }
    }
    if renew {
        match crate::srt_camera::renew(&state.database, &vault) {
            Ok(next) => srt = Some(next),
            Err(error) => return ToolOutcome::refused(error.to_string()),
        }
    }
    let Some(srt) = srt else {
        return ToolOutcome::failed(copy::SRT_FAILED);
    };
    if !srt.supported {
        return ToolOutcome::refused_with(codes::NOT_IN_THIS_APP, copy::SRT_UNSUPPORTED);
    }
    ToolOutcome::ok(
        format!(
            "The SRT Camera is {}{}.{}",
            if srt.enabled { "on, port " } else { "off" },
            if srt.enabled {
                srt.port.to_string()
            } else {
                String::new()
            },
            if renew {
                " It has a new passphrase: the phone app needs the new line from Videorc."
            } else {
                ""
            }
        ),
        Some(json!({
            "on": srt.enabled,
            "port": srt.port,
            "status": srt.status,
            "passphraseRenewed": renew,
        })),
    )
}

/// Plan 266 M7: Discord's go-live post settings, as Settings sets them:
/// on or off, the ping (none, @here, @everyone: a ping asks under the
/// switch, R3) and the Videorc branding. The webhook stays the streamer's
/// (a secret); the test post stays the streamer's button.
pub async fn set_announcements(
    state: &AppState,
    _agent: &AgentIdentity,
    args: Value,
) -> ToolOutcome {
    let discord = args.get("discord").and_then(Value::as_object);
    let enabled = discord.and_then(|d| d.get("on")).and_then(Value::as_bool);
    let ping = discord
        .and_then(|d| d.get("ping"))
        .and_then(|ping| serde_json::from_value(ping.clone()).ok());
    let branding = discord
        .and_then(|d| d.get("branding"))
        .and_then(Value::as_bool);
    if enabled.is_none() && ping.is_none() && branding.is_none() {
        return ToolOutcome::refused_with(codes::INVALID, copy::ANNOUNCE_EMPTY);
    }
    let params = crate::discord_announce::UpdateParams {
        enabled,
        ping,
        branding,
        ..Default::default()
    };
    match crate::discord_announce::update(state, params).await {
        Ok(snapshot) => ToolOutcome::ok(
            "Discord's go-live post settings are saved.",
            Some(json!({
                "discord": {
                    "on": snapshot.enabled,
                    "ping": snapshot.ping,
                    "branding": snapshot.branding,
                    "webhooks": snapshot.webhooks.len(),
                }
            })),
        ),
        Err(error) => ToolOutcome::refused(error.message),
    }
}

/// Plan 266 M7: the stream report email: on or off (to the account's own
/// address, which the answer never names), the history, and "Send the last
/// one" (always asks).
pub async fn set_stream_report(
    state: &AppState,
    _agent: &AgentIdentity,
    args: Value,
) -> ToolOutcome {
    let email = args.get("email").and_then(Value::as_bool);
    let history = args.get("history").and_then(Value::as_bool);
    let send_last = args.get("sendLast").and_then(Value::as_bool) == Some(true);
    if email.is_none() && history.is_none() && !send_last {
        return ToolOutcome::refused_with(codes::INVALID, copy::REPORT_EMPTY);
    }
    if let Some(on) = email
        && let Err(error) = crate::stream_report_email::set_enabled(state, on).await
    {
        return ToolOutcome::refused_with(codes::NEEDS_STREAMER, error.to_string());
    }
    if let Some(on) = history
        && let Err(error) = crate::stream_report_email::set_history(state, on).await
    {
        return ToolOutcome::refused_with(codes::NEEDS_STREAMER, error.to_string());
    }
    let mut sent = Value::Null;
    if send_last {
        let result = crate::stream_report_email::send_last(state).await;
        sent = serde_json::to_value(result.status).unwrap_or(Value::Null);
    }
    let now = crate::stream_report_email::current_state(state).await;
    ToolOutcome::ok(
        "The stream report settings are saved.",
        Some(json!({
            "email": now.enabled,
            "history": now.history,
            "signedIn": now.signed_in,
            "sent": sent,
        })),
    )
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
            json!({
                "action": "save",
                "command": "!Discord",
                "reply": "Join us: discord.gg/videorc",
                "description": "Our Discord"
            }),
        )
        .await;
        assert_eq!(
            saved.outcome,
            crate::storage::AgentActivityOutcome::Ok,
            "{}",
            saved.text
        );
        // The page's own rule: a new command needs a description.
        let undescribed = manage_chat_commands(
            &state,
            &agent,
            json!({ "action": "save", "command": "!yt", "reply": "youtube.com/@videorc" }),
        )
        .await;
        assert_eq!(undescribed.text, "Add a short description.");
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

    #[tokio::test]
    async fn set_alerts_turns_a_check_off_and_reads_it_back() {
        let state = test_state();
        let (agent, _) = connect_agent(&state, "Cursor");
        let outcome = set_alerts(&state, &agent, json!({ "checks": { "brb-long": false } })).await;
        assert_eq!(
            outcome.outcome,
            crate::storage::AgentActivityOutcome::Ok,
            "{}",
            outcome.text
        );
        assert_eq!(outcome.structured.unwrap()["checks"]["brb-long"], false);
        assert!(
            !crate::watchdog::get_settings(&state)
                .enabled(crate::watchdog::alerts::WatchdogCheck::BrbLong)
        );
        let empty = set_alerts(&state, &agent, json!({})).await;
        assert_eq!(empty.text, copy::ALERTS_EMPTY);
    }

    #[tokio::test]
    async fn set_srt_camera_says_what_it_needs_and_never_answers_the_passphrase() {
        let state = test_state();
        let (agent, _) = connect_agent(&state, "Cursor");
        let empty = set_srt_camera(&state, &agent, json!({})).await;
        assert_eq!(empty.text, copy::SRT_EMPTY);
        let outcome = set_srt_camera(&state, &agent, json!({ "on": false })).await;
        if let Some(structured) = outcome.structured {
            let text = structured.to_string();
            assert!(!text.contains("passphrase\":\""), "{text}");
            assert!(structured.get("passphrase").is_none());
            assert!(structured.get("address").is_none());
        }
    }
}

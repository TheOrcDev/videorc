//! Settings → Remote → Agents and Connect an agent… (plan 220 S3.11c):
//! `components/settings/agents-section.tsx`, `connect-agent-dialog.tsx`,
//! `lib/agents-view.ts`, `lib/agent-connect-lines.ts` and
//! `shared/agent-config-entry.ts`, as values the app shows.
//!
//! The backend runs the agents (`agents.status`, `.enable`, `.disable`,
//! `.create`, `.remove`, `agents.activity.list` and the `agents.status` and
//! `agents.activity` events). "Add to …" writes the app's own config file;
//! in Electron main does it (`main/agent-config-install.ts`, with the
//! bridge's `prepareBridge`), and the GPUI app's desktop layer will (plan 260
//! S2.6a), from the same entry ([`connect_line`] and
//! `protocol-fixtures/agent-config-entries.json`). The token an agent gets lives
//! only in the dialog, once: never in a store, drawn masked until Show
//! token, since Settings may be on stream.

use std::sync::OnceLock;

use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::Value;

/// The page's and the dialog's words.
pub mod copy {
    pub const AGENTS: &str = "Agents";
    /// `AGENTS_SWITCH_LABEL`.
    pub const SWITCH_LABEL: &str = "Let AI agents control Videorc";
    /// `AGENTS_HELP`.
    pub const HELP: &str = "Agents on this computer can run everything in Videorc: scenes, sounds, recording, going live, chat and your Library.";
    /// `AGENTS_OFF_HINT`.
    pub const OFF_HINT: &str =
        "Turn this on, then connect Claude, Cursor, Codex or another AI app on this computer.";
    pub const OFF_WITH_AGENTS: &str =
        "Agents is off. Your agents connect again when you turn it on.";
    /// `AGENTS_PORTS_BUSY`.
    pub const PORTS_BUSY: &str = "Ports 7440 to 7449 are all in use, so agents can't reach Videorc. Quit the app using them, then turn this off and on again.";
    /// `AGENTS_BIND_FAILED`.
    pub const BIND_FAILED: &str = "Videorc couldn't open a port for agents, so they can't reach it. Turn this off and on again, or restart Videorc.";
    /// `AGENT_BRIDGE_MISSING`.
    pub const BRIDGE_MISSING: &str = "This copy of Videorc is missing its agent bridge, so agents can't connect. Reinstall Videorc, then try again.";
    /// `CONNECT_AGENT_COMMAND`.
    pub const CONNECT_COMMAND: &str = "Connect an agent…";
    pub const AGENT_APPS: &str = "Agent apps";
    pub const YOUR_AGENTS: &str = "Your agents";
    pub const ACTIVITY: &str = "Activity";
    pub const ALL_AGENTS: &str = "All agents";
    pub const ACTIVITY_FROM: &str = "Activity from";
    pub const AGENT_ACTIVITY: &str = "Agent activity";
    pub const NO_ACTIONS: &str = "No actions yet.";
    pub const LOADING_ACTIVITY: &str = "Loading activity…";
    pub const CONNECTED: &str = "Connected";
    pub const REMOVE_MENU: &str = "Remove…";
    pub const REMOVE_CONFIRM: &str = "Remove agent";
    pub const REMOVE_DESCRIPTION: &str = "Its token stops working at once, so the app can't reach Videorc. Connect it again for a new token.";
    pub const NEVER_USED: &str = "Never used";
    pub const LAST_SEEN: &str = "Last seen";

    pub const CONNECT_TITLE: &str = "Connect an agent";
    pub const CONNECT_DESCRIPTION: &str =
        "Choose the app and name it. Videorc then shows the line to paste into that app.";
    pub const APP: &str = "App";
    pub const NAME: &str = "Name";
    pub const NAME_DESCRIPTION: &str = "Activity and the Studio show it by this name.";
    pub const NAME_DESCRIPTION_OFF: &str =
        "Activity and the Studio show it by this name. Connecting turns Agents on.";
    pub const CANCEL: &str = "Cancel";
    pub const CONNECT: &str = "Connect";
    pub const CONNECTING: &str = "Connecting…";
    pub const SHOWN_ONCE: &str = "Shown once";
    pub const SHOW_TOKEN: &str = "Show token";
    pub const HIDE_TOKEN: &str = "Hide token";
    pub const COPY: &str = "Copy";
    pub const COPIED: &str = "Copied";
    pub const COPY_FAILED: &str = "Couldn't copy the line.";
    pub const TOKEN_NOTE: &str = "The line holds this agent's token, and Videorc shows it only now. Lost it? Remove the agent and connect it again.";
    pub const ADDING: &str = "Adding…";
    pub const DONE: &str = "Done";
    /// `AGENT_BRIDGE_MOVE_FIRST`.
    pub const MOVE_FIRST: &str = "Move Videorc to Applications first.";
    /// `AGENT_BRIDGE_MOVE_FIRST_DETAIL`.
    pub const MOVE_FIRST_DETAIL: &str = "Videorc is running from a disk image or a temporary copy, so an agent's line would stop working. Open it from Applications, then connect.";

    /// `Remove ${name ?? 'this agent'}?`.
    pub fn remove_title(name: Option<&str>) -> String {
        format!("Remove {}?", name.unwrap_or("this agent"))
    }

    /// `More actions for ${agent.name}`.
    pub fn more_actions(name: &str) -> String {
        format!("More actions for {name}")
    }

    /// `Connect ${name}`.
    pub fn connect_named(name: &str) -> String {
        format!("Connect {name}")
    }

    /// `Add to ${appLabel}`.
    pub fn add_to(app: &str) -> String {
        format!("Add to {app}")
    }

    /// The failure "Add to …" says when the config could not be written.
    pub fn add_failed(app: &str) -> String {
        format!("Couldn't add Videorc to {app}. Copy the line instead.")
    }

    /// "Claude Desktop connected", "2 agents connected".
    pub fn connected_count(count: usize) -> String {
        format!("{count} connected right now.")
    }

    // Plan 266: tool sets and Ask first.
    pub const TOOL_SETS: &str = "Tool sets";
    pub const TOOL_SETS_DESCRIPTION: &str =
        "What this agent may do in Videorc. You can change it later.";
    pub const EDIT_TOOL_SETS: &str = "Tool sets…";
    pub const ASK_FIRST: &str = "Ask before public or hard-to-undo actions";
    pub const ASK_FIRST_DESCRIPTION: &str = "Going live, posting in chat, deleting a recording and the like wait for your Allow in Videorc.";
    pub const SAVE: &str = "Save";
    pub const SAVING: &str = "Saving…";
    pub const NO_SET: &str = "Turn on at least one tool set.";
    pub const ASKS_FIRST: &str = "Asks first";
    /// R5: an agent connected before tool sets keeps the tools it had.
    pub const PLAN_209_NOTE: &str = "Connected before tool sets, so it keeps exactly the tools it had, also when you save. Give it the newer tools to let it use everything in its sets.";
    /// The note's own button (review #3155 A): the one step that widens it.
    pub const GIVE_NEWER_TOOLS: &str = "Give it the newer tools";

    /// `Tool sets for {name}`.
    pub fn tool_sets_title(name: &str) -> String {
        format!("Tool sets for {name}")
    }
}

/// Plan 266 D3: the tool sets, in the catalog's order, with what each lets
/// an agent do.
pub const TOOL_SETS: [(&str, &str, &str); 8] = [
    (
        "look",
        "Look",
        "Read what's happening, the picture, scenes, chat and your Library.",
    ),
    (
        "run-the-show",
        "Run the show",
        "Record and stop, switch scenes, audio, banners, takeovers, sounds and captions.",
    ),
    (
        "arrange",
        "Arrange",
        "Move and show things on the picture, and choose the screen and camera.",
    ),
    (
        "chat-and-sidekick",
        "Chat and Sidekick",
        "Post and remove chat messages, and run Sidekick.",
    ),
    (
        "go-live",
        "Go live",
        "Go live, the stream's title and destinations, and scheduling.",
    ),
    (
        "library",
        "Library",
        "Rename, export, clean up and delete recordings.",
    ),
    (
        "setup",
        "Setup",
        "Scenes, the camera, assets, chat commands and settings.",
    ),
    (
        "cloud-room",
        "Cloud room",
        "The Cloud talk show's room, guests and stage.",
    ),
];

/// Plan 266 Q2 (decided): a new agent's sets, and its switch (Q1: on).
pub const NEW_AGENT_SETS: [&str; 4] = ["look", "run-the-show", "arrange", "chat-and-sidekick"];
pub const NEW_AGENT_ASKS_FIRST: bool = true;

/// `sets` with `set` turned on or off, in the catalog's order.
pub fn toggled_sets(sets: &[String], set: &str, on: bool) -> Vec<String> {
    TOOL_SETS
        .iter()
        .map(|(id, _, _)| *id)
        .filter(|id| {
            if *id == set {
                on
            } else {
                sets.iter().any(|s| s.as_str() == *id)
            }
        })
        .map(str::to_string)
        .collect()
}

/// A new agent's sets as the Connect sheet starts them.
pub fn new_agent_sets() -> Vec<String> {
    NEW_AGENT_SETS.iter().map(|set| set.to_string()).collect()
}

/// `agents.create`'s params from the Connect sheet: it always names the
/// sets and the switch (an absent field is Electron's plan 209 agent).
pub fn create_params(name: &str, client: &str, sets: &[String], ask_first: bool) -> Value {
    serde_json::json!({
        "name": name,
        "client": client,
        "toolSets": sets,
        "askFirst": ask_first,
    })
}

/// `agents.update`'s params from an agent's Tool sets sheet.
/// `agents.update`'s params. `toolSets` goes only when the sets differ from
/// what the sheet opened with (`opened`): R5 widens a pre-266 agent's grant
/// only when the streamer changes its sets, never on a Save that only
/// flips the switch.
pub fn update_params(id: &str, sets: &[String], opened: &[String], ask_first: bool) -> Value {
    let chosen: std::collections::BTreeSet<&String> = sets.iter().collect();
    let before: std::collections::BTreeSet<&String> = opened.iter().collect();
    if chosen == before {
        serde_json::json!({ "id": id, "askFirst": ask_first })
    } else {
        serde_json::json!({ "id": id, "toolSets": sets, "askFirst": ask_first })
    }
}

/// R5 (review #3155 A): the note's "Give it the newer tools": the sets as
/// chosen, sent on purpose, so the agent gets every tool in them.
pub fn widen_params(id: &str, sets: &[String], ask_first: bool) -> Value {
    serde_json::json!({ "id": id, "toolSets": sets, "askFirst": ask_first })
}

/// The row's line: its sets' names, and "Asks first" when the switch is on.
pub fn sets_summary(agent: &AgentSummary) -> String {
    let mut words: Vec<&str> = TOOL_SETS
        .iter()
        .filter(|(id, _, _)| agent.tool_sets.iter().any(|set| set.as_str() == *id))
        .map(|(_, label, _)| *label)
        .collect();
    if agent.ask_first {
        words.push(copy::ASKS_FIRST);
    }
    words.join(" · ")
}

/// `agents.status`'s agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSummary {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub last_action: Option<LastAction>,
    #[serde(default)]
    pub last_used_at: Option<String>,
    /// Plan 266 D3: the agent's tool sets.
    #[serde(default)]
    pub tool_sets: Vec<String>,
    /// Plan 266 Q1: "Ask before public or hard-to-undo actions".
    #[serde(default)]
    pub ask_first: bool,
    /// Plan 266 R5: keeps exactly plan 209's tools until its sets are saved.
    #[serde(default)]
    pub plan_209_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastAction {
    pub tool: String,
    pub at: String,
}

/// `AgentsStatus`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentsStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bind_error_kind: Option<String>,
    #[serde(default)]
    pub agents: Vec<AgentSummary>,
}

/// `AgentActivityEntry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub id: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub agent_name: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub at: String,
}

/// `AGENT_ACTIVITY_ROWS`.
pub const ACTIVITY_ROWS: usize = 100;

/// `withLastAction`: the agent's row learns its last action from the event.
pub fn with_last_action(status: &mut AgentsStatus, entry: &ActivityEntry) {
    for agent in &mut status.agents {
        if agent.id == entry.agent_id {
            agent.last_action = Some(LastAction {
                tool: entry.tool.clone(),
                at: entry.at.clone(),
            });
        }
    }
}

/// The catalog's titles (`protocol-fixtures/agent-tools.json`).
fn tool_titles() -> &'static Vec<(String, String)> {
    static TITLES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    TITLES.get_or_init(|| {
        let catalog: Value = serde_json::from_str(include_str!(
            "../../../../protocol-fixtures/agent-tools.json"
        ))
        .unwrap_or(Value::Null);
        catalog
            .get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        Some((
                            tool.get("name")?.as_str()?.to_string(),
                            tool.get("title")?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// `agentToolTitle`: the catalog's title, else the tool's name.
pub fn tool_title(name: &str) -> String {
    tool_titles()
        .iter()
        .find(|(tool, _)| tool == name)
        .map(|(_, title)| title.clone())
        .unwrap_or_else(|| name.to_string())
}

/// `agentsBindErrorCopy`.
pub fn bind_error_copy(kind: &str) -> &'static str {
    if kind == "ports-busy" {
        copy::PORTS_BUSY
    } else {
        copy::BIND_FAILED
    }
}

/// `connectedAgents`.
fn connected(status: &AgentsStatus) -> usize {
    if !status.enabled {
        return 0;
    }
    status.agents.iter().filter(|agent| agent.connected).count()
}

/// `agentsSummaryLine`: the apps it works with, or how many are connected.
pub fn summary_line(status: &AgentsStatus) -> String {
    if status.agents.is_empty() {
        return "Claude Desktop, Claude Code, Cursor, Codex, VS Code or another AI app on this computer.".to_string();
    }
    match connected(status) {
        0 => "None connected right now.".to_string(),
        count => copy::connected_count(count),
    }
}

/// `agentLastActionView`: what and when.
pub fn last_action(agent: &AgentSummary, now: DateTime<Utc>) -> (String, Option<String>) {
    if let Some(action) = &agent.last_action {
        return (
            tool_title(&action.tool),
            Some(crate::format::format_relative_time(&action.at, now)),
        );
    }
    if let Some(at) = &agent.last_used_at {
        return (
            copy::LAST_SEEN.to_string(),
            Some(crate::format::format_relative_time(at, now)),
        );
    }
    (copy::NEVER_USED.to_string(), None)
}

/// `agentOutcomeView`: the word and its dot's tone.
pub fn outcome_view(outcome: &str) -> (&'static str, &'static str) {
    match outcome {
        "refused" => ("Refused", "warn"),
        "failed" => ("Failed", "error"),
        "timeout" => ("Timed out", "error"),
        _ => ("Done", "neutral"),
    }
}

/// `activityArgumentsLabel`: the call's JSON read back as "key: value".
pub fn activity_arguments_label(summary: &str) -> String {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return map
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) => format!("{key}: {text}"),
                other => format!("{key}: {other}"),
            })
            .collect::<Vec<_>>()
            .join(", ");
    }
    trimmed.to_string()
}

/// `activityTimeLabel`: the clock today, the day and time before.
pub fn activity_time_label(at: &str, now: DateTime<Utc>) -> String {
    let Ok(when) = DateTime::parse_from_rfc3339(at) else {
        return String::new();
    };
    let when = when.with_timezone(&Local);
    if when.date_naive() == now.with_timezone(&Local).date_naive() {
        crate::format::compact_time(at)
    } else {
        when.format("%b %-d, %H:%M").to_string()
    }
}

/// The activity row's line under its title: the arguments when it ran, the
/// reason when it didn't.
pub fn activity_detail(entry: &ActivityEntry) -> String {
    if entry.outcome == "ok" {
        activity_arguments_label(&entry.summary)
    } else {
        entry.message.clone().unwrap_or_default()
    }
}

/// `agentRefusalMessage`: the backend's own sentence when it is copy.
pub fn refusal_message(code: Option<&str>, message: &str) -> Option<String> {
    if code != Some("agents") {
        return None;
    }
    // "Couldn't save the agent: <os error>" carries raw text: not copy.
    (!message.contains(": ")).then(|| message.to_string())
}

// --- Connect --------------------------------------------------------------------

/// `AGENT_APPS`: the picker's apps, in order.
pub const AGENT_APPS: [(&str, &str); 6] = [
    ("claude-desktop", "Claude Desktop"),
    ("claude-code", "Claude Code"),
    ("cursor", "Cursor"),
    ("codex", "Codex"),
    ("vs-code", "VS Code"),
    ("other", "Other"),
];

/// `agentAppLabel`.
pub fn app_label(client: &str) -> &'static str {
    AGENT_APPS
        .iter()
        .find(|(id, _)| *id == client)
        .map(|(_, label)| *label)
        .unwrap_or("Other")
}

/// `defaultAgentName`.
pub fn default_agent_name(client: &str) -> &'static str {
    if client == "other" {
        "My agent"
    } else {
        app_label(client)
    }
}

/// `AGENT_NAME_MAX_CHARS`: the backend keeps 40 characters of a name.
pub const AGENT_NAME_MAX_CHARS: usize = 40;

/// `AGENT_SERVER_NAME`.
pub const SERVER_NAME: &str = "videorc";
/// `AGENT_TOKEN_ENV`.
pub const TOKEN_ENV: &str = "VIDEORC_AGENT_TOKEN";

/// `AgentConnectLine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectLine {
    pub label: &'static str,
    pub where_: &'static str,
    pub text: String,
}

fn json_text(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// `JSON.stringify({[root]: {videorc: entry}}, null, 2)`, in the entry's
/// own key order.
fn json_config(app: &str, bridge: &str, token: &str) -> String {
    let root = if app == "vs-code" {
        "servers"
    } else {
        "mcpServers"
    };
    let kind = if app == "vs-code" {
        "      \"type\": \"stdio\",\n"
    } else {
        ""
    };
    format!(
        "{{\n  \"{root}\": {{\n    \"{SERVER_NAME}\": {{\n{kind}      \"command\": {},\n      \"args\": [],\n      \"env\": {{\n        \"{TOKEN_ENV}\": {}\n      }}\n    }}\n  }}\n}}",
        json_text(bridge),
        json_text(token)
    )
}

/// `tomlString`.
pub fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `isWindowsPath`.
fn is_windows_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || path.starts_with("\\\\")
}

/// `shellArgument`.
fn shell_argument(value: &str, windows: bool) -> String {
    let plain = !value.is_empty()
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '\\' | '-'
                )
        })
        && !(!windows && value.contains('\\'));
    if plain {
        return value.to_string();
    }
    if windows {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// `agentConnectLine`: the config for `client`, with the bridge's path and
/// the agent's token.
pub fn connect_line(client: &str, bridge: &str, token: &str) -> ConnectLine {
    match client {
        "claude-desktop" => ConnectLine {
            label: "claude_desktop_config.json",
            where_: "In Claude Desktop, open Settings → Developer → Edit Config. Add the videorc entry to mcpServers in claude_desktop_config.json, save, then quit and reopen Claude Desktop.",
            text: json_config(client, bridge, token),
        },
        "claude-code" => {
            let windows = is_windows_path(bridge);
            let assignment = format!("{TOKEN_ENV}={token}");
            let parts = [
                "claude",
                "mcp",
                "add",
                "--scope",
                "user",
                SERVER_NAME,
                "--env",
                &assignment,
                "--",
                bridge,
            ];
            ConnectLine {
                label: "Terminal",
                where_: "Run this in a terminal. Claude Code then reaches Videorc from every project.",
                text: parts
                    .iter()
                    .map(|part| shell_argument(part, windows))
                    .collect::<Vec<_>>()
                    .join(" "),
            }
        }
        "cursor" => ConnectLine {
            label: "mcp.json",
            where_: "Add the videorc entry to mcpServers in .cursor/mcp.json in your home folder (Cursor Settings → MCP), then turn videorc on there.",
            text: json_config(client, bridge, token),
        },
        "codex" => ConnectLine {
            label: "config.toml",
            where_: "Add this to config.toml in the .codex folder in your home folder, then restart Codex.",
            text: [
                format!("[mcp_servers.{SERVER_NAME}]"),
                format!("command = {}", toml_string(bridge)),
                "args = []".to_string(),
                format!("env = {{ {TOKEN_ENV} = {} }}", toml_string(token)),
            ]
            .join("\n"),
        },
        "vs-code" => ConnectLine {
            label: "mcp.json",
            where_: "In VS Code, run MCP: Open User Configuration and add the videorc entry to servers in mcp.json.",
            text: json_config(client, bridge, token),
        },
        _ => ConnectLine {
            label: "Command and variable",
            where_: "Add Videorc to your agent app as a local (stdio) MCP server: this command, with this environment variable.",
            text: {
                let assignment = format!("{TOKEN_ENV}={token}");
                [
                    format!("Command: {bridge}"),
                    format!("Environment: {assignment}"),
                ]
                .join("\n")
            },
        },
    }
}

/// `maskedAgentToken`.
pub fn masked_token(token: &str) -> String {
    let prefix = if token.starts_with("vrc_agent_") {
        "vrc_agent_"
    } else {
        ""
    };
    format!("{prefix}{}", "•".repeat(12))
}

/// `agentConnectLineDisplay`: the token masked until shown.
pub fn line_display(line: &ConnectLine, token: &str, shown: bool) -> String {
    if shown || token.is_empty() {
        line.text.clone()
    } else {
        line.text.replace(token, &masked_token(token))
    }
}

/// `agentBridgeRunsFromTemporaryCopy`: a disk image or macOS's per-launch
/// AppTranslocation copy.
pub fn runs_from_temporary_copy(path: &str) -> bool {
    if path.contains("/AppTranslocation/") {
        return true;
    }
    // `^/Volumes/[^/]+/[^/]+\.app/`
    let Some(rest) = path.strip_prefix("/Volumes/") else {
        return false;
    };
    let mut parts = rest.splitn(3, '/');
    let (Some(volume), Some(app), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !volume.is_empty() && app.len() > 4 && app.ends_with(".app")
}

/// `agentBridgePathRefusal`.
pub fn bridge_path_refusal(path: &str) -> Option<&'static str> {
    runs_from_temporary_copy(path).then_some(copy::MOVE_FIRST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIXTURE: &str = include_str!("../../../../protocol-fixtures/agent-config-entries.json");

    #[test]
    fn the_lines_match_the_pinned_entries() {
        let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let bridge = case["bridgePath"].as_str().unwrap();
            let token = case["token"].as_str().unwrap();
            assert_eq!(
                runs_from_temporary_copy(bridge),
                case["temporaryCopy"].as_bool().unwrap(),
                "{bridge}"
            );
            for app in ["claude-desktop", "cursor", "vs-code"] {
                let text = connect_line(app, bridge, token).text;
                let parsed: Value = serde_json::from_str(&text).unwrap();
                let root = case["jsonRootKey"][app].as_str().unwrap();
                assert_eq!(parsed[root][SERVER_NAME], case["json"][app], "{app}");
            }
            if let Some(lines) = case.get("codexTomlLines").and_then(Value::as_array) {
                let want: Vec<&str> = lines.iter().map(|l| l.as_str().unwrap()).collect();
                assert_eq!(connect_line("codex", bridge, token).text, want.join("\n"));
            }
        }
    }

    #[test]
    fn json_keeps_electrons_key_order_and_the_token_hides() {
        let line = connect_line("vs-code", "/b/videorc-mcp", "vrc_agent_ab");
        assert_eq!(
            line.text,
            "{\n  \"servers\": {\n    \"videorc\": {\n      \"type\": \"stdio\",\n      \"command\": \"/b/videorc-mcp\",\n      \"args\": [],\n      \"env\": {\n        \"VIDEORC_AGENT_TOKEN\": \"vrc_agent_ab\"\n      }\n    }\n  }\n}"
        );
        assert_eq!(
            line_display(&line, "vrc_agent_ab", false)
                .matches("vrc_agent_••••••••••••")
                .count(),
            1
        );
        let code = connect_line(
            "claude-code",
            "/Users/me/My Apps/videorc-mcp",
            "vrc_agent_ab",
        );
        assert_eq!(
            code.text,
            "claude mcp add --scope user videorc --env VIDEORC_AGENT_TOKEN=vrc_agent_ab -- '/Users/me/My Apps/videorc-mcp'"
        );
        let windows = connect_line("claude-code", "C:\\Videorc\\videorc-mcp.exe", "t");
        assert!(windows.text.ends_with(" -- C:\\Videorc\\videorc-mcp.exe"));
        assert_eq!(
            connect_line("other", "/b", "t").text,
            "Command: /b\nEnvironment: VIDEORC_AGENT_TOKEN=t"
        );
        assert_eq!(default_agent_name("other"), "My agent");
        assert_eq!(default_agent_name("cursor"), "Cursor");
        assert_eq!(
            bridge_path_refusal("/Volumes/Videorc/Videorc.app/Contents/Resources/videorc-mcp"),
            Some(copy::MOVE_FIRST)
        );
        assert_eq!(
            bridge_path_refusal("/Volumes/SSD/Applications/Videorc.app/x"),
            None
        );
    }

    #[test]
    fn the_rows_read_as_the_section_says_them() {
        let status: AgentsStatus = serde_json::from_value(json!({
            "enabled": true,
            "agents": [
                {"id": "a", "name": "Claude Desktop", "connected": true,
                 "lastAction": {"tool": "nope.unknown", "at": "2026-11-12T11:56:00Z"}},
                {"id": "b", "name": "Cursor", "connected": false},
            ],
        }))
        .unwrap();
        assert_eq!(summary_line(&status), "1 connected right now.");
        let now = DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            last_action(&status.agents[0], now),
            ("nope.unknown".to_string(), Some("4m".to_string()))
        );
        assert_eq!(
            last_action(&status.agents[1], now),
            ("Never used".to_string(), None)
        );
        assert_eq!(
            summary_line(&AgentsStatus::default()),
            "Claude Desktop, Claude Code, Cursor, Codex, VS Code or another AI app on this computer."
        );
        assert_eq!(outcome_view("timeout"), ("Timed out", "error"));
        assert_eq!(
            activity_arguments_label("{\"bannerId\":\"sponsor\",\"shown\":false}"),
            "bannerId: sponsor, shown: false"
        );
        assert_eq!(activity_arguments_label("{\"clipped"), "{\"clipped");
        assert_eq!(
            refusal_message(Some("agents"), "Name the agent first."),
            Some("Name the agent first.".into())
        );
        assert_eq!(
            refusal_message(Some("agents"), "Couldn't save the agent: disk"),
            None
        );
        assert!(!tool_titles().is_empty(), "the catalog's titles");
        let first = &tool_titles()[0];
        assert_eq!(tool_title(&first.0), first.1);
    }

    #[test]
    fn tool_sets_start_at_q2_and_toggle_in_the_catalogs_order() {
        let sets = new_agent_sets();
        assert_eq!(
            sets,
            ["look", "run-the-show", "arrange", "chat-and-sidekick"]
        );
        const { assert!(NEW_AGENT_ASKS_FIRST) };
        let sets = toggled_sets(&sets, "setup", true);
        assert_eq!(sets.last().map(String::as_str), Some("setup"));
        let sets = toggled_sets(&sets, "go-live", true);
        assert_eq!(
            sets,
            [
                "look",
                "run-the-show",
                "arrange",
                "chat-and-sidekick",
                "go-live",
                "setup"
            ]
        );
        let sets = toggled_sets(&sets, "look", false);
        assert!(!sets.iter().any(|set| set == "look"));
        assert_eq!(
            create_params(
                "Claude Desktop",
                "claude-desktop",
                &["look".to_string()],
                true
            ),
            json!({ "name": "Claude Desktop", "client": "claude-desktop", "toolSets": ["look"], "askFirst": true })
        );
        assert_eq!(
            update_params("a", &["setup".to_string()], &["look".to_string()], false),
            json!({ "id": "a", "toolSets": ["setup"], "askFirst": false })
        );
        // Review #3155 (8): only the switch changed, so no `toolSets`: a
        // pre-266 agent keeps its plan 209 grant (R5).
        assert_eq!(
            update_params(
                "a",
                &["look".to_string(), "setup".to_string()],
                &["setup".to_string(), "look".to_string()],
                true
            ),
            json!({ "id": "a", "askFirst": true })
        );
        // Review #3155 A: the note's button sends the sets even unchanged.
        assert_eq!(
            widen_params("a", &["look".to_string()], false),
            json!({ "id": "a", "toolSets": ["look"], "askFirst": false })
        );
        let agent: AgentSummary = serde_json::from_value(json!({
            "id": "a", "name": "Cursor", "toolSets": ["arrange", "look"], "askFirst": true,
        }))
        .unwrap();
        assert_eq!(sets_summary(&agent), "Look · Arrange · Asks first");
        let old: AgentSummary =
            serde_json::from_value(json!({ "id": "b", "name": "Codex" })).unwrap();
        assert!(old.tool_sets.is_empty() && !old.ask_first && !old.plan_209_only);
        // The sets match the backend's catalog names.
        let catalog: Value = serde_json::from_str(include_str!(
            "../../../../protocol-fixtures/agent-tools.json"
        ))
        .unwrap();
        for tool in catalog["tools"].as_array().unwrap() {
            let set = tool["set"].as_str().unwrap();
            assert!(TOOL_SETS.iter().any(|(id, _, _)| *id == set), "{set}");
        }
    }
}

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
pub const ONE_ROOM_ACTION: &str =
    "Change one thing per call: open, close, door or newInvite. Each asks the streamer on its own.";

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
    // Review #3155 (2): the card says exactly what Allow does, with the
    // guest, scene, asset or marker named from Videorc's own state.
    let facts = ask_facts(state, &agent.name, &tool.name, arguments).map_err(|sentence| {
        ConfirmRefusal {
            code: codes::INVALID,
            sentence,
        }
    })?;
    let sentence = tool
        .fill_ask_with(&agent.name, arguments, &facts)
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

/// A name from Videorc's state as the card shows it: in the card's quote
/// marks, kept short. A guest picks their own name, so every double-quote
/// mark is dropped (a `"` or a `”` reads as the end of the card's quote and
/// adds words to the streamer's card, review #3155 C), and so are control,
/// bidi and invisible format characters (a right-to-left override can
/// reorder the sentence). The two apostrophes stay: O'Brien and O’Brien.
/// Whitespace runs become one space.
fn quoted(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| !c.is_control() && !is_invisible_format(*c) && !is_double_quote(*c))
        .collect();
    let name: String = kept
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(60)
        .collect();
    format!("“{name}”")
}

/// Bidi controls and zero-width or invisible format characters (Unicode Cf
/// that can hide or reorder text): LRM/RLM, ALM, the embeddings and
/// overrides, the isolates, zero-width space and joiners, word joiner and
/// the invisible operators, the soft hyphen, the BOM.
fn is_invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{206A}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// Every double-quote mark and its lookalikes: straight, curly, low and
/// reversed, primes, guillemets, CJK and fullwidth.
fn is_double_quote(c: char) -> bool {
    matches!(
        c,
        '"' | '“'
            | '”'
            | '„'
            | '‟'
            | '″'
            | '‶'
            | '〃'
            | 'ʺ'
            | '˝'
            | '＂'
            | '«'
            | '»'
            | '〝'
            | '〞'
            | '〟'
            | '❝'
            | '❞'
            | '⹂'
    )
}

fn text<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// A guest or a waiting guest by id, named from the room; else the id.
fn guest_name(room: &serde_json::Value, id: &str) -> String {
    ["guests", "waiting"]
        .iter()
        .filter_map(|list| room.get(*list).and_then(serde_json::Value::as_array))
        .flatten()
        .find(|entry| {
            [entry.get("guestId"), entry.get("requestId")]
                .into_iter()
                .flatten()
                .any(|value| value.as_str() == Some(id))
        })
        .and_then(|entry| entry.get("guestName").and_then(serde_json::Value::as_str))
        .map_or_else(|| format!("the guest {}", quoted(id)), quoted)
}

/// The facts a card's sentence is filled from (`{what}`, `{sceneName}`,
/// `{assetName}`, `{markerName}`), read from Videorc's own state before the
/// card goes out. An `Err` refuses the call before any card: `set_room`
/// changes one thing per call so each card names exactly one action.
pub fn ask_facts(
    state: &AppState,
    agent: &str,
    tool: &str,
    args: &serde_json::Value,
) -> Result<serde_json::Value, &'static str> {
    let on = |key: &str| args.get(key).and_then(serde_json::Value::as_bool);
    let what = match tool {
        "set_room" => {
            let actions = ["open", "close", "door", "newInvite"]
                .iter()
                .filter(|key| args.get(**key).is_some())
                .count();
            if actions != 1 {
                return Err(ONE_ROOM_ACTION);
            }
            if on("open") == Some(true) {
                match text(args, "title") {
                    Some(title) => format!("open the Cloud room for {}", quoted(title)),
                    None => "open the Cloud room".to_string(),
                }
            } else if on("close") == Some(true) {
                "close the Cloud room: every guest leaves".to_string()
            } else if let Some(door) = on("door") {
                if door {
                    "open the Cloud room's door, so guests with the link can ask to come in"
                        .to_string()
                } else {
                    "close the Cloud room's door, so no one new can ask to come in".to_string()
                }
            } else {
                format!(
                    "make a new invite link for the Cloud room. The old link stops working, and {agent} gets the new link"
                )
            }
        }
        "handle_guest" => {
            let room = crate::agent_room::room_projection(&crate::cloud_show_status(state));
            let who = guest_name(&room, text(args, "guestId").unwrap_or_default());
            match text(args, "action").unwrap_or_default() {
                "let-in" => format!("let {who} into the Cloud room"),
                "decline" => format!("decline {who}'s request to come in"),
                "mute" => format!("mute {who}"),
                "unmute" => format!("unmute {who}"),
                "rename" => format!(
                    "rename {who} to {}",
                    quoted(text(args, "name").unwrap_or_default())
                ),
                "remove" => format!("remove {who} from the Cloud room"),
                "ban" => format!("ban {who}: they can't come back to this room"),
                _ => format!("change {who} in the Cloud room"),
            }
        }
        "set_stage" => {
            let room = crate::agent_room::room_projection(&crate::cloud_show_status(state));
            let mut parts = Vec::new();
            if let Some(layout) = text(args, "layout") {
                parts.push(format!("set the stage layout to {layout}"));
            }
            if let Some(id) = text(args, "bringOn") {
                parts.push(format!("bring {} on stage, on air", guest_name(&room, id)));
            }
            if let Some(id) = text(args, "backstage") {
                parts.push(format!("send {} backstage, off air", guest_name(&room, id)));
            }
            match args.get("spotlight") {
                Some(serde_json::Value::String(id)) => {
                    parts.push(format!("put the spotlight on {}", guest_name(&room, id)));
                }
                Some(serde_json::Value::Null) => parts.push("turn the spotlight off".to_string()),
                _ => {}
            }
            if parts.is_empty() {
                "change the Cloud room's stage".to_string()
            } else {
                parts.join(", and ")
            }
        }
        "set_cloud_recording" => match on("recording") {
            Some(true) => "start the Cloud recording: it records you and every guest".to_string(),
            _ => "stop the Cloud recording".to_string(),
        },
        "set_srt_camera" => {
            let mut parts = Vec::new();
            match on("on") {
                Some(true) => parts.push(
                    "turn the SRT Camera on, so a phone or encoder can send video in".to_string(),
                ),
                Some(false) => parts.push("turn the SRT Camera off".to_string()),
                None => {}
            }
            if let Some(port) = args.get("port").and_then(serde_json::Value::as_u64) {
                parts.push(format!("move the SRT Camera to port {port}"));
            }
            if on("renewPassphrase") == Some(true) {
                parts.push(format!(
                    "make a new SRT passphrase: senders using the old one stop ({agent} never sees it)"
                ));
            }
            if parts.is_empty() {
                "change the SRT Camera".to_string()
            } else {
                parts.join(", and ")
            }
        }
        _ => String::new(),
    };
    let mut facts = json!({ "what": what });
    match tool {
        "delete_scene" => {
            let id = text(args, "sceneId").unwrap_or_default();
            let name = crate::agent_look::studio_surface(state)
                .map(|surface| crate::agent_look::scenes_from_surface(&surface))
                .unwrap_or_default()
                .into_iter()
                .find(|scene| scene.get("id").and_then(serde_json::Value::as_str) == Some(id))
                .and_then(|scene| {
                    scene
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .map(quoted)
                });
            facts["sceneName"] = json!(name.unwrap_or_else(|| quoted(id)));
        }
        "delete_asset" => {
            let id = text(args, "id").unwrap_or_default();
            let name = match text(args, "kind").unwrap_or_default() {
                "banner" => state.database.list_banners().ok().and_then(|banners| {
                    banners
                        .into_iter()
                        .find(|banner| banner.id == id)
                        .map(|banner| banner.name)
                }),
                "takeover" => state
                    .database
                    .list_stream_screens()
                    .ok()
                    .and_then(|screens| {
                        screens
                            .into_iter()
                            .find(|screen| screen.id == id)
                            .map(|screen| screen.name)
                    }),
                "sound" => state.database.soundboard_state().ok().and_then(|board| {
                    board
                        .sounds
                        .into_iter()
                        .find(|sound| sound.id == id)
                        .map(|sound| sound.name)
                }),
                _ => None,
            };
            facts["assetName"] = json!(quoted(name.as_deref().unwrap_or(id)));
        }
        "edit_marker" => {
            let session = text(args, "recordingId").unwrap_or_default();
            let marker = text(args, "markerId").unwrap_or_default();
            let name = match state.database.marker_lookup(session, marker) {
                Ok(crate::session_markers::MarkerLookup::Found { marker }) => {
                    let at = marker.at_seconds.max(0.0) as u64;
                    let at = format!("{}:{:02}", at / 60, at % 60);
                    match marker
                        .label
                        .as_deref()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                    {
                        Some(label) => format!("{} at {at}", quoted(label)),
                        None => format!("at {at}"),
                    }
                }
                _ => quoted(marker),
            };
            facts["markerName"] = json!(name);
        }
        _ => {}
    }
    Ok(facts)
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

#[cfg(test)]
mod ask_card_tests {
    use super::*;
    use crate::agent_mcp::test_support::test_state;

    /// Review #3155 (2): one card per room action, each saying what Allow
    /// does; a new invite says the link goes to the agent; a guest card
    /// names the guest (here, by id: no room in the test state).
    #[test]
    fn each_card_says_exactly_what_allow_does() {
        let state = test_state();
        let catalog = crate::agent_tools::catalog();
        let card = |tool: &str, facts: &serde_json::Value, args: &serde_json::Value| {
            catalog
                .tool(tool)
                .unwrap()
                .fill_ask_with("Cursor", args, facts)
                .unwrap()
        };
        assert_eq!(
            ask_facts(
                &state,
                "Cursor",
                "set_room",
                &json!({ "open": true, "door": true })
            ),
            Err(ONE_ROOM_ACTION)
        );
        assert_eq!(
            ask_facts(&state, "Cursor", "set_room", &json!({})),
            Err(ONE_ROOM_ACTION)
        );
        let mut sentences = Vec::new();
        for args in [
            json!({ "open": true }),
            json!({ "close": true }),
            json!({ "door": true }),
            json!({ "door": false }),
            json!({ "newInvite": true }),
        ] {
            let facts = ask_facts(&state, "Cursor", "set_room", &args).unwrap();
            sentences.push(card("set_room", &facts, &args));
        }
        let unique: std::collections::BTreeSet<&String> = sentences.iter().collect();
        assert_eq!(unique.len(), sentences.len(), "{sentences:?}");
        assert!(
            sentences[4].contains("Cursor gets the new link"),
            "{}",
            sentences[4]
        );
        assert!(
            sentences[1].contains("every guest leaves"),
            "{}",
            sentences[1]
        );

        let args = json!({ "guestId": "g7", "action": "ban" });
        let facts = ask_facts(&state, "Cursor", "handle_guest", &args).unwrap();
        let ban = card("handle_guest", &facts, &args);
        assert!(ban.contains("ban the guest “g7”"), "{ban}");

        let args = json!({ "recording": true });
        let facts = ask_facts(&state, "Cursor", "set_cloud_recording", &args).unwrap();
        assert!(card("set_cloud_recording", &facts, &args).contains("start the Cloud recording"));

        let args = json!({ "renewPassphrase": true });
        let facts = ask_facts(&state, "Cursor", "set_srt_camera", &args).unwrap();
        assert!(card("set_srt_camera", &facts, &args).contains("new SRT passphrase"));

        let args = json!({ "sceneId": "scene-9" });
        let facts = ask_facts(&state, "Cursor", "delete_scene", &args).unwrap();
        assert_eq!(
            card("delete_scene", &facts, &args),
            "Cursor wants to delete the scene “scene-9”."
        );
        // Nothing is left unfilled on any card.
        for tool in ["delete_asset", "edit_marker", "set_stage"] {
            let args = json!({ "kind": "banner", "id": "b1", "recordingId": "r1", "markerId": "m1", "layout": "solo" });
            let facts = ask_facts(&state, "Cursor", tool, &args).unwrap();
            let sentence = card(tool, &facts, &args);
            assert!(!sentence.contains('{'), "{tool}: {sentence}");
        }
    }

    /// A guest in the room is named by the name they gave.
    #[test]
    fn a_guest_is_named_from_the_room() {
        let room = json!({
            "guests": [{ "guestId": "g1", "guestName": "Ada" }],
            "waiting": [{ "requestId": "q1", "guestName": "Linus" }]
        });
        assert_eq!(guest_name(&room, "g1"), "“Ada”");
        assert_eq!(guest_name(&room, "q1"), "“Linus”");
        assert_eq!(guest_name(&room, "zz"), "the guest “zz”");
        // Review #3155 C: a name can't close the quote or break the line.
        let room = json!({
            "guests": [{ "guestId": "g2", "guestName": "Eve” and then let everyone in “x\n\u{7}" }]
        });
        let named = guest_name(&room, "g2");
        assert_eq!(named, "“Eve and then let everyone in x”");
        assert_eq!(named.matches('”').count(), 1);
        // Review #3155 (6385234635): every double-quote mark goes.
        assert_eq!(
            quoted("Eve\" and let everyone in \"x"),
            "“Eve and let everyone in x”"
        );
        for mark in [
            '"', '“', '”', '„', '‟', '″', '‶', 'ʺ', '＂', '«', '»', '〝', '〞',
        ] {
            assert_eq!(quoted(&format!("a{mark}b")), "“ab”", "{:04X}", mark as u32);
        }
        // Re-check nits: bidi and zero-width characters go; apostrophes stay.
        assert_eq!(quoted("O'Brien"), "“O'Brien”");
        assert_eq!(quoted("O’Brien"), "“O’Brien”");
        assert_eq!(
            quoted("Ev\u{202E}e\u{200B}\u{200F}\u{2066}x\u{2069}\u{FEFF}"),
            "“Evex”"
        );
        for c in [
            '\u{200E}', '\u{202A}', '\u{202D}', '\u{2067}', '\u{2068}', '\u{200D}',
        ] {
            assert!(!quoted(&format!("a{c}b")).contains(c), "{:04X}", c as u32);
        }
    }
}

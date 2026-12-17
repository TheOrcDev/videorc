//! Plan 266 M1: health and small live controls an agent runs in the backend
//! (`handle_alert`, `retry_capture`, `get_activity`). Each calls the same
//! Rust function its RPC calls and answers from an allowlist.

use serde_json::{Value, json};

use crate::agent_call::{ToolOutcome, codes};
use crate::agent_registry::AgentIdentity;
use crate::state::AppState;

/// `get_activity` answers at most this many rows.
pub const ACTIVITY_MAX: usize = 50;
pub const ACTIVITY_DEFAULT: usize = 20;

pub const NO_ALERT: &str = "No watchdog alert is open.";
pub const ALERT_GONE: &str = "That alert is no longer open.";

/// One watchdog alert as an agent sees it: what the Studio's card says.
fn alert_projection(alert: &crate::watchdog::alerts::WatchdogAlert) -> Value {
    let mut out = json!({
        "id": alert.id,
        "title": alert.title,
        "detail": alert.detail,
        "severity": alert.severity,
        "state": alert.state,
        "since": alert.since,
    });
    if let Some(until) = &alert.snoozed_until {
        out["snoozedUntil"] = json!(until);
    }
    out
}

fn alerts_projection(view: &crate::watchdog::WatchdogAlertsView) -> Value {
    json!({ "alerts": view.alerts.iter().map(alert_projection).collect::<Vec<_>>() })
}

/// `handle_alert`: Got it, or snooze for ten minutes or the rest of the
/// stream, as the Studio's watchdog card does.
pub async fn handle_alert(state: &AppState, _agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let id = args
        .get("alertId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("acknowledge");
    let answer = match action {
        "snooze" => {
            let scope = if args.get("until").and_then(Value::as_str) == Some("end-of-stream") {
                crate::watchdog::alerts::SnoozeScope::Stream
            } else {
                crate::watchdog::alerts::SnoozeScope::TenMinutes
            };
            crate::watchdog::snooze(state, &id, scope)
        }
        _ => crate::watchdog::acknowledge(state, &id),
    };
    match answer {
        Ok(view) => ToolOutcome::ok(
            if action == "snooze" {
                "Snoozed."
            } else {
                "Got it."
            },
            Some(alerts_projection(&view)),
        ),
        Err(sentence) if sentence.starts_with("No alert") => {
            ToolOutcome::refused_with(codes::NOT_FOUND, NO_ALERT)
        }
        Err(_) => ToolOutcome::refused_with(codes::NOT_FOUND, ALERT_GONE),
    }
}

/// `retry_capture`: the Studio's Retry on a stalled capture.
pub async fn retry_capture(state: &AppState, _agent: &AgentIdentity, _args: Value) -> ToolOutcome {
    let status = crate::capture_recovery::retry_capture_recovery(state.clone()).await;
    let mut out = json!({
        "phase": status.phase,
        "retryable": status.retryable,
        "attempts": status.attempts,
    });
    if let Some(message) = &status.message {
        out["message"] = json!(message);
    }
    ToolOutcome::ok(
        status
            .message
            .clone()
            .unwrap_or_else(|| "Capture retried.".to_string()),
        Some(out),
    )
}

/// `get_activity`: this agent's own Activity rows, newest first. Never
/// another agent's (plan 266 matrix: own rows only).
pub async fn get_activity(state: &AppState, agent: &AgentIdentity, args: Value) -> ToolOutcome {
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(ACTIVITY_DEFAULT, |limit| limit as usize)
        .clamp(1, ACTIVITY_MAX);
    match state.database.list_agent_activity(limit, Some(&agent.id)) {
        Ok(rows) => {
            let rows: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let mut out = json!({
                        "at": row.at,
                        "tool": row.tool,
                        "outcome": row.outcome,
                    });
                    if let Some(message) = &row.message {
                        out["message"] = json!(message);
                    }
                    out
                })
                .collect();
            let text = match rows.len() {
                0 => "No calls yet.".to_string(),
                1 => "1 call.".to_string(),
                count => format!("{count} calls, newest first."),
            };
            ToolOutcome::ok(text, Some(json!({ "calls": rows })))
        }
        Err(_) => ToolOutcome::failed("Videorc couldn't read Activity."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_mcp::test_support::{connect_agent, test_state};

    #[tokio::test]
    async fn handle_alert_refuses_in_words_when_nothing_is_open() {
        let state = test_state();
        let (agent, _) = connect_agent(&state, "Cursor");
        let outcome = handle_alert(&state, &agent, json!({ "alertId": "a1" })).await;
        assert_eq!(outcome.code, Some(codes::NOT_FOUND));
        assert_eq!(outcome.text, NO_ALERT);
        let outcome = handle_alert(
            &state,
            &agent,
            json!({ "alertId": "a1", "action": "snooze", "until": "end-of-stream" }),
        )
        .await;
        assert_eq!(outcome.text, NO_ALERT);
    }

    #[tokio::test]
    async fn get_activity_reads_only_this_agents_rows() {
        let state = test_state();
        let (mine, _) = connect_agent(&state, "Cursor");
        let (other, _) = connect_agent(&state, "Codex");
        crate::agent_mcp::log_activity(
            &state,
            &mine,
            "notify",
            String::new(),
            crate::storage::AgentActivityOutcome::Ok,
            Some("Done.".to_string()),
            None,
        );
        crate::agent_mcp::log_activity(
            &state,
            &other,
            "switch_scene",
            String::new(),
            crate::storage::AgentActivityOutcome::Refused,
            None,
            None,
        );
        let outcome = get_activity(&state, &mine, json!({})).await;
        let calls = outcome.structured.unwrap()["calls"].clone();
        assert_eq!(calls.as_array().unwrap().len(), 1);
        assert_eq!(calls[0]["tool"], "notify");
        assert_eq!(calls[0]["outcome"], "ok");
        assert!(calls[0].get("agentId").is_none(), "allowlisted");
        let empty = get_activity(&state, &other, json!({ "limit": 0 })).await;
        assert_eq!(
            empty.structured.unwrap()["calls"].as_array().unwrap().len(),
            1
        );
    }
}

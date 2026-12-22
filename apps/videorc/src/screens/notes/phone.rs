//! Live read-only Notes publishing to the paired Phone Remote (`remote_lan`).
//!
//! Off until the user enables "Show notes on phone" in Settings → Remote.
//! When off, every hook below is a single boolean check with zero allocations
//! and zero RPCs. When on, edits are debounced (~120 ms) and teleprompter
//! playback ticks are throttled (~250 ms) while state transitions and jumps
//! publish immediately. Note text is never written to logs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Global, Task};
use serde_json::json;
use videorc_app_core::notes::{self, FontScale, prompter::PlayState};
use videorc_app_core::settings_page::remote::RemoteLanStatus;
use videorc_app_core::{BackendClient, BackendEvent, Studio};

use super::frame::NotesFrame;

const EDIT_DEBOUNCE: Duration = Duration::from_millis(120);
const PROMPTER_THROTTLE: Duration = Duration::from_millis(250);

/// Snapshot of the desktop teleprompter sent to the phone so it follows along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrompterUpdate {
    pub state: PlayState,
    pub place_bytes: usize,
    pub progress: u32,
    pub words_per_minute: u32,
    pub count: Option<u32>,
}

struct PhoneNotes {
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
    frame: NotesFrame,
    enabled: bool,
    pending_edit: Option<Task<()>>,
    last_prompter_at: Option<Instant>,
    last_prompter_state: Option<PlayState>,
    last_prompter_count: Option<u32>,
}

impl Global for PhoneNotes {}

/// Start watching `remote.lan.status` so Notes publish to paired phones only
/// while the user has turned "Show notes on phone" on.
pub fn install(
    cx: &mut App,
    frame: NotesFrame,
    studio: Arc<Studio<BackendClient>>,
    runtime: tokio::runtime::Handle,
) {
    cx.set_global(PhoneNotes {
        studio: studio.clone(),
        runtime,
        frame,
        enabled: false,
        pending_edit: None,
        last_prompter_at: None,
        last_prompter_state: None,
        last_prompter_count: None,
    });

    // Initial read once the backend is connected, and again on reconnect.
    fetch_status(cx);

    let mut events = studio.backend().subscribe();
    cx.spawn(async move |cx| {
        loop {
            let event = events.recv().await;
            if matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                break;
            }
            match event {
                Ok(BackendEvent::Untyped {
                    ref event,
                    ref payload,
                }) if event == "remote.lan.status" => {
                    if let Ok(status) = serde_json::from_value::<RemoteLanStatus>(payload.clone()) {
                        cx.update(|cx| apply_status(&status, cx));
                    }
                }
                Ok(BackendEvent::ConnectionClosed { .. }) => {
                    cx.update(|cx| set_enabled(false, cx));
                }
                Ok(
                    BackendEvent::Ready(_)
                    | BackendEvent::EventsLagged(_)
                    | BackendEvent::ClientLagged { .. },
                )
                | Err(_) => {
                    cx.update(fetch_status);
                }
                _ => {}
            }
        }
    })
    .detach();
}

fn fetch_status(cx: &mut App) {
    let Some(state) = cx.try_global::<PhoneNotes>() else {
        return;
    };
    let client = state.studio.backend().clone();
    let runtime = state.runtime.clone();
    cx.spawn(async move |cx| {
        let answer = runtime
            .spawn(async move { client.request("remote.lan.status", json!({})).await })
            .await
            .ok()
            .and_then(Result::ok);
        if let Some(value) = answer
            && let Ok(status) = serde_json::from_value::<RemoteLanStatus>(value)
        {
            cx.update(|cx| apply_status(&status, cx));
        }
    })
    .detach();
}

fn apply_status(status: &RemoteLanStatus, cx: &mut App) {
    set_enabled(status.enabled && status.notes_enabled, cx);
}

fn state_mut(cx: &mut App) -> Option<&mut PhoneNotes> {
    cx.has_global::<PhoneNotes>()
        .then(|| cx.global_mut::<PhoneNotes>())
}

fn set_enabled(next: bool, cx: &mut App) {
    let Some(state) = state_mut(cx) else {
        return;
    };
    let was = state.enabled;
    state.enabled = next;
    if !next {
        state.pending_edit = None;
        state.last_prompter_at = None;
        state.last_prompter_state = None;
        state.last_prompter_count = None;
        return;
    }
    if !was {
        sync_current(cx);
    }
}

/// Push the current Notes text (and teleprompter position if playing) when
/// sharing turns on or the backend reconnects. When the local note is empty
/// and no teleprompter is active, nothing needs to be sent (the backend
/// already starts empty when Notes turns on).
fn sync_current(cx: &mut App) {
    if let Some(window) = super::window::view(cx) {
        let snapshot = window
            .update(cx, |notes, window, cx| notes.phone_snapshot(window, cx))
            .ok()
            .flatten();
        if let Some((text, scale, prompter)) = snapshot {
            if !text.is_empty() || prompter.is_some() {
                send_now(&text, scale, prompter, cx);
            }
            return;
        }
    }
    let Some(frame) = cx.try_global::<PhoneNotes>().map(|s| s.frame.clone()) else {
        return;
    };
    if let Ok((text, scale)) = notes::load(&frame.prefs())
        && !text.is_empty()
    {
        send_now(&text, scale, None, cx);
    }
}

/// Fast check so 60 Hz teleprompter ticks avoid cloning note text while Notes
/// on phone is off.
pub fn is_enabled(cx: &App) -> bool {
    cx.try_global::<PhoneNotes>().is_some_and(|s| s.enabled)
}

/// Fast check before reading/cloning note text on a 60 Hz teleprompter tick.
pub fn wants_prompter_tick(state: PlayState, count: Option<u32>, force: bool, cx: &App) -> bool {
    let Some(phone) = cx.try_global::<PhoneNotes>() else {
        return false;
    };
    if !phone.enabled {
        return false;
    }
    if force || phone.last_prompter_state != Some(state) || phone.last_prompter_count != count {
        return true;
    }
    phone
        .last_prompter_at
        .is_none_or(|at| Instant::now().saturating_duration_since(at) >= PROMPTER_THROTTLE)
}

/// Editor text or size changed: debounced so rapid typing sends one frame.
pub fn publish_editor(text: &str, scale: FontScale, cx: &mut App) {
    let Some(state) = state_mut(cx) else {
        return;
    };
    if !state.enabled {
        return;
    }
    let text = text.to_string();
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(EDIT_DEBOUNCE).await;
        cx.update(|cx| send_now(&text, scale, None, cx));
    });
    if let Some(state) = state_mut(cx) {
        state.pending_edit = Some(task);
    }
}

/// Editor text or size changed and should reach the phone immediately (for
/// example when leaving Play mode or after Retry).
pub fn publish_editor_now(text: &str, scale: FontScale, cx: &mut App) {
    let Some(state) = state_mut(cx) else {
        return;
    };
    if !state.enabled {
        return;
    }
    state.pending_edit = None;
    state.last_prompter_at = None;
    state.last_prompter_state = None;
    state.last_prompter_count = None;
    send_now(text, scale, None, cx);
}

/// Teleprompter state or position changed. Set `force = true` for state
/// transitions, jumps, pace changes, or text edits while playing; `force = false`
/// for the 60 Hz animation tick (throttled to ~4 Hz).
pub fn publish_prompter(
    text: &str,
    scale: FontScale,
    update: PrompterUpdate,
    force: bool,
    cx: &mut App,
) {
    let Some(state) = state_mut(cx) else {
        return;
    };
    if !state.enabled {
        return;
    }
    let now = Instant::now();
    let state_changed = state.last_prompter_state != Some(update.state)
        || state.last_prompter_count != update.count;
    if !force
        && !state_changed
        && state
            .last_prompter_at
            .is_some_and(|at| now.saturating_duration_since(at) < PROMPTER_THROTTLE)
    {
        return;
    }
    state.pending_edit = None;
    state.last_prompter_at = Some(now);
    state.last_prompter_state = Some(update.state);
    state.last_prompter_count = update.count;
    send_now(text, scale, Some(update), cx);
}

fn send_now(text: &str, scale: FontScale, prompter: Option<PrompterUpdate>, cx: &mut App) {
    let Some(state) = cx.try_global::<PhoneNotes>() else {
        return;
    };
    if !state.enabled {
        return;
    }
    let client = state.studio.backend().clone();
    let runtime = state.runtime.clone();
    let payload = build_payload(text, scale, prompter);
    runtime.spawn(async move {
        // Never log `payload` or `text`: Notes stay off disk logs.
        let _ = client.request("remote.lan.notes.publish", payload).await;
    });
}

fn play_state_wire(state: PlayState) -> &'static str {
    match state {
        PlayState::Counting => "counting",
        PlayState::Playing => "playing",
        PlayState::Paused => "paused",
        PlayState::Ended => "ended",
    }
}

/// Convert a UTF-8 byte offset in `text` to a UTF-16 code-unit offset matching
/// JavaScript `String.prototype.length` on the phone remote.
fn utf16_offset(text: &str, byte_offset: usize) -> usize {
    let mut end = byte_offset.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].encode_utf16().count()
}

fn build_payload(
    text: &str,
    scale: FontScale,
    prompter: Option<PrompterUpdate>,
) -> serde_json::Value {
    let prompter = prompter.map(|p| {
        let mut obj = json!({
            "state": play_state_wire(p.state),
            "placeChars": utf16_offset(text, p.place_bytes),
            "progress": p.progress.min(1_000),
            "wordsPerMinute": p.words_per_minute,
        });
        if let Some(count) = p.count {
            obj["count"] = json!(count);
        }
        obj
    });
    json!({
        "text": text,
        "fontScale": scale.id(),
        "prompter": prompter,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offset_matches_javascript_indices_for_ascii_and_emoji() {
        let text = "Hello 👋\nNext line";
        // "Hello " is 6 bytes / 6 UTF-16 units; "👋" is 4 bytes / 2 UTF-16 units.
        let line_two_byte = text.find("Next").unwrap();
        assert_eq!(utf16_offset(text, line_two_byte), 9);
        // Mid-character byte offset clamps safely backward.
        assert_eq!(utf16_offset(text, 7), 6);
        assert_eq!(utf16_offset(text, 999), text.encode_utf16().count());
    }

    #[test]
    fn payload_omits_prompter_in_edit_mode_and_encodes_it_when_playing() {
        let edit = build_payload("Line one", FontScale::Lg, None);
        assert_eq!(edit["text"], "Line one");
        assert_eq!(edit["fontScale"], "lg");
        assert!(edit["prompter"].is_null());

        let playing = build_payload(
            "Line one\nLine two",
            FontScale::Xl,
            Some(PrompterUpdate {
                state: PlayState::Counting,
                place_bytes: 9,
                progress: 500,
                words_per_minute: 150,
                count: Some(3),
            }),
        );
        assert_eq!(playing["prompter"]["state"], "counting");
        assert_eq!(playing["prompter"]["placeChars"], 9);
        assert_eq!(playing["prompter"]["progress"], 500);
        assert_eq!(playing["prompter"]["wordsPerMinute"], 150);
        assert_eq!(playing["prompter"]["count"], 3);
    }
}

//! Live read-only Notes publishing to the paired Phone Remote (`remote_lan`).
//!
//! Off until the user enables "Show notes on phone" in Settings -> Remote.
//! When off, every hook below is a single boolean check with zero allocations
//! and zero RPCs. When on, edits are debounced (~120 ms) and teleprompter
//! playback ticks are throttled (~250 ms) while state transitions and jumps
//! publish immediately. Publishes run strictly in order through one latest-wins
//! worker, and teleprompter ticks omit unchanged note text so playback sends
//! only the current reading offset. Note text is never written to logs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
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

struct PublishJob {
    /// `Some` when text or font scale changed (or on initial/reconnect sync);
    /// `None` for position-only teleprompter ticks.
    full: Option<(String, FontScale)>,
    prompter_wire: Option<serde_json::Value>,
}

impl PublishJob {
    fn into_payload(self) -> serde_json::Value {
        match self.full {
            Some((text, scale)) => json!({
                "text": text,
                "fontScale": scale.id(),
                "prompter": self.prompter_wire,
            }),
            None => json!({
                "prompter": self.prompter_wire,
            }),
        }
    }
}

struct PublishQueue {
    pending: StdMutex<Option<PublishJob>>,
    notify: tokio::sync::Notify,
    /// Set when a backend publish RPC fails so the next publish resends the
    /// full note text instead of a position-only delta.
    needs_full_resync: AtomicBool,
}

impl PublishQueue {
    fn new() -> Self {
        Self {
            pending: StdMutex::new(None),
            notify: tokio::sync::Notify::new(),
            needs_full_resync: AtomicBool::new(false),
        }
    }

    /// Replace any unsent job with the latest snapshot, preserving an unsent
    /// full-text change if a position-only prompter tick arrives before the
    /// worker dispatches it.
    fn push(&self, job: PublishJob) {
        let mut slot = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let merged_full = job
            .full
            .or_else(|| slot.as_mut().and_then(|prev| prev.full.take()));
        *slot = Some(PublishJob {
            full: merged_full,
            prompter_wire: job.prompter_wire,
        });
        drop(slot);
        self.notify.notify_one();
    }

    fn record_error(&self, failed_full: Option<(String, FontScale)>) {
        let mut slot = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pending) = slot.as_mut() {
            if pending.full.is_some() {
                return;
            }
            if let Some(full) = failed_full {
                pending.full = Some(full);
                return;
            }
        }
        self.needs_full_resync.store(true, Ordering::Release);
    }

    fn take_error(&self) -> bool {
        self.needs_full_resync.swap(false, Ordering::AcqRel)
    }

    fn clear(&self) {
        let mut slot = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = None;
        self.needs_full_resync.store(false, Ordering::Release);
    }

    fn take(&self) -> Option<PublishJob> {
        let mut slot = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slot.take()
    }
}

enum PublishSink {
    Backend {
        studio: Arc<Studio<BackendClient>>,
        runtime: tokio::runtime::Handle,
        frame: NotesFrame,
        queue: Arc<PublishQueue>,
    },
    #[cfg(test)]
    TestRecorder {
        recorded: Arc<StdMutex<Vec<serde_json::Value>>>,
        needs_full_resync: Arc<AtomicBool>,
    },
}

impl PublishSink {
    fn backend_client(&self) -> Option<(Arc<BackendClient>, tokio::runtime::Handle)> {
        match self {
            Self::Backend {
                studio, runtime, ..
            } => Some((studio.backend().clone(), runtime.clone())),
            #[cfg(test)]
            Self::TestRecorder { .. } => None,
        }
    }

    fn frame(&self) -> Option<NotesFrame> {
        match self {
            Self::Backend { frame, .. } => Some(frame.clone()),
            #[cfg(test)]
            Self::TestRecorder { .. } => None,
        }
    }

    fn clear_queue(&self) {
        match self {
            Self::Backend { queue, .. } => queue.clear(),
            #[cfg(test)]
            Self::TestRecorder {
                needs_full_resync, ..
            } => needs_full_resync.store(false, Ordering::Release),
        }
    }

    fn take_error(&self) -> bool {
        match self {
            Self::Backend { queue, .. } => queue.take_error(),
            #[cfg(test)]
            Self::TestRecorder {
                needs_full_resync, ..
            } => needs_full_resync.swap(false, Ordering::AcqRel),
        }
    }
}

struct PhoneNotes {
    sink: PublishSink,
    enabled: bool,
    pending_edit: Option<Task<()>>,
    last_prompter_at: Option<Instant>,
    last_prompter_state: Option<PlayState>,
    last_prompter_count: Option<u32>,
    last_queued_text: Option<String>,
    last_queued_scale: Option<FontScale>,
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
    let queue = Arc::new(PublishQueue::new());
    let worker_queue = queue.clone();
    let worker_client = studio.backend().clone();
    runtime.spawn(async move {
        loop {
            let Some(job) = worker_queue.take() else {
                worker_queue.notify.notified().await;
                continue;
            };
            let full_for_retry = job.full.clone();
            let payload = job.into_payload();
            // Never log `payload` or `text`: Notes stay off disk logs.
            if worker_client
                .request("remote.lan.notes.publish", payload)
                .await
                .is_err()
            {
                worker_queue.record_error(full_for_retry);
            }
        }
    });

    cx.set_global(PhoneNotes {
        sink: PublishSink::Backend {
            studio: studio.clone(),
            runtime,
            frame,
            queue,
        },
        enabled: false,
        pending_edit: None,
        last_prompter_at: None,
        last_prompter_state: None,
        last_prompter_count: None,
        last_queued_text: None,
        last_queued_scale: None,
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

#[cfg(test)]
pub(super) fn install_test_recorder(cx: &mut App) -> Arc<StdMutex<Vec<serde_json::Value>>> {
    let recorded = Arc::new(StdMutex::new(Vec::new()));
    cx.set_global(PhoneNotes {
        sink: PublishSink::TestRecorder {
            recorded: recorded.clone(),
            needs_full_resync: Arc::new(AtomicBool::new(false)),
        },
        enabled: true,
        pending_edit: None,
        last_prompter_at: None,
        last_prompter_state: None,
        last_prompter_count: None,
        last_queued_text: None,
        last_queued_scale: None,
    });
    recorded
}

fn fetch_status(cx: &mut App) {
    let Some((client, runtime)) = cx
        .try_global::<PhoneNotes>()
        .and_then(|state| state.sink.backend_client())
    else {
        return;
    };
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
        state.last_queued_text = None;
        state.last_queued_scale = None;
        state.sink.clear_queue();
        return;
    }
    if !was {
        state.last_queued_text = None;
        state.last_queued_scale = None;
        sync_current(cx);
    }
}

/// Push the current Notes text (and teleprompter position if playing) when
/// sharing turns on or the backend reconnects. Always publishes even when the
/// note is empty so a note cleared during a dropped socket never lingers on
/// a backend that stayed up.
fn sync_current(cx: &mut App) {
    if let Some(window) = super::window::view(cx) {
        let snapshot = window
            .update(cx, |notes, window, cx| notes.phone_snapshot(window, cx))
            .ok()
            .flatten();
        if let Some((text, scale, prompter)) = snapshot {
            send_now(&text, scale, prompter, true, cx);
            return;
        }
    }
    let Some(frame) = cx.try_global::<PhoneNotes>().and_then(|s| s.sink.frame()) else {
        return;
    };
    if let Ok((text, scale)) = notes::load(&frame.prefs()) {
        send_now(&text, scale, None, true, cx);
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
        cx.update(|cx| send_now(&text, scale, None, false, cx));
    });
    if let Some(state) = state_mut(cx) {
        state.pending_edit = Some(task);
    }
}

/// Editor text or size changed and should reach the phone immediately (for
/// example when leaving Play mode, closing a playing Notes window, or Retry).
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
    send_now(text, scale, None, false, cx);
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
    send_now(text, scale, Some(update), false, cx);
}

fn send_now(
    text: &str,
    scale: FontScale,
    prompter: Option<PrompterUpdate>,
    force_full: bool,
    cx: &mut App,
) {
    let Some(state) = state_mut(cx) else {
        return;
    };
    if !state.enabled {
        return;
    }
    let had_error = state.sink.take_error();
    let text_changed =
        state.last_queued_text.as_deref() != Some(text) || state.last_queued_scale != Some(scale);
    let include_full = force_full || had_error || text_changed || prompter.is_none();
    if text_changed {
        state.last_queued_text = Some(text.to_string());
        state.last_queued_scale = Some(scale);
    }
    let prompter_wire = prompter.map(|p| build_prompter_wire(text, p));
    let job = PublishJob {
        full: include_full.then(|| (text.to_string(), scale)),
        prompter_wire,
    };
    match &state.sink {
        PublishSink::Backend { queue, .. } => queue.push(job),
        #[cfg(test)]
        PublishSink::TestRecorder { recorded, .. } => {
            recorded
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(job.into_payload());
        }
    }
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

fn build_prompter_wire(text: &str, p: PrompterUpdate) -> serde_json::Value {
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
}

#[cfg(test)]
fn build_payload(
    text: &str,
    scale: FontScale,
    prompter: Option<PrompterUpdate>,
) -> serde_json::Value {
    PublishJob {
        full: Some((text.to_string(), scale)),
        prompter_wire: prompter.map(|p| build_prompter_wire(text, p)),
    }
    .into_payload()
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

    #[test]
    fn publish_queue_preserves_unsent_text_when_coalescing_position_tick() {
        let queue = PublishQueue::new();
        queue.push(PublishJob {
            full: Some(("Updated script".into(), FontScale::Xl)),
            prompter_wire: Some(json!({ "state": "playing", "placeChars": 0 })),
        });
        queue.push(PublishJob {
            full: None,
            prompter_wire: Some(json!({ "state": "playing", "placeChars": 12 })),
        });
        let payload = queue.take().expect("coalesced job").into_payload();
        assert_eq!(payload["text"], "Updated script");
        assert_eq!(payload["fontScale"], "xl");
        assert_eq!(payload["prompter"]["placeChars"], 12);
    }

    #[test]
    fn publish_queue_recovers_full_text_after_rpc_error() {
        let queue = PublishQueue::new();
        // Case 1: a position-only tick queued while the full-text RPC was in
        // flight and failed is upgraded in place with the failed full text.
        queue.push(PublishJob {
            full: None,
            prompter_wire: Some(json!({ "state": "playing", "placeChars": 18 })),
        });
        queue.record_error(Some(("Recovered script".into(), FontScale::Lg)));
        assert!(!queue.take_error());
        let upgraded = queue.take().expect("upgraded job").into_payload();
        assert_eq!(upgraded["text"], "Recovered script");
        assert_eq!(upgraded["fontScale"], "lg");
        assert_eq!(upgraded["prompter"]["placeChars"], 18);

        // Case 2: nothing queued when the RPC fails -> sets needs_full_resync
        // so the next send_now includes full text.
        queue.record_error(Some(("Recovered script".into(), FontScale::Lg)));
        assert!(queue.take_error());
        assert!(!queue.take_error());
    }

    #[gpui::test]
    fn prompter_ticks_omit_unchanged_text_after_first_publish(cx: &mut gpui::TestAppContext) {
        let recorded = cx.update(install_test_recorder);
        let text = "Opening line\nSecond line";
        cx.update(|cx| {
            publish_prompter(
                text,
                FontScale::Lg,
                PrompterUpdate {
                    state: PlayState::Playing,
                    place_bytes: 0,
                    progress: 0,
                    words_per_minute: 150,
                    count: None,
                },
                true,
                cx,
            );
            publish_prompter(
                text,
                FontScale::Lg,
                PrompterUpdate {
                    state: PlayState::Playing,
                    place_bytes: 13,
                    progress: 500,
                    words_per_minute: 150,
                    count: None,
                },
                true,
                cx,
            );
        });
        let frames = recorded.lock().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["text"], text);
        assert!(
            frames[1].get("text").is_none(),
            "second tick must omit unchanged text: {:?}",
            frames[1]
        );
        assert_eq!(frames[1]["prompter"]["placeChars"], 13);
        drop(frames);

        // After a failed publish RPC, the next tick must resend full text.
        cx.update(|cx| {
            if let Some(state) = state_mut(cx)
                && let PublishSink::TestRecorder {
                    needs_full_resync, ..
                } = &state.sink
            {
                needs_full_resync.store(true, Ordering::Release);
            }
            publish_prompter(
                text,
                FontScale::Lg,
                PrompterUpdate {
                    state: PlayState::Playing,
                    place_bytes: 16,
                    progress: 600,
                    words_per_minute: 150,
                    count: None,
                },
                true,
                cx,
            );
        });
        let frames = recorded.lock().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[2]["text"], text);
        assert_eq!(frames[2]["fontScale"], "lg");
        assert_eq!(frames[2]["prompter"]["placeChars"], 16);
    }
}

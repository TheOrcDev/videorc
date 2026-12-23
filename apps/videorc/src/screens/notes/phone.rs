//! Live read-only Notes publishing to the paired Phone Remote (`remote_lan`).
//!
//! Off until the user enables "Show notes on phone" in Settings -> Remote.
//! When off, every hook below is a single boolean check with zero allocations
//! and zero RPCs. When on, edits are debounced (~120 ms) and teleprompter
//! playback ticks are throttled (~250 ms) while state transitions and jumps
//! publish immediately. Publishes run strictly in order through one latest-wins
//! worker, teleprompter ticks omit unchanged note text so playback sends only
//! the current reading offset, and a failed publish retries briefly with full
//! text so the phone never stays behind. Note text is never written to logs.

use std::future::Future;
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
const RETRY_DELAY: Duration = Duration::from_millis(500);
const MAX_CONSECUTIVE_RETRIES: u32 = 3;

/// Snapshot of the desktop teleprompter sent to the phone so it follows along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrompterUpdate {
    pub state: PlayState,
    pub place_bytes: usize,
    pub progress: u32,
    pub words_per_minute: u32,
    pub count: Option<u32>,
}

#[derive(Clone)]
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

#[derive(Default)]
struct PublishQueueState {
    pending: Option<PublishJob>,
    /// Latest full `(text, scale)` queued since enable/clear. Attached inside
    /// `take()` after a publish failure so neither a delayed retry nor a
    /// subsequent position-only tick can omit unsent text.
    last_full: Option<(String, FontScale)>,
    /// Set under this lock when a publish fails; consumed atomically in
    /// `take()` so there is no gap between checking error state and pushing.
    needs_full_resync: bool,
    /// Bumped on `clear()` so an in-flight RPC that fails after Notes turns off
    /// never requeues stale text.
    generation: u64,
    /// Bumped on every `push()` (not on retry requeue) so new work always gets
    /// a fresh retry budget after earlier failures exhausted retries.
    work_seq: u64,
}

struct PublishQueue {
    state: StdMutex<PublishQueueState>,
    notify: tokio::sync::Notify,
}

impl PublishQueue {
    fn new() -> Self {
        Self {
            state: StdMutex::new(PublishQueueState::default()),
            notify: tokio::sync::Notify::new(),
        }
    }

    /// Replace any unsent job with the latest snapshot, preserving an unsent
    /// full-text change if a position-only prompter tick arrives before the
    /// worker dispatches it.
    fn push(&self, job: PublishJob) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(full) = &job.full {
            state.last_full = Some(full.clone());
        }
        let merged_full = job
            .full
            .or_else(|| state.pending.as_mut().and_then(|prev| prev.full.take()));
        state.pending = Some(PublishJob {
            full: merged_full,
            prompter_wire: job.prompter_wire,
        });
        state.work_seq = state.work_seq.wrapping_add(1);
        drop(state);
        self.notify.notify_one();
    }

    /// Record a failed publish RPC. If `clear()` ran while the RPC was in
    /// flight, drops the failure. Otherwise ensures the next dispatched job
    /// carries full text, requeues `failed_job` when nothing newer is waiting
    /// and `retry_last` is true, and reports whether the worker should sleep
    /// before its next attempt.
    fn record_error(
        &self,
        job_generation: u64,
        mut failed_job: PublishJob,
        retry_last: bool,
    ) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.generation != job_generation {
            return false;
        }
        state.needs_full_resync = true;
        if state.pending.is_none() && retry_last {
            if failed_job.full.is_none() {
                failed_job.full = state.last_full.clone();
            }
            state.pending = Some(failed_job);
        }
        state.pending.is_some()
    }

    fn clear(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.last_full = None;
        state.needs_full_resync = false;
        drop(state);
        self.notify.notify_one();
    }

    fn take(&self) -> Option<(u64, u64, PublishJob)> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut job = state.pending.take()?;
        if job.full.is_some() {
            state.needs_full_resync = false;
        } else if state.needs_full_resync {
            job.full = state.last_full.clone();
            state.needs_full_resync = false;
        }
        Some((state.generation, state.work_seq, job))
    }
}

async fn run_publish_worker<F, Fut>(queue: Arc<PublishQueue>, retry_delay: Duration, mut send: F)
where
    F: FnMut(serde_json::Value) -> Fut,
    Fut: Future<Output = Result<(), ()>>,
{
    let mut consecutive_failures: u32 = 0;
    let mut last_work_seq: Option<u64> = None;
    loop {
        let Some((generation, work_seq, job)) = queue.take() else {
            queue.notify.notified().await;
            continue;
        };
        if last_work_seq != Some(work_seq) {
            consecutive_failures = 0;
            last_work_seq = Some(work_seq);
        }
        let retry_job = job.clone();
        // Never log `payload` or `text`: Notes stay off disk logs.
        if send(job.into_payload()).await.is_ok() {
            consecutive_failures = 0;
            continue;
        }
        consecutive_failures = consecutive_failures.saturating_add(1);
        let retry_last = consecutive_failures <= MAX_CONSECUTIVE_RETRIES;
        if queue.record_error(generation, retry_job, retry_last) {
            tokio::select! {
                _ = tokio::time::sleep(retry_delay) => {}
                _ = queue.notify.notified() => {}
            }
        }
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
        queue: Arc<PublishQueue>,
        recorded: Arc<StdMutex<Vec<serde_json::Value>>>,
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
            Self::TestRecorder { queue, .. } => queue.clear(),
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
        run_publish_worker(worker_queue, RETRY_DELAY, move |payload| {
            let client = worker_client.clone();
            async move {
                client
                    .request("remote.lan.notes.publish", payload)
                    .await
                    .map(|_| ())
                    .map_err(|_| ())
            }
        })
        .await;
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
            queue: Arc::new(PublishQueue::new()),
            recorded: recorded.clone(),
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
    let text_changed =
        state.last_queued_text.as_deref() != Some(text) || state.last_queued_scale != Some(scale);
    let include_full = force_full || text_changed || prompter.is_none();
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
        PublishSink::TestRecorder { queue, recorded } => {
            queue.push(job);
            if let Some((_, _, taken)) = queue.take() {
                recorded
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(taken.into_payload());
            }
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
    use std::sync::atomic::{AtomicUsize, Ordering};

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
        let (_, _, job) = queue.take().expect("coalesced job");
        let payload = job.into_payload();
        assert_eq!(payload["text"], "Updated script");
        assert_eq!(payload["fontScale"], "xl");
        assert_eq!(payload["prompter"]["placeChars"], 12);
    }

    #[test]
    fn publish_worker_retries_failed_last_update_and_upgrades_subsequent_deltas() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = Arc::new(PublishQueue::new());
            let attempts = Arc::new(AtomicUsize::new(0));
            let delivered = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
            let (attempt_tx, mut attempt_rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
            let done_notify = Arc::new(tokio::sync::Notify::new());

            let w_queue = queue.clone();
            let w_attempts = attempts.clone();
            let w_delivered = delivered.clone();
            let w_done = done_notify.clone();
            let worker = tokio::spawn(async move {
                run_publish_worker(w_queue, Duration::from_millis(1), move |payload| {
                    let attempts = w_attempts.clone();
                    let delivered = w_delivered.clone();
                    let attempt_tx = attempt_tx.clone();
                    let done = w_done.clone();
                    async move {
                        let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = attempt_tx.send(n);
                        // Fail attempt 1 (last edit) and attempt 3 (new edit while playing).
                        if n == 1 || n == 3 {
                            return Err(());
                        }
                        delivered.lock().unwrap().push(payload);
                        done.notify_one();
                        Ok(())
                    }
                })
                .await;
            });

            // 1. A failed last update (with no later user action) is retried
            // automatically after RETRY_DELAY and delivers full text.
            queue.push(PublishJob {
                full: Some(("Final edit before pause".into(), FontScale::Lg)),
                prompter_wire: Some(json!({ "state": "paused", "placeChars": 5 })),
            });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("attempt 1 in time"),
                Some(1)
            );
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("retry attempt 2 in time"),
                Some(2)
            );
            tokio::time::timeout(Duration::from_secs(5), done_notify.notified())
                .await
                .expect("failed last update should retry and succeed");
            {
                let got = delivered.lock().unwrap();
                assert_eq!(got.len(), 1);
                assert_eq!(got[0]["text"], "Final edit before pause");
                assert_eq!(got[0]["prompter"]["state"], "paused");
            }

            // 2. A failed full-text publish followed by a position-only tick
            // upgrades the position-only tick with full text automatically.
            queue.push(PublishJob {
                full: Some(("Edited during playback".into(), FontScale::Xl)),
                prompter_wire: Some(json!({ "state": "playing", "placeChars": 0 })),
            });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("attempt 3 should run and fail"),
                Some(3)
            );
            queue.push(PublishJob {
                full: None,
                prompter_wire: Some(json!({ "state": "playing", "placeChars": 20 })),
            });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("upgraded attempt 4 in time"),
                Some(4)
            );
            tokio::time::timeout(Duration::from_secs(5), done_notify.notified())
                .await
                .expect("upgraded delta should deliver");
            {
                let got = delivered.lock().unwrap();
                assert_eq!(got.len(), 2);
                assert_eq!(got[1]["text"], "Edited during playback");
                assert_eq!(got[1]["fontScale"], "xl");
                assert_eq!(got[1]["prompter"]["placeChars"], 20);
            }

            // 3. Clearing while Notes turns off leaves no queued job and
            // triggers no further sends.
            queue.clear();
            assert!(queue.state.lock().unwrap().pending.is_none());
            assert!(
                tokio::time::timeout(Duration::from_millis(30), attempt_rx.recv())
                    .await
                    .is_err(),
                "no attempt should fire after clear"
            );

            worker.abort();
        });
    }

    #[test]
    fn publish_worker_stops_after_bounded_retries_and_drops_retry_on_clear() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = Arc::new(PublishQueue::new());
            let attempts = Arc::new(AtomicUsize::new(0));
            let (attempt_tx, mut attempt_rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
            let w_queue = queue.clone();
            let w_attempts = attempts.clone();
            let worker = tokio::spawn(async move {
                run_publish_worker(w_queue, Duration::from_millis(1), move |_payload| {
                    let attempts = w_attempts.clone();
                    let attempt_tx = attempt_tx.clone();
                    async move {
                        let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = attempt_tx.send(n);
                        Err(())
                    }
                })
                .await;
            });

            queue.push(PublishJob {
                full: Some(("Dead backend".into(), FontScale::Md)),
                prompter_wire: None,
            });
            // Wait explicitly for 1 initial attempt + MAX_CONSECUTIVE_RETRIES retries.
            let expected = (MAX_CONSECUTIVE_RETRIES + 1) as usize;
            for step in 1..=expected {
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                        .await
                        .expect("expected retry attempt in time"),
                    Some(step)
                );
            }
            // Let the worker finish record_error for the final attempt, then
            // verify it stops with no pending job and no further attempts.
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            assert!(queue.state.lock().unwrap().pending.is_none());
            assert!(
                tokio::time::timeout(Duration::from_millis(30), attempt_rx.recv())
                    .await
                    .is_err(),
                "worker must stop after MAX_CONSECUTIVE_RETRIES"
            );
            assert_eq!(attempts.load(Ordering::SeqCst), expected);

            // Clearing after an in-flight failure drops the retry completely.
            let generation = { queue.state.lock().unwrap().generation };
            queue.clear();
            assert!(!queue.record_error(
                generation,
                PublishJob {
                    full: Some(("Stale after off".into(), FontScale::Lg)),
                    prompter_wire: None,
                },
                true,
            ));
            assert!(queue.take().is_none());

            worker.abort();
        });
    }

    #[test]
    fn publish_worker_resets_retry_budget_when_new_work_arrives() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let queue = Arc::new(PublishQueue::new());
            let attempts = Arc::new(AtomicUsize::new(0));
            let delivered = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
            let (attempt_tx, mut attempt_rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
            let done_notify = Arc::new(tokio::sync::Notify::new());

            let w_queue = queue.clone();
            let w_attempts = attempts.clone();
            let w_delivered = delivered.clone();
            let w_done = done_notify.clone();
            let worker = tokio::spawn(async move {
                run_publish_worker(w_queue, Duration::from_millis(1), move |payload| {
                    let attempts = w_attempts.clone();
                    let delivered = w_delivered.clone();
                    let attempt_tx = attempt_tx.clone();
                    let done = w_done.clone();
                    async move {
                        let n = attempts.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = attempt_tx.send(n);
                        // Fail all 4 attempts for Edit 1 (1..=4) AND the first
                        // attempt for Edit 2 (5); succeed on Edit 2's retry (6).
                        if n <= 5 {
                            return Err(());
                        }
                        delivered.lock().unwrap().push(payload);
                        done.notify_one();
                        Ok(())
                    }
                })
                .await;
            });

            queue.push(PublishJob {
                full: Some(("First edit during outage".into(), FontScale::Md)),
                prompter_wire: None,
            });
            let expected_first = (MAX_CONSECUTIVE_RETRIES + 1) as usize;
            for step in 1..=expected_first {
                assert_eq!(
                    tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                        .await
                        .expect("first edit attempt in time"),
                    Some(step)
                );
            }
            for _ in 0..8 {
                tokio::task::yield_now().await;
            }
            assert!(
                queue.state.lock().unwrap().pending.is_none(),
                "first edit should exhaust its retry budget and stop"
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(30), attempt_rx.recv())
                    .await
                    .is_err(),
                "first edit must not exceed its retry budget"
            );

            // New edit arrives after retries were exhausted: its failure count
            // must reset so attempt 5 failing still triggers retry attempt 6.
            queue.push(PublishJob {
                full: Some(("New edit after outage".into(), FontScale::Lg)),
                prompter_wire: None,
            });
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("new edit attempt 5 in time"),
                Some(5)
            );
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), attempt_rx.recv())
                    .await
                    .expect("new edit retry attempt 6 in time"),
                Some(6)
            );
            tokio::time::timeout(Duration::from_secs(5), done_notify.notified())
                .await
                .expect("new edit must get a fresh retry budget and succeed on retry");
            let got = delivered.lock().unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(got[0]["text"], "New edit after outage");
            assert_eq!(got[0]["fontScale"], "lg");
            assert_eq!(attempts.load(Ordering::SeqCst), 6);

            worker.abort();
        });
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
    }
}

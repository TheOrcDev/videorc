//! `Studio::stop_of` (plan 265): a stop held to the session its caller saw
//! (the menu bar item's click) never stops another one.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
    PreviewScreenStartParams, PreviewScreenStatus, RecordingState, RecordingStatus, Scene,
    SessionStopParams, StartSessionParams,
};

use super::*;
use crate::client::methods::RemoteIntentAckParams;
use crate::client::{BackendEvent, RpcError};
use crate::studio::session::{StopOrigin, initial_status};
use crate::studio::test_support::Silent;

/// Counts `session.stop`, which answers idle, and names the livestream and
/// cloud requests it hears; everything else as `Silent`.
#[derive(Default)]
struct CountsStops {
    stops: AtomicUsize,
    livestream: Mutex<Vec<String>>,
    /// Holds each `session.stop` until the test lets go.
    gate: tokio::sync::Mutex<()>,
    /// The next `session.stop` fails.
    fail_next: AtomicBool,
    /// The session each `session.stop` named.
    named: Mutex<Vec<Option<String>>>,
    /// What the backend runs, when it is not what the Studio thinks: a stop
    /// that names another session answers with it.
    runs: Mutex<Option<RecordingStatus>>,
}

impl StudioBackend for CountsStops {
    async fn health(&self) -> Result<BackendHealth, RpcError> {
        Silent.health().await
    }
    async fn devices(&self) -> Result<DeviceList, RpcError> {
        Silent.devices().await
    }
    async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
        Silent.recording_status().await
    }
    async fn scene(&self) -> Result<Scene, RpcError> {
        Silent.scene().await
    }
    async fn settings_get(
        &self,
        params: UiSettingsGetParams,
    ) -> Result<UiSettingsSnapshot, RpcError> {
        Silent.settings_get(params).await
    }
    async fn settings_set(
        &self,
        params: UiSettingsSetParams,
    ) -> Result<UiSettingsChange, RpcError> {
        Silent.settings_set(params).await
    }
    async fn session_start(&self, params: StartSessionParams) -> Result<RecordingStatus, RpcError> {
        Silent.session_start(params).await
    }
    async fn session_stop(&self, params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.named
            .lock()
            .unwrap()
            .push(params.expected_session_id.clone());
        let _let_go = self.gate.lock().await;
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(RpcError::new("session.stop", "failed", "It did not stop."));
        }
        let runs = self.runs.lock().unwrap().clone();
        if let Some(runs) = runs
            && params.expected_session_id.is_some()
            && params.expected_session_id != runs.session_id
        {
            return Ok(runs);
        }
        Ok(initial_status())
    }
    async fn audio_processing_update(
        &self,
        params: AudioProcessingUpdateParams,
    ) -> Result<AudioProcessingUpdateResult, RpcError> {
        Silent.audio_processing_update(params).await
    }
    async fn remote_intent_ack(&self, params: RemoteIntentAckParams) -> Result<(), RpcError> {
        Silent.remote_intent_ack(params).await
    }
    async fn remote_surface_publish(&self, snapshot: Value) -> Result<(), RpcError> {
        Silent.remote_surface_publish(snapshot).await
    }
    async fn preview_screen_start(
        &self,
        params: PreviewScreenStartParams,
    ) -> Result<PreviewScreenStatus, RpcError> {
        Silent.preview_screen_start(params).await
    }
    async fn livestream_request(&self, method: &str, _params: Value) -> Result<Value, RpcError> {
        self.livestream.lock().unwrap().push(method.to_string());
        Err(RpcError::not_connected(method))
    }
}

fn recording_event(id: &str) -> BackendEvent {
    running_event(id, RecordingState::Recording)
}

fn running_event(id: &str, state: RecordingState) -> BackendEvent {
    BackendEvent::RecordingStatus(Box::new(running(id, state)))
}

fn running(id: &str, state: RecordingState) -> RecordingStatus {
    RecordingStatus {
        stream_url: matches!(state, RecordingState::Streaming)
            .then(|| "rtmp://127.0.0.1/live".to_string()),
        state,
        session_id: Some(id.to_string()),
        started_at: Some("2026-12-16T10:00:00Z".to_string()),
        ..initial_status()
    }
}

fn session(id: &str) -> Option<StopTarget> {
    Some(StopTarget::Session(id.to_string()))
}

/// Until a stop is marked (it waits on the start lock the test holds).
async fn until_stop_pending(studio: &Studio<CountsStops>) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !studio.snapshot().session.stop_pending {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the stop waits on the start lock");
}

fn live_talk_show(id: &str) -> crate::livestream::cloud_status::CloudStatus {
    crate::livestream::cloud_status::CloudStatus::from_value(&serde_json::json!({
        "show": { "id": id, "state": "live" },
        "room": { "phase": "open", "live": true }
    }))
    .expect("a cloud status")
}

/// A Studio whose backend reports a recording named `id`.
async fn recording(id: &str) -> (Arc<CountsStops>, Arc<Studio<CountsStops>>) {
    let backend = Arc::new(CountsStops::default());
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(recording_event(id)).await;
    assert!(studio.snapshot().session.phase.is_active(), "{id} runs");
    (backend, studio)
}

#[tokio::test]
async fn a_stop_for_an_ended_session_leaves_the_next_one_running() {
    let (backend, studio) = recording("b").await;
    // The click was for "a", which ended; "b" began since.
    let outcome = studio
        .request_stop_of(StopOrigin::MenuBar, session("a"))
        .await;
    // Stale, never `Stopped(true)`: it stopped nothing.
    assert_eq!(outcome, StopOutcome::Stale);
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0, "no session.stop");
    let snapshot = studio.snapshot();
    assert!(snapshot.session.phase.is_active(), "b still records");
    assert!(!snapshot.session.stop_pending, "no stop left pending");
}

#[tokio::test]
async fn a_stop_for_the_running_session_stops_it() {
    let (backend, studio) = recording("b").await;
    let outcome = studio
        .request_stop_of(StopOrigin::MenuBar, session("b"))
        .await;
    assert_eq!(outcome, StopOutcome::Stopped(true));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_unnamed_stop_stops_whatever_runs_as_the_studio_button_does() {
    let (backend, studio) = recording("b").await;
    assert_eq!(
        studio.request_stop(StopOrigin::MenuBar).await,
        StopOutcome::Stopped(true)
    );
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_check_runs_after_a_start_in_flight_has_answered() {
    // The stop is for "a", which runs when it is asked; a start holds the
    // start lock, and "b" replaces "a" before that start lets go.
    let (backend, studio) = recording("a").await;
    let start = studio.start_lock.lock().await;
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move {
            studio
                .request_stop_of(StopOrigin::MenuBar, session("a"))
                .await
        }
    });
    until_stop_pending(&studio).await;
    studio.handle_event(recording_event("b")).await;
    drop(start);
    // Stood down once the start let go: stale too.
    assert_eq!(stop.await.unwrap(), StopOutcome::Stale);
    assert_eq!(
        backend.stops.load(Ordering::SeqCst),
        0,
        "b is never stopped"
    );
    assert!(
        studio.snapshot().session.phase.is_active(),
        "b still records"
    );
}

#[tokio::test]
async fn a_question_asked_for_one_livestream_never_ends_the_next() {
    let (backend, studio) = recording("a").await;
    studio
        .handle_event(running_event("a", RecordingState::Streaming))
        .await;
    let asked = studio
        .request_stop_of(StopOrigin::MenuBar, session("a"))
        .await;
    assert!(matches!(asked, StopOutcome::Confirm(_)), "{asked:?}");
    // "End livestream" is answered while a start holds the start lock, and
    // "b" is live before it lets go.
    let start = studio.start_lock.lock().await;
    let confirm = tokio::spawn({
        let studio = studio.clone();
        async move { studio.confirm_stop().await }
    });
    until_stop_pending(&studio).await;
    studio
        .handle_event(running_event("b", RecordingState::Streaming))
        .await;
    drop(start);
    assert_eq!(confirm.await.unwrap(), (true, None));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0, "b stays live");
    assert!(studio.snapshot().session.phase.is_active());
}

#[tokio::test]
async fn a_question_s_session_never_reaches_the_next_question() {
    let (backend, studio) = recording("a").await;
    studio
        .handle_event(running_event("a", RecordingState::Streaming))
        .await;
    studio
        .request_stop_of(StopOrigin::MenuBar, session("a"))
        .await;
    studio.cancel_stop();
    studio
        .handle_event(running_event("b", RecordingState::Streaming))
        .await;
    // The Studio's own button asks about "b", and its answer stops "b".
    studio.request_stop(StopOrigin::Button).await;
    assert_eq!(studio.confirm_stop().await, (true, None));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stop_for_an_ended_livestream_asks_nothing_about_the_next() {
    let (backend, studio) = recording("b").await;
    studio
        .handle_event(running_event("b", RecordingState::Streaming))
        .await;
    let outcome = studio
        .request_stop_of(StopOrigin::MenuBar, session("a"))
        .await;
    assert_eq!(outcome, StopOutcome::Stale);
    assert!(studio.snapshot().session.stop_confirmation.is_none());
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_stop_that_joined_one_for_an_ended_session_still_stops() {
    let (backend, studio) = recording("a").await;
    let start = studio.start_lock.lock().await;
    let stale = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_of(session("a")).await }
    });
    until_stop_pending(&studio).await;
    studio.handle_event(recording_event("b")).await;
    // The Studio's own Stop, for "b", while the stale one still waits.
    let mut genuine = std::pin::pin!(studio.stop());
    assert!(
        futures_util::poll!(genuine.as_mut()).is_pending(),
        "it joins the stop on its way"
    );
    drop(start);
    assert!(genuine.await);
    assert!(stale.await.unwrap());
    assert_eq!(
        backend.stops.load(Ordering::SeqCst),
        1,
        "b is stopped, once"
    );
    assert!(!studio.snapshot().session.phase.is_active());
}

#[tokio::test]
async fn a_stop_for_one_session_never_takes_another_one_s_answer() {
    let (backend, studio) = recording("a").await;
    backend.fail_next.store(true, Ordering::SeqCst);
    let gate = backend.gate.lock().await;
    let mut first = std::pin::pin!(studio.stop_of(session("a")));
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "a's stop is out");
    // "b", started elsewhere, replaces "a" before that answer lands.
    studio.handle_event(recording_event("b")).await;
    let mut second = std::pin::pin!(studio.stop_of(session("b")));
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    drop(gate);
    assert_eq!(futures_util::join!(first, second), (false, true));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 2, "b's own stop ran");
}

#[tokio::test]
async fn two_stops_for_one_session_send_one_stop() {
    let (backend, studio) = recording("a").await;
    let start = studio.start_lock.lock().await;
    let mut first = std::pin::pin!(studio.stop_of(session("a")));
    let mut second = std::pin::pin!(studio.stop_of(session("a")));
    let mut unnamed = std::pin::pin!(studio.stop());
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    assert!(futures_util::poll!(second.as_mut()).is_pending());
    assert!(futures_util::poll!(unnamed.as_mut()).is_pending());
    drop(start);
    assert_eq!(
        futures_util::join!(first, second, unnamed),
        (true, true, true)
    );
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_stop_for_an_ended_session_never_ends_a_talk_show_begun_since() {
    let (backend, studio) = recording("a").await;
    let start = studio.start_lock.lock().await;
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_of(session("a")).await }
    });
    until_stop_pending(&studio).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(initial_status())))
        .await;
    studio.commit_cloud(live_talk_show("show-b")).await;
    backend.livestream.lock().unwrap().clear();
    drop(start);
    assert!(stop.await.unwrap());
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0);
    assert!(
        !backend
            .livestream
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "cloud.show.legs.end"),
        "the talk show stays on air"
    );
    assert!(!studio.snapshot().session.stop_pending);

    // A stop that names the show, and one that names nothing, still end it.
    for named in [Some(StopTarget::Show("show-b".to_string())), None] {
        backend.livestream.lock().unwrap().clear();
        studio.stop_of(named.clone()).await;
        assert!(
            backend
                .livestream
                .lock()
                .unwrap()
                .iter()
                .any(|method| method == "cloud.show.legs.end"),
            "{named:?}"
        );
    }
}

#[tokio::test]
async fn the_studio_s_stop_never_takes_the_answer_of_another_session_s_stop() {
    let (backend, studio) = recording("a").await;
    backend.fail_next.store(true, Ordering::SeqCst);
    let gate = backend.gate.lock().await;
    let mut first = std::pin::pin!(studio.stop_of(session("a")));
    assert!(futures_util::poll!(first.as_mut()).is_pending());
    studio.handle_event(recording_event("b")).await;
    // The Studio's own button names nothing, but it was pressed for "b".
    let mut button = std::pin::pin!(studio.stop());
    assert!(futures_util::poll!(button.as_mut()).is_pending());
    drop(gate);
    assert_eq!(futures_util::join!(first, button), (false, true));
    assert_eq!(
        *backend.named.lock().unwrap(),
        [Some("a".to_string()), Some("b".to_string())],
        "b's own stop ran, held to b"
    );
    assert!(!studio.snapshot().session.phase.is_active());
}

#[tokio::test]
async fn a_second_stop_for_one_session_shares_its_failure() {
    let (backend, studio) = recording("a").await;
    backend.fail_next.store(true, Ordering::SeqCst);
    let gate = backend.gate.lock().await;
    let mut named = std::pin::pin!(studio.stop_of(session("a")));
    let mut button = std::pin::pin!(studio.stop());
    assert!(futures_util::poll!(named.as_mut()).is_pending());
    assert!(futures_util::poll!(button.as_mut()).is_pending());
    drop(gate);
    assert_eq!(futures_util::join!(named, button), (false, false));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 1, "never sent again");
}

#[tokio::test]
async fn only_a_named_stop_names_its_session_to_the_backend() {
    let (backend, studio) = recording("a").await;
    assert!(studio.stop_of(session("a")).await);
    studio.handle_event(recording_event("b")).await;
    assert!(studio.stop().await);
    assert_eq!(
        *backend.named.lock().unwrap(),
        [Some("a".to_string()), None]
    );
}

#[tokio::test]
async fn a_session_that_took_the_backend_s_slot_is_left_running() {
    // "b" replaced "a" in the backend; its status has not reached the Studio.
    let (backend, studio) = recording("a").await;
    *backend.runs.lock().unwrap() = Some(running("b", RecordingState::Recording));
    assert!(studio.stop_of(session("a")).await);
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.status.session_id.as_deref(), Some("b"));
    assert!(snapshot.session.phase.is_active(), "b still records");
    assert!(!snapshot.session.stop_pending);
}

#[tokio::test]
async fn a_cancel_clicked_for_one_start_never_stops_a_later_session() {
    let backend = Arc::new(CountsStops::default());
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let begin = |studio: &Studio<CountsStops>| {
        assert!(
            studio
                .lock()
                .session
                .begin_start(SessionStartIntent::livestream(false))
        );
        studio.publish();
    };
    begin(&studio);
    // The menu's "Cancel livestream", before the backend named the session.
    let clicked = studio.snapshot().session.stop_target;
    assert_eq!(clicked, Some(StopTarget::Start(1)));
    let _ = studio
        .lock()
        .session
        .fail_start("No.".to_string(), Instant::now());
    // Another session runs since; and then another start.
    studio.handle_event(recording_event("b")).await;
    let cancel = || studio.request_stop_of(StopOrigin::MenuBar, clicked.clone());
    assert_eq!(cancel().await, StopOutcome::Stale);
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(initial_status())))
        .await;
    begin(&studio);
    assert_eq!(cancel().await, StopOutcome::Stale);
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0);
    let snapshot = studio.snapshot();
    assert!(snapshot.session.start_pending, "the new start goes on");
    assert!(!snapshot.session.stop_pending);
}

#[tokio::test]
async fn a_cancel_clicked_for_a_start_stops_the_session_it_became() {
    let backend = Arc::new(CountsStops::default());
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let start = studio.start_lock.lock().await;
    assert!(
        studio
            .lock()
            .session
            .begin_start(SessionStartIntent::RECORD)
    );
    studio.publish();
    let clicked = studio.snapshot().session.stop_target;
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_of(clicked).await }
    });
    until_stop_pending(&studio).await;
    let _ = studio
        .lock()
        .session
        .finish_start(running("a", RecordingState::Recording), Instant::now());
    drop(start);
    assert!(stop.await.unwrap());
    assert_eq!(*backend.named.lock().unwrap(), [Some("a".to_string())]);
    assert!(!studio.snapshot().session.phase.is_active());
}

/// "Cancel livestream" clicked during a start that fails with "a" running:
/// the sessions the backend was asked to stop. `adopts` is a failure that
/// does not say whether the start ran.
async fn cancel_of_a_start_that_failed(adopts: bool) -> Vec<Option<String>> {
    let backend = Arc::new(CountsStops::default());
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let start = studio.start_lock.lock().await;
    assert!(
        studio
            .lock()
            .session
            .begin_start(SessionStartIntent::livestream(false))
    );
    studio.publish();
    let clicked = studio.snapshot().session.stop_target;
    assert_eq!(clicked, Some(StopTarget::Start(1)));
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_of(clicked).await }
    });
    until_stop_pending(&studio).await;
    studio.lock().session.mark_start_sent();
    studio
        .handle_event(running_event("a", RecordingState::Streaming))
        .await;
    if adopts {
        studio.lock().session.adopt_started_session();
    }
    studio.refuse_start("No answer.".to_string(), false);
    drop(start);
    assert!(stop.await.unwrap());
    backend.named.lock().unwrap().clone()
}

#[tokio::test]
async fn a_cancel_still_stops_a_start_whose_answer_was_lost() {
    assert_eq!(
        cancel_of_a_start_that_failed(true).await,
        [Some("a".to_string())]
    );
    // Refused: the session that runs is another's.
    assert_eq!(cancel_of_a_start_that_failed(false).await, []);
}

#[tokio::test]
async fn a_cancel_of_a_start_never_sent_leaves_another_client_s_session() {
    let backend = Arc::new(CountsStops::default());
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let start = studio.start_lock.lock().await;
    assert!(
        studio
            .lock()
            .session
            .begin_start(SessionStartIntent::livestream(false))
    );
    studio.publish();
    let clicked = studio.snapshot().session.stop_target;
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_of(clicked).await }
    });
    until_stop_pending(&studio).await;
    // Another client's session starts while this one still prepares, and
    // then the start is refused before its request (an SRT Camera with no
    // signal).
    studio
        .handle_event(running_event("theirs", RecordingState::Recording))
        .await;
    assert!(studio.lock().session.abandon_start());
    drop(start);
    assert!(stop.await.unwrap());
    assert_eq!(*backend.named.lock().unwrap(), []);
    assert!(studio.snapshot().session.phase.is_active());
}

#[tokio::test]
async fn a_named_stop_never_goes_out_unnamed() {
    // A Studio that connects as the backend finalizes another's recording:
    // the status names no session, and no start here has one.
    let backend = Arc::new(CountsStops::default());
    let studio = Studio::new(backend.clone(), StudioConfig::default());
    let _ = studio.lock().session.apply_reported_status(
        RecordingStatus {
            state: RecordingState::Stopping,
            ..initial_status()
        },
        Instant::now(),
    );
    assert_eq!(studio.lock().session.stop_target(), None);
    assert!(studio.stop_of(Some(StopTarget::Start(0))).await);
    assert_eq!(*backend.named.lock().unwrap(), []);
    assert!(!studio.snapshot().session.stop_pending);
    // The Studio's own button still asks for whatever runs.
    assert!(studio.stop().await);
    assert_eq!(*backend.named.lock().unwrap(), [None]);
}

#[tokio::test]
async fn a_stop_shown_for_a_status_that_names_no_session_reaches_it() {
    let (backend, studio) = recording("a").await;
    let shown = {
        let mut inner = studio.lock();
        let _ = inner
            .session
            .apply_reported_status(initial_status(), Instant::now());
        assert!(inner.session.begin_start(SessionStartIntent::RECORD));
        let _ = inner
            .session
            .finish_start(running("b", RecordingState::Recording), Instant::now());
        // The backend finalizes "b" and names nothing.
        let _ = inner.session.apply_reported_status(
            RecordingStatus {
                state: RecordingState::Stopping,
                ..initial_status()
            },
            Instant::now(),
        );
        inner.session.stop_target()
    };
    assert_eq!(shown, Some(StopTarget::Start(1)));
    assert!(studio.stop_of(shown).await);
    assert_eq!(*backend.named.lock().unwrap(), [Some("b".to_string())]);
}

//! `Studio::stop_of` (plan 265): a stop held to the session its caller saw
//! (the menu bar item's click) never stops another one.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// Counts `session.stop`, which answers idle; everything else as `Silent`.
#[derive(Default)]
struct CountsStops {
    stops: AtomicUsize,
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
    async fn session_stop(&self, _params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        self.stops.fetch_add(1, Ordering::SeqCst);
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
}

fn recording_event(id: &str) -> BackendEvent {
    BackendEvent::RecordingStatus(Box::new(RecordingStatus {
        state: RecordingState::Recording,
        session_id: Some(id.to_string()),
        started_at: Some("2026-12-16T10:00:00Z".to_string()),
        ..initial_status()
    }))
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
        .request_stop_of(StopOrigin::MenuBar, Some("a".to_string()))
        .await;
    assert_eq!(outcome, StopOutcome::Stopped(true));
    assert_eq!(backend.stops.load(Ordering::SeqCst), 0, "no session.stop");
    let snapshot = studio.snapshot();
    assert!(snapshot.session.phase.is_active(), "b still records");
    assert!(!snapshot.session.stop_pending, "no stop left pending");
}

#[tokio::test]
async fn a_stop_for_the_running_session_stops_it() {
    let (backend, studio) = recording("b").await;
    let outcome = studio
        .request_stop_of(StopOrigin::MenuBar, Some("b".to_string()))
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
                .request_stop_of(StopOrigin::MenuBar, Some("a".to_string()))
                .await
        }
    });
    // The stop is marked and waits behind the start.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !studio.snapshot().session.stop_pending {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the stop waits on the start lock");
    studio.handle_event(recording_event("b")).await;
    drop(start);
    assert_eq!(stop.await.unwrap(), StopOutcome::Stopped(true));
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

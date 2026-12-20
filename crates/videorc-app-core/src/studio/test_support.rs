//! The view tests' Studio (plan 260 S1.6a part 6a): a snapshot read from a
//! [`Studio`] over a backend that answers nothing, so a fixture holds every
//! area's defaults whatever fields the snapshot grows, then made ready to
//! start (connected, bootstrapped, the recorder there, a saved Custom RTMP
//! destination at 1080p30).

use std::sync::Arc;

use serde_json::{Value, json};
use videorc_protocol::streaming::{StreamMode, StreamTargetSettings, StreamingSettings};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
    PreviewScreenStartParams, PreviewScreenStatus, RecordingStatus, Scene, SessionStopParams,
    StartSessionParams, ToolStatus, VideoPreset, VideoSettings,
};

use super::session::{SessionActivity, StopTarget, is_active_state};
use super::{
    Connection, HealthSummary, SessionPhase, Studio, StudioBackend, StudioConfig, StudioSnapshot,
};
use crate::client::RpcError;
use crate::client::methods::RemoteIntentAckParams;
use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};

/// A backend that answers nothing.
pub(crate) struct Silent;

impl StudioBackend for Silent {
    async fn health(&self) -> Result<BackendHealth, RpcError> {
        Err(RpcError::not_connected("health.ping"))
    }

    async fn devices(&self) -> Result<DeviceList, RpcError> {
        Err(RpcError::not_connected("devices.list"))
    }

    async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
        Err(RpcError::not_connected("recording.status"))
    }

    async fn scene(&self) -> Result<Scene, RpcError> {
        Err(RpcError::not_connected("scene.get"))
    }

    async fn settings_get(
        &self,
        _params: UiSettingsGetParams,
    ) -> Result<UiSettingsSnapshot, RpcError> {
        Err(RpcError::not_connected("ui.settings.get"))
    }

    async fn settings_set(
        &self,
        _params: UiSettingsSetParams,
    ) -> Result<UiSettingsChange, RpcError> {
        Err(RpcError::not_connected("ui.settings.set"))
    }

    async fn session_start(
        &self,
        _params: StartSessionParams,
    ) -> Result<RecordingStatus, RpcError> {
        Err(RpcError::not_connected("session.start"))
    }

    async fn session_stop(&self, _params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        Err(RpcError::not_connected("session.stop"))
    }

    async fn audio_processing_update(
        &self,
        _params: AudioProcessingUpdateParams,
    ) -> Result<AudioProcessingUpdateResult, RpcError> {
        Err(RpcError::not_connected("audio.processing.update"))
    }

    async fn remote_intent_ack(&self, _params: RemoteIntentAckParams) -> Result<(), RpcError> {
        Err(RpcError::not_connected("remote.intent.ack"))
    }

    async fn remote_surface_publish(&self, _snapshot: Value) -> Result<(), RpcError> {
        Err(RpcError::not_connected("remote.surface.publish"))
    }

    async fn preview_screen_start(
        &self,
        _params: PreviewScreenStartParams,
    ) -> Result<PreviewScreenStatus, RpcError> {
        Err(RpcError::not_connected("preview.screen.start"))
    }
}

/// A backend that answers nothing but the overlay layout
/// (`overlays.layout.get`) and the highlight on stream
/// (`comments.highlight.status`), each as set now (review of #3238).
pub(crate) struct ListsBackend {
    pub layout: std::sync::Mutex<Value>,
    pub highlight: std::sync::Mutex<Value>,
}

impl ListsBackend {
    pub(crate) fn new(layout: Value, highlight: Value) -> Self {
        Self {
            layout: std::sync::Mutex::new(layout),
            highlight: std::sync::Mutex::new(highlight),
        }
    }
}

impl StudioBackend for ListsBackend {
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
        Silent.session_stop(params).await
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

    async fn scene_request(&self, method: &'static str, _params: Value) -> Result<Value, RpcError> {
        if method == "overlays.layout.get" {
            return Ok(self.layout.lock().unwrap().clone());
        }
        Err(RpcError::not_connected(method))
    }

    async fn chat_request(&self, method: &'static str, _params: Value) -> Result<Value, RpcError> {
        if method == crate::chat::highlight_driver::STATUS_METHOD {
            return Ok(self.highlight.lock().unwrap().clone());
        }
        Err(RpcError::not_connected(method))
    }
}

/// A backend that answers nothing but `livestream_request`, which fails
/// `fails_left` times and then answers `answer` (counting every call).
pub(crate) struct ScriptedLivestream {
    pub fails_left: std::sync::atomic::AtomicUsize,
    pub answer: Value,
    pub calls: std::sync::atomic::AtomicUsize,
}

impl StudioBackend for ScriptedLivestream {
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
        Silent.session_stop(params).await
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

    async fn livestream_request(
        &self,
        method: &'static str,
        _params: Value,
    ) -> Result<Value, RpcError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // One caller at a time in these tests: a plain load and store.
        let left = self.fails_left.load(std::sync::atomic::Ordering::SeqCst);
        let failing = left > 0;
        if failing {
            self.fails_left
                .store(left - 1, std::sync::atomic::Ordering::SeqCst);
        }
        if failing {
            Err(RpcError::not_connected(method))
        } else {
            Ok(self.answer.clone())
        }
    }
}

/// A backend that answers nothing but `livestream_request`, which records
/// each method and its params and answers `answer`.
pub(crate) struct RecordingLivestream {
    pub requests: std::sync::Mutex<Vec<(String, Value)>>,
    pub answer: Result<Value, RpcError>,
}

impl RecordingLivestream {
    pub(crate) fn answering(answer: Result<Value, RpcError>) -> Self {
        Self {
            requests: std::sync::Mutex::new(Vec::new()),
            answer,
        }
    }

    pub(crate) fn requests(&self) -> Vec<(String, Value)> {
        self.requests.lock().unwrap().clone()
    }
}

impl StudioBackend for RecordingLivestream {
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
        Silent.session_stop(params).await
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

    async fn livestream_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.requests
            .lock()
            .unwrap()
            .push((method.to_string(), params));
        self.answer.clone()
    }
}

/// The snapshot a new Studio publishes: waiting for the backend.
pub(crate) fn fresh_snapshot() -> StudioSnapshot {
    Studio::new(Arc::new(Silent), StudioConfig::default()).snapshot()
}

/// `health.ping` answered, with or without the recorder.
pub(crate) fn health(ffmpeg: bool) -> HealthSummary {
    let mut summary = HealthSummary::default();
    summary.set_backend(BackendHealth {
        status: "ok".to_string(),
        version: "test".to_string(),
        platform: "darwin".to_string(),
        ffmpeg: ToolStatus {
            path: "/ffmpeg".to_string(),
            available: ffmpeg,
            version: None,
            message: None,
        },
        database_path: "/db".to_string(),
        secret_store_backend: "keychain".to_string(),
    });
    summary
}

/// A saved destination, as `Livestream → Setup` keeps it.
pub(crate) fn destination(id: &str, label: &str, enabled: bool) -> StreamTargetSettings {
    serde_json::from_value(json!({
        "id": id, "platform": "custom", "label": label, "enabled": enabled,
        "serverUrl": "rtmp://127.0.0.1/live", "streamKey": "k",
        "streamKeyPresent": true, "authMode": "manual-rtmp",
        "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
    }))
    .expect("a stream target")
}

/// The saved destinations, set on both the typed config and the document.
pub(crate) fn set_destinations(snapshot: &mut StudioSnapshot, targets: Vec<StreamTargetSettings>) {
    let enabled_target_ids = targets
        .iter()
        .filter(|target| target.enabled)
        .map(|target| target.id.clone())
        .collect();
    let streaming = StreamingSettings {
        enabled: true,
        mode: StreamMode::Single,
        targets,
        selected_target_id: None,
        default_output_preset: VideoPreset::Tutorial1080p30,
        default_bitrate_kbps: 6_000,
        enabled_target_ids,
    };
    snapshot.settings.capture_doc["streaming"] =
        serde_json::to_value(&streaming).expect("streaming settings");
    snapshot.settings.capture.streaming = Some(streaming);
}

/// Connected, bootstrapped, the recorder there, one Custom RTMP
/// destination on, 1080p30, nothing running.
pub(crate) fn ready_snapshot() -> StudioSnapshot {
    let mut snapshot = fresh_snapshot();
    snapshot.connection = Connection::Connected { pid: 1 };
    snapshot.connection_generation = 1;
    snapshot.bootstrapped = true;
    snapshot.health = health(true);
    snapshot.settings.hydrated = true;
    snapshot.sources.working_sources_reconciled = true;
    snapshot.settings.capture.video = VideoSettings {
        preset: VideoPreset::Tutorial1080p30,
        width: 1920,
        height: 1080,
        fps: 30,
        bitrate_kbps: 6_000,
    };
    set_destinations(
        &mut snapshot,
        vec![destination("custom", "Custom RTMP", true)],
    );
    snapshot
}

/// The session reads `status`, as the Studio would publish it.
pub(crate) fn set_status(snapshot: &mut StudioSnapshot, status: RecordingStatus) {
    snapshot.session.phase = SessionPhase::from_status(&status);
    snapshot.session.activity = SessionActivity::of(&status);
    snapshot.session.stop_target =
        is_active_state(&status.state).then(|| match &status.session_id {
            Some(id) => StopTarget::Session(id.clone()),
            None => StopTarget::Start(0),
        });
    snapshot.session.status = status;
}

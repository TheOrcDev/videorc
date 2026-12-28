//! What the Studio asks the backend for: the requests behind
//! `use-studio.tsx`'s bootstrap, start, stop and settings effects, as a
//! trait so the state machine runs against a scripted fake in tests and
//! against [`BackendClient`] in the app.

use std::future::Future;

use serde_json::Value;
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
    PreviewScreenStartParams, PreviewScreenStatus, RecordingStatus, Scene, SessionDetailListParams,
    SessionHealthEventsPage, SessionListPage, SessionListParams, SessionLogsPage,
    SessionStartReadiness, SessionStartReadyParams, SessionStopParams, SoundboardState,
    StartSessionParams, StreamScreen,
};

use crate::client::methods::Method;
use crate::client::methods::{
    AgentConfirmAnswer, AgentConfirmAnswerParams, AgentIntentAck, AgentIntentAckParams,
    AgentIntentListen, AgentIntentListenParams, AgentSurfacePublish, AgentsStatusGet,
    AudioProcessingUpdate, CloudShowResume, DevicesList, HealthPing, PreviewScreenStart,
    PreviewScreenStop, RecordingStatusGet, RemoteIntentAck, RemoteIntentAckParams,
    RemoteSurfacePublish, SceneGet, SessionHealthEventsList, SessionLogsList, SessionStart,
    SessionStartReady, SessionStop, SessionsList, SupportBundleExport,
};
use crate::client::{BackendClient, RpcError};
use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};

/// The backend, as the Studio uses it. Every method is one request; the
/// deadlines are the client's per-method ones.
pub trait StudioBackend: Send + Sync + 'static {
    /// The meters' own channel ([`BackendClient::levels`]): the latest
    /// `audio.levels`, typed. `None` for a backend without one (the tests'
    /// fakes), whose levels arrive as untyped events instead.
    fn levels(&self) -> Option<tokio::sync::watch::Receiver<Option<crate::client::LevelsReading>>> {
        None
    }
    fn health(&self) -> impl Future<Output = Result<BackendHealth, RpcError>> + Send;
    fn devices(&self) -> impl Future<Output = Result<DeviceList, RpcError>> + Send;
    fn recording_status(&self) -> impl Future<Output = Result<RecordingStatus, RpcError>> + Send;
    fn scene(&self) -> impl Future<Output = Result<Scene, RpcError>> + Send;
    fn settings_get(
        &self,
        params: UiSettingsGetParams,
    ) -> impl Future<Output = Result<UiSettingsSnapshot, RpcError>> + Send;
    fn settings_set(
        &self,
        params: UiSettingsSetParams,
    ) -> impl Future<Output = Result<UiSettingsChange, RpcError>> + Send;
    /// Whether a start sent now would wait for the last session
    /// (`session.start.ready`). A backend that can't say (a test fake) is
    /// ready.
    fn session_start_ready(
        &self,
        _params: SessionStartReadyParams,
    ) -> impl Future<Output = Result<SessionStartReadiness, RpcError>> + Send {
        async {
            Ok(SessionStartReadiness {
                ready: true,
                message: None,
            })
        }
    }
    fn session_start(
        &self,
        params: StartSessionParams,
    ) -> impl Future<Output = Result<RecordingStatus, RpcError>> + Send;
    /// S3.6b: `session.start` with the chosen recordings folder's
    /// capability in `output.outputDirectoryCapability` (the backend swaps
    /// it for the path; the Studio's credential never sends a path). A
    /// backend without it (a test fake) starts as [`Self::session_start`].
    fn session_start_into(
        &self,
        params: StartSessionParams,
        folder_capability: Option<String>,
    ) -> impl Future<Output = Result<RecordingStatus, RpcError>> + Send {
        let _ = folder_capability;
        self.session_start(params)
    }
    /// Plan 184 C5b: `cloud.show.resume`, the same start bound to the solo
    /// show that is live on Videorc Cloud, with the folder's capability as
    /// [`Self::session_start_into`] carries it. A backend without a cloud
    /// (a test fake) answers nothing.
    fn cloud_show_resume_into(
        &self,
        params: StartSessionParams,
        folder_capability: Option<String>,
    ) -> impl Future<Output = Result<RecordingStatus, RpcError>> + Send {
        let _ = (params, folder_capability);
        async { Err(RpcError::not_connected(CloudShowResume::NAME)) }
    }
    fn session_stop(
        &self,
        params: SessionStopParams,
    ) -> impl Future<Output = Result<RecordingStatus, RpcError>> + Send;
    /// Plan 220 S2.4c: the live microphone update for a running session
    /// (`requestRemoteMicrophoneMute` while a session runs).
    fn audio_processing_update(
        &self,
        params: AudioProcessingUpdateParams,
    ) -> impl Future<Output = Result<AudioProcessingUpdateResult, RpcError>> + Send;
    /// Plan 220 S2.4c: the ack of a relayed remote intent.
    fn remote_intent_ack(
        &self,
        params: RemoteIntentAckParams,
    ) -> impl Future<Output = Result<(), RpcError>> + Send;
    /// Plan 220 S2.4c: the remote surface the deck keys render.
    fn remote_surface_publish(
        &self,
        snapshot: Value,
    ) -> impl Future<Output = Result<(), RpcError>> + Send;
    /// Plan 209 S6: marks this socket as the Studio's agent-intent listener
    /// (`agent.intent.listen`). Connection-scoped.
    fn agent_intent_listen(&self) -> impl Future<Output = Result<(), RpcError>> + Send {
        async { Err(RpcError::not_connected(AgentIntentListen::NAME)) }
    }
    /// Plan 266 D2: the streamer's answer on an agent's ask card.
    fn agent_confirm_answer(
        &self,
        params: AgentConfirmAnswerParams,
    ) -> impl Future<Output = Result<(), RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(AgentConfirmAnswer::NAME)) }
    }
    /// Plan 209 S6: the ack of a relayed `agent.intent` (`agent.intent.ack`).
    fn agent_intent_ack(
        &self,
        params: AgentIntentAckParams,
    ) -> impl Future<Output = Result<(), RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(AgentIntentAck::NAME)) }
    }
    /// Plan 209 S6: publishes the allowlisted Studio surface for agents
    /// (`agent.surface.publish`).
    fn agent_surface_publish(
        &self,
        payload: Value,
    ) -> impl Future<Output = Result<(), RpcError>> + Send {
        let _ = payload;
        async { Err(RpcError::not_connected(AgentSurfacePublish::NAME)) }
    }
    /// Plan 209: reads `agents.status` so the surface publisher knows whether
    /// Agents is enabled on this connection.
    fn agents_status(&self) -> impl Future<Output = Result<Value, RpcError>> + Send {
        async { Err(RpcError::not_connected(AgentsStatusGet::NAME)) }
    }
    /// Plan 214 E2: Videorc Camera requests (`virtualCamera.status`,
    /// `virtualCamera.set { on }`) for `get_settings` / `update_settings`.
    fn virtual_camera_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S2.6c: the screen capture's start with the exclusion list,
    /// applied in place to a running capture (`preview.screen.start`).
    fn preview_screen_start(
        &self,
        params: PreviewScreenStartParams,
    ) -> impl Future<Output = Result<PreviewScreenStatus, RpcError>> + Send;
    /// Screen Off: the capture ends (`preview.screen.stop`).
    fn preview_screen_stop(
        &self,
    ) -> impl Future<Output = Result<PreviewScreenStatus, RpcError>> + Send {
        async { Err(RpcError::not_connected("preview.screen.stop")) }
    }
    /// Plan 220 S3.0f: the Library's first page, for the recovery after a
    /// reconnect (`recoverSessionRuntime`). A backend without a Library (a
    /// test fake) answers nothing, and the recovery reads the status alone.
    fn sessions_list(
        &self,
        params: SessionListParams,
    ) -> impl Future<Output = Result<SessionListPage, RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(SessionsList::NAME)) }
    }
    /// Plan 220 S3.0f: a session's health events, for the same recovery.
    fn session_health_events(
        &self,
        params: SessionDetailListParams,
    ) -> impl Future<Output = Result<SessionHealthEventsPage, RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(SessionHealthEventsList::NAME)) }
    }
    /// Plan 220 S3.0g: a session's log lines, for Health's recording log.
    fn session_logs(
        &self,
        params: SessionDetailListParams,
    ) -> impl Future<Output = Result<SessionLogsPage, RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(SessionLogsList::NAME)) }
    }
    /// Plan 220 S3.0g: one of Health's telemetry reads by its method name
    /// (`diagnostics.stats`, `preview.live.status` …), as the backend's
    /// JSON. A backend without them (a test fake) answers nothing.
    fn telemetry_read(
        &self,
        method: &'static str,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.0g: `diagnostics.supportBundle.export`.
    fn support_bundle_export(
        &self,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async { Err(RpcError::not_connected(SupportBundleExport::NAME)) }
    }
    /// Plan 220 S3.1a: `agents.stop`, the Session line's Stop; the answer
    /// is the agents' new status.
    fn agents_stop(&self) -> impl Future<Output = Result<Value, RpcError>> + Send {
        async { Err(RpcError::not_connected(super::AGENTS_STOP_METHOD)) }
    }
    /// Plan 220 S3.1f: `screens.list`, every takeover. A backend without
    /// them (a test fake) answers nothing.
    fn screens_list(&self) -> impl Future<Output = Result<Vec<StreamScreen>, RpcError>> + Send {
        async { Err(RpcError::not_connected("screens.list")) }
    }
    /// Plan 220 S3.1f: `screens.active`, the takeover on air or none.
    fn screens_active(
        &self,
    ) -> impl Future<Output = Result<Option<StreamScreen>, RpcError>> + Send {
        async { Err(RpcError::not_connected("screens.active")) }
    }
    /// Plan 220 S3.1f: `screens.activate`; the answer is the takeover.
    fn screens_activate(
        &self,
        screen_id: &str,
    ) -> impl Future<Output = Result<StreamScreen, RpcError>> + Send {
        let _ = screen_id;
        async { Err(RpcError::not_connected("screens.activate")) }
    }
    /// Plan 220 S3.1f: `screens.clear`.
    fn screens_clear(&self) -> impl Future<Output = Result<(), RpcError>> + Send {
        async { Err(RpcError::not_connected("screens.clear")) }
    }
    /// Plan 220 S3.1f: `sounds.list`, the whole soundboard.
    fn sounds_list(&self) -> impl Future<Output = Result<SoundboardState, RpcError>> + Send {
        async { Err(RpcError::not_connected("sounds.list")) }
    }
    /// Plan 220 S3.1f: `sounds.play`, `sounds.press` or `sounds.stop`
    /// ([`super::SoundAction::request`]).
    fn sounds_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.1g: live chat's requests by name (`liveChat.status`,
    /// `comments.highlight.status`, `.set` and `.clear`, `chatImages.cache`,
    /// `overlays.layout.get`), as the backend's JSON. A backend without them
    /// (a test fake) answers nothing.
    fn chat_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// The standing-by microphone (`audio.mic.arm`, `audio.mic.disarm`), as
    /// the backend's JSON. A backend without it (a test fake) answers
    /// nothing.
    fn microphone_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.1c: the session's sources (`session.sources.get`,
    /// `session.source.switch`), as the backend's JSON. A backend without
    /// them (a test fake) answers nothing.
    fn sources_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.1e: a scene switch's requests by name
    /// (`scene.layout.apply_preview` and `.apply_live`,
    /// `sources.resolve_app_window`, and the live proof's
    /// `compositor.status` and `diagnostics.stats`), as the backend's JSON.
    fn scene_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// [`Self::scene_request`], dropping `turn` once nothing sent later can
    /// reach the backend first. A backend that can't tell holds it until the
    /// answer: the order is kept, only slower.
    fn scene_request_with_turn(
        &self,
        method: &'static str,
        params: Value,
        turn: impl Send + 'static,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        async move {
            let answer = self.scene_request(method, params).await;
            drop(turn);
            answer
        }
    }
    /// Plan 220 S3.5a: the Livestream page's requests by name (the platform
    /// accounts, the stream keys, X Live), as the backend's JSON. A backend
    /// without them (a test fake) answers nothing.
    fn livestream_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.6c: the performance check's requests by name
    /// (`performance.check.get`, `.run`), as the backend's JSON. A backend
    /// without them (a test fake) answers nothing.
    fn performance_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 220 S3.9a: the captions' requests by name (`captions.start`,
    /// `.stop`, `.status.get`, `.overlay.set`, `.overlay.clear`,
    /// `.style.set`), as the backend's JSON. A backend without them (a test
    /// fake) answers nothing.
    fn captions_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Plan 260 S1.6a part 6c: the Clips ring's and the clip action's
    /// requests by name (`replay.status`, `clip.mark`), and cloud Clips'
    /// (`cloud.clips.*`, Output while a room is open), as the backend's
    /// JSON. A backend without them (a test fake) answers nothing, so the
    /// ring is never armed (Electron's failed `replay.status` read).
    fn clips_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
    /// Sidekick Live's requests by name (`cohost.settings.get`, `.set`) and
    /// the plan it needs (`entitlements.get`), as the backend's JSON: a
    /// remote's Sidekick key and the surface's Sidekick Live read them. A
    /// backend without them (a test fake) answers nothing.
    fn buddy_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, RpcError>> + Send {
        let _ = params;
        async move { Err(RpcError::not_connected(method)) }
    }
}

impl StudioBackend for BackendClient {
    fn levels(&self) -> Option<tokio::sync::watch::Receiver<Option<crate::client::LevelsReading>>> {
        Some(BackendClient::levels(self))
    }

    async fn health(&self) -> Result<BackendHealth, RpcError> {
        self.call::<HealthPing>(&()).await
    }

    async fn devices(&self) -> Result<DeviceList, RpcError> {
        self.call::<DevicesList>(&()).await
    }

    async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
        self.call::<RecordingStatusGet>(&()).await
    }

    async fn scene(&self) -> Result<Scene, RpcError> {
        self.call::<SceneGet>(&()).await
    }

    async fn settings_get(
        &self,
        params: UiSettingsGetParams,
    ) -> Result<UiSettingsSnapshot, RpcError> {
        // L2's S1.4 adds the method to the protocol and the backend; today's
        // backend answers it as unknown, and the Studio keeps the defaults.
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        read_json(
            "ui.settings.get",
            self.request("ui.settings.get", params).await?,
        )
    }

    async fn settings_set(
        &self,
        params: UiSettingsSetParams,
    ) -> Result<UiSettingsChange, RpcError> {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        read_json(
            "ui.settings.set",
            self.request("ui.settings.set", params).await?,
        )
    }

    async fn session_start_ready(
        &self,
        params: SessionStartReadyParams,
    ) -> Result<SessionStartReadiness, RpcError> {
        self.call::<SessionStartReady>(&params).await
    }

    async fn session_start(&self, params: StartSessionParams) -> Result<RecordingStatus, RpcError> {
        self.call::<SessionStart>(&params).await
    }

    async fn session_start_into(
        &self,
        params: StartSessionParams,
        folder_capability: Option<String>,
    ) -> Result<RecordingStatus, RpcError> {
        start_into::<SessionStart>(self, params, folder_capability).await
    }

    async fn cloud_show_resume_into(
        &self,
        params: StartSessionParams,
        folder_capability: Option<String>,
    ) -> Result<RecordingStatus, RpcError> {
        start_into::<CloudShowResume>(self, params, folder_capability).await
    }

    async fn session_stop(&self, params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        self.call::<SessionStop>(&params).await
    }

    async fn audio_processing_update(
        &self,
        params: AudioProcessingUpdateParams,
    ) -> Result<AudioProcessingUpdateResult, RpcError> {
        self.call::<AudioProcessingUpdate>(&params).await
    }

    async fn remote_intent_ack(&self, params: RemoteIntentAckParams) -> Result<(), RpcError> {
        self.call::<RemoteIntentAck>(&params).await.map(|_| ())
    }

    async fn remote_surface_publish(&self, snapshot: Value) -> Result<(), RpcError> {
        self.call::<RemoteSurfacePublish>(&snapshot)
            .await
            .map(|_| ())
    }

    async fn preview_screen_start(
        &self,
        params: PreviewScreenStartParams,
    ) -> Result<PreviewScreenStatus, RpcError> {
        self.call::<PreviewScreenStart>(&params).await
    }

    async fn preview_screen_stop(&self) -> Result<PreviewScreenStatus, RpcError> {
        self.call::<PreviewScreenStop>(&()).await
    }

    async fn sessions_list(&self, params: SessionListParams) -> Result<SessionListPage, RpcError> {
        self.call::<SessionsList>(&params).await
    }

    async fn session_health_events(
        &self,
        params: SessionDetailListParams,
    ) -> Result<SessionHealthEventsPage, RpcError> {
        self.call::<SessionHealthEventsList>(&params).await
    }

    async fn session_logs(
        &self,
        params: SessionDetailListParams,
    ) -> Result<SessionLogsPage, RpcError> {
        self.call::<SessionLogsList>(&params).await
    }

    async fn telemetry_read(&self, method: &'static str) -> Result<Value, RpcError> {
        self.request(method, Value::Null).await
    }

    async fn support_bundle_export(&self, params: Value) -> Result<Value, RpcError> {
        self.call::<SupportBundleExport>(&params).await
    }

    async fn agents_stop(&self) -> Result<Value, RpcError> {
        self.request(super::AGENTS_STOP_METHOD, Value::Null).await
    }

    async fn screens_list(&self) -> Result<Vec<StreamScreen>, RpcError> {
        read_json(
            "screens.list",
            self.request("screens.list", Value::Null).await?,
        )
    }

    async fn screens_active(&self) -> Result<Option<StreamScreen>, RpcError> {
        read_json(
            "screens.active",
            self.request("screens.active", Value::Null).await?,
        )
    }

    async fn screens_activate(&self, screen_id: &str) -> Result<StreamScreen, RpcError> {
        read_json(
            "screens.activate",
            self.request(
                "screens.activate",
                serde_json::json!({ "screenId": screen_id }),
            )
            .await?,
        )
    }

    async fn screens_clear(&self) -> Result<(), RpcError> {
        self.request("screens.clear", Value::Null).await.map(|_| ())
    }

    async fn sounds_list(&self) -> Result<SoundboardState, RpcError> {
        read_json(
            "sounds.list",
            self.request("sounds.list", Value::Null).await?,
        )
    }

    async fn sounds_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn chat_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn scene_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn scene_request_with_turn(
        &self,
        method: &'static str,
        params: Value,
        turn: impl Send + 'static,
    ) -> Result<Value, RpcError> {
        self.request_with_turn(method, params, turn).await
    }

    async fn livestream_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn performance_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn sources_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn microphone_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn captions_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn clips_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn buddy_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.request(method, params).await
    }

    async fn agent_intent_listen(&self) -> Result<(), RpcError> {
        self.call::<AgentIntentListen>(&AgentIntentListenParams::default())
            .await
            .map(|_| ())
    }

    async fn agent_confirm_answer(&self, params: AgentConfirmAnswerParams) -> Result<(), RpcError> {
        self.call::<AgentConfirmAnswer>(&params).await.map(|_| ())
    }

    async fn agent_intent_ack(&self, params: AgentIntentAckParams) -> Result<(), RpcError> {
        self.call::<AgentIntentAck>(&params).await.map(|_| ())
    }

    async fn agent_surface_publish(&self, payload: Value) -> Result<(), RpcError> {
        self.call::<AgentSurfacePublish>(&payload).await.map(|_| ())
    }

    async fn agents_status(&self) -> Result<Value, RpcError> {
        self.call::<AgentsStatusGet>(&()).await
    }

    async fn virtual_camera_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.request(method, params).await
    }
}

/// A session start through `M` (`session.start`, or the cloud's
/// `cloud.show.resume`), with the chosen recordings folder's capability in
/// `output.outputDirectoryCapability` when there is one.
async fn start_into<M>(
    client: &BackendClient,
    params: StartSessionParams,
    folder_capability: Option<String>,
) -> Result<RecordingStatus, RpcError>
where
    M: Method<Params = StartSessionParams, Result = RecordingStatus>,
{
    let Some(capability) = folder_capability else {
        return client.call::<M>(&params).await;
    };
    let mut value = serde_json::to_value(&params).map_err(|error| {
        RpcError::new(
            M::NAME,
            crate::client::codes::INVALID_PARAMS,
            error.to_string(),
        )
    })?;
    value["output"]["outputDirectoryCapability"] = Value::String(capability);
    let answer = client.request(M::NAME, value).await?;
    crate::client::socket::decode_result::<M>(answer)
}

/// An answer as its wire type, or `invalid-response` (the typed client's
/// rule for a result that does not match).
pub(super) fn read_json<T: serde::de::DeserializeOwned>(
    method: &str,
    value: Value,
) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(|error| {
        RpcError::new(
            method,
            crate::client::codes::INVALID_RESPONSE,
            format!("The {method} answer did not read: {error}"),
        )
    })
}

//! Pre-session camera preparation (issue #3418).
//!
//! At launch, `LaunchCaptures::due` stays quiet while the startup performance
//! check holds the scene (plan 212) and while a start is pending. Pressing
//! Record or Go Live then reached `session.start` with no camera ever opened,
//! or before a cold, slow camera (3 to 4 s) had delivered its first picture,
//! and the backend's 750 ms bridge check refused with "no frames".
//!
//! `start_session_camera` runs before the start's request is built, so what
//! is chosen while it waits (a blur, a mute) is in the request:
//! - Never starts a camera that is Off or not drawn by the session's scene.
//! - Sends the session's `params.layout`, which already passed through
//!   `camera_output_layout`, so any saved blur or background is armed on the
//!   backend before the camera's first picture goes anywhere.
//! - Skips `preview.camera.start` when this connection's telemetry already
//!   proves the wanted camera is live with frames (zero overhead on warm
//!   Record) or already starting (no duplicate start).
//! - Waits (bounded) for the first frame when the camera is `starting`
//!   (Windows admission reply) or `live` with `framesCaptured: 0` (macOS
//!   `AVCaptureSession.startRunning()` before the first callback), exiting
//!   immediately on terminal failure, Stop, or disconnect so failing cameras
//!   still reach `session.start` and report today's clear message.

use std::time::{Duration, Instant};

use serde_json::Value;
use videorc_protocol::streaming::StreamingSettings;
use videorc_protocol::{
    PreviewCameraStartParams, SceneSourceKind, StartSessionParams, VideoSettings,
};

use super::preview_scene::{SMOKE_PREVIEW_CAMERA_ID, layout_preset_needs_camera};
use super::session::SessionStartIntent;
use super::{Connection, Studio, StudioBackend, build_start_params};

/// Maximum time to wait for a newly started or still-starting camera to
/// deliver its first frame before handing off to `session.start`. Covers 3 to
/// 4 s cold cameras on macOS, Windows and Linux as well as Windows' 7 s
/// DirectShow startup budget plus one metrics poll tick.
const CAMERA_FIRST_FRAME_WAIT: Duration = Duration::from_secs(8);

/// How often the wait checks `stop_pending` when no telemetry event arrives.
const CAMERA_READY_STOP_POLL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CameraReadiness {
    /// Live for `camera_id` with at least one frame (or a test double that
    /// reports `live` without a `framesCaptured` counter) and not flagged
    /// `noVideo: true`. Ready for `session.start` immediately.
    Ready,
    /// Already `starting` for `camera_id`, or `live` for `camera_id` with
    /// explicit `framesCaptured: 0` and no `sequence` yet.
    WaitingForFrame,
    /// Reported a terminal non-working state for `camera_id`, or `live` with
    /// `noVideo: true`.
    Terminal,
    /// No status on this connection yet, idle, or status for another camera.
    NeedsStart,
}

pub(super) fn camera_readiness(status: Option<&Value>, camera_id: &str) -> CameraReadiness {
    let Some(status) = status else {
        return CameraReadiness::NeedsStart;
    };
    if status.get("cameraId").and_then(Value::as_str) != Some(camera_id) {
        return CameraReadiness::NeedsStart;
    }
    match status.get("state").and_then(Value::as_str) {
        Some("starting") => CameraReadiness::WaitingForFrame,
        Some("live") => {
            if status.get("noVideo") == Some(&Value::Bool(true)) {
                return CameraReadiness::Terminal;
            }
            let frames = status.get("framesCaptured").and_then(Value::as_u64);
            let sequence = status.get("sequence").and_then(Value::as_u64);
            if frames.is_some_and(|count| count > 0) || sequence.is_some_and(|seq| seq > 0) {
                CameraReadiness::Ready
            } else if frames == Some(0) {
                CameraReadiness::WaitingForFrame
            } else {
                CameraReadiness::Ready
            }
        }
        Some("failed" | "device-missing" | "permission-needed" | "disconnected") => {
            CameraReadiness::Terminal
        }
        _ => CameraReadiness::NeedsStart,
    }
}

/// The camera id that `params` needs live frames from before `session.start`,
/// or `None` when the camera is Off or the session's scene draws no camera.
pub(super) fn session_camera_id<'a>(
    params: &'a StartSessionParams,
    start_sources: &Value,
) -> Option<&'a str> {
    if start_sources.get("cameraOff") == Some(&Value::Bool(true)) {
        return None;
    }
    let camera_id = params
        .sources
        .camera_id
        .as_deref()
        .filter(|id| !id.is_empty())?;
    if camera_id == SMOKE_PREVIEW_CAMERA_ID {
        return None;
    }
    let scene_draws_camera = match params.scene.as_ref() {
        Some(scene) => scene.sources.iter().any(|source| {
            source.visible
                && source.kind == SceneSourceKind::Camera
                && source.device_id.as_deref().is_some_and(|id| !id.is_empty())
        }),
        None => layout_preset_needs_camera(&params.layout.layout_preset),
    };
    scene_draws_camera.then_some(camera_id)
}

impl<B: StudioBackend> Studio<B> {
    /// The camera half of a start, before its request is built: opens the
    /// session's camera when it is cold and waits for its first frame.
    /// `false` when Stop was asked, however far this got: an engine that is
    /// still opening the camera never holds Stop up.
    pub(super) async fn start_session_camera(
        &self,
        intent: SessionStartIntent,
        streaming: Option<&StreamingSettings>,
        output_video: Option<&VideoSettings>,
    ) -> bool {
        let (params, sources) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            let view = inner.settings_view();
            let streaming = if intent.stream {
                streaming
                    .cloned()
                    .or_else(|| view.capture.streaming.clone())
            } else {
                None
            };
            // A request that can't be built is refused where it is built.
            let Ok(mut params) = build_start_params(
                &view.capture,
                &view.studio,
                &inner.sources.devices.devices,
                intent,
                streaming,
            ) else {
                return true;
            };
            if let Some(video) = output_video {
                params.output.video = video.clone();
            }
            params.scene = inner.start_scene().unwrap_or_default();
            super::clips::drop_scene_without_sources(&mut params);
            (params, view.capture_doc["sources"].clone())
        };
        let stop_asked = async {
            while !self.lock().session.stop_pending() {
                tokio::time::sleep(CAMERA_READY_STOP_POLL).await;
            }
        };
        tokio::select! {
            biased;
            () = stop_asked => false,
            ready = self.prepare_session_camera_capture(&params, &sources) => ready,
        }
    }

    /// Ensures the session's camera has started (with the session's output
    /// layout, carrying any saved blur or background) and waits for its first
    /// frame when it is cold or still starting. Returns `false` if Stop was
    /// asked while waiting so `start_once` cancels before `session.start`.
    pub(super) async fn prepare_session_camera_capture(
        &self,
        params: &StartSessionParams,
        start_sources: &Value,
    ) -> bool {
        let Some(camera_id) = session_camera_id(params, start_sources) else {
            return !self.lock().session.stop_pending();
        };

        let started = tokio::time::Instant::now();
        let (pid, generation, mut telemetry_rx) = {
            let _one_at_a_time = self.camera_pick_lock.lock().await;
            let (pid, generation, stop_pending) = {
                let inner = self.lock();
                let stop_pending = inner.session.stop_pending();
                match inner.connection {
                    Connection::Connected { pid } => {
                        (pid, inner.bootstrap_generation, stop_pending)
                    }
                    _ => return !stop_pending,
                }
            };
            if stop_pending {
                return false;
            }
            let current = self
                .telemetry
                .borrow()
                .preview_camera_on(generation)
                .cloned();
            match camera_readiness(current.as_ref(), camera_id) {
                CameraReadiness::Ready => return true,
                CameraReadiness::WaitingForFrame => (pid, generation, self.telemetry.subscribe()),
                CameraReadiness::NeedsStart | CameraReadiness::Terminal => {
                    let telemetry_rx = self.telemetry.subscribe();
                    let previous = self.telemetry.borrow().preview_camera.clone();
                    let request = PreviewCameraStartParams {
                        sources: params.sources.clone(),
                        layout: params.layout.clone(),
                        video: params.output.video.clone(),
                        ffmpeg_path: None,
                    };
                    let Ok(request) = serde_json::to_value(&request) else {
                        return !self.lock().session.stop_pending();
                    };
                    let answer = self
                        .backend
                        .sources_request("preview.camera.start", request)
                        .await;
                    match answer {
                        Ok(reply) => {
                            let still_connected = {
                                let inner = self.lock();
                                inner.connection == Connection::Connected { pid }
                                    && inner.bootstrap_generation == generation
                            };
                            if !still_connected {
                                return !self.lock().session.stop_pending();
                            }
                            let reply_readiness = camera_readiness(Some(&reply), camera_id);
                            self.telemetry.send_modify(|telemetry| {
                                let current_readiness = camera_readiness(
                                    telemetry.preview_camera_on(generation),
                                    camera_id,
                                );
                                if telemetry.preview_camera == previous
                                    || (reply_readiness == CameraReadiness::Terminal
                                        && current_readiness != CameraReadiness::Ready)
                                {
                                    telemetry.apply_for_generation(
                                        super::health::PREVIEW_CAMERA_STATUS_EVENT,
                                        reply,
                                        Instant::now(),
                                        generation,
                                    );
                                }
                            });
                            let latest = self
                                .telemetry
                                .borrow()
                                .preview_camera_on(generation)
                                .cloned();
                            match camera_readiness(latest.as_ref(), camera_id) {
                                CameraReadiness::Ready
                                | CameraReadiness::Terminal
                                | CameraReadiness::NeedsStart => {
                                    return !self.lock().session.stop_pending();
                                }
                                CameraReadiness::WaitingForFrame => (pid, generation, telemetry_rx),
                            }
                        }
                        Err(error) => {
                            self.config.logger.warn(format!(
                                "Studio: camera preparation before session start failed: {} ({})",
                                error.message, error.code
                            ));
                            return !self.lock().session.stop_pending();
                        }
                    }
                }
            }
        };

        let deadline = started + CAMERA_FIRST_FRAME_WAIT;
        loop {
            let (stop_pending, still_connected) = {
                let inner = self.lock();
                (
                    inner.session.stop_pending(),
                    inner.connection == Connection::Connected { pid }
                        && inner.bootstrap_generation == generation,
                )
            };
            if stop_pending {
                return false;
            }
            if !still_connected {
                return true;
            }
            let latest = telemetry_rx
                .borrow_and_update()
                .preview_camera_on(generation)
                .cloned();
            match camera_readiness(latest.as_ref(), camera_id) {
                CameraReadiness::Ready => {
                    let waited = started.elapsed();
                    if waited >= CAMERA_READY_STOP_POLL {
                        self.config.logger.info(format!(
                            "Studio: camera {camera_id} delivered its first frame after {} ms before session start.",
                            waited.as_millis()
                        ));
                    }
                    return true;
                }
                CameraReadiness::Terminal | CameraReadiness::NeedsStart => return true,
                CameraReadiness::WaitingForFrame => {}
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                self.config.logger.warn(format!(
                    "Studio: camera {camera_id} delivered no frame within {} ms before session start.",
                    CAMERA_FIRST_FRAME_WAIT.as_millis()
                ));
                return true;
            }
            tokio::select! {
                changed = telemetry_rx.changed() => {
                    if changed.is_err() {
                        return true;
                    }
                }
                () = tokio::time::sleep(remaining.min(CAMERA_READY_STOP_POLL)) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use videorc_protocol::{LayoutPreset, Scene, StartSessionParams};

    use super::{CameraReadiness, camera_readiness, session_camera_id};
    use crate::studio::session::SessionStartIntent;
    use crate::studio::test_support::ready_snapshot;

    fn base_params(camera_id: Option<&str>, preset: LayoutPreset) -> StartSessionParams {
        let mut snapshot = ready_snapshot();
        snapshot.settings.capture.sources.screen_id = Some("screen:1".to_string());
        snapshot.settings.capture.sources.camera_id = camera_id.map(str::to_string);
        snapshot.settings.capture.layout.layout_preset = preset;
        crate::studio::build_start_params(
            &snapshot.settings.capture,
            &snapshot.settings.studio,
            &snapshot.sources.devices.devices,
            SessionStartIntent::RECORD,
            None,
        )
        .expect("start params")
    }

    fn camera_scene(visible: bool) -> Scene {
        let rect = videorc_protocol::SceneTransform {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            crop_left: 0.0,
            crop_top: 0.0,
            crop_right: 0.0,
            crop_bottom: 0.0,
        };
        Scene {
            id: "scene-1".to_string(),
            name: "Scene".to_string(),
            sources: vec![videorc_protocol::SceneSource {
                id: "src-camera".to_string(),
                name: "Camera".to_string(),
                kind: videorc_protocol::SceneSourceKind::Camera,
                device_id: Some("cam:1".to_string()),
                transform: rect.clone(),
                default_transform: rect,
                visible,
                locked: false,
            }],
            outputs: Vec::new(),
            background: None,
        }
    }

    #[test]
    fn camera_readiness_classifies_all_states() {
        assert_eq!(camera_readiness(None, "cam:1"), CameraReadiness::NeedsStart);
        assert_eq!(
            camera_readiness(
                Some(&json!({"state": "live", "cameraId": "cam:2", "framesCaptured": 10})),
                "cam:1"
            ),
            CameraReadiness::NeedsStart
        );
        assert_eq!(
            camera_readiness(
                Some(&json!({"state": "device-missing", "cameraId": null})),
                "cam:1"
            ),
            CameraReadiness::NeedsStart
        );
        assert_eq!(
            camera_readiness(
                Some(&json!({"state": "starting", "cameraId": "cam:1", "framesCaptured": 0})),
                "cam:1"
            ),
            CameraReadiness::WaitingForFrame
        );
        assert_eq!(
            camera_readiness(
                Some(&json!({"state": "live", "cameraId": "cam:1", "framesCaptured": 0})),
                "cam:1"
            ),
            CameraReadiness::WaitingForFrame
        );
        assert_eq!(
            camera_readiness(
                Some(
                    &json!({"state": "live", "cameraId": "cam:1", "framesCaptured": 1, "sequence": 1})
                ),
                "cam:1"
            ),
            CameraReadiness::Ready
        );
        assert_eq!(
            camera_readiness(
                Some(
                    &json!({"state": "live", "cameraId": "cam:1", "framesCaptured": 0, "sequence": 1})
                ),
                "cam:1"
            ),
            CameraReadiness::Ready
        );
        assert_eq!(
            camera_readiness(
                Some(
                    &json!({"state": "live", "cameraId": "cam:1", "framesCaptured": 0, "noVideo": true})
                ),
                "cam:1"
            ),
            CameraReadiness::Terminal
        );
        for state in [
            "failed",
            "device-missing",
            "permission-needed",
            "disconnected",
        ] {
            assert_eq!(
                camera_readiness(
                    Some(&json!({"state": state, "cameraId": "cam:1", "framesCaptured": 0})),
                    "cam:1"
                ),
                CameraReadiness::Terminal,
                "{state}"
            );
        }
    }

    #[test]
    fn session_camera_id_respects_camera_off_and_scene_visibility() {
        let on = base_params(Some("cam:1"), LayoutPreset::ScreenCamera);
        assert_eq!(session_camera_id(&on, &json!({})), Some("cam:1"));
        assert_eq!(
            session_camera_id(&on, &json!({"cameraOff": true})),
            None,
            "cameraOff blocks starting even if a stale id is present"
        );
        assert_eq!(
            session_camera_id(&base_params(None, LayoutPreset::ScreenCamera), &json!({})),
            None
        );
        assert_eq!(
            session_camera_id(
                &base_params(Some("cam:1"), LayoutPreset::ScreenOnly),
                &json!({})
            ),
            None
        );
        assert_eq!(
            session_camera_id(
                &base_params(Some("cam:1"), LayoutPreset::VerticalScreenOnly),
                &json!({})
            ),
            None
        );

        let mut hidden_scene = base_params(Some("cam:1"), LayoutPreset::ScreenCamera);
        hidden_scene.scene = Some(camera_scene(false));
        assert_eq!(session_camera_id(&hidden_scene, &json!({})), None);

        let mut visible_scene = base_params(Some("cam:1"), LayoutPreset::ScreenCamera);
        visible_scene.scene = Some(camera_scene(true));
        assert_eq!(session_camera_id(&visible_scene, &json!({})), Some("cam:1"));
    }
}

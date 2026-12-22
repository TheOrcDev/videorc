//! The Studio's smoke commands on the GPUI app (plan 260 Phase 3, L6): what
//! Electron's smokes reach through the renderer, here on the core's Studio.
//! Only the smoke command server ever calls them.
//!
//! - `enable-synthetic-source {settleMs?}`: the Sources page's development
//!   switch, the test pattern, on (Electron clicks the same switch).
//! - `studio-state`: the session, the connection and the test pattern.
//! - `studio-record {timeoutMs?}`: Record, answered once the take runs.
//! - `studio-stop {timeoutMs?}`: Stop, answered once the session ended.
//! - `studio-capture-configure {config}`: `config` merged over the capture
//!   config (Electron's smokes seed `videorc.captureConfig` and reload).
//! - `studio-replay-buffer {armed, seconds?}`: the clip buffer armed for
//!   this run with a shorter ring, never saved
//!   (`__videorcSmokeSetReplayBuffer`).
//! - `select-screen-device {sourceId?}`, `select-camera-device {cameraId?,
//!   off?}`: the Sources page's pickers (`__videorcSmokeSelectScreen`,
//!   `__videorcSmokeSelectFirstCamera`); without an id, the first available
//!   ScreenCaptureKit screen or window, or the first available fixture
//!   camera. Cameras and microphones are fixtures only unless the run sets
//!   `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1` ([`super::fixture_devices`]).
//! - `select-layout-preset {preset}`: the Scene page's layout button.
//! - The saved scenes (`__videorcSmokeScenePresets`): `studio-scenes-state`,
//!   `studio-scene-save {name, updateId?}` (the look on stream, then on
//!   stream as that scene), `studio-scene-apply {id}`, `studio-scene-delete
//!   {id}`, `studio-scene-layout {patch}` (`applyCameraPreset`) and
//!   `studio-scene-background {background}` (a saved background or `null`).
//! - smart-scenes' (plan 260 Phase 3): `studio-scene-insert {scenes,
//!   afterId?, windowHints?}` and `studio-scene-edit {scene, windowHint?}`
//!   (v2 scenes as stored), `studio-scene-move {id, toIndex}`,
//!   `studio-shortcut {action}` (a scene key, not waited for),
//!   `studio-privacy-state`, `studio-privacy-add-app {bundleId, name}` and
//!   `studio-screen-privacy {hidden}` (Hide screen as the streamer's own).
//!   `studio-scene-apply {id, wait: false}` answers at once.
//!
//! - `studio-live-audio-hold {held?}`: `smoke:rnnoise`'s hold on the live
//!   audio sync, so a session it starts on the backend gets no
//!   `audio.processing.update` from the app (what it does to Electron's
//!   renderer socket); answers `{held, blockedUpdates}`. Debug builds only.
//! - `windows-live-audio-harness {action, …}`: the Windows live microphone
//!   smoke's actions on the Studio, while `VIDEORC_WINDOWS_LIVE_AUDIO_SMOKE=1`
//!   ([`super::windows_live_audio`]).
//!
//! The rest of [`STUDIO_COMMANDS`](super::STUDIO_COMMANDS) answer "not
//! supported" by name until they land here.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::watch;

use super::fixture_devices;
use super::windows_live_audio::{self, Request as LiveAudioRequest};
use super::{CommandFuture, SmokeCommandHandler};
use crate::desktop::global_shortcuts::scene_for_action;
use crate::editor::inspector::camera_shape_patch;
use crate::scenes::model::SavedScene;
use crate::scenes::section::scene_slot_accelerator;
use crate::scenes::store::normalize_scene;
use crate::scenes::v2::Scene;
use crate::scenes::view::scene_from_saved;
use crate::studio::families::{add_password_manager, write_ai_consent};
use crate::studio::scene_switch::ApplyOptions;
use crate::studio::source_selection::SourceKind;
use crate::studio::{Connection, StudioSnapshot};
use crate::{BackendClient, SessionPhase, StartOutcome, Studio};
use videorc_protocol::{Device, DeviceKind, DeviceStatus};

/// The commands this handler takes.
pub const STUDIO_SMOKE_COMMANDS: &[&str] = &[
    "enable-synthetic-source",
    "studio-ai-consent",
    "gallery-seed-show-stage",
    "gallery-seed-vertical-stream",
    "scheduled-state",
    "scheduled-mutate",
    "studio-go-live",
    #[cfg(debug_assertions)]
    "studio-live-audio-hold",
    "studio-microphone-mute",
    "select-camera-device",
    "select-camera-shape",
    "select-microphone-device",
    "select-layout-preset",
    "select-screen-device",
    "preview-surface-scene-state",
    "studio-capture-configure",
    "studio-performance-check",
    "studio-record",
    "studio-replay-buffer",
    "studio-room-fixture-devices",
    "studio-privacy-add-app",
    "studio-privacy-state",
    "studio-put-setting",
    "studio-scene-apply",
    "studio-scene-background",
    "studio-background-remove",
    "studio-scene-delete",
    "studio-scene-edit",
    "studio-scene-insert",
    "studio-scene-layout",
    "studio-scene-move",
    "studio-scene-save",
    "studio-scenes-state",
    "studio-screen-privacy",
    "studio-shortcut",
    "studio-state",
    "studio-stop",
    #[cfg(debug_assertions)]
    "studio-watchdog-seed",
    #[cfg(debug_assertions)]
    "studio-live-sources-seed",
    #[cfg(debug_assertions)]
    "studio-camera-state-seed",
    #[cfg(debug_assertions)]
    "studio-chat-seed",
    #[cfg(debug_assertions)]
    "studio-notices-seed",
    #[cfg(debug_assertions)]
    "studio-screen-privacy-seed",
    #[cfg(debug_assertions)]
    "studio-destinations-parity-seed",
    #[cfg(debug_assertions)]
    "studio-discord-parity-seed",
    #[cfg(debug_assertions)]
    "studio-stream-manager-parity-seed",
    #[cfg(debug_assertions)]
    "studio-cohost-parity-seed",
    #[cfg(debug_assertions)]
    "studio-cohost-parity-calls",
    #[cfg(debug_assertions)]
    "studio-library-cloud-parity-seed",
    #[cfg(debug_assertions)]
    "studio-avatar-parity-seed",
    #[cfg(debug_assertions)]
    "studio-scene-banners-parity-seed",
    "windows-live-audio-harness",
];

/// The concrete Studio the app runs (`Studio<BackendClient>`).
pub type AppStudio = Studio<BackendClient>;

/// Electron's `enable-synthetic-source` settle after the switch flips.
const DEFAULT_SETTLE_MS: u64 = 600;
/// How long the switch may take to read back on (Electron's 5 s).
const SWITCH_WAIT: Duration = Duration::from_secs(5);
/// How long a settings write waits for the first `ui.settings.get`.
const SETTINGS_WAIT: Duration = Duration::from_secs(30);
/// How long `studio-capture-configure` waits for the device list it checks a
/// configured camera or microphone against.
const DEVICE_LIST_WAIT: Duration = Duration::from_secs(15);
/// How long a take may take to start or stop by default.
const DEFAULT_SESSION_WAIT_MS: u64 = 30_000;
/// The longest wait a smoke may ask for.
const MAX_WAIT_MS: u64 = 5 * 60_000;
/// How long the live audio harness's Record or Stop may take (the Windows
/// smoke's own command timeout is longer).
const LIVE_AUDIO_SESSION_WAIT: Duration = Duration::from_secs(120);

pub struct StudioSmoke {
    studio: Arc<AppStudio>,
    /// `VIDEORC_WINDOWS_LIVE_AUDIO_SMOKE=1`: `windows-live-audio-harness`
    /// answers ([`super::windows_live_audio`]).
    windows_live_audio: bool,
}

impl StudioSmoke {
    pub fn new(studio: Arc<AppStudio>) -> Self {
        Self {
            studio,
            windows_live_audio: false,
        }
    }

    /// The Windows live microphone smoke's harness on (the app's
    /// `VIDEORC_WINDOWS_LIVE_AUDIO_SMOKE` switch).
    pub fn with_windows_live_audio(mut self, on: bool) -> Self {
        self.windows_live_audio = on;
        self
    }
}

fn millis(params: &Map<String, Value>, key: &str, default: u64) -> u64 {
    params
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .min(MAX_WAIT_MS)
}

fn test_pattern(snapshot: &StudioSnapshot) -> bool {
    snapshot.settings.capture.sources.test_pattern
}

fn session_active(phase: SessionPhase) -> bool {
    !matches!(phase, SessionPhase::Idle | SessionPhase::Failed)
}

/// Whether the Sources page's test-pattern switch is disabled
/// (`SyntheticView::disabled`): a recording or livestream, or one pressed and
/// not yet answered. The Clips ring alone doesn't lock it (#2949), so the
/// smoke command refuses only when a person couldn't flip it either.
fn synthetic_switch_locked(snapshot: &StudioSnapshot) -> bool {
    snapshot.session.is_session_active()
}

/// `studio-state`'s answer.
pub fn state_json(snapshot: &StudioSnapshot) -> Value {
    let session = &snapshot.session;
    json!({
        "connection": match &snapshot.connection {
            Connection::Waiting => json!({ "state": "waiting" }),
            Connection::Connected { pid } => json!({ "state": "connected", "pid": pid }),
            Connection::Disconnected { reason } => {
                json!({ "state": "disconnected", "reason": reason })
            }
        },
        "bootstrapped": snapshot.bootstrapped,
        // The status bar's words for the session (`sessionStatusLabel`, the
        // same function the bar draws): "Ready", "Recording", "On air",
        // "Videorc is reconnecting…", what Electron's smokes read from
        // `[data-videorc-session-status]`.
        "sessionStatus": crate::studio::transport::session_status(&snapshot.session, &snapshot.connection).0,
        "phase": format!("{:?}", session.phase).to_lowercase(),
        "status": serde_json::to_value(&session.status).unwrap_or(Value::Null),
        "startPending": session.start_pending,
        "stopPending": session.stop_pending,
        "startFailure": session.start_failure.as_ref().map(|failure| format!("{failure:?}")),
        "testPattern": test_pattern(snapshot),
        // The microphone's mute as its controls show it (Electron's
        // `outputFacts().microphoneMuted`, which the cloud-parity controls
        // case waits on after each lane).
        "microphoneMuted": snapshot.settings.capture.audio.microphone_muted,
        "lastError": snapshot.last_error,
        // The standing-by microphone's last answer (`audio.mic.arm`): the idle
        // meter's feed, so a smoke whose meter never moves can say why.
        "warmMicrophone": snapshot.warm_microphone,
        // The Clips ring as the Output page reads it, so a smoke whose ring
        // never settles can say why (a block or a wait).
        "clips": {
            "on": snapshot.clips.on,
            "armed": snapshot.clips.armed,
            "running": snapshot.clips.running,
            "state": serde_json::to_value(snapshot.clips.state).unwrap_or(Value::Null),
            "blockedReason": snapshot.clips.blocked_reason,
            "waitReason": snapshot.clips.wait_reason,
        },
    })
}

/// The device a picker takes: `id` when given (it must be available), else
/// the first available one `default` accepts.
pub fn pick_device<'a>(
    devices: &'a [Device],
    kinds: &[DeviceKind],
    id: Option<&str>,
    default: impl Fn(&Device) -> bool,
) -> Option<&'a Device> {
    let available =
        |device: &&Device| kinds.contains(&device.kind) && device.status == DeviceStatus::Available;
    match id {
        Some(id) => devices
            .iter()
            .filter(available)
            .find(|device| device.id == id),
        None => devices
            .iter()
            .filter(available)
            .find(|device| default(device)),
    }
}

/// What the Studio shows now: its sources and its layout preset.
fn sources_json(snapshot: &StudioSnapshot) -> Value {
    let sources = &snapshot.settings.capture.sources;
    json!({
        "screenId": sources.screen_id,
        "windowId": sources.window_id,
        "cameraId": sources.camera_id,
        "cameraOff": snapshot.settings.capture_doc["sources"]["cameraOff"].as_bool().unwrap_or(false),
        "testPattern": sources.test_pattern,
        "layoutPreset": serde_json::to_value(&snapshot.settings.capture.layout.layout_preset)
            .unwrap_or(Value::Null),
        "video": {
            "width": snapshot.settings.capture.video.width,
            "height": snapshot.settings.capture.video.height,
            "fps": snapshot.settings.capture.video.fps,
        },
    })
}

/// `preview-surface-scene-state` on GPUI: the scene the Studio committed,
/// which the preview shows (Electron's native surface scene). The GPUI app
/// keeps no separate surface revision, so `sceneRevision` is the backend's
/// to read (`compositor.status`).
pub fn surface_scene_json(snapshot: &StudioSnapshot) -> Value {
    let scene = snapshot.sources.scene.as_ref();
    let ids = |visible_only: bool| -> Vec<String> {
        scene
            .map(|scene| {
                scene
                    .sources
                    .iter()
                    .filter(|source| !visible_only || source.visible)
                    .map(|source| source.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    json!({
        "sceneRevision": null,
        "layoutPreset": serde_json::to_value(&snapshot.settings.capture.layout.layout_preset)
            .unwrap_or(Value::Null),
        "cameraShape": snapshot.settings.capture_doc["layout"]["cameraShape"],
        "sourceIds": ids(false),
        "visibleSourceIds": ids(true),
        "proofWindowVisible": false,
    })
}

/// The platform's name as Electron spells it (`process.platform`).
fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// `studio-scenes-state`'s answer.
pub fn scenes_json(snapshot: &StudioSnapshot) -> Value {
    let view = &snapshot.scenes;
    let shortcuts = snapshot.settings.studio.global_shortcuts();
    let keys: Vec<Value> = view
        .scenes
        .iter()
        .enumerate()
        .map(|(index, scene)| {
            json!({
                "id": scene.id,
                "key": (index < 9).then(|| {
                    scene_slot_accelerator(Some(&shortcuts), index + 1, Some(node_platform()))
                }),
            })
        })
        .collect();
    json!({
        // smart-scenes: the stored v2 scenes, the working picture as the
        // capture config holds it, and each scene's position key.
        "library": view
            .library
            .as_ref()
            .map(|library| library.scenes.iter().map(Scene::to_json).collect::<Vec<_>>()),
        "working": {
            "sources": snapshot.settings.capture_doc["sources"],
            "layout": snapshot.settings.capture_doc["layout"],
        },
        "keys": keys,
        "loaded": view.loaded,
        "readOnly": view.read_only,
        "error": view.error,
        "onStreamId": view.on_stream_id,
        "pendingSceneId": view.pending_scene_id,
        "modified": view.saved_scene_modified,
        "scenes": view.scenes.iter().map(|scene| json!({
            "id": scene.id,
            "name": scene.name,
            "visual": scene.visual,
            // scene-presets: a save is seen by its new `updatedAt`.
            "updatedAt": scene.updated_at,
        })).collect::<Vec<_>>(),
        // scene-presets (`__videorcSmokeScenePresets.state()`): the layout a
        // switch is applying (`layoutSwitchPending`), a transaction on its way
        // (`visualTransactionPending`) and the working background.
        "pendingLayout": view.pending_layout.as_ref().map(|target| json!({
            "preset": target.preset,
            "freeform": target.freeform,
        })),
        "transactionPending": view.transaction_pending,
        "workingBackground": view.working_background,
        "workingVisual": view.working_visual,
        "backgroundSlots": snapshot.background_registry.smoke_slots_json(),
        "visual": sources_json(snapshot),
    })
}

fn text_param<'a>(params: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// `patch` merged over `target`: objects key by key, anything else replaced.
pub fn merge_json(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                merge_json(target.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (target, patch) => *target = patch.clone(),
    }
}

/// Waits until `done` holds for the Studio's snapshot, or says what it saw.
async fn wait_for(
    mut snapshots: watch::Receiver<StudioSnapshot>,
    wait: Duration,
    what: &str,
    done: impl Fn(&StudioSnapshot) -> bool,
) -> Result<StudioSnapshot, String> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        {
            let snapshot = snapshots.borrow_and_update();
            if done(&snapshot) {
                return Ok(snapshot.clone());
            }
        }
        match tokio::time::timeout_at(deadline, snapshots.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(format!("The Studio stopped before {what}.")),
            Err(_) => {
                let snapshot = snapshots.borrow();
                return Err(format!(
                    "Timed out after {} ms waiting for {what}: {}",
                    wait.as_millis(),
                    state_json(&snapshot)
                ));
            }
        }
    }
}

impl StudioSmoke {
    /// Waits until `ui.settings.get` has answered: before that a settings
    /// write is refused (`ui-settings-not-hydrated`), and a smoke sent at
    /// launch would race it.
    async fn settings_ready(&self) -> Result<(), String> {
        if self.studio.snapshot().settings.hydrated {
            return Ok(());
        }
        wait_for(
            self.studio.watch(),
            SETTINGS_WAIT,
            "the UI settings to load",
            |snapshot| snapshot.settings.hydrated,
        )
        .await
        .map(|_| ())
    }

    async fn enable_synthetic_source(&self, params: Map<String, Value>) -> Result<Value, String> {
        self.settings_ready().await?;
        let settle = Duration::from_millis(millis(&params, "settleMs", DEFAULT_SETTLE_MS));
        let snapshot = self.studio.snapshot();
        if test_pattern(&snapshot) {
            tokio::time::sleep(settle).await;
            return Ok(json!({ "enabled": true, "alreadyEnabled": true }));
        }
        if synthetic_switch_locked(&snapshot) {
            return Err("Synthetic source toggle is disabled.".to_string());
        }
        self.studio
            .set_test_pattern(true)
            .await
            .map_err(|error| format!("The test pattern did not turn on: {error}"))?;
        wait_for(
            self.studio.watch(),
            SWITCH_WAIT,
            "the synthetic source",
            test_pattern,
        )
        .await
        .map_err(|_| "Timed out enabling synthetic source.".to_string())?;
        tokio::time::sleep(settle).await;
        Ok(json!({ "enabled": true }))
    }

    async fn record(&self, params: Map<String, Value>) -> Result<Value, String> {
        let wait = Duration::from_millis(millis(&params, "timeoutMs", DEFAULT_SESSION_WAIT_MS));
        match self.studio.start_recording().await {
            StartOutcome::Started => {}
            StartOutcome::Refused { message } => {
                return Err(format!("Record was refused: {message}"));
            }
            StartOutcome::Busy => {
                return Err("Record: a session is active or a start is in flight.".to_string());
            }
            StartOutcome::Cancelled => return Err("Record was cancelled.".to_string()),
        }
        let snapshot = wait_for(self.studio.watch(), wait, "the take to run", |snapshot| {
            snapshot.session.phase == SessionPhase::Recording
        })
        .await?;
        Ok(json!({ "started": true, "state": state_json(&snapshot) }))
    }

    async fn stop(&self, params: Map<String, Value>) -> Result<Value, String> {
        let wait = Duration::from_millis(millis(&params, "timeoutMs", DEFAULT_SESSION_WAIT_MS));
        if !self.studio.stop().await {
            return Err(format!(
                "Stop failed: {}",
                state_json(&self.studio.snapshot())
            ));
        }
        let snapshot = wait_for(
            self.studio.watch(),
            wait,
            "the session to end",
            |snapshot| !session_active(snapshot.session.phase),
        )
        .await?;
        Ok(json!({ "stopped": true, "state": state_json(&snapshot) }))
    }
}

impl StudioSmoke {
    async fn capture_configure(&self, params: Map<String, Value>) -> Result<Value, String> {
        self.settings_ready().await?;
        let patch = params
            .get("config")
            .filter(|config| config.is_object())
            .cloned()
            .ok_or_else(|| "studio-capture-configure needs a config object.".to_string())?;
        // A camera or microphone this patch picks is a fixture
        // ([`fixture_devices`]); a name needs the device list to tell.
        let allow_real = fixture_devices::real_devices_allowed_by_env();
        if !allow_real {
            let fixture_names = if fixture_devices::names_need_device_list(&patch) {
                let snapshot = wait_for(
                    self.studio.watch(),
                    DEVICE_LIST_WAIT,
                    "the device list to check a configured camera or microphone name",
                    |snapshot| snapshot.sources.devices_known,
                )
                .await?;
                fixture_devices::fixture_device_names(&snapshot.sources.devices.devices)
            } else {
                Vec::new()
            };
            fixture_devices::check_configured_sources(&patch, &fixture_names, allow_real)?;
        }
        self.studio
            .update_capture_config(|config| merge_json(config, &patch))
            .await
            .map_err(|error| format!("The capture config was not saved: {error}"))?;
        Ok(json!({ "configured": true, "state": state_json(&self.studio.snapshot()) }))
    }

    /// `studio-put-setting {key, value}`: one field of the Studio's settings
    /// (`videorc.settings`) through the Studio's own write, as the renderer's
    /// `setSettings(current => ({...current, [key]: value}))`. A write from
    /// outside the app (`ui.settings.set`) is overwritten by the next one the
    /// Studio makes from what it holds.
    async fn put_setting(&self, params: Map<String, Value>) -> Result<Value, String> {
        self.settings_ready().await?;
        let key = text_param(&params, "key")
            .filter(|key| !key.is_empty())
            .ok_or_else(|| "studio-put-setting needs a key.".to_string())?
            .to_string();
        let value = params
            .get("value")
            .cloned()
            .ok_or_else(|| "studio-put-setting needs a value.".to_string())?;
        self.studio
            .update_studio_settings(|settings| settings.set(&key, value.clone()))
            .await
            .map_err(|error| format!("The setting was not saved: {}", error.message))?;
        Ok(json!({ "key": key, "value": value }))
    }

    /// `studio-ai-consent {consent}`: Cloud AI consent through the Studio's
    /// own write (`setAiConsent`, `videorc.aiConsent`), what Electron's smokes
    /// seed with `eval-js` (`settings.setItem('videorc.aiConsent', '1')`)
    /// before a reload. The GPUI Studio reads it live.
    async fn ai_consent(&self, params: Map<String, Value>) -> Result<Value, String> {
        self.settings_ready().await?;
        let consent = params
            .get("consent")
            .and_then(Value::as_bool)
            .ok_or_else(|| "studio-ai-consent needs consent: true or false.".to_string())?;
        self.studio
            .write_settings(vec![write_ai_consent(consent)])
            .await
            .map_err(|error| format!("The consent was not saved: {}", error.message))?;
        Ok(json!({ "consent": consent }))
    }

    /// `__videorcSmokeScenePresets.roomFixtureDevices()` with
    /// `roomNativeMicrophone(nativeMicrophone)`: the DEV fixture camera and
    /// microphone (the backend's synthetic `u32::MAX` one, and its alternate,
    /// when `nativeMicrophone`), seeded into every device list.
    fn room_fixture_devices(&self, params: &Map<String, Value>) -> Value {
        let native = params.get("nativeMicrophone").and_then(Value::as_bool) != Some(false);
        let device = |id: &str, name: &str, kind: DeviceKind| Device {
            app: None,
            window_title: None,
            display_uuid: None,
            builtin: None,
            id: id.to_string(),
            name: name.to_string(),
            kind,
            status: DeviceStatus::Available,
            detail: None,
            width: None,
            height: None,
        };
        let mut fixtures = vec![
            device("parity-camera", "Parity camera", DeviceKind::Camera),
            device(
                if native {
                    "microphone:coreaudio:4294967295"
                } else {
                    "parity-microphone"
                },
                "Parity microphone",
                DeviceKind::Microphone,
            ),
        ];
        if native {
            fixtures.push(device(
                "microphone:coreaudio:4294967294",
                "Alternate parity microphone",
                DeviceKind::Microphone,
            ));
        }
        let ids: Vec<String> = fixtures.iter().map(|device| device.id.clone()).collect();
        self.studio.seed_room_fixture_devices(fixtures);
        json!({ "seeded": ids })
    }

    /// Plan 260 C4: synthetic talk-show room for the screen gallery.
    async fn gallery_seed_show_stage(&self, params: Map<String, Value>) -> Result<Value, String> {
        let kind = text_param(&params, "kind").unwrap_or("open");
        let kind = crate::studio::gallery_show_stage::GalleryShowStage::parse(kind)
            .ok_or_else(|| {
                format!(
                    "gallery-seed-show-stage kind must be none, closed, open, screens, host-camera-off, joining, reconnecting, away, program, program-confirmed, program-updating, program-stale, portrait or host-circle (got {kind})."
                )
            })?;
        self.studio.seed_gallery_show_stage(kind).await;
        Ok(json!({
            "seeded": true,
            "kind": kind.as_str(),
            "previewReplaced": !matches!(
                kind,
                crate::studio::gallery_show_stage::GalleryShowStage::None
                    | crate::studio::gallery_show_stage::GalleryShowStage::Closed
            ),
        }))
    }

    /// Plan 260 C4: arm YouTube Vertical so the Studio's Vertical stream
    /// slot shows (as the Electron baseline's `setVerticalLeg`).
    async fn gallery_seed_vertical_stream(
        &self,
        params: Map<String, Value>,
    ) -> Result<Value, String> {
        self.settings_ready().await?;
        let on = params.get("on").and_then(Value::as_bool).unwrap_or(true);
        self.studio
            .update_capture_config(|config| {
                if let Some(obj) = config.as_object_mut() {
                    obj.insert("streamEnabled".into(), json!(on));
                }
                if let Some(streaming) = config.get_mut("streaming").and_then(|v| v.as_object_mut())
                {
                    streaming.insert("enabled".into(), json!(on));
                    if let Some(targets) =
                        streaming.get_mut("targets").and_then(|v| v.as_array_mut())
                    {
                        for target in targets.iter_mut() {
                            let id = target.get("id").and_then(|v| v.as_str());
                            if id == Some("youtube-vertical")
                                && let Some(entry) = target.as_object_mut()
                            {
                                entry.insert("enabled".into(), json!(on));
                            }
                        }
                        let enabled: Vec<Value> = targets
                            .iter()
                            .filter(|t| t.get("enabled").and_then(|v| v.as_bool()) == Some(true))
                            .filter_map(|t| t.get("id").cloned())
                            .collect();
                        streaming.insert("enabledTargetIds".into(), json!(enabled));
                    }
                }
            })
            .await
            .map_err(|error| format!("Vertical stream seed failed: {error}"))?;
        Ok(json!({ "seeded": true, "on": on }))
    }

    /// `studio-performance-check {displayWidth?, displayHeight?}`: "Check
    /// this computer" as the Output page starts it (`requestPerformanceCheck`
    /// through `Studio::run_performance_check`, the Clips ring stepping
    /// aside). It answers once the run is asked for; the smoke follows
    /// `performance.check.progress` / `.completed` from the backend.
    fn performance_check(&self, params: Map<String, Value>) -> Result<Value, String> {
        let side = |key: &str| params.get(key).and_then(Value::as_u64).map(|v| v as u32);
        let display = side("displayWidth").zip(side("displayHeight"));
        let snapshot = self.studio.snapshot();
        let separate = snapshot.settings.capture_doc["separateSourceRecordings"]["enabled"]
            .as_bool()
            .unwrap_or(false);
        let run = crate::studio::performance_check::ceiling(
            &snapshot.settings.capture.video,
            display,
            separate,
        );
        let answer = json!({
            "started": true,
            "ceilingWidth": run.ceiling_width,
            "ceilingHeight": run.ceiling_height,
            "ceilingFps": run.ceiling_fps,
        });
        let studio = self.studio.clone();
        tokio::spawn(async move {
            if let Err(error) = studio.run_performance_check(run).await {
                // The smoke's own output: it names a check that never completes.
                eprintln!("[smoke] studio-performance-check: {error}");
            }
        });
        Ok(answer)
    }

    fn replay_buffer(&self, params: Map<String, Value>) -> Result<Value, String> {
        let armed = params
            .get("armed")
            .or_else(|| params.get("enabled"))
            .and_then(Value::as_bool)
            .ok_or_else(|| "studio-replay-buffer needs armed: true or false.".to_string())?;
        let seconds = params
            .get("seconds")
            .and_then(Value::as_u64)
            .map(|seconds| seconds.clamp(1, 3600) as u32);
        self.studio.set_clips_for_run(armed, seconds);
        Ok(json!({ "armed": armed, "seconds": seconds }))
    }
}

impl StudioSmoke {
    /// The device list, once `devices.list` answered, waiting up to `wait`
    /// for a device `pick` accepts.
    async fn wait_for_device(
        &self,
        wait: Duration,
        what: &str,
        pick: impl Fn(&[Device]) -> Option<Device>,
    ) -> Result<Device, String> {
        let snapshot = wait_for(self.studio.watch(), wait, what, |snapshot| {
            snapshot.sources.devices_known && pick(&snapshot.sources.devices.devices).is_some()
        })
        .await?;
        pick(&snapshot.sources.devices.devices).ok_or_else(|| format!("{what}: none."))
    }

    /// A camera or microphone for a smoke ([`fixture_devices`]): a fixture
    /// only, unless the run sets `VIDEORC_SMOKE_ALLOW_REAL_DEVICES=1`. An
    /// explicit real id is refused at once; with no id, the wait ends with
    /// the opt-in named.
    async fn wait_for_smoke_device(
        &self,
        wait: Duration,
        kind: DeviceKind,
        wanted: Option<&str>,
    ) -> Result<Device, String> {
        let allow_real = fixture_devices::real_devices_allowed_by_env();
        if let Some(refusal) =
            wanted.and_then(|id| fixture_devices::refuse_explicit_id(&kind, id, allow_real))
        {
            return Err(refusal);
        }
        let what = match wanted {
            Some(id) => format!("{kind:?} {id} is not available to select."),
            None => fixture_devices::no_device_error(&kind, allow_real),
        };
        self.wait_for_device(wait, &what, |devices| {
            fixture_devices::pick_smoke_device(devices, &kind, wanted, allow_real).cloned()
        })
        .await
        .map_err(|_| what.clone())
    }

    async fn select_screen(&self, params: Map<String, Value>) -> Result<Value, String> {
        let wait = Duration::from_millis(millis(&params, "timeoutMs", 15_000));
        let settle = Duration::from_millis(millis(&params, "settleMs", 1000));
        let wanted = text_param(&params, "sourceId").map(str::to_string);
        let what = match &wanted {
            Some(id) => format!("Screen source {id} is not available to select"),
            None => "No available ScreenCaptureKit screen/window source to select".to_string(),
        };
        let device = self
            .wait_for_device(wait, &what, |devices| {
                pick_device(
                    devices,
                    &[DeviceKind::Screen, DeviceKind::Window],
                    wanted.as_deref(),
                    |device| device.id.contains("screencapturekit") || !cfg!(target_os = "macos"),
                )
                .cloned()
            })
            .await
            .map_err(|_| format!("{what}."))?;
        // A real screen replaces the test pattern, as Electron's hook does.
        if test_pattern(&self.studio.snapshot()) {
            self.studio
                .set_test_pattern(false)
                .await
                .map_err(|error| format!("The test pattern did not turn off: {error}"))?;
        }
        self.studio
            .select_source_device(SourceKind::Capture, Some(&device.id))
            .await?;
        tokio::time::sleep(settle).await;
        let kind = if device.kind == DeviceKind::Window {
            "window"
        } else {
            "screen"
        };
        Ok(json!({ "id": device.id, "kind": kind }))
    }

    async fn select_camera(&self, params: Map<String, Value>) -> Result<Value, String> {
        let wait = Duration::from_millis(millis(&params, "timeoutMs", 10_000));
        let settle = Duration::from_millis(millis(&params, "settleMs", 600));
        if params.get("off").and_then(Value::as_bool) == Some(true) {
            self.studio
                .select_source_device(SourceKind::Camera, None)
                .await?;
            tokio::time::sleep(settle).await;
            return Ok(json!({ "cameraId": null, "cameraOff": true }));
        }
        let wanted = text_param(&params, "cameraId").map(str::to_string);
        let device = self
            .wait_for_smoke_device(wait, DeviceKind::Camera, wanted.as_deref())
            .await?;
        self.studio
            .select_source_device(SourceKind::Camera, Some(&device.id))
            .await?;
        tokio::time::sleep(settle).await;
        Ok(json!({ "cameraId": device.id }))
    }

    /// The microphone switched the way its picker switches it, live in a
    /// session (Electron's `roomMicrophoneSelect`: `switchSourceDeviceLive`).
    /// `{microphoneId?}` picks that one, else the first fixture microphone;
    /// `{off: true}` picks none.
    async fn select_microphone(&self, params: Map<String, Value>) -> Result<Value, String> {
        let wait = Duration::from_millis(millis(&params, "timeoutMs", 10_000));
        let settle = Duration::from_millis(millis(&params, "settleMs", 600));
        if params.get("off").and_then(Value::as_bool) == Some(true) {
            self.studio
                .select_source_device(SourceKind::Microphone, None)
                .await?;
            tokio::time::sleep(settle).await;
            return Ok(json!({ "microphoneId": null }));
        }
        let wanted = text_param(&params, "microphoneId").map(str::to_string);
        let device = self
            .wait_for_smoke_device(wait, DeviceKind::Microphone, wanted.as_deref())
            .await?;
        self.studio
            .select_source_device(SourceKind::Microphone, Some(&device.id))
            .await?;
        tokio::time::sleep(settle).await;
        Ok(json!({ "microphoneId": device.id }))
    }

    /// The microphone row's mute (Electron's `microphone('mute' |
    /// 'unmute')`: `requestRemoteMicrophoneMute`). `{muted: bool}`; answers
    /// whether it landed, refusing by name when it didn't.
    async fn microphone_mute(&self, params: Map<String, Value>) -> Result<Value, String> {
        let muted = params
            .get("muted")
            .and_then(Value::as_bool)
            .ok_or("studio-microphone-mute needs muted (true or false).")?;
        if !self.studio.request_microphone_mute(muted).await {
            return Err(format!(
                "The microphone {} did not land (the session refused it, or its state is unknown).",
                if muted { "mute" } else { "unmute" }
            ));
        }
        Ok(json!({ "muted": muted }))
    }

    /// `studio-live-audio-hold {held?}`: the live audio sync held off the
    /// sessions `smoke:rnnoise` starts on the backend
    /// ([`Studio::hold_live_audio`]). Without `held` it only reads. A
    /// debug build's own.
    #[cfg(debug_assertions)]
    fn live_audio_hold(&self, params: &Map<String, Value>) -> Result<Value, String> {
        match params.get("held") {
            None => {}
            Some(Value::Bool(held)) => self.studio.hold_live_audio(*held),
            Some(_) => return Err("studio-live-audio-hold takes held: true or false.".into()),
        }
        Ok(live_audio_hold_json(self.studio.live_audio_hold()))
    }

    async fn select_camera_shape(&self, params: Map<String, Value>) -> Result<Value, String> {
        let shape = text_param(&params, "shape").unwrap_or("circle").to_string();
        let settle = Duration::from_millis(millis(&params, "settleMs", DEFAULT_SETTLE_MS));
        let patch = camera_shape_patch(&shape);
        if !self.studio.apply_camera_preset(patch, false).await {
            return Err(format!("Could not apply camera shape {shape}."));
        }
        let shown = |snapshot: &StudioSnapshot| {
            snapshot.settings.capture_doc["layout"]["cameraShape"].as_str() == Some(shape.as_str())
        };
        if !shown(&self.studio.snapshot()) {
            wait_for(
                self.studio.watch(),
                SWITCH_WAIT,
                &format!("camera shape {shape} to become active"),
                shown,
            )
            .await?;
        }
        tokio::time::sleep(settle).await;
        Ok(json!({
            "shape": shape,
            "pressed": true,
            "editModeActivated": false,
            "label": shape,
        }))
    }

    async fn select_layout_preset(&self, params: Map<String, Value>) -> Result<Value, String> {
        let preset = text_param(&params, "preset")
            .unwrap_or("screen-only")
            .to_string();
        let settle = Duration::from_millis(millis(&params, "settleMs", 600));
        let shown = |snapshot: &StudioSnapshot| {
            serde_json::to_value(&snapshot.settings.capture.layout.layout_preset).ok()
                == Some(Value::String(preset.clone()))
        };
        if !shown(&self.studio.snapshot()) {
            // A 9:16 layout needs the 9:16 orientation first, as Electron's
            // command switches it before it presses the button.
            let vertical = preset.starts_with("vertical-");
            if !self.studio.apply_layout_preset(&preset).await
                && !(self.studio.switch_orientation(vertical).await
                    && self.studio.apply_layout_preset(&preset).await)
            {
                // Electron's words: a layout it knows but won't take is
                // disabled; a name it doesn't know isn't found.
                let known = serde_json::from_value::<videorc_protocol::LayoutPreset>(
                    Value::String(preset.clone()),
                )
                .is_ok();
                return Err(if known {
                    format!("Layout preset {preset} is disabled.")
                } else {
                    format!("Could not find layout preset {preset}.")
                });
            }
            wait_for(
                self.studio.watch(),
                SWITCH_WAIT * 2,
                &format!("layout preset {preset} to become active"),
                shown,
            )
            .await?;
        }
        tokio::time::sleep(settle).await;
        Ok(json!({ "preset": preset, "pressed": true, "disabled": false }))
    }

    async fn scene_save(&self, params: Map<String, Value>) -> Result<Value, String> {
        let name = text_param(&params, "name")
            .ok_or("studio-scene-save needs a name.")?
            .to_string();
        let update = text_param(&params, "updateId").map(str::to_string);
        let snapshot = self.studio.snapshot();
        let library = snapshot
            .scenes
            .library
            .as_ref()
            .ok_or("The scene library has not loaded.")?;
        if snapshot.scenes.read_only {
            return Err("The scene library is read-only.".into());
        }
        let template_id = update.as_deref().unwrap_or(&library.on_stream_id);
        let template = library
            .scenes
            .iter()
            .find(|scene| scene.id == template_id)
            .or_else(|| library.scenes.first())
            .ok_or("There is no scene to save from.")?;
        if update.is_some() && template.id != template_id {
            return Err(format!("No scene {template_id} to update."));
        }
        let visual = self
            .studio
            .working_scene_visual()
            .ok_or("The look on stream cannot be saved yet.")?;
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let id = update
            .clone()
            .unwrap_or_else(|| format!("scene-{}", uuid::Uuid::new_v4()));
        let saved = SavedScene {
            id: id.clone(),
            name,
            created_at: if update.is_some() {
                template.created_at.clone()
            } else {
                now.clone()
            },
            updated_at: now,
            visual,
            audio: update.as_ref().and(template.audio.clone()),
            cloud: update.as_ref().and(template.cloud.clone()),
        };
        let scene = scene_from_saved(&saved, template);
        let stored = if update.is_some() {
            self.studio.edit_scene(&scene, None).await
        } else {
            self.studio
                .insert_scenes(&[scene], None, &std::collections::HashMap::new())
                .await
        };
        if !stored {
            return Err(format!(
                "The scene was not saved: {}",
                self.studio.snapshot().last_error.unwrap_or_default()
            ));
        }
        let applied = self.studio.apply_saved_scene_by_id(&id).await;
        Ok(json!({ "id": id, "saved": true, "applied": applied }))
    }

    async fn scene_apply(&self, params: Map<String, Value>) -> Result<Value, String> {
        let id = text_param(&params, "id")
            .ok_or("studio-scene-apply needs an id.")?
            .to_string();
        // `applySavedScene(id, visual)`: the scene with these sources and
        // layout (`repaired`); a source that isn't there is refused exactly,
        // answered as `applied: false` with the refusal, as Electron's apply
        // answers false.
        if let Some(visual) = params.get("visual").filter(|visual| visual.is_object()) {
            let result = self
                .studio
                .apply_saved_scene(&id, Some(visual.clone()), ApplyOptions::default())
                .await;
            return Ok(json!({
                "applied": result.ok,
                "message": result.message,
                "state": scenes_json(&self.studio.snapshot()),
            }));
        }
        if params.get("wait").and_then(Value::as_bool) == Some(false) {
            // smart-scenes' timed switches: the request time is the caller's,
            // and the apply runs on.
            let studio = self.studio.clone();
            tokio::spawn(async move {
                studio.apply_saved_scene_by_id(&id).await;
            });
            return Ok(json!({ "requested": true }));
        }
        let wait = Duration::from_millis(millis(&params, "timeoutMs", DEFAULT_SESSION_WAIT_MS));
        if !self.studio.apply_saved_scene_by_id(&id).await {
            return Err(format!(
                "Scene {id} did not go on stream: {}",
                self.studio.snapshot().last_error.unwrap_or_default()
            ));
        }
        let snapshot = wait_for(
            self.studio.watch(),
            wait,
            "the scene on stream",
            |snapshot| {
                snapshot.scenes.on_stream_id.as_deref() == Some(id.as_str())
                    && snapshot.scenes.pending_scene_id.is_none()
            },
        )
        .await?;
        Ok(json!({ "applied": true, "state": scenes_json(&snapshot) }))
    }

    async fn scene_delete(&self, params: Map<String, Value>) -> Result<Value, String> {
        let id = text_param(&params, "id").ok_or("studio-scene-delete needs an id.")?;
        if !self.studio.delete_scene(id).await {
            return Err(format!("Scene {id} was not deleted."));
        }
        Ok(json!({ "deleted": true, "state": scenes_json(&self.studio.snapshot()) }))
    }

    async fn scene_layout(&self, params: Map<String, Value>) -> Result<Value, String> {
        let patch = params
            .get("patch")
            .and_then(Value::as_object)
            .cloned()
            .ok_or("studio-scene-layout needs a patch object.")?;
        if !self.studio.apply_camera_preset(patch, false).await {
            return Err("The layout change was refused.".into());
        }
        Ok(json!({ "applied": true, "state": scenes_json(&self.studio.snapshot()) }))
    }

    async fn scene_background(&self, params: Map<String, Value>) -> Result<Value, String> {
        let background = match params.get("background") {
            None | Some(Value::Null) => None,
            Some(background) if background.is_object() => Some(background),
            Some(_) => return Err("studio-scene-background takes an object or null.".into()),
        };
        if !self.studio.set_working_background(background).await {
            return Err("The background did not apply.".into());
        }
        Ok(json!({ "applied": true, "state": scenes_json(&self.studio.snapshot()) }))
    }

    async fn background_remove(&self, params: Map<String, Value>) -> Result<Value, String> {
        let slot_id =
            text_param(&params, "slotId").ok_or("studio-background-remove needs a slotId.")?;
        let next = self
            .studio
            .remove_background_slot(slot_id)
            .await
            .map_err(|error| error.message)?;
        Ok(json!({
            "removed": true,
            "slotId": slot_id,
            "backgroundSlots": next.smoke_slots_json(),
            "state": scenes_json(&self.studio.snapshot()),
        }))
    }

    #[cfg(debug_assertions)]
    fn watchdog_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let view: crate::livestream::watchdog::WatchdogAlertsView =
            serde_json::from_value(Value::Object(params))
                .map_err(|error| format!("studio-watchdog-seed payload did not read: {error}"))?;
        let count = view.alerts.len();
        self.studio.seed_watchdog_alerts_for_smoke(view);
        Ok(json!({ "seeded": true, "count": count }))
    }

    #[cfg(debug_assertions)]
    fn live_sources_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let view = if params.is_empty() {
            None
        } else {
            Some(
                serde_json::from_value::<crate::studio::live_sources::LiveSourcesView>(
                    Value::Object(params),
                )
                .map_err(|error| {
                    format!("studio-live-sources-seed payload did not read: {error}")
                })?,
            )
        };
        let cleared = view.is_none();
        self.studio.seed_live_sources_for_smoke(view);
        Ok(json!({ "seeded": !cleared, "cleared": cleared }))
    }

    #[cfg(debug_assertions)]
    fn camera_state_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::sources_section::SmokeCameraStateSeed =
            serde_json::from_value(Value::Object(params)).map_err(|error| {
                format!("studio-camera-state-seed payload did not read: {error}")
            })?;
        let cleared = seed.clear;
        self.studio.seed_camera_state_for_smoke(seed);
        Ok(json!({ "seeded": !cleared, "cleared": cleared }))
    }

    #[cfg(debug_assertions)]
    fn chat_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::live_chat::SmokeChatSeed =
            serde_json::from_value(Value::Object(params))
                .map_err(|error| format!("studio-chat-seed payload did not read: {error}"))?;
        let cleared = seed.clear;
        self.studio.seed_chat_for_smoke(seed);
        Ok(json!({
            "seeded": !cleared,
            "cleared": cleared,
            "messageCount": self.studio.live_chat_now().messages.len(),
        }))
    }

    #[cfg(debug_assertions)]
    fn notices_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        use std::time::Instant;

        use crate::livestream::cloud_status::{
            CloudHold, CloudOnAirDevice, CloudShow, CloudStatus,
        };
        use crate::notices::{AudioIssue, MicrophoneNotice, MicrophonePhase};
        use crate::studio::SmokeNoticesSeed;
        use crate::studio::session::{RecordingFailedNotice, SessionActivity};

        let clear = params
            .get("clear")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut seed = SmokeNoticesSeed {
            clear,
            ..SmokeNoticesSeed::default()
        };

        if let Some(kind) = text_param(&params, "runtimeNotice") {
            let custom_message = text_param(&params, "message").map(str::to_string);
            match kind {
                "failed" => {
                    let message = custom_message.unwrap_or_else(|| {
                        "Recording stopped because the encoder hit a disk error.".to_string()
                    });
                    let output_path = text_param(&params, "outputPath")
                        .unwrap_or("/tmp/videorc-smoke-recording.mp4")
                        .to_string();
                    seed.runtime_notice = Some(Some(RecordingFailedNotice {
                        activity: SessionActivity::Recording,
                        message,
                        session_id: Some("smoke-rec-1".to_string()),
                        output_path: Some(output_path),
                        at: Instant::now(),
                        ended_by_windows: false,
                    }));
                    seed.microphone_notice = Some(None);
                }
                "microphone" => {
                    let message = custom_message.unwrap_or_else(|| {
                        "Your microphone stopped sending audio during the recording.".to_string()
                    });
                    seed.runtime_notice = Some(None);
                    seed.microphone_notice = Some(Some(MicrophoneNotice {
                        audio_issues: vec![AudioIssue {
                            code: "microphone-disconnected".to_string(),
                            message: message.clone(),
                        }],
                        activity: crate::notices::RuntimeActivity::Recording,
                        phase: MicrophonePhase::Active,
                        message,
                        session_id: Some("smoke-rec-1".to_string()),
                    }));
                }
                "clear" => {
                    seed.runtime_notice = Some(None);
                    seed.microphone_notice = Some(None);
                }
                other => {
                    return Err(format!(
                        "studio-notices-seed runtimeNotice must be failed, microphone or clear (got {other})."
                    ));
                }
            }
        }

        if let Some(mode) = text_param(&params, "cloudResume") {
            let talk_show = CloudShow {
                id: "smoke-cloud-show-1".to_string(),
                node_id: "livekit".to_string(),
                created_at: None,
                expires_at: None,
                resumable: true,
                kind: Some("talk".to_string()),
                output_profile: None,
            };
            match mode {
                "live" => {
                    seed.cloud_status = Some(Some(CloudStatus {
                        phase: "live".to_string(),
                        entitled: true,
                        show: Some(talk_show),
                        connected: true,
                        hold: Some(CloudHold {
                            active: true,
                            since: None,
                            reason: Some("disconnected".to_string()),
                            remaining_seconds: Some(180),
                        }),
                        ..CloudStatus::default()
                    }));
                }
                "waiting" => {
                    seed.cloud_status = Some(Some(CloudStatus {
                        phase: "live".to_string(),
                        entitled: true,
                        show: Some(talk_show),
                        connected: true,
                        hold: Some(CloudHold {
                            active: true,
                            since: None,
                            reason: Some("hand-off".to_string()),
                            remaining_seconds: Some(180),
                        }),
                        on_air: Some(CloudOnAirDevice {
                            name: None,
                            kind: "computer".to_string(),
                            source: "feed".to_string(),
                            waiting: true,
                            this_device: true,
                            since: "2026-11-29T20:00:00Z".to_string(),
                        }),
                        ..CloudStatus::default()
                    }));
                }
                "clear" => {
                    seed.cloud_status = Some(None);
                }
                other => {
                    return Err(format!(
                        "studio-notices-seed cloudResume must be live, waiting or clear (got {other})."
                    ));
                }
            }
        }

        if let Some(empty) = params.get("emptyTakeovers").and_then(Value::as_bool) {
            seed.empty_takeovers = Some(empty);
        }

        self.studio.seed_notices_for_smoke(seed);
        let snapshot = self.studio.snapshot();
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "hasRuntimeNotice": snapshot.session.notice.is_some(),
            "hasMicrophoneNotice": snapshot.session.microphone_notice.is_some(),
            "hasCloudStatus": self.studio.cloud_now().status.is_some(),
            "emptyTakeovers": snapshot.smoke_empty_takeovers,
        }))
    }

    #[cfg(debug_assertions)]
    fn screen_privacy_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        use crate::studio::SmokeScreenPrivacySeed;
        use crate::studio::scene_on_stream::RoomScreenPrivacy;

        let clear = params
            .get("clear")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut seed = SmokeScreenPrivacySeed {
            clear,
            ..SmokeScreenPrivacySeed::default()
        };

        if let Some(value) = params.get("privacy") {
            if value.is_null() {
                seed.privacy = Some(None);
            } else {
                let privacy: videorc_protocol::ScreenPrivacy =
                    serde_json::from_value(value.clone()).map_err(|error| {
                        format!("studio-screen-privacy-seed privacy did not read: {error}")
                    })?;
                seed.privacy = Some(Some(privacy));
            }
        }

        if let Some(value) = params.get("room") {
            if value.is_null() {
                seed.room = Some(None);
            } else if let Some(obj) = value.as_object() {
                let observations = obj
                    .get("observations")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                seed.room = Some(Some(RoomScreenPrivacy {
                    hidden: obj.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                    status: obj
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    source_blocked_at: obj
                        .get("sourceBlockedAt")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    observations,
                }));
            } else {
                return Err("studio-screen-privacy-seed room must be an object or null.".into());
            }
        }

        if let Some(value) = params.get("fixtureDevices") {
            if value.is_null() {
                self.studio.seed_room_fixture_devices(Vec::new());
            } else {
                let fixtures: Vec<Device> = serde_json::from_value(value.clone()).map_err(|e| {
                    format!("studio-screen-privacy-seed fixtureDevices did not read: {e}")
                })?;
                self.studio.seed_room_fixture_devices(fixtures);
            }
        } else if clear {
            self.studio.seed_room_fixture_devices(Vec::new());
        }

        self.studio.seed_screen_privacy_for_smoke(seed);
        let snapshot = self.studio.snapshot();
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "hasPrivacyOverride": snapshot.smoke_screen_privacy.is_some(),
            "hasRoomOverride": snapshot.smoke_room_screen_privacy.is_some(),
        }))
    }

    #[cfg(debug_assertions)]
    async fn destinations_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        use crate::livestream::SmokeCategorySearchSeed;
        use crate::livestream::accounts::{PlatformAccount, ProviderCredentials};
        use crate::studio::SmokeDestinationsParitySeed;

        let clear = params
            .get("clear")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let clear_chat_commands = params
            .get("clearChatCommands")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut seed = SmokeDestinationsParitySeed {
            clear,
            ..SmokeDestinationsParitySeed::default()
        };

        if let Some(value) = params.get("accounts") {
            let accounts: Vec<PlatformAccount> =
                serde_json::from_value(value.clone()).map_err(|error| {
                    format!("studio-destinations-parity-seed accounts did not read: {error}")
                })?;
            seed.accounts = Some(accounts);
        }

        if let Some(value) = params.get("credentials") {
            let credentials: Vec<ProviderCredentials> = serde_json::from_value(value.clone())
                .map_err(|error| {
                    format!("studio-destinations-parity-seed credentials did not read: {error}")
                })?;
            seed.credentials = Some(credentials);
        }

        if let Some(value) = params.get("categorySearch") {
            if value.is_null() {
                seed.category_search = Some(None);
            } else if let Some(obj) = value.as_object() {
                let pending = obj.get("pending").and_then(Value::as_bool).unwrap_or(false);
                let results = obj
                    .get("results")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let id = item.get("id").and_then(Value::as_str)?;
                                let name = item.get("name").and_then(Value::as_str)?;
                                Some((id.to_string(), name.to_string()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                seed.category_search = Some(Some(SmokeCategorySearchSeed { pending, results }));
            } else {
                return Err(
                    "studio-destinations-parity-seed categorySearch must be an object or null."
                        .into(),
                );
            }
        }

        if let Some(value) = params.get("twitchCategory") {
            if value.is_null() {
                seed.twitch_category = Some(None);
            } else if let Some(obj) = value.as_object() {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("studio-destinations-parity-seed twitchCategory.id must be a string.")?;
                let name = obj.get("name").and_then(Value::as_str).ok_or(
                    "studio-destinations-parity-seed twitchCategory.name must be a string.",
                )?;
                seed.twitch_category = Some(Some((id.to_string(), name.to_string())));
            } else {
                return Err(
                    "studio-destinations-parity-seed twitchCategory must be an object or null."
                        .into(),
                );
            }
        }

        if let Some(value) = params.get("xCategory") {
            if value.is_null() {
                seed.x_category = Some(None);
            } else if let Some(obj) = value.as_object() {
                let id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("studio-destinations-parity-seed xCategory.id must be a string.")?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("studio-destinations-parity-seed xCategory.name must be a string.")?;
                seed.x_category = Some(Some((id.to_string(), name.to_string())));
            } else {
                return Err(
                    "studio-destinations-parity-seed xCategory must be an object or null.".into(),
                );
            }
        }

        if let Some(value) = params.get("oauthStartUrl") {
            seed.oauth_start_url = Some(value.as_str().map(str::to_string));
        }
        if let Some(value) = params.get("xCapability") {
            seed.x_capability = Some(if value.is_null() {
                None
            } else {
                Some(
                    serde_json::from_value(value.clone())
                        .map_err(|error| format!("xCapability did not read: {error}"))?,
                )
            });
        }
        if let Some(value) = params.get("xLiveCategories") {
            let categories: Vec<crate::livestream::x_categories::XLiveCategory> =
                serde_json::from_value(value.clone()).map_err(|error| {
                    format!("studio-destinations-parity-seed xLiveCategories did not read: {error}")
                })?;
            seed.x_live_categories = Some(categories);
        }

        if let Some(value) = params.get("xLiveCategoriesStatus") {
            use crate::livestream::x_categories::XLiveCategoriesStatus;
            let status = match value.as_str() {
                Some("idle") => XLiveCategoriesStatus::Idle,
                Some("loading") => XLiveCategoriesStatus::Loading,
                Some("ready") => XLiveCategoriesStatus::Ready,
                Some("failed") => XLiveCategoriesStatus::Failed,
                _ => {
                    return Err(
                        "studio-destinations-parity-seed xLiveCategoriesStatus must be idle, loading, ready, or failed."
                            .into(),
                    );
                }
            };
            seed.x_live_categories_status = Some(status);
        }

        if let Some(value) = params.get("draftTitle") {
            let title = value
                .as_str()
                .ok_or("studio-destinations-parity-seed draftTitle must be a string.")?;
            seed.draft_title = Some(title.to_string());
        }

        if let Some(value) = params.get("xLive") {
            if value.is_null() {
                seed.x_live = Some(None);
            } else if let Some(obj) = value.as_object() {
                let broadcast_id = obj
                    .get("broadcastId")
                    .and_then(Value::as_str)
                    .unwrap_or("smoke-x-broadcast")
                    .to_string();
                let account_id = obj
                    .get("accountId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let pending = obj.get("pending").and_then(Value::as_bool).unwrap_or(false);
                let failure = obj
                    .get("failure")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let update_result = match obj.get("updateResult") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(res)) => {
                        if let Some(err) = res.get("error").and_then(Value::as_str) {
                            Some(Err(err.to_string()))
                        } else {
                            let ok: crate::livestream::x_live_edit::XBroadcastUpdated =
                                serde_json::from_value(Value::Object(res.clone())).map_err(
                                    |error| {
                                        format!(
                                            "studio-destinations-parity-seed xLive.updateResult did not read: {error}"
                                        )
                                    },
                                )?;
                            Some(Ok(ok))
                        }
                    }
                    Some(_) => {
                        return Err(
                            "studio-destinations-parity-seed xLive.updateResult must be an object or null."
                                .into(),
                        );
                    }
                };
                let retry_categories = match obj.get("retryCategories") {
                    None | Some(Value::Null) => None,
                    Some(cats) => Some(
                        serde_json::from_value::<
                            Vec<crate::livestream::x_categories::XLiveCategory>,
                        >(cats.clone())
                        .map_err(|error| {
                            format!(
                                "studio-destinations-parity-seed xLive.retryCategories did not read: {error}"
                            )
                        })?,
                    ),
                };
                seed.x_live = Some(Some(crate::livestream::SmokeXLiveParityOverride {
                    broadcast_id,
                    account_id,
                    pending,
                    failure,
                    update_result,
                    retry_categories,
                }));
            } else {
                return Err(
                    "studio-destinations-parity-seed xLive must be an object or null.".into(),
                );
            }
        }

        if let Some(value) = params.get("thumbnailAssetId") {
            if value.is_null() {
                seed.thumbnail_asset_id = Some(None);
            } else if let Some(id) = value.as_str() {
                seed.thumbnail_asset_id = Some(Some(id.to_string()));
            } else {
                return Err(
                    "studio-destinations-parity-seed thumbnailAssetId must be a string or null."
                        .into(),
                );
            }
        }

        if let Some(value) = params.get("thumbnailError") {
            if value.is_null() {
                seed.thumbnail_error = Some(None);
            } else if let Some(message) = value.as_str() {
                seed.thumbnail_error = Some(Some(message.to_string()));
            } else {
                return Err(
                    "studio-destinations-parity-seed thumbnailError must be a string or null."
                        .into(),
                );
            }
        }

        // The Go Live panel's "Stream settings" row without a Go Live press:
        // `"ready"` (Checked), `{ "failed": "<why>" }` (Couldn't check, with
        // Retry) or `null` (Not checked yet).
        if let Some(value) = params.get("outputCheck") {
            seed.output_check = Some(match value {
                Value::Null => crate::livestream::ready::Topology::NotRequested,
                Value::String(word) if word == "ready" => {
                    crate::livestream::ready::Topology::Ready {
                        key: String::new(),
                        result: Value::Null,
                    }
                }
                Value::Object(map) if map.get("failed").and_then(Value::as_str).is_some() => {
                    crate::livestream::ready::Topology::Failed {
                        key: String::new(),
                        message: map["failed"].as_str().unwrap_or_default().to_string(),
                    }
                }
                _ => {
                    return Err(
                        "studio-destinations-parity-seed outputCheck must be \"ready\", { failed } or null."
                            .into(),
                    );
                }
            });
        }

        if let Some(value) = params.get("livestreamingLocked") {
            if value.is_null() {
                seed.livestreaming_locked = Some(None);
            } else if let Some(reason) = value.as_str() {
                seed.livestreaming_locked = Some(Some(reason.to_string()));
            } else {
                return Err(
                    "studio-destinations-parity-seed livestreamingLocked must be a string or null."
                        .into(),
                );
            }
        }

        let refresh_accounts = clear && seed.accounts.is_none() && seed.credentials.is_none();
        self.studio.seed_destinations_parity_for_smoke(seed);

        if refresh_accounts {
            self.studio.refresh_platform_accounts().await;
        }
        if let Some(offline) = params
            .get("chatCommandsOffline")
            .and_then(Value::as_bool)
            .or(clear.then_some(false))
        {
            self.studio.seed_chat_commands_offline_for_smoke(offline);
        }
        if let Some(delay_ms) = params
            .get("chatCommandsDeleteDelayMs")
            .and_then(Value::as_u64)
            .or(clear.then_some(0))
        {
            self.studio
                .seed_chat_commands_delete_delay_for_smoke(delay_ms);
        }
        if clear_chat_commands {
            let existing = self
                .studio
                .chat_commands_now()
                .state
                .map(|s| s.commands)
                .unwrap_or_default();
            for command in existing {
                let _ = self
                    .studio
                    .delete_chat_command(&command.id, &command.name)
                    .await;
            }
        }

        let details = self.studio.details_now();
        let platforms = self.studio.platforms_now();
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "accountCount": platforms.accounts.len(),
            "hasCategorySearchSeed": details.smoke_category_search.is_some(),
            "thumbnailAssetId": details.draft.as_ref().and_then(|d| d.thumbnail_asset_id.clone()),
            "thumbnailError": details.smoke_thumbnail_error,
        }))
    }

    #[cfg(debug_assertions)]
    async fn discord_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        use crate::livestream::discord::{Preview, Snapshot};
        use crate::studio::SmokeDiscordParitySeed;

        let clear = params
            .get("clear")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let loading = params
            .get("loading")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let session_active = params
            .get("sessionActive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let connecting = params
            .get("connecting")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mock_actions = params
            .get("mockActions")
            .and_then(Value::as_bool)
            .unwrap_or(!clear);

        let mut seed = SmokeDiscordParitySeed {
            clear,
            loading,
            session_active,
            connecting,
            mock_actions,
            ..SmokeDiscordParitySeed::default()
        };

        if let Some(value) = params.get("error") {
            if value.is_null() {
                seed.error = Some(None);
            } else if let Some(msg) = value.as_str() {
                seed.error = Some(Some(msg.to_string()));
            } else {
                return Err("studio-discord-parity-seed error must be a string or null.".into());
            }
        }

        if let Some(value) = params.get("snapshot")
            && !value.is_null()
        {
            let snapshot: Snapshot = serde_json::from_value(value.clone()).map_err(|error| {
                format!("studio-discord-parity-seed snapshot did not read: {error}")
            })?;
            seed.snapshot = Some(snapshot);
        }

        if let Some(value) = params.get("preview")
            && !value.is_null()
        {
            let preview: Preview = serde_json::from_value(value.clone()).map_err(|error| {
                format!("studio-discord-parity-seed preview did not read: {error}")
            })?;
            seed.preview = Some(preview);
        }

        self.studio.seed_discord_parity_for_smoke(seed);

        if clear {
            self.studio.refresh_discord_for_smoke().await;
        }

        let details = self.studio.details_now();
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "hasSnapshot": details.discord.is_some(),
            "webhookCount": details.discord.as_ref().map_or(0, |s| s.webhooks.len()),
            "hasError": details.discord_error.is_some(),
        }))
    }

    /// Debug-only smoke seam (`studio-stream-manager-parity-seed`): seeds or
    /// clears Stream Manager live dashboard, live chat, and clip availability
    /// for Stream Manager parity proofs (`P945`-`P951`, `P983`-`P989`,
    /// `P1007`-`P1022`).
    #[cfg(debug_assertions)]
    fn stream_manager_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::dashboard::SmokeStreamManagerSeed =
            serde_json::from_value(Value::Object(params)).map_err(|error| {
                format!("studio-stream-manager-parity-seed params did not read: {error}")
            })?;
        let clear = seed.clear;
        self.studio.seed_stream_manager_for_smoke(seed);
        let board = self.studio.dashboard_now();
        let chat = self.studio.live_chat_now();
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "session": board.session.as_str(),
            "providerCount": chat.providers.len(),
            "messageCount": chat.messages.len(),
            "clipAvailable": self.studio.clip_available_now(),
        }))
    }

    /// Debug-only smoke seam (`studio-cohost-parity-seed`): seeds local
    /// Co-host pane states and intercepts Co-host/overlay/highlight/entitlements
    /// RPCs with zero cloud AI spend (`P1256`-`P1280`).
    #[cfg(debug_assertions)]
    async fn cohost_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        use crate::client::cohost_parity_mock::SmokeCohostParitySeed;
        use crate::studio::live_chat::SmokeChatSeed;
        use crate::studio::settings::{SettingWrite, keys};

        let seed: SmokeCohostParitySeed = serde_json::from_value(Value::Object(params))
            .map_err(|error| format!("studio-cohost-parity-seed params did not read: {error}"))?;
        let clear = seed.clear;
        if clear {
            self.studio.backend().seed_cohost_parity_mock(&seed);
            self.studio.seed_chat_for_smoke(SmokeChatSeed {
                clear: true,
                ..Default::default()
            });
            return Ok(json!({ "seeded": false, "cleared": true, "emitted": 0 }));
        }

        let mut writes: Vec<SettingWrite> = Vec::new();
        if let Some(consent) = seed.ai_consent {
            writes.push(write_ai_consent(consent));
        }
        if let Some(posting) = seed.posting_consent {
            writes.push(SettingWrite::text(
                keys::BUDDY_AUTO_CHAT_CONSENT,
                if posting { "1" } else { "0" },
            ));
        }
        if let Some(nudge) = seed.nudge_dismissed {
            writes.push(SettingWrite::text(
                keys::COHOST_NUDGE_DISMISSED,
                if nudge { "1" } else { "0" },
            ));
        }
        if let Some(listen) = seed.listen_prompt_dismissed {
            writes.push(SettingWrite::text(
                keys::COHOST_LISTEN_PROMPT_DISMISSED,
                if listen { "1" } else { "0" },
            ));
        }
        if !writes.is_empty() {
            self.settings_ready().await?;
            self.studio
                .write_settings(writes)
                .await
                .map_err(|error| format!("Co-host parity settings write failed: {error}"))?;
        }
        if seed.on_air.is_some() || seed.chat.is_some() {
            self.studio.seed_chat_for_smoke(SmokeChatSeed {
                on_air: seed.on_air,
                snapshot: seed.chat.clone(),
                ..Default::default()
            });
        }
        let emitted = self.studio.backend().seed_cohost_parity_mock(&seed);
        Ok(json!({
            "seeded": true,
            "cleared": false,
            "emitted": emitted,
        }))
    }

    /// Debug-only smoke seam (`studio-cohost-parity-calls`): returns the RPC
    /// mutation calls recorded by the local Co-host parity mock.
    #[cfg(debug_assertions)]
    fn cohost_parity_calls(&self) -> Result<Value, String> {
        let calls = self.studio.backend().cohost_parity_mock_calls();
        Ok(json!({ "calls": calls }))
    }

    /// Debug-only smoke seam (`studio-library-cloud-parity-seed`): seeds or
    /// clears Library player/markers, Library Cloud recordings/markers/ISO/
    /// archive, and Output Cloud Clips states for parity proofs (`P1352`-`P1377`).
    #[cfg(debug_assertions)]
    fn library_cloud_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::cloud_clips::SmokeLibraryCloudSeed =
            serde_json::from_value(Value::Object(params)).map_err(|error| {
                format!("studio-library-cloud-parity-seed params did not read: {error}")
            })?;
        let clear = seed.clear;
        let has_player = seed.player.is_some();
        let has_cloud = seed.cloud.is_some();
        let has_cloud_clips = seed.cloud_clips.is_some();
        self.studio.seed_library_cloud_for_smoke(seed);
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "hasPlayer": has_player,
            "hasCloud": has_cloud,
            "hasCloudClips": has_cloud_clips,
        }))
    }

    /// Debug-only smoke seam (`studio-avatar-parity-seed`): seeds or clears
    /// Avatar onboarding (`P1077`-`P1093`) and Alive creator (`P1133`-`P1149`)
    /// states locally with zero cloud AI spend.
    #[cfg(debug_assertions)]
    fn avatar_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::SmokeAvatarParitySeed =
            serde_json::from_value(Value::Object(params)).map_err(|error| {
                format!("studio-avatar-parity-seed params did not read: {error}")
            })?;
        let clear = seed.clear;
        let has_onboarding = seed.onboarding.is_some();
        let has_creator = seed.creator.is_some();
        self.studio.seed_avatar_parity_for_smoke(seed);
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
            "hasOnboarding": has_onboarding,
            "hasCreator": has_creator,
        }))
    }

    /// Debug-only smoke seam (`studio-scene-banners-parity-seed`): seeds or
    /// clears Scene inspector, Camera Background, Overlay inspector, and
    /// Banners/Images edge states (`P543`-`P615`).
    #[cfg(debug_assertions)]
    fn scene_banners_parity_seed(&self, params: Map<String, Value>) -> Result<Value, String> {
        let seed: crate::studio::SmokeSceneBannersParitySeed =
            serde_json::from_value(Value::Object(params)).map_err(|error| {
                format!("studio-scene-banners-parity-seed params did not read: {error}")
            })?;
        let clear = seed.clear;
        self.studio.seed_scene_banners_parity_for_smoke(seed);
        Ok(json!({
            "seeded": !clear,
            "cleared": clear,
        }))
    }
}

/// `studio-privacy-state`'s answer: the saved privacy settings.
fn privacy_json(snapshot: &StudioSnapshot) -> Value {
    serde_json::to_value(&snapshot.settings.families.privacy).unwrap_or(Value::Null)
}

fn scenes_param(params: &Map<String, Value>, key: &str) -> Result<Vec<Scene>, String> {
    let raw: Vec<&Value> = match params.get(key) {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(item @ Value::Object(_)) => vec![item],
        _ => return Err(format!("{key} must be a scene or a list of scenes.")),
    };
    raw.into_iter()
        .map(|item| normalize_scene(item).map_err(|reason| format!("{key}: {reason}")))
        .collect()
}

impl StudioSmoke {
    async fn scene_insert(&self, params: Map<String, Value>) -> Result<Value, String> {
        let scenes = scenes_param(&params, "scenes")?;
        let hints: std::collections::HashMap<String, String> = params
            .get("windowHints")
            .and_then(Value::as_object)
            .map(|hints| {
                hints
                    .iter()
                    .filter_map(|(id, hint)| Some((id.clone(), hint.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        if !self
            .studio
            .insert_scenes(&scenes, text_param(&params, "afterId"), &hints)
            .await
        {
            return Err(format!(
                "The scenes were not added: {}",
                self.studio.snapshot().last_error.unwrap_or_default()
            ));
        }
        Ok(json!({ "inserted": scenes.len(), "state": scenes_json(&self.studio.snapshot()) }))
    }

    async fn scene_edit(&self, params: Map<String, Value>) -> Result<Value, String> {
        let scene = scenes_param(&params, "scene")?
            .into_iter()
            .next()
            .ok_or("studio-scene-edit needs a scene.")?;
        if !self
            .studio
            .edit_scene(&scene, text_param(&params, "windowHint"))
            .await
        {
            return Err(format!("Scene {} was not saved.", scene.id));
        }
        Ok(json!({ "edited": true, "state": scenes_json(&self.studio.snapshot()) }))
    }

    async fn scene_move(&self, params: Map<String, Value>) -> Result<Value, String> {
        let id = text_param(&params, "id").ok_or("studio-scene-move needs an id.")?;
        let to = params
            .get("toIndex")
            .and_then(Value::as_u64)
            .ok_or("studio-scene-move needs toIndex.")? as usize;
        if !self.studio.move_scene(id, to).await {
            return Err(format!("Scene {id} did not move."));
        }
        Ok(json!({ "moved": true, "state": scenes_json(&self.studio.snapshot()) }))
    }

    /// A scene key as the global shortcut runs it; answered at once, the
    /// switch runs on (a key press never waits for its scene).
    fn shortcut(&self, params: Map<String, Value>) -> Result<Value, String> {
        let action = text_param(&params, "action")
            .ok_or("studio-shortcut needs an action.")?
            .to_string();
        // The microphone's global key (`apps/videorc/src/app/hotkeys.rs`
        // `"mic-toggle"`, Electron's `shortcut('mic-toggle')`): the same
        // toggle the key runs.
        if action == "mic-toggle" {
            let studio = self.studio.clone();
            tokio::spawn(async move {
                studio
                    .set_microphone_muted(crate::studio::MicrophoneMode::Toggle)
                    .await;
            });
            return Ok(json!({ "action": action }));
        }
        let snapshot = self.studio.snapshot();
        let ids: Vec<&str> = snapshot
            .scenes
            .scenes
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        let id = scene_for_action(&action, &ids, snapshot.scenes.on_stream_id.as_deref())
            .ok_or_else(|| format!("studio-shortcut: {action} names no scene."))?;
        let studio = self.studio.clone();
        let scene = id.clone();
        tokio::spawn(async move {
            studio.apply_saved_scene_by_id(&scene).await;
        });
        Ok(json!({ "action": action, "sceneId": id }))
    }

    async fn privacy_add_app(&self, params: Map<String, Value>) -> Result<Value, String> {
        let bundle =
            text_param(&params, "bundleId").ok_or("studio-privacy-add-app needs a bundleId.")?;
        let name = text_param(&params, "name").unwrap_or(bundle);
        let current = self.studio.snapshot().settings.families.privacy.clone();
        let next = add_password_manager(&current, bundle, name);
        self.studio
            .set_privacy_settings(&next)
            .await
            .map_err(|error| format!("The password manager was not added: {error}"))?;
        Ok(privacy_json(&self.studio.snapshot()))
    }

    /// Hide screen and Show screen as the streamer's own (`reason: you`).
    async fn screen_privacy(&self, params: Map<String, Value>) -> Result<Value, String> {
        let hidden = params
            .get("hidden")
            .and_then(Value::as_bool)
            .ok_or("studio-screen-privacy needs hidden: true or false.")?;
        let backend = self.studio.backend();
        let answer = if hidden {
            backend
                .request(
                    "screen.hide",
                    json!({ "reason": crate::protocol::ScreenPrivacyReason::You }),
                )
                .await
        } else {
            backend.request("screen.show", Value::Null).await
        };
        answer.map_err(|error| format!("Hide screen: {error}"))
    }
}

impl StudioSmoke {
    /// `windows-live-audio-harness` ([`windows_live_audio`]): one checked
    /// action, answered with the harness's state.
    async fn windows_live_audio(&self, params: Map<String, Value>) -> Result<Value, String> {
        if !self.windows_live_audio {
            return Err(windows_live_audio::UNAVAILABLE.to_string());
        }
        let request = windows_live_audio::validate(&params).ok_or(windows_live_audio::INVALID)?;
        match request {
            LiveAudioRequest::Configure {
                screen_id,
                camera_id,
                microphone_id,
            } => {
                self.settings_ready().await?;
                let snapshot = self.studio.snapshot();
                let devices = &snapshot.sources.devices.devices;
                let screen =
                    windows_live_audio::available_device(devices, &screen_id, DeviceKind::Screen)?
                        .clone();
                let camera =
                    windows_live_audio::available_device(devices, &camera_id, DeviceKind::Camera)?
                        .clone();
                let microphone = windows_live_audio::available_device(
                    devices,
                    &microphone_id,
                    DeviceKind::Microphone,
                )?
                .clone();
                // A new, controlled scenario: an earlier warning is not its
                // baseline (the start is the readiness gate).
                self.studio.reset_live_audio_smoke();
                self.studio
                    .update_capture_config(|config| {
                        windows_live_audio::configure_capture(config, &screen, &camera, &microphone)
                    })
                    .await
                    .map_err(|error| format!("The capture config was not saved: {error}"))?;
            }
            LiveAudioRequest::Start => {
                match self.studio.start_recording().await {
                    StartOutcome::Started => {}
                    StartOutcome::Refused { message } => {
                        return Err(format!("Record was refused: {message}"));
                    }
                    StartOutcome::Busy => {
                        return Err(
                            "Record: a session is active or a start is in flight.".to_string()
                        );
                    }
                    StartOutcome::Cancelled => return Err("Record was cancelled.".to_string()),
                }
                wait_for(
                    self.studio.watch(),
                    LIVE_AUDIO_SESSION_WAIT,
                    "the take to run",
                    |snapshot| {
                        snapshot.session.phase == SessionPhase::Recording
                            && snapshot.session.status.session_id.is_some()
                    },
                )
                .await?;
            }
            LiveAudioRequest::SetAudio {
                microphone_gain_db,
                microphone_muted,
            } => {
                self.stage_microphone(microphone_gain_db, microphone_muted)?;
                self.flush_microphone().await;
            }
            LiveAudioRequest::RapidBurst => {
                for (index, (gain_db, muted)) in windows_live_audio::BURST.into_iter().enumerate() {
                    if index > 0 {
                        tokio::time::sleep(Duration::from_millis(
                            windows_live_audio::BURST_STEP_MS,
                        ))
                        .await;
                    }
                    self.stage_microphone(gain_db, muted)?;
                }
                self.flush_microphone().await;
            }
            LiveAudioRequest::Stop => {
                if !self.studio.stop().await {
                    return Err(format!(
                        "Stop failed: {}",
                        state_json(&self.studio.snapshot())
                    ));
                }
                wait_for(
                    self.studio.watch(),
                    LIVE_AUDIO_SESSION_WAIT,
                    "the session to end",
                    |snapshot| !session_active(snapshot.session.phase),
                )
                .await?;
            }
            LiveAudioRequest::State => {}
        }
        Ok(windows_live_audio::state_json(
            &self.studio.snapshot(),
            &self.studio.live_audio_telemetry(),
        ))
    }

    fn stage_microphone(&self, gain_db: f32, muted: bool) -> Result<(), String> {
        self.studio
            .stage_microphone_values(gain_db, muted)
            .map_err(|error| format!("The microphone settings were not saved: {}", error.message))
    }

    /// The store takes the staged write; one it keeps in the journal (the
    /// engine away) still counts, as for the Studio's own controls.
    async fn flush_microphone(&self) {
        if let Err(error) = self.studio.flush_settings().await
            && !crate::studio::settings_write_kept(&error)
        {
            eprintln!(
                "[smoke] windows-live-audio-harness: the microphone write was not saved: {}",
                error.message
            );
        }
    }
}

impl SmokeCommandHandler for StudioSmoke {
    fn handles(&self, command: &str) -> bool {
        STUDIO_SMOKE_COMMANDS.contains(&command)
    }

    fn run<'a>(&'a self, command: &'a str, params: Map<String, Value>) -> CommandFuture<'a> {
        Box::pin(async move {
            match command {
                "enable-synthetic-source" => self.enable_synthetic_source(params).await,
                windows_live_audio::COMMAND => self.windows_live_audio(params).await,
                "gallery-seed-show-stage" => self.gallery_seed_show_stage(params).await,
                "gallery-seed-vertical-stream" => self.gallery_seed_vertical_stream(params).await,
                "scheduled-state" => Ok(scheduled_state_json(&self.studio.scheduled_now())),
                "scheduled-mutate" => {
                    let action = params
                        .get("action")
                        .and_then(Value::as_str)
                        .ok_or("scheduled-mutate needs an action.")?;
                    let fields = params
                        .get("params")
                        .filter(|v| v.is_object())
                        .cloned()
                        .ok_or("scheduled-mutate needs object params.")?;
                    self.studio
                        .scheduled_mutate(action, fields)
                        .await
                        .map_err(|error| format!("{error}"))
                }
                "studio-go-live" => {
                    match params
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("state")
                    {
                        "open" => self.studio.open_go_live().await,
                        "confirm" => self.studio.confirm_go_live(false).await,
                        "cancel" => {
                            self.studio.cancel_go_live().await;
                        }
                        // Debug-only: the dialog open on a fake preflight and
                        // output check (no platform call), for the per-line
                        // proofs of its seeded states.
                        #[cfg(debug_assertions)]
                        "seed" => {
                            let preflight =
                                serde_json::from_value::<crate::livestream::golive::Preflight>(
                                    params.get("preflight").cloned().unwrap_or(Value::Null),
                                )
                                .map_err(|error| {
                                    format!("studio-go-live seed preflight did not read: {error}")
                                })?;
                            self.studio.seed_go_live_for_smoke(
                                preflight,
                                params.get("outputCheck").cloned().filter(|v| !v.is_null()),
                                params
                                    .get("overlayLayout")
                                    .cloned()
                                    .filter(|v| !v.is_null()),
                                params.get("banners").filter(|v| !v.is_null()),
                                match params.get("performance").filter(|v| !v.is_null()) {
                                    Some(state) => Some(
                                        serde_json::from_value(state.clone()).map_err(|error| {
                                            format!(
                                                "studio-go-live seed performance did not read: {error}"
                                            )
                                        })?,
                                    ),
                                    None => None,
                                },
                                params
                                    .get("partial")
                                    .filter(|v| !v.is_null())
                                    .map(seeded_partial_setup),
                            );
                        }
                        "state" => {}
                        _ => {
                            // `seed` is a debug build's only.
                            let actions = if cfg!(debug_assertions) {
                                "open, confirm, cancel, seed or state"
                            } else {
                                "open, confirm, cancel or state"
                            };
                            return Err(format!("studio-go-live action must be {actions}."));
                        }
                    }
                    let state = self.studio.go_live_now();
                    Ok(json!({ "open": state.open, "pending": state.pending,
                        "reconnected": state.reconnected,
                        "outputCheck": state.output_check,
                        "session": state_json(&self.studio.snapshot()),
                        "captureConfig": scheduled_selection_json(&self.studio.snapshot().settings.capture_doc) }))
                }
                "studio-state" => {
                    let mut state = state_json(&self.studio.snapshot());
                    state["warmFollow"] = self.studio.warm_microphone_follow_json();
                    Ok(state)
                }
                "studio-record" => self.record(params).await,
                "studio-stop" => self.stop(params).await,
                "studio-capture-configure" => self.capture_configure(params).await,
                "studio-replay-buffer" => self.replay_buffer(params),
                "studio-room-fixture-devices" => Ok(self.room_fixture_devices(&params)),
                "studio-put-setting" => self.put_setting(params).await,
                "studio-ai-consent" => self.ai_consent(params).await,
                "studio-performance-check" => self.performance_check(params),
                "select-screen-device" => self.select_screen(params).await,
                "select-camera-device" => self.select_camera(params).await,
                "select-microphone-device" => self.select_microphone(params).await,
                "studio-microphone-mute" => self.microphone_mute(params).await,
                #[cfg(debug_assertions)]
                "studio-live-audio-hold" => self.live_audio_hold(&params),
                "select-camera-shape" => self.select_camera_shape(params).await,
                "select-layout-preset" => self.select_layout_preset(params).await,
                "studio-scenes-state" => Ok(scenes_json(&self.studio.snapshot())),
                "preview-surface-scene-state" => Ok(surface_scene_json(&self.studio.snapshot())),
                "studio-scene-save" => self.scene_save(params).await,
                "studio-scene-apply" => self.scene_apply(params).await,
                "studio-scene-delete" => self.scene_delete(params).await,
                "studio-scene-layout" => self.scene_layout(params).await,
                "studio-scene-background" => self.scene_background(params).await,
                "studio-background-remove" => self.background_remove(params).await,
                "studio-scene-insert" => self.scene_insert(params).await,
                "studio-scene-edit" => self.scene_edit(params).await,
                "studio-scene-move" => self.scene_move(params).await,
                "studio-shortcut" => self.shortcut(params),
                "studio-privacy-state" => Ok(privacy_json(&self.studio.snapshot())),
                "studio-privacy-add-app" => self.privacy_add_app(params).await,
                "studio-screen-privacy" => self.screen_privacy(params).await,
                #[cfg(debug_assertions)]
                "studio-watchdog-seed" => self.watchdog_seed(params),
                #[cfg(debug_assertions)]
                "studio-live-sources-seed" => self.live_sources_seed(params),
                #[cfg(debug_assertions)]
                "studio-camera-state-seed" => self.camera_state_seed(params),
                #[cfg(debug_assertions)]
                "studio-chat-seed" => self.chat_seed(params),
                #[cfg(debug_assertions)]
                "studio-notices-seed" => self.notices_seed(params),
                #[cfg(debug_assertions)]
                "studio-screen-privacy-seed" => self.screen_privacy_seed(params),
                #[cfg(debug_assertions)]
                "studio-destinations-parity-seed" => self.destinations_parity_seed(params).await,
                #[cfg(debug_assertions)]
                "studio-discord-parity-seed" => self.discord_parity_seed(params).await,
                #[cfg(debug_assertions)]
                "studio-stream-manager-parity-seed" => self.stream_manager_parity_seed(params),
                #[cfg(debug_assertions)]
                "studio-cohost-parity-seed" => self.cohost_parity_seed(params).await,
                #[cfg(debug_assertions)]
                "studio-cohost-parity-calls" => self.cohost_parity_calls(),
                #[cfg(debug_assertions)]
                "studio-library-cloud-parity-seed" => self.library_cloud_parity_seed(params),
                #[cfg(debug_assertions)]
                "studio-avatar-parity-seed" => self.avatar_parity_seed(params),
                #[cfg(debug_assertions)]
                "studio-scene-banners-parity-seed" => self.scene_banners_parity_seed(params),
                other => Err(format!("The Studio smoke handler does not take {other}.")),
            }
        })
    }
}

/// Only the saved-event selection needed by the smoke, never ingest keys,
/// account credentials or arbitrary capture settings.
fn scheduled_selection_json(capture: &Value) -> Value {
    let targets: Vec<_> = capture["streaming"]["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|target| {
            json!({ "id": target["id"], "enabled": target["enabled"],
            "scheduledEventId": target["scheduledEventId"] })
        })
        .collect();
    json!({ "streamEnabled": capture["streamEnabled"], "streaming": {
        "enabled": capture["streaming"]["enabled"], "targets": targets } })
}

/// The hold's answer: whether it holds, and the requests it kept (Electron's
/// `blockedRendererUpdates`, as the sync would have sent them).
#[cfg(debug_assertions)]
fn live_audio_hold_json(
    (held, kept): (bool, Vec<videorc_protocol::AudioProcessingUpdateParams>),
) -> Value {
    let blocked: Vec<Value> = kept
        .iter()
        .map(|params| {
            json!({ "method": "audio.processing.update",
                "params": serde_json::to_value(params).unwrap_or(Value::Null) })
        })
        .collect();
    json!({ "held": held, "blockedUpdates": blocked })
}

/// The renderer hook's fields, read from the same owner as Upcoming.
fn scheduled_state_json(state: &crate::studio::scheduled::ScheduledState) -> Value {
    json!({ "events": state.events, "capabilities": state.capabilities,
        "busy": state.pending, "loading": !state.loaded, "refreshing": state.refreshing,
        "error": state.error })
}

/// `studio-go-live {action: "seed", partial}`: a partial setup as a refused
/// prepare would leave it (`failures` of `{targetId, platform, label,
/// message, manualFallback}`, and `readyLabels`), debug builds only.
#[cfg(debug_assertions)]
fn seeded_partial_setup(value: &Value) -> crate::livestream::lifecycle::PartialSetup {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    crate::livestream::lifecycle::PartialSetup {
        streaming: value.get("streaming").cloned().unwrap_or(Value::Null),
        failures: value
            .get("failures")
            .and_then(Value::as_array)
            .map(|failures| {
                failures
                    .iter()
                    .map(|failure| crate::livestream::lifecycle::SetupFailure {
                        target_id: text(failure, "targetId"),
                        platform: text(failure, "platform"),
                        label: text(failure, "label"),
                        message: text(failure, "message"),
                        manual_fallback: failure.get("manualFallback") == Some(&Value::Bool(true)),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ready_labels: value
            .get("readyLabels")
            .and_then(Value::as_array)
            .map(|labels| {
                labels
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_live_smoke_exposes_selection_without_stream_credentials() {
        let capture = json!({ "streamEnabled": true, "microphoneId": "private-device",
            "streaming": { "enabled": true, "targets": [{ "id": "youtube", "enabled": true,
                "scheduledEventId": "show", "streamKey": "secret-key", "serverUrl": "private-url" }] } });
        let selection = scheduled_selection_json(&capture);
        assert_eq!(
            selection,
            json!({ "streamEnabled": true, "streaming": { "enabled": true,
            "targets": [{ "id": "youtube", "enabled": true, "scheduledEventId": "show" }] } })
        );
        for private in ["private-device", "secret-key", "private-url"] {
            assert!(!selection.to_string().contains(private));
        }
    }

    #[test]
    fn scheduled_snapshot_keeps_loading_pending_and_provider_errors() {
        let mut state = crate::studio::scheduled::ScheduledState::default();
        assert_eq!(scheduled_state_json(&state)["loading"], true);
        state.loaded = true;
        state.pending.push("show-1".into());
        state.refreshing = true;
        state.error = Some("Provider revision conflict".into());
        let before = state.clone();
        let answer = scheduled_state_json(&state);
        assert_eq!(answer["loading"], false);
        assert_eq!(answer["busy"], json!(["show-1"]));
        assert_eq!(answer["refreshing"], true);
        assert_eq!(answer["error"], "Provider revision conflict");
        assert_eq!(
            state, before,
            "a smoke read must not refresh or mutate Upcoming"
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_hold_answers_its_kept_requests_as_the_renderer_messages() {
        let kept: videorc_protocol::AudioProcessingUpdateParams = serde_json::from_value(json!({
            "sessionId": "s1", "microphoneGainDb": 0.0, "microphoneMuted": false,
            "microphoneNoiseSuppression": "rnnoise"
        }))
        .expect("update params");
        let answer = live_audio_hold_json((true, vec![kept]));
        assert_eq!(answer["held"], true);
        let blocked = answer["blockedUpdates"].as_array().expect("a list");
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0]["method"], "audio.processing.update");
        assert_eq!(blocked[0]["params"]["sessionId"], "s1");
        assert_eq!(
            blocked[0]["params"]["microphoneNoiseSuppression"],
            "rnnoise"
        );
        assert_eq!(
            live_audio_hold_json((false, Vec::new())),
            json!({ "held": false, "blockedUpdates": [] })
        );
    }

    /// `studio-live-audio-hold` through the handler: without `held` it only
    /// reads, and anything but a bool is refused without touching the hold.
    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn the_hold_command_reads_without_held_and_refuses_a_non_bool() {
        let (_backend_state, backend) = watch::channel(crate::supervisor::BackendState::Stopped {
            stray_pids: Vec::new(),
        });
        let (client, _events) = BackendClient::start(backend, Default::default());
        let studio = Arc::new(Studio::new(
            Arc::new(client),
            crate::studio::StudioConfig {
                logger: crate::Logger::silent(),
                ..Default::default()
            },
        ));
        let smoke = StudioSmoke::new(studio.clone());
        let run = async |params: Value| {
            smoke
                .run(
                    "studio-live-audio-hold",
                    params.as_object().cloned().unwrap(),
                )
                .await
        };

        let off = json!({ "held": false, "blockedUpdates": [] });
        assert_eq!(run(json!({})).await.unwrap(), off, "off until asked");
        let on = json!({ "held": true, "blockedUpdates": [] });
        assert_eq!(run(json!({ "held": true })).await.unwrap(), on);
        assert_eq!(run(json!({})).await.unwrap(), on, "a read keeps it on");
        for bad in [json!("true"), json!(1), json!(null), json!({})] {
            assert_eq!(
                run(json!({ "held": bad })).await.unwrap_err(),
                "studio-live-audio-hold takes held: true or false."
            );
        }
        assert_eq!(studio.live_audio_hold(), (true, Vec::new()));
        assert_eq!(run(json!({ "held": false })).await.unwrap(), off);
    }

    #[test]
    fn it_takes_only_studio_commands() {
        for command in STUDIO_SMOKE_COMMANDS {
            assert!(super::super::STUDIO_COMMANDS.contains(command), "{command}");
        }
    }

    #[test]
    fn a_patch_merges_objects_and_replaces_the_rest() {
        let mut config = json!({"video": {"fps": 30, "width": 1920}, "recordEnabled": false});
        merge_json(
            &mut config,
            &json!({"video": {"fps": 60}, "recordEnabled": true, "layout": {"layoutPreset": "screen-only"}}),
        );
        assert_eq!(
            config,
            json!({
                "video": {"fps": 60, "width": 1920},
                "recordEnabled": true,
                "layout": {"layoutPreset": "screen-only"}
            })
        );
    }

    fn device(id: &str, kind: &str, status: &str) -> Device {
        serde_json::from_value(json!({"id": id, "name": id, "kind": kind, "status": status}))
            .expect("a device")
    }

    #[test]
    fn a_picker_takes_the_named_device_or_the_first_available_one() {
        let devices = vec![
            device("camera:busy", "camera", "unavailable"),
            device("camera:a", "camera", "available"),
            device("screen:screencapturekit:1", "screen", "available"),
            device("window:screencapturekit:9", "window", "permission-required"),
        ];
        let camera = pick_device(&devices, &[DeviceKind::Camera], None, |_| true);
        assert_eq!(camera.map(|device| device.id.as_str()), Some("camera:a"));
        assert!(
            pick_device(&devices, &[DeviceKind::Camera], Some("camera:busy"), |_| {
                true
            })
            .is_none()
        );
        let screens = [DeviceKind::Screen, DeviceKind::Window];
        let screen = pick_device(&devices, &screens, None, |device| {
            device.id.contains("screencapturekit")
        });
        assert_eq!(
            screen.map(|device| device.id.as_str()),
            Some("screen:screencapturekit:1")
        );
        assert!(
            pick_device(
                &devices,
                &screens,
                Some("window:screencapturekit:9"),
                |_| true
            )
            .is_none()
        );
    }

    #[test]
    fn waits_are_capped() {
        let mut params = Map::new();
        params.insert("timeoutMs".into(), json!(u64::MAX));
        assert_eq!(millis(&params, "timeoutMs", 1), MAX_WAIT_MS);
        assert_eq!(millis(&Map::new(), "settleMs", 600), 600);
    }

    #[test]
    fn the_synthetic_switch_locks_for_a_session_but_not_for_the_clips_ring() {
        use crate::studio::test_support::{ready_snapshot, set_status};
        use videorc_protocol::{RecordingState, RecordingStatus};
        let status = |state: RecordingState, replay_only: bool| -> RecordingStatus {
            let mut value = json!({ "state": state });
            if replay_only {
                value["replayOnly"] = json!(true);
            }
            serde_json::from_value(value).unwrap()
        };
        let mut snapshot = ready_snapshot();
        assert!(!synthetic_switch_locked(&snapshot));
        for state in [
            RecordingState::Starting,
            RecordingState::Recording,
            RecordingState::Streaming,
            RecordingState::Stopping,
        ] {
            set_status(&mut snapshot, status(state.clone(), true));
            assert!(!synthetic_switch_locked(&snapshot), "ring {state:?}");
            set_status(&mut snapshot, status(state.clone(), false));
            assert!(synthetic_switch_locked(&snapshot), "session {state:?}");
        }
    }

    #[test]
    fn only_idle_and_failed_are_not_a_running_session() {
        assert!(!session_active(SessionPhase::Idle));
        assert!(!session_active(SessionPhase::Failed));
        assert!(session_active(SessionPhase::Starting));
        assert!(session_active(SessionPhase::Recording));
        assert!(session_active(SessionPhase::Stopping));
    }
}

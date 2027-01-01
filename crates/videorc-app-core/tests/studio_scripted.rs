//! Plan 220 S2.4a: the Studio driver against a scripted fake backend. No
//! process, no socket: every answer is queued by the test, every event is
//! handed in by the test, and the transitions (including the failure
//! paths) are checked on the snapshot and the effects.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast};
use videorc_app_core::Logger;
use videorc_app_core::client::methods::RemoteIntentAckParams;
use videorc_app_core::client::{BackendEvent, RpcError};
use videorc_app_core::studio::inspector::StartGates;
use videorc_app_core::studio::screen_privacy_press::ScreenPrivacyPress;
use videorc_app_core::studio::session::READY_TO_START_MESSAGE;
use videorc_app_core::studio::srt_input::GoOnPath;
use videorc_app_core::studio::transport::{RecordButtonState, TransportView};
use videorc_app_core::studio::{
    Connection, HealthTone, SessionActivity, SessionEffect, SessionPhase, SessionStartFailureKind,
    SessionStartIntent, StartOutcome, StopExit, StopOrigin, StopOutcome, Studio, StudioBackend,
    StudioConfig, families, keys, settings_write_kept,
};
use videorc_protocol::cloud_recording_run::CloudRecordingRun;
use videorc_protocol::ui_settings::{
    UI_SETTINGS_CHANGED_EVENT, UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams,
    UiSettingsSnapshot,
};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendConnection, BackendHealth,
    Device, DeviceKind, DeviceList, DeviceStatus, HealthEvent, HealthLevel,
    PreviewScreenSourceKind, PreviewScreenStartParams, PreviewScreenState, PreviewScreenStatus,
    RecordingState, RecordingStatus, Scene, SceneSourceKind, SessionStartReadiness,
    SessionStartReadyParams, SessionStopParams, StartSessionParams, ToolStatus,
};

const WRITER: &str = "studio:test";

#[derive(Default)]
struct Script {
    /// Every `cameras.ready.set` (plan 279).
    ready_lists: Vec<Value>,
    /// This many of them fail first.
    ready_refusals: usize,
    /// The next one waits for this.
    ready_gate: Option<Arc<Semaphore>>,
    /// B11: `health.ping`'s next answers; empty answers `health_ok()`.
    health_answers: VecDeque<BackendHealth>,
    /// B11: `health.ping` waits for a permit here when set.
    health_gate: Option<Arc<Semaphore>>,
    /// B11: the next this many `health.ping` calls fail.
    health_failures: u32,
    start_answers: VecDeque<Result<RecordingStatus, RpcError>>,
    stop_answers: VecDeque<Result<RecordingStatus, RpcError>>,
    status_answers: VecDeque<RecordingStatus>,
    settings_set_fails: bool,
    /// #3115 review: the next this many `ui.settings.get` calls fail.
    settings_get_failures: u32,
    /// `performance.check.get`'s answer (none: not connected).
    performance_get: Option<Value>,
    /// Every `ui.settings.set` the Studio sent, in order.
    settings_sent: Vec<UiSettingsSetParams>,
    /// `session.start` waits for a permit here when set.
    start_gate: Option<Arc<Semaphore>>,
    /// `session.start.ready` says the last session is still finishing.
    last_session_finishing: bool,
    /// `session.start.ready` waits for a permit here when set.
    start_ready_gate: Option<Arc<Semaphore>>,
    /// `session.stop` waits for a permit here when set.
    stop_gate: Option<Arc<Semaphore>>,
    /// The store, as the backend would hold it.
    settings: BTreeMap<String, Value>,
    revision: u64,
    calls: Vec<String>,
    started_with: Vec<StartSessionParams>,
    /// S3.6b: the folder capability each start carried.
    started_into: Vec<Option<String>>,
    /// S2.6c: every `preview.screen.start`, in order.
    screen_starts: Vec<PreviewScreenStartParams>,
    /// A screen start answers only once this is notified.
    screen_start_waits: Option<Arc<tokio::sync::Notify>>,
    /// A screen stop answers only once this is notified.
    screen_stop_waits: Option<Arc<tokio::sync::Notify>>,
    screen_start_fails: bool,
    /// W133: a capture that starts answers this many times without a picture
    /// (`preview.screen.status` after the start).
    screen_pictures_missing: usize,
    /// What the screen's capture says it is, on Linux "starting" for as long
    /// as the share dialog is open.
    screen_state: Option<PreviewScreenState>,
    /// Every `screen.protectedWindows.set`, and whether it fails.
    protected_windows: Vec<Value>,
    protected_windows_fail: bool,
    /// How many of the next ones fail.
    protected_windows_failures: usize,
    /// Idle Camera picks start the picked camera, or stop it for Off.
    camera_requests: Vec<(String, Value)>,
    /// Scripted replies for `preview.camera.start`, in order (none left: the
    /// default live reply).
    camera_start_answers: VecDeque<Result<Value, RpcError>>,
    /// How long the engine takes to answer `preview.camera.start`.
    camera_start_hold: Option<std::time::Duration>,
    /// When set, `session.start` refuses with the real backend's no-camera-frame
    /// message unless this flag is true when `session.start` arrives.
    require_camera_frame_for_start: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// S3.5c: the livestream RPCs' answers by method (one each, in order;
    /// a method with none left is not connected), and every call made.
    livestream: BTreeMap<String, VecDeque<Result<Value, RpcError>>>,
    livestream_calls: Vec<(String, Value)>,
    /// S1.6b: the device ids `devices.list` answers (the default: a camera
    /// and a display).
    device_ids: Option<Vec<String>>,
    /// Plan 279: this camera (its listed id) still runs under its old id, and
    /// the backend's answers name it by that one.
    runs_under: Option<(String, String)>,
    /// The bootstrap's `preview.camera.status` answer, when scripted.
    preview_camera_status: Option<Value>,
    /// S1.6b part 3b: every scene commit (`scene.layout.apply_*`), with its
    /// params, and the revision the backend's scene is on.
    layout_commits: Vec<(String, Value)>,
    scene_revision: u64,
    /// S1.6b part 3c: `scene.layout.apply_*` waits for a permit here when
    /// set.
    apply_gate: Option<Arc<Semaphore>>,
    /// W162: a Show or Hide waits for a permit here when set.
    visibility_gate: Option<Arc<Semaphore>>,
    /// The next commits fail with this error; `true` lands the scene anyway
    /// (an answer lost on its way back).
    apply_failures: VecDeque<(RpcError, bool)>,
    /// `scene.get`'s answer as raw JSON (none: not answered), and the layout
    /// `compositor.status` says it draws.
    scene_get: Option<Value>,
    backend_layout: Option<Value>,
    /// S1.6b part 5d: how `audio.processing.update` answers, in order
    /// (`None` applies the request, `Some(reason)` refuses it; none left:
    /// not connected), every request it got, and a gate it waits at (after
    /// the request is recorded) when set.
    audio_answers: VecDeque<Option<&'static str>>,
    audio_updates: Vec<AudioProcessingUpdateParams>,
    audio_gate: Option<Arc<Semaphore>>,
    /// S1.6a part 6c: `replay.status`'s answer (none: not answered, so the
    /// Clips ring is never armed, as in every test before it), and every
    /// Clips request made.
    replay_status: Option<Value>,
    clips_calls: Vec<(String, Value)>,
    /// What each `clip.mark` saves from: the layout the running ring started
    /// with, as a ring with a fixed picture keeps it.
    clips_show: Vec<Value>,
    /// S1.6b part 5e: the ScreenCaptureKit windows `devices.list` lists
    /// after the other devices (id, name); `sources.resolve_app_window`'s
    /// answer (none: not connected) and every request it got; and
    /// `scene.load_from_capture_config`'s answer (none: not connected, as
    /// before part 5e) and every request it got.
    windows: Vec<(String, String)>,
    app_window: Option<Value>,
    resolver_calls: Vec<Value>,
    scene_load: Option<Value>,
    scene_loads: Vec<Value>,
    /// Issue #3322: the bootstrap's `scene.get` answers a new backend's
    /// default scene, which has no source.
    scene_never_committed: bool,
    /// Plan 255: how `srtInput.get` answers, in order (none left: not
    /// connected).
    srt_answers: VecDeque<Result<Value, RpcError>>,
    /// A livestream RPC waits for a permit here when set.
    livestream_gate: Option<Arc<Semaphore>>,
    /// One livestream method waits for a permit here; the rest answer.
    livestream_held: Option<(String, Arc<Semaphore>)>,
    /// A gated livestream RPC is waiting.
    held_reached: bool,
    /// Plan 184 C5b: every `cloud.show.resume` and how it answers (none
    /// left: the show's session, live).
    resumed_with: Vec<StartSessionParams>,
    resume_answers: VecDeque<Result<RecordingStatus, RpcError>>,
    /// S1.6b part 4c-2: every send to the vertical stream's leg
    /// (`scene.layout.apply_live` with `simulcastLeg`). The backend commits
    /// it to the leg only: the program's scene and revision stay.
    leg_sends: Vec<Value>,
    /// Every remote surface published, and every remote intent's ack.
    remote_surfaces: Vec<Value>,
    remote_acks: Vec<RemoteIntentAckParams>,
    /// What a remote's keys ask of the backend: `banners.list`'s answer
    /// (none: not connected) and the refusal `banners.show` answers with;
    /// the takeovers `screens.list` names; `sounds.list`'s sound ids (none:
    /// not connected); whether the screen is hidden; and every banner,
    /// takeover, sound and Hide screen request, with its params.
    banners: Option<Value>,
    banner_show_refusal: Option<String>,
    takeovers: Vec<String>,
    sound_ids: Option<Vec<String>>,
    screen_hidden: bool,
    /// Hides and shows asked, which the backend counts.
    screen_presses: u64,
    /// Why it is hidden (`reason`), as the last hide said.
    screen_hidden_for: Value,
    /// A `screen.privacy.get` that read the state waits for a permit here
    /// before its answer arrives; so does a hide or show that was sent.
    privacy_answers_held: Option<Arc<Semaphore>>,
    remote_requests: Vec<(String, Value)>,
    /// Sidekick's settings (`cohost.settings.get`; none: not connected; a
    /// save merges its patch) and the plan (`entitlements.get`; none: not
    /// connected).
    cohost: Option<Value>,
    entitlements: Option<Value>,
    /// The store was never filled from Electron's `localStorage`
    /// (`localStorageMigrated: false`); every other test's store was.
    local_storage_unmigrated: bool,
}

struct Scripted {
    script: Mutex<Script>,
}

impl Script {
    /// `screen.privacy.*`'s answer.
    fn screen_privacy(&self) -> Value {
        let mut answer = json!({
            "hidden": self.screen_hidden,
            "generation": 1 + self.screen_presses,
        });
        if !self.screen_hidden_for.is_null() {
            answer["reason"] = self.screen_hidden_for.clone();
        }
        answer
    }
}

impl Scripted {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(Script::default()),
        })
    }

    fn with(&self, edit: impl FnOnce(&mut Script)) {
        edit(&mut self.script.lock().unwrap());
    }

    fn calls(&self) -> Vec<String> {
        self.script.lock().unwrap().calls.clone()
    }

    fn count(&self, method: &str) -> usize {
        self.calls().iter().filter(|call| *call == method).count()
    }

    fn note(&self, method: &str) {
        self.script.lock().unwrap().calls.push(method.to_string());
    }
}

impl StudioBackend for Scripted {
    async fn sources_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.note(method);
        if method == "preview.camera.start" {
            let hold = self.script.lock().unwrap().camera_start_hold;
            if let Some(hold) = hold {
                tokio::time::sleep(hold).await;
            }
        }
        let mut script = self.script.lock().unwrap();
        match method {
            "preview.camera.start" | "preview.camera.stop" => {
                let default_status = json!({
                    "state": if method.ends_with("start") { "live" } else { "idle" },
                    "cameraId": params["sources"]["cameraId"],
                    "updatedAt": "2026-11-26T00:00:00Z",
                });
                script.camera_requests.push((method.to_string(), params));
                if method == "preview.camera.start"
                    && let Some(answer) = script.camera_start_answers.pop_front()
                {
                    return answer;
                }
                Ok(default_status)
            }
            "srtInput.get" => script
                .srt_answers
                .pop_front()
                .unwrap_or_else(|| Err(RpcError::not_connected(method))),
            _ => Err(RpcError::not_connected(method)),
        }
    }

    async fn health(&self) -> Result<BackendHealth, RpcError> {
        self.note("health.ping");
        let gate = self.script.lock().unwrap().health_gate.clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let mut script = self.script.lock().unwrap();
        if script.health_failures > 0 {
            script.health_failures -= 1;
            return Err(RpcError::new(
                "health.ping",
                "timeout",
                "health.ping timed out",
            ));
        }
        Ok(script.health_answers.pop_front().unwrap_or_else(health_ok))
    }

    async fn devices(&self) -> Result<DeviceList, RpcError> {
        self.note("devices.list");
        let (ids, windows) = {
            let script = self.script.lock().unwrap();
            (script.device_ids.clone(), script.windows.clone())
        };
        let mut list = match ids {
            Some(ids) => devices(&ids.iter().map(String::as_str).collect::<Vec<_>>()),
            None => devices(&["camera:1", "screen:screencapturekit:1"]),
        };
        list.devices
            .extend(windows.iter().map(|(id, name)| window_device(id, name)));
        if let Some((listed, old)) = &self.script.lock().unwrap().runs_under {
            for device in list
                .devices
                .iter_mut()
                .filter(|device| device.id == *listed)
            {
                device.alternate_id = Some(old.clone());
            }
        }
        Ok(list)
    }

    async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
        self.note("recording.status");
        let next = self.script.lock().unwrap().status_answers.pop_front();
        Ok(next.unwrap_or_else(|| status(RecordingState::Idle, None)))
    }

    async fn telemetry_read(&self, method: &'static str) -> Result<Value, RpcError> {
        if method == "preview.camera.status"
            && let Some(status) = self.script.lock().unwrap().preview_camera_status.clone()
        {
            return Ok(status);
        }
        Err(RpcError::not_connected(method))
    }

    async fn scene(&self) -> Result<Scene, RpcError> {
        self.note("scene.get");
        let script = self.script.lock().unwrap();
        let empty = script.scene_never_committed;
        if let Some((_, old)) = &script.runs_under {
            let mut shown = scene();
            shown
                .sources
                .push(serde_json::from_value(second_camera(old)).unwrap());
            return Ok(shown);
        }
        Ok(if empty {
            Scene {
                sources: Vec::new(),
                background: None,
                ..scene()
            }
        } else {
            scene()
        })
    }

    async fn settings_get(
        &self,
        _params: UiSettingsGetParams,
    ) -> Result<UiSettingsSnapshot, RpcError> {
        self.note("ui.settings.get");
        let mut script = self.script.lock().unwrap();
        if script.settings_get_failures > 0 {
            script.settings_get_failures -= 1;
            return Err(RpcError::new(
                "ui.settings.get",
                "ui-settings-unavailable",
                "The settings store did not answer.",
            ));
        }
        Ok(UiSettingsSnapshot {
            entries: script.settings.clone(),
            revision: script.revision,
            local_storage_migrated: !script.local_storage_unmigrated,
        })
    }

    async fn settings_set(
        &self,
        params: UiSettingsSetParams,
    ) -> Result<UiSettingsChange, RpcError> {
        self.note("ui.settings.set");
        let mut script = self.script.lock().unwrap();
        script.settings_sent.push(params.clone());
        if script.settings_set_fails {
            return Err(RpcError::new(
                "ui.settings.set",
                "ui-settings-too-large",
                "That setting is too large to store.",
            ));
        }
        // The engine's `ifAbsent` keeps what it holds and answers only what
        // landed; `localStorageMigrated` marks the store filled.
        let mut put = BTreeMap::new();
        for (key, value) in params.put {
            if params.if_absent && script.settings.contains_key(&key) {
                continue;
            }
            script.settings.insert(key.clone(), value.clone());
            put.insert(key, value);
        }
        for key in &params.delete {
            script.settings.remove(key);
        }
        if params.local_storage_migrated {
            script.local_storage_unmigrated = false;
        }
        script.revision += 1;
        Ok(UiSettingsChange {
            revision: script.revision,
            put,
            delete: params.delete,
            writer: params.writer,
        })
    }

    async fn session_start_ready(
        &self,
        params: SessionStartReadyParams,
    ) -> Result<SessionStartReadiness, RpcError> {
        self.note("session.start.ready");
        assert!(
            params.start_pressed,
            "only a press asks, and it says so: a performance check makes way"
        );
        let gate = self.script.lock().unwrap().start_ready_gate.clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let finishing = self.script.lock().unwrap().last_session_finishing;
        Ok(SessionStartReadiness {
            ready: !finishing,
            message: finishing.then(|| LAST_SESSION_STILL_FINISHING.to_string()),
        })
    }

    async fn session_start(&self, params: StartSessionParams) -> Result<RecordingStatus, RpcError> {
        self.note("session.start");
        let gate = self.script.lock().unwrap().start_gate.clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let mut script = self.script.lock().unwrap();
        script.started_with.push(params);
        if let Some(has_frame) = script.require_camera_frame_for_start.as_ref()
            && !has_frame.load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(RpcError::new(
                "session.start",
                "session-start-failed",
                "Cannot start: the camera preview source(s) produced no frames, so the recording would not match the preview. Re-select the source (or restart the app) and try again.",
            ));
        }
        script
            .start_answers
            .pop_front()
            .unwrap_or_else(|| Ok(status(RecordingState::Recording, Some("s1"))))
    }

    async fn session_start_into(
        &self,
        params: StartSessionParams,
        folder_capability: Option<String>,
    ) -> Result<RecordingStatus, RpcError> {
        self.script
            .lock()
            .unwrap()
            .started_into
            .push(folder_capability);
        self.session_start(params).await
    }

    async fn cloud_show_resume_into(
        &self,
        params: StartSessionParams,
        _folder_capability: Option<String>,
    ) -> Result<RecordingStatus, RpcError> {
        self.note("cloud.show.resume");
        let mut script = self.script.lock().unwrap();
        script.resumed_with.push(params);
        script
            .resume_answers
            .pop_front()
            .unwrap_or_else(|| Ok(live("s-show")))
    }

    async fn session_stop(&self, _params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        self.note("session.stop");
        let gate = self.script.lock().unwrap().stop_gate.clone();
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let mut script = self.script.lock().unwrap();
        script
            .stop_answers
            .pop_front()
            .unwrap_or_else(|| Ok(status(RecordingState::Stopping, Some("s1"))))
    }

    /// S1.6b part 5d: the live audio sync's update, answered as scripted.
    async fn audio_processing_update(
        &self,
        params: AudioProcessingUpdateParams,
    ) -> Result<AudioProcessingUpdateResult, RpcError> {
        self.note("audio.processing.update");
        let gate = {
            let mut script = self.script.lock().unwrap();
            script.audio_updates.push(params.clone());
            script.audio_gate.clone()
        };
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        let answer = self.script.lock().unwrap().audio_answers.pop_front();
        match answer {
            Some(reason) => Ok(AudioProcessingUpdateResult {
                microphone_noise_suppression: params
                    .microphone_noise_suppression
                    .unwrap_or_default(),
                confirmed_microphone_noise_suppression: None,
                applied: reason.is_none(),
                session_id: params.session_id.clone(),
                microphone_gain_db: params.microphone_gain_db,
                microphone_muted: params.microphone_muted,
                reason_code: reason.map(str::to_string),
                confirmed_microphone_gain_db: None,
                confirmed_microphone_muted: None,
            }),
            None => Err(RpcError::not_connected(&format!(
                "audio.processing.update for {}",
                params.session_id
            ))),
        }
    }

    /// No takeover on air (the backend retires one at launch).
    async fn screens_active(&self) -> Result<Option<videorc_protocol::StreamScreen>, RpcError> {
        self.note("screens.active");
        Ok(None)
    }

    /// The scripted takeovers.
    async fn screens_list(&self) -> Result<Vec<videorc_protocol::StreamScreen>, RpcError> {
        self.note("screens.list");
        let ids = self.script.lock().unwrap().takeovers.clone();
        Ok(ids.iter().map(|id| takeover(id)).collect())
    }

    async fn screens_activate(
        &self,
        screen_id: &str,
    ) -> Result<videorc_protocol::StreamScreen, RpcError> {
        self.note("screens.activate");
        self.script.lock().unwrap().remote_requests.push((
            "screens.activate".to_string(),
            json!({ "screenId": screen_id }),
        ));
        Ok(takeover(screen_id))
    }

    async fn screens_clear(&self) -> Result<(), RpcError> {
        self.note("screens.clear");
        self.script
            .lock()
            .unwrap()
            .remote_requests
            .push(("screens.clear".to_string(), Value::Null));
        Ok(())
    }

    /// The scripted board (none: not connected).
    async fn sounds_list(&self) -> Result<videorc_protocol::SoundboardState, RpcError> {
        self.note("sounds.list");
        let ids = self.script.lock().unwrap().sound_ids.clone();
        let Some(ids) = ids else {
            return Err(RpcError::not_connected("sounds.list"));
        };
        let sounds: Vec<Value> = ids
            .iter()
            .map(|id| {
                json!({
                    "id": id, "name": id, "file": format!("{id}.wav"),
                    "durationMs": 1000, "loudnessLufs": -18.0, "levelDb": 0.0,
                    "volumeDb": 0, "mode": "oneShot", "sortOrder": 0,
                    "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z"
                })
            })
            .collect();
        Ok(serde_json::from_value(json!({
            "sounds": sounds, "volumeDb": 0, "monitor": true, "startersSeeded": true
        }))
        .expect("a soundboard"))
    }

    async fn sounds_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.note(method);
        self.script
            .lock()
            .unwrap()
            .remote_requests
            .push((method.to_string(), params));
        Ok(Value::Null)
    }

    /// Sidekick's settings and the plan, as scripted; a save is noted with
    /// the remote's requests.
    async fn buddy_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.note(method);
        let mut script = self.script.lock().unwrap();
        match method {
            "cohost.settings.get" => script
                .cohost
                .clone()
                .ok_or_else(|| RpcError::not_connected(method)),
            "cohost.settings.set" => {
                script
                    .remote_requests
                    .push((method.to_string(), params.clone()));
                let Some(settings) = script.cohost.as_mut().and_then(Value::as_object_mut) else {
                    return Err(RpcError::not_connected(method));
                };
                if let Some(patch) = params.as_object() {
                    for (key, value) in patch {
                        settings.insert(key.clone(), value.clone());
                    }
                }
                Ok(Value::Object(settings.clone()))
            }
            "entitlements.get" => script
                .entitlements
                .clone()
                .ok_or_else(|| RpcError::not_connected(method)),
            _ => Err(RpcError::not_connected(method)),
        }
    }

    async fn remote_intent_ack(&self, params: RemoteIntentAckParams) -> Result<(), RpcError> {
        self.note("remote.intent.ack");
        self.script.lock().unwrap().remote_acks.push(params);
        Ok(())
    }

    async fn remote_surface_publish(&self, snapshot: Value) -> Result<(), RpcError> {
        self.note("remote.surface.publish");
        self.script.lock().unwrap().remote_surfaces.push(snapshot);
        Ok(())
    }

    async fn performance_request(
        &self,
        method: &'static str,
        _params: Value,
    ) -> Result<Value, RpcError> {
        // Counted only when scripted, so the bootstrap's call list stays
        // what every other test expects.
        let answer = self.script.lock().unwrap().performance_get.clone();
        match (method, answer) {
            ("performance.check.get" | "performance.check.run", Some(state)) => {
                self.note(method);
                Ok(state)
            }
            _ => Err(RpcError::not_connected(method)),
        }
    }

    async fn livestream_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let gate = {
            let script = self.script.lock().unwrap();
            script.livestream_gate.clone().or_else(|| {
                script
                    .livestream_held
                    .as_ref()
                    .filter(|(held, _)| held == method)
                    .map(|(_, gate)| gate.clone())
            })
        };
        if let Some(gate) = gate {
            self.script.lock().unwrap().held_reached = true;
            gate.acquire().await.unwrap().forget();
        }
        let mut script = self.script.lock().unwrap();
        script.livestream_calls.push((method.to_string(), params));
        script
            .livestream
            .get_mut(method)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| Err(RpcError::not_connected(method)))
    }

    /// Hide screen and Show screen, the only requests sent in turn.
    async fn scene_request_with_turn(
        &self,
        method: &'static str,
        params: Value,
        turn: impl Send + 'static,
    ) -> Result<Value, RpcError> {
        assert!(matches!(method, "screen.hide" | "screen.show"));
        let (answer, held) = {
            let mut script = self.script.lock().unwrap();
            script.screen_hidden = method == "screen.hide";
            script.screen_presses += 1;
            script.screen_hidden_for = params["reason"].clone();
            script.remote_requests.push((method.to_string(), params));
            (script.screen_privacy(), script.privacy_answers_held.clone())
        };
        // Sent; the answer is another matter.
        drop(turn);
        if let Some(held) = held {
            held.acquire().await.unwrap().forget();
        }
        Ok(answer)
    }

    /// S1.6b part 3b: a scene commit answers the committed scene at the next
    /// revision; the live proof's reads say it is drawn and on air.
    async fn scene_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        let leg = params["simulcastLeg"] == true;
        let applying = !leg
            && matches!(
                method,
                "scene.layout.apply_preview" | "scene.layout.apply_live"
            );
        if method == "screen.privacy.get" {
            let (answer, held) = {
                let script = self.script.lock().unwrap();
                (script.screen_privacy(), script.privacy_answers_held.clone())
            };
            if let Some(held) = held {
                held.acquire().await.unwrap().forget();
            }
            return Ok(answer);
        }
        let gate = self.script.lock().unwrap().apply_gate.clone();
        if let (true, Some(gate)) = (applying, gate) {
            gate.acquire().await.unwrap().forget();
        }
        if matches!(
            method,
            "cameras.ready.set" | "compositor.cameraCut" | "scene.source.visibility.update"
        ) {
            self.note(method);
        }
        let visibility_gate = (method == "scene.source.visibility.update")
            .then(|| self.script.lock().unwrap().visibility_gate.clone())
            .flatten();
        if let Some(gate) = visibility_gate {
            gate.acquire().await.unwrap().forget();
        }
        let ready_gate = (method == "cameras.ready.set")
            .then(|| self.script.lock().unwrap().ready_gate.take())
            .flatten();
        if let Some(gate) = ready_gate {
            gate.acquire().await.unwrap().forget();
        }
        let mut script = self.script.lock().unwrap();
        match method {
            "scene.layout.apply_live" if leg => {
                script.leg_sends.push(params.clone());
                Ok(json!({
                    "intentId": params["intentId"],
                    "sceneRevision": script.scene_revision,
                }))
            }
            "scene.layout.apply_preview" | "scene.layout.apply_live" => {
                script
                    .layout_commits
                    .push((method.to_string(), params.clone()));
                if let Some((error, landed)) = script.apply_failures.pop_front() {
                    if landed {
                        script.scene_revision += 1;
                        script.backend_layout = Some(params["layout"].clone());
                        script.scene_get = Some(landed_scene(&params));
                    }
                    return Err(error);
                }
                script.scene_revision += 1;
                script.backend_layout = Some(params["layout"].clone());
                // The committed scene wears the request's background, as the
                // backend's answer does.
                let mut committed = serde_json::to_value(scene()).unwrap();
                if let Some(background) = params.get("background").filter(|bg| bg.is_object()) {
                    committed["background"] = background.clone();
                }
                let mut layout = params["layout"].clone();
                if let Some((listed, old)) = &script.runs_under {
                    let answer = layout.to_string().replace(listed.as_str(), old);
                    layout = serde_json::from_str(&answer).unwrap();
                    let sources = committed["sources"].as_array_mut().unwrap();
                    sources.push(second_camera(old));
                }
                Ok(json!({
                    "intentId": params["intentId"],
                    "sceneRevision": script.scene_revision,
                    "scene": committed,
                    "compositorStatus": {"sceneLayout": layout},
                }))
            }
            "compositor.cameraCut" => {
                script.scene_revision += 1;
                let camera = match &script.runs_under {
                    Some((listed, old)) if params["cameraId"] == listed.as_str() => json!(old),
                    _ => params["cameraId"].clone(),
                };
                Ok(json!({
                    "cameraId": camera,
                    "changed": true,
                    "sceneRevision": script.scene_revision,
                }))
            }
            "cameras.ready.set" => {
                script.ready_lists.push(params);
                if script.ready_refusals > 0 {
                    script.ready_refusals -= 1;
                    return Err(RpcError::not_connected(method));
                }
                Ok(json!({ "revision": 1, "cameras": [] }))
            }
            "preview.screen.status" => {
                script.calls.push(method.to_string());
                let mut status = screen_status(true);
                if let Some(state) = &script.screen_state {
                    status.state = state.clone();
                }
                script.screen_pictures_missing = script.screen_pictures_missing.saturating_sub(1);
                if script.screen_pictures_missing > 0 {
                    status.frames_captured = 0;
                }
                Ok(serde_json::to_value(status).unwrap())
            }
            "scene.source.visibility.update" => {
                script.scene_revision += 1;
                let mut shown = serde_json::to_value(scene()).unwrap();
                for source in shown["sources"].as_array_mut().unwrap() {
                    if source["id"] == params["sourceId"] {
                        source["visible"] = params["visible"].clone();
                    }
                }
                Ok(json!({
                    "applied": true,
                    "sceneRevision": script.scene_revision,
                    "scene": shown,
                }))
            }
            "scene.get" => script
                .scene_get
                .clone()
                .ok_or_else(|| RpcError::not_connected(method)),
            "compositor.status" => Ok(json!({
                "sceneRevision": script.scene_revision,
                "frameSceneRevision": script.scene_revision,
                "sceneLayout": script.backend_layout,
                "sceneId": script.scene_get.as_ref().map(|scene| scene["id"].clone()),
            })),
            "diagnostics.stats" => Ok(json!({"activeSceneRevision": script.scene_revision})),
            "sources.resolve_app_window" => {
                script.resolver_calls.push(params);
                script
                    .app_window
                    .clone()
                    .ok_or_else(|| RpcError::not_connected(method))
            }
            "screen.protectedWindows.set" => {
                if script.protected_windows_failures > 0 {
                    script.protected_windows_failures -= 1;
                    return Err(RpcError::not_connected(method));
                }
                if script.protected_windows_fail {
                    return Err(RpcError::not_connected(method));
                }
                script.calls.push(method.to_string());
                script.protected_windows.push(params);
                Ok(json!({}))
            }
            "scene.load_from_capture_config" => {
                script.scene_loads.push(params);
                script
                    .scene_load
                    .clone()
                    .ok_or_else(|| RpcError::not_connected(method))
            }
            // A remote's banner keys.
            "banners.list" => script
                .banners
                .clone()
                .ok_or_else(|| RpcError::not_connected(method)),
            "banners.show" | "banners.hide" => {
                script.remote_requests.push((method.to_string(), params));
                match (method, script.banner_show_refusal.clone()) {
                    ("banners.show", Some(refusal)) => {
                        Err(RpcError::new(method, "banner-refused", refusal))
                    }
                    _ => Ok(json!({})),
                }
            }
            _ => Err(RpcError::not_connected(method)),
        }
    }

    /// S1.6a part 6c: `replay.status` as scripted; nothing else answers.
    async fn clips_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        let mut script = self.script.lock().unwrap();
        script.clips_calls.push((method.to_string(), params));
        if method == "clip.mark" {
            let shows = script
                .started_with
                .last()
                .map_or(Value::Null, |started| json!(started.layout));
            script.clips_show.push(shows);
        }
        match method {
            "replay.status" => script
                .replay_status
                .clone()
                .ok_or_else(|| RpcError::not_connected(method)),
            _ => Err(RpcError::not_connected(method)),
        }
    }

    async fn preview_screen_start(
        &self,
        params: PreviewScreenStartParams,
    ) -> Result<PreviewScreenStatus, RpcError> {
        self.note("preview.screen.start");
        let waits = self.script.lock().unwrap().screen_start_waits.clone();
        if let Some(waits) = waits {
            waits.notified().await;
        }
        let mut script = self.script.lock().unwrap();
        if script.screen_start_fails {
            return Err(RpcError::new(
                "preview.screen.start",
                "screen-failed",
                "The screen capture could not start.",
            ));
        }
        let reused = !script.screen_starts.is_empty();
        script.screen_starts.push(params);
        let mut status = screen_status(reused);
        if let Some(state) = &script.screen_state {
            status.state = state.clone();
        }
        if script.screen_pictures_missing > 0 {
            status.frames_captured = 0;
        }
        Ok(status)
    }

    async fn preview_screen_stop(&self) -> Result<PreviewScreenStatus, RpcError> {
        self.note("preview.screen.stop");
        let waits = self.script.lock().unwrap().screen_stop_waits.clone();
        if let Some(waits) = waits {
            waits.notified().await;
        }
        Ok(screen_status(false))
    }
}

/// The backend's scene once a commit landed: the sources its layout draws,
/// its recording canvas and background, as `scene.get` answers.
fn landed_scene(params: &Value) -> Value {
    let evidence = videorc_app_core::scenes::transaction_policy::requested_transaction_scene(
        &params["layout"],
        &params["sources"],
        &params["video"],
        params.get("background"),
    );
    let sources: Vec<Value> = evidence["sources"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, source)| {
            json!({
                "id": format!("source-{index}"),
                "name": source["kind"],
                "kind": source["kind"],
                "deviceId": source["deviceId"],
                "visible": source["visible"],
            })
        })
        .collect();
    let mut scene = json!({
        "id": "program",
        "name": "Program",
        "sources": sources,
        "outputs": [{
            "kind": "recording",
            "width": params["video"]["width"],
            "height": params["video"]["height"],
            "fps": params["video"]["fps"],
        }],
    });
    if let Some(background) = params.get("background") {
        scene["background"] = background.clone();
    }
    scene
}

fn screen_status(reused: bool) -> PreviewScreenStatus {
    PreviewScreenStatus {
        state: PreviewScreenState::Live,
        source_id: Some("screen:screencapturekit:1".to_string()),
        source_kind: Some(PreviewScreenSourceKind::Screen),
        target_fps: 30,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 1,
        dropped_frames: 0,
        sequence: None,
        include_cursor: true,
        exclude_current_process_windows: false,
        updated_at: "2026-11-09T00:00:00Z".to_string(),
        message: Some(if reused {
            "Native screen preview source reused; the capture exclusion set was applied to the running capture.".to_string()
        } else {
            "Native screen preview started.".to_string()
        }),
        matched_protected_window_ids: None,
    }
}

fn health_ok() -> BackendHealth {
    BackendHealth {
        status: "ok".to_string(),
        version: "0.0.0-test".to_string(),
        platform: "test".to_string(),
        ffmpeg: ToolStatus {
            path: "ffmpeg".to_string(),
            available: true,
            version: None,
            message: None,
        },
        database_path: String::new(),
        secret_store_backend: "test".to_string(),
    }
}

fn devices(ids: &[&str]) -> DeviceList {
    DeviceList {
        devices: ids
            .iter()
            .map(|id| Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                only_known_display: None,
                id: id.to_string(),
                name: id.to_string(),
                // S3.1c: a display the reconcile keeps (a ScreenCaptureKit
                // screen); a microphone by its id; every other id is a camera.
                kind: if id.starts_with("screen:") {
                    DeviceKind::Screen
                } else if id.starts_with("microphone:") {
                    DeviceKind::Microphone
                } else {
                    DeviceKind::Camera
                },
                status: DeviceStatus::Available,
                detail: None,
                width: None,
                height: None,
            })
            .collect(),
        warnings: Vec::new(),
    }
}

/// S1.6b part 5e: an on-screen ScreenCaptureKit window.
fn window_device(id: &str, name: &str) -> Device {
    Device {
        app: None,
        window_title: None,
        display_uuid: None,
        alternate_id: None,
        builtin: None,
        only_known_display: None,
        id: id.to_string(),
        name: name.to_string(),
        kind: DeviceKind::Window,
        status: DeviceStatus::Available,
        detail: None,
        width: None,
        height: None,
    }
}

/// The shared fixture's scene (`high-risk-contracts.json`).
fn scene() -> Scene {
    const HIGH_RISK: &str = include_str!("../../../protocol-fixtures/high-risk-contracts.json");
    let fixture: Value = serde_json::from_str(HIGH_RISK).unwrap();
    serde_json::from_value(fixture["scene"]["wire"].clone()).expect("the fixture's scene")
}

fn status(state: RecordingState, session_id: Option<&str>) -> RecordingStatus {
    RecordingStatus {
        state,
        session_id: session_id.map(str::to_string),
        output_path: None,
        stream_url: None,
        started_at: None,
        audio_tracks: Vec::new(),
        pipeline: None,
        duration_ms: None,
        message: None,
        replay_only: false,
        accepts_live_scene_edits: None,
    }
}

fn live(session_id: &str) -> RecordingStatus {
    RecordingStatus {
        stream_url: Some("rtmp://127.0.0.1:1935/live".to_string()),
        ..status(RecordingState::Recording, Some(session_id))
    }
}

fn ready() -> BackendEvent {
    BackendEvent::Ready(BackendConnection {
        host: "127.0.0.1".to_string(),
        port: 1,
        token: "t".to_string(),
        pid: 42,
        parent_pid: None,
    })
}

fn new_studio(backend: &Arc<Scripted>) -> Arc<Studio<Scripted>> {
    Arc::new(Studio::new(
        backend.clone(),
        StudioConfig {
            logger: Logger::silent(),
            writer_id: WRITER.to_string(),
            ..StudioConfig::default()
        },
    ))
}

fn drain(effects: &mut broadcast::Receiver<SessionEffect>) -> Vec<SessionEffect> {
    let mut out = Vec::new();
    while let Ok(effect) = effects.try_recv() {
        out.push(effect);
    }
    out
}

/// The Twitch destination the Go Live tests stream to; a capture config with
/// it saved, as the Livestream page writes it.
fn capture_config_with_twitch() -> Value {
    json!({
        "recordEnabled": true,
        "streamEnabled": false,
        "streaming": {
            "enabled": true, "mode": "single",
            "targets": [{
                "id": "twitch", "platform": "twitch", "label": "Twitch", "enabled": true,
                "serverUrl": "rtmp://live.twitch.tv/app", "streamKey": "k",
                "streamKeyPresent": true, "authMode": "manual-rtmp",
                "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
            }],
            "defaultOutputPreset": "tutorial-1080p30", "defaultBitrateKbps": 6000,
            "enabledTargetIds": ["twitch"]
        }
    })
}

#[tokio::test]
async fn the_bootstrap_reads_everything_in_one_go() {
    let backend = Scripted::new();
    backend.with(|script| {
        script
            .settings
            .insert(keys::THEME.to_string(), Value::String("light".to_string()));
        script.settings.insert(
            keys::SETTINGS.to_string(),
            Value::String(r#"{"keepOriginalRecording":true}"#.to_string()),
        );
        script.revision = 9;
    });
    let studio = new_studio(&backend);
    let before = studio.snapshot();
    assert_eq!(before.connection, Connection::Waiting);
    assert!(!before.bootstrapped);
    assert!(!before.settings.hydrated);
    assert_eq!(before.health.tone(), HealthTone::Unknown);

    studio.handle_event(ready()).await;
    let after = studio.snapshot();
    assert_eq!(after.connection, Connection::Connected { pid: 42 });
    assert!(after.bootstrapped);
    assert_eq!(after.session.phase, SessionPhase::Idle);
    assert!(after.sources.devices_known);
    assert!(after.sources.working_sources_reconciled);
    assert_eq!(after.sources.devices.devices.len(), 2);
    assert!(after.sources.scene.is_some());
    assert_eq!(after.health.tone(), HealthTone::Ok);
    assert!(after.settings.hydrated);
    // S1.6b: a profile with no scene library migrates and stores it once,
    // with the bootstrap's flush; then plan 258's D4 migration settles (no
    // scene keys, so it stores only its version).
    assert_eq!(after.settings.revision, 11);
    assert!(after.scenes.loaded);
    assert_eq!(after.settings.theme.as_deref(), Some("light"));
    assert!(after.settings.studio.keep_original_recording());
    let mut calls = backend.calls();
    calls.sort();
    assert_eq!(
        calls,
        [
            "devices.list",
            "health.ping",
            "recording.status",
            "scene.get",
            "ui.settings.get",
            "ui.settings.set",
            "ui.settings.set"
        ]
    );

    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "gone".to_string(),
        })
        .await;
    let closed = studio.snapshot();
    assert_eq!(
        closed.connection,
        Connection::Disconnected {
            reason: "gone".to_string()
        }
    );
    assert!(!closed.bootstrapped);
    assert!(!closed.sources.devices_known);
    assert!(!closed.sources.working_sources_reconciled);
    assert_eq!(closed.health.tone(), HealthTone::Unknown);
}

/// W131: an Electron release before 0.38 kept the scenes and theme only in
/// its `localStorage`, and its migration into the store copies a key only
/// when the store has none. So while the store is unmigrated and that
/// folder is there, nothing is stored (the default scene library, a theme
/// change, a journal for the next run) and a notice says so once; with the
/// store migrated, or no Electron folder, writes land as before.
#[tokio::test]
async fn settings_writes_stay_in_memory_while_electron_local_storage_waits_to_migrate() {
    for (migrated, electron_folder, held) in [
        (false, true, true),
        (true, true, false),
        (false, false, false),
        (true, false, false),
    ] {
        let case = format!("migrated {migrated}, Electron folder {electron_folder}");
        let profile = tempfile::tempdir().unwrap();
        let local_storage = profile.path().join("Local Storage").join("leveldb");
        if electron_folder {
            std::fs::create_dir_all(&local_storage).unwrap();
        }
        let journal = profile.path().join("ui-settings-journal.json");
        let backend = Scripted::new();
        backend.with(|script| script.local_storage_unmigrated = !migrated);
        let studio = Arc::new(Studio::new(
            backend.clone(),
            StudioConfig {
                logger: Logger::silent(),
                writer_id: WRITER.to_string(),
                settings_journal: Some(journal.clone()),
                electron_local_storage: Some(local_storage),
                ..StudioConfig::default()
            },
        ));
        let mut notices = studio.notices();

        studio.handle_event(ready()).await;
        let after = studio.snapshot();
        assert!(after.bootstrapped, "{case}");
        assert!(after.scenes.loaded, "{case}: the library is there to use");
        studio
            .write_settings(vec![videorc_app_core::studio::SettingWrite::text(
                keys::THEME,
                "light",
            )])
            .await
            .unwrap_or_else(|error| panic!("{case}: {}", error.message));
        assert_eq!(
            studio.snapshot().settings.theme.as_deref(),
            Some("light"),
            "{case}: the change applies in this run"
        );

        let stored = backend.script.lock().unwrap().settings.clone();
        let shown: Vec<_> = std::iter::from_fn(|| notices.try_recv().ok())
            .filter_map(|command| command.notice().cloned())
            .filter(|notice| {
                notice.id.as_deref() == Some(videorc_app_core::notices::ids::EARLIER_SETTINGS)
            })
            .collect();
        if held {
            assert_eq!(backend.count("ui.settings.set"), 0, "{case}");
            assert!(stored.is_empty(), "{case}: the store keeps nothing");
            assert!(!journal.exists(), "{case}: nothing waits for the next run");
            assert_eq!(shown.len(), 1, "{case}: said once");
        } else {
            assert!(backend.count("ui.settings.set") > 0, "{case}");
            assert!(stored.contains_key(keys::SCENES), "{case}");
            assert_eq!(
                stored.get(keys::THEME),
                Some(&Value::String("light".to_string())),
                "{case}"
            );
            assert!(shown.is_empty(), "{case}");
        }
    }
}

/// The real Electron 0.37.1 `localStorage` folder (fixture data only) in a
/// profile's `Local Storage/leveldb`, with `damage` done to the copy.
fn electron_0371_profile(damage: impl Fn(&Path)) -> (tempfile::TempDir, PathBuf) {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/electron-0371-local-storage");
    let profile = tempfile::tempdir().unwrap();
    let folder = profile.path().join("Local Storage").join("leveldb");
    std::fs::create_dir_all(&folder).unwrap();
    for entry in std::fs::read_dir(&fixture).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), folder.join(entry.file_name())).unwrap();
    }
    damage(&folder);
    (profile, folder)
}

fn folder_bytes(folder: &Path) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), std::fs::read(entry.path()).unwrap())
        })
        .collect()
}

fn earlier_settings_notices(
    notices: &mut broadcast::Receiver<videorc_app_core::notices::NoticeCommand>,
) -> usize {
    std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|command| command.notice().cloned())
        .filter(|notice| {
            notice.id.as_deref() == Some(videorc_app_core::notices::ids::EARLIER_SETTINGS)
        })
        .count()
}

fn electron_studio(
    backend: &Arc<Scripted>,
    profile: &Path,
    folder: PathBuf,
    logger: &Logger,
) -> Arc<Studio<Scripted>> {
    Arc::new(Studio::new(
        backend.clone(),
        StudioConfig {
            logger: logger.clone(),
            writer_id: WRITER.to_string(),
            settings_journal: Some(profile.join("ui-settings-journal.json")),
            electron_local_storage: Some(folder),
            ..StudioConfig::default()
        },
    ))
}

/// W133: a profile only Electron 0.37.1 used. Before the Studio reads its
/// scenes it runs Electron's one-time migration itself: the folder is only
/// read, the keys the store lacks are copied (`ifAbsent`, so a key the
/// store holds stays), the store is marked migrated, and the Studio opens on
/// the user's 5 scenes (one named with an emoji, stored as UTF-16) and light
/// theme, with no notice and writes landing as usual.
#[tokio::test]
async fn electron_local_storage_is_carried_over_before_the_scenes_are_read() {
    let (profile, folder) = electron_0371_profile(|_| {});
    let before = folder_bytes(&folder);
    let backend = Scripted::new();
    backend.with(|script| {
        script.local_storage_unmigrated = true;
        script.settings.insert(
            "videorc.whatsNewLastSeenVersion".to_string(),
            json!("0.38.0"),
        );
    });
    let logger = Logger::silent();
    let studio = electron_studio(&backend, profile.path(), folder.clone(), &logger);
    let mut notices = studio.notices();

    studio.handle_event(ready()).await;
    let after = studio.snapshot();
    assert!(after.bootstrapped && after.scenes.loaded);
    assert_eq!(
        after
            .scenes
            .scenes
            .iter()
            .map(|scene| scene.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Screen + camera",
            "Screen only",
            "Camera only",
            "Side by side",
            "Crossover scene 🎬"
        ]
    );
    assert_eq!(after.settings.theme.as_deref(), Some("light"));
    {
        let script = backend.script.lock().unwrap();
        assert!(!script.local_storage_unmigrated, "marked migrated");
        assert_eq!(
            script.settings.get("videorc.whatsNewLastSeenVersion"),
            Some(&json!("0.38.0")),
            "the store's own value stays"
        );
        assert_eq!(script.settings.len(), 9);
        let import = &script.settings_sent[0];
        assert!(import.if_absent && import.local_storage_migrated);
        assert_eq!(
            import.put.len(),
            8,
            "every key the store lacked, in one batch"
        );
        assert_eq!(import.writer.as_deref(), Some(WRITER));
        let scenes = script.settings[keys::SCENES].as_str().unwrap();
        assert!(scenes.contains("Crossover scene 🎬"), "{scenes}");
        assert_eq!(script.settings[keys::THEME], json!("light"));
        assert!(
            script.settings_sent[1..]
                .iter()
                .all(|sent| !sent.put.contains_key(keys::SCENES)
                    && !sent.put.contains_key(keys::THEME)),
            "the Studio's own writes after it (the capture config) leave them"
        );
    }
    assert_eq!(earlier_settings_notices(&mut notices), 0);
    assert!(
        logger.recent().iter().any(|line| line
            .message
            .contains("carried over Electron's settings: 8 of 9")),
        "{:?}",
        logger.recent()
    );

    studio
        .write_settings(vec![videorc_app_core::studio::SettingWrite::text(
            keys::THEME,
            "dark",
        )])
        .await
        .unwrap_or_else(|error| panic!("{}", error.message));
    assert_eq!(
        backend.script.lock().unwrap().settings.get(keys::THEME),
        Some(&json!("dark")),
        "the hold is lifted"
    );
    assert_eq!(
        before,
        folder_bytes(&folder),
        "Electron's folder is only read"
    );
}

/// W133: a migration that cannot finish (the store refuses a batch, a key
/// past the store's limits, a damaged table) leaves the store unmarked, so
/// the hold stays: writes stay in memory, the notice shows once, and the
/// log says why. What did copy is shown this run.
#[tokio::test]
async fn a_migration_that_cannot_finish_stays_held_and_says_why() {
    let flip_table = |folder: &Path| {
        let path = folder.join("000005.ldb");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[200] ^= 0x20;
        std::fs::write(&path, bytes).unwrap();
    };
    let huge_key = |folder: &Path| {
        // The fixture's database with one more key, a value past the
        // store's 8 MiB limit (rewritten by rusty-leveldb).
        use rusty_leveldb::env::Env;
        let env: std::rc::Rc<Box<dyn Env>> =
            std::rc::Rc::new(Box::new(rusty_leveldb::MemEnv::new()));
        let root = Path::new("/db");
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let mut file = env
                .open_writable_file(&root.join(entry.file_name()))
                .unwrap();
            std::io::Write::write_all(&mut file, &std::fs::read(entry.path()).unwrap()).unwrap();
        }
        {
            let options = rusty_leveldb::Options {
                env: std::rc::Rc::clone(&env),
                create_if_missing: false,
                ..rusty_leveldb::Options::default()
            };
            let mut db = rusty_leveldb::DB::open(root, options).unwrap();
            let latin1 =
                |text: &str| -> Vec<u8> { std::iter::once(1).chain(text.bytes()).collect() };
            db.put(
                b"_file://\x00\x01videorc.huge",
                &latin1(&"x".repeat(8 * 1024 * 1024 + 1)),
            )
            .unwrap();
            db.close().unwrap();
        }
        for entry in std::fs::read_dir(folder).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        for name in env.children(root).unwrap() {
            let name = name.file_name().unwrap().to_owned();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(
                &mut env.open_sequential_file(&root.join(&name)).unwrap(),
                &mut bytes,
            )
            .unwrap();
            std::fs::write(folder.join(name), bytes).unwrap();
        }
    };
    type Damage<'a> = &'a dyn Fn(&Path);
    let cases: [(&str, Damage, bool, &str); 3] = [
        (
            "the store refuses",
            &|_| {},
            true,
            "the store refused a batch after 0 keys",
        ),
        (
            "a key past the limits",
            &huge_key,
            false,
            "videorc.huge: the value is",
        ),
        (
            "a damaged table",
            &flip_table,
            false,
            "\"000005.ldb\" is damaged",
        ),
    ];
    for (case, damage, refuse, why) in cases {
        let (profile, folder) = electron_0371_profile(damage);
        let before = folder_bytes(&folder);
        let backend = Scripted::new();
        backend.with(|script| {
            script.local_storage_unmigrated = true;
            script.settings_set_fails = refuse;
        });
        let logger = Logger::silent();
        let studio = electron_studio(&backend, profile.path(), folder.clone(), &logger);
        let mut notices = studio.notices();

        studio.handle_event(ready()).await;
        let after = studio.snapshot();
        assert!(after.bootstrapped && after.scenes.loaded, "{case}");
        assert!(
            backend.script.lock().unwrap().local_storage_unmigrated,
            "{case}: never marked"
        );
        assert_eq!(earlier_settings_notices(&mut notices), 1, "{case}");
        assert!(
            logger.recent().iter().any(|line| {
                line.message.contains("were not carried over") && line.message.contains(why)
            }),
            "{case}: {:?}",
            logger.recent()
        );
        let copied = backend.script.lock().unwrap().settings.clone();
        if case == "a key past the limits" {
            assert_eq!(copied.len(), 9, "{case}: every other key copied");
            assert_eq!(
                after.settings.theme.as_deref(),
                Some("light"),
                "{case}: what copied shows"
            );
            assert!(
                after
                    .scenes
                    .scenes
                    .iter()
                    .any(|scene| scene.name == "Crossover scene 🎬"),
                "{case}"
            );
        } else {
            assert!(copied.is_empty(), "{case}");
        }

        let sends = backend.count("ui.settings.set");
        studio
            .write_settings(vec![videorc_app_core::studio::SettingWrite::text(
                keys::THEME,
                "dark",
            )])
            .await
            .unwrap_or_else(|error| panic!("{case}: {}", error.message));
        assert_eq!(backend.count("ui.settings.set"), sends, "{case}: held");
        assert_eq!(before, folder_bytes(&folder), "{case}: only read");
    }
}

/// Plan 262 C8: end-to-end scripted crossover on the synthetic 0.37.1-alpha.1
/// (`3aeaf6516`, pre-S1.4) LevelDB fixture:
/// - Launch 1 imports every realistic key, marks `localStorageMigrated` true,
///   lifts the in-memory hold (a post-import write lands in the store, not
///   held in memory), shows no earlier-settings notice, and leaves LevelDB
///   untouched on disk (with Electron's `LOCK` file present).
/// - Launch 2 on the same profile does not re-run the import, sees the
///   imported settings AND the post-import write from launch 1, and persists
///   new writes cleanly.
#[tokio::test]
async fn synthetic_0371_alpha_1_crossover_fixture_migrates_lifts_hold_and_second_launch_is_clean() {
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/fixtures/gpui-linux-crossover-0371");
    let fixture_leveldb = fixture_root.join("leveldb");
    let spec: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture_root.join("profile.json")).unwrap())
            .unwrap();
    let mut expected_count = spec["tableEntries"].as_object().unwrap().len();
    for key in spec["walPutEntries"].as_object().unwrap().keys() {
        if !spec["tableEntries"].as_object().unwrap().contains_key(key) {
            expected_count += 1;
        }
    }
    expected_count -= spec["walDeleteKeys"].as_array().unwrap().len();

    let profile = tempfile::tempdir().unwrap();
    let folder = profile.path().join("Local Storage").join("leveldb");
    std::fs::create_dir_all(&folder).unwrap();
    for entry in std::fs::read_dir(&fixture_leveldb).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), folder.join(entry.file_name())).unwrap();
    }
    // Electron leaves an empty LOCK file in Local Storage/leveldb.
    std::fs::write(folder.join("LOCK"), b"").unwrap();
    let before = folder_bytes(&folder);

    let backend = Scripted::new();
    backend.with(|script| {
        script.local_storage_unmigrated = true;
    });

    // Launch 1: unmigrated store + synthetic 0.37.1-alpha.1 LevelDB on disk.
    let logger1 = Logger::silent();
    let studio1 = electron_studio(&backend, profile.path(), folder.clone(), &logger1);
    let mut notices1 = studio1.notices();
    studio1.handle_event(ready()).await;

    let snap1 = studio1.snapshot();
    assert!(snap1.bootstrapped && snap1.scenes.loaded);
    assert_eq!(snap1.settings.theme.as_deref(), Some("light"));
    assert!(
        snap1.scenes.scenes.iter().any(
            |scene| scene.id == "scene-0371-unmigrated" && scene.name == "Unmigrated 0.37.1 🎬"
        ),
        "custom UTF-16LE scene imported: {:?}",
        snap1
            .scenes
            .scenes
            .iter()
            .map(|s| (&s.id, &s.name))
            .collect::<Vec<_>>()
    );
    assert!(snap1.settings.studio.keep_original_recording());
    assert!(snap1.settings.studio.open_stream_manager_on_live());
    assert!(snap1.settings.studio.studio_chat());
    assert_eq!(earlier_settings_notices(&mut notices1), 0);
    assert!(
        logger1.recent().iter().any(|line| {
            line.message.contains(&format!(
                "carried over Electron's settings: {expected_count} of {expected_count}"
            ))
        }),
        "{:?}",
        logger1.recent()
    );
    assert!(
        !logger1
            .recent()
            .iter()
            .any(|line| line.message.contains("were not carried over")),
        "{:?}",
        logger1.recent()
    );
    {
        let script = backend.script.lock().unwrap();
        assert!(!script.local_storage_unmigrated, "marked migrated");
        assert_eq!(
            script.settings.get("videorc.whatsNewLastSeenVersion"),
            Some(&json!("0.37.1-alpha.1"))
        );
        assert_eq!(script.settings.get(keys::THEME), Some(&json!("light")));
        assert!(!script.settings.contains_key("videorc.deletedPad"));
        assert!(!script.settings.contains_key("other.ignored"));
        assert!(
            !script
                .settings
                .contains_key("videorc.uiSettings.journal.v1:studio:1")
        );
    }

    // Prove no write is held in memory after import: micMute lands in SQLite.
    assert!(
        studio1
            .set_microphone_muted(videorc_app_core::studio::MicrophoneMode::Mute)
            .await
    );
    {
        let script = backend.script.lock().unwrap();
        let capture: Value =
            serde_json::from_str(script.settings[keys::CAPTURE_CONFIG].as_str().unwrap()).unwrap();
        assert_eq!(
            capture["audio"]["microphoneMuted"],
            json!(true),
            "post-import write landed in backend store, not held in memory"
        );
    }
    assert_eq!(before, folder_bytes(&folder), "LevelDB is read-only");
    drop(studio1);

    // Launch 2: same profile (LevelDB still present on disk), migrated store.
    let sets_before_launch2 = backend.script.lock().unwrap().settings_sent.len();
    let logger2 = Logger::silent();
    let studio2 = electron_studio(&backend, profile.path(), folder.clone(), &logger2);
    let mut notices2 = studio2.notices();
    studio2.handle_event(ready()).await;

    let snap2 = studio2.snapshot();
    assert!(snap2.bootstrapped && snap2.scenes.loaded);
    assert_eq!(snap2.settings.theme.as_deref(), Some("light"));
    assert!(
        snap2.scenes.scenes.iter().any(
            |scene| scene.id == "scene-0371-unmigrated" && scene.name == "Unmigrated 0.37.1 🎬"
        )
    );
    assert!(
        snap2.settings.capture.audio.microphone_muted,
        "launch 1 write survived restart"
    );
    assert_eq!(earlier_settings_notices(&mut notices2), 0);
    assert!(
        !logger2.recent().iter().any(|line| line
            .message
            .contains("carried over Electron's settings")
            || line.message.contains("were not carried over")),
        "second launch does not re-import or warn: {:?}",
        logger2.recent()
    );
    {
        let script = backend.script.lock().unwrap();
        assert!(
            script.settings_sent[sets_before_launch2..]
                .iter()
                .all(|sent| !sent.local_storage_migrated),
            "second launch never sends a migration batch again"
        );
    }
    assert!(
        studio2
            .set_microphone_muted(videorc_app_core::studio::MicrophoneMode::Unmute)
            .await
    );
    {
        let script = backend.script.lock().unwrap();
        let capture: Value =
            serde_json::from_str(script.settings[keys::CAPTURE_CONFIG].as_str().unwrap()).unwrap();
        assert_eq!(
            capture["audio"]["microphoneMuted"],
            json!(false),
            "second launch writes persist cleanly"
        );
    }
    assert_eq!(before, folder_bytes(&folder), "LevelDB stays untouched");
}

#[tokio::test]
async fn bootstrap_reconciles_working_sources_while_platform_accounts_are_pending() {
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("platformAccounts.list".to_string(), gate.clone()));
    });
    let studio = new_studio(&backend);
    let bootstrap = tokio::spawn({
        let studio = studio.clone();
        async move { studio.handle_event(ready()).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !backend.script.lock().unwrap().held_reached {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("bootstrap reaches the unanswered platform accounts read");

    let while_pending = studio.snapshot();
    gate.add_permits(1);
    bootstrap.await.expect("bootstrap finishes");
    assert!(
        while_pending.sources.working_sources_reconciled,
        "Preview can commit a scene while platform accounts are still pending"
    );
}

#[tokio::test]
async fn bootstrap_keeps_the_selected_disconnected_camera() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:2".to_string(),
            "screen:screencapturekit:1".to_string(),
        ]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
        script.preview_camera_status =
            Some(json!({"state": "disconnected", "cameraId": "camera:1"}));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let after = studio.snapshot();
    assert!(after.sources.working_sources_reconciled);
    assert_eq!(
        after.settings.capture_doc["sources"]["cameraId"],
        "camera:1"
    );
}

#[tokio::test]
async fn the_plan_arrives_by_event_and_an_unreadable_one_leaves_none_held() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    // The scripted backend has no `entitlements.get`: none read.
    assert!(studio.snapshot().entitlements.is_none());
    let mut plan =
        serde_json::to_value(videorc_app_core::account::entitlements::default_basic_entitlements())
            .expect("a plan");
    plan["source"] = json!("signed-cache");
    plan["limits"]["streaming"]["maxDestinations"] = json!(3);
    studio
        .handle_event(BackendEvent::Untyped {
            event: "entitlements.updated".to_string(),
            payload: plan,
        })
        .await;
    let held = studio.snapshot().entitlements.expect("the plan");
    assert_eq!(held.limits.streaming.max_destinations, 3);
    // Something that isn't a plan: unknown, so none is held and the gates
    // fall back to Basic.
    studio
        .handle_event(BackendEvent::Untyped {
            event: "entitlements.updated".to_string(),
            payload: json!({"nonsense": true}),
        })
        .await;
    assert_eq!(studio.snapshot().entitlements, None);
}

#[tokio::test]
async fn a_reconnect_that_cannot_read_the_plan_drops_the_old_one() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let mut plan =
        serde_json::to_value(videorc_app_core::account::entitlements::default_basic_entitlements())
            .expect("a plan");
    plan["source"] = json!("signed-cache");
    studio
        .handle_event(BackendEvent::Untyped {
            event: "entitlements.updated".to_string(),
            payload: plan,
        })
        .await;
    assert!(studio.snapshot().entitlements.is_some());
    // The backend came back and `entitlements.get` fails: the plan the last
    // connection held is not carried over.
    studio.handle_event(ready()).await;
    assert_eq!(studio.snapshot().entitlements, None);
}

#[tokio::test]
async fn record_then_stop_walks_idle_starting_recording_stopping_idle() {
    let backend = Scripted::new();
    // The start waits at this gate, so the optimistic `starting` is visible.
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));
    let studio = new_studio(&backend);
    let mut effects = studio.effects();
    studio.handle_event(ready()).await;
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);

    // The Sources page's switch says test pattern; the start reads it.
    studio.set_test_pattern(true).await.unwrap();

    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    for _ in 0..100 {
        if studio.snapshot().session.phase == SessionPhase::Starting {
            break;
        }
        tokio::task::yield_now().await;
    }
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Starting);
    assert!(
        snapshot.session.start_pending,
        "Record is disabled meanwhile"
    );
    assert_eq!(
        snapshot.session.status.message.as_deref(),
        Some("Preparing recording…")
    );
    assert_eq!(snapshot.session.intent, Some(SessionStartIntent::RECORD));
    gate.add_permits(1);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);

    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Recording);
    assert_eq!(snapshot.session.intent, Some(SessionStartIntent::RECORD));
    assert!(!snapshot.session.start_pending);
    assert_eq!(
        drain(&mut effects),
        [SessionEffect::SessionStarted {
            session_id: Some("s1".to_string())
        }]
    );
    {
        let script = backend.script.lock().unwrap();
        let params = &script.started_with[0];
        assert!(params.sources.test_pattern);
        assert!(params.output.record_enabled && !params.output.stream_enabled);
        assert!(params.streaming.is_none());
    }
    // A second Record while recording does nothing.
    assert_eq!(studio.start_recording().await, StartOutcome::Busy);
    assert_eq!(backend.count("session.start"), 1);

    // A recording stops at once.
    assert_eq!(
        studio.request_stop(StopOrigin::Button).await,
        StopOutcome::Stopped(true)
    );
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Stopping);
    assert_eq!(backend.count("session.stop"), 1);
    // The backend finishes: Idle with the file.
    let mut saved = status(RecordingState::Idle, Some("s1"));
    saved.output_path = Some("/tmp/profile/recordings/take.mkv".to_string());
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(saved)))
        .await;
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);
    assert_eq!(
        drain(&mut effects),
        [
            SessionEffect::SessionEnded,
            SessionEffect::SessionFinished {
                session_id: Some("s1".to_string()),
                activity: SessionActivity::Recording
            },
            SessionEffect::RecordingSaved {
                session_id: Some("s1".to_string()),
                output_path: Some("/tmp/profile/recordings/take.mkv".to_string())
            }
        ]
    );
    // Stop while idle: nothing to do, and no request.
    assert_eq!(
        studio.request_stop(StopOrigin::Button).await,
        StopOutcome::Stopped(true)
    );
    assert_eq!(backend.count("session.stop"), 1);
}

#[tokio::test]
async fn a_second_stop_while_one_runs_gets_its_answer() {
    // `stopSessionInFlightPromiseRef`: the second Stop joins the first, so a
    // failed stop is not followed by a fresh `session.stop` nobody clicked.
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.stop_gate = Some(gate.clone());
        script.stop_answers.push_back(Err(RpcError::new(
            "session.stop",
            "session-stop-failed",
            "The recorder did not answer.",
        )));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);

    let (first, second, ()) = tokio::join!(studio.stop(), studio.stop(), async {
        for _ in 0..100 {
            if backend.count("session.stop") == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        gate.add_permits(1);
    });
    assert_eq!((first, second), (false, false));
    assert_eq!(backend.count("session.stop"), 1);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Recording);

    // Once it ended, the next Stop is a stop of its own.
    gate.add_permits(1);
    assert!(studio.stop().await);
    assert_eq!(backend.count("session.stop"), 2);
}

/// The transport as the Studio tab draws it, with no start gates.
fn transport(studio: &Studio<Scripted>) -> TransportView {
    TransportView::from_snapshot(&studio.snapshot(), &StartGates::default(), false)
}

/// `health.ping` with the FFmpeg probe out of time (B11).
fn health_ffmpeg_timed_out() -> BackendHealth {
    let mut health = health_ok();
    health.ffmpeg.available = false;
    health.ffmpeg.message = Some(videorc_protocol::TOOL_STATUS_TIMED_OUT_MESSAGE.to_string());
    health
}

/// `health.ping` with no FFmpeg binary at all.
fn health_ffmpeg_missing() -> BackendHealth {
    let mut health = health_ok();
    health.ffmpeg.available = false;
    health.ffmpeg.message = Some("program not found".to_string());
    health
}

/// B11: on a cold first launch the FFmpeg probe times out (Defender scans
/// the new ffmpeg.exe). Record reads as checking, not missing; Record asks
/// again, FFmpeg answers, and the take starts.
#[tokio::test]
async fn a_timed_out_ffmpeg_probe_is_asked_again_and_record_starts() {
    let backend = Scripted::new();
    backend.with(|script| script.health_answers.push_back(health_ffmpeg_timed_out()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_checking(), "a timeout is not a miss");
    assert!(!snapshot.health.ffmpeg_missing());
    assert!(
        snapshot.health.ffmpeg_recheck_due.is_some(),
        "a background recheck is scheduled"
    );
    assert_eq!(
        transport(&studio).record_blocked.as_deref(),
        Some("Checking the recorder…")
    );

    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("health.ping"), 2, "Record asked again");
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_available());
    assert_eq!(snapshot.health.ffmpeg_recheck_due, None);
}

/// B11: the scheduled recheck alone unblocks Record once FFmpeg answers.
#[tokio::test]
async fn the_background_recheck_unblocks_record_when_ffmpeg_answers() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.health_answers.push_back(health_ffmpeg_timed_out());
        script.health_answers.push_back(health_ffmpeg_timed_out());
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    studio.recheck_ffmpeg().await;
    assert!(studio.snapshot().health.ffmpeg_checking(), "still scanning");
    assert!(studio.snapshot().health.ffmpeg_recheck_due.is_some());

    studio.recheck_ffmpeg().await;
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_available());
    assert_eq!(snapshot.health.ffmpeg_recheck_due, None);
    assert_eq!(transport(&studio).record_blocked, None);
}

/// B11: a binary that isn't there is missing at once (never "checking"),
/// and a Record that asks again still finds it missing.
#[tokio::test]
async fn a_missing_ffmpeg_stays_missing() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.health_answers.push_back(health_ffmpeg_missing());
        script.health_answers.push_back(health_ffmpeg_missing());
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_missing());
    assert!(!snapshot.health.ffmpeg_checking());

    let message = "Videorc's recorder isn't available. Export a support bundle from Health.";
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: message.to_string()
        }
    );
    assert_eq!(backend.count("health.ping"), 2);
    assert!(studio.snapshot().health.ffmpeg_missing());
    assert_eq!(backend.count("session.start"), 0);
}

/// B11 (#3174's VM pass): a backend started again after Windows' session
/// end was called off read FFmpeg as missing, and Record and Go Live stayed
/// blocked until a relaunch. The new connection's bootstrap schedules a
/// recheck from the first wait, and the recheck unblocks Record.
#[tokio::test]
async fn a_restarted_backend_that_reads_ffmpeg_missing_is_asked_again() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    assert!(studio.snapshot().health.ffmpeg_available());

    // The backend dies and a fresh one comes up; its probe fails.
    let mut failed = health_ffmpeg_missing();
    failed.ffmpeg.message = Some("exit code: 0x40010004".to_string());
    backend.with(|script| script.health_answers.push_back(failed));
    studio.handle_event(ready()).await;
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_missing());
    assert!(
        snapshot.health.ffmpeg_recheck_due.is_some(),
        "the restarted backend's probe is asked again"
    );

    studio.recheck_ffmpeg().await;
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_available());
    assert_eq!(snapshot.health.ffmpeg_recheck_due, None);
    assert_eq!(transport(&studio).record_blocked, None);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
}

/// B11 review: a scheduled recheck, two Health visits and a Record hotkey
/// at once send one `health.ping` (one `ffmpeg -version`), and the asks the
/// user made never use up the scheduled rechecks' window.
#[tokio::test]
async fn concurrent_ffmpeg_rechecks_share_one_ping_and_keep_the_backoff() {
    let backend = Scripted::new();
    backend.with(|script| script.health_answers.push_back(health_ffmpeg_timed_out()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let due_after_bootstrap = studio.snapshot().health.ffmpeg_recheck_due;
    assert!(due_after_bootstrap.is_some());

    // Defender is still scanning: the next ping hangs until released, then
    // times out again.
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.health_gate = Some(gate.clone());
        script.health_answers.push_back(health_ffmpeg_timed_out());
    });
    let asks: Vec<_> = (0..3)
        .map(|_| {
            let studio = studio.clone();
            tokio::spawn(async move { studio.recheck_ffmpeg_if_unavailable().await })
        })
        .collect();
    eventually("the first ask is out", || backend.count("health.ping") == 2).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    gate.add_permits(10);
    for ask in asks {
        ask.await.unwrap();
    }
    assert_eq!(backend.count("health.ping"), 2, "one ping for three asks");
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_checking());
    assert_eq!(
        snapshot.health.ffmpeg_recheck_due, due_after_bootstrap,
        "the user's asks leave the backoff where it was"
    );

    // FFmpeg answering a user's ask ends the rechecks.
    studio.recheck_ffmpeg().await;
    let snapshot = studio.snapshot();
    assert!(snapshot.health.ffmpeg_available());
    assert_eq!(snapshot.health.ffmpeg_recheck_due, None);
}

/// B11 review: the event loop itself fires the scheduled recheck; nothing
/// else asks, and Record unblocks once FFmpeg answers.
#[tokio::test(start_paused = true)]
async fn the_event_loop_fires_the_scheduled_ffmpeg_recheck() {
    let backend = Scripted::new();
    backend.with(|script| script.health_answers.push_back(health_ffmpeg_timed_out()));
    let studio = new_studio(&backend);
    let (sender, events) = broadcast::channel::<BackendEvent>(16);
    tokio::spawn({
        let studio = studio.clone();
        async move { studio.drive(events).await }
    });
    sender.send(ready()).unwrap();
    eventually("the bootstrap reads the timeout", || {
        studio.snapshot().health.ffmpeg_checking()
    })
    .await;
    assert_eq!(backend.count("health.ping"), 1);

    eventually("the scheduled recheck finds FFmpeg", || {
        studio.snapshot().health.ffmpeg_available()
    })
    .await;
    assert_eq!(backend.count("health.ping"), 2, "the loop asked once");
    assert_eq!(studio.snapshot().health.ffmpeg_recheck_due, None);
    drop(sender);
}

/// B11 review (pre-existing): a bootstrap `health.ping` that errors left
/// Record on "Checking the recorder…" until a relaunch. A recheck is
/// scheduled, and Record asks again too.
#[tokio::test]
async fn a_bootstrap_health_ping_that_errors_is_asked_again() {
    let backend = Scripted::new();
    backend.with(|script| script.health_failures = 1);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    let snapshot = studio.snapshot();
    assert!(snapshot.health.backend.is_none());
    assert!(
        snapshot.health.ffmpeg_recheck_due.is_some(),
        "a recheck is scheduled"
    );
    assert_eq!(
        transport(&studio).record_blocked.as_deref(),
        Some("Checking the recorder…")
    );

    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("health.ping"), 2, "Record asked again");
    assert!(studio.snapshot().health.ffmpeg_available());
}

const LAST_SESSION_STILL_FINISHING: &str =
    "The last session is still finishing. Try again in a moment.";

/// A Record pressed while a slow disk keeps the last session finishing: the
/// Studio and its start, which waits.
async fn record_behind_a_slow_session(
    backend: &Arc<Scripted>,
) -> (Arc<Studio<Scripted>>, tokio::task::JoinHandle<StartOutcome>) {
    backend.with(|script| {
        script.last_session_finishing = true;
        script.takeovers = vec!["brb".to_string()];
    });
    let studio = new_studio(backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    eventually("Record shows it is starting", || {
        studio.snapshot().session.status.state == RecordingState::Starting
    })
    .await;
    (studio, starting)
}

#[tokio::test]
async fn record_waits_for_a_slow_last_session_without_holding_anything_back() {
    // The backend holds every command behind a running start, so the wait is
    // the app's: no start is sent until the last session has ended.
    let backend = Scripted::new();
    let (studio, starting) = record_behind_a_slow_session(&backend).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(backend.count("session.start"), 0);
    let waiting = transport(&studio);
    assert_eq!(waiting.stop_label, "Stop recording");
    assert!(waiting.record_enabled, "Stop is there to press");

    // Hide screen, a takeover and a mute go through while it waits.
    for key in [
        json!({ "kind": "screenHide" }),
        json!({ "kind": "takeoverShow", "assetId": "brb" }),
        json!({ "kind": "micMute" }),
    ] {
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            press(&backend, &studio, key.clone()),
        )
        .await
        .unwrap_or_else(|_| panic!("{key} waited"));
        assert_eq!(answer, accepted_ack(), "{key}");
    }
    let sent: Vec<String> = remote_requests(&backend)
        .into_iter()
        .map(|(method, _)| method)
        .collect();
    assert_eq!(sent, ["screen.hide", "screens.activate"]);
    assert_eq!(backend.count("session.start"), 0, "still waiting");

    backend.with(|script| script.last_session_finishing = false);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert_eq!(backend.count("session.start"), 1);
    assert!(
        backend.script.lock().unwrap().started_with[0]
            .audio
            .microphone_muted,
        "the recording starts muted"
    );
}

#[tokio::test]
async fn stop_ends_a_record_that_still_waits() {
    let backend = Scripted::new();
    let (studio, starting) = record_behind_a_slow_session(&backend).await;
    let pressed = std::time::Instant::now();
    studio.request_stop(StopOrigin::Button).await;
    assert!(pressed.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(starting.await.unwrap(), StartOutcome::Cancelled);
    let after = studio.snapshot();
    assert_eq!(after.session.phase, SessionPhase::Idle);
    assert!(!after.session.start_pending && !after.session.stop_pending);
    assert!(after.session.start_failure.is_none(), "nothing failed");
    assert_eq!(backend.count("session.start"), 0);

    // The next Record starts as ever.
    backend.with(|script| script.last_session_finishing = false);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
}

/// Paused time: the wait looks for a Stop on a timer, which never runs out
/// here before the backend's answer does.
#[tokio::test(start_paused = true)]
async fn a_stop_that_comes_as_the_wait_ends_still_cancels_the_start() {
    // The last answer says the session ended, or that it never will.
    for finishing in [false, true] {
        let backend = Scripted::new();
        let (studio, starting) = record_behind_a_slow_session(&backend).await;
        if finishing {
            // Past the longest wait, so the next answer gives up.
            tokio::time::sleep(std::time::Duration::from_millis(29_990)).await;
        }
        let gate = Arc::new(Semaphore::new(0));
        backend.with(|script| script.start_ready_gate = Some(gate.clone()));
        let asked = backend.count("session.start.ready");
        eventually("the wait asks again", || {
            backend.count("session.start.ready") > asked
        })
        .await;
        backend.with(|script| script.last_session_finishing = finishing);
        let stopping = tokio::spawn({
            let studio = studio.clone();
            async move { studio.request_stop(StopOrigin::Button).await }
        });
        while !studio.snapshot().session.stop_pending {
            tokio::task::yield_now().await;
        }
        gate.add_permits(1);
        assert_eq!(
            starting.await.unwrap(),
            StartOutcome::Cancelled,
            "finishing: {finishing}"
        );
        stopping.await.unwrap();
        assert_eq!(backend.count("session.start"), 0, "finishing: {finishing}");
        let after = studio.snapshot().session;
        assert_eq!(after.phase, SessionPhase::Idle);
        assert!(after.start_failure.is_none(), "nothing failed");
    }
}

/// The Clips buffer a start waits for reports its own end in the middle of
/// the wait: the Studio keeps showing the start, and its Stop still works.
#[tokio::test]
async fn clips_ending_during_the_wait_leave_the_start_and_its_stop_in_place() {
    let backend = Scripted::new();
    let (studio, starting) = record_behind_a_slow_session(&backend).await;
    for state in [
        RecordingState::Recording,
        RecordingState::Stopping,
        RecordingState::Idle,
        RecordingState::Failed,
    ] {
        studio
            .handle_event(BackendEvent::RecordingStatus(Box::new(RecordingStatus {
                replay_only: true,
                ..status(state.clone(), Some("clips-1"))
            })))
            .await;
        let session = studio.snapshot().session;
        assert_eq!(session.status.state, RecordingState::Starting, "{state:?}");
        assert_eq!(session.intent, Some(SessionStartIntent::RECORD));
        assert!(studio.session_owns_transport(), "{state:?}");
        let shown = transport(&studio);
        assert!(shown.active && shown.record_enabled, "{state:?}");
        assert_eq!(shown.stop_label, "Stop recording", "{state:?}");
    }
    // A remote's Stop is no "nothing is running".
    let answer = press(&backend, &studio, json!({ "kind": "recordStop" })).await;
    assert_eq!(answer, accepted_ack());
    assert_eq!(starting.await.unwrap(), StartOutcome::Cancelled);
    assert_eq!(backend.count("session.start"), 0);
}

#[tokio::test]
async fn quitting_while_record_waits_leaves_nothing_started() {
    let backend = Scripted::new();
    let (studio, starting) = record_behind_a_slow_session(&backend).await;
    // The app's runtime drops the start's task as it goes.
    starting.abort();
    assert!(starting.await.unwrap_err().is_cancelled());
    backend.with(|script| script.last_session_finishing = false);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(backend.count("session.start"), 0);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);
}

#[tokio::test(start_paused = true)]
async fn record_gives_up_on_a_last_session_that_never_ends() {
    let backend = Scripted::new();
    let (studio, starting) = record_behind_a_slow_session(&backend).await;
    let asked = tokio::time::Instant::now();
    assert_eq!(
        starting.await.unwrap(),
        StartOutcome::Refused {
            message: LAST_SESSION_STILL_FINISHING.to_string()
        }
    );
    assert!(asked.elapsed() >= std::time::Duration::from_secs(29));
    assert_eq!(backend.count("session.start"), 0);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);
}

#[tokio::test]
async fn a_stop_during_a_record_start_reads_stopping_at_once_then_stops_it() {
    // Owner decision Q156 (Electron parity): during a Record start, Record's
    // place holds an enabled "Stop recording". Pressed, it reads "Stopping…"
    // at once (`setStopRequestPending(true)`), waits for the start
    // (`sessionStartInFlightRef`), then stops the session the start started.
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    eventually("the start is at the backend", || {
        backend.count("session.start") == 1
    })
    .await;
    let before = transport(&studio);
    assert_eq!(before.record_state, RecordButtonState::Running);
    assert_eq!(before.stop_label, "Stop recording");
    assert!(before.record_enabled);

    let (stopped, ()) = tokio::join!(studio.request_stop(StopOrigin::Button), async {
        eventually("the stop is marked at the click", || {
            studio.snapshot().session.stop_pending
        })
        .await;
        let pressed = transport(&studio);
        assert_eq!(pressed.record_state, RecordButtonState::Stopping);
        assert_eq!(pressed.stop_label, "Stopping…");
        assert!(pressed.record_enabled, "busy, never dimmed");
        assert_eq!(backend.count("session.stop"), 0, "it waits for the start");
        gate.add_permits(1);
    });
    assert_eq!(stopped, StopOutcome::Stopped(true));
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert_eq!(backend.count("session.stop"), 1);
    let after = studio.snapshot();
    assert!(!after.session.stop_pending);
    assert_eq!(after.session.phase, SessionPhase::Stopping);
}

#[tokio::test]
async fn cancel_livestream_during_a_go_live_start_reads_stopping_at_once() {
    // B-16 with Electron's `stopRequestPending`: "Cancel livestream" reads
    // "Stopping…" from the click, and the livestream the start brings up is
    // stopped once it answers.
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_twitch().to_string()),
        );
        script.start_gate = Some(gate.clone());
        script.start_answers.push_back(Ok(live("s4")));
        script
            .stop_answers
            .push_back(Ok(status(RecordingState::Idle, Some("s4"))));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_livestream(None).await }
    });
    eventually("the start is at the backend", || {
        backend.count("session.start") == 1
    })
    .await;
    let before = transport(&studio);
    assert_eq!(before.stop_label, "Cancel livestream");
    assert!(before.record_enabled);

    let (stopped, ()) = tokio::join!(studio.request_stop(StopOrigin::Button), async {
        eventually("the cancel is marked at the click", || {
            studio.snapshot().session.stop_pending
        })
        .await;
        let pressed = transport(&studio);
        assert_eq!(pressed.record_state, RecordButtonState::Stopping);
        assert_eq!(pressed.stop_label, "Stopping…");
        assert!(pressed.record_enabled, "busy, never dimmed");
        assert_eq!(backend.count("session.stop"), 0, "it waits for the start");
        gate.add_permits(1);
    });
    assert_eq!(stopped, StopOutcome::Stopped(true));
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert_eq!(backend.count("session.stop"), 1);
    let after = studio.snapshot();
    assert!(!after.session.stop_pending);
    assert_eq!(after.session.phase, SessionPhase::Idle);
}

#[tokio::test]
async fn a_stop_dropped_while_it_waits_for_a_start_ends_its_stopping() {
    // The mark moved ahead of the wait for the start, so its drop guard did
    // too: a stop dropped there (a dropped task, a timeout around it) leaves
    // no "Stopping…" behind, and the next Stop is a stop of its own.
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    eventually("the start is at the backend", || {
        backend.count("session.start") == 1
    })
    .await;
    let dropped = tokio::time::timeout(std::time::Duration::from_millis(50), studio.stop()).await;
    assert!(dropped.is_err(), "the stop was still waiting for the start");
    assert!(!studio.snapshot().session.stop_pending);
    assert_eq!(transport(&studio).stop_label, "Stop recording");

    gate.add_permits(1);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Recording);
    assert!(studio.stop().await);
    assert_eq!(backend.count("session.stop"), 1);
}

#[tokio::test]
async fn a_rejected_start_reports_the_reason_and_retry_runs_the_same_start() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.start_answers.push_back(Err(RpcError::new(
            "session.start",
            "session-start-failed",
            "No video source is selected.",
        )));
    });
    let studio = new_studio(&backend);
    let mut effects = studio.effects();
    studio.handle_event(ready()).await;

    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: "No video source is selected.".to_string()
        }
    );
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Idle);
    assert_eq!(
        snapshot.session.status.message.as_deref(),
        Some(READY_TO_START_MESSAGE)
    );
    assert!(!snapshot.session.start_pending);
    assert_eq!(snapshot.session.intent, None);
    let failure = snapshot.session.start_failure.expect("the failure line");
    assert_eq!(failure.message, "No video source is selected.");
    assert_eq!(failure.kind, SessionStartFailureKind::Record);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("No video source is selected.")
    );
    assert!(matches!(
        &drain(&mut effects)[..],
        [SessionEffect::StartFailed(failed)] if failed.message == "No video source is selected."
    ));

    // Retry: the exact start, and it works this time.
    assert_eq!(studio.retry_start().await, StartOutcome::Started);
    assert_eq!(backend.count("session.start"), 2);
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Recording);
    assert_eq!(
        snapshot.session.start_failure, None,
        "the attempt clears it"
    );

    // The backend's own refusal: an Idle answer with a message, no failure
    // line (the status says it).
    let backend = Scripted::new();
    backend.with(|script| {
        let mut rejected = status(RecordingState::Idle, Some("s2"));
        rejected.message = Some("Could not start: the recordings folder is read-only.".to_string());
        script.start_answers.push_back(Ok(rejected));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: "Could not start: the recordings folder is read-only.".to_string()
        }
    );
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Idle);
    assert_eq!(snapshot.session.start_failure, None);
    assert_eq!(
        snapshot.session.status.message.as_deref(),
        Some("Could not start: the recordings folder is read-only.")
    );
}

#[tokio::test]
async fn go_live_asks_before_stopping_and_the_quit_answer_carries_the_exit() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_twitch().to_string()),
        );
        script.start_answers.push_back(Ok(live("s3")));
        script
            .stop_answers
            .push_back(Ok(status(RecordingState::Idle, Some("s3"))));
    });
    let studio = new_studio(&backend);
    let mut effects = studio.effects();
    studio.handle_event(ready()).await;

    // Go Live records too: "Save local recording" is on.
    assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Live);
    assert_eq!(snapshot.session.activity, SessionActivity::RecordAndStream);
    assert_eq!(
        snapshot.session.intent,
        Some(SessionStartIntent::livestream(true))
    );
    assert_eq!(
        drain(&mut effects),
        [
            SessionEffect::SessionStarted {
                session_id: Some("s3".to_string())
            },
            SessionEffect::WentLive
        ]
    );
    {
        let script = backend.script.lock().unwrap();
        let params = &script.started_with[0];
        assert!(params.output.record_enabled && params.output.stream_enabled);
        // S3.0d: the saved destinations as the renderer loads them: every
        // built-in card, Twitch the one enabled.
        let streaming = params.streaming.as_ref().expect("streaming");
        assert_eq!(streaming.targets.len(), 9);
        let enabled: Vec<&str> = streaming
            .targets
            .iter()
            .filter(|target| target.enabled)
            .map(|target| target.id.as_str())
            .collect();
        assert_eq!(enabled, ["twitch"]);
    }

    // The button asks; Keep streaming keeps it.
    let outcome = studio.request_stop(StopOrigin::Button).await;
    let StopOutcome::Confirm(confirmation) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(confirmation.platforms, ["Twitch"]);
    assert!(confirmation.also_records);
    assert_eq!(confirmation.session_id.as_deref(), Some("s3"));
    assert_eq!(
        studio.snapshot().session.stop_confirmation.as_ref(),
        Some(&confirmation)
    );
    assert_eq!(backend.count("session.stop"), 0);
    studio.cancel_stop();
    assert_eq!(studio.snapshot().session.stop_confirmation, None);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Live);

    // Nothing to confirm: no stop.
    assert_eq!(studio.confirm_stop().await, (false, None));
    assert_eq!(backend.count("session.stop"), 0);

    // The hotkey arms, then stops on the second press.
    assert_eq!(
        studio.request_stop(StopOrigin::GlobalHotkey).await,
        StopOutcome::Armed
    );
    assert_eq!(backend.count("session.stop"), 0);

    // Quitting asks too; the answer ends the livestream and says "quit".
    let outcome = studio.request_stop(StopOrigin::Quit).await;
    assert!(matches!(outcome, StopOutcome::Confirm(_)));
    assert_eq!(studio.confirm_stop().await, (true, Some(StopExit::Quit)));
    assert_eq!(backend.count("session.stop"), 1);
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Idle);
    assert_eq!(snapshot.session.stop_confirmation, None);
    assert_eq!(snapshot.session.intent, None);
    assert_eq!(
        drain(&mut effects),
        [
            SessionEffect::SessionEnded,
            SessionEffect::SessionFinished {
                session_id: Some("s3".to_string()),
                activity: SessionActivity::RecordAndStream
            },
            SessionEffect::RecordingSaved {
                session_id: Some("s3".to_string()),
                output_path: None
            }
        ]
    );

    // Without a destination, Go Live is refused before any request, in the
    // start-blocking table's words (S3.1a: `START_BLOCKED_COPY.noDestination`).
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let outcome = studio.start_livestream(None).await;
    assert_eq!(
        outcome,
        StartOutcome::Refused {
            message: "Turn on a destination in Destinations before you go live.".to_string()
        }
    );
    assert_eq!(backend.count("session.start"), 0);
    assert!(studio.snapshot().session.start_failure.is_some());
}

#[tokio::test]
async fn a_session_that_dies_raises_one_notice_and_a_reconnect_recovers_it() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut effects = studio.effects();
    studio.handle_event(ready()).await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    drain(&mut effects);

    let mut died = status(RecordingState::Failed, Some("s1"));
    died.message = Some("The encoder quit.".to_string());
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(died.clone())))
        .await;
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.phase, SessionPhase::Failed);
    let notice = snapshot.session.notice.expect("the notice");
    assert_eq!(notice.message, "The encoder quit.");
    assert_eq!(notice.title(), "Recording stopped unexpectedly");
    assert_eq!(notice.session_id.as_deref(), Some("s1"));
    assert!(matches!(
        &drain(&mut effects)[..],
        [
            SessionEffect::SessionEnded,
            SessionEffect::RecordingFailed(_)
        ]
    ));
    // The backend repeats it: one notice, nothing ended again.
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(died.clone())))
        .await;
    assert!(drain(&mut effects).is_empty());
    studio.dismiss_notice();
    assert_eq!(studio.snapshot().session.notice, None);

    // The Studio was away while the next session died: the bootstrap's
    // status says failed, and the notice comes from the recovery.
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(live("s4"))))
        .await;
    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "the backend restarted".to_string(),
        })
        .await;
    backend.with(|script| {
        script
            .status_answers
            .push_back(status(RecordingState::Failed, Some("s4")));
    });
    drain(&mut effects);
    studio.handle_event(ready()).await;
    let snapshot = studio.snapshot();
    assert!(snapshot.bootstrapped);
    assert_eq!(snapshot.session.phase, SessionPhase::Failed);
    let notice = snapshot.session.notice.expect("the recovered notice");
    assert_eq!(notice.session_id.as_deref(), Some("s4"));
    assert_eq!(notice.activity, SessionActivity::RecordAndStream);
    assert_eq!(notice.title(), "Livestream stopped unexpectedly");
    assert_eq!(notice.message, "Videorc couldn't finish this livestream.");
    assert!(matches!(
        &drain(&mut effects)[..],
        [
            SessionEffect::SessionEnded,
            SessionEffect::RecordingFailed(_)
        ]
    ));
}

#[tokio::test]
async fn health_devices_lag_and_finalization_events_land_in_the_snapshot() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Stopping,
            Some("s1"),
        ))))
        .await;
    assert!(!studio.snapshot().session.stop_overrun);
    studio
        .handle_event(BackendEvent::HealthEvent(Box::new(HealthEvent {
            id: "h1".to_string(),
            session_id: Some("s1".to_string()),
            level: HealthLevel::Warn,
            code: "recording-stop-finalize-overrun".to_string(),
            message: "Still finishing.".to_string(),
            permission_pane: None,
            created_at: String::new(),
        })))
        .await;
    let snapshot = studio.snapshot();
    assert!(snapshot.session.stop_overrun, "Force stop is explained");
    assert_eq!(snapshot.health.tone(), HealthTone::Warning);
    assert_eq!(snapshot.health.events.len(), 1);

    studio
        .handle_event(BackendEvent::DevicesChanged(Box::new(devices(&[
            "camera:1", "camera:2",
        ]))))
        .await;
    assert_eq!(studio.snapshot().sources.devices.devices.len(), 2);

    // A lag reads the state again.
    let before = backend.count("recording.status");
    studio
        .handle_event(BackendEvent::ClientLagged { skipped: 3 })
        .await;
    assert_eq!(backend.count("recording.status"), before + 1);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);
    assert!(!studio.snapshot().session.stop_overrun);

    studio
        .handle_event(BackendEvent::RecordingFinalization(Box::new(
            serde_json::from_value(json!({
                "sessionId": "s1", "state": "finalized", "mp4Path": "/tmp/take.mp4",
                "updatedAt": "2026-11-08T00:00:00Z"
            }))
            .unwrap(),
        )))
        .await;
    assert_eq!(
        studio
            .snapshot()
            .session
            .finalization
            .and_then(|event| event.mp4_path),
        Some("/tmp/take.mp4".to_string())
    );
}

#[tokio::test]
async fn settings_write_through_skip_their_own_echo_and_a_failed_send_waits() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let revision = studio.snapshot().settings.revision;

    let mut settings = studio.snapshot().settings.studio;
    settings.set("keepOriginalRecording", json!(true));
    settings.set("globalShortcuts", json!({"record": "F9"}));
    studio.set_studio_settings(&settings).await.unwrap();
    let snapshot = studio.snapshot();
    assert!(snapshot.settings.studio.keep_original_recording());
    assert_eq!(snapshot.settings.revision, revision + 1);
    assert_eq!(snapshot.settings.studio.global_shortcuts()["record"], "F9");
    {
        let script = backend.script.lock().unwrap();
        let stored = script.settings[keys::SETTINGS].as_str().expect("JSON text");
        assert!(stored.contains("\"keepOriginalRecording\":true"));
        assert!(stored.contains("\"globalShortcuts\""));
    }

    // The store echoes this window's batch: nothing changes.
    studio
        .handle_event(BackendEvent::Untyped {
            event: UI_SETTINGS_CHANGED_EVENT.to_string(),
            payload: serde_json::to_value(UiSettingsChange {
                revision: revision + 1,
                put: BTreeMap::from([(
                    keys::SETTINGS.to_string(),
                    Value::String(r#"{"keepOriginalRecording":false}"#.to_string()),
                )]),
                delete: Vec::new(),
                writer: Some(WRITER.to_string()),
            })
            .unwrap(),
        })
        .await;
    assert!(studio.snapshot().settings.studio.keep_original_recording());

    // Another window writes the theme (a plain word, as next-themes keeps
    // it): applied.
    studio
        .handle_event(BackendEvent::Untyped {
            event: UI_SETTINGS_CHANGED_EVENT.to_string(),
            payload: serde_json::to_value(UiSettingsChange {
                revision: revision + 2,
                put: BTreeMap::from([(keys::THEME.to_string(), json!("dark"))]),
                delete: Vec::new(),
                writer: Some("other-window".to_string()),
            })
            .unwrap(),
        })
        .await;
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.settings.theme.as_deref(), Some("dark"));
    assert_eq!(snapshot.settings.revision, revision + 2);

    // S3.0d: a send that fails keeps the write (as the renderer's store
    // does), names the error and waits for the retry.
    backend.with(|script| script.settings_set_fails = true);
    let error = studio
        .write_settings(vec![families::write_theme("light")])
        .await
        .expect_err("the send failed");
    assert_eq!(error.code, "ui-settings-too-large");
    assert!(settings_write_kept(&error));
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.settings.theme.as_deref(), Some("light"));
    assert_eq!(snapshot.settings.pending, [keys::THEME]);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some("That setting is too large to store.")
    );
    assert!(studio.settings_retry_due().is_some());
    backend.with(|script| script.settings_set_fails = false);
    studio.retry_settings().await;
    assert!(studio.snapshot().settings.pending.is_empty());
    assert_eq!(
        backend.script.lock().unwrap().settings[keys::THEME],
        json!("light")
    );
    studio.delete_setting(keys::THEME).await.unwrap();
    assert_eq!(studio.snapshot().settings.theme, None);
    assert_eq!(studio.setting(keys::THEME), None);
}

/// #3115 review: an untouched install whose first `ui.settings.get` failed
/// still follows the saved check verdict once the retry hydrates the
/// settings (the read during bootstrap had to defer: unhydrated settings
/// count the output as chosen).
#[tokio::test]
async fn a_saved_verdict_is_followed_once_a_failed_settings_load_retries() {
    let backend = Scripted::new();
    let video = |preset: &str, w: u32, h: u32, kbps: u32| json!({ "preset": preset, "width": w, "height": h, "fps": 30, "bitrateKbps": kbps });
    backend.with(|script| {
        script.settings_get_failures = 1;
        script.performance_get = Some(json!({
            "running": false, "stale": false,
            "result": {
                "capabilityKey": "performance-check-v3:test", "checkedAt": "2026-12-15T00:00:00Z",
                "appVersion": "0.0.0", "durationMs": 1, "belowFloor": false,
                "recommended": video("tutorial-720p30", 1280, 720, 4000),
                "rungs": [
                    { "video": video("tutorial-1080p30", 1920, 1080, 6000),
                      "verdict": "failed", "reasons": ["encoder-below-realtime"] },
                    { "video": video("tutorial-720p30", 1280, 720, 4000),
                      "verdict": "passed", "reasons": [] },
                ],
            },
        }));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(backend.count("performance.check.get"), 1);
    let snapshot = studio.snapshot();
    assert!(
        snapshot.performance.state.is_some(),
        "the verdict is cached"
    );
    assert_eq!(
        (
            snapshot.settings.capture.video.width,
            snapshot.settings.capture.video.height
        ),
        (1920, 1080),
        "deferred while the settings are out"
    );
    assert!(studio.settings_retry_due().is_some());

    studio.retry_settings().await;
    let video = studio.snapshot().settings.capture.video;
    assert_eq!((video.width, video.height, video.fps), (1280, 720, 30));
    assert_eq!(
        backend.count("performance.check.get"),
        1,
        "no new check read"
    );
    assert!(
        studio.snapshot().settings.pending.is_empty(),
        "the write landed"
    );
}

// --- P403: Refresh asks a Linux portal share again ---

/// A screen pick as the Sources page saves it, with a layout that draws it.
fn capture_config_with_screen(screen_id: &str) -> Value {
    json!({
        "sources": {"screenId": screen_id},
        "layout": {"layoutPreset": "screen-only"},
        "video": {"preset": "custom", "width": 1280, "height": 720, "fps": 30, "bitrateKbps": 6000},
        "recordEnabled": true
    })
}

fn portal_screen_status(state: &str) -> BackendEvent {
    BackendEvent::Untyped {
        event: "preview.screen.status".to_string(),
        payload: json!({"state": state, "source": "screen"}),
    }
}

#[tokio::test]
async fn refresh_asks_a_portal_share_again_only_when_it_ended_without_a_share() {
    let backend = Scripted::new();
    // Linux lists the portal's screen (and no native one) beside the cameras.
    backend.script.lock().unwrap().device_ids = Some(
        ["camera:1", "screen:portal:monitor"]
            .map(String::from)
            .to_vec(),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(
            keys::CAPTURE_CONFIG,
            &capture_config_with_screen("screen:portal:monitor"),
        )
        .await
        .unwrap();
    let before = backend.count("preview.screen.start");

    // The dialog closed without a share: Refresh starts the share again.
    studio
        .handle_event(portal_screen_status("permission-needed"))
        .await;
    studio.refresh_sources().await.unwrap();
    assert_eq!(backend.count("preview.screen.start"), before + 1);
    {
        let script = backend.script.lock().unwrap();
        let asked = script.screen_starts.last().expect("a screen start");
        assert_eq!(
            asked.sources.screen_id.as_deref(),
            Some("screen:portal:monitor")
        );
    }
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "screen-pick");

    // In a recording too: no pick can bring a lost share back there.
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let count = backend.count("preview.screen.start");
    studio
        .handle_event(portal_screen_status("permission-needed"))
        .await;
    studio.refresh_sources().await.unwrap();
    assert_eq!(backend.count("preview.screen.start"), count + 1);

    // Live or still waiting on its dialog: Refresh reads the devices only.
    for state in ["live", "starting"] {
        studio.handle_event(portal_screen_status(state)).await;
        let count = backend.count("preview.screen.start");
        studio.refresh_sources().await.unwrap();
        assert_eq!(backend.count("preview.screen.start"), count, "{state}");
    }

    // A screen that isn't a portal's is never asked again by Refresh.
    backend.script.lock().unwrap().device_ids = Some(
        ["camera:1", "screen:screencapturekit:1"]
            .map(String::from)
            .to_vec(),
    );
    studio.refresh_sources().await.unwrap();
    studio
        .put_setting(
            keys::CAPTURE_CONFIG,
            &capture_config_with_screen("screen:screencapturekit:1"),
        )
        .await
        .unwrap();
    studio
        .handle_event(portal_screen_status("permission-needed"))
        .await;
    let count = backend.count("preview.screen.start");
    studio.refresh_sources().await.unwrap();
    assert_eq!(backend.count("preview.screen.start"), count);
}

// --- S2.6c: Hide from stream through the backend's capture filter ---

/// A display capture at 1280x720, as the Sources page saves it.
fn capture_config_with_display() -> Value {
    json!({
        "sources": {"screenId": "screen:screencapturekit:1"},
        "video": {"preset": "custom", "width": 1280, "height": 720, "fps": 30, "bitrateKbps": 6000},
        "recordEnabled": true
    })
}

#[tokio::test]
async fn a_hidden_window_reaches_the_capture_before_the_first_frame_and_in_place_after() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();

    // Idle: the list is kept, nothing is sent (no capture runs to change).
    studio
        .set_protected_overlay_window_ids(vec![41, 40, 41, 0])
        .await;
    assert_eq!(backend.count("preview.screen.start"), 0);
    assert_eq!(studio.snapshot().capture_exclusion.wanted, vec![40, 41]);

    // Record: the capture starts with the list, then the session.
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let calls = backend.calls();
    let screen = calls
        .iter()
        .position(|call| call == "preview.screen.start")
        .expect("the capture starts first");
    let session = calls
        .iter()
        .position(|call| call == "session.start")
        .unwrap();
    assert!(screen < session, "{calls:?}");
    {
        let script = backend.script.lock().unwrap();
        let first = &script.screen_starts[0];
        assert_eq!(first.protected_overlay_window_ids, vec![40, 41]);
        assert_eq!(
            first.sources.screen_id.as_deref(),
            Some("screen:screencapturekit:1")
        );
        assert_eq!(first.video.width, 1280);
        assert_eq!(first.sources, script.started_with[0].sources);
        assert_eq!(first.video, script.started_with[0].output.video);
    }
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "session-start");
    assert_eq!(last.screen_state, Some(PreviewScreenState::Live));

    // The same list again: nothing to send.
    studio.set_protected_overlay_window_ids(vec![40, 41]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);

    // A window shown again mid-session: the running capture takes the new
    // list, with the session's own source and video.
    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(backend.count("preview.screen.start"), 2);
    {
        let script = backend.script.lock().unwrap();
        let second = &script.screen_starts[1];
        assert_eq!(second.protected_overlay_window_ids, vec![40]);
        assert_eq!(second.sources, script.screen_starts[0].sources);
        assert_eq!(second.video, script.screen_starts[0].video);
    }
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "in-session");
    assert!(
        last.message
            .as_deref()
            .is_some_and(|message| message.contains("applied to the running capture")),
        "{last:?}"
    );

    // Stopping and idle: nothing is sent; the next start carries the list.
    studio.request_stop(StopOrigin::Button).await;
    studio.set_protected_overlay_window_ids(Vec::new()).await;
    assert_eq!(backend.count("preview.screen.start"), 2);
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s1"),
        ))))
        .await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 3);
    let script = backend.script.lock().unwrap();
    assert!(
        script.screen_starts[2]
            .protected_overlay_window_ids
            .is_empty()
    );
}

/// Notes is told to the backend before it is shown, with no capture running
/// and to every new backend before that one can start a capture.
#[tokio::test]
async fn a_protected_window_is_told_to_every_backend_before_it_may_show() {
    let told = |backend: &Scripted| backend.script.lock().unwrap().protected_windows.clone();
    let backend = Scripted::new();
    let studio = new_studio(&backend);

    // No backend yet: the one to come may still be recording from before a
    // crash, so the window waits, and that backend hears of it first.
    assert!(!studio.declare_protected_windows(vec![412]).await);
    assert!(told(&backend).is_empty());
    studio.handle_event(ready()).await;
    assert_eq!(told(&backend), vec![json!({ "windowIds": [412] })]);
    let calls = backend.calls();
    let first = calls
        .iter()
        .position(|call| call == "screen.protectedWindows.set")
        .expect("the list is sent");
    if let Some(start) = calls.iter().position(|call| call == "preview.screen.start") {
        assert!(first < start, "{calls:?}");
    }

    // Idle, no capture: still sent (a capture may be starting right now).
    assert!(studio.declare_protected_windows(vec![7, 412, 0, 7]).await);
    assert_eq!(
        told(&backend).last(),
        Some(&json!({ "windowIds": [7, 412] }))
    );

    // Refused, or gone while it may still be recording: it may not show yet.
    backend.script.lock().unwrap().protected_windows_fail = true;
    assert!(!studio.declare_protected_windows(vec![9]).await);
    backend.script.lock().unwrap().protected_windows_fail = false;

    // A new backend is told the newest list, the refused one included.
    let before = told(&backend).len();
    studio.handle_event(ready()).await;
    assert_eq!(told(&backend).len(), before + 1);
    assert_eq!(told(&backend).last(), Some(&json!({ "windowIds": [9] })));

    // One that stumbles still hears it before its bootstrap goes on.
    let before = told(&backend).len();
    backend.script.lock().unwrap().protected_windows_failures = 2;
    studio.handle_event(ready()).await;
    assert_eq!(told(&backend).len(), before + 1);

    // Nothing hidden any more: an empty list is a list.
    assert!(studio.declare_protected_windows(Vec::new()).await);
    assert_eq!(told(&backend).last(), Some(&json!({ "windowIds": [] })));
}

fn live_screen(source: &str) -> BackendEvent {
    BackendEvent::Untyped {
        event: "preview.screen.status".to_string(),
        payload: json!({ "state": "live", "sourceId": source, "sourceKind": "screen" }),
    }
}

/// Neon re-review 2: a list sent while a capture ran, then a change while
/// none ran (the cache can't know what the next capture starts with), then
/// the same list again on a new capture is sent, never skipped as "held".
#[tokio::test]
async fn the_same_list_after_a_capture_stopped_is_sent_again() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    studio
        .handle_event(live_screen("screen:screencapturekit:1"))
        .await;
    studio.set_protected_overlay_window_ids(vec![412]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    // A camera-only scene: the screen capture stops; Hide from stream off.
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({ "state": "source-missing" }),
        })
        .await;
    studio.set_protected_overlay_window_ids(Vec::new()).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    // Back on screen 1 (started with its own list), Hide from stream on.
    studio
        .handle_event(live_screen("screen:screencapturekit:1"))
        .await;
    studio.set_protected_overlay_window_ids(vec![412]).await;
    assert_eq!(
        backend.count("preview.screen.start"),
        2,
        "the same id again reaches the new capture"
    );
    let script = backend.script.lock().unwrap();
    assert_eq!(
        script.screen_starts[1].protected_overlay_window_ids,
        vec![412]
    );
}

/// Neon round 3: after the cache forgot what the backend holds, clearing
/// the list to empty on a running capture is sent (never skipped because
/// "nothing sent" read as "sent []"), so the backend stops excluding it.
#[tokio::test]
async fn clearing_to_empty_after_the_cache_forgot_is_sent() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    studio
        .handle_event(live_screen("screen:screencapturekit:1"))
        .await;
    studio.set_protected_overlay_window_ids(vec![412]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    // The capture stops and the list changes meanwhile: the cache forgets.
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({ "state": "source-missing" }),
        })
        .await;
    studio.set_protected_overlay_window_ids(vec![5]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    // A new capture runs (started with its own list); the list empties.
    studio
        .handle_event(live_screen("screen:screencapturekit:1"))
        .await;
    studio.set_protected_overlay_window_ids(Vec::new()).await;
    assert_eq!(backend.count("preview.screen.start"), 2, "[] is sent");
    let script = backend.script.lock().unwrap();
    assert!(
        script.screen_starts[1]
            .protected_overlay_window_ids
            .is_empty()
    );
}

/// Neon review 1: a session that started with no screen (here the test
/// pattern) and switched to one mid-session still takes a changed list, on
/// the screen it runs now and at the session's video.
#[tokio::test]
async fn a_session_that_switched_to_a_screen_takes_the_list_on_it() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    studio.set_test_pattern(true).await.unwrap();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 0);
    // A live switch put screen 2 on.
    studio
        .handle_event(live_screen("screen:screencapturekit:2"))
        .await;
    studio.set_protected_overlay_window_ids(vec![977]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    let script = backend.script.lock().unwrap();
    let sent = &script.screen_starts[0];
    assert_eq!(sent.protected_overlay_window_ids, vec![977]);
    assert_eq!(
        sent.sources.screen_id.as_deref(),
        Some("screen:screencapturekit:2")
    );
    assert_eq!(sent.video, script.started_with[0].output.video);
    drop(script);
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "in-session");
}

/// Neon review 1: a session that switched from screen 1 to screen 2 takes a
/// changed list on screen 2, never moving the capture back to screen 1.
#[tokio::test]
async fn a_session_that_switched_screens_takes_the_list_on_the_new_one() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 1);
    studio
        .handle_event(live_screen("screen:screencapturekit:2"))
        .await;
    studio.set_protected_overlay_window_ids(vec![977]).await;
    assert_eq!(backend.count("preview.screen.start"), 2);
    let script = backend.script.lock().unwrap();
    assert_eq!(
        script.screen_starts[1].sources.screen_id.as_deref(),
        Some("screen:screencapturekit:2")
    );
    assert_eq!(script.screen_starts[1].video, script.screen_starts[0].video);
}

/// Plan 263 R3 gap 1: with the idle capture running (the Preview's, which
/// Clips records from), a changed list reaches it in place; with none
/// running, the list waits as before.
#[tokio::test]
async fn an_idle_screen_capture_takes_a_changed_list_in_place() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();

    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(
        backend.count("preview.screen.start"),
        0,
        "no capture runs: nothing to change"
    );

    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({
                "state": "live",
                "sourceId": "screen:screencapturekit:1",
                "sourceKind": "screen",
            }),
        })
        .await;
    studio.set_protected_overlay_window_ids(vec![40, 977]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    {
        let script = backend.script.lock().unwrap();
        let sent = &script.screen_starts[0];
        assert_eq!(sent.protected_overlay_window_ids, vec![40, 977]);
        assert_eq!(
            sent.sources.screen_id.as_deref(),
            Some("screen:screencapturekit:1")
        );
    }
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "idle");

    // The same list again: the capture already holds it.
    studio.set_protected_overlay_window_ids(vec![977, 40]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    // The ring light goes off: its id leaves the running capture too.
    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(backend.count("preview.screen.start"), 2);
}

#[tokio::test]
async fn a_screen_session_always_starts_its_capture_first_and_the_test_pattern_never() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    // An empty list too: the backend refuses a session on a screen that
    // produced no frames, so the capture starts first, as the renderer's
    // screen preview does.
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 1);
    assert!(
        backend.script.lock().unwrap().screen_starts[0]
            .protected_overlay_window_ids
            .is_empty()
    );
    studio.request_stop(StopOrigin::Button).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s1"),
        ))))
        .await;

    // The test pattern: no screen capture, so no list to apply, even with a
    // hidden window, and none mid-session.
    studio.set_test_pattern(true).await.unwrap();
    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    studio.set_protected_overlay_window_ids(vec![40, 41]).await;
    assert_eq!(backend.count("preview.screen.start"), 1);
}

#[tokio::test]
async fn a_failed_list_is_reported_and_sent_again_at_the_next_start() {
    let backend = Scripted::new();
    backend.with(|script| script.screen_start_fails = true);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .put_setting(keys::CAPTURE_CONFIG, &capture_config_with_display())
        .await
        .unwrap();
    studio.set_protected_overlay_window_ids(vec![40]).await;
    // The session still starts (it starts its own capture); the failure is
    // named, never silent.
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.screen_state, None);
    assert_eq!(
        last.message.as_deref(),
        Some("The screen capture could not start.")
    );
    studio.request_stop(StopOrigin::Button).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s1"),
        ))))
        .await;
    backend.with(|script| script.screen_start_fails = false);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 2);
    // A restarted backend (a new pid) holds no list: it is sent again.
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s1"),
        ))))
        .await;
    studio
        .handle_event(BackendEvent::Ready(BackendConnection {
            host: "127.0.0.1".to_string(),
            port: 1,
            token: "t".to_string(),
            pid: 43,
            parent_pid: None,
        }))
        .await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 3);
}

/// Plan 220 S3.1a: a second caller asking for the start already on its way
/// hears that start's answer (`sessionStartInFlightRef`), one request goes
/// out, and the click's time is the request's `requestedAtMs`; the status
/// that completes the start closes the click-to-status sample.
#[tokio::test]
async fn a_second_record_joins_the_start_in_flight_and_the_click_is_timed() {
    use videorc_app_core::studio::LatencyKind;
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    let clicked_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    studio.note_record_click(LatencyKind::Start);
    let first = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    for _ in 0..100 {
        if studio.snapshot().session.start_pending {
            break;
        }
        tokio::task::yield_now().await;
    }
    let second = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    // Another start (Go Live) while Record's is on its way is busy at once.
    assert_eq!(studio.start_livestream(None).await, StartOutcome::Busy);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    gate.add_permits(1);
    assert_eq!(first.await.unwrap(), StartOutcome::Started);
    assert_eq!(
        second.await.unwrap(),
        StartOutcome::Started,
        "the second caller heard the same answer"
    );
    assert_eq!(backend.count("session.start"), 1, "one request");
    let requested = backend.script.lock().unwrap().started_with[0]
        .requested_at_ms
        .expect("the request carries the click's time");
    assert!(
        requested >= clicked_ms && requested < clicked_ms + 1_000,
        "{requested} vs the click at {clicked_ms}"
    );
    let latency = studio.snapshot().record_latency;
    let sample = latency.start.expect("the start closed a sample");
    assert_eq!(sample.session_id.as_deref(), Some("s1"));
    assert!(latency.stop.is_none());
}

/// W259: the first press after a fresh install took 5.5 s to reach the
/// engine, and its timeline said 3 s: the Record button never gave its time.
#[tokio::test]
async fn a_pressed_record_carries_the_time_of_the_press() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let pressed = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(3))
        .expect("the computer has run for 3 s");
    assert_eq!(studio.record_pressed(pressed).await, StartOutcome::Started);
    let requested = backend.script.lock().unwrap().started_with[0]
        .requested_at_ms
        .expect("the request carries the press's time");
    assert!(
        requested.abs_diff(now_ms - 3_000) < 1_000,
        "{requested} vs a press 3 s before {now_ms}"
    );
}

// --- S3.5c: Go Live through its dialog ----------------------------------

/// The accounts' announcement never validates them again: a validation
/// re-announces them, so that loop spent YouTube's quota on `channels.list`
/// (the youtube-quota smoke saw 16,000 calls in a minute).
#[tokio::test]
async fn an_accounts_announcement_never_validates_them_again() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let validations = |backend: &Scripted| {
        backend
            .script
            .lock()
            .unwrap()
            .livestream_calls
            .iter()
            .filter(|(method, _)| method == "platformAccounts.validate")
            .count()
    };
    let before = validations(&backend);
    for _ in 0..3 {
        studio
            .handle_event(BackendEvent::Untyped {
                event: "platformAccounts.changed".to_string(),
                payload: json!([]),
            })
            .await;
    }
    assert_eq!(validations(&backend), before);
}

// --- S1.6b part 3: the Studio's scenes on plan 231's library ---

/// One of Electron's scene migration fixtures (a profile's stored keys).
fn scene_fixture(name: &str) -> Value {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/src/renderer/src/lib/__fixtures__/scenes")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// The store seeded with a fixture's keys, each as the JSON text the
/// renderer's `localStorage` held.
fn seed_fixture(backend: &Scripted, fixture: &Value) {
    backend.with(|script| {
        for (key, value) in fixture.as_object().unwrap() {
            script
                .settings
                .insert(key.clone(), Value::String(value.to_string()));
        }
    });
}

/// A stored key, parsed.
fn stored_json(backend: &Scripted, key: &str) -> Option<Value> {
    let script = backend.script.lock().unwrap();
    let text = script.settings.get(key)?.as_str()?.to_string();
    serde_json::from_str(&text).ok()
}

fn scene_ids(view: &videorc_app_core::studio::scenes::ScenesView) -> Vec<String> {
    view.scenes.iter().map(|scene| scene.id.clone()).collect()
}

#[tokio::test]
async fn a_new_profile_gets_the_default_scenes_on_its_display_stored_once() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    assert!(!studio.snapshot().scenes.loaded);
    studio.handle_event(ready()).await;
    let view = studio.snapshot().scenes;
    assert!(view.loaded);
    assert!(!view.read_only);
    assert_eq!(
        scene_ids(&view),
        [
            "default-screen-camera",
            "default-screen-only",
            "default-camera-only",
            "default-side-by-side"
        ]
    );
    // The capture config's layout (Screen + camera) names the scene on.
    assert_eq!(view.on_stream_id.as_deref(), Some("default-screen-camera"));
    // The device list named the main display for every screen scene.
    let stored = stored_json(&backend, keys::SCENES).expect("the library is stored");
    assert_eq!(stored["version"], 2);
    assert_eq!(stored["onStreamId"], "default-screen-camera");
    assert_eq!(
        stored["scenes"][0]["shows"]["screenId"],
        "screen:screencapturekit:1"
    );
    // D15: the moved keys are in the settings, and the library let them go.
    assert!(stored.get("pendingShortcuts").is_none());
    assert!(
        stored_json(&backend, keys::SETTINGS).unwrap()["globalShortcuts"].is_object(),
        "the settings hold the migrated keys"
    );
    // One launch write; a reconnect reads nothing again.
    // Plus plan 258's D4 migration settling.
    assert_eq!(backend.count("ui.settings.set"), 2);
    studio.handle_event(ready()).await;
    assert_eq!(backend.count("ui.settings.set"), 2);
    assert_eq!(studio.snapshot().scenes, view);
}

#[tokio::test]
async fn a_v1_profile_migrates_with_its_layout_keys_moved_to_scene_keys() {
    let backend = Scripted::new();
    seed_fixture(&backend, &scene_fixture("builtin-user-layout-keys"));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let view = studio.snapshot().scenes;
    assert!(view.loaded);
    assert!(view.error.is_none());
    let stored = stored_json(&backend, keys::SCENES).expect("migrated and stored");
    assert!(stored.get("pendingShortcuts").is_none());
    let settings = stored_json(&backend, keys::SETTINGS).unwrap();
    let shortcuts = &settings["globalShortcuts"];
    // The layout keys became scene keys (which ones stay custom depends on
    // the platform's position keys, checked in `scenes::v2_tests`); the
    // other keys stay.
    assert!(shortcuts.get("layouts").is_none());
    assert!(shortcuts["scenes"].is_object());
    assert_eq!(shortcuts["recordToggle"], "Control+Alt+R");
    assert_eq!(shortcuts["layoutNext"], "Control+Alt+Right");
    // v1 is read, never written.
    assert!(backend.script.lock().unwrap().settings[keys::SCENE_PRESETS].is_string());
    assert_eq!(
        stored_json(&backend, keys::SCENE_PRESETS).unwrap(),
        scene_fixture("builtin-user-layout-keys")["videorc.scene-presets.v1"]
    );
}

#[tokio::test]
async fn a_library_from_0_34_is_repaired_and_its_working_scene_goes_on() {
    let backend = Scripted::new();
    let fixture = scene_fixture("v2-vertical-camera-only");
    seed_fixture(&backend, &fixture);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    assert_eq!(stored["verticalLayoutsRepaired"], true);
    let snapshot = studio.snapshot();
    // The working setup laid over the capture config: a 9:16 studio on
    // Camera only, which the library names.
    assert_eq!(
        snapshot.settings.capture_doc["layout"]["layoutPreset"],
        "vertical-camera-only"
    );
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-camera-only")
    );
    // Listed in the studio's orientation.
    let listed = snapshot
        .scenes
        .scenes
        .iter()
        .find(|scene| scene.id == "default-camera-only")
        .unwrap();
    assert_eq!(
        listed.visual["layout"]["layoutPreset"],
        "vertical-camera-only"
    );
}

#[tokio::test]
async fn a_library_from_a_newer_videorc_is_never_written() {
    let backend = Scripted::new();
    let fixture = scene_fixture("unknown-version");
    seed_fixture(&backend, &fixture);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let view = studio.snapshot().scenes;
    assert!(view.read_only);
    assert!(view.error.is_some());
    assert!(!view.scenes.is_empty());
    assert_eq!(
        stored_json(&backend, keys::SCENES).unwrap(),
        fixture[keys::SCENES]
    );
    let id = view.scenes[0].id.clone();
    assert!(!studio.move_scene(&id, 1).await);
    assert!(!studio.rename_scene(&id, "Talk").await);
    assert_eq!(
        stored_json(&backend, keys::SCENES).unwrap(),
        fixture[keys::SCENES]
    );
}

/// A saved scene with a background this version doesn't know is not listed,
/// and is still there, unchanged, after other scenes are saved.
#[tokio::test]
async fn a_scene_with_an_unknown_background_survives_saving_other_scenes() {
    let (backend, first) = scenes_studio(capture_config_with_camera()).await;
    drop(first);
    let mut library = stored_json(&backend, keys::SCENES).unwrap();
    let scene = &mut library["scenes"][1];
    let id = scene["id"].as_str().unwrap().to_string();
    scene["name"] = json!("From another version");
    scene["background"] = json!({
        "assetId": "live-not-known-here-calm",
        "live": {"id": "not-known-here", "look": "calm", "motion": "calm"}
    });
    let unknown = scene.clone();
    backend.with(|script| {
        script
            .settings
            .insert(keys::SCENES.to_string(), Value::String(library.to_string()));
    });

    // Twice: what the first launch wrote is what the second one reads.
    for name in ["Talk", "Talk again"] {
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        let view = studio.snapshot().scenes;
        assert!(!view.read_only);
        assert!(view.error.is_some(), "the list says a scene is missing");
        assert!(!scene_ids(&view).contains(&id));
        let other = view.scenes[0].id.clone();
        assert!(studio.rename_scene(&other, name).await);
        assert!(apply(&studio, "default-camera-only").await);
        let stored = stored_json(&backend, keys::SCENES).unwrap();
        assert_eq!(stored["scenes"][0]["name"], name);
        assert_eq!(stored["scenes"][1], unknown);
    }
}

/// The scene on stream has a background this version doesn't know: the
/// Studio starts on another scene with that scene's own look, so an edit
/// never saves the unread scene's layout into it.
#[tokio::test]
async fn an_unread_scene_on_stream_leaves_the_next_scenes_look_alone() {
    // The working setup doesn't read either (a background), or it does (it
    // holds no screen kind) and still belongs to a scene that is not listed.
    for unread in [
        json!({"background": {"assetId": "live-not-known-here-calm"}}),
        json!({"shows": {"kind": "hologram"}}),
    ] {
        starts_with_the_look_of_the_scene_it_falls_to(&unread).await;
    }
}

async fn starts_with_the_look_of_the_scene_it_falls_to(unread: &Value) {
    let (backend, first) = scenes_studio(capture_config_with_camera()).await;
    assert!(apply(&first, "default-screen-only").await);
    drop(first);
    let mut library = stored_json(&backend, keys::SCENES).unwrap();
    let mut look = Value::Null;
    for scene in library["scenes"].as_array_mut().unwrap() {
        match scene["id"].as_str().unwrap() {
            "default-screen-only" => {
                for (key, value) in unread.as_object().unwrap() {
                    scene[key] = value.clone();
                }
            }
            "default-screen-camera" => {
                scene["background"] = json!({"assetId": "builtin-bg-02"});
                scene["layouts"]["horizontal"]["cameraCorner"] = json!("top-left");
                scene["shows"] = json!({
                    "kind": "app", "bundleId": "com.figma.Desktop", "name": "Figma", "follows": false
                });
                look = scene["layouts"]["horizontal"].clone();
            }
            _ => {}
        }
    }
    assert_eq!(library["scenes"][0]["id"], "default-screen-camera");
    let mut working = stored_json(&backend, keys::WORKING_SCENE).unwrap();
    if let Some(background) = unread.get("background") {
        working["visual"]["background"] = background.clone();
    }
    backend.with(|script| {
        for (key, value) in [(keys::SCENES, &library), (keys::WORKING_SCENE, &working)] {
            script
                .settings
                .insert(key.to_string(), Value::String(value.to_string()));
        }
    });

    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-screen-camera")
    );
    let layout = &snapshot.settings.capture_doc["layout"];
    assert_eq!(layout["layoutPreset"], look["layoutPreset"]);
    assert_eq!(layout["cameraCorner"], "top-left");
    assert_eq!(
        snapshot.scenes.working_background.as_ref().unwrap()["assetId"],
        "builtin-bg-02"
    );
    // Its app too: the Studio asks for that app's window.
    let asked = backend.script.lock().unwrap().resolver_calls.clone();
    assert_eq!(asked[0]["bundleId"], "com.figma.Desktop");
}

#[tokio::test]
async fn the_main_display_is_named_when_the_device_list_first_has_one() {
    let backend = Scripted::new();
    backend.with(|script| script.device_ids = Some(vec!["camera:1".to_string()]));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    // The main display, not named yet.
    assert_eq!(stored["scenes"][0]["shows"]["screenId"], "");
    let writes = backend.count("ui.settings.set");

    studio
        .handle_event(BackendEvent::DevicesChanged(Box::new(devices(&[
            "camera:1",
            "screen:screencapturekit:2",
        ]))))
        .await;
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    assert_eq!(
        stored["scenes"][0]["shows"]["screenId"],
        "screen:screencapturekit:2"
    );
    assert_eq!(backend.count("ui.settings.set"), writes + 1);
    // Named once: another list changes nothing.
    studio
        .handle_event(BackendEvent::DevicesChanged(Box::new(devices(&[
            "camera:1",
            "screen:screencapturekit:3",
        ]))))
        .await;
    assert_eq!(backend.count("ui.settings.set"), writes + 1);
}

#[tokio::test]
async fn the_library_edits_write_the_whole_library_and_a_taken_name_is_said() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut notices = studio.notices();
    studio.handle_event(ready()).await;

    assert!(studio.move_scene("default-side-by-side", 0).await);
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    assert_eq!(stored["scenes"][0]["id"], "default-side-by-side");
    assert_eq!(
        scene_ids(&studio.snapshot().scenes)[0],
        "default-side-by-side"
    );

    assert!(studio.rename_scene("default-camera-only", "  Talk ").await);
    let library = studio.snapshot().scenes.library.unwrap();
    let talk = library
        .scenes
        .iter()
        .find(|scene| scene.id == "default-camera-only")
        .unwrap();
    assert_eq!(talk.name, "Talk");

    assert!(
        !studio
            .rename_scene("default-camera-only", "screen only")
            .await
    );
    let said: Vec<String> = std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|command| command.notice().map(|notice| notice.title.clone()))
        .collect();
    assert_eq!(said, ["A scene with this name already exists."]);

    // D2: a Screen pick writes the scene's screen.
    let shows = videorc_app_core::scenes::v2::SceneShows::TestPattern;
    assert!(
        studio
            .set_scene_shows("default-screen-only", shows.clone())
            .await
    );
    assert!(!studio.set_scene_shows("default-screen-only", shows).await);
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    let screen_only = stored["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scene| scene["id"] == "default-screen-only")
        .unwrap()
        .clone();
    assert_eq!(screen_only["shows"]["kind"], "test-pattern");

    // Duplicate: after its original.
    let mut copy = studio
        .snapshot()
        .scenes
        .library
        .unwrap()
        .scenes
        .iter()
        .find(|scene| scene.id == "default-screen-camera")
        .unwrap()
        .clone();
    copy.id = "copy".to_string();
    copy.name = "Screen + camera 2".to_string();
    assert!(
        studio
            .insert_scenes(
                std::slice::from_ref(&copy),
                Some("default-screen-camera"),
                &Default::default(),
            )
            .await
    );
    let ids = scene_ids(&studio.snapshot().scenes);
    let original = ids
        .iter()
        .position(|id| id == "default-screen-camera")
        .unwrap();
    assert_eq!(ids[original + 1], "copy");
}

// --- S1.6b part 3b: the scene switch on plan 231's library ---

use videorc_app_core::scenes::v2::SceneShows;
use videorc_app_core::scenes::view::no_screen_layout_reason;
use videorc_app_core::studio::preview_scene::{FollowStep, SceneFollow, preview_scene_request};
use videorc_app_core::studio::scene_switch::{ApplyOptions, TransactionOptions};
use videorc_app_core::studio::source_selection::SourceKind;

/// A camera and the display chosen, as the Sources page saves them.
fn capture_config_with_camera() -> Value {
    json!({
        "recordEnabled": true,
        "sources": {
            "cameraId": "camera:1", "cameraName": "camera:1",
            "screenId": "screen:screencapturekit:1", "screenName": "screen:screencapturekit:1"
        }
    })
}

/// A launched Studio over `config`, its scenes loaded.
async fn scenes_studio(config: Value) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert!(studio.snapshot().scenes.loaded);
    (backend, studio)
}

fn layout_commits(backend: &Scripted) -> Vec<(String, Value)> {
    backend.script.lock().unwrap().layout_commits.clone()
}

/// Waits for the switch in flight (its proof included) to settle.
async fn settled(studio: &Studio<Scripted>) {
    for _ in 0..400 {
        if !studio.snapshot().scenes.transaction_pending {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("the switch never settled");
}

/// Plan 279: a Studio with the `kept` ready cameras, the first one in use.
async fn cameras_studio(kept: &[&str]) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(
            [
                "screen:screencapturekit:1",
                "camera:1",
                "camera:2",
                "camera:3",
            ]
            .map(str::to_string)
            .to_vec(),
        );
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
        script.settings.insert(
            keys::SETTINGS.to_string(),
            Value::String(
                json!({ "readyCameras": kept.iter().map(|id| json!({ "id": id })).collect::<Value>() })
                    .to_string(),
            ),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert!(studio.snapshot().scenes.loaded);
    (backend, studio)
}

/// A second camera's box, as the backend names it.
fn second_camera(id: &str) -> Value {
    let place = json!({"x": 0.1, "y": 0.1, "width": 0.3, "height": 0.3});
    json!({
        "id": format!("source:camera:{id}"), "name": "Camera", "kind": "camera",
        "deviceId": id, "visible": true, "transform": place, "defaultTransform": place,
    })
}

/// The box and the camera of the last source in the scene the Studio holds.
fn last_box(studio: &Studio<Scripted>) -> (String, Option<String>) {
    let scene = studio.snapshot().sources.scene.unwrap();
    let source = scene.sources.last().unwrap();
    (source.id.clone(), source.device_id.clone())
}

fn camera_in_use(studio: &Studio<Scripted>) -> Value {
    studio.snapshot().settings.capture_doc["sources"]["cameraId"].clone()
}

/// The owner's answer (Q490): cut to the overhead camera in one scene, go to
/// another scene and back, and each shows its own.
#[tokio::test]
async fn each_scene_goes_on_with_the_camera_it_remembers() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert_eq!(camera_in_use(&studio), "camera:2");
    assert_eq!(
        stored_scene(&backend, "default-camera-only").unwrap()["cameras"],
        json!([{ "id": "camera:2", "name": "camera:2" }])
    );

    // A scene that never had a camera keeps the one from before the cut.
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(camera_in_use(&studio), "camera:1");
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["sources"]["cameraId"], "camera:1");
    assert!(
        stored_scene(&backend, "default-screen-camera")
            .unwrap()
            .get("cameras")
            .is_none(),
        "going on stream writes no camera"
    );

    assert!(apply(&studio, "default-camera-only").await);
    assert_eq!(camera_in_use(&studio), "camera:2");
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["sources"]["cameraId"], "camera:2");
}

/// The camera and the scene a new start of the app on `backend`'s store has.
async fn started_again(backend: &Arc<Scripted>) -> (Value, Option<String>) {
    let studio = new_studio(backend);
    studio.handle_event(ready()).await;
    let on_stream = studio.snapshot().scenes.on_stream_id.clone();
    (camera_in_use(&studio), on_stream)
}

/// Seen on Windows: the app came back with the camera from before the last
/// cuts. Nothing here reloads the scene after a cut, as in the app while the
/// scene editor is open.
#[tokio::test]
async fn the_app_starts_with_the_camera_of_the_last_cut() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio.set_scene_edit_mode(true);
    studio.cut_to_camera("camera:3", false).await.unwrap();
    studio.cut_to_camera("camera:2", false).await.unwrap();
    let (camera, scene) = started_again(&backend).await;
    assert_eq!(camera, "camera:2");
    assert_eq!(scene.as_deref(), Some("default-camera-only"));
}

/// The app that ends in the middle of a recording never had a Stop.
#[tokio::test]
async fn a_cut_in_a_recording_without_a_stop_is_there_at_the_next_start() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert_eq!(started_again(&backend).await.0, "camera:2");
}

/// The ready list as the backend last got it.
fn last_ready_list(backend: &Scripted) -> Vec<Value> {
    let script = backend.script.lock().unwrap();
    let list = script.ready_lists.last().expect("a ready list was sent");
    let cameras = list["cameras"].as_array().unwrap().iter();
    cameras.map(|camera| camera["cameraId"].clone()).collect()
}

/// Seen on Windows with two cameras: a cut to one, another scene and back, and
/// the other one showed. The first switch in Sources names the switched camera
/// alone, so the list was that one, and nothing to choose once it was in use.
async fn a_scene_comes_back_with_its_cut(recording: bool) {
    let (backend, studio) = cameras_studio(&[]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio.switch_ready_camera("camera:2", true).await;
    assert_eq!(last_ready_list(&backend), ["camera:1", "camera:2"]);
    if recording {
        assert_eq!(studio.start_recording().await, StartOutcome::Started);
    }
    assert!(apply(&studio, "default-screen-camera").await);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert!(apply(&studio, "default-camera-only").await);
    studio.cut_to_camera("camera:1", false).await.unwrap();
    // With the scene editor open too, which holds the Preview's reload.
    for editing in [false, true] {
        studio.set_scene_edit_mode(editing);
        assert!(apply(&studio, "default-screen-camera").await);
        assert_eq!(camera_in_use(&studio), "camera:2");
        assert!(apply(&studio, "default-camera-only").await);
        assert_eq!(camera_in_use(&studio), "camera:1");
    }
}

#[tokio::test]
async fn a_scene_comes_back_with_its_cut_while_idle() {
    a_scene_comes_back_with_its_cut(false).await;
}

#[tokio::test]
async fn a_scene_comes_back_with_its_cut_in_a_recording() {
    a_scene_comes_back_with_its_cut(true).await;
}

/// The same list at a start: the ready cameras were off after a cut to the one
/// that was switched on.
#[tokio::test]
async fn the_ready_cameras_stay_on_after_a_cut_and_a_restart() {
    let (backend, studio) = cameras_studio(&[]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio.switch_ready_camera("camera:2", true).await;
    studio.cut_to_camera("camera:2", false).await.unwrap();
    backend.with(|script| script.ready_lists.clear());
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.start_scene_captures().await;
    assert_eq!(camera_in_use(&studio), "camera:2");
    assert_eq!(last_ready_list(&backend), ["camera:1", "camera:2"]);
}

/// The camera in use brings no other one back that was switched off.
#[tokio::test]
async fn a_camera_switched_off_leaves_the_ready_list() {
    let (backend, studio) = cameras_studio(&[]).await;
    let saved = || saved_ready_list(&backend);
    studio.switch_ready_camera("camera:2", true).await;
    assert_eq!(saved(), ["camera:1", "camera:2"]);
    studio.switch_ready_camera("camera:2", false).await;
    assert!(saved().is_empty());
    assert!(last_ready_list(&backend).is_empty());
}

/// The saved ready list.
fn saved_ready_list(backend: &Scripted) -> Vec<Value> {
    let settings = stored_json(backend, keys::SETTINGS).unwrap();
    let cameras = settings["readyCameras"].as_array().unwrap().iter();
    cameras.map(|camera| camera["id"].clone()).collect()
}

/// Two quick presses of the Ready cameras switches: the second one comes
/// before the backend's answer to the first, and brings back nothing the first
/// one changed.
#[tokio::test]
async fn quick_switches_of_the_ready_cameras_all_count() {
    let on = ["camera:1", "camera:2", "camera:3"];
    let list = |ids: &[&str]| ids.iter().map(|id| json!(id)).collect::<Vec<_>>();
    for (ready, presses, after) in [
        // Both off: the first one stayed on.
        (&on[..], [(2, false), (3, false)], &[][..]),
        (&on, [(3, false), (2, false)], &[]),
        // Both on: the first one stayed off.
        (&[], [(2, true), (3, true)], &on),
        (&on[..2], [(2, false), (3, true)], &["camera:1", "camera:3"]),
        (&on[..2], [(3, true), (2, false)], &["camera:1", "camera:3"]),
        // The same one, there and back.
        (
            &on,
            [(2, false), (2, true)],
            &["camera:1", "camera:3", "camera:2"],
        ),
        (&on, [(2, true), (2, false)], &["camera:1", "camera:3"]),
    ] {
        let at = format!("{ready:?} {presses:?}");
        let (backend, studio) = cameras_studio(ready).await;
        let press =
            |(camera, on): (u8, bool)| studio.switch_ready_camera(&format!("camera:{camera}"), on);
        let (first, second) = (press(presses[0]), press(presses[1]));
        // Whichever of them is sent first.
        second.await;
        first.await;
        assert_eq!(last_ready_list(&backend), list(after), "{at}");
        assert_eq!(saved_ready_list(&backend), list(after), "{at}");
    }
}

/// What the switches lock is locked for a quick press, too.
#[tokio::test]
async fn a_quick_switch_never_goes_past_the_limit_or_takes_the_main_camera() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    let fourth = studio.switch_ready_camera("camera:4", true);
    let fifth = studio.switch_ready_camera("camera:5", true);
    let main = studio.switch_ready_camera("camera:1", false);
    tokio::join!(fourth, fifth, main);
    let four = ["camera:1", "camera:2", "camera:3", "camera:4"];
    assert_eq!(last_ready_list(&backend), four);
    assert_eq!(saved_ready_list(&backend), four);
}

async fn pick_camera(studio: &Arc<Studio<Scripted>>, id: &str) {
    let picked = studio.select_source_device(SourceKind::Camera, Some(id));
    picked.await.unwrap();
}

/// With two cameras and one switched off, a pick changes the camera and turns
/// no second one on.
#[tokio::test]
async fn a_camera_switched_off_stays_off_after_a_pick() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio
        .set_ready_cameras(&["camera:1".to_string()])
        .await
        .unwrap();
    for camera in ["camera:2", "camera:1", "camera:2"] {
        pick_camera(&studio, camera).await;
        assert_eq!(camera_in_use(&studio), camera);
        assert!(last_ready_list(&backend).is_empty(), "{camera}");
        assert!(saved_ready_list(&backend).is_empty(), "{camera}");
    }
}

/// The same with the list an older version saved: the main camera alone.
#[tokio::test]
async fn a_saved_list_of_the_main_camera_alone_turns_nothing_on() {
    let (backend, _) = cameras_studio(&["camera:1"]).await;
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.start_scene_captures().await;
    pick_camera(&studio, "camera:2").await;
    assert!(saved_ready_list(&backend).is_empty());
    let script = backend.script.lock().unwrap();
    let sent = script.ready_lists.iter();
    assert!(sent.clone().all(|list| list["cameras"] == json!([])));
}

/// A cut while another scene is going on: until that one is on, the app would
/// start with the scene from before it, whole, and no scene is changed.
#[tokio::test]
async fn a_cut_while_a_scene_is_going_on_saves_no_mix_of_two_scenes() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    let looks = || {
        ["default-camera-only", "default-screen-camera"].map(|id| {
            let scene = stored_scene(&backend, id).unwrap();
            (scene["layouts"].clone(), scene["shows"].clone())
        })
    };
    let saved = || {
        let saved = stored_json(&backend, keys::WORKING_SCENE).unwrap();
        (
            saved["sceneId"].clone(),
            saved["visual"]["layout"]["layoutPreset"].clone(),
            saved["visual"]["sources"]["cameraId"].clone(),
        )
    };
    let before = looks();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-screen-camera").await })
    };
    eventually("the switch is sent", || {
        studio.snapshot().scenes.transaction_pending
    })
    .await;
    // The backend took the scene and then the cut.
    let taken = backend.script.lock().unwrap().scene_revision;
    backend.with(|script| script.scene_revision = taken + 30);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert_eq!(
        saved(),
        (
            json!("default-camera-only"),
            json!("camera-only"),
            json!("camera:2")
        )
    );
    assert_eq!(looks(), before);
    backend.with(|script| script.scene_revision = taken);
    gate.add_permits(1);
    assert!(switching.await.unwrap());
    assert_eq!(
        saved(),
        (
            json!("default-screen-camera"),
            json!("screen-camera"),
            json!("camera:2")
        )
    );
    assert_eq!(looks(), before);
}

/// Plan 231 D9 stands with one camera: a pick changes it in every scene.
#[tokio::test]
async fn with_one_ready_camera_every_scene_shares_it() {
    let (backend, studio) = cameras_studio(&[]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio
        .select_source_device(SourceKind::Camera, Some("camera:2"))
        .await
        .unwrap();
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(camera_in_use(&studio), "camera:2");
    let library = stored_json(&backend, keys::SCENES).unwrap();
    assert!(library.get("camera").is_none());
    for scene in library["scenes"].as_array().unwrap() {
        assert!(scene.get("cameras").is_none());
    }
    assert!(backend.script.lock().unwrap().ready_lists.is_empty());
}

/// A camera picked in Sources beside ready ones is the scene's too, and it
/// becomes ready, or the next cut away would close it.
#[tokio::test]
async fn a_picked_camera_is_remembered_and_joins_the_ready_ones() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio
        .select_source_device(SourceKind::Camera, Some("camera:3"))
        .await
        .unwrap();
    assert_eq!(
        stored_scene(&backend, "default-camera-only").unwrap()["cameras"][0]["id"],
        "camera:3"
    );
    let sent = backend.script.lock().unwrap().ready_lists.pop().unwrap();
    let ids: Vec<&Value> = sent["cameras"]
        .as_array()
        .unwrap()
        .iter()
        .map(|camera| &camera["cameraId"])
        .collect();
    assert_eq!(ids, ["camera:3", "camera:1", "camera:2"]);
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(camera_in_use(&studio), "camera:1");
}

/// A cut that lands while a scene waits for its proof is on every output:
/// the older commit must not put its own camera back in the controls.
#[tokio::test]
async fn a_commit_from_before_a_cut_keeps_the_cuts_camera() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-camera-only").await })
    };
    eventually("the switch is sent", || {
        studio.snapshot().scenes.transaction_pending
    })
    .await;
    // The backend took the scene first (revision 1), then the cut.
    backend.with(|script| script.scene_revision = 40);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    backend.with(|script| script.scene_revision = 10);
    gate.add_permits(1);
    assert!(switching.await.unwrap());
    assert_eq!(camera_in_use(&studio), "camera:2");
}

/// The other way round: the backend cut first and then took the scene, which
/// names its own camera, so that one is on every output. The cut is not a pick
/// made in the controls meanwhile.
#[tokio::test]
async fn a_commit_from_after_a_cut_has_the_scenes_camera() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-camera-only").await })
    };
    eventually("the switch is sent", || {
        studio.snapshot().scenes.transaction_pending
    })
    .await;
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert_eq!(camera_in_use(&studio), "camera:2");
    backend.with(|script| script.scene_revision = 40);
    gate.add_permits(1);
    assert!(switching.await.unwrap());
    assert_eq!(camera_in_use(&studio), "camera:1");
}

/// A restarted backend counts its scenes from the start again: a cut there is
/// not older than the last scene of the one before.
#[tokio::test]
async fn a_cut_after_the_backend_restarted_is_kept() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    backend.with(|script| script.scene_revision = 40);
    assert!(apply(&studio, "default-camera-only").await);
    backend.with(|script| script.scene_revision = 1);
    let BackendEvent::Ready(mut connection) = ready() else {
        unreachable!()
    };
    connection.pid += 1;
    studio.handle_event(BackendEvent::Ready(connection)).await;
    studio.cut_to_camera("camera:2", false).await.unwrap();
    assert_eq!(camera_in_use(&studio), "camera:2");
    assert_eq!(
        stored_scene(&backend, "default-camera-only").unwrap()["cameras"][0]["id"],
        "camera:2"
    );
    // And a scene there is not older than a cut of the one before.
    backend.with(|script| script.scene_revision = 80);
    studio.cut_to_camera("camera:1", false).await.unwrap();
    studio.cut_to_camera("camera:2", false).await.unwrap();
    backend.with(|script| script.scene_revision = 1);
    let BackendEvent::Ready(mut connection) = ready() else {
        unreachable!()
    };
    connection.pid += 2;
    studio.handle_event(BackendEvent::Ready(connection)).await;
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(camera_in_use(&studio), "camera:1");
}

/// The settings name a cut's camera already when the scene that is going on
/// has another: that scene still remembers the cut.
#[tokio::test]
async fn a_cut_in_a_scene_that_is_going_on_is_that_scenes() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    let cameras = |id: &str| stored_scene(&backend, id).unwrap()["cameras"][0]["id"].clone();
    assert_eq!(cameras("default-camera-only"), "camera:2");
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-screen-camera").await })
    };
    eventually("the switch is sent", || {
        studio.snapshot().scenes.transaction_pending
    })
    .await;
    // The backend took the scene, with camera 1, and then the cut.
    let taken = backend.script.lock().unwrap().scene_revision;
    backend.with(|script| script.scene_revision = taken + 30);
    studio.cut_to_camera("camera:2", false).await.unwrap();
    backend.with(|script| script.scene_revision = taken);
    gate.add_permits(1);
    assert!(switching.await.unwrap());
    assert_eq!(camera_in_use(&studio), "camera:2");
    eventually("the scene remembers it", || {
        cameras("default-screen-camera") == "camera:2"
    })
    .await;
}

/// A switch in Ready cameras: tried again like the list at a start, and said
/// when it can't.
#[tokio::test(start_paused = true)]
async fn a_change_of_the_ready_cameras_never_fails_without_a_word() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let mut notices = studio.notices();
    let lists = || backend.script.lock().unwrap().ready_lists.len();
    let before = lists();
    backend.with(|script| script.ready_refusals = 1);
    studio.switch_ready_camera("camera:3", true).await;
    assert_eq!(lists(), before + 2);
    assert!(said(&mut notices).is_empty());
    // Off too: the camera would stay open.
    backend.with(|script| script.ready_refusals = 9);
    studio.switch_ready_camera("camera:3", false).await;
    assert_eq!(lists(), before + 5);
    let titles: Vec<String> = said(&mut notices)
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    assert_eq!(titles, ["Couldn't change the ready cameras"]);
}

/// A picture that is deleted leaves a camera that is only ready too, not just
/// the main one.
#[tokio::test]
async fn a_deleted_picture_leaves_the_ready_cameras() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let picture = json!({ "mode": "image", "assetId": "builtin-bg-06" });
    assert!(studio.apply_background_of(Some("camera:2"), &picture).await);
    let said = || {
        let script = backend.script.lock().unwrap();
        script.ready_lists.last().unwrap()["cameras"][1]["background"]["mode"].clone()
    };
    assert_eq!(said(), "image");
    studio.remove_background_slot("bg-06").await.unwrap();
    assert_eq!(said(), "off");
}

/// A second camera's background is in the ready list alone. A list that fails
/// goes out again; when it can't, the streamer is told and nothing says it
/// worked.
#[tokio::test(start_paused = true)]
async fn a_second_cameras_blur_never_fails_without_a_word() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let mut notices = studio.notices();
    let blur = json!({ "mode": "blur", "blurPct": 60 });
    let lists = || backend.script.lock().unwrap().ready_lists.len();
    let before = lists();
    backend.with(|script| script.ready_refusals = 1);
    assert!(studio.apply_background_of(Some("camera:2"), &blur).await);
    assert_eq!(lists(), before + 2);
    assert!(said(&mut notices).is_empty());

    backend.with(|script| script.ready_refusals = 9);
    assert!(!studio.apply_background_of(Some("camera:2"), &blur).await);
    assert_eq!(lists(), before + 5);
    let words = |notices: &mut _| -> Vec<String> {
        said(notices).into_iter().map(|(title, _)| title).collect()
    };
    assert_eq!(
        words(&mut notices),
        ["Couldn't change camera:2's background"]
    );
    // The main camera's is in the layout too, so it did change.
    assert!(studio.apply_camera_background(&blur).await);
    assert!(words(&mut notices).is_empty());
}

/// The main camera's blur is in the layout, so it never waits for a ready list
/// the backend doesn't answer. A second camera's is told as soon as one try has
/// taken that long.
#[tokio::test(start_paused = true)]
async fn the_main_cameras_blur_never_waits_for_the_ready_list() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let blur = json!({ "mode": "blur", "blurPct": 60 });
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.ready_gate = Some(gate.clone()));
    let commits = layout_commits(&backend).len();
    let picking = {
        let (studio, blur) = (studio.clone(), blur.clone());
        tokio::spawn(async move { studio.apply_camera_background(&blur).await })
    };
    eventually("the list is on its way", || {
        backend.script.lock().unwrap().ready_gate.is_none()
    })
    .await;
    let sent = layout_commits(&backend);
    assert_eq!(sent.len(), commits + 1, "the layout went first");
    assert_eq!(
        sent[commits].1["layout"]["cameraBackground"]["mode"],
        "blur"
    );
    gate.add_permits(1);
    assert!(picking.await.unwrap());

    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.ready_gate = Some(gate.clone());
        script.ready_refusals = 9;
    });
    let lists = backend.count("cameras.ready.set");
    let picking = {
        let studio = studio.clone();
        tokio::spawn(async move { studio.apply_background_of(Some("camera:2"), &blur).await })
    };
    eventually("the list is on its way", || {
        backend.script.lock().unwrap().ready_gate.is_none()
    })
    .await;
    tokio::time::advance(std::time::Duration::from_secs(30)).await;
    gate.add_permits(1);
    assert!(!picking.await.unwrap());
    assert_eq!(
        backend.count("cameras.ready.set"),
        lists + 1,
        "no more tries"
    );
}

/// A blur saved before names were: it gets one while its camera is there, so it
/// is found again when the camera has a new id in another port.
#[tokio::test]
async fn an_old_blur_follows_its_camera_to_another_port() {
    let blur = json!({ "mode": "blur", "blurPct": 60, "edges": "balanced" });
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec!["camera:1".to_string()]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
        script.settings.insert(
            keys::SETTINGS.to_string(),
            Value::String(
                json!({
                    "cameraBackgrounds": { "camera:1": blur }, "cameraBackgroundMigration": 1
                })
                .to_string(),
            ),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let saved = studio.snapshot().settings.studio;
    let saved = saved.get("cameraBackgrounds").unwrap().clone();
    let camera = studio.snapshot().sources.devices.devices[0].clone();
    assert_eq!(saved["camera:1"]["cameraName"], json!(camera.name));

    let moved = videorc_protocol::Device {
        id: "camera:9".to_string(),
        ..camera
    };
    use videorc_app_core::studio::camera_background::{
        ResolvedCameraBackground, read_camera_background,
    };
    assert_eq!(
        read_camera_background(Some("camera:9"), None, &[moved], Some(&saved)),
        ResolvedCameraBackground::Effect(blur)
    );
}

/// Camera Off closes the ready cameras too: the backend hears it with the whole
/// list, so they are still chosen, and hears again when the camera is back on.
#[tokio::test]
async fn camera_off_goes_out_with_the_ready_list() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let sent = || {
        let mut script = backend.script.lock().unwrap();
        std::mem::take(&mut script.ready_lists)
    };
    sent();
    for (camera, off) in [(None, json!(true)), (Some("camera:1"), Value::Null)] {
        studio
            .select_source_device(SourceKind::Camera, camera)
            .await
            .unwrap();
        let lists = sent();
        assert_eq!(lists.len(), 1, "{camera:?}");
        assert_eq!(lists[0]["cameraOff"], off);
        let ids: Vec<_> = lists[0]["cameras"].as_array().unwrap().iter().collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[1]["cameraId"], "camera:2");
    }
    // Another pick tells nobody anything new about Off.
    studio
        .select_source_device(SourceKind::Camera, Some("camera:2"))
        .await
        .unwrap();
    assert!(sent().iter().all(|list| list["cameraOff"].is_null()));
}

/// Two changes at once: the older list never arrives after the newer one.
#[tokio::test]
async fn ready_lists_arrive_in_the_order_they_were_made() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let gate = Arc::new(Semaphore::new(0));
    let before = backend.count("cameras.ready.set");
    backend.with(|script| script.ready_gate = Some(gate.clone()));
    let pick = |mode: &'static str| {
        let studio = studio.clone();
        tokio::spawn(async move {
            studio
                .apply_background_of(Some("camera:2"), &json!({ "mode": mode, "blurPct": 60 }))
                .await
        })
    };
    let first = pick("off");
    eventually("the first list is on its way", || {
        backend.count("cameras.ready.set") > before
    })
    .await;
    let second = pick("blur");
    eventually("the blur is saved", || {
        studio
            .snapshot()
            .settings
            .studio
            .get("cameraBackgrounds")
            .is_some_and(|all| all["camera:2"]["mode"] == "blur")
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(backend.count("cameras.ready.set"), before + 1);
    gate.add_permits(1);
    first.await.unwrap();
    second.await.unwrap();
    let script = backend.script.lock().unwrap();
    let modes: Vec<&Value> = script
        .ready_lists
        .iter()
        .map(|list| &list["cameras"][1]["background"]["mode"])
        .collect();
    assert_eq!(modes[modes.len() - 2..], ["off", "blur"]);
}

/// A stored scene, as the store holds it.
fn stored_scene(backend: &Scripted, id: &str) -> Option<Value> {
    stored_json(backend, keys::SCENES)?["scenes"]
        .as_array()?
        .iter()
        .find(|scene| scene["id"] == id)
        .cloned()
}

fn said(
    notices: &mut broadcast::Receiver<videorc_app_core::notices::NoticeCommand>,
) -> Vec<(String, Option<String>)> {
    std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|command| {
            command
                .notice()
                .map(|notice| (notice.title.clone(), notice.id.clone()))
        })
        .collect()
}

async fn apply(studio: &Arc<Studio<Scripted>>, id: &str) -> bool {
    let ok = studio
        .apply_saved_scene(id, None, ApplyOptions::default())
        .await
        .ok;
    settled(studio).await;
    ok
}

/// A look change (it lights no "Switching…", so the pickers stay open) is on
/// its way with the sources it was sent with; `kind` is switched to `device`
/// before it settles. The settings' sources once it has.
async fn sources_after_a_pick_during_a_look_change(
    kind: SourceKind,
    device: Option<&str>,
) -> Value {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let layout = studio.snapshot().settings.capture_doc["layout"].clone();
    let look = {
        let studio = studio.clone();
        tokio::spawn(async move {
            let options = TransactionOptions {
                quiet: true,
                camera_look_only: true,
                ..TransactionOptions::default()
            };
            studio.request_layout_transaction(layout, options).await
        })
    };
    for _ in 0..400 {
        if studio.snapshot().scenes.transaction_pending {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(studio.snapshot().scenes.transaction_pending);
    studio.select_source_device(kind, device).await.unwrap();
    gate.add_permits(10);
    assert!(look.await.unwrap());
    settled(&studio).await;
    studio.snapshot().settings.capture_doc["sources"].clone()
}

#[tokio::test]
async fn an_off_made_while_a_look_change_settles_stays_off() {
    let sources = sources_after_a_pick_during_a_look_change(SourceKind::Camera, None).await;
    assert!(sources["cameraId"].is_null(), "{sources}");
    assert_eq!(sources["cameraOff"], json!(true));
    assert_eq!(sources["screenId"], "screen:screencapturekit:1");

    let sources = sources_after_a_pick_during_a_look_change(SourceKind::Capture, None).await;
    assert!(sources["screenId"].is_null(), "{sources}");
    assert_eq!(sources["captureOff"], json!(true));
    assert_eq!(sources["cameraId"], "camera:1");

    let sources = sources_after_a_pick_during_a_look_change(SourceKind::Microphone, None).await;
    assert_eq!(sources["microphoneOff"], json!(true), "{sources}");
}

/// The preview takes a transaction's scene as committed only when the
/// settings ask for exactly what was committed; a difference would commit
/// every layout change twice.
#[tokio::test]
async fn the_settings_scene_after_a_layout_change_is_the_one_committed() {
    let mut config = capture_config_with_camera();
    config["layout"] = json!({"layoutPreset": "screen-camera", "cameraShape": "circle"});
    let (_, studio) = scenes_studio(config).await;
    let committed = |seen: u64| {
        let commit = studio.snapshot().scenes.layout_commit.expect("a commit");
        assert!(commit.revision > seen);
        assert_eq!(
            preview_scene_request(&studio.snapshot(), false),
            Some(commit.scene.clone())
        );
        commit
    };
    let mut seen = 0;
    for id in ["default-screen-only", "default-screen-camera"] {
        assert!(apply(&studio, id).await);
        seen = committed(seen).revision;
    }
    // The same layout again, another one, and the vertical canvas.
    for preset in ["screen-camera", "side-by-side", "vertical-split"] {
        assert!(studio.apply_layout_preset(preset).await);
        settled(&studio).await;
        seen = committed(seen).revision;
    }
    let background = json!({"mode": "blur", "blurPct": 70, "edges": "balanced"});
    assert!(studio.apply_camera_background(&background).await);
    settled(&studio).await;
    assert!(committed(seen).scene.layout.camera_background.is_some());
}

/// A follower that looks only before and after a layout change still sees
/// the settled scene and its commit together, so it isn't committed twice.
#[tokio::test]
async fn a_layout_change_seen_only_once_settled_is_adopted() {
    let (_, studio) = scenes_studio(capture_config_with_camera()).await;
    let before = studio.snapshot();
    let mut follow = SceneFollow::new(&before, preview_scene_request(&before, false));
    assert!(studio.apply_layout_preset("side-by-side").await);
    settled(&studio).await;
    let after = studio.snapshot();
    let request = preview_scene_request(&after, false);
    let step = follow.next(&after, false, request.as_ref());
    assert!(matches!(step, FollowStep::Adopt(_)), "{step:?}");
    assert_eq!(
        follow.next(&after, false, request.as_ref()),
        FollowStep::Nothing
    );
}

/// A switch that fails reads the scene back; one that still shows a source
/// switched off a moment before never switches it back on.
#[tokio::test]
async fn a_failed_switch_never_undoes_an_off() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert!(studio.apply_layout_preset("screen-camera").await);
    settled(&studio).await;
    let shown = landed_scene(&layout_commits(&backend)[0].1);
    assert_eq!(shown["sources"].as_array().unwrap().len(), 2, "{shown}");
    for kind in [SourceKind::Camera, SourceKind::Capture] {
        studio.select_source_device(kind, None).await.unwrap();
    }
    backend.with(|script| {
        script.scene_get = Some(shown);
        script.apply_failures.push_back((
            RpcError::new("scene.layout.apply_preview", "request-outcome-unknown", ""),
            false,
        ));
    });
    let layout = studio.snapshot().settings.capture_doc["layout"].clone();
    assert!(
        !studio
            .request_layout_transaction(layout, TransactionOptions::default())
            .await
    );
    settled(&studio).await;
    let sources = studio.snapshot().settings.capture_doc["sources"].clone();
    assert!(sources["cameraId"].is_null(), "{sources}");
    assert!(sources["screenId"].is_null(), "{sources}");
}

#[tokio::test]
async fn an_idle_switch_puts_a_saved_scene_on_with_the_shared_camera() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-camera")
    );
    assert!(apply(&studio, "default-screen-only").await);

    let commits = layout_commits(&backend);
    assert_eq!(commits.len(), 1);
    let (method, params) = &commits[0];
    assert_eq!(method, "scene.layout.apply_preview");
    // The scene's screen, the one camera every scene shares (D9).
    assert_eq!(params["sources"]["screenId"], "screen:screencapturekit:1");
    assert_eq!(params["sources"]["cameraId"], "camera:1");
    assert!(params["sources"].get("app").is_none());
    // Its layout in the studio's orientation.
    assert_eq!(params["layout"]["layoutPreset"], "screen-only");
    assert!(params.get("retainScreen").is_none());
    assert!(params.get("verticalLegScreen").is_none());
    assert!(params["intentId"].as_u64().is_some());

    let snapshot = studio.snapshot();
    let scenes = &snapshot.scenes;
    assert_eq!(scenes.on_stream_id.as_deref(), Some("default-screen-only"));
    assert!(!scenes.transaction_pending);
    assert!(scenes.pending_layout.is_none() && scenes.pending_scene_id.is_none());
    let config = &snapshot.settings.capture_doc;
    assert_eq!(config["layout"]["layoutPreset"], "screen-only");
    assert_eq!(config["lastHorizontalPreset"], "screen-only");
    assert_eq!(config["sources"]["cameraId"], "camera:1");
    // Stored: the capture config, the working setup and the library's
    // scene on stream.
    let stored = stored_json(&backend, keys::CAPTURE_CONFIG).unwrap();
    assert_eq!(stored["layout"]["layoutPreset"], "screen-only");
    let working = stored_json(&backend, keys::WORKING_SCENE).unwrap();
    assert_eq!(working["sceneId"], "default-screen-only");
    assert_eq!(working["origin"], "saved");
    assert_eq!(working["visual"]["layout"]["layoutPreset"], "screen-only");
    assert_eq!(
        stored_json(&backend, keys::SCENES).unwrap()["onStreamId"],
        "default-screen-only"
    );
    // A scene going on stream is no edit of it: its layout is as stored.
    assert_eq!(
        stored_scene(&backend, "default-screen-only").unwrap()["shows"]["screenId"],
        "screen:screencapturekit:1"
    );
}

#[tokio::test]
async fn a_switch_while_recording_goes_live_and_never_crosses_orientation() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut notices = studio.notices();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert!(apply(&studio, "default-screen-only").await);
    let commits = layout_commits(&backend);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].0, "scene.layout.apply_live");

    // The orientation is locked while the session runs.
    let _ = said(&mut notices);
    assert!(!studio.apply_layout_preset("vertical-camera-top").await);
    assert!(!studio.switch_orientation(true).await);
    assert_eq!(layout_commits(&backend).len(), 1);
    let lock = (
        "Stop the recording or stream before switching orientation".to_string(),
        Some("scene-orientation-lock".to_string()),
    );
    assert_eq!(said(&mut notices), [lock.clone(), lock]);
    assert_eq!(
        studio.snapshot().settings.capture_doc["layout"]["layoutPreset"],
        "screen-only"
    );
}

/// The notice for a recording that keeps the picture it started with.
fn fixed_picture_notice() -> (String, Option<String>) {
    (
        "Changing the scene isn't available on this recording. Stop and record again.".to_string(),
        Some("scene-change-unavailable".to_string()),
    )
}

/// A recording on FFmpeg's own whole-display graph (4K at 60 fps on a Mac):
/// its file keeps the picture it started with.
fn fixed_picture_recording(session_id: &str) -> RecordingStatus {
    RecordingStatus {
        accepts_live_scene_edits: Some(false),
        ..status(RecordingState::Recording, Some(session_id))
    }
}

/// While the file keeps the whole screen, nothing may look as if the picture
/// changed: every way to another scene, layout, background or source is
/// refused with the same short notice, nothing is sent or written, and the
/// scene on stream stays the one in the file.
#[tokio::test]
async fn nothing_changes_the_scene_while_the_recordings_picture_is_fixed() {
    use videorc_app_core::studio::source_selection::SourceKind;
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    // Something to undo once the recording runs.
    assert!(studio.apply_layout_preset("side-by-side").await);
    settled(&studio).await;
    assert!(studio.layout_undo_available());
    backend.with(|script| {
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")))
    });
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let mut notices = studio.notices();
    let before = studio.snapshot();
    let commits = layout_commits(&backend).len();
    let written = backend.script.lock().unwrap().settings_sent.len();

    // A click or a key, held down too: the notice keeps one id, so it never
    // stacks. The other apply answers why (a deck, the phone, an agent).
    for _ in 0..3 {
        assert!(!studio.apply_saved_scene_by_id("default-screen-only").await);
        assert_eq!(said(&mut notices), [fixed_picture_notice()]);
    }
    let answer = studio
        .apply_saved_scene("default-camera-only", None, ApplyOptions::default())
        .await;
    assert!(!answer.ok && !answer.superseded);
    assert_eq!(answer.message, Some(fixed_picture_notice().0));
    // A layout card, the orientation, the camera's shape and undo.
    assert!(!studio.apply_layout_preset("camera-only").await);
    assert!(!studio.switch_orientation(true).await);
    assert!(
        !studio
            .apply_layout_patch(
                json!({ "cameraShape": "circle" })
                    .as_object()
                    .unwrap()
                    .clone()
            )
            .await
    );
    assert!(!studio.undo_layout().await);
    assert!(
        studio.layout_undo_available(),
        "undo waits for the next take"
    );
    // The camera's look and background, which are stored before a commit.
    assert!(
        !studio
            .apply_camera_background(&json!({ "mode": "blur", "blurPct": 80 }))
            .await
    );
    assert!(
        !studio
            .apply_camera_look(None, json!({ "brightness": 0.2 }))
            .await
    );
    // The scene's background.
    assert!(studio.apply_working_background(None).await.is_err());
    assert_eq!(said(&mut notices), vec![fixed_picture_notice(); 8]);

    // A deck and the phone get the words, as they do for Hide screen.
    for intent in [
        json!({ "kind": "sceneApply", "sceneId": "default-screen-only" }),
        json!({ "kind": "sceneApply", "layoutPreset": "camera-only" }),
    ] {
        assert_eq!(
            press(&backend, &studio, intent).await,
            refused_ack(&fixed_picture_notice().0)
        );
    }
    let _ = said(&mut notices);

    // Screen Off, another screen, the camera: the pickers say it themselves.
    let screen = "Changing the screen isn't available on this recording. Stop and record again.";
    let camera = "Changing the camera isn't available on this recording. Stop and record again.";
    for (kind, device, words) in [
        (SourceKind::Capture, None, screen),
        (
            SourceKind::Capture,
            Some("window:screencapturekit:7"),
            screen,
        ),
        (SourceKind::Camera, None, camera),
    ] {
        assert_eq!(studio.source_switch_reason(kind).as_deref(), Some(words));
        assert_eq!(
            studio.select_source_device(kind, device).await,
            Err(words.to_string())
        );
        assert_eq!(
            said(&mut notices),
            [(words.to_string(), Some("source-switch-blocked".to_string()))]
        );
    }

    // Nothing was asked of the backend, stored or shown.
    assert_eq!(layout_commits(&backend).len(), commits);
    assert_eq!(
        backend.script.lock().unwrap().settings_sent.len(),
        written,
        "a refused change writes nothing"
    );
    let after = studio.snapshot();
    assert_eq!(after.scenes.on_stream_id, before.scenes.on_stream_id);
    assert_eq!(after.settings.capture_doc, before.settings.capture_doc);
    assert!(!after.scenes.transaction_pending);

    // Once it stopped, the same click lands.
    assert!(studio.stop().await);
    assert!(apply(&studio, "default-screen-only").await);
}

/// [`capture_config_with_camera`] at 4K and 60 fps, where a Mac's Clips ring
/// records the display through FFmpeg itself.
fn capture_config_4k60() -> Value {
    let mut config = capture_config_with_camera();
    config["video"] = json!({ "width": 3840, "height": 2160, "fps": 60, "bitrateKbps": 60000 });
    config
}

/// Such a ring keeps the picture it started with, so Camera only ends it and
/// starts another one. A clip saved then comes from the new ring, which never
/// had the screen.
#[tokio::test]
async fn a_clip_saved_after_camera_only_comes_from_a_ring_without_the_screen() {
    let (backend, studio, _) = clips_studio(capture_config_4k60()).await;
    studio.set_clips_own_capture(true);
    let ring = || {
        Ok(RecordingStatus {
            accepts_live_scene_edits: Some(false),
            ..ring_session()
        })
    };
    backend.with(|script| {
        script.start_answers = [ring(), ring()].into();
        script.stop_answers = [Ok(status(RecordingState::Idle, None))].into();
    });
    studio.clips_due().await;
    let save = async || {
        studio.mark_clip(None).await;
        let script = backend.script.lock().unwrap();
        script.clips_show.last().expect("a clip")["layoutPreset"].clone()
    };
    assert_eq!(save().await, "screen-camera");

    assert!(studio.apply_layout_preset("camera-only").await);
    settled(&studio).await;
    for _ in 0..40 {
        if backend.count("session.start") > 1 {
            break;
        }
        studio.clips_due().await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(save().await, "camera-only");
    assert_eq!(backend.count("session.stop"), 1, "the old ring ended");
    assert_eq!(backend.count("session.start"), 2, "one new ring");
}

/// With only Clips running the streamer is idle. The backend says the same
/// about the ring's picture (4K at 60 fps on a Mac), but nothing is refused:
/// the Preview follows, and the ring starts again with the new picture.
#[tokio::test]
async fn a_clips_ring_with_a_fixed_picture_refuses_nothing() {
    use videorc_app_core::studio::source_selection::SourceKind;
    let (backend, studio, _) = clips_studio(capture_config_4k60()).await;
    backend.with(|script| {
        script.start_answers = [Ok(RecordingStatus {
            accepts_live_scene_edits: Some(false),
            ..ring_session()
        })]
        .into();
    });
    studio.clips_due().await;
    let status = studio.snapshot().session.status;
    assert!(status.replay_only && status.accepts_live_scene_edits == Some(false));
    let mut notices = studio.notices();

    assert!(apply(&studio, "default-screen-only").await);
    assert!(studio.apply_layout_preset("camera-only").await);
    settled(&studio).await;
    assert!(studio.undo_layout().await);
    settled(&studio).await;
    assert!(
        studio
            .apply_camera_background(&json!({ "mode": "blur", "blurPct": 80 }))
            .await
    );
    settled(&studio).await;
    assert!(studio.apply_working_background(None).await.is_ok());
    settled(&studio).await;
    for kind in [SourceKind::Capture, SourceKind::Camera] {
        assert!(
            studio
                .source_switch_reason(kind)
                .is_none_or(|reason| !reason.contains("on this recording")),
            "{kind:?}"
        );
    }
    assert!(!said(&mut notices).contains(&fixed_picture_notice()));
}

/// Follow the app in front asks at every app change. It tells the streamer
/// once per recording that the picture can't follow.
#[tokio::test]
async fn follow_says_once_that_a_fixed_picture_cannot_follow() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    backend.with(|script| {
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")))
    });
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let mut notices = studio.notices();
    for _ in 0..3 {
        let answer = studio
            .apply_saved_scene(
                "default-screen-only",
                None,
                ApplyOptions {
                    origin_follow: true,
                    ..ApplyOptions::default()
                },
            )
            .await;
        assert!(!answer.ok);
    }
    assert_eq!(said(&mut notices), [fixed_picture_notice()]);
    assert!(layout_commits(&backend).is_empty());
}

/// A scene asked for while the recording starts waits for the start's
/// answer. When that says the picture is fixed, the scene is refused too.
#[tokio::test]
async fn a_switch_during_the_start_is_refused_once_the_picture_is_fixed() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.start_gate = Some(gate.clone());
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")));
    });
    let mut notices = studio.notices();
    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    while backend.count("session.start") == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let switching = tokio::spawn({
        let studio = studio.clone();
        async move {
            studio
                .apply_saved_scene("default-camera-only", None, ApplyOptions::default())
                .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    gate.add_permits(1);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    let answer = switching.await.unwrap();
    assert!(!answer.ok);
    assert_eq!(answer.message, Some(fixed_picture_notice().0));
    assert!(said(&mut notices).contains(&fixed_picture_notice()));
    assert!(layout_commits(&backend).is_empty());
}

/// The backend refuses too, for a change the Studio let through: the same
/// notice, never "Couldn't switch the scene. Try again."
#[tokio::test]
async fn the_backends_own_refusal_reads_the_same() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let mut notices = studio.notices();
    backend.with(|script| {
        for _ in 0..2 {
            script.apply_failures.push_back((
                RpcError::new(
                    "scene.layout.apply_live",
                    "scene-change-refused",
                    fixed_picture_notice().0,
                ),
                false,
            ));
        }
    });
    let on_stream = studio.snapshot().scenes.on_stream_id;
    assert!(!apply(&studio, "default-screen-only").await);
    let said = said(&mut notices);
    assert!(!said.is_empty());
    assert!(said.iter().all(|notice| *notice == fixed_picture_notice()));
    assert_eq!(studio.snapshot().scenes.on_stream_id, on_stream);
}

/// The preview feed's idle reload confirms with the mark of the snapshot it
/// was built from. A reload built just before a switch committed carries the
/// scene being left's setup: it saves nothing into the scene going on, idle
/// or recording (GPUI Bug 2: the switch back never completed because the
/// old window was saved into the new scene).
#[tokio::test]
async fn a_reload_from_before_a_switch_never_saves_into_the_new_scene() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    for (recording, from, to) in [
        (false, "default-screen-camera", "default-screen-only"),
        (true, "default-screen-only", "default-screen-camera"),
    ] {
        if recording {
            assert_eq!(studio.start_recording().await, StartOutcome::Started);
        }
        let before = studio.snapshot();
        assert_eq!(before.scenes.on_stream_id.as_deref(), Some(from));
        let stored_to = stored_scene(&backend, to).unwrap();

        assert!(apply(&studio, to).await);
        let after = studio.snapshot();
        assert_eq!(after.scenes.on_stream_id.as_deref(), Some(to));
        assert_ne!(after.scenes.reload_mark, before.scenes.reload_mark);

        // The reload from before the commit: its own mark, its own setup.
        assert!(
            !studio
                .note_preview_scene_reloaded(
                    before.scenes.reload_mark.clone(),
                    &before.settings.capture_doc["layout"],
                    &before.settings.capture_doc["sources"],
                )
                .await,
            "a reload the switch overtook confirms nothing (recording: {recording})"
        );
        let stored_after = stored_scene(&backend, to).unwrap();
        assert_eq!(
            (&stored_after["horizontal"], &stored_after["shows"]),
            (&stored_to["horizontal"], &stored_to["shows"]),
            "the scene going on keeps its own layout and screen (recording: {recording})"
        );
        assert_eq!(
            studio.snapshot().settings.capture_doc["layout"],
            after.settings.capture_doc["layout"]
        );

        // A reload from the new snapshot confirms with its pair.
        assert!(
            studio
                .note_preview_scene_reloaded(
                    after.scenes.reload_mark.clone(),
                    &after.settings.capture_doc["layout"],
                    &after.settings.capture_doc["sources"],
                )
                .await
        );
    }
}

#[tokio::test]
async fn a_camera_only_scene_keeps_the_running_screen_capture() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({"state": "live", "sourceId": "screen:screencapturekit:1"}),
        })
        .await;
    // Camera only shows no screen (a new profile's, D3): it keeps the
    // capture, and the commit says to retain it (D18).
    assert!(apply(&studio, "default-camera-only").await);
    let (method, params) = layout_commits(&backend).pop().unwrap();
    assert_eq!(method, "scene.layout.apply_preview");
    assert_eq!(params["layout"]["layoutPreset"], "camera-only");
    assert_eq!(params["retainScreen"], true);
    assert!(params.get("verticalLegScreen").is_none());
    assert_eq!(params["sources"]["screenId"], "screen:screencapturekit:1");
    // The kept capture is never saved as the scene's screen.
    assert_eq!(
        stored_scene(&backend, "default-camera-only").unwrap()["shows"]["kind"],
        "none"
    );
}

#[tokio::test]
async fn a_vertical_leg_that_draws_the_scenes_screen_asks_for_it() {
    let mut config = capture_config_with_twitch();
    config["streamEnabled"] = json!(true);
    config["streaming"]["targets"][0]["outputOrientation"] = json!("vertical");
    config["sources"] = capture_config_with_camera()["sources"].clone();
    let (backend, studio) = scenes_studio(config).await;
    // A scene that is Camera only in 16:9 and shows its screen in 9:16.
    let library = studio.snapshot().scenes.library.unwrap();
    let find = |id: &str| {
        library
            .scenes
            .iter()
            .find(|scene| scene.id == id)
            .unwrap()
            .clone()
    };
    let mut talk = find("default-camera-only");
    talk.id = "talk".to_string();
    talk.name = "Talk".to_string();
    talk.shows = find("default-screen-camera").shows;
    talk.vertical = find("default-screen-camera").vertical;
    assert!(
        videorc_app_core::scenes::v2::layout_shows_screen(&talk.vertical),
        "the 9:16 layout draws a screen"
    );
    assert!(
        studio
            .insert_scenes(&[talk], None, &Default::default())
            .await
    );
    assert_eq!(studio.start_recording().await, StartOutcome::Started);

    assert!(apply(&studio, "talk").await);
    let (method, params) = layout_commits(&backend).pop().unwrap();
    assert_eq!(method, "scene.layout.apply_live");
    assert_eq!(params["layout"]["layoutPreset"], "camera-only");
    assert_eq!(params["verticalLegScreen"], true);
    assert!(params.get("retainScreen").is_none());
    assert_eq!(params["sources"]["screenId"], "screen:screencapturekit:1");
}

#[tokio::test]
async fn a_screen_layout_on_a_scene_that_shows_none_is_refused() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut notices = studio.notices();
    assert!(apply(&studio, "default-camera-only").await);
    let commits = layout_commits(&backend).len();
    let _ = said(&mut notices);

    assert!(!studio.apply_layout_preset("screen-camera").await);
    assert_eq!(layout_commits(&backend).len(), commits);
    let name = stored_scene(&backend, "default-camera-only").unwrap()["name"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        said(&mut notices),
        [(
            no_screen_layout_reason(&name),
            Some("scene-layout-no-screen".to_string())
        )]
    );
    assert_eq!(
        studio.snapshot().settings.capture_doc["layout"]["layoutPreset"],
        "camera-only"
    );
}

#[tokio::test]
async fn a_layout_chosen_while_a_scene_is_on_saves_into_it() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert!(apply(&studio, "default-screen-only").await);
    assert_eq!(
        stored_scene(&backend, "default-screen-only").unwrap()["layouts"]["horizontal"]["layoutPreset"],
        "screen-only"
    );

    assert!(studio.apply_layout_preset("screen-camera").await);
    settled(&studio).await;
    let (method, params) = layout_commits(&backend).pop().unwrap();
    assert_eq!(method, "scene.layout.apply_preview");
    assert_eq!(params["layout"]["layoutPreset"], "screen-camera");
    // D11: the scene on stream took the layout; it stays on.
    let scene = stored_scene(&backend, "default-screen-only").unwrap();
    assert_eq!(
        scene["layouts"]["horizontal"]["layoutPreset"],
        "screen-camera"
    );
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
    // The other scene with that layout is untouched.
    assert_eq!(
        stored_scene(&backend, "default-screen-camera").unwrap()["layouts"]["horizontal"]["layoutPreset"],
        "screen-camera"
    );
    let working = stored_json(&backend, keys::WORKING_SCENE).unwrap();
    assert_eq!(working["sceneId"], "default-screen-only");
}

#[tokio::test]
async fn the_scene_on_stream_cant_be_deleted_while_recording() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut notices = studio.notices();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let _ = said(&mut notices);
    assert!(!studio.delete_scene("default-screen-camera").await);
    assert_eq!(
        said(&mut notices),
        [(
            "Switch to another scene first.".to_string(),
            Some("scene-delete-refused".to_string())
        )]
    );
    assert!(stored_scene(&backend, "default-screen-camera").is_some());
    assert!(layout_commits(&backend).is_empty());
}

#[tokio::test]
async fn deleting_the_scene_on_stream_off_air_switches_to_the_one_before_first() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert!(apply(&studio, "default-camera-only").await);
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "globalShortcuts",
                json!({"recordToggle": "Control+Alt+R", "scenes": {
                    "default-camera-only": "F9", "default-side-by-side": "F10"
                }}),
            );
        })
        .await
        .unwrap();

    assert!(studio.delete_scene("default-camera-only").await);
    // Part 3c: the delete waits for the switch's commit receipt, as
    // Electron's does; the Studio takes the commit after its proof.
    settled(&studio).await;
    // The scene before it went on first.
    let (_, params) = layout_commits(&backend).pop().unwrap();
    assert_eq!(params["layout"]["layoutPreset"], "screen-only");
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
    // Then it went, with its key.
    assert!(stored_scene(&backend, "default-camera-only").is_none());
    let stored = stored_json(&backend, keys::SCENES).unwrap();
    assert_eq!(stored["onStreamId"], "default-screen-only");
    let settings = stored_json(&backend, keys::SETTINGS).unwrap();
    assert_eq!(
        settings["globalShortcuts"],
        json!({"recordToggle": "Control+Alt+R", "scenes": {"default-side-by-side": "F10"}})
    );
    // The last scene always stays.
    for id in ["default-screen-camera", "default-side-by-side"] {
        assert!(studio.delete_scene(id).await);
    }
    assert!(!studio.delete_scene("default-screen-only").await);
}

#[tokio::test]
async fn a_screen_pick_changes_the_screen_of_the_scene_on_stream() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    // Idle: at once.
    assert!(
        studio
            .set_scene_on_stream_shows(SceneShows::TestPattern)
            .await
    );
    assert_eq!(
        stored_scene(&backend, "default-screen-camera").unwrap()["shows"]["kind"],
        "test-pattern"
    );

    // Recording: the session confirms the switch, and that saves it (D11).
    assert!(apply(&studio, "default-screen-only").await);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let other = SceneShows::Display {
        screen_id: "screen:screencapturekit:2".to_string(),
        screen_name: Some("Studio Display".to_string()),
        screen_uuid: None,
    };
    assert!(!studio.set_scene_on_stream_shows(other).await);
    assert_eq!(
        stored_scene(&backend, "default-screen-only").unwrap()["shows"]["screenId"],
        "screen:screencapturekit:1"
    );
    let mut confirmed = studio.snapshot().settings.capture_doc["sources"].clone();
    confirmed["screenId"] = json!("screen:screencapturekit:2");
    confirmed["screenName"] = json!("Studio Display");
    studio.note_session_sources_confirmed(confirmed).await;
    let shows = &stored_scene(&backend, "default-screen-only").unwrap()["shows"];
    assert_eq!(shows["screenId"], "screen:screencapturekit:2");
    assert_eq!(shows["screenName"], "Studio Display");
    assert_eq!(
        studio.snapshot().settings.capture_doc["sources"]["screenId"],
        "screen:screencapturekit:2"
    );
}

/// S1.6b part 5a (plan 231 D2): the Sources picker's idle Screen pick never
/// leaves the scene on stream: it is that scene's screen, and the capture's.
#[tokio::test]
async fn an_idle_screen_pick_is_the_screen_of_the_scene_on_stream() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "screen:screencapturekit:1".to_string(),
            "screen:screencapturekit:2".to_string(),
        ]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let on_stream = studio
        .snapshot()
        .scenes
        .on_stream_id
        .expect("a scene is on stream");
    assert_eq!(studio.source_switch_reason(SourceKind::Capture), None);
    studio
        .select_source_device(SourceKind::Capture, Some("screen:screencapturekit:2"))
        .await
        .expect("the pick lands");
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some(on_stream.as_str()),
        "the scene stays on stream"
    );
    assert_eq!(
        stored_scene(&backend, &on_stream).unwrap()["shows"]["screenId"],
        "screen:screencapturekit:2"
    );
    assert_eq!(
        snapshot.settings.capture_doc["sources"]["screenId"],
        "screen:screencapturekit:2"
    );
    // The camera, another kind, is left as it was.
    assert_eq!(
        snapshot.settings.capture_doc["sources"]["cameraId"],
        "camera:1"
    );
}

/// L6's smart-scenes out-of-sight step on c54b5bb6d: an idle pick of the
/// Fixture Alpha window landed in the scene, but the preview stayed on the
/// display it captured before, because the idle scene reload starts no
/// capture. As the renderer's `ensureNativePreviewScreen` does, the pick
/// starts the picked screen's or window's capture (with the exclusion
/// list); Off starts none.
#[tokio::test]
async fn an_idle_screen_pick_moves_the_screen_capture_to_the_pick() {
    const WINDOW: &str = "window:screencapturekit:7";
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "screen:screencapturekit:1".to_string(),
            "screen:screencapturekit:2".to_string(),
        ]);
        script.windows = vec![(WINDOW.to_string(), "Fixture Alpha".to_string())];
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(backend.count("preview.screen.start"), 0);

    // A display.
    studio
        .select_source_device(SourceKind::Capture, Some("screen:screencapturekit:2"))
        .await
        .expect("the pick lands");
    assert_eq!(backend.count("preview.screen.start"), 1);
    {
        let script = backend.script.lock().unwrap();
        let start = script.screen_starts.last().expect("the capture follows");
        assert_eq!(
            start.sources.screen_id.as_deref(),
            Some("screen:screencapturekit:2")
        );
        assert_eq!(start.sources.window_id, None);
        assert_eq!(start.protected_overlay_window_ids, vec![40]);
    }
    let last = studio.snapshot().capture_exclusion.last.expect("an answer");
    assert_eq!(last.reason, "screen-pick");

    // A window: the capture moves off the display to it.
    studio
        .select_source_device(SourceKind::Capture, Some(WINDOW))
        .await
        .expect("the pick lands");
    assert_eq!(backend.count("preview.screen.start"), 2);
    {
        let script = backend.script.lock().unwrap();
        let start = script.screen_starts.last().unwrap();
        assert_eq!(start.sources.window_id.as_deref(), Some(WINDOW));
        assert_eq!(start.sources.screen_id, None);
    }

    // Off, and a camera pick, start no screen capture.
    let _ = studio.select_source_device(SourceKind::Capture, None).await;
    let _ = studio
        .select_source_device(SourceKind::Camera, Some("camera:1"))
        .await;
    assert_eq!(backend.count("preview.screen.start"), 2);
}

/// Screen Off ends the capture itself, not only its place in the scene: it
/// used to run on until Videorc was restarted. On starts it again. A scene
/// that shows no screen keeps it (plan 231 D18).
#[tokio::test]
async fn an_idle_screen_off_ends_the_capture_and_on_starts_it_again() {
    use videorc_app_core::studio::source_selection::SourceKind;
    const SCREEN: &str = "screen:screencapturekit:1";
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec!["camera:1".to_string(), SCREEN.to_string()]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .select_source_device(SourceKind::Capture, Some(SCREEN))
        .await
        .expect("the pick lands");
    let started = backend.count("preview.screen.start");
    assert_eq!(backend.count("preview.screen.stop"), 0);

    studio
        .select_source_device(SourceKind::Capture, None)
        .await
        .expect("Off lands");
    assert_eq!(backend.count("preview.screen.stop"), 1);
    assert_eq!(backend.count("preview.screen.start"), started);

    studio
        .select_source_device(SourceKind::Capture, Some(SCREEN))
        .await
        .expect("On lands");
    assert_eq!(backend.count("preview.screen.stop"), 1);
    assert_eq!(backend.count("preview.screen.start"), started + 1);

    // Camera only keeps the running capture for the switch back.
    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("camera-only");
        })
        .await
        .expect("the layout lands");
    studio.start_scene_captures().await;
    assert_eq!(backend.count("preview.screen.stop"), 1);
}

/// The screen of [`scene`].
const SCENE_SCREEN: &str = "screen-fixture";

/// A Studio whose scene shows `screen:screencapturekit:1`, beside a second one.
async fn studio_with_a_screen(config: Value) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "screen:screencapturekit:1".to_string(),
            "screen:screencapturekit:2".to_string(),
        ]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    (backend, studio)
}

/// W162: a screen hidden in its scene has no capture: Hide ends it, nothing
/// brings it back while it is hidden, and Show starts the same screen again.
#[tokio::test]
async fn a_screen_its_scene_hides_has_no_capture_and_show_starts_the_same_one() {
    let (backend, studio) = studio_with_a_screen(capture_config_with_camera()).await;
    studio.start_scene_captures().await;
    assert_eq!(backend.count("preview.screen.start"), 1);
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({
                "state": "live", "sourceId": "screen:screencapturekit:1", "sourceKind": "screen"
            }),
        })
        .await;

    assert!(studio.set_source_visible(SCENE_SCREEN, false).await);
    assert_eq!(backend.count("preview.screen.stop"), 1);

    // The "live" from before the end, a launch, and a recording.
    studio.set_protected_overlay_window_ids(vec![40]).await;
    studio.start_scene_captures().await;
    assert_eq!(backend.count("preview.screen.start"), 1);

    let before_show = screen_calls(&backend).len();
    assert!(studio.set_source_visible(SCENE_SCREEN, true).await);
    // W133: once before the screen is in the scene, and once after, which
    // reuses the running capture. The Show ends nothing.
    assert_eq!(backend.count("preview.screen.start"), 3);
    assert_eq!(
        screen_calls(&backend)[before_show..],
        [
            "preview.screen.start",
            "scene.source.visibility.update",
            "preview.screen.start",
        ]
    );
    let script = backend.script.lock().unwrap();
    let shown = script.screen_starts.last().unwrap();
    assert_eq!(
        shown.sources.screen_id.as_deref(),
        Some("screen:screencapturekit:1")
    );
    assert_eq!(shown.protected_overlay_window_ids, vec![40]);
}

/// W162: launched with the screen hidden, neither the launch nor a recording
/// opens it; with separate files on, the Screen file still needs it, and a
/// change of the windows to leave out still reaches its capture.
#[tokio::test]
async fn a_hidden_screen_stays_closed_at_launch_and_through_a_recording() {
    for (separate_files, starts) in [(false, 0), (true, 2)] {
        let mut config = capture_config_with_camera();
        config["layout"] = json!({ "sourceVisibility": { "camera": true, "capture": false } });
        config["separateSourceRecordings"] =
            json!({ "enabled": separate_files, "keepCombined": true });
        let (backend, studio) = studio_with_a_screen(config).await;
        studio.start_scene_captures().await;
        assert_eq!(backend.count("preview.screen.start"), 0);
        assert_eq!(studio.start_recording().await, StartOutcome::Started);
        studio.set_protected_overlay_window_ids(vec![40]).await;
        assert_eq!(
            backend.count("preview.screen.start"),
            starts,
            "separate files: {separate_files}"
        );
    }
}

fn hidden_screen_config() -> Value {
    let mut config = capture_config_with_camera();
    config["layout"] = json!({ "sourceVisibility": { "camera": true, "capture": false } });
    config
}

/// The calls that open, end, ask for or show the screen, in order.
fn screen_calls(backend: &Scripted) -> Vec<String> {
    let mut calls = backend.calls();
    calls.retain(|call| {
        call.starts_with("preview.screen.") || call == "scene.source.visibility.update"
    });
    calls
}

/// W133: the scene shows the screen only once its capture has a picture, so
/// its place is never black in between.
#[tokio::test]
async fn show_waits_for_the_first_picture_before_the_scene_has_the_screen() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    backend.with(|script| script.screen_pictures_missing = 2);
    assert!(studio.set_source_visible(SCENE_SCREEN, true).await);
    assert_eq!(
        screen_calls(&backend),
        [
            "preview.screen.start",
            "preview.screen.status",
            "preview.screen.status",
            "scene.source.visibility.update",
            "preview.screen.start",
        ]
    );
}

/// W133: a window that stands still may never send a picture: the scene has
/// it after 2 seconds all the same.
#[tokio::test(start_paused = true)]
async fn show_does_not_wait_forever_for_a_picture() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    backend.with(|script| script.screen_pictures_missing = usize::MAX);
    let asked = tokio::time::Instant::now();
    assert!(studio.set_source_visible(SCENE_SCREEN, true).await);
    let waited = asked.elapsed();
    assert!(
        (2_000..2_500).contains(&waited.as_millis()),
        "waited {waited:?}"
    );
    assert_eq!(backend.count("scene.source.visibility.update"), 1);
}

/// W133: Hide pressed while a Show still opens the capture (a share dialog
/// can hold it for minutes) doesn't wait for it, and wins: the screen never
/// reaches the scene, and no capture is left.
#[tokio::test]
async fn a_hide_wins_over_a_show_that_still_opens_the_capture() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    let opened = Arc::new(tokio::sync::Notify::new());
    backend.with(|script| script.screen_start_waits = Some(opened.clone()));
    let showing = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, true).await }
    });
    until_count(&backend, "preview.screen.start", 1).await;
    assert_eq!(backend.count("scene.source.visibility.update"), 0);

    let hiding = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, false).await }
    });
    until_count(&backend, "preview.screen.stop", 1).await;
    opened.notify_one();
    assert!(!showing.await.unwrap(), "the Show gives way");
    assert!(hiding.await.unwrap());
    assert_eq!(backend.count("scene.source.visibility.update"), 1);
    assert_eq!(backend.count("preview.screen.start"), 1);
    assert_eq!(
        screen_calls(&backend).last().unwrap(),
        "preview.screen.stop",
        "what the start left behind ends too"
    );
}

/// W133: Show pressed while the Hide before it still ends the capture: that
/// stop comes before the new start, never after it.
#[tokio::test]
async fn a_show_right_after_a_hide_keeps_the_capture_it_opened() {
    let (backend, studio) = studio_with_a_screen(capture_config_with_camera()).await;
    let stopped = Arc::new(tokio::sync::Notify::new());
    backend.with(|script| script.screen_stop_waits = Some(stopped.clone()));
    let hiding = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, false).await }
    });
    until_count(&backend, "preview.screen.stop", 1).await;
    let showing = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, true).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(backend.count("preview.screen.start"), 0);
    stopped.notify_one();
    assert!(hiding.await.unwrap());
    assert!(showing.await.unwrap());
    assert_eq!(backend.count("preview.screen.stop"), 1);
    assert_eq!(
        screen_calls(&backend).last().unwrap(),
        "preview.screen.start"
    );
}

/// W133: Record pressed right after Show records the screen: the start waits
/// until the Show has it in the scene.
#[tokio::test]
async fn a_start_waits_for_a_show_that_still_opens_the_capture() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    let opened = Arc::new(tokio::sync::Notify::new());
    backend.with(|script| script.screen_start_waits = Some(opened.clone()));
    let showing = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, true).await }
    });
    until_count(&backend, "preview.screen.start", 1).await;
    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(backend.count("session.start"), 0, "waits for the Show");
    backend.with(|script| script.screen_start_waits = None);
    opened.notify_one();
    assert!(showing.await.unwrap());
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    let script = backend.script.lock().unwrap();
    let layout = serde_json::to_value(&script.started_with[0].layout).unwrap();
    assert_eq!(layout["sourceVisibility"]["capture"], json!(true));
}

/// W133: a capture that can't start is asked for once, so Linux brings its
/// share dialog back only once. The scene has the screen, as before, and the
/// Preview says what is wrong.
#[tokio::test]
async fn a_show_whose_capture_fails_asks_for_it_once() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    backend.with(|script| script.screen_start_fails = true);
    assert!(studio.set_source_visible(SCENE_SCREEN, true).await);
    assert_eq!(
        screen_calls(&backend),
        ["preview.screen.start", "scene.source.visibility.update"]
    );
}

/// A Show whose capture waits for an answer in the Linux share dialog.
async fn show_with_a_share_dialog_open() -> (
    Arc<Scripted>,
    Arc<Studio<Scripted>>,
    tokio::task::JoinHandle<bool>,
) {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    backend.with(|script| script.screen_state = Some(PreviewScreenState::Starting));
    let showing = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, true).await }
    });
    until_count(&backend, "preview.screen.status", 2).await;
    assert_eq!(backend.count("scene.source.visibility.update"), 0);
    (backend, studio, showing)
}

/// W133: the share dialog answered, or closed without a choice, which is not
/// asked again.
#[tokio::test]
async fn a_show_waits_for_the_share_dialog_and_asks_once() {
    for (answer, starts) in [
        (PreviewScreenState::Live, 2),
        (PreviewScreenState::Failed, 1),
    ] {
        let (backend, _studio, showing) = show_with_a_share_dialog_open().await;
        backend.with(|script| script.screen_state = Some(answer.clone()));
        assert!(showing.await.unwrap());
        assert_eq!(backend.count("scene.source.visibility.update"), 1);
        assert_eq!(backend.count("preview.screen.start"), starts, "{answer:?}");
    }
}

/// W133: Record never waits for the share dialog of a Show before it.
#[tokio::test]
async fn a_start_does_not_wait_for_the_share_dialog_of_a_show() {
    let (backend, studio, showing) = show_with_a_share_dialog_open().await;
    let started = tokio::time::timeout(std::time::Duration::from_secs(2), studio.start_recording())
        .await
        .expect("the start goes on");
    assert_eq!(started, StartOutcome::Started);
    assert!(showing.await.unwrap());
    let script = backend.script.lock().unwrap();
    let layout = serde_json::to_value(&script.started_with[0].layout).unwrap();
    assert_eq!(layout["sourceVisibility"]["capture"], json!(true));
}

/// W133: a Hide, or Screen Off, while the share dialog is open ends the Show
/// and its capture.
#[tokio::test]
async fn hide_and_screen_off_end_a_show_behind_the_share_dialog() {
    use videorc_app_core::studio::source_selection::SourceKind;
    for off in [false, true] {
        let (backend, studio, showing) = show_with_a_share_dialog_open().await;
        if off {
            studio
                .select_source_device(SourceKind::Capture, None)
                .await
                .expect("Off lands");
        } else {
            assert!(studio.set_source_visible(SCENE_SCREEN, false).await);
        }
        let shown = tokio::time::timeout(std::time::Duration::from_secs(2), showing)
            .await
            .expect("the Show ends")
            .unwrap();
        assert!(!shown, "off: {off}");
        assert_eq!(backend.count("preview.screen.start"), 1, "off: {off}");
        assert!(backend.count("preview.screen.stop") >= 1, "off: {off}");
        assert_eq!(
            backend.count("scene.source.visibility.update"),
            usize::from(!off)
        );
    }
}

/// W133: another scene while the share dialog is open ends the Show.
#[tokio::test]
async fn another_scene_ends_a_show_behind_the_share_dialog() {
    let (backend, studio, showing) = show_with_a_share_dialog_open().await;
    assert!(apply(&studio, "default-camera-only").await);
    let shown = tokio::time::timeout(std::time::Duration::from_secs(2), showing)
        .await
        .expect("the Show ends")
        .unwrap();
    assert!(!shown);
    assert_eq!(backend.count("scene.source.visibility.update"), 0);
}

/// W133: the same while the start itself is on its way, also when it answers
/// with a picture at once.
#[tokio::test]
async fn another_scene_ends_a_show_whose_start_is_on_its_way() {
    let (backend, studio) = studio_with_a_screen(hidden_screen_config()).await;
    let opened = Arc::new(tokio::sync::Notify::new());
    backend.with(|script| script.screen_start_waits = Some(opened.clone()));
    let showing = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, true).await }
    });
    until_count(&backend, "preview.screen.start", 1).await;
    assert!(apply(&studio, "default-camera-only").await);
    opened.notify_one();
    assert!(!showing.await.unwrap());
    assert_eq!(backend.count("scene.source.visibility.update"), 0);
}

/// W133: the screen shown or hidden while a Record still waits, which then
/// ends without a recording: its capture follows the scene.
#[tokio::test]
async fn a_start_that_ends_leaves_the_capture_the_scene_asks_for() {
    for show in [true, false] {
        let config = if show {
            hidden_screen_config()
        } else {
            capture_config_with_camera()
        };
        let (backend, studio) = studio_with_a_screen(config).await;
        backend.with(|script| script.last_session_finishing = true);
        let starting = tokio::spawn({
            let studio = studio.clone();
            async move { studio.start_recording().await }
        });
        eventually("Record shows it is starting", || {
            studio.snapshot().session.status.state == RecordingState::Starting
        })
        .await;
        assert!(studio.set_source_visible(SCENE_SCREEN, show).await);
        assert_eq!(screen_calls(&backend), ["scene.source.visibility.update"]);
        studio.request_stop(StopOrigin::Button).await;
        assert_eq!(starting.await.unwrap(), StartOutcome::Cancelled);
        assert_eq!(
            screen_calls(&backend).last().unwrap(),
            if show {
                "preview.screen.start"
            } else {
                "preview.screen.stop"
            }
        );
    }
}

/// W162: Record pressed while a Hide is on its way starts with the screen
/// hidden, and a Show pressed once the start is sent changes nothing.
#[tokio::test]
async fn a_start_records_the_hide_before_it_and_refuses_the_show_after_it() {
    let (backend, studio) = studio_with_a_screen(capture_config_with_camera()).await;
    let hide_gate = Arc::new(Semaphore::new(0));
    let start_gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.visibility_gate = Some(hide_gate.clone());
        script.start_gate = Some(start_gate.clone());
    });
    let hiding = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_source_visible(SCENE_SCREEN, false).await }
    });
    until_count(&backend, "scene.source.visibility.update", 1).await;
    let starting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(studio.snapshot().session.start_pending);
    assert_eq!(backend.count("session.start"), 0, "waits for the Hide");

    hide_gate.add_permits(1);
    assert!(hiding.await.unwrap());
    until_count(&backend, "session.start", 1).await;
    let mut notices = studio.notices();
    assert!(!studio.set_source_visible(SCENE_SCREEN, true).await);
    assert_eq!(backend.count("scene.source.visibility.update"), 1);
    assert!(notices.try_recv().is_ok(), "says that it is locked");

    start_gate.add_permits(1);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert_eq!(backend.count("preview.screen.start"), 0);
    let script = backend.script.lock().unwrap();
    let layout = serde_json::to_value(&script.started_with[0].layout).unwrap();
    assert_eq!(layout["sourceVisibility"]["capture"], json!(false));
}

/// W162: a screen that went away while it was hidden stays hidden: Show never
/// puts the one standing in for it on the picture.
#[tokio::test]
async fn show_never_starts_a_screen_that_stands_in_for_the_hidden_one() {
    let mut config = capture_config_with_camera();
    config["layout"] = json!({ "sourceVisibility": { "camera": true, "capture": false } });
    config["sources"]["screenId"] = json!("screen:screencapturekit:2");
    config["sources"]["wantedScreenId"] = json!("screen:screencapturekit:9");
    config["sources"]["wantedScreenName"] = json!("Desk display");
    let (backend, studio) = studio_with_a_screen(config).await;
    let mut notices = studio.notices();
    assert!(!studio.set_source_visible(SCENE_SCREEN, true).await);
    assert_eq!(backend.count("preview.screen.start"), 0);
    let said: Vec<_> = std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|command| command.notice().cloned())
        .map(|notice| (notice.title, notice.description))
        .collect();
    assert_eq!(
        said,
        [(
            "Couldn't show the screen".to_string(),
            Some("Your screen isn't connected. Reconnect it or choose another.".to_string())
        )]
    );
}

/// Waits for the `count`th `method` call.
async fn until_count(backend: &Scripted, method: &str, count: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while backend.count(method) < count {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{method} was not called {count} time(s)"));
}

/// The backend's word that the capture ended comes a moment after Off. A
/// window hidden in that moment (Notes, the Blind spots outline) must not
/// restart the capture from the old "live" status. Camera only still takes it.
#[tokio::test]
async fn a_window_hidden_right_after_screen_off_restarts_no_capture() {
    use videorc_app_core::studio::source_selection::SourceKind;
    const SCREEN: &str = "screen:screencapturekit:1";
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec!["camera:1".to_string(), SCREEN.to_string()]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .select_source_device(SourceKind::Capture, Some(SCREEN))
        .await
        .expect("the pick lands");
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({"state": "live", "sourceKind": "screen", "sourceId": SCREEN}),
        })
        .await;
    // Camera only keeps its capture, and that one takes the list.
    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("camera-only");
        })
        .await
        .expect("the layout lands");
    let starts = backend.count("preview.screen.start");
    studio.set_protected_overlay_window_ids(vec![40]).await;
    assert_eq!(backend.count("preview.screen.start"), starts + 1);

    // Off, and no word from the backend yet.
    studio
        .select_source_device(SourceKind::Capture, None)
        .await
        .expect("Off lands");
    assert_eq!(backend.count("preview.screen.stop"), 1);
    studio.set_protected_overlay_window_ids(vec![40, 41]).await;
    assert_eq!(backend.count("preview.screen.start"), starts + 1);

    // On again: the start carries the newest list.
    studio
        .select_source_device(SourceKind::Capture, Some(SCREEN))
        .await
        .expect("On lands");
    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("screen-camera");
        })
        .await
        .expect("the layout lands");
    studio.start_scene_captures().await;
    let script = backend.script.lock().unwrap();
    let last = script.screen_starts.last().expect("a start");
    assert_eq!(last.protected_overlay_window_ids, vec![40, 41]);
}

/// Off, then On at once, while the first start still hangs: On's start waits
/// until Off's stop is answered, so the late stop never ends the capture On
/// (or a Record right after it) just started.
#[tokio::test]
async fn a_late_stop_never_ends_the_capture_on_started() {
    use videorc_app_core::studio::source_selection::SourceKind;
    const SCREEN: &str = "screen:screencapturekit:1";
    let backend = Scripted::new();
    let (start, stop) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    backend.with(|script| {
        script.device_ids = Some(vec!["camera:1".to_string(), SCREEN.to_string()]);
        script.screen_start_waits = Some(start.clone());
        script.screen_stop_waits = Some(stop.clone());
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let pick = |device: Option<&'static str>| {
        let studio = studio.clone();
        tokio::spawn(async move {
            studio
                .select_source_device(SourceKind::Capture, device)
                .await
        })
    };
    let first = pick(Some(SCREEN));
    until_count(&backend, "preview.screen.start", 1).await;
    let off = pick(None);
    until_count(&backend, "preview.screen.stop", 1).await;
    let on = pick(Some(SCREEN));
    backend.with(|script| script.screen_start_waits = None);
    start.notify_one();
    first.await.unwrap().expect("the first pick lands");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        backend.count("preview.screen.start"),
        1,
        "On waits for the stop"
    );
    backend.with(|script| script.screen_stop_waits = None);
    stop.notify_one();
    off.await.unwrap().expect("Off lands");
    on.await.unwrap().expect("On lands");
    let last = backend
        .calls()
        .into_iter()
        .rfind(|call| call.starts_with("preview.screen."));
    assert_eq!(last.as_deref(), Some("preview.screen.start"));
    assert_eq!(backend.count("preview.screen.stop"), 1);
}

/// A recording owns its captures: an idle pick or refresh that ran late, or
/// waited behind another start, neither starts nor ends one then.
#[tokio::test]
async fn a_running_recording_keeps_its_screen_capture_to_itself() {
    const SCREEN: &str = "screen:screencapturekit:1";
    for off in [false, true] {
        let backend = Scripted::new();
        backend.with(|script| {
            script.device_ids = Some(vec!["camera:1".to_string(), SCREEN.to_string()]);
            let mut config = capture_config_with_camera();
            config["sources"]["screenId"] = json!(SCREEN);
            script.settings.insert(
                keys::CAPTURE_CONFIG.to_string(),
                Value::String(config.to_string()),
            );
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert_eq!(studio.start_recording().await, StartOutcome::Started);
        if off {
            studio
                .update_capture_config(|config| {
                    config["sources"]["captureOff"] = json!(true);
                    config["sources"]["screenId"] = Value::Null;
                })
                .await
                .expect("Off lands");
        }
        let starts = backend.count("preview.screen.start");
        studio.start_scene_captures().await;
        assert_eq!(backend.count("preview.screen.start"), starts, "off: {off}");
        assert_eq!(backend.count("preview.screen.stop"), 0, "off: {off}");
    }
}

/// Off while the capture is still starting (a share dialog can keep it there
/// for as long as nobody answers) does not wait for that start.
#[tokio::test]
async fn screen_off_does_not_wait_for_a_start_that_hangs() {
    use videorc_app_core::studio::source_selection::SourceKind;
    const SCREEN: &str = "screen:screencapturekit:1";
    let backend = Scripted::new();
    let release = Arc::new(tokio::sync::Notify::new());
    backend.with(|script| {
        script.device_ids = Some(vec!["camera:1".to_string(), SCREEN.to_string()]);
        script.screen_start_waits = Some(release.clone());
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let picking = {
        let studio = studio.clone();
        tokio::spawn(async move {
            studio
                .select_source_device(SourceKind::Capture, Some(SCREEN))
                .await
        })
    };
    until_count(&backend, "preview.screen.start", 1).await;
    let turning_off = {
        let studio = studio.clone();
        tokio::spawn(async move { studio.select_source_device(SourceKind::Capture, None).await })
    };
    until_count(&backend, "preview.screen.stop", 1).await;
    release.notify_one();
    picking.await.unwrap().expect("the pick lands");
    turning_off.await.unwrap().expect("Off lands");
    // Whatever the start left behind is off too.
    assert!(backend.count("preview.screen.stop") >= 1);
    assert_eq!(backend.count("preview.screen.start"), 1);
}

/// The idle reload only commits the scene. The camera's capture must follow
/// the pick too, just as Electron's ensureNativePreviewCamera does.
#[tokio::test]
async fn an_idle_camera_pick_moves_the_camera_capture_to_the_pick() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "camera:2".to_string(),
            "screen:screencapturekit:1".to_string(),
        ]);
        let mut config = capture_config_with_camera();
        config["layout"] = json!({"layoutPreset": "camera-only"});
        config["video"] = json!({"width": 1280, "height": 720, "fps": 30});
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(backend.count("preview.camera.start"), 0);

    studio
        .select_source_device(SourceKind::Camera, Some("camera:2"))
        .await
        .expect("the camera pick lands");
    assert_eq!(backend.count("preview.camera.start"), 1);
    {
        let script = backend.script.lock().unwrap();
        let (_, params) = script.camera_requests.last().unwrap();
        assert_eq!(params["sources"]["cameraId"], "camera:2");
        assert_eq!(params["layout"]["layoutPreset"], "camera-only");
        assert_eq!(params["video"]["width"], 1280);
        assert_eq!(params["video"]["height"], 720);
        assert_eq!(params["video"]["fps"], 30);
    }
    assert_eq!(
        studio.telemetry_now().preview_camera.unwrap()["cameraId"],
        "camera:2"
    );

    studio
        .select_source_device(SourceKind::Camera, None)
        .await
        .expect("Off lands");
    assert_eq!(backend.count("preview.camera.stop"), 1);
    assert_eq!(
        studio.telemetry_now().preview_camera.unwrap()["state"],
        "idle"
    );

    studio
        .select_source_device(SourceKind::Capture, Some("screen:screencapturekit:1"))
        .await
        .expect("the screen pick lands");
    studio
        .select_source_device(SourceKind::Microphone, None)
        .await
        .unwrap();
    assert_eq!(backend.script.lock().unwrap().camera_requests.len(), 2);
}

#[tokio::test]
async fn an_idle_camera_pick_respects_screen_only_and_unavailable_cameras() {
    let mut config = capture_config_with_camera();
    config["layout"] = json!({"layoutPreset": "screen-only"});
    let (backend, studio) = scenes_studio(config).await;
    studio
        .select_source_device(SourceKind::Camera, Some("camera:1"))
        .await
        .unwrap();
    assert_eq!(backend.count("preview.camera.start"), 0);
    assert_eq!(backend.count("preview.camera.stop"), 0);

    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("camera-only");
        })
        .await
        .unwrap();
    studio
        .switch_source_device_live(
            SourceKind::Camera,
            json!({
                "cameraId": "camera:missing", "cameraName": "Missing", "cameraOff": false
            }),
        )
        .await
        .unwrap();
    assert_eq!(backend.count("preview.camera.start"), 0);

    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.camera.status".to_string(),
            payload: json!({"state": "disconnected", "cameraId": "camera:1"}),
        })
        .await;
    studio
        .select_source_device(SourceKind::Camera, Some("camera:1"))
        .await
        .unwrap();
    assert_eq!(backend.count("preview.camera.start"), 0);
}

/// S1.6b part 5b: the Studio's Sources mirror is the Camera row (plan 231
/// D8: no Screen row, no Hide screen) with Open Sources at its end (plan
/// 235 D4), and the Sources page's Screen item names the scene on stream.
#[tokio::test]
async fn the_sources_views_read_the_camera_row_and_the_scene_on_stream() {
    use videorc_app_core::studio::sources_page::{
        PermissionInputs, SourcesPageInput, sources_page_view,
    };
    use videorc_app_core::studio::sources_section::{SourcesExtras, SourcesSectionView};
    let (_backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let snapshot = studio.snapshot();
    let telemetry = studio.telemetry_now();

    let mirror =
        SourcesSectionView::from_snapshot(&snapshot, &telemetry, &SourcesExtras::default());
    assert_eq!(mirror.group_label, "Sources");
    assert_eq!(mirror.camera.row.picker.label, "camera:1");
    assert_eq!(mirror.camera.row.disabled_reason, None);
    assert_eq!(mirror.camera.open_label, "Open Sources");
    let background = mirror.camera.background.expect("a camera has a Background");
    assert_eq!(background.value_label, "Off");
    assert!(!background.is_effect);
    assert_eq!(mirror.camera.system_effect, None);
    assert_eq!(mirror.camera.background_stage, None);

    let page = sources_page_view(&SourcesPageInput {
        snapshot: &snapshot,
        telemetry: &telemetry,
        permissions: PermissionInputs {
            platform: "darwin",
            target_name: "Videorc",
            ..PermissionInputs::default()
        },
        development: false,
        refreshing: false,
    });
    let scene = page.screen.scene.expect("the scene on stream is named");
    assert!(scene.shows_screen, "{scene:?}");
    assert!(scene.line.starts_with("Shown by “"), "{}", scene.line);
    assert_eq!(scene.open_label, "Open Scenes");
    assert!(page.camera.low_light.is_none(), "no answer, no switch");
    assert!(page.alerts.is_empty());
}

/// S1.6b part 5c: the Microphone row's mute goes through
/// `requestRemoteMicrophoneMute` (idle: at once), says "Muted", and says
/// "Muted for takeover" with when it ends while a takeover holds the voice
/// (#1601). The section has no title, only its name and its focus.
#[tokio::test]
async fn the_microphone_row_says_muted_and_muted_for_takeover() {
    use std::time::Instant;
    use videorc_app_core::studio::audio_levels::MicLevels;
    use videorc_app_core::studio::audio_section::{AudioInputs, AudioSectionView};
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::SCREEN_TAKEOVER_MUTE_OWNERSHIP.to_string(),
            Value::String(r#"{"priorMicrophoneMuted":false}"#.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let section = |inputs: AudioInputs| {
        AudioSectionView::from_snapshot(
            &studio.snapshot(),
            &MicLevels::default(),
            Instant::now(),
            inputs,
        )
    };
    let idle = section(AudioInputs::default());
    assert_eq!(idle.label, "Audio");
    assert_eq!(idle.focus, "studio-audio");
    assert!(!idle.microphone.muted);
    assert_eq!(idle.microphone.mute_chip, None);

    assert!(studio.request_microphone_mute(true).await, "idle: at once");
    let muted = section(AudioInputs::default());
    assert!(muted.microphone.muted);
    assert_eq!(muted.microphone.mute_chip, Some("Muted"));
    assert_eq!(muted.microphone.takeover_hint, None);

    // The takeover muted a live microphone: the row says so until it ends.
    let held = section(AudioInputs {
        takeover_active: true,
        room_open: false,
    });
    // Smoke 2026-12-20: the short chip, so "Microphone" fits; the hint
    // line names the takeover.
    assert_eq!(held.microphone.mute_chip, Some("Muted"));
    assert_eq!(
        held.microphone.takeover_hint,
        Some("Your microphone comes back on when the takeover ends.")
    );
}

// S1.6b part 5d: the live audio sync (plan 069) and the mute saved first.

/// The capture config's audio as the store holds it.
fn stored_audio(backend: &Scripted) -> Value {
    let stored = backend
        .script
        .lock()
        .unwrap()
        .settings
        .get(keys::CAPTURE_CONFIG)
        .cloned()
        .expect("the capture config is stored");
    let config = match stored {
        Value::String(text) => serde_json::from_str(&text).expect("stored as JSON text"),
        other => other,
    };
    config["audio"].clone()
}

/// A recording the Studio started (`s1`), so the live sync holds what its
/// start sent. Its drive runs: the drive alone drains the live sync's queue
/// (review of #1862). The events reach the Studio through `handle_event`;
/// the drive's own channel stays open, and quiet, for the test.
async fn recording_studio(backend: &Arc<Scripted>) -> Arc<Studio<Scripted>> {
    let studio = new_studio(backend);
    let (keep_open, events) = broadcast::channel::<BackendEvent>(16);
    tokio::spawn({
        let studio = studio.clone();
        async move {
            let _keep_open = keep_open;
            studio.drive(events).await;
        }
    });
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(
        backend.count("audio.processing.update"),
        0,
        "an untouched start sends the session nothing"
    );
    studio
}

/// `requestRemoteMicrophoneMute` during a recording: the mute is in the
/// capture config (and the store) before the session answers, then the
/// call answers once the session applied it.
#[tokio::test]
async fn a_mute_during_a_recording_is_saved_before_the_session_answers() {
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.audio_gate = Some(gate.clone());
        script.audio_answers.push_back(None);
    });
    let studio = recording_studio(&backend).await;

    let muting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.request_microphone_mute(true).await }
    });
    eventually("the mute is on its way to the session", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);
    assert_eq!(stored_audio(&backend)["microphoneMuted"], json!(true));
    assert!(!muting.is_finished(), "the session has not answered");
    assert_eq!(
        studio.snapshot().system_audio.applied_microphone_muted,
        Some(false),
        "the session still holds what its start sent"
    );

    gate.add_permits(1);
    assert!(muting.await.unwrap(), "the session applied it");
    assert_eq!(
        studio.snapshot().system_audio.applied_microphone_muted,
        Some(true)
    );
    let sent = backend.script.lock().unwrap().audio_updates.clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].session_id, "s1");
    assert!(sent[0].microphone_muted);
    assert_eq!(
        sent[0].system_audio_enabled, None,
        "the session holds the start's System audio"
    );
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);
    // The toggle reads what the session holds: muted, so it unmutes.
    backend.with(|script| script.audio_answers.push_back(None));
    gate.add_permits(1);
    assert!(
        studio
            .set_microphone_muted(videorc_app_core::studio::MicrophoneMode::Toggle)
            .await
    );
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);
}

/// A Gain drag while one update is in flight: the session gets only the
/// newest value after it.
#[tokio::test]
async fn gain_changes_while_one_update_is_in_flight_send_only_the_newest() {
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.audio_gate = Some(gate.clone());
        script.audio_answers.extend([None, None]);
    });
    let studio = recording_studio(&backend).await;

    let first = tokio::spawn({
        let studio = studio.clone();
        async move { studio.set_microphone_gain(3.0).await }
    });
    eventually("the first update is in flight", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    studio.set_microphone_gain(6.0).await;
    studio.set_microphone_gain(9.0).await;
    assert_eq!(
        backend.count("audio.processing.update"),
        1,
        "one request in flight"
    );
    assert_eq!(
        studio.snapshot().settings.capture.audio.microphone_gain_db,
        9.0
    );

    gate.add_permits(2);
    first.await.unwrap();
    // The drive sends the newest once the first settles.
    eventually("the newest gain follows", || {
        backend.count("audio.processing.update") == 2
    })
    .await;
    let gains: Vec<f32> = backend
        .script
        .lock()
        .unwrap()
        .audio_updates
        .iter()
        .map(|update| update.microphone_gain_db)
        .collect();
    assert_eq!(gains, [3.0_f32, 9.0]);
    assert!(!studio.snapshot().system_audio.live_controls_disabled);
}

/// A capture without live audio controls: the controls go back to what the
/// session last accepted, stay pinned there for the session, and say why.
#[tokio::test]
async fn an_unavailable_live_control_restores_and_disables_the_controls() {
    use videorc_app_core::studio::live_audio::copy;
    let backend = Scripted::new();
    backend.with(|script| {
        script
            .audio_answers
            .push_back(Some("live-audio-control-unavailable"));
    });
    let studio = recording_studio(&backend).await;

    studio.set_microphone_gain(6.0).await;
    // The drive sends it and settles the refusal; the rollback is stored.
    eventually("the refusal rolls the controls back", || {
        studio.snapshot().system_audio.live_controls_disabled
            && stored_audio(&backend)["microphoneGainDb"].as_f64() == Some(0.0)
    })
    .await;
    assert_eq!(backend.count("audio.processing.update"), 1);
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.settings.capture.audio.microphone_gain_db, 0.0);
    assert_eq!(
        stored_audio(&backend)["microphoneGainDb"].as_f64(),
        Some(0.0)
    );
    assert!(snapshot.system_audio.live_controls_disabled);
    assert_eq!(
        snapshot.last_error.as_deref(),
        Some(copy::CONTROLS_UNAVAILABLE)
    );

    // Pinned for the session: a later edit goes back at once, unsent, and
    // a mute that would change it is refused.
    studio.set_microphone_gain(3.0).await;
    assert_eq!(
        studio.snapshot().settings.capture.audio.microphone_gain_db,
        0.0
    );
    assert!(!studio.request_microphone_mute(true).await);
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);
    assert_eq!(backend.count("audio.processing.update"), 1);
}

/// A mute whose caller goes away while its request is in flight (a closed
/// window, a cancelled task) strands nothing: the drive owns the request,
/// settles it, and sends the next change after it, never two at once
/// (review of #1862).
#[tokio::test]
async fn a_dropped_control_strands_nothing_on_the_live_queue() {
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.audio_gate = Some(gate.clone());
        script.audio_answers.extend([None, None]);
    });
    let studio = recording_studio(&backend).await;

    let muting = tokio::spawn({
        let studio = studio.clone();
        async move { studio.request_microphone_mute(true).await }
    });
    eventually("the mute is in flight", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    muting.abort();
    let _ = muting.await;

    // The next change waits behind the dropped caller's request.
    studio.set_microphone_gain(6.0).await;
    assert_eq!(
        backend.count("audio.processing.update"),
        1,
        "one request in flight"
    );
    gate.add_permits(2);
    eventually("the gain follows the settled mute", || {
        backend.count("audio.processing.update") == 2
    })
    .await;
    eventually("the session holds the mute", || {
        studio.snapshot().system_audio.applied_microphone_muted == Some(true)
    })
    .await;
    let sent = backend.script.lock().unwrap().audio_updates.clone();
    assert!(sent[1].microphone_muted);
    assert_eq!(sent[1].microphone_gain_db, 6.0);
}

/// A writer other than the controls (a saved scene's System audio, through
/// `update_capture_config`) reaches a running session too, as Electron's
/// sync effect hears every `captureConfig.audio` change (review of #1862).
#[tokio::test]
async fn a_capture_config_write_reaches_the_running_session() {
    let backend = Scripted::new();
    backend.with(|script| script.audio_answers.push_back(None));
    let studio = recording_studio(&backend).await;

    let on = !studio
        .snapshot()
        .settings
        .capture
        .audio
        .system_audio_enabled;
    studio
        .update_capture_config(|config| {
            videorc_app_core::studio::capture_config::set_path(
                config,
                &["audio", "systemAudioEnabled"],
                Some(json!(on)),
            );
        })
        .await
        .unwrap();
    eventually("the session is told", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    let sent = backend.script.lock().unwrap().audio_updates.clone();
    assert_eq!(sent[0].session_id, "s1");
    assert_eq!(sent[0].system_audio_enabled, Some(on));
}

/// A connected Studio whose drive runs, for recordings it did not start (a
/// smoke's `session.start` on the backend), heard through their status.
async fn driven_studio(backend: &Arc<Scripted>) -> Arc<Studio<Scripted>> {
    let studio = new_studio(backend);
    let (keep_open, events) = broadcast::channel::<BackendEvent>(16);
    tokio::spawn({
        let studio = studio.clone();
        async move {
            let _keep_open = keep_open;
            studio.drive(events).await;
        }
    });
    studio.handle_event(ready()).await;
    studio
}

/// The backend says `session_id` records (the Studio adopts it), or that
/// nothing does (its sync ends).
async fn recording_status_is(studio: &Studio<Scripted>, session_id: Option<&str>) {
    let state = if session_id.is_some() {
        RecordingState::Recording
    } else {
        RecordingState::Idle
    };
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            state, session_id,
        ))))
        .await;
}

/// Without the hold, the adopted session gets the capture config's audio:
/// the update `smoke:rnnoise` must keep from repairing its startup probe.
#[tokio::test]
async fn an_adopted_recording_hears_the_capture_configs_audio() {
    let backend = Scripted::new();
    backend.with(|script| script.audio_answers.push_back(None));
    let studio = driven_studio(&backend).await;
    recording_status_is(&studio, Some("s9")).await;
    eventually("the sync tells the adopted session", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    assert_eq!(
        backend.script.lock().unwrap().audio_updates[0].session_id,
        "s9"
    );
}

/// The hold keeps that request and every later one: the session hears
/// nothing from the app until it ends, and the hold reports what it kept.
/// The stuck queue is that session's only: the next session's sync starts
/// fresh, under a fresh hold and after the hold is off.
#[cfg(debug_assertions)]
#[tokio::test]
async fn the_rnnoise_smokes_hold_keeps_the_syncs_requests_from_the_session() {
    let backend = Scripted::new();
    let studio = driven_studio(&backend).await;
    studio.hold_live_audio(true);
    recording_status_is(&studio, Some("s9")).await;
    eventually("the hold keeps the adopted session's update", || {
        studio.live_audio_hold().1.len() == 1
    })
    .await;
    let (held, kept) = studio.live_audio_hold();
    assert!(held);
    assert_eq!(kept[0].session_id, "s9");

    // A later control change waits behind the kept request.
    studio.set_microphone_gain(6.0).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(backend.count("audio.processing.update"), 0);
    assert_eq!(studio.live_audio_hold().1.len(), 1);

    // Releasing never resends what was kept; a fresh hold starts empty.
    studio.hold_live_audio(false);
    assert_eq!(studio.live_audio_hold(), (false, Vec::new()));
    studio.hold_live_audio(true);
    assert_eq!(studio.live_audio_hold(), (true, Vec::new()));
    assert_eq!(backend.count("audio.processing.update"), 0);

    // s9 ends; s10 starts under the fresh hold: its sync drains again, and
    // the hold keeps its request (s9's stuck one never blocks it).
    recording_status_is(&studio, None).await;
    recording_status_is(&studio, Some("s10")).await;
    eventually("the fresh hold keeps the next session's update", || {
        studio.live_audio_hold().1.len() == 1
    })
    .await;
    assert_eq!(studio.live_audio_hold().1[0].session_id, "s10");
    assert_eq!(backend.count("audio.processing.update"), 0);

    // s10 ends; with the hold off, s11 hears the capture config's audio.
    recording_status_is(&studio, None).await;
    studio.hold_live_audio(false);
    backend.with(|script| script.audio_answers.push_back(None));
    recording_status_is(&studio, Some("s11")).await;
    eventually("the next session is told once the hold is off", || {
        backend.count("audio.processing.update") == 1
    })
    .await;
    let sent = backend.script.lock().unwrap().audio_updates.clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].session_id, "s11");
    assert_eq!(sent[0].microphone_gain_db, 6.0, "the gain set during s9");
}

// S1.6b part 3c: the start races (#1643), apply-after-proof and the failure
// reconciliation, the switch's progress (#1275), the manual-apply
// listeners.

/// Waits until `check` holds on the Studio (or the fake).
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("never: {what}");
}

fn listed_name(studio: &Studio<Scripted>, id: &str) -> String {
    studio
        .snapshot()
        .scenes
        .scenes
        .iter()
        .find(|scene| scene.id == id)
        .unwrap()
        .name
        .clone()
}

fn started_preset(backend: &Scripted, index: usize) -> Value {
    let started = &backend.script.lock().unwrap().started_with[index];
    serde_json::to_value(&started.layout).unwrap()["layoutPreset"].clone()
}

#[tokio::test]
async fn a_start_waits_for_the_switch_awaiting_its_proof_and_starts_with_its_scene() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));

    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-camera-only").await })
    };
    eventually("the switch is pending", || {
        studio.snapshot().scenes.pending_scene_id.as_deref() == Some("default-camera-only")
    })
    .await;
    let starting = {
        let studio = studio.clone();
        tokio::spawn(async move { studio.start_recording().await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        backend.count("session.start"),
        0,
        "the start waits for the switch's proof"
    );

    gate.add_permits(8);
    assert!(switching.await.unwrap());
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    // It started with the scene the switch left, never the one it left.
    assert_eq!(started_preset(&backend, 0), "camera-only");
    assert_eq!(layout_commits(&backend)[0].0, "scene.layout.apply_preview");
}

#[tokio::test]
async fn a_switch_dropped_before_its_receipt_never_holds_a_start() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));

    // A dropped GPUI task or a deck ack's timeout drops the switch's future
    // while its request is out.
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-camera-only").await })
    };
    eventually("the switch is pending", || {
        studio.snapshot().scenes.pending_scene_id.as_deref() == Some("default-camera-only")
    })
    .await;
    switching.abort();
    assert!(switching.await.unwrap_err().is_cancelled());

    // Its `finally` ran: nothing waits for its proof, and the progress went.
    let snapshot = studio.snapshot();
    assert!(!snapshot.scenes.transaction_pending);
    assert_eq!(snapshot.scenes.pending_scene_id, None);
    let started = tokio::time::timeout(std::time::Duration::from_secs(2), studio.start_recording())
        .await
        .expect("the start never waits for a dropped switch");
    assert_eq!(started, StartOutcome::Started);
    gate.add_permits(8);
}

#[tokio::test]
async fn a_switch_asked_for_during_a_start_waits_and_goes_to_the_session() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));

    let starting = {
        let studio = studio.clone();
        tokio::spawn(async move { studio.start_recording().await })
    };
    eventually("session.start is sent", || {
        backend.count("session.start") == 1
    })
    .await;
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-screen-only").await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        layout_commits(&backend).is_empty(),
        "the switch waits for the start's answer"
    );
    assert!(!studio.snapshot().scenes.transaction_pending);

    gate.add_permits(1);
    assert_eq!(starting.await.unwrap(), StartOutcome::Started);
    assert!(switching.await.unwrap());
    // The start carried the scene as it was; the switch is a change to the
    // session it started.
    assert_eq!(started_preset(&backend, 0), "screen-camera");
    let commits = layout_commits(&backend);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].0, "scene.layout.apply_live");
    assert_eq!(commits[0].1["layout"]["layoutPreset"], "screen-only");
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
}

// --- S1.6a part 6c: the Clips ring on the Studio, and #1640's ring half ---

use videorc_app_core::desktop::permissions::{MediaAccessSnapshot, MediaAccessStatus};
use videorc_protocol::ReplayParams;

/// `replay.status` before the ring ever ran.
fn ring_off() -> Value {
    json!({"state": "off", "seconds": 60, "bufferedSeconds": 0.0})
}

/// The buffer-only session's status, as `session.start` answers it.
fn ring_session() -> RecordingStatus {
    RecordingStatus {
        replay_only: true,
        ..status(RecordingState::Recording, Some("ring"))
    }
}

/// A launched Studio over `config` whose backend answers `replay.status`,
/// with a chosen recordings folder and the app's capability issuer; the
/// grants given and the previews the app's own (so nothing waits). Returns
/// the capability the folder's starts carry.
async fn clips_studio(config: Value) -> (Arc<Scripted>, Arc<Studio<Scripted>>, String) {
    let backend = Scripted::new();
    let folder = std::env::temp_dir();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
        script.settings.insert(
            keys::RECORDINGS_FOLDER.to_string(),
            Value::String(
                json!({"path": folder.display().to_string(), "displayName": "Recordings"})
                    .to_string(),
            ),
        );
        script.replay_status = Some(ring_off());
        script.start_answers.push_back(Ok(ring_session()));
    });
    let studio = new_studio(&backend);
    let authorize: videorc_app_core::studio::OutputAuthorizer =
        Arc::new(|path: std::path::PathBuf| {
            Box::pin(async move { Ok::<String, String>(format!("cap:{}", path.display())) })
                as std::pin::Pin<
                    Box<dyn std::future::Future<Output = Result<String, String>> + Send>,
                >
        });
    studio.set_output_authorizer(authorize);
    studio.set_clips_auto_preview(false);
    studio.set_clips_media_access(Some(MediaAccessSnapshot {
        camera: MediaAccessStatus::Granted,
        microphone: MediaAccessStatus::Granted,
        screen: MediaAccessStatus::Granted,
    }));
    studio.handle_event(ready()).await;
    assert!(studio.snapshot().scenes.loaded);
    (backend, studio, format!("cap:{}", folder.display()))
}

#[tokio::test]
async fn the_launch_arms_the_ring_and_starts_a_buffer_only_session_with_the_scene() {
    let (backend, studio, capability) = clips_studio(capture_config_with_camera()).await;
    assert_eq!(
        backend.script.lock().unwrap().clips_calls[0].0,
        "replay.status"
    );
    let clips = studio.snapshot().clips;
    assert!(clips.armed && clips.on, "the switch is on by default");
    assert!(studio.clips_due_at().is_some(), "the arming passes");

    studio.clips_due().await;
    assert_eq!(backend.count("session.start"), 1);
    let script = backend.script.lock().unwrap();
    let started = &script.started_with[0];
    assert!(!started.output.record_enabled && !started.output.stream_enabled);
    assert!(started.streaming.is_none() && started.captions.is_none());
    assert_eq!(
        started.replay,
        Some(ReplayParams {
            seconds: 60,
            auto: true
        }),
        "the minute, as the default nobody chose"
    );
    assert_eq!(
        serde_json::to_value(&started.layout).unwrap()["layoutPreset"],
        "screen-camera",
        "the scene on stream"
    );
    assert_eq!(started.sources.camera_id.as_deref(), Some("camera:1"));
    assert_eq!(
        script.started_into[0].as_deref(),
        Some(capability.as_str()),
        "the folder's capability rides the ring's start"
    );
    drop(script);
    assert!(studio.snapshot().session.status.replay_only);
}

/// The ring must ride the replacement session, as Electron's
/// buildStartSessionParams does; omitting replay turns Clips off at Record.
#[tokio::test]
async fn the_armed_clips_ring_rides_record_and_live_session_starts() {
    for intent in [
        SessionStartIntent {
            record: true,
            stream: false,
        },
        SessionStartIntent {
            record: false,
            stream: true,
        },
        SessionStartIntent {
            record: true,
            stream: true,
        },
    ] {
        for (explicit, seconds) in [(false, None), (true, Some(12))] {
            let mut config = capture_config_with_twitch();
            config["sources"] = capture_config_with_camera()["sources"].clone();
            config["replayBuffer"] = json!({"enabled": true, "explicit": explicit});
            let (backend, studio, _) = clips_studio(config).await;
            studio.set_clips_for_run(true, seconds);
            studio.clips_due().await;
            assert!(studio.snapshot().session.status.replay_only);

            assert_eq!(studio.start(intent, None).await, StartOutcome::Started);
            let script = backend.script.lock().unwrap();
            assert_eq!(script.started_with.len(), 2);
            let started = &script.started_with[1];
            assert_eq!(started.output.record_enabled, intent.record);
            assert_eq!(started.output.stream_enabled, intent.stream);
            assert_eq!(
                started.replay,
                Some(ReplayParams {
                    seconds: seconds.unwrap_or(60),
                    auto: !explicit,
                })
            );
            drop(script);
            assert!(studio.snapshot().clips.armed);
            assert!(!studio.snapshot().session.status.replay_only);
        }
    }
}

#[tokio::test]
async fn a_disarmed_clips_ring_does_not_attach_to_record_even_with_the_saved_switch_on() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    studio.clips_due().await;
    studio.set_clips_for_run(false, None);
    assert!(studio.snapshot().clips.on);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert!(
        backend.script.lock().unwrap().started_with[1]
            .replay
            .is_none()
    );
}

/// Owner report 2026-11-26: the ring's start sent no scene, so the backend
/// rebuilt one from the capture config with no background, and every ring
/// start (at launch, after each Stop) took a live background and its stage
/// margin off the Preview. It carries the committed scene with the working
/// background, as a Record start does and Electron's ring did.
#[tokio::test]
async fn the_ring_starts_with_the_working_background() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    let background = json!({
        "assetId": "live-silk-satin",
        "managedAssetPath": "videorc-asset://background/live-silk-satin.webp",
        "fit": "fill",
        "scale": 100,
        "offsetX": 0,
        "offsetY": 0,
        "blurPx": 0,
        "dimPercent": 0,
        "saturationPercent": 100,
        "vignettePercent": 0,
        "visibilityPercent": 20,
        "live": {"id": "silk", "look": "satin", "motion": "calm"}
    });
    assert!(studio.set_working_background(Some(&background)).await);
    // The ring waits for the background's transaction and its proof (#1640).
    settled(&studio).await;
    for _ in 0..40 {
        if backend.count("session.start") > 0 {
            break;
        }
        studio.clips_due().await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(backend.count("session.start"), 1);
    let script = backend.script.lock().unwrap();
    let started = &script.started_with[0];
    assert!(started.replay.is_some(), "the ring's buffer-only start");
    let scene = started
        .scene
        .as_ref()
        .expect("the ring's start carries the scene");
    let sent = scene
        .background
        .as_ref()
        .expect("with the working background");
    assert_eq!(sent.asset_id, "live-silk-satin");
    assert_eq!(sent.visibility_percent, 20.0);
    assert!(sent.live.is_some(), "the live background rides along");
}

/// Laptop report 2026-12-10: at launch the idle commit landed before the
/// working camera, the ring started with that committed scene ("camera
/// layers: none" with the camera selected and live), and the camera stayed
/// out of the picture until a scene switch: the idle reloads that would
/// bring it are refused while the ring runs. The ring reloads the scene
/// first and sends the new commit, which holds the camera.
#[tokio::test]
async fn the_ring_reloads_a_committed_scene_that_left_out_its_camera() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    let background = json!({
        "assetId": "live-silk-satin",
        "managedAssetPath": "videorc-asset://background/live-silk-satin.webp",
        "fit": "fill",
        "scale": 100,
        "offsetX": 0,
        "offsetY": 0,
        "blurPx": 0,
        "dimPercent": 0,
        "saturationPercent": 100,
        "vignettePercent": 0,
        "visibilityPercent": 20
    });
    // The reload's commit: the fixture's screen, the selected camera and the
    // working background.
    let mut reloaded = serde_json::to_value(scene()).unwrap();
    let mut camera = reloaded["sources"][0].clone();
    camera["id"] = json!("source:camera");
    camera["name"] = json!("Camera");
    camera["kind"] = json!("camera");
    camera["deviceId"] = json!("camera:1");
    reloaded["sources"].as_array_mut().unwrap().push(camera);
    reloaded["background"] = background.clone();
    backend.with(|script| {
        script.scene_load = Some(json!({"sceneRevision": 99, "scene": reloaded}));
    });
    assert!(studio.set_working_background(Some(&background)).await);
    settled(&studio).await;
    // The committed copy has the screen only (the fixture's scene).
    let committed = studio.snapshot().sources.scene.expect("a committed scene");
    assert!(
        committed
            .sources
            .iter()
            .all(|source| source.kind != SceneSourceKind::Camera),
        "the stale commit holds no camera"
    );
    for _ in 0..40 {
        if backend.count("session.start") > 0 {
            break;
        }
        studio.clips_due().await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(backend.count("session.start"), 1);
    let script = backend.script.lock().unwrap();
    assert!(
        !script.scene_loads.is_empty(),
        "the stale scene is reloaded before the ring starts"
    );
    let sent = script.started_with[0]
        .scene
        .as_ref()
        .expect("the ring's start carries the scene");
    assert!(
        sent.sources
            .iter()
            .any(|source| source.kind == SceneSourceKind::Camera
                && source.device_id.as_deref() == Some("camera:1")),
        "the ring starts with the selected camera"
    );
    assert!(
        sent.background.is_some(),
        "and keeps the working background"
    );
}

/// A Studio with a screen, the camera off and a working background, whose
/// backend was ended and came back: the bootstrap read the new backend's
/// default scene (no source), and the event of the scene the Preview
/// committed since is still queued behind the bootstrap's later reads.
async fn restarted_studio_with_a_stale_scene() -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let mut config = capture_config_with_camera();
    config["sources"] = json!({
        "cameraOff": true,
        "screenId": "screen:screencapturekit:1", "screenName": "screen:screencapturekit:1"
    });
    let (backend, studio, _) = clips_studio(config).await;
    let background = json!({
        "assetId": "live-silk-satin",
        "managedAssetPath": "videorc-asset://background/live-silk-satin.webp",
        "fit": "fill",
        "scale": 100,
        "offsetX": 0,
        "offsetY": 0,
        "blurPx": 0,
        "dimPercent": 0,
        "saturationPercent": 100,
        "vignettePercent": 0,
        "visibilityPercent": 20
    });
    let mut committed = serde_json::to_value(scene()).unwrap();
    committed["sources"][0]["deviceId"] = json!("screen:screencapturekit:1");
    committed["background"] = background.clone();
    assert!(studio.set_working_background(Some(&background)).await);
    settled(&studio).await;

    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "the backend ended".to_string(),
        })
        .await;
    backend.with(|script| {
        script.scene_never_committed = true;
        script.scene_load = Some(json!({"sceneRevision": 99, "scene": committed}));
        script.scene_loads.clear();
        script.started_with.clear();
    });
    studio.handle_event(ready()).await;
    assert!(
        studio
            .snapshot()
            .sources
            .scene
            .is_some_and(|scene| scene.sources.is_empty()),
        "the Studio holds the new backend's default scene"
    );
    (backend, studio)
}

fn assert_starts_with_the_screen(started: &StartSessionParams) {
    let sent = started.scene.as_ref().expect("the start carries the scene");
    assert!(
        sent.sources
            .iter()
            .any(|source| source.device_id.as_deref() == Some("screen:screencapturekit:1")),
        "the start's scene holds the selected screen: {:?}",
        sent.sources
    );
    assert!(sent.background.is_some(), "and the working background");
}

/// Issue #3322 (0.39.12 on a Windows PC): after a backend restart the Clips
/// ring started with the new backend's default scene, so the Preview and the
/// ring's minute showed the background without the screen until a scene
/// switch or a Record.
#[tokio::test]
async fn after_a_backend_restart_the_ring_starts_with_the_screen() {
    let (backend, studio) = restarted_studio_with_a_stale_scene().await;
    studio.clips_due().await;
    let script = backend.script.lock().unwrap();
    assert_eq!(script.started_with.len(), 1, "the ring starts");
    assert!(script.started_with[0].replay.is_some());
    assert_starts_with_the_screen(&script.started_with[0]);
}

/// The same stale copy with Record pressed before the queued scene event.
#[tokio::test]
async fn after_a_backend_restart_a_record_starts_with_the_screen() {
    let (backend, studio) = restarted_studio_with_a_stale_scene().await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let script = backend.script.lock().unwrap();
    assert_eq!(script.started_with.len(), 1);
    assert!(script.started_with[0].output.record_enabled);
    assert_starts_with_the_screen(&script.started_with[0]);
}

/// L6's preview-check-invisible on c54b5bb6d: with no screen preview
/// started at idle, the backend refused the ring three times ("the screen
/// preview source(s) produced no frames") and the ring gave up. The ring's
/// start starts the screen's capture first, as a Record does. The scene
/// holds a screen and a camera: the backend's scene commit starts the camera
/// (`start_missing_sources`), as for a Record, and both starts carry it.
#[tokio::test]
async fn the_rings_start_starts_the_screens_capture_before_the_session() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    studio.clips_due().await;
    let calls = backend.calls();
    let screen = calls
        .iter()
        .position(|call| call == "preview.screen.start")
        .expect("the ring's start starts the screen's capture");
    let start = calls
        .iter()
        .position(|call| call == "session.start")
        .expect("the ring starts");
    assert!(screen < start, "the capture first: {calls:?}");
    let script = backend.script.lock().unwrap();
    let capture = &script.screen_starts[0];
    assert_eq!(capture.sources, script.started_with[0].sources);
    assert_eq!(capture.video, script.started_with[0].output.video);
    assert_eq!(
        capture.sources.screen_id.as_deref(),
        Some("screen:screencapturekit:1")
    );
    assert_eq!(
        capture.sources.camera_id.as_deref(),
        Some("camera:1"),
        "screen and camera"
    );
}

#[tokio::test]
async fn the_ring_waits_for_a_switch_awaiting_its_proof_and_starts_with_its_scene() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));

    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-camera-only").await })
    };
    eventually("the switch is pending", || {
        studio.snapshot().scenes.pending_scene_id.as_deref() == Some("default-camera-only")
    })
    .await;
    studio.clips_due().await;
    assert_eq!(
        backend.count("session.start"),
        0,
        "the ring waits for the switch's proof"
    );

    gate.add_permits(8);
    assert!(switching.await.unwrap());
    assert!(
        studio.clips_due_at().is_some(),
        "the proof's end passes the ring again"
    );
    studio.clips_due().await;
    assert_eq!(backend.count("session.start"), 1);
    // It started with the scene the switch went to, never the one it left.
    assert_eq!(started_preset(&backend, 0), "camera-only");
    assert_eq!(layout_commits(&backend)[0].0, "scene.layout.apply_preview");
}

#[tokio::test]
async fn a_switch_asked_for_during_the_rings_start_waits_and_goes_to_its_session() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.start_gate = Some(gate.clone()));

    let passing = {
        let studio = studio.clone();
        tokio::spawn(async move { studio.clips_due().await })
    };
    eventually("the ring's session.start is sent", || {
        backend.count("session.start") == 1
    })
    .await;
    let switching = {
        let studio = studio.clone();
        tokio::spawn(async move { apply(&studio, "default-screen-only").await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        layout_commits(&backend).is_empty(),
        "the switch waits for the ring's start"
    );
    assert!(!studio.snapshot().scenes.transaction_pending);

    gate.add_permits(1);
    passing.await.unwrap();
    assert!(switching.await.unwrap());
    // The ring started with the scene as it was; the switch is a change to
    // the session it started.
    assert_eq!(started_preset(&backend, 0), "screen-camera");
    let commits = layout_commits(&backend);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].0, "scene.layout.apply_live");
    assert_eq!(commits[0].1["layout"]["layoutPreset"], "screen-only");
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
}

#[tokio::test]
async fn a_superseded_commit_never_reaches_the_controls_and_the_progress_says_so() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| script.apply_gate = Some(gate.clone()));
    let first = listed_name(&studio, "default-screen-only");
    let second = listed_name(&studio, "default-camera-only");

    let a = {
        let studio = studio.clone();
        tokio::spawn(async move {
            studio
                .apply_saved_scene("default-screen-only", None, ApplyOptions::default())
                .await
        })
    };
    let starting = |studio: &Studio<Scripted>, id: &str| {
        let scenes = studio.snapshot().scenes;
        scenes.pending_scene_id.as_deref() == Some(id)
            && scenes.switch_progress.is_some_and(|progress| {
                progress.phase
                    == videorc_app_core::scenes::switch_progress::SceneSwitchPhase::Starting
            })
    };
    eventually("A is starting", || starting(&studio, "default-screen-only")).await;
    let scenes = studio.snapshot().scenes;
    let progress = scenes.switch_progress.clone().unwrap();
    assert_eq!(progress.target, first, "a saved scene's name");
    assert_eq!(progress.replaced, None);
    assert!(progress.shows_screen && !progress.shows_camera);
    // Not shown in its first moment; shown once 1.5 s have passed.
    assert_eq!(scenes.progress_line(progress.started_at_ms, None), None);
    assert_eq!(
        scenes.progress_line_at(),
        Some(progress.started_at_ms + 1_500)
    );
    let line = scenes
        .progress_line(progress.started_at_ms + 1_500, None)
        .unwrap();
    assert_eq!(
        line.title,
        format!("{first} · Waiting for the screen's first frame…")
    );
    assert_eq!(line.detail, None);

    let b = {
        let studio = studio.clone();
        tokio::spawn(async move {
            studio
                .apply_saved_scene("default-camera-only", None, ApplyOptions::default())
                .await
        })
    };
    eventually("B is starting", || starting(&studio, "default-camera-only")).await;
    let scenes = studio.snapshot().scenes;
    let progress = scenes.switch_progress.clone().unwrap();
    assert_eq!(progress.target, second);
    assert_eq!(progress.replaced.as_deref(), Some(first.as_str()));
    assert!(progress.shows_camera, "Camera only waits on the camera");
    // A takeover shows at once.
    let line = scenes.progress_line(progress.started_at_ms, None).unwrap();
    assert_eq!(
        line.title,
        format!("{second} · Waiting for the camera's first frame…")
    );
    assert_eq!(
        line.detail,
        Some(format!("Replaces the switch to {first}."))
    );

    // A commits first, but B was asked for since: A's receipt is true, and
    // its state never reaches the controls.
    gate.add_permits(1);
    eventually("A committed", || layout_commits(&backend).len() == 1).await;
    assert!(a.await.unwrap().ok);
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.settings.capture_doc["layout"]["layoutPreset"],
        "screen-camera"
    );
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-screen-camera")
    );
    assert!(snapshot.scenes.transaction_pending, "B still runs");

    gate.add_permits(8);
    assert!(b.await.unwrap().ok);
    settled(&studio).await;
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.settings.capture_doc["layout"]["layoutPreset"],
        "camera-only"
    );
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-camera-only")
    );
    // The finally: the pending state and the progress go.
    assert!(snapshot.scenes.switch_progress.is_none());
    assert!(snapshot.scenes.pending_layout.is_none());
}

#[tokio::test]
async fn a_failed_switch_reconciles_to_the_backends_truth_or_the_last_commit() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut notices = studio.notices();
    assert!(apply(&studio, "default-screen-only").await);
    let _ = said(&mut notices);
    let outcome_unknown = || {
        RpcError::new(
            "scene.layout.apply_preview",
            "request-outcome-unknown",
            "Videorc's engine connection closed before it answered.",
        )
    };

    // No backend truth (scene.get unanswered): the last commit stays, and
    // the failure is said.
    backend.with(|script| script.apply_failures.push_back((outcome_unknown(), false)));
    assert!(!studio.apply_layout_preset("screen-camera").await);
    settled(&studio).await;
    assert_eq!(
        studio.snapshot().settings.capture_doc["layout"]["layoutPreset"],
        "screen-only"
    );
    assert!(!said(&mut notices).is_empty(), "the failure is said");

    // A stable backend truth that is not the requested scene: the Studio
    // takes it, and the failure is still said. It is no edit of the scene
    // on stream.
    backend.with(|script| {
        script.apply_failures.push_back((outcome_unknown(), false));
        script.scene_get =
            Some(json!({"id": "program", "name": "Program", "sources": [], "outputs": []}));
        script.backend_layout = Some(json!({"layoutPreset": "side-by-side"}));
    });
    assert!(!studio.apply_layout_preset("screen-camera").await);
    settled(&studio).await;
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.settings.capture_doc["layout"]["layoutPreset"],
        "side-by-side"
    );
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
    assert_eq!(
        stored_scene(&backend, "default-screen-only").unwrap()["layouts"]["horizontal"]["layoutPreset"],
        "screen-only"
    );
    assert!(!said(&mut notices).is_empty());

    // The answer was lost but the backend shows the requested scene at a
    // newer revision: it counts as committed, and nothing is said.
    backend.with(|script| script.apply_failures.push_back((outcome_unknown(), true)));
    assert!(studio.apply_layout_preset("screen-camera").await);
    settled(&studio).await;
    assert_eq!(
        studio.snapshot().settings.capture_doc["layout"]["layoutPreset"],
        "screen-camera"
    );
    assert!(said(&mut notices).is_empty());

    // A failure that never reached the backend's scene is never success,
    // whatever the backend shows.
    backend.with(|script| {
        script.apply_failures.push_back((
            RpcError::new("scene.layout.apply_preview", "scene-commit-failed", "no"),
            true,
        ))
    });
    assert!(!studio.apply_layout_preset("side-by-side").await);
    settled(&studio).await;
    assert!(!said(&mut notices).is_empty());
}

#[tokio::test]
async fn every_apply_but_the_followers_is_heard_by_the_manual_apply_listeners() {
    let (_backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut heard = studio.manual_scene_applies();
    assert!(apply(&studio, "default-screen-only").await);
    assert_eq!(heard.try_recv().unwrap(), "default-screen-only");

    assert!(
        studio
            .apply_saved_scene(
                "default-camera-only",
                None,
                ApplyOptions {
                    origin_follow: true,
                    ..ApplyOptions::default()
                },
            )
            .await
            .ok
    );
    settled(&studio).await;
    assert!(heard.try_recv().is_err(), "the follower's own apply");
}

#[tokio::test]
async fn the_scene_on_stream_is_modified_by_a_look_it_has_not_taken() {
    let (_backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert!(apply(&studio, "default-screen-only").await);
    assert!(!studio.snapshot().scenes.saved_scene_modified);
    // A layout written without a transaction (no D11 save into the scene).
    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("side-by-side");
        })
        .await
        .unwrap();
    assert!(studio.snapshot().scenes.saved_scene_modified);
    // Another screen is not part of it (D18).
    studio
        .update_capture_config(|config| {
            config["layout"]["layoutPreset"] = json!("screen-only");
            config["sources"]["screenId"] = json!("screen:screencapturekit:2");
        })
        .await
        .unwrap();
    assert!(!studio.snapshot().scenes.saved_scene_modified);
}

// --- S1.6b part 4a: the camera's background (plan 258) ---

#[tokio::test]
async fn a_background_pick_is_the_cameras_and_every_commit_carries_it() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    // The D4 migration settled at launch: no scene keys, nothing moved.
    let settings = stored_json(&backend, keys::SETTINGS).unwrap();
    assert_eq!(settings["cameraBackgroundMigration"], 1);
    assert!(settings.get("cameraBackgrounds").is_none());

    let blur = json!({"mode": "blur", "blurPct": 70, "edges": "balanced"});
    assert!(studio.apply_camera_background(&blur).await);
    settled(&studio).await;
    let settings = stored_json(&backend, keys::SETTINGS).unwrap();
    assert_eq!(
        videorc_app_core::studio::camera_background::normalize_camera_background(
            settings["cameraBackgrounds"].get("camera:1")
        ),
        Some(blur.clone())
    );
    assert_eq!(settings["cameraBackgroundMigration"], 1);
    let commits = layout_commits(&backend);
    let (_, params) = commits.last().expect("the pick commits");
    assert_eq!(params["layout"]["cameraBackground"], blur);
    // Never stored on the capture config.
    let stored = stored_json(&backend, keys::CAPTURE_CONFIG).unwrap();
    assert!(stored["layout"].get("cameraBackground").is_none());
    // A scene switch afterwards carries it too.
    assert!(apply(&studio, "default-screen-only").await);
    let commits = layout_commits(&backend);
    assert_eq!(
        commits.last().unwrap().1["layout"]["cameraBackground"],
        blur
    );
    // Off leaves it off the wire.
    let off = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
    assert!(studio.apply_camera_background(&off).await);
    settled(&studio).await;
    let commits = layout_commits(&backend);
    assert!(
        commits.last().unwrap().1["layout"]
            .get("cameraBackground")
            .is_none()
    );
}

/// The backend keeps the effect of a camera whose id changed until it hears
/// Off, so there Off is said out loud, in every commit.
#[tokio::test]
async fn a_camera_with_two_ids_says_off_out_loud() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    let mut list = devices(&["camera:1", "screen:screencapturekit:1"]);
    list.devices[0].alternate_id = Some("camera:0".to_string());
    studio
        .handle_event(BackendEvent::DevicesChanged(Box::new(list)))
        .await;
    settled(&studio).await;

    let off = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
    assert!(studio.apply_camera_background(&off).await);
    settled(&studio).await;
    let sent = |backend: &Scripted| {
        layout_commits(backend).last().unwrap().1["layout"]["cameraBackground"].clone()
    };
    assert_eq!(sent(&backend), off);
    assert!(apply(&studio, "default-screen-only").await);
    assert_eq!(sent(&backend), off);
    let stored = stored_json(&backend, keys::CAPTURE_CONFIG).unwrap();
    assert!(stored["layout"].get("cameraBackground").is_none());
}

/// Off saved while nothing went to the backend: the next Preview reload and
/// the next start say it, for a camera with two ids only.
#[tokio::test]
async fn a_start_says_an_off_no_change_has_told() {
    let off = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
    for other_id in [None, Some("camera:0".to_string())] {
        let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
        let mut list = devices(&["camera:1", "screen:screencapturekit:1"]);
        list.devices[0].alternate_id = other_id.clone();
        studio
            .handle_event(BackendEvent::DevicesChanged(Box::new(list)))
            .await;
        settled(&studio).await;
        studio
            .update_studio_settings(|settings| {
                let mut saved = off.clone();
                saved["coversIds"] = json!(["camera:1", "camera:0"]);
                settings.set("cameraBackgrounds", json!({ "camera:1": saved }));
            })
            .await
            .unwrap();
        let said = |layout: &videorc_protocol::LayoutSettings| {
            let layout = serde_json::to_value(layout).unwrap();
            layout["cameraBackground"]["mode"] == "off"
        };
        let reload = videorc_app_core::studio::preview_scene::preview_scene_request(
            &studio.snapshot(),
            false,
        )
        .expect("an idle Preview reloads");
        assert_eq!(said(&reload.layout), other_id.is_some(), "the reload");
        studio.start_recording().await;
        let started = backend.script.lock().unwrap().started_with.clone();
        let start = started.last().expect("a start");
        assert_eq!(said(&start.layout), other_id.is_some(), "the start");
    }
}

/// The streamer's camera has a blur, and an identical one is plugged in: the
/// camera is listed under another id, which has an old Off. Every way out of
/// the app goes on with the blur, in both directions.
#[tokio::test]
async fn a_twin_plugged_in_never_uncovers_the_main_camera() {
    let blur = json!({"mode": "blur", "blurPct": 60, "edges": "balanced"});
    let old_off = json!({"mode": "off", "blurPct": 70, "edges": "balanced"});
    let legacy = "camera:windows-dshow:5553422043616d657261";
    let twin = "camera:windows-dshow:5553422043616d657261~1111111111111111";
    for (saved, now) in [(legacy, twin), (twin, legacy)] {
        let (backend, studio) = scenes_studio(json!({
            "recordEnabled": true,
            "layout": {"layoutPreset": "camera-only"},
            "sources": {"cameraId": saved, "cameraName": saved},
        }))
        .await;
        studio
            .handle_event(BackendEvent::DevicesChanged(Box::new(devices(&[saved]))))
            .await;
        settled(&studio).await;
        studio
            .update_studio_settings(|settings| {
                settings.set("cameraBackgrounds", json!({ saved: blur, now: old_off }));
            })
            .await
            .unwrap();
        let mut list = devices(&[now, "camera:another"]);
        list.devices[0].alternate_id = Some(saved.to_string());
        studio
            .handle_event(BackendEvent::DevicesChanged(Box::new(list)))
            .await;
        settled(&studio).await;

        let snapshot = studio.snapshot();
        assert_eq!(snapshot.settings.capture_doc["sources"]["cameraId"], now);
        let blurred = |layout: &videorc_protocol::LayoutSettings| {
            serde_json::to_value(layout).unwrap()["cameraBackground"]["mode"] == "blur"
        };
        let reload =
            videorc_app_core::studio::preview_scene::preview_scene_request(&snapshot, false)
                .expect("an idle Preview reloads");
        assert!(blurred(&reload.layout), "the reload, {saved}");
        studio.start_recording().await;
        let started = backend.script.lock().unwrap().started_with.clone();
        assert!(blurred(&started.last().expect("a start").layout), "{saved}");
    }
}

#[tokio::test]
async fn no_camera_no_background_pick() {
    let (_backend, studio) = scenes_studio(json!({"recordEnabled": true})).await;
    assert!(
        !studio
            .apply_camera_background(&json!({"mode": "blur"}))
            .await
    );
}

// --- S1.6a part 6b: where recordings go ----------------------------------

async fn stop_to_idle(studio: &Studio<Scripted>) {
    studio.request_stop(StopOrigin::Button).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s1"),
        ))))
        .await;
}

/// P3-D1: a chosen folder is a plain path in the store; every start
/// carries its capability from the app's issuer. A folder the issuer
/// refuses isn't available, a folder that is gone is refused by name, and
/// neither sends `session.start`; Use default goes back to the backend's
/// default folder. The facts land in the snapshot when a page reads them.
#[tokio::test]
async fn a_chosen_folder_rides_each_start_as_a_capability() {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use videorc_app_core::studio::OutputAuthorizer;
    use videorc_app_core::studio::recordings_folder::{StoredFolder, copy};

    let dir = tempfile::tempdir().unwrap();
    let takes = dir.path().join("Takes");
    std::fs::create_dir(&takes).unwrap();

    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();

    // The default folder: nothing rides, and there are no facts to read.
    assert_eq!(studio.recordings_folder(), None);
    assert_eq!(studio.read_recordings_folder_facts().await, None);
    assert!(!studio.snapshot().recordings_folder.view().custom);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    stop_to_idle(&studio).await;

    // Choose…: the folder, and an issuer that answers with a capability.
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let refuse = Arc::new(AtomicBool::new(false));
    let authorize: OutputAuthorizer = {
        let asked = asked.clone();
        let refuse = refuse.clone();
        Arc::new(move |path: PathBuf| {
            asked.lock().unwrap().push(path);
            let refused = refuse.load(Ordering::SeqCst);
            Box::pin(async move {
                if refused {
                    Err("The issuer said no.".to_string())
                } else {
                    Ok("resource:folder-1".to_string())
                }
            })
        })
    };
    studio.set_output_authorizer(authorize);
    studio
        .set_recordings_folder(StoredFolder::picked(takes.clone()))
        .await;
    let stored = backend
        .script
        .lock()
        .unwrap()
        .settings
        .get(keys::RECORDINGS_FOLDER)
        .cloned();
    let stored: Value =
        serde_json::from_str(stored.as_ref().and_then(Value::as_str).unwrap()).unwrap();
    assert_eq!(
        stored,
        json!({"path": takes.to_str().unwrap(), "displayName": "Takes"}),
        "a plain path the backend's store holds, as the store keeps every value"
    );
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot
            .recordings_folder
            .folder
            .as_ref()
            .map(|folder| folder.display_name.as_str()),
        Some("Takes")
    );
    assert_eq!(snapshot.recordings_folder.facts, None, "not read at launch");
    let facts = studio.read_recordings_folder_facts().await.unwrap();
    assert!(facts.exists && facts.writable);
    let view = studio.snapshot().recordings_folder.view();
    assert_eq!(view.path, "Takes");
    assert!(view.custom && view.can_reveal && view.problem.is_none());

    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(*asked.lock().unwrap(), std::slice::from_ref(&takes));
    stop_to_idle(&studio).await;

    // The issuer refuses: not available, nothing sent.
    refuse.store(true, Ordering::SeqCst);
    let starts = backend.count("session.start");
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: copy::FOLDER_UNAVAILABLE.to_string()
        }
    );
    assert_eq!(backend.count("session.start"), starts);
    assert_eq!(studio.snapshot().session.phase, SessionPhase::Idle);

    // The folder is gone: refused by its name, the issuer never asked.
    refuse.store(false, Ordering::SeqCst);
    std::fs::remove_dir(&takes).unwrap();
    let asks = asked.lock().unwrap().len();
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: copy::folder_missing("Takes")
        }
    );
    assert_eq!(asked.lock().unwrap().len(), asks);
    assert_eq!(backend.count("session.start"), starts);
    assert_eq!(
        studio
            .snapshot()
            .session
            .start_failure
            .map(|failure| failure.message),
        Some(copy::folder_missing("Takes"))
    );

    // Use default: the store forgets it and the next start sends none.
    studio.use_default_recordings_folder().await;
    assert_eq!(studio.recordings_folder(), None);
    assert_eq!(studio.snapshot().recordings_folder.folder, None);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(
        backend.script.lock().unwrap().started_into,
        [None, Some("resource:folder-1".to_string()), None]
    );
}

/// Plan 262 B1: a profile Electron never handed its folder over to. A path
/// in Electron's own settings rides the start (and is refused by name once
/// gone); a folder known only by name says so in Output, and Use default
/// clears Electron's record of it.
#[tokio::test]
async fn a_folder_electron_never_handed_over_is_used_or_named() {
    use std::path::PathBuf;
    use videorc_app_core::studio::OutputAuthorizer;
    use videorc_app_core::studio::recordings_folder::{StoredFolder, copy};

    let dir = tempfile::tempdir().unwrap();
    let takes = dir.path().join("Takes");
    std::fs::create_dir(&takes).unwrap();

    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::SETTINGS.to_string(),
            json!(json!({"outputDirectory": takes, "keepOriginalRecording": false}).to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let authorize: OutputAuthorizer = {
        let asked = asked.clone();
        Arc::new(move |path: PathBuf| {
            asked.lock().unwrap().push(path);
            Box::pin(async { Ok("resource:folder-1".to_string()) })
        })
    };
    studio.set_output_authorizer(authorize);

    assert_eq!(
        studio.recordings_folder(),
        Some(StoredFolder::picked(takes.clone()))
    );
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(*asked.lock().unwrap(), std::slice::from_ref(&takes));
    stop_to_idle(&studio).await;

    std::fs::remove_dir(&takes).unwrap();
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: copy::folder_missing("Takes")
        },
        "never quietly the default folder"
    );

    // Today's Electron: a handle and a name, no path this app can follow.
    studio
        .update_studio_settings(|settings| {
            settings.set("outputDirectory", json!("Takes"));
            settings.set(
                "outputDirectoryHandle",
                json!("directory:11111111-2222-4333-8444-555555555555"),
            );
        })
        .await
        .unwrap();
    assert_eq!(studio.recordings_folder(), None);
    let state = studio.snapshot().recordings_folder;
    assert_eq!(state.left_behind.as_deref(), Some("Takes"));
    assert_eq!(state.view().problem, Some(copy::LEFT_BEHIND));

    // Use default: Electron's record goes too, and the row is quiet.
    studio.use_default_recordings_folder().await;
    let stored = backend
        .script
        .lock()
        .unwrap()
        .settings
        .get(keys::SETTINGS)
        .cloned();
    let stored: Value =
        serde_json::from_str(stored.as_ref().and_then(Value::as_str).unwrap()).unwrap();
    assert_eq!(stored["outputDirectory"], json!(""));
    assert!(stored.get("outputDirectoryHandle").is_none());
    let state = studio.snapshot().recordings_folder;
    assert_eq!(state.left_behind, None);
    assert_eq!(state.view().problem, None);
    assert!(!state.view().custom);
}

/// Plan 262 B1: a folder chosen here clears Electron's record of one in the
/// same batch, so a rollback to Electron (whose main hands its own choice
/// over at launch) can't put an old folder back over it.
#[tokio::test]
async fn choosing_a_folder_clears_electrons_folder_in_one_batch() {
    use videorc_app_core::studio::recordings_folder::StoredFolder;

    let dir = tempfile::tempdir().unwrap();
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::SETTINGS.to_string(),
            json!(
                json!({
                    "outputDirectory": "Old",
                    "outputDirectoryHandle": "directory:11111111-2222-4333-8444-555555555555",
                    "keepOriginalRecording": true
                })
                .to_string()
            ),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let sets = backend.count("ui.settings.set");

    studio
        .set_recordings_folder(StoredFolder::picked(dir.path().to_path_buf()))
        .await;
    assert_eq!(backend.count("ui.settings.set"), sets + 1, "one batch");
    let script = backend.script.lock().unwrap();
    let stored: Value =
        serde_json::from_str(script.settings[keys::SETTINGS].as_str().unwrap()).unwrap();
    assert_eq!(stored["outputDirectory"], json!(""));
    assert!(stored.get("outputDirectoryHandle").is_none());
    assert_eq!(
        stored["keepOriginalRecording"],
        json!(true),
        "the rest stays"
    );
    assert!(script.settings.contains_key(keys::RECORDINGS_FOLDER));
}

// --- S1.6b part 5e: the window rebind, the resolver's app state, the editor's reload ---

const ALPHA_OLD: &str = "window:screencapturekit:40696";
const ALPHA_NEW: &str = "window:screencapturekit:51234";
const ALPHA: &str = "Fixture Alpha - Alpha";

/// A launched Studio whose capture is the window `ALPHA`, listed under its
/// old id.
async fn window_studio() -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    // A window and no camera, on a layout that shows no camera (a camera
    // layout with Camera off can't start: `startBlockedReasonFor`).
    let config = json!({
        "recordEnabled": true,
        "layout": {"layoutPreset": "screen-only"},
        "sources": {"windowId": ALPHA_OLD, "windowName": ALPHA, "cameraOff": true}
    });
    backend.with(|script| {
        script.windows = vec![(ALPHA_OLD.to_string(), ALPHA.to_string())];
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(
        studio.snapshot().settings.capture_doc["sources"]["windowId"],
        ALPHA_OLD
    );
    (backend, studio)
}

/// Plan 219 S3 (`window-source-rebind.test.ts`): a window closed and
/// reopened under a new id is picked up again at Record, with one
/// window-list read before `session.start`, and the pick keeps its new id.
#[tokio::test]
async fn a_window_reopened_under_a_new_id_is_picked_up_again_at_record() {
    let (backend, studio) = window_studio().await;
    // Closed and reopened: the list names it under a new id; no event came.
    backend.with(|script| script.windows = vec![(ALPHA_NEW.to_string(), ALPHA.to_string())]);
    let reads = backend.count("devices.list");
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(
        backend.count("devices.list"),
        reads + 1,
        "one window-list read"
    );
    {
        let script = backend.script.lock().unwrap();
        assert_eq!(
            script.started_with[0].sources.window_id.as_deref(),
            Some(ALPHA_NEW)
        );
        assert_eq!(
            script
                .screen_starts
                .last()
                .unwrap()
                .sources
                .window_id
                .as_deref(),
            Some(ALPHA_NEW),
            "the session's capture starts on the window's new id"
        );
    }
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.settings.capture_doc["sources"]["windowId"],
        ALPHA_NEW
    );
    assert_eq!(
        snapshot.settings.capture_doc["sources"]["windowName"],
        ALPHA
    );
    assert!(snapshot.sources.device(ALPHA_NEW).is_some());
    assert_eq!(
        stored_json(&backend, keys::CAPTURE_CONFIG).unwrap()["sources"]["windowId"],
        ALPHA_NEW
    );
}

/// Plan 219 S3: no match leaves the pick alone (the backend names the
/// refusal), and a capture already live on the picked window costs no read.
#[tokio::test]
async fn a_window_with_no_match_or_already_live_is_left_alone_at_record() {
    let (backend, studio) = window_studio().await;
    // Closed for good: nothing of that name (and never a display).
    backend.with(|script| script.windows.clear());
    let reads = backend.count("devices.list");
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("devices.list"), reads + 1);
    assert_eq!(
        backend.script.lock().unwrap().started_with[0]
            .sources
            .window_id
            .as_deref(),
        Some(ALPHA_OLD)
    );
    assert_eq!(
        studio.snapshot().settings.capture_doc["sources"]["windowId"],
        ALPHA_OLD
    );

    // Live on the picked window: the record-latency budget, no round trip.
    let (backend, studio) = window_studio().await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.screen.status".to_string(),
            payload: json!({"state": "live", "sourceId": ALPHA_OLD}),
        })
        .await;
    let reads = backend.count("devices.list");
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("devices.list"), reads);
}

/// Plan 210 D1: the working sources' reconcile says what the resolver found
/// about the app of the scene on stream ("Figma's window is minimized"),
/// not the device list's guess ("isn't open"); a new device list clears it
/// and asks again.
#[tokio::test]
async fn the_reconcile_keeps_what_the_resolver_said_about_the_scenes_app() {
    use videorc_app_core::scenes::window::{AppWindowFailure, SceneAppState};
    // A profile whose scene on stream was made for Figma.
    let (backend, first) = scenes_studio(capture_config_with_camera()).await;
    assert!(apply(&first, "default-screen-only").await);
    drop(first);
    let figma = json!({"bundleId": "com.figma.Desktop", "name": "Figma", "follows": false});
    let mut library = stored_json(&backend, keys::SCENES).unwrap();
    for scene in library["scenes"].as_array_mut().unwrap() {
        if scene["id"] == "default-screen-only" {
            let mut shows = figma.clone();
            shows["kind"] = json!("app");
            scene["shows"] = shows;
        }
    }
    let mut working = stored_json(&backend, keys::WORKING_SCENE).unwrap();
    working["visual"]["sources"]["app"] = figma;
    backend.with(|script| {
        script
            .settings
            .insert(keys::SCENES.to_string(), Value::String(library.to_string()));
        script.settings.insert(
            keys::WORKING_SCENE.to_string(),
            Value::String(working.to_string()),
        );
        script.app_window = Some(json!({"ok": false, "reason": "minimized"}));
    });

    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let snapshot = studio.snapshot();
    assert_eq!(
        snapshot.scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
    let asked = backend.script.lock().unwrap().resolver_calls.clone();
    assert!(
        !asked.is_empty(),
        "the launch's reconcile asks the resolver"
    );
    assert_eq!(asked[0]["bundleId"], "com.figma.Desktop");
    assert_eq!(
        snapshot.scenes.app_states.get("default-screen-only"),
        Some(&SceneAppState::Failed(AppWindowFailure::Minimized))
    );

    // A new device list clears the answer, and the reconcile asks again.
    backend.with(|script| script.app_window = Some(json!({"ok": false, "reason": "no-window"})));
    studio
        .handle_event(BackendEvent::DevicesChanged(Box::new(devices(&[
            "camera:1",
            "screen:screencapturekit:1",
        ]))))
        .await;
    assert_eq!(
        backend.script.lock().unwrap().resolver_calls.len(),
        asked.len() + 1
    );
    assert_eq!(
        studio
            .snapshot()
            .scenes
            .app_states
            .get("default-screen-only"),
        Some(&SceneAppState::Failed(AppWindowFailure::NoWindow))
    );
}

/// Every `scene.load_from_capture_config` asked for.
fn loads(backend: &Scripted) -> Vec<Value> {
    backend.script.lock().unwrap().scene_loads.clone()
}

/// `switchSourceDeviceLive`: the scene editor holds the idle reload, so an
/// idle screen or camera pick made while it is open loads the scene with
/// the pick; with the editor closed the preview feed's idle reload does.
#[tokio::test]
async fn an_idle_pick_in_the_scene_editor_loads_the_scene() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "screen:screencapturekit:1".to_string(),
            "screen:screencapturekit:2".to_string(),
        ]);
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_camera().to_string()),
        );
        script.scene_load = Some(json!({"scene": serde_json::to_value(scene()).unwrap()}));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    // The editor closed: the pick lands and loads nothing here.
    studio
        .select_source_device(SourceKind::Capture, Some("screen:screencapturekit:2"))
        .await
        .expect("the pick lands");
    assert!(loads(&backend).is_empty());

    studio.set_scene_edit_mode(true);
    assert!(studio.snapshot().scene_edit_mode);
    studio
        .select_source_device(SourceKind::Capture, Some("screen:screencapturekit:1"))
        .await
        .expect("the pick lands");
    let loaded = loads(&backend);
    assert_eq!(loaded.len(), 1, "the editor's scene loads with the pick");
    assert_eq!(
        loaded[0]["sources"]["screenId"],
        "screen:screencapturekit:1"
    );
    assert_eq!(loaded[0]["sources"]["cameraId"], "camera:1");
    // The camera's Off is a pick too.
    studio
        .select_source_device(SourceKind::Camera, None)
        .await
        .expect("the pick lands");
    assert_eq!(loads(&backend).len(), 2);

    studio.set_scene_edit_mode(false);
    assert!(!studio.snapshot().scene_edit_mode);
}

// --- S1.6c: the platform accounts --------------------------------------

/// Queues one answer for a livestream method.
fn answer_livestream(backend: &Scripted, method: &str, value: Value) {
    backend
        .script
        .lock()
        .unwrap()
        .livestream
        .entry(method.to_string())
        .or_default()
        .push_back(Ok(value));
}

fn livestream_methods(backend: &Scripted) -> Vec<String> {
    backend
        .script
        .lock()
        .unwrap()
        .livestream_calls
        .iter()
        .map(|(method, _)| method.clone())
        .collect()
}

#[tokio::test]
async fn a_second_output_check_joins_the_one_running_and_hears_its_rejection() {
    use videorc_app_core::livestream::ready::Topology;

    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_gate = Some(gate.clone());
        script
            .livestream
            .entry("stream.output.topology.probe".to_string())
            .or_default()
            .push_back(Err(RpcError::new(
                "stream.output.topology.probe",
                "rejected",
                "The split output isn't available.",
            )));
    });
    let params = json!({ "stream": { "width": 1920 } });
    let first = studio.check_stream_output(params.clone(), false);
    let second = studio.check_stream_output(params.clone(), false);
    let release = async {
        tokio::task::yield_now().await;
        gate.add_permits(1);
    };
    let (first, second, ()) = tokio::join!(first, second, release);
    let failed = Topology::Failed {
        key: videorc_app_core::livestream::ready::probe_key(&params),
        message: "The split output isn't available.".to_string(),
    };
    assert_eq!(first, Some(failed.clone()));
    assert_eq!(second, Some(failed));
    assert_eq!(
        livestream_methods(&backend)
            .iter()
            .filter(|method| *method == "stream.output.topology.probe")
            .count(),
        1
    );

    // A check that never answers (its caller went away) is no pass either.
    let abandoned = studio.check_stream_output(json!({ "stream": { "width": 1280 } }), false);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), abandoned)
            .await
            .is_err()
    );
    assert_eq!(studio.details_now().topology, Topology::NotRequested);
}

#[tokio::test]
async fn the_bootstrap_reads_the_accounts_and_an_announcement_closes_the_browser_toast() {
    let backend = Scripted::new();
    answer_livestream(
        &backend,
        "platformAccounts.list",
        json!([{ "platform": "x", "accountId": "x1" }]),
    );
    let studio = new_studio(&backend);
    let mut notices = studio.notices();
    studio.handle_event(ready()).await;

    let platforms = studio.platforms_now();
    assert!(platforms.loaded);
    assert_eq!(platforms.accounts.len(), 1);
    assert_eq!(platforms.accounts[0].account_id, "x1");
    let methods = livestream_methods(&backend);
    for method in [
        "youtube.quota.status",
        "platformAccounts.list",
        "platformAccounts.oauth.providerCredentials",
        "platformAccounts.validate",
        "streamTargets.x.capability",
    ] {
        assert!(methods.iter().any(|m| m == method), "{method}: {methods:?}");
    }

    while notices.try_recv().is_ok() {}
    studio
        .handle_event(BackendEvent::Untyped {
            event: "platformAccounts.changed".to_string(),
            payload: json!([]),
        })
        .await;
    assert!(studio.platforms_now().accounts.is_empty());
    let mut dismissed = Vec::new();
    while let Ok(command) = notices.try_recv() {
        if let videorc_app_core::notices::NoticeCommand::Dismiss(id) = command {
            dismissed.push(id);
        }
    }
    assert_eq!(
        dismissed,
        [videorc_app_core::studio::BROWSER_APPROVAL_TOAST_ID]
    );
}

#[tokio::test]
async fn a_connected_account_links_its_sign_in_destination_for_scheduled_go_live() {
    // Bug hunt 12-19 #6: connecting YouTube never wrote `accountId` onto the
    // signed-in destination, so "Use for Go Live" on a scheduled event
    // found no destination until the first instant stream.
    let mut capture = capture_config_with_twitch();
    capture["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "youtube", "platform": "youtube", "label": "YouTube",
            "enabled": false, "authMode": "oauth",
            "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
        }));
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let youtube = |studio: &Studio<Scripted>| {
        studio.snapshot().settings.capture_doc["streaming"]["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|target| target["id"] == "youtube")
            .cloned()
            .expect("the YouTube destination")
    };
    assert!(youtube(&studio).get("accountId").is_none());

    studio
        .handle_event(BackendEvent::Untyped {
            event: "platformAccounts.changed".to_string(),
            payload: json!([{
                "platform": "youtube", "accountId": "UC1", "accountLabel": "Main channel"
            }]),
        })
        .await;
    let target = youtube(&studio);
    assert_eq!(target["accountId"], "UC1", "{target}");
    assert_eq!(target["accountLabel"], "Main channel", "{target}");
}

#[tokio::test]
async fn reconnecting_an_expired_youtube_account_loads_its_channels() {
    // Bug hunt 12-19 #8: the accounts announcement came first and was
    // followed with the old "needs reconnect" check, so the channels were
    // cleared and never loaded once the new check passed.
    let backend = Scripted::new();
    let account = json!([{ "platform": "youtube", "accountId": "UC1", "accountLabel": "Main" }]);
    answer_livestream(&backend, "platformAccounts.list", account.clone());
    answer_livestream(
        &backend,
        "platformAccounts.validate",
        json!([{ "platform": "youtube", "state": "needs-reconnect" }]),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert!(studio.platforms_now().youtube_channels.is_empty());

    // The sign-in finishes: the list is announced, then the callback.
    studio
        .handle_event(BackendEvent::Untyped {
            event: "platformAccounts.changed".to_string(),
            payload: account.clone(),
        })
        .await;
    assert!(studio.platforms_now().youtube_channels.is_empty());
    answer_livestream(&backend, "platformAccounts.list", account);
    answer_livestream(
        &backend,
        "platformAccounts.validate",
        json!([{ "platform": "youtube", "state": "valid" }]),
    );
    answer_livestream(
        &backend,
        "platformAccounts.youtube.channels",
        json!({ "channels": [
            { "channelId": "UC1", "title": "Main" },
            { "channelId": "UC2", "title": "Second" }
        ] }),
    );
    studio
        .handle_event(BackendEvent::Untyped {
            event: "platformAccounts.oauth.callback".to_string(),
            payload: json!({
                "platform": "youtube", "status": "success", "accountConnected": true
            }),
        })
        .await;
    let channels: Vec<String> = studio
        .platforms_now()
        .youtube_channels
        .into_iter()
        .map(|channel| channel.channel_id)
        .collect();
    assert_eq!(channels, ["UC1", "UC2"]);
}

#[tokio::test]
async fn disconnecting_says_so_and_offline_asks_nothing() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut notices = studio.notices();

    assert!(!studio.disconnect_platform("twitch").await);
    assert!(livestream_methods(&backend).is_empty());

    studio.handle_event(ready()).await;
    while notices.try_recv().is_ok() {}
    answer_livestream(&backend, "platformAccounts.disconnect", json!({}));
    assert!(studio.disconnect_platform("twitch").await);
    let mut titles = Vec::new();
    while let Ok(command) = notices.try_recv() {
        if let videorc_app_core::notices::NoticeCommand::Show(notice) = command {
            titles.push(notice.title.clone());
        }
    }
    assert!(
        titles.iter().any(|t| t == "Disconnected Twitch"),
        "{titles:?}"
    );
}

#[tokio::test]
async fn a_youtube_quota_event_pauses_youtube_until_its_time() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "youtube.quota".to_string(),
            payload: json!({ "pausedUntil": "2035-01-01T08:00:00.000Z" }),
        })
        .await;
    assert_eq!(
        studio.platforms_now().youtube_quota_paused_until.as_deref(),
        Some("2035-01-01T08:00:00.000Z")
    );
    studio
        .handle_event(BackendEvent::Untyped {
            event: "youtube.quota".to_string(),
            payload: json!({ "pausedUntil": "soon" }),
        })
        .await;
    assert_eq!(studio.platforms_now().youtube_quota_paused_until, None);
}

// --- S1.6c: Stream details and Discord ---------------------------------

fn draft(title: &str) -> Value {
    json!({
        "title": title,
        "description": "",
        "defaultPrivacy": "unlisted",
        "targetOverrides": [],
    })
}

#[tokio::test]
async fn the_bootstrap_reads_the_draft_its_validation_and_discord() {
    let backend = Scripted::new();
    answer_livestream(&backend, "streamTargets.metadata.get", draft("Today"));
    answer_livestream(
        &backend,
        "streamTargets.metadata.validate",
        json!({ "valid": false, "issues": [{ "field": "title", "message": "Too long." }] }),
    );
    answer_livestream(&backend, "discord.announce.get", json!({ "enabled": true }));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let details = studio.details_now();
    assert_eq!(
        details.draft.as_ref().map(|d| d.title.as_str()),
        Some("Today")
    );
    let validation = details.validation.expect("validated");
    assert!(!validation.valid);
    assert_eq!(validation.issues.len(), 1);
    assert!(details.discord.expect("discord").enabled);
    assert_eq!(details.discord_error, None);
}

#[tokio::test]
async fn a_changed_draft_is_taken_and_validated_again() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(
        studio.details_now().discord_error.as_deref(),
        Some(videorc_app_core::livestream::copy::DISCORD_UNREADABLE)
    );

    answer_livestream(
        &backend,
        "streamTargets.metadata.validate",
        json!({ "valid": true }),
    );
    studio
        .handle_event(BackendEvent::Untyped {
            event: "streamTargets.metadata.changed".to_string(),
            payload: draft("Later"),
        })
        .await;
    let details = studio.details_now();
    assert_eq!(details.draft.map(|d| d.title), Some("Later".to_string()));
    assert!(details.validation.expect("validated").valid);
}

#[tokio::test]
async fn a_category_search_needs_two_characters_and_reads_numeric_ids() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let before = livestream_methods(&backend).len();

    studio.search_categories("twitch", " g ").await;
    assert_eq!(livestream_methods(&backend).len(), before);
    assert_eq!(
        studio.details_now().category_search("twitch").searched,
        None
    );

    answer_livestream(
        &backend,
        "streamTargets.twitch.searchCategories",
        json!({ "categories": [{ "id": 509658, "name": "Just Chatting" }] }),
    );
    studio.search_categories("twitch", "ju").await;
    let details = studio.details_now().category_search("twitch");
    assert_eq!(
        details.results,
        [("509658".to_string(), "Just Chatting".to_string())]
    );
    assert_eq!(details.searched.as_deref(), Some("ju"));
    assert!(!details.pending);
    let script = backend.script.lock().unwrap();
    let (_, params) = script.livestream_calls.last().expect("a search");
    assert_eq!(params["first"], 10);
    assert_eq!(params["query"], "ju");
}

#[tokio::test]
async fn twitch_and_kick_category_searches_keep_their_own_results() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    answer_livestream(
        &backend,
        "streamTargets.twitch.searchCategories",
        json!({ "categories": [{ "id": "509658", "name": "Just Chatting" }] }),
    );
    studio.search_categories("twitch", "ju").await;
    answer_livestream(
        &backend,
        "streamTargets.kick.searchCategories",
        json!({ "categories": [{ "id": 15, "name": "Gaming" }] }),
    );
    studio.search_categories("kick", "ga").await;

    let details = studio.details_now();
    let twitch = details.category_search("twitch");
    let kick = details.category_search("kick");
    assert_eq!(
        twitch.results,
        [("509658".to_string(), "Just Chatting".to_string())]
    );
    assert_eq!(twitch.searched.as_deref(), Some("ju"));
    assert_eq!(kick.results, [("15".to_string(), "Gaming".to_string())]);
    assert_eq!(kick.searched.as_deref(), Some("ga"));

    // Clearing Kick's query leaves Twitch's list alone.
    studio.search_categories("kick", "").await;
    let details = studio.details_now();
    assert!(details.category_search("kick").results.is_empty());
    assert_eq!(details.category_search("twitch").results.len(), 1);
}

// --- S1.6c: plan 226's chat commands -----------------------------------

#[tokio::test]
async fn a_failed_list_read_says_so_until_a_state_arrives() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let store = studio.chat_commands_now();
    assert!(store.load_failed);
    assert_eq!(store.state, None);

    studio
        .handle_event(BackendEvent::Untyped {
            event: "chatCommands.changed".to_string(),
            payload: json!({ "commands": [], "listEnabled": true }),
        })
        .await;
    let store = studio.chat_commands_now();
    assert!(!store.load_failed);
    assert!(store.state.expect("a state").list_enabled);
}

#[tokio::test]
async fn a_reply_failure_is_kept_once_per_chat_and_reason() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let failure = json!({
        "sessionId": "s1",
        "destinationId": "yt",
        "platform": "youtube",
        "command": "go",
        "reason": "Chat is off.",
    });
    for _ in 0..2 {
        studio
            .handle_event(BackendEvent::Untyped {
                event: "chatCommands.replyFailed".to_string(),
                payload: failure.clone(),
            })
            .await;
    }
    let failures = studio.chat_commands_now().failures;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].reason, "Chat is off.");
}

#[tokio::test]
async fn a_save_refusal_goes_under_its_field_and_a_saved_state_is_taken() {
    use videorc_app_core::livestream::chat_commands::{Field, save_params};
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    backend
        .script
        .lock()
        .unwrap()
        .livestream
        .entry("chatCommands.save".to_string())
        .or_default()
        .push_back(Err(RpcError::new(
            "chatCommands.save",
            "invalid-params",
            "!go already exists.",
        )));
    let params = save_params(None, "go", "why", "because");
    let refusal = studio.save_chat_command(&params).await.expect("refused");
    assert_eq!(refusal.field, Some(Field::Name));
    assert_eq!(refusal.message, "!go already exists.");

    answer_livestream(
        &backend,
        "chatCommands.save",
        json!({
            "commands": [{ "id": "c1", "name": "go", "description": "why", "reply": "because", "enabled": true, "createdAt": "2035-01-01T00:00:00.000Z", "updatedAt": "2035-01-01T00:00:00.000Z" }],
            "listEnabled": true,
        }),
    );
    assert_eq!(studio.save_chat_command(&params).await, None);
    let state = studio.chat_commands_now().state.expect("saved");
    assert_eq!(state.commands.len(), 1);
}

// --- S1.6c: Upcoming -----------------------------------------------------

#[test]
fn a_focus_asks_the_platforms_again_after_five_minutes() {
    use videorc_app_core::studio::scheduled::focus_refreshes_providers;
    assert!(focus_refreshes_providers(0, 300_000));
    assert!(!focus_refreshes_providers(1, 300_000));
    assert!(focus_refreshes_providers(1_000, 301_000));
}

#[tokio::test]
async fn the_bootstrap_reads_upcoming_and_a_failed_read_says_why_with_a_period() {
    let backend = Scripted::new();
    answer_livestream(
        &backend,
        "scheduledStreams.list",
        json!([{ "id": "e1", "lifecycle": "scheduled" }]),
    );
    answer_livestream(
        &backend,
        "scheduledStreams.capabilities",
        json!({ "available": false }),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let state = studio.scheduled_now();
    assert!(state.loaded);
    assert_eq!(state.events.len(), 1);
    assert_eq!(state.error, None);
    assert_eq!(state.last_checked_at, None);

    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let error = studio.scheduled_now().error.expect("a load error");
    assert!(
        error.starts_with("Couldn't load upcoming streams. "),
        "{error}"
    );
}

#[tokio::test]
async fn upcoming_asks_the_platforms_without_holding_the_studio_events() {
    use std::time::Duration;

    let backend = Scripted::new();
    answer_livestream(
        &backend,
        "scheduledStreams.list",
        json!([{ "id": "e1", "lifecycle": "scheduled", "providerEventId": "p1" }]),
    );
    answer_livestream(
        &backend,
        "scheduledStreams.capabilities",
        json!({ "available": true }),
    );
    answer_livestream(
        &backend,
        "scheduledStreams.refresh",
        json!({ "state": "complete", "result": {} }),
    );
    answer_livestream(&backend, "scheduledStreams.list", json!([]));
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("scheduledStreams.refresh".to_string(), gate.clone()));
    });
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    let asked = async {
        while !backend.script.lock().unwrap().held_reached {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), asked)
        .await
        .expect("the platforms are asked");

    // The platforms are still answering; the session's status lands anyway.
    events
        .send(BackendEvent::RecordingStatus(Box::new(live("s-1"))))
        .unwrap();
    let landed = async {
        while studio.snapshot().session.phase == SessionPhase::Idle {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), landed)
        .await
        .expect("the status lands while the platforms are asked");
    assert_eq!(studio.scheduled_now().last_checked_at, None);

    gate.add_permits(1);
    let checked = async {
        while studio.scheduled_now().last_checked_at.is_none() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), checked)
        .await
        .expect("the check finishes");
    driver.abort();
}

#[tokio::test]
async fn a_failed_change_names_its_verb_drops_the_code_and_clears_pending() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);

    let offline = studio
        .scheduled_mutate("cancel", json!({ "eventId": "e1" }))
        .await
        .expect_err("offline");
    assert_eq!(offline.message, "Videorc is reconnecting.");
    assert_eq!(studio.scheduled_now().error, None);

    studio.handle_event(ready()).await;
    answer_livestream(
        &backend,
        "scheduledStreams.cancel",
        json!({ "state": "failed", "error": { "code": "youtube-quota", "message": "YouTube said no." } }),
    );
    let error = studio
        .scheduled_mutate("cancel", json!({ "eventId": "e1" }))
        .await
        .expect_err("refused");
    assert_eq!(error.code, "scheduled-operation");
    assert_eq!(error.message, "YouTube said no.");
    let state = studio.scheduled_now();
    assert!(state.pending.is_empty());
    let line = state.error.expect("the line");
    assert!(line.starts_with("Couldn't cancel the event. "), "{line}");
}

fn shown_titles(
    notices: &mut tokio::sync::broadcast::Receiver<videorc_app_core::notices::NoticeCommand>,
) -> Vec<String> {
    let mut titles = Vec::new();
    while let Ok(command) = notices.try_recv() {
        if let videorc_app_core::notices::NoticeCommand::Show(notice) = command {
            titles.push(notice.title.clone());
        }
    }
    titles
}

#[tokio::test]
async fn go_live_with_nothing_ready_offers_destinations_and_never_opens() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut notices = studio.notices();

    studio.open_go_live().await;

    let state = studio.go_live_now();
    assert!(!state.open && !state.pending);
    assert!(livestream_methods(&backend).is_empty());
    let titles = shown_titles(&mut notices);
    assert!(
        titles
            .iter()
            .any(|t| t == "Set up a destination to go live"),
        "{titles:?}"
    );
}

#[tokio::test]
async fn an_x_playback_check_is_told_once_per_broadcast_and_status() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let mut notices = studio.notices();
    let verified = || BackendEvent::Untyped {
        event: "streamTargets.x.playback".into(),
        payload: json!({ "broadcastId": "b1", "status": "verified", "shareUrl": "https://x.com/i/broadcasts/b1" }),
    };

    studio.handle_event(verified()).await;
    let titles = shown_titles(&mut notices);
    assert_eq!(
        titles,
        vec!["Viewers can watch your X broadcast".to_string()]
    );

    studio.handle_event(verified()).await;
    assert!(shown_titles(&mut notices).is_empty());
}

fn shown_ids(
    notices: &mut tokio::sync::broadcast::Receiver<videorc_app_core::notices::NoticeCommand>,
) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(command) = notices.try_recv() {
        if let videorc_app_core::notices::NoticeCommand::Show(notice) = command {
            ids.extend(notice.id.clone());
        }
    }
    ids
}

fn cloud_state(payload: Value) -> BackendEvent {
    BackendEvent::Untyped {
        event: "cloud.state".into(),
        payload,
    }
}

#[tokio::test]
async fn a_hand_off_latches_what_it_stopped_until_this_computer_is_back_on_air() {
    let backend = Scripted::new();
    answer_livestream(
        &backend,
        "cloud.status",
        json!({ "phase": "off", "entitled": true }),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let state = studio.cloud_now();
    assert_eq!(state.status.expect("read at bootstrap").phase, "off");
    assert!(state.handed_off.is_empty());

    studio
        .handle_event(cloud_state(json!({
            "phase": "hold",
            "stoppedBy": "hand-off",
            "sessionId": "s1",
            "show": { "id": "show1" },
            "onAir": { "thisDevice": false, "waiting": true },
        })))
        .await;
    assert_eq!(studio.cloud_now().handed_off, vec!["s1", "show1"]);

    studio
        .handle_event(cloud_state(json!({
            "phase": "live",
            "stoppedBy": "hand-off",
            "show": { "id": "show1" },
            "onAir": { "thisDevice": true, "waiting": false },
        })))
        .await;
    assert!(studio.cloud_now().handed_off.is_empty());
}

#[tokio::test]
async fn cloud_actions_toast_under_one_id_and_focus_asks_once_per_ten_seconds() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let mut notices = studio.notices();

    studio.set_cloud_settings(json!({ "enabled": true })).await;
    assert_eq!(shown_ids(&mut notices), vec!["videorc-cloud".to_string()]);

    answer_livestream(
        &backend,
        "cloud.show.handOff",
        json!({ "confirmed": false }),
    );
    assert!(studio.hand_off_cloud_show().await);
    assert_eq!(shown_ids(&mut notices), vec!["videorc-cloud".to_string()]);
    assert!(!studio.hand_off_cloud_show().await);

    studio.check_cloud_show(20_000).await;
    studio.check_cloud_show(25_000).await;
    studio.check_cloud_show(30_000).await;
    let checks = livestream_methods(&backend)
        .into_iter()
        .filter(|m| m == "cloud.show.check")
        .count();
    assert_eq!(checks, 2);
}

// --- S1.6c: the activation against the stop ---------------------------------

#[tokio::test]
async fn a_late_ingest_reply_never_overwrites_what_the_stop_wrote() {
    let youtube = json!({
        "id": "youtube", "platform": "youtube", "label": "YouTube", "enabled": true,
        "authMode": "oauth", "accountId": "a1",
        "platformBroadcastId": "b1", "platformStreamId": "st1",
        "serverUrl": "rtmp://a.rtmp.youtube.com/live2", "streamKeyPresent": true,
        "status": { "state": "ready", "message": "Ready." },
        "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
    });
    let mut capture = capture_config_with_twitch();
    let mut saved = youtube.clone();
    saved["enabled"] = json!(false);
    capture["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(saved);
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture.to_string()),
        );
        script.start_answers.push_back(Ok(live("s1")));
        script
            .stop_answers
            .push_back(Ok(status(RecordingState::Idle, Some("s1"))));
        script.livestream_held = Some((
            "streamTargets.youtube.streamStatus".to_string(),
            gate.clone(),
        ));
    });
    answer_livestream(
        &backend,
        "streamTargets.youtube.streamStatus",
        json!({ "active": true, "message": "YouTube is receiving video." }),
    );
    answer_livestream(
        &backend,
        "streamTargets.youtube.transition",
        json!({ "lifecycleStatus": "complete" }),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);

    // The ingest read is out when the streamer stops; the stop completes
    // the broadcast and only then does the read answer.
    let streaming = json!({ "enabled": true, "targets": [youtube] });
    let stop_then_answer = async {
        while !backend.script.lock().unwrap().held_reached {
            tokio::task::yield_now().await;
        }
        assert!(studio.stop().await);
        gate.add_permits(1);
    };
    tokio::join!(
        studio.activate_prepared_for_tests(streaming, "s1"),
        stop_then_answer
    );

    let capture = studio.snapshot().settings.capture_doc;
    let target = capture["streaming"]["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|target| target["id"] == "youtube")
        .cloned()
        .expect("the YouTube destination");
    assert_eq!(target["status"]["state"], "stopped", "{target}");
    let script = backend.script.lock().unwrap();
    let transitions: Vec<&Value> = script
        .livestream_calls
        .iter()
        .filter(|(method, _)| method == "streamTargets.youtube.transition")
        .map(|(_, params)| &params["status"])
        .collect();
    assert_eq!(transitions, [&json!("complete")]);
}

// --- The talk show's Stop recording (`cloud.recording.stop`) -------------

/// A talk show's status with the room open.
fn talk_show_status(show: &str, recording: bool) -> Value {
    json!({
        "phase": "live",
        "show": { "id": show, "kind": "talk" },
        "room": { "phase": "open", "live": false, "connected": true },
        "recording": { "active": recording, "seconds": 12 }
    })
}

async fn talk_show_studio(recording: bool) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "cloud.state".to_string(),
            payload: talk_show_status("show-7", recording),
        })
        .await;
    (backend, studio)
}

fn cloud_outputs(
    studio: &Studio<Scripted>,
) -> Option<videorc_app_core::studio::screen_views::TalkShowOutputs> {
    videorc_app_core::studio::screen_views::talk_show_room_in(&studio.cloud_now())
        .transport_outputs()
}

fn stop_calls(backend: &Scripted) -> usize {
    livestream_methods(backend)
        .iter()
        .filter(|method| *method == "cloud.recording.stop")
        .count()
}

const COULD_NOT_STOP: (&str, &str) = (
    "Couldn't stop the cloud recording",
    videorc_app_core::livestream::cloud_view::CLOUD_TOAST_ID,
);

#[tokio::test]
async fn stop_recording_in_an_open_room_stops_the_cloud_recording_and_reads_stopping_meanwhile() {
    let (backend, studio) = talk_show_studio(true).await;
    let outputs = cloud_outputs(&studio).expect("the room is open");
    assert!(outputs.recording && !outputs.stopping);

    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("cloud.recording.stop".to_string(), gate.clone()));
    });
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-7", false),
    );
    let mut notices = studio.notices();
    let stop = tokio::spawn({
        let studio = studio.clone();
        async move { studio.stop_cloud_recording().await }
    });
    let asked = async {
        while !backend.script.lock().unwrap().held_reached {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), asked)
        .await
        .expect("the stop is sent");

    // Record reads "Stopping…" while the request is out, and a second
    // click sends nothing.
    assert!(cloud_outputs(&studio).unwrap().stopping);
    assert!(!studio.stop_cloud_recording().await);

    gate.add_permits(1);
    assert!(stop.await.unwrap(), "the answer says it stopped");
    let outputs = cloud_outputs(&studio).unwrap();
    assert!(!outputs.recording && !outputs.stopping);
    assert!(!studio.cloud_now().recording_stop_pending);
    assert_eq!(stop_calls(&backend), 1);
    assert_eq!(said(&mut notices), []);
}

#[tokio::test]
async fn a_cloud_recording_stop_that_did_not_happen_says_so_once() {
    let expected = vec![(
        COULD_NOT_STOP.0.to_string(),
        Some(COULD_NOT_STOP.1.to_string()),
    )];

    // The backend refused.
    let (backend, studio) = talk_show_studio(true).await;
    backend.with(|script| {
        script
            .livestream
            .entry("cloud.recording.stop".to_string())
            .or_default()
            .push_back(Err(RpcError::new(
                "cloud.recording.stop",
                "failed",
                "The runner did not answer.",
            )));
    });
    let mut notices = studio.notices();
    assert!(!studio.stop_cloud_recording().await);
    assert_eq!(said(&mut notices), expected);
    assert!(!cloud_outputs(&studio).unwrap().stopping);

    // The answer still records: committed, and said.
    let (backend, studio) = talk_show_studio(true).await;
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-7", true),
    );
    let mut notices = studio.notices();
    assert!(!studio.stop_cloud_recording().await);
    assert_eq!(said(&mut notices), expected);
    assert!(cloud_outputs(&studio).unwrap().recording);

    // Nothing records: no request, and the same words.
    let (backend, studio) = talk_show_studio(false).await;
    let mut notices = studio.notices();
    assert!(!studio.stop_cloud_recording().await);
    assert_eq!(stop_calls(&backend), 0);
    assert_eq!(said(&mut notices), expected);
}

#[tokio::test]
async fn a_cloud_recording_stop_for_another_show_sends_nothing_and_says_nothing() {
    // The menu bar's click was for "show-1", which closed; "show-7" records now.
    let (backend, studio) = talk_show_studio(true).await;
    let mut notices = studio.notices();
    assert!(
        !studio
            .stop_cloud_recording_of(Some("show-1".to_string()), None)
            .await
    );
    assert_eq!(stop_calls(&backend), 0);
    assert_eq!(said(&mut notices), []);
    assert!(cloud_outputs(&studio).unwrap().recording);
    assert!(!studio.cloud_now().recording_stop_pending);

    // The show it was for stops as any Stop recording does.
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-7", false),
    );
    assert!(
        studio
            .stop_cloud_recording_of(Some("show-7".to_string()), None)
            .await
    );
    assert_eq!(stop_calls(&backend), 1);
    // The show goes with the request, so the backend stops only it.
    let sent: Vec<Value> = backend
        .script
        .lock()
        .unwrap()
        .livestream_calls
        .iter()
        .filter(|(method, _)| method == "cloud.recording.stop")
        .map(|(_, params)| params.clone())
        .collect();
    assert_eq!(sent, [json!({ "showId": "show-7" })]);
}

#[tokio::test]
async fn a_cloud_recording_stop_the_backend_finds_for_another_show_says_nothing() {
    // Our status still reads "show-7"; the backend has moved on to "show-9",
    // sends nothing for the named show, and answers with its own status.
    let (backend, studio) = talk_show_studio(true).await;
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-9", true),
    );
    let mut notices = studio.notices();
    assert!(
        !studio
            .stop_cloud_recording_of(Some("show-7".to_string()), None)
            .await
    );
    assert_eq!(
        said(&mut notices),
        [],
        "the click's show is gone, not a failed stop"
    );
    assert!(!studio.cloud_now().recording_stop_pending);
}

#[tokio::test]
async fn a_cloud_recording_stop_for_an_earlier_recording_of_the_same_show_stops_nothing() {
    let numbered = |number: u64| CloudRecordingRun { backend: 7, number };
    let recording = |number: u64| {
        let mut status = talk_show_status("show-7", true);
        status["recording"]["run"] = json!(numbered(number));
        status
    };
    let stop = |number: u64| (Some("show-7".to_string()), Some(numbered(number)));
    let (backend, studio) = talk_show_studio(true).await;
    studio.handle_event(cloud_state(recording(2))).await;
    let mut notices = studio.notices();

    // The menu opened on the recording numbered 1; 2 runs now.
    let (show, run) = stop(1);
    assert!(!studio.stop_cloud_recording_of(show, run).await);
    assert_eq!(stop_calls(&backend), 0);
    assert!(!studio.cloud_now().recording_stop_pending);

    // Our status lags: the backend finds 3 and sends nothing.
    answer_livestream(&backend, "cloud.recording.stop", recording(3));
    let (show, run) = stop(2);
    assert!(!studio.stop_cloud_recording_of(show, run).await);
    assert_eq!(said(&mut notices), [], "not a failed stop");

    // The one it was for stops, named to the backend.
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-7", false),
    );
    let (show, run) = stop(3);
    assert!(studio.stop_cloud_recording_of(show, run).await);
    assert_eq!(said(&mut notices), []);
    let sent = backend.script.lock().unwrap().livestream_calls.clone();
    assert_eq!(
        sent.last().map(|(_, params)| params.clone()),
        Some(json!({ "showId": "show-7", "recordingRun": { "backend": 7, "number": 3 } }))
    );
}

#[tokio::test]
async fn a_cloud_recording_stop_outlives_a_backend_restart() {
    // The menu opened on the show's second recording; the backend restarted,
    // the room was rejoined, and the same recording is its first.
    let (backend, studio) = talk_show_studio(true).await;
    let mut status = talk_show_status("show-7", true);
    status["recording"]["run"] = json!({ "backend": 8, "number": 1 });
    studio.handle_event(cloud_state(status)).await;
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        talk_show_status("show-7", false),
    );
    let opened = CloudRecordingRun {
        backend: 7,
        number: 2,
    };
    assert!(
        studio
            .stop_cloud_recording_of(Some("show-7".to_string()), Some(opened))
            .await
    );
    assert_eq!(stop_calls(&backend), 1);
}

#[tokio::test]
async fn a_cloud_recording_stop_answered_while_the_room_closes_says_nothing() {
    // The cloud ended the show while the click was queued: the backend has
    // taken the room down but still names the show and its last recording.
    let (backend, studio) = talk_show_studio(true).await;
    answer_livestream(
        &backend,
        "cloud.recording.stop",
        json!({
            "phase": "live",
            "show": { "id": "show-7", "kind": "talk" },
            "recording": { "active": true, "seconds": 12 }
        }),
    );
    let mut notices = studio.notices();
    assert!(
        !studio
            .stop_cloud_recording_of(Some("show-7".to_string()), None)
            .await
    );
    assert_eq!(
        said(&mut notices),
        [],
        "the room is gone, not a failed stop"
    );
    assert!(!studio.cloud_now().recording_stop_pending);
}

#[tokio::test]
async fn a_named_cloud_recording_stop_while_the_room_is_closing_is_judged_on_its_answer() {
    // A Close is under way (it can fail and open the room again): a stop
    // that worked is a stop, and one that did not is said.
    let closing = |recording: bool| {
        json!({
            "phase": "live",
            "show": { "id": "show-7", "kind": "talk" },
            "room": { "phase": "closing", "live": false, "connected": true },
            "recording": { "active": recording, "seconds": 12 }
        })
    };
    let (backend, studio) = talk_show_studio(true).await;
    answer_livestream(&backend, "cloud.recording.stop", closing(false));
    let mut notices = studio.notices();
    assert!(
        studio
            .stop_cloud_recording_of(Some("show-7".to_string()), None)
            .await
    );
    assert_eq!(said(&mut notices), []);

    let (backend, studio) = talk_show_studio(true).await;
    answer_livestream(&backend, "cloud.recording.stop", closing(true));
    let mut notices = studio.notices();
    assert!(
        !studio
            .stop_cloud_recording_of(Some("show-7".to_string()), None)
            .await
    );
    assert_eq!(
        said(&mut notices),
        vec![(
            COULD_NOT_STOP.0.to_string(),
            Some(COULD_NOT_STOP.1.to_string())
        )]
    );
}

// --- The Resume notice's talk-show Resume (`cloud.room.resume`) ----------

#[tokio::test]
async fn resume_in_a_talk_show_rejoins_the_room_and_a_refusal_says_so_under_the_clouds_id() {
    let (backend, studio) = talk_show_studio(false).await;
    // The answer is the room's status: here, the cloud recording runs again.
    answer_livestream(
        &backend,
        "cloud.room.resume",
        talk_show_status("show-7", true),
    );
    assert!(!cloud_outputs(&studio).unwrap().recording);
    let mut notices = studio.notices();
    studio.resume_talk_room().await;
    fn resumes(backend: &Scripted) -> usize {
        livestream_methods(backend)
            .iter()
            .filter(|method| *method == "cloud.room.resume")
            .count()
    }
    assert_eq!(resumes(&backend), 1);
    assert!(
        cloud_outputs(&studio).unwrap().recording,
        "the answer is committed"
    );
    assert_eq!(said(&mut notices), []);

    backend.with(|script| {
        script
            .livestream
            .entry("cloud.room.resume".to_string())
            .or_default()
            .push_back(Err(RpcError::new(
                "cloud.room.resume",
                "failed",
                "The room did not answer.",
            )));
    });
    studio.resume_talk_room().await;
    assert_eq!(resumes(&backend), 2);
    let toasts = said(&mut notices);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert!(
        toasts[0].0.starts_with("Couldn't resume the show"),
        "{toasts:?}"
    );
    assert_eq!(
        toasts[0].1.as_deref(),
        Some(videorc_app_core::livestream::cloud_view::CLOUD_TOAST_ID)
    );
}

// --- The live dashboard's 1 s push (#1969 review) -------------------------

#[tokio::test]
async fn a_second_dashboard_change_within_a_second_still_reaches_the_store() {
    use videorc_app_core::stream_manager::dashboard::SessionState;

    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(live("s-dash"))))
        .await;
    // The session ends well within the push interval: the trailing push
    // must still go out on its own timer, with no tick from anyone.
    studio
        .handle_event(BackendEvent::RecordingStatus(Box::new(status(
            RecordingState::Idle,
            Some("s-dash"),
        ))))
        .await;
    let off_air = async {
        loop {
            let state = studio.dashboard_now();
            if state.session == SessionState::OffAir && state.session_id.is_some() {
                return state;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let state = tokio::time::timeout(std::time::Duration::from_secs(5), off_air)
        .await
        .expect("the trailing push lands within its second");
    assert_eq!(state.session_id.as_deref(), Some("s-dash"));
}

// --- S1.6b part 4c-2: the vertical stream at the start and on air --------

/// A 16:9 studio with a camera and a display, and one vertical destination
/// armed (the Output switch as `stream_enabled` says).
fn capture_config_with_vertical_destination(stream_enabled: bool) -> Value {
    let mut config = capture_config_with_twitch();
    config["streamEnabled"] = json!(stream_enabled);
    config["streaming"]["targets"][0]["outputOrientation"] = json!("vertical");
    config["sources"] = capture_config_with_camera()["sources"].clone();
    config
}

fn leg_sends(backend: &Scripted) -> Vec<Value> {
    backend.script.lock().unwrap().leg_sends.clone()
}

/// The 9:16 layout of a stored scene, as the Studio holds it.
fn vertical_layout_of(studio: &Studio<Scripted>, id: &str) -> Value {
    studio
        .snapshot()
        .scenes
        .library
        .expect("the library")
        .scenes
        .into_iter()
        .find(|scene| scene.id == id)
        .expect("the scene")
        .vertical
}

#[tokio::test]
async fn go_live_starts_the_vertical_stream_on_the_scene_on_streams_9_16_layout() {
    // The saved mode is Record only: the leg follows what the start does.
    let (backend, studio) = scenes_studio(capture_config_with_vertical_destination(false)).await;
    let on_stream = studio
        .snapshot()
        .scenes
        .on_stream_id
        .expect("a scene is always on stream");
    let vertical = vertical_layout_of(&studio, &on_stream);

    assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);
    let leg = backend.script.lock().unwrap().started_with[0]
        .simulcast
        .clone()
        .expect("a vertical destination needs the leg");
    assert_eq!(
        serde_json::to_value(&leg.layout).unwrap()["layoutPreset"],
        vertical["layoutPreset"],
        "the scene on stream's 9:16 layout"
    );
    assert!(leg.video.width < leg.video.height, "a portrait canvas");
    assert!(leg.scene.is_none());

    // Record never streams: no leg, whatever is armed.
    stop_to_idle(&studio).await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert!(
        backend.script.lock().unwrap().started_with[1]
            .simulcast
            .is_none()
    );
}

#[tokio::test]
async fn a_scene_switch_on_air_cuts_the_vertical_stream_too_and_an_edit_of_its_layout_goes_live() {
    let (backend, studio) = scenes_studio(capture_config_with_vertical_destination(true)).await;
    assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);
    studio.drain_vertical_leg().await;
    assert_eq!(
        leg_sends(&backend),
        Vec::<Value>::new(),
        "the start carried the leg"
    );

    // A commit sends the 9:16 layout of the scene it puts on stream.
    assert!(apply(&studio, "default-camera-only").await);
    studio.drain_vertical_leg().await;
    let vertical = vertical_layout_of(&studio, "default-camera-only");
    let sends = leg_sends(&backend);
    assert!(!sends.is_empty(), "the commit moved the leg");
    for send in &sends {
        assert_eq!(send["simulcastLeg"], true);
        assert_eq!(send["layout"]["layoutPreset"], vertical["layoutPreset"]);
        assert_eq!(send["sources"]["cameraId"], "camera:1");
        assert!(send["video"]["width"].as_u64() < send["video"]["height"].as_u64());
        assert!(send["intentId"].as_u64().unwrap() >= 1);
        assert!(send.get("background").is_none());
    }
    // The program's commits never carry the leg's flag.
    assert!(
        layout_commits(&backend)
            .iter()
            .all(|(_, params)| params.get("simulcastLeg").is_none())
    );

    // The Vertical stream panel's edit is no commit of the program: it goes
    // live on the vertical stream from here.
    let commits = layout_commits(&backend).len();
    let framing = if vertical["verticalScreenFraming"] == "fit" {
        "fill"
    } else {
        "fit"
    };
    let patch = json!({ "verticalScreenFraming": framing })
        .as_object()
        .cloned()
        .unwrap();
    assert!(studio.edit_vertical_stream_layout(patch).await);
    studio.drain_vertical_leg().await;
    let edited = leg_sends(&backend);
    assert_eq!(edited.len(), sends.len() + 1, "one send for the edit");
    assert_eq!(
        edited.last().unwrap()["layout"]["verticalScreenFraming"],
        framing
    );
    assert_eq!(layout_commits(&backend).len(), commits);

    // Any other write of that scene derives the leg already sent, which is
    // never sent twice.
    studio.cancel_stop();
    studio.drain_vertical_leg().await;
    assert_eq!(leg_sends(&backend).len(), edited.len());

    // Off air nothing is sent.
    stop_to_idle(&studio).await;
    let patch = json!({ "verticalScreenFraming": "fit" })
        .as_object()
        .cloned()
        .unwrap();
    studio.edit_vertical_stream_layout(patch).await;
    studio.drain_vertical_leg().await;
    assert_eq!(leg_sends(&backend).len(), edited.len());
}

#[tokio::test]
async fn a_leg_that_would_borrow_a_screen_puts_its_scene_on_again_once() {
    let (backend, studio) = scenes_studio(capture_config_with_vertical_destination(true)).await;
    // A Camera only scene that shows another display than the one captured.
    let library = studio.snapshot().scenes.library.unwrap();
    let mut talk = library
        .scenes
        .iter()
        .find(|scene| scene.id == "default-camera-only")
        .unwrap()
        .clone();
    talk.id = "talk".to_string();
    talk.name = "Talk".to_string();
    talk.shows = SceneShows::Display {
        screen_id: "screen:screencapturekit:2".to_string(),
        screen_name: Some("Second display".to_string()),
        screen_uuid: None,
    };
    assert!(
        studio
            .insert_scenes(&[talk], None, &Default::default())
            .await
    );
    // No leg draws a screen for it: it keeps the capture an earlier scene
    // left (D18), and nothing asks for its own.
    assert!(apply(&studio, "talk").await);
    let mut notices = studio.notices();
    let commits = layout_commits(&backend).len();
    studio.drain_vertical_leg().await;
    assert_eq!(layout_commits(&backend).len(), commits);
    assert_eq!(said(&mut notices), []);

    // Its 9:16 layout now draws a screen: the scene goes on again with its
    // own (a commit, or the refusal said), asked once.
    let patch = json!({ "layoutPreset": "vertical-screen-camera" })
        .as_object()
        .cloned()
        .unwrap();
    assert!(studio.edit_vertical_stream_layout(patch).await);
    studio.drain_vertical_leg().await;
    settled(&studio).await;
    let asked = layout_commits(&backend).len() - commits + said(&mut notices).len();
    assert!(asked > 0, "the scene was put on again");
    assert_eq!(
        leg_sends(&backend),
        Vec::<Value>::new(),
        "no session, no leg send"
    );
    let commits = layout_commits(&backend).len();
    studio.cancel_stop();
    studio.drain_vertical_leg().await;
    settled(&studio).await;
    assert_eq!(layout_commits(&backend).len(), commits, "asked once");
    assert_eq!(said(&mut notices), []);
}

// --- Plan 184 C5b: Resume a solo show (`cloud.show.resume`) ---------------

#[tokio::test]
async fn resume_starts_the_solo_show_again_bound_to_it_with_nothing_set_up() {
    use videorc_app_core::studio::session::SessionStartFailureKind;

    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_twitch().to_string()),
        );
        script
            .stop_answers
            .push_back(Ok(status(RecordingState::Idle, Some("s-show"))));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let asked = livestream_methods(&backend).len();

    assert!(studio.resume_cloud_show().await);
    assert_eq!(backend.count("cloud.show.resume"), 1);
    assert_eq!(backend.count("session.start"), 0, "never a plain start");
    let set_up: Vec<String> = livestream_methods(&backend)[asked..]
        .iter()
        .filter(|method| method.starts_with("streamTargets.") || method.starts_with("stream."))
        .cloned()
        .collect();
    assert_eq!(
        set_up,
        Vec::<String>::new(),
        "no preflight, no metadata update, no broadcast"
    );
    {
        let script = backend.script.lock().unwrap();
        let params = &script.resumed_with[0];
        // Go Live's livestream intent: the stream, and the recording the
        // Output page asks for.
        assert!(params.output.stream_enabled && params.output.record_enabled);
        let streaming = params.streaming.as_ref().expect("the saved destinations");
        // The saved streaming settings come normalized: every card in
        // `STREAM_TARGET_DEFS` order (YouTube first), with the user's
        // Twitch the one enabled.
        assert_eq!(streaming.enabled_target_ids, ["twitch"]);
        let twitch = streaming
            .targets
            .iter()
            .find(|target| target.id == "twitch")
            .expect("the Twitch card");
        assert!(twitch.enabled);
    }
    assert_eq!(
        studio.snapshot().session.status.session_id.as_deref(),
        Some("s-show")
    );

    // A refused resume is reported as one, and Retry resumes again.
    assert!(studio.stop().await);
    backend.with(|script| {
        script.resume_answers.push_back(Err(RpcError::new(
            "cloud.show.resume",
            "cloud-show-ended",
            "The cloud stream ended.",
        )));
    });
    assert!(!studio.resume_cloud_show().await);
    let failure = studio
        .snapshot()
        .session
        .start_failure
        .expect("the refusal");
    assert_eq!(failure.kind, SessionStartFailureKind::Resume);
    assert_eq!(failure.message, "The cloud stream ended.");
    assert_eq!(studio.retry_start().await, StartOutcome::Started);
    assert_eq!(backend.count("cloud.show.resume"), 3);
    assert_eq!(backend.count("session.start"), 0);
}

#[tokio::test]
async fn resume_is_refused_while_a_start_runs_and_says_why_when_blocked() {
    // Offline: refused with the reason, as Go Live is, and nothing is sent.
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut notices = studio.notices();
    assert!(!studio.resume_cloud_show().await);
    assert_eq!(said(&mut notices).len(), 1);
    assert_eq!(backend.count("cloud.show.resume"), 0);

    // Busy: a start is on its way.
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture_config_with_twitch().to_string()),
        );
        script.start_gate = Some(gate.clone());
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let resume_meanwhile = async {
        while backend.count("session.start") == 0 {
            tokio::task::yield_now().await;
        }
        let resumed = studio.resume_cloud_show().await;
        gate.add_permits(1);
        resumed
    };
    let (outcome, resumed) = tokio::join!(studio.start_recording(), resume_meanwhile);
    assert_eq!(outcome, StartOutcome::Started);
    assert!(!resumed);
    assert_eq!(backend.count("cloud.show.resume"), 0);
}

// --- #1888's drift: the platform cleanup around a start -------------------

/// A YouTube destination a Go Live prepared, as the session's owner holds
/// it.
fn prepared_youtube() -> Value {
    json!({
        "id": "youtube", "platform": "youtube", "label": "YouTube", "enabled": true,
        "authMode": "oauth", "accountId": "a1",
        "platformBroadcastId": "b1", "platformStreamId": "st1",
        "serverUrl": "rtmp://a.rtmp.youtube.com/live2", "streamKey": "",
        "streamKeyPresent": true,
        "status": { "state": "ready", "message": "Ready." },
        "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
    })
}

fn youtube_transitions(backend: &Scripted) -> Vec<Value> {
    backend
        .script
        .lock()
        .unwrap()
        .livestream_calls
        .iter()
        .filter(|(method, _)| method == "streamTargets.youtube.transition")
        .map(|(_, params)| params["status"].clone())
        .collect()
}

#[tokio::test]
async fn a_record_start_first_finishes_the_last_livestreams_cleanup_or_is_refused() {
    let mut capture = capture_config_with_twitch();
    let mut saved = prepared_youtube();
    saved["enabled"] = json!(false);
    capture["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(saved);
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture.to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    // The last livestream's owner, its broadcast still to complete.
    let streaming = json!({ "enabled": true, "targets": [prepared_youtube()] });
    studio.activate_prepared_for_tests(streaming, "s0").await;
    assert_eq!(youtube_transitions(&backend), Vec::<Value>::new());

    // YouTube doesn't take the completion: the cleanup isn't done, and
    // Record is refused before anything starts.
    backend.with(|script| {
        script
            .livestream
            .entry("streamTargets.youtube.transition".to_string())
            .or_default()
            .push_back(Err(RpcError::new(
                "streamTargets.youtube.transition",
                "failed",
                "YouTube did not answer.",
            )));
    });
    let refused = studio.start_recording().await;
    assert!(
        matches!(refused, StartOutcome::Refused { .. }),
        "{refused:?}"
    );
    assert_eq!(backend.count("session.start"), 0);
    assert!(!studio.snapshot().session.start_pending);
    assert_eq!(youtube_transitions(&backend), [json!("complete")]);

    // The next Record finishes it, then starts.
    answer_livestream(
        &backend,
        "streamTargets.youtube.transition",
        json!({ "lifecycleStatus": "complete" }),
    );
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(
        youtube_transitions(&backend),
        [json!("complete"), json!("complete")]
    );
    assert_eq!(backend.count("session.start"), 1);
}

#[tokio::test]
async fn a_stop_that_waited_for_a_go_lives_start_claims_the_owner_the_start_installed() {
    let mut capture = capture_config_with_twitch();
    capture["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(prepared_youtube());
    let backend = Scripted::new();
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture.to_string()),
        );
        script.start_gate = Some(gate.clone());
        script.start_answers.push_back(Ok(live("s1")));
        script
            .stop_answers
            .push_back(Ok(status(RecordingState::Idle, Some("s1"))));
    });
    answer_livestream(
        &backend,
        "streamTargets.youtube.transition",
        json!({ "lifecycleStatus": "complete" }),
    );
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    // What the dialog prepared: the YouTube broadcast alone.
    let mut streaming = capture["streaming"].clone();
    streaming["targets"] = json!([prepared_youtube()]);
    streaming["enabledTargetIds"] = json!(["youtube"]);
    // Stop is pressed while `session.start` is out; the start answers only
    // once the stop waits for it.
    let stop_during_the_start = async {
        while backend.count("session.start") == 0 {
            tokio::task::yield_now().await;
        }
        let release = async {
            while !studio.snapshot().session.stop_pending {
                tokio::task::yield_now().await;
            }
            gate.add_permits(1);
        };
        let (stopped, ()) = tokio::join!(studio.stop(), release);
        stopped
    };
    let ((), stopped) = tokio::join!(
        studio.start_prepared_for_tests(streaming),
        stop_during_the_start
    );
    assert!(stopped);

    // The stop claimed the owner the start installed from its answer: the
    // broadcast is completed, and the activation it overtook never starts.
    assert_eq!(youtube_transitions(&backend), [json!("complete")]);
    let methods = livestream_methods(&backend);
    assert!(
        !methods
            .iter()
            .any(|method| method == "streamTargets.youtube.streamStatus"),
        "{methods:?}"
    );
    assert_eq!(backend.count("session.stop"), 1);
}

// --- The talk show's rejoin after a backend restart (`talkShow.rejoining`) --

#[tokio::test]
async fn a_restarted_backend_puts_the_talk_show_back_in_its_room_and_says_so_meanwhile() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let (keep_open, events) = broadcast::channel::<BackendEvent>(16);
    tokio::spawn({
        let studio = studio.clone();
        async move {
            let _keep_open = keep_open;
            studio.drive(events).await;
        }
    });
    studio.handle_event(ready()).await;
    studio
        .handle_event(cloud_state(talk_show_status("show-7", false)))
        .await;
    assert!(!studio.cloud_now().talk_rejoining);

    // The backend restarts: the new one holds the show as resumable, with
    // this computer's controller renewed, and the room is not open.
    let resumable = json!({
        "phase": "hold",
        "show": { "id": "show-7", "kind": "talk", "resumable": true },
        "controller": { "controllerEpoch": 3 }
    });
    // The bootstrap's reads, then the rejoin's own.
    for _ in 0..4 {
        answer_livestream(&backend, "cloud.status", resumable.clone());
    }
    answer_livestream(
        &backend,
        "cloud.room.resume",
        talk_show_status("show-7", false),
    );
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("cloud.room.resume".to_string(), gate.clone()));
    });
    studio.handle_event(ready()).await;

    // While its resume is out the notice reads "Reconnecting to your show…".
    eventually("the rejoin says so", || studio.cloud_now().talk_rejoining).await;
    gate.add_permits(1);
    eventually("the rejoin ends", || !studio.cloud_now().talk_rejoining).await;
    let resumes = livestream_methods(&backend)
        .iter()
        .filter(|method| *method == "cloud.room.resume")
        .count();
    assert_eq!(resumes, 1, "asked once");
    assert!(
        cloud_outputs(&studio).is_some(),
        "the room is open again: the answer is committed"
    );

    // A reconnect to the backend that still holds the room asks nothing.
    backend.with(|script| {
        script.livestream.remove("cloud.status");
    });
    for _ in 0..4 {
        answer_livestream(&backend, "cloud.status", talk_show_status("show-7", false));
    }
    studio.handle_event(ready()).await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(!studio.cloud_now().talk_rejoining);
    let resumes = livestream_methods(&backend)
        .iter()
        .filter(|method| *method == "cloud.room.resume")
        .count();
    assert_eq!(resumes, 1);
}

// ── The remote-control surface (Stream Deck, the phone remote) ──────────

use videorc_app_core::client::RemoteIntentEnvelope;
use videorc_app_core::studio::remote::copy as remote_copy;

#[tokio::test]
async fn the_driver_publishes_the_remote_surface_and_again_after_a_reconnect() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    // The bootstrap's own writes (the scene library's migration) may move
    // the surface once more; the backend ends up holding what the Studio
    // shows.
    let shown = || serde_json::to_value(studio.remote_surface()).unwrap();
    eventually("the backend holds the Studio's surface", || {
        backend.script.lock().unwrap().remote_surfaces.last() == Some(&shown())
    })
    .await;
    let published = shown();
    assert_eq!(published["state"]["sessionState"], json!("idle"));
    assert_eq!(published["state"]["sessionActive"], json!(false));
    assert!(published["describe"]["layoutPresets"].is_array());

    // (The same body twice is never sent: `remote_tests.rs`.)
    let sent = backend.count("remote.surface.publish");

    // A new backend holds nothing: the same surface goes out again.
    events
        .send(BackendEvent::ConnectionClosed {
            reason: "gone".to_string(),
        })
        .unwrap();
    events.send(ready()).unwrap();
    eventually("the surface is published again", || {
        backend.count("remote.surface.publish") > sent
    })
    .await;
    driver.abort();
}

#[tokio::test]
async fn a_remote_intent_is_run_and_acked() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    eventually("the bootstrap", || studio.snapshot().bootstrapped).await;
    events
        .send(BackendEvent::RemoteIntent(Box::new(RemoteIntentEnvelope {
            intent_id: "intent-1".to_string(),
            intent: json!({ "kind": "recordStop" }),
        })))
        .unwrap();
    eventually("the intent is acked", || {
        backend.count("remote.intent.ack") == 1
    })
    .await;
    assert_eq!(
        backend.script.lock().unwrap().remote_acks,
        [RemoteIntentAckParams {
            intent_id: "intent-1".to_string(),
            ok: false,
            message: Some(remote_copy::NOT_RUNNING.to_string()),
        }]
    );
    driver.abort();
}

/// A takeover as `screens.list` names it.
fn takeover(id: &str) -> videorc_protocol::StreamScreen {
    videorc_protocol::StreamScreen {
        id: id.to_string(),
        name: id.to_string(),
        image_path: format!("/screens/{id}.png"),
        thumbnail_path: None,
        sort_order: 0,
        status: videorc_protocol::StreamScreenStatus::Ready,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
        video: None,
    }
}

/// A launched Studio for a remote's keys.
async fn remote_studio(edit: impl FnOnce(&mut Script)) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let backend = Scripted::new();
    backend.with(edit);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    (backend, studio)
}

/// Runs one intent as the driver does and answers its ack.
async fn press(
    backend: &Scripted,
    studio: &Arc<Studio<Scripted>>,
    intent: Value,
) -> RemoteIntentAckParams {
    studio
        .run_remote_intent(RemoteIntentEnvelope {
            intent_id: "key-1".to_string(),
            intent,
        })
        .await;
    backend
        .script
        .lock()
        .unwrap()
        .remote_acks
        .pop()
        .expect("the intent is acked")
}

fn accepted_ack() -> RemoteIntentAckParams {
    RemoteIntentAckParams {
        intent_id: "key-1".to_string(),
        ok: true,
        message: None,
    }
}

fn refused_ack(message: &str) -> RemoteIntentAckParams {
    RemoteIntentAckParams {
        intent_id: "key-1".to_string(),
        ok: false,
        message: Some(message.to_string()),
    }
}

fn remote_requests(backend: &Scripted) -> Vec<(String, Value)> {
    std::mem::take(&mut backend.script.lock().unwrap().remote_requests)
}

#[tokio::test]
async fn banner_keys_show_hide_and_toggle_a_listed_banner() {
    let (backend, studio) = remote_studio(|script| {
        script.banners = Some(json!([
            { "id": "sale", "name": "Sale", "shown": false },
            { "id": "logo", "name": "Logo", "shown": true }
        ]));
    })
    .await;
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "bannerShow", "bannerId": "sale" })
        )
        .await,
        accepted_ack()
    );
    assert_eq!(
        remote_requests(&backend),
        [("banners.show".to_string(), json!({ "id": "sale" }))]
    );

    // A toggle hides the banner that shows, and shows the hidden one.
    press(
        &backend,
        &studio,
        json!({ "kind": "bannerToggle", "bannerId": "logo" }),
    )
    .await;
    press(
        &backend,
        &studio,
        json!({ "kind": "bannerToggle", "bannerId": "sale" }),
    )
    .await;
    // A hide without an id hides them all.
    press(&backend, &studio, json!({ "kind": "bannerHide" })).await;
    assert_eq!(
        remote_requests(&backend),
        [
            ("banners.hide".to_string(), json!({ "id": "logo" })),
            ("banners.show".to_string(), json!({ "id": "sale" })),
            ("banners.hide".to_string(), json!({})),
        ]
    );

    // A banner the list doesn't have is never sent.
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "bannerShow", "bannerId": "gone" })
        )
        .await,
        refused_ack(remote_copy::BANNER_MISSING)
    );
    assert!(remote_requests(&backend).is_empty());

    // The backend's refusal comes back verbatim.
    backend.with(|script| {
        script.banner_show_refusal =
            Some("banners.show failed: Four banners are showing. Hide one first.".to_string());
    });
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "bannerShow", "bannerId": "sale" })
        )
        .await,
        refused_ack("Four banners are showing. Hide one first.")
    );
}

#[tokio::test]
async fn sound_keys_press_a_sound_on_the_board_and_stop_them() {
    let (backend, studio) = remote_studio(|script| {
        script.sound_ids = Some(vec!["airhorn".to_string()]);
    })
    .await;
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "soundPlay", "soundId": "airhorn" })
        )
        .await,
        accepted_ack()
    );
    press(
        &backend,
        &studio,
        json!({ "kind": "soundStop", "soundId": "airhorn" }),
    )
    .await;
    press(&backend, &studio, json!({ "kind": "soundStop" })).await;
    assert_eq!(
        remote_requests(&backend),
        [
            ("sounds.press".to_string(), json!({ "id": "airhorn" })),
            ("sounds.stop".to_string(), json!({ "id": "airhorn" })),
            ("sounds.stop".to_string(), json!({})),
        ]
    );
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "soundPlay", "soundId": "gone" })
        )
        .await,
        refused_ack(remote_copy::SOUND_MISSING)
    );
    assert!(remote_requests(&backend).is_empty());
}

#[tokio::test]
async fn takeover_keys_put_a_listed_takeover_on_air_and_clear_it() {
    let (backend, studio) = remote_studio(|script| {
        script.takeovers = vec!["brb".to_string()];
    })
    .await;
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "takeoverShow", "assetId": "brb" })
        )
        .await,
        accepted_ack()
    );
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "takeoverHide" })).await,
        accepted_ack()
    );
    assert_eq!(
        remote_requests(&backend),
        [
            ("screens.activate".to_string(), json!({ "screenId": "brb" })),
            ("screens.clear".to_string(), Value::Null),
        ]
    );
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "takeoverShow", "assetId": "gone" })
        )
        .await,
        refused_ack(remote_copy::TAKEOVER_MISSING)
    );
    assert!(remote_requests(&backend).is_empty());
}

#[tokio::test]
async fn hide_screen_keys_hide_show_and_toggle_the_screen() {
    let (backend, studio) = remote_studio(|_| {}).await;
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "screenHide" })).await,
        accepted_ack()
    );
    // Hidden: the toggle shows it again.
    press(&backend, &studio, json!({ "kind": "screenHideToggle" })).await;
    press(&backend, &studio, json!({ "kind": "screenHideToggle" })).await;
    press(&backend, &studio, json!({ "kind": "screenShow" })).await;
    assert_eq!(
        remote_requests(&backend),
        [
            ("screen.hide".to_string(), json!({ "reason": "you" })),
            ("screen.show".to_string(), Value::Null),
            ("screen.hide".to_string(), json!({ "reason": "you" })),
            ("screen.show".to_string(), Value::Null),
        ]
    );
}

fn hide_request() -> (String, Value) {
    ("screen.hide".to_string(), json!({ "reason": "you" }))
}

fn show_request() -> (String, Value) {
    ("screen.show".to_string(), Value::Null)
}

/// Every press runs on its own task, so the runtime may start them in any
/// order; the order they were pressed in is the order they go out in.
#[tokio::test]
async fn hide_and_show_presses_go_out_in_the_order_they_were_pressed() {
    let (backend, studio) = remote_studio(|_| {}).await;
    let (hide, show) = (studio.screen_privacy_turn(), studio.screen_privacy_turn());
    // The later press's task runs first.
    let (shown, hidden) = tokio::join!(
        studio.press_screen_privacy(show, ScreenPrivacyPress::hidden(false)),
        studio.press_screen_privacy(hide, ScreenPrivacyPress::hidden(true)),
    );
    assert!(shown.is_ok() && hidden.is_ok());
    assert_eq!(remote_requests(&backend), [hide_request(), show_request()]);
}

/// A toggle reads the state first. A hide pressed while it reads goes out
/// after what the toggle decided, never before it.
#[tokio::test]
async fn a_toggle_never_shows_the_screen_after_a_hide_pressed_later() {
    let answers = Arc::new(Semaphore::new(0));
    let (backend, studio) = remote_studio(|script| {
        script.screen_hidden = true;
        script.privacy_answers_held = Some(answers.clone());
    })
    .await;
    let (toggle, hide) = (studio.screen_privacy_turn(), studio.screen_privacy_turn());
    let (toggled, hidden, ()) = tokio::join!(
        studio.press_screen_privacy(toggle, ScreenPrivacyPress::Toggle),
        studio.press_screen_privacy(hide, ScreenPrivacyPress::hidden(true)),
        async {
            tokio::task::yield_now().await;
            answers.add_permits(3);
        },
    );
    assert!(toggled.is_ok() && hidden.is_ok());
    assert_eq!(remote_requests(&backend), [show_request(), hide_request()]);
}

/// Two quick toggles on a hidden screen are a show, then a hide: the second
/// reads what the first one left.
#[tokio::test]
async fn two_quick_toggles_undo_each_other() {
    let answers = Arc::new(Semaphore::new(0));
    let (backend, studio) = remote_studio(|script| {
        script.screen_hidden = true;
        script.privacy_answers_held = Some(answers.clone());
    })
    .await;
    let (first, second) = (studio.screen_privacy_turn(), studio.screen_privacy_turn());
    let (first, second, ()) = tokio::join!(
        studio.press_screen_privacy(first, ScreenPrivacyPress::Toggle),
        studio.press_screen_privacy(second, ScreenPrivacyPress::Toggle),
        async {
            tokio::task::yield_now().await;
            answers.add_permits(4);
        },
    );
    assert!(first.is_ok() && second.is_ok());
    assert_eq!(remote_requests(&backend), [show_request(), hide_request()]);
}

/// A press follows the ones before it once they are sent; it never waits
/// for the engine to answer them, and one that gave up holds nothing back.
#[tokio::test]
async fn a_press_never_waits_for_the_answer_to_the_one_before() {
    let answers = Arc::new(Semaphore::new(0));
    let (backend, studio) = remote_studio(|script| {
        script.privacy_answers_held = Some(answers.clone());
    })
    .await;
    drop(studio.screen_privacy_turn());
    let (show, hide) = (studio.screen_privacy_turn(), studio.screen_privacy_turn());
    let both = async {
        tokio::join!(
            studio.press_screen_privacy(show, ScreenPrivacyPress::hidden(false)),
            studio.press_screen_privacy(hide, ScreenPrivacyPress::hidden(true)),
        )
    };
    let unanswered = tokio::time::timeout(std::time::Duration::from_millis(50), both).await;
    assert!(unanswered.is_err(), "nothing was answered yet");
    assert_eq!(remote_requests(&backend), [show_request(), hide_request()]);
}

/// Follow shows the screen once the password manager is gone, but a hide the
/// streamer pressed just before stays, though Follow has not heard of it.
#[tokio::test]
async fn follow_never_shows_the_screen_over_a_hide_the_streamer_pressed() {
    let password_manager =
        ScreenPrivacyPress::Hide(videorc_protocol::ScreenPrivacyReason::PasswordManager);
    let (backend, studio) = remote_studio(|_| {}).await;
    let press = |press| {
        let turn = studio.screen_privacy_turn();
        studio.press_screen_privacy(turn, press)
    };
    press(password_manager).await.unwrap();
    press(ScreenPrivacyPress::hidden(true)).await.unwrap();
    press(ScreenPrivacyPress::ShowAfterPasswordManager)
        .await
        .unwrap();
    assert!(backend.script.lock().unwrap().screen_hidden);
    remote_requests(&backend);
    // Only the password manager's own hide is undone.
    press(ScreenPrivacyPress::Show).await.unwrap();
    press(password_manager).await.unwrap();
    press(ScreenPrivacyPress::ShowAfterPasswordManager)
        .await
        .unwrap();
    assert!(!backend.script.lock().unwrap().screen_hidden);
}

/// The menu bar's Show screen: the hide its menu opened on, never a newer one,
/// however far behind the menu is.
#[tokio::test]
async fn a_show_for_one_hide_never_ends_a_later_one() {
    let (backend, studio) = remote_studio(|_| {}).await;
    let press = |press| {
        let turn = studio.screen_privacy_turn();
        studio.press_screen_privacy(turn, press)
    };
    let generation = |answer: Value| answer["generation"].as_u64().unwrap();
    let first = generation(press(ScreenPrivacyPress::hidden(true)).await.unwrap());
    press(ScreenPrivacyPress::Show).await.unwrap();
    let second = generation(press(ScreenPrivacyPress::hidden(true)).await.unwrap());
    assert_ne!(first, second);
    press(ScreenPrivacyPress::ShowGeneration(first))
        .await
        .unwrap();
    assert!(backend.script.lock().unwrap().screen_hidden, "still hidden");
    press(ScreenPrivacyPress::ShowGeneration(second))
        .await
        .unwrap();
    assert!(!backend.script.lock().unwrap().screen_hidden);
}

#[tokio::test]
async fn a_layout_key_switches_to_the_first_scene_with_that_layout() {
    let (backend, studio) = scenes_studio(capture_config_with_camera()).await;
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-camera")
    );
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "sceneApply", "layoutPreset": "screen-only" })
        )
        .await,
        accepted_ack()
    );
    settled(&studio).await;
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-only")
    );
    let commits = layout_commits(&backend);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].1["layout"]["layoutPreset"], "screen-only");

    // By id, as the scene keys send it.
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "sceneApply", "sceneId": "default-screen-camera" })
        )
        .await,
        accepted_ack()
    );
    settled(&studio).await;
    assert_eq!(
        studio.snapshot().scenes.on_stream_id.as_deref(),
        Some("default-screen-camera")
    );

    // A screen the device list doesn't have.
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "sceneApply", "screenId": "screen:screencapturekit:9" })
        )
        .await,
        refused_ack(remote_copy::SCREEN_MISSING)
    );
}

fn backend_event(event: &str, payload: Value) -> BackendEvent {
    BackendEvent::Untyped {
        event: event.to_string(),
        payload,
    }
}

fn surface(studio: &Studio<Scripted>) -> Value {
    serde_json::to_value(studio.remote_surface()).unwrap()
}

#[tokio::test]
async fn the_surface_reads_its_lists_once_and_then_follows_their_events() {
    let (_backend, studio) = remote_studio(|script| {
        script.takeovers = vec!["brb".to_string()];
        script.banners = Some(json!([
            { "id": "sale", "name": "Sale", "shown": true, "imageFile": "sale.png" }
        ]));
        script.sound_ids = Some(vec!["airhorn".to_string()]);
        script.screen_hidden = true;
        script.cohost = Some(json!({ "enabled": true }));
    })
    .await;
    studio.read_remote_lists().await;
    let read = surface(&studio);
    assert_eq!(
        read["describe"]["takeovers"],
        json!([{ "id": "brb", "name": "brb" }])
    );
    assert_eq!(
        read["describe"]["banners"],
        json!([{ "id": "sale", "name": "Sale", "shown": true }])
    );
    assert_eq!(
        read["describe"]["sounds"],
        json!([{ "id": "airhorn", "name": "airhorn", "playing": false }])
    );
    assert_eq!(read["state"]["screenHidden"], json!(true));
    assert_eq!(read["state"]["buddyLive"], json!(true));
    assert_eq!(read["state"]["activeTakeoverId"], json!(null));

    // Pushed: each event is the truth, and a later read on the same
    // connection never takes it back.
    for (event, payload) in [
        ("screens.changed", json!([])),
        (
            "screens.active.changed",
            json!({ "id": "brb", "name": "brb" }),
        ),
        (
            "banners.changed",
            json!([{ "id": "sale", "name": "Sale", "shown": false }]),
        ),
        (
            "sounds.playback",
            json!({ "voices": [{ "voiceId": "v1", "soundId": "airhorn" }] }),
        ),
        (
            "screen.privacy.changed",
            json!({ "hidden": false, "generation": 3 }),
        ),
    ] {
        studio.handle_event(backend_event(event, payload)).await;
    }
    studio.read_remote_lists().await;
    let pushed = surface(&studio);
    assert_eq!(pushed["describe"]["takeovers"], json!([]));
    assert_eq!(pushed["state"]["activeTakeoverId"], json!("brb"));
    assert_eq!(pushed["describe"]["banners"][0]["shown"], json!(false));
    assert_eq!(pushed["describe"]["sounds"][0]["playing"], json!(true));
    assert_eq!(pushed["state"]["screenHidden"], json!(false));

    // A new connection reads afresh; nothing plays on it yet.
    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "gone".to_string(),
        })
        .await;
    studio.handle_event(ready()).await;
    studio.read_remote_lists().await;
    let again = surface(&studio);
    assert_eq!(again["describe"], read["describe"]);
    for field in ["screenHidden", "buddyLive", "activeTakeoverId"] {
        assert_eq!(again["state"][field], read["state"][field], "{field}");
    }
}

#[tokio::test]
async fn the_driver_reads_the_lists_after_the_bootstrap() {
    let backend = Scripted::new();
    backend.with(|script| script.takeovers = vec!["brb".to_string()]);
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    eventually("the backend holds the takeovers", || {
        backend
            .script
            .lock()
            .unwrap()
            .remote_surfaces
            .last()
            .is_some_and(|published| {
                published["describe"]["takeovers"] == json!([{ "id": "brb", "name": "brb" }])
            })
    })
    .await;
    driver.abort();
}

/// An `entitlements.get` answer with Sidekick Live in the plan.
fn sidekick_plan() -> Value {
    json!({
        "schemaVersion": 1,
        "tier": "premium",
        "source": "creem",
        "capabilities": [{ "featureId": "live-cohost", "state": "enabled" }],
        "limits": {
            "recording": { "maxWidth": 3840, "maxHeight": 2160, "maxFps": 60 },
            "streaming": {
                "maxWidth": 1920, "maxHeight": 1080, "maxFps": 60,
                "maxBitrateKbps": 6000, "maxDestinations": 4
            }
        }
    })
}

fn said_ack(message: &str) -> RemoteIntentAckParams {
    RemoteIntentAckParams {
        intent_id: "key-1".to_string(),
        ok: true,
        message: Some(message.to_string()),
    }
}

#[tokio::test]
async fn sidekick_keys_check_the_plan_and_the_consent_only_to_turn_it_on() {
    use videorc_app_core::studio::remote_app::buddy_copy;

    // The settings never read: "Loading".
    let (backend, studio) = remote_studio(|_| {}).await;
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveOn" })).await,
        refused_ack(buddy_copy::LOADING)
    );

    // No plan: Premium's lock. Then the plan, without Cloud AI's consent.
    let (backend, studio) = remote_studio(|script| {
        script.cohost = Some(json!({ "enabled": false, "listen": true }));
    })
    .await;
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveOn" })).await,
        refused_ack(buddy_copy::PREMIUM)
    );
    backend.with(|script| script.entitlements = Some(sidekick_plan()));
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveToggle" })).await,
        refused_ack(buddy_copy::CONSENT)
    );
    // Off is always allowed, and already off saves nothing.
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveOff" })).await,
        said_ack(buddy_copy::OFF)
    );
    assert!(remote_requests(&backend).is_empty());

    // Premium and the consent: on, then the toggle turns it off.
    let (backend, studio) = remote_studio(|script| {
        script.cohost = Some(json!({ "enabled": false, "listen": true }));
        script.entitlements = Some(sidekick_plan());
        script
            .settings
            .insert(keys::AI_CONSENT.to_string(), Value::String("1".to_string()));
    })
    .await;
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveOn" })).await,
        said_ack(buddy_copy::ON)
    );
    assert_eq!(surface(&studio)["state"]["buddyLive"], json!(true));
    assert_eq!(
        press(&backend, &studio, json!({ "kind": "buddyLiveToggle" })).await,
        said_ack(buddy_copy::OFF)
    );
    assert_eq!(surface(&studio)["state"]["buddyLive"], json!(false));
    // `enabled` alone: never the microphone.
    assert_eq!(
        remote_requests(&backend),
        [
            (
                "cohost.settings.set".to_string(),
                json!({ "enabled": true })
            ),
            (
                "cohost.settings.set".to_string(),
                json!({ "enabled": false })
            ),
        ]
    );
}

#[tokio::test]
async fn window_keys_reach_the_app_and_without_it_ask_for_an_update() {
    use videorc_app_core::studio::remote::accepted;
    use videorc_app_core::studio::remote_app::{AppRemoteAction, RemoteWindow};

    let (backend, studio) = remote_studio(|_| {}).await;
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "windowFront", "window": "notes" })
        )
        .await,
        refused_ack(remote_copy::UNSUPPORTED)
    );
    let (listener, mut keys) = tokio::sync::mpsc::unbounded_channel();
    studio.set_remote_app_listener(Some(listener));
    let app = tokio::spawn(async move {
        let key = keys.recv().await.expect("a key");
        let action = key.action.clone();
        key.answer(accepted());
        action
    });
    assert_eq!(
        press(
            &backend,
            &studio,
            json!({ "kind": "windowFront", "window": "comments" })
        )
        .await,
        accepted_ack()
    );
    assert_eq!(
        app.await.unwrap(),
        AppRemoteAction::WindowFront(RemoteWindow::Comments)
    );
}

// ── A takeover's microphone mute (`studio::takeover_mute`) ──────────────

const TAKEOVER_RECORD: &str = "videorc.screenTakeoverMuteOwnership.v1";

fn stored_record(backend: &Scripted) -> Option<Value> {
    backend
        .script
        .lock()
        .unwrap()
        .settings
        .get(TAKEOVER_RECORD)
        .cloned()
}

fn takeover_event(payload: Value) -> BackendEvent {
    BackendEvent::Untyped {
        event: "screens.active.changed".to_string(),
        payload,
    }
}

#[tokio::test]
async fn a_relaunch_releases_the_mute_a_takeover_left() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(json!({ "audio": { "microphoneMuted": true } }).to_string()),
        );
        script.settings.insert(
            TAKEOVER_RECORD.to_string(),
            Value::String(json!({ "priorMicrophoneMuted": false }).to_string()),
        );
    });
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    // The backend retired the last run's takeover: the read says none.
    eventually("the record is released", || {
        stored_record(&backend).is_none()
    })
    .await;
    assert_eq!(stored_audio(&backend)["microphoneMuted"], json!(false));
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);
    driver.abort();
}

#[tokio::test]
async fn a_takeover_on_air_mutes_the_microphone_and_gives_it_back() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    eventually("the bootstrap", || studio.snapshot().bootstrapped).await;
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);

    events
        .send(takeover_event(
            json!({ "id": "brb", "name": "Be right back" }),
        ))
        .unwrap();
    eventually("the takeover mutes", || {
        studio.snapshot().settings.capture.audio.microphone_muted
            && stored_record(&backend).is_some()
    })
    .await;
    assert_eq!(
        stored_record(&backend),
        Some(Value::String(
            json!({ "priorMicrophoneMuted": false }).to_string()
        ))
    );

    events.send(takeover_event(Value::Null)).unwrap();
    eventually("the takeover gives the mute back", || {
        !studio.snapshot().settings.capture.audio.microphone_muted
            && stored_record(&backend).is_none()
    })
    .await;
    driver.abort();
}

#[tokio::test]
async fn a_microphone_muted_before_the_takeover_stays_muted_after_it() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(json!({ "audio": { "microphoneMuted": true } }).to_string()),
        );
    });
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    events.send(ready()).unwrap();
    eventually("the bootstrap", || studio.snapshot().bootstrapped).await;
    events.send(takeover_event(json!({ "id": "brb" }))).unwrap();
    eventually("the record", || stored_record(&backend).is_some()).await;
    assert_eq!(
        stored_record(&backend),
        Some(Value::String(
            json!({ "priorMicrophoneMuted": true }).to_string()
        ))
    );
    events.send(takeover_event(Value::Null)).unwrap();
    eventually("the record is released", || {
        stored_record(&backend).is_none()
    })
    .await;
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);
    driver.abort();
}

/// 0.39.11 on a PC without a camera: Screen set to None and a microphone is a
/// voice take, whether no camera was ever there or the saved one is
/// unplugged. Record starts it with nobody picking Off for a camera.
#[tokio::test]
async fn a_voice_take_starts_on_a_computer_with_no_camera() {
    for camera in [
        json!({}),
        json!({ "cameraId": "camera:gone", "cameraName": "Desk Cam" }),
    ] {
        let backend = Scripted::new();
        let mut sources = json!({ "captureOff": true, "microphoneId": "microphone:1" });
        sources
            .as_object_mut()
            .unwrap()
            .extend(camera.as_object().unwrap().clone());
        backend.with(|script| {
            script.device_ids = Some(vec!["microphone:1".to_string()]);
            script.settings.insert(
                keys::CAPTURE_CONFIG.to_string(),
                Value::String(
                    json!({ "sources": sources, "layout": { "layoutPreset": "screen-camera" } })
                        .to_string(),
                ),
            );
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        let snapshot = studio.snapshot();
        let in_use = &snapshot.settings.capture_doc["sources"];
        assert_eq!(in_use.get("cameraId").and_then(Value::as_str), None);
        assert_ne!(in_use["cameraOff"], true, "nobody picked Off");
        assert_eq!(
            studio.start_recording().await,
            StartOutcome::Started,
            "{camera}"
        );
        assert_eq!(backend.count("session.start"), 1, "{camera}");
    }
}

// Owner 2026-11-27: Images must answer a click even on a fresh profile.
#[tokio::test]
async fn images_backgrounds_apply_without_capture_sources_and_remove_quietly() {
    let (backend, studio) = scenes_studio(json!({
        "sources": {"captureOff": true, "cameraOff": true}
    }))
    .await;
    backend.with(|script| script.device_ids = Some(vec![]));
    let mut notices = studio.notices();
    for id in ["live-silk-satin", "builtin-bg-01"] {
        assert!(
            studio
                .set_working_background(Some(&json!({"assetId": id})))
                .await
        );
        settled(&studio).await;
        assert_eq!(
            studio.snapshot().scenes.working_background.unwrap()["assetId"],
            id
        );
        let commits = layout_commits(&backend);
        let (_, sent) = commits.last().unwrap();
        assert_eq!(sent["background"]["assetId"], id);
        assert_eq!(sent["sources"]["captureOff"], true);
        assert_eq!(sent["sources"]["cameraOff"], true);
    }
    assert!(studio.set_working_background(None).await);
    settled(&studio).await;
    assert!(studio.snapshot().scenes.working_background.is_none());
    assert!(
        said(&mut notices).is_empty(),
        "successful background edits never toast"
    );
    assert_eq!(backend.count("session.start"), 0);
}

#[tokio::test]
async fn images_background_refusal_keeps_the_selection_and_explains_why() {
    let (backend, studio) = scenes_studio(json!({
        "sources": {"captureOff": true, "cameraOff": true}
    }))
    .await;
    assert!(
        studio
            .set_working_background(Some(&json!({"assetId": "builtin-bg-01"})))
            .await
    );
    settled(&studio).await;
    let before = studio.snapshot().scenes.working_background;
    let mut notices = studio.notices();
    backend.with(|script| {
        script.apply_failures.push_back((
            RpcError::new(
                "scene.layout.apply_preview",
                "layout-screen-not-ready",
                "private engine detail",
            ),
            false,
        ))
    });
    assert!(
        !studio
            .set_working_background(Some(&json!({"assetId": "live-silk-satin"})))
            .await
    );
    settled(&studio).await;
    assert_eq!(studio.snapshot().scenes.working_background, before);
    let notice = notices.try_recv().unwrap();
    let notice = notice.notice().unwrap();
    assert_eq!(
        notice.description.as_deref(),
        Some("Your screen isn't sending video. Check it in Sources, then try again.")
    );
    assert!(!notice.title.contains("private engine detail"));
    assert!(
        !notice
            .description
            .as_deref()
            .unwrap_or_default()
            .contains("private engine detail")
    );
}

/// #2491 owner run: a fresh profile's Screen + camera scene with no screen
/// picked refuses every background. The Images page gets the reason in the
/// streamer's words and the code it picks its button by, never the
/// backend's own sentence.
#[tokio::test]
async fn images_background_without_a_screen_says_to_pick_one() {
    let (backend, studio) = scenes_studio(json!({
        "sources": {"captureOff": true, "cameraOff": true}
    }))
    .await;
    backend.with(|script| {
        script.apply_failures.push_back((
            RpcError::new(
                "scene.layout.apply_preview",
                "layout-screen-not-selected",
                "Layout preset ScreenCamera needs a screen or window, but none is selected.",
            ),
            false,
        ))
    });
    let refusal = studio
        .apply_working_background(Some(&json!({"assetId": "live-silk-satin"})))
        .await
        .unwrap_err();
    assert_eq!(refusal.code, "layout-screen-not-selected");
    assert_eq!(
        refusal.reason,
        "This scene needs a screen or window. Pick one in Sources, or choose a camera-only scene."
    );
    settled(&studio).await;
    assert!(studio.snapshot().scenes.working_background.is_none());

    // The next background that lands is no refusal, and an invalid one
    // names itself.
    assert_eq!(
        studio
            .apply_working_background(Some(&json!({"assetId": "builtin-bg-01"})))
            .await,
        Ok(())
    );
    let invalid = studio
        .apply_working_background(Some(&json!({"assetId": "../missing"})))
        .await
        .unwrap_err();
    assert_eq!(invalid.code, "background-invalid");
}

#[tokio::test]
async fn images_invalid_background_is_refused_with_an_answer() {
    let (backend, studio) =
        scenes_studio(json!({"sources": {"captureOff": true, "cameraOff": true}})).await;
    let count = layout_commits(&backend).len();
    let mut notices = studio.notices();
    assert!(
        !studio
            .set_working_background(Some(&json!({"assetId": "../missing"})))
            .await
    );
    assert_eq!(layout_commits(&backend).len(), count);
    assert_eq!(said(&mut notices)[0].0, "Couldn't apply the background");
}

#[tokio::test]
async fn images_background_while_disconnected_explains_reconnection() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut notices = studio.notices();
    assert!(
        !studio
            .set_working_background(Some(&json!({"assetId": "builtin-bg-01"})))
            .await
    );
    assert!(layout_commits(&backend).is_empty());
    assert!(studio.snapshot().scenes.working_background.is_none());
    assert_eq!(said(&mut notices)[0].0, "Videorc is reconnecting");
}

/// I14 (review 2026-11-28): "Go live without captions" (the dialog's, or an
/// agent's `withoutCaptions`) lasts the start it was chosen for and the
/// session that start began, so the captions runtime stays off for it; it
/// ends with that session (`suppressCaptionsForSession` clears once the
/// attempted session is idle again), and a cancelled Go Live clears it.
#[tokio::test]
async fn a_captions_skip_lasts_the_session_it_started_and_ends_with_it() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio.set_test_pattern(true).await.unwrap();
    assert!(!studio.snapshot().captions_suppressed_for_session);

    studio.set_captions_suppressed_for_session(true);
    assert!(studio.snapshot().captions_suppressed_for_session);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert!(
        studio.snapshot().captions_suppressed_for_session,
        "the session the start began keeps it"
    );
    stop_to_idle(&studio).await;
    assert!(
        !studio.snapshot().captions_suppressed_for_session,
        "it ended with that session"
    );

    studio.set_captions_suppressed_for_session(true);
    studio.cancel_go_live().await;
    assert!(!studio.snapshot().captions_suppressed_for_session);
}

/// P833 (plan 088 S6): a host that can't encode the recording and the stream
/// apart goes live on one shared encode instead of refusing. The rejected
/// split is planned again at the destinations' profile, the recording
/// follows it for this session (saved Output untouched), and `session.start`
/// carries that profile.
#[tokio::test]
async fn a_rejected_split_goes_live_on_one_shared_encode_at_the_streams_profile() {
    let mut config = capture_config_with_twitch();
    config["streamEnabled"] = json!(true);
    config["sources"] = capture_config_with_camera()["sources"].clone();
    config["streaming"]["defaultOutputPreset"] = json!("stream-safe-1080p30");
    config["video"] = json!({
        "preset": "tutorial-1440p30", "width": 2560, "height": 1440, "fps": 30, "bitrateKbps": 8000
    });
    let (backend, studio) = scenes_studio(config).await;
    let preflight = json!({
        "valid": true,
        "destinations": [{
            "targetId": "twitch", "platform": "twitch", "label": "Twitch",
            "authMode": "manual-rtmp", "ready": true, "message": "",
            "chatRead": "unavailable", "chatWrite": "unavailable", "chatMessage": "",
        }],
        "issues": [],
    });
    let video = |w: u32, h: u32, kbps: u32, preset: &str| json!({ "preset": preset, "width": w, "height": h, "fps": 30, "bitrateKbps": kbps });
    backend.with(|script| {
        let probes = script
            .livestream
            .entry("stream.output.topology.probe".to_string())
            .or_default();
        // The split the plan asks for first: the raw-frame bridge has no
        // second encoder.
        probes.push_back(Ok(json!({
            "streamProfile": video(1920, 1080, 6000, "stream-safe-1080p30"),
            "recordingProfile": video(2560, 1440, 8000, "tutorial-1440p30"),
            "outputRoles": ["recording", "stream"],
            "effectiveBridgeOutput": "raw-yuv420p",
            "effectiveEncodeBackend": "video-toolbox",
            "probeState": "passed",
        })));
        // One shared encode at the stream's profile holds.
        probes.push_back(Ok(json!({
            "streamProfile": video(1920, 1080, 6000, "stream-safe-1080p30"),
            "recordingProfile": video(1920, 1080, 6000, "stream-safe-1080p30"),
            "outputRoles": ["shared"],
            "effectiveBridgeOutput": "raw-yuv420p",
            "effectiveEncodeBackend": "video-toolbox",
            "probeState": "passed",
        })));
        let validate = script
            .livestream
            .entry("streamTargets.confirmation.validate".to_string())
            .or_default();
        validate.push_back(Ok(preflight.clone()));
        validate.push_back(Ok(preflight.clone()));
    });

    studio.open_go_live().await;
    let state = studio.go_live_now();
    assert!(
        state.open,
        "the dialog opens instead of refusing: {state:?}"
    );
    let output = state.session_output.clone().expect("a settled output");
    assert_eq!(output.reason, None);
    let shared = output
        .shared_fallback
        .clone()
        .expect("the recording follows");
    assert_eq!(
        (shared.width, shared.height, shared.bitrate_kbps),
        (1920, 1080, 6000)
    );

    studio.confirm_go_live(false).await;
    let started = backend.script.lock().unwrap().started_with.clone();
    assert_eq!(started.len(), 1, "one start");
    let recording = &started[0].output.video;
    assert_eq!(
        (recording.width, recording.height, recording.bitrate_kbps),
        (1920, 1080, 6000),
        "the recording rides the stream's one encode"
    );
    // Asked twice in all: the split, then the shared plan (remembered for
    // the confirm's settle).
    assert_eq!(
        livestream_methods(&backend)
            .iter()
            .filter(|method| *method == "stream.output.topology.probe")
            .count(),
        2
    );
    // The saved Output is untouched.
    assert_eq!(studio.snapshot().settings.capture.video.height, 1440);
}

/// P833 (plan 090 D2): a CPU compositor with no measured room for the
/// untouched default steps the stream down. The second check asks at the
/// stepped profile, the platforms are prepared and `session.start` records
/// and streams at it, the notice says so, and a Retry after a refused start
/// sends that same stepped profile (never the saved Output).
#[tokio::test]
async fn a_cpu_compositor_without_room_steps_the_stream_down_and_retry_keeps_it() {
    use videorc_app_core::livestream::golive::Preflight;

    let mut config = capture_config_with_twitch();
    config["streamEnabled"] = json!(true);
    config["sources"] = capture_config_with_camera()["sources"].clone();
    // The shipped default, never picked: a headroom step-down may move it.
    config["streaming"]["defaultOutputPreset"] = json!("tutorial-1080p30");
    config["video"] = json!({
        "preset": "tutorial-1080p30", "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 6000
    });
    let (backend, studio) = scenes_studio(config).await;
    let video = |preset: &str, w: u32, h: u32, kbps: u32| json!({ "preset": preset, "width": w, "height": h, "fps": 30, "bitrateKbps": kbps });
    // The check measured a CPU compositor that held 1080p30 as a Record,
    // with no rung of the room going live needs.
    let performance = serde_json::from_value(json!({
        "running": false, "stale": false,
        "result": {
            "capabilityKey": "performance-check-v2:test", "checkedAt": "2026-12-03T00:00:00Z",
            "appVersion": "0.0.0", "durationMs": 1, "belowFloor": false,
            "recommended": video("tutorial-1080p30", 1920, 1080, 6000),
            "rungs": [{ "video": video("tutorial-1080p30", 1920, 1080, 6000),
                        "verdict": "passed", "compositorBackend": "cpu", "reasons": [] }],
        },
    }))
    .unwrap();
    studio.seed_go_live_for_smoke(
        Preflight::default(),
        None,
        None,
        None,
        Some(performance),
        None,
    );
    studio.cancel_go_live().await;

    let preflight = json!({
        "valid": true,
        "destinations": [{
            "targetId": "twitch", "platform": "twitch", "label": "Twitch",
            "authMode": "manual-rtmp", "ready": true, "message": "",
            "chatRead": "unavailable", "chatWrite": "unavailable", "chatMessage": "",
        }],
        "issues": [],
    });
    let shared = |profile: Value| {
        json!({
            "streamProfile": profile, "recordingProfile": profile, "outputRoles": ["shared"],
            "effectiveBridgeOutput": "nv12", "effectiveEncodeBackend": "video-toolbox",
            "probeState": "not-required",
        })
    };
    backend.with(|script| {
        let probes = script
            .livestream
            .entry("stream.output.topology.probe".to_string())
            .or_default();
        probes.push_back(Ok(shared(video("tutorial-1080p30", 1920, 1080, 6000))));
        probes.push_back(Ok(shared(video("tutorial-720p30", 1280, 720, 4000))));
        let validate = script
            .livestream
            .entry("streamTargets.confirmation.validate".to_string())
            .or_default();
        validate.push_back(Ok(preflight.clone()));
        validate.push_back(Ok(preflight.clone()));
        // The first start is refused; the Retry goes.
        script.start_answers.push_back(Err(RpcError::new(
            "session.start",
            "session-start-failed",
            "The encoder didn't start.",
        )));
    });

    studio.open_go_live().await;
    let state = studio.go_live_now();
    assert!(state.open, "{state:?}");
    let stepped = state
        .session_output
        .as_ref()
        .and_then(|output| output.stepped_down.clone())
        .expect("a step-down");
    assert_eq!((stepped.video.width, stepped.video.height), (1280, 720));
    let probes: Vec<Value> = backend
        .script
        .lock()
        .unwrap()
        .livestream_calls
        .iter()
        .filter(|(method, _)| method == "stream.output.topology.probe")
        .map(|(_, params)| params.clone())
        .collect();
    assert_eq!(probes.len(), 2, "the saved request, then the stepped one");
    assert_eq!(probes[1]["streamProfile"]["height"], json!(720));

    let mut notices = studio.notices();
    studio.confirm_go_live(false).await;
    let titles = shown_titles(&mut notices);
    assert!(
        titles.iter().any(|t| t == "Streaming at 720p · 30 fps"),
        "{titles:?}"
    );
    let started = backend.script.lock().unwrap().started_with.clone();
    assert_eq!(started.len(), 1);
    let at_720 = |params: &videorc_protocol::StartSessionParams| {
        let video = &params.output.video;
        // The Studio's saved streaming also lists its default (off)
        // destinations: the Twitch one is the one going live.
        let streaming = serde_json::to_value(&params.streaming).unwrap();
        let twitch = streaming["targets"]
            .as_array()
            .and_then(|targets| targets.iter().find(|t| t["id"] == "twitch"))
            .cloned()
            .expect("the Twitch destination");
        (
            (video.width, video.height, video.bitrate_kbps),
            twitch["outputPreset"].clone(),
            twitch["outputBitrateKbps"].clone(),
        )
    };
    assert_eq!(
        at_720(&started[0]),
        ((1280, 720, 4000), json!("tutorial-720p30"), json!(4000)),
        "the recording shares the stepped encode, the prepared target carries it"
    );
    let failure = studio.snapshot().session.start_failure.expect("refused");
    assert_eq!(failure.kind, SessionStartFailureKind::Live);

    // Retry re-runs the exact start: the stepped profile again.
    assert_eq!(studio.retry_start().await, StartOutcome::Started);
    let started = backend.script.lock().unwrap().started_with.clone();
    assert_eq!(started.len(), 2);
    assert_eq!(
        at_720(&started[1]),
        ((1280, 720, 4000), json!("tutorial-720p30"), json!(4000))
    );
    assert_eq!(
        studio.snapshot().settings.capture.video.height,
        1080,
        "saved Output untouched"
    );
    // Two checks in all: the confirm's settle reused both answers.
    assert_eq!(
        livestream_methods(&backend)
            .iter()
            .filter(|method| *method == "stream.output.topology.probe")
            .count(),
        2
    );
}

/// W175: the saved scene's captures, started by the Studio at launch on
/// every platform (Electron's launch `refreshPreview`), with first-run
/// setup closed and no pick made.
async fn launch_studio(
    config: Value,
) -> (
    Arc<Scripted>,
    Arc<Studio<Scripted>>,
    tokio::sync::watch::Sender<bool>,
) {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
    });
    let studio = new_studio(&backend);
    // Setup is open (or not yet decided) at launch.
    let (workspace, surface) = tokio::sync::watch::channel(false);
    tokio::spawn({
        let studio = studio.clone();
        async move { studio.follow_launch_captures(surface, |shown| *shown).await }
    });
    (backend, studio, workspace)
}

/// Waits for `method` to have been sent `count` times, then a little more
/// to catch an extra send.
async fn sent_times(backend: &Scripted, method: &str, count: usize) {
    for _ in 0..400 {
        if backend.count(method) >= count {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(backend.count(method), count, "{method}");
}

fn screen_and_camera() -> Value {
    let mut config = capture_config_with_camera();
    config["layout"] = json!({"layoutPreset": "screen-camera"});
    config
}

fn camera_status(status: DeviceStatus) -> BackendEvent {
    let mut list = devices(&["camera:1", "screen:screencapturekit:1"]);
    list.devices[0].status = status;
    BackendEvent::DevicesChanged(Box::new(list))
}

#[tokio::test]
async fn the_saved_scenes_camera_starts_at_launch_once_setup_closes() {
    let (backend, studio, workspace) = launch_studio(screen_and_camera()).await;
    studio.handle_event(ready()).await;
    assert!(studio.snapshot().sources.devices_known);
    // Never under first-run setup.
    sent_times(&backend, "preview.camera.start", 0).await;

    workspace.send(true).unwrap();
    sent_times(&backend, "preview.camera.start", 1).await;
    sent_times(&backend, "preview.screen.start", 1).await;
    {
        let script = backend.script.lock().unwrap();
        let (_, params) = script.camera_requests.last().unwrap();
        assert_eq!(params["sources"]["cameraId"], "camera:1");
        assert_eq!(params["layout"]["layoutPreset"], "screen-camera");
    }

    // Once per connection: a device-list change with the camera still
    // there starts nothing more.
    studio
        .handle_event(camera_status(DeviceStatus::Available))
        .await;
    sent_times(&backend, "preview.camera.start", 1).await;

    // The camera went away and came back (the reconcile restores the pick
    // but starts nothing): it starts again, as Electron's device-list
    // effect does.
    studio
        .handle_event(camera_status(DeviceStatus::Unavailable))
        .await;
    sent_times(&backend, "preview.camera.start", 1).await;
    assert_eq!(
        studio.snapshot().settings.capture_doc["sources"]["wantedCameraId"],
        "camera:1",
        "the reconcile keeps the pick to restore"
    );
    studio
        .handle_event(camera_status(DeviceStatus::Available))
        .await;
    sent_times(&backend, "preview.camera.start", 2).await;
    // Both, as `refreshPreview` does (a running screen capture is reused).
    sent_times(&backend, "preview.screen.start", 2).await;

    // A new backend (a restart or an adopted one) holds no capture.
    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "gone".to_string(),
        })
        .await;
    sent_times(&backend, "preview.camera.start", 2).await;
    studio.handle_event(ready()).await;
    sent_times(&backend, "preview.camera.start", 3).await;
    sent_times(&backend, "preview.screen.start", 3).await;
}

#[tokio::test]
async fn a_screen_only_or_camera_off_scene_starts_no_camera_at_launch() {
    let mut screen_only = capture_config_with_camera();
    screen_only["layout"] = json!({"layoutPreset": "screen-only"});
    let (backend, studio, workspace) = launch_studio(screen_only).await;
    workspace.send(true).unwrap();
    studio.handle_event(ready()).await;
    sent_times(&backend, "preview.screen.start", 1).await;
    sent_times(&backend, "preview.camera.start", 0).await;

    let mut camera_off = screen_and_camera();
    camera_off["sources"] = json!({
        "cameraOff": true, "cameraName": "",
        "screenId": "screen:screencapturekit:1", "screenName": "screen:screencapturekit:1"
    });
    let (backend, studio, workspace) = launch_studio(camera_off).await;
    workspace.send(true).unwrap();
    studio.handle_event(ready()).await;
    sent_times(&backend, "preview.screen.start", 1).await;
    sent_times(&backend, "preview.camera.start", 0).await;
}

#[tokio::test]
async fn a_camera_pick_after_launch_is_not_started_again_by_the_launch() {
    let (backend, studio, workspace) = launch_studio(screen_and_camera()).await;
    backend.with(|script| {
        script.device_ids = Some(vec![
            "camera:1".to_string(),
            "camera:2".to_string(),
            "screen:screencapturekit:1".to_string(),
        ]);
    });
    workspace.send(true).unwrap();
    studio.handle_event(ready()).await;
    sent_times(&backend, "preview.camera.start", 1).await;

    studio
        .select_source_device(SourceKind::Camera, Some("camera:2"))
        .await
        .expect("the pick lands");
    // The pick's own start, nothing from the launch.
    sent_times(&backend, "preview.camera.start", 2).await;
    sent_times(&backend, "preview.screen.start", 1).await;
    let script = backend.script.lock().unwrap();
    let (_, params) = script.camera_requests.last().unwrap();
    assert_eq!(params["sources"]["cameraId"], "camera:2");
}

/// Plan 255 D15: the SRT Camera's state as `srtInput.changed` sends it.
fn srt_input_changed(signal: &str) -> BackendEvent {
    BackendEvent::Untyped {
        event: "srtInput.changed".into(),
        payload: json!({
            "supported": true, "enabled": true, "port": 9000,
            "connection": "wifi", "latencyMs": 120, "passphrase": "secret",
            "cameraId": videorc_protocol::SRT_CAMERA_ID,
            "cameraName": "SRT Camera (port 9000)",
            "status": {"listening": true, "signal": signal, "senderConnected": false,
                       "senderSession": 0, "framesDecoded": 0,
                       "detail": "Waiting for SRT stream on port 9000"}
        }),
    }
}

/// A Studio going live with the SRT Camera to Twitch and a second Custom
/// RTMP destination, every output check and destinations' check answered.
async fn srt_go_live_studio(signal: &str) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let mut config = capture_config_with_twitch();
    config["streamEnabled"] = json!(true);
    config["sources"] = json!({
        "cameraId": videorc_protocol::SRT_CAMERA_ID, "cameraName": "SRT Camera",
        "screenId": "screen:screencapturekit:1", "screenName": "screen:screencapturekit:1"
    });
    config["layout"] = json!({"layoutPreset": "camera-only"});
    let mut custom = config["streaming"]["targets"][0].clone();
    custom["id"] = json!("custom");
    custom["platform"] = json!("custom");
    custom["label"] = json!("Custom RTMP");
    config["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(custom);
    config["streaming"]["mode"] = json!("multi");
    config["streaming"]["enabledTargetIds"] = json!(["twitch", "custom"]);
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(config.to_string()),
        );
        script.device_ids = Some(vec![
            videorc_protocol::SRT_CAMERA_ID.to_string(),
            "screen:screencapturekit:1".to_string(),
        ]);
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let row = |id: &str, platform: &str, label: &str| {
        json!({
            "targetId": id, "platform": platform, "label": label,
            "authMode": "manual-rtmp", "ready": true, "message": "",
            "chatRead": "unavailable", "chatWrite": "unavailable", "chatMessage": "",
        })
    };
    let video = json!({ "preset": "tutorial-1080p30", "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 6000 });
    for _ in 0..12 {
        answer_livestream(
            &backend,
            "stream.output.topology.probe",
            json!({
                "streamProfile": video, "recordingProfile": video, "outputRoles": ["shared"],
                "effectiveBridgeOutput": "nv12", "effectiveEncodeBackend": "video-toolbox",
                "probeState": "not-required",
            }),
        );
        answer_livestream(
            &backend,
            "streamTargets.confirmation.validate",
            json!({
                "valid": true,
                "destinations": [row("twitch", "twitch", "Twitch"), row("custom", "custom", "Custom RTMP")],
                "issues": [],
            }),
        );
    }
    studio.handle_event(srt_input_changed(signal)).await;
    (backend, studio)
}

/// Plan 255 D15 (C3, C4): Go live with the SRT Camera showing no signal and
/// no "Go live anyway" is refused right before `session.start`, quietly (no
/// failure to retry). The toast says Go Live opens again, and it does as
/// the same attempt: the destination left out stays out and "Go live
/// without captions" stays chosen. "Go live anyway" then starts.
#[tokio::test]
async fn a_go_live_without_the_srt_cameras_signal_asks_again_before_it_starts() {
    let (backend, studio) = srt_go_live_studio("waiting").await;
    studio.open_go_live().await;
    assert!(studio.go_live_now().open, "{:?}", studio.go_live_now());
    studio.resolve_go_live_blocker("custom", "exclude").await;
    studio.set_captions_suppressed_for_session(true);
    let mut notices = studio.notices();

    studio.confirm_go_live(false).await;

    assert_eq!(
        backend.count("session.start"),
        0,
        "refused before the start"
    );
    let snapshot = studio.snapshot();
    assert_eq!(snapshot.session.start_failure, None, "no failure to retry");
    assert_eq!(snapshot.session.phase, SessionPhase::Idle);
    let ids = shown_ids(&mut notices);
    assert_eq!(ids, vec!["srt-no-signal-start".to_string()], "{ids:?}");
    let state = studio.go_live_now();
    assert!(state.open, "Go Live opens again: {state:?}");
    assert_eq!(state.excluded, vec!["custom".to_string()]);
    assert!(studio.snapshot().captions_suppressed_for_session);
    assert!(
        studio.go_live_srt_ask(GoOnPath::Confirm).is_some(),
        "the reopened dialog asks, as the start refuses"
    );
    let validated = backend
        .script
        .lock()
        .unwrap()
        .livestream_calls
        .iter()
        .rfind(|(method, _)| method == "streamTargets.confirmation.validate")
        .map(|(_, params)| params["streaming"]["enabledTargetIds"].clone());
    assert_eq!(validated, Some(json!(["twitch"])), "checked without it");

    studio.confirm_go_live(true).await;
    assert_eq!(backend.count("session.start"), 1, "Go live anyway starts");
    let sent =
        serde_json::to_value(&backend.script.lock().unwrap().started_with[0].streaming).unwrap();
    let ids = sent["enabledTargetIds"].as_array().unwrap();
    let on: Vec<_> = sent["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|target| target["enabled"] != false && ids.contains(&target["id"]))
        .map(|target| target["id"].clone())
        .collect();
    assert_eq!(on, vec![json!("twitch")], "the start still leaves it out");
}

/// Plan 255 D15 (C5): the failure's Retry never carries "Go live anyway".
/// The signal went while the failure waited, so the Retry is refused the
/// same quiet way and Go Live opens again without what the start left out.
#[tokio::test]
async fn a_retry_checks_the_srt_camera_again_and_reopens_go_live() {
    let (backend, studio) = srt_go_live_studio("receiving").await;
    backend.with(|script| {
        script.start_answers.push_back(Err(RpcError::new(
            "session.start",
            "session-start-failed",
            "The encoder didn't start.",
        )));
    });
    studio.open_go_live().await;
    studio.resolve_go_live_blocker("custom", "exclude").await;
    assert_eq!(studio.go_live_srt_ask(GoOnPath::Confirm), None);
    studio.confirm_go_live(false).await;
    assert_eq!(backend.count("session.start"), 1);
    assert!(studio.snapshot().session.start_failure.is_some());

    studio.handle_event(srt_input_changed("waiting")).await;
    let mut notices = studio.notices();
    assert!(matches!(
        studio.retry_start().await,
        StartOutcome::Refused { .. }
    ));

    assert_eq!(backend.count("session.start"), 1, "the Retry didn't start");
    assert_eq!(
        shown_ids(&mut notices),
        vec!["srt-no-signal-start".to_string()]
    );
    let state = studio.go_live_now();
    assert!(state.open, "{state:?}");
    assert_eq!(state.excluded, vec!["custom".to_string()]);
}

/// Plan 255: the SRT input is read once connected, again after a failed
/// read, and again after lost events (a missed `srtInput.changed` would
/// leave the signal old).
#[tokio::test]
async fn the_srt_input_is_read_until_it_lands_and_again_after_lost_events() {
    let state = |signal: &str| match srt_input_changed(signal) {
        BackendEvent::Untyped { payload, .. } => payload,
        _ => unreachable!(),
    };
    let backend = Scripted::new();
    backend.with(|script| {
        script.srt_answers = VecDeque::from([
            Err(RpcError::new("srtInput.get", "internal", "Busy.")),
            Ok(state("receiving")),
            Ok(state("waiting")),
        ]);
    });
    let studio = new_studio(&backend);
    let (events, receiver) = broadcast::channel(16);
    let driver = tokio::spawn(Arc::clone(&studio).drive(receiver));
    let signal = || {
        studio
            .snapshot()
            .srt_input
            .state
            .map(|state| state.status.signal)
    };
    let until = |wanted: videorc_protocol::SrtCameraSignal| async move {
        while signal() != Some(wanted) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };

    events.send(ready()).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        until(videorc_protocol::SrtCameraSignal::Receiving),
    )
    .await
    .expect("the read lands after its retry");
    assert_eq!(backend.count("srtInput.get"), 2);

    events
        .send(BackendEvent::ClientLagged { skipped: 3 })
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        until(videorc_protocol::SrtCameraSignal::Waiting),
    )
    .await
    .expect("lost events read it again");
    assert_eq!(backend.count("srtInput.get"), 3);
    driver.abort();
}

/// B8: the supervisor's `SessionEnding` (Windows ended the engine as it
/// began to sign out) reaches the Studio through `follow_session_end`, the
/// way `main.rs` wires it. After Cancel, the reconnect's recovery reports
/// the session Windows ended as Windows' doing, once: the bootstrap clears
/// the mark, so the next real failure is "stopped unexpectedly" again.
#[tokio::test]
async fn a_session_a_windows_sign_out_ended_is_reported_as_windows_doing_once() {
    use videorc_app_core::BackendState;
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    let mut effects = studio.effects();
    studio.handle_event(ready()).await;
    let (supervisor_state, supervisor) = tokio::sync::watch::channel(BackendState::Starting {
        generation: 1,
        attempt: None,
    });
    let follower = tokio::spawn(studio.clone().follow_session_end(supervisor));

    let lose_while_live = |session: &'static str| {
        let studio = studio.clone();
        let backend = backend.clone();
        async move {
            studio
                .handle_event(BackendEvent::RecordingStatus(Box::new(live(session))))
                .await;
            studio
                .handle_event(BackendEvent::ConnectionClosed {
                    reason: "the backend was ended".to_string(),
                })
                .await;
            backend.with(|script| {
                script
                    .status_answers
                    .push_back(status(RecordingState::Failed, Some(session)));
            });
        }
    };

    // Windows ends the engine, then asks; the person presses Cancel.
    lose_while_live("w1").await;
    supervisor_state
        .send(BackendState::SessionEnding { generation: 1 })
        .unwrap();
    // The follower runs on this runtime: let it see the state.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    supervisor_state
        .send(BackendState::Starting {
            generation: 2,
            attempt: None,
        })
        .unwrap();
    drain(&mut effects);
    studio.handle_event(ready()).await;
    let notice = studio
        .snapshot()
        .session
        .notice
        .expect("the recovered notice");
    assert_eq!(notice.session_id.as_deref(), Some("w1"));
    assert_eq!(notice.title(), "Windows ended the livestream");
    assert!(
        notice.message.contains("before you can press Cancel"),
        "{}",
        notice.message
    );
    studio.dismiss_notice();

    // A later, real failure is Videorc's own again.
    lose_while_live("w2").await;
    studio.handle_event(ready()).await;
    let notice = studio
        .snapshot()
        .session
        .notice
        .expect("the recovered notice");
    assert_eq!(notice.session_id.as_deref(), Some("w2"));
    assert_eq!(notice.title(), "Livestream stopped unexpectedly");

    drop(supervisor_state);
    tokio::time::timeout(std::time::Duration::from_secs(5), follower)
        .await
        .expect("the follower ends with the supervisor")
        .unwrap();
}

// --- Bug hunt 2026-12-19: Go Live and the talk show ----------------------

/// A talk show's status with the room open and on air.
fn talk_show_live_status(show: &str, recording: bool) -> Value {
    let mut status = talk_show_status(show, recording);
    status["room"]["live"] = json!(true);
    status
}

/// The cloud actions asked since `from` calls (the status reads left out).
fn cloud_actions(backend: &Scripted, from: usize) -> Vec<String> {
    livestream_methods(backend)[from..]
        .iter()
        .filter(|method| method.starts_with("cloud.") && *method != "cloud.status")
        .cloned()
        .collect()
}

/// Answers one livestream method with an error.
fn refuse_livestream(backend: &Scripted, method: &str, message: &str) {
    backend.with(|script| {
        script
            .livestream
            .entry(method.to_string())
            .or_default()
            .push_back(Err(RpcError::new(method, "failed", message)));
    });
}

/// #1: Record in an open room records in the cloud. Before, it sent
/// `session.start`, which the backend refuses while the room is open.
#[tokio::test]
async fn record_in_an_open_room_starts_the_cloud_recording_not_a_session() {
    let (backend, studio) = talk_show_studio(false).await;
    answer_livestream(
        &backend,
        "cloud.recording.start",
        talk_show_status("show-7", true),
    );
    let mut notices = studio.notices();
    let from = livestream_methods(&backend).len();

    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("session.start"), 0, "no local session");
    assert_eq!(cloud_actions(&backend, from), ["cloud.recording.start"]);
    assert!(cloud_outputs(&studio).unwrap().recording, "committed");
    assert_eq!(said(&mut notices), []);

    // Already recording: refused with its reason, as a press's answer, and
    // nothing is asked of the cloud.
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: "The cloud recording is already running.".to_string()
        }
    );
    assert_eq!(cloud_actions(&backend, from), ["cloud.recording.start"]);
    assert_eq!(
        said(&mut notices),
        [(
            "The cloud recording is already running.".to_string(),
            Some("session-start-blocked".to_string())
        )]
    );

    // A cloud that refuses: the reason under the cloud's id.
    let (backend, studio) = talk_show_studio(false).await;
    refuse_livestream(&backend, "cloud.recording.start", "The runner is away.");
    let mut notices = studio.notices();
    assert!(matches!(
        studio.start_recording().await,
        StartOutcome::Refused { .. }
    ));
    assert_eq!(backend.count("session.start"), 0);
    let toasts = said(&mut notices);
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert!(
        toasts[0]
            .0
            .starts_with("Couldn't start the cloud recording"),
        "{toasts:?}"
    );
    assert_eq!(
        toasts[0].1.as_deref(),
        Some(videorc_app_core::livestream::cloud_view::CLOUD_TOAST_ID)
    );
}

/// #1: Go Live in an open room hands the prepared destinations to the
/// runner (`cloud.show.goLive`), the cloud recording first when Go Live
/// records too. No local session starts.
#[tokio::test]
async fn go_live_in_an_open_room_hands_the_destinations_to_the_runner() {
    let config = capture_config_with_twitch();
    let streaming = config["streaming"].clone();
    let (backend, studio) = scenes_studio(config).await;
    studio
        .handle_event(cloud_state(talk_show_status("show-7", false)))
        .await;
    answer_livestream(
        &backend,
        "cloud.recording.start",
        talk_show_status("show-7", true),
    );
    answer_livestream(
        &backend,
        "cloud.show.goLive",
        talk_show_live_status("show-7", true),
    );

    let from = livestream_methods(&backend).len();

    studio.start_prepared_for_tests(streaming.clone()).await;

    assert_eq!(backend.count("session.start"), 0, "no local session");
    let calls = backend.script.lock().unwrap().livestream_calls.clone();
    let cloud: Vec<&(String, Value)> = calls[from..]
        .iter()
        .filter(|(method, _)| method.starts_with("cloud.") && method != "cloud.status")
        .collect();
    assert_eq!(
        cloud
            .iter()
            .map(|(method, _)| method.as_str())
            .collect::<Vec<_>>(),
        ["cloud.recording.start", "cloud.show.goLive"]
    );
    assert_eq!(cloud[1].1["streaming"]["targets"][0]["id"], "twitch");
    let outputs = cloud_outputs(&studio).unwrap();
    assert!(outputs.live && outputs.recording);
    assert!(studio.snapshot().session.start_failure.is_none());
    assert!(!studio.go_live_now().open);
}

/// #1: a room that refuses Go Live is a refused Go Live (Retry asks
/// again), never a local session.
#[tokio::test]
async fn go_live_the_room_refuses_is_a_refused_go_live() {
    let mut config = capture_config_with_twitch();
    config["recordEnabled"] = json!(false);
    let streaming = config["streaming"].clone();
    let (backend, studio) = scenes_studio(config).await;
    studio
        .handle_event(cloud_state(talk_show_status("show-7", false)))
        .await;
    refuse_livestream(&backend, "cloud.show.goLive", "The runner is away.");
    let from = livestream_methods(&backend).len();

    studio.start_prepared_for_tests(streaming).await;

    assert_eq!(backend.count("session.start"), 0);
    assert_eq!(
        cloud_actions(&backend, from),
        ["cloud.show.goLive"],
        "Go Live without recording starts no cloud recording"
    );
    let failure = studio
        .snapshot()
        .session
        .start_failure
        .expect("a refused Go Live");
    assert_eq!(failure.message, "The runner is away.");
}

/// #1: in an open room the local recorder and scene never gate Record or
/// Go Live: the room composes the program. The room's own state does.
#[tokio::test]
async fn an_open_room_gates_record_and_go_live_on_the_room_alone() {
    let backend = Scripted::new();
    backend.with(|script| script.health_answers.push_back(health_ffmpeg_missing()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let snapshot = studio.snapshot();
    let local = TransportView::from_snapshot(&snapshot, &StartGates::default(), false);
    assert!(
        local.record_blocked.is_some(),
        "no recorder blocks a local take"
    );
    assert!(!local.record_enabled);

    studio
        .handle_event(cloud_state(talk_show_status("show-7", false)))
        .await;
    let room = studio.cloud_now();
    let view =
        TransportView::from_snapshot_in_room(&snapshot, &StartGates::default(), false, &room);
    assert_eq!(view.record_blocked, None);
    assert!(view.record_enabled);
    assert_eq!(view.go_live_blocked, None);
    assert!(view.go_live_enabled);
    assert_eq!(view.blocked_reason, None);

    // The room says what blocks it: already on air.
    studio
        .handle_event(cloud_state(talk_show_live_status("show-7", false)))
        .await;
    let room = studio.cloud_now();
    let view =
        TransportView::from_snapshot_in_room(&snapshot, &StartGates::default(), false, &room);
    assert_eq!(
        view.go_live_blocked.as_deref(),
        Some("This show is already live.")
    );
    assert!(!view.go_live_enabled);

    // A closed room reads as the local transport.
    let closed = TransportView::from_snapshot_in_room(
        &snapshot,
        &StartGates::default(),
        false,
        &videorc_app_core::studio::cloud::CloudState::default(),
    );
    assert_eq!(closed, local);
}

/// #4: "Use stream key" on a partial setup's failed destination switches
/// it to its key and back on (the setup had turned it off), and settles
/// what the setup prepared before the card goes.
#[tokio::test]
async fn use_stream_key_on_a_partial_setup_keeps_the_destination_and_settles_what_was_prepared() {
    use videorc_app_core::livestream::golive::Preflight;
    use videorc_app_core::livestream::lifecycle::{PartialSetup, SetupFailure};

    let youtube = json!({
        "id": "youtube", "platform": "youtube", "label": "YouTube", "enabled": false,
        "authMode": "oauth", "accountId": "a1",
        "serverUrl": "rtmp://a.rtmp.youtube.com/live2", "streamKeyPresent": true,
        "status": { "state": "warning", "message": "YouTube's API is paused." },
        "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
    });
    // A second channel's broadcast, prepared before the first failed.
    let prepared = json!({
        "id": "youtube-b", "platform": "youtube", "label": "YouTube B", "enabled": true,
        "authMode": "oauth", "accountId": "a2",
        "platformBroadcastId": "b2", "platformStreamId": "s2",
        "serverUrl": "rtmp://a.rtmp.youtube.com/live2", "streamKeyPresent": true,
        "status": { "state": "ready", "message": "YouTube broadcast prepared." },
        "createdAt": "2026-11-08T00:00:00Z", "updatedAt": "2026-11-08T00:00:00Z"
    });
    let mut config = capture_config_with_twitch();
    config["streaming"]["targets"]
        .as_array_mut()
        .unwrap()
        .push(youtube);
    let (backend, studio) = scenes_studio(config).await;
    studio.seed_go_live_for_smoke(
        Preflight::default(),
        None,
        None,
        None,
        None,
        Some(PartialSetup {
            streaming: json!({ "enabled": true, "targets": [prepared] }),
            failures: vec![SetupFailure {
                target_id: "youtube".into(),
                platform: "youtube".into(),
                label: "YouTube".into(),
                message: "YouTube's API is paused.".into(),
                manual_fallback: true,
            }],
            ready_labels: vec!["YouTube B".into()],
        }),
    );
    let before = livestream_methods(&backend).len();

    studio
        .resolve_go_live_blocker("youtube", "manual-rtmp")
        .await;

    let state = studio.go_live_now();
    assert!(state.open && !state.pending && state.partial.is_none());
    let capture = studio.snapshot().settings.capture_doc;
    let target = capture["streaming"]["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|target| target["id"] == "youtube")
        .cloned()
        .expect("YouTube is still a destination");
    assert_eq!(target["authMode"], "manual-rtmp");
    assert_eq!(target["enabled"], true, "on again, with its key");
    let after: Vec<String> = livestream_methods(&backend)[before..].to_vec();
    assert!(
        after
            .iter()
            .any(|method| method == "streamTargets.youtube.transition"),
        "the prepared broadcast is completed: {after:?}"
    );
    assert!(
        after
            .iter()
            .any(|method| method == "streamTargets.confirmation.validate"),
        "then checked again: {after:?}"
    );
}

/// #13: Go Live pressed with nothing ready is answered where it was
/// pressed (a toast), not only behind the bell.
#[tokio::test]
async fn go_live_with_nothing_ready_answers_the_press() {
    let backend = Scripted::new();
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let mut notices = studio.notices();

    studio.open_go_live().await;

    let answers: Vec<bool> = std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|command| command.notice().map(|notice| notice.answers_press))
        .collect();
    assert_eq!(answers, [true]);
}

/// ⌘K's "Go live…" follows Go Live's own state, never Record's: a cloud
/// recording running in an open room (or a recorder that isn't there)
/// blocks Record, and Go Live stays offered. Go Live's checks hold it.
#[tokio::test]
async fn the_palettes_go_live_follows_go_live_not_record() {
    // An open room with its cloud recording running.
    let (_backend, studio) = talk_show_studio(true).await;
    let snapshot = studio.snapshot();
    let room = studio.cloud_now();
    let view =
        TransportView::from_snapshot_in_room(&snapshot, &StartGates::default(), false, &room);
    assert!(!view.record_enabled, "Record answers: already recording");
    assert!(view.go_live_command_enabled());

    // Go Live's checks running: both starts wait.
    let checking =
        TransportView::from_snapshot_in_room(&snapshot, &StartGates::default(), true, &room);
    assert!(!checking.go_live_command_enabled());

    // No room, no recorder: Record is blocked, Go Live is still offered (its
    // press says why it can't run).
    let backend = Scripted::new();
    backend.with(|script| script.health_answers.push_back(health_ffmpeg_missing()));
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let view = transport(&studio);
    assert!(!view.record_enabled);
    assert!(view.go_live_command_enabled());
}

/// Waits until a held livestream method is asked.
async fn until_held(backend: &Scripted) {
    let asked = async {
        while !backend.script.lock().unwrap().held_reached {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), asked)
        .await
        .expect("the held request is sent");
}

/// #3248 review: while Go Live's `cloud.show.goLive` is out, the room's
/// start holds every other one. A second Go Live opens nothing and
/// prepares nothing, a second start sends the room nothing, Record waits,
/// and the transport and ⌘K read busy. One `cloud.show.goLive` only.
#[tokio::test]
async fn a_second_go_live_while_the_room_starts_sends_nothing() {
    let mut config = capture_config_with_twitch();
    config["recordEnabled"] = json!(false);
    let streaming = config["streaming"].clone();
    let (backend, studio) = scenes_studio(config).await;
    studio
        .handle_event(cloud_state(talk_show_status("show-7", false)))
        .await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("cloud.show.goLive".to_string(), gate.clone()));
    });
    answer_livestream(
        &backend,
        "cloud.show.goLive",
        talk_show_live_status("show-7", false),
    );
    let first = tokio::spawn({
        let studio = studio.clone();
        let streaming = streaming.clone();
        async move { studio.start_prepared_for_tests(streaming).await }
    });
    until_held(&backend).await;
    let from = livestream_methods(&backend).len();

    // Busy everywhere while it is out.
    assert!(studio.cloud_now().room_start_pending);
    let view = TransportView::from_snapshot_in_room(
        &studio.snapshot(),
        &StartGates::default(),
        false,
        &studio.cloud_now(),
    );
    assert!(!view.go_live_enabled && !view.record_enabled);
    assert!(!view.go_live_command_enabled());
    // A second Go Live press: no dialog, no preflight, nothing prepared.
    studio.open_go_live().await;
    assert!(!studio.go_live_now().open && !studio.go_live_now().pending);
    // A second confirmed start: nothing sent to the room.
    studio.start_prepared_for_tests(streaming.clone()).await;
    // Record waits too.
    assert_eq!(studio.start_recording().await, StartOutcome::Busy);
    assert_eq!(
        livestream_methods(&backend)[from..].to_vec(),
        Vec::<String>::new(),
        "nothing asked while the first start is out"
    );

    gate.add_permits(1);
    first.await.unwrap();
    assert!(!studio.cloud_now().room_start_pending, "released");
    assert_eq!(
        livestream_methods(&backend)
            .iter()
            .filter(|method| *method == "cloud.show.goLive")
            .count(),
        1
    );
    assert!(cloud_outputs(&studio).unwrap().live);
}

/// #3248 review: while Record's `cloud.recording.start` is out, a second
/// Record and a Go Live wait; one request only.
#[tokio::test]
async fn a_second_record_while_the_cloud_recording_starts_sends_nothing() {
    let (backend, studio) = talk_show_studio(false).await;
    let gate = Arc::new(Semaphore::new(0));
    backend.with(|script| {
        script.livestream_held = Some(("cloud.recording.start".to_string(), gate.clone()));
    });
    answer_livestream(
        &backend,
        "cloud.recording.start",
        talk_show_status("show-7", true),
    );
    let first = tokio::spawn({
        let studio = studio.clone();
        async move { studio.start_recording().await }
    });
    until_held(&backend).await;
    let from = livestream_methods(&backend).len();

    assert_eq!(studio.start_recording().await, StartOutcome::Busy);
    studio.open_go_live().await;
    assert!(!studio.go_live_now().open && !studio.go_live_now().pending);
    assert_eq!(
        livestream_methods(&backend)[from..].to_vec(),
        Vec::<String>::new()
    );
    let view = TransportView::from_snapshot_in_room(
        &studio.snapshot(),
        &StartGates::default(),
        false,
        &studio.cloud_now(),
    );
    assert!(!view.record_enabled && !view.go_live_command_enabled());

    gate.add_permits(1);
    assert_eq!(first.await.unwrap(), StartOutcome::Started);
    assert!(!studio.cloud_now().room_start_pending);
    assert_eq!(
        livestream_methods(&backend)
            .iter()
            .filter(|method| *method == "cloud.recording.start")
            .count(),
        1
    );
}

/// #3248 review: the room's reasons are asked again when the start runs,
/// not only when the dialog opened. A show that went live meanwhile
/// refuses the start before anything is sent to the room.
#[tokio::test]
async fn a_room_start_asks_the_rooms_reasons_again_before_it_sends() {
    let mut config = capture_config_with_twitch();
    config["recordEnabled"] = json!(false);
    let streaming = config["streaming"].clone();
    let (backend, studio) = scenes_studio(config).await;
    studio
        .handle_event(cloud_state(talk_show_live_status("show-7", false)))
        .await;
    let from = livestream_methods(&backend).len();

    studio.start_prepared_for_tests(streaming).await;

    assert_eq!(cloud_actions(&backend, from), Vec::<String>::new());
    assert_eq!(
        studio
            .snapshot()
            .session
            .start_failure
            .expect("refused")
            .message,
        "This show is already live."
    );
    assert!(!studio.cloud_now().room_start_pending);
}

/// A check that starts by itself first stops the Clips ring. The scene editor
/// opened, or Record was pressed, while that took its time: the check is not
/// sent, and the Studio is not held.
#[tokio::test]
async fn an_owed_check_gives_way_to_what_began_while_the_ring_stopped() {
    let (backend, studio, _) = clips_studio(capture_config_with_camera()).await;
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    backend.with(|script| {
        script.start_answers = [Ok(ring_session())].into();
        script.stop_answers = [Ok(status(RecordingState::Idle, None))].into();
        script.stop_gate = Some(gate.clone());
        script.performance_get = Some(json!({ "running": false, "stale": false, "owed": "now" }));
    });
    studio.clips_due().await;
    assert!(
        studio.snapshot().session.status.replay_only,
        "the ring runs"
    );
    let params = || videorc_protocol::PerformanceCheckRunParams {
        ceiling_width: 1920,
        ceiling_height: 1080,
        ceiling_fps: 30,
        separate_source_recordings: false,
    };

    let check = tokio::spawn({
        let studio = studio.clone();
        async move { studio.run_owed_performance_check(params()).await }
    });
    sent_times(&backend, "session.stop", 1).await;
    studio.set_scene_edit_mode(true);
    gate.add_permits(1);
    assert!(!check.await.unwrap());
    assert_eq!(backend.count("performance.check.run"), 0);
    assert!(!studio.snapshot().performance.hold);

    studio.set_scene_edit_mode(false);
    gate.add_permits(1);
    assert!(studio.run_owed_performance_check(params()).await);
    assert_eq!(backend.count("performance.check.run"), 1);
}

const NO_CAMERA_FRAMES_REFUSAL: &str = "Cannot start: the camera preview source(s) produced no frames, so the recording would not match the preview. Re-select the source (or restart the app) and try again.";

/// Issue #3418: pressing Record while the startup performance check holds the
/// scene (so launch captures never started the camera) starts the cold, slow
/// camera and waits for its first frame before `session.start`.
#[tokio::test(start_paused = true)]
async fn record_during_performance_check_starts_cold_slow_camera_and_waits_for_first_frame() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (backend, studio, workspace) = launch_studio(screen_and_camera()).await;
    let camera_has_frame = Arc::new(AtomicBool::new(false));
    backend.with(|script| {
        script.performance_get = Some(json!({
            "running": true,
            "stale": false,
            "result": null
        }));
        script.require_camera_frame_for_start = Some(camera_has_frame.clone());
        // Windows replies at admission (`starting`, 0 frames) while DirectShow
        // opens the cold camera in the background.
        script.camera_start_answers.push_back(Ok(json!({
            "state": "starting",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    studio.handle_event(ready()).await;
    // Simulate a running performance check holding launch captures back.
    studio
        .run_performance_check(videorc_protocol::PerformanceCheckRunParams {
            ceiling_width: 1920,
            ceiling_height: 1080,
            ceiling_fps: 30,
            separate_source_recordings: false,
        })
        .await
        .expect("performance check starts");
    workspace.send(true).unwrap();
    assert!(studio.snapshot().performance.hold);
    tokio::time::advance(std::time::Duration::from_millis(50)).await;
    assert_eq!(
        backend.count("preview.camera.start"),
        0,
        "launch captures stay quiet while the performance check holds the scene"
    );

    // Cold webcam takes 3.8 s after `preview.camera.start` to deliver frame 1.
    let driver_backend = backend.clone();
    let driver_studio = studio.clone();
    let frame_flag = camera_has_frame.clone();
    let camera_task = tokio::spawn(async move {
        while driver_backend.count("preview.camera.start") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(3800)).await;
        frame_flag.store(true, Ordering::Release);
        driver_studio
            .handle_event(BackendEvent::Untyped {
                event: "preview.camera.status".to_string(),
                payload: json!({
                    "state": "live",
                    "cameraId": "camera:1",
                    "framesCaptured": 1,
                    "sequence": 1,
                    "updatedAt": "2026-12-24T02:15:15Z",
                }),
            })
            .await;
    });

    let started = tokio::time::Instant::now();
    let outcome = studio.start_recording().await;
    let waited = started.elapsed();
    camera_task.abort();

    assert_eq!(outcome, StartOutcome::Started);
    assert_eq!(backend.count("preview.camera.start"), 1);
    assert!(
        waited >= std::time::Duration::from_millis(3800),
        "must wait for the slow camera's first frame, waited {waited:?}"
    );
    let calls = backend.calls();
    let cam_pos = calls
        .iter()
        .position(|call| call == "preview.camera.start")
        .expect("camera started");
    let start_pos = calls
        .iter()
        .position(|call| call == "session.start")
        .expect("session started");
    assert!(
        cam_pos < start_pos,
        "camera must start before session.start"
    );
}

/// macOS AVFoundation returns `live` from `preview.camera.start` with
/// `framesCaptured: 0` before the first sample buffer arrives. A cold 3.5 s
/// camera must still be waited for before `session.start`.
#[tokio::test(start_paused = true)]
async fn record_waits_when_live_camera_has_not_delivered_its_first_frame_yet() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let backend = Scripted::new();
    let camera_has_frame = Arc::new(AtomicBool::new(false));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(camera_has_frame.clone());
        script.camera_start_answers.push_back(Ok(json!({
            "state": "live",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let driver_backend = backend.clone();
    let driver_studio = studio.clone();
    let frame_flag = camera_has_frame.clone();
    let camera_task = tokio::spawn(async move {
        while driver_backend.count("preview.camera.start") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
        frame_flag.store(true, Ordering::Release);
        driver_studio
            .handle_event(BackendEvent::Untyped {
                event: "preview.camera.status".to_string(),
                payload: json!({
                    "state": "live",
                    "cameraId": "camera:1",
                    "framesCaptured": 1,
                    "sequence": 1,
                    "updatedAt": "2026-12-24T02:15:15Z",
                }),
            })
            .await;
    });

    let outcome = studio.start_recording().await;
    camera_task.abort();

    assert_eq!(outcome, StartOutcome::Started);
    assert_eq!(backend.count("preview.camera.start"), 1);
}

/// Record pressed right after launch when the camera is already `starting`
/// waits for its first frame without sending a duplicate `preview.camera.start`.
#[tokio::test(start_paused = true)]
async fn record_waits_for_already_starting_camera_without_duplicate_start() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let backend = Scripted::new();
    let camera_has_frame = Arc::new(AtomicBool::new(false));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(camera_has_frame.clone());
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.camera.status".to_string(),
            payload: json!({
                "state": "starting",
                "cameraId": "camera:1",
                "framesCaptured": 0,
                "updatedAt": "2026-12-24T02:15:10Z",
            }),
        })
        .await;

    let driver_studio = studio.clone();
    let frame_flag = camera_has_frame.clone();
    let camera_task = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
        frame_flag.store(true, Ordering::Release);
        driver_studio
            .handle_event(BackendEvent::Untyped {
                event: "preview.camera.status".to_string(),
                payload: json!({
                    "state": "live",
                    "cameraId": "camera:1",
                    "framesCaptured": 1,
                    "sequence": 1,
                    "updatedAt": "2026-12-24T02:15:13Z",
                }),
            })
            .await;
    });

    let outcome = studio.start_recording().await;
    camera_task.abort();

    assert_eq!(outcome, StartOutcome::Started);
    assert_eq!(
        backend.count("preview.camera.start"),
        0,
        "already-starting camera must not trigger a duplicate start"
    );
}

/// Warm Record when the camera is already live with frames sends no extra
/// `preview.camera.start`.
#[tokio::test]
async fn record_with_warm_live_camera_sends_no_extra_camera_start() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.camera.status".to_string(),
            payload: json!({
                "state": "live",
                "cameraId": "camera:1",
                "framesCaptured": 42,
                "sequence": 42,
                "updatedAt": "2026-12-24T02:15:10Z",
            }),
        })
        .await;

    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert_eq!(backend.count("preview.camera.start"), 0);
}

/// A camera that really fails (immediately, asynchronously, or by never
/// producing a frame) still gives today's clear refusal without hanging.
#[tokio::test(start_paused = true)]
async fn record_with_failing_camera_still_gives_todays_refusal_without_waiting_out_timeout() {
    use std::sync::atomic::AtomicBool;
    // Case A: immediate failed reply exits wait immediately.
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(Arc::new(AtomicBool::new(false)));
        script.camera_start_answers.push_back(Ok(json!({
            "state": "failed",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "message": "Camera is in use by another app.",
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let t0 = tokio::time::Instant::now();
    let outcome = studio.start_recording().await;
    assert_eq!(
        outcome,
        StartOutcome::Refused {
            message: NO_CAMERA_FRAMES_REFUSAL.to_string()
        }
    );
    assert!(
        t0.elapsed() < std::time::Duration::from_millis(500),
        "immediate failure must not wait out the cold-camera budget: {:?}",
        t0.elapsed()
    );

    // Case B: `starting` followed by async `failed` exits as soon as failed lands.
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(Arc::new(AtomicBool::new(false)));
        script.camera_start_answers.push_back(Ok(json!({
            "state": "starting",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let driver_backend = backend.clone();
    let driver_studio = studio.clone();
    let fail_task = tokio::spawn(async move {
        while driver_backend.count("preview.camera.start") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        driver_studio
            .handle_event(BackendEvent::Untyped {
                event: "preview.camera.status".to_string(),
                payload: json!({
                    "state": "failed",
                    "cameraId": "camera:1",
                    "framesCaptured": 0,
                    "message": "Device open failed.",
                    "updatedAt": "2026-12-24T02:15:12Z",
                }),
            })
            .await;
    });
    let t0 = tokio::time::Instant::now();
    let outcome = studio.start_recording().await;
    fail_task.abort();
    assert_eq!(
        outcome,
        StartOutcome::Refused {
            message: NO_CAMERA_FRAMES_REFUSAL.to_string()
        }
    );
    assert!(
        t0.elapsed() >= std::time::Duration::from_millis(400)
            && t0.elapsed() < std::time::Duration::from_secs(2),
        "async failure must stop waiting right when failed lands: {:?}",
        t0.elapsed()
    );

    // Case C: camera stays `starting` forever -> bounded timeout, then refusal.
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(Arc::new(AtomicBool::new(false)));
        script.camera_start_answers.push_back(Ok(json!({
            "state": "starting",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let outcome = studio.start_recording().await;
    assert_eq!(
        outcome,
        StartOutcome::Refused {
            message: NO_CAMERA_FRAMES_REFUSAL.to_string()
        }
    );
}

/// Privacy rule: a camera that is Off, or a layout that draws no camera
/// (`screen-only`, `vertical-screen-only`), is never started on Record.
#[tokio::test]
async fn record_never_starts_a_camera_that_is_off_or_not_in_the_scene() {
    let cases = [
        ("camera-off", {
            let mut config = screen_and_camera();
            config["sources"] = json!({
                "cameraOff": true,
                "cameraName": "",
                "screenId": "screen:screencapturekit:1",
                "screenName": "screen:screencapturekit:1",
            });
            config
        }),
        ("screen-only", {
            let mut config = screen_and_camera();
            config["layout"] = json!({"layoutPreset": "screen-only"});
            config
        }),
        ("vertical-screen-only", {
            let mut config = screen_and_camera();
            config["layout"] = json!({"layoutPreset": "vertical-screen-only"});
            config
        }),
    ];
    for (label, config) in cases {
        let backend = Scripted::new();
        backend.with(|script| {
            script.settings.insert(
                keys::CAPTURE_CONFIG.to_string(),
                Value::String(config.to_string()),
            );
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert_eq!(
            studio.start_recording().await,
            StartOutcome::Started,
            "{label}"
        );
        assert_eq!(
            backend.count("preview.camera.start"),
            0,
            "{label}: camera must never be started"
        );
    }
}

/// Privacy rule: a saved camera blur or background image is sent on
/// `preview.camera.start`'s layout BEFORE the camera's first frame goes
/// anywhere (both on cold Record and on launch / pick).
#[tokio::test]
async fn cold_camera_start_carries_saved_blur_or_background_before_first_frame() {
    let backgrounds = [
        (
            "blur",
            json!({"mode": "blur", "blurPct": 80, "edges": "balanced"}),
        ),
        (
            "image",
            json!({"mode": "image", "blurPct": 70, "edges": "balanced", "assetId": "bg-1"}),
        ),
    ];
    for (label, saved) in backgrounds {
        // Path 1: cold Record before launch captures ran.
        let backend = Scripted::new();
        backend.with(|script| {
            script.settings.insert(
                keys::CAPTURE_CONFIG.to_string(),
                Value::String(screen_and_camera().to_string()),
            );
            script.settings.insert(
                keys::SETTINGS.to_string(),
                Value::String(
                    json!({
                        "cameraBackgrounds": { "camera:1": saved },
                        "cameraBackgroundMigration": 1
                    })
                    .to_string(),
                ),
            );
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert_eq!(studio.start_recording().await, StartOutcome::Started);
        {
            let script = backend.script.lock().unwrap();
            let (method, params) = script
                .camera_requests
                .first()
                .expect("cold Record starts camera");
            assert_eq!(method, "preview.camera.start", "{label}");
            assert_eq!(
                params["layout"]["cameraBackground"], saved,
                "{label}: cold Record must apply saved background before first frame"
            );
        }

        // Path 2: launch `start_scene_captures`.
        let backend = Scripted::new();
        backend.with(|script| {
            script.settings.insert(
                keys::CAPTURE_CONFIG.to_string(),
                Value::String(screen_and_camera().to_string()),
            );
            script.settings.insert(
                keys::SETTINGS.to_string(),
                Value::String(
                    json!({
                        "cameraBackgrounds": { "camera:1": saved },
                        "cameraBackgroundMigration": 1
                    })
                    .to_string(),
                ),
            );
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        studio.start_scene_captures().await;
        {
            let script = backend.script.lock().unwrap();
            let (method, params) = script
                .camera_requests
                .first()
                .expect("launch starts camera");
            assert_eq!(method, "preview.camera.start", "{label}");
            assert_eq!(
                params["layout"]["cameraBackground"], saved,
                "{label}: launch camera start must apply saved background before first frame"
            );
        }
    }
}

/// Pressing Stop while waiting for a slow cold camera cancels before
/// `session.start` is sent.
#[tokio::test(start_paused = true)]
async fn stop_while_waiting_for_cold_camera_cancels_before_session_start() {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.camera_start_answers.push_back(Ok(json!({
            "state": "starting",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:11Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let starter = studio.clone();
    let start_task = tokio::spawn(async move { starter.start_recording().await });
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while backend.count("preview.camera.start") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Record must start the cold camera");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    studio.stop().await;

    assert_eq!(start_task.await.unwrap(), StartOutcome::Cancelled);
    assert_eq!(backend.count("session.start"), 0);
}

/// After a backend restart, stale live camera telemetry from the previous
/// connection is not trusted: Record starts the camera on the new backend.
#[tokio::test(start_paused = true)]
async fn record_after_backend_restart_starts_camera_instead_of_trusting_stale_live_status() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let backend = Scripted::new();
    let camera_has_frame = Arc::new(AtomicBool::new(false));
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.require_camera_frame_for_start = Some(camera_has_frame.clone());
        script.camera_start_answers.push_back(Ok(json!({
            "state": "starting",
            "cameraId": "camera:1",
            "framesCaptured": 0,
            "updatedAt": "2026-12-24T02:15:20Z",
        })));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    // Connection 1 had a warm live camera.
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.camera.status".to_string(),
            payload: json!({
                "state": "live",
                "cameraId": "camera:1",
                "framesCaptured": 500,
                "sequence": 500,
                "updatedAt": "2026-12-24T02:15:10Z",
            }),
        })
        .await;

    // Backend restarts (connection 2).
    studio
        .handle_event(BackendEvent::ConnectionClosed {
            reason: "restarted".to_string(),
        })
        .await;
    studio.handle_event(ready()).await;

    let driver_backend = backend.clone();
    let driver_studio = studio.clone();
    let frame_flag = camera_has_frame.clone();
    let camera_task = tokio::spawn(async move {
        while driver_backend.count("preview.camera.start") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        frame_flag.store(true, Ordering::Release);
        driver_studio
            .handle_event(BackendEvent::Untyped {
                event: "preview.camera.status".to_string(),
                payload: json!({
                    "state": "live",
                    "cameraId": "camera:1",
                    "framesCaptured": 1,
                    "sequence": 1,
                    "updatedAt": "2026-12-24T02:15:21Z",
                }),
            })
            .await;
    });

    let outcome = studio.start_recording().await;
    camera_task.abort();

    assert_eq!(outcome, StartOutcome::Started);
    assert_eq!(backend.count("preview.camera.start"), 1);
}

fn cold_camera_status(state: &str, frames: u64) -> Value {
    json!({"state": state, "cameraId": "camera:1", "framesCaptured": frames, "updatedAt": "2026-12-24T02:15:11Z"})
}
/// Record pressed on a cold camera, one second into the wait.
/// `held`: the engine answers the camera start only after this long (macOS, Linux).
async fn record_behind_a_cold_camera(
    held: Option<std::time::Duration>,
) -> (
    Arc<Scripted>,
    Arc<Studio<Scripted>>,
    tokio::task::JoinHandle<StartOutcome>,
) {
    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(screen_and_camera().to_string()),
        );
        script.camera_start_hold = held;
        script.camera_start_answers.push_back(Ok(if held.is_some() {
            cold_camera_status("live", 1)
        } else {
            cold_camera_status("starting", 0)
        }));
    });
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    let starter = studio.clone();
    let start = tokio::spawn(async move { starter.start_recording().await });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(backend.count("preview.camera.start"), 1);
    assert_eq!(backend.count("session.start"), 0, "still waiting");
    (backend, studio, start)
}
async fn first_camera_frame(studio: &Arc<Studio<Scripted>>) {
    studio
        .handle_event(BackendEvent::Untyped {
            event: "preview.camera.status".to_string(),
            payload: cold_camera_status("live", 1),
        })
        .await;
}

#[tokio::test(start_paused = true)]
async fn blur_picked_during_the_wait_is_in_the_start() {
    let (backend, studio, start) = record_behind_a_cold_camera(None).await;
    let picker = studio.clone();
    let pick = tokio::spawn(async move {
        picker
            .apply_camera_background(&json!({"mode": "blur", "blurPct": 80, "edges": "balanced"}))
            .await
    });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    first_camera_frame(&studio).await;
    assert_eq!(start.await.unwrap(), StartOutcome::Started);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), pick).await;
    let script = backend.script.lock().unwrap();
    assert!(
        script.started_with[0].layout.camera_background.is_some(),
        "session.start must carry the blur picked during the wait"
    );
}

#[tokio::test(start_paused = true)]
async fn mute_during_the_wait_is_in_the_start() {
    let (backend, studio, start) = record_behind_a_cold_camera(None).await;
    assert!(
        studio
            .set_microphone_muted(videorc_app_core::studio::MicrophoneMode::Mute)
            .await
    );
    first_camera_frame(&studio).await;
    assert_eq!(start.await.unwrap(), StartOutcome::Started);
    let script = backend.script.lock().unwrap();
    assert!(
        script.started_with[0].audio.microphone_muted,
        "the recording must start muted"
    );
}

#[tokio::test(start_paused = true)]
async fn stop_while_the_engine_opens_the_camera_ends_the_start_soon() {
    let (backend, studio, start) =
        record_behind_a_cold_camera(Some(std::time::Duration::from_secs(7))).await;
    let pressed = tokio::time::Instant::now();
    studio.stop().await;
    assert_eq!(start.await.unwrap(), StartOutcome::Cancelled);
    assert_eq!(backend.count("session.start"), 0);
    assert!(
        pressed.elapsed() < std::time::Duration::from_secs(1),
        "Stop took {:?}",
        pressed.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn go_live_with_cold_camera_starts_camera_and_waits_for_first_frame() {
    let camera_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut capture = capture_config_with_twitch();
    capture["sources"] = screen_and_camera()["sources"].clone();
    capture["layout"] = screen_and_camera()["layout"].clone();

    let backend = Scripted::new();
    backend.with(|script| {
        script.settings.insert(
            keys::CAPTURE_CONFIG.to_string(),
            Value::String(capture.to_string()),
        );
        script.require_camera_frame_for_start = Some(camera_ready.clone());
        script
            .camera_start_answers
            .push_back(Ok(cold_camera_status("starting", 0)));
        script.start_answers.push_back(Ok(live("live-cold-cam")));
    });

    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;

    let starter = studio.clone();
    let start = tokio::spawn(async move { starter.start_livestream(None).await });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert_eq!(
        backend.count("preview.camera.start"),
        1,
        "Go Live must start the cold camera before building/sending session.start"
    );
    assert_eq!(
        backend.count("session.start"),
        0,
        "still waiting for frame 1"
    );

    camera_ready.store(true, std::sync::atomic::Ordering::SeqCst);
    first_camera_frame(&studio).await;

    assert_eq!(start.await.unwrap(), StartOutcome::Started);
    assert_eq!(backend.count("session.start"), 1);
}

fn sent_cameras(backend: &Scripted) -> Value {
    let (_, sent) = layout_commits(backend).pop().unwrap();
    sent["sources"]["cameras"].clone()
}

fn scene_names(backend: &Scripted, id: &str) -> Vec<String> {
    stored_scene(backend, id).unwrap()["cameras"]
        .as_array()
        .map(|cameras| {
            cameras
                .iter()
                .map(|camera| camera["id"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Plan 279 M5: Dual split and Picture in picture show the scene's second
/// camera, a cut moves only the main one, and a scene with one camera names
/// no other.
#[tokio::test]
async fn a_two_camera_scene_keeps_its_second_camera_through_a_cut() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert_eq!(sent_cameras(&backend), Value::Null);

    assert!(studio.show_two_cameras("camera-pip").await);
    settled(&studio).await;
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["layout"]["layoutPreset"], "camera-pip");
    assert_eq!(sent["sources"]["cameraId"], "camera:1");
    assert_eq!(sent["sources"]["cameras"], json!(["camera:2"]));
    assert_eq!(
        scene_names(&backend, "default-camera-only"),
        ["camera:1", "camera:2"]
    );

    studio.cut_to_camera("camera:3", false).await.unwrap();
    assert!(studio.apply_layout_preset("dual-split").await);
    settled(&studio).await;
    assert_eq!(camera_in_use(&studio), "camera:3");
    assert_eq!(sent_cameras(&backend), json!(["camera:2"]));

    assert!(studio.choose_second_camera("camera:1").await);
    settled(&studio).await;
    assert_eq!(sent_cameras(&backend), json!(["camera:1"]));

    // Another scene has one camera; back again, both are there.
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(sent_cameras(&backend), Value::Null);
    assert!(apply(&studio, "default-camera-only").await);
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["sources"]["cameraId"], "camera:3");
    assert_eq!(sent["sources"]["cameras"], json!(["camera:1"]));

    // A recording starts with both.
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let start = backend.script.lock().unwrap().started_with.pop().unwrap();
    assert_eq!(start.sources.cameras, ["camera:1"]);
}

/// Dual split and Picture in picture in the Studio (W168): what the Scene page
/// does, with the scene's own layout beside them as the way back, and no camera
/// opened for it.
#[tokio::test]
async fn the_studio_shows_two_cameras_and_goes_back() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let ready_lists = backend.count("cameras.ready.set");
    let shown = || {
        let view = studio.studio_layouts();
        assert!(view.two_cameras.iter().all(|layout| !layout.disabled));
        let on = view.on.map(|on| view.two_cameras[on].id);
        (view.own, on)
    };
    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(shown(), ("Screen + camera", None));
    assert!(!studio.leave_two_cameras().await, "nothing to leave");

    // One after the other, and the way back stays the layout before both.
    for preset in ["dual-split", "camera-pip"] {
        assert!(studio.show_two_cameras(preset).await);
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
        assert_eq!(shown(), ("Screen + camera", Some(preset)));
    }
    assert!(studio.leave_two_cameras().await);
    settled(&studio).await;
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["layout"]["layoutPreset"], "screen-camera");
    assert_eq!(sent["sources"].get("cameras"), None);
    assert_eq!(shown(), ("Screen + camera", None));

    // During a recording too, from another layout.
    assert!(studio.apply_layout_preset("side-by-side").await);
    settled(&studio).await;
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert_eq!(shown(), ("Side by side", Some("dual-split")));
    assert!(studio.leave_two_cameras().await);
    settled(&studio).await;
    assert_eq!(shown(), ("Side by side", None));
    assert!(studio.stop().await);
    let saved = Box::new(status(RecordingState::Idle, Some("s1")));
    studio
        .handle_event(BackendEvent::RecordingStatus(saved))
        .await;

    // The vertical twins, with a way back of their own.
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert!(studio.switch_orientation(true).await);
    settled(&studio).await;
    let own = shown().0;
    assert!(studio.show_two_cameras("vertical-dual-split").await);
    settled(&studio).await;
    assert_eq!(shown(), (own, Some("vertical-dual-split")));
    assert!(studio.leave_two_cameras().await);
    settled(&studio).await;
    assert_eq!(shown(), (own, None));
    assert!(studio.switch_orientation(false).await);
    settled(&studio).await;
    assert_eq!(shown(), ("Side by side", Some("dual-split")));
    assert_eq!(backend.count("cameras.ready.set"), ready_lists);
}

/// The way back when the layout before isn't known, or isn't a preset.
#[tokio::test]
async fn the_way_back_from_two_cameras_is_never_missing() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    let own = || studio.studio_layouts().own;
    let sent_layout = || layout_commits(&backend).pop().unwrap().1["layout"].clone();

    // A Freeform canvas comes back as it was.
    assert!(apply(&studio, "default-screen-camera").await);
    let place = json!({"x": 0.6, "y": 0.6, "width": 0.4, "height": 0.4});
    let mut layout = studio.snapshot().settings.capture_doc["layout"].clone();
    layout["arrangementMode"] = json!("freeform");
    layout["sourceTransformOverrides"] = json!({ "source:camera": place });
    assert!(
        studio
            .apply_layout_patch(layout.as_object().unwrap().clone())
            .await
    );
    settled(&studio).await;
    assert_eq!(own(), "Freeform");
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert_eq!(sent_layout()["arrangementMode"], "preset");
    assert_eq!(own(), "Freeform");
    // What a camera is given beside the other one stays there.
    let options = json!({ "cameraOptions": { "camera:2": { "zoom": 150 } } });
    assert!(
        studio
            .apply_layout_patch(options.as_object().unwrap().clone())
            .await
    );
    settled(&studio).await;
    assert!(sent_layout()["cameraOptions"]["camera:2"].is_object());
    assert!(studio.leave_two_cameras().await);
    settled(&studio).await;
    assert_eq!(sent_layout()["arrangementMode"], "freeform");
    assert_eq!(
        sent_layout()["sourceTransformOverrides"]["source:camera"]["x"],
        0.6
    );
    assert!(
        sent_layout()["cameraOptions"].get("camera:2").is_none(),
        "{}",
        sent_layout()
    );
    assert_eq!(studio.studio_layouts().on, None);

    // Another scene has a way back of its own; a scene without a screen isn't
    // sent to a layout that asks for one.
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert_eq!(own(), "Camera only");
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert_eq!(own(), "Camera only");

    assert!(apply(&studio, "default-screen-camera").await);
    assert_eq!(own(), "Freeform");

    // After a start of the app nothing is known: the plain layout then.
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert!(apply(&studio, "default-screen-camera").await);
    let view = studio.studio_layouts();
    assert_eq!((view.own, view.on), ("Screen + camera", Some(0)));
    assert!(studio.leave_two_cameras().await);
    settled(&studio).await;
    assert_eq!(sent_layout()["layoutPreset"], "screen-camera");
}

fn cameras_status(running: &[&str]) -> videorc_protocol::cameras::CamerasStatus {
    let cameras = ["camera:1", "camera:2", "camera:3"].map(|id| {
        let state = if running.contains(&id) {
            "running"
        } else {
            "paused"
        };
        json!({
            "cameraId": id, "state": state, "main": id == "camera:1", "ready": true,
            "onStream": id == "camera:1"
        })
    });
    serde_json::from_value(json!({ "revision": 1, "cameras": cameras })).unwrap()
}

/// The backend leaves a camera without a picture out, so the scene goes again
/// once that camera runs, and only then.
#[tokio::test]
async fn a_second_camera_that_begins_to_run_gets_its_box() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    let sent = layout_commits(&backend).len();
    let main = cameras_status(&["camera:1"]);
    let another = cameras_status(&["camera:1", "camera:3"]);
    studio.cameras_changed(Some(&main), &another).await;
    studio.cameras_changed(Some(&another), &another).await;
    assert_eq!(layout_commits(&backend).len(), sent, "not this scene's");

    let both = cameras_status(&["camera:1", "camera:2"]);
    studio.cameras_changed(Some(&main), &both).await;
    studio.cameras_changed(Some(&both), &both).await;
    assert_eq!(layout_commits(&backend).len(), sent + 1);
    assert_eq!(sent_cameras(&backend), json!(["camera:2"]));

    // Off the ready list it is off air, and nobody takes its box. Ready again,
    // it is back.
    let ready = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| id.to_string()).collect() };
    for off in [&["camera:1", "camera:3"][..], &["camera:1"]] {
        let sent = layout_commits(&backend).len();
        studio.set_ready_cameras(&ready(off)).await.unwrap();
        studio.cameras_changed(Some(&both), &both).await;
        studio.cameras_changed(Some(&both), &both).await;
        assert_eq!(layout_commits(&backend).len(), sent + 1);
        assert_eq!(sent_cameras(&backend), Value::Null);
        assert!(change_mirror(&studio, true).await);
        assert_eq!(sent_cameras(&backend), Value::Null);

        let all = ready(&["camera:1", "camera:2", "camera:3"]);
        studio.set_ready_cameras(&all).await.unwrap();
        studio.cameras_changed(Some(&both), &both).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
    }

    // A press puts another one there while the scene's own is off the list.
    let off = ready(&["camera:1", "camera:3"]);
    studio.set_ready_cameras(&off).await.unwrap();
    studio.cameras_changed(Some(&both), &both).await;
    settled(&studio).await;
    let config = studio.snapshot().settings.capture_doc.clone();
    let choices = videorc_app_core::studio::cameras::second_camera_choices(&config, &off);
    assert_eq!(choices, Some((ready(&["camera:3"]), String::new())));
    assert!(studio.show_two_cameras("camera-pip").await);
    settled(&studio).await;
    assert_eq!(sent_cameras(&backend), json!(["camera:3"]));
}

/// A change of the layout by hand, which sends the scene again.
async fn change_mirror(studio: &Arc<Studio<Scripted>>, on: bool) -> bool {
    let patch = json!({ "cameraMirror": on }).as_object().unwrap().clone();
    let ok = studio.apply_layout_patch(patch).await;
    settled(studio).await;
    ok
}

/// [`cameras_studio`], in which a camera stands in for a main one that is away,
/// as in the app: the first of the device list.
async fn cameras_studio_with_stand_ins(kept: &[&str]) -> (Arc<Scripted>, Arc<Studio<Scripted>>) {
    let (backend, _) = cameras_studio(kept).await;
    let config = StudioConfig {
        logger: Logger::silent(),
        writer_id: WRITER.to_string(),
        withhold_device_defaults: false,
        ..StudioConfig::default()
    };
    let studio = Arc::new(Studio::new(backend.clone(), config));
    studio.handle_event(ready()).await;
    (backend, studio)
}

/// The cameras `ids` are plugged in, and no other.
async fn plug_in(backend: &Scripted, studio: &Studio<Scripted>, ids: &[&str]) {
    let list = std::iter::once(&"screen:screencapturekit:1").chain(ids);
    let list: Vec<String> = list.map(|id| id.to_string()).collect();
    backend.with(|script| script.device_ids = Some(list));
    studio.refresh_sources().await.unwrap();
}

/// The owner's rule for 0.40.0: a camera nobody picked never goes on air. An
/// unplugged second camera leaves its box empty, also while others are ready,
/// after another scene and after a new start. Only the pick in the Studio is
/// saved with the scene; nothing else writes a camera into it.
#[tokio::test]
async fn an_unplugged_second_camera_keeps_its_box() {
    let all = ["camera:1", "camera:2", "camera:3", "camera:4"];
    for (preset, count, in_studio) in [
        ("dual-split", 3, true),
        ("camera-pip", 4, true),
        ("dual-split", 4, false),
        ("camera-pip", 3, false),
    ] {
        let at = format!("{preset} {count} {in_studio}");
        let ready = &all[..count];
        let (backend, studio) = cameras_studio(ready).await;
        plug_in(&backend, &studio, ready).await;
        assert!(apply(&studio, "default-camera-only").await, "{at}");
        assert!(if in_studio {
            studio.show_two_cameras(preset).await
        } else {
            studio.apply_layout_preset(preset).await
        });
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");
        let known = scene_names(&backend, "default-camera-only");
        let saved = [&["camera:1", "camera:2"][..], &[]][usize::from(!in_studio)];
        assert_eq!(known, saved, "{at}");
        assert_eq!(studio.start_recording().await, StartOutcome::Started);

        // Unplugged while it records: nothing is sent, and what is sent for
        // another reason still names only the camera that is away.
        let sent = layout_commits(&backend).len();
        let with = cameras_status(&["camera:1", "camera:2", "camera:3"]);
        let without = cameras_status(&["camera:1", "camera:3"]);
        let away: Vec<&str> = ready
            .iter()
            .copied()
            .filter(|id| *id != "camera:2")
            .collect();
        plug_in(&backend, &studio, &away).await;
        studio.cameras_changed(Some(&with), &without).await;
        studio.cameras_changed(Some(&without), &without).await;
        assert_eq!(layout_commits(&backend).len(), sent, "{at}");
        assert!(change_mirror(&studio, true).await, "{at}");
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");

        // Another scene, and this one again.
        assert!(apply(&studio, "default-screen-camera").await, "{at}");
        assert_eq!(sent_cameras(&backend), Value::Null, "{at}");
        assert!(apply(&studio, "default-camera-only").await, "{at}");
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");

        // It is back.
        let sent = layout_commits(&backend).len();
        plug_in(&backend, &studio, ready).await;
        studio.cameras_changed(Some(&without), &with).await;
        assert_eq!(layout_commits(&backend).len(), sent + 1, "{at}");
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");

        // Away again, and the app starts anew: still nobody else's box.
        stop_to_idle(&studio).await;
        plug_in(&backend, &studio, &away).await;
        let studio = new_studio(&backend);
        studio.handle_event(crate::ready()).await;
        studio.cameras_changed(None, &without).await;
        assert!(change_mirror(&studio, false).await, "{at}");
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");

        // Only the user puts another one there, also while the box is empty.
        assert!(studio.choose_second_camera("camera:3").await, "{at}");
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:3"]), "{at}");
    }
}

/// The app starts anew on another scene, with the second camera of this one
/// away. The scene never saved a camera, and its box is still nobody else's.
/// Also after its two cameras changed places.
#[tokio::test]
async fn a_scene_knows_its_second_camera_after_a_new_start() {
    let all = ["camera:1", "camera:2", "camera:3"];
    for swapped in [false, true] {
        let (backend, studio) = cameras_studio(&["camera:1", "camera:3", "camera:2"]).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert!(studio.apply_layout_preset("dual-split").await);
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:3"]));
        if swapped {
            studio
                .select_source_device(SourceKind::Camera, Some("camera:3"))
                .await
                .unwrap();
            assert!(change_mirror(&studio, true).await);
            assert_eq!(sent_cameras(&backend), json!(["camera:1"]));
        }
        let saved = scene_names(&backend, "default-camera-only");
        assert!(saved.len() < 2, "nobody picked a second one: {saved:?}");
        assert!(apply(&studio, "default-screen-camera").await);
        settled(&studio).await;

        let (away, there) = if swapped {
            ("camera:1", ["camera:2", "camera:3"])
        } else {
            ("camera:3", ["camera:1", "camera:2"])
        };
        backend.with(|script| {
            let list = std::iter::once("screen:screencapturekit:1").chain(there);
            script.device_ids = Some(list.map(str::to_string).collect());
        });
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert_eq!(sent_cameras(&backend), json!([away]), "swapped: {swapped}");

        // The user's own pick ends it, for the next start too.
        let other = "camera:2";
        assert!(studio.choose_second_camera(other).await);
        settled(&studio).await;
        plug_in(&backend, &studio, &all).await;
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert!(change_mirror(&studio, false).await);
        assert_eq!(sent_cameras(&backend), json!([other]), "swapped: {swapped}");
    }
}

/// The scene's second camera picked as the main one: the camera viewers saw
/// before takes the other box, not one that was only ready.
#[tokio::test]
async fn the_second_camera_as_the_main_one_swaps_the_two() {
    for (in_studio, chosen) in [(true, true), (true, false), (false, false)] {
        let (backend, studio) = cameras_studio(&["camera:3", "camera:2", "camera:1"]).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert!(if in_studio {
            studio.show_two_cameras("dual-split").await
        } else {
            studio.apply_layout_preset("dual-split").await
        });
        settled(&studio).await;
        if chosen {
            assert!(studio.choose_second_camera("camera:2").await);
            settled(&studio).await;
        }
        let second = sent_cameras(&backend)[0].as_str().unwrap().to_string();
        studio
            .select_source_device(SourceKind::Camera, Some(&second))
            .await
            .unwrap();
        let status = cameras_status(&["camera:1", "camera:2", "camera:3"]);
        studio.cameras_changed(Some(&status), &status).await;
        assert!(change_mirror(&studio, true).await);
        assert_eq!(camera_in_use(&studio), json!(second));
        assert_eq!(sent_cameras(&backend), json!(["camera:1"]));
        assert_eq!(scene_names(&backend, "default-camera-only"), [second]);
    }
}

/// A scene whose own camera is away, with another one in its place: by a press
/// of the scene, or by the stand-in while nothing records. A two-camera layout
/// picked now starts with a camera that is there, and the scene keeps its own.
#[tokio::test]
async fn a_two_camera_layout_keeps_the_scenes_missing_main_camera() {
    let all = ["camera:1", "camera:2", "camera:3"];
    for (idle_stand_in, in_studio) in [(false, false), (false, true), (true, false), (true, true)] {
        let at = format!("{idle_stand_in} {in_studio}");
        // Camera 1 is the camera of the other scenes, camera 3 this scene's.
        let (backend, studio) = cameras_studio_with_stand_ins(&all).await;
        assert!(apply(&studio, "default-camera-only").await, "{at}");
        studio.cut_to_camera("camera:3", false).await.unwrap();
        assert_eq!(scene_names(&backend, "default-camera-only"), ["camera:3"]);
        if !idle_stand_in {
            assert!(apply(&studio, "default-screen-camera").await, "{at}");
            assert_eq!(camera_in_use(&studio), "camera:1", "{at}");
        }
        plug_in(&backend, &studio, &["camera:1", "camera:2"]).await;
        if !idle_stand_in {
            assert!(apply(&studio, "default-camera-only").await, "{at}");
        }
        assert_eq!(camera_in_use(&studio), "camera:1", "{at}");

        assert!(if in_studio {
            studio.show_two_cameras("dual-split").await
        } else {
            studio.apply_layout_preset("dual-split").await
        });
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");
        let names = scene_names(&backend, "default-camera-only");
        let saved = &["camera:3", "camera:2"][..if in_studio { 2 } else { 1 }];
        assert_eq!(names, saved, "{at}");

        plug_in(&backend, &studio, &all).await;
        assert!(apply(&studio, "default-screen-camera").await, "{at}");
        assert!(apply(&studio, "default-camera-only").await, "{at}");
        assert_eq!(camera_in_use(&studio), "camera:3", "{at}");
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]), "{at}");
    }
}

/// A scene that saved no camera, whose second one becomes the main one with
/// nobody to change places with: after Camera Off, and after a cut in another
/// scene. The third camera stays off air.
#[tokio::test]
async fn a_second_camera_that_becomes_the_main_one_alone_brings_no_third_one() {
    let all = ["camera:1", "camera:2", "camera:3"];
    for after_off in [true, false] {
        let (backend, studio) = cameras_studio(&all).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert!(studio.apply_layout_preset("dual-split").await);
        settled(&studio).await;
        assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
        if after_off {
            for camera in [None, Some("camera:2")] {
                studio
                    .select_source_device(SourceKind::Camera, camera)
                    .await
                    .unwrap();
                settled(&studio).await;
            }
        } else {
            assert!(apply(&studio, "default-screen-camera").await);
            studio.cut_to_camera("camera:2", false).await.unwrap();
            plug_in(&backend, &studio, &["camera:2", "camera:3"]).await;
            assert!(apply(&studio, "default-camera-only").await);
        }
        let status = cameras_status(&["camera:2", "camera:3"]);
        studio.cameras_changed(Some(&status), &status).await;
        settled(&studio).await;
        assert!(change_mirror(&studio, true).await);
        assert_eq!(camera_in_use(&studio), "camera:2", "{after_off}");
        for (_, sent) in layout_commits(&backend) {
            let shown = &sent["sources"]["cameras"];
            assert_ne!(*shown, json!(["camera:3"]), "{after_off}");
        }

        // By a press it goes on.
        assert!(studio.show_two_cameras("camera-pip").await);
        settled(&studio).await;
        assert_ne!(sent_cameras(&backend), Value::Null, "{after_off}");
    }
}

/// The second camera has the place of the scene's main one, and another layout
/// is pressed: the saved scene doesn't change.
#[tokio::test]
async fn a_layout_pressed_during_a_stand_in_leaves_the_saved_cameras() {
    let (backend, studio) =
        cameras_studio_with_stand_ins(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("camera-pip").await);
    settled(&studio).await;
    plug_in(&backend, &studio, &["camera:2", "camera:3"]).await;
    assert_eq!(camera_in_use(&studio), "camera:2");
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert_eq!(sent_cameras(&backend), json!(["camera:1"]));
    assert_eq!(
        scene_names(&backend, "default-camera-only"),
        ["camera:1", "camera:2"]
    );
}

/// Another second camera was chosen since: the one the scene started with is
/// forgotten, also while the chosen one stands in for the main camera.
#[tokio::test]
async fn a_chosen_second_camera_ends_the_one_from_the_start() {
    let (backend, studio) =
        cameras_studio_with_stand_ins(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.apply_layout_preset("dual-split").await);
    settled(&studio).await;
    assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
    assert!(studio.choose_second_camera("camera:3").await);
    settled(&studio).await;

    // Camera 3 stands in: the device list has it first.
    plug_in(&backend, &studio, &["camera:3", "camera:2"]).await;
    assert_eq!(camera_in_use(&studio), "camera:3");
    let status = cameras_status(&["camera:2", "camera:3"]);
    studio.cameras_changed(Some(&status), &status).await;
    settled(&studio).await;
    assert!(change_mirror(&studio, true).await);
    assert_eq!(sent_cameras(&backend), json!(["camera:1"]));
}

/// The swap when only the 9:16 stream shows two: its second camera picked, or
/// cut to, as the main one.
#[tokio::test]
async fn the_vertical_streams_second_camera_as_the_main_one_swaps_the_two() {
    for cut in [true, false] {
        let (backend, studio) = cameras_studio(&["camera:3", "camera:1", "camera:2"]).await;
        let config = capture_config_with_vertical_destination(true).to_string();
        backend.with(|script| {
            script
                .settings
                .insert(keys::CAPTURE_CONFIG.to_string(), Value::String(config));
        });
        drop(studio);
        let studio = new_studio(&backend);
        studio.handle_event(ready()).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert!(studio.show_two_cameras("dual-split").await);
        settled(&studio).await;
        assert!(studio.choose_second_camera("camera:2").await);
        settled(&studio).await;
        assert!(studio.apply_layout_preset("camera-only").await);
        settled(&studio).await;
        let split = json!({ "layoutPreset": "vertical-dual-split" });
        let split = split.as_object().unwrap().clone();
        assert!(studio.edit_vertical_stream_layout(split).await);

        if cut {
            studio.cut_to_camera("camera:2", false).await.unwrap();
        } else {
            studio
                .select_source_device(SourceKind::Camera, Some("camera:2"))
                .await
                .unwrap();
        }
        studio.flush_settings().await.unwrap();
        assert_eq!(scene_names(&backend, "default-camera-only"), ["camera:2"]);
        assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);
        let start = backend.script.lock().unwrap().started_with.pop().unwrap();
        assert_eq!(start.sources.camera_id.as_deref(), Some("camera:2"));
        assert_eq!(start.sources.cameras, ["camera:1"]);
    }
}

/// While nothing records or is live, another camera stands in for a main one
/// that is away. When that is the scene's second camera, its own box waits.
#[tokio::test]
async fn a_stand_in_for_the_main_camera_brings_no_third_one() {
    let (backend, studio) =
        cameras_studio_with_stand_ins(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    let sent = layout_commits(&backend).len();

    plug_in(&backend, &studio, &["camera:2", "camera:3"]).await;
    let status = cameras_status(&["camera:2", "camera:3"]);
    studio.cameras_changed(Some(&status), &status).await;
    settled(&studio).await;
    assert!(change_mirror(&studio, true).await);
    assert_eq!(camera_in_use(&studio), "camera:2", "the stand-in, as today");
    for (_, sent) in layout_commits(&backend).split_off(sent) {
        assert_eq!(sent["sources"]["cameras"], json!(["camera:1"]));
    }

    let all = ["camera:1", "camera:2", "camera:3"];
    plug_in(&backend, &studio, &all).await;
    let status = cameras_status(&all);
    studio.cameras_changed(Some(&status), &status).await;
    settled(&studio).await;
    assert!(change_mirror(&studio, false).await);
    assert_eq!(camera_in_use(&studio), "camera:1");
    assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
}

/// The 9:16 stream of a scene that remembers no second camera: unplugged or
/// off the ready list, its box is nobody else's.
#[tokio::test]
async fn the_vertical_stream_keeps_its_second_camera_too() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    let config = capture_config_with_vertical_destination(true).to_string();
    backend.with(|script| {
        script
            .settings
            .insert(keys::CAPTURE_CONFIG.to_string(), Value::String(config));
    });
    drop(studio);
    let studio = new_studio(&backend);
    studio.handle_event(ready()).await;
    assert!(apply(&studio, "default-camera-only").await);
    let edit = async |patch: Value| {
        let patch = patch.as_object().unwrap().clone();
        assert!(studio.edit_vertical_stream_layout(patch).await);
        let before = leg_sends(&backend).len();
        studio.drain_vertical_leg().await;
        let mut sends = leg_sends(&backend);
        assert_eq!(sends.len(), before + 1, "the edit goes live");
        sends.pop().unwrap()["sources"]["cameras"].clone()
    };
    assert_eq!(studio.start_livestream(None).await, StartOutcome::Started);
    let shown = edit(json!({ "layoutPreset": "vertical-dual-split" })).await;
    assert_eq!(shown, json!(["camera:2"]));

    let with = cameras_status(&["camera:1", "camera:2", "camera:3"]);
    let without = cameras_status(&["camera:1", "camera:3"]);
    plug_in(&backend, &studio, &["camera:1", "camera:3"]).await;
    studio.cameras_changed(Some(&with), &without).await;
    let shown = edit(json!({ "cameraZoom": 120 })).await;
    assert_eq!(shown, json!(["camera:2"]), "unplugged");

    studio
        .set_ready_cameras(&["camera:1".to_string(), "camera:3".to_string()])
        .await
        .unwrap();
    // It goes off air at once, without another change of the scene.
    studio.cameras_changed(Some(&without), &without).await;
    studio.drain_vertical_leg().await;
    let last = leg_sends(&backend).pop().unwrap();
    assert_eq!(
        last["sources"]["cameras"],
        Value::Null,
        "off the ready list"
    );
    let sent = layout_commits(&backend).len();
    studio.cameras_changed(Some(&without), &without).await;
    assert_eq!(layout_commits(&backend).len(), sent, "once");
    let shown = edit(json!({ "cameraZoom": 140 })).await;
    assert_eq!(shown, Value::Null, "and nobody takes its box");
    assert_eq!(sent_cameras(&backend), Value::Null, "the program has one");
}

/// A session says which sources it has; that is news, not a wish. Its other
/// cameras are the scene's: one the app didn't send (another client's, or its
/// own from a moment ago) stays on stream and is never answered with a scene.
#[tokio::test]
async fn the_cameras_a_session_confirms_send_no_scene() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    let both = cameras_status(&["camera:1", "camera:2"]);
    let confirm = async |cameras: Value| {
        let snapshot = serde_json::from_value(json!({
            "sessionId": "rec-1", "sourceRevision": 1,
            "confirmed": { "cameraId": "camera:1", "cameras": cameras, "testPattern": false },
        }))
        .unwrap();
        let current = studio.snapshot().settings.capture_doc["sources"].clone();
        let confirmed = videorc_app_core::studio::live_sources::confirmed_source_selection(
            &current,
            &snapshot,
            &[],
        );
        studio.note_session_sources_confirmed(confirmed).await;
        studio.cameras_changed(Some(&both), &both).await;
        settled(&studio).await;
    };

    // One camera in the app's scene, two in the session's.
    assert!(apply(&studio, "default-camera-only").await);
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let sent = layout_commits(&backend).len();
    confirm(json!(["camera:2"])).await;
    assert_eq!(layout_commits(&backend).len(), sent);

    // Two in the app's scene, and the session still names the one before.
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    let sent = layout_commits(&backend).len();
    confirm(json!(["camera:3"])).await;
    assert_eq!(layout_commits(&backend).len(), sent);
    assert_eq!(sent_cameras(&backend), json!(["camera:2"]));
}

/// Plan 279 with a recording whose picture is fixed: no cut and no second
/// camera, with the same notice, and nothing written. A change of the cameras
/// nobody asked for says nothing and goes out when the recording has ended.
#[tokio::test]
async fn the_cameras_stay_while_the_recordings_picture_is_fixed() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    backend.with(|script| {
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")))
    });
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let mut notices = studio.notices();
    let commits = layout_commits(&backend).len();
    let written = backend.script.lock().unwrap().settings_sent.len();
    let cuts = backend.count("compositor.cameraCut");

    let both = cameras_status(&["camera:1", "camera:2"]);
    let all = videorc_app_core::cameras::entries(&both, &[]);
    studio.press_camera_cut(&all[1], false, &all).await;
    assert!(!studio.show_two_cameras("camera-pip").await);
    assert!(!studio.leave_two_cameras().await);
    assert!(!studio.choose_second_camera("camera:3").await);
    assert!(!studio.add_camera_to_canvas("camera:3").await);
    assert!(!studio.remove_camera_from_canvas("camera:2").await);
    assert!(
        !studio
            .apply_background_of(Some("camera:2"), &json!({ "mode": "blur" }))
            .await
    );
    assert_eq!(said(&mut notices), vec![fixed_picture_notice(); 7]);
    assert_eq!(backend.count("compositor.cameraCut"), cuts);
    assert_eq!(
        backend.script.lock().unwrap().settings_sent.len(),
        written,
        "a refused change writes nothing"
    );

    let main = cameras_status(&["camera:1"]);
    let waiting: Vec<_> = (0..2)
        .map(|_| {
            let (studio, main, both) = (studio.clone(), main.clone(), both.clone());
            tokio::spawn(async move { studio.cameras_changed(Some(&main), &both).await })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(layout_commits(&backend).len(), commits);
    assert!(said(&mut notices).is_empty(), "nobody asked");
    assert!(studio.stop().await);
    for change in waiting {
        tokio::time::timeout(std::time::Duration::from_secs(5), change)
            .await
            .expect("it goes on when the recording has ended")
            .unwrap();
    }
    assert_eq!(layout_commits(&backend).len(), commits + 1, "once");
}

/// The other two ways to more than one whole camera: a saved scene that has
/// them, and a cut to the close-up.
#[tokio::test]
async fn a_scene_with_two_cameras_and_a_close_up_wait_for_the_next_recording() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("dual-split").await);
    settled(&studio).await;
    assert!(apply(&studio, "default-screen-only").await);
    settled(&studio).await;
    backend.with(|script| {
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")))
    });
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let mut notices = studio.notices();
    let commits = layout_commits(&backend).len();
    let before = studio.snapshot().scenes.on_stream_id;

    assert!(!studio.apply_saved_scene_by_id("default-camera-only").await);
    let all = videorc_app_core::cameras::entries(&cameras_status(&["camera:1", "camera:2"]), &[]);
    studio.press_camera_cut(&all[0], true, &all).await;
    assert_eq!(said(&mut notices), vec![fixed_picture_notice(); 2]);
    assert_eq!(layout_commits(&backend).len(), commits);
    assert_eq!(backend.count("compositor.cameraCut"), 0);
    assert_eq!(studio.snapshot().scenes.on_stream_id, before);
}

/// With one camera nothing goes out after such a recording either.
#[tokio::test]
async fn one_camera_sends_nothing_after_a_fixed_picture() {
    let (backend, studio) = cameras_studio(&[]).await;
    assert!(apply(&studio, "default-camera-only").await);
    backend.with(|script| {
        script
            .start_answers
            .push_back(Ok(fixed_picture_recording("rec-1")))
    });
    assert_eq!(studio.start_recording().await, StartOutcome::Started);
    let commits = layout_commits(&backend).len();
    let waiting = {
        let (studio, main) = (studio.clone(), cameras_status(&["camera:1"]));
        tokio::spawn(async move { studio.cameras_changed(None, &main).await })
    };
    assert!(studio.stop().await);
    tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
        .await
        .expect("it ends")
        .unwrap();
    assert_eq!(layout_commits(&backend).len(), commits);
}

/// A twin was plugged in: the camera is listed under a new id and still runs
/// under its old one, by which the backend's answers name it. The app keeps
/// its own, or the camera would leave the canvas with the next scene.
#[tokio::test]
async fn a_camera_that_runs_under_its_old_id_stays_in_the_scene() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    backend.with(|script| script.runs_under = Some(("camera:2".into(), "camera:old".into())));
    // The box keeps the backend's id, for the edits sent to it. Already the
    // first scene of a launch goes by the app's id beside it.
    let renamed = (
        "source:camera:camera:old".to_string(),
        Some("camera:2".to_string()),
    );
    let launched = new_studio(&backend);
    launched.handle_event(ready()).await;
    assert_eq!(last_box(&launched), renamed);
    studio.refresh_sources().await.unwrap();
    assert!(apply(&studio, "default-camera-only").await);
    let mut layout = studio.snapshot().settings.capture_doc["layout"].clone();
    layout["arrangementMode"] = json!("freeform");
    layout["sourceTransformOverrides"] =
        json!({"source:camera": {"x": 0.6, "y": 0.6, "width": 0.4, "height": 0.4}});
    let patch = layout.as_object().unwrap().clone();
    assert!(studio.apply_layout_patch(patch).await);
    settled(&studio).await;
    assert!(studio.add_camera_to_canvas("camera:2").await);
    settled(&studio).await;

    let boxes = |layout: &Value| -> Vec<String> {
        let boxes = layout["sourceTransformOverrides"].as_object().unwrap();
        boxes.keys().cloned().collect()
    };
    let snapshot = studio.snapshot();
    let layout = &snapshot.settings.capture_doc["layout"];
    let own = ["source:camera", "source:camera:camera:2"];
    assert_eq!(boxes(layout), own);
    assert!(layout["cameraOptions"].get("camera:2").is_some());
    assert!(layout["cameraOptions"].get("camera:old").is_none());
    assert!(!studio.add_camera_to_canvas("camera:2").await, "once");
    assert_eq!(last_box(&studio), renamed);

    // The next change of the scene still has it, once.
    let patch = json!({ "cameraMirror": true });
    let patch = patch.as_object().unwrap().clone();
    assert!(studio.apply_layout_patch(patch).await);
    settled(&studio).await;
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["sources"]["cameras"], json!(["camera:2"]));
    assert_eq!(boxes(&sent["layout"]), own);

    // A status from before the backend had the new ready list.
    let status = json!({ "revision": 1, "cameras": [{
        "cameraId": "camera:old", "state": "running", "main": false,
        "ready": true, "onStream": true,
    }]});
    let status = studio.status_with_own_ids(serde_json::from_value(status).unwrap());
    assert_eq!(status.cameras[0].camera_id, "camera:2");

    // A cut to it is a cut to the camera the app knows, by either id.
    studio.cut_to_camera("camera:old", false).await.unwrap();
    assert_eq!(camera_in_use(&studio), "camera:2");
    assert_eq!(
        stored_scene(&backend, "default-camera-only").unwrap()["cameras"][0]["id"],
        "camera:2"
    );
}

/// Plan 279 M6: Add camera puts a ready camera in a free corner of a Freeform
/// canvas; taking it off leaves the rest.
#[tokio::test]
async fn a_freeform_canvas_takes_more_cameras() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2", "camera:3"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(
        !studio.add_camera_to_canvas("camera:2").await,
        "only in Freeform"
    );
    let mut layout = studio.snapshot().settings.capture_doc["layout"].clone();
    layout["arrangementMode"] = json!("freeform");
    layout["sourceTransformOverrides"] =
        json!({"source:camera": {"x": 0.6, "y": 0.6, "width": 0.4, "height": 0.4}});
    assert!(
        studio
            .apply_layout_patch(layout.as_object().unwrap().clone())
            .await
    );
    settled(&studio).await;
    assert_eq!(sent_cameras(&backend), Value::Null);

    assert!(studio.add_camera_to_canvas("camera:3").await);
    settled(&studio).await;
    assert!(!studio.add_camera_to_canvas("camera:3").await, "once");
    assert!(
        !studio.add_camera_to_canvas("camera:1").await,
        "the main one"
    );
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["sources"]["cameras"], json!(["camera:3"]));
    let boxes = &sent["layout"]["sourceTransformOverrides"];
    assert_eq!(boxes["source:camera"]["x"], 0.6);
    assert!(boxes["source:camera:camera:3"]["width"].as_f64().unwrap() > 0.0);
    assert!(sent["layout"]["cameraOptions"]["camera:3"]["shape"].is_string());
    let kept = stored_scene(&backend, "default-camera-only").unwrap();
    assert!(
        kept["layouts"]
            .to_string()
            .contains("source:camera:camera:3"),
        "the scene remembers it: {kept}"
    );

    assert!(studio.remove_camera_from_canvas("camera:3").await);
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert!(sent["sources"].get("cameras").is_none());
    assert_eq!(
        sent["layout"]["sourceTransformOverrides"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}

/// Plan 279 M5: a change on the Scene page reaches only the selected camera,
/// and a background reaches the camera itself first.
#[tokio::test]
async fn each_camera_of_a_scene_has_its_own_settings() {
    let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
    assert!(apply(&studio, "default-camera-only").await);
    assert!(studio.show_two_cameras("camera-pip").await);
    settled(&studio).await;
    let second = Some("camera:2");
    let patch = |value: Value| value.as_object().unwrap().clone();

    let circle = patch(json!({"cameraShape": "circle", "cameraZoom": 130}));
    assert!(studio.apply_camera_patch(second, circle).await);
    let fit = patch(json!({"cameraFit": "fit"}));
    assert!(studio.apply_camera_patch(None, fit).await);
    assert!(
        studio
            .apply_camera_look(second, json!({"contrast": 1.25}))
            .await
    );
    settled(&studio).await;
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["layout"]["cameraZoom"], 100);
    assert_eq!(sent["layout"]["cameraFit"], "fit");
    assert!(sent["layout"].get("cameraLook").is_none());
    let own = &sent["layout"]["cameraOptions"]["camera:2"];
    assert_eq!(
        (&own["shape"], &own["zoom"], &own["fit"]),
        (&json!("circle"), &json!(130), &json!("fill"))
    );
    assert_eq!(own["look"]["contrast"], 1.25);

    let blur = json!({"mode": "blur", "blurPct": 70});
    assert!(studio.apply_background_of(second, &blur).await);
    settled(&studio).await;
    let ready = backend.script.lock().unwrap().ready_lists.pop().unwrap();
    assert!(ready["cameras"][0].get("background").is_none());
    assert_eq!(ready["cameras"][1]["background"]["mode"], "blur");

    let zoom = patch(json!({"cameraZoom": 140}));
    assert!(studio.apply_camera_patch(None, zoom).await);
    assert!(studio.reset_camera(second).await);
    settled(&studio).await;
    let (_, sent) = layout_commits(&backend).pop().unwrap();
    assert_eq!(sent["layout"]["cameraZoom"], 140, "the main camera's stays");
    assert_eq!(
        sent["layout"]["cameraOptions"]["camera:2"]["shape"],
        "rectangle"
    );
}

/// A layout changed while a second camera's list is tried again stays.
#[tokio::test(start_paused = true)]
async fn a_second_cameras_blur_never_undoes_a_newer_layout() {
    for refusals in [1usize, 9] {
        let (backend, studio) = cameras_studio(&["camera:1", "camera:2"]).await;
        assert!(apply(&studio, "default-camera-only").await);
        assert!(studio.show_two_cameras("camera-pip").await);
        settled(&studio).await;
        backend.with(|script| script.ready_refusals = refusals);
        let pick = {
            let studio = studio.clone();
            tokio::spawn(async move {
                studio
                    .apply_background_of(Some("camera:2"), &json!({"mode": "blur", "blurPct": 60}))
                    .await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let zoom = json!({"cameraZoom": 140});
        assert!(
            studio
                .apply_camera_patch(None, zoom.as_object().unwrap().clone())
                .await
        );
        settled(&studio).await;
        assert_eq!(pick.await.unwrap(), refusals == 1);
        settled(&studio).await;
        let (_, sent) = layout_commits(&backend).pop().unwrap();
        assert_eq!(sent["layout"]["cameraZoom"], 140);
        assert_eq!(
            studio.snapshot().settings.capture_doc["layout"]["cameraZoom"],
            140
        );
    }
}

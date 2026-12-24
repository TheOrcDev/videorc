use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::mpsc;
use videorc_protocol::overlay_layout::OverlayRect;
use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendConnection, BackendHealth,
    Device, DeviceKind, DeviceList, DeviceStatus, PreviewScreenStartParams, PreviewScreenStatus,
    RecordingStatus, Scene, SessionStopParams, StartSessionParams, ToolStatus,
};

use super::*;
use crate::client::methods::AgentIntentAckParams;
use crate::client::{BackendEvent, RpcError};
use crate::livestream::details::{MetadataDraft, Privacy};
use crate::livestream::golive::{DestinationPreflight, Preflight};
use crate::livestream::targets::Target;
use crate::studio::agent_go_live::{
    HeadlessDecision, HeadlessGoLiveInput, decide_headless_go_live, headless_exclusions,
};
use crate::studio::agent_scene::{SceneRect, overlay_placement, preset_corner_rect};
use crate::studio::agent_settings::CURATED_SETTINGS;
use crate::studio::agent_surface::build_agent_surface;
use crate::studio::remote::{RemoteExtras, RemoteWindows};
use crate::studio::settings::keys;
use crate::studio::test_support;
use crate::studio::{Studio, StudioBackend, StudioConfig};

#[derive(Default)]
struct Recorded {
    listened: usize,
    acks: Vec<AgentIntentAckParams>,
    surfaces: Vec<Value>,
    scene_calls: Vec<(String, Value)>,
    agents_enabled: bool,
    settings: serde_json::Map<String, Value>,
    revision: u64,
    session_starts: usize,
    vcam_calls: Vec<(String, Value)>,
    vcam_set_error: Option<RpcError>,
}

struct AgentFakeBackend {
    state: Mutex<Recorded>,
}

impl AgentFakeBackend {
    fn new(agents_enabled: bool) -> Arc<Self> {
        let mut state = Recorded {
            agents_enabled,
            ..Recorded::default()
        };
        state.settings.insert(
            keys::CAPTURE_CONFIG.into(),
            Value::String(
                json!({
                    "sources": { "microphoneId": "mic-1", "microphoneName": "Studio Mic" },
                    "audio": { "microphoneMuted": false, "microphoneGainDb": 0, "systemAudioEnabled": false },
                    "video": { "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 10000 },
                    "layout": { "layoutPreset": "screen-camera" },
                    "recordEnabled": true,
                    "captions": { "enabled": false, "language": "auto" },
                    "replayBuffer": { "enabled": false },
                    "streaming": {
                        "targets": [
                            {
                                "id": "t1",
                                "platform": "twitch",
                                "label": "Twitch",
                                "enabled": true,
                                "authMode": "manual-rtmp",
                                "serverUrl": "rtmp://secret.example/live",
                                "streamKey": "live_super_secret_key_12345",
                                "streamKeyPresent": true
                            }
                        ],
                        "enabledTargetIds": ["t1"]
                    }
                })
                .to_string(),
            ),
        );
        Arc::new(Self {
            state: Mutex::new(state),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Recorded> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl StudioBackend for AgentFakeBackend {
    async fn health(&self) -> Result<BackendHealth, RpcError> {
        Ok(BackendHealth {
            status: "ok".into(),
            version: "test".into(),
            platform: "darwin".into(),
            ffmpeg: ToolStatus {
                path: "/ffmpeg".into(),
                available: true,
                version: None,
                message: None,
            },
            database_path: "/db".into(),
            secret_store_backend: "keychain".into(),
        })
    }

    async fn devices(&self) -> Result<DeviceList, RpcError> {
        Ok(DeviceList {
            devices: vec![
                Device {
                    id: "mic-1".into(),
                    name: "Studio Mic".into(),
                    kind: DeviceKind::Microphone,
                    status: DeviceStatus::Available,
                    width: None,
                    height: None,
                    app: None,
                    window_title: None,
                    detail: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    only_known_display: None,
                },
                Device {
                    id: "sys-1".into(),
                    name: "System audio".into(),
                    kind: DeviceKind::SystemAudio,
                    status: DeviceStatus::Available,
                    width: None,
                    height: None,
                    app: None,
                    window_title: None,
                    detail: None,
                    display_uuid: None,
                    alternate_id: None,
                    builtin: None,
                    only_known_display: None,
                },
            ],
            warnings: vec![],
        })
    }

    async fn recording_status(&self) -> Result<RecordingStatus, RpcError> {
        Ok(serde_json::from_value(json!({ "state": "idle" })).expect("idle status"))
    }

    async fn scene(&self) -> Result<Scene, RpcError> {
        Ok(Scene {
            id: "scene-1".into(),
            name: "Scene 1".into(),
            sources: vec![],
            outputs: vec![],
            background: None,
        })
    }

    async fn settings_get(
        &self,
        _params: UiSettingsGetParams,
    ) -> Result<UiSettingsSnapshot, RpcError> {
        let state = self.lock();
        Ok(UiSettingsSnapshot {
            revision: state.revision,
            entries: state
                .settings
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            local_storage_migrated: true,
        })
    }

    async fn settings_set(
        &self,
        params: UiSettingsSetParams,
    ) -> Result<UiSettingsChange, RpcError> {
        let mut state = self.lock();
        state.revision += 1;
        let mut put = std::collections::BTreeMap::new();
        for (k, v) in params.put {
            state.settings.insert(k.clone(), v.clone());
            put.insert(k, v);
        }
        let mut delete = Vec::new();
        for k in params.delete {
            state.settings.remove(&k);
            delete.push(k);
        }
        Ok(UiSettingsChange {
            revision: state.revision,
            put,
            delete,
            writer: params.writer,
        })
    }

    async fn session_start(
        &self,
        _params: StartSessionParams,
    ) -> Result<RecordingStatus, RpcError> {
        self.lock().session_starts += 1;
        self.recording_status().await
    }

    async fn session_stop(&self, _params: SessionStopParams) -> Result<RecordingStatus, RpcError> {
        self.recording_status().await
    }

    async fn audio_processing_update(
        &self,
        _params: AudioProcessingUpdateParams,
    ) -> Result<AudioProcessingUpdateResult, RpcError> {
        Err(RpcError::not_connected("audio.processing.update"))
    }

    async fn remote_intent_ack(
        &self,
        _params: crate::client::methods::RemoteIntentAckParams,
    ) -> Result<(), RpcError> {
        Ok(())
    }

    async fn remote_surface_publish(&self, _snapshot: Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn preview_screen_start(
        &self,
        _params: PreviewScreenStartParams,
    ) -> Result<PreviewScreenStatus, RpcError> {
        Err(RpcError::not_connected("preview.screen.start"))
    }

    async fn agent_intent_listen(&self) -> Result<(), RpcError> {
        self.lock().listened += 1;
        Ok(())
    }

    async fn agent_intent_ack(&self, params: AgentIntentAckParams) -> Result<(), RpcError> {
        self.lock().acks.push(params);
        Ok(())
    }

    async fn agent_surface_publish(&self, payload: Value) -> Result<(), RpcError> {
        self.lock().surfaces.push(payload);
        Ok(())
    }

    async fn agents_status(&self) -> Result<Value, RpcError> {
        let enabled = self.lock().agents_enabled;
        Ok(json!({ "enabled": enabled }))
    }

    async fn screens_list(&self) -> Result<Vec<videorc_protocol::StreamScreen>, RpcError> {
        Ok(vec![videorc_protocol::StreamScreen {
            id: "brb".into(),
            name: "BRB".into(),
            image_path: "/screens/brb.png".into(),
            thumbnail_path: None,
            sort_order: 0,
            status: videorc_protocol::StreamScreenStatus::Ready,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            video: None,
        }])
    }

    async fn screens_activate(
        &self,
        _screen_id: &str,
    ) -> Result<videorc_protocol::StreamScreen, RpcError> {
        Ok(self.screens_list().await?.remove(0))
    }

    async fn screens_clear(&self) -> Result<(), RpcError> {
        Ok(())
    }

    async fn scene_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        self.lock().scene_calls.push((method.to_string(), params));
        if method == "overlays.layout.get" {
            return Ok(json!({
                "highlight": { "horizontal": { "x": 0.04, "y": 0.7, "w": 0.6, "h": 0.26 }, "vertical": { "x": 0.11, "y": 0.58, "w": 0.78, "h": 0.2 }, "showOnStream": true, "showInRecording": true },
                "captions": { "horizontal": { "x": 0.04, "y": 0.8, "w": 0.92, "h": 0.16 }, "vertical": { "x": 0.12, "y": 0.64, "w": 0.76, "h": 0.14 }, "showOnStream": false, "showInRecording": false },
                "buddy": { "horizontal": { "x": 0.78, "y": 0.64, "w": 0.18, "h": 0.32 }, "vertical": { "x": 0.34, "y": 0.6, "w": 0.32, "h": 0.18 }, "showOnStream": true, "showInRecording": true },
                "chat": { "horizontal": { "x": 0.66, "y": 0.04, "w": 0.3, "h": 0.44 }, "vertical": { "x": 0.1, "y": 0.08, "w": 0.8, "h": 0.3 }, "showOnStream": false, "showInRecording": false }
            }));
        }
        if method == "banners.list" {
            return Ok(json!([]));
        }
        if method == "banners.hide" {
            return Ok(json!([]));
        }
        if method == "screen.hide" {
            return Ok(json!({ "hidden": true, "reason": "you" }));
        }
        Err(RpcError::not_connected(method))
    }

    /// The backend's Videorc Camera methods: `virtualCamera.status` and
    /// `virtualCamera.set { on }`; any other name is unknown, as there.
    async fn virtual_camera_request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let mut state = self.lock();
        state.vcam_calls.push((method.to_string(), params.clone()));
        match method {
            "virtualCamera.status" => Ok(json!({ "on": false, "available": true, "state": "off" })),
            "virtualCamera.set" => {
                if let Some(error) = state.vcam_set_error.clone() {
                    return Err(error);
                }
                let on = params["on"]
                    .as_bool()
                    .expect("virtualCamera.set takes { on }");
                Ok(
                    json!({ "on": on, "available": true, "state": if on { "ready" } else { "off" } }),
                )
            }
            _ => Err(RpcError::new(
                method,
                "unknown-method",
                format!("Unknown method: {method}"),
            )),
        }
    }
}

fn intent(id: &str, agent_id: &str, tool: &str, args: Value) -> AgentIntentEnvelope {
    AgentIntentEnvelope {
        intent_id: id.into(),
        agent_id: agent_id.into(),
        agent_name: "Smoke Agent".into(),
        tool: tool.into(),
        args,
        deadline_at: None,
        generation: Some(1),
    }
}

#[test]
fn catalog_parity_matches_protocol_fixtures_agent_tools_json() {
    let fixture_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../protocol-fixtures/agent-tools.json");
    let raw = std::fs::read_to_string(&fixture_path)
        .expect("protocol-fixtures/agent-tools.json should be readable");
    let doc: Value = serde_json::from_str(&raw).expect("valid JSON");
    let tools = doc["tools"].as_array().expect("tools array");

    let expected_studio: BTreeSet<&str> = tools
        .iter()
        .filter(|t| t["runsIn"].as_str() == Some("studio"))
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let actual_studio: BTreeSet<&str> = STUDIO_AGENT_TOOLS.iter().copied().collect();
    assert_eq!(actual_studio, expected_studio);

    let expected_buddy: BTreeSet<&str> = tools
        .iter()
        .filter(|t| t["runsIn"].as_str() == Some("studio") && t["buddy"].as_bool() == Some(true))
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let actual_buddy: BTreeSet<&str> = BUDDY_ALLOWED_STUDIO_TOOLS.iter().copied().collect();
    assert_eq!(actual_buddy, expected_buddy);

    let update_settings_tool = tools
        .iter()
        .find(|t| t["name"].as_str() == Some("update_settings"))
        .expect("update_settings tool");
    let expected_curated: BTreeSet<&str> = update_settings_tool["inputSchema"]["properties"]
        .as_object()
        .expect("properties")
        .keys()
        .map(String::as_str)
        .collect();
    let actual_curated: BTreeSet<&str> = CURATED_SETTINGS.iter().copied().collect();
    assert_eq!(actual_curated, expected_curated);
}

#[test]
fn cancel_and_deadline_rules_match_electron() {
    let agent_call = intent("i1", "agent-1", "notify", json!({ "message": "hi" }));
    let buddy_call = intent("i2", BUDDY_AGENT_ID, "set_audio", json!({}));

    let stop_all = AgentIntentCancel {
        generation: 2,
        agent_id: None,
    };
    assert!(agent_cancel_reaches(&agent_call, &stop_all));
    // Stop agents / Off never cancels Sidekick (Buddy).
    assert!(!agent_cancel_reaches(&buddy_call, &stop_all));

    // Newer generation is never cancelled by an older or equal cancel.
    let same_gen = AgentIntentCancel {
        generation: 1,
        agent_id: None,
    };
    assert!(!agent_cancel_reaches(&agent_call, &same_gen));

    // Targeted cancel reaches only that agent.
    let remove_other = AgentIntentCancel {
        generation: 2,
        agent_id: Some("agent-2".into()),
    };
    assert!(!agent_cancel_reaches(&agent_call, &remove_other));
    let remove_same = AgentIntentCancel {
        generation: 2,
        agent_id: Some("agent-1".into()),
    };
    assert!(agent_cancel_reaches(&agent_call, &remove_same));

    assert_eq!(
        agent_intent_drop_reason(&agent_call, true, 100),
        Some(copy::CANCELLED)
    );
    let mut late = agent_call.clone();
    late.deadline_at = Some(500);
    assert_eq!(agent_intent_drop_reason(&late, false, 499), None);
    assert_eq!(
        agent_intent_drop_reason(&late, false, 500),
        Some(copy::LATE)
    );
}

#[test]
fn agent_surface_allowlists_and_never_leaks_secrets_or_background_key() {
    let mut snapshot = test_support::fresh_snapshot();
    snapshot.settings.capture_doc["streaming"] = json!({
        "targets": [{
            "id": "t1",
            "platform": "twitch",
            "label": "Twitch",
            "enabled": true,
            "authMode": "manual-rtmp",
            "serverUrl": "rtmp://live.twitch.tv/app",
            "streamKey": "live_secret_token_xyz",
            "streamKeyPresent": true
        }],
        "enabledTargetIds": ["t1"]
    });
    snapshot.scenes.working_background = Some(json!({
        "live": { "id": "silk", "look": "satin" }
    }));

    let extras = RemoteExtras {
        windows: RemoteWindows {
            notes: true,
            comments: true,
            preview: false,
        },
        ..RemoteExtras::default()
    };
    let surface = build_agent_surface(&snapshot, &extras, None, None, true, None);
    let serialized = serde_json::to_value(&surface).expect("serializes");
    let raw = serialized.to_string();

    assert!(!raw.contains("live_secret_token_xyz"));
    assert!(!raw.contains("rtmp://live.twitch.tv"));
    assert!(serialized.get("background").is_none());
    assert_eq!(
        serialized["sceneBackground"],
        json!({ "liveId": "silk", "look": "satin" })
    );
    assert_eq!(serialized["windows"]["streamManager"], json!(true));
    assert_eq!(serialized["windows"]["notes"], json!(true));
    assert_eq!(serialized["windows"]["preview"], json!(false));
    assert_eq!(serialized["cloudAiConsent"], json!(true));
    assert_eq!(serialized["version"], json!(1));
}

#[test]
fn headless_go_live_decisions_match_electron() {
    let targets = vec![
        Target {
            id: "yt".into(),
            platform: "youtube".into(),
            label: "YouTube".into(),
            enabled: true,
            auth_mode: "oauth".into(),
            ..Target::default()
        },
        Target {
            id: "tw".into(),
            platform: "twitch".into(),
            label: "Twitch".into(),
            enabled: false,
            auth_mode: "manual-rtmp".into(),
            ..Target::default()
        },
    ];
    assert_eq!(headless_exclusions(&targets, None), Ok(vec![]));
    assert!(
        headless_exclusions(&targets, Some(&["tw".into()]))
            .unwrap_err()
            .contains("is off")
    );
    assert!(
        headless_exclusions(&targets, Some(&["kick".into()]))
            .unwrap_err()
            .contains("No destination that is on matches")
    );

    let preflight = Preflight {
        valid: true,
        destinations: vec![DestinationPreflight {
            target_id: "yt".into(),
            platform: "youtube".into(),
            label: "YouTube".into(),
            auth_mode: "oauth".into(),
            ready: true,
            ..DestinationPreflight::default()
        }],
        issues: vec![],
    };
    let draft = MetadataDraft {
        title: "Test stream".into(),
        description: String::new(),
        default_privacy: Privacy::Unlisted,
        target_overrides: vec![],
        thumbnail_asset_id: None,
        updated_at: String::new(),
    };
    // Non-public YouTube refuses unless allowNonPublic is true.
    let refused = decide_headless_go_live(HeadlessGoLiveInput {
        preflight: &preflight,
        draft: Some(&draft),
        sent_targets: &targets,
        captions_blocks_start: false,
        captions_description: "",
        entitlement_reason: None,
        allow_partial: false,
        allow_non_public: false,
        srt_no_signal: false,
        allow_no_signal: false,
    });
    assert!(matches!(refused, HeadlessDecision::Refuse(_)));

    let confirmed = decide_headless_go_live(HeadlessGoLiveInput {
        preflight: &preflight,
        draft: Some(&draft),
        sent_targets: &targets,
        captions_blocks_start: false,
        captions_description: "",
        entitlement_reason: None,
        allow_partial: false,
        allow_non_public: true,
        srt_no_signal: false,
        allow_no_signal: false,
    });
    assert_eq!(confirmed, HeadlessDecision::Confirm);

    // Plan 255 D15: once the gate passes, an SRT Camera with no signal
    // refuses before the non-public check, unless allowNoSignal.
    let srt = |preflight: &Preflight, allow_no_signal: bool, allow_non_public: bool| {
        decide_headless_go_live(HeadlessGoLiveInput {
            preflight,
            draft: Some(&draft),
            sent_targets: &targets,
            captions_blocks_start: false,
            captions_description: "",
            entitlement_reason: None,
            allow_partial: false,
            allow_non_public,
            srt_no_signal: true,
            allow_no_signal,
        })
    };
    let no_signal = HeadlessDecision::Refuse(
        "The SRT Camera has no signal. Pass allowNoSignal: true to go live anyway.".into(),
    );
    assert_eq!(srt(&preflight, false, false), no_signal);
    assert_eq!(srt(&preflight, false, true), no_signal);
    assert!(
        matches!(srt(&preflight, true, false), HeadlessDecision::Refuse(m) if m != "The SRT Camera has no signal. Pass allowNoSignal: true to go live anyway."),
        "then the non-public check"
    );
    assert_eq!(srt(&preflight, true, true), HeadlessDecision::Confirm);
    let blocked = Preflight {
        valid: false,
        destinations: vec![],
        issues: vec![],
    };
    assert_ne!(
        srt(&blocked, false, true),
        no_signal,
        "a blocked gate refuses with its own fix first"
    );
}

#[test]
fn scene_placement_and_preset_corner_math_work() {
    let rect = overlay_placement(
        "highlight",
        false,
        &OverlayRect::new(0.04, 0.7, 0.6, 0.26),
        Some("top-right"),
        None,
    );
    assert!(rect.x > 0.3 && rect.y < 0.1);

    let flipped = preset_corner_rect(
        &json!({ "cameraCorner": "bottom-right", "cameraTransformMode": "preset" }),
        SceneRect {
            x: 0.72,
            y: 0.68,
            width: 0.24,
            height: 0.28,
        },
        "top-left",
    )
    .expect("preset corner");
    assert!((flipped.x - 0.04).abs() < 1e-6);
    assert!((flipped.y - 0.04).abs() < 1e-6);
}

#[tokio::test]
async fn studio_connects_listens_publishes_and_acks_agent_intents() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));

    // Simulate backend.ready bootstrap + agent connect.
    studio
        .handle_event(BackendEvent::Ready(BackendConnection {
            host: "127.0.0.1".into(),
            port: 12345,
            token: "tok".into(),
            pid: 42,
            parent_pid: None,
        }))
        .await;
    studio.connect_agent_link().await;
    studio.flush_agent_surface().await;

    assert_eq!(backend.lock().listened, 1);
    assert_eq!(backend.lock().surfaces.len(), 1);
    assert!(
        backend.lock().surfaces[0]["surface"]
            .get("background")
            .is_none()
    );

    // 1. notify succeeds.
    studio
        .run_agent_intent(intent(
            "id-notify",
            "agent-1",
            "notify",
            json!({ "message": "Hello from agent" }),
        ))
        .await;

    // 2. Owner rule: set_buddy with chatMode: "auto" is strictly refused.
    studio
        .run_agent_intent(intent(
            "id-buddy-auto",
            "agent-1",
            "set_buddy",
            json!({ "chatMode": "auto" }),
        ))
        .await;

    // 3. D15 Buddy allowlist: Buddy cannot call update_settings.
    studio
        .run_agent_intent(intent(
            "id-buddy-blocked",
            BUDDY_AGENT_ID,
            "update_settings",
            json!({ "theme": "dark" }),
        ))
        .await;

    // 4. update_settings refuses non-curated setting and accepts theme.
    studio
        .run_agent_intent(intent(
            "id-not-curated",
            "agent-1",
            "update_settings",
            json!({ "streamKey": "nope" }),
        ))
        .await;
    studio
        .run_agent_intent(intent(
            "id-theme",
            "agent-1",
            "update_settings",
            json!({ "theme": "light" }),
        ))
        .await;

    // 5. set_scene_item refuses captions switches.
    studio
        .run_agent_intent(intent(
            "id-captions-switch",
            "agent-1",
            "set_scene_item",
            json!({ "item": "captions", "showOnStream": false }),
        ))
        .await;

    // 6. delete_recording routes to the app listener.
    let (tx, mut rx) = mpsc::unbounded_channel();
    studio.set_agent_app_listener(Some(tx));
    let responder = tokio::spawn(async move {
        if let Some(req) = rx.recv().await {
            assert_eq!(
                req.action,
                AppAgentAction::DeleteRecording {
                    recording_id: "rec-99".into()
                }
            );
            req.answer(Ok(AppAgentAnswer::Deleted {
                title: Some("My Take".into()),
            }));
        }
    });
    studio
        .run_agent_intent(intent(
            "id-delete",
            "agent-1",
            "delete_recording",
            json!({ "recordingId": "rec-99" }),
        ))
        .await;
    responder.await.unwrap();

    let acks = backend.lock().acks.clone();
    assert_eq!(acks.len(), 7);

    assert!(acks[0].ok);
    assert_eq!(acks[0].result, Some(json!({ "shown": true })));

    assert!(!acks[1].ok);
    assert_eq!(
        acks[1].message.as_deref(),
        Some("Auto is gone: Sidekick never posts in chat on its own. Use talk: bubble.")
    );

    assert!(!acks[2].ok);
    assert_eq!(acks[2].message.as_deref(), Some(copy::NOT_BUDDYS));

    assert!(!acks[3].ok);
    assert!(
        acks[3]
            .message
            .as_deref()
            .unwrap()
            .contains("\"streamKey\" isn't a setting agents can change")
    );

    assert!(acks[4].ok);
    assert_eq!(
        acks[4].result,
        Some(json!({ "changed": { "theme": "light" } }))
    );
    assert_eq!(studio.snapshot().settings.theme.as_deref(), Some("light"));

    assert!(!acks[5].ok);
    assert!(
        acks[5]
            .message
            .as_deref()
            .unwrap()
            .contains("Use set_captions")
    );

    assert!(acks[6].ok);
    assert_eq!(
        acks[6].result,
        Some(json!({ "recordingId": "rec-99", "trashed": true }))
    );

    // 7. Queued intent cancelled before running is dropped with copy::CANCELLED.
    let cancelled = Arc::new(AtomicBool::new(true));
    let outcome = studio
        .dispatch_agent_intent(
            &intent(
                "id-cancelled",
                "agent-1",
                "notify",
                json!({ "message": "x" }),
            ),
            &cancelled,
        )
        .await;
    assert!(!outcome.ok);
    assert_eq!(outcome.message.as_deref(), Some(copy::CANCELLED));
}

#[tokio::test]
async fn set_takeover_hide_releases_mute_before_subsequent_set_audio() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio
        .handle_event(BackendEvent::Ready(BackendConnection {
            host: "127.0.0.1".into(),
            port: 12345,
            token: "tok".into(),
            pid: 42,
            parent_pid: None,
        }))
        .await;
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);

    // Show takeover: immediately claims ownership and mutes the microphone.
    studio
        .run_agent_intent(intent(
            "tk-show",
            "agent-1",
            "set_takeover",
            json!({ "takeoverId": "brb" }),
        ))
        .await;
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);

    // Hide takeover: immediately restores mic and clears ownership before acking.
    studio
        .run_agent_intent(intent(
            "tk-hide",
            "agent-1",
            "set_takeover",
            json!({ "takeoverId": null }),
        ))
        .await;
    assert!(!studio.snapshot().settings.capture.audio.microphone_muted);

    // Immediate manual mute right after hiding the takeover.
    studio
        .run_agent_intent(intent(
            "mic-mute",
            "agent-1",
            "set_audio",
            json!({ "microphone": { "muted": true } }),
        ))
        .await;
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);

    // A delayed `screens.active.changed (null)` event must NOT undo the manual mute.
    studio.commit_takeover(false).await;
    assert!(studio.snapshot().settings.capture.audio.microphone_muted);
    assert!(studio.agent_surface().microphone.muted);

    // hide_screen must send `screen.hide` (never `screen.show`).
    studio
        .run_agent_intent(intent("hide-1", "agent-1", "hide_screen", json!({})))
        .await;
    let last_ack = backend.lock().acks.last().cloned().unwrap();
    assert!(last_ack.ok);
    assert_eq!(last_ack.result, Some(json!({ "hidden": true })));
    assert!(
        backend
            .lock()
            .scene_calls
            .iter()
            .any(|(m, p)| m == "screen.hide" && p == &json!({ "reason": "you" }))
    );
}

fn ready_event() -> BackendEvent {
    BackendEvent::Ready(BackendConnection {
        host: "127.0.0.1".into(),
        port: 12345,
        token: "tok".into(),
        pid: 42,
        parent_pid: None,
    })
}

/// The fake's saved capture config with `edit` applied, before the Studio
/// reads it.
fn with_capture(backend: &AgentFakeBackend, edit: impl FnOnce(&mut Value)) {
    let mut state = backend.lock();
    let raw = state.settings[keys::CAPTURE_CONFIG]
        .as_str()
        .unwrap()
        .to_string();
    let mut config: Value = serde_json::from_str(&raw).unwrap();
    edit(&mut config);
    state.settings.insert(
        keys::CAPTURE_CONFIG.into(),
        Value::String(config.to_string()),
    );
}

fn stored_video(backend: &AgentFakeBackend) -> Value {
    let state = backend.lock();
    let raw = state.settings[keys::CAPTURE_CONFIG].as_str().unwrap();
    serde_json::from_str::<Value>(raw).unwrap()["video"].clone()
}

async fn last_ack(
    studio: &Arc<Studio<AgentFakeBackend>>,
    backend: &AgentFakeBackend,
    tool: &str,
    args: Value,
) -> AgentIntentAckParams {
    studio
        .run_agent_intent(intent(&format!("id-{tool}"), "agent-1", tool, args))
        .await;
    backend.lock().acks.last().cloned().expect("an ack")
}

fn stored_audio(backend: &AgentFakeBackend) -> Value {
    let state = backend.lock();
    let raw = state.settings[keys::CAPTURE_CONFIG].as_str().unwrap();
    serde_json::from_str::<Value>(raw).unwrap()["audio"].clone()
}

fn surface_sync(studio: &Studio<AgentFakeBackend>) -> (i32, bool) {
    let microphone = studio.agent_surface().microphone;
    (microphone.sync_offset_ms, microphone.sync_offset_user_set)
}

/// Owner request 12-16: `set_audio`'s `microphone.syncOffsetMs` is the
/// Microphone sync slider's own write. A trim is user-set and reads back
/// through `get_status` (the surface), also after a relaunch; null is the
/// slider's Reset; anything out of range is refused and changes nothing.
#[tokio::test]
async fn set_audio_microphone_sync_is_the_sliders_write_and_reset() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;
    assert_eq!(surface_sync(&studio), (0, false), "the default stays 0");

    let ack = last_ack(
        &studio,
        &backend,
        "set_audio",
        json!({ "microphone": { "syncOffsetMs": 120 } }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        ack.message.as_deref(),
        Some(
            "Microphone sync is +120 ms (was 0 ms). It applies from the next recording or stream."
        )
    );
    assert_eq!(
        ack.result,
        Some(json!({ "microphone": {
            "syncOffsetMs": 120,
            "syncOffsetUserSet": true,
            "previousSyncOffsetMs": 0
        } }))
    );
    let audio = stored_audio(&backend);
    assert_eq!(audio["microphoneSyncOffsetMs"], json!(120));
    assert_eq!(audio["microphoneSyncOffsetUserSet"], json!(true));
    assert_eq!(surface_sync(&studio), (120, true));

    // Round trip: a Studio that reads the saved config back sees the trim.
    let reread = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    reread.handle_event(ready_event()).await;
    assert_eq!(surface_sync(&reread), (120, true));

    // Out of range, a fraction or a string: refused before anything changes.
    for bad in [json!(1001), json!(-1001), json!(12.5), json!("120")] {
        let ack = last_ack(
            &studio,
            &backend,
            "set_audio",
            json!({ "microphone": { "muted": true, "syncOffsetMs": bad } }),
        )
        .await;
        assert!(!ack.ok, "{bad}");
        assert_eq!(
            ack.message.as_deref(),
            Some(crate::studio::agent_tools::copy::SYNC_OFFSET_RANGE)
        );
        assert!(
            !studio.snapshot().settings.capture.audio.microphone_muted,
            "{bad}"
        );
        assert_eq!(surface_sync(&studio), (120, true), "{bad}");
    }

    // The edges of the slider are fine; negative moves the voice earlier.
    let ack = last_ack(
        &studio,
        &backend,
        "set_audio",
        json!({ "microphone": { "syncOffsetMs": -1000 } }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        ack.result.unwrap()["microphone"]["previousSyncOffsetMs"],
        json!(120)
    );
    assert_eq!(surface_sync(&studio), (-1000, true));

    // null is Reset: 0 ms and the flag cleared, so the default rules again.
    let ack = last_ack(
        &studio,
        &backend,
        "set_audio",
        json!({ "microphone": { "syncOffsetMs": null } }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        ack.message.as_deref(),
        Some(
            "Microphone sync is back to the default, 0 ms (was -1000 ms). It applies from the next recording or stream."
        )
    );
    assert_eq!(
        ack.result,
        Some(json!({ "microphone": {
            "syncOffsetMs": 0,
            "syncOffsetUserSet": false,
            "previousSyncOffsetMs": -1000
        } }))
    );
    let audio = stored_audio(&backend);
    assert_eq!(audio["microphoneSyncOffsetMs"], json!(0));
    assert_ne!(audio["microphoneSyncOffsetUserSet"], json!(true));
    assert_eq!(surface_sync(&studio), (0, false));
}

/// I14 (review 2026-11-28): `update_settings` writes the size and rate as
/// the Output page does (`pickRecordingResolution`): always `preset: custom`,
/// so a Record after it is never refused for a preset that names another
/// size, and a preset's own rate moves to the new size's preset rate.
#[tokio::test]
async fn update_settings_writes_a_custom_preset_and_the_output_pages_rate() {
    let backend = AgentFakeBackend::new(true);
    with_capture(&backend, |config| {
        config["video"] = json!({ "preset": "record-4k30", "width": 3840, "height": 2160, "fps": 30, "bitrateKbps": 30000 });
    });
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;

    let ack = last_ack(
        &studio,
        &backend,
        "update_settings",
        json!({ "resolution": "1080p" }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        stored_video(&backend),
        json!({ "preset": "custom", "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 6000 }),
        "record-4k30's rate was a preset's, so 1080p30's preset rate (Electron), never 10,000"
    );

    // A rate alone is a custom profile too, and the bitrate stays.
    let ack = last_ack(
        &studio,
        &backend,
        "update_settings",
        json!({ "frameRate": 60 }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        stored_video(&backend),
        json!({ "preset": "custom", "width": 1920, "height": 1080, "fps": 60, "bitrateKbps": 6000 })
    );

    // A bitrate the streamer chose is kept at the new size.
    with_capture(&backend, |config| {
        config["video"] = json!({ "preset": "custom", "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 12345 });
    });
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;
    let ack = last_ack(
        &studio,
        &backend,
        "update_settings",
        json!({ "resolution": "720p" }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(
        stored_video(&backend),
        json!({ "preset": "custom", "width": 1280, "height": 720, "fps": 30, "bitrateKbps": 12345 })
    );
}

/// A chosen recordings folder as `videorc.recordingsFolder` stores it, at an
/// absolute path on every system: a stored folder is kept only when its path
/// is absolute (`StoredFolder::from_stored`), and `/srv/...` is not on
/// Windows (no drive), so a Unix path there reads as no folder at all.
fn stored_folder(display_name: &str) -> Value {
    let path = std::env::temp_dir().join("Media").join("Takes");
    json!({ "path": path.to_string_lossy(), "displayName": display_name })
}

/// Plan 262 B1: `recordingFolder: "default"` is Output's Use default: the
/// folder this app reads (`videorc.recordingsFolder`) goes, and Electron's
/// record of one too, so the next start really records into the default.
#[tokio::test]
async fn update_settings_default_folder_forgets_the_chosen_folder() {
    let backend = AgentFakeBackend::new(true);
    {
        let mut state = backend.lock();
        state.settings.insert(
            keys::RECORDINGS_FOLDER.into(),
            Value::String(stored_folder("Takes").to_string()),
        );
        state.settings.insert(
            keys::SETTINGS.into(),
            Value::String(
                json!({
                    "outputDirectory": "Takes",
                    "outputDirectoryHandle": "directory:11111111-2222-4333-8444-555555555555",
                    "keepOriginalRecording": false
                })
                .to_string(),
            ),
        );
    }
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;
    assert!(studio.recordings_folder().is_some());

    let ack = last_ack(
        &studio,
        &backend,
        "update_settings",
        json!({ "recordingFolder": "default", "keepOriginalRecording": true }),
    )
    .await;
    assert!(ack.ok, "{:?}", ack.message);
    assert_eq!(studio.recordings_folder(), None);
    let state = backend.lock();
    assert!(
        !state.settings.contains_key(keys::RECORDINGS_FOLDER),
        "the folder the GPUI app records into is gone"
    );
    let stored: Value =
        serde_json::from_str(state.settings[keys::SETTINGS].as_str().unwrap()).unwrap();
    assert_eq!(stored["outputDirectory"], json!(""));
    assert!(stored.get("outputDirectoryHandle").is_none());
    assert_eq!(
        stored["keepOriginalRecording"],
        json!(true),
        "the other setting in the same call still lands"
    );
}

/// Plan 262 B1: `get_settings` says the folder this app records into, by its
/// name and never its path; "default" when there is none here, including a
/// folder Electron chose that never came over.
#[tokio::test]
async fn get_settings_names_the_folder_this_app_records_into() {
    let electron = json!({
        "outputDirectory": "Old",
        "outputDirectoryHandle": "directory:11111111-2222-4333-8444-555555555555"
    })
    .to_string();
    let cases = [
        (Some(stored_folder("Takes")), electron.clone(), "Takes"),
        (
            Some(stored_folder(" ")),
            "{}".to_string(),
            crate::studio::recordings_folder::copy::CHOSEN_FOLDER,
        ),
        (None, electron, "default"),
        (None, "{}".to_string(), "default"),
    ];
    for (folder, studio_settings, said) in cases {
        let backend = AgentFakeBackend::new(true);
        {
            let mut state = backend.lock();
            if let Some(folder) = &folder {
                state.settings.insert(
                    keys::RECORDINGS_FOLDER.into(),
                    Value::String(folder.to_string()),
                );
            }
            state
                .settings
                .insert(keys::SETTINGS.into(), Value::String(studio_settings));
        }
        let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
        studio.handle_event(ready_event()).await;
        let ack = last_ack(&studio, &backend, "get_settings", json!({})).await;
        assert!(ack.ok, "{:?}", ack.message);
        assert_eq!(
            ack.result.as_ref().map(|result| &result["recordingFolder"]),
            Some(&json!(said)),
            "{folder:?}"
        );
    }
}

/// I14: `start_recording` and `go_live` refuse with the start-block rule's
/// one fix (here a camera-only scene with Camera off, which would draw
/// nothing; W50 lets a screen scene record with Camera off), as Electron's
/// `recordStart` answers `recordBlockedReason`, and nothing is sent to the
/// backend.
#[tokio::test]
async fn start_recording_and_go_live_answer_the_start_block_reason_and_start_nothing() {
    use crate::studio::StartOutcome;
    use crate::studio::inspector::{StartGates, live_stream_blocked_reason, record_blocked_reason};
    use crate::studio::remote::copy as remote_copy;

    let backend = AgentFakeBackend::new(true);
    with_capture(&backend, |config| {
        config["sources"]["cameraOff"] = json!(true);
        config["layout"]["layoutPreset"] = json!("camera-only");
    });
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;
    let snapshot = studio.snapshot();
    let gates = StartGates::of_snapshot(&snapshot);
    let record_reason = record_blocked_reason(&snapshot, &gates).expect("Record is blocked");
    assert!(record_reason.contains("Camera is off"), "{record_reason}");
    let live_reason = live_stream_blocked_reason(&snapshot, &gates).expect("Go Live is blocked");

    let ack = last_ack(&studio, &backend, "start_recording", json!({})).await;
    assert!(!ack.ok);
    assert_eq!(ack.message.as_deref(), Some(record_reason.as_str()));
    assert_ne!(
        ack.message.as_deref(),
        Some(remote_copy::RECORD_DID_NOT_START)
    );

    let ack = last_ack(
        &studio,
        &backend,
        "go_live",
        json!({ "withoutCaptions": true }),
    )
    .await;
    assert!(!ack.ok);
    assert_eq!(ack.message.as_deref(), Some(live_reason.as_str()));

    // `start_via` itself refuses, so every caller (the remote lane too) gets it.
    assert_eq!(
        studio.start_recording().await,
        StartOutcome::Refused {
            message: record_reason.clone()
        }
    );
    assert_eq!(
        backend.lock().session_starts,
        0,
        "nothing reached session.start"
    );
    assert!(!studio.snapshot().session.phase.is_active());
}

/// I14: `go_live`'s captions read the preflight's capabilities (Electron's
/// `run.capabilities`): ready captions never block, so `withoutCaptions` is
/// never needed for them and they stay on; unknown or unavailable ones
/// block, and `withoutCaptions` skips them for this Go Live only. On Linux,
/// which can't caption, captions on are skipped for every session and never
/// block. Both platforms are judged here, whatever this test runs on.
#[test]
fn go_live_captions_read_the_preflights_capabilities_and_skip_only_when_blocked() {
    use crate::livestream::captions_preflight::ReadinessKind;
    use crate::studio::agent_go_live::headless_captions_on;

    let capture = json!({
        "captions": { "enabled": true },
        "recordEnabled": false,
        "streamEnabled": true,
        "video": { "width": 1920, "height": 1080, "fps": 30, "bitrateKbps": 6000 },
    });
    let ready = json!({ "captions": { "available": true, "preferredTransport": "realtime", "reasonCode": "ready-realtime" } });
    let quota = json!({ "captions": { "available": false, "preferredTransport": null, "reasonCode": "captions-monthly-quota-exhausted" } });
    let mac =
        |capture: &Value, without, caps| headless_captions_on("darwin", capture, without, caps);

    let (shown, skip) = mac(&capture, false, Some(&ready));
    assert_eq!(
        (shown.kind, shown.blocks_start, skip),
        (ReadinessKind::Ready, false, false)
    );
    let (shown, skip) = mac(&capture, true, Some(&ready));
    assert_eq!(
        (shown.kind, skip),
        (ReadinessKind::Ready, false),
        "captions that can start stay on"
    );

    let (shown, skip) = mac(&capture, false, None);
    assert!(
        shown.blocks_start && !skip,
        "unverified captions fail closed"
    );
    let (shown, skip) = mac(&capture, false, Some(&quota));
    assert!(shown.blocks_start && !skip);
    assert!(shown.description.contains("allowance is exhausted"));
    let (shown, skip) = mac(&capture, true, Some(&quota));
    assert_eq!(
        (shown.kind, shown.blocks_start, skip),
        (ReadinessKind::Skipped, false, true)
    );

    let off = json!({ "captions": { "enabled": false } });
    let (shown, skip) = mac(&off, true, None);
    assert_eq!((shown.kind, skip), (ReadinessKind::Disabled, false));

    // Linux: captions on never block and never need withoutCaptions.
    for caps in [Some(&ready), Some(&quota), None] {
        for without in [false, true] {
            let (shown, skip) = headless_captions_on("linux", &capture, without, caps);
            assert_eq!(
                (shown.kind, shown.blocks_start, skip),
                (ReadinessKind::Skipped, false, false),
                "linux, without {without}, caps {caps:?}"
            );
        }
    }
}

/// ⌘K's Hide all banners (P102): `banners.hide` with no id, where one
/// banner's Hide names it.
#[tokio::test]
async fn hide_all_banners_asks_banners_hide_with_no_id() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;
    assert!(studio.hide_all_banners().await);
    assert!(studio.hide_banner("banner-logo").await);
    let hides: Vec<Value> = backend
        .lock()
        .scene_calls
        .iter()
        .filter(|(method, _)| method == "banners.hide")
        .map(|(_, params)| params.clone())
        .collect();
    assert_eq!(hides, [json!({}), json!({ "id": "banner-logo" })]);
}

/// Plan 266 M1, R3: `open_window` reaches the pages, never Settings.
#[test]
fn open_window_names_the_pages_but_never_settings() {
    use crate::nav::PageId;
    use crate::studio::agent_tools::agent_window_page;
    assert_eq!(agent_window_page("library"), Some(PageId::Library));
    assert_eq!(agent_window_page("health"), Some(PageId::Diagnostics));
    assert_eq!(agent_window_page("scene"), Some(PageId::Layouts));
    assert_eq!(agent_window_page("settings"), None);
    assert_eq!(agent_window_page("remote"), None);
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../../protocol-fixtures/agent-tools.json"
    ))
    .unwrap();
    let open_window = catalog["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "open_window")
        .unwrap();
    for name in open_window["inputSchema"]["properties"]["window"]["enum"]
        .as_array()
        .unwrap()
    {
        let name = name.as_str().unwrap();
        assert!(
            matches!(name, "stream-manager" | "notes" | "preview")
                || agent_window_page(name).is_some(),
            "{name}"
        );
    }
}

/// Plan 266 M2: the scene tools run through the dispatch and refuse in
/// words until the scene library is read; set_layout says what it needs.
#[tokio::test]
async fn the_scene_tools_dispatch_and_refuse_in_words_before_the_library_loads() {
    use crate::studio::agent_scene_edit::copy as scene_copy;
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for (tool, args) in [
        ("create_scene", json!({ "name": "Coding" })),
        ("edit_scene", json!({ "sceneId": "s1", "name": "Coding" })),
        ("delete_scene", json!({ "sceneId": "s1" })),
    ] {
        let outcome = studio
            .dispatch_agent_intent(&intent("i", "agent-1", tool, args), &cancelled)
            .await;
        assert!(!outcome.ok, "{tool}");
        assert_eq!(
            outcome.message.as_deref(),
            Some(scene_copy::NOT_LOADED),
            "{tool}"
        );
    }
    let outcome = studio
        .dispatch_agent_intent(&intent("i", "agent-1", "set_layout", json!({})), &cancelled)
        .await;
    assert_eq!(outcome.message.as_deref(), Some(scene_copy::LAYOUT_EMPTY));
    let outcome = studio
        .dispatch_agent_intent(
            &intent(
                "i",
                "agent-1",
                "set_layout",
                json!({ "preset": "screen-camera", "orientation": "vertical" }),
            ),
            &cancelled,
        )
        .await;
    assert_eq!(
        outcome.message.as_deref(),
        Some(scene_copy::LAYOUT_MISMATCH)
    );
}

/// Plan 266 M5: the camera tools need a camera, say what they need, and the
/// Ring light needs the app (no app listener here).
#[tokio::test]
async fn the_camera_tools_refuse_in_words_without_a_camera_or_the_app() {
    use crate::studio::agent_camera::copy as camera_copy;
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for (tool, args) in [
        ("set_camera", json!({ "mirror": true })),
        ("set_camera_background", json!({ "effect": "strong-blur" })),
    ] {
        let outcome = studio
            .dispatch_agent_intent(&intent("i", "agent-1", tool, args), &cancelled)
            .await;
        assert_eq!(
            outcome.message.as_deref(),
            Some(camera_copy::NO_CAMERA),
            "{tool}"
        );
    }
    let outcome = studio
        .dispatch_agent_intent(
            &intent("i", "agent-1", "set_ring_light", json!({})),
            &cancelled,
        )
        .await;
    assert_eq!(outcome.message.as_deref(), Some(camera_copy::RING_EMPTY));
    let outcome = studio
        .dispatch_agent_intent(
            &intent("i", "agent-1", "set_ring_light", json!({ "on": true })),
            &cancelled,
        )
        .await;
    assert!(!outcome.ok);
}

/// Plan 266 M10: `set_room_media` says what it needs and refuses with no
/// Cloud room open, before touching the microphone or camera.
#[tokio::test]
async fn set_room_media_needs_a_change_and_an_open_room() {
    use crate::studio::agent_camera::copy as camera_copy;
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let outcome = studio
        .dispatch_agent_intent(
            &intent("i", "agent-1", "set_room_media", json!({})),
            &cancelled,
        )
        .await;
    assert_eq!(
        outcome.message.as_deref(),
        Some(camera_copy::ROOM_MEDIA_EMPTY)
    );
    for args in [
        json!({ "microphone": true }),
        json!({ "camera": false }),
        json!({ "shareScreen": null }),
    ] {
        let outcome = studio
            .dispatch_agent_intent(&intent("i", "agent-1", "set_room_media", args), &cancelled)
            .await;
        assert_eq!(outcome.message.as_deref(), Some(camera_copy::ROOM_NOT_OPEN));
    }
}

/// Plan 266 M10: with nothing local running and no live room, `stop` still
/// refuses in words.
#[tokio::test]
async fn stop_with_no_session_and_no_live_room_refuses() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let outcome = studio
        .dispatch_agent_intent(&intent("i", "agent-1", "stop", json!({})), &cancelled)
        .await;
    assert!(!outcome.ok);
}

/// Review #3155 (6): sharing puts the host's screen on stage, stopping takes
/// the tile off, and a stop with nothing on stage changes nothing.
#[test]
fn room_media_share_puts_the_host_screen_on_stage_and_stop_takes_it_off() {
    use crate::guests::stage_screens::screens_of;
    use crate::guests::wire::{Stage, StageLayout};
    use crate::studio::agent_camera::room_media_stage_for;
    let stage = Stage {
        layout: StageLayout::SideBySide,
        on_stage: vec!["host:s1".into(), "g1".into()],
        ..Stage::default()
    };
    let shared = room_media_stage_for(&stage, "host:s1", true).expect("a new stage");
    assert_eq!(screens_of(&shared), vec!["host:s1".to_string()]);
    let stopped = room_media_stage_for(&shared, "host:s1", false).expect("a new stage");
    assert!(screens_of(&stopped).is_empty());
    assert_eq!(room_media_stage_for(&stage, "host:s1", false), None);
}

/// Bug hunt 2026-12-19 record 4.1: an agent's Videorc Camera switch sends
/// the backend's real `virtualCamera.set { on }` (never the nonexistent
/// `virtualCamera.enable` / `.disable`), and a refusal reads as plain words,
/// never the backend's raw text.
#[tokio::test]
async fn update_settings_videorc_camera_sends_virtual_camera_set() {
    let backend = AgentFakeBackend::new(true);
    let studio = Arc::new(Studio::new(backend.clone(), StudioConfig::default()));
    studio.handle_event(ready_event()).await;

    for on in [true, false] {
        let ack = last_ack(
            &studio,
            &backend,
            "update_settings",
            json!({ "videorcCamera": on }),
        )
        .await;
        assert!(ack.ok, "{:?}", ack.message);
        let calls = backend.lock().vcam_calls.clone();
        let (method, params) = calls.last().expect("a camera call");
        assert_eq!(method, "virtualCamera.set");
        assert_eq!(params, &json!({ "on": on }));
    }

    backend.lock().vcam_set_error = Some(RpcError::new(
        "virtualCamera.set",
        "virtual-camera-setting",
        "Could not save the Videorc Camera setting: database is locked",
    ));
    let ack = last_ack(
        &studio,
        &backend,
        "update_settings",
        json!({ "videorcCamera": true }),
    )
    .await;
    assert!(!ack.ok);
    let message = ack.message.unwrap_or_default();
    assert!(
        message.starts_with("Couldn't change Videorc Camera."),
        "{message}"
    );
    assert!(!message.contains("database"), "{message}");
    assert!(!message.contains("virtualCamera"), "{message}");
}

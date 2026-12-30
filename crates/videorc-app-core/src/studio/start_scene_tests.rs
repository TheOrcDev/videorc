//! Issue #3626: right after the backend started, the app's copy of the scene
//! is the backend's default one, without a source, and the reload that brings
//! the real one is refused while the background's picture is still being
//! registered. No start may go out with that empty scene.

use std::sync::{Arc, Mutex};

use serde_json::json;
use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
    PreviewScreenStartParams, PreviewScreenStatus, Scene,
};

use super::*;
use crate::client::RpcError;
use crate::client::methods::RemoteIntentAckParams;
use crate::studio::test_support::Silent;
use crate::studio::{StartVia, StudioConfig};

const SCREEN: &str = "screen:test:1";
const LOAD: Duration = Duration::from_millis(10);

/// Refuses the scene's background the first `unknown_for` times, then commits
/// the scene; remembers what each start carried.
struct RegistersLate {
    unknown_for: Mutex<usize>,
    loads: Mutex<usize>,
    starts: Mutex<Vec<StartSessionParams>>,
}

impl StudioBackend for RegistersLate {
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
        self.starts.lock().unwrap().push(params.clone());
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
    async fn scene_request(&self, method: &'static str, params: Value) -> Result<Value, RpcError> {
        if method != SCENE_LOAD_METHOD {
            return Err(RpcError::not_connected(method));
        }
        *self.loads.lock().unwrap() += 1;
        // Long enough for something to happen meanwhile.
        tokio::time::sleep(LOAD).await;
        let mut unknown_for = self.unknown_for.lock().unwrap();
        if *unknown_for > 0 {
            *unknown_for -= 1;
            return Err(RpcError::new(
                method,
                "managed-background-rejected",
                "Managed background asset live-silk-satin is not registered.",
            ));
        }
        let transform = json!({"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0});
        Ok(json!({ "scene": {
            "id": "scene:default",
            "name": "Default Scene",
            "sources": [{
                "id": "source:base",
                "name": "Screen capture",
                "kind": "screen",
                "deviceId": params["sources"]["screenId"],
                "transform": transform,
                "defaultTransform": transform,
            }],
            "outputs": [],
            "background": params["background"],
        }}))
    }
}

/// A Studio just connected: a screen and a live background are chosen, and
/// its copy of the scene is the backend's default one.
fn just_started(unknown_for: usize) -> (Arc<RegistersLate>, Studio<RegistersLate>) {
    let backend = Arc::new(RegistersLate {
        unknown_for: Mutex::new(unknown_for),
        loads: Mutex::new(0),
        starts: Mutex::new(Vec::new()),
    });
    let studio = Studio::new(backend.clone(), StudioConfig::default());
    {
        let mut inner = studio.lock();
        inner.settings.hydrate(UiSettingsSnapshot {
            revision: 1,
            entries: Default::default(),
            local_storage_migrated: true,
        });
        inner.settings_view();
        let mut config = inner.capture.config.clone();
        config["sources"]["screenId"] = json!(SCREEN);
        config["layout"]["layoutPreset"] = json!("screen-only");
        inner.capture.set(config, None);
        inner.connection = Connection::Connected { pid: 1 };
        inner.sources.scene = serde_json::from_value(json!({
            "id": "scene:default", "name": "Default Scene", "sources": [], "outputs": [],
        }))
        .ok();
        inner.scenes.switch.working_background = Some(json!({
            "assetId": "live-silk-satin",
            "managedAssetPath": "videorc-asset://background/live-silk-satin.webp",
            "fit": "fill",
            "scale": 100.0,
            "offsetX": 0.0,
            "offsetY": 0.0,
            "blurPx": 0.0,
            "dimPercent": 0.0,
            "saturationPercent": 100.0,
            "vignettePercent": 0.0,
            "visibilityPercent": 20.0,
        }));
        assert!(inner.start_scene().unwrap().unwrap().sources.is_empty());
    }
    (backend, studio)
}

async fn record(studio: &Studio<RegistersLate>) {
    studio
        .start_once(SessionStartIntent::RECORD, None, StartVia::default())
        .await;
}

/// The ring's tries, each after the pause the last one asked for, until one
/// goes out.
async fn ring(backend: &RegistersLate, studio: &Studio<RegistersLate>) {
    for _ in 0..100 {
        let next = studio.start_ring().await;
        if !backend.starts.lock().unwrap().is_empty() {
            return;
        }
        if let Some(ClipsCommand::Schedule(pause)) = next.first() {
            tokio::time::sleep(*pause).await;
        }
    }
}

fn press_record(studio: &Studio<RegistersLate>) {
    *studio.in_flight.lock().unwrap() = Some(crate::studio::InFlightStart {
        intent: SessionStartIntent::RECORD,
        streaming: None,
        rpc: crate::studio::StartRpc::SessionStart,
        answer: tokio::sync::watch::channel(None).1,
    });
}

fn only_start(backend: &RegistersLate) -> StartSessionParams {
    let starts = backend.starts.lock().unwrap();
    assert_eq!(starts.len(), 1, "one start went out");
    starts[0].clone()
}

fn assert_shows_the_screen(start: &StartSessionParams) {
    let scene = start.scene.as_ref().expect("the committed scene");
    assert_eq!(scene.sources.len(), 1, "{scene:?}");
    assert_eq!(scene.sources[0].device_id.as_deref(), Some(SCREEN));
    assert!(scene.background.is_some(), "the background stays");
}

#[tokio::test(start_paused = true)]
async fn the_clips_ring_waits_for_the_background_and_starts_with_the_screen() {
    let (backend, studio) = just_started(3);
    ring(&backend, &studio).await;
    assert_shows_the_screen(&only_start(&backend));
    assert_eq!(*backend.loads.lock().unwrap(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_record_waits_for_the_background_and_starts_with_the_screen() {
    let (backend, studio) = just_started(3);
    record(&studio).await;
    assert_shows_the_screen(&only_start(&backend));
}

/// A scene that is right already starts at once: no reload, no wait.
#[tokio::test(start_paused = true)]
async fn a_start_with_its_scene_asks_for_no_reload_and_waits_for_nothing() {
    let (backend, studio) = just_started(0);
    studio.load_scene_from_capture_config().await.unwrap();
    *backend.loads.lock().unwrap() = 0;
    let from = tokio::time::Instant::now();
    record(&studio).await;
    assert_eq!(from.elapsed(), Duration::ZERO);
    assert_shows_the_screen(&only_start(&backend));
    assert_eq!(*backend.loads.lock().unwrap(), 0);
}

/// A picture that never registers (its file is gone) ends the wait. The start
/// then names no scene, so the backend builds it from the chosen sources.
#[tokio::test(start_paused = true)]
async fn a_background_that_never_comes_costs_the_background_not_the_screen() {
    let (backend, studio) = just_started(usize::MAX);
    let from = tokio::time::Instant::now();
    record(&studio).await;
    assert!(from.elapsed() < Duration::from_secs(2));
    let start = only_start(&backend);
    assert!(start.scene.is_none(), "{:?}", start.scene);
    assert_eq!(start.sources.screen_id.as_deref(), Some(SCREEN));

    let (backend, studio) = just_started(usize::MAX);
    ring(&backend, &studio).await;
    let start = only_start(&backend);
    assert!(start.scene.is_none(), "{:?}", start.scene);
    assert_eq!(start.sources.screen_id.as_deref(), Some(SCREEN));
}

/// A Record pressed while the ring reloads its scene goes first, though the
/// reload brings the right scene.
#[tokio::test(start_paused = true)]
async fn the_ring_makes_way_for_a_record_pressed_meanwhile() {
    for unknown_for in [0, usize::MAX] {
        let (backend, studio) = just_started(unknown_for);
        let press = async {
            tokio::time::sleep(LOAD / 2).await;
            press_record(&studio);
        };
        tokio::join!(studio.start_ring(), press);
        assert!(backend.starts.lock().unwrap().is_empty());
        // Nor later, while the Record is on its way.
        studio.start_ring().await;
        assert!(backend.starts.lock().unwrap().is_empty());
    }
}

/// The background taken off while the ring reloads its scene: the start
/// carries no scene of before.
#[tokio::test(start_paused = true)]
async fn a_background_taken_off_meanwhile_is_not_in_the_rings_start() {
    let (backend, studio) = just_started(0);
    let take_off = async {
        tokio::time::sleep(LOAD / 2).await;
        studio.lock().scenes.switch.working_background = None;
    };
    tokio::join!(studio.start_ring(), take_off);
    assert!(only_start(&backend).scene.is_none());
}

/// Stop ends a Record that waits for its background.
#[tokio::test(start_paused = true)]
async fn a_stop_ends_the_wait_of_a_record() {
    let (backend, studio) = just_started(usize::MAX);
    let from = tokio::time::Instant::now();
    let stop = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        studio.stop().await;
    };
    tokio::join!(record(&studio), stop);
    assert!(from.elapsed() < Duration::from_millis(500));
    assert!(backend.starts.lock().unwrap().is_empty());
}

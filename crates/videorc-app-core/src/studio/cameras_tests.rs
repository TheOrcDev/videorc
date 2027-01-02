use std::sync::{Arc, Mutex};

use videorc_protocol::ui_settings::{
    UiSettingsChange, UiSettingsGetParams, UiSettingsSetParams, UiSettingsSnapshot,
};
use videorc_protocol::{
    AudioProcessingUpdateParams, AudioProcessingUpdateResult, BackendHealth, DeviceList,
    PreviewScreenStartParams, PreviewScreenStatus, RecordingStatus, Scene, SessionStopParams,
    StartSessionParams,
};

use super::super::StudioConfig;
use super::super::clips_ring::ClipsCommand;
use super::super::test_support::Silent;
use super::*;
use crate::cameras::sync::{
    CHECK_CHANGED_EVENT, CHECK_START_METHOD, CameraSyncCheckStatus, CameraSyncPhase,
};
use crate::client::BackendEvent;
use crate::client::methods::RemoteIntentAckParams;

/// Answers the camera requests and remembers them; nothing else.
#[derive(Default)]
struct Cameras {
    asked: Mutex<Vec<(&'static str, Value)>>,
    refuse: Mutex<Option<&'static str>>,
    /// The cameras of its status; none unless a test says so.
    held: Mutex<Vec<Value>>,
}

impl StudioBackend for Cameras {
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
        self.asked
            .lock()
            .unwrap()
            .push(("session.stop", Value::Null));
        Ok(crate::studio::session::initial_status())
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
        self.asked.lock().unwrap().push((method, params.clone()));
        if let Some(code) = *self.refuse.lock().unwrap() {
            return Err(RpcError::new(method, code, "no"));
        }
        match method {
            CUT_METHOD => Ok(json!({
                "cameraId": params["cameraId"], "changed": true, "sceneRevision": 4,
            })),
            SET_READY_METHOD | STATUS_METHOD => Ok(json!({
                "revision": 1, "cameras": *self.held.lock().unwrap(),
            })),
            CHECK_START_METHOD => Ok(json!(check(2, CameraSyncPhase::Listening))),
            _ => Err(RpcError::not_connected(method)),
        }
    }
}

fn check(number: u64, phase: CameraSyncPhase) -> CameraSyncCheckStatus {
    CameraSyncCheckStatus {
        check: number,
        phase,
        ..Default::default()
    }
}

fn run_clips(studio: &Studio<Cameras>) {
    let mut inner = studio.lock();
    inner.connection = crate::studio::Connection::Connected { pid: 1 };
    let clips = RecordingStatus {
        state: videorc_protocol::RecordingState::Recording,
        session_id: Some("clips".into()),
        replay_only: true,
        ..crate::studio::session::initial_status()
    };
    let _ = inner
        .session
        .apply_reported_status(clips, std::time::Instant::now());
}

fn studio() -> (Arc<Cameras>, Studio<Cameras>) {
    let backend = Arc::new(Cameras::default());
    let studio = Studio::new(backend.clone(), StudioConfig::default());
    studio.lock().settings.hydrate(UiSettingsSnapshot {
        revision: 1,
        entries: Default::default(),
        local_storage_migrated: true,
    });
    (backend, studio)
}

fn camera_id(studio: &Studio<Cameras>) -> Value {
    studio.lock().capture.config["sources"]["cameraId"].clone()
}

fn ids(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn a_saved_list_reads_without_blanks_or_repeats() {
    assert_eq!(camera_ids(None), ids(&[]));
    assert_eq!(camera_ids(Some(&json!("a"))), ids(&[]));
    assert_eq!(
        camera_ids(Some(&json!(["a", "", 3, "b", "a"]))),
        ids(&["a", "b"])
    );
    let ready = |saved: Value| {
        let settings = json!({ "readyCameras": saved }).to_string();
        ids_of(&saved_ready(&StudioSettings::load(Some(&Value::String(
            settings,
        )))))
    };
    assert_eq!(ready(json!(null)), ids(&[]));
    assert_eq!(
        ready(json!([{ "id": "a", "name": "A" }, { "id": "" }, 3, { "id": "b" }, { "id": "a" }])),
        ids(&["a", "b"])
    );
}

#[test]
fn nothing_is_sent_for_a_studio_with_one_camera() {
    assert_eq!(list_to_send(&[], None), None);
    assert_eq!(list_to_send(&[], Some("a")), None);
    assert_eq!(list_to_send(&ids(&["a"]), Some("a")), None);
    // A main camera picked later still goes in, or a cut away closes it.
    assert_eq!(
        list_to_send(&ids(&["b"]), Some("a")),
        Some(ids(&["a", "b"]))
    );
    assert_eq!(
        list_to_send(&ids(&["b", "a"]), Some("a")),
        Some(ids(&["b", "a"]))
    );
}

#[tokio::test]
async fn the_list_is_saved_and_sent_again_to_a_new_backend() {
    let (backend, studio) = studio();
    studio.send_ready_cameras().await.unwrap();
    assert!(backend.asked.lock().unwrap().is_empty());

    studio.set_ready_cameras(&ids(&["a", "b"])).await.unwrap();
    studio.send_ready_cameras().await.unwrap();
    let asked = backend.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    for (method, params) in asked.iter() {
        assert_eq!(*method, SET_READY_METHOD);
        assert_eq!(params["cameras"][0]["cameraId"], "a");
        assert_eq!(params["cameras"][1]["cameraId"], "b");
        // The canvas a camera is opened for, so a cut restarts nothing.
        assert!(params["video"]["width"].is_number());
        serde_json::from_value::<videorc_protocol::cameras::CamerasReadySetParams>(params.clone())
            .expect("the backend reads it");
    }
}

#[test]
fn each_camera_brings_its_own_background() {
    let backgrounds = json!({ "b": { "mode": "blur", "blurPct": 60 } });
    let params = ready_params(
        &ids(&["a", "b"]),
        &json!({ "layout": { "cameraMirror": true }, "video": {} }),
        Some(&backgrounds),
        &[],
        |_| None,
    );
    assert!(params["cameras"][0].get("background").is_none());
    assert_eq!(params["cameras"][1]["background"]["mode"], "blur");
    assert_eq!(params["cameras"][0]["mirror"], true);
}

#[tokio::test]
async fn after_a_cut_the_studio_names_that_camera() {
    let (backend, studio) = studio();
    studio.cut_to_camera("b", false).await.unwrap();
    assert_eq!(camera_id(&studio), "b");
    assert_eq!(
        *backend.asked.lock().unwrap(),
        [(CUT_METHOD, json!({ "cameraId": "b" }))]
    );
}

#[tokio::test]
async fn a_refused_cut_changes_nothing() {
    let (backend, studio) = studio();
    let before = camera_id(&studio);
    *backend.refuse.lock().unwrap() = Some("camera-paused");
    assert_eq!(
        studio.cut_to_camera("b", false).await,
        Err(CutError::Refused(CameraCutRefusal::Paused))
    );
    *backend.refuse.lock().unwrap() = Some("invalid-params");
    assert!(matches!(
        studio.cut_to_camera("b", false).await,
        Err(CutError::Failed(_))
    ));
    assert_eq!(camera_id(&studio), before);
}

#[tokio::test]
async fn quick_cuts_end_on_the_last_one() {
    let (_, studio) = studio();
    let (first, second, third) = tokio::join!(
        studio.cut_to_camera("a", false),
        studio.cut_to_camera("b", false),
        studio.cut_to_camera("c", false),
    );
    assert!(first.is_ok() && second.is_ok() && third.is_ok());
    assert_eq!(camera_id(&studio), "c");
}

/// The backend has cut: the app follows it even when it can't save that.
#[tokio::test]
async fn a_cut_that_could_not_be_saved_is_still_followed() {
    let backend = Arc::new(Cameras::default());
    let studio = Studio::new(backend, StudioConfig::default());
    studio.cut_to_camera("b", false).await.unwrap();
    assert_eq!(camera_id(&studio), "b");
}

#[tokio::test]
async fn a_refused_press_answers_with_one_toast_and_a_cut_says_nothing() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    let mut notices = studio.notices();
    let status = serde_json::from_value(json!({ "revision": 1, "cameras": [{
        "cameraId": "b", "name": "Desk camera", "state": "paused",
        "main": false, "ready": true, "onStream": false,
    }]}))
    .unwrap();
    let all = crate::cameras::entries(&status, &[]);

    studio.press_camera_cut(&all[0], false, &all).await;
    assert!(notices.try_recv().is_err(), "the Preview shows a cut");

    *backend.refuse.lock().unwrap() = Some("camera-paused");
    studio.press_camera_cut(&all[0], false, &all).await;
    let Ok(NoticeCommand::Show(toast)) = notices.try_recv() else {
        panic!("a toast");
    };
    assert!(toast.answers_press);
    assert_eq!(toast.title, "Desk camera is paused");
    assert!(notices.try_recv().is_err());

    // A recording that keeps its picture began meanwhile: main's own words.
    *backend.refuse.lock().unwrap() = Some("scene-change-refused");
    studio.press_camera_cut(&all[0], false, &all).await;
    let Ok(NoticeCommand::Show(toast)) = notices.try_recv() else {
        panic!("a toast");
    };
    assert_eq!(toast.title, super::super::fixed_picture::copy::SCENE);
    assert!(notices.try_recv().is_err());
}

const OLD: &str = "camera:windows-dshow:usb";
const NEW: &str = "camera:windows-dshow:usb~1111";
const TWIN: &str = "camera:windows-dshow:usb~2222";

fn listed(id: &str, other: Option<&str>) -> Device {
    serde_json::from_value(json!({
        "id": id, "name": format!("name of {id}"), "kind": "camera", "status": "available",
        "alternateId": other,
    }))
    .unwrap()
}

/// What the ready list says of `id`'s background, read as the backend reads it.
fn said(id: &str, name: Option<&str>, backgrounds: &Value, devices: &[Device]) -> Option<String> {
    let video = capture_config::CaptureConfig::default().video;
    let config = json!({ "layout": {}, "video": video });
    let params = ready_params(&ids(&[id]), &config, Some(backgrounds), devices, |_| {
        name.map(str::to_string)
    });
    serde_json::from_value::<videorc_protocol::cameras::CamerasReadySetParams>(params.clone())
        .expect("the backend reads it");
    params["cameras"][0]["background"]["mode"]
        .as_str()
        .map(str::to_string)
}

#[test]
fn a_background_is_found_under_every_id_of_its_camera() {
    let blur = json!({ "mode": "blur", "blurPct": 60, "cameraName": "USB Camera" });
    let twins = [listed(NEW, Some(OLD)), listed(TWIN, None)];
    let blurred = Some("blur".to_string());
    assert_eq!(said(NEW, None, &json!({ OLD: blur }), &twins), blurred);
    assert_eq!(said(OLD, None, &json!({ NEW: blur }), &twins), blurred);
    // An Off from another time never uncovers the room; one for all the ids
    // the camera has does.
    let old = json!({ NEW: { "mode": "off" }, OLD: blur });
    assert_eq!(said(NEW, None, &old, &twins), blurred);
    let chosen = json!({ NEW: { "mode": "off", "coversIds": [NEW, OLD] }, OLD: blur });
    assert_eq!(said(NEW, None, &chosen, &twins).as_deref(), Some("off"));
    // An Off that may be an old one is not said.
    assert_eq!(
        said(NEW, None, &json!({ NEW: { "mode": "off" } }), &twins),
        None
    );
}

/// Away, a camera has only the name the app saved: with it, it is sent with
/// its twin's blur, so it never opens plain when it is plugged in.
#[tokio::test]
async fn a_ready_camera_that_is_away_is_sent_with_its_blur() {
    let (backend, studio) = studio();
    let named = |id: &str| -> Device {
        serde_json::from_value(json!({
            "id": id, "name": "USB Camera", "kind": "camera", "status": "available",
        }))
        .unwrap()
    };
    let (first, second) = (
        "camera:avfoundation-native:01",
        "camera:avfoundation-native:02",
    );
    studio.lock().sources.devices.devices = vec![named(first), named(second)];
    studio
        .set_ready_cameras(&ids(&["desk", first, second]))
        .await
        .unwrap();
    let studio = Arc::new(studio);
    studio
        .apply_background_of(Some(first), &json!({ "mode": "blur", "blurPct": 60 }))
        .await;
    // The second one goes, and the list is saved again without it.
    studio.lock().sources.devices.devices = vec![named(first)];
    studio
        .set_ready_cameras(&ids(&["desk", second]))
        .await
        .unwrap();
    backend.asked.lock().unwrap().clear();
    studio.send_ready_cameras().await.unwrap();
    let asked = backend.asked.lock().unwrap();
    let cameras = asked[0].1["cameras"].as_array().unwrap();
    let away = cameras.iter().find(|camera| camera["cameraId"] == second);
    assert_eq!(away.unwrap()["background"]["mode"], "blur");
}

/// A blur picked for a ready camera that is away is saved with that camera's
/// name, not the main one's, and is there when it comes back in another port.
#[tokio::test]
async fn a_blur_picked_while_a_camera_is_away_finds_it_again() {
    let (backend, studio) = studio();
    let named = |id: &str| -> Device {
        serde_json::from_value(json!({
            "id": id, "name": "USB Camera", "kind": "camera", "status": "available",
        }))
        .unwrap()
    };
    let port = |n: u8| format!("camera:linux-v4l2:2f6465762f76346c2f62792d706174682f6{n}");
    let (before, after) = (port(1), port(2));
    {
        let mut inner = studio.lock();
        let mut config = inner.capture.config.clone();
        config["sources"]["cameraId"] = json!("desk");
        config["sources"]["cameraName"] = json!("Desk camera");
        inner.capture.set(config, None);
        inner.sources.devices.devices = vec![named(&before)];
    }
    let studio = Arc::new(studio);
    studio
        .set_ready_cameras(&ids(&["desk", &before]))
        .await
        .unwrap();
    studio.lock().sources.devices.devices = Vec::new();
    studio
        .apply_background_of(Some(&before), &json!({ "mode": "blur", "blurPct": 60 }))
        .await;
    studio.lock().sources.devices.devices = vec![named(&after)];
    backend.asked.lock().unwrap().clear();
    studio
        .set_ready_cameras(&ids(&["desk", &after]))
        .await
        .unwrap();
    let asked = backend.asked.lock().unwrap();
    let cameras = asked[0].1["cameras"].as_array().unwrap();
    assert_eq!(cameras[1]["background"]["mode"], "blur");
    assert!(
        cameras[0].get("background").is_none(),
        "never the main one's"
    );
}

/// An identical camera is plugged in beside a ready one: everything saved for
/// the first goes on with it, and the backend hears its new id with its blur.
#[tokio::test]
async fn the_saved_cameras_move_to_their_new_ids() {
    let (backend, studio) = studio();
    studio
        .set_ready_cameras(&ids(&["desk", OLD]))
        .await
        .unwrap();
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ OLD: { "mode": "blur", "blurPct": 60 } }),
            );
        })
        .await
        .ok();
    let on_canvas = other_camera_source_id(OLD);
    {
        let mut inner = studio.lock();
        let mut config = inner.capture.config.clone();
        config["sources"]["cameraId"] = json!("desk");
        config["sources"]["cameras"] = json!([OLD]);
        config["layout"]["sourceTransformOverrides"] = json!({ on_canvas.as_str(): { "x": 1 } });
        config["layout"]["cameraOptions"] = json!({ OLD: { "mirror": true } });
        inner.capture.set(config, None);
        inner.sources.devices.devices = vec![
            listed("desk", None),
            listed(NEW, Some(OLD)),
            listed(TWIN, None),
        ];
    }
    backend.asked.lock().unwrap().clear();

    // Not while something runs.
    studio.follow_camera_ids(|_| false).await;
    assert!(backend.asked.lock().unwrap().is_empty());

    studio.follow_camera_ids(|_| true).await;
    {
        let inner = studio.lock();
        assert_eq!(inner.cameras_ready_now(), ids(&["desk", NEW]));
        let config = &inner.capture.config;
        assert_eq!(config["sources"]["cameras"], json!([NEW]));
        assert_eq!(
            config["layout"]["sourceTransformOverrides"],
            json!({ other_camera_source_id(NEW): { "x": 1 } })
        );
        assert_eq!(
            config["layout"]["cameraOptions"],
            json!({ NEW: { "mirror": true } })
        );
        let asked = backend.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, SET_READY_METHOD);
        assert_eq!(asked[0].1["cameras"][1]["cameraId"], NEW);
        assert_eq!(asked[0].1["cameras"][1]["background"]["mode"], "blur");
    }

    // Once: the next device list has nothing left to move.
    studio.follow_camera_ids(|_| true).await;
    assert_eq!(backend.asked.lock().unwrap().len(), 1);
}

/// While a show runs the camera keeps the id it was opened under.
#[tokio::test]
async fn a_cut_to_a_camera_under_its_old_id_keeps_its_name() {
    let (_, studio) = studio();
    studio.lock().sources.devices.devices = vec![listed(NEW, Some(OLD)), listed(TWIN, None)];
    studio.cut_to_camera(OLD, false).await.unwrap();
    let inner = studio.lock();
    let sources = &inner.capture.config["sources"];
    assert_eq!(sources["cameraId"], OLD);
    assert_eq!(sources["cameraName"], format!("name of {NEW}"));
}

/// During a show Sources lists a ready camera under its new id. Picking it is
/// picking the camera that runs.
#[test]
fn a_pick_during_a_show_keeps_the_id_in_use() {
    let (_, studio) = studio();
    let mut inner = studio.lock();
    let mut config = inner.capture.config.clone();
    config["sources"]["cameraId"] = json!(OLD);
    inner.capture.set(config, None);
    inner.sources.devices.devices = vec![listed(NEW, Some(OLD)), listed(TWIN, None)];
    assert_eq!(inner.camera_id_in_use(NEW), OLD);
    assert_eq!(inner.camera_id_in_use(OLD), OLD);
    assert_eq!(inner.camera_id_in_use(TWIN), TWIN);
    // Another camera in the USB port of one that was ready is not that one.
    let port = "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f61";
    let mut config = inner.capture.config.clone();
    config["sources"]["cameraId"] = json!(port);
    inner.capture.set(config, None);
    inner.sources.devices.devices = vec![listed("brio", Some(port))];
    assert_eq!(inner.camera_id_in_use("brio"), "brio");
}

/// The Studio starts with both twins plugged in: the saved camera can't be
/// told from the other, so nothing takes its place or its background.
#[tokio::test]
async fn a_saved_camera_nobody_answers_to_is_not_guessed() {
    let (backend, studio) = studio();
    studio
        .set_ready_cameras(&ids(&["desk", OLD]))
        .await
        .unwrap();
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ OLD: { "mode": "blur", "blurPct": 60 } }),
            );
        })
        .await
        .ok();
    {
        let mut inner = studio.lock();
        let mut config = inner.capture.config.clone();
        config["sources"]["cameraId"] = json!("desk");
        inner.capture.set(config, None);
        inner.sources.devices.devices =
            vec![listed("desk", None), listed(NEW, None), listed(TWIN, None)];
    }
    backend.asked.lock().unwrap().clear();
    studio.follow_camera_ids(|_| true).await;
    assert!(backend.asked.lock().unwrap().is_empty());
    studio.send_ready_cameras().await.unwrap();
    let asked = backend.asked.lock().unwrap();
    let cameras = asked[0].1["cameras"].as_array().unwrap();
    assert_eq!(cameras.len(), 2);
    // Under its own id, which the backend refuses to guess, with its blur.
    assert_eq!(cameras[1]["cameraId"], OLD);
    assert_eq!(cameras[1]["background"]["mode"], "blur");
}

/// A pick during a session always says what the camera has, also when nothing
/// is saved: on a fresh install, and with settings of 0.39. The picker, an
/// agent's tool and "use the camera that came back" all send it from here.
#[tokio::test]
async fn a_picked_camera_brings_its_own_background() {
    let (_backend, studio) = studio();
    let sent = |kind: SourceKind, device: Option<&str>| {
        studio.lock().source_switch_params(&SwitchRequest {
            session_id: "s1".into(),
            request_id: "r1".into(),
            expected_source_revision: 1,
            kind: kind.as_str().into(),
            device_id: device.map(str::to_string),
            protected_overlay_window_ids: Vec::new(),
        })
    };
    studio.lock().sources.devices.devices = vec![listed(NEW, Some(OLD)), listed(TWIN, None)];
    for camera in [NEW, TWIN, "not listed"] {
        let params = sent(SourceKind::Camera, Some(camera));
        assert_eq!(params["camera"], json!({}), "{camera}");
    }
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ OLD: { "mode": "blur", "blurPct": 60 } }),
            );
        })
        .await
        .ok();
    // Saved under the camera's other id, and found.
    let blurred = sent(SourceKind::Camera, Some(NEW));
    assert_eq!(blurred["camera"]["background"]["mode"], "blur");
    assert_eq!(blurred["deviceId"], NEW);
    let another = sent(SourceKind::Camera, Some("another"));
    assert_eq!(another["camera"], json!({}));
    let microphone = sent(SourceKind::Microphone, Some("mic"));
    for params in [sent(SourceKind::Camera, None), microphone] {
        assert!(params.get("camera").is_none());
    }
}

/// Blur turned off under the new id is off, whatever the old one had.
#[tokio::test]
async fn a_background_turned_off_stays_off() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    studio
        .set_ready_cameras(&ids(&["desk", NEW]))
        .await
        .unwrap();
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ OLD: { "mode": "blur", "blurPct": 60 } }),
            );
        })
        .await
        .ok();
    studio.lock().sources.devices.devices = vec![listed(NEW, Some(OLD)), listed(TWIN, None)];
    backend.asked.lock().unwrap().clear();
    studio
        .apply_background_of(Some(NEW), &json!({ "mode": "off" }))
        .await;
    let asked = backend.asked.lock().unwrap();
    let sent = asked
        .iter()
        .find(|(method, _)| *method == SET_READY_METHOD)
        .expect("the ready list");
    let camera = sent.1["cameras"]
        .as_array()
        .unwrap()
        .iter()
        .find(|camera| camera["cameraId"] == NEW)
        .unwrap();
    assert_eq!(camera["background"]["mode"], "off");
}

/// As many cameras have an effect as the computer can take: an agent hears the
/// tiles' words, and nothing changes. Off and the screens are no effect.
#[tokio::test]
async fn an_agent_cannot_blur_a_camera_over_the_limit() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    studio.cut_to_camera("b", false).await.unwrap();
    let b = |limit: Option<u32>| {
        json!({
            "cameraId": "b", "state": "running", "main": true, "ready": true,
            "onStream": true, "backgroundLimit": limit,
        })
    };
    let set = async |effect: &str| {
        backend.asked.lock().unwrap().clear();
        let answer = studio
            .agent_set_camera_background(&json!({ "effect": effect }))
            .await;
        let asked: Vec<_> = backend.asked.lock().unwrap().iter().map(|a| a.0).collect();
        (answer.message, asked)
    };
    let words = "Background effects run on two cameras at a time.";

    *backend.held.lock().unwrap() = vec![b(Some(2))];
    let (message, asked) = set("strong-blur").await;
    assert_eq!(message.as_deref(), Some(words));
    assert_eq!(asked, [STATUS_METHOD]);
    for free in ["off", "green-screen", "blue-screen"] {
        let (message, asked) = set(free).await;
        assert_ne!(message.as_deref(), Some(words), "{free}");
        assert!(!asked.contains(&STATUS_METHOD), "{free}");
    }

    *backend.held.lock().unwrap() = vec![b(None)];
    let (message, _) = set("strong-blur").await;
    assert_ne!(message.as_deref(), Some(words));
}

/// Settings of 0.39 have no field for backgrounds: nothing the app sends for a
/// camera names an effect, not the layout of a start or a scene, not the ready
/// list, not a pick.
#[tokio::test]
async fn settings_without_backgrounds_send_no_effect() {
    let old = json!({ "cameraLooks": {}, "readyCameras": [{ "id": "desk" }, { "id": NEW }] });
    let settings = StudioSettings::load(Some(&old));
    assert!(settings.get("cameraBackgrounds").is_none());
    let devices = [listed(NEW, Some(OLD))];
    // As a scene of 0.39 is saved, and as one of a newer version might be.
    for scene in [
        json!({ "layoutPreset": "screen-camera" }),
        json!({ "layoutPreset": "camera-only", "cameraBackground": { "mode": "blur" } }),
    ] {
        for camera in ["desk", NEW] {
            let sent = crate::studio::camera_background::camera_output_layout(
                &scene,
                Some(camera),
                None,
                false,
                &settings,
                &devices,
            );
            assert!(sent.get("cameraBackground").is_none(), "{camera}: {sent}");
        }
    }
    let ready = ready_params(
        &ids(&["desk", NEW]),
        &json!({ "layout": {}, "video": {} }),
        None,
        &devices,
        |_| None,
    );
    for camera in ready["cameras"].as_array().unwrap() {
        assert!(camera.get("background").is_none(), "{camera}");
    }
}

/// The same for the ready list: the blur in use is sent, never an old Off.
#[test]
fn the_ready_list_never_says_an_old_off() {
    let port = "camera:linux-v4l2:2f6465762f76346c2f62792d706174682f61";
    let by_id = "camera:linux-v4l2:aa";
    for (used, now) in [(OLD, NEW), (NEW, OLD), (by_id, port), (port, by_id)] {
        let all = json!({ used: { "mode": "blur", "blurPct": 60 }, now: { "mode": "off" } });
        let devices = [listed(now, Some(used))];
        assert_eq!(
            said(now, None, &all, &devices).as_deref(),
            Some("blur"),
            "{used}"
        );
    }
}

/// Two identical cameras in one scene: a green screen for one leaves the other
/// as it is, and an Off for one leaves the other's blur.
#[tokio::test]
async fn identical_cameras_keep_their_own_choice() {
    let (_, studio) = studio();
    let studio = Arc::new(studio);
    let twins = vec![listed(NEW, None), listed(TWIN, None)];
    studio.lock().sources.devices.devices = twins.clone();
    let mode = |id: &str| {
        let inner = studio.lock();
        let settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
        said(
            id,
            None,
            settings.get("cameraBackgrounds").unwrap_or(&json!({})),
            &twins,
        )
    };
    studio
        .apply_background_of(Some(NEW), &json!({ "mode": "off" }))
        .await;
    studio
        .apply_background_of(Some(TWIN), &json!({ "mode": "green" }))
        .await;
    assert_eq!(mode(NEW).as_deref(), Some("off"));
    assert_eq!(mode(TWIN).as_deref(), Some("green"));
    studio
        .apply_background_of(Some(TWIN), &json!({ "mode": "blur", "blurPct": 60 }))
        .await;
    studio
        .apply_background_of(Some(NEW), &json!({ "mode": "off" }))
        .await;
    assert_eq!(mode(NEW).as_deref(), Some("off"));
    assert_eq!(mode(TWIN).as_deref(), Some("blur"));
}

/// The app is closed and started again with both twins plugged in, so no
/// camera names its earlier id. The ready camera that had the blur has it.
#[tokio::test]
async fn a_moved_camera_keeps_its_blur_after_a_restart() {
    let (backend, studio) = studio();
    studio
        .set_ready_cameras(&ids(&["desk", OLD]))
        .await
        .unwrap();
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ OLD: { "mode": "blur", "blurPct": 60 }, NEW: { "mode": "off" } }),
            );
            settings.set("cameraLooks", json!({ OLD: { "brightness": 0.2 } }));
        })
        .await
        .ok();
    {
        let mut inner = studio.lock();
        let mut config = inner.capture.config.clone();
        config["sources"]["cameraId"] = json!("desk");
        inner.capture.set(config, None);
        inner.sources.devices.devices = vec![
            listed("desk", None),
            listed(NEW, Some(OLD)),
            listed(TWIN, None),
        ];
    }
    studio.follow_camera_ids(|_| true).await;
    studio.lock().sources.devices.devices =
        vec![listed("desk", None), listed(NEW, None), listed(TWIN, None)];
    backend.asked.lock().unwrap().clear();
    studio.send_ready_cameras().await.unwrap();
    let asked = backend.asked.lock().unwrap();
    let camera = &asked[0].1["cameras"][1];
    assert_eq!(camera["cameraId"], NEW);
    assert_eq!(camera["background"]["mode"], "blur");
    let inner = studio.lock();
    let settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
    assert_eq!(settings.get("cameraLooks").unwrap()[NEW]["brightness"], 0.2);
}

fn camera_box(id: &str, x: f64, y: f64, width: f64, height: f64) -> SceneSource {
    let transform = json!({"x": x, "y": y, "width": width, "height": height});
    serde_json::from_value(json!({
        "id": format!("source:{id}"), "name": "Camera", "kind": "camera", "deviceId": id,
        "transform": transform, "defaultTransform": transform,
    }))
    .unwrap()
}

/// Seen in the real app: with the main camera over the whole canvas, each
/// added camera landed on the one before it.
#[test]
fn added_cameras_take_their_own_corners_over_a_full_picture() {
    let layout = PresetCameraLayout::of(&json!({}));
    let mut taken = vec![StageRect::of(
        &camera_box("main", 0.0, 0.0, 1.0, 1.0).transform,
    )];
    for _ in 0..3 {
        let place = free_corner(&layout, 1920.0, 1080.0, &taken);
        for other in &taken[1..] {
            assert!(place.x != other.x || place.y != other.y, "{place:?}");
        }
        taken.push(place);
    }
    assert!(taken[1].x > 0.5 && taken[1].y > 0.5, "bottom right first");
}

/// Two cameras are told apart by their names; one stays "Camera".
#[test]
fn cameras_in_a_scene_go_by_their_names_from_the_second_on() {
    let studio = StudioSettings::load(Some(&json!({
        "readyCameras": [{"id": "gone", "name": "Overhead"}]
    })));
    let devices = [listed("desk", None)];
    let names = |all: &[SceneSource]| -> Vec<String> {
        sources_with_camera_names(all, &json!({}), &studio, &devices)
            .iter()
            .map(|source| source.name.clone())
            .collect()
    };
    let all = [
        camera_box("desk", 0.0, 0.0, 1.0, 1.0),
        camera_box("gone", 0.5, 0.5, 0.2, 0.2),
        camera_box("unknown", 0.0, 0.5, 0.2, 0.2),
    ];
    assert_eq!(names(&all[..1]), ["Camera"]);
    assert_eq!(names(&all), ["name of desk", "Overhead", "Camera"]);
}

/// A camera that left the list just as the backend cut to it keeps the name the
/// app saved: its blur may be found by nothing else.
#[tokio::test]
async fn a_cut_to_a_camera_that_has_just_gone_keeps_its_name() {
    let (_, studio) = studio();
    studio.lock().sources.devices.devices = vec![listed("a", None), listed("b", None)];
    studio.set_ready_cameras(&ids(&["a", "b"])).await.unwrap();
    studio.lock().sources.devices.devices = vec![listed("a", None)];
    studio.cut_to_camera("b", false).await.unwrap();
    let inner = studio.lock();
    assert_eq!(inner.capture.config["sources"]["cameraName"], "name of b");
    let cut = inner.scenes.switch.last_cut.as_ref().unwrap();
    assert_eq!(cut.camera.name.as_deref(), Some("name of b"));
}

fn one_camera_entry(id: &str) -> CameraEntry {
    let status = serde_json::from_value(json!({ "revision": 1, "cameras": [{
        "cameraId": id, "name": "Face cam", "state": "running",
        "main": true, "ready": true, "onStream": true,
    }]}))
    .unwrap();
    crate::cameras::entries(&status, &[]).remove(0)
}

/// Plan 279 M11: the same cut request, with the framing in it. What goes out
/// next keeps it, on both canvases, and the store never gets the framing.
#[tokio::test]
async fn a_cut_to_a_close_up_carries_its_framing_and_is_kept() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    studio.cut_to_camera("a", false).await.unwrap();
    // No close-up yet: the whole camera.
    studio.cut_to_camera("a", true).await.unwrap();
    assert!(!close_up::is_chosen(
        &studio.lock().capture.config["sources"]
    ));
    let camera = one_camera_entry("a");
    studio.set_close_up(&camera, Some(close_up::first())).await;
    backend.asked.lock().unwrap().clear();
    studio.press_camera_cut(&camera, true, &[]).await;
    let framing = json!(close_up::first());
    assert_eq!(
        *backend.asked.lock().unwrap(),
        [(CUT_METHOD, json!({ "cameraId": "a", "closeUp": framing }))]
    );
    let snapshot = studio.snapshot();
    let scene = super::super::preview_scene::studio_scene_params(
        &snapshot.settings.capture,
        &snapshot.settings.studio,
        &[],
        false,
        &[],
    );
    assert_eq!(scene.layout.camera_close_up, Some(close_up::first()));
    let stored = capture_config::stored_capture_config(&studio.lock().capture.config);
    assert!(!stored.to_string().contains("zoomPct"));

    // A change while viewers see it is a cut to what it is now; taking it
    // away brings the whole camera back.
    backend.asked.lock().unwrap().clear();
    let closer = close_up::with_framing(close_up::first(), close_up::Framing::Closer);
    studio.set_close_up(&camera, Some(closer)).await;
    studio.set_close_up(&camera, None).await;
    assert_eq!(
        *backend.asked.lock().unwrap(),
        [
            (CUT_METHOD, json!({ "cameraId": "a", "closeUp": closer })),
            (CUT_METHOD, json!({ "cameraId": "a" })),
        ]
    );
    assert!(!close_up::is_chosen(
        &studio.lock().capture.config["sources"]
    ));
    // Off stream it only is saved.
    backend.asked.lock().unwrap().clear();
    studio.set_close_up(&camera, Some(closer)).await;
    assert!(backend.asked.lock().unwrap().is_empty());
}

/// A pick of the same camera comes whole, and another camera never inherits
/// the framing.
#[tokio::test]
async fn a_picked_camera_comes_whole() {
    let (_, studio) = studio();
    let studio = Arc::new(studio);
    studio
        .set_close_up(&one_camera_entry("a"), Some(close_up::first()))
        .await;
    studio.cut_to_camera("a", true).await.unwrap();
    let sources = studio.lock().capture.config["sources"].clone();
    assert!(close_up::is_chosen(&sources));
    for id in ["a", "b"] {
        let picked = build_camera_sources(&sources, &[], Some(id));
        let merged = merge_source_kind(&sources, &picked, SourceKind::Camera);
        assert!(!close_up::is_chosen(&merged), "{id}");
        assert!(merged.get("cameraCloseUp").is_none());
    }
    studio.cut_to_camera("b", false).await.unwrap();
    assert!(!close_up::is_chosen(
        &studio.lock().capture.config["sources"]
    ));
}

/// The only camera isn't on the backend's list until it has a close-up. Then
/// it is, also after a restart, or the strip would lose the close-up.
#[tokio::test]
async fn a_close_up_puts_the_only_camera_on_the_ready_list_for_good() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    studio.cut_to_camera("a", false).await.unwrap();
    studio.lock().sources.devices.devices = vec![listed("a", None)];
    let sent = || -> Vec<Value> {
        std::mem::take(&mut *backend.asked.lock().unwrap())
            .into_iter()
            .filter(|(method, _)| *method == SET_READY_METHOD)
            .map(|(_, params)| {
                let cameras = params["cameras"].as_array().unwrap().iter();
                cameras.map(|camera| camera["cameraId"].clone()).collect()
            })
            .collect()
    };
    sent();
    studio.send_ready_cameras().await.unwrap();
    assert!(sent().is_empty(), "one camera, as always");

    let nothing = serde_json::from_value(json!({ "revision": 1, "cameras": [] })).unwrap();
    let camera = crate::cameras::entries(&nothing, &[listed("a", None)]).remove(0);
    assert!(!camera.ready);
    studio.set_close_up(&camera, Some(close_up::first())).await;
    assert_eq!(sent(), [json!(["a"])]);
    // The next backend.
    studio.send_ready_cameras().await.unwrap();
    assert_eq!(sent(), [json!(["a"])]);
    // Its id moves (an identical camera was plugged in): the backend hears it.
    {
        // The camera in use moved first, as the device list does it.
        let mut inner = studio.lock();
        inner.sources.devices.devices = vec![listed("a2", Some("a"))];
        let mut config = inner.capture.config.clone();
        config["sources"]["cameraId"] = json!("a2");
        let stored = inner.settings.get(keys::CAPTURE_CONFIG).cloned();
        inner.capture.set(config, stored);
    }
    studio.follow_camera_ids(|_| true).await;
    assert_eq!(sent(), [json!(["a2"])]);

    // Without the close-up it is one camera again: the backend lets go of it,
    // or it stayed open with the camera off, and nothing goes to the next one.
    studio.set_close_up(&one_camera_entry("a2"), None).await;
    assert_eq!(sent(), [json!([])]);
    studio.send_ready_cameras().await.unwrap();
    assert!(sent().is_empty(), "one camera again");
    let settings = StudioSettings::load(studio.lock().settings.get(keys::SETTINGS));
    assert!(saved_ready(&settings).is_empty());
}

/// With another ready camera the list stays the streamer's own.
#[tokio::test]
async fn removing_a_close_up_leaves_the_other_ready_cameras() {
    let (_, studio) = studio();
    let studio = Arc::new(studio);
    studio.cut_to_camera("a", false).await.unwrap();
    studio.set_ready_cameras(&ids(&["a", "b"])).await.unwrap();
    let camera = CameraEntry {
        ready: true,
        ..one_camera_entry("a")
    };
    studio.set_close_up(&camera, Some(close_up::first())).await;
    studio.set_close_up(&camera, None).await;
    let settings = StudioSettings::load(studio.lock().settings.get(keys::SETTINGS));
    assert_eq!(ids_of(&saved_ready(&settings)), ids(&["a", "b"]));
}

/// A close-up viewers see is taken away while the cut is refused (the camera
/// is paused, or with a talk show). It must not come back by itself with the
/// next close-up.
#[tokio::test]
async fn a_close_up_removed_without_a_cut_is_not_chosen_any_more() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    let camera = one_camera_entry("a");
    studio.set_close_up(&camera, Some(close_up::first())).await;
    studio.cut_to_camera("a", true).await.unwrap();
    // What the next start of the app begins with.
    let at_the_next_start = || {
        let inner = studio.lock();
        let saved = crate::scenes::model::load_json(inner.settings.get(keys::WORKING_SCENE));
        saved.expect("saved")["visual"]["sources"].clone()
    };
    assert!(close_up::is_chosen(&at_the_next_start()));
    *backend.refuse.lock().unwrap() = Some("camera-paused");
    studio.set_close_up(&camera, None).await;
    assert!(!close_up::is_chosen(
        &studio.lock().capture.config["sources"]
    ));
    assert!(!close_up::is_chosen(&at_the_next_start()));
}

/// The same camera picked whole after a cut to its close-up is newer than
/// that cut.
#[tokio::test]
async fn a_pick_is_no_older_cut_to_the_same_camera() {
    let (_, studio) = studio();
    let studio = Arc::new(studio);
    studio
        .set_close_up(&one_camera_entry("a"), Some(close_up::first()))
        .await;
    studio.cut_to_camera("a", true).await.unwrap();
    let shows = |close_up| SceneCamera {
        id: "a".into(),
        name: None,
        close_up,
    };
    let inner = studio.lock();
    assert!(inner.shows_camera(&shows(true)));
    assert!(!inner.shows_camera(&shows(false)));
}

/// What viewers see can't change while a recording keeps its picture, so the
/// close-up they see is neither changed nor removed in the settings.
#[tokio::test]
async fn a_fixed_picture_keeps_the_close_up_viewers_see() {
    let (backend, studio) = studio();
    let studio = Arc::new(studio);
    let camera = one_camera_entry("a");
    studio.set_close_up(&camera, Some(close_up::first())).await;
    studio.cut_to_camera("a", true).await.unwrap();
    let mut status = studio.lock().session.status().clone();
    status.session_id = Some("s1".into());
    status.state = videorc_protocol::RecordingState::Recording;
    status.accepts_live_scene_edits = Some(false);
    studio.lock().session.set_status_for_test(status);
    assert!(studio.picture_is_fixed());

    let saved = || studio.lock().settings.get(keys::SETTINGS).cloned();
    let before = saved();
    let asked = backend.asked.lock().unwrap().len();
    let mut notices = studio.notices();
    studio.set_close_up(&camera, None).await;
    let Ok(NoticeCommand::Show(toast)) = notices.try_recv() else {
        panic!("a toast");
    };
    assert_eq!(toast.title, super::super::fixed_picture::copy::SCENE);
    assert_eq!(saved(), before);
    assert!(before.is_some());
    assert_eq!(backend.asked.lock().unwrap().len(), asked);
}

/// Plan 279 M8: what a check finds and the streamer's own trim go to the
/// backend with the ready list, and Microphone sync follows them.
#[tokio::test]
async fn a_finished_sync_check_lines_the_cameras_up() {
    use crate::cameras::sync::CameraSyncResult;
    let (backend, studio) = studio();
    studio.set_ready_cameras(&ids(&["a", "b"])).await.unwrap();
    let microphone = || {
        let snapshot = studio.snapshot();
        let settings = &snapshot.settings;
        super::super::camera_sync::microphone_ms(
            &settings.studio,
            &settings.capture_doc["sources"],
            &[],
        )
    };
    assert_eq!(microphone(), None);
    let found = [("a", 40), ("b", 120)].map(|(id, delay_ms)| CameraSyncResult {
        camera_id: id.into(),
        delay_ms: Some(delay_ms),
        miss: None,
    });
    studio.use_sync_results(&found).await;
    studio.set_camera_trim("b", -20).await;
    let sent = backend.asked.lock().unwrap().last().unwrap().1.clone();
    let cameras: Vec<_> = sent["cameras"]
        .as_array()
        .unwrap()
        .iter()
        .map(|camera| (camera["delayMs"].clone(), camera["trimMs"].clone()))
        .collect();
    assert_eq!(
        cameras,
        [(json!(40), Value::Null), (json!(120), json!(-20))]
    );
    assert_eq!(microphone(), Some(140));
}

/// Clips are on by default and have the microphone.
#[tokio::test]
async fn clips_step_aside_for_a_sync_check_until_it_is_over() {
    let (backend, studio) = studio();
    let held = || studio.lock().clips_facts(false, false).check_hold;
    let says = async |number, phase| {
        let event = BackendEvent::Untyped {
            event: CHECK_CHANGED_EVENT.into(),
            payload: json!(check(number, phase)),
        };
        studio.handle_event(event).await;
    };
    run_clips(&studio);
    studio.start_sync_check("m").await.unwrap();
    let methods: Vec<_> = backend
        .asked
        .lock()
        .unwrap()
        .iter()
        .map(|it| it.0)
        .collect();
    assert_eq!(methods, ["session.stop", CHECK_START_METHOD]);
    assert!(held());
    // The end of the one before it.
    says(1, CameraSyncPhase::Failed).await;
    assert!(held());
    says(2, CameraSyncPhase::Measuring).await;
    assert!(held());
    says(2, CameraSyncPhase::Done).await;
    assert!(!held());
    // An answer that comes after the end.
    studio.start_sync_check("m").await.unwrap();
    assert!(!held());

    *backend.refuse.lock().unwrap() = Some("sync-check-busy");
    studio.start_sync_check("m").await.unwrap_err();
    assert!(!held());

    says(3, CameraSyncPhase::Listening).await;
    assert!(held());
    let reason = "gone".into();
    studio
        .handle_event(BackendEvent::ConnectionClosed { reason })
        .await;
    assert!(!held(), "the check went with its backend");
}

/// Their sound stays where their start put it, so they start again once the
/// backend moves the microphone; a time that doesn't move it leaves them on.
#[tokio::test]
async fn clips_start_again_when_camera_sync_moves_the_microphone() {
    use crate::cameras::sync::CameraSyncResult;
    let (backend, studio) = studio();
    let queued = || std::mem::take(&mut studio.lock().clips.queued);
    let restart = [ClipsCommand::RestartForSources {
        stop_ring: true,
        reload_scene: false,
    }];
    run_clips(&studio);
    studio.set_ready_cameras(&ids(&["a", "b"])).await.unwrap();
    assert_eq!(queued(), []);
    // By hand, with no check: later moves only that camera, earlier the sound.
    studio.set_camera_trim("a", 20).await;
    assert_eq!(queued(), []);
    studio.set_camera_trim("b", -40).await;
    assert_eq!(queued(), restart);
    studio.set_camera_trim("b", 0).await;
    assert_eq!(queued(), restart);
    studio.set_camera_trim("a", 0).await;
    assert_eq!(queued(), []);
    let found = [("a", 40), ("b", 120)].map(|(id, delay_ms)| CameraSyncResult {
        camera_id: id.into(),
        delay_ms: Some(delay_ms),
        miss: None,
    });
    *backend.refuse.lock().unwrap() = Some("no");
    studio.use_sync_results(&found).await;
    assert_eq!(queued(), [], "the backend has not heard it");
    *backend.refuse.lock().unwrap() = None;
    studio.send_ready_cameras().await.unwrap();
    assert_eq!(queued(), restart);
    studio.send_ready_cameras().await.unwrap();
    // The faster camera is only held back less.
    studio.set_camera_trim("a", 20).await;
    assert_eq!(queued(), []);
    studio.set_camera_trim("b", 20).await;
    assert_eq!(queued(), restart);
}

/// The way back from two cameras is never a layout that would be refused.
#[test]
fn the_way_back_fits_what_the_scene_shows() {
    let display = SceneShows::TestPattern;
    let back = |before: Option<Value>, shows: &SceneShows, screen: bool| {
        layout_to_go_back_to(before.as_ref(), false, Some(shows), screen)
    };
    let canvas = json!({ "layoutPreset": "camera-only", "arrangementMode": "freeform" });
    let side = json!({ "layoutPreset": "side-by-side" });
    let camera = json!({ "layoutPreset": "camera-only" });
    assert_eq!(back(Some(canvas.clone()), &display, true), canvas);
    assert_eq!(back(Some(side.clone()), &display, true), side);
    // A Freeform canvas asks for a screen whatever layout is under it.
    assert_eq!(back(Some(canvas), &SceneShows::None, true), camera);
    assert_eq!(back(Some(side), &display, false), camera);
    assert_eq!(back(None, &display, true)["layoutPreset"], "screen-camera");
    let vertical = layout_to_go_back_to(None, true, Some(&display), true);
    assert_eq!(vertical["layoutPreset"], "vertical-screen-camera");
}

/// The scene's own layout has the pending mark only while it is on its way.
#[test]
fn only_the_way_back_marks_the_scenes_own_layout() {
    let (_, studio) = studio();
    let marked = |scene: Option<&str>, preset: &str| {
        let mut inner = studio.lock();
        let mut config = inner.capture.config.clone();
        config["layout"]["layoutPreset"] = json!("dual-split");
        inner.capture.replace_config(config);
        inner.scenes.on_stream = Some("one".into());
        inner.scenes.switch.pending_id = scene.map(str::to_string);
        inner.scenes.switch.pending_layout = Some(LayoutTarget {
            preset: preset.into(),
            freeform: false,
        });
        drop(inner);
        studio.studio_layouts().own_pending
    };
    // No screen is chosen: the way back is Camera only.
    assert!(marked(None, "camera-only"));
    assert!(marked(Some("one"), "camera-only"));
    assert!(!marked(Some("two"), "camera-only"), "another scene");
    assert!(!marked(None, "camera-pip"));
    assert!(!marked(None, "vertical-camera-only"), "the orientation");
}

/// W428: clicking Turn blur off turns off only the chosen camera and leaves
/// every other camera's saved blur covered.
#[tokio::test]
async fn turning_blur_off_for_one_camera_keeps_other_cameras_blurred() {
    use crate::studio::camera_background_view::{ChoiceId, background_for_choice};

    let (_backend, studio) = studio();
    let studio = Arc::new(studio);
    let blur = json!({ "mode": "blur", "blurPct": 70, "edges": "balanced" });
    studio
        .update_studio_settings(|settings| {
            settings.set(
                "cameraBackgrounds",
                json!({ "cam-a": blur.clone(), "cam-b": blur.clone() }),
            );
        })
        .await
        .ok();
    studio.lock().sources.devices.devices = vec![listed("cam-a", None), listed("cam-b", None)];

    let off = background_for_choice(&blur, &ChoiceId::Off);
    studio.apply_background_of(Some("cam-a"), &off).await;

    let snap = studio.snapshot();
    let backgrounds = snap.settings.studio.get("cameraBackgrounds").unwrap();
    assert_eq!(backgrounds["cam-a"]["mode"], "off");
    assert_eq!(backgrounds["cam-b"]["mode"], "blur");
}

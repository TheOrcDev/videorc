//! Ready cameras and the cut (plan 279 M2b, M3): what the Studio saves and
//! what it asks the backend. The rules and the words are
//! [`crate::cameras`]'s.
//!
//! The backend keeps no list, so the app sends it again after every backend
//! start. With no second camera saved nothing is sent, and a Studio with one
//! camera runs as it always did.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use videorc_protocol::cameras::{
    CameraCutRefusal, CameraCutResult, MAX_OTHER_CAMERAS, other_camera_source_id,
};
use videorc_protocol::{
    ArrangementMode, Device, DeviceStatus, LayoutSettings, SceneSource, SceneSourceKind,
    SimulcastParams, SourceSelection,
};

use super::camera_background::{ResolvedCameraBackground, read_camera_background};
use super::camera_background_view::is_effect;
use super::fixed_picture::{SCENE_CHANGE_REFUSED_CODE, scene_notice};
use super::live_sources::SwitchRequest;
use super::scene_switch::{LastCut, LayoutTarget, TransactionOptions};
use super::settings::{SettingWrite, StudioSettings, keys};
use super::source_selection::{
    SourceKind, build_camera_sources, camera_picker_devices, merge_source_kind,
};
use super::{Inner, Studio, StudioBackend, capture_config};
use crate::cameras::options::{CAMERA_OPTIONS_KEY, is_two_camera_layout, patch_for_camera};
use crate::cameras::{
    CUT_METHOD, CameraCloseUp, CameraEntry, CamerasStatus, CutRefusal, MAX_READY, SET_READY_METHOD,
    STATUS_METHOD, State, close_up, copy, cut_refusal, ids, sync,
};
use crate::client::RpcError;
use crate::editor::inspector::{
    LayoutInput, PresetOptionView, copy as inspector_copy, has_screen, layout_preset_label,
    layout_section_view,
};
use crate::editor::stage::{
    CameraCorner, PresetCameraLayout, StageRect, preset_camera_corner_rect,
};
use crate::notices::{NoticeCommand, ToastRequest};
use crate::scenes::cameras::{
    SceneCamera, may_show_more_cameras, other_cameras, remember_second_camera,
};
use crate::scenes::v2::{
    Orientation, Scene, SceneLibrary, SceneShows, layout_preset, layout_shows_screen,
    preset_needs_screen,
};

/// The ready cameras (id and name) in the strip's order, in the Studio's settings.
pub const READY_CAMERAS_KEY: &str = "readyCameras";

/// The second camera each scene started with, by scene, in the Studio's
/// settings. Beside the scenes: a scene itself only changes by a pick.
const SECOND_CAMERAS_KEY: &str = "sceneSecondCameras";

/// One warning at a time, however often a key is pressed.
const CUT_TOAST_ID: &str = "camera-cut";

/// The waits before a ready list that failed goes out again.
const READY_RETRY_WAITS: [Duration; 2] = [Duration::from_millis(250), Duration::from_secs(1)];

/// No more of them after this long.
const READY_RETRY_LIMIT: Duration = Duration::from_secs(5);

const BACKGROUND_TOAST_ID: &str = "camera-background";
const READY_TOAST_ID: &str = "ready-cameras";

/// A cut that didn't happen.
#[derive(Debug, Clone, PartialEq)]
pub enum CutError {
    /// The backend said no, and why. Nothing changed on any output.
    Refused(CameraCutRefusal),
    Failed(RpcError),
}

/// The layouts to press beside the ready cameras in the Studio: the scene's
/// own, then the ones with two cameras.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StudioLayoutsView {
    /// The layout the scene has now or, while it shows two cameras, the one
    /// [`Studio::leave_two_cameras`] brings back.
    pub own: &'static str,
    pub own_pending: bool,
    /// As on the Scene page, for the orientation.
    pub two_cameras: Vec<PresetOptionView>,
    /// The one on now; none while it is the scene's own.
    pub on: Option<usize>,
}

/// The way back from two cameras: the layout before them, unless it would be
/// refused now, or else (after a start of the app, too) the plain one for what
/// the scene shows. `screen`: a screen or window is chosen.
fn layout_to_go_back_to(
    before: Option<&Value>,
    vertical: bool,
    shows: Option<&SceneShows>,
    screen: bool,
) -> Value {
    let shows_none = shows == Some(&SceneShows::None);
    let refused = |layout: &Value| {
        (shows_none && layout_shows_screen(layout))
            || (!screen && preset_needs_screen(layout_preset(layout)))
    };
    if let Some(before) = before.filter(|before| !refused(before)) {
        return before.clone();
    }
    let preset = match (vertical, screen && !shows_none) {
        (false, true) => "screen-camera",
        (false, false) => "camera-only",
        (true, true) => "vertical-screen-camera",
        (true, false) => "vertical-camera-only",
    };
    json!({ "layoutPreset": preset })
}

/// What a layout is called where one is picked.
fn layout_name(layout: &Value) -> &'static str {
    if text(layout, "arrangementMode") == Some("freeform") {
        inspector_copy::FREEFORM
    } else {
        layout_preset_label(text(layout, "layoutPreset").unwrap_or_default())
    }
}

/// `sources.cameras`, without blanks or repeats.
pub fn camera_ids(value: Option<&Value>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in value.and_then(Value::as_array).into_iter().flatten() {
        if let Some(id) = id.as_str().filter(|id| !id.is_empty())
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_string());
        }
    }
    ids
}

/// The saved ready list, each camera once. The name finds an identical
/// camera's blur while this one is away.
pub fn saved_ready(studio: &StudioSettings) -> Vec<SceneCamera> {
    let mut cameras: Vec<SceneCamera> = Vec::new();
    let saved = studio.get(READY_CAMERAS_KEY).and_then(Value::as_array);
    for camera in saved
        .into_iter()
        .flatten()
        .filter_map(SceneCamera::from_json)
    {
        if !cameras.iter().any(|known| known.id == camera.id) {
            cameras.push(camera);
        }
    }
    cameras
}

fn ids_of(cameras: &[SceneCamera]) -> Vec<String> {
    cameras.iter().map(|camera| camera.id.clone()).collect()
}

fn ready_json(cameras: &[SceneCamera]) -> Value {
    cameras.iter().map(SceneCamera::to_json).collect()
}

/// The name the app saved for a camera, for when it isn't connected: with the
/// main camera, on the ready list or in a scene.
pub fn saved_camera_name(
    id: &str,
    sources: &Value,
    studio: &StudioSettings,
    library: Option<&SceneLibrary>,
) -> Option<String> {
    // A main camera that went away is kept as the one that is wanted.
    let wanted = text(sources, "wantedCameraId").map(|id| SceneCamera {
        id: id.to_string(),
        name: text(sources, "wantedCameraName").map(str::to_string),
        close_up: false,
    });
    SceneCamera::of_sources(sources)
        .into_iter()
        .chain(wanted)
        .chain(saved_ready(studio))
        .find(|camera| camera.id == id && camera.name.is_some())
        .and_then(|camera| camera.name)
        .or_else(|| library.and_then(|library| ids::saved_name(library, id)))
}

/// The saved list with the main camera in it (first, when it was picked after
/// the list was made; a full list loses its last camera).
fn ready_list(saved: &[String], main: Option<&str>) -> Vec<String> {
    let mut ids = saved.to_vec();
    if let Some(main) = main
        && !ids.iter().any(|id| id == main)
    {
        ids.insert(0, main.to_string());
        ids.truncate(MAX_READY);
    }
    ids
}

/// [`ready_list`], or `None` when the main camera is the only one: the backend
/// holds that camera without a list.
pub fn list_to_send(saved: &[String], main: Option<&str>) -> Option<Vec<String>> {
    let ids = ready_list(saved, main);
    ids.iter()
        .any(|id| Some(id.as_str()) != main)
        .then_some(ids)
}

/// What the backend is told about a camera's background; `None` says nothing.
fn saved_background(
    id: &str,
    name: Option<&str>,
    devices: &[Device],
    backgrounds: Option<&Value>,
) -> Option<Value> {
    match read_camera_background(Some(id), name, devices, backgrounds) {
        ResolvedCameraBackground::Effect(background)
        | ResolvedCameraBackground::CoveredOff(background) => Some(background),
        ResolvedCameraBackground::NothingSaved => None,
    }
}

/// `cameras.ready.set`'s params: each camera with its own background, which
/// runs while the camera is only ready, so a cut never shows a raw frame.
/// Nothing is said for a camera without a saved choice, or with an Off that may
/// be an old one. The backend takes that for Off, except when the camera's id
/// has just changed: then it keeps what the camera has.
fn ready_params(
    ready: &[String],
    config: &Value,
    backgrounds: Option<&Value>,
    devices: &[Device],
    name: impl Fn(&str) -> Option<String>,
) -> Value {
    let mirror = config["layout"]["cameraMirror"] == Value::Bool(true);
    let cameras: Vec<Value> = ready
        .iter()
        .map(|id| {
            let mut camera = json!({ "cameraId": id, "mirror": mirror });
            if let Some(background) =
                saved_background(id, name(id).as_deref(), devices, backgrounds)
            {
                camera["background"] = background;
            }
            camera
        })
        .collect();
    json!({ "cameras": cameras, "video": config["video"] })
}

fn read_status(method: &'static str, answer: Value) -> Result<CamerasStatus, RpcError> {
    serde_json::from_value(answer)
        .map_err(|error| RpcError::new(method, "invalid-response", error.to_string()))
}

/// `sources.cameras` as the wire wants it: absent with one camera.
pub(super) fn name_other_cameras(sources: &mut Value, others: &[String]) {
    let Value::Object(map) = sources else {
        return;
    };
    if others.is_empty() {
        map.remove("cameras");
    } else {
        map.insert("cameras".into(), json!(others));
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|text| !text.is_empty())
}

impl Inner {
    /// `session.source.switch`'s params. A picked camera's own background goes
    /// with the pick, as saved now: the backend may not know it, and would take
    /// the one of the camera before.
    pub(super) fn source_switch_params(&self, request: &SwitchRequest) -> Value {
        let mut params = serde_json::to_value(request).unwrap_or(Value::Null);
        if SourceKind::parse(&request.kind) == Some(SourceKind::Camera)
            && let Some(id) = request.device_id.as_deref()
        {
            let background = saved_background(
                id,
                self.saved_camera_name(id).as_deref(),
                &self.sources.devices.devices,
                StudioSettings::load(self.settings.get(keys::SETTINGS)).get("cameraBackgrounds"),
            );
            params["camera"] = match background {
                Some(background) => json!({ "background": background }),
                None => json!({}),
            };
        }
        params
    }

    /// The cameras `scene` shows in `layout` beside the main one of
    /// `sources` (plan 279 M5).
    pub(super) fn other_cameras_of(
        &self,
        layout: &Value,
        sources: &Value,
        scene: Option<&Scene>,
    ) -> Vec<String> {
        // No setting is read for a layout with one camera.
        if !may_show_more_cameras(layout) {
            return Vec::new();
        }
        let ready = self.cameras_ready_now();
        let main = text(sources, "cameraId");
        let in_use = |id: &str| self.id_in_use(&ready, id).unwrap_or(id).to_string();
        let own: Vec<String> = scene
            .iter()
            .flat_map(|scene| &scene.cameras)
            .map(|camera| in_use(&camera.id))
            .collect();
        // Then the one it started with, or shows now: a cut of the main camera
        // moves no other.
        let started_with = scene.and_then(|scene| self.scenes.seconds.get(&scene.id));
        let on_stream =
            scene.is_none_or(|scene| self.scenes.on_stream.as_deref() == Some(&scene.id));
        let mut shown = camera_ids(sources.get("cameras").filter(|_| on_stream));
        let own_second = own.get(1);
        // Never beside a saved one, which is newer.
        shown.splice(0..0, started_with.filter(|_| own_second.is_none()).cloned());
        // The camera of this box has the main one's place: the box waits for
        // the main one.
        let away = own_second
            .or(shown.first())
            .filter(|id| Some(in_use(id).as_str()) == main)
            .and_then(|_| {
                let wanted = text(sources, "wantedCameraId").map(in_use);
                wanted.or_else(|| own.first().cloned())
            });
        let second = own_second
            .cloned()
            .into_iter()
            .chain(shown.iter().map(|id| in_use(id)))
            .chain(away)
            .find(|id| Some(id.as_str()) != main);
        // Its camera is the main one, and there is none to wait for: nobody else
        // takes the box of a scene that had one.
        if second.is_none()
            && (own_second.is_some() || !shown.is_empty())
            && is_two_camera_layout(layout)
        {
            return Vec::new();
        }
        let second = second.as_deref();
        other_cameras(layout, main, second, &ready, |id| self.is_plugged_in(id))
    }

    /// The camera a press of a two-camera layout puts beside the main one: the
    /// scene's own, or another ready one when that is off the ready list.
    fn second_camera_for(
        &self,
        layout: &Value,
        sources: &Value,
        scene: Option<&Scene>,
    ) -> Option<String> {
        let own = self.other_cameras_of(layout, sources, scene).pop();
        own.or_else(|| {
            let main = text(sources, "cameraId");
            let ready = self.cameras_ready_now();
            other_cameras(layout, main, None, &ready, |id| self.is_plugged_in(id)).pop()
        })
    }

    /// The second camera the scene on stream started with keeps its box while
    /// the app runs. Only a pick is saved. `vertical`: the scene's 9:16 layout
    /// counts, too.
    pub(super) fn note_second_camera(&mut self, vertical: bool) {
        let scene = self.scenes.on_stream.as_deref();
        let Some(scene) = scene
            .and_then(|id| self.stored_scene(id))
            .filter(|scene| scene.cameras.len() < 2)
        else {
            return;
        };
        let config = &self.capture.config;
        let layout = std::iter::once(&config["layout"])
            .chain(vertical.then_some(&scene.vertical))
            .find(|layout| is_two_camera_layout(layout));
        let second = layout.and_then(|layout| {
            self.other_cameras_of(layout, &config["sources"], Some(&scene))
                .pop()
        });
        // While the box waits for the main camera, the one in its place is the
        // second.
        let sources = &config["sources"];
        let wanted = text(sources, "wantedCameraId");
        let second = second.and_then(|second| {
            let waits = Some(second.as_str()) == wanted;
            let in_its_place = text(sources, "cameraId").map(str::to_string);
            if waits { in_its_place } else { Some(second) }
        });
        if let Some(second) = second
            && !self.scenes.seconds.contains_key(&scene.id)
        {
            self.scenes.seconds.insert(scene.id, second);
            self.save_second_cameras();
        }
    }

    pub(super) fn load_second_cameras(&mut self) {
        let settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        let saved = settings.get(SECOND_CAMERAS_KEY).and_then(Value::as_object);
        self.scenes.seconds = saved
            .into_iter()
            .flatten()
            .filter_map(|(scene, id)| Some((scene.clone(), id.as_str()?.to_string())))
            .filter(|(_, id)| !id.is_empty())
            .collect();
    }

    /// Writes [`SECOND_CAMERAS_KEY`] when it changed, without the scenes that
    /// are gone.
    pub(super) fn save_second_cameras(&mut self) {
        let Some(state) = &self.scenes.state else {
            return;
        };
        let scenes = &state.library.scenes;
        let known = |id: &String| scenes.iter().any(|scene| scene.id == *id);
        self.scenes.seconds.retain(|scene, _| known(scene));
        let mut settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        let next = (!self.scenes.seconds.is_empty()).then(|| json!(self.scenes.seconds));
        if settings.get(SECOND_CAMERAS_KEY) == next.as_ref() {
            return;
        }
        match next {
            Some(next) => settings.set(SECOND_CAMERAS_KEY, next),
            None => settings.remove(SECOND_CAMERAS_KEY),
        }
        self.stage_quietly(&[SettingWrite::Put {
            key: keys::SETTINGS.to_string(),
            value: settings.stored(),
        }]);
    }

    fn is_plugged_in(&self, id: &str) -> bool {
        ids::connected(&self.sources.devices.devices, id)
            .is_some_and(|device| device.status == DeviceStatus::Available)
    }

    /// The cameras only the vertical stream shows, for a session start: its
    /// one list of sources serves both streams. A Freeform program shows
    /// every camera it is given, so there the vertical stream's own request
    /// brings them a moment later.
    pub(super) fn add_vertical_cameras(
        &mut self,
        sources: &mut SourceSelection,
        program: &LayoutSettings,
        leg: &SimulcastParams,
    ) {
        let scene = self
            .scenes
            .on_stream
            .as_deref()
            .and_then(|id| self.stored_scene(id));
        let (Ok(layout), Ok(now)) = (
            serde_json::to_value(&leg.layout),
            serde_json::to_value(&*sources),
        ) else {
            return;
        };
        let others = self.other_cameras_of(&layout, &now, scene.as_ref());
        self.vertical_leg.cameras = Some(others.clone());
        if program.arrangement_mode == ArrangementMode::Freeform {
            return;
        }
        for id in others {
            if !sources.cameras.contains(&id) {
                sources.cameras.push(id);
            }
        }
        sources.cameras.truncate(MAX_OTHER_CAMERAS);
    }

    /// The id a picked camera is in use under. During a show an identical
    /// camera plugged in lists it under another one, which has none of the
    /// camera's settings and would open it a second time.
    pub(super) fn camera_id_in_use(&self, id: &str) -> String {
        let ready = self.cameras_ready_now();
        let main = text(&self.capture.config["sources"], "cameraId");
        let used: Vec<String> = main.map(str::to_string).into_iter().chain(ready).collect();
        self.id_in_use(&used, id).unwrap_or(id).to_string()
    }

    /// The app's own id for each camera the backend's answer names.
    pub(super) fn own_camera_id(&self) -> impl Fn(&str) -> Option<String> {
        let main = text(&self.capture.config["sources"], "cameraId");
        let ready = self.cameras_ready_now();
        let known: Vec<String> = main.map(str::to_string).into_iter().chain(ready).collect();
        let devices = &self.sources.devices.devices;
        move |id| ids::in_use(devices, known.iter().map(String::as_str), id).map(str::to_string)
    }

    /// The backend's scene and layout, in the app's own ids.
    pub(super) fn with_own_ids(
        &self,
        mut scene: videorc_protocol::Scene,
    ) -> videorc_protocol::Scene {
        ids::name_scene(&mut scene, self.own_camera_id());
        scene
    }

    pub(super) fn layout_with_own_ids(&self, mut layout: Value) -> Value {
        ids::name_layout(&mut layout, self.own_camera_id());
        layout
    }

    /// The held scene, once the app's own ids are in or have moved.
    pub(super) fn name_scene_again(&mut self) {
        if let Some(scene) = self.sources.scene.take() {
            self.land_scene(scene);
        }
    }

    /// The scene the backend shows now.
    pub(super) fn land_scene(&mut self, scene: videorc_protocol::Scene) {
        self.capture.sync(self.settings.get(keys::CAPTURE_CONFIG));
        let scene = self.with_own_ids(scene);
        self.sources.set_scene(scene);
    }

    /// The one of `used` that names the same camera as `id`. While nothing
    /// runs, an id that names a USB port is only itself: the ids that moved
    /// have moved ([`Studio::follow_camera_ids`]), and another camera may be in
    /// that port now.
    fn id_in_use<'a>(&self, used: &'a [String], id: &str) -> Option<&'a str> {
        let devices = &self.sources.devices.devices;
        ids::in_use(devices, used.iter().map(String::as_str), id).filter(|used| {
            *used == id || self.session.is_active() || ids::other_id(devices, id).is_some()
        })
    }

    /// The cameras kept ready now, the main one among them. Empty with fewer
    /// than two.
    pub(super) fn cameras_ready_now(&self) -> Vec<String> {
        self.cameras_ready_with(text(&self.capture.config["sources"], "cameraId"))
    }

    /// [`Self::cameras_ready_now`] with `main` as the main camera.
    pub(super) fn cameras_ready_with(&self, main: Option<&str>) -> Vec<String> {
        let settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        list_to_send(
            &ids_of(&saved_ready(&settings)),
            main.filter(|id| !id.is_empty()),
        )
        .unwrap_or_default()
    }

    /// The cameras a scene remembers one of: the ready ones, or the only one
    /// while it has a close-up. Empty when there is nothing to choose.
    pub(super) fn cameras_to_choose(&self, main: Option<&str>) -> Vec<String> {
        let ready = self.cameras_ready_with(main);
        if !ready.is_empty() {
            return ready;
        }
        main.filter(|id| self.close_up_of(id).is_some())
            .map(|id| vec![id.to_string()])
            .unwrap_or_default()
    }

    /// The streamer turned the camera off, and the picture has let it go: live,
    /// the wish is noted before the backend confirms it.
    fn camera_is_off(&self) -> bool {
        let sources = &self.capture.config["sources"];
        sources["cameraOff"] == json!(true) && self.main_camera_id().is_none()
    }

    pub(super) fn main_camera_id(&self) -> Option<&str> {
        text(&self.capture.config["sources"], "cameraId")
    }

    /// Whether the settings still name this camera, framed like this.
    pub(super) fn shows_camera(&self, camera: &SceneCamera) -> bool {
        SceneCamera::of_sources(&self.capture.config["sources"])
            .is_some_and(|shown| shown.shows_as(camera))
    }

    pub(super) fn close_up_of(&self, id: &str) -> Option<CameraCloseUp> {
        close_up::saved(
            &StudioSettings::load(self.settings.get(keys::SETTINGS)),
            &self.sources.devices.devices,
            id,
        )
    }

    /// [`saved_camera_name`] in the settings and scenes as they are now.
    pub(super) fn saved_camera_name(&self, id: &str) -> Option<String> {
        saved_camera_name(
            id,
            &self.capture.config["sources"],
            &StudioSettings::load(self.settings.get(keys::SETTINGS)),
            self.scenes.state.as_ref().map(|state| &state.library),
        )
    }
}

impl Inner {
    /// A camera as a scene remembers it.
    fn camera_by_id(&self, id: &str) -> SceneCamera {
        SceneCamera {
            id: id.to_string(),
            name: ids::connected(&self.sources.devices.devices, id)
                .map(|device| device.name.clone())
                .or_else(|| self.saved_camera_name(id)),
            close_up: false,
        }
    }

    /// The scene on stream remembers `second` beside its main camera.
    fn remember_second_camera(&mut self, second: &str, now: &str) {
        let Some(main) = SceneCamera::of_sources(&self.capture.config["sources"]) else {
            return;
        };
        let second = self.camera_by_id(second);
        let library = self
            .scenes
            .state
            .as_ref()
            .zip(self.scenes.on_stream.as_deref())
            .and_then(|(state, id)| {
                remember_second_camera(&state.library, id, &main, &second, now)
            });
        if let Some(library) = library {
            self.write_library(library, false);
            if let Some(scene) = &self.scenes.on_stream {
                self.scenes.seconds.remove(scene);
                self.save_second_cameras();
            }
        }
    }
}

impl Inner {
    /// The layout the scene on stream had before it showed two cameras; none
    /// while it shows one.
    fn layout_before_two_cameras(&self) -> Option<Value> {
        let config = &self.capture.config;
        if !is_two_camera_layout(&config["layout"]) {
            return None;
        }
        let vertical = Orientation::of_layout(&config["layout"]) == Orientation::Vertical;
        let on_stream = self.scenes.on_stream.as_deref();
        let known = on_stream.and_then(|id| {
            let before = &self.scenes.switch.before_two_cameras;
            before.get(&(id.to_string(), vertical))
        });
        let shows = on_stream
            .and_then(|id| self.stored_scene(id))
            .map(|scene| scene.shows);
        Some(layout_to_go_back_to(
            known,
            vertical,
            shows.as_ref(),
            has_screen(&config["sources"]),
        ))
    }

    /// `next` is the capture config with the camera viewers see now. The scene
    /// the app starts from is saved with it, because a start lays that one over
    /// the config. The Preview's reload saves it too, but not before a Stop, and
    /// not while the scene editor is open. A scene still going on saves itself.
    fn keep_main_camera(&mut self, next: Value, now: &str, logger: &crate::log::Logger) {
        let stored = capture_config::stored_capture_config(&next);
        let write = SettingWrite::Put {
            key: keys::CAPTURE_CONFIG.to_string(),
            value: stored.clone(),
        };
        if self.stage_writes(&[write], logger).is_err() {
            // As a confirmed live switch: this window follows what runs.
            self.capture.replace_config(next);
            return;
        }
        self.capture.set(next.clone(), Some(stored));
        // Before the scenes are read, what is saved is the last run's.
        if self.scenes.state.is_none() {
            return;
        }
        let background = self.scenes.switch.working_background.clone();
        let on_stream = self.scenes.on_stream.clone();
        self.persist_working_visual(
            &next["layout"],
            &next["sources"],
            background.as_ref(),
            on_stream.as_deref(),
            now,
            logger,
            "camera cut",
        );
    }

    /// The ready list, kept and shown at once. The caller saves and sends it:
    /// whoever reads the list and changes it does both under one lock.
    fn keep_ready_cameras(
        &mut self,
        ids: &[String],
        logger: &crate::log::Logger,
    ) -> Result<(), RpcError> {
        // With the main camera, which the switches don't name while it is
        // alone: a cut away from it would leave a list of one camera. Alone it
        // is on the list only for its close-up, or it would stay on after
        // another one is picked.
        let main = self.main_camera_id().filter(|id| !id.is_empty());
        let ids = list_to_send(ids, main).unwrap_or_else(|| {
            let close_up = ids.iter().filter(|id| self.close_up_of(id).is_some());
            close_up.cloned().collect()
        });
        let named = |id: &String| SceneCamera {
            id: id.clone(),
            name: ids::connected(&self.sources.devices.devices, id)
                .map(|device| device.name.clone())
                .or_else(|| self.saved_camera_name(id)),
            close_up: false,
        };
        let cameras: Vec<SceneCamera> = ids.iter().map(named).collect();
        let mut settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        settings.set(READY_CAMERAS_KEY, ready_json(&cameras));
        let write = SettingWrite::Put {
            key: keys::SETTINGS.to_string(),
            value: settings.stored(),
        };
        self.stage_writes(&[write], logger)
    }

    fn saved_ready_ids(&self) -> Vec<String> {
        let settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        ids_of(&saved_ready(&settings))
    }

    /// The ready list as it is now, with one camera switched; a new one goes
    /// last. `None` when it can't be: the main camera is always ready, and a
    /// full list takes no other.
    fn ready_after_switch(&self, id: &str, on: bool) -> Option<Vec<String>> {
        let main = self.main_camera_id();
        let mut ids = ready_list(&self.saved_ready_ids(), main);
        let id = self.id_in_use(&ids, id).unwrap_or(id).to_string();
        let known = ids.contains(&id);
        if on && !known {
            if ids.len() >= MAX_READY {
                return None;
            }
            ids.push(id);
        } else if !on {
            if main == Some(id.as_str()) {
                return None;
            }
            ids.retain(|ready| *ready != id);
        }
        Some(ids)
    }

    /// Up to 0.40.0 the last switch turned off left the main camera saved as a
    /// list of one, which came back with the next pick. True when it was there.
    fn drop_list_of_main_alone(&mut self, logger: &crate::log::Logger) -> bool {
        let sources = &self.capture.config["sources"];
        let alone = match self.saved_ready_ids().as_slice() {
            [id] => {
                self.close_up_of(id).is_none()
                    && ["cameraId", "wantedCameraId"]
                        .iter()
                        .any(|key| text(sources, key) == Some(id.as_str()))
            }
            _ => false,
        };
        alone && self.keep_ready_cameras(&[], logger).is_ok()
    }

    /// Every camera id the app saved, moved. The ready cameras after it;
    /// `None` when none of them had moved.
    fn move_camera_ids(
        &mut self,
        moved: &[ids::Moved],
        logger: &crate::log::Logger,
    ) -> Option<Vec<String>> {
        self.capture.sync(self.settings.get(keys::CAPTURE_CONFIG));
        for second in self.scenes.seconds.values_mut() {
            *second = ids::move_ids(&[std::mem::take(second)], moved).remove(0);
        }
        self.save_second_cameras();
        let mut writes = Vec::new();

        let mut settings = StudioSettings::load(self.settings.get(keys::SETTINGS));
        let saved = saved_ready(&settings);
        let ready = ids::move_cameras(&saved, moved);
        if ready != saved {
            settings.set(READY_CAMERAS_KEY, ready_json(&ready));
            ids::move_looks(&mut settings, &saved, moved);
            writes.push(SettingWrite::Put {
                key: keys::SETTINGS.to_string(),
                value: settings.stored(),
            });
        }

        for before in self.scenes.switch.before_two_cameras.values_mut() {
            ids::move_layout(before, moved);
        }

        let mut config = self.capture.config.clone();
        let others = camera_ids(config["sources"].get("cameras"));
        name_other_cameras(&mut config["sources"], &ids::move_ids(&others, moved));
        ids::move_layout(&mut config["layout"], moved);
        if let Some(id) = text(&config["sources"], close_up::SOURCE_KEY).map(str::to_string) {
            let id = ids::move_ids(&[id], moved).remove(0);
            config["sources"][close_up::SOURCE_KEY] = json!(id);
        }
        let config_moved = config != self.capture.config;
        let stored = capture_config::stored_capture_config(&config);
        if config_moved {
            writes.push(SettingWrite::Put {
                key: keys::CAPTURE_CONFIG.to_string(),
                value: stored.clone(),
            });
        }

        let library = self.scenes.state.as_ref().and_then(|state| {
            let mut library = state.library.clone();
            ids::move_library(&mut library, moved);
            (library != state.library).then_some(library)
        });

        if writes.is_empty() && library.is_none() {
            return None;
        }
        if !writes.is_empty() && self.stage_writes(&writes, logger).is_err() {
            return None;
        }
        if config_moved {
            self.capture.set(config, Some(stored));
        }
        if let Some(library) = library {
            self.write_library(library, true);
        }
        self.name_scene_again();
        Some(self.cameras_to_choose(self.main_camera_id()))
    }
}

/// The cameras that run in `now` and didn't in `before`.
fn began_to_run(before: Option<&CamerasStatus>, now: &CamerasStatus) -> Vec<String> {
    let running = |status: &CamerasStatus, id: &str| {
        status
            .cameras
            .iter()
            .any(|camera| camera.camera_id == id && camera.state == State::Running)
    };
    now.cameras
        .iter()
        .map(|camera| &camera.camera_id)
        .filter(|id| running(now, id) && !before.is_some_and(|before| running(before, id)))
        .cloned()
        .collect()
}

/// The ready cameras that Freeform's Add camera offers for the capture
/// config; none outside Freeform.
pub fn cameras_to_add(config: &Value, ready: &[String]) -> Vec<String> {
    ready
        .iter()
        .filter(|id| canvas_with_camera(config, None, id).is_some())
        .cloned()
        .collect()
}

/// Whom a two-camera scene can show beside the main camera, and which one it
/// shows, plugged in or not; empty when that one is off the ready list. Nothing
/// to choose without another one.
pub fn second_camera_choices(config: &Value, ready: &[String]) -> Option<(Vec<String>, String)> {
    if !is_two_camera_layout(&config["layout"]) {
        return None;
    }
    let main = text(&config["sources"], "cameraId");
    let shown = config["sources"]["cameras"][0].as_str();
    let shown = shown.unwrap_or_default().to_string();
    let choices: Vec<String> = ready
        .iter()
        .filter(|id| Some(id.as_str()) != main)
        .cloned()
        .collect();
    let another = choices.iter().any(|id| *id != shown);
    another.then_some((choices, shown))
}

/// The Freeform layout with a box for `camera_id`; `None` when it has one, is
/// the main camera, or the layout isn't Freeform.
fn canvas_with_camera(
    config: &Value,
    scene: Option<&videorc_protocol::Scene>,
    camera_id: &str,
) -> Option<Value> {
    let mut layout = config["layout"].clone();
    let id = other_camera_source_id(camera_id);
    if text(&layout, "arrangementMode") != Some("freeform")
        || text(&config["sources"], "cameraId") == Some(camera_id)
        || layout["sourceTransformOverrides"].get(&id).is_some()
    {
        return None;
    }
    let side = |key: &str, fallback: f64| config["video"][key].as_f64().unwrap_or(fallback);
    let boxes: Vec<StageRect> = scene
        .into_iter()
        .flat_map(|scene| &scene.sources)
        .filter(|source| source.kind == SceneSourceKind::Camera)
        .map(|source| StageRect::of(&source.transform))
        .collect();
    let place = free_corner(
        &PresetCameraLayout::of(&layout),
        side("width", 1920.0),
        side("height", 1080.0),
        &boxes,
    );
    let mut overrides = layout["sourceTransformOverrides"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    overrides.insert(
        id,
        json!({ "x": place.x, "y": place.y, "width": place.width, "height": place.height }),
    );
    layout["sourceTransformOverrides"] = Value::Object(overrides);
    // Its own shape from the start, so a change to the main camera's shape
    // doesn't change this one too.
    let own = [
        "cameraShape",
        "cameraCornerRadiusPct",
        "cameraAspect",
        "cameraFit",
    ]
    .into_iter()
    .filter_map(|key| Some((key.to_string(), layout.get(key)?.clone())))
    .collect();
    let options = patch_for_camera(&layout, camera_id, own);
    layout.as_object_mut()?.extend(options);
    Some(layout)
}

fn canvas_without_camera(config: &Value, camera_id: &str) -> Option<Value> {
    let mut layout = config["layout"].clone();
    layout
        .get_mut("sourceTransformOverrides")?
        .as_object_mut()?
        .remove(&other_camera_source_id(camera_id))?;
    if let Some(Value::Object(options)) = layout.get_mut(CAMERA_OPTIONS_KEY) {
        options.remove(camera_id);
    }
    Some(layout)
}

/// The corner whose camera box covers the least of `taken`, the first of
/// them. A main camera over the whole canvas is under each corner, so the
/// cameras added before it still count.
fn free_corner(
    camera: &PresetCameraLayout,
    width: f64,
    height: f64,
    taken: &[StageRect],
) -> StageRect {
    let shared = |a: &StageRect, b: &StageRect| {
        let across = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
        let down = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
        across.max(0.0) * down.max(0.0)
    };
    let corners = [
        CameraCorner::BottomRight,
        CameraCorner::BottomLeft,
        CameraCorner::TopRight,
        CameraCorner::TopLeft,
    ]
    .map(|corner| preset_camera_corner_rect(camera, corner, width, height));
    let covered = corners.map(|corner| {
        taken
            .iter()
            .map(|other| shared(&corner, other))
            .sum::<f64>()
    });
    let least = covered.into_iter().fold(f64::INFINITY, f64::min);
    // Sums of the same boxes may differ in the last digits.
    let index = covered.iter().position(|area| *area <= least + 1e-6);
    corners[index.unwrap_or(0)]
}

/// The scene's sources with each camera's own name when it shows more than
/// one: the backend calls every camera "Camera", as a scene with one still does.
pub fn sources_with_camera_names<'a>(
    scene_sources: &'a [SceneSource],
    sources: &Value,
    studio: &StudioSettings,
    devices: &[Device],
) -> Cow<'a, [SceneSource]> {
    let camera = |source: &&SceneSource| source.kind == SceneSourceKind::Camera;
    if scene_sources.iter().filter(camera).count() < 2 {
        return Cow::Borrowed(scene_sources);
    }
    let mut named = scene_sources.to_vec();
    for source in named
        .iter_mut()
        .filter(|source| source.kind == SceneSourceKind::Camera)
    {
        let own = source.device_id.as_deref().and_then(|id| {
            ids::connected(devices, id)
                .map(|device| device.name.clone())
                .or_else(|| saved_camera_name(id, sources, studio, None))
        });
        if let Some(own) = own {
            source.name = own;
        }
    }
    Cow::Owned(named)
}

impl<B: StudioBackend> Studio<B> {
    pub async fn cameras_status(&self) -> Result<CamerasStatus, RpcError> {
        let answer = self
            .backend()
            .scene_request(STATUS_METHOD, json!({}))
            .await?;
        read_status(STATUS_METHOD, answer).map(|status| self.status_with_own_ids(status))
    }

    /// How many cameras can have a background effect, while `camera_id` can't
    /// be given one; none when it can, or when the backend doesn't say.
    pub(super) async fn background_limit(&self, camera_id: &str) -> Option<u32> {
        let status = self.cameras_status().await.ok()?;
        let mut cameras = status.cameras.into_iter();
        cameras
            .find(|camera| camera.camera_id == camera_id)?
            .background_limit
    }

    /// The backend's camera status, in the app's own ids. It answers in the
    /// ids of the ready list, but it may not have the newest one yet, and with
    /// one camera there is none.
    pub fn status_with_own_ids(&self, mut status: CamerasStatus) -> CamerasStatus {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        ids::name_status(&mut status, inner.own_camera_id());
        status
    }

    /// The ready list, saved and sent. The save comes first: a backend that
    /// is away gets the list when it is back ([`Self::send_ready_cameras`]).
    pub async fn set_ready_cameras(&self, ids: &[String]) -> Result<CamerasStatus, RpcError> {
        let kept = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.keep_ready_cameras(ids, &self.config.logger)
        };
        self.send_kept_ready_cameras(kept).await
    }

    /// Saves and sends the list [`Inner::keep_ready_cameras`] kept.
    async fn send_kept_ready_cameras(
        &self,
        kept: Result<(), RpcError>,
    ) -> Result<CamerasStatus, RpcError> {
        let saved = match kept {
            Ok(()) => {
                self.publish();
                self.flush_settings().await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = saved
            && !super::settings_write_kept(&error)
        {
            return Err(error);
        }
        self.request_ready_cameras_again().await
    }

    /// A camera's switch in Ready cameras, or its Try again. The list changes
    /// here and now, from what it is and not from what the switches show: they
    /// follow the backend, so a quick second press would bring back what the
    /// first one changed. The future saves and sends it.
    pub fn switch_ready_camera(
        self: &Arc<Self>,
        camera_id: &str,
        on: bool,
    ) -> impl Future<Output = ()> + Send + use<B> {
        let kept = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner
                .ready_after_switch(camera_id, on)
                .map(|ids| inner.keep_ready_cameras(&ids, &self.config.logger))
        };
        let studio = self.clone();
        async move {
            if let Some(kept) = kept {
                studio.send_ready_change(kept).await;
            }
        }
    }

    /// The streamer's own change of the list. One that the backend never took
    /// is said, or the switch would say ready for a camera that isn't.
    async fn send_ready_change(&self, kept: Result<(), RpcError>) {
        let Err(error) = self.send_kept_ready_cameras(kept).await else {
            return;
        };
        self.config.logger.warn(format!(
            "Studio: the ready cameras weren't changed: {} ({})",
            error.message, error.code
        ));
        // A backend that is away gets the list when it is back.
        if matches!(self.lock().connection, super::Connection::Connected { .. }) {
            self.post(vec![NoticeCommand::Show(
                ToastRequest::error(copy::COULDNT_CHANGE_READY)
                    .id(READY_TOAST_ID)
                    .description(super::live_sources::copy::TRY_AGAIN)
                    .finish(),
            )]);
        }
    }

    /// The saved list again: for a backend that has just started, and after a
    /// background changed, which a camera that is only ready hears of nowhere
    /// else. Nothing with one camera and no close-up.
    pub(super) async fn send_ready_cameras(&self) -> Result<(), RpcError> {
        let (dropped, nothing) = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let dropped = inner.drop_list_of_main_alone(&self.config.logger);
            let ready = inner.cameras_to_choose(inner.main_camera_id());
            (dropped, ready.is_empty())
        };
        if dropped {
            self.publish();
            // Kept for the next save when this one fails.
            let _ = self.flush_settings().await;
        }
        if nothing {
            return Ok(());
        }
        self.request_ready_cameras_again().await.map(|_| ())
    }

    /// The list as it is saved. One that fails goes out again before it is
    /// given up; a backend that is away gets it when it is back.
    async fn request_ready_cameras_again(&self) -> Result<CamerasStatus, RpcError> {
        let mut waits = READY_RETRY_WAITS.iter();
        let began = tokio::time::Instant::now();
        loop {
            let connected = matches!(self.lock().connection, super::Connection::Connected { .. });
            let error = match self.request_ready_cameras().await {
                Ok(status) => return Ok(status),
                Err(error) => error,
            };
            self.config.logger.warn(format!(
                "Studio: the ready cameras weren't sent: {} ({})",
                error.message, error.code
            ));
            // A backend that lets a request time out won't answer the next one:
            // better to say so now.
            let again = connected && began.elapsed() < READY_RETRY_LIMIT;
            match waits.next().filter(|_| again) {
                Some(wait) => tokio::time::sleep(*wait).await,
                None => return Err(error),
            }
        }
    }

    /// The backend didn't hear a camera's new background, so the camera goes
    /// on with the one before.
    pub(super) fn say_background_not_changed(&self, camera_id: &str, background: &Value) {
        let name = {
            let inner = self.lock();
            ids::connected(&inner.sources.devices.devices, camera_id)
                .map(|device| device.name.clone())
                .or_else(|| inner.saved_camera_name(camera_id))
        };
        let detail = if is_effect(Some(background)) {
            copy::ROOM_MAY_SHOW
        } else {
            super::live_sources::copy::TRY_AGAIN
        };
        self.post(vec![NoticeCommand::Show(
            ToastRequest::error(copy::couldnt_change_background(name.as_deref()))
                .id(BACKGROUND_TOAST_ID)
                .description(detail)
                .finish(),
        )]);
    }

    /// The saved ids move to the ones the cameras are listed under, once an
    /// identical camera was plugged in or out ([`ids`]). The backend hears the
    /// ready list again, so its status names the same cameras the app does; it
    /// reopens none. `allowed` is asked under the lock: nothing may run.
    pub(super) async fn follow_camera_ids(&self, allowed: impl FnOnce(&Inner) -> bool) {
        let ready = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            if !allowed(inner) {
                return;
            }
            let moved = ids::moved_cameras(&inner.sources.devices.devices, |id| {
                inner.saved_camera_name(id)
            });
            if moved.is_empty() {
                return;
            }
            let Some(ready) = inner.move_camera_ids(&moved, &self.config.logger) else {
                return;
            };
            ready
        };
        self.publish();
        if let Err(error) = self.flush_settings().await
            && !super::settings_write_kept(&error)
        {
            self.config.logger.warn(format!(
                "Studio: the cameras' new ids were not saved: {}",
                error.message
            ));
        }
        if ready.is_empty() {
            return;
        }
        if let Err(error) = self.request_ready_cameras().await {
            self.config.logger.warn(format!(
                "Studio: the ready cameras weren't sent under their new ids: {} ({})",
                error.message, error.code
            ));
        }
    }

    /// The camera was turned off or on again: the ready ones close or open with
    /// it.
    pub(super) async fn follow_camera_off(&self) {
        let changed = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.camera_is_off() != inner.ready_cameras_off
        };
        if changed {
            let _ = self.send_ready_cameras().await;
        }
    }

    /// Sends the ready list as it is saved now. One at a time: an older list
    /// never arrives after a newer one.
    async fn request_ready_cameras(&self) -> Result<CamerasStatus, RpcError> {
        let _in_order = self.ready_list_lock.lock().await;
        let params = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let settings = StudioSettings::load(inner.settings.get(keys::SETTINGS));
            // One camera without a close-up goes out as no list: the backend
            // holds it while it is in use, and would keep it open after that.
            let devices = &inner.sources.devices.devices;
            let mut params = ready_params(
                &inner.cameras_to_choose(inner.main_camera_id()),
                &inner.capture.config,
                settings.get("cameraBackgrounds"),
                devices,
                |id| inner.saved_camera_name(id),
            );
            sync::put_on_ready(&mut params, &settings, devices);
            if inner.camera_is_off() {
                params["cameraOff"] = json!(true);
            }
            params
        };
        let camera_off = params["cameraOff"] == json!(true);
        let microphone_move = sync::microphone_sent(&params);
        let answer = self
            .backend()
            .scene_request(SET_READY_METHOD, params)
            .await?;
        let commands = {
            let mut inner = self.lock();
            inner.ready_cameras_off = camera_off;
            let facts = inner.clips_facts(false, false);
            inner.clips.ring.note_camera_clock(microphone_move, &facts)
        };
        self.schedule_clips(commands);
        read_status(SET_READY_METHOD, answer)
    }

    /// Cuts to a ready camera, whole or in its close-up. The backend cuts
    /// first; then the Studio's camera follows, because the next scene or
    /// layout it sends must name the camera that was cut to, or it would
    /// switch back.
    pub async fn cut_to_camera(&self, camera_id: &str, close_up: bool) -> Result<(), CutError> {
        // Quick cuts land in the order they were pressed. The save is not
        // waited for in here, so it never holds up the next cut.
        let in_order = self.camera_cut_lock.lock().await;
        let framing = self.lock().close_up_of(camera_id).filter(|_| close_up);
        let mut params = json!({ "cameraId": camera_id });
        if let Some(framing) = framing {
            params["closeUp"] = json!(framing);
        }
        let answer = self
            .backend()
            .scene_request(CUT_METHOD, params)
            .await
            .map_err(|error| match CameraCutRefusal::from_code(&error.code) {
                Some(refusal) => CutError::Refused(refusal),
                None => CutError::Failed(error),
            })?;
        let result: CameraCutResult = serde_json::from_value(answer).map_err(|error| {
            CutError::Failed(RpcError::new(
                CUT_METHOD,
                "invalid-response",
                error.to_string(),
            ))
        })?;
        // The cut is on every output now, saved or not.
        self.keep_cut_camera(camera_id, framing.is_some(), &result);
        drop(in_order);
        self.publish();
        if let Err(error) = self.flush_settings().await
            && !super::settings_write_kept(&error)
        {
            self.config.logger.warn(format!(
                "Studio: the camera of a cut wasn't saved: {} ({})",
                error.message, error.code
            ));
        }
        Ok(())
    }

    /// A click or a key: the cut, and one warning when it can't happen. A cut
    /// that worked says nothing, because the Preview shows it.
    pub async fn press_camera_cut(
        self: &Arc<Self>,
        camera: &CameraEntry,
        close_up: bool,
        all: &[CameraEntry],
    ) {
        if self.refuse_fixed_picture() {
            return;
        }
        self.cut_or_warn(camera, close_up, all).await;
    }

    /// Whether the cut was made.
    async fn cut_or_warn(
        self: &Arc<Self>,
        camera: &CameraEntry,
        close_up: bool,
        all: &[CameraEntry],
    ) -> bool {
        let warning = match self.cut_to_camera(&camera.id, close_up).await {
            Ok(()) => return true,
            Err(CutError::Refused(refusal)) => cut_refusal(refusal, camera, all),
            // The recording began between the press and the cut.
            Err(CutError::Failed(error)) if error.code == SCENE_CHANGE_REFUSED_CODE => {
                self.post(vec![scene_notice()]);
                return false;
            }
            Err(CutError::Failed(error)) => {
                self.config.logger.warn(format!(
                    "Studio: a cut failed: {} ({})",
                    error.message, error.code
                ));
                let name = if close_up {
                    copy::close_up_name(&camera.name)
                } else {
                    camera.name.clone()
                };
                CutRefusal {
                    title: copy::couldnt_cut(&name),
                    detail: Some(super::live_sources::copy::TRY_AGAIN.to_string()),
                }
            }
        };
        let mut toast = ToastRequest::warning(warning.title).id(CUT_TOAST_ID);
        if let Some(detail) = warning.detail {
            toast = toast.description(detail);
        }
        // The answer to a press: a toast, not an entry behind the bell.
        self.post_press_answers(vec![NoticeCommand::Show(toast.finish())]);
        false
    }

    /// Adds a close-up to a camera, changes it, or (`None`) takes it away.
    /// Viewers who see it follow at once, with a cut to what it is now. A
    /// camera with a close-up is kept ready, also when it is the only one.
    pub async fn set_close_up(self: &Arc<Self>, camera: &CameraEntry, next: Option<CameraCloseUp>) {
        let shows = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            SceneCamera::of_sources(&inner.capture.config["sources"])
                .is_some_and(|main| main.id == camera.id && main.close_up)
        };
        // What viewers see can't change now, so neither does what is saved.
        if shows && self.refuse_fixed_picture() {
            return;
        }
        let devices = self.lock().sources.devices.devices.clone();
        let saved = self
            .update_studio_settings(|settings| {
                close_up::save(settings, &devices, &camera.id, next);
            })
            .await;
        if let Err(error) = saved
            && !super::settings_write_kept(&error)
        {
            self.config.logger.warn(format!(
                "Studio: a close-up wasn't saved: {} ({})",
                error.message, error.code
            ));
            return;
        }
        if next.is_some() && !camera.ready {
            self.switch_ready_camera(&camera.id, true).await;
        }
        if shows
            && !self
                .cut_or_warn(camera, next.is_some(), std::slice::from_ref(camera))
                .await
            && next.is_none()
        {
            self.name_whole_camera(&camera.id);
            self.publish();
            let _ = self.flush_settings().await;
        }
        if next.is_none() {
            // The list held it for its close-up: nobody would find the switch
            // of a camera that is alone again.
            let kept = {
                let mut inner = self.lock();
                let others = |id: &str| id != camera.id;
                let saved = inner.saved_ready_ids();
                let alone = !saved.is_empty()
                    && !saved.iter().any(|id| others(id))
                    && !inner.main_camera_id().is_some_and(others);
                alone.then(|| inner.keep_ready_cameras(&[], &self.config.logger))
            };
            if let Some(kept) = kept {
                self.send_ready_change(kept).await;
            }
        }
    }

    /// A close-up that is gone is chosen no more, also when the cut out of it
    /// was refused: the next one would be on stream by itself.
    fn name_whole_camera(&self, camera_id: &str) {
        let mut guard = self.lock();
        let inner = &mut *guard;
        // The settings may have changed while the cut was refused.
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let mut next = inner.capture.config.clone();
        if let Value::Object(sources) = &mut next["sources"] {
            close_up::choose(sources, camera_id, false);
        }
        inner.keep_main_camera(next, &(self.config.clock)(), &self.config.logger);
    }

    /// A camera picked in Sources or the Studio, once it is the camera: the
    /// scene it was picked in remembers it, and it joins the ready list, or a
    /// cut away from it would close it. Nothing with one camera, as always.
    pub(super) async fn camera_was_picked(
        &self,
        picked: SceneCamera,
        scene: Option<String>,
        previous: Option<SceneCamera>,
    ) {
        let kept = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            // A pick made while a scene was going on is that scene's.
            let shown = inner.scene_shown().or(inner.scenes.on_stream.clone());
            let scene = scene.or(shown.clone());
            // A cut or another pick in the same scene since then is newer. A
            // scene that went on since then has its own camera.
            let newer = !inner.shows_camera(&picked) && shown == scene;
            if let Some(scene) = scene.filter(|_| !newer) {
                let now = (self.config.clock)();
                inner.remember_scene_camera(&scene, previous.as_ref(), &picked, &now);
            }
            let ready = inner.cameras_to_choose(Some(&picked.id));
            (!ready.is_empty() && ready != inner.saved_ready_ids())
                .then(|| inner.keep_ready_cameras(&ready, &self.config.logger))
        };
        self.publish();
        let Some(kept) = kept else {
            return;
        };
        if let Err(error) = self.send_kept_ready_cameras(kept).await {
            self.config.logger.warn(format!(
                "Studio: the picked camera didn't join the ready ones: {} ({})",
                error.message, error.code
            ));
        }
    }

    /// The backend's camera status moved from `before` to `now`: the scene is
    /// sent again when a camera it shows has just begun to run, because the
    /// backend leaves out a box without a picture, or when the scene's other
    /// cameras changed with the ready list or the main camera.
    pub async fn cameras_changed(
        self: &Arc<Self>,
        before: Option<&CamerasStatus>,
        now: &CamerasStatus,
    ) {
        let began = began_to_run(before, now);
        // Nobody asked for this one, so a recording that keeps its picture is
        // left alone without a word, and the scene goes out once it has ended.
        let waited = self.picture_is_fixed();
        if waited && !self.wait_for_a_free_picture().await {
            return;
        }
        // The layout read below is the last one that landed.
        self.wait_for_layout_proof().await;
        let again = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let armed = capture_config::simulcast_armed(&inner.capture.config);
            inner.note_second_camera(armed);
            let config = &inner.capture.config;
            let scene = inner
                .scenes
                .on_stream
                .as_deref()
                .and_then(|id| inner.stored_scene(id));
            let shown =
                inner.other_cameras_of(&config["layout"], &config["sources"], scene.as_ref());
            let vertical = scene
                .as_ref()
                .filter(|_| armed)
                .map(|scene| {
                    inner.other_cameras_of(&scene.vertical, &config["sources"], Some(scene))
                })
                .unwrap_or_default();
            let named = camera_ids(config["sources"].get("cameras"));
            let connected = matches!(inner.connection, super::Connection::Connected { .. });
            let again = (waited && !shown.is_empty())
                || named != shown
                // The 9:16 stream still shows one that left the ready list.
                || (armed
                    && scene.is_some()
                    && inner.session.is_active()
                    && (inner.vertical_leg.cameras.as_ref()).is_some_and(|sent| *sent != vertical))
                || shown.iter().chain(&vertical).any(|id| began.contains(id));
            (connected && again).then(|| config["layout"].clone())
        };
        self.flush_scene_writes().await;
        if let Some(layout) = again {
            self.send_scene_again(layout).await;
        }
    }

    /// Until no recording keeps the picture it started with. False when
    /// another change of the cameras waits already.
    async fn wait_for_a_free_picture(&self) -> bool {
        if std::mem::replace(&mut self.lock().scenes.switch.cameras_wait, true) {
            return false;
        }
        let mut snapshots = self.watch();
        while self.picture_is_fixed() && snapshots.changed().await.is_ok() {}
        self.lock().scenes.switch.cameras_wait = false;
        true
    }

    /// The scene on stream as it is, with the cameras it shows now.
    async fn send_scene_again(self: &Arc<Self>, layout: Value) -> bool {
        self.request_layout_transaction(
            layout,
            TransactionOptions {
                quiet: true,
                ..TransactionOptions::default()
            },
        )
        .await
    }

    /// Dual split or Picture in picture for the scene on stream (plan 279
    /// M5). The scene remembers the camera beside the main one from here on.
    pub async fn show_two_cameras(self: &Arc<Self>, preset: &str) -> bool {
        if self.refuse_fixed_picture() {
            return false;
        }
        {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            let scene = inner
                .scenes
                .on_stream
                .as_deref()
                .and_then(|id| inner.stored_scene(id));
            let sources = inner.capture.config["sources"].clone();
            let now = &inner.capture.config["layout"];
            if let Some(id) = &inner.scenes.on_stream
                && !is_two_camera_layout(now)
            {
                let before = &mut inner.scenes.switch.before_two_cameras;
                let vertical = Orientation::of_layout(now) == Orientation::Vertical;
                before.insert((id.clone(), vertical), now.clone());
            }
            let layout = json!({ "layoutPreset": preset });
            let second = inner.second_camera_for(&layout, &sources, scene.as_ref());
            // The scene's own main camera, away while another has its place, is
            // not saved as its second one.
            let first = scene.as_ref().and_then(|scene| scene.cameras.first());
            let main = [
                text(&sources, "wantedCameraId"),
                first.map(|camera| camera.id.as_str()),
            ];
            if let Some(second) = second.filter(|id| !main.contains(&Some(id.as_str()))) {
                inner.remember_second_camera(&second, &(self.config.clock)());
            }
        }
        self.apply_layout_preset(preset).await
    }

    /// Back to the layout the scene had before it showed two cameras: a
    /// Freeform canvas as it was, any other layout as when it is picked.
    pub async fn leave_two_cameras(self: &Arc<Self>) -> bool {
        let before = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.layout_before_two_cameras()
        };
        let Some(before) = before else {
            return false;
        };
        let mut patch = Map::new();
        let mut keep = |keys: &[&str]| {
            for key in keys {
                if let Some(value) = before.get(*key) {
                    patch.insert((*key).into(), value.clone());
                }
            }
        };
        keep(&["layoutPreset"]);
        if text(&before, "arrangementMode") == Some("freeform") {
            keep(&["arrangementMode", "cameraShape", "cameraAspect"]);
            // What the canvas had none of isn't left over from the two cameras.
            for key in ["sourceTransformOverrides", CAMERA_OPTIONS_KEY] {
                let own = before.get(key).filter(|value| value.is_object());
                patch.insert(key.into(), own.cloned().unwrap_or_else(|| json!({})));
            }
        }
        self.apply_camera_preset(patch, false).await
    }

    /// The layouts to press beside the ready cameras in the Studio, for the
    /// scene on stream.
    pub fn studio_layouts(&self) -> StudioLayoutsView {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        let config = &inner.capture.config;
        let pending = inner.scenes.switch.pending_layout.as_ref();
        let view = layout_section_view(&LayoutInput {
            layout: &config["layout"],
            sources: &config["sources"],
            session_active: inner.session.is_active(),
            stage_busy: false,
            has_scene: inner.scenes.on_stream.is_some(),
            pending: pending.map(|target| (target.preset.as_str(), target.freeform)),
            animate: false,
            on_stream_shows_no_screen: false,
        });
        let before = inner.layout_before_two_cameras();
        // A switch to another scene is that scene's.
        let on_its_way = pending.filter(|_| {
            let scene = &inner.scenes.switch.pending_id;
            scene.is_none() || *scene == inner.scenes.on_stream
        });
        StudioLayoutsView {
            own: layout_name(before.as_ref().unwrap_or(&config["layout"])),
            own_pending: before
                .as_ref()
                .is_some_and(|before| on_its_way == Some(&LayoutTarget::of(before))),
            two_cameras: view.two_cameras,
            on: view.two_cameras_index,
        }
    }

    /// Which ready camera stands beside the main one in the scene on stream.
    pub async fn choose_second_camera(self: &Arc<Self>, camera_id: &str) -> bool {
        self.wait_for_layout_proof().await;
        if self.refuse_fixed_picture() {
            return false;
        }
        let layout = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            inner.remember_second_camera(camera_id, &(self.config.clock)());
            inner.capture.config["layout"].clone()
        };
        self.send_scene_again(layout).await
    }

    /// Freeform's Add camera (plan 279 M6): another ready camera on the
    /// canvas, in a corner no camera is in.
    pub async fn add_camera_to_canvas(self: &Arc<Self>, camera_id: &str) -> bool {
        self.edit_canvas(|config, scene| canvas_with_camera(config, scene, camera_id))
            .await
    }

    /// Takes a camera that was added off the canvas. The main camera stays.
    pub async fn remove_camera_from_canvas(self: &Arc<Self>, camera_id: &str) -> bool {
        self.edit_canvas(|config, _| canvas_without_camera(config, camera_id))
            .await
    }

    async fn edit_canvas(
        self: &Arc<Self>,
        edit: impl FnOnce(&Value, Option<&videorc_protocol::Scene>) -> Option<Value>,
    ) -> bool {
        self.wait_for_layout_proof().await;
        if self.refuse_fixed_picture() {
            return false;
        }
        let layout = {
            let mut guard = self.lock();
            let inner = &mut *guard;
            inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
            edit(&inner.capture.config, inner.sources.scene.as_ref())
        };
        match layout {
            Some(layout) => self.send_scene_again(layout).await,
            None => false,
        }
    }

    /// `camera_id` is the app's own id: the answer has the one the camera runs
    /// under.
    fn keep_cut_camera(&self, camera_id: &str, close_up: bool, cut: &CameraCutResult) {
        let now = (self.config.clock)();
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.capture.sync(inner.settings.get(keys::CAPTURE_CONFIG));
        // The app's ids may have moved while the cut was on its way.
        let own = inner.own_camera_id()(camera_id);
        let camera_id = own.as_deref().unwrap_or(camera_id);
        let previous = inner.camera_shown_before(cut.scene_revision);
        let mut next = inner.capture.config.clone();
        let camera = |sources: &Value| SceneCamera {
            id: camera_id.to_string(),
            name: SceneCamera::of_sources(sources).and_then(|camera| camera.name),
            close_up,
        };
        // A scene or layout committed after the cut already named the camera
        // the settings go on with. The scene of the cut still remembers it.
        if inner.scenes.switch.committed_revision() > cut.scene_revision {
            let camera = SceneCamera {
                close_up,
                ..inner.camera_by_id(camera_id)
            };
            inner.remember_cut(cut.scene_revision, camera, previous, &now);
            return;
        }
        if next["sources"]["cameraId"] == camera_id
            && close_up::is_chosen(&next["sources"]) == close_up
        {
            // The settings may lag behind a scene that is going on: that one
            // named another camera.
            let camera = camera(&next["sources"]);
            inner.scenes.switch.last_cut = Some(LastCut {
                revision: cut.scene_revision,
                camera: camera.clone(),
            });
            inner.remember_cut(cut.scene_revision, camera, previous, &now);
            return;
        }
        let picked = build_camera_sources(
            &next["sources"],
            &camera_picker_devices(&inner.sources.devices.devices),
            Some(camera_id),
        );
        next["sources"] = merge_source_kind(&next["sources"], &picked, SourceKind::Camera);
        ids::name_selection(&mut next["sources"], &inner.sources.devices.devices);
        // It may have left the list since: its blur may be found by name only.
        if next["sources"]["cameraName"].is_null()
            && let Some(name) = inner.saved_camera_name(camera_id)
        {
            next["sources"]["cameraName"] = json!(name);
        }
        if let Value::Object(sources) = &mut next["sources"] {
            close_up::choose(sources, camera_id, close_up);
        }
        let camera = camera(&next["sources"]);
        inner.scenes.switch.last_cut = Some(LastCut {
            revision: cut.scene_revision,
            camera: camera.clone(),
        });
        inner.keep_main_camera(next, &now, &self.config.logger);
        inner.remember_cut(cut.scene_revision, camera, previous, &now);
    }
}

#[cfg(test)]
#[path = "cameras_tests.rs"]
mod tests;

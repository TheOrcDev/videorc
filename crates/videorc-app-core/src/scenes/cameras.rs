//! Plan 279 (Q490): each scene remembers its camera.
//!
//! It works only while there is something to cut between: two or more ready
//! cameras, or one with a close-up (M11), which a scene remembers with its
//! camera. With one camera alone the Studio keeps plan 231 D9: every scene
//! shows the camera in Sources, and nothing here is read or written.
//!
//! A cut, or a camera picked in Sources, is remembered by the scene on
//! stream. The other scenes keep what they showed: the first time, the camera
//! from before the change is kept as the one for scenes without their own
//! ([`SceneLibrary::camera`]), so a scene saved before this never changes.

use serde_json::{Map, Value, json};
use videorc_protocol::cameras::{MAX_OTHER_CAMERAS, other_camera_source_id};
use videorc_protocol::{Device, DeviceStatus};

use super::model::camera_alternate_id_matches;
use super::v2::{Scene, SceneLibrary};
use crate::cameras::close_up;
use crate::cameras::ids::{connected, in_use};
use crate::studio::capture_config::TWO_CAMERA_LAYOUT_PRESETS;
use crate::studio::js_value::{get, string};

/// A camera as a scene remembers it. The name is for words while the camera
/// is away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneCamera {
    pub id: String,
    pub name: Option<String>,
    /// In its close-up (plan 279 M11).
    pub close_up: bool,
}

impl SceneCamera {
    /// The camera in use in a source selection, `None` when it is off or was
    /// never picked.
    pub fn of_sources(sources: &Value) -> Option<Self> {
        let text = |key: &str| string(get(Some(sources), key)).filter(|text| !text.is_empty());
        Some(Self {
            id: text("cameraId")?.to_string(),
            name: text("cameraName").map(str::to_string),
            close_up: close_up::is_chosen(sources),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("id".into(), json!(self.id));
        if let Some(name) = &self.name {
            out.insert("name".into(), json!(name));
        }
        if self.close_up {
            out.insert("closeUp".into(), json!(true));
        }
        Value::Object(out)
    }

    /// The same camera, framed the same.
    pub fn shows_as(&self, other: &Self) -> bool {
        self.id == other.id && self.close_up == other.close_up
    }

    /// `None` for anything that isn't a camera: a scene is never lost over it.
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| string(value.get(key)).filter(|text| !text.is_empty());
        Some(Self {
            id: text("id")?.to_string(),
            name: text("name").map(str::to_string),
            close_up: value.get("closeUp") == Some(&Value::Bool(true)),
        })
    }
}

/// A scene's stored cameras, the main one first.
pub fn normalize_scene_cameras(raw: Option<&Value>) -> Vec<SceneCamera> {
    let mut cameras: Vec<SceneCamera> = Vec::new();
    for camera in raw
        .and_then(Value::as_array)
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

/// The camera part of a selection naming `camera`: a pick, so an earlier Off
/// or a stand-in's wish ends.
pub fn name_camera(sources: &mut Map<String, Value>, camera: &SceneCamera) {
    sources.insert("cameraId".into(), json!(camera.id));
    match &camera.name {
        Some(name) => sources.insert("cameraName".into(), json!(name)),
        None => sources.remove("cameraName"),
    };
    close_up::choose(sources, &camera.id, camera.close_up);
    for key in ["cameraOff", "wantedCameraId", "wantedCameraName"] {
        sources.remove(key);
    }
}

/// What a scene's camera is chosen from.
#[derive(Debug, Clone, Copy)]
pub struct CameraChoice<'a> {
    /// The ready cameras, the one in use among them. Empty when there is
    /// nothing to choose: one camera, without a close-up.
    pub ready: &'a [String],
    pub devices: &'a [Device],
    /// The Studio's sources now.
    pub sources: &'a Value,
}

impl CameraChoice<'_> {
    /// The camera under its ready id, with the name it is listed by now, when
    /// it is ready and plugged in.
    fn usable(&self, camera: &SceneCamera) -> Option<SceneCamera> {
        let ready = in_use(
            self.devices,
            self.ready.iter().map(String::as_str),
            &camera.id,
        )?;
        let device = connected(self.devices, &camera.id).filter(|device| {
            device.status == DeviceStatus::Available
                && (device.id == camera.id
                    || camera_alternate_id_matches(device, &camera.id, camera.name.as_deref()))
        })?;
        Some(SceneCamera {
            id: ready.to_string(),
            name: Some(device.name.clone()),
            close_up: camera.close_up,
        })
    }

    /// The Studio's sources as `scene` goes on with them: its own camera, or
    /// the one for scenes without their own. A camera that isn't there leaves
    /// the camera in use, and a camera turned off stays off in every scene.
    pub fn sources_for(&self, scene: &Scene, library: &SceneLibrary) -> Value {
        let mut sources = self.sources.clone();
        if self.ready.is_empty() || self.sources.get("cameraOff") == Some(&Value::Bool(true)) {
            return sources;
        }
        let camera = scene
            .cameras
            .first()
            .and_then(|camera| self.usable(camera))
            .or_else(|| library.camera.as_ref().and_then(|own| self.usable(own)));
        if let (Some(camera), Value::Object(map)) = (camera, &mut sources)
            && !SceneCamera::of_sources(self.sources).is_some_and(|now| now.shows_as(&camera))
        {
            name_camera(map, &camera);
        }
        sources
    }
}

/// Whether `layout` can show more than its main camera.
pub fn may_show_more_cameras(layout: &Value) -> bool {
    string(get(Some(layout), "arrangementMode")) == Some("freeform")
        || string(get(Some(layout), "layoutPreset"))
            .is_some_and(|preset| TWO_CAMERA_LAYOUT_PRESETS.contains(&preset))
}

/// The cameras a scene shows beside its main one, as `sources.cameras` names
/// them. Dual split and Picture in picture show `second`, the scene's own, also
/// while it is unplugged: its box waits for it. Off the ready list it is off air.
/// Only a pick puts another camera there; a layout that never had one starts
/// with the first other ready one. Freeform shows each camera it has a box for;
/// every other layout has one camera.
pub fn other_cameras(
    layout: &Value,
    main: Option<&str>,
    second: Option<&str>,
    ready: &[String],
    plugged: impl Fn(&str) -> bool,
) -> Vec<String> {
    let Some(main) = main else {
        return Vec::new();
    };
    let others: Vec<&String> = ready.iter().filter(|id| *id != main).collect();
    if string(get(Some(layout), "arrangementMode")) == Some("freeform") {
        let boxes = get(Some(layout), "sourceTransformOverrides").and_then(Value::as_object);
        return others
            .into_iter()
            .filter(|id| boxes.is_some_and(|boxes| boxes.contains_key(&other_camera_source_id(id))))
            .take(MAX_OTHER_CAMERAS)
            .cloned()
            .collect();
    }
    let preset = string(get(Some(layout), "layoutPreset")).unwrap_or_default();
    if !TWO_CAMERA_LAYOUT_PRESETS.contains(&preset) {
        return Vec::new();
    }
    if let Some(second) = second.filter(|id| *id != main) {
        let ready = others.into_iter().filter(|id| *id == second);
        return ready.cloned().collect();
    }
    let first = others.iter().find(|id| plugged(id)).or(others.first());
    first.map(|id| vec![(*id).clone()]).unwrap_or_default()
}

/// The library after the scene's second camera was chosen, with `main` as its
/// first. None when there is nothing to write.
pub fn remember_second_camera(
    library: &SceneLibrary,
    scene_id: &str,
    main: &SceneCamera,
    second: &SceneCamera,
    now: &str,
) -> Option<SceneLibrary> {
    let mut next = library.clone();
    let scene = next.scenes.iter_mut().find(|scene| scene.id == scene_id)?;
    // A scene whose own camera is away keeps it: another one only stands in.
    let first = scene
        .cameras
        .first()
        .filter(|camera| camera.id != second.id)
        .unwrap_or(main);
    let cameras = vec![first.clone(), second.clone()];
    if scene.cameras == cameras {
        return None;
    }
    scene.cameras = cameras;
    scene.updated_at = now.to_string();
    Some(next)
}

/// The library after `picked` became the camera of the scene on stream.
/// `previous` is the camera from before. None when there is nothing to
/// write.
pub fn remember_scene_camera(
    library: &SceneLibrary,
    scene_id: &str,
    previous: Option<&SceneCamera>,
    picked: &SceneCamera,
    ready: &[String],
    now: &str,
) -> Option<SceneLibrary> {
    if !ready.contains(&picked.id) {
        return None;
    }
    let mut next = library.clone();
    let known = |camera: &Option<SceneCamera>| {
        camera
            .as_ref()
            .is_some_and(|camera| ready.contains(&camera.id))
    };
    if !known(&next.camera)
        && let Some(previous) = previous.filter(|camera| ready.contains(&camera.id))
    {
        next.camera = Some(previous.clone());
    }
    let scene = next.scenes.iter_mut().find(|scene| scene.id == scene_id)?;
    if !scene
        .cameras
        .first()
        .is_some_and(|camera| camera.shows_as(picked))
    {
        // The camera that left the main box doesn't move to another one.
        scene.cameras.retain(|camera| camera.id != picked.id);
        if scene.cameras.is_empty() {
            scene.cameras.push(picked.clone());
        } else {
            scene.cameras[0] = picked.clone();
        }
        scene.updated_at = now.to_string();
    }
    (next != *library).then_some(next)
}

#[cfg(test)]
#[path = "cameras_tests.rs"]
mod tests;

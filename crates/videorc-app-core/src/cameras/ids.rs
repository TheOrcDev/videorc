//! One camera under two ids (plan 279 M1). When an identical camera is
//! plugged in or out, the camera that stays is listed under another id, and
//! its device names the one from before as `alternate_id`.
//!
//! While something runs, the ids in use stay: a connected camera is looked up
//! by either one. While nothing runs, the ids the app saved move to the listed
//! ones, all at once, so the rest of the app compares ids as they are.

use serde_json::{Map, Value, json};
use videorc_protocol::cameras::{
    CameraSyncCheckStatus, CamerasStatus, PoolCameraReason, is_other_camera_source_id,
    other_camera_source_id,
};
use videorc_protocol::{
    CameraBackground, Device, DeviceKind, LayoutSettings, Scene, SourceSelection,
};

use super::options::{CAMERA_OPTIONS_KEY, other_camera_of};
use crate::scenes::cameras::SceneCamera;
use crate::scenes::model::{camera_alternate_id_matches, is_linux_by_path_camera_id};
use crate::scenes::v2::SceneLibrary;
use crate::studio::camera_background::{ResolvedCameraBackground, read_camera_background};
use crate::studio::settings::{PER_CAMERA_SETTINGS, StudioSettings};

const BOXES_KEY: &str = "sourceTransformOverrides";

/// Whether `device` is the camera `id` names, under either of its ids.
pub fn goes_by(device: &Device, id: &str) -> bool {
    device.kind == DeviceKind::Camera
        && (device.id == id || device.alternate_id.as_deref() == Some(id))
}

/// The connected camera `id` names: the one listed under it, else the only one
/// with it as its other id.
pub fn connected<'a>(devices: &'a [Device], id: &str) -> Option<&'a Device> {
    let mut cameras = devices.iter().filter(|device| goes_by(device, id));
    let first = cameras.next()?;
    if first.id == id {
        return Some(first);
    }
    match cameras.next() {
        None => Some(first),
        Some(second) => std::iter::once(second)
            .chain(cameras)
            .find(|device| device.id == id),
    }
}

/// `id`'s other id, when both name the camera itself. A Linux by-path id names
/// the USB port: as the other id of a camera, what is saved under it may be
/// another camera's. The other way round, a camera listed under its port, the
/// backend gives a by-id id only to the camera that had it.
pub fn other_id<'a>(devices: &'a [Device], id: &str) -> Option<&'a str> {
    let device = connected(devices, id)?;
    let alternate = device.alternate_id.as_deref()?;
    if is_linux_by_path_camera_id(alternate) {
        return None;
    }
    Some(if device.id == id {
        alternate
    } else {
        &device.id
    })
}

/// Saves `value` (`None` takes it away) for the camera in a setting kept per
/// camera, and drops what its other id has: a look that was reset must not come
/// back when the camera is listed under that one.
pub fn put_setting(
    all: &mut Map<String, Value>,
    devices: &[Device],
    id: &str,
    value: Option<Value>,
) {
    if let Some(other) = other_id(devices, id) {
        all.remove(other);
    }
    match value {
        Some(value) => all.insert(id.to_string(), value),
        None => all.remove(id),
    };
}

/// The saved Off of a camera with two ids. The backend keeps a camera's effect
/// when its id changes and takes a missing background under the new id for one
/// the app couldn't find, so there Off is said out loud. Only an Off that
/// covers every id the camera has: any other may be an old one, and left unsaid
/// it ends no effect under a new id. Under the same id nothing said is Off, so
/// every other camera's Off stays off the wire.
fn off_to_say(
    devices: &[Device],
    camera_id: Option<&str>,
    studio: &StudioSettings,
) -> Option<CameraBackground> {
    let device = connected(devices, camera_id?)?;
    device.alternate_id.as_ref()?;
    // A connected camera's name is the list's.
    match read_camera_background(camera_id, None, devices, studio.get("cameraBackgrounds")) {
        ResolvedCameraBackground::CoveredOff(off) => {
            Some(serde_json::from_value(off).expect("a background read from the settings is plain"))
        }
        _ => None,
    }
}

/// [`off_to_say`] on the layout of a scene or layout change.
pub fn say_off(
    layout: &mut Value,
    camera_id: Option<&str>,
    devices: &[Device],
    studio: &StudioSettings,
) {
    if let Some(off) = off_to_say(devices, camera_id, studio) {
        layout["cameraBackground"] = json!(off);
    }
}

/// [`off_to_say`] on the layout of a session start or a Preview reload: an Off
/// saved while no change reached the backend is first heard there.
pub fn say_off_at_start(
    layout: &mut LayoutSettings,
    sources: &SourceSelection,
    devices: &[Device],
    studio: &StudioSettings,
) {
    if let Some(off) = off_to_say(devices, sources.camera_id.as_deref(), studio) {
        layout.camera_background = Some(off);
    }
}

/// The one of `used` that names the same connected camera as `id`: `id`
/// itself, else the camera's other id. While something runs, a camera goes by
/// the id it was opened under.
pub fn in_use<'a>(
    devices: &[Device],
    mut used: impl Iterator<Item = &'a str> + Clone,
    id: &str,
) -> Option<&'a str> {
    if let Some(same) = used.clone().find(|known| *known == id) {
        return Some(same);
    }
    let device = connected(devices, id)?;
    used.find(|known| connected(devices, known).is_some_and(|other| other.id == device.id))
}

/// A camera's name on a selection built under an id the list doesn't have.
pub fn name_selection(sources: &mut Value, devices: &[Device]) {
    let name = sources["cameraId"]
        .as_str()
        .filter(|_| sources["cameraName"].is_null())
        .and_then(|id| connected(devices, id))
        .map(|device| device.name.clone());
    if let Some(name) = name {
        sources["cameraName"] = Value::String(name);
    }
}

/// A camera saved under one id and listed under another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: String,
    pub to: String,
}

/// The cameras listed under another id than before. `saved_name` is the name
/// the app kept for an id. A Linux by-path id names a USB port, so without the
/// name it had, another camera in that port would take its place.
pub fn moved_cameras(
    devices: &[Device],
    saved_name: impl Fn(&str) -> Option<String>,
) -> Vec<Moved> {
    devices
        .iter()
        .filter(|device| device.kind == DeviceKind::Camera)
        .filter_map(|device| {
            let from = device.alternate_id.as_deref().filter(|id| !id.is_empty())?;
            // Two cameras that say so, or one listed under it: whose it is
            // can't be told.
            if connected(devices, from)?.id != device.id {
                return None;
            }
            let name = saved_name(from);
            let same = match &name {
                None => !is_linux_by_path_camera_id(from),
                name => camera_alternate_id_matches(device, from, name.as_deref()),
            };
            same.then(|| Moved {
                from: from.to_string(),
                to: device.id.clone(),
            })
        })
        .collect()
}

fn listed<'a>(moved: &'a [Moved], id: &str) -> Option<&'a str> {
    moved
        .iter()
        .find(|camera| camera.from == id)
        .map(|camera| camera.to.as_str())
}

/// `ids` as they are listed, each once.
pub fn move_ids(ids: &[String], moved: &[Moved]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let id = listed(moved, id).unwrap_or(id);
        if !out.iter().any(|known| known == id) {
            out.push(id.to_string());
        }
    }
    out
}

/// A map keyed by camera. The id moved from was the one in use, so its value
/// is the newer one and wins over what an earlier time left behind.
fn move_keys(map: &mut Map<String, Value>, moved: &[Moved], key: impl Fn(&str) -> String) {
    for camera in moved {
        if let Some(value) = map.remove(&key(&camera.from)) {
            map.insert(key(&camera.to), value);
        }
    }
}

/// A layout's Freeform boxes and its cameras' own settings.
pub fn move_layout(layout: &mut Value, moved: &[Moved]) {
    if let Some(Value::Object(boxes)) = layout.get_mut(BOXES_KEY) {
        move_keys(boxes, moved, other_camera_source_id);
    }
    if let Some(Value::Object(options)) = layout.get_mut(CAMERA_OPTIONS_KEY) {
        move_keys(options, moved, str::to_string);
    }
}

/// A layout the backend answered with, in the app's own ids (`own`). A camera
/// stays under the id it was opened by, so once a twin was plugged in the
/// answer may name it by its other one.
pub fn name_layout(layout: &mut Value, own: impl Fn(&str) -> Option<String>) {
    let keys = |key: &str| {
        let map = layout.get(key).and_then(Value::as_object);
        map.into_iter().flat_map(Map::keys)
    };
    let other_box = other_camera_source_id("");
    let boxes = keys(BOXES_KEY).filter_map(|id| id.strip_prefix(&other_box));
    let moved: Vec<Moved> = boxes
        .chain(keys(CAMERA_OPTIONS_KEY).map(String::as_str))
        .filter_map(|from| {
            let to = own(from).filter(|to| to != from)?;
            let from = from.to_string();
            Some(Moved { from, to })
        })
        .collect();
    move_layout(layout, &moved);
}

/// The cameras of a scene's other boxes, as [`name_layout`]. The boxes keep
/// the backend's ids: an edit is sent under them.
pub fn name_scene(scene: &mut Scene, own: impl Fn(&str) -> Option<String>) {
    for source in &mut scene.sources {
        if let Some(id) = other_camera_of(source).and_then(&own) {
            source.device_id = Some(id);
        }
    }
}

/// The backend's camera status, as [`name_layout`]: the cameras, and the ones
/// a reason names.
pub fn name_status(status: &mut CamerasStatus, own: impl Fn(&str) -> Option<String>) {
    let name = |id: &mut String| {
        if let Some(own) = own(id) {
            *id = own;
        }
    };
    for camera in &mut status.cameras {
        name(&mut camera.camera_id);
        match &mut camera.reason {
            Some(PoolCameraReason::UsbShared {
                other_camera_id, ..
            }) => other_camera_id.iter_mut().for_each(name),
            Some(PoolCameraReason::UsbFull {
                other_camera_ids, ..
            }) => other_camera_ids.iter_mut().for_each(name),
            _ => {}
        }
    }
}

/// What a Sync check found, as [`name_status`].
pub fn name_check(status: &mut CameraSyncCheckStatus, own: impl Fn(&str) -> Option<String>) {
    for result in &mut status.cameras {
        if let Some(own) = own(&result.camera_id) {
            result.camera_id = own;
        }
    }
}

/// [`name_scene`] for a scene as the backend sent it.
pub fn name_scene_json(scene: &mut Value, own: impl Fn(&str) -> Option<String>) {
    let sources = scene.get_mut("sources").and_then(Value::as_array_mut);
    for source in sources.into_iter().flatten() {
        if source["id"].as_str().is_some_and(is_other_camera_source_id)
            && let Some(id) = source["deviceId"].as_str().and_then(&own)
        {
            source["deviceId"] = json!(id);
        }
    }
}

/// The looks and close-ups of the cameras kept `ready`. M1 moves the main camera's own; a
/// camera that is only ready must find its look after a restart too, when no
/// camera names its earlier id any more. A background needs no move: it is
/// found under every id its camera has ([`read_camera_background`]).
pub fn move_looks(studio: &mut StudioSettings, ready: &[SceneCamera], moved: &[Moved]) {
    let moved: Vec<Moved> = moved
        .iter()
        .filter(|camera| ready.iter().any(|ready| ready.id == camera.from))
        .cloned()
        .collect();
    for (key, _) in PER_CAMERA_SETTINGS {
        let Some(saved) = studio.get(key).and_then(Value::as_object) else {
            continue;
        };
        let mut next = saved.clone();
        move_keys(&mut next, &moved, str::to_string);
        if next != *saved {
            studio.set(key, Value::Object(next));
        }
    }
}

/// `cameras` as they are listed, each once.
pub fn move_cameras(cameras: &[SceneCamera], moved: &[Moved]) -> Vec<SceneCamera> {
    let mut out: Vec<SceneCamera> = Vec::new();
    for camera in cameras {
        let mut camera = camera.clone();
        move_camera(&mut camera, moved);
        if !out.iter().any(|known| known.id == camera.id) {
            out.push(camera);
        }
    }
    out
}

fn move_camera(camera: &mut SceneCamera, moved: &[Moved]) {
    if let Some(to) = listed(moved, &camera.id) {
        camera.id = to.to_string();
    }
}

/// The cameras every scene remembers and shows.
pub fn move_library(library: &mut SceneLibrary, moved: &[Moved]) {
    if let Some(camera) = &mut library.camera {
        move_camera(camera, moved);
    }
    for scene in &mut library.scenes {
        scene.cameras = move_cameras(&scene.cameras, moved);
        move_layout(&mut scene.horizontal, moved);
        move_layout(&mut scene.vertical, moved);
    }
}

/// The name the library kept for a camera.
pub fn saved_name(library: &SceneLibrary, id: &str) -> Option<String> {
    library
        .camera
        .iter()
        .chain(library.scenes.iter().flat_map(|scene| &scene.cameras))
        .find(|camera| camera.id == id && camera.name.is_some())
        .and_then(|camera| camera.name.clone())
}

#[cfg(test)]
#[path = "ids_tests.rs"]
mod tests;

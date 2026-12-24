//! Close-ups (plan 279 M11): a closer framing of a camera, cut to like a
//! camera of its own. It opens nothing. Each camera has at most one, kept in
//! the Studio's settings; which framing shows is part of the camera choice
//! ([`SOURCE_KEY`]), so cuts and scenes carry it with the camera.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use videorc_protocol::Device;
pub use videorc_protocol::cameras::CameraCloseUp;

use super::{CameraEntry, ids};
use crate::studio::js_value::{finite_number, get, string};
use crate::studio::settings::StudioSettings;

/// The Studio's setting: each camera's close-up, by its id.
pub const CLOSE_UPS_KEY: &str = "cameraCloseUps";

/// In a source selection: the camera that shows in its close-up. It names the
/// camera, so with another one in use (a pick, a stand-in) it says nothing.
pub const SOURCE_KEY: &str = "cameraCloseUp";

/// In a layout: the framing itself, only as it goes out.
const LAYOUT_KEY: &str = "cameraCloseUp";

pub const MIN_ZOOM_PCT: u32 = 125;
pub const MAX_ZOOM_PCT: u32 = 200;

/// How close it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    Medium,
    Close,
    Closer,
}

impl Framing {
    pub const ALL: [Self; 3] = [Self::Medium, Self::Close, Self::Closer];

    pub fn zoom_pct(self) -> u32 {
        match self {
            Self::Medium => 130,
            Self::Close => 160,
            Self::Closer => 200,
        }
    }

    pub fn of(close_up: &CameraCloseUp) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|framing| framing.zoom_pct() == close_up.zoom_pct)
    }
}

/// Where someone in the middle of the whole picture stands in the close-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    LeftThird,
    Center,
    RightThird,
}

impl Place {
    pub const ALL: [Self; 3] = [Self::LeftThird, Self::Center, Self::RightThird];

    /// The pan that puts them there, as far as the picture reaches.
    fn offset_x(self, zoom_pct: u32) -> i32 {
        let width = 100.0 / f64::from(zoom_pct);
        let at = match self {
            Self::LeftThird => 1.0 / 3.0,
            Self::Center => 0.5,
            Self::RightThird => 2.0 / 3.0,
        };
        let left = 0.5 - width * at;
        (left / (1.0 - width) * 200.0 - 100.0)
            .round()
            .clamp(-100.0, 100.0) as i32
    }

    pub fn of(close_up: &CameraCloseUp) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|place| place.offset_x(close_up.zoom_pct) == close_up.offset_x)
    }
}

/// How high it looks. The middle may cut a tall head, or leave a low one at
/// the bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Height {
    Higher,
    Middle,
    Lower,
}

impl Height {
    pub const ALL: [Self; 3] = [Self::Higher, Self::Middle, Self::Lower];

    fn offset_y(self) -> i32 {
        match self {
            Self::Higher => -60,
            Self::Middle => 0,
            Self::Lower => 60,
        }
    }

    pub fn of(close_up: &CameraCloseUp) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|height| height.offset_y() == close_up.offset_y)
    }
}

pub fn with_height(close_up: CameraCloseUp, height: Height) -> CameraCloseUp {
    CameraCloseUp {
        offset_y: height.offset_y(),
        ..close_up
    }
}

/// A new one: Close, with the streamer on the left third.
pub fn first() -> CameraCloseUp {
    with_place(
        CameraCloseUp {
            zoom_pct: Framing::Close.zoom_pct(),
            offset_x: 0,
            offset_y: 0,
        },
        Place::LeftThird,
    )
}

/// Closer or wider, with the streamer where they stood.
pub fn with_framing(close_up: CameraCloseUp, framing: Framing) -> CameraCloseUp {
    let next = CameraCloseUp {
        zoom_pct: framing.zoom_pct(),
        ..close_up
    };
    match Place::of(&close_up) {
        Some(place) => with_place(next, place),
        None => next,
    }
}

pub fn with_place(close_up: CameraCloseUp, place: Place) -> CameraCloseUp {
    CameraCloseUp {
        offset_x: place.offset_x(close_up.zoom_pct),
        ..close_up
    }
}

/// The part of the whole picture it shows: left, top and size, 0 to 1.
pub fn view(close_up: &CameraCloseUp) -> (f32, f32, f32) {
    let size = 100.0 / close_up.zoom_pct.max(100) as f32;
    let start = |offset: i32| (1.0 - size) * (offset as f32 + 100.0) / 200.0;
    (start(close_up.offset_x), start(close_up.offset_y), size)
}

/// A stored close-up with everything in range; `None` for what isn't one.
pub fn normalize(raw: Option<&Value>) -> Option<Value> {
    read(raw).map(|close_up| json!(close_up))
}

fn read(raw: Option<&Value>) -> Option<CameraCloseUp> {
    let number = |name: &str| finite_number(get(raw, name));
    let offset = |name: &str| number(name).unwrap_or(0.0).clamp(-100.0, 100.0).round() as i32;
    Some(CameraCloseUp {
        zoom_pct: number("zoomPct")?
            .clamp(f64::from(MIN_ZOOM_PCT), f64::from(MAX_ZOOM_PCT))
            .round() as u32,
        offset_x: offset("offsetX"),
        offset_y: offset("offsetY"),
    })
}

/// The camera's saved close-up, under either of its ids.
pub fn saved(
    studio: &StudioSettings,
    devices: &[Device],
    camera_id: &str,
) -> Option<CameraCloseUp> {
    let all = studio.get(CLOSE_UPS_KEY)?.as_object()?;
    read(all.get(camera_id)).or_else(|| read(all.get(ids::other_id(devices, camera_id)?)))
}

/// Saves the camera's close-up; `None` takes it away.
pub fn save(
    studio: &mut StudioSettings,
    devices: &[Device],
    camera_id: &str,
    close_up: Option<CameraCloseUp>,
) {
    let mut all = studio
        .get(CLOSE_UPS_KEY)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    ids::put_setting(
        &mut all,
        devices,
        camera_id,
        close_up.map(|close_up| json!(close_up)),
    );
    studio.set(CLOSE_UPS_KEY, Value::Object(all));
}

/// Whether the camera in use in `sources` is the one in its close-up.
pub fn is_chosen(sources: &Value) -> bool {
    let id = |key: &str| string(get(Some(sources), key)).filter(|id| !id.is_empty());
    id("cameraId").is_some_and(|camera| id(SOURCE_KEY) == Some(camera))
}

/// Names `camera_id`'s close-up, or its whole framing, in a selection.
pub fn choose(sources: &mut Map<String, Value>, camera_id: &str, close_up: bool) {
    if close_up {
        sources.insert(SOURCE_KEY.into(), json!(camera_id));
    } else {
        sources.remove(SOURCE_KEY);
    }
}

/// Puts the framing of the camera in use on a layout as it goes out:
/// `camera_id`'s close-up while it is the chosen one, else none.
pub fn put_on_layout(
    layout: &mut Map<String, Value>,
    camera_id: Option<&str>,
    chosen: bool,
    studio: &StudioSettings,
    devices: &[Device],
) {
    match camera_id
        .filter(|_| chosen)
        .and_then(|id| saved(studio, devices, id))
    {
        Some(close_up) => layout.insert(LAYOUT_KEY.into(), json!(close_up)),
        None => layout.remove(LAYOUT_KEY),
    };
}

/// Every saved close-up, the camera in use, and whether it shows in its own.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloseUps {
    pub saved: BTreeMap<String, CameraCloseUp>,
    pub in_use: Option<String>,
    pub chosen: bool,
}

impl CloseUps {
    pub fn of(studio: &StudioSettings, sources: &Value) -> Self {
        let all = studio.get(CLOSE_UPS_KEY).and_then(Value::as_object);
        Self {
            saved: all
                .into_iter()
                .flatten()
                .filter_map(|(id, value)| Some((id.clone(), read(Some(value))?)))
                .collect(),
            in_use: string(get(Some(sources), "cameraId"))
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            chosen: is_chosen(sources),
        }
    }

    /// The cameras with their close-ups.
    pub fn put_on(&self, cameras: &mut [CameraEntry], devices: &[Device]) {
        for camera in cameras {
            camera.in_use |= self.in_use.as_deref().is_some_and(|used| {
                used == camera.id || ids::other_id(devices, &camera.id) == Some(used)
            });
            camera.close_up = self
                .saved
                .get(&camera.id)
                .or_else(|| self.saved.get(ids::other_id(devices, &camera.id)?))
                .copied();
            camera.in_close_up = camera.main && self.chosen && camera.close_up.is_some();
        }
    }
}

#[cfg(test)]
#[path = "close_up_tests.rs"]
mod tests;

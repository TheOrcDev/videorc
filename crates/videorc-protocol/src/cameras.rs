//! Plan 279 M2b, M3 and M5: Ready cameras (several cameras open at once), the
//! hot cut between them, and scenes that show more than one.
//!
//! Methods:
//! - `cameras.ready.set` ([`CamerasReadySetParams`]) answers [`CamerasStatus`].
//!   The list is the whole truth: a camera that leaves it is closed unless it
//!   is the main camera. Its order is the strip's order.
//! - `cameras.status` (no params) answers [`CamerasStatus`].
//! - `cameras.syncCheck.start` ([`CameraSyncCheckParams`]),
//!   `cameras.syncCheck.cancel` and `cameras.syncCheck.get` (no params) answer
//!   [`CameraSyncCheckStatus`]. The check keeps nothing: send what it found as
//!   `delayMs` with the next `cameras.ready.set`.
//! - `compositor.cameraCut` ([`CameraCutParams`]) answers [`CameraCutResult`],
//!   or an error whose code is a [`CameraCutRefusal`].
//!
//! Pictures for the strip: `GET` [`CAMERA_PICTURE_ROUTE`] with `token`,
//! `cameraId`, `maxWidth` (320 when absent, at most 640) and, from the last
//! answer's headers, `afterGeneration` and `afterSequence`. It answers a BMP
//! with the camera's background effect in it and not mirrored, 204 when there
//! is no newer frame, 404 when that camera is not open. Ask only while the
//! strip is on screen.
//!
//! A scene needs no method of its own: the layout it sends names its main
//! camera in `sources.cameraId`, and a ready one is taken as it runs.
//!
//! A scene with more cameras names the others in `sources.cameras`. They must
//! be in the ready list: a scene opens only its main camera. One that is not
//! running is left out of the picture, the scene change goes through, and its
//! status says why with `onStream: false`; send the scene again once it runs.
//! The main box is always [`MAIN_CAMERA_SOURCE_ID`], another camera's is
//! [`other_camera_source_id`]. A cut changes what the main box shows and
//! renames nothing.
//!
//! A close-up is a closer framing of a camera that is open anyway: a cut takes
//! it as `closeUp` beside `cameraId`, and a scene as `layout.cameraCloseUp`. It
//! opens nothing, and the Camera file of the take stays the whole picture.
//!
//! Background effects run on two open cameras at a time on a Mac, the only
//! system that has them so far; elsewhere there is no limit to report. The main
//! camera comes first, then the ones on air, then the ones that have one
//! already, then the list's order. A camera over the limit is kept off, with
//! [`PoolCameraReason::BackgroundLimit`], and never shown without its effect;
//! it opens by itself once another camera's effect ends.
//!
//! Event: `cameras.status.changed` carries a whole [`CamerasStatus`], sent when
//! something in it changed and at most about once a second for rates.
//! `cameras.syncCheck.changed` carries a whole [`CameraSyncCheckStatus`].
//!
//! The backend keeps no list on disk: no camera opens until the app asks, so
//! the app sends `cameras.ready.set` again after every backend start.

use serde::{Deserialize, Serialize};

use crate::{
    CameraAspect, CameraBackground, CameraFit, CameraKeyEdges, CameraLook, CameraShape,
    LayoutPreset, LayoutSettings, VideoSettings,
};

/// One open camera's small picture, over HTTP; see the module's text.
pub const CAMERA_PICTURE_ROUTE: &str = "/cameras/latest.bmp";

/// Local cameras that can be ready at once. The SRT Camera comes on top.
pub const MAX_READY_LOCAL_CAMERAS: usize = 4;

/// `cameras.ready.set` with more than [`MAX_READY_LOCAL_CAMERAS`] local
/// cameras, or more than one SRT Camera. Nothing changes.
pub const CAMERAS_TOO_MANY_CODE: &str = "too-many-cameras";
/// `cameras.ready.set` naming one camera twice. Nothing changes.
pub const CAMERAS_DUPLICATE_CODE: &str = "duplicate-camera";

/// The scene source of the main camera, whichever camera it shows.
pub const MAIN_CAMERA_SOURCE_ID: &str = "source:camera";

/// The scene source of one of the scene's other cameras.
pub fn other_camera_source_id(camera_id: &str) -> String {
    format!("{MAIN_CAMERA_SOURCE_ID}:{camera_id}")
}

/// Whether a scene source is one of the scene's other cameras. Every other
/// camera source is the main one.
pub fn is_other_camera_source_id(source_id: &str) -> bool {
    source_id
        .strip_prefix(MAIN_CAMERA_SOURCE_ID)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// Cameras a scene shows beside its main one. Any after these are left out,
/// and so is the main camera when the list names it too.
pub const MAX_OTHER_CAMERAS: usize = 3;

/// How one of the scene's other cameras is shown. Its box takes the layout's
/// value where a field is absent; its picture never does, because a zoom, a
/// look or a green screen set for the main camera is wrong for another one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CameraOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<CameraShape>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner_radius_pct: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aspect: Option<CameraAspect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fit: Option<CameraFit>,
    pub mirror: bool,
    pub zoom: u32,
    pub offset_x: i32,
    pub offset_y: i32,
    #[serde(skip_serializing_if = "CameraLook::is_neutral")]
    pub look: CameraLook,
    /// The green or blue screen; absent is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<CameraKey>,
}

impl Default for CameraOptions {
    fn default() -> Self {
        Self {
            shape: None,
            corner_radius_pct: None,
            aspect: None,
            fit: None,
            mirror: false,
            zoom: crate::default_camera_zoom(),
            offset_x: 0,
            offset_y: 0,
            look: CameraLook::default(),
            key: None,
        }
    }
}

/// A closer framing of the main camera's own picture. It only ever narrows
/// what the box shows already, so it never brings back what the Lens, a cut
/// edge or a portrait box leaves out.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraCloseUp {
    /// How much closer than the box without it, 125 to 200.
    pub zoom_pct: u32,
    /// Where it looks, as viewers see the picture (a mirrored one too): -100
    /// is as far left, 100 as far right as it can, 0 the middle.
    #[serde(default)]
    pub offset_x: i32,
    /// -100 is the top, 100 the bottom.
    #[serde(default)]
    pub offset_y: i32,
}

/// The layout's `cameraChromaKey*` fields for another camera, in their units.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct CameraKey {
    pub color: String,
    pub similarity_pct: u32,
    pub smoothness_pct: u32,
    pub spill_pct: u32,
    #[serde(skip_serializing_if = "CameraKeyEdges::is_none")]
    pub edges: CameraKeyEdges,
}

impl Default for CameraKey {
    fn default() -> Self {
        Self {
            color: crate::default_camera_chroma_key_color(),
            similarity_pct: crate::default_camera_chroma_key_similarity_pct(),
            smoothness_pct: crate::default_camera_chroma_key_smoothness_pct(),
            spill_pct: crate::default_camera_chroma_key_spill_pct(),
            edges: CameraKeyEdges::default(),
        }
    }
}

impl LayoutSettings {
    /// This layout as one of the scene's other cameras reads it: the same
    /// fields every renderer reads for the main camera, with that camera's
    /// [`CameraOptions`] in them. Its preset reads as the one-camera preset
    /// with the same camera box, so the box's shape and fit follow its rules.
    pub fn for_other_camera(&self, camera_id: &str) -> LayoutSettings {
        let options = self
            .camera_options
            .get(camera_id)
            .cloned()
            .unwrap_or_default();
        let mut layout = self.clone();
        layout.layout_preset = match self.layout_preset {
            LayoutPreset::DualSplit => LayoutPreset::SideBySide,
            LayoutPreset::CameraPip => LayoutPreset::ScreenCamera,
            LayoutPreset::VerticalDualSplit => LayoutPreset::VerticalSplit,
            LayoutPreset::VerticalCameraPip => LayoutPreset::VerticalScreenCamera,
            _ => self.layout_preset.clone(),
        };
        if let Some(shape) = options.shape {
            layout.camera_shape = shape;
        }
        if let Some(corner_radius_pct) = options.corner_radius_pct {
            layout.camera_corner_radius_pct = corner_radius_pct;
        }
        if let Some(aspect) = options.aspect {
            layout.camera_aspect = aspect;
        }
        if let Some(fit) = options.fit {
            layout.camera_fit = fit;
        }
        layout.camera_mirror = options.mirror;
        layout.camera_zoom = options.zoom;
        layout.camera_offset_x = options.offset_x;
        layout.camera_offset_y = options.offset_y;
        layout.camera_look = options.look;
        // The main camera's. Another camera's effect runs in its own session,
        // from the ready list.
        layout.camera_background = None;
        layout.camera_close_up = None;
        layout.camera_chroma_key_enabled = options.key.is_some();
        let key = options.key.unwrap_or_default();
        layout.camera_chroma_key_color = key.color;
        layout.camera_chroma_key_similarity_pct = key.similarity_pct;
        layout.camera_chroma_key_smoothness_pct = key.smoothness_pct;
        layout.camera_chroma_key_spill_pct = key.spill_pct;
        layout.camera_chroma_key_edges = key.edges;
        layout
    }
}

/// One camera the creator keeps ready.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReadyCamera {
    pub camera_id: String,
    /// This camera's own background effect. It runs in the camera's session
    /// while it is only ready, so a cut to it never shows a raw frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<CameraBackground>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
    /// How long after a sound this camera's picture of the same moment arrives,
    /// as the last Sync check found it. Absent before one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<i32>,
    /// The streamer's own correction, from -250 to 250: more shows the camera
    /// later. A running session keeps the clock it started with, so a new
    /// `delayMs` or `trimMs` counts from the next one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub trim_ms: i32,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CamerasReadySetParams {
    /// In the strip's order. Put the main camera in it too, or a cut away from
    /// the main camera closes it.
    pub cameras: Vec<ReadyCamera>,
    /// The canvas the cameras are opened for: the same value
    /// `preview.camera.start` gets, so a cut needs no restart.
    pub video: VideoSettings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ffmpeg_path: Option<String>,
    /// The streamer turned the camera off: the list stays, and none of it is
    /// open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub camera_off: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PoolCameraState {
    /// Known, but not open.
    Closed,
    Starting,
    /// Delivering frames.
    Running,
    /// Open but stopped delivering; it may come back by itself.
    Paused,
    Failed,
}

/// Why a camera is not running at its full mode. A code and its data: the app
/// writes the words.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "code",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum PoolCameraReason {
    /// Running lower because it shares a USB port's bandwidth (M4 sends it).
    UsbShared {
        /// Absent when the other camera is not known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        other_camera_id: Option<String>,
        /// The likely cause, not a measured one: say "may".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        suspected: bool,
    },
    /// No size fits beside the others on this USB port (M4 sends it).
    UsbFull {
        /// Empty when the others are not known.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        other_camera_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        suspected: bool,
    },
    /// Another app has the camera.
    InUse,
    Unplugged,
    Permission,
    /// Frames stopped without an error. `continuity`: it is an iPhone, which
    /// does this when it locks, takes a call or goes out of range; macOS does
    /// not say which.
    Stalled {
        continuity: bool,
    },
    /// A talk-show room holds the camera.
    LentToTalkShow,
    /// Closed with the rest while the streamer has the camera off.
    CameraOff,
    /// Kept off: it has a background effect, and as many run already as this
    /// computer can take. It is never shown without its effect instead.
    BackgroundLimit {
        /// How many cameras can have one at a time. Only a Mac says this.
        limit: u32,
    },
    /// Anything else, with the system's own words for the details.
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// A capture size and rate.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PoolCameraMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PoolCameraStatus {
    pub camera_id: String,
    /// The device's name as `devices.list` gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: PoolCameraState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<PoolCameraReason>,
    /// The camera every scene's main camera box shows. A cut moves it.
    pub main: bool,
    /// In the list of `cameras.ready.set`.
    pub ready: bool,
    /// In the program picture now, idle Preview included.
    pub on_stream: bool,
    /// What it runs at now, the rate measured and rounded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PoolCameraMode>,
    /// What it would run at if nothing had lowered it; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_mode: Option<PoolCameraMode>,
    /// Set while this camera can't be given a background effect: so many
    /// cameras have one already, and no more can at a time. Off and the green
    /// or blue screen are no effect and can always be picked. Never set off a
    /// Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_limit: Option<u32>,
    /// How much later than it arrives its picture is shown, to match the
    /// slowest ready camera.
    #[serde(default, skip_serializing_if = "is_no_time")]
    pub held_ms: u32,
    /// It is too far behind to be matched: over 250 ms, or slower than every
    /// camera the running session started with. It is shown as it comes, and
    /// the others don't wait for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub too_slow: bool,
}

fn is_no_time(ms: &u32) -> bool {
    *ms == 0
}

/// Every camera the backend holds: the ready list in its order, then the main
/// camera when it is not in that list.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CamerasStatus {
    /// Grows with every change, so a late answer never replaces a newer event.
    pub revision: u64,
    pub cameras: Vec<PoolCameraStatus>,
}

/// `cameras.syncCheck.start` while something records or streams, or a room is
/// open.
pub const SYNC_CHECK_BUSY_CODE: &str = "sync-check-busy";
/// `cameras.syncCheck.start` with fewer than two ready cameras running.
pub const SYNC_CHECK_TOO_FEW_CAMERAS_CODE: &str = "sync-check-too-few-cameras";

/// The Sync check: the creator claps three times where every camera sees it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraSyncCheckParams {
    /// The microphone the creator records with, by its device id.
    pub microphone_id: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CameraSyncPhase {
    /// No check since the backend started.
    #[default]
    Idle,
    /// Waiting for the claps; `claps` counts them.
    Listening,
    /// All three were heard.
    Measuring,
    Done,
    Failed,
}

impl CameraSyncPhase {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Listening | Self::Measuring)
    }
}

/// Why a check found nothing. A code and its data: the app writes the words.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "code",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum CameraSyncFailure {
    Cancelled,
    /// A recording, a livestream or a room took the microphone.
    SessionStarted,
    /// Fewer than three claps in 20 seconds.
    TooFewClaps,
    /// No camera's picture showed them.
    Unseen,
    /// The three claps gave no camera one delay.
    Unclear,
    /// The microphone didn't open, or stopped.
    Microphone {
        /// The system's own words.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// Why one camera has no delay after a check that found another one's.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CameraSyncMiss {
    Unseen,
    Unclear,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraSyncResult {
    pub camera_id: String,
    /// For [`ReadyCamera::delay_ms`]. Absent when `miss` says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub miss: Option<CameraSyncMiss>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraSyncCheckStatus {
    /// Counts the checks since the backend started: which one this is about.
    pub check: u64,
    pub phase: CameraSyncPhase,
    /// Claps heard so far.
    pub claps: u32,
    /// In the ready list's order, once `phase` is `done`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cameras: Vec<CameraSyncResult>,
    /// Once `phase` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<CameraSyncFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraCutParams {
    pub camera_id: String,
    /// The camera's close-up instead of its whole framing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_up: Option<CameraCloseUp>,
}

/// The cut is committed: every output shows the camera from the same tick on.
/// The camera is now the main camera, for this scene and the next ones, until
/// another cut or a scene that names a different camera.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraCutResult {
    pub camera_id: String,
    /// `false` when it already was the main camera, framed like this: nothing
    /// was done.
    pub changed: bool,
    /// The compositor's scene revision after the cut.
    pub scene_revision: u64,
}

/// Why a cut was refused. Nothing changed on any output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraCutRefusal {
    /// Not open: not in the ready list, or closed.
    NotReady,
    Starting,
    Paused,
    Failed,
    SceneHasNoCamera,
    /// The scene already shows it in another box (Picture in picture). A cut
    /// never swaps two boxes.
    AlreadyInScene,
    LentToTalkShow,
}

impl CameraCutRefusal {
    pub const ALL: [Self; 7] = [
        Self::NotReady,
        Self::Starting,
        Self::Paused,
        Self::Failed,
        Self::SceneHasNoCamera,
        Self::AlreadyInScene,
        Self::LentToTalkShow,
    ];

    /// The error code on the wire.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotReady => "camera-not-ready",
            Self::Starting => "camera-starting",
            Self::Paused => "camera-paused",
            Self::Failed => "camera-failed",
            Self::SceneHasNoCamera => "scene-has-no-camera",
            Self::AlreadyInScene => "camera-already-in-scene",
            Self::LentToTalkShow => "camera-lent-to-talk-show",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|refusal| refusal.code() == code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn layout() -> LayoutSettings {
        serde_json::from_value(json!({
            "cameraCorner": "bottom-right",
            "cameraSize": "medium",
            "cameraShape": "circle",
            "cameraMargin": 24,
            "cameraMirror": true,
            "cameraZoom": 180,
            "cameraChromaKeyEnabled": true
        }))
        .unwrap()
    }

    #[test]
    fn a_one_camera_scene_keeps_its_wire() {
        let wire = serde_json::to_value(layout()).unwrap();
        assert!(wire.get("cameraOptions").is_none());
        let sources: crate::SourceSelection =
            serde_json::from_value(json!({ "cameraId": "camera:a" })).unwrap();
        assert!(sources.cameras.is_empty());
        assert!(
            serde_json::to_value(&sources)
                .unwrap()
                .get("cameras")
                .is_none()
        );
    }

    #[test]
    fn a_close_up_travels_with_the_cut_and_the_layout_and_only_when_asked() {
        let plain: CameraCutParams =
            serde_json::from_value(json!({ "cameraId": "camera:a" })).unwrap();
        assert_eq!(plain.close_up, None);
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            json!({ "cameraId": "camera:a" })
        );
        let close: CameraCutParams = serde_json::from_value(json!({
            "cameraId": "camera:a", "closeUp": { "zoomPct": 160, "offsetX": 55 },
        }))
        .unwrap();
        let framing = close.close_up.unwrap();
        assert_eq!(
            (framing.zoom_pct, framing.offset_x, framing.offset_y),
            (160, 55, 0)
        );
        assert!(
            serde_json::to_value(layout())
                .unwrap()
                .get("cameraCloseUp")
                .is_none()
        );
        // It frames the main camera, never the one beside it.
        let mut both = layout();
        both.camera_close_up = Some(framing);
        assert_eq!(both.for_other_camera("camera:b").camera_close_up, None);
    }

    #[test]
    fn another_camera_takes_the_box_of_the_layout_and_never_its_picture() {
        let plain = layout().for_other_camera("camera:b");
        assert_eq!(plain.camera_shape, CameraShape::Circle);
        assert!(!plain.camera_mirror && !plain.camera_chroma_key_enabled);
        assert_eq!(plain.camera_zoom, 100);

        let mut own = layout();
        let options = json!({
            "shape": "rectangle",
            "mirror": true,
            "offsetX": -20,
            "key": { "color": "#0000FF" }
        });
        own.camera_options.insert(
            "camera:b".to_string(),
            serde_json::from_value(options).unwrap(),
        );
        let other = own.for_other_camera("camera:b");
        assert_eq!(other.camera_shape, CameraShape::Rectangle);
        assert!(other.camera_mirror && other.camera_chroma_key_enabled);
        assert_eq!(other.camera_offset_x, -20);
        assert_eq!(other.camera_chroma_key_color, "#0000FF");
        assert_eq!(other.camera_chroma_key_similarity_pct, 40);
        // The main camera's box never reads the map.
        assert_eq!(own.camera_shape, CameraShape::Circle);
        assert_eq!(own.camera_zoom, 180);
    }

    #[test]
    fn the_two_camera_presets_keep_their_wire_names() {
        for (preset, wire, vertical) in [
            (LayoutPreset::DualSplit, "dual-split", false),
            (LayoutPreset::CameraPip, "camera-pip", false),
            (LayoutPreset::VerticalDualSplit, "vertical-dual-split", true),
            (LayoutPreset::VerticalCameraPip, "vertical-camera-pip", true),
        ] {
            assert_eq!(serde_json::to_value(&preset).unwrap(), wire);
            assert!(preset.shows_two_cameras());
            assert_eq!(preset.is_vertical(), vertical);
        }
        assert!(!LayoutPreset::CameraOnly.shows_two_cameras());
        assert_eq!(other_camera_source_id("camera:b"), "source:camera:camera:b");
        assert!(is_other_camera_source_id("source:camera:camera:b"));
        assert!(!is_other_camera_source_id(MAIN_CAMERA_SOURCE_ID));
    }

    #[test]
    fn a_status_keeps_its_wire_names() {
        let status = CamerasStatus {
            revision: 3,
            cameras: vec![PoolCameraStatus {
                camera_id: "camera:b".to_string(),
                name: Some("Overhead".to_string()),
                state: PoolCameraState::Running,
                reason: Some(PoolCameraReason::UsbShared {
                    other_camera_id: Some("camera:a".to_string()),
                    suspected: false,
                }),
                main: false,
                ready: true,
                on_stream: false,
                mode: Some(PoolCameraMode {
                    width: 1280,
                    height: 720,
                    fps: 30,
                }),
                full_mode: Some(PoolCameraMode {
                    width: 1920,
                    height: 1080,
                    fps: 30,
                }),
                background_limit: Some(2),
                held_ms: 80,
                too_slow: true,
            }],
        };
        let wire = serde_json::to_value(&status).unwrap();
        assert_eq!(
            wire,
            json!({
                "revision": 3,
                "cameras": [{
                    "cameraId": "camera:b",
                    "name": "Overhead",
                    "state": "running",
                    "reason": { "code": "usb-shared", "otherCameraId": "camera:a" },
                    "main": false,
                    "ready": true,
                    "onStream": false,
                    "mode": { "width": 1280, "height": 720, "fps": 30 },
                    "fullMode": { "width": 1920, "height": 1080, "fps": 30 },
                    "backgroundLimit": 2,
                    "heldMs": 80,
                    "tooSlow": true,
                }],
            })
        );
        assert_eq!(
            serde_json::from_value::<CamerasStatus>(wire).unwrap(),
            status
        );
    }

    #[test]
    fn every_reason_has_a_code() {
        for (reason, wire) in [
            (
                PoolCameraReason::UsbFull {
                    other_camera_ids: vec!["camera:a".to_string()],
                    suspected: false,
                },
                json!({ "code": "usb-full", "otherCameraIds": ["camera:a"] }),
            ),
            (
                PoolCameraReason::UsbShared {
                    other_camera_id: None,
                    suspected: true,
                },
                json!({ "code": "usb-shared", "suspected": true }),
            ),
            (PoolCameraReason::InUse, json!({ "code": "in-use" })),
            (PoolCameraReason::Unplugged, json!({ "code": "unplugged" })),
            (
                PoolCameraReason::Permission,
                json!({ "code": "permission" }),
            ),
            (
                PoolCameraReason::Stalled { continuity: true },
                json!({ "code": "stalled", "continuity": true }),
            ),
            (
                PoolCameraReason::LentToTalkShow,
                json!({ "code": "lent-to-talk-show" }),
            ),
            (PoolCameraReason::CameraOff, json!({ "code": "camera-off" })),
            (
                PoolCameraReason::BackgroundLimit { limit: 1 },
                json!({ "code": "background-limit", "limit": 1 }),
            ),
            (
                PoolCameraReason::Failed { detail: None },
                json!({ "code": "failed" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&reason).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<PoolCameraReason>(wire).unwrap(),
                reason
            );
        }
    }

    #[test]
    fn a_refusal_reads_back_from_its_code() {
        for refusal in CameraCutRefusal::ALL {
            assert_eq!(CameraCutRefusal::from_code(refusal.code()), Some(refusal));
        }
        assert_eq!(CameraCutRefusal::from_code("invalid-params"), None);
    }

    #[test]
    fn a_sync_check_keeps_its_wire_names() {
        let done = CameraSyncCheckStatus {
            check: 2,
            phase: CameraSyncPhase::Done,
            claps: 3,
            cameras: vec![
                CameraSyncResult {
                    camera_id: "camera:a".to_string(),
                    delay_ms: Some(-4),
                    miss: None,
                },
                CameraSyncResult {
                    camera_id: "camera:b".to_string(),
                    delay_ms: None,
                    miss: Some(CameraSyncMiss::Unseen),
                },
            ],
            failure: None,
        };
        let failed = CameraSyncCheckStatus {
            check: 3,
            phase: CameraSyncPhase::Failed,
            failure: Some(CameraSyncFailure::TooFewClaps),
            ..CameraSyncCheckStatus::default()
        };
        for (status, wire) in [
            (
                done,
                json!({ "check": 2, "phase": "done", "claps": 3, "cameras": [
                    { "cameraId": "camera:a", "delayMs": -4 },
                    { "cameraId": "camera:b", "miss": "unseen" },
                ] }),
            ),
            (
                failed,
                json!({
                    "check": 3, "phase": "failed", "claps": 0,
                    "failure": { "code": "too-few-claps" },
                }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&status).unwrap(), wire);
            let read: CameraSyncCheckStatus = serde_json::from_value(wire).unwrap();
            assert_eq!(read, status);
        }
    }

    #[test]
    fn a_ready_camera_needs_only_its_id() {
        let camera: ReadyCamera =
            serde_json::from_value(json!({ "cameraId": "camera:a" })).unwrap();
        assert_eq!(camera.background, None);
        assert!(!camera.mirror);
        assert_eq!(
            serde_json::to_value(&camera).unwrap(),
            json!({ "cameraId": "camera:a" })
        );
        let wire = json!({ "cameraId": "camera:a", "delayMs": 120, "trimMs": -20 });
        let timed: ReadyCamera = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!((timed.delay_ms, timed.trim_ms), (Some(120), -20));
        assert_eq!(serde_json::to_value(&timed).unwrap(), wire);
    }
}

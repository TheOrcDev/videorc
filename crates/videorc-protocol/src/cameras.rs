//! Plan 279 M2b and M3: Ready cameras (several cameras open at once, one on
//! air) and the hot cut between them.
//!
//! Methods:
//! - `cameras.ready.set` ([`CamerasReadySetParams`]) answers [`CamerasStatus`].
//!   The list is the whole truth: a camera that leaves it is closed unless it
//!   is the main camera. Its order is the strip's order.
//! - `cameras.status` (no params) answers [`CamerasStatus`].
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
//! A scene needs nothing of its own here: the layout it sends names its camera
//! in `sources.cameraId`, and a ready one is taken as it runs.
//!
//! Event: `cameras.status.changed` carries a whole [`CamerasStatus`], sent when
//! something in it changed and at most about once a second for rates.
//!
//! The backend keeps no list on disk: no camera opens until the app asks, so
//! the app sends `cameras.ready.set` again after every backend start.

use serde::{Deserialize, Serialize};

use crate::{CameraBackground, VideoSettings};

/// One open camera's small picture, over HTTP; see the module's text.
pub const CAMERA_PICTURE_ROUTE: &str = "/cameras/latest.bmp";

/// Local cameras that can be ready at once. The SRT Camera comes on top.
pub const MAX_READY_LOCAL_CAMERAS: usize = 4;

/// `cameras.ready.set` with more than [`MAX_READY_LOCAL_CAMERAS`] local
/// cameras, or more than one SRT Camera. Nothing changes.
pub const CAMERAS_TOO_MANY_CODE: &str = "too-many-cameras";
/// `cameras.ready.set` naming one camera twice. Nothing changes.
pub const CAMERAS_DUPLICATE_CODE: &str = "duplicate-camera";

/// One camera the creator keeps ready.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReadyCamera {
    pub camera_id: String,
    /// This camera's own background effect. It runs in the camera's session
    /// while it is only ready, so a cut to it never shows a raw frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<CameraBackground>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraCutParams {
    pub camera_id: String,
}

/// The cut is committed: every output shows the camera from the same tick on.
/// The camera is now the main camera, for this scene and the next ones, until
/// another cut or a scene that names a different camera.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CameraCutResult {
    pub camera_id: String,
    /// `false` when it already was the main camera: nothing was done.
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
    fn a_ready_camera_needs_only_its_id() {
        let camera: ReadyCamera =
            serde_json::from_value(json!({ "cameraId": "camera:a" })).unwrap();
        assert_eq!(camera.background, None);
        assert!(!camera.mirror);
        assert_eq!(
            serde_json::to_value(&camera).unwrap(),
            json!({ "cameraId": "camera:a" })
        );
    }
}

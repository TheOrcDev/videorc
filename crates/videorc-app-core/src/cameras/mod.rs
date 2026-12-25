//! Several cameras (plan 279): which ones stay ready, what each one is doing,
//! and cutting between them. Pure rules and words; the backend holds the
//! cameras. [`view`] is what Sources' Ready cameras list and the strip under
//! the Preview draw.

use videorc_protocol::{Device, DeviceKind};

pub use videorc_protocol::cameras::{
    CameraCutRefusal, CamerasStatus, MAX_READY_LOCAL_CAMERAS as MAX_READY, PoolCameraMode as Mode,
    PoolCameraReason as Reason, PoolCameraState as State, PoolCameraStatus, ReadyCamera,
};

pub mod close_up;
pub mod copy;
pub mod ids;
pub mod options;
pub mod pictures;
pub mod sync;
pub mod sync_check;
pub mod sync_copy;
pub mod view;

pub use close_up::{CameraCloseUp, CloseUps};
pub use view::{ReadyCamerasView, ReadyCloseUp, ReadyRow, StripCamera, StripView};

/// The backend's event for every change; it carries the whole status.
pub const CHANGED_EVENT: &str = "cameras.status.changed";
pub const STATUS_METHOD: &str = "cameras.status";
pub const SET_READY_METHOD: &str = "cameras.ready.set";
pub const CUT_METHOD: &str = "compositor.cameraCut";

/// One camera, with the name the app shows for it.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraEntry {
    pub id: String,
    pub name: String,
    pub state: State,
    /// Kept ready, in this order.
    pub ready: bool,
    /// The camera the scenes show; a cut moves it.
    pub main: bool,
    /// In what viewers see now.
    pub on_stream: bool,
    /// What it sends now; none until the first picture.
    pub mode: Option<Mode>,
    pub reason: Option<Reason>,
    /// How many cameras can have a background effect, while this one can't
    /// be given one.
    pub background_limit: Option<u32>,
    /// The Studio's camera, ready or not: the backend names none until one
    /// is kept ready.
    pub in_use: bool,
    /// Its close-up, a second framing to cut to.
    pub close_up: Option<CameraCloseUp>,
    /// The main camera shows in its close-up now.
    pub in_close_up: bool,
}

/// "1080p", from the shorter side.
fn size_of(mode: Mode) -> String {
    format!("{}p", mode.width.min(mode.height))
}

impl CameraEntry {
    pub fn size_label(&self) -> Option<String> {
        self.mode.map(size_of)
    }

    pub fn is_lowered(&self) -> bool {
        self.state == State::Running && matches!(self.reason, Some(Reason::UsbShared { .. }))
    }

    /// Off because its background effect has no place, not on its way.
    pub fn is_kept_off(&self) -> bool {
        self.state == State::Closed && matches!(self.reason, Some(Reason::BackgroundLimit { .. }))
    }

    /// Closed with the others while the streamer has the camera off.
    pub fn is_turned_off(&self) -> bool {
        self.state == State::Closed && self.reason == Some(Reason::CameraOff)
    }
}

/// The cameras the backend holds, in their order, then every other camera
/// that is connected (not ready), each camera once, whichever of its two ids
/// is held. A camera's name is the status's, else the
/// device's. Their close-ups are [`CloseUps::put_on`]'s.
pub fn entries(status: &CamerasStatus, devices: &[Device]) -> Vec<CameraEntry> {
    let device_name = |id: &str| ids::connected(devices, id).map(|device| device.name.clone());
    let held = status.cameras.iter().map(|camera| CameraEntry {
        id: camera.camera_id.clone(),
        name: camera
            .name
            .clone()
            .or_else(|| device_name(&camera.camera_id))
            .unwrap_or_else(|| copy::UNNAMED.to_string()),
        state: camera.state,
        ready: camera.ready || camera.main,
        main: camera.main,
        on_stream: camera.on_stream,
        mode: camera.mode,
        reason: camera.reason.clone(),
        background_limit: camera.background_limit,
        in_use: camera.main,
        close_up: None,
        in_close_up: false,
    });
    let others = devices
        .iter()
        .filter(|device| device.kind == DeviceKind::Camera)
        .filter(|device| {
            !status
                .cameras
                .iter()
                .any(|camera| ids::goes_by(device, &camera.camera_id))
        })
        .map(|device| CameraEntry {
            id: device.id.clone(),
            name: device.name.clone(),
            state: State::Closed,
            ready: false,
            main: false,
            on_stream: false,
            mode: None,
            reason: None,
            background_limit: None,
            in_use: false,
            close_up: None,
            in_close_up: false,
        });
    held.chain(others).collect()
}

/// Whether `next` replaces `kept`: a late answer never undoes a newer event.
/// A new backend counts from the start again, so the caller drops what it
/// kept when the connection goes.
pub fn is_newer(kept: Option<&CamerasStatus>, next: &CamerasStatus) -> bool {
    kept.is_none_or(|kept| next.revision >= kept.revision)
}

/// The ready list with one camera switched, in the strip's order: a new one
/// goes last. The main camera is always in it (a cut away from a main camera
/// that isn't would close it).
pub fn ready_ids_after(entries: &[CameraEntry], id: &str, ready: bool) -> Vec<String> {
    let mut ids: Vec<String> = entries
        .iter()
        .filter(|camera| camera.ready && (camera.id != id || ready || camera.main))
        .map(|camera| camera.id.clone())
        .collect();
    if ready && !ids.iter().any(|known| known == id) {
        ids.push(id.to_string());
    }
    ids
}

/// Why a cut can't happen: the warning's title and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutRefusal {
    pub title: String,
    pub detail: Option<String>,
}

/// A refused cut to `camera` in words. `all` names the cameras its reason is
/// about.
pub fn cut_refusal(
    refusal: CameraCutRefusal,
    camera: &CameraEntry,
    all: &[CameraEntry],
) -> CutRefusal {
    let name = camera.name.as_str();
    let (title, detail) = match refusal {
        CameraCutRefusal::Starting => (copy::still_starting(name), None),
        CameraCutRefusal::Paused => (copy::is_paused(name), view::reason_line(camera, all)),
        CameraCutRefusal::NotReady | CameraCutRefusal::Failed => {
            (copy::not_ready(name), view::reason_line(camera, all))
        }
        CameraCutRefusal::SceneHasNoCamera => (copy::SCENE_HAS_NO_CAMERA.to_string(), None),
        CameraCutRefusal::AlreadyInScene => (copy::already_in_scene(name), None),
        CameraCutRefusal::LentToTalkShow => (copy::in_the_room(name), None),
    };
    CutRefusal { title, detail }
}

//! Plan 279 M10: the cameras one Windows D3D11 session draws.
//!
//! The session reads its main camera beside the scene it commits
//! (`WindowsLiveSources`). The scene's other cameras are found here by the
//! device each box names, the way the shared compositor finds them
//! ([`bind_other_cameras`]). Only cameras a scene shows are read, so one that
//! is merely ready costs no upload.
use std::time::Duration;

use crate::compositor::{OtherLiveCamera, bind_other_cameras};
use crate::frame_store::FrameHandle;
use crate::preview_camera::{PreviewCameraFrameSource, PreviewCameraPixelFormat};
use crate::protocol::{Scene, SceneSource, SceneSourceKind};
use crate::state::AppState;
use videorc_protocol::cameras::is_other_camera_source_id;

/// The main camera's upload.
pub(crate) const MAIN_CAMERA_UPLOAD_ID: u64 = 2;
/// The other cameras' uploads, one after the other. The last ids in use:
/// nothing comes after them.
pub(crate) const OTHER_CAMERA_UPLOAD_ID_BASE: u64 = 80;
/// A camera whose newest frame is older than this has stopped: its box is left
/// out.
const CAMERA_FRAME_MAX_AGE: Duration = Duration::from_millis(1500);

type CameraFrame = FrameHandle<PreviewCameraPixelFormat>;

/// What the scene plan needs to know about a camera's frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CameraPicture {
    pub(crate) upload_id: u64,
    pub(crate) camera_id: Option<String>,
    pub(crate) dimensions: (u32, u32),
}

/// One camera's upload for this tick. The revision changes with the frame and
/// is never used twice in a session, whichever camera an upload id carries.
#[derive(Debug, Clone)]
pub(crate) struct CameraUpload {
    pub(crate) picture: CameraPicture,
    pub(crate) revision: u64,
    pub(crate) frame: CameraFrame,
}

/// The upload a camera box draws. An other camera's box draws the camera it
/// names or nothing, never the main one in its place.
pub(crate) fn picture_for<'a>(
    pictures: &'a [CameraPicture],
    source: &SceneSource,
) -> Option<&'a CameraPicture> {
    if is_other_camera_source_id(&source.id) {
        pictures
            .iter()
            .find(|picture| picture.camera_id.is_some() && picture.camera_id == source.device_id)
    } else {
        main_picture(pictures)
    }
}

pub(crate) fn main_picture(pictures: &[CameraPicture]) -> Option<&CameraPicture> {
    pictures
        .iter()
        .find(|picture| picture.upload_id == MAIN_CAMERA_UPLOAD_ID)
}

/// The cameras of one session, kept from tick to tick.
#[derive(Debug, Default)]
pub(crate) struct SessionCameras {
    main: Option<OtherLiveCamera>,
    /// The camera a cut took off the main box, for the box it may have moved
    /// to.
    left_main: Option<OtherLiveCamera>,
    others: Vec<OtherLiveCamera>,
    uploaded: Vec<(u64, u64, CameraFrame)>,
    last_revision: u64,
}

impl SessionCameras {
    /// The main camera from this tick on. Another capture starts without a
    /// frame, so no picture of the previous one is drawn as its own.
    pub(crate) fn set_main(&mut self, source: Option<PreviewCameraFrameSource>) {
        let identity = |source: &PreviewCameraFrameSource| {
            source
                .source_key()
                .cloned()
                .map(|key| (key, source.generation()))
        };
        let same = self.main.as_ref().and_then(|main| identity(&main.source))
            == source.as_ref().and_then(identity);
        let last_frame = match self.main.take() {
            Some(main) if same => main.last_frame,
            left => {
                self.left_main = left;
                None
            }
        };
        self.main = source.map(|source| OtherLiveCamera {
            camera_id: source
                .source_key()
                .map_or_else(String::new, |key| key.id.clone()),
            source,
            last_frame,
        });
    }

    /// Every camera `scenes` show, read once for this tick, the main one first.
    pub(crate) fn uploads<'a>(
        &mut self,
        state: &AppState,
        scenes: impl Iterator<Item = &'a Scene>,
    ) -> Vec<CameraUpload> {
        let named = scenes
            .flat_map(|scene| &scene.sources)
            .filter(|source| {
                source.visible
                    && source.kind == SceneSourceKind::Camera
                    && is_other_camera_source_id(&source.id)
            })
            .filter_map(|source| source.device_id.as_deref());
        let main_id = self.main.as_ref().and_then(camera_id);
        let left_main = self.left_main.take();
        self.others = bind_other_cameras(state, named, main_id.as_deref(), &self.others, || {
            left_main.clone()
        });
        if let Some(main) = self.main.as_mut() {
            main.read_frame();
        }
        let shown: Vec<_> = self
            .main
            .iter()
            .map(|main| (MAIN_CAMERA_UPLOAD_ID, main))
            .chain((OTHER_CAMERA_UPLOAD_ID_BASE..).zip(&self.others))
            .filter_map(|(upload_id, camera)| {
                let frame = camera.last_frame.clone().filter(frame_is_drawable)?;
                Some((upload_id, camera_id(camera), frame))
            })
            .collect();
        let uploads: Vec<_> = shown
            .into_iter()
            .map(|(upload_id, camera_id, frame)| CameraUpload {
                picture: CameraPicture {
                    upload_id,
                    camera_id,
                    dimensions: (frame.width, frame.height),
                },
                revision: self.revision(upload_id, &frame),
                frame,
            })
            .collect();
        self.uploaded = uploads
            .iter()
            .map(|upload| {
                (
                    upload.picture.upload_id,
                    upload.revision,
                    upload.frame.clone(),
                )
            })
            .collect();
        uploads
    }

    /// The revision `upload_id` carried last tick while it is still the same
    /// frame. The held handle keeps the frame's memory from being used again,
    /// so its address names it.
    fn revision(&mut self, upload_id: u64, frame: &CameraFrame) -> u64 {
        let held = self
            .uploaded
            .iter()
            .find(|(id, _, held)| *id == upload_id && std::ptr::eq(held.as_ptr(), frame.as_ptr()));
        match held {
            Some((_, revision, _)) => *revision,
            None => {
                self.last_revision += 1;
                self.last_revision
            }
        }
    }
}

fn camera_id(camera: &OtherLiveCamera) -> Option<String> {
    camera.source.source_key().map(|_| camera.camera_id.clone())
}

fn frame_is_drawable(frame: &CameraFrame) -> bool {
    frame.captured_at.elapsed() <= CAMERA_FRAME_MAX_AGE
        && frame.bytes.len() == frame.width as usize * frame.height as usize * 4
}

#[cfg(test)]
#[path = "windows_d3d11_cameras_tests.rs"]
mod tests;

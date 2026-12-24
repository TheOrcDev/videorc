//! The strip's small pictures: how each ready camera is asked for its newest
//! one ([`CAMERA_PICTURE_ROUTE`]). The answers read as the camera preview's
//! ([`read_camera_poll`](crate::studio::camera_background_frames::read_camera_poll)).
//! A camera's background effect is in the picture, and its mirror is not.

use std::time::Duration;

use videorc_protocol::cameras::CAMERA_PICTURE_ROUTE;

use crate::studio::room_frames::{FrameCursor, encode};

/// Often enough to see who is in front of which camera, and no more.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Twice the largest picture (a close-up's framing in Sources), for a sharp
/// one on Retina.
pub const MAX_WIDTH: u32 = 320;
pub const MAX_BYTES: usize = 1024 * 1024;

pub fn picture_path(token: &str, camera_id: &str, after: Option<&FrameCursor>) -> String {
    let mut path = format!(
        "{CAMERA_PICTURE_ROUTE}?token={}&cameraId={}&maxWidth={MAX_WIDTH}",
        encode(token),
        encode(camera_id)
    );
    if let Some(after) = after {
        path.push_str(&format!(
            "&afterGeneration={}&afterSequence={}",
            encode(&after.generation),
            after.sequence
        ));
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_is_asked_for_by_its_id() {
        assert_eq!(
            picture_path("t", "camera:usb 1", None),
            "/cameras/latest.bmp?token=t&cameraId=camera%3Ausb+1&maxWidth=320"
        );
        let after = FrameCursor {
            generation: "g1".into(),
            sequence: 7,
        };
        assert!(
            picture_path("t", "c", Some(&after)).ends_with("&afterGeneration=g1&afterSequence=7")
        );
    }
}

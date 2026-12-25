//! Every word about ready cameras and cutting between them (plan 279), in
//! `docs/ui-copy.md`'s voice. A camera is always called by its name.

use super::close_up::{Framing, Height, Place};

pub const READY_TITLE: &str = "Ready cameras";
pub const READY_DESCRIPTION: &str = "Ready cameras stay open, so you can cut between them at once. Their lights stay on, even while viewers don't see them. Choose up to 4. A close-up is a closer view of a camera, to cut to like a second one.";
pub const READY_EMPTY: &str = "No camera found";
pub const SET_KEYS: &str = "Set keys";
pub const TRY_AGAIN: &str = "Try again";
/// The switch of the camera the scenes show: it is always ready.
pub const MAIN_LOCKED: &str = "Your scenes use this camera, so it's always ready.";
pub const FULL_LOCKED: &str = "4 cameras are ready. Turn one off first.";

/// A camera the system gave no name.
pub const UNNAMED: &str = "Camera";
pub const SCENE_HAS_NO_CAMERA: &str = "This scene shows no camera";

pub const TWO_CAMERAS: &str = "Two cameras";
const TWO_CAMERAS_DESCRIPTION: &str =
    "Each takes half of the picture, or one sits in a corner of the other.";

/// `turns_on`: the camera that picking a layout opens, so no light comes on as
/// a surprise.
pub fn two_cameras_description(turns_on: Option<&str>) -> String {
    match turns_on {
        Some(name) => {
            format!("{TWO_CAMERAS_DESCRIPTION} Picking one turns on {name} and keeps it ready.")
        }
        None => TWO_CAMERAS_DESCRIPTION.to_string(),
    }
}

/// Under the two layouts with one camera connected.
pub const ONE_CAMERA: &str = "Connect a second camera to use these.";
pub const NO_MAIN_CAMERA: &str = "Choose a camera in Sources first.";
/// Which camera stands beside the main one, with three or more connected.
pub const SECOND_CAMERA: &str = "Second camera";
pub const ADD_CAMERA: &str = "Add camera";
/// Takes an added camera off a Freeform canvas.
pub const REMOVE_CAMERA: &str = "Remove camera";

pub const ADD_CLOSE_UP: &str = "Add close-up";
pub const FRAMING: &str = "Framing";
pub const PLACE_YOU: &str = "Place you";
/// How high the close-up looks.
pub const HEIGHT: &str = "Height";

pub fn framing(framing: Framing) -> &'static str {
    match framing {
        Framing::Medium => "Medium",
        Framing::Close => "Close",
        Framing::Closer => "Closer",
    }
}

pub fn place(place: Place) -> &'static str {
    match place {
        Place::LeftThird => "Left third",
        Place::Center => "Center",
        Place::RightThird => "Right third",
    }
}

pub fn height(height: Height) -> &'static str {
    match height {
        Height::Higher => "Higher",
        Height::Middle => "Middle",
        Height::Lower => "Lower",
    }
}

/// A camera's close-up, everywhere a camera is named.
pub fn close_up_name(name: &str) -> String {
    format!("{name}{CLOSE_UP_SUFFIX}")
}

/// What tells a close-up from its camera: a long name is cut before it.
pub const CLOSE_UP_SUFFIX: &str = ", close";

/// The button that adds it, for a screen reader.
pub fn add_close_up(name: &str) -> String {
    format!("Add a close-up of {name}")
}

pub fn remove_close_up(name: &str) -> String {
    format!("Remove {}", close_up_name(name))
}

pub const STRIP_LABEL: &str = "Cameras";
pub const ON_STREAM: &str = "On stream";
/// The second camera of a scene with two: a cut never moves it.
pub const ALSO_ON_STREAM: &str = "Also on stream";
pub const READY: &str = "Ready";
pub const STARTING: &str = "Starting…";
pub const PAUSED: &str = "Paused";
pub const NOT_OPEN: &str = "Can't open";
pub const OFF: &str = "Off";

pub fn keep_ready_name(name: &str) -> String {
    format!("Keep {name} ready")
}

/// ⌘K's row and the strip's tooltip.
pub fn cut_to(name: &str) -> String {
    format!("Cut to {name}")
}

/// Settings → Shortcuts' row for a place on the strip.
pub fn cut_key(position: usize) -> String {
    format!("Cut to camera {position}")
}

/// "A", "A and B", "A, B and C"; none known is "another device".
pub fn names(names: &[String]) -> String {
    match names {
        [] => "another device".into(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// What to try. Never a promise: on a computer with one USB controller every
/// port shares it.
const USB_ADVICE: &str = "Another USB port may help, or a USB 3 camera.";

pub fn usb_shared(name: &str, others: &[String], size: &str, suspected: bool) -> String {
    let shares = if suspected { "may share" } else { "shares" };
    format!(
        "{name} {shares} USB bandwidth with {}, so it runs at {size}. {USB_ADVICE}",
        self::names(others)
    )
}

/// `suspected`: it sends nothing and the system doesn't say why.
pub fn usb_full(name: &str, others: &[String], suspected: bool) -> String {
    if suspected {
        return no_picture(name, cfg!(target_os = "windows"));
    }
    format!(
        "{name} can't open because the USB connection it shares with {} is full. {USB_ADVICE}",
        self::names(others)
    )
}

/// A capture card without a signal sends nothing either. Windows gives the
/// same error when another app has the camera; macOS shares it, and Linux says
/// so ([`in_use`]).
fn no_picture(name: &str, may_be_in_use: bool) -> String {
    let causes = if may_be_in_use {
        "Another app may be using it, it may have no signal, or its USB connection may be full."
    } else {
        "Check that it has a signal, or its USB connection may be full."
    };
    format!("{name} sends no picture. {causes} {USB_ADVICE}")
}

pub fn in_use(name: &str) -> String {
    format!("Another app is using {name}. Close that app, then try again.")
}

pub fn unplugged(name: &str) -> String {
    format!("{name} isn't connected. Plug it in to use it.")
}

/// Kept off, never shown without its background: `limit` other cameras have
/// theirs.
pub fn background_limit(name: &str, limit: u32) -> String {
    let many = match limit {
        1 => "one camera at a time",
        2 => "two cameras at a time",
        3 => "three cameras at a time",
        _ => "as many cameras as they can",
    };
    format!(
        "{name} is off because background effects run on {many}. Turn off another camera's background to use it."
    )
}

pub const PERMISSION: &str =
    "Videorc isn't allowed to use the camera. Allow it in Settings → Permissions.";

pub fn phone_stalled(name: &str) -> String {
    format!(
        "{name} stopped sending a picture. The iPhone may be locked, on a call or too far away."
    )
}

pub fn stalled(name: &str) -> String {
    format!("{name} stopped sending a picture. Check its cable and power.")
}

pub fn failed(name: &str) -> String {
    format!(
        "Couldn't open {name}. Try again. If it keeps happening, export a support bundle from Health."
    )
}

pub fn not_ready(name: &str) -> String {
    format!("{name} isn't ready")
}

pub fn still_starting(name: &str) -> String {
    format!("{name} is still starting")
}

pub fn is_paused(name: &str) -> String {
    format!("{name} is paused")
}

pub fn already_in_scene(name: &str) -> String {
    format!("{name} is already in this scene")
}

pub fn in_the_room(name: &str) -> String {
    format!("{name} is in the talk show")
}

/// A switch in Ready cameras the backend never took.
pub const COULDNT_CHANGE_READY: &str = "Couldn't change the ready cameras";

pub fn couldnt_change_background(name: Option<&str>) -> String {
    match name {
        Some(name) => format!("Couldn't change {name}'s background"),
        None => "Couldn't change the camera's background".into(),
    }
}

/// Under it, when a blur or a picture didn't reach the camera.
pub const ROOM_MAY_SHOW: &str = "Your room may still show. Try again in a second.";

pub fn couldnt_cut(name: &str) -> String {
    format!("Couldn't cut to {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_without_a_picture_may_be_in_another_app_only_on_windows() {
        assert_eq!(
            no_picture("Desk camera", true),
            "Desk camera sends no picture. Another app may be using it, it may have no signal, or its USB connection may be full. Another USB port may help, or a USB 3 camera."
        );
        assert_eq!(
            no_picture("Desk camera", false),
            "Desk camera sends no picture. Check that it has a signal, or its USB connection may be full. Another USB port may help, or a USB 3 camera."
        );
        assert_eq!(
            usb_full("Desk camera", &[], true),
            no_picture("Desk camera", cfg!(target_os = "windows"))
        );
    }
}

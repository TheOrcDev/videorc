//! Blind spots (plan 283): an outline on the real screen of what the camera
//! covers in the viewers' picture. Viewers never see it.
//!
//! The backend says where (`blindSpots.changed`, in desktop coordinates).
//! This module is the rest of the rules without a window: when an outline may
//! show ([`Model`]), its lines ([`outline`]), its pixels where the platform
//! wants a bitmap ([`raster`]) and its words ([`copy`]).

pub mod copy;
pub mod model;
pub mod outline;
pub mod raster;

pub use model::{CaptureView, Model, Plan};
pub use videorc_protocol::{BlindSpot, BlindSpotRect, BlindSpotShape, BlindSpotsStatus};

pub const SET_METHOD: &str = "blindSpots.set";
/// The app's answer to [`BlindSpotsStatus::hold`]: its outline is dark.
pub const CLEARED_METHOD: &str = "blindSpots.cleared";
/// The backend's event for every change.
pub const CHANGED_EVENT: &str = "blindSpots.changed";
/// The switch's key in `ui-local.json`; "on" or "off". Missing is off.
pub const UI_LOCAL_KEY: &str = "videorc.blindSpots";

/// Whether the app draws an outline on `platform` (as Node names it). No
/// control, ⌘K row or shortcut shows where it doesn't.
pub fn drawn_on(platform: &str) -> bool {
    matches!(platform, "darwin" | "win32")
}

pub fn stored(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

pub fn from_stored(value: Option<&str>) -> bool {
    value == Some("on")
}

/// Whether the scene a capture config describes shows a screen or a window: its
/// layout draws one, one is picked, and it is neither off nor hidden in the
/// scene. A leftover `testPattern` doesn't count: a picked screen wins over it.
pub fn scene_shows_screen(config: &serde_json::Value) -> bool {
    let picked = |key: &str| {
        config["sources"][key]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty())
    };
    crate::scenes::v2::layout_shows_screen(&config["layout"])
        && config["layout"]["sourceVisibility"]["capture"] != false
        && config["sources"]["captureOff"] != true
        && (picked("screenId") || picked("windowId"))
}

/// A backend answer or event as the status, if it is one.
pub fn parse_status(value: &serde_json::Value) -> Option<BlindSpotsStatus> {
    serde_json::from_value(value.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn it_is_off_until_someone_turned_it_on() {
        assert!(!from_stored(None));
        assert!(!from_stored(Some("")));
        assert!(!from_stored(Some("true")));
        for on in [false, true] {
            assert_eq!(from_stored(Some(stored(on))), on);
        }
    }

    #[test]
    fn a_scene_shows_a_screen_when_its_layout_draws_the_picked_one() {
        let shows = |preset: &str, sources: serde_json::Value| {
            scene_shows_screen(&json!({
                "layout": { "layoutPreset": preset },
                "sources": sources,
            }))
        };
        assert!(shows("screen-camera", json!({ "screenId": "screen:1" })));
        assert!(shows("screen-camera", json!({ "windowId": "window:7" })));
        // Screen set to Off in Sources.
        assert!(!shows("screen-camera", json!({ "cameraId": "camera:1" })));
        assert!(!shows("screen-camera", json!({ "screenId": null })));
        // The Camera only scene keeps the picked screen, and doesn't draw it.
        assert!(!shows("camera-only", json!({ "screenId": "screen:1" })));
        // Off during a session, before the picked screen is cleared.
        assert!(!shows(
            "screen-camera",
            json!({ "screenId": "screen:1", "captureOff": true })
        ));
        // The backend draws the picked screen, whatever this flag still says.
        assert!(shows(
            "screen-camera",
            json!({ "screenId": "screen:1", "testPattern": true })
        ));
    }

    #[test]
    fn a_screen_hidden_in_the_scene_is_not_shown() {
        let shows = |visibility: serde_json::Value| {
            scene_shows_screen(&json!({
                "layout": {
                    "layoutPreset": "screen-camera",
                    "sourceVisibility": visibility,
                },
                "sources": { "screenId": "screen:1" },
            }))
        };
        assert!(!shows(json!({ "camera": true, "capture": false })));
        assert!(shows(json!({ "camera": false, "capture": true })));
        assert!(shows(json!(null)));
    }

    #[test]
    fn linux_has_no_outline() {
        assert!(drawn_on("darwin") && drawn_on("win32"));
        assert!(!drawn_on("linux"));
    }

    #[test]
    fn the_backend_status_parses() {
        let status = parse_status(&json!({
            "enabled": true,
            "sourceId": "screen:screencapturekit:1",
            "spots": [{
                "frame": { "x": 1.0, "y": 2.0, "width": 30.0, "height": 40.0 },
                "covered": { "x": 1.0, "y": 2.0, "width": 20.0, "height": 40.0 },
                "shape": { "kind": "rounded", "radius": 6.0 }
            }]
        }))
        .expect("a status");
        assert_eq!(
            status.spots[0].shape,
            BlindSpotShape::Rounded { radius: 6.0 }
        );
        assert!(
            parse_status(&json!({ "enabled": false }))
                .unwrap()
                .spots
                .is_empty()
        );
        assert_eq!(parse_status(&json!({ "nope": 1 })), None);
    }
}

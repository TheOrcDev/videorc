//! Blind spots' words. It is a guide, never a promise: no copy here says it
//! protects or guarantees anything.

use super::model::Model;

/// The feature's name, on the Studio's switch, in ⌘K and in the glossary.
pub const NAME: &str = "Blind spots";
pub const SETTINGS_LABEL: &str = "Blind spots settings";
/// The popover's first line.
pub const WHAT_LINE: &str = "Outlines the part of your screen that your camera covers for viewers. They never see the outline.";
/// The popover's button, and the shortcut's own label.
pub const PEEK_BUTTON: &str = "Show for 3 seconds";
pub const PEEK_LABEL: &str = "Show blind spots for 3 seconds";
pub const PALETTE_ON: &str = "Turn on Blind spots";
pub const PALETTE_OFF: &str = "Turn off Blind spots";

/// macOS 15 and later: other apps capture any window they like.
pub const OTHER_APPS_LINE: &str =
    "Another app that shares your screen, such as Zoom or OBS, can show the outline.";

/// The switch's tooltip.
pub fn tooltip(on: bool) -> &'static str {
    if on {
        "Stop outlining what your camera covers"
    } else {
        "Outline what your camera covers while you record or go live"
    }
}

/// What the popover says about right now.
pub fn status_line(model: &Model, lit: bool) -> &'static str {
    if lit {
        "Showing on your screen now."
    } else if !model.capture().live {
        "Add a screen or window to the scene to use it."
    } else if model.status().enabled && model.status().spots.is_empty() {
        "Your camera isn't covering the screen right now."
    } else if model.wanted() {
        "Waiting until the outline is hidden from your recording."
    } else if model.is_on() {
        "Shows while you record or go live."
    } else {
        "Off."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blind_spots::{BlindSpot, BlindSpotsStatus, CaptureView};
    use crate::desktop::capture_state::MainCaptureState;

    #[test]
    fn the_line_says_what_is_true_now() {
        let mut model = Model::new(true);
        assert!(status_line(&model, false).starts_with("Add a screen"));
        model.set_capture(CaptureView {
            live: true,
            source_id: Some("screen:1".into()),
            ..CaptureView::default()
        });
        model.set_status(BlindSpotsStatus {
            enabled: true,
            ..BlindSpotsStatus::default()
        });
        assert!(status_line(&model, false).contains("isn't covering"));
        model.set_status(BlindSpotsStatus {
            enabled: true,
            source_id: Some("screen:1".into()),
            spots: vec![BlindSpot::default()],
        });
        assert_eq!(
            status_line(&model, false),
            "Shows while you record or go live."
        );
        model.set_session(MainCaptureState::Recording);
        assert!(status_line(&model, false).starts_with("Waiting"));
        assert_eq!(status_line(&model, true), "Showing on your screen now.");
    }

    #[test]
    fn nothing_promises_protection() {
        for words in [
            WHAT_LINE,
            OTHER_APPS_LINE,
            PEEK_LABEL,
            tooltip(true),
            tooltip(false),
        ] {
            let words = words.to_lowercase();
            for claim in ["protect", "guarantee", "always", "private"] {
                assert!(!words.contains(claim), "{words}");
            }
            assert!(!words.contains('\u{2014}'), "no em dash: {words}");
        }
    }
}

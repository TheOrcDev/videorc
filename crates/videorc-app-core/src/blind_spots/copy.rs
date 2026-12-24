//! Blind spots' words. It is a guide, never a promise: no copy here says it
//! protects or guarantees anything.

use super::model::Model;

/// The feature's name, on the Studio's switch, in ⌘K and in the glossary.
pub const NAME: &str = "Blind spots";
pub const SETTINGS_LABEL: &str = "Blind spots settings";
/// The popover's first line.
pub const WHAT_LINE: &str = "Outlines the part of your screen that your camera covers for viewers. They never see the outline.";
/// The popover's three buttons (the owner's words).
pub const TURN_ON: &str = "Turn on";
pub const TURN_OFF: &str = "Turn off";
pub const LOOK_LONG_BUTTON: &str = "Show 10 seconds";
pub const LOOK_SHORT_BUTTON: &str = "Show 3 seconds";
/// The looks in ⌘K; the shorter one is the shortcut's own label too.
pub const LOOK_LONG_LABEL: &str = "Show blind spots for 10 seconds";
pub const LOOK_SHORT_LABEL: &str = "Show blind spots for 3 seconds";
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
        "Outline what your camera covers until you turn it off"
    }
}

/// What the popover says about right now.
pub fn status_line(model: &Model, lit: bool) -> &'static str {
    if lit && model.is_on() {
        "Showing on your screen until you turn it off."
    } else if lit {
        "Showing on your screen now."
    } else if model.status().hold.is_some() {
        "Hidden until you stop: this quality can't leave the outline out."
    } else if !model.has_screen() {
        "Show a screen or window in the scene to use it."
    } else if model.status().enabled && model.status().spots.is_empty() {
        "Your camera isn't covering the screen right now."
    } else if model.wanted() {
        "Waiting until the outline is hidden from your recording."
    } else {
        "Off."
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blind_spots::{BlindSpot, BlindSpotsStatus, CaptureView};

    #[test]
    fn the_line_says_what_is_true_now() {
        let mut model = Model::new(true);
        assert!(status_line(&model, false).starts_with("Show a screen"));
        model.set_capture(CaptureView {
            live: true,
            source_id: Some("screen:1".into()),
            ..CaptureView::default()
        });
        // Screen is off in the scene, and its capture still runs.
        for on in [true, false] {
            model.set_on(on);
            assert!(status_line(&model, false).starts_with("Show a screen"));
        }
        model.set_on(true);
        model.set_scene_shows_screen(true);
        model.set_status(BlindSpotsStatus {
            enabled: true,
            ..BlindSpotsStatus::default()
        });
        assert!(status_line(&model, false).contains("isn't covering"));
        model.set_status(BlindSpotsStatus {
            enabled: true,
            source_id: Some("screen:1".into()),
            spots: vec![BlindSpot::default()],
            hold: None,
        });
        assert!(status_line(&model, false).starts_with("Waiting"));
        assert!(status_line(&model, true).ends_with("until you turn it off."));
        model.set_on(false);
        assert_eq!(status_line(&model, true), "Showing on your screen now.");
        assert_eq!(status_line(&model, false), "Off.");
        model.set_status(BlindSpotsStatus {
            enabled: true,
            hold: Some(1),
            ..BlindSpotsStatus::default()
        });
        assert!(status_line(&model, false).starts_with("Hidden until you stop"));
    }

    #[test]
    fn nothing_promises_protection() {
        for words in [
            WHAT_LINE,
            OTHER_APPS_LINE,
            LOOK_LONG_LABEL,
            LOOK_SHORT_LABEL,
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

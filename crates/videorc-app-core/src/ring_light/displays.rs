//! Which screen the ring light lights.
//!
//! 1. The Studio's camera is the computer's built-in camera: the built-in
//!    display.
//! 2. Otherwise the main display (Apple's Edge Light does the same).
//! 3. Once the streamer picks a screen, that pick (by display identity) wins,
//!    and while it is disconnected the light is lost, not moved.

use std::fmt;

/// A display's identity: on macOS the display's uuid
/// (`CGDisplayCreateUUIDFromDisplayID`), stable across launches and
/// rearrangements.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayId(String);

impl DisplayId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DisplayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One connected screen, as the presenter reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenInfo {
    pub id: DisplayId,
    /// The name the system gives it ("Studio Display", "Built-in Retina
    /// Display").
    pub name: String,
    pub builtin: bool,
    /// The main display (the one with the menu bar).
    pub main: bool,
    /// Its size in points.
    pub size: (f64, f64),
    /// Points to pixels.
    pub scale: f64,
    /// How far past its standard white it can light, as a multiple of
    /// it: EDR's potential headroom on macOS, 1.0 for a screen without
    /// extended range (and on Linux and Windows).
    pub headroom: f64,
}

/// What the light should light now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Screen(DisplayId),
    /// The picked screen is not connected.
    Missing(DisplayId),
    /// No screen at all (every display asleep or gone).
    NoScreens,
}

/// The screen for these screens, the streamer's pick and whether the
/// Studio's camera is built in (`None` when not known: no camera, or a
/// backend that does not say).
pub fn target_display(
    screens: &[ScreenInfo],
    pick: Option<&DisplayId>,
    camera_builtin: Option<bool>,
) -> Target {
    if let Some(pick) = pick {
        return if screens.iter().any(|screen| &screen.id == pick) {
            Target::Screen(pick.clone())
        } else {
            Target::Missing(pick.clone())
        };
    }
    if camera_builtin == Some(true)
        && let Some(builtin) = screens.iter().find(|screen| screen.builtin)
    {
        return Target::Screen(builtin.id.clone());
    }
    screens
        .iter()
        .find(|screen| screen.main)
        .or_else(|| screens.first())
        .map(|screen| Target::Screen(screen.id.clone()))
        .unwrap_or(Target::NoScreens)
}

/// The screen the camera is on, for "Your camera is on this screen.": the
/// built-in display for a built-in camera, else nothing (an external
/// camera's screen is not known).
pub fn camera_screen(screens: &[ScreenInfo], camera_builtin: Option<bool>) -> Option<&DisplayId> {
    if camera_builtin != Some(true) {
        return None;
    }
    screens
        .iter()
        .find(|screen| screen.builtin)
        .map(|screen| &screen.id)
}

/// The name to show for `id`, if it is connected.
pub fn screen_name<'a>(screens: &'a [ScreenInfo], id: &DisplayId) -> Option<&'a str> {
    screens
        .iter()
        .find(|screen| &screen.id == id)
        .map(|screen| screen.name.as_str())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn screen(id: &str, builtin: bool, main: bool) -> ScreenInfo {
        ScreenInfo {
            id: DisplayId::new(id),
            name: format!("{id} display"),
            builtin,
            main,
            size: (1512.0, 982.0),
            scale: 2.0,
            headroom: 1.0,
        }
    }

    fn laptop_and_studio() -> Vec<ScreenInfo> {
        vec![screen("studio", false, true), screen("laptop", true, false)]
    }

    #[test]
    fn a_built_in_camera_lights_the_built_in_display() {
        assert_eq!(
            target_display(&laptop_and_studio(), None, Some(true)),
            Target::Screen(DisplayId::new("laptop"))
        );
    }

    #[test]
    fn an_external_or_unknown_camera_lights_the_main_display() {
        for camera in [Some(false), None] {
            assert_eq!(
                target_display(&laptop_and_studio(), None, camera),
                Target::Screen(DisplayId::new("studio")),
                "{camera:?}"
            );
        }
        // A built-in camera on a Mac with its lid closed: no built-in
        // display, so the main one.
        let lid_closed = vec![screen("studio", false, true)];
        assert_eq!(
            target_display(&lid_closed, None, Some(true)),
            Target::Screen(DisplayId::new("studio"))
        );
        // No main flag at all: the first screen.
        let unflagged = vec![screen("a", false, false), screen("b", false, false)];
        assert_eq!(
            target_display(&unflagged, None, None),
            Target::Screen(DisplayId::new("a"))
        );
    }

    #[test]
    fn a_stored_pick_wins_and_is_missing_while_disconnected() {
        let pick = DisplayId::new("studio");
        assert_eq!(
            target_display(&laptop_and_studio(), Some(&pick), Some(true)),
            Target::Screen(pick.clone()),
            "the pick beats the built-in camera's rule"
        );
        let laptop_only = vec![screen("laptop", true, true)];
        assert_eq!(
            target_display(&laptop_only, Some(&pick), Some(true)),
            Target::Missing(pick)
        );
        assert_eq!(target_display(&[], None, None), Target::NoScreens);
    }

    #[test]
    fn the_camera_screen_is_known_only_for_a_built_in_camera() {
        let screens = laptop_and_studio();
        assert_eq!(
            camera_screen(&screens, Some(true)),
            Some(&DisplayId::new("laptop"))
        );
        assert_eq!(camera_screen(&screens, Some(false)), None);
        assert_eq!(camera_screen(&screens, None), None);
        assert_eq!(
            screen_name(&screens, &DisplayId::new("studio")),
            Some("studio display")
        );
        assert_eq!(screen_name(&screens, &DisplayId::new("gone")), None);
    }
}

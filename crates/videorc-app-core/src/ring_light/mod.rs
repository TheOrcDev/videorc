//! Ring light (plan 263): a frame of soft white light along the edges of one
//! monitor, drawn by Videorc over every other app while its main window is
//! open, to light the streamer's face.
//!
//! This is the model, pure and without GPUI (slice R1): the settings kept on
//! this device ([`settings`]), the state machine ([`state`]), the warmth
//! colour ([`color`]), the band geometry ([`geometry`]), which screen it
//! lights ([`displays`]) and the flash limiter ([`flash`]). The app's
//! controller drives one platform presenter from it.

pub mod auto_on;
pub mod color;
pub mod displays;
pub mod flash;
pub mod geometry;
pub mod recede;
pub mod settings;
pub mod state;

pub use auto_on::{AutoOn, AutoOnStep};
pub use color::{Warmth, kelvin_to_srgb, warmth_word};
pub use displays::{DisplayId, ScreenInfo, Target, target_display};
pub use flash::FlashLimiter;
pub use geometry::{
    BandLayout, Corner, CornerPiece, Edge, EdgeRect, Rect, band_coverage, band_layout,
    coverage_strips, strips,
};
pub use settings::{Edges, RingLightSettings};
pub use state::{ARMING_TIMEOUT, Exclusion, RingLight, RingLightState};

use std::time::Duration;

/// The fade on show and hide (`motion::presence`'s budget).
pub const FADE: Duration = Duration::from_millis(100);

/// The feature's name, as the UI and the glossary write it.
pub const NAME: &str = "Ring light";

/// What a presenter draws: the warmth colour, the brightness (the colour's
/// opacity at the screen edge), the band's width and the lit edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub rgb: [f32; 3],
    pub brightness: f32,
    pub width: f32,
    pub edges: Edges,
}

impl Look {
    pub fn of(settings: &RingLightSettings) -> Self {
        let settings = settings.clone().clamped();
        Self {
            rgb: kelvin_to_srgb(settings.warmth_kelvin),
            brightness: settings.brightness,
            width: settings.width,
            edges: settings.edges,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_follows_the_settings_clamped() {
        let look = Look::of(&RingLightSettings {
            brightness: 3.0,
            warmth_kelvin: 6500,
            ..RingLightSettings::default()
        });
        assert_eq!(look.rgb, [1.0, 1.0, 1.0]);
        assert_eq!(look.brightness, settings::MAX_BRIGHTNESS);
        assert_eq!(look.width, settings::DEFAULT_WIDTH);
        assert_eq!(look.edges, Edges::ALL);
    }
}

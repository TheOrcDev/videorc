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
pub use color::{Warmth, kelvin_to_srgb, srgb_to_linear, warmth_word};
pub use displays::{DisplayId, ScreenInfo, Target, target_display};
pub use flash::FlashLimiter;
pub use geometry::{
    BandLayout, Corner, CornerPiece, Edge, EdgeRect, Rect, band_coverage, band_layout, band_pixels,
    coverage_strips, strips,
};
pub use settings::{Edges, RingLightSettings};
pub use state::{ARMING_TIMEOUT, Exclusion, RingLight, RingLightState};

use std::time::Duration;

/// The fade on show and hide (`motion::presence`'s budget).
pub const FADE: Duration = Duration::from_millis(100);

/// The feature's name, as the UI and the glossary write it.
pub const NAME: &str = "Ring light";

/// From this brightness up, a screen with extended range (EDR on macOS)
/// lights past its standard white, so the top of the slider is all the
/// light the screen can give (owner, 12-15: "much lighter when max light is
/// turned on"). At and below it, and on any screen without extended range,
/// the brightness is the colour's opacity as before. The default
/// brightness sits on it, so the default look is unchanged.
pub const BOOST_FROM: f32 = 0.80;

/// What a presenter draws: the warmth colour, the brightness (the colour's
/// opacity at the screen edge, see [`Look::intensity`]), the band's width
/// and the lit edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub rgb: [f32; 3],
    pub brightness: f32,
    pub width: f32,
    pub edges: Edges,
    /// The top of the slider may reach past the screen's standard white
    /// ([`BOOST_FROM`]). Off for the capture smoke's marker colour, which
    /// must stay the exact colour it is searched for.
    pub boost: bool,
}

impl Look {
    pub fn of(settings: &RingLightSettings) -> Self {
        let settings = settings.clone().clamped();
        Self {
            rgb: kelvin_to_srgb(settings.warmth_kelvin),
            brightness: settings.brightness,
            width: settings.width,
            edges: settings.edges,
            boost: true,
        }
    }

    /// The light's strength at the screen edge, as a multiple of the
    /// screen's standard white, on a screen whose extended range reaches
    /// `headroom` times it (1.0 or less, or not a number: none). Up to
    /// [`BOOST_FROM`] it is the brightness; from there to the top of the
    /// slider it rises in a straight line to `headroom`. With no extended
    /// range that line is the brightness itself, so nothing changes there.
    /// At most 1.0 a presenter draws the colour at this opacity; above it,
    /// opaque in extended range.
    pub fn intensity(&self, headroom: f64) -> f32 {
        // `NaN.clamp` is NaN, which would pass every test below and reach
        // the presenter as an extended gain (Neon review of #3133).
        let brightness = if self.brightness.is_finite() {
            self.brightness
                .clamp(settings::MIN_BRIGHTNESS, settings::MAX_BRIGHTNESS)
        } else {
            settings::DEFAULT_BRIGHTNESS
        };
        let headroom = if headroom.is_finite() {
            headroom.max(1.0) as f32
        } else {
            1.0
        };
        if !self.boost || headroom <= 1.0 || brightness <= BOOST_FROM {
            return brightness;
        }
        let along = (brightness - BOOST_FROM) / (settings::MAX_BRIGHTNESS - BOOST_FROM);
        BOOST_FROM + along * (headroom - BOOST_FROM)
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
        assert!(look.boost);
    }

    fn at(brightness: f32) -> Look {
        Look::of(&RingLightSettings {
            brightness,
            ..RingLightSettings::default()
        })
    }

    #[test]
    fn without_extended_range_the_intensity_is_the_brightness() {
        for headroom in [1.0, 0.5, 0.0, f64::NAN, f64::INFINITY] {
            for brightness in [0.1, 0.5, BOOST_FROM, 0.9, 1.0] {
                let intensity = at(brightness).intensity(headroom);
                assert!(
                    (intensity - brightness).abs() < 1e-6,
                    "{brightness} at {headroom}: {intensity}"
                );
            }
        }
    }

    #[test]
    fn the_top_of_the_slider_reaches_the_screens_headroom() {
        // The owner's built-in display reported a potential of 5.0.
        assert!((at(1.0).intensity(5.0) - 5.0).abs() < 1e-6);
        assert!((at(0.9).intensity(5.0) - (BOOST_FROM + 0.5 * (5.0 - BOOST_FROM))).abs() < 1e-5);
        // At and below the knee nothing changes, the default included.
        assert_eq!(
            at(settings::DEFAULT_BRIGHTNESS).intensity(5.0),
            settings::DEFAULT_BRIGHTNESS
        );
        assert_eq!(at(0.5).intensity(16.0), 0.5);
        // It only ever rises with the slider.
        let mut last = 0.0;
        for step in 10..=100 {
            let intensity = at(step as f32 / 100.0).intensity(3.2);
            assert!(intensity >= last, "{step}: {intensity} < {last}");
            last = intensity;
        }
    }

    #[test]
    fn a_brightness_that_is_not_a_number_reads_as_the_default() {
        for brightness in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let look = Look {
                brightness,
                ..at(1.0)
            };
            assert_eq!(look.intensity(5.0), settings::DEFAULT_BRIGHTNESS);
        }
    }

    #[test]
    fn the_marker_never_boosts() {
        let marker = Look {
            boost: false,
            ..at(1.0)
        };
        assert_eq!(marker.intensity(5.0), 1.0);
    }
}

//! Ring light (plan 263): a frame of soft white light along the edges of one
//! monitor, drawn by Videorc over every other app while its main window is
//! open, to light the streamer's face.
//!
//! This is the model, pure and without GPUI (slice R1): the settings kept on
//! this device ([`settings`]), the state machine ([`state`]), the warmth
//! colour ([`color`]), the band geometry ([`geometry`]), which screen it
//! lights ([`displays`]) and the flash limiter ([`flash`]). The app's
//! controller drives one platform presenter from it.

pub mod color;
pub mod displays;
pub mod flash;
pub mod geometry;
pub mod settings;
pub mod state;

pub use color::{Warmth, kelvin_to_srgb, warmth_word};
pub use displays::{DisplayId, ScreenInfo, Target, target_display};
pub use flash::FlashLimiter;
pub use geometry::{BandLayout, Corner, CornerPiece, Edge, EdgeRect, Rect, band_layout, strips};
pub use settings::{Edges, RingLightSettings};
pub use state::{ARMING_TIMEOUT, Exclusion, RingLight, RingLightState};

use std::time::Duration;

/// The fade on show and hide (`motion::presence`'s budget).
pub const FADE: Duration = Duration::from_millis(100);

/// The feature's name, as the UI and the glossary write it.
pub const NAME: &str = "Ring light";

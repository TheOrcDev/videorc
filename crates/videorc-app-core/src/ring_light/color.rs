//! The warmth colour: a colour temperature in kelvin as an sRGB colour, with
//! 6500 K as white, and the word the popover shows for it.
//!
//! The curve is Tanner Helland's fit of the black-body colours, normalised
//! so 6500 K is exactly white: the ring light can only be as bright as the
//! display's white, and a "cool" light bluer than white would only dim it.

/// The warmth range the settings allow.
pub const MIN_KELVIN: u32 = 2700;
pub const MAX_KELVIN: u32 = 6500;
pub const DEFAULT_KELVIN: u32 = 4500;

/// Below this the light reads as Warm.
const NEUTRAL_FROM: u32 = 3800;
/// From this the light reads as Cool.
const COOL_FROM: u32 = 5200;

/// The warmth band, as words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warmth {
    Warm,
    Neutral,
    Cool,
}

impl Warmth {
    pub fn of(kelvin: u32) -> Self {
        if kelvin < NEUTRAL_FROM {
            Warmth::Warm
        } else if kelvin < COOL_FROM {
            Warmth::Neutral
        } else {
            Warmth::Cool
        }
    }

    /// The word after the Warmth label.
    pub fn word(self) -> &'static str {
        match self {
            Warmth::Warm => "Warm",
            Warmth::Neutral => "Neutral",
            Warmth::Cool => "Cool",
        }
    }
}

/// The word the popover shows after "Warmth".
pub fn warmth_word(kelvin: u32) -> &'static str {
    Warmth::of(kelvin).word()
}

/// Helland's fit, in 0 to 255 per channel (unclamped above).
fn black_body(kelvin: f64) -> [f64; 3] {
    let t = kelvin / 100.0;
    let red = if t <= 66.0 {
        255.0
    } else {
        329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2)
    };
    let green = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [red, green, blue].map(|channel| channel.clamp(0.0, 255.0))
}

/// The colour of `kelvin` (clamped to the allowed range) as sRGB channels in
/// 0 to 1, with 6500 K white.
pub fn kelvin_to_srgb(kelvin: u32) -> [f32; 3] {
    let kelvin = kelvin.clamp(MIN_KELVIN, MAX_KELVIN);
    let white = black_body(f64::from(MAX_KELVIN));
    let colour = black_body(f64::from(kelvin));
    std::array::from_fn(|channel| (colour[channel] / white[channel]).clamp(0.0, 1.0) as f32)
}

/// One sRGB channel (0 to 1) in linear light, as extended-range colour
/// spaces take it (the macOS presenter's EDR colour).
pub fn srgb_to_linear(channel: f32) -> f32 {
    // `NaN.clamp` is NaN: a channel that is not a number is black.
    if !channel.is_finite() {
        return 0.0;
    }
    let channel = channel.clamp(0.0, 1.0);
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 0.01
    }

    #[test]
    fn linear_light_keeps_black_and_white_and_darkens_the_middle() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(f32::NAN), 0.0);
        assert_eq!(srgb_to_linear(f32::INFINITY), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert!(close(srgb_to_linear(0.5), 0.214), "{}", srgb_to_linear(0.5));
        assert!(close(srgb_to_linear(0.02), 0.02 / 12.92));
        // The default warmth's channels.
        let neutral = kelvin_to_srgb(DEFAULT_KELVIN).map(srgb_to_linear);
        assert!(close(neutral[0], 1.0) && close(neutral[1], 0.702) && close(neutral[2], 0.522));
    }

    #[test]
    fn six_thousand_five_hundred_is_white() {
        assert_eq!(kelvin_to_srgb(6500), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn the_colour_at_the_three_named_warmths() {
        let warm = kelvin_to_srgb(2700);
        assert!(close(warm[0], 1.0), "{warm:?}");
        assert!(close(warm[1], 0.656), "{warm:?}");
        assert!(close(warm[2], 0.350), "{warm:?}");

        let neutral = kelvin_to_srgb(4500);
        assert!(close(neutral[0], 1.0), "{neutral:?}");
        assert!(close(neutral[1], 0.856), "{neutral:?}");
        assert!(close(neutral[2], 0.750), "{neutral:?}");

        // Warmer is always less blue and less green.
        assert!(warm[2] < neutral[2] && neutral[2] < 1.0);
        assert!(warm[1] < neutral[1] && neutral[1] < 1.0);
    }

    #[test]
    fn out_of_range_is_clamped() {
        assert_eq!(kelvin_to_srgb(1000), kelvin_to_srgb(2700));
        assert_eq!(kelvin_to_srgb(10_000), kelvin_to_srgb(6500));
    }

    #[test]
    fn the_words_follow_the_bands() {
        assert_eq!(warmth_word(2700), "Warm");
        assert_eq!(warmth_word(3799), "Warm");
        assert_eq!(warmth_word(3800), "Neutral");
        assert_eq!(warmth_word(DEFAULT_KELVIN), "Neutral");
        assert_eq!(warmth_word(5199), "Neutral");
        assert_eq!(warmth_word(5200), "Cool");
        assert_eq!(warmth_word(6500), "Cool");
    }
}

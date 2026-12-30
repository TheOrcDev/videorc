//! The camera look (brightness, contrast, saturation) over a row of pixels:
//! `camera_look_rgb`'s own sums, several pixels at a time.
//!
//! It stays in `f64`. A look often lands whole pictures exactly between two
//! values (brightness 0.1 adds 25.5 to every channel), where the smallest
//! error rounds the other way.

use crate::protocol::CameraLook;

/// 1/255 in two parts. The first has few enough bits for its product with a
/// byte to be exact, so the sum of both products rounds once.
const PER_BYTE_HIGH: f64 = f64::from_bits((1.0_f64 / 255.0).to_bits() & !0xFFF);
const PER_BYTE_LOW: f64 = (1.0 - 255.0 * PER_BYTE_HIGH) / 255.0;

/// `value / 255.0` for a whole `value` in 0..=255, without the division, which
/// is most of the cost.
#[inline(always)]
const fn unit(value: f64) -> f64 {
    value * PER_BYTE_HIGH + value * PER_BYTE_LOW
}

const _: () = {
    let mut value = 0.0;
    while value <= 255.0 {
        assert!(unit(value).to_bits() == (value / 255.0).to_bits());
        value += 1.0;
    }
};

/// `value.round()` for a value in 0..=255.
#[inline(always)]
fn round_byte(value: f64) -> u64 {
    // At 2^52 a double has no fraction bits: the sum rounds to the nearest
    // whole number, a half to the even one, and its low bits are that number.
    const WHOLE: f64 = (1_u64 << 52) as f64;
    let shifted = value + WHOLE;
    let half_went_down = value - (shifted - WHOLE) >= 0.5;
    (shifted.to_bits() & 0x1FF) + u64::from(half_went_down)
}

/// Grades every pixel of `pixels`, whose red and blue are at byte `R` and `B`.
/// The fourth byte stays.
pub(super) fn grade_row<const R: usize, const B: usize>(pixels: &mut [u8], look: CameraLook) {
    if look.is_neutral() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU reports AVX2.
        return unsafe { grade_row_avx2::<R, B>(pixels, look) };
    }
    grade_row_portable::<R, B>(pixels, look);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn grade_row_avx2<const R: usize, const B: usize>(pixels: &mut [u8], look: CameraLook) {
    grade_row_portable::<R, B>(pixels, look);
}

#[inline(always)]
fn grade_row_portable<const R: usize, const B: usize>(pixels: &mut [u8], look: CameraLook) {
    // One straight line of sums per pixel, whole pixels in and out: the
    // compiler then does several pixels at once.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let word = u32::from_le_bytes(*pixel);
        let channel = |index: usize| unit(f64::from((word >> (8 * index) & 0xFF) as i32));
        let (red, green, blue) = (channel(R), channel(1), channel(B));
        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        let base = luma + look.brightness + (look.contrast - 1.0) * (luma - 0.5);
        let graded = |value: f64, index: usize| {
            let value = base + look.saturation * (value - luma);
            round_byte(value.clamp(0.0, 1.0) * 255.0) << (8 * index)
        };
        let graded = graded(red, R) | graded(green, 1) | graded(blue, B);
        *pixel = (word & 0xFF00_0000 | graded as u32).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(brightness: f64, contrast: f64, saturation: f64) -> CameraLook {
        CameraLook {
            brightness,
            contrast,
            saturation,
        }
    }

    /// `camera_look_rgb` as the look was defined, one pixel at a time.
    fn alone(rgb: [u8; 3], look: CameraLook) -> [u8; 3] {
        let rgb = rgb.map(|value| f64::from(value) / 255.0);
        let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        rgb.map(|value| {
            let value = y
                + look.brightness
                + (look.contrast - 1.0) * (y - 0.5)
                + look.saturation * (value - y);
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        })
    }

    /// Noise, every grey, and every value of each channel by itself.
    fn pixels() -> Vec<u8> {
        let mut state = 0x2545_f491_u32;
        let mut pixels: Vec<u8> = (0..8000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state >> 8) as u8
            })
            .collect();
        for value in 0..=255 {
            pixels.extend([value, value, value, 255]);
            pixels.extend([value, 0, 0, 0]);
            pixels.extend([0, value, 0, 16]);
            pixels.extend([0, 0, value, value]);
        }
        pixels
    }

    fn check<const R: usize, const B: usize>(
        name: &str,
        grade: impl Fn(&mut [u8], CameraLook),
        look: CameraLook,
    ) {
        let before = pixels();
        let mut graded = before.clone();
        grade(&mut graded, look);
        for (before, graded) in before
            .as_chunks::<4>()
            .0
            .iter()
            .zip(graded.as_chunks::<4>().0)
        {
            let [r, g, b] = alone([before[R], before[1], before[B]], look);
            let mut expected = *before;
            (expected[R], expected[1], expected[B]) = (r, g, b);
            assert_eq!(*graded, expected, "{name} {before:?} {look:?}");
        }
    }

    #[test]
    fn a_graded_row_is_every_pixel_graded_alone() {
        for look in [
            // Every channel of every pixel lands on a half.
            look(0.1, 1.0, 1.0),
            look(-0.1, 1.0, 1.0),
            look(0.5, 1.0, 1.0),
            look(0.0, 1.5, 1.0),
            look(0.0, 1.0, 0.0),
            look(0.08, 1.24, 0.71),
            look(-0.25, 0.5, 2.0),
            look(1.0, 2.0, 2.0),
            look(-1.0, 0.0, 0.0),
        ] {
            check::<2, 0>("bgra", grade_row::<2, 0>, look);
            check::<0, 2>("rgba", grade_row::<0, 2>, look);
            check::<2, 0>("portable bgra", grade_row_portable::<2, 0>, look);
            check::<0, 2>("portable rgba", grade_row_portable::<0, 2>, look);
        }
    }

    #[test]
    fn a_row_of_any_length_is_graded_to_its_end() {
        let look = look(0.08, 1.24, 0.71);
        let before = pixels();
        for length in 0..40 {
            let mut row = before[..length * 4].to_vec();
            grade_row::<2, 0>(&mut row, look);
            for (before, graded) in before.as_chunks::<4>().0.iter().zip(row.as_chunks::<4>().0) {
                let [r, g, b] = alone([before[2], before[1], before[0]], look);
                assert_eq!(*graded, [b, g, r, before[3]], "{length}");
            }
        }
    }

    #[test]
    fn no_look_leaves_the_row_alone() {
        let before = pixels();
        let mut row = before.clone();
        grade_row::<2, 0>(&mut row, CameraLook::default());
        assert_eq!(row, before);
    }
}

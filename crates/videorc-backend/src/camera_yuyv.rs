//! Issue #2947: the Windows camera FFmpeg pipes packed 4:2:2 (YUYV) and the
//! backend turns it into BGRA here, instead of FFmpeg converting to BGRA.
//!
//! FFmpeg's own YUYV -> BGRA conversion plus its decode copy was most of the
//! camera FFmpeg's CPU (32% of a core at 1080p30 on a Core Ultra 7 P-core,
//! against 14% for the same capture piped as YUYV), and BGRA is twice the
//! bytes through the pipe. The AVX2 kernel below converts a 1080p frame in
//! about 0.55 ms on one thread.
//!
//! The math is what FFmpeg applied before: an untagged DirectShow frame is
//! BT.601 video range, and the scale filter's
//! `out_color_matrix=bt601:out_range=tv` brings any other frame there before
//! it reaches the pipe (MJPEG's full range, or a mode DirectShow tags BT.709
//! or full range), so this one matrix is right for every frame.
//! Against FFmpeg's BGRA the bytes differ by at most 3 (FFmpeg's fast path
//! rounds; this is 16.16 fixed point).

// BT.601, video range, 16.16 fixed point:
// R = 1.1644 (Y - 16) + 1.5960 (V - 128)
// G = 1.1644 (Y - 16) - 0.3918 (U - 128) - 0.8130 (V - 128)
// B = 1.1644 (Y - 16) + 2.0172 (U - 128)
const Y_SCALE: i32 = 76_309;
const R_CR: i32 = 104_597;
const G_CB: i32 = -25_675;
const G_CR: i32 = -53_279;
const B_CB: i32 = 132_201;
const ROUND: i32 = 1 << 15;

/// The bytes one packed 4:2:2 frame takes: two per pixel.
pub(crate) fn yuyv_frame_len(width: u32, height: u32) -> Option<usize> {
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(2)
}

/// Converts a whole YUYV frame (`Y0 Cb Y1 Cr`, rows of `width * 2` bytes,
/// no padding) into BGRA (`width * 4` bytes a row, alpha 255). `width` must
/// be even. Runs on the calling thread: one camera frame is well under a
/// millisecond with AVX2, and waking a pool would cost more CPU than it saves.
pub(crate) fn yuyv_bt601_video_to_bgra(src: &[u8], width: usize, height: usize, out: &mut [u8]) {
    debug_assert!(width.is_multiple_of(2), "YUYV rows hold whole pixel pairs");
    let src_row = width * 2;
    let out_row = width * 4;
    if src_row == 0 || out_row == 0 {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;
    for (src, out) in src
        .chunks_exact(src_row)
        .zip(out.chunks_exact_mut(out_row))
        .take(height)
    {
        let done = if avx2 {
            #[cfg(target_arch = "x86_64")]
            // SAFETY: the CPU reported AVX2 just above.
            unsafe {
                yuyv_to_bgra_row_avx2(src, out)
            }
            #[cfg(not(target_arch = "x86_64"))]
            0
        } else {
            0
        };
        yuyv_to_bgra_row_scalar(&src[done * 2..], &mut out[done * 4..]);
    }
}

/// The scalar reference for one row: one chroma pair per two pixels.
fn yuyv_to_bgra_row_scalar(src: &[u8], out: &mut [u8]) {
    for (pair, pixels) in src.chunks_exact(4).zip(out.chunks_exact_mut(8)) {
        let cb = i32::from(pair[1]) - 128;
        let cr = i32::from(pair[3]) - 128;
        let r_add = R_CR * cr + ROUND;
        let g_add = G_CB * cb + G_CR * cr + ROUND;
        let b_add = B_CB * cb + ROUND;
        for (pixel, y) in pixels.chunks_exact_mut(4).zip([pair[0], pair[2]]) {
            let luma = Y_SCALE * (i32::from(y) - 16);
            pixel[0] = ((luma + b_add) >> 16).clamp(0, 255) as u8;
            pixel[1] = ((luma + g_add) >> 16).clamp(0, 255) as u8;
            pixel[2] = ((luma + r_add) >> 16).clamp(0, 255) as u8;
            pixel[3] = 255;
        }
    }
}

/// The AVX2 kernel for one row: eight pixels (16 packed bytes) per step, the
/// same 32-bit integer arithmetic as the scalar reference, so the bytes are
/// identical. Returns how many pixels it converted; the scalar reference
/// takes the tail.
///
/// # Safety
/// The CPU must have AVX2 (`is_x86_feature_detected!("avx2")`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn yuyv_to_bgra_row_avx2(src: &[u8], out: &mut [u8]) -> usize {
    use std::arch::x86_64::*;
    let pixels = (src.len() / 2).min(out.len() / 4);
    let blocks = pixels / 8;
    // SAFETY (for every intrinsic below): each load reads 16 bytes at
    // `block * 16`, under `pixels * 2 <= src.len()`, and each store writes 32
    // bytes at `block * 32`, under `pixels * 4 <= out.len()`.
    unsafe {
        let y_scale = _mm256_set1_epi32(Y_SCALE);
        let y_bias = _mm256_set1_epi32(16);
        let c_bias = _mm256_set1_epi32(128);
        let r_cr = _mm256_set1_epi32(R_CR);
        let g_cb = _mm256_set1_epi32(G_CB);
        let g_cr = _mm256_set1_epi32(G_CR);
        let b_cb = _mm256_set1_epi32(B_CB);
        let round = _mm256_set1_epi32(ROUND);
        let zero = _mm256_setzero_si256();
        let max = _mm256_set1_epi32(255);
        let alpha = _mm256_set1_epi32(0xFF00_0000_u32 as i32);
        // Eight pixels are `Y0 Cb0 Y1 Cr0 ... Y6 Cb3 Y7 Cr3`: the lumas are
        // the even bytes, and each chroma byte serves the two pixels around it.
        let take_y = _mm_setr_epi8(0, 2, 4, 6, 8, 10, 12, 14, -1, -1, -1, -1, -1, -1, -1, -1);
        let take_cb = _mm_setr_epi8(1, 1, 5, 5, 9, 9, 13, 13, -1, -1, -1, -1, -1, -1, -1, -1);
        let take_cr = _mm_setr_epi8(3, 3, 7, 7, 11, 11, 15, 15, -1, -1, -1, -1, -1, -1, -1, -1);
        let clamp = |value: __m256i| {
            _mm256_max_epi32(_mm256_min_epi32(_mm256_srai_epi32::<16>(value), max), zero)
        };
        for block in 0..blocks {
            let packed = _mm_loadu_si128(src.as_ptr().add(block * 16) as *const __m128i);
            let luma = _mm256_add_epi32(
                _mm256_mullo_epi32(
                    _mm256_sub_epi32(
                        _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, take_y)),
                        y_bias,
                    ),
                    y_scale,
                ),
                round,
            );
            let cb = _mm256_sub_epi32(
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, take_cb)),
                c_bias,
            );
            let cr = _mm256_sub_epi32(
                _mm256_cvtepu8_epi32(_mm_shuffle_epi8(packed, take_cr)),
                c_bias,
            );
            let r = _mm256_add_epi32(luma, _mm256_mullo_epi32(r_cr, cr));
            let g = _mm256_add_epi32(
                luma,
                _mm256_add_epi32(_mm256_mullo_epi32(g_cb, cb), _mm256_mullo_epi32(g_cr, cr)),
            );
            let b = _mm256_add_epi32(luma, _mm256_mullo_epi32(b_cb, cb));
            let pixel = _mm256_or_si256(
                _mm256_or_si256(clamp(b), _mm256_slli_epi32::<8>(clamp(g))),
                _mm256_or_si256(_mm256_slli_epi32::<16>(clamp(r)), alpha),
            );
            _mm256_storeu_si256(out.as_mut_ptr().add(block * 32) as *mut __m256i, pixel);
        }
    }
    blocks * 8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(src: &[u8], width: usize, height: usize) -> Vec<u8> {
        let mut out = vec![0; width * height * 4];
        yuyv_bt601_video_to_bgra(src, width, height, &mut out);
        out
    }

    /// One pixel pair of a flat colour, as BGRA.
    fn flat(y: u8, cb: u8, cr: u8) -> [u8; 4] {
        let out = convert(&[y, cb, y, cr], 2, 1);
        assert_eq!(out[..4], out[4..], "both pixels of a pair share the chroma");
        [out[0], out[1], out[2], out[3]]
    }

    #[test]
    fn video_range_black_white_and_grey() {
        assert_eq!(flat(16, 128, 128), [0, 0, 0, 255]);
        assert_eq!(flat(235, 128, 128), [255, 255, 255, 255]);
        assert_eq!(flat(126, 128, 128), [128, 128, 128, 255]);
        // Footroom and headroom clamp instead of wrapping.
        assert_eq!(flat(0, 128, 128), [0, 0, 0, 255]);
        assert_eq!(flat(255, 128, 128), [255, 255, 255, 255]);
    }

    #[test]
    fn bt601_primaries_land_on_their_channels() {
        // BT.601 video-range red, green and blue (the 100% colour bars).
        let [b, g, r, _] = flat(81, 90, 240);
        assert!(r >= 254 && g <= 1 && b <= 1, "red came out {r},{g},{b}");
        let [b, g, r, _] = flat(145, 54, 34);
        assert!(r <= 1 && g >= 254 && b <= 1, "green came out {r},{g},{b}");
        let [b, g, r, _] = flat(41, 240, 110);
        assert!(r <= 1 && g <= 1 && b >= 254, "blue came out {r},{g},{b}");
    }

    #[test]
    fn luma_is_per_pixel_and_chroma_per_pair() {
        let out = convert(&[16, 128, 235, 128], 2, 1);
        assert_eq!(out, [0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn simd_rows_match_the_scalar_reference_with_a_tail() {
        // 1918 wide: 239 whole AVX2 blocks and a six-pixel scalar tail.
        for width in [2usize, 8, 14, 16, 1918, 1920] {
            let height = 3;
            let src: Vec<u8> = (0..width * 2 * height)
                .map(|index| (index * 37 % 251) as u8)
                .collect();
            let fast = convert(&src, width, height);
            let mut reference = vec![0; width * height * 4];
            for (src, out) in src
                .chunks_exact(width * 2)
                .zip(reference.chunks_exact_mut(width * 4))
            {
                yuyv_to_bgra_row_scalar(src, out);
            }
            assert_eq!(fast, reference, "width {width}");
        }
    }

    #[test]
    fn frame_len_is_two_bytes_a_pixel() {
        assert_eq!(yuyv_frame_len(1920, 1080), Some(1920 * 1080 * 2));
        assert_eq!(yuyv_frame_len(u32::MAX, u32::MAX), None);
    }
}

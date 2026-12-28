//! The green screen's first step on the processor, one camera row at a time:
//! the colour the key judges, the key, and the block sums the keyed picture is
//! made of. `KeyedLevelPlane` runs it in bands of rows, so nothing the size of
//! the camera frame is held in between, and every bit is what the plain loops
//! gave (`keyed_plane_tests` pins it).
use super::{RgbaSource, SourcePixelFormat};
use crate::scene_geometry::{CHROMA_KEY_NEIGHBOURHOOD_WEIGHTS, ChromaKeyJudge};

const REACH: usize = CHROMA_KEY_NEIGHBOURHOOD_WEIGHTS.len() / 2;
const TAPS: usize = CHROMA_KEY_NEIGHBOURHOOD_WEIGHTS.len();

/// Runs `$portable`, compiled for AVX2 where the processor has it: the plain
/// loop, only wider.
macro_rules! widest {
    ($portable:ident($($name:ident: $kind:ty),*)) => {{
        #[cfg(target_arch = "x86_64")]
        {
            #[target_feature(enable = "avx2")]
            fn wide($($name: $kind),*) {
                $portable($($name),*);
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: the processor reports AVX2.
                return unsafe { wide($($name),*) };
            }
        }
        $portable($($name),*);
    }};
}

/// Where a source texel keeps red and blue.
fn red_and_blue(format: SourcePixelFormat) -> (usize, usize) {
    match format {
        SourcePixelFormat::Bgra => (2, 0),
        SourcePixelFormat::Rgba => (0, 2),
    }
}

/// `KeyJudgedPlane`'s sums (the `[1 4 6 4 1]²` neighbourhood over 256, plan
/// 229), row after row: only the five rows a sum needs are held. Channels stay
/// in the source's order; the fourth is unused.
pub(super) struct JudgedRows<'a> {
    source: &'a RgbaSource<'a>,
    width: usize,
    height: usize,
    /// One source row with its edge texels repeated.
    padded: Vec<u8>,
    /// Rows summed across; row `y` sits in slot `y % TAPS`.
    across: Vec<u16>,
    /// The next row to sum across.
    next: usize,
    sums: Vec<u16>,
}

impl<'a> JudgedRows<'a> {
    /// Ready for row `first` and the rows after it.
    pub(super) fn starting_at(source: &'a RgbaSource<'a>, first: usize) -> Self {
        let (width, height) = (source.width as usize, source.height as usize);
        Self {
            source,
            width,
            height,
            padded: vec![0; (width + 2 * REACH) * 4],
            across: vec![0; width * 4 * TAPS],
            next: first.saturating_sub(REACH),
            sums: vec![0; width * 4],
        }
    }

    /// Row `y`'s sums. Rows are asked for in order.
    pub(super) fn row(&mut self, y: usize) -> &[u16] {
        let row_len = self.width * 4;
        while self.next <= (y + REACH).min(self.height - 1) {
            let texels = &self.source.bytes[self.next * row_len..][..row_len];
            let edge = REACH * 4;
            self.padded[edge..edge + row_len].copy_from_slice(texels);
            for at in 0..REACH {
                self.padded[at * 4..][..4].copy_from_slice(&texels[..4]);
                self.padded[edge + row_len + at * 4..][..4].copy_from_slice(&texels[row_len - 4..]);
            }
            let slot = &mut self.across[(self.next % TAPS) * row_len..][..row_len];
            let padded = &self.padded;
            sum_across(std::array::from_fn(|tap| &padded[tap * 4..]), slot);
            self.next += 1;
        }
        let (across, last) = (&self.across, self.height - 1);
        sum_down(
            std::array::from_fn(|tap| {
                let row = (y + tap).saturating_sub(REACH).min(last);
                &across[(row % TAPS) * row_len..][..row_len]
            }),
            &mut self.sums,
        );
        &self.sums
    }
}

fn sum_across(taps: [&[u8]; TAPS], out: &mut [u16]) {
    widest!(weighted_sum_u8(taps: [&[u8]; TAPS], out: &mut [u16]))
}

fn sum_down(taps: [&[u16]; TAPS], out: &mut [u16]) {
    widest!(weighted_sum_u16(taps: [&[u16]; TAPS], out: &mut [u16]))
}

#[inline(always)]
fn weighted_sum_u8(taps: [&[u8]; TAPS], out: &mut [u16]) {
    weighted_sum(taps, out);
}

#[inline(always)]
fn weighted_sum_u16(taps: [&[u16]; TAPS], out: &mut [u16]) {
    weighted_sum(taps, out);
}

/// At most 255 × 256 in all, so a `u16` holds it. The wrapping sums say so to
/// a debug build, whose overflow checks would keep this to a value at a time.
#[inline(always)]
fn weighted_sum<T: Copy + Into<u16>>(taps: [&[T]; TAPS], out: &mut [u16]) {
    const WEIGHTS: [u16; TAPS] = {
        let mut weights = [0; TAPS];
        let mut at = 0;
        while at < TAPS {
            weights[at] = CHROMA_KEY_NEIGHBOURHOOD_WEIGHTS[at] as u16;
            at += 1;
        }
        weights
    };
    let len = out.len();
    let [a, b, c, d, e] = taps.map(|tap| &tap[..len]);
    for (i, out) in out.iter_mut().enumerate() {
        let weighted = |at: usize, value: T| WEIGHTS[at].wrapping_mul(value.into());
        *out = weighted(0, a[i])
            .wrapping_add(weighted(1, b[i]))
            .wrapping_add(weighted(2, c[i]))
            .wrapping_add(weighted(3, d[i]))
            .wrapping_add(weighted(4, e[i]));
    }
}

/// `judge.alpha` for every texel of a row of [`JudgedRows`] sums.
pub(super) fn judge_row(
    judge: &ChromaKeyJudge,
    format: SourcePixelFormat,
    sums: &[u16],
    alphas: &mut [u8],
) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2")
        && let Some(limits) = judge.limits()
    {
        // SAFETY: the processor reports AVX2.
        return unsafe { judge_row_avx2(judge, limits, format, sums, alphas) };
    }
    judge_texels(judge, format, sums, alphas);
}

#[inline(always)]
fn judge_texels(
    judge: &ChromaKeyJudge,
    format: SourcePixelFormat,
    sums: &[u16],
    alphas: &mut [u8],
) {
    let (red, blue) = red_and_blue(format);
    for (sum, alpha) in sums.as_chunks::<4>().0.iter().zip(alphas) {
        *alpha = judge.alpha([sum[red], sum[1], sum[blue]].map(|sum| f64::from(sum) / 256.0));
    }
}

/// Eight texels at a time. Almost all of them are far from every limit of the
/// key, and there `f32` is enough to say 0 or 255; a texel within
/// [`QUICK_MARGIN`] of a limit goes to [`ChromaKeyJudge::alpha`] itself.
///
/// The numbers are the key's times 65536: the sums are 256 times the colour and
/// the CbCr and luma weights are over 256. Up to there everything is a whole
/// number an `f32` holds exactly.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn judge_row_avx2(
    judge: &ChromaKeyJudge,
    limits: crate::scene_geometry::ChromaKeyLimits,
    format: SourcePixelFormat,
    sums: &[u16],
    alphas: &mut [u8],
) {
    use std::arch::x86_64::*;

    use crate::scene_geometry::chroma_key_saturation_floor;
    const UNIT: f32 = 65536.0;
    /// A hundredth of a colour step. The sums below are off by about a
    /// thousandth of that at most.
    const QUICK_MARGIN: f32 = 0.01 * UNIT;
    let weights = |red: i16, green: i16, blue: i16| match format {
        SourcePixelFormat::Rgba => {
            _mm256_set1_epi64x(i64::from_ne_bytes(texel_bytes([red, green, blue, 0])))
        }
        SourcePixelFormat::Bgra => {
            _mm256_set1_epi64x(i64::from_ne_bytes(texel_bytes([blue, green, red, 0])))
        }
    };
    let (cb_weights, cr_weights, luma_weights) = (
        weights(-43, -85, 128),
        weights(128, -107, -21),
        weights(77, 150, 29),
    );
    // The multiply is signed: sums go in less 32768. The CbCr weights add up
    // to 0, so that changes nothing there; the luma's add up to 256.
    let bias = _mm256_set1_epi16(i16::MIN);
    let luma_bias = _mm256_set1_epi32(32768 * 256);
    let all = |value: f32| _mm256_set1_ps(value);
    let (dir_cb, dir_cr) = (
        all(limits.direction.0 as f32),
        all(limits.direction.1 as f32),
    );
    let (cos_inside, cos_outside) = (
        all(limits.cos_inside as f32),
        all(limits.cos_outside as f32),
    );
    let (floor_min, ramp_ratio) = {
        let (floor, ramp) = chroma_key_saturation_floor(0.0);
        (floor, ramp / floor)
    };
    let floor_max = chroma_key_saturation_floor(255.0).0;
    let per_luma = all(crate::scene_geometry::CHROMA_KEY_SATURATION_FLOOR_PER_LUMA as f32);
    let (floor_min, floor_max) = (all(floor_min as f32 * UNIT), all(floor_max as f32 * UNIT));
    let floor_and_ramp = all(1.0 + ramp_ratio as f32);
    let margin = all(QUICK_MARGIN);

    let (blocks, sums_tail) = sums.as_chunks::<32>();
    let (alpha_blocks, _) = alphas.as_chunks_mut::<8>();
    for (sums, alphas) in blocks.iter().zip(alpha_blocks) {
        // SAFETY: 32 `u16`s are two 256-bit loads, which need no alignment.
        let (first, second) = unsafe {
            (
                _mm256_loadu_si256(sums.as_ptr().cast()),
                _mm256_loadu_si256(sums.as_ptr().add(16).cast()),
            )
        };
        let (first, second) = (
            _mm256_xor_si256(first, bias),
            _mm256_xor_si256(second, bias),
        );
        // Texels come out as 0 1 4 5 2 3 6 7.
        let dot = |weights| {
            _mm256_hadd_epi32(
                _mm256_madd_epi16(first, weights),
                _mm256_madd_epi16(second, weights),
            )
        };
        let cb = _mm256_cvtepi32_ps(dot(cb_weights));
        let cr = _mm256_cvtepi32_ps(dot(cr_weights));
        let luma = _mm256_cvtepi32_ps(_mm256_add_epi32(dot(luma_weights), luma_bias));
        let saturation =
            _mm256_sqrt_ps(_mm256_add_ps(_mm256_mul_ps(cb, cb), _mm256_mul_ps(cr, cr)));
        let floor = _mm256_min_ps(
            _mm256_max_ps(_mm256_mul_ps(luma, per_luma), floor_min),
            floor_max,
        );
        let along = _mm256_add_ps(_mm256_mul_ps(cb, dir_cb), _mm256_mul_ps(cr, dir_cr));
        // Kept: under the saturation floor, or past the ramp.
        let kept = _mm256_or_ps(
            _mm256_cmp_ps::<_CMP_LE_OQ>(saturation, _mm256_sub_ps(floor, margin)),
            _mm256_cmp_ps::<_CMP_LE_OQ>(
                along,
                _mm256_sub_ps(_mm256_mul_ps(cos_outside, saturation), margin),
            ),
        );
        // Keyed out: past the floor's ramp and inside the cone.
        let keyed_out = _mm256_and_ps(
            _mm256_cmp_ps::<_CMP_GE_OQ>(
                saturation,
                _mm256_add_ps(_mm256_mul_ps(floor, floor_and_ramp), margin),
            ),
            _mm256_cmp_ps::<_CMP_GE_OQ>(
                along,
                _mm256_add_ps(_mm256_mul_ps(cos_inside, saturation), margin),
            ),
        );
        let in_order = |mask| _mm256_permute4x64_epi64::<0b11_01_10_00>(_mm256_castps_si256(mask));
        let kept_in_order = in_order(kept);
        let words = _mm_packs_epi32(
            _mm256_castsi256_si128(kept_in_order),
            _mm256_extracti128_si256::<1>(kept_in_order),
        );
        *alphas = _mm_cvtsi128_si64(_mm_packs_epi16(words, words)).to_le_bytes();
        let sure = _mm256_castsi256_ps(in_order(_mm256_or_ps(kept, keyed_out)));
        let mut unsure = !_mm256_movemask_ps(sure) as u32 & 0xff;
        while unsure != 0 {
            let at = unsure.trailing_zeros() as usize;
            judge_texels(judge, format, &sums[at * 4..][..4], &mut alphas[at..=at]);
            unsure &= unsure - 1;
        }
    }
    let done = blocks.len() * 8;
    judge_texels(judge, format, sums_tail, &mut alphas[done..]);
}

#[cfg(target_arch = "x86_64")]
fn texel_bytes(weights: [i16; 4]) -> [u8; 8] {
    let [a, b, c, d] = weights.map(i16::to_ne_bytes);
    [a[0], a[1], b[0], b[1], c[0], c[1], d[0], d[1]]
}

/// An 8-bit alpha as a share of 1.
static SHARE: [f32; 256] = {
    let mut share = [0.0; 256];
    let mut alpha = 0;
    while alpha < 256 {
        share[alpha] = alpha as f32 / 255.0;
        alpha += 1;
    }
    share
};

#[inline(always)]
pub(super) fn share(alpha: u8) -> f32 {
    SHARE[usize::from(alpha)]
}

/// Whether every alpha is `alpha`, without a stop inside a row: a row is
/// compared many at a time.
#[inline]
pub(super) fn all_are(alpha: u8, alphas: &[u8]) -> bool {
    alphas
        .iter()
        .fold(0, |differ, &other| differ | (other ^ alpha))
        == 0
}

/// Adds a camera row to its row of blocks (`block` texels wide):
/// `[r × a, g × a, b × a, a]`. A row's texels are added left to right and the
/// caller goes top to bottom, the order the sums always had.
pub(super) fn add_keyed_row(
    texels: &[u8],
    format: SourcePixelFormat,
    alphas: &[u8],
    block: usize,
    sums: &mut [[f32; 4]],
) {
    let (red, blue) = red_and_blue(format);
    for ((texels, alphas), sum) in texels
        .as_chunks::<4>()
        .0
        .chunks(block)
        .zip(alphas.chunks(block))
        .zip(sums)
    {
        for (texel, &alpha) in texels.iter().zip(alphas) {
            // A keyed-out texel adds nothing.
            if alpha == 0 {
                continue;
            }
            let share = share(alpha);
            let colour = [
                f32::from(texel[red]),
                f32::from(texel[1]),
                f32::from(texel[blue]),
                1.0,
            ];
            for (sum, channel) in sum.iter_mut().zip(colour) {
                *sum += channel * share;
            }
        }
    }
}

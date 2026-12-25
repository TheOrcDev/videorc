//! Plan 233 S0: the keyer's edge oracle.
//!
//! The owner's 0.22.1 stream keyed a 3840×2160 camera into the 720×405 Large
//! slot of a 1080p canvas: every output pixel covers 5.3 × 5.3 camera texels,
//! and the keyer judged one bilinear tap per output pixel on a picture it
//! never averaged. Along the subject's outline that left green specks in a
//! new place every frame ("snow") and a hard edge that flipped between kept
//! and keyed out from frame to frame ("the crawl").
//!
//! This module builds the plan's seeded synthetic 4K frame (the shape of its
//! `synth_subject.py`: a skin head with a hair cap and a black shirt on a lit
//! green screen, a σ 1.2 lens blur, 4:2:2 chroma, seeded camera noise and a
//! sub-texel shift per frame), draws it into the Large slot through a render
//! path, and measures three things against the exact area-average reference:
//! green on the outline, alpha flips between two shifted frames, and detail.
//! The numbers of the shipped blit are pinned so the thresholds (10 % of
//! today's green and flips, 90 % of the area reference's detail) are absolute.
//!
//! The footage this models stays out of the repo; the frame here is synthetic.

use super::*;
use crate::color::ycbcr_bt709_video_to_bgr;
use crate::scene_geometry::{chroma_key_alpha_rgb, chroma_key_despill};

pub(super) const CAMERA_WIDTH: u32 = 3840;
pub(super) const CAMERA_HEIGHT: u32 = 2160;
/// `scene_geometry::camera_box_size(Large, Rectangle, Source)` × 1.5, the
/// Large slot on a 1080p canvas.
pub(super) const SLOT_WIDTH: u32 = 720;
pub(super) const SLOT_HEIGHT: u32 = 405;

/// Camera noise per frame: luma per texel, chroma per 2×2 block (4:2:0).
const LUMA_NOISE_SIGMA: f32 = 1.5;
const CHROMA_NOISE_SIGMA: f32 = 1.5;
/// The flat colour under the camera (a dark UI), like the plan's simulation.
const BACKGROUND_GREY: u8 = 16;

/// Green on the outline and alpha flips per frame of the SHIPPED paths
/// (`origin/main` ed0cc2b10: the key judged per output pixel on one bilinear
/// tap's colour), measured by this module on 2026-11-13 on the owner's Mac.
/// The thresholds are 10 % of these. Green is counted on the YUV420p the CPU
/// blit writes (one chroma sample per 2×2 block), and on the BGRA the Metal
/// compositor renders, so the two paths' counts are not the same number.
pub(super) const SHIPPED_CPU_OUTLINE_GREEN_PER_FRAME: f64 = 22.0;
pub(super) const SHIPPED_CPU_OUTLINE_FLIPS_PER_FRAME: f64 = 58.0;
// Read only by the Metal oracle, which is macOS-only.
#[cfg(target_os = "macos")]
pub(super) const SHIPPED_METAL_OUTLINE_GREEN_PER_FRAME: f64 = 30.0;
#[cfg(target_os = "macos")]
pub(super) const SHIPPED_METAL_OUTLINE_FLIPS_PER_FRAME: f64 = 59.0;
/// The share of the shipped snow a path may keep (plan 233 S0).
pub(super) const ALLOWED_SHARE_OF_SHIPPED: f64 = 0.10;
/// The share of the exact area reference's detail a path must keep.
pub(super) const REQUIRED_SHARE_OF_AREA_DETAIL: f64 = 0.90;

/// A seeded xorshift64* stream with a Box–Muller normal.
struct Rng {
    state: u64,
    spare: Option<f32>,
}

impl Rng {
    fn new(seed: u64) -> Self {
        // SplitMix64 to spread a small seed over the state.
        let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self {
            state: (z ^ (z >> 31)) | 1,
            spare: None,
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in [0, 1).
    fn uniform(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn normal(&mut self, sigma: f32) -> f32 {
        if let Some(spare) = self.spare.take() {
            return spare * sigma;
        }
        let u1 = self.uniform().max(1e-7);
        let u2 = self.uniform();
        let radius = (-2.0 * u1.ln()).sqrt();
        let theta = std::f32::consts::TAU * u2;
        self.spare = Some(radius * theta.sin());
        radius * theta.cos() * sigma
    }
}

/// The clean synthetic camera frame: RGB, 3 bytes per texel, row-major.
pub(super) struct SyntheticCamera {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgb: Vec<u8>,
}

impl SyntheticCamera {
    /// The plan's `synth_subject.py` at `width`×`height`.
    pub(super) fn build(width: u32, height: u32) -> Self {
        let (w, h) = (width as usize, height as usize);
        let skin = [196.0f32, 146.0, 118.0];
        let hair = [104.0f32, 74.0, 56.0];
        let shirt = [20.0f32, 20.0, 22.0];
        let arm = [28.0f32, 28.0, 30.0];
        let mut img = vec![[0.0f32; 3]; w * h];
        img.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let v = y as f32 / height as f32;
            for (x, texel) in row.iter_mut().enumerate() {
                let u = x as f32 / width as f32;
                // The screen gets darker to the right, like the owner's take.
                let fall = 1.0 - 0.45 * u;
                let mut colour = [40.0 * fall, 150.0 * fall, 72.0 * fall];
                let head = ((u - 0.40) / 0.085).powi(2) + ((v - 0.30) / 0.21).powi(2) <= 1.0;
                let hair_cap = head && v < 0.18 + 0.03 * ((u - 0.40) * 30.0).cos();
                let torso = v > 0.47
                    && (u - 0.40).abs() < 0.30 - 0.18 * ((0.62 - v) / 0.15).clamp(0.0, 1.0);
                let mic_arm = ((v - 0.95) + 1.2 * (u - 0.78)).abs() < 0.006 && u > 0.70;
                if torso {
                    colour = shirt;
                }
                if head {
                    colour = skin;
                }
                if hair_cap {
                    colour = hair;
                }
                if mic_arm {
                    colour = arm;
                }
                *texel = colour;
            }
        });
        // Lens blur: a separable Gaussian, σ 1.2 texels, radius 4, edges repeat.
        let radius = 4usize;
        let kernel: Vec<f32> = {
            let raw: Vec<f32> = (0..=2 * radius)
                .map(|i| (-0.5 * ((i as f32 - radius as f32) / 1.2).powi(2)).exp())
                .collect();
            let sum: f32 = raw.iter().sum();
            raw.into_iter().map(|k| k / sum).collect()
        };
        let mut across = vec![[0.0f32; 3]; w * h];
        across
            .par_chunks_mut(w)
            .zip(img.par_chunks(w))
            .for_each(|(out, row)| {
                for (x, texel) in out.iter_mut().enumerate() {
                    let mut sum = [0.0f32; 3];
                    for (i, k) in kernel.iter().enumerate() {
                        let sx = (x + i).saturating_sub(radius).min(w - 1);
                        for c in 0..3 {
                            sum[c] += k * row[sx][c];
                        }
                    }
                    *texel = sum;
                }
            });
        img.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, texel) in row.iter_mut().enumerate() {
                let mut sum = [0.0f32; 3];
                for (i, k) in kernel.iter().enumerate() {
                    let sy = (y + i).saturating_sub(radius).min(h - 1);
                    let source = across[sy * w + x];
                    for c in 0..3 {
                        sum[c] += k * source[c];
                    }
                }
                *texel = sum;
            }
        });
        drop(across);
        // 4:2:2: average chroma over horizontal pairs, keep per-texel luma
        // (the camera's native `2vuy` before AVFoundation hands BGRA over).
        let mut rgb = vec![0u8; w * h * 3];
        rgb.par_chunks_mut(w * 3)
            .zip(img.par_chunks(w))
            .for_each(|(out, row)| {
                let ycc = |[r, g, b]: [f32; 3]| {
                    let y = 0.299 * r + 0.587 * g + 0.114 * b;
                    (y, (b - y) * 0.564, (r - y) * 0.713)
                };
                for pair in 0..w.div_ceil(2) {
                    let x0 = pair * 2;
                    let x1 = (x0 + 1).min(w - 1);
                    let (y0, cb0, cr0) = ycc(row[x0]);
                    let (y1, cb1, cr1) = ycc(row[x1]);
                    let (cb, cr) = (0.5 * (cb0 + cb1), 0.5 * (cr0 + cr1));
                    for (x, y) in [(x0, y0), (x1, y1)] {
                        let r = y + 1.403 * cr;
                        let g = y - 0.344 * cb - 0.714 * cr;
                        let b = y + 1.773 * cb;
                        for (c, value) in [r, g, b].into_iter().enumerate() {
                            out[x * 3 + c] = value.round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            });
        Self { width, height, rgb }
    }

    /// The clean frame as RGBA (alpha 255), no shift and no noise.
    pub(super) fn clean_rgba(&self) -> Vec<u8> {
        self.rgb
            .chunks_exact(3)
            .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
            .collect()
    }

    /// Frame `index` as the camera would deliver it: the picture moved by a
    /// seeded 0–2 texel sub-texel shift (micro-motion), plus luma noise per
    /// texel and chroma noise per 2×2 block. RGBA, alpha 255.
    pub(super) fn noisy_rgba(&self, index: u64) -> Vec<u8> {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut seed_rng = Rng::new(11 + index);
        let (dx, dy) = (seed_rng.uniform() * 2.0, seed_rng.uniform() * 2.0);
        let (sx, sy) = (dx.floor() as usize, dy.floor() as usize);
        let (fx, fy) = (dx - sx as f32, dy - sy as f32);
        let base = |x: isize, y: isize| -> [f32; 3] {
            let x = x.clamp(0, w as isize - 1) as usize;
            let y = y.clamp(0, h as isize - 1) as usize;
            let i = (y * w + x) * 3;
            [
                f32::from(self.rgb[i]),
                f32::from(self.rgb[i + 1]),
                f32::from(self.rgb[i + 2]),
            ]
        };
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4 * 2)
            .enumerate()
            .for_each(|(pair, rows)| {
                let mut luma_rng = Rng::new(0x1000 + index * 0x10000 + pair as u64);
                let mut chroma_rng = Rng::new(0x2000_0000 + index * 0x10000 + pair as u64);
                let chroma_noise: Vec<(f32, f32)> = (0..w.div_ceil(2))
                    .map(|_| {
                        (
                            chroma_rng.normal(CHROMA_NOISE_SIGMA),
                            chroma_rng.normal(CHROMA_NOISE_SIGMA),
                        )
                    })
                    .collect();
                for (row_in_pair, row) in rows.chunks_exact_mut(w * 4).enumerate() {
                    let y = (pair * 2 + row_in_pair) as isize;
                    for x in 0..w {
                        // The shifted picture: content moves down and right
                        // by (dx, dy), bilinear for the fraction.
                        let xi = x as isize - sx as isize;
                        let yi = y - sy as isize;
                        let mut colour = [0.0f32; 3];
                        for (ox, wx) in [(0, 1.0 - fx), (-1, fx)] {
                            for (oy, wy) in [(0, 1.0 - fy), (-1, fy)] {
                                let s = base(xi + ox, yi + oy);
                                for c in 0..3 {
                                    colour[c] += wx * wy * s[c];
                                }
                            }
                        }
                        let ny = luma_rng.normal(LUMA_NOISE_SIGMA);
                        let (ncb, ncr) = chroma_noise[x / 2];
                        let r = colour[0] + ny + 1.402 * ncr;
                        let g = colour[1] + ny - 0.344 * ncb - 0.714 * ncr;
                        let b = colour[2] + ny + 1.772 * ncb;
                        let o = x * 4;
                        row[o] = r.round().clamp(0.0, 255.0) as u8;
                        row[o + 1] = g.round().clamp(0.0, 255.0) as u8;
                        row[o + 2] = b.round().clamp(0.0, 255.0) as u8;
                        row[o + 3] = 255;
                    }
                }
            });
        out
    }
}

/// The owner's settings: Key out background with the defaults.
pub(super) fn default_key_spec() -> ChromaKeySpec {
    let mut layout = crate::protocol::default_layout_settings();
    layout.camera_chroma_key_enabled = true;
    camera_chroma_key(&layout).expect("keying enabled")
}

/// A render path's picture of the slot: straight RGB in 0..=255 units and
/// the alpha it drew the camera with, per output pixel.
pub(super) struct Rendered {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgb: Vec<[f32; 3]>,
    pub(super) alpha: Vec<f32>,
}

/// Where the true outline is: output pixels within 2 px of a partially
/// covered pixel of the clean frame's exact area-averaged coverage.
pub(super) struct Outline {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) band: Vec<bool>,
}

/// `(input index, weight)` pairs of each output cell when `n_in` input cells
/// are area-averaged into `n_out`.
fn area_weights(n_out: usize, n_in: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = n_in as f64 / n_out as f64;
    (0..n_out)
        .map(|i| {
            let (lo, hi) = (i as f64 * scale, (i + 1) as f64 * scale);
            (lo.floor() as usize..(hi.ceil() as usize).min(n_in))
                .map(|j| {
                    let overlap = (hi.min(j as f64 + 1.0) - lo.max(j as f64)).max(0.0);
                    (j, (overlap / scale) as f32)
                })
                .filter(|(_, weight)| *weight > 0.0)
                .collect()
        })
        .collect()
}

/// The honest picture of the slot: every texel of the frame keyed with the
/// reference keyer (plan 229's judged neighbourhood, the spec's despill),
/// premultiplied, and area-averaged exactly into the slot over the grey.
pub(super) fn area_render(
    frame_rgba: &[u8],
    width: u32,
    height: u32,
    spec: &ChromaKeySpec,
) -> Rendered {
    {
        let source = RgbaSource {
            bytes: frame_rgba,
            width,
            height,
            format: SourcePixelFormat::Rgba,
        };
        let judged = KeyJudgedPlane::build(&source);
        let (w, h) = (width as usize, height as usize);
        let (sw, sh) = (SLOT_WIDTH as usize, SLOT_HEIGHT as usize);
        let across = area_weights(sw, w);
        let down = area_weights(sh, h);
        // Premultiplied RGBA, reduced across first (per source row), then down.
        let mut rows = vec![[0.0f32; 4]; h * sw];
        rows.par_chunks_mut(sw).enumerate().for_each(|(y, row)| {
            let texel = |x: usize| -> [f32; 4] {
                let (r, g, b, _) = read_source_rgba(&source, x as u32, y as u32);
                let alpha =
                    f32::from(chroma_key_alpha_rgb(spec, judged.rgb(x as u32, y as u32))) / 255.0;
                let (r, g, b) = chroma_key_despill(spec, r, g, b);
                [
                    f32::from(r) * alpha,
                    f32::from(g) * alpha,
                    f32::from(b) * alpha,
                    alpha,
                ]
            };
            for (i, cell) in row.iter_mut().enumerate() {
                let mut sum = [0.0f32; 4];
                for &(x, weight) in &across[i] {
                    let t = texel(x);
                    for c in 0..4 {
                        sum[c] += weight * t[c];
                    }
                }
                *cell = sum;
            }
        });
        let mut premultiplied = vec![[0.0f32; 4]; sw * sh];
        premultiplied
            .par_chunks_mut(sw)
            .enumerate()
            .for_each(|(j, out)| {
                for (i, cell) in out.iter_mut().enumerate() {
                    let mut sum = [0.0f32; 4];
                    for &(y, weight) in &down[j] {
                        let t = rows[y * sw + i];
                        for c in 0..4 {
                            sum[c] += weight * t[c];
                        }
                    }
                    *cell = sum;
                }
            });
        let coverage: Vec<f32> = premultiplied.iter().map(|cell| cell[3]).collect();
        let grey = f32::from(BACKGROUND_GREY);
        let rgb: Vec<[f32; 3]> = premultiplied
            .iter()
            .map(|cell| {
                [
                    cell[0] + grey * (1.0 - cell[3]),
                    cell[1] + grey * (1.0 - cell[3]),
                    cell[2] + grey * (1.0 - cell[3]),
                ]
            })
            .collect();
        Rendered {
            width: sw,
            height: sh,
            rgb,
            alpha: coverage,
        }
    }
}

impl Outline {
    /// The clean frame's exact area-averaged coverage, and the band 2 px
    /// around every partially covered pixel of it.
    pub(super) fn of_clean_frame(camera: &SyntheticCamera, spec: &ChromaKeySpec) -> Self {
        let reference = area_render(&camera.clean_rgba(), camera.width, camera.height, spec);
        let (sw, sh) = (reference.width, reference.height);
        let edge: Vec<bool> = reference
            .alpha
            .iter()
            .map(|&c| c > 0.02 && c < 0.98)
            .collect();
        let mut band = vec![false; sw * sh];
        for j in 0..sh {
            for i in 0..sw {
                if !edge[j * sw + i] {
                    continue;
                }
                for dj in -2i64..=2 {
                    for di in -2i64..=2 {
                        let (ii, jj) = (i as i64 + di, j as i64 + dj);
                        if ii >= 0 && jj >= 0 && (ii as usize) < sw && (jj as usize) < sh {
                            band[jj as usize * sw + ii as usize] = true;
                        }
                    }
                }
            }
        }
        Self {
            width: sw,
            height: sh,
            band,
        }
    }

    pub(super) fn band_pixels(&self) -> usize {
        self.band.iter().filter(|&&b| b).count()
    }
}

/// The plan's speck: a pixel whose green dominates both other channels.
fn is_green([r, g, b]: [f32; 3]) -> bool {
    g - r.max(b) > 8.0 && g > 20.0
}

/// Green pixels on the outline.
pub(super) fn green_on_outline(rendered: &Rendered, outline: &Outline) -> usize {
    assert_eq!(
        (rendered.width, rendered.height),
        (outline.width, outline.height)
    );
    rendered
        .rgb
        .iter()
        .zip(&outline.band)
        .filter(|(rgb, on_band)| **on_band && is_green(**rgb))
        .count()
}

/// Outline pixels whose alpha moves by more than a half between two frames.
pub(super) fn alpha_flips_on_outline(a: &Rendered, b: &Rendered, outline: &Outline) -> usize {
    a.alpha
        .iter()
        .zip(&b.alpha)
        .zip(&outline.band)
        .filter(|((a, b), on_band)| **on_band && (**a - **b).abs() > 0.5)
        .count()
}

/// Mean luma gradient inside the subject (fully covered, off the outline):
/// how much detail the shrink keeps. Above the area reference is aliasing.
pub(super) fn interior_detail(rendered: &Rendered, outline: &Outline) -> f64 {
    let (w, h) = (rendered.width, rendered.height);
    let luma = |i: usize| {
        let [r, g, b] = rendered.rgb[i];
        0.299 * r + 0.587 * g + 0.114 * b
    };
    let (mut sum, mut count) = (0.0f64, 0usize);
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let i = y * w + x;
            if rendered.alpha[i] <= 0.99 || outline.band[i] {
                continue;
            }
            sum += f64::from((luma(i + 1) - luma(i)).abs() + (luma(i + w) - luma(i)).abs());
            count += 1;
        }
    }
    sum / count.max(1) as f64
}

/// The CPU blit's picture of the slot: the keyed camera drawn over the grey
/// canvas for its colour (read back from the YUV420p it writes, one chroma
/// sample per 2×2 block), and over black and white for its alpha (the luma
/// difference is `(white − black) × (1 − alpha)`).
pub(super) fn cpu_render(
    frame_rgba: &[u8],
    width: u32,
    height: u32,
    spec: &ChromaKeySpec,
) -> Rendered {
    let source = RgbaSource {
        bytes: frame_rgba,
        width,
        height,
        format: SourcePixelFormat::Rgba,
    };
    let (sw, sh) = (SLOT_WIDTH, SLOT_HEIGHT);
    let blit = |background: u8| -> Vec<u8> {
        let (y, u, v) = rgb_to_yuv(background, background, background);
        let mut bytes = vec![0; raw_yuv420p_len(sw, sh)];
        fill_yuv420p(&mut bytes, sw, sh, y, u, v);
        assert!(blit_rgba_to_yuv420p(
            &source,
            &mut bytes,
            sw,
            sh,
            PixelRect {
                x: 0,
                y: 0,
                width: sw,
                height: sh,
            },
            false,
            SourceRenderOptions {
                crop: SceneCrop::none(),
                pan: (0.0, 0.0),
                contain: false,
                mirror_x: false,
                mask: SceneMask::None,
                chroma_key: Some(*spec),
                camera_look: crate::protocol::CameraLook::default(),
                // The camera's option (plan 200 D3).
                linear: true,
            },
        ));
        bytes
    };
    let grey = blit(BACKGROUND_GREY);
    let black = blit(0);
    let white = blit(255);
    let (sw, sh) = (sw as usize, sh as usize);
    let uv_width = sw.div_ceil(2);
    let y_len = sw * sh;
    let (black_y, _, _) = rgb_to_yuv(0, 0, 0);
    let (white_y, _, _) = rgb_to_yuv(255, 255, 255);
    let span = f32::from(white_y) - f32::from(black_y);
    let mut rgb = Vec::with_capacity(y_len);
    let mut alpha = Vec::with_capacity(y_len);
    for y in 0..sh {
        for x in 0..sw {
            let i = y * sw + x;
            let uv = y_len + (y / 2) * uv_width + x / 2;
            let (b, g, r) =
                ycbcr_bt709_video_to_bgr(grey[i], grey[uv], grey[uv + uv_width * sh.div_ceil(2)]);
            rgb.push([f32::from(r), f32::from(g), f32::from(b)]);
            let difference = f32::from(white[i]) - f32::from(black[i]);
            alpha.push((1.0 - difference / span).clamp(0.0, 1.0));
        }
    }
    Rendered {
        width: sw,
        height: sh,
        rgb,
        alpha,
    }
}

/// The Metal compositor's picture of the slot (a recording compositor: the
/// nearest scene sampler, so the scaled camera reads linear), the same way
/// as [`cpu_render`]: over grey for colour, over black and white for alpha.
/// `None` without a Metal device.
#[cfg(target_os = "macos")]
pub(super) fn metal_render(
    frame_rgba: &[u8],
    width: u32,
    height: u32,
    spec: &ChromaKeySpec,
    revision: u64,
) -> Option<Rendered> {
    use crate::metal_compositor::{
        GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler, MetalSceneCompositor,
        SourceMask,
    };
    let mut gpu = MetalSceneCompositor::new()?;
    let bgra: Vec<u8> = frame_rgba
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    let (sw, sh) = (SLOT_WIDTH as usize, SLOT_HEIGHT as usize);
    let mut compose = |background: f64| -> Vec<u8> {
        let source = GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &bgra,
            content_key: Some(GpuSourceContentKey {
                namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
                revision,
                variant: 0,
            }),
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: width as usize,
            height: height as usize,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: true,
            chroma_key: scene_chroma_key_into_metal(spec),
            camera_look: None,
            corners: None,
            sampler: GpuSourceSampler::Scene,
            opacity: 1.0,
        };
        gpu.compose_bgra(sw, sh, [background, background, background, 1.0], &[source])
            .expect("metal compose")
    };
    let grey = compose(f64::from(BACKGROUND_GREY) / 255.0);
    let black = compose(0.0);
    let white = compose(1.0);
    let mut rgb = Vec::with_capacity(sw * sh);
    let mut alpha = Vec::with_capacity(sw * sh);
    for i in 0..sw * sh {
        rgb.push([
            f32::from(grey[i * 4 + 2]),
            f32::from(grey[i * 4 + 1]),
            f32::from(grey[i * 4]),
        ]);
        // Any channel: white − black = 255 × (1 − alpha).
        let difference = f32::from(white[i * 4 + 1]) - f32::from(black[i * 4 + 1]);
        alpha.push((1.0 - difference / 255.0).clamp(0.0, 1.0));
    }
    Some(Rendered {
        width: sw,
        height: sh,
        rgb,
        alpha,
    })
}

/// One path's three numbers on the synthetic frame.
pub(super) struct EdgeSnowMetrics {
    pub(super) outline_green_per_frame: f64,
    pub(super) outline_flips_per_frame: f64,
    pub(super) detail: f64,
    pub(super) area_detail: f64,
}

impl EdgeSnowMetrics {
    pub(super) fn measure(
        camera: &SyntheticCamera,
        outline: &Outline,
        spec: &ChromaKeySpec,
        render: impl Fn(&[u8], u64) -> Rendered,
    ) -> Self {
        let frames = [camera.noisy_rgba(1), camera.noisy_rgba(2)];
        let first = render(&frames[0], 1);
        let second = render(&frames[1], 2);
        let green =
            (green_on_outline(&first, outline) + green_on_outline(&second, outline)) as f64 / 2.0;
        // Detail is measured on the noisy frames, like the plan's
        // simulation: across a smooth edge every normalized filter keeps the
        // same total variation, so on a clean frame every shrink reads the
        // same, and only the noise tells an aliased shrink (which keeps too
        // much of it) from the honest one.
        let detail = (interior_detail(&first, outline) + interior_detail(&second, outline)) / 2.0;
        let area_detail = frames
            .iter()
            .map(|frame| {
                interior_detail(
                    &area_render(frame, camera.width, camera.height, spec),
                    outline,
                )
            })
            .sum::<f64>()
            / 2.0;
        Self {
            outline_green_per_frame: green,
            outline_flips_per_frame: alpha_flips_on_outline(&first, &second, outline) as f64,
            detail,
            area_detail,
        }
    }

    pub(super) fn report(&self, label: &str, outline: &Outline) {
        eprintln!(
            "[plan 233 S0] {label}: outline band {} px, green on outline {:.1}/frame, alpha flips {:.1}/frame, detail {:.3} (area reference {:.3}, {:.0} %)",
            outline.band_pixels(),
            self.outline_green_per_frame,
            self.outline_flips_per_frame,
            self.detail,
            self.area_detail,
            100.0 * self.detail / self.area_detail.max(1e-9)
        );
    }

    /// The plan's thresholds against the shipped numbers.
    pub(super) fn assert_within(&self, label: &str, shipped_green: f64, shipped_flips: f64) {
        assert!(
            self.outline_green_per_frame <= ALLOWED_SHARE_OF_SHIPPED * shipped_green,
            "{label}: green on the outline {:.1}/frame, allowed {:.1} (10 % of the shipped {shipped_green:.1})",
            self.outline_green_per_frame,
            ALLOWED_SHARE_OF_SHIPPED * shipped_green
        );
        assert!(
            self.outline_flips_per_frame <= ALLOWED_SHARE_OF_SHIPPED * shipped_flips,
            "{label}: alpha flips on the outline {:.1}/frame, allowed {:.1} (10 % of the shipped {shipped_flips:.1})",
            self.outline_flips_per_frame,
            ALLOWED_SHARE_OF_SHIPPED * shipped_flips
        );
        assert!(
            self.detail >= REQUIRED_SHARE_OF_AREA_DETAIL * self.area_detail,
            "{label}: detail {:.3} under 90 % of the area reference's {:.3}",
            self.detail,
            self.area_detail
        );
    }
}

thread_local! {
    static ON_OWN_POOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread is one of [`in_own_rayon_pool`]'s: its blits stay here.
pub(super) fn on_own_pool() -> bool {
    ON_OWN_POOL.get()
}

/// Runs a CPU oracle in a rayon pool of its own, as wide as the global one.
///
/// The oracles key 4K frames through the CPU blit, whose `par_iter`s split
/// into many jobs. Rayon workers drain their own split jobs before they take
/// a job injected from outside the pool, so on the compositor's shared pool
/// every other test's blits (each compositor tick's) waited behind them. At
/// CI's opt-level 0 that wait outran the 2 s camera staleness cutoff
/// (`COMPOSITOR_MISSING_SOURCE_PLACEHOLDER_AFTER`), and scene-switch and
/// camera-cut tests drew a black camera. So the blits must not leave this pool
/// for the shared one either (`on_compositor_cpu_pool`).
fn in_own_rayon_pool<R: Send>(oracle: impl FnOnce() -> R + Send) -> R {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|index| format!("edge-snow-oracle-{index}"))
        .start_handler(|_| ON_OWN_POOL.set(true))
        .build()
        .expect("a rayon pool for the CPU oracle")
        .install(oracle)
}

/// The oracles' blits stay off the pool every other test's ticks draw on.
#[test]
fn an_oracles_blits_stay_on_its_own_pool() {
    let drawn_on = || {
        super::on_compositor_cpu_pool(|| std::thread::current().name().map(str::to_string))
            .unwrap_or_default()
    };
    let oracle = in_own_rayon_pool(drawn_on);
    assert!(oracle.starts_with("edge-snow-oracle-"), "{oracle}");
    let tick = drawn_on();
    assert!(tick.starts_with("videorc-cpu-comp-"), "{tick}");
}

/// Plan 233 S0 on the CPU blit: the 4K synthetic camera in the Large slot
/// keeps at most 10 % of the shipped snow and 90 % of the honest detail.
#[test]
fn cpu_keyed_4k_camera_in_the_large_slot_has_no_edge_snow() {
    in_own_rayon_pool(cpu_keyed_4k_camera_in_the_large_slot_oracle);
}

fn cpu_keyed_4k_camera_in_the_large_slot_oracle() {
    let camera = SyntheticCamera::build(CAMERA_WIDTH, CAMERA_HEIGHT);
    let spec = default_key_spec();
    let outline = Outline::of_clean_frame(&camera, &spec);
    assert!(
        outline.band_pixels() > 1000,
        "the synthetic subject has an outline to measure, got {} px",
        outline.band_pixels()
    );
    let metrics = EdgeSnowMetrics::measure(&camera, &outline, &spec, |frame, _| {
        cpu_render(frame, camera.width, camera.height, &spec)
    });
    metrics.report("CPU blit", &outline);
    metrics.assert_within(
        "CPU blit",
        SHIPPED_CPU_OUTLINE_GREEN_PER_FRAME,
        SHIPPED_CPU_OUTLINE_FLIPS_PER_FRAME,
    );
}

/// Plan 233 S2 on the Metal compositor: the same frame through the key pass
/// and the one-tap draw keeps at most 10 % of the shipped snow and 90 % of
/// the honest detail, and agrees with the CPU oracle on the slot within the
/// tolerance the CPU/Metal keyer tests use.
#[cfg(target_os = "macos")]
#[test]
fn metal_keyed_4k_camera_in_the_large_slot_has_no_edge_snow_or_skips() {
    let spec = default_key_spec();
    if metal_render(&[0u8; 16], 2, 2, &spec, 0).is_none() {
        eprintln!("skipping: no Metal device available in this environment");
        return;
    }
    let camera = SyntheticCamera::build(CAMERA_WIDTH, CAMERA_HEIGHT);
    let outline = Outline::of_clean_frame(&camera, &spec);
    let metrics = EdgeSnowMetrics::measure(&camera, &outline, &spec, |frame, revision| {
        metal_render(frame, camera.width, camera.height, &spec, revision).expect("metal")
    });
    metrics.report("Metal", &outline);
    metrics.assert_within(
        "Metal",
        SHIPPED_METAL_OUTLINE_GREEN_PER_FRAME,
        SHIPPED_METAL_OUTLINE_FLIPS_PER_FRAME,
    );
    // Parity with the CPU oracle on one noisy frame: luma within the
    // existing keyer tests' 4 levels on 99 % of the slot (the CPU reads its
    // colour back through 4:2:0 chroma and the GPU's keyed texture is
    // RGBA16F, so a few outline pixels round apart), and alpha within 0.1.
    let frame = camera.noisy_rgba(1);
    let cpu = cpu_render(&frame, camera.width, camera.height, &spec);
    let gpu = metal_render(&frame, camera.width, camera.height, &spec, 1).expect("metal");
    let luma = |[r, g, b]: [f32; 3]| rgb_to_y(r as u8, g as u8, b as u8);
    let mut luma_apart = 0usize;
    let mut alpha_apart = 0usize;
    for i in 0..cpu.rgb.len() {
        if (i16::from(luma(cpu.rgb[i])) - i16::from(luma(gpu.rgb[i]))).abs() > 4 {
            luma_apart += 1;
        }
        if (cpu.alpha[i] - gpu.alpha[i]).abs() > 0.1 {
            alpha_apart += 1;
        }
    }
    let pixels = cpu.rgb.len();
    eprintln!(
        "[plan 233 S2] CPU/Metal parity on the slot: luma apart {luma_apart} of {pixels}, alpha apart {alpha_apart}"
    );
    assert!(
        luma_apart * 100 <= pixels,
        "CPU and Metal luma differ by more than 4 on {luma_apart} of {pixels} pixels"
    );
    assert!(
        alpha_apart * 100 <= pixels,
        "CPU and Metal alpha differ by more than 0.1 on {alpha_apart} of {pixels} pixels"
    );
}

/// The compositor's render cost with a 4K keyed camera in the Large slot of
/// a 1080p canvas, p50 and p95 of `compose_target_with_timings`, reported
/// for plan 233 S2's budget (a rise of at most 1.5 ms). The spill moves by
/// a millionth per frame so a keyed-texture cache keyed on the spec must
/// re-key every frame; the camera texture itself uploads once.
#[cfg(target_os = "macos")]
#[test]
fn metal_keyed_4k_camera_compose_cost_report_or_skips() {
    use crate::metal_compositor::MetalSceneCompositor;
    let Some(mut gpu_compositor) = MetalSceneCompositor::new() else {
        eprintln!("skipping: no Metal device available in this environment");
        return;
    };
    let camera = SyntheticCamera::build(CAMERA_WIDTH, CAMERA_HEIGHT);
    let rgba = camera.noisy_rgba(1);
    let bgra: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    let spec = default_key_spec();
    let (canvas_w, canvas_h) = (1920usize, 1080usize);
    let dest = [
        1.0 - SLOT_WIDTH as f32 / canvas_w as f32,
        1.0 - SLOT_HEIGHT as f32 / canvas_h as f32,
        SLOT_WIDTH as f32 / canvas_w as f32,
        SLOT_HEIGHT as f32 / canvas_h as f32,
    ];
    // Two phases of 10 warm-up and 60 timed composes: the key pass runs
    // every frame (the spill moves), then the kept texture draws (the frame
    // and the key hold). The difference is the key pass's cost, whatever
    // the host is doing; the GPU's own time comes from the command buffer.
    let mut report = |label: &str, rekey: bool| {
        let mut total = Vec::new();
        let mut gpu = Vec::new();
        let mut wait = Vec::new();
        for frame in 0..70u64 {
            let mut key = scene_chroma_key_into_metal(&spec).expect("green key");
            if rekey {
                key.spill += frame as f32 * 1e-6;
            }
            let timings = compose_keyed_4k(&mut gpu_compositor, &bgra, &camera, dest, key);
            if frame >= 10 {
                total.push(timings.total_ms);
                gpu.push(timings.gpu_ms);
                wait.push(timings.command_wait_ms);
            }
            if rekey {
                assert_eq!(timings.keyed_camera_passes, 1, "frame {frame} keys");
            } else if frame > 0 {
                assert_eq!(
                    timings.keyed_camera_passes, 0,
                    "frame {frame} draws the kept texture"
                );
            }
        }
        let percentile = |samples: &mut Vec<f64>, p: f64| {
            samples.sort_by(f64::total_cmp);
            samples[((samples.len() - 1) as f64 * p).round() as usize]
        };
        eprintln!(
            "[plan 233 S2] {label}: {} composes, total p50 {:.2} ms p95 {:.2} ms, GPU p50 {:.2} ms p95 {:.2} ms, wait p50 {:.2} ms (debug build: {})",
            total.len(),
            percentile(&mut total, 0.5),
            percentile(&mut total, 0.95),
            percentile(&mut gpu, 0.5),
            percentile(&mut gpu, 0.95),
            percentile(&mut wait, 0.5),
            cfg!(debug_assertions)
        );
    };
    report("4K keyed camera, keyed every compose", true);
    report("4K keyed camera, kept texture drawn", false);
}

/// One compose of the 4K camera `bgra` keyed with `key` into `dest` on a
/// 1080p canvas, the camera texture uploaded once (one content key).
#[cfg(target_os = "macos")]
fn compose_keyed_4k(
    gpu: &mut crate::metal_compositor::MetalSceneCompositor,
    bgra: &[u8],
    camera: &SyntheticCamera,
    dest: [f32; 4],
    key: crate::metal_compositor::GpuChromaKey,
) -> crate::metal_compositor::MetalComposeTimings {
    use crate::metal_compositor::{
        GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler, SourceMask,
    };
    let source = GpuSource {
        kind: GpuSourceKind::Camera,
        bgra,
        content_key: Some(GpuSourceContentKey {
            namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
            revision: 1,
            variant: 0,
        }),
        iosurface: None,
        pixel_buffer: None,
        texture: None,
        width: camera.width as usize,
        height: camera.height as usize,
        dest,
        crop: [0.0; 4],
        mirror: false,
        mask: SourceMask::None,
        blend: true,
        chroma_key: Some(key),
        camera_look: None,
        corners: None,
        sampler: GpuSourceSampler::Scene,
        opacity: 1.0,
    };
    gpu.compose_target_with_timings(1920, 1080, [0.0, 0.0, 0.0, 1.0], &[source])
        .expect("metal compose")
}

/// The owner's speck (2026-11-14): a blue mark on the green screen, 6 × 6
/// texels measured from the raw 4K camera, row by row. It sat at
/// [`OWNER_SPECK_AT`], left of the subject, in every frame.
const OWNER_SPECK: [[[u8; 3]; 6]; 6] = [
    [
        [33, 129, 97],
        [1, 98, 65],
        [19, 114, 87],
        [45, 141, 113],
        [41, 137, 80],
        [30, 125, 68],
    ],
    [
        [20, 116, 84],
        [0, 95, 63],
        [18, 113, 86],
        [41, 136, 109],
        [43, 138, 81],
        [34, 130, 73],
    ],
    [
        [28, 104, 122],
        [36, 112, 130],
        [47, 107, 169],
        [38, 98, 160],
        [34, 119, 102],
        [41, 126, 109],
    ],
    [
        [35, 111, 129],
        [51, 128, 145],
        [49, 109, 171],
        [33, 93, 155],
        [31, 115, 98],
        [44, 128, 111],
    ],
    [
        [29, 118, 116],
        [36, 125, 123],
        [33, 115, 140],
        [24, 106, 131],
        [26, 120, 84],
        [34, 129, 92],
    ],
    [
        [34, 123, 121],
        [12, 101, 99],
        [17, 99, 124],
        [31, 113, 138],
        [29, 124, 87],
        [29, 124, 87],
    ],
];
const OWNER_SPECK_AT: (u32, u32) = (422, 802);
/// A 40 × 40 patch of the speck's blue: a real thing in front of the screen,
/// far too big for the speck cleanup.
const BLUE_PATCH_AT: (u32, u32) = (180, 420);
const BLUE_PATCH_SIDE: u32 = 40;

/// The synthetic camera's noisy frame 1 with the owner's speck and the blue
/// patch on its screen.
fn frame_with_speck_and_patch(camera: &SyntheticCamera) -> Vec<u8> {
    let width = camera.width as usize;
    let mut rgba = camera.noisy_rgba(1);
    let mut paint = |x: u32, y: u32, rgb: [u8; 3]| {
        let i = (y as usize * width + x as usize) * 4;
        rgba[i..i + 3].copy_from_slice(&rgb);
    };
    for (dy, row) in OWNER_SPECK.iter().enumerate() {
        for (dx, rgb) in row.iter().enumerate() {
            paint(
                OWNER_SPECK_AT.0 + dx as u32,
                OWNER_SPECK_AT.1 + dy as u32,
                *rgb,
            );
        }
    }
    for dy in 0..BLUE_PATCH_SIDE {
        for dx in 0..BLUE_PATCH_SIDE {
            paint(BLUE_PATCH_AT.0 + dx, BLUE_PATCH_AT.1 + dy, [40, 110, 160]);
        }
    }
    rgba
}

/// Camera texels to check, as `(x, y)`: the speck with the two texels the
/// key's 5×5 judge spreads it by, the patch's middle, and the head's middle.
fn speck_area() -> impl Iterator<Item = (u32, u32)> {
    let (x0, y0) = OWNER_SPECK_AT;
    (y0 - 2..y0 + 8).flat_map(move |y| (x0 - 2..x0 + 8).map(move |x| (x, y)))
}
const PATCH_MIDDLE: (u32, u32) = (
    BLUE_PATCH_AT.0 + BLUE_PATCH_SIDE / 2,
    BLUE_PATCH_AT.1 + BLUE_PATCH_SIDE / 2,
);
const HEAD_MIDDLE: (u32, u32) = (1536, 648);

/// The speck cleanup on the CPU keyed plane. The key alone keeps the owner's
/// speck (its judged colour is far outside the cone); the plane keys it out
/// at 1:1 (the owner's 4K recording) and in the Large slot (the preview),
/// and keeps the 40 × 40 patch and the subject.
#[test]
fn cpu_keyed_plane_drops_the_owners_speck_and_keeps_a_real_patch() {
    in_own_rayon_pool(cpu_keyed_plane_speck_oracle);
}

fn cpu_keyed_plane_speck_oracle() {
    let camera = SyntheticCamera::build(CAMERA_WIDTH, CAMERA_HEIGHT);
    let spec = default_key_spec();
    let frame = frame_with_speck_and_patch(&camera);
    let source = RgbaSource {
        bytes: &frame,
        width: camera.width,
        height: camera.height,
        format: SourcePixelFormat::Rgba,
    };
    let judged = KeyJudgedPlane::build(&source);
    let (cx, cy) = (OWNER_SPECK_AT.0 + 3, OWNER_SPECK_AT.1 + 3);
    let alone = chroma_key_alpha_rgb(&spec, judged.rgb(cx, cy));
    assert!(alone > 200, "the key alone keeps the speck, alpha {alone}");
    for level in [0u32, 2] {
        let plane = KeyedLevelPlane::build(
            &source,
            &spec,
            crate::protocol::CameraLook::default(),
            level,
        );
        let alpha = |(x, y): (u32, u32)| plane.texel(x >> level, y >> level)[3];
        for at in speck_area() {
            assert_eq!(
                alpha(at),
                0.0,
                "level {level}: speck texel {at:?} keyed out"
            );
        }
        assert!(alpha(PATCH_MIDDLE) > 0.99, "level {level}: the patch stays");
        assert!(
            alpha(HEAD_MIDDLE) > 0.99,
            "level {level}: the subject stays"
        );
    }
}

/// The camera's alpha at each camera texel of `points` when a Metal
/// compositor draws it full frame onto a `canvas` (over black and over white),
/// or `None` without a Metal device.
#[cfg(target_os = "macos")]
fn metal_alpha_at(
    frame_rgba: &[u8],
    camera: &SyntheticCamera,
    spec: &ChromaKeySpec,
    (canvas_width, canvas_height): (usize, usize),
    points: &[(u32, u32)],
) -> Option<Vec<f32>> {
    use crate::metal_compositor::{
        GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler, MetalSceneCompositor,
        SourceMask,
    };
    let mut gpu = MetalSceneCompositor::new()?;
    let bgra: Vec<u8> = frame_rgba
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    let mut compose = |background: f64| -> Vec<u8> {
        let source = GpuSource {
            kind: GpuSourceKind::Camera,
            bgra: &bgra,
            content_key: Some(GpuSourceContentKey {
                namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
                revision: 1,
                variant: 0,
            }),
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: camera.width as usize,
            height: camera.height as usize,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: SourceMask::None,
            blend: true,
            chroma_key: scene_chroma_key_into_metal(spec),
            camera_look: None,
            corners: None,
            sampler: GpuSourceSampler::Scene,
            opacity: 1.0,
        };
        gpu.compose_bgra(
            canvas_width,
            canvas_height,
            [background, background, background, 1.0],
            &[source],
        )
        .expect("metal compose")
    };
    let black = compose(0.0);
    let white = compose(1.0);
    Some(
        points
            .iter()
            .map(|&(x, y)| {
                let px = (x as usize * canvas_width) / camera.width as usize;
                let py = (y as usize * canvas_height) / camera.height as usize;
                let i = (py * canvas_width + px) * 4 + 1;
                (1.0 - (f32::from(white[i]) - f32::from(black[i])) / 255.0).clamp(0.0, 1.0)
            })
            .collect(),
    )
}

/// The speck cleanup on the Metal key pass: the owner's speck is keyed out
/// on a 4K canvas (1:1, the owner's recording) and in the Large slot, the
/// patch and the subject stay, and the slot agrees with the CPU oracle.
#[cfg(target_os = "macos")]
#[test]
fn metal_key_pass_drops_the_owners_speck_and_keeps_a_real_patch_or_skips() {
    let spec = default_key_spec();
    if metal_render(&[0u8; 16], 2, 2, &spec, 0).is_none() {
        eprintln!("skipping: no Metal device available in this environment");
        return;
    }
    let camera = SyntheticCamera::build(CAMERA_WIDTH, CAMERA_HEIGHT);
    let frame = frame_with_speck_and_patch(&camera);
    let speck: Vec<(u32, u32)> = speck_area().collect();
    for canvas in [
        (CAMERA_WIDTH as usize, CAMERA_HEIGHT as usize),
        (SLOT_WIDTH as usize, SLOT_HEIGHT as usize),
    ] {
        let alpha = metal_alpha_at(&frame, &camera, &spec, canvas, &speck).expect("metal");
        let most = alpha.iter().copied().fold(0.0f32, f32::max);
        assert!(
            most < 0.02,
            "{canvas:?}: the speck is keyed out, alpha up to {most}"
        );
        let kept = metal_alpha_at(&frame, &camera, &spec, canvas, &[PATCH_MIDDLE, HEAD_MIDDLE])
            .expect("metal");
        assert!(
            kept.iter().all(|&a| a > 0.98),
            "{canvas:?}: patch and subject stay, {kept:?}"
        );
    }
    let cpu = cpu_render(&frame, camera.width, camera.height, &spec);
    let gpu = metal_render(&frame, camera.width, camera.height, &spec, 1).expect("metal");
    let alpha_apart = (0..cpu.alpha.len())
        .filter(|&i| (cpu.alpha[i] - gpu.alpha[i]).abs() > 0.1)
        .count();
    assert!(
        alpha_apart * 100 <= cpu.alpha.len(),
        "CPU and Metal alpha differ by more than 0.1 on {alpha_apart} of {} pixels",
        cpu.alpha.len()
    );
}

/// Shadowed-left-head regression (2026-12-01 owner 4K recording): dark
/// shadowed hair with green bounce spill next to a green screen sits in the
/// low-saturation region (`sat = 7..13`) where the 4.8° smoothness band is
/// narrower than 1 CbCr unit and camera chroma noise flips raw alpha binary
/// `0 <-> 1` across frames. On a 1:1 full-frame draw (`720p`, `matte_cell = 1`),
/// both the CPU keyed plane and Metal key pass must suppress these shadow-edge
/// flips by >90 % compared to the raw unrefined alpha and agree with each other.
fn shadowed_left_head_noisy_frame(width: u32, height: u32, seed: u64) -> Vec<u8> {
    shadowed_left_head_noisy_frame_at(width, height, seed, 0.0)
}

/// [`shadowed_left_head_noisy_frame`] with the head's edge `shift` texels
/// to the right: a head moving across frames.
fn shadowed_left_head_noisy_frame_at(width: u32, height: u32, seed: u64, shift: f32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut rng = Rng::new(seed);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut cb_raw = vec![0.0f32; cw * ch];
    let mut cr_raw = vec![0.0f32; cw * ch];
    for i in 0..cw * ch {
        cb_raw[i] = rng.normal(2.2);
        cr_raw[i] = rng.normal(2.2);
    }
    // Slight 3x3 spatial correlation on 2x2 chroma blocks (ISP / codec shadow blotches).
    let mut cb_n = vec![0.0f32; cw * ch];
    let mut cr_n = vec![0.0f32; cw * ch];
    for cy in 0..ch {
        for cx in 0..cw {
            let (mut sc, mut sr) = (0.0f32, 0.0f32);
            for dy in -1isize..=1 {
                let yy = (cy as isize + dy).clamp(0, ch as isize - 1) as usize;
                for dx in -1isize..=1 {
                    let xx = (cx as isize + dx).clamp(0, cw as isize - 1) as usize;
                    sc += cb_raw[yy * cw + xx];
                    sr += cr_raw[yy * cw + xx];
                }
            }
            let idx = cy * cw + cx;
            cb_n[idx] = 0.55 * cb_raw[idx] + 0.45 * (sc / 3.0);
            cr_n[idx] = 0.55 * cr_raw[idx] + 0.45 * (sr / 3.0);
        }
    }
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let edge = (w as f32 * 0.5) + 12.0 * (y as f32 / 90.0).sin() + shift;
        for x in 0..w {
            let d = x as f32 - edge;
            // Smooth optical transition (~2 px sigma) from green screen to shadowed dark hair + green spill.
            let cov = 1.0 / (1.0 + (-d / 1.5).exp());
            let bg = [26.0f32, 108.0, 46.0];
            let spill = if d > -4.0 {
                (-d.max(0.0) / 14.0).exp()
            } else {
                0.0
            };
            let fg = [22.0 + 3.0 * spill, 16.0 + 22.0 * spill, 10.0 + 6.0 * spill];
            let ny = rng.normal(1.8);
            let cidx = (y / 2) * cw + (x / 2);
            let (ncb, ncr) = (cb_n[cidx], cr_n[cidx]);
            let r = bg[0] * (1.0 - cov) + fg[0] * cov + ny + 1.402 * ncr;
            let g = bg[1] * (1.0 - cov) + fg[1] * cov + ny - 0.344 * ncb - 0.714 * ncr;
            let b = bg[2] * (1.0 - cov) + fg[2] * cov + ny + 1.772 * ncb;
            let o = (y * w + x) * 4;
            rgba[o] = r.round().clamp(0.0, 255.0) as u8;
            rgba[o + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[o + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[o + 3] = 255;
        }
    }
    rgba
}

/// How two frames' keyed edge moves in [`shadowed_left_head_noisy_frame`].
#[derive(Debug)]
struct KeyedEdgeMotion {
    /// Mean per-row distance, in texels, between the two frames' edges.
    row_jitter: f32,
    /// Texels that flip (`|Δalpha| > 0.5`) more than 3 texels from the
    /// row's keyed edge: #2781's protrusions and pinholes.
    far_flips: usize,
}

/// Measures the edge where the key puts it, not at the optical edge: the
/// green spill on the shadowed hair keys as screen, so the keyed edge sits
/// about 5 texels inside the hair. Each row's edge is its count of
/// transparent texels (screen on the left, hair on the right).
fn keyed_edge_motion(
    w: u32,
    h: u32,
    a: &dyn Fn(usize) -> f32,
    b: &dyn Fn(usize) -> f32,
) -> KeyedEdgeMotion {
    let (w, h) = (w as usize, h as usize);
    let (mut jitter, mut far_flips) = (0.0f32, 0usize);
    for y in 0..h {
        let row = y * w..(y + 1) * w;
        let edge_a: f32 = row.clone().map(|i| 1.0 - a(i)).sum();
        let edge_b: f32 = row.clone().map(|i| 1.0 - b(i)).sum();
        jitter += (edge_a - edge_b).abs();
        let edge = 0.5 * (edge_a + edge_b);
        far_flips += row
            .filter(|&i| ((i - y * w) as f32 - edge).abs() > 3.0 && (a(i) - b(i)).abs() > 0.5)
            .count();
    }
    KeyedEdgeMotion {
        row_jitter: jitter / h as f32,
        far_flips,
    }
}

#[test]
fn shadowed_left_head_full_frame_has_minimal_edge_flips_on_cpu_and_metal() {
    in_own_rayon_pool(|| {
        let (w, h) = (1280u32, 720u32);
        let spec = default_key_spec();
        let frame1 = shadowed_left_head_noisy_frame(w, h, 101);
        let frame2 = shadowed_left_head_noisy_frame(w, h, 102);

        // Baseline: raw unrefined pass-1 alpha flips violently along the shadowed edge.
        let raw_alpha = |bytes: &[u8]| -> Vec<f32> {
            let source = RgbaSource {
                bytes,
                width: w,
                height: h,
                format: SourcePixelFormat::Rgba,
            };
            let judged = &KeyJudgedPlane::build(&source);
            let spec = &spec;
            (0..h)
                .flat_map(move |y| {
                    (0..w).map(move |x| {
                        f32::from(chroma_key_alpha_rgb(spec, judged.rgb(x, y))) / 255.0
                    })
                })
                .collect()
        };
        let raw1 = raw_alpha(&frame1);
        let raw2 = raw_alpha(&frame2);
        let raw_flips = raw1
            .iter()
            .zip(&raw2)
            .filter(|&(&a, &b)| (a - b).abs() > 0.5)
            .count();
        assert!(
            raw_flips > 200,
            "fixture must reproduce severe raw shadow-edge boiling, got {raw_flips} flips"
        );

        // Refined CPU keyed plane at level 0 (1:1 full-frame).
        let cpu_plane = |bytes: &[u8]| {
            let source = RgbaSource {
                bytes,
                width: w,
                height: h,
                format: SourcePixelFormat::Rgba,
            };
            KeyedLevelPlane::build(&source, &spec, crate::protocol::CameraLook::default(), 0)
        };
        let plane1 = cpu_plane(&frame1);
        let plane2 = cpu_plane(&frame2);
        let cpu_flips = plane1
            .texels
            .iter()
            .zip(&plane2.texels)
            .filter(|&(a, b)| (a[3] - b[3]).abs() > 0.5)
            .count();
        let raw_motion = keyed_edge_motion(w, h, &|i| raw1[i], &|i| raw2[i]);
        let cpu_motion =
            keyed_edge_motion(w, h, &|i| plane1.texels[i][3], &|i| plane2.texels[i][3]);
        eprintln!(
            "[shadowed-left-head] raw flips={raw_flips} {raw_motion:?}, CPU refined flips={cpu_flips} {cpu_motion:?}"
        );
        // The matte's clip (scene_geometry::CHROMA_KEY_MATTE_CLIP, the owner's
        // 2026-12-15 halo) gives the edge its optical width back. The same
        // edge motion then crosses 0.5 on more texels than the unclipped,
        // twice-as-wide ramp did (45 -> 200 flips), so the flip count alone
        // is held to >= 80 %. What #2781 is about is held separately below:
        // the keyed edge moves less than the raw key's, and nothing flips
        // away from it.
        assert!(
            cpu_flips * 5 <= raw_flips,
            "CPU guided matte must cut shadow-edge flips by >=80%: raw={raw_flips}, cpu={cpu_flips}"
        );
        assert!(
            cpu_motion.far_flips * 4 <= raw_motion.far_flips.max(4),
            "CPU guided matte must not flip texels away from the keyed edge: raw={raw_motion:?}, cpu={cpu_motion:?}"
        );
        assert!(
            cpu_motion.row_jitter <= 0.8 * raw_motion.row_jitter,
            "CPU guided matte must steady the keyed edge: raw={raw_motion:?}, cpu={cpu_motion:?}"
        );

        // Also check Metal 1:1 full-frame parity when a Metal device is present.
        #[cfg(target_os = "macos")]
        {
            use crate::metal_compositor::{
                GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler,
                MetalSceneCompositor, SourceMask,
            };
            if let Some(mut gpu) = MetalSceneCompositor::new() {
                let mut metal_alpha = |bytes: &[u8], rev: u64| -> Vec<f32> {
                    let bgra: Vec<u8> = bytes
                        .chunks_exact(4)
                        .flat_map(|p| [p[2], p[1], p[0], p[3]])
                        .collect();
                    let mut compose = |bg: f64| -> Vec<u8> {
                        let source = GpuSource {
                            kind: GpuSourceKind::Camera,
                            bgra: &bgra,
                            content_key: Some(GpuSourceContentKey {
                                namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
                                revision: rev,
                                variant: 0,
                            }),
                            iosurface: None,
                            pixel_buffer: None,
                            texture: None,
                            width: w as usize,
                            height: h as usize,
                            dest: [0.0, 0.0, 1.0, 1.0],
                            crop: [0.0; 4],
                            mirror: false,
                            mask: SourceMask::None,
                            blend: true,
                            chroma_key: scene_chroma_key_into_metal(&spec),
                            camera_look: None,
                            corners: None,
                            sampler: GpuSourceSampler::Scene,
                            opacity: 1.0,
                        };
                        gpu.compose_bgra(w as usize, h as usize, [bg, bg, bg, 1.0], &[source])
                            .expect("metal compose")
                    };
                    let black = compose(0.0);
                    let white = compose(1.0);
                    (0..(w * h) as usize)
                        .map(|i| {
                            let diff = f32::from(white[i * 4 + 1]) - f32::from(black[i * 4 + 1]);
                            (1.0 - diff / 255.0).clamp(0.0, 1.0)
                        })
                        .collect()
                };
                let gpu1 = metal_alpha(&frame1, 1);
                let gpu2 = metal_alpha(&frame2, 2);
                let gpu_flips = gpu1
                    .iter()
                    .zip(&gpu2)
                    .filter(|&(&a, &b)| (a - b).abs() > 0.5)
                    .count();
                let parity_apart = plane1
                    .texels
                    .iter()
                    .zip(&gpu1)
                    .filter(|&(c, &g)| (c[3] - g).abs() > 0.05)
                    .count();
                eprintln!(
                    "[shadowed-left-head] Metal refined flips={gpu_flips}, CPU/Metal alpha apart (>0.05)={parity_apart} of {}",
                    w * h
                );
                let gpu_motion = keyed_edge_motion(w, h, &|i| gpu1[i], &|i| gpu2[i]);
                eprintln!("[shadowed-left-head] Metal {gpu_motion:?}");
                assert!(
                    gpu_flips * 5 <= raw_flips,
                    "Metal guided matte must cut shadow-edge flips by >=80%: raw={raw_flips}, metal={gpu_flips}"
                );
                assert!(
                    gpu_motion.far_flips * 4 <= raw_motion.far_flips.max(4),
                    "Metal guided matte must not flip texels away from the keyed edge: raw={raw_motion:?}, metal={gpu_motion:?}"
                );
                assert!(
                    gpu_motion.row_jitter <= 0.8 * raw_motion.row_jitter,
                    "Metal guided matte must steady the keyed edge: raw={raw_motion:?}, metal={gpu_motion:?}"
                );
                assert!(
                    parity_apart * 1000 <= (w * h) as usize,
                    "CPU and Metal guided matte must agree within 0.05 on >=99.9% of pixels, apart={parity_apart}"
                );
            }
        }
    });
}

/// The owner's 4K green-screen recording of 2026-12-15 (GPUI Beta 6): the
/// whole head edge "has that noise", a soft dark band about 33 output pixels
/// wide (p90 47) whose lumps changed shape every frame, after #2781's guided
/// matte. A camera's compressed chroma errs per 8×8 block, so on the
/// shadowed side whole blocks of screen and hair swing across the key at
/// once, more than the guided fit's window can average away. The fit then
/// ramps over its whole window: a faint halo outside the head and
/// see-through texels inside it.
///
/// [`shadowed_left_head_noisy_frame`] with an 8×8 block chroma error
/// (σ 4 CbCr units) on top, at a size whose short side gives the 4K
/// camera's 2-texel matte cell.
fn shadowed_left_head_block_chroma_frame(width: u32, height: u32, seed: u64) -> Vec<u8> {
    shadowed_left_head_block_chroma_frame_at(width, height, seed, 0.0)
}

/// [`shadowed_left_head_block_chroma_frame`] with the head's edge `shift`
/// texels to the right.
fn shadowed_left_head_block_chroma_frame_at(
    width: u32,
    height: u32,
    seed: u64,
    shift: f32,
) -> Vec<u8> {
    const BLOCK: usize = 8;
    let mut rgba = shadowed_left_head_noisy_frame_at(width, height, seed, shift);
    let (w, h) = (width as usize, height as usize);
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let mut rng = Rng::new(seed ^ 0x8b10_c4c4);
    let cb: Vec<f32> = (0..bw * bh).map(|_| rng.normal(4.0)).collect();
    let cr: Vec<f32> = (0..bw * bh).map(|_| rng.normal(4.0)).collect();
    for y in 0..h {
        for x in 0..w {
            let block = (y / BLOCK) * bw + x / BLOCK;
            let (ncb, ncr) = (cb[block], cr[block]);
            let o = (y * w + x) * 4;
            let shift = [1.402 * ncr, -0.344 * ncb - 0.714 * ncr, 1.772 * ncb];
            for c in 0..3 {
                rgba[o + c] = (f32::from(rgba[o + c]) + shift[c])
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
    }
    rgba
}

/// The true optical coverage of [`shadowed_left_head_noisy_frame`]'s hair.
fn shadowed_left_head_coverage(width: u32, x: u32, y: u32) -> f32 {
    let edge = (width as f32 * 0.5) + 12.0 * (y as f32 / 90.0).sin();
    1.0 / (1.0 + (-(x as f32 - edge) / 1.5).exp())
}

/// Halo (alpha > 0.05 on screen the hair does not cover) and holes (alpha
/// < 0.95 inside the hair) per row, and the median row's 10-90 % ramp width
/// in texels, of a full-frame alpha against the true coverage.
struct HeadEdgeMatte {
    halo_per_row: f64,
    holes_per_row: f64,
    median_ramp: f64,
}

fn head_edge_matte(width: u32, height: u32, alpha: &[f32]) -> HeadEdgeMatte {
    let (mut halo, mut holes) = (0usize, 0usize);
    let mut ramps = Vec::with_capacity(height as usize);
    for y in 0..height {
        let row = &alpha[(y * width) as usize..((y + 1) * width) as usize];
        for (x, &a) in row.iter().enumerate() {
            let coverage = shadowed_left_head_coverage(width, x as u32, y);
            if coverage < 0.01 && a > 0.05 {
                halo += 1;
            }
            if coverage > 0.99 && a < 0.95 {
                holes += 1;
            }
        }
        let low = row.iter().position(|&a| a > 0.1).unwrap_or(0);
        // A row that never reaches 0.9 ramps over the whole row, not 0.
        let high = row.iter().position(|&a| a > 0.9).unwrap_or(row.len());
        ramps.push(high.saturating_sub(low));
    }
    ramps.sort_unstable();
    HeadEdgeMatte {
        halo_per_row: halo as f64 / f64::from(height),
        holes_per_row: holes as f64 / f64::from(height),
        median_ramp: ramps[ramps.len() / 2] as f64,
    }
}

#[test]
fn shadowed_head_with_block_chroma_noise_keeps_a_tight_edge_on_cpu_and_metal() {
    in_own_rayon_pool(|| {
        // Short side 1620: the 2-texel matte cell of a 4K camera drawn 1:1.
        let (w, h) = (1620u32, 1620u32);
        assert_eq!(crate::scene_geometry::chroma_key_matte_cell(w, h, 1), 2);
        let spec = default_key_spec();
        let truth: Vec<f32> = (0..h)
            .flat_map(|y| (0..w).map(move |x| shadowed_left_head_coverage(w, x, y)))
            .collect();
        let optical = head_edge_matte(w, h, &truth);
        // The thresholds: the optical edge's own ramp, doubled; under one
        // halo texel per row; and a few holes per row (the camera's block
        // errors inside the spill-lit hair).
        let check = |path: &str, frame: u64, matte: &HeadEdgeMatte| {
            eprintln!(
                "[head-edge block chroma] {path} frame {frame}: halo/row={:.2} holes/row={:.2} median 10-90 ramp={} texels (optical {})",
                matte.halo_per_row, matte.holes_per_row, matte.median_ramp, optical.median_ramp
            );
            assert!(
                matte.halo_per_row <= 1.0,
                "{path}: a faint halo outside the head ({:.2} texels per row)",
                matte.halo_per_row
            );
            assert!(
                matte.holes_per_row <= 8.0,
                "{path}: see-through texels inside the hair ({:.2} per row)",
                matte.holes_per_row
            );
            assert!(
                matte.median_ramp <= 2.0 * optical.median_ramp,
                "{path}: the edge ramps over {} texels, the optical edge over {}",
                matte.median_ramp,
                optical.median_ramp
            );
        };
        let frames: Vec<Vec<u8>> = (0..2)
            .map(|seed| shadowed_left_head_block_chroma_frame(w, h, 201 + seed))
            .collect();
        // The frames in turn, as the Metal pass below keys them on one
        // compositor (its matte's temporal average sees the frame before).
        let mut cpu_alphas = Vec::new();
        let mut previous = None;
        for (index, bytes) in frames.iter().enumerate() {
            let source = RgbaSource {
                bytes,
                width: w,
                height: h,
                format: SourcePixelFormat::Rgba,
            };
            let (plane, matte) = KeyedLevelPlane::build_after(
                &source,
                &spec,
                crate::protocol::CameraLook::default(),
                0,
                previous.as_ref(),
                true,
            );
            previous = matte;
            let alpha: Vec<f32> = plane.texels.iter().map(|texel| texel[3]).collect();
            check("CPU", index as u64, &head_edge_matte(w, h, &alpha));
            cpu_alphas.push(alpha);
        }

        #[cfg(target_os = "macos")]
        {
            use crate::metal_compositor::{
                GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler,
                MetalSceneCompositor, SourceMask,
            };
            if let Some(mut gpu) = MetalSceneCompositor::new() {
                for (index, bytes) in frames.iter().enumerate() {
                    let bgra: Vec<u8> = bytes
                        .chunks_exact(4)
                        .flat_map(|p| [p[2], p[1], p[0], p[3]])
                        .collect();
                    let mut compose = |bg: f64| -> Vec<u8> {
                        let source = GpuSource {
                            kind: GpuSourceKind::Camera,
                            bgra: &bgra,
                            content_key: Some(GpuSourceContentKey {
                                namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
                                revision: 300 + index as u64,
                                variant: 0,
                            }),
                            iosurface: None,
                            pixel_buffer: None,
                            texture: None,
                            width: w as usize,
                            height: h as usize,
                            dest: [0.0, 0.0, 1.0, 1.0],
                            crop: [0.0; 4],
                            mirror: false,
                            mask: SourceMask::None,
                            blend: true,
                            chroma_key: scene_chroma_key_into_metal(&spec),
                            camera_look: None,
                            corners: None,
                            sampler: GpuSourceSampler::Scene,
                            opacity: 1.0,
                        };
                        gpu.compose_bgra(w as usize, h as usize, [bg, bg, bg, 1.0], &[source])
                            .expect("metal compose")
                    };
                    let black = compose(0.0);
                    let white = compose(1.0);
                    let alpha: Vec<f32> = (0..(w * h) as usize)
                        .map(|i| {
                            let diff = f32::from(white[i * 4 + 1]) - f32::from(black[i * 4 + 1]);
                            (1.0 - diff / 255.0).clamp(0.0, 1.0)
                        })
                        .collect();
                    check("Metal", index as u64, &head_edge_matte(w, h, &alpha));
                    let apart = cpu_alphas[index]
                        .iter()
                        .zip(&alpha)
                        .filter(|&(&c, &g)| (c - g).abs() > 0.05)
                        .count();
                    eprintln!(
                        "[head-edge block chroma] CPU/Metal alpha apart (>0.05) frame {index}: {apart} of {}",
                        w * h
                    );
                    assert!(
                        apart * 1000 <= (w * h) as usize,
                        "CPU and Metal refined mattes must agree within 0.05 on >=99.9% of texels, apart={apart}"
                    );
                }
            }
        }
    });
}

/// A camera's frames keyed in turn on the CPU (each matte averaging with the
/// frame before), or each on its own (`in_turn == false`): their alpha.
fn cpu_alphas(
    frames: &[Vec<u8>],
    w: u32,
    h: u32,
    spec: &ChromaKeySpec,
    in_turn: bool,
) -> Vec<Vec<f32>> {
    let look = crate::protocol::CameraLook::default();
    let mut previous: Option<ChromaKeyMatte> = None;
    frames
        .iter()
        .map(|bytes| {
            let source = RgbaSource {
                bytes,
                width: w,
                height: h,
                format: SourcePixelFormat::Rgba,
            };
            let (plane, matte) =
                KeyedLevelPlane::build_after(&source, spec, look, 0, previous.as_ref(), in_turn);
            if in_turn {
                previous = matte;
            }
            plane.texels.iter().map(|texel| texel[3]).collect()
        })
        .collect()
}

/// The same frames keyed in turn by one Metal compositor (new revisions of
/// one camera, like a recording), drawn 1:1: their alpha. `None` without a
/// Metal device.
#[cfg(target_os = "macos")]
fn metal_alphas_in_turn(
    frames: &[Vec<u8>],
    w: u32,
    h: u32,
    spec: &ChromaKeySpec,
) -> Option<Vec<Vec<f32>>> {
    use crate::metal_compositor::{
        GpuSource, GpuSourceContentKey, GpuSourceKind, GpuSourceSampler, MetalSceneCompositor,
        SourceMask,
    };
    let mut gpu = MetalSceneCompositor::new()?;
    let alphas = frames
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let bgra: Vec<u8> = bytes
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0], p[3]])
                .collect();
            let mut compose = |bg: f64| -> Vec<u8> {
                let source = GpuSource {
                    kind: GpuSourceKind::Camera,
                    bgra: &bgra,
                    content_key: Some(GpuSourceContentKey {
                        namespace: CAMERA_CAPTURE_STORAGE_CONTENT_NAMESPACE,
                        revision: 700 + index as u64,
                        variant: 0,
                    }),
                    iosurface: None,
                    pixel_buffer: None,
                    texture: None,
                    width: w as usize,
                    height: h as usize,
                    dest: [0.0, 0.0, 1.0, 1.0],
                    crop: [0.0; 4],
                    mirror: false,
                    mask: SourceMask::None,
                    blend: true,
                    chroma_key: scene_chroma_key_into_metal(spec),
                    camera_look: None,
                    corners: None,
                    sampler: GpuSourceSampler::Scene,
                    opacity: 1.0,
                };
                gpu.compose_bgra(w as usize, h as usize, [bg, bg, bg, 1.0], &[source])
                    .expect("metal compose")
            };
            // The second compose draws the kept texture: one key a frame.
            let black = compose(0.0);
            let white = compose(1.0);
            (0..(w * h) as usize)
                .map(|i| {
                    let diff = f32::from(white[i * 4 + 1]) - f32::from(black[i * 4 + 1]);
                    (1.0 - diff / 255.0).clamp(0.0, 1.0)
                })
                .collect()
        })
        .collect();
    Some(alphas)
}

/// CPU and Metal temporal mattes agree within 0.05 on >= 99.9 % of texels,
/// frame by frame.
#[cfg(target_os = "macos")]
fn assert_temporal_mattes_agree(label: &str, w: u32, h: u32, cpu: &[Vec<f32>], gpu: &[Vec<f32>]) {
    for (index, (c, g)) in cpu.iter().zip(gpu).enumerate() {
        let apart = c
            .iter()
            .zip(g)
            .filter(|&(&c, &g)| (c - g).abs() > 0.05)
            .count();
        eprintln!(
            "[W282 {label}] CPU/Metal alpha apart (>0.05) frame {index}: {apart} of {}",
            w * h
        );
        assert!(
            apart * 1000 <= (w * h) as usize,
            "{label} frame {index}: CPU and Metal temporal mattes must agree within 0.05 on >=99.9% of texels, apart={apart}"
        );
    }
}

/// Mean per-row edge motion over a camera's frame pairs once the temporal
/// average has settled (from the third frame).
fn settled_edge_motion(w: u32, h: u32, alphas: &[Vec<f32>]) -> f32 {
    let pairs = &alphas[2..];
    pairs
        .windows(2)
        .map(|pair| keyed_edge_motion(w, h, &|i| pair[0][i], &|i| pair[1][i]).row_jitter)
        .sum::<f32>()
        / (pairs.len() - 1) as f32
}

/// The owner's 4K green-screen recording of 2026-12-16 (W282, after the
/// matte's clip): on the frames where the head held still, the left head
/// edge still moved 2.25 px std from frame to frame against the sunlit wall.
/// Each camera frame brings fresh chroma noise to the raw key, and the
/// guided fit's offset is the window's mean raw alpha, so the whole local
/// edge moves with it. The matte's motion-gated temporal average
/// (`scene_geometry::CHROMA_KEY_MATTE_TEMPORAL_KEEP`, the Metal pass's
/// `k_matte_temporal`) must steady a still edge, follow a moving one, and
/// match on CPU and Metal frame after frame.
#[test]
fn shadowed_head_edge_holds_still_over_frames_and_follows_a_moving_head_on_cpu_and_metal() {
    in_own_rayon_pool(|| {
        const FRAMES: usize = 6;
        // The 2-texel matte cell of a 4K camera drawn 1:1.
        let (w, h) = (1620u32, 1620u32);
        let spec = default_key_spec();
        // Mean per-row keyed edge (transparent texels per row).
        let edge = |alpha: &[f32]| -> f32 { alpha.iter().map(|a| 1.0 - a).sum::<f32>() / h as f32 };

        // A still head, fresh camera noise every frame.
        let still: Vec<Vec<u8>> = (0..FRAMES)
            .map(|index| shadowed_left_head_block_chroma_frame(w, h, 401 + index as u64))
            .collect();
        let on_its_own = cpu_alphas(&still, w, h, &spec, false);
        let cpu_still = cpu_alphas(&still, w, h, &spec, true);
        let (alone, averaged) = (
            settled_edge_motion(w, h, &on_its_own),
            settled_edge_motion(w, h, &cpu_still),
        );
        eprintln!(
            "[W282 still head] CPU edge motion per frame: each frame on its own {alone:.3} texels, in turn {averaged:.3} ({:.2}x)",
            averaged / alone
        );
        assert!(
            averaged <= 0.6 * alone,
            "the temporal average must steady a still edge: {averaged:.3} texels a frame against {alone:.3} on its own"
        );
        // What the average itself does to a still edge's place (fewer
        // see-through texels inside the hair), to tell lag from it below.
        let still_offset = edge(&on_its_own[FRAMES - 1]) - edge(&cpu_still[FRAMES - 1]);

        // A moving head: the average must not trail it.
        let mut cpu_moving = Vec::new();
        for speed in [1.0f32, 4.0] {
            let frames: Vec<Vec<u8>> = (0..FRAMES)
                .map(|index| {
                    shadowed_left_head_block_chroma_frame_at(
                        w,
                        h,
                        501 + index as u64,
                        speed * index as f32,
                    )
                })
                .collect();
            let alphas = cpu_alphas(&frames, w, h, &spec, true);
            let last_alone = cpu_alphas(&frames[FRAMES - 1..], w, h, &spec, false);
            let lag = edge(&last_alone[0]) - edge(&alphas[FRAMES - 1]) - still_offset;
            eprintln!(
                "[W282 moving head] {speed} texels a frame: the averaged edge trails the frame's own by {lag:.2} texels (still offset {still_offset:.2})"
            );
            assert!(
                lag.abs() <= 1.5,
                "the temporal average must follow a head moving {speed} texels a frame: it trails by {lag:.2} texels"
            );
            cpu_moving.push((frames, alphas));
        }

        #[cfg(target_os = "macos")]
        {
            if let Some(metal_still) = metal_alphas_in_turn(&still, w, h, &spec) {
                let metal = settled_edge_motion(w, h, &metal_still);
                eprintln!(
                    "[W282 still head] Metal edge motion per frame in turn {metal:.3} texels ({:.2}x the CPU frame on its own)",
                    metal / alone
                );
                assert!(
                    metal <= 0.6 * alone,
                    "Metal's temporal average must steady a still edge: {metal:.3} against {alone:.3}"
                );
                assert_temporal_mattes_agree("still head", w, h, &cpu_still, &metal_still);
                for (frames, cpu) in &cpu_moving {
                    let metal_moving = metal_alphas_in_turn(frames, w, h, &spec).expect("metal");
                    assert_temporal_mattes_agree("moving head", w, h, cpu, &metal_moving);
                }
            }
        }
    });
}

/// Neon's review of W282 (#3145): a hand or a shirt whose luma matches the
/// screen's moves without any luma change, so a luma-only motion gate kept
/// averaging its cells with the screen they covered a frame ago: a
/// see-through leading edge and a ghost trailing edge for about three
/// frames. A frame of that: a bright green screen and a skin colour of the
/// same BT.601 luma meeting at a vertical edge `edge` texels in, the skin on
/// the left, with the fixtures' sensor and 8×8 block chroma noise.
fn isoluminant_subject_frame(width: u32, height: u32, seed: u64, edge: f32) -> Vec<u8> {
    const BLOCK: usize = 8;
    let (w, h) = (width as usize, height as usize);
    let screen = [40.0f32, 160.0, 60.0];
    let luma = |c: [f32; 3]| (77.0 * c[0] + 150.0 * c[1] + 29.0 * c[2]) / 256.0;
    let tint = [200.0f32, 60.0, 40.0];
    let skin = tint.map(|channel| channel * luma(screen) / luma(tint));
    let mut rng = Rng::new(seed);
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let cb: Vec<f32> = (0..bw * bh).map(|_| rng.normal(4.0)).collect();
    let cr: Vec<f32> = (0..bw * bh).map(|_| rng.normal(4.0)).collect();
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let cover = 1.0 / (1.0 + ((x as f32 - edge) / 1.5).exp());
            let block = (y / BLOCK) * bw + x / BLOCK;
            let (ncb, ncr) = (cb[block], cr[block]);
            let ny = rng.normal(1.8);
            let shift = [1.402 * ncr, -0.344 * ncb - 0.714 * ncr, 1.772 * ncb];
            let o = (y * w + x) * 4;
            for c in 0..3 {
                let value = screen[c] * (1.0 - cover) + skin[c] * cover + ny + shift[c];
                rgba[o + c] = value.round().clamp(0.0, 255.0) as u8;
            }
            rgba[o + 3] = 255;
        }
    }
    rgba
}

/// The temporal average must not hold back a subject whose luma matches the
/// screen's: moving 20 texels a frame either way, the last frame's matte in
/// turn matches the frame's own (the colour moved, so the newest frame
/// counts), on CPU and on Metal.
#[test]
fn isoluminant_moving_subject_is_not_averaged_with_the_screen_it_crossed_on_cpu_and_metal() {
    in_own_rayon_pool(|| {
        const FRAMES: usize = 5;
        let (w, h) = (1620u32, 1620u32);
        let spec = default_key_spec();
        for speed in [20.0f32, -20.0] {
            let frames: Vec<Vec<u8>> = (0..FRAMES)
                .map(|index| {
                    isoluminant_subject_frame(
                        w,
                        h,
                        901 + index as u64,
                        w as f32 * 0.5 + speed * (index as f32 - 2.0),
                    )
                })
                .collect();
            let in_turn = cpu_alphas(&frames, w, h, &spec, true);
            let alone = cpu_alphas(&frames[FRAMES - 1..], w, h, &spec, false);
            let held_back = in_turn[FRAMES - 1]
                .iter()
                .zip(&alone[0])
                .filter(|&(&t, &a)| (t - a).abs() > 0.25)
                .count() as f64
                / f64::from(h);
            eprintln!(
                "[W282 isoluminant subject] {speed} texels a frame: texels held back by the average per row {held_back:.2}"
            );
            assert!(
                held_back <= 1.0,
                "a subject of the screen's luma moving {speed} texels a frame must not be averaged with the screen it crossed: {held_back:.2} texels per row differ from the frame's own matte"
            );
            #[cfg(target_os = "macos")]
            {
                if let Some(metal) = metal_alphas_in_turn(&frames, w, h, &spec) {
                    assert_temporal_mattes_agree("isoluminant subject", w, h, &in_turn, &metal);
                }
            }
        }
    });
}

/// Neon's review of W282: on a 1080p or 720p camera drawn 1:1 the matte
/// cell is one texel, whose luma is twice as noisy as a 4K camera's 2-texel
/// cell, so the luma gate's thresholds scale with the cell
/// (`CHROMA_KEY_MATTE_MOTION_LUMA`). Under heavier sensor luma noise than
/// the fixture's (σ about 2.9 levels), the still edge must still steady.
#[test]
fn shadowed_head_edge_holds_still_on_a_noisy_720p_camera_on_cpu_and_metal() {
    in_own_rayon_pool(|| {
        const FRAMES: usize = 6;
        let (w, h) = (1280u32, 720u32);
        assert_eq!(crate::scene_geometry::chroma_key_matte_cell(w, h, 1), 1);
        let spec = default_key_spec();
        let frames: Vec<Vec<u8>> = (0..FRAMES)
            .map(|index| {
                let mut rgba = shadowed_left_head_block_chroma_frame(w, h, 601 + index as u64);
                let mut rng = Rng::new(0x5eed_0720 ^ index as u64);
                for pixel in rgba.chunks_exact_mut(4) {
                    let noise = rng.normal(2.2);
                    for channel in &mut pixel[..3] {
                        *channel = (f32::from(*channel) + noise).round().clamp(0.0, 255.0) as u8;
                    }
                }
                rgba
            })
            .collect();
        let alone = settled_edge_motion(w, h, &cpu_alphas(&frames, w, h, &spec, false));
        let in_turn_alphas = cpu_alphas(&frames, w, h, &spec, true);
        let averaged = settled_edge_motion(w, h, &in_turn_alphas);
        eprintln!(
            "[W282 noisy 720p] CPU edge motion per frame: each frame on its own {alone:.3} texels, in turn {averaged:.3} ({:.2}x)",
            averaged / alone
        );
        assert!(
            averaged <= 0.7 * alone,
            "the temporal average must steady a still edge on a noisy 1-texel matte cell: {averaged:.3} against {alone:.3}"
        );
        #[cfg(target_os = "macos")]
        {
            if let Some(metal) = metal_alphas_in_turn(&frames, w, h, &spec) {
                assert_temporal_mattes_agree("noisy 720p", w, h, &in_turn_alphas, &metal);
            }
        }
    });
}

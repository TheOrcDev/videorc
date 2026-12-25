//! The green screen on the processor as it was before W211, word for word:
//! the reference the faster steps must match bit for bit. Only the names of
//! the modules around it differ.
use super::*;
use crate::scene_geometry::{
    CHROMA_KEY_EDGE_DESPILL_PROXIMITY_GAIN, CHROMA_KEY_MATTE_EPSILON, CHROMA_KEY_SPECK_KEPT_ALPHA,
    CHROMA_KEY_SPECK_RING, chroma_key_alpha_rgb, chroma_key_matte_clip,
    chroma_key_matte_temporal_weight,
};

pub struct ChromaKeySpecks {
    cell: usize,
    cells_width: usize,
    dropped: Vec<bool>,
}

impl ChromaKeySpecks {
    pub fn find(
        width: usize,
        height: usize,
        cell: usize,
        alpha_at: impl Fn(usize, usize) -> f32,
    ) -> Self {
        let cell = cell.max(1);
        let (cells_width, cells_height) = (width.div_ceil(cell), height.div_ceil(cell));
        let threshold = CHROMA_KEY_SPECK_KEPT_ALPHA as f32;
        let mut kept = vec![false; cells_width * cells_height];
        for y in 0..height {
            for x in 0..width {
                if alpha_at(x, y) > threshold {
                    kept[(y / cell) * cells_width + x / cell] = true;
                }
            }
        }
        let ring = CHROMA_KEY_SPECK_RING as isize;
        let inside = |x: isize, y: isize| -> bool {
            x >= 0 && y >= 0 && (x as usize) < cells_width && (y as usize) < cells_height
        };
        // Out past the frame is kept for the ring (it may hide more of the
        // patch) and never an enclosed window.
        let kept_at = |x: isize, y: isize| -> bool {
            !inside(x, y) || kept[y as usize * cells_width + x as usize]
        };
        let mut enclosed = vec![false; cells_width * cells_height];
        for cy in 0..cells_height as isize {
            for cx in 0..cells_width as isize {
                let ring_is_clear = (-ring..=ring).all(|dy| {
                    let step = if dy.abs() == ring {
                        1
                    } else {
                        (2 * ring) as usize
                    };
                    (-ring..=ring)
                        .step_by(step)
                        .all(|dx| !kept_at(cx + dx, cy + dy))
                });
                enclosed[cy as usize * cells_width + cx as usize] = ring_is_clear;
            }
        }
        let reach = ring - 1;
        let mut dropped = vec![false; cells_width * cells_height];
        for cy in 0..cells_height as isize {
            for cx in 0..cells_width as isize {
                dropped[cy as usize * cells_width + cx as usize] = (-reach..=reach).any(|dy| {
                    (-reach..=reach).any(|dx| {
                        let (x, y) = (cx + dx, cy + dy);
                        inside(x, y) && enclosed[y as usize * cells_width + x as usize]
                    })
                });
            }
        }
        Self {
            cell,
            cells_width,
            dropped,
        }
    }

    /// Whether keyed texel (`x`, `y`) is dropped.
    #[inline]
    pub fn drops(&self, x: usize, y: usize) -> bool {
        self.dropped[(y / self.cell) * self.cells_width + x / self.cell]
    }
}

pub struct ChromaKeySpillZone {
    cell: usize,
    cells_width: usize,
    cells_height: usize,
    smoothed: Vec<f32>,
}

impl ChromaKeySpillZone {
    pub fn find(
        width: usize,
        height: usize,
        cell: usize,
        alpha_at: impl Fn(usize, usize) -> f32,
    ) -> Self {
        let cell = cell.max(1);
        let (cells_width, cells_height) =
            (width.div_ceil(cell).max(1), height.div_ceil(cell).max(1));
        let mut means = vec![0.0f32; cells_width * cells_height];
        for (index, mean) in means.iter_mut().enumerate() {
            let (cx, cy) = (index % cells_width, index / cells_width);
            let (x_end, y_end) = (((cx + 1) * cell).min(width), ((cy + 1) * cell).min(height));
            let mut sum = 0.0f32;
            for y in cy * cell..y_end {
                for x in cx * cell..x_end {
                    sum += alpha_at(x, y);
                }
            }
            let count = (x_end.saturating_sub(cx * cell) * y_end.saturating_sub(cy * cell)) as f32;
            *mean = if count > 0.0 { sum / count } else { 1.0 };
        }
        let at = |x: isize, y: isize| -> f32 {
            let x = x.clamp(0, cells_width as isize - 1) as usize;
            let y = y.clamp(0, cells_height as isize - 1) as usize;
            means[y * cells_width + x]
        };
        const WEIGHTS: [f32; 3] = [1.0, 2.0, 1.0];
        let mut smoothed = vec![0.0f32; cells_width * cells_height];
        for (index, out) in smoothed.iter_mut().enumerate() {
            let (cx, cy) = (
                (index % cells_width) as isize,
                (index / cells_width) as isize,
            );
            let mut sum = 0.0f32;
            for (dy, wy) in (-1..=1).zip(WEIGHTS) {
                for (dx, wx) in (-1..=1).zip(WEIGHTS) {
                    sum += wx * wy * at(cx + dx, cy + dy);
                }
            }
            *out = sum / 16.0;
        }
        Self {
            cell,
            cells_width,
            cells_height,
            smoothed,
        }
    }

    /// Keyed texel (`x`, `y`)'s proximity to the keyed-out area, 0..=1.
    pub fn proximity(&self, x: usize, y: usize) -> f32 {
        let cell = self.cell as f32;
        let axis = |texel: usize, cells: usize| -> (usize, usize, f32) {
            let at = ((texel as f32 + 0.5) / cell - 0.5).clamp(0.0, (cells - 1) as f32);
            let first = at.floor() as usize;
            (first, (first + 1).min(cells - 1), at - first as f32)
        };
        let (x0, x1, wx) = axis(x, self.cells_width);
        let (y0, y1, wy) = axis(y, self.cells_height);
        let value = |cx: usize, cy: usize| self.smoothed[cy * self.cells_width + cx];
        let top = value(x0, y0) * (1.0 - wx) + value(x1, y0) * wx;
        let bottom = value(x0, y1) * (1.0 - wx) + value(x1, y1) * wx;
        let alpha = top * (1.0 - wy) + bottom * wy;
        ((1.0 - alpha) * CHROMA_KEY_EDGE_DESPILL_PROXIMITY_GAIN as f32).clamp(0.0, 1.0)
    }
}

pub struct ChromaKeyMatte {
    cell: usize,
    cells_width: usize,
    cells_height: usize,
    /// Smoothed linear coefficients `[mean_a, mean_b]` per cell.
    ab: Vec<[f32; 2]>,
    /// The cell means `[I, p]` the fit used, `p` after the temporal
    /// average, and the cells' mean colour `[Cb, Cr]`: the next frame's
    /// history.
    means: Vec<[f32; 2]>,
    chroma: Vec<[f32; 2]>,
}

impl ChromaKeyMatte {
    /// The matte for the camera's next frame after `previous`, the same
    /// camera's matte one frame earlier: each cell's alpha is averaged with
    /// it where the guide luma (`luma_at`) and the colour (`chroma_at`,
    /// [`chroma_key_guide_chroma_u8`]) held still
    /// ([`CHROMA_KEY_MATTE_TEMPORAL_KEEP`]). A `previous` of another size or
    /// cell is ignored; `None` is the frame on its own.
    pub fn find_after(
        width: usize,
        height: usize,
        cell: usize,
        luma_at: impl Fn(usize, usize) -> f32,
        chroma_at: impl Fn(usize, usize) -> [f32; 2],
        alpha_at: impl Fn(usize, usize) -> f32,
        previous: Option<&ChromaKeyMatte>,
    ) -> Self {
        let cell = cell.max(1);
        let (cells_width, cells_height) =
            (width.div_ceil(cell).max(1), height.div_ceil(cell).max(1));
        let cell_count = cells_width * cells_height;
        // Step 1: cell means of (I, p) and of the colour.
        let mut means = vec![[0.0f32; 2]; cell_count];
        let mut chroma = vec![[0.0f32; 2]; cell_count];
        for (index, (out, out_chroma)) in means.iter_mut().zip(chroma.iter_mut()).enumerate() {
            let (cx, cy) = (index % cells_width, index / cells_width);
            let (x_end, y_end) = (((cx + 1) * cell).min(width), ((cy + 1) * cell).min(height));
            let mut sum_i = 0.0f32;
            let mut sum_p = 0.0f32;
            let mut sum_c = [0.0f32; 2];
            for y in cy * cell..y_end {
                for x in cx * cell..x_end {
                    sum_i += luma_at(x, y);
                    sum_p += alpha_at(x, y);
                    let [cb, cr] = chroma_at(x, y);
                    sum_c[0] += cb;
                    sum_c[1] += cr;
                }
            }
            let count = (x_end.saturating_sub(cx * cell) * y_end.saturating_sub(cy * cell)) as f32;
            if count > 0.0 {
                *out = [sum_i / count, sum_p / count];
                *out_chroma = sum_c.map(|sum| sum / count);
            }
        }
        // Step 1b: the temporal average where the picture held still (the
        // Metal pass's `k_matte_temporal`).
        if let Some(history) = previous.filter(|previous| {
            previous.cell == cell
                && previous.cells_width == cells_width
                && previous.cells_height == cells_height
        }) {
            let current = means.clone();
            for (index, out) in means.iter_mut().enumerate() {
                let (cx, cy) = (index % cells_width, index / cells_width);
                let (mut luma_motion, mut chroma_motion) = (0.0f32, 0.0f32);
                for ny in cy.saturating_sub(1)..=(cy + 1).min(cells_height - 1) {
                    for nx in cx.saturating_sub(1)..=(cx + 1).min(cells_width - 1) {
                        let at = ny * cells_width + nx;
                        luma_motion =
                            luma_motion.max((current[at][0] - history.means[at][0]).abs());
                        chroma_motion = chroma_motion
                            .max((chroma[at][0] - history.chroma[at][0]).abs())
                            .max((chroma[at][1] - history.chroma[at][1]).abs());
                    }
                }
                let weight = chroma_key_matte_temporal_weight(luma_motion, chroma_motion, cell);
                out[1] = history.means[index][1] * (1.0 - weight) + out[1] * weight;
            }
        }
        // Step 2: box-mean (I, p, I^2, I*p) over (2*R + 1)^2 cells via
        // separable 1D box passes (mathematically identical to the Metal
        // 2D kernel and O(1) in radius per cell).
        let stats: Vec<[f32; 4]> = means.iter().map(|&[i, p]| [i, p, i * i, i * p]).collect();
        let mean_stats =
            box_mean_cells::<4>(&stats, cells_width, cells_height, CHROMA_KEY_MATTE_RADIUS);
        let eps = CHROMA_KEY_MATTE_EPSILON as f32;
        let raw_ab: Vec<[f32; 2]> = mean_stats
            .into_iter()
            .map(|[mean_i, mean_p, mean_ii, mean_ip]| {
                let var_i = (mean_ii - mean_i * mean_i).max(0.0);
                let cov_ip = mean_ip - mean_i * mean_p;
                let a = cov_ip / (var_i + eps);
                let b = mean_p - a * mean_i;
                [a, b]
            })
            .collect();
        // Step 3: box-mean (a, b) over (2*R + 1)^2 cells.
        let ab = box_mean_cells::<2>(&raw_ab, cells_width, cells_height, CHROMA_KEY_MATTE_RADIUS);
        Self {
            cell,
            cells_width,
            cells_height,
            ab,
            means,
            chroma,
        }
    }

    /// Refined alpha in `0..=1` at keyed texel `(x, y)` guided by its
    /// normalized full-resolution luma `luma` (`0..=1`).
    #[inline]
    pub fn alpha_at(&self, x: usize, y: usize, luma: f32) -> f32 {
        let cell = self.cell as f32;
        let axis = |texel: usize, cells: usize| -> (usize, usize, f32) {
            let at = ((texel as f32 + 0.5) / cell - 0.5).clamp(0.0, (cells - 1) as f32);
            let first = at.floor() as usize;
            (first, (first + 1).min(cells - 1), at - first as f32)
        };
        let (x0, x1, wx) = axis(x, self.cells_width);
        let (y0, y1, wy) = axis(y, self.cells_height);
        let value = |cx: usize, cy: usize| self.ab[cy * self.cells_width + cx];
        let tl = value(x0, y0);
        let tr = value(x1, y0);
        let bl = value(x0, y1);
        let br = value(x1, y1);
        let top_a = tl[0] * (1.0 - wx) + tr[0] * wx;
        let bot_a = bl[0] * (1.0 - wx) + br[0] * wx;
        let mean_a = top_a * (1.0 - wy) + bot_a * wy;
        let top_b = tl[1] * (1.0 - wx) + tr[1] * wx;
        let bot_b = bl[1] * (1.0 - wx) + br[1] * wx;
        let mean_b = top_b * (1.0 - wy) + bot_b * wy;
        chroma_key_matte_clip(mean_a * luma + mean_b)
    }
}

fn box_mean_cells<const N: usize>(
    input: &[[f32; N]],
    width: usize,
    height: usize,
    radius: usize,
) -> Vec<[f32; N]> {
    let inv = 1.0 / (2 * radius + 1) as f32;
    let r = radius as isize;
    let mut horiz = vec![[0.0f32; N]; width * height];
    for y in 0..height {
        let row = &input[y * width..(y + 1) * width];
        let out_row = &mut horiz[y * width..(y + 1) * width];
        for (x, out) in out_row.iter_mut().enumerate() {
            let mut sum = [0.0f32; N];
            for dx in -r..=r {
                let sx = (x as isize + dx).clamp(0, width as isize - 1) as usize;
                for c in 0..N {
                    sum[c] += row[sx][c];
                }
            }
            for c in 0..N {
                out[c] = sum[c] * inv;
            }
        }
    }
    let mut out = vec![[0.0f32; N]; width * height];
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0f32; N];
            for dy in -r..=r {
                let sy = (y as isize + dy).clamp(0, height as isize - 1) as usize;
                let src = horiz[sy * width + x];
                for c in 0..N {
                    sum[c] += src[c];
                }
            }
            let dst = &mut out[y * width + x];
            for c in 0..N {
                dst[c] = sum[c] * inv;
            }
        }
    }
    out
}

pub(super) struct KeyedLevelPlane {
    pub(super) width: usize,
    pub(super) height: usize,
    /// Premultiplied: `[r × a, g × a, b × a, a]`, colour in 0..=255 units,
    /// alpha in 0..=1, after despill and the camera look.
    pub(super) texels: Vec<[f32; 4]>,
}

impl KeyedLevelPlane {
    /// [`Self::build`] for the camera's next frame after the one whose guided
    /// matte is `previous`, as the Metal key pass keys a camera's frames in
    /// turn; also returns this frame's matte for the frame after.
    pub(super) fn build_after(
        source: &RgbaSource<'_>,
        spec: &ChromaKeySpec,
        look: crate::protocol::CameraLook,
        level: u32,
        previous: Option<&ChromaKeyMatte>,
    ) -> (Self, Option<ChromaKeyMatte>) {
        green_screen_timing::start();
        let judged = KeyJudgedPlane::build(source);
        green_screen_timing::lap("judged");
        let block = 1usize << level.min(31);
        let (width, height) = (source.width as usize, source.height as usize);
        let (level_width, level_height) = (width.div_ceil(block), height.div_ceil(block));
        let mut raw_texels = vec![[0.0f32; 4]; level_width * level_height];
        let mut guide_luma = vec![0.0f32; level_width * level_height];
        let mut guide_chroma = vec![[0.0f32; 2]; level_width * level_height];
        // Pass 1: key every camera texel and average each block, premultiplied,
        // while keeping the block's unkeyed BT.601 luma and CbCr for the
        // guided matte refinement pass.
        raw_texels
            .par_chunks_mut(level_width.max(1))
            .zip(guide_luma.par_chunks_mut(level_width.max(1)))
            .zip(guide_chroma.par_chunks_mut(level_width.max(1)))
            .enumerate()
            .for_each(|(level_y, ((row, luma_row), chroma_row))| {
                let rows = level_y * block..((level_y + 1) * block).min(height);
                for (level_x, ((out, out_luma), out_chroma)) in row
                    .iter_mut()
                    .zip(luma_row.iter_mut())
                    .zip(chroma_row.iter_mut())
                    .enumerate()
                {
                    let columns = level_x * block..((level_x + 1) * block).min(width);
                    let mut sum = [0.0f32; 4];
                    let mut luma_sum = 0.0f32;
                    let mut chroma_sum = [0.0f32; 2];
                    for y in rows.clone() {
                        for x in columns.clone() {
                            let (r, g, b, a) = read_source_rgba(source, x as u32, y as u32);
                            luma_sum += chroma_key_guide_luma_u8(r, g, b);
                            let [cb, cr] = chroma_key_guide_chroma_u8(r, g, b);
                            chroma_sum[0] += cb;
                            chroma_sum[1] += cr;
                            // The capture alpha threshold every CPU blit
                            // applies, and Hide edges (plan 227 B).
                            if a < 16
                                || !spec.edges.keeps_texel(
                                    x as u32,
                                    y as u32,
                                    source.width,
                                    source.height,
                                )
                            {
                                continue;
                            }
                            let alpha = f32::from(chroma_key_alpha_rgb(
                                spec,
                                judged.rgb(x as u32, y as u32),
                            )) / 255.0;
                            sum[0] += f32::from(r) * alpha;
                            sum[1] += f32::from(g) * alpha;
                            sum[2] += f32::from(b) * alpha;
                            sum[3] += alpha;
                        }
                    }
                    let count = (rows.len() * columns.len()) as f32;
                    *out = sum.map(|channel| channel / count.max(1.0));
                    *out_luma = luma_sum / count.max(1.0);
                    *out_chroma = chroma_sum.map(|channel| channel / count.max(1.0));
                }
            });
        green_screen_timing::lap("pass 1");
        // The speck cleanup, on pass 1's alpha (the Metal pass's three speck
        // kernels between its two passes).
        let specks = ChromaKeySpecks::find(
            level_width,
            level_height,
            chroma_key_speck_cell(source.width, source.height, block as u32),
            |x, y| raw_texels[y * level_width + x][3],
        );
        green_screen_timing::lap("specks");
        // How near the keyed-out area each level texel is: the spill zone's
        // cells, a share of the camera frame (the Metal pass's two spill
        // kernels). The despill is stronger where that is high.
        let spill_zone = ChromaKeySpillZone::find(
            level_width,
            level_height,
            chroma_key_spill_cell(source.width, source.height, block as u32),
            |x, y| raw_texels[y * level_width + x][3],
        );
        green_screen_timing::lap("spill");
        // Guided luma matte refinement on 1:1 / lightly reduced draws (the
        // Metal pass's three matte kernels): suppresses shadow-edge boiling
        // while keeping edges snapped to the camera's full-resolution luma.
        let matte_cell = chroma_key_matte_cell(source.width, source.height, block as u32);
        let matte = (matte_cell > 0).then(|| {
            ChromaKeyMatte::find_after(
                level_width,
                level_height,
                matte_cell,
                |x, y| guide_luma[y * level_width + x],
                |x, y| guide_chroma[y * level_width + x],
                |x, y| {
                    if specks.drops(x, y) {
                        0.0
                    } else {
                        raw_texels[y * level_width + x][3]
                    }
                },
                previous,
            )
        });
        green_screen_timing::lap("matte");
        // Pass 2: matte refinement, kept-neighbour foreground recovery for
        // noise-eaten edge pixels, despill (Spill removal, or more next to the
        // keyed-out area), then the camera look.
        let spill_is_blue = spec.spill_is_blue();
        let mut texels = vec![[0.0f32; 4]; level_width * level_height];
        let gather_radius = CHROMA_KEY_MATTE_RADIUS as isize;
        let gather_step = matte_cell.max(1) as isize;
        texels.par_iter_mut().enumerate().for_each(|(index, out)| {
            let (x, y) = (index % level_width.max(1), index / level_width.max(1));
            if specks.drops(x, y) {
                return;
            }
            if matte.is_some()
                && !spec.edges.is_none()
                && !spec.edges.keeps_uv(
                    (x as f64 + 0.5) / level_width.max(1) as f64,
                    (y as f64 + 0.5) / level_height.max(1) as f64,
                )
            {
                return;
            }
            let raw = raw_texels[index];
            let raw_alpha = raw[3];
            let alpha = matte
                .as_ref()
                .map_or(raw_alpha, |m| m.alpha_at(x, y, guide_luma[index]));
            if alpha <= 0.0 {
                return;
            }
            let colour = if raw_alpha > 1e-4 {
                [raw[0], raw[1], raw[2]].map(|channel| f64::from(channel / raw_alpha))
            } else {
                let mut nbr = [0.0f32; 4];
                for dy in -gather_radius..=gather_radius {
                    let ny = (y as isize + dy * gather_step).clamp(0, level_height as isize - 1)
                        as usize;
                    for dx in -gather_radius..=gather_radius {
                        let nx = (x as isize + dx * gather_step).clamp(0, level_width as isize - 1)
                            as usize;
                        if specks.drops(nx, ny) {
                            continue;
                        }
                        let sample = raw_texels[ny * level_width + nx];
                        for c in 0..4 {
                            nbr[c] += sample[c];
                        }
                    }
                }
                if nbr[3] <= 1e-4 {
                    return;
                }
                [nbr[0], nbr[1], nbr[2]].map(|channel| f64::from(channel / nbr[3]))
            };
            let colour = chroma_key_edge_despill_rgb(
                spill_is_blue,
                spec.spill,
                f64::from(spill_zone.proximity(x, y)),
                colour,
            );
            let colour = camera_look_rgb_f64(colour, look);
            *out = [
                colour[0] as f32 * alpha,
                colour[1] as f32 * alpha,
                colour[2] as f32 * alpha,
                alpha,
            ];
        });
        green_screen_timing::lap("pass 2");
        (
            Self {
                width: level_width,
                height: level_height,
                texels,
            },
            matte,
        )
    }
}

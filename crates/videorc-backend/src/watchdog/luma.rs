//! The black-picture sample (plan 223 A7, D10): a reading of the program
//! frame once a second. Pure arithmetic on a frame the pipeline already
//! holds in memory; no readback of its own, no second decode.
//!
//! A frame is black only when viewers would call it black (owner fix list
//! 2026-12-17, item 8). The mean alone called a dark window black: Videorc's
//! own dark Stream Manager on the recorded screen averages well under 16.
//! So a dark frame is a picture when it has detail, and black when it has
//! none, or only a mouse pointer:
//!
//! - Detail is what stands clearly above the frame's own floor (its median
//!   luma): 20 levels, or six times the floor's noise when it is noisier.
//!   The noise is read on the bright side of the floor (upper quartile), so
//!   a camera's grain clipped at 0 cannot shrink it. Faint grain everywhere
//!   never counts; text, edges and small bright areas do.
//! - A bright pixel is detail only inside a cluster of at least 10 touching
//!   bright pixels (more on a frame over 1080p, never fewer). A text stroke
//!   is connected and long; a hot pixel (even smeared to 3x3 by a camera's
//!   scaler) or a noise tail is small, so a covered camera with a few hot
//!   pixels stays black.
//! - The detail is looked for pixel by pixel along 360 rows (every third at
//!   1080p), because 13 px text is made of 1 px strokes that a sparse grid
//!   steps over.
//! - A pointer is one small cluster: it fits in a 48 px box (at 1080p) and a
//!   row crosses at most four bright runs of it (a hand's fingers). Text
//!   spreads wider, or crosses many strokes in one row even as one short
//!   word. The scan stops as soon as it has seen more than a pointer.
//! - A dark video has no sharp detail but its shading changes across the
//!   frame: the means of 16x9 blocks spread more than 10 levels apart, where
//!   black (noisy, or a covered camera's slight vignette) stays flat. A
//!   shaded frame is a picture whatever it holds, so it skips the detail
//!   scan entirely.

use super::checks::BLACK_LUMA;

/// The grid the floor, the mean and the shading are read on: 256 columns
/// by 144 rows, one sample every 7.5 px at 1080p.
pub const GRID_COLUMNS: u32 = 256;
pub const GRID_ROWS: u32 = 144;

/// How far above the frame's floor detail stands, at the least.
pub const DETAIL_MARGIN: u32 = 20;

/// Six standard deviations of the floor's noise, in its robust spread (the
/// median absolute deviation, or the upper quartile's distance from the
/// median; each is 0.6745 sigma for Gaussian noise): the margin on a noisy
/// floor, so a camera's grain never reads as detail.
const NOISE_MARGIN_PER_SPREAD: u32 = 9;

/// Rows the detail scan reads in any frame (every third at 1080p).
pub const DETAIL_ROWS: u32 = 360;

/// The fewest touching bright pixels that are detail, at 1080p and below
/// (scaled up by the frame's shorter side above it, never down). A hot
/// pixel's size comes from how the camera is scaled onto the canvas, not
/// from the canvas: smeared to 3x3 it is 9, fewer than this; the smallest
/// stroke of 12 px text is more.
pub const MIN_CLUSTER_1080P: u32 = 10;

/// The largest pointer, as a box side at 1080p (scaled by the frame's
/// shorter side): a 32 pt pointer captured at 2x and scaled into the canvas
/// is about 44 px.
pub const POINTER_BOX_1080P: u32 = 48;

/// The most separate bright runs one scanned row may cross in a pointer: a
/// hand's four fingers. One short word of text crosses more.
pub const POINTER_MAX_RUNS: u32 = 4;

/// Fewer detail pixels than this are stray specks, not a picture.
pub const MIN_DETAIL_PIXELS: u32 = 3;

/// The shading check's blocks: 16x16 grid samples, so 16x9 blocks a frame.
const BLOCK_SAMPLES: u32 = 16;

/// How far apart the darkest and brightest block means of a black frame
/// may be. Noise averages out inside a block; a dark scene's light does not.
/// A covered camera's vignette (about 8 levels brighter in the middle) fits.
pub const MAX_BLOCK_RANGE: u32 = 10;

/// What the detail scan found above the floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Detail {
    /// Detail pixels (in clusters) on the scanned rows.
    pub pixels: u32,
    /// The box around them, in frame pixels.
    pub box_width: u32,
    pub box_height: u32,
    /// The most separate detail runs on one scanned row.
    pub max_runs: u32,
}

impl Detail {
    /// More than a pointer: enough detail spread wider, or crossing more
    /// runs, than any pointer.
    fn exceeds_pointer(self, pointer_box: u32) -> bool {
        self.pixels >= MIN_DETAIL_PIXELS
            && (self.box_width > pointer_box
                || self.box_height > pointer_box
                || self.max_runs > POINTER_MAX_RUNS)
    }
}

/// One reading of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureReading {
    /// Mean full-range luma (0..=255) over the grid.
    pub mean: u8,
    /// The frame's floor: its median luma over the grid.
    pub floor: u8,
    /// What counts as detail: above this luma.
    pub detail_threshold: u8,
    /// Darkest to brightest block mean, without the detail.
    pub block_range: u32,
    /// The detail scan, run only on a dark, flat frame. It stops once it has
    /// seen more than a pointer, so its counts are then a lower bound.
    pub detail: Option<Detail>,
    pub width: u32,
    pub height: u32,
}

impl PictureReading {
    /// What viewers see as a black picture: dark, flat, and with no detail
    /// but at most a pointer.
    pub fn is_black(self) -> bool {
        if self.mean >= BLACK_LUMA || self.block_range > MAX_BLOCK_RANGE {
            return false;
        }
        self.detail
            .is_some_and(|detail| !detail.exceeds_pointer(pointer_box(self.width, self.height)))
    }
}

/// `at_1080p` scaled by the frame's shorter side.
fn scaled(at_1080p: u32, width: u32, height: u32) -> u32 {
    at_1080p * width.min(height) / 1080
}

fn pointer_box(width: u32, height: u32) -> u32 {
    scaled(POINTER_BOX_1080P, width, height).max(8)
}

/// The most pixels a cluster check ever needs (a 4K frame needs 20).
const CLUSTER_CAP: usize = 32;

/// Whether the bright pixel at (x, y) touches at least `need - 1` other
/// bright pixels through bright neighbours (8-connected). Stops as soon as
/// it has found `need`, so it reads at most `8 * need` pixels.
fn in_cluster(x: u32, y: u32, need: usize, bright: &impl Fn(u32, u32) -> bool) -> bool {
    let mut found = [(0u32, 0u32); CLUSTER_CAP];
    found[0] = (x, y);
    let mut count = 1;
    let mut next = 0;
    while next < count {
        let (cx, cy) = found[next];
        next += 1;
        for (dx, dy) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (Some(nx), Some(ny)) = (cx.checked_add_signed(dx), cy.checked_add_signed(dy))
            else {
                continue;
            };
            if found[..count].contains(&(nx, ny)) || !bright(nx, ny) {
                continue;
            }
            found[count] = (nx, ny);
            count += 1;
            if count >= need {
                return true;
            }
        }
    }
    count >= need
}

/// Reads a `width`×`height` frame through `luma_at(x, y)` (full-range luma).
fn read_frame(width: u32, height: u32, luma_at: impl Fn(u32, u32) -> u8) -> PictureReading {
    let columns: Vec<u32> = (0..GRID_COLUMNS)
        .map(|column| {
            ((u64::from(column) * 2 + 1) * u64::from(width) / (u64::from(GRID_COLUMNS) * 2)) as u32
        })
        .collect();
    let mut grid = Vec::with_capacity((GRID_COLUMNS * GRID_ROWS) as usize);
    let mut histogram = [0u32; 256];
    let mut total: u64 = 0;
    for row in 0..GRID_ROWS {
        let y = ((u64::from(row) * 2 + 1) * u64::from(height) / (u64::from(GRID_ROWS) * 2)) as u32;
        for &x in &columns {
            let luma = luma_at(x, y);
            grid.push(luma);
            histogram[usize::from(luma)] += 1;
            total += u64::from(luma);
        }
    }
    let samples = grid.len() as u32;
    let mean = (total / u64::from(samples)) as u8;
    let floor = percentile(&histogram, samples / 2);
    let mut deviations = [0u32; 256];
    for (luma, count) in histogram.iter().enumerate() {
        deviations[luma.abs_diff(usize::from(floor))] += count;
    }
    let spread = percentile(&deviations, samples / 2)
        .max(percentile(&histogram, samples * 3 / 4).saturating_sub(floor));
    let detail_threshold = (u32::from(floor)
        + DETAIL_MARGIN.max(u32::from(spread) * NOISE_MARGIN_PER_SPREAD))
    .min(255) as u8;

    // The shading: block means of the grid without its detail.
    let blocks_across = GRID_COLUMNS / BLOCK_SAMPLES;
    let blocks_down = GRID_ROWS / BLOCK_SAMPLES;
    let mut sums = vec![(0u32, 0u32); (blocks_across * blocks_down) as usize];
    for (index, &luma) in grid.iter().enumerate() {
        if luma > detail_threshold {
            continue;
        }
        let index = index as u32;
        let block = (index / GRID_COLUMNS / BLOCK_SAMPLES) * blocks_across
            + (index % GRID_COLUMNS) / BLOCK_SAMPLES;
        let (sum, count) = &mut sums[block as usize];
        *sum += u32::from(luma);
        *count += 1;
    }
    let means = sums
        .iter()
        .filter(|(_, count)| *count > 0)
        .map(|(sum, count)| sum / count);
    let block_range = means
        .clone()
        .max()
        .zip(means.min())
        .map_or(0, |(max, min)| max - min);

    // The detail scan, only where its answer matters: a bright or shaded
    // frame is a picture whatever it holds.
    let detail = (mean < BLACK_LUMA && block_range <= MAX_BLOCK_RANGE).then(|| {
        let bright = |x: u32, y: u32| x < width && y < height && luma_at(x, y) > detail_threshold;
        let need = (scaled(MIN_CLUSTER_1080P, width, height) as usize)
            .clamp(MIN_CLUSTER_1080P as usize, CLUSTER_CAP);
        let pointer = pointer_box(width, height);
        let step = (height / DETAIL_ROWS).max(1);
        let mut detail = Detail::default();
        let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
        let mut y = step / 2;
        while y < height && !detail.exceeds_pointer(pointer) {
            let mut runs = 0;
            let mut kept = false;
            for x in 0..width {
                // A bright pixel next to a kept one is in its cluster.
                let was_kept = kept;
                kept = bright(x, y) && (was_kept || in_cluster(x, y, need, &bright));
                if kept {
                    runs += u32::from(!was_kept);
                    detail.pixels += 1;
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            detail.max_runs = detail.max_runs.max(runs);
            if detail.pixels > 0 {
                detail.box_width = right - left;
                detail.box_height = bottom - top;
            }
            y += step;
        }
        detail
    });
    PictureReading {
        mean,
        floor,
        detail_threshold,
        block_range,
        detail,
        width,
        height,
    }
}

/// The value at `rank` (0-based) of the values held as a 256-bin histogram.
fn percentile(histogram: &[u32; 256], rank: u32) -> u8 {
    let mut seen = 0;
    for (value, n) in histogram.iter().enumerate() {
        seen += n;
        if seen > rank {
            return value as u8;
        }
    }
    255
}

/// A reading of a BGRA or RGBA frame. `stride` is the row pitch in bytes.
/// Luma is BT.601's Y of the full-range RGB, which is what "16/255 is video
/// black" measures. Returns None for an empty or too-short buffer.
pub fn read_rgba(
    pixels: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    bgra: bool,
) -> Option<PictureReading> {
    if width == 0 || height == 0 || stride < width as usize * 4 {
        return None;
    }
    let needed = stride * (height as usize - 1) + width as usize * 4;
    if pixels.len() < needed {
        return None;
    }
    Some(read_frame(width, height, |x, y| {
        let at = y as usize * stride + x as usize * 4;
        let (r, g, b) = if bgra {
            (pixels[at + 2], pixels[at + 1], pixels[at])
        } else {
            (pixels[at], pixels[at + 1], pixels[at + 2])
        };
        // BT.601: Y = 0.299 R + 0.587 G + 0.114 B, in fixed point.
        ((299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b)) / 1000) as u8
    }))
}

/// A reading of a planar Y (NV12, I420) plane, which the encoder path
/// holds on every platform. The compositor writes video range (black is 16,
/// white 235), so its samples are stretched to full range first; read raw,
/// a true black plane averaged exactly 16 and never read as black.
pub fn read_y_plane(
    plane: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    video_range: bool,
) -> Option<PictureReading> {
    if width == 0 || height == 0 || stride < width as usize {
        return None;
    }
    let needed = stride * (height as usize - 1) + width as usize;
    if plane.len() < needed {
        return None;
    }
    Some(read_frame(width, height, |x, y| {
        let luma = plane[y as usize * stride + x as usize];
        if video_range {
            (u32::from(luma.saturating_sub(16)) * 255 / 219).min(255) as u8
        } else {
            luma
        }
    }))
}

/// The mean luma of a BGRA or RGBA picture over the grid (the takeover's
/// dark-card guard reads only this).
pub fn mean_luma_rgba(
    pixels: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    bgra: bool,
) -> Option<u8> {
    read_rgba(pixels, width, height, stride, bgra).map(|reading| reading.mean)
}

/// The mean luma of a takeover's PNG, read once at activation (the dark
/// takeover guard). A file that does not decode reads as None: the guard
/// then never suppresses.
pub fn mean_luma_png(path: &std::path::Path) -> Option<u8> {
    let image = image::open(path).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    mean_luma_rgba(image.as_raw(), width, height, width as usize * 4, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 1920;
    const H: u32 = 1080;
    /// Videorc's dark window ground.
    const GROUND: u8 = 7;
    /// The foreground and muted inks.
    const INK: u8 = 245;
    const MUTED: u8 = 161;

    /// A grey frame (one luma byte a pixel), 1080p unless sized, that the
    /// tests draw into and read on both production paths.
    struct Frame {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    }

    impl Frame {
        fn filled(luma: u8) -> Self {
            Self::sized(W, H, luma)
        }

        fn sized(width: u32, height: u32, luma: u8) -> Self {
            Self {
                width,
                height,
                pixels: vec![luma; (width * height) as usize],
            }
        }

        fn set(&mut self, x: u32, y: u32, luma: u8) {
            if x < self.width && y < self.height {
                self.pixels[(y * self.width + x) as usize] = luma;
            }
        }

        fn rect(&mut self, x: u32, y: u32, width: u32, height: u32, luma: u8) {
            for row in y..y + height {
                for column in x..x + width {
                    self.set(column, row, luma);
                }
            }
        }

        /// Thin glyph-like text: 5x8 cells of 1 px strokes on a 7 px
        /// advance (about 12 px type), one of six letter shapes per
        /// character, so a word has the strokes and gaps of real text.
        fn text(&mut self, x: u32, y: u32, text: &str, luma: u8) {
            const SHAPES: [[&str; 8]; 6] = [
                [
                    ".....", ".....", "#.##.", "##..#", "#...#", "#...#", "#...#", "#...#",
                ],
                [
                    ".....", ".....", ".###.", "#...#", "#...#", "#...#", "#...#", ".###.",
                ],
                [
                    ".##..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..##.",
                ],
                [
                    ".....", ".....", ".###.", "#...#", "#####", "#....", "#...#", ".###.",
                ],
                [
                    ".#...", ".#...", "####.", ".#...", ".#...", ".#...", ".#..#", "..##.",
                ],
                [
                    ".....", ".....", ".###.", "....#", ".####", "#...#", "#..##", ".##.#",
                ],
            ];
            for (index, character) in text.chars().enumerate() {
                if character == ' ' {
                    continue;
                }
                let shape = &SHAPES[character as usize % SHAPES.len()];
                let left = x + index as u32 * 7;
                for (row, line) in shape.iter().enumerate() {
                    for (column, cell) in line.bytes().enumerate() {
                        if cell == b'#' {
                            self.set(left + column as u32, y + row as u32, luma);
                        }
                    }
                }
            }
        }

        /// Read as BGRA, like the macOS target.
        fn read(&self) -> PictureReading {
            let bgra: Vec<u8> = self.pixels.iter().flat_map(|&v| [v, v, v, 255]).collect();
            read_rgba(
                &bgra,
                self.width,
                self.height,
                self.width as usize * 4,
                true,
            )
            .unwrap()
        }

        /// Read as a video-range Y plane, like the Windows and Linux path:
        /// the picture quantised to 219 steps from 16.
        fn read_y(&self) -> PictureReading {
            let plane: Vec<u8> = self
                .pixels
                .iter()
                .map(|&v| (16 + (u32::from(v) * 219 + 127) / 255) as u8)
                .collect();
            read_y_plane(&plane, self.width, self.height, self.width as usize, true).unwrap()
        }

        /// Both production readings.
        fn readings(&self) -> [(&'static str, PictureReading); 2] {
            [("rgba", self.read()), ("y-plane", self.read_y())]
        }
    }

    /// A seeded xorshift giving uniforms in [0, 1).
    fn uniforms(seed: u64) -> impl FnMut() -> f64 {
        let mut state = seed | 1;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Gaussian sensor noise (Box-Muller, so with its real tails) from a
    /// fixed seed, clamped to 0..=255 like a camera's output.
    fn noise(mean: f64, sigma: f64, seed: u64) -> Frame {
        noise_sized(W, H, mean, sigma, seed)
    }

    fn noise_sized(width: u32, height: u32, mean: f64, sigma: f64, seed: u64) -> Frame {
        let mut uniform = uniforms(seed);
        let size = (width * height) as usize;
        let mut pixels = Vec::with_capacity(size);
        while pixels.len() < size {
            let radius = (-2.0 * (1.0 - uniform()).ln()).sqrt();
            let angle = std::f64::consts::TAU * uniform();
            for z in [radius * angle.cos(), radius * angle.sin()] {
                pixels.push((mean + sigma * z).round().clamp(0.0, 255.0) as u8);
            }
        }
        pixels.truncate(size);
        Frame {
            width,
            height,
            pixels,
        }
    }

    /// `count` hot pixels, each a `size`x`size` speck at luma 200 (a
    /// camera's scaler smears a sensor's hot pixel), scattered over the
    /// frame.
    fn add_hot_pixels(frame: &mut Frame, count: u32, size: u32, seed: u64) {
        let mut uniform = uniforms(seed);
        for _ in 0..count {
            let x = (uniform() * f64::from(frame.width - size)) as u32;
            let y = (uniform() * f64::from(frame.height - size)) as u32;
            frame.rect(x, y, size, size, 200);
        }
    }

    /// Draws a shape with its top left at (x, y).
    type DrawAt = fn(&mut Frame, u32, u32);

    /// The pointers a capture draws: a filled 44 px square (the worst
    /// case), an arrow, a hand with four fingers and a text I-beam, each in
    /// white with a black rim.
    fn pointers() -> Vec<(&'static str, DrawAt)> {
        vec![
            ("square", |f, x, y| f.rect(x, y, 44, 44, 255)),
            ("arrow", |f, x, y| {
                for row in 0..32 {
                    f.rect(x, y + row, row / 2 + 1, 1, 255);
                    f.set(x + row / 2 + 1, y + row, 0);
                }
            }),
            ("hand", |f, x, y| {
                f.rect(x, y + 20, 31, 26, 255);
                for finger in 0..4 {
                    f.rect(x + finger * 8, y + finger % 2 * 3, 6, 20, 255);
                }
            }),
            ("i-beam", |f, x, y| {
                f.rect(x + 4, y, 2, 21, 255);
                f.rect(x, y, 10, 2, 255);
                f.rect(x, y + 19, 10, 2, 255);
            }),
        ]
    }

    #[test]
    fn true_black_reads_black() {
        for (path, reading) in Frame::filled(0).readings() {
            assert_eq!(reading.mean, 0, "{path}");
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
        // Encoder noise on black (a level or two) is still black.
        let mut noisy = Frame::filled(0);
        for y in 0..H {
            for x in 0..W {
                noisy.set(x, y, ((x * 31 + y * 17) % 3) as u8);
            }
        }
        for (path, reading) in noisy.readings() {
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn a_pointer_alone_reads_black() {
        for (name, draw) in pointers() {
            for (x, y) in [(0, 0), (944, 524), (1876, 1036), (3, 500)] {
                let mut frame = Frame::filled(0);
                draw(&mut frame, x, y);
                for (path, reading) in frame.readings() {
                    assert!(
                        reading.detail.is_some_and(|detail| detail.pixels > 0),
                        "the {name} at ({x}, {y}) is seen on {path}: {reading:?}"
                    );
                    assert!(
                        reading.is_black(),
                        "the {name} at ({x}, {y}) keeps {path} black: {reading:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_covered_camera_with_sensor_noise_reads_black() {
        // Gain turned up behind a lens cap: faint grain everywhere, with
        // Gaussian tails, on both paths and three seeds.
        for mean in [3.0, 4.0, 5.0, 6.0] {
            for sigma in [2.0, 3.0, 4.0, 5.0] {
                for seed in [0x9e37_79b9_7f4a_7c15, 7, 2026] {
                    for (path, reading) in noise(mean, sigma, seed).readings() {
                        assert!(
                            reading.is_black(),
                            "noise of mean {mean}, sigma {sigma}, seed {seed} on {path}: {reading:?}"
                        );
                    }
                }
            }
        }
        // A pointer over that grain is still black.
        let mut frame = noise(4.0, 5.0, 7);
        (pointers()[1].1)(&mut frame, 900, 500);
        for (path, reading) in frame.readings() {
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn a_covered_camera_with_hot_pixels_reads_black() {
        // A hot pixel is a small speck; text strokes are long and touch.
        // Scattered specks far apart are not a picture, on a 720p canvas
        // too, and smeared to 3x3.
        for (width, height) in [(1280, 720), (W, H)] {
            for size in [1, 2, 3] {
                for (mean, sigma) in [(4.0, 3.0), (6.0, 5.0)] {
                    for count in [3, 6, 12] {
                        let seed = u64::from(count * 10 + size);
                        let mut frame = noise_sized(width, height, mean, sigma, seed);
                        add_hot_pixels(&mut frame, count, size, 0xdead_beef + seed);
                        for (path, reading) in frame.readings() {
                            assert!(
                                reading.is_black(),
                                "{count} hot pixels of {size}x{size} at {width}x{height} on noise of mean {mean}, sigma {sigma} on {path}: {reading:?}"
                            );
                        }
                    }
                }
            }
        }
        // With a pointer too.
        let mut frame = noise(4.0, 3.0, 11);
        add_hot_pixels(&mut frame, 12, 3, 12);
        (pointers()[2].1)(&mut frame, 600, 300);
        for (path, reading) in frame.readings() {
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
    }

    /// A covered camera brighter in the middle by `amplitude` levels.
    fn vignetted(amplitude: f64) -> Frame {
        let mut frame = noise(4.0, 3.0, 5);
        let (cx, cy) = (f64::from(W) / 2.0, f64::from(H) / 2.0);
        let corner = cx * cx + cy * cy;
        for y in 0..H {
            for x in 0..W {
                let (dx, dy) = (f64::from(x) - cx, f64::from(y) - cy);
                let lift = amplitude * (1.0 - (dx * dx + dy * dy) / corner);
                let at = (y * W + x) as usize;
                frame.pixels[at] = (f64::from(frame.pixels[at]) + lift).round().min(255.0) as u8;
            }
        }
        frame
    }

    /// The shading limit, pinned: a covered camera's vignette of about 8
    /// levels is black; light falling off by 16 levels is a scene.
    #[test]
    fn a_slightly_vignetted_covered_camera_reads_black_and_a_lit_middle_does_not() {
        for (path, reading) in vignetted(8.0).readings() {
            assert!(
                reading.block_range <= MAX_BLOCK_RANGE,
                "{path}: {reading:?}"
            );
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
        for (path, reading) in vignetted(16.0).readings() {
            assert!(reading.mean < BLACK_LUMA, "{path}: {reading:?}");
            assert!(!reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn one_line_of_text_never_reads_black() {
        // The status line of a dark Stream Manager with an empty chat, in
        // the muted ink, at every offset against the scanned rows.
        for offset in 0..3 {
            let mut frame = Frame::filled(GROUND);
            frame.text(
                40,
                1050 + offset,
                "Viewers 12   Chat 3   Bitrate 6000 kbps   Dropped 0   Uptime 01:02:03",
                MUTED,
            );
            for (path, reading) in frame.readings() {
                // The old rule's false alarm: the window averages under 16.
                assert!(reading.mean < BLACK_LUMA, "{path}: {reading:?}");
                assert!(
                    !reading.is_black(),
                    "one line of text on {path}: {reading:?}"
                );
            }
        }
    }

    #[test]
    fn a_single_title_word_never_reads_black() {
        for word in ["Videorc", "Stream Manager", "orc@warchief:~$"] {
            for offset in 0..3 {
                let mut frame = Frame::filled(GROUND);
                frame.text(96, 14 + offset, word, INK);
                for (path, reading) in frame.readings() {
                    assert!(reading.mean < BLACK_LUMA, "{word} on {path}: {reading:?}");
                    assert!(
                        !reading.is_black(),
                        "{word} at +{offset} on {path}: {reading:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn text_on_a_720p_canvas_never_reads_black() {
        let status = "Viewers 12   Chat 3   Bitrate 6000 kbps   Dropped 0   Uptime 01:02:03";
        for (text, y, ink) in [
            (status, 700, MUTED),
            ("Videorc", 10, INK),
            ("Stream Manager", 10, INK),
        ] {
            for offset in 0..3 {
                let mut frame = Frame::sized(1280, 720, GROUND);
                frame.text(64, y + offset, text, ink);
                for (path, reading) in frame.readings() {
                    assert!(reading.mean < BLACK_LUMA, "{text} on {path}: {reading:?}");
                    assert!(
                        !reading.is_black(),
                        "{text} at +{offset} at 720p on {path}: {reading:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_title_word_over_sensor_noise_never_reads_black() {
        let mut frame = noise(5.0, 4.0, 3);
        frame.text(96, 14, "Videorc", INK);
        for (path, reading) in frame.readings() {
            assert!(!reading.is_black(), "{path}: {reading:?}");
        }
    }

    /// The rule's known limit: a word of two short letters alone on a black
    /// frame is as small as a pointer, so it still reads black. A real
    /// window has more on it than that.
    #[test]
    fn a_lone_two_letter_word_reads_like_a_pointer() {
        let mut frame = Frame::filled(0);
        frame.text(940, 536, "OK", INK);
        for (path, reading) in frame.readings() {
            assert!(reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn text_with_a_pointer_never_reads_black() {
        let mut frame = Frame::filled(GROUND);
        frame.text(96, 14, "Stream Manager", INK);
        (pointers()[0].1)(&mut frame, 900, 500);
        for (path, reading) in frame.readings() {
            assert!(!reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn a_dark_video_never_reads_black() {
        // A night scene: a dark gradient with grain, mean well under 16 and
        // nothing sharp in it.
        let mut night = Frame::filled(0);
        for y in 0..H {
            for x in 0..W {
                let base = x * 32 / W + y * 8 / H;
                let grain = (x * 7 + y * 13) % 5;
                night.set(x, y, ((base + grain) * 557 / 1000) as u8);
            }
        }
        for (path, reading) in night.readings() {
            assert!(reading.mean < BLACK_LUMA, "{path}: {reading:?}");
            assert!(!reading.is_black(), "a dark video on {path}: {reading:?}");
        }
        // A dim, flat but lit scene (a dark grey card) is not black either.
        for (path, reading) in Frame::filled(27).readings() {
            assert!(!reading.is_black(), "{path}: {reading:?}");
        }
    }

    #[test]
    fn a_video_range_y_plane_reads_like_its_picture() {
        // Video-range black is 16: black, not the old 16 that never alarmed.
        let black = vec![16u8; (W * H) as usize];
        let reading = read_y_plane(&black, W, H, W as usize, true).unwrap();
        assert_eq!(reading.mean, 0);
        assert!(reading.is_black());
        // Video-range white reads full white.
        let white = vec![235u8; (W * H) as usize];
        assert_eq!(
            read_y_plane(&white, W, H, W as usize, true).unwrap().mean,
            255
        );
        // A strided plane holding a line of text: lit, not black.
        let mut ui = Frame::filled(GROUND);
        ui.text(96, 14, "Stream Manager", INK);
        let mut strided = vec![16u8; 2048 * H as usize];
        for y in 0..H {
            for x in 0..W {
                let v = ui.pixels[(y * W + x) as usize];
                strided[(y * 2048 + x) as usize] = (16 + u32::from(v) * 219 / 255) as u8;
            }
        }
        let reading = read_y_plane(&strided, W, H, 2048, true).unwrap();
        assert!(!reading.is_black(), "{reading:?}");
        // A full-range plane is read as it is.
        let plane = vec![10u8; (W * H) as usize];
        assert_eq!(
            read_y_plane(&plane, W, H, W as usize, false).unwrap().mean,
            10
        );
    }

    #[test]
    fn short_and_empty_buffers_read_none() {
        let plane = vec![10u8; (W * H) as usize];
        assert_eq!(read_y_plane(&plane[..100], W, H, W as usize, true), None);
        assert_eq!(read_rgba(&[], 0, 0, 0, true), None);
        assert_eq!(read_rgba(&[0; 64], 8, 8, 32, true), None);
    }

    fn rgba(width: u32, height: u32, fill: [u8; 4]) -> Vec<u8> {
        fill.repeat((width * height) as usize)
    }

    #[test]
    fn grey_frames_and_both_byte_orders_read_their_mean() {
        let grey = rgba(64, 36, [128, 128, 128, 255]);
        assert_eq!(mean_luma_rgba(&grey, 64, 36, 64 * 4, false), Some(128));
        let white = rgba(100, 50, [255, 255, 255, 255]);
        assert_eq!(mean_luma_rgba(&white, 100, 50, 100 * 4, true), Some(255));
        // The hold card's base (27) is not black (16).
        let hold = rgba(16, 9, [27, 27, 27, 255]);
        assert_eq!(mean_luma_rgba(&hold, 16, 9, 16 * 4, true), Some(27));
        let red_bgra = rgba(8, 8, [0, 0, 255, 255]);
        let red_rgba = rgba(8, 8, [255, 0, 0, 255]);
        assert_eq!(
            mean_luma_rgba(&red_bgra, 8, 8, 32, true),
            mean_luma_rgba(&red_rgba, 8, 8, 32, false)
        );
        assert_eq!(mean_luma_rgba(&red_rgba, 8, 8, 32, false), Some(76));
        let green = rgba(8, 8, [0, 255, 0, 255]);
        assert_eq!(mean_luma_rgba(&green, 8, 8, 32, false), Some(149));
    }

    /// D10's measurement on this machine: the cost of one reading on a
    /// 1080p frame, printed by `cargo test --release ... -- --nocapture`. A
    /// dark frame is the dearest: it also runs the detail scan.
    #[test]
    fn one_reading_of_a_1080p_frame_is_far_under_a_frame_budget() {
        let bright = rgba(1920, 1080, [40, 60, 80, 255]);
        let dark = rgba(1920, 1080, [7, 7, 7, 255]);
        let plane = vec![16u8; 1920 * 1080];
        let runs = 50;
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        for _ in 0..runs {
            let start = std::time::Instant::now();
            std::hint::black_box(read_rgba(&bright, 1920, 1080, 1920 * 4, true));
            times[0].push(start.elapsed());
            let start = std::time::Instant::now();
            std::hint::black_box(read_rgba(&dark, 1920, 1080, 1920 * 4, true));
            times[1].push(start.elapsed());
            let start = std::time::Instant::now();
            std::hint::black_box(read_y_plane(&plane, 1920, 1080, 1920, true));
            times[2].push(start.elapsed());
        }
        for list in &mut times {
            list.sort();
        }
        let p95 = |times: &[std::time::Duration]| times[times.len() * 95 / 100];
        println!(
            "watchdog picture reading 1080p p95: bright rgba {:?}; dark rgba {:?}; dark y-plane {:?}",
            p95(&times[0]),
            p95(&times[1]),
            p95(&times[2])
        );
        // A debug build is many times slower than release; the reading runs
        // once a second off the render thread.
        assert!(p95(&times[1]) < std::time::Duration::from_millis(200));
    }
}

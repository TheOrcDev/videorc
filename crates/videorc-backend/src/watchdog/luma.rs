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
//!   A covered camera's sensor noise is everywhere but faint, so it never
//!   counts; text, edges and small bright areas do.
//! - The detail is looked for pixel by pixel along 360 rows (every third at
//!   1080p), because 13 px text is made of 1 px strokes that a sparse grid
//!   steps over.
//! - A pointer is one small cluster: it fits in a 48 px box (at 1080p) and a
//!   row crosses at most four bright runs of it (a hand's fingers). Text
//!   spreads wider, or crosses many strokes in one row even as one short
//!   word.
//! - A dark video has no sharp detail but its shading changes across the
//!   frame: the means of 16x9 blocks spread more than 6 levels apart, where
//!   black (noisy or not) stays flat.

use super::checks::BLACK_LUMA;

/// The grid the floor, the mean and the shading are read on: 256 columns
/// by 144 rows, one sample every 7.5 px at 1080p.
pub const GRID_COLUMNS: u32 = 256;
pub const GRID_ROWS: u32 = 144;

/// How far above the frame's floor detail stands, at the least.
pub const DETAIL_MARGIN: u32 = 20;

/// Six standard deviations of the floor's noise, in median absolute
/// deviations (one is 1.4826 sigma for Gaussian noise): the margin on a
/// noisy floor, so a camera's grain never reads as detail.
const NOISE_MARGIN_PER_MAD: u32 = 9;

/// Rows the detail scan reads in any frame (every third at 1080p).
pub const DETAIL_ROWS: u32 = 360;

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
pub const MAX_BLOCK_RANGE: u32 = 6;

/// What the detail scan found above the floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Detail {
    /// Pixels above the detail threshold on the scanned rows.
    pub pixels: u32,
    /// The box around them, in frame pixels.
    pub box_width: u32,
    pub box_height: u32,
    /// The most separate bright runs on one scanned row.
    pub max_runs: u32,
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
    /// The detail scan, run only on a dark frame (`mean < BLACK_LUMA`).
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
        let Some(detail) = self.detail else {
            return false;
        };
        if detail.pixels < MIN_DETAIL_PIXELS {
            return true;
        }
        let pointer = (POINTER_BOX_1080P * self.width.min(self.height) / 1080).max(8);
        detail.box_width <= pointer
            && detail.box_height <= pointer
            && detail.max_runs <= POINTER_MAX_RUNS
    }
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
    let floor = median(&histogram, samples);
    let mut deviations = [0u32; 256];
    for (luma, count) in histogram.iter().enumerate() {
        deviations[luma.abs_diff(usize::from(floor))] += count;
    }
    let noise = u32::from(median(&deviations, samples));
    let detail_threshold =
        (u32::from(floor) + DETAIL_MARGIN.max(noise * NOISE_MARGIN_PER_MAD)).min(255) as u8;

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

    let detail = (mean < BLACK_LUMA).then(|| {
        let step = (height / DETAIL_ROWS).max(1);
        let mut detail = Detail::default();
        let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
        let mut y = step / 2;
        while y < height {
            let mut runs = 0;
            let mut lit = false;
            for x in 0..width {
                let bright = luma_at(x, y) > detail_threshold;
                if bright {
                    detail.pixels += 1;
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                    runs += u32::from(!lit);
                }
                lit = bright;
            }
            detail.max_runs = detail.max_runs.max(runs);
            y += step;
        }
        if detail.pixels > 0 {
            detail.box_width = right - left;
            detail.box_height = bottom - top;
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

/// The median of `count` values held as a 256-bin histogram.
fn median(histogram: &[u32; 256], count: u32) -> u8 {
    let half = count / 2;
    let mut seen = 0;
    for (value, n) in histogram.iter().enumerate() {
        seen += n;
        if seen > half {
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

    /// A 1080p grey frame (one luma byte a pixel) the tests draw into, read
    /// as BGRA like the macOS target.
    struct Frame(Vec<u8>);

    impl Frame {
        fn filled(luma: u8) -> Self {
            Self(vec![luma; (W * H) as usize])
        }

        fn set(&mut self, x: u32, y: u32, luma: u8) {
            if x < W && y < H {
                self.0[(y * W + x) as usize] = luma;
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
                    "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..", "..#..",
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

        fn read(&self) -> PictureReading {
            let bgra: Vec<u8> = self.0.iter().flat_map(|&v| [v, v, v, 255]).collect();
            read_rgba(&bgra, W, H, W as usize * 4, true).unwrap()
        }
    }

    /// Gaussian sensor noise (Irwin-Hall: twelve uniforms) from a fixed seed.
    fn noise(mean: f64, sigma: f64, seed: u64) -> Frame {
        let mut state = seed;
        let mut uniform = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        Frame(
            (0..W * H)
                .map(|_| {
                    let z: f64 = (0..12).map(|_| uniform()).sum::<f64>() - 6.0;
                    (mean + sigma * z).round().clamp(0.0, 255.0) as u8
                })
                .collect(),
        )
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
        let reading = Frame::filled(0).read();
        assert_eq!(reading.mean, 0);
        assert!(reading.is_black(), "{reading:?}");
        // Encoder noise on black (a level or two) is still black.
        let mut noisy = Frame::filled(0);
        for y in 0..H {
            for x in 0..W {
                noisy.set(x, y, ((x * 31 + y * 17) % 3) as u8);
            }
        }
        assert!(noisy.read().is_black());
    }

    #[test]
    fn a_pointer_alone_reads_black() {
        for (name, draw) in pointers() {
            for (x, y) in [(0, 0), (944, 524), (1876, 1036), (3, 500)] {
                let mut frame = Frame::filled(0);
                draw(&mut frame, x, y);
                let reading = frame.read();
                assert!(
                    reading.detail.is_some_and(|detail| detail.pixels > 0),
                    "the {name} at ({x}, {y}) is seen: {reading:?}"
                );
                assert!(
                    reading.is_black(),
                    "the {name} at ({x}, {y}) keeps the frame black: {reading:?}"
                );
            }
        }
    }

    #[test]
    fn a_covered_camera_with_sensor_noise_reads_black() {
        // Gain turned up behind a lens cap: faint grain everywhere.
        for (mean, sigma) in [(3.0, 2.0), (4.0, 3.0), (5.0, 3.0), (6.0, 4.0)] {
            let reading = noise(mean, sigma, 0x9e37_79b9_7f4a_7c15).read();
            assert!(
                reading.is_black(),
                "noise of mean {mean} and sigma {sigma}: {reading:?}"
            );
        }
        // A pointer over that grain is still black.
        let mut frame = noise(4.0, 3.0, 7);
        (pointers()[1].1)(&mut frame, 900, 500);
        assert!(frame.read().is_black());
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
            let reading = frame.read();
            // The old rule's false alarm: the window averages under 16.
            assert!(reading.mean < BLACK_LUMA, "{reading:?}");
            assert!(!reading.is_black(), "one line of text: {reading:?}");
        }
    }

    #[test]
    fn a_single_title_word_never_reads_black() {
        for word in ["Videorc", "Stream Manager", "orc@warchief:~$"] {
            for offset in 0..3 {
                let mut frame = Frame::filled(GROUND);
                frame.text(96, 14 + offset, word, INK);
                let reading = frame.read();
                assert!(reading.mean < BLACK_LUMA, "{word}: {reading:?}");
                assert!(!reading.is_black(), "{word} at +{offset}: {reading:?}");
            }
        }
    }

    /// The rule's known limit: a word of two short letters alone on a black
    /// frame is as small as a pointer, so it still reads black. A real
    /// window has more on it than that.
    #[test]
    fn a_lone_two_letter_word_reads_like_a_pointer() {
        let mut frame = Frame::filled(0);
        frame.text(940, 536, "OK", INK);
        assert!(frame.read().is_black());
    }

    #[test]
    fn text_with_a_pointer_never_reads_black() {
        let mut frame = Frame::filled(GROUND);
        frame.text(96, 14, "Stream Manager", INK);
        (pointers()[0].1)(&mut frame, 900, 500);
        assert!(!frame.read().is_black());
    }

    #[test]
    fn a_dark_video_never_reads_black() {
        // A night scene: a dark gradient with grain, mean well under 16 and
        // nothing sharp in it.
        let mut night = Frame::filled(0);
        for y in 0..H {
            for x in 0..W {
                let base = x * 24 / W + y * 6 / H;
                let grain = (x * 7 + y * 13) % 5;
                night.set(x, y, ((base + grain) * 557 / 1000) as u8);
            }
        }
        let reading = night.read();
        assert!(reading.mean < BLACK_LUMA, "{reading:?}");
        assert!(!reading.is_black(), "a dark video: {reading:?}");
        // A dim, flat but lit scene (a dark grey card) is not black either.
        assert!(!Frame::filled(27).read().is_black());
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
                let v = ui.0[(y * W + x) as usize];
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

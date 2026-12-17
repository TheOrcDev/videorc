//! The black-picture sample (plan 223 A7, D10): a reading of the program
//! frame once a second over a 256×144 grid. Pure arithmetic on a frame the
//! pipeline already holds in memory; no readback of its own, no second
//! decode.
//!
//! A frame is black only when it is dark on average AND almost nothing in
//! it is lit (owner fix list 2026-12-17, item 8). The mean alone called a
//! dark window black: Videorc's own dark Stream Manager on the recorded
//! screen averages well under 16, but it has text, edges and small bright
//! areas. A dark video has its detail too. A black frame with a mouse
//! pointer on it is still black.

use super::checks::BLACK_LUMA;

/// The grid: 256 columns by 144 rows, one sample every 7.5 px at 1080p, so
/// text, hairlines and edges land on it (D10's 64×36 stepped over them).
pub const GRID_COLUMNS: u32 = 256;
pub const GRID_ROWS: u32 = 144;

/// A sample brighter than this (full-range luma, 0..=255) is lit: #0D0D0D
/// and up. Videorc's dark ground (#070707, 7) and an encoder's noise on
/// black stay under it.
pub const LIT_LUMA: u8 = 12;

/// How many of every 10,000 samples a black frame may still have lit: 15
/// (0.15 %). One 32 px pointer covers about 0.05 % of a 1080p frame, so
/// there is room for a pointer at any size the capture draws it; one line
/// of text across a dark window lights more than this.
pub const LIT_ALLOWANCE_PER_10K: u32 = 15;

/// One reading of a frame: its mean luma and how many samples were lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureReading {
    /// Mean full-range luma (0..=255).
    pub mean: u8,
    /// Samples brighter than [`LIT_LUMA`].
    pub lit: u32,
    /// Samples read.
    pub samples: u32,
}

impl PictureReading {
    /// Near-zero luma and almost no detail: what viewers see as a black
    /// picture.
    pub fn is_black(self) -> bool {
        self.samples > 0
            && self.mean < BLACK_LUMA
            && u64::from(self.lit) * 10_000
                <= u64::from(self.samples) * u64::from(LIT_ALLOWANCE_PER_10K)
    }
}

/// Reads `luma_at(row_offset, x)` at every grid point of a `width`×`height`
/// frame whose rows are `stride` apart.
fn read_grid(
    width: u32,
    height: u32,
    stride: usize,
    luma_at: impl Fn(usize, usize) -> u8,
) -> PictureReading {
    let columns: Vec<usize> = (0..GRID_COLUMNS)
        .map(|column| {
            ((u64::from(column) * 2 + 1) * u64::from(width) / (u64::from(GRID_COLUMNS) * 2))
                as usize
        })
        .collect();
    let mut total: u64 = 0;
    let mut lit: u32 = 0;
    for row in 0..GRID_ROWS {
        let y = (u64::from(row) * 2 + 1) * u64::from(height) / (u64::from(GRID_ROWS) * 2);
        let base = y as usize * stride;
        for &x in &columns {
            let luma = luma_at(base, x);
            total += u64::from(luma);
            lit += u32::from(luma > LIT_LUMA);
        }
    }
    let samples = GRID_COLUMNS * GRID_ROWS;
    PictureReading {
        mean: (total / u64::from(samples)).min(255) as u8,
        lit,
        samples,
    }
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
    Some(read_grid(width, height, stride, |base, x| {
        let at = base + x * 4;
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
    Some(read_grid(width, height, stride, |base, x| {
        let y = plane[base + x];
        if video_range {
            (u32::from(y.saturating_sub(16)) * 255 / 219).min(255) as u8
        } else {
            y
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

    /// A 1080p BGRA frame drawn pixel by pixel.
    fn frame(pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity((W * H * 4) as usize);
        for y in 0..H {
            for x in 0..W {
                let [r, g, b] = pixel(x, y);
                out.extend_from_slice(&[b, g, r, 255]);
            }
        }
        out
    }

    fn read(frame: &[u8]) -> PictureReading {
        read_rgba(frame, W, H, W as usize * 4, true).unwrap()
    }

    fn rgba(width: u32, height: u32, fill: [u8; 4]) -> Vec<u8> {
        fill.repeat((width * height) as usize)
    }

    /// The macOS arrow pointer at 32 px: a white arrow with a black rim,
    /// drawn at its worst, a full white square.
    fn pointer_at(px: u32, py: u32) -> impl Fn(u32, u32) -> [u8; 3] {
        move |x, y| {
            if (px..px + 32).contains(&x) && (py..py + 32).contains(&y) {
                [255, 255, 255]
            } else {
                [0, 0, 0]
            }
        }
    }

    /// Videorc's dark window: the #070707 ground, a #1D1D1D popup, 1 px
    /// hairlines (white 10 % over the ground) and rows of text in the
    /// foreground and muted inks, the way the Stream Manager looked on the
    /// owner's recorded screen.
    fn dark_ui(x: u32, y: u32) -> [u8; 3] {
        let ground = [7, 7, 7];
        // Hairlines under the title bar and the stats bar.
        if y == 40 || y == 72 {
            return [32, 32, 32];
        }
        // Chat rows: 14 px text lines every 36 px from y = 100, glyph
        // strokes 2 px wide in every 7 px, across the 600 px chat pane.
        let in_line = y >= 100 && (y - 100) % 36 < 14 && x < 600;
        if in_line && x % 7 < 2 {
            return if ((y - 100) / 36).is_multiple_of(2) {
                [245, 245, 245]
            } else {
                [161, 161, 161]
            };
        }
        // A small popup card in the corner.
        if (1500..1820).contains(&x) && (800..960).contains(&y) {
            return [29, 29, 29];
        }
        ground
    }

    #[test]
    fn true_black_reads_black() {
        let black = frame(|_, _| [0, 0, 0]);
        let reading = read(&black);
        assert_eq!(reading.mean, 0);
        assert_eq!(reading.lit, 0);
        assert!(reading.is_black());
        // Encoder noise on black (a level or two) is still black.
        let noisy = frame(|x, y| {
            let n = ((x * 31 + y * 17) % 3) as u8;
            [n, n, n]
        });
        assert!(read(&noisy).is_black());
    }

    #[test]
    fn black_with_a_pointer_on_it_reads_black() {
        // Anywhere on the frame, including on the grid's own points.
        for (px, py) in [(0, 0), (944, 524), (1888, 1048), (3, 3), (500, 700)] {
            let reading = read(&frame(pointer_at(px, py)));
            assert!(
                reading.lit > 0,
                "the pointer at ({px}, {py}) lands on the grid"
            );
            assert!(
                reading.is_black(),
                "a pointer at ({px}, {py}) keeps the frame black: {reading:?}"
            );
        }
    }

    #[test]
    fn a_dark_window_with_text_never_reads_black() {
        let reading = read(&frame(dark_ui));
        // The old rule's false alarm: the window averages under 16.
        assert!(reading.mean < BLACK_LUMA, "{reading:?}");
        assert!(!reading.is_black(), "a dark UI with text: {reading:?}");
        // Even a sparse one: only the title, the stats bar and two lines.
        let sparse = frame(|x, y| {
            let text = |top: u32| (top..top + 14).contains(&y) && x < 600 && x % 7 < 2;
            if text(14) || text(48) || text(100) || text(136) {
                [245, 245, 245]
            } else {
                [7, 7, 7]
            }
        });
        let reading = read(&sparse);
        assert!(!reading.is_black(), "a sparse dark UI: {reading:?}");
    }

    #[test]
    fn a_dark_video_never_reads_black() {
        // A night scene: a dark gradient with grain, mean well under 16.
        let night = frame(|x, y| {
            let base = (x * 24 / W + y * 6 / H) as u8;
            let grain = ((x * 7 + y * 13) % 5) as u8;
            let v = base + grain;
            [v / 2, v / 2, v]
        });
        let reading = read(&night);
        assert!(reading.mean < BLACK_LUMA, "{reading:?}");
        assert!(!reading.is_black(), "a dark video: {reading:?}");
        // A dim, flat but lit scene (a dark grey card) is not black either.
        let card = frame(|_, _| [27, 27, 27]);
        assert!(!read(&card).is_black());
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
        // A strided plane, and the dark UI as its Y: lit, not black.
        let mut strided = vec![16u8; 2048 * H as usize];
        for y in 0..H {
            for x in 0..W {
                let [r, g, b] = dark_ui(x, y);
                strided[(y * 2048 + x) as usize] =
                    crate::color::rgb_to_y_video_range_bt709(r, g, b);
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
    /// 1080p frame, printed by `cargo test --release ... -- --nocapture`.
    #[test]
    fn one_reading_of_a_1080p_frame_is_far_under_a_frame_budget() {
        let frame = rgba(1920, 1080, [40, 60, 80, 255]);
        let plane = vec![40u8; 1920 * 1080];
        let runs = 200;
        let mut rgba_times = Vec::with_capacity(runs);
        let mut plane_times = Vec::with_capacity(runs);
        for _ in 0..runs {
            let start = std::time::Instant::now();
            std::hint::black_box(read_rgba(&frame, 1920, 1080, 1920 * 4, true));
            rgba_times.push(start.elapsed());
            let start = std::time::Instant::now();
            std::hint::black_box(read_y_plane(&plane, 1920, 1080, 1920, true));
            plane_times.push(start.elapsed());
        }
        rgba_times.sort();
        plane_times.sort();
        let p95 = |times: &[std::time::Duration]| times[times.len() * 95 / 100];
        println!(
            "watchdog picture reading 1080p: rgba p50 {:?} p95 {:?}; y-plane p50 {:?} p95 {:?}",
            rgba_times[runs / 2],
            p95(&rgba_times),
            plane_times[runs / 2],
            p95(&plane_times)
        );
        // A debug build is many times slower than release; the shipping
        // bound (D10: 0.3 ms p95) is checked by the release run in the PR.
        assert!(p95(&rgba_times) < std::time::Duration::from_millis(30));
    }
}

//! Plan 278 F1, screen side: one screen frame on demand.
//!
//! Plan 274 (Point) asks for the screen's newest frame when a spoken name
//! needs reading. It is one call, never a stream: nothing runs between asks,
//! and nothing here keeps a frame after the caller's read (design rule 3).
//!
//! - **Refused while hidden** (plan 210): while Hide screen is on the read is
//!   refused with [`Refused::Hidden`], so neither the hidden still nor any
//!   frame from before the hide is ever handed over. While the store still
//!   shows the still after a Show, there is nothing to read yet
//!   ([`Refused::NoFrame`]). A caller that finishes after a hide checks
//!   [`ScreenFrameView::still_shown`] and drops what it found.
//! - **Refused unless the scene in use shows it:** a capture can stay open for
//!   a quick switch back (plan 231 D18) while the scene shows no screen, or
//!   Screen is Off. Its picture is nobody's to read then
//!   ([`Refused::NotInScene`]).
//! - **The form the capture published:** CPU BGRA bytes (Linux, Windows,
//!   and macOS with zero-copy off), or on macOS zero-copy the capture's own
//!   `CVPixelBuffer` / `IOSurface` with no bytes. Vision takes the pixel
//!   buffer as is ([`ScreenFrameView::pixel_buffer`]); [`ScreenFrameView::bgra`]
//!   and [`ScreenFrameView::luma`] lock the surface read-only off the
//!   capture thread and box-filter it down.
//! - **Windows reads the CPU store.** Windows Graphics Capture fills it with
//!   every frame, and at least every 100 ms while the D3D11 session draws
//!   the screen from its own capture (`should_read_back_cpu_preview`), so a
//!   phrase heard 0.3 to 1 s late never needs a texture read back (plan 274
//!   S5).
//!
//! Design rule 1: derived data only leaves a worker. Nothing here is
//! `Serialize`, `Debug` prints sizes only, and nothing is logged.

#![cfg_attr(not(test), allow(dead_code))]

use std::sync::Arc;

use crate::frame_store::FrameHandle;
use crate::preview_screen::PreviewScreenPixelFormat;
use crate::screen_privacy::ScreenPrivacyGate;
use crate::state::AppState;

/// How many CPU reads ([`ScreenFrameView::bgra`]) the process made: a test
/// proves a zero-copy reader (Vision on the capture's buffer) makes none.
static CPU_READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn cpu_reads() -> u64 {
    CPU_READS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Why no frame was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// No screen capture is running.
    NoScreen,
    /// A capture runs, but the scene in use does not show it.
    NotInScene,
    /// Hide screen is on: nothing is read (plan 210).
    Hidden,
    /// The capture has published nothing readable yet.
    NoFrame,
    /// The frame's pixels could not be read.
    Unreadable,
}

/// The screen's newest admitted frame, held only for the caller's read.
pub(crate) struct ScreenFrameView {
    frame: FrameHandle<PreviewScreenPixelFormat>,
    span: u64,
    privacy: Arc<ScreenPrivacyGate>,
}

impl std::fmt::Debug for ScreenFrameView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenFrameView")
            .field("width", &self.frame.width)
            .field("height", &self.frame.height)
            .finish_non_exhaustive()
    }
}

impl ScreenFrameView {
    pub(crate) fn new(
        frame: FrameHandle<PreviewScreenPixelFormat>,
        span: u64,
        privacy: Arc<ScreenPrivacyGate>,
    ) -> Self {
        Self {
            frame,
            span,
            privacy,
        }
    }

    pub(crate) fn width(&self) -> u32 {
        self.frame.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.frame.height
    }

    /// Whether the screen is still shown in the span this frame was read
    /// in. After a hide (even one already shown again) a caller drops
    /// whatever it found in the frame.
    #[cfg(test)]
    pub(crate) fn still_shown(&self) -> bool {
        self.shown().still_shown()
    }

    /// [`Self::still_shown`] for after the frame itself was let go.
    pub(crate) fn shown(&self) -> ShownCheck {
        ShownCheck {
            span: self.span,
            privacy: Arc::clone(&self.privacy),
        }
    }

    /// Whether the frame carries CPU bytes (otherwise it is zero-copy).
    pub(crate) fn has_cpu_bytes(&self) -> bool {
        !self.frame.bytes.is_empty()
    }

    /// The capture's own buffer, for Vision: no CPU copy (macOS zero-copy).
    #[cfg(target_os = "macos")]
    pub(crate) fn pixel_buffer(&self) -> Option<&objc2_core_video::CVPixelBuffer> {
        self.frame
            .source_pixel_buffer
            .as_ref()
            .map(crate::frame_store::RetainedPixelBuffer::pixel_buffer)
    }

    /// The frame's BGRA, box-filtered so its longer side is at most
    /// `max_side` (never scaled up).
    pub(crate) fn bgra(&self, max_side: u32) -> Result<BgraImage, Refused> {
        CPU_READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (width, height) = (self.frame.width, self.frame.height);
        if !self.frame.bytes.is_empty() {
            return downscale_bgra(
                &self.frame.bytes,
                width,
                height,
                width as usize * 4,
                max_side,
            )
            .ok_or(Refused::Unreadable);
        }
        #[cfg(target_os = "macos")]
        {
            macos::read_capture_buffer(&self.frame, max_side).ok_or(Refused::Unreadable)
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(Refused::Unreadable)
        }
    }

    /// The frame's luma (BT.709), at most `max_side` on its longer side.
    pub(crate) fn luma(&self, max_side: u32) -> Result<LumaImage, Refused> {
        self.bgra(max_side).map(|image| image.luma())
    }
}

/// See [`ScreenFrameView::shown`].
pub(crate) struct ShownCheck {
    span: u64,
    privacy: Arc<ScreenPrivacyGate>,
}

impl ShownCheck {
    pub(crate) fn still_shown(&self) -> bool {
        let view = self.privacy.view();
        !view.hidden && view.span == self.span
    }
}

/// Tight BGRA rows.
pub(crate) struct BgraImage {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for BgraImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BgraImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Refused {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::NoScreen => "no-screen",
            Self::NotInScene => "not-in-scene",
            Self::Hidden => "hidden",
            Self::NoFrame => "no-frame",
            Self::Unreadable => "unreadable",
        }
    }
}

/// The probe reads the frame at most this large: enough for a coarse grid.
const PROBE_READ_SIDE: u32 = 640;

/// `test.screenFrames.probe` (debug builds with the smoke switch only): one
/// read, answered as a coarse grid of mean luma, never a picture.
pub(crate) async fn probe(
    state: &AppState,
    params: crate::protocol::ScreenFramesProbeParams,
) -> crate::protocol::ScreenFramesProbeResult {
    use crate::protocol::ScreenFramesProbeResult;
    let columns = params.columns.unwrap_or(16).clamp(1, 64);
    let rows = params.rows.unwrap_or(9).clamp(1, 64);
    let refused = |reason: Refused| ScreenFramesProbeResult {
        refused: Some(reason.code().to_string()),
        columns,
        rows,
        ..ScreenFramesProbeResult::default()
    };
    let view = match read_latest_screen(state).await {
        Ok(view) => view,
        Err(reason) => return refused(reason),
    };
    let (width, height, zero_copy) = (view.width(), view.height(), !view.has_cpu_bytes());
    let read = tokio::task::spawn_blocking(move || view.luma(PROBE_READ_SIDE))
        .await
        .unwrap_or(Err(Refused::Unreadable));
    match read {
        Ok(luma) => ScreenFramesProbeResult {
            refused: None,
            width,
            height,
            zero_copy,
            columns,
            rows,
            luma: luma_grid(&luma, columns, rows),
        },
        Err(reason) => refused(reason),
    }
}

/// The mean luma of each cell of a `columns`×`rows` grid, row by row.
pub(crate) fn luma_grid(image: &LumaImage, columns: u32, rows: u32) -> Vec<u8> {
    let (w, h) = (image.width as usize, image.height as usize);
    let (columns, rows) = (columns.max(1) as usize, rows.max(1) as usize);
    let mut cells = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        let (y0, y1) = (
            row * h / rows,
            ((row + 1) * h / rows).max(row * h / rows + 1).min(h),
        );
        for column in 0..columns {
            let (x0, x1) = (
                column * w / columns,
                ((column + 1) * w / columns)
                    .max(column * w / columns + 1)
                    .min(w),
            );
            let (mut sum, mut count) = (0_u64, 0_u64);
            for y in y0..y1 {
                for &value in &image.values[y * w + x0..y * w + x1] {
                    sum += u64::from(value);
                    count += 1;
                }
            }
            cells.push(
                (sum + count / 2)
                    .checked_div(count)
                    .map_or(0, |mean| mean as u8),
            );
        }
    }
    cells
}

impl BgraImage {
    pub(crate) fn luma(&self) -> LumaImage {
        LumaImage {
            width: self.width,
            height: self.height,
            values: self
                .bytes
                .chunks_exact(4)
                .map(|px| bt709_luma(px[2], px[1], px[0]))
                .collect(),
        }
    }
}

/// One byte per pixel, tight rows.
pub(crate) struct LumaImage {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

impl std::fmt::Debug for LumaImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LumaImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The running screen capture's newest readable frame, or why not.
pub(crate) async fn read_latest_screen(state: &AppState) -> Result<ScreenFrameView, Refused> {
    screen_in_scene(state).await?.readable_frame()
}

/// The running screen capture, when the scene in use shows exactly that one.
pub(crate) async fn screen_in_scene(
    state: &AppState,
) -> Result<crate::preview_screen::PreviewScreenFrameSource, Refused> {
    let source = crate::preview_screen::preview_screen_frame_source(state)
        .await
        .ok_or(Refused::NoScreen)?;
    let shown = state
        .compositor
        .lock()
        .await
        .program_shows(source.source_key());
    shown.then_some(source).ok_or(Refused::NotInScene)
}

/// Whether the scene in use still shows the very capture that was read: not
/// another screen or window that took its place meanwhile.
pub(crate) async fn still_in_scene(
    state: &AppState,
    read_from: &crate::preview_screen::PreviewScreenFrameSource,
) -> Result<(), Refused> {
    let now = screen_in_scene(state).await?;
    (now.source_key() == read_from.source_key() && now.generation() == read_from.generation())
        .then_some(())
        .ok_or(Refused::NotInScene)
}

/// BT.709 luma in integer weights that sum to 256.
fn bt709_luma(r: u8, g: u8, b: u8) -> u8 {
    ((54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b) + 128) >> 8) as u8
}

/// The size a `width`×`height` picture is read at: its longer side at most
/// `max_side`, the aspect kept, never under one pixel.
pub(crate) fn fitted_size(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longer = width.max(height);
    if max_side == 0 || longer <= max_side {
        return (width, height);
    }
    let scale = |side: u32| {
        ((u64::from(side) * u64::from(max_side) + u64::from(longer) / 2) / u64::from(longer)).max(1)
            as u32
    };
    (scale(width), scale(height))
}

/// Box-filter `src` (BGRA rows `stride` bytes apart) down to
/// [`fitted_size`]. Each output pixel is the rounded mean of the source
/// pixels it covers, so a flat area keeps its exact value.
pub(crate) fn downscale_bgra(
    src: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    max_side: u32,
) -> Option<BgraImage> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || stride < w * 4 || src.len() < stride * (h - 1) + w * 4 {
        return None;
    }
    let (out_w, out_h) = fitted_size(width, height, max_side);
    let (ow, oh) = (out_w as usize, out_h as usize);
    let mut bytes = Vec::with_capacity(ow * oh * 4);
    if (ow, oh) == (w, h) {
        for row in 0..h {
            bytes.extend_from_slice(&src[row * stride..row * stride + w * 4]);
        }
        return Some(BgraImage {
            width: out_w,
            height: out_h,
            bytes,
        });
    }
    let x_spans: Vec<(usize, usize)> = (0..ow)
        .map(|x| (x * w / ow, ((x + 1) * w / ow).max(x * w / ow + 1)))
        .collect();
    let mut sums = vec![[0_u32; 4]; ow];
    for y in 0..oh {
        let (y0, y1) = (y * h / oh, ((y + 1) * h / oh).max(y * h / oh + 1));
        sums.iter_mut().for_each(|sum| *sum = [0; 4]);
        for row in y0..y1 {
            let line = &src[row * stride..row * stride + w * 4];
            for (sum, &(x0, x1)) in sums.iter_mut().zip(&x_spans) {
                for px in line[x0 * 4..x1 * 4].chunks_exact(4) {
                    for (channel, &value) in sum.iter_mut().zip(px) {
                        *channel += u32::from(value);
                    }
                }
            }
        }
        for (sum, &(x0, x1)) in sums.iter().zip(&x_spans) {
            let count = ((x1 - x0) * (y1 - y0)) as u32;
            for channel in sum {
                bytes.push(((channel + count / 2) / count) as u8);
            }
        }
    }
    Some(BgraImage {
        width: out_w,
        height: out_h,
        bytes,
    })
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
    };
    use objc2_io_surface::IOSurfaceLockOptions;

    use super::{BgraImage, downscale_bgra};
    use crate::frame_store::FrameHandle;
    use crate::preview_screen::PreviewScreenPixelFormat;

    /// A zero-copy frame's pixels: its IOSurface, else its pixel buffer,
    /// each locked read-only for the one pass the box filter makes.
    pub(super) fn read_capture_buffer(
        frame: &FrameHandle<PreviewScreenPixelFormat>,
        max_side: u32,
    ) -> Option<BgraImage> {
        let (width, height) = (frame.width, frame.height);
        if let Some(surface) = frame.source_iosurface.as_ref() {
            let surface = surface.surface();
            if surface.width() < width as usize || surface.height() < height as usize {
                return None;
            }
            // SAFETY: a read-only lock around one bounded read.
            unsafe {
                if surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) != 0 {
                    return None;
                }
                let pitch = surface.bytes_per_row();
                let base = surface.base_address().as_ptr().cast::<u8>();
                let bytes = std::slice::from_raw_parts(base, pitch * height as usize);
                let image = downscale_bgra(bytes, width, height, pitch, max_side);
                surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
                return image;
            }
        }
        let buffer = frame.source_pixel_buffer.as_ref()?.pixel_buffer();
        if CVPixelBufferGetPixelFormatType(buffer) != kCVPixelFormatType_32BGRA
            || CVPixelBufferGetWidth(buffer) < width as usize
            || CVPixelBufferGetHeight(buffer) < height as usize
        {
            return None;
        }
        // SAFETY: a read-only lock around one bounded read.
        unsafe {
            if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return None;
            }
            let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>();
            let pitch = CVPixelBufferGetBytesPerRow(buffer);
            let image = (!base.is_null()).then(|| {
                let bytes = std::slice::from_raw_parts(base, pitch * height as usize);
                downscale_bgra(bytes, width, height, pitch, max_side)
            });
            CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
            image.flatten()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(width: u32, height: u32, px: [u8; 4]) -> Vec<u8> {
        px.repeat((width * height) as usize)
    }

    #[test]
    fn the_read_size_keeps_the_aspect_and_never_grows() {
        assert_eq!(fitted_size(1920, 1080, 960), (960, 540));
        assert_eq!(fitted_size(1080, 1920, 960), (540, 960));
        assert_eq!(fitted_size(800, 600, 1920), (800, 600));
        assert_eq!(fitted_size(800, 600, 0), (800, 600));
        assert_eq!(fitted_size(4000, 2, 100), (100, 1));
    }

    #[test]
    fn a_flat_picture_keeps_its_value_at_any_size() {
        let px = [10, 200, 37, 255];
        let src = flat(97, 61, px);
        for max_side in [97, 50, 13, 1] {
            let image = downscale_bgra(&src, 97, 61, 97 * 4, max_side).unwrap();
            assert_eq!(image.width.max(image.height), max_side);
            assert!(image.bytes.chunks_exact(4).all(|out| out == px));
        }
    }

    #[test]
    fn the_box_filter_averages_what_each_pixel_covers_and_honours_the_stride() {
        // 4×2, a padded stride: left half black, right half white.
        let stride = 4 * 4 + 8;
        let mut src = vec![0xAA_u8; stride * 2];
        for row in 0..2 {
            for x in 0..4 {
                let value = if x < 2 { 0 } else { 255 };
                src[row * stride + x * 4..row * stride + x * 4 + 4]
                    .copy_from_slice(&[value, value, value, 255]);
            }
        }
        let image = downscale_bgra(&src, 4, 2, stride, 2).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.bytes, vec![0, 0, 0, 255, 255, 255, 255, 255]);
        // Down to one pixel: the mean, rounded.
        let one = downscale_bgra(&src, 4, 2, stride, 1).unwrap();
        assert_eq!(one.bytes, vec![128, 128, 128, 255]);
        // Full size: the padding is dropped.
        let same = downscale_bgra(&src, 4, 2, stride, 4).unwrap();
        assert_eq!(same.bytes.len(), 4 * 2 * 4);
        assert!(!same.bytes.contains(&0xAA));
    }

    #[test]
    fn a_short_buffer_is_unreadable() {
        assert!(downscale_bgra(&[0; 15], 2, 2, 8, 2).is_none());
        assert!(downscale_bgra(&[0; 16], 2, 2, 4, 2).is_none());
        assert!(downscale_bgra(&[], 0, 0, 0, 2).is_none());
    }

    #[test]
    fn luma_is_bt709() {
        let image = BgraImage {
            width: 4,
            height: 1,
            bytes: vec![
                0, 0, 0, 255, 255, 255, 255, 255, 0, 255, 0, 255, 0, 0, 255, 255,
            ],
        };
        let luma = image.luma();
        assert_eq!(luma.values, vec![0, 255, 182, 54]);
    }

    #[test]
    fn the_probe_grid_is_each_cells_mean() {
        // 4×2: the left column dark, the right bright, one odd pixel.
        let image = LumaImage {
            width: 4,
            height: 2,
            values: vec![0, 0, 200, 200, 0, 10, 200, 200],
        };
        assert_eq!(luma_grid(&image, 2, 1), vec![3, 200]);
        assert_eq!(luma_grid(&image, 1, 2), vec![100, 103]);
        // More cells than pixels never reads out of bounds.
        assert_eq!(luma_grid(&image, 8, 4).len(), 32);
        assert_eq!(
            [
                Refused::NoScreen,
                Refused::NotInScene,
                Refused::Hidden,
                Refused::NoFrame,
                Refused::Unreadable
            ]
            .map(Refused::code),
            [
                "no-screen",
                "not-in-scene",
                "hidden",
                "no-frame",
                "unreadable"
            ]
        );
    }

    #[test]
    fn nothing_prints_pixels() {
        let image = BgraImage {
            width: 1,
            height: 1,
            bytes: vec![1, 2, 3, 4],
        };
        let text = format!("{image:?} {:?}", image.luma());
        assert!(
            !text.contains("bytes") && !text.contains("values"),
            "{text}"
        );
    }
}

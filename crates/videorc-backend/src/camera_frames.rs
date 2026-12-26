//! Plan 278 F1, camera side: a camera's newest frame, at the reader's own rate.
//!
//! Two ways to read, both latest-wins and never the same frame twice:
//!
//! - [`CameraFrameReader::published`]: the frame every output draws. With a
//!   background effect on that is only ever a processed frame or the cover
//!   (plan 258 D2), and [`CameraFrameView::stage`] says which.
//! - [`CameraFrameReader::pre_effect_grey`] (plan 278 D2): a small grey copy
//!   from before the effect, made at the publish points while somebody reads
//!   it, at most ten times a second. It lives beside the frame store, never in
//!   it, so no output can draw it.
//!
//! A reader belongs to one capture of one camera (plan 279: every open camera
//! has its own). When that capture stops or is replaced, [`next`] answers
//! `None` and the caller opens a new reader. A layout change that keeps the
//! capture running doesn't end one.
//!
//! Design rules of plan 278: derived data only leaves a worker, so nothing
//! here is `Serialize`, `Debug` prints sizes only and nothing is logged; no
//! work while nobody reads; the pixels are read on the reader's thread, never
//! on the capture's or the compositor's.
//!
//! [`next`]: CameraFrameReader::next

#![cfg_attr(not(test), allow(dead_code))]

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::{
    PreviewCameraFrameSource, PreviewCameraPixelFormat, PreviewCameraShared, PreviewCameraSlot,
    StdMutex, frame_source_locked,
};
use crate::frame_store::FrameHandle;
use crate::screen_frames::{BgraImage, LumaImage, downscale_bgra, fitted_size};

/// The grey copies' highest rate, whatever a reader asks for.
const MAX_GREY_HZ: f64 = 10.0;
/// How long a waiting reader sleeps between looks at the store.
const MAX_LOOK_GAP: Duration = Duration::from_millis(10);
const MIN_LOOK_GAP: Duration = Duration::from_millis(2);

/// What a published frame went through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CameraFrameStage {
    /// The camera's own picture: no background effect was on.
    Raw,
    /// The background effect is in it.
    Processed,
    /// The privacy cover: there is no person to find in it.
    Cover,
}

/// When a reader takes its next frame. The due times lie on a grid, so frames
/// that come a little early or late don't lower the rate.
#[derive(Debug, Clone)]
struct Pace {
    period: Duration,
    next_at: Option<Instant>,
}

impl Pace {
    fn new(max_hz: f64) -> Self {
        let max_hz = if max_hz.is_finite() { max_hz } else { 1.0 };
        Self {
            period: Duration::from_secs_f64(1.0 / max_hz.clamp(0.1, 240.0)),
            next_at: None,
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next_at.is_none_or(|at| now >= at)
    }

    fn take(&mut self, now: Instant) {
        self.next_at = Some(match self.next_at {
            Some(at) if now < at + self.period => at + self.period,
            _ => now + self.period,
        });
    }
}

/// What a reader saw so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CameraReaderStats {
    pub frames: u64,
    /// Frames the camera published in between that this reader never took.
    pub skipped: u64,
    pub raw: u64,
    pub processed: u64,
    pub cover: u64,
}

/// One published frame, held only for the caller's read.
pub(crate) struct CameraFrameView {
    frame: FrameHandle<PreviewCameraPixelFormat>,
    stage: CameraFrameStage,
    arrived_at: Instant,
}

impl std::fmt::Debug for CameraFrameView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CameraFrameView")
            .field("width", &self.frame.width)
            .field("height", &self.frame.height)
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl CameraFrameView {
    pub(crate) fn captured_at(&self) -> Instant {
        self.frame.captured_at
    }

    /// When the camera delivered it, which is a little after `captured_at` where
    /// the system says when the picture was taken (macOS).
    pub(crate) fn arrived_at(&self) -> Instant {
        self.arrived_at
    }

    pub(crate) fn width(&self) -> u32 {
        self.frame.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.frame.height
    }

    pub(crate) fn stage(&self) -> CameraFrameStage {
        self.stage
    }

    /// Whether the frame carries CPU bytes (otherwise it is zero-copy).
    pub(crate) fn has_cpu_bytes(&self) -> bool {
        !self.frame.bytes.is_empty()
    }

    /// The camera's own buffer, for Vision: no CPU copy (macOS zero-copy).
    #[cfg(target_os = "macos")]
    pub(crate) fn pixel_buffer(&self) -> Option<&objc2_core_video::CVPixelBuffer> {
        self.frame
            .source_pixel_buffer
            .as_ref()
            .map(crate::frame_store::RetainedPixelBuffer::pixel_buffer)
    }

    /// The frame's BGRA, box-filtered so its longer side is at most `max_side`
    /// (never scaled up). `None` when its pixels can't be read.
    pub(crate) fn bgra(&self, max_side: u32) -> Option<BgraImage> {
        let (width, height) = (self.frame.width, self.frame.height);
        if self.has_cpu_bytes() {
            return downscale_bgra(
                &self.frame.bytes,
                width,
                height,
                width as usize * 4,
                max_side,
            );
        }
        #[cfg(target_os = "macos")]
        {
            crate::screen_frames::read_capture_buffer(&self.frame, max_side)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    /// The frame's luma (BT.709), at most `max_side` on its longer side.
    pub(crate) fn luma(&self, max_side: u32) -> Option<LumaImage> {
        self.bgra(max_side).map(|image| image.luma())
    }
}

/// One small grey picture from before the background effect.
#[derive(Debug)]
pub(crate) struct GreyFrame {
    pub captured_at: Instant,
    pub image: LumaImage,
    /// Which copy of its camera's capture this is, from 1.
    copy: u64,
}

/// What one grey reader asked for.
#[derive(Debug)]
struct GreyWish {
    period: Duration,
    max_side: u32,
}

/// A camera's grey copies: made once for all its readers, at the highest rate
/// and the largest size any of them asked for.
#[derive(Debug, Default)]
pub(crate) struct GreyTap {
    readers: Vec<Weak<GreyWish>>,
    next_at: Option<Instant>,
    latest: Option<Arc<GreyFrame>>,
    copies: u64,
}

impl GreyTap {
    fn subscribe(&mut self, max_hz: f64, max_side: u32) -> Arc<GreyWish> {
        let wish = Arc::new(GreyWish {
            period: Pace::new(max_hz.min(MAX_GREY_HZ)).period,
            max_side: max_side.max(1),
        });
        self.readers.retain(|reader| reader.strong_count() > 0);
        if self.readers.is_empty() {
            // A copy left from an earlier reader is old by now.
            self.latest = None;
            self.next_at = None;
        }
        self.readers.push(Arc::downgrade(&wish));
        wish
    }

    /// The size a copy of the frame that arrived at `now` is wanted at, or
    /// `None`: nobody reads, or the last copy is recent enough.
    fn take_due(&mut self, now: Instant) -> Option<u32> {
        if self.readers.is_empty() {
            return None;
        }
        self.readers.retain(|reader| reader.strong_count() > 0);
        let wishes = self.readers.iter().filter_map(Weak::upgrade);
        let Some((period, max_side)) = wishes
            .map(|wish| (wish.period, wish.max_side))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            // The last reader left: its picture goes too.
            self.latest = None;
            self.next_at = None;
            return None;
        };
        let mut pace = Pace {
            period,
            next_at: self.next_at,
        };
        if !pace.is_due(now) {
            return None;
        }
        pace.take(now);
        self.next_at = pace.next_at;
        Some(max_side)
    }

    /// Keeps the grey a publish point made of its frame, if it made one.
    pub(super) fn store(&mut self, captured_at: Instant, image: Option<LumaImage>) {
        let Some(image) = image else {
            return;
        };
        self.copies += 1;
        self.latest = Some(Arc::new(GreyFrame {
            captured_at,
            image,
            copy: self.copies,
        }));
    }

    /// How many copies were ever made: 0 while nobody reads.
    #[cfg(test)]
    fn copies(&self) -> u64 {
        self.copies
    }
}

fn lock(shared: &StdMutex<PreviewCameraShared>) -> std::sync::MutexGuard<'_, PreviewCameraShared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Each publish point calls this with the frame the camera delivered, before a
/// background effect may take it, and hands the answer to [`GreyTap::store`]
/// under the lock it publishes with. `grey` reads the frame at the size it is
/// handed; it runs off that lock, and only when a reader is due.
pub(super) fn pre_effect_grey(
    shared: &StdMutex<PreviewCameraShared>,
    arrived_at: Instant,
    (width, height): (u32, u32),
    grey: impl FnOnce(u32) -> Option<LumaImage>,
) -> Option<LumaImage> {
    let max_side = lock(shared).grey_tap.take_due(arrived_at)?;
    let half = (width.max(height) / 2).max(1);
    grey(max_side.min(half))
}

/// [`pre_effect_grey`] for tight BGRA bytes.
pub(super) fn pre_effect_bgra(
    shared: &StdMutex<PreviewCameraShared>,
    arrived_at: Instant,
    (width, height): (u32, u32),
    bytes: &[u8],
) -> Option<LumaImage> {
    pre_effect_grey(shared, arrived_at, (width, height), |max_side| {
        downscale_bgra(bytes, width, height, width as usize * 4, max_side).map(|image| image.luma())
    })
}

/// Where the luma bytes sit in a Y'CbCr buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) enum LumaLayout {
    /// NV12's first plane, one byte per pixel.
    Plane { full_range: bool },
    /// UYVY (`2vuy`): every second byte, from the second.
    Uyvy,
    /// YUY2 (`yuvs`): every second byte, from the first.
    Yuy2,
}

/// A Y'CbCr buffer's grey, box-filtered to [`fitted_size`]: the luma is there
/// already, so no colour is computed. Video range is stretched to 0 to 255, as
/// the BGRA conversion does.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) fn downscale_luma(
    src: &[u8],
    (width, height): (u32, u32),
    stride: usize,
    layout: LumaLayout,
    max_side: u32,
) -> Option<LumaImage> {
    let (step, offset, full_range) = match layout {
        LumaLayout::Plane { full_range } => (1, 0, full_range),
        LumaLayout::Uyvy => (2, 1, false),
        LumaLayout::Yuy2 => (2, 0, false),
    };
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || stride < w * step || src.len() < stride * (h - 1) + w * step {
        return None;
    }
    let (out_w, out_h) = fitted_size(width, height, max_side);
    let (ow, oh) = (out_w as usize, out_h as usize);
    let span = |at: usize, from: usize, to: usize| {
        let start = at * from / to;
        (start, ((at + 1) * from / to).max(start + 1))
    };
    let mut values = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        let (y0, y1) = span(y, h, oh);
        for x in 0..ow {
            let (x0, x1) = span(x, w, ow);
            let mut sum = 0_u32;
            for row in y0..y1 {
                let line = &src[row * stride..];
                sum += (x0..x1)
                    .map(|column| u32::from(line[column * step + offset]))
                    .sum::<u32>();
            }
            let count = ((x1 - x0) * (y1 - y0)) as u32;
            let mean = (sum + count / 2) / count;
            values.push(if full_range {
                mean as u8
            } else {
                ((mean.saturating_sub(16) * 255 + 109) / 219).min(255) as u8
            });
        }
    }
    Some(LumaImage {
        width: out_w,
        height: out_h,
        values,
    })
}

/// Reads one capture of one camera. See the module's notes.
#[derive(Debug)]
pub(crate) struct CameraFrameReader<T = CameraFrameView> {
    camera: PreviewCameraSlot,
    source: PreviewCameraFrameSource,
    pace: Pace,
    last: Option<(u64, u64)>,
    stats: CameraReaderStats,
    /// Keeps the camera's grey copies coming for as long as the reader lives.
    _grey: Option<Arc<GreyWish>>,
    look: fn(&mut Self) -> Option<T>,
}

impl CameraFrameReader {
    /// The frames the outputs draw, at most `max_hz` a second. `None` while
    /// the camera isn't open.
    pub(crate) async fn published(camera: PreviewCameraSlot, max_hz: f64) -> Option<Self> {
        let source = frame_source_locked(&*camera.lock().await)?;
        Some(Self {
            camera,
            source,
            pace: Pace::new(max_hz),
            last: None,
            stats: CameraReaderStats::default(),
            _grey: None,
            look: Self::look_published,
        })
    }

    fn look_published(&mut self) -> Option<CameraFrameView> {
        let (frame, stage, lag) = {
            let mut guard = lock(&self.source.shared);
            let stored = guard.frame_store.latest()?;
            let stage = guard.effect.stage_of(stored.storage_identity());
            let identity = stored.storage_identity();
            let frame = guard.last_guard.pass(stored);
            let stage = if frame.storage_identity() == identity {
                stage
            } else {
                CameraFrameStage::Cover
            };
            (frame, stage, guard.frame_store.arrival_lag())
        };
        let identity = frame.storage_identity();
        if self.last.is_some_and(|(seen, _)| identity <= seen) {
            return None;
        }
        self.count(identity, frame.sequence);
        match stage {
            CameraFrameStage::Raw => self.stats.raw += 1,
            CameraFrameStage::Processed => self.stats.processed += 1,
            CameraFrameStage::Cover => self.stats.cover += 1,
        }
        Some(CameraFrameView {
            arrived_at: frame.captured_at + lag,
            frame,
            stage,
        })
    }
}

impl CameraFrameReader<Arc<GreyFrame>> {
    /// Small grey copies from before the background effect, at most `max_hz`
    /// (and never over ten) a second, their longer side at most `max_side` and
    /// never over half the camera's. `None` while the camera isn't open.
    pub(crate) async fn pre_effect_grey(
        camera: PreviewCameraSlot,
        max_hz: f64,
        max_side: u32,
    ) -> Option<Self> {
        let source = frame_source_locked(&*camera.lock().await)?;
        let grey = lock(&source.shared).grey_tap.subscribe(max_hz, max_side);
        Some(Self {
            camera,
            source,
            pace: Pace::new(max_hz.min(MAX_GREY_HZ)),
            last: None,
            stats: CameraReaderStats::default(),
            _grey: Some(grey),
            look: Self::look_grey,
        })
    }

    fn look_grey(&mut self) -> Option<Arc<GreyFrame>> {
        let frame = lock(&self.source.shared).grey_tap.latest.clone()?;
        if self.last.is_some_and(|(seen, _)| frame.copy <= seen) {
            return None;
        }
        self.count(frame.copy, frame.copy);
        self.stats.raw += 1;
        Some(frame)
    }
}

impl<T> CameraFrameReader<T> {
    fn count(&mut self, identity: u64, sequence: u64) {
        if let Some((_, last)) = self.last {
            self.stats.skipped += sequence.saturating_sub(last).saturating_sub(1);
        }
        self.last = Some((identity, sequence));
        self.stats.frames += 1;
    }

    /// The newest frame not read yet, if the rate allows one at `now`.
    pub(crate) fn try_next(&mut self, now: Instant) -> Option<T> {
        if !self.pace.is_due(now) {
            return None;
        }
        let read = (self.look)(self)?;
        self.pace.take(now);
        Some(read)
    }

    /// Waits for the newest frame not read yet. `None` once the capture this
    /// reader was opened on has stopped or was replaced.
    pub(crate) async fn next(&mut self) -> Option<T> {
        loop {
            if self.has_ended().await {
                return None;
            }
            let now = Instant::now();
            if let Some(read) = self.try_next(now) {
                return Some(read);
            }
            let look_gap = (self.pace.period / 8).clamp(MIN_LOOK_GAP, MAX_LOOK_GAP);
            let wait = self
                .pace
                .next_at
                .map(|at| at.saturating_duration_since(now))
                .filter(|wait| !wait.is_zero())
                .unwrap_or(look_gap);
            tokio::time::sleep(wait).await;
        }
    }

    /// Whether the capture stopped or was replaced. A layout change writes the
    /// same fields, so a moved epoch only asks for a closer look.
    async fn has_ended(&mut self) -> bool {
        if self.source.publication_unchanged() {
            return false;
        }
        match frame_source_locked(&*self.camera.lock().await) {
            Some(now)
                if now.generation == self.source.generation
                    && Arc::ptr_eq(&now.shared, &self.source.shared) =>
            {
                self.source = now;
                false
            }
            _ => true,
        }
    }

    pub(crate) fn stats(&self) -> CameraReaderStats {
        self.stats
    }
}

/// The probe reads frames at most this large.
const PROBE_READ_SIDE: u32 = 160;

/// `test.cameraFrames.probe` (debug builds with the smoke switch only): both
/// readers on one camera for a while, answered as counts and sizes.
pub(crate) async fn probe(
    state: &crate::state::AppState,
    params: crate::protocol::CameraFramesProbeParams,
) -> crate::protocol::CameraFramesProbeResult {
    let camera = state.cameras.entry_showing(params.camera_id.as_deref());
    let time = Duration::from_millis(params.duration_ms.unwrap_or(2_000).clamp(100, 5_000));
    let mut answer = crate::protocol::CameraFramesProbeResult::default();
    let (Some(mut published), Some(mut grey)) = (
        CameraFrameReader::published(Arc::clone(&camera), params.hz).await,
        CameraFrameReader::pre_effect_grey(camera, params.hz, PROBE_READ_SIDE).await,
    ) else {
        return answer;
    };
    answer.open = true;
    let started_at = Instant::now();
    let deadline = tokio::time::Instant::now() + time;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => break,
            frame = published.next() => {
                let Some(frame) = frame else {
                    answer.ended = true;
                    break;
                };
                answer.width = frame.width();
                answer.height = frame.height();
                answer.zero_copy = !frame.has_cpu_bytes();
                let read = tokio::task::spawn_blocking(move || frame.luma(PROBE_READ_SIDE));
                if !matches!(read.await, Ok(Some(_))) {
                    answer.unreadable += 1;
                }
            }
            Some(frame) = grey.next() => {
                answer.grey_width = frame.image.width;
                answer.grey_height = frame.image.height;
            }
        }
    }
    let elapsed = started_at.elapsed();
    let stats = published.stats();
    answer.elapsed_ms = elapsed.as_millis() as u64;
    answer.frames = stats.frames;
    answer.fps = stats.frames as f64 / elapsed.as_secs_f64().max(f64::EPSILON);
    answer.skipped = stats.skipped;
    answer.raw = stats.raw;
    answer.processed = stats.processed;
    answer.cover = stats.cover;
    answer.grey_frames = grey.stats().frames;
    answer
}

#[cfg(test)]
#[path = "camera_frames_tests.rs"]
pub(super) mod tests;

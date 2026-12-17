//! Plan 260 B1, route (d): the Windows presenter. The backend's
//! CPU-composed frames, whole BGRA pixels in the shared-memory ring
//! (`videorc-preview-ring`, written on every platform since #1930), are
//! drawn by GPUI itself as an image in the docked and the floating Preview.
//! No GPUI patch and no native surface: the status names the backing
//! `gpui-image` and the transport the CPU preview, never a native one (PF3).
//!
//! The ring's reader thread ([`crate::cpu_frames`]) hands each leased frame
//! to [`PresenterClient::present`], which copies it into a tightly packed
//! buffer of the presenter's own and answers at once: the lease goes back to
//! the writer as soon as the copy is done, never on the UI's schedule. The
//! copy waits in a one-frame mailbox (latest wins: a frame the UI never took
//! is replaced and counted, never queued) and the presenter rings the UI's
//! waker. The UI thread takes the latest frame ([`Presenter::take_latest`]),
//! turns it into the image it paints, and drops the image it replaces from
//! GPUI's atlas (as #2523 drops replaced pictures).
//!
//! A frame counts as presented when it went to a slot that shows (placed,
//! with a size, and not hidden by the host) with a redraw asked for, the way
//! the texture route counts a frame bound to its image. A hidden slot's
//! frame is acknowledged and kept, so showing the slot again shows it at
//! once, but it is no present. Pure std: this module compiles and is tested
//! on every platform; only Windows' element builds it into the feed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use videorc_protocol::PreviewSurfaceBacking;

use crate::LayerRect;
use crate::cpu_frames::PresentReport;

/// Bytes per BGRA8 pixel.
const BYTES_PER_PIXEL: usize = 4;

/// What shows the frames: always GPUI's own image here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backing {
    GpuiImage,
}

impl Backing {
    /// The surface status's name for it (`videorc-protocol`).
    pub fn protocol(self) -> PreviewSurfaceBacking {
        match self {
            Backing::GpuiImage => PreviewSurfaceBacking::GpuiImage,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Backing::GpuiImage => {
                "a GPUI image over the shared-memory ring (CPU composition, not a native surface)"
            }
        }
    }
}

/// One frame for the UI: tightly packed BGRA8 rows (`width * 4` bytes each),
/// the byte order GPUI's `RenderImage` draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFrame {
    pub frame_id: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The rows of a leased slot without the stride's padding. Refuses a frame
/// whose sizes don't fit the slot it came in, by name.
pub fn copy_tight(pixels: &[u8], width: u32, height: u32, stride: u32) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err(format!("an empty frame ({width}x{height})"));
    }
    let row = (width as usize)
        .checked_mul(BYTES_PER_PIXEL)
        .ok_or_else(|| format!("a frame too wide to copy ({width} pixels)"))?;
    let stride = stride as usize;
    if stride < row {
        return Err(format!(
            "a stride of {stride} bytes is shorter than a {width}-pixel row ({row} bytes)"
        ));
    }
    let height = height as usize;
    let needed = stride
        .checked_mul(height - 1)
        .and_then(|before_last| before_last.checked_add(row))
        .ok_or_else(|| format!("a frame too large to copy ({width}x{height})"))?;
    if pixels.len() < needed {
        return Err(format!(
            "the slot holds {} bytes, short of the {needed} a {width}x{height} frame needs",
            pixels.len()
        ));
    }
    if stride == row {
        return Ok(pixels[..row * height].to_vec());
    }
    let mut tight = Vec::with_capacity(row * height);
    for line in 0..height {
        let start = line * stride;
        tight.extend_from_slice(&pixels[start..start + row]);
    }
    Ok(tight)
}

/// What the presenter counted, for the log and the smokes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ImageStats {
    /// Frames copied out of the ring.
    pub copied: u64,
    /// Frames the UI took out of the mailbox, counted before the image is
    /// built and painted (so not a count of paints).
    pub taken: u64,
    /// Frames replaced in the mailbox before the UI took them (latest wins).
    pub replaced: u64,
}

/// The UI's waker: called on the ring's reader thread whenever a frame for a
/// slot that shows is waiting (or a repaint is asked for). It must only
/// schedule work on the UI thread, never do it.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct State {
    latest: Option<ImageFrame>,
    /// The host hides the slot (closed, another page, the floating window
    /// shows instead).
    hidden: bool,
    placement: Option<LayerRect>,
    stats: ImageStats,
}

impl State {
    fn shows(&self) -> bool {
        !self.hidden
            && self
                .placement
                .is_some_and(|rect| rect.width > 0.0 && rect.height > 0.0)
    }
}

struct Shared {
    state: Mutex<State>,
    waker: Mutex<Option<Waker>>,
    /// The UI's half went: a frame handed over now is a drop, by name.
    gone: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wake(&self) {
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}

/// The UI thread's half: the mailbox it paints from, the slot's place and
/// the host's visibility.
pub struct Presenter {
    shared: Arc<Shared>,
}

impl Default for Presenter {
    fn default() -> Self {
        Self::start()
    }
}

impl Presenter {
    /// Starts hidden and unplaced: nothing shows until the host places the
    /// slot and shows it.
    pub fn start() -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    hidden: true,
                    ..State::default()
                }),
                waker: Mutex::new(None),
                gone: AtomicBool::new(false),
            }),
        }
    }

    /// The `Send` half for the ring's reader.
    pub fn client(&self) -> PresenterClient {
        PresenterClient {
            shared: self.shared.clone(),
        }
    }

    pub fn backing(&self) -> Backing {
        Backing::GpuiImage
    }

    /// The UI's waker (`None` takes it away).
    pub fn set_waker(&self, waker: Option<Waker>) {
        *self
            .shared
            .waker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = waker;
    }

    /// The host's visibility decision. Shown again with a frame waiting, the
    /// UI is woken to paint it.
    pub fn set_hidden(&mut self, hidden: bool) {
        let wake = {
            let mut state = self.shared.state();
            let was = state.shows();
            state.hidden = hidden;
            !was && state.shows() && state.latest.is_some()
        };
        if wake {
            self.shared.wake();
        }
    }

    pub fn hidden(&self) -> bool {
        self.shared.state().hidden
    }

    /// The slot's rect in its window's points. True when it changed.
    pub fn set_placement(&mut self, rect: LayerRect) -> bool {
        let (changed, wake) = {
            let mut state = self.shared.state();
            let was = state.shows();
            let changed = state.placement != Some(rect);
            state.placement = Some(rect);
            (changed, !was && state.shows() && state.latest.is_some())
        };
        if wake {
            self.shared.wake();
        }
        changed
    }

    pub fn placement(&self) -> Option<LayerRect> {
        self.shared.state().placement
    }

    /// Whether a frame handed over now would show.
    pub fn shows(&self) -> bool {
        self.shared.state().shows()
    }

    /// The newest frame not yet painted, if any. Taking it empties the
    /// mailbox.
    pub fn take_latest(&self) -> Option<ImageFrame> {
        let mut state = self.shared.state();
        let frame = state.latest.take();
        if frame.is_some() {
            state.stats.taken += 1;
        }
        frame
    }

    /// `present-kick`'s UI half: wake the UI to paint again (the mailbox's
    /// frame if one waits; the UI keeps the image it has otherwise).
    pub fn repaint(&self) {
        self.shared.wake();
    }

    pub fn stats(&self) -> ImageStats {
        self.shared.state().stats
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.shared.gone.store(true, Ordering::Release);
        self.set_waker(None);
        self.shared.state().latest = None;
    }
}

/// The `Send` half: what the ring's reader thread needs to hand frames over
/// and name the backing.
#[derive(Clone)]
pub struct PresenterClient {
    shared: Arc<Shared>,
}

impl PresenterClient {
    pub fn backing(&self) -> Backing {
        Backing::GpuiImage
    }

    /// What the presenter counted so far, for the feed's log line.
    pub fn stats(&self) -> ImageStats {
        self.shared.state().stats
    }

    /// Copies a leased slot into the mailbox and answers at once: the slot
    /// is no longer read when this returns, so the lease may go back.
    pub fn present(
        &self,
        pixels: &[u8],
        width: u32,
        height: u32,
        stride: u32,
        frame_id: u64,
    ) -> PresentReport {
        let started_at = Instant::now();
        let refused = |error: String| PresentReport {
            frame_id,
            started_at,
            committed_at: None,
            released: true,
            shown: false,
            error: Some(error),
        };
        if self.shared.gone.load(Ordering::Acquire) {
            return refused(format!(
                "the Windows presenter is gone; frame {frame_id} was not drawn"
            ));
        }
        let pixels = match copy_tight(pixels, width, height, stride) {
            Ok(pixels) => pixels,
            Err(error) => return refused(format!("frame {frame_id} was not copied: {error}")),
        };
        let shown = {
            let mut state = self.shared.state();
            if state.latest.is_some() {
                state.stats.replaced += 1;
            }
            state.latest = Some(ImageFrame {
                frame_id,
                width,
                height,
                pixels,
            });
            state.stats.copied += 1;
            state.shows()
        };
        if shown {
            self.shared.wake();
        }
        PresentReport {
            frame_id,
            started_at,
            committed_at: Some(Instant::now()),
            released: true,
            shown,
            error: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    /// A 3x2 BGRA frame in a slot with a 16-byte stride: each pixel's bytes
    /// are (row, column, row, column), the padding 0xEE.
    fn padded_slot() -> Vec<u8> {
        let mut slot = vec![0xEE_u8; 16 * 2];
        for row in 0..2_u8 {
            for column in 0..3_u8 {
                let at = row as usize * 16 + column as usize * 4;
                slot[at..at + 4].copy_from_slice(&[row, column, row, column]);
            }
        }
        slot
    }

    fn counting_waker() -> (Waker, Arc<AtomicU32>) {
        let count = Arc::new(AtomicU32::new(0));
        let inner = count.clone();
        (
            Arc::new(move || {
                inner.fetch_add(1, Ordering::Relaxed);
            }),
            count,
        )
    }

    fn placed(presenter: &mut Presenter) {
        presenter.set_placement(LayerRect::new(240.0, 56.0, 800.0, 450.0));
        presenter.set_hidden(false);
    }

    #[test]
    fn the_copy_drops_the_strides_padding_and_keeps_bgra_order() {
        let tight = copy_tight(&padded_slot(), 3, 2, 16).unwrap();
        assert_eq!(tight.len(), 3 * 2 * 4);
        assert_eq!(&tight[..4], &[0, 0, 0, 0]);
        assert_eq!(&tight[4..8], &[0, 1, 0, 1]);
        assert_eq!(&tight[12..16], &[1, 0, 1, 0]);
        assert!(!tight.contains(&0xEE));
        // A slot without padding is copied as it is.
        let flat: Vec<u8> = (0..24).collect();
        assert_eq!(copy_tight(&flat, 3, 2, 12).unwrap(), flat);
        // The last row needs no padding after it.
        assert!(copy_tight(&padded_slot()[..16 + 12], 3, 2, 16).is_ok());
    }

    #[test]
    fn the_copy_refuses_sizes_the_slot_cannot_hold() {
        assert!(
            copy_tight(&[0; 64], 0, 2, 16)
                .unwrap_err()
                .contains("empty")
        );
        assert!(
            copy_tight(&[0; 64], 5, 2, 16)
                .unwrap_err()
                .contains("shorter than")
        );
        assert!(
            copy_tight(&[0; 20], 3, 2, 16)
                .unwrap_err()
                .contains("short of the 28")
        );
        assert!(copy_tight(&[], u32::MAX, u32::MAX, u32::MAX).is_err());
    }

    #[test]
    fn a_frame_for_a_slot_that_shows_is_presented_and_wakes_the_ui() {
        let mut presenter = Presenter::start();
        let (waker, wakes) = counting_waker();
        presenter.set_waker(Some(waker));
        placed(&mut presenter);
        let report = presenter.client().present(&padded_slot(), 3, 2, 16, 7);
        assert!(report.shown);
        assert!(report.released);
        assert!(report.committed_at.is_some());
        assert_eq!(report.error, None);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        let frame = presenter.take_latest().unwrap();
        assert_eq!((frame.frame_id, frame.width, frame.height), (7, 3, 2));
        assert_eq!(frame.pixels.len(), 24);
        assert_eq!(presenter.take_latest(), None, "taking empties the mailbox");
        assert_eq!(
            presenter.stats(),
            ImageStats {
                copied: 1,
                taken: 1,
                replaced: 0
            }
        );
    }

    #[test]
    fn the_latest_frame_wins_and_a_replaced_one_is_counted() {
        let mut presenter = Presenter::start();
        placed(&mut presenter);
        let client = presenter.client();
        for id in 1..=3 {
            assert!(client.present(&padded_slot(), 3, 2, 16, id).shown);
        }
        assert_eq!(presenter.take_latest().map(|frame| frame.frame_id), Some(3));
        assert_eq!(presenter.stats().replaced, 2);
        assert_eq!(presenter.stats().taken, 1);
    }

    #[test]
    fn a_hidden_or_unplaced_slot_acknowledges_and_keeps_the_frame() {
        let mut presenter = Presenter::start();
        let (waker, wakes) = counting_waker();
        presenter.set_waker(Some(waker));
        let client = presenter.client();
        // Unplaced (and hidden, as it starts).
        let report = client.present(&padded_slot(), 3, 2, 16, 1);
        assert!(!report.shown);
        assert!(report.committed_at.is_some(), "acknowledged, not refused");
        assert_eq!(report.error, None);
        // Placed with no size: still nothing shows.
        presenter.set_placement(LayerRect::new(0.0, 0.0, 0.0, 0.0));
        presenter.set_hidden(false);
        assert!(!client.present(&padded_slot(), 3, 2, 16, 2).shown);
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        // Laid out with a size: the waiting frame is woken for at once.
        presenter.set_placement(LayerRect::new(0.0, 0.0, 320.0, 180.0));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(presenter.take_latest().map(|frame| frame.frame_id), Some(2));
        // Hidden by the host: acknowledged again, shown again on unhide.
        presenter.set_hidden(true);
        assert!(!client.present(&padded_slot(), 3, 2, 16, 3).shown);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        presenter.set_hidden(false);
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        assert_eq!(presenter.take_latest().map(|frame| frame.frame_id), Some(3));
    }

    #[test]
    fn a_frame_after_the_ui_went_is_refused_by_name() {
        let mut presenter = Presenter::start();
        placed(&mut presenter);
        let client = presenter.client();
        drop(presenter);
        let report = client.present(&padded_slot(), 3, 2, 16, 9);
        assert!(!report.shown);
        assert!(report.released);
        assert_eq!(report.committed_at, None);
        assert!(report.error.unwrap().contains("presenter is gone"));
    }

    #[test]
    fn a_frame_that_does_not_fit_its_slot_is_refused_and_not_kept() {
        let mut presenter = Presenter::start();
        placed(&mut presenter);
        let report = presenter.client().present(&[0; 8], 3, 2, 16, 4);
        assert!(!report.shown);
        assert!(report.error.unwrap().contains("not copied"));
        assert_eq!(presenter.take_latest(), None);
        assert_eq!(presenter.stats().copied, 0);
    }

    #[test]
    fn the_backing_is_named_as_gpuis_image_never_native() {
        let presenter = Presenter::start();
        assert_eq!(
            presenter.client().backing().protocol(),
            PreviewSurfaceBacking::GpuiImage
        );
        assert!(
            presenter
                .backing()
                .as_str()
                .contains("not a native surface")
        );
    }

    #[test]
    fn a_repaint_wakes_the_ui_even_with_nothing_new() {
        let presenter = Presenter::start();
        let (waker, wakes) = counting_waker();
        presenter.set_waker(Some(waker));
        presenter.repaint();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        presenter.set_waker(None);
        presenter.repaint();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }
}

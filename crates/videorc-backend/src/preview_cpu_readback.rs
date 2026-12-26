//! Plan 260 D17/R2 (B1's follow-up): the CPU preview ring during a Windows
//! D3D11 session.
//!
//! Windows ships on route (d), the CPU preview ring (`preview_cpu_ring.rs`).
//! While a recording, a stream or the Clips ring runs on the D3D11 media
//! path, the CPU compositor is suspended and the program frames stay on the
//! GPU (`D3d11Bgra8`), so the ring had nothing to write and the Preview froze
//! for the whole session. This is the hand-off between the two:
//!
//! - **Wanted.** The Preview's ring holds a [`ReadbackDemand`] while it is
//!   open. While one is held, the D3D11 session composes its Preview texture
//!   even with no presenter or hand-over (`preview_wanted`), and the media
//!   thread reads it back.
//! - **Never a stall.** The media thread copies each Preview texture into
//!   one of two staging textures and maps the previous copy with
//!   `D3D11_MAP_FLAG_DO_NOT_WAIT`, so a frame the GPU has not finished is
//!   skipped, never waited for (one frame of latency).
//! - **A quarter of the bytes.** A Preview the ring halves ([`ring_size`])
//!   is halved on the GPU first, so the copy, the map and the writer move
//!   the ring's size, never the program's (`at_ring_size`). Where that pass
//!   cannot run, the full frame comes back and the writer halves it.
//! - **Latest wins.** The media thread copies the mapped BGRA rows.
//!   [`CpuPreviewReadback::publish`] keeps only the newest frame and wakes
//!   the ring writer.
//!
//! Process-wide: the media thread has no `AppState`, and there is one
//! Preview ring per process.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

/// A read-back frame older than this is not the program any more (the
/// session ended, or its media thread stopped publishing): the ring goes
/// back to the compositor's frames.
pub(crate) const READBACK_FRESH: Duration = Duration::from_millis(750);

/// The media thread reads back at most this often (the Preview's 30 fps).
pub(crate) const READBACK_INTERVAL: Duration = Duration::from_millis(30);

/// One Preview frame read back from the GPU.
#[derive(Debug)]
pub(crate) struct ReadbackFrame {
    /// Assigned by [`CpuPreviewReadback::publish`], rising: what the ring's
    /// writer compares (media sequences restart with each generation).
    pub(crate) id: u64,
    /// The media thread's sequence for the frame.
    pub(crate) sequence: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Tight BGRA rows, `width * 4` bytes each.
    pub(crate) bgra: Vec<u8>,
    /// Already at the ring's size (halved on the GPU): the writer copies it
    /// as it is instead of halving it again.
    pub(crate) at_ring_size: bool,
    pub(crate) scene_revision: Option<u64>,
    pub(crate) source_live: bool,
    pub(crate) captured_at: Instant,
}

/// Wakes the ring's writer (it holds the only strong reference).
pub(crate) type ReadbackWaker = Weak<dyn Fn() + Send + Sync>;

/// One media generation's right to publish. It ends under the frame's lock, so
/// a generation that hung and comes back after its successor started, or after
/// Hide screen, can neither publish a frame nor clear a newer one.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReadbackSource {
    ended: Arc<AtomicBool>,
}

#[derive(Default)]
pub(crate) struct CpuPreviewReadback {
    demand: AtomicUsize,
    latest: Mutex<Option<(ReadbackSource, Arc<ReadbackFrame>)>>,
    waker: Mutex<Option<ReadbackWaker>>,
    published: AtomicU64,
}

static READBACK: LazyLock<Arc<CpuPreviewReadback>> =
    LazyLock::new(|| Arc::new(CpuPreviewReadback::default()));

/// The process's hand-off.
pub(crate) fn readback() -> &'static Arc<CpuPreviewReadback> {
    &READBACK
}

/// Held while the Preview's ring is open; the last one dropped clears the
/// frame and the waker.
pub(crate) struct ReadbackDemand {
    readback: Arc<CpuPreviewReadback>,
}

impl Drop for ReadbackDemand {
    fn drop(&mut self) {
        // The waker's lock spans the count's change, here and in `hold`: a
        // ring opening while the last one closes either sees its waker
        // cleared before it stores its own, or keeps it.
        let mut waker = lock(&self.readback.waker);
        if self.readback.demand.fetch_sub(1, Ordering::AcqRel) == 1 {
            *lock(&self.readback.latest) = None;
            *waker = None;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl CpuPreviewReadback {
    /// Whether a ring wants the session's Preview read back.
    pub(crate) fn wanted(&self) -> bool {
        self.demand.load(Ordering::Acquire) > 0
    }

    /// Asks for read-back frames; `waker` is called after each publish.
    pub(crate) fn hold(self: &Arc<Self>, waker: ReadbackWaker) -> ReadbackDemand {
        let mut slot = lock(&self.waker);
        *slot = Some(waker);
        self.demand.fetch_add(1, Ordering::AcqRel);
        drop(slot);
        ReadbackDemand {
            readback: self.clone(),
        }
    }

    /// The media thread's frame (`id` is assigned here). Dropped when no
    /// ring wants it, or when `source` has ended.
    pub(crate) fn publish(&self, source: &ReadbackSource, mut frame: ReadbackFrame) {
        if !self.wanted() {
            return;
        }
        {
            let mut latest = lock(&self.latest);
            if source.ended.load(Ordering::Acquire) {
                return;
            }
            frame.id = self.published.fetch_add(1, Ordering::AcqRel) + 1;
            *latest = Some((source.clone(), Arc::new(frame)));
        }
        let waker = lock(&self.waker).as_ref().and_then(Weak::upgrade);
        if let Some(wake) = waker {
            wake();
        }
    }

    /// The newest frame when it is newer than `after` (an id) and fresh.
    pub(crate) fn newer_than(&self, after: Option<u64>) -> Option<Arc<ReadbackFrame>> {
        let (_, latest) = lock(&self.latest).clone()?;
        (Some(latest.id) != after && latest.captured_at.elapsed() < READBACK_FRESH)
            .then_some(latest)
    }

    /// A media generation ended: its last frame is not the program, and it
    /// publishes no other. A frame of another generation stays: the check's
    /// rung ends without having fed the Studio's Preview (#3117).
    pub(crate) fn end(&self, source: &ReadbackSource) {
        let mut latest = lock(&self.latest);
        source.ended.store(true, Ordering::Release);
        if latest
            .as_ref()
            .is_some_and(|(from, _)| Arc::ptr_eq(&from.ended, &source.ended))
        {
            *latest = None;
        }
    }
}

/// The size the ring takes for a read-back frame: halved (a 2×2 box) above
/// 1280 wide, so a 1080p or 1440p program costs the ring and the app a
/// quarter of the bytes; the Preview slot is never that large.
pub(crate) fn ring_size(width: u32, height: u32) -> (u32, u32) {
    if width > 1280 && height >= 2 {
        (width / 2, height / 2)
    } else {
        (width, height)
    }
}

impl ReadbackFrame {
    /// The size this frame takes in the ring.
    pub(crate) fn ring_dimensions(&self) -> (u32, u32) {
        if self.at_ring_size {
            (self.width, self.height)
        } else {
            ring_size(self.width, self.height)
        }
    }
}

/// Writes `frame` into `dest` (tight BGRA rows at its
/// [`ReadbackFrame::ring_dimensions`]); `false` when the sizes don't agree.
pub(crate) fn write_ring_bgra(frame: &ReadbackFrame, dest: &mut [u8]) -> bool {
    let (width, height) = (frame.width as usize, frame.height as usize);
    if frame.bgra.len() < width * height * 4 {
        return false;
    }
    let (out_width, out_height) = frame.ring_dimensions();
    let (out_width, out_height) = (out_width as usize, out_height as usize);
    if dest.len() < out_width * out_height * 4 {
        return false;
    }
    if out_width == width {
        let bytes = width * height * 4;
        dest[..bytes].copy_from_slice(&frame.bgra[..bytes]);
        return true;
    }
    let stride = width * 4;
    for (y, out_row) in dest
        .chunks_exact_mut(out_width * 4)
        .take(out_height)
        .enumerate()
    {
        let top = &frame.bgra[2 * y * stride..][..stride];
        let bottom = &frame.bgra[(2 * y + 1) * stride..][..stride];
        for (x, out) in out_row.chunks_exact_mut(4).enumerate() {
            let a = &top[8 * x..8 * x + 8];
            let b = &bottom[8 * x..8 * x + 8];
            for channel in 0..4 {
                let sum = u16::from(a[channel])
                    + u16::from(a[channel + 4])
                    + u16::from(b[channel])
                    + u16::from(b[channel + 4]);
                out[channel] = ((sum + 2) / 4) as u8;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, fill: impl Fn(usize, usize) -> [u8; 4]) -> ReadbackFrame {
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height as usize {
            for x in 0..width as usize {
                bgra.extend_from_slice(&fill(x, y));
            }
        }
        ReadbackFrame {
            id: 0,
            sequence: 7,
            width,
            height,
            bgra,
            at_ring_size: false,
            scene_revision: Some(3),
            source_live: true,
            captured_at: Instant::now(),
        }
    }

    #[test]
    fn frames_are_kept_only_while_a_ring_wants_them() {
        let readback = Arc::new(CpuPreviewReadback::default());
        let source = ReadbackSource::default();
        readback.publish(&source, frame(4, 2, |_, _| [1, 2, 3, 255]));
        assert!(!readback.wanted());
        assert!(readback.newer_than(None).is_none(), "nobody asked");

        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let demand = readback.hold(Arc::downgrade(&wake));
        assert!(readback.wanted());
        readback.publish(&source, frame(4, 2, |_, _| [1, 2, 3, 255]));
        assert_eq!(woken.load(Ordering::Relaxed), 1, "the writer is woken");
        let first = readback.newer_than(None).expect("the frame");
        assert!(
            readback.newer_than(Some(first.id)).is_none(),
            "the same frame twice"
        );
        readback.publish(&source, frame(4, 2, |_, _| [1, 2, 3, 255]));
        let second = readback.newer_than(Some(first.id)).expect("a newer frame");
        assert!(second.id > first.id);

        drop(demand);
        assert!(!readback.wanted());
        assert!(readback.newer_than(None).is_none(), "cleared with the ring");
    }

    #[test]
    fn a_stale_frame_is_not_the_program() {
        let readback = Arc::new(CpuPreviewReadback::default());
        let source = ReadbackSource::default();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let _demand = readback.hold(Arc::downgrade(&wake));
        let mut old = frame(2, 2, |_, _| [0; 4]);
        old.captured_at = Instant::now() - READBACK_FRESH - Duration::from_millis(10);
        readback.publish(&source, old);
        assert!(readback.newer_than(None).is_none());
        readback.publish(&source, frame(2, 2, |_, _| [0; 4]));
        assert!(readback.newer_than(None).is_some());
        readback.end(&source);
        assert!(readback.newer_than(None).is_none(), "a generation ended");
    }

    #[test]
    fn a_generation_that_ended_neither_publishes_nor_clears_its_successors_frame() {
        let readback = Arc::new(CpuPreviewReadback::default());
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let _demand = readback.hold(Arc::downgrade(&wake));
        let (hung, successor) = (ReadbackSource::default(), ReadbackSource::default());
        readback.publish(&hung, frame(2, 2, |_, _| [1; 4]));
        readback.end(&hung);
        // Its driver call comes back with the picture from before a Hide.
        readback.publish(&hung, frame(2, 2, |_, _| [1; 4]));
        assert!(readback.newer_than(None).is_none());
        readback.publish(&successor, frame(2, 2, |_, _| [2; 4]));
        readback.publish(&hung, frame(2, 2, |_, _| [1; 4]));
        readback.end(&hung);
        let shown = readback.newer_than(None).expect("the successor's frame");
        assert_eq!(shown.bgra[0], 2);
    }

    #[test]
    fn a_large_frame_is_halved_and_a_small_one_copied() {
        assert_eq!(ring_size(1920, 1080), (960, 540));
        assert_eq!(ring_size(2560, 1440), (1280, 720));
        assert_eq!(ring_size(1280, 720), (1280, 720));
        assert_eq!(ring_size(640, 360), (640, 360));

        let small = frame(3, 2, |x, y| [x as u8, y as u8, 9, 255]);
        let mut dest = vec![0; 3 * 2 * 4];
        assert!(write_ring_bgra(&small, &mut dest));
        assert_eq!(dest, small.bgra);

        // 2x2 boxes average each channel, rounding to nearest.
        let large = frame(1282, 2, |x, y| {
            let v = (x % 2 + 2 * y) as u8; // 0, 1 over 2, 3 in each box
            [v * 10, v * 20, 200, 255]
        });
        let (w, h) = ring_size(1282, 2);
        assert_eq!((w, h), (641, 1));
        let mut dest = vec![0; (w * h * 4) as usize];
        assert!(write_ring_bgra(&large, &mut dest));
        assert_eq!(&dest[..4], &[15, 30, 200, 255]);
        assert_eq!(&dest[dest.len() - 4..], &[15, 30, 200, 255]);
    }

    #[test]
    fn a_frame_already_at_the_rings_size_is_copied_not_halved_again() {
        // A 4K program halved on the GPU arrives as 1920x1080: the ring takes
        // it as it is, not a quarter of it again.
        let mut halved = frame(1282, 2, |x, y| [x as u8, y as u8, 7, 255]);
        assert_eq!(halved.ring_dimensions(), (641, 1));
        halved.at_ring_size = true;
        assert_eq!(halved.ring_dimensions(), (1282, 2));
        let mut dest = vec![0; 1282 * 2 * 4];
        assert!(write_ring_bgra(&halved, &mut dest));
        assert_eq!(dest, halved.bgra);
    }

    #[test]
    fn a_short_frame_or_slot_is_left_alone() {
        let mut short = frame(4, 2, |_, _| [5; 4]);
        short.bgra.truncate(8);
        let mut dest = vec![0; 32];
        assert!(!write_ring_bgra(&short, &mut dest));
        let whole = frame(4, 2, |_, _| [5; 4]);
        let mut small_dest = vec![0; 8];
        assert!(!write_ring_bgra(&whole, &mut small_dest));
    }
}

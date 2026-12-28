//! Plan 220 S4.1d: the CPU frame source.
//!
//! The backend's CPU-composed program reaches the app as whole BGRA frames
//! in a shared-memory ring (`videorc-preview-ring`, opened with
//! `preview.cpu.open` on the feed's lease socket so it closes with the
//! socket). This thread maps the ring, waits for a frame or a control order,
//! and leases the latest frame for the active sinks ([`CpuSinks`]):
//!
//! - the texture sink (S4.1d): the frame is uploaded into one of three wgpu
//!   textures (`Queue::write_texture` copies the pixels into staging at the
//!   call) and handed to the UI thread as the same `TextureFrame` the macOS
//!   texture route binds to Slint's image; the UI's bind answers;
//! - the Linux presenter (S4.2c, `crate::linux`): the leased slot's index
//!   goes to the presenter thread, which copies the slot into a buffer of
//!   its own (a `wl_buffer`, or a frame of its MIT-SHM segment) and answers
//!   once the copy is done. The lease is held until that answer, with no
//!   deadline; the display server only ever reads the presenter's copies.
//! - the Windows presenter (plan 260 B1, `crate::gpui_image`): the reader
//!   copies the leased slot into the presenter's one-frame mailbox itself
//!   and the answer comes back at once, so the lease goes as soon as the
//!   copy is done; GPUI paints the mailbox's frame as an image. Linux uses
//!   it too where the window system took no child (plan 260 P143).
//!
//! Either way a frame that was shown counts as presented in the feed's
//! telemetry, which the first-frame and presenting contracts read
//! unchanged; a frame the hidden or unplaced presenter only acknowledged
//! does not.
//!
//! A retired ring (the backend made a new one for a new frame size, or went
//! away) sends `CpuRequest::Reopen` to the session, which asks the backend
//! for the current ring and hands the handle back here.
//!
//! A new order while a ring shows is not a retirement: the session handed a
//! ring over again (a closed Preview opened, the surface created again), and
//! it may be the same ring. It is mapped as given. Only a retired ring makes
//! the same generation a stale answer (ogre, 2026-11-25: a reopened Preview
//! asked for the ring it already had every 100 ms and never showed again).

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, oneshot};
use videorc_app_core::{Level, Logger};
use videorc_preview_ring::{RingHandle, RingReader, Wait};
use videorc_protocol::{PreviewCpuRing, PreviewSurfaceBacking};

use crate::feed::{CpuRingFrame, Telemetry, TextureFrame, TextureSink};

/// The fallback wait for a presenter that has already missed its deadline;
/// also the longest sleep on the ring's wake before the thread looks at its
/// orders again (see [`FrameWait`]).
const FRAME_WAIT: Duration = Duration::from_millis(250);
/// How long the UI may take to bind a frame (the macOS route's deadline).
const BIND_DEADLINE: Duration = Duration::from_millis(250);
/// How long the presenter should take to answer (its buffer wait, plus the
/// hop). A late answer is waited for all the same: only the answer says the
/// slot is no longer read.
#[cfg(target_os = "linux")]
const PRESENT_DEADLINE: Duration = Duration::from_millis(400);
/// Textures in rotation: the one bound, the one being drawn, one to write.
const TEXTURE_POOL: usize = 3;
/// A ring handed over twice (the status had not moved on yet): a short wait
/// before asking again.
const REOPEN_SPACING: Duration = Duration::from_millis(100);

/// How the reader waits for the next frame while a sink is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameWait {
    /// Linux (plan 280): sleep on the ring's futex, which a published frame,
    /// a kick and a new order all wake ([`Control::update`]), so each is
    /// picked up at once (#3016) and an idle program wakes nobody. Before,
    /// this looked at the ring's header 250 times a second.
    #[cfg(target_os = "linux")]
    RingInterrupt(Duration),
    /// macOS and Windows (as before #3016): sleep on the ring's own wake
    /// (`RingReader::wait_newer`: the Windows event, the macOS wake word) for
    /// up to this long, then look at the orders. No fixed-rate wakeups while
    /// the program is idle, and a published frame is picked up at once.
    #[cfg_attr(target_os = "linux", allow(dead_code))] // its tests run on Linux too
    RingWake(Duration),
}

/// This build's frame wait.
#[cfg(target_os = "linux")]
const FRAME_WAIT_MODE: FrameWait = FrameWait::RingInterrupt(FRAME_WAIT);
#[cfg(not(target_os = "linux"))]
const FRAME_WAIT_MODE: FrameWait = FrameWait::RingWake(FRAME_WAIT);

/// A presenter's answer for one frame.
enum Answer {
    /// Drawn: its commit time.
    Shown(Instant),
    /// Taken and held without drawing (hidden or unplaced).
    Held,
    /// Not shown: an error, or no answer.
    Lost,
}

/// What became of a frame handed to the Linux presenter.
#[cfg(target_os = "linux")]
enum NativeAnswer {
    Report(crate::linux::PresentReport),
    /// The presenter's thread ended without answering.
    Gone,
    /// The source stopped while the presenter still had the frame.
    Stopped,
}

/// Why a ring stopped showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PresentExit {
    /// The backend retired it (a new frame size, or it went away).
    Retired,
    /// The session handed a ring over again; it may be this one.
    NewOrder,
    /// The source is stopping.
    Stopped,
}

/// What follows a ring that stopped showing: the generation a later handover
/// is compared with (a retired one is a stale answer; anything else maps as
/// given), and whether to ask the session for the current ring.
fn after_present(exit: PresentExit, generation: u64) -> (Option<u64>, bool) {
    match exit {
        PresentExit::Retired => (Some(generation), true),
        PresentExit::NewOrder | PresentExit::Stopped => (None, false),
    }
}

/// A handover of `generation` right after that generation retired: the
/// backend's status had not moved on yet.
fn stale_handover(retired: Option<u64>, generation: u64) -> bool {
    retired == Some(generation)
}

/// What a presenter did with one frame (Linux's child surface, or the
/// Windows presenter's GPUI image).
#[derive(Debug, Clone)]
pub struct PresentReport {
    pub frame_id: u64,
    /// The presenter picked the frame up.
    pub started_at: Instant,
    /// The frame went to the screen's side (Linux: the buffer committed to
    /// the server; Windows: the copy in the mailbox with a redraw asked
    /// for). `None`: nothing was shown, the reason in `error`.
    pub committed_at: Option<Instant>,
    /// The reader lease can go back. A zero-copy presenter holds its own
    /// display pin for any pixels still in use.
    pub released: bool,
    /// Shown on screen (a hidden or unplaced slot acknowledges the frame and
    /// draws nothing).
    pub shown: bool,
    pub error: Option<String>,
}

/// What the thread asks the session for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuRequest {
    /// The ring retired: ask the backend for the current one.
    Reopen,
}

/// Where the leased frames go. Both may be on during a route handover
/// (S2.3c): the new sink shows before the old one stops.
#[derive(Clone, Default)]
pub struct CpuSinks {
    /// The texture route's sink (the UI draws the frame).
    pub texture: Option<TextureSink>,
    /// Plan 220 S4.2c: the Linux presenter (the display server draws it);
    /// plan 260 B1: the Windows presenter (GPUI paints it as an image).
    pub presenter: Option<crate::CpuPresenterClient>,
}

impl CpuSinks {
    pub fn is_empty(&self) -> bool {
        self.texture.is_none() && self.presenter.is_none()
    }

    /// What the surface's status names as the backing: the presenter's
    /// surface when one shows, else the UI's image.
    pub(crate) fn backing(&self) -> PreviewSurfaceBacking {
        if let Some(presenter) = &self.presenter {
            #[cfg(target_os = "linux")]
            return presenter.protocol_backing();
            #[cfg(not(target_os = "linux"))]
            return presenter.backing().protocol();
        }
        PreviewSurfaceBacking::GpuiImage
    }

    /// The GPUI image presenter's counts (what the UI took out of its mailbox
    /// against what was copied to it), when one is the sink: `None` for Linux's
    /// child surfaces and the texture route.
    pub(crate) fn image_stats(&self) -> Option<crate::gpui_image::ImageStats> {
        #[cfg(target_os = "linux")]
        return match self.presenter.as_ref()? {
            crate::CpuPresenterClient::Image(image) => Some(image.stats()),
            crate::CpuPresenterClient::Child(_) => None,
        };
        #[cfg(not(target_os = "linux"))]
        return self.presenter.as_ref().map(|presenter| presenter.stats());
    }
}

#[derive(Default)]
struct Control {
    orders: Mutex<Orders>,
    changed: Condvar,
}

#[derive(Default)]
struct Orders {
    stop: bool,
    kick: bool,
    ring: RingOrder,
    sinks: SinkOrder,
    /// The ring the reader presents from now, so an order can end its sleep.
    #[cfg(target_os = "linux")]
    presenting: Option<Arc<RingReader>>,
}

impl Control {
    fn orders(&self) -> MutexGuard<'_, Orders> {
        self.orders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn update(&self, update: impl FnOnce(&mut Orders)) {
        let mut orders = self.orders();
        update(&mut orders);
        #[cfg(target_os = "linux")]
        let presenting = orders.presenting.clone();
        drop(orders);
        self.changed.notify_one();
        #[cfg(target_os = "linux")]
        if let Some(reader) = presenting {
            reader.interrupt();
        }
    }

    fn wait_for_frame(
        &self,
        reader: &RingReader,
        last_id: u64,
        ring_order: u64,
        sinks_order: u64,
        has_sink: bool,
        frame_wait: FrameWait,
    ) -> Wait {
        self.wait_for_frame_with_hook(
            reader,
            last_id,
            ring_order,
            sinks_order,
            has_sink,
            frame_wait,
            || {},
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn wait_for_frame_with_hook(
        &self,
        reader: &RingReader,
        last_id: u64,
        ring_order: u64,
        sinks_order: u64,
        has_sink: bool,
        frame_wait: FrameWait,
        mut before_wait: impl FnMut(),
    ) -> Wait {
        let mut orders = self.orders();
        loop {
            // Before anything it is judged by: a frame or an order that lands
            // from here on changes the word, and the sleep below ends at once.
            #[cfg(target_os = "linux")]
            let wake_seen = reader.wake_seen();
            if orders.stop || orders.ring.order != ring_order || orders.sinks.order != sinks_order {
                return Wait::Timeout;
            }
            if reader.retired() {
                return Wait::Retired;
            }
            let latest = reader.latest_frame_id();
            if has_sink && (latest > last_id || (orders.kick && latest != 0)) {
                orders.kick = false;
                return Wait::NewFrame(latest);
            }
            // Invoked while holding `orders` right before the wait so tests
            // can prove a subsequent `kick()` (or publish) lands only after
            // this thread is about to wait.
            before_wait();
            orders = match (has_sink, frame_wait) {
                (false, _) => self
                    .changed
                    .wait(orders)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                #[cfg(target_os = "linux")]
                (true, FrameWait::RingInterrupt(timeout)) => {
                    drop(orders);
                    reader.sleep_until_woken(wake_seen, timeout);
                    self.orders()
                }
                (true, FrameWait::RingWake(timeout)) => {
                    // The orders are free while this sleeps on the ring's
                    // wake; a kick or a new order is read when it returns.
                    drop(orders);
                    if reader.wait_newer(last_id, timeout) == Wait::Retired {
                        return Wait::Retired;
                    }
                    self.orders()
                }
            };
        }
    }
}

#[derive(Clone, Default)]
struct RingOrder {
    /// The ring to map next (`None`: stop reading).
    handle: Option<PreviewCpuRing>,
    retain_picture: bool,
    /// A hard clear must survive a newer handover arriving before it is read.
    detach_picture: bool,
    /// Bumped on every `set_ring`, so the thread tells a new order from the
    /// one it already mapped.
    order: u64,
}

#[derive(Default)]
struct SinkOrder {
    sinks: CpuSinks,
    /// Bumped on every `set_sinks`.
    order: u64,
}

/// The running source; stopped and joined on `stop`.
pub struct CpuFrameSource {
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
}

impl CpuFrameSource {
    pub fn start(
        sinks: CpuSinks,
        telemetry: Arc<Mutex<Telemetry>>,
        logger: Logger,
        requests: mpsc::UnboundedSender<CpuRequest>,
        runtime: tokio::runtime::Handle,
    ) -> std::io::Result<Self> {
        let control = Arc::new(Control {
            orders: Mutex::new(Orders {
                sinks: SinkOrder { sinks, order: 1 },
                ..Orders::default()
            }),
            changed: Condvar::new(),
        });
        let thread_control = control.clone();
        let thread = std::thread::Builder::new()
            .name("videorc-cpu-frames".to_string())
            .spawn(move || {
                Reader {
                    control: thread_control,
                    sinks: CpuSinks::default(),
                    sinks_order: 0,
                    telemetry,
                    logger,
                    requests,
                    runtime,
                    textures: Vec::new(),
                    texture_size: (0, 0),
                    next_texture: 0,
                    #[cfg(target_os = "linux")]
                    current_ring: None,
                }
                .run()
            })?;
        Ok(Self {
            control,
            thread: Some(thread),
        })
    }

    /// The ring to map (the backend's `preview.cpu.open` or `.status`
    /// answer); `None` takes the frames away.
    pub fn set_ring(&self, ring: Option<PreviewCpuRing>) {
        self.order_ring(ring, false);
    }

    /// Stop reading while the Wayland picture stays up for the uncover probe.
    pub fn rest_ring(&self) {
        self.order_ring(None, true);
    }

    fn order_ring(&self, ring: Option<PreviewCpuRing>, retain_picture: bool) {
        self.control.update(|orders| {
            orders.ring.detach_picture |= ring.is_none() && !retain_picture;
            orders.ring.handle = ring;
            orders.ring.retain_picture = retain_picture;
            orders.ring.order += 1;
        });
    }

    /// The sinks that are on now (a route switch, a presenter attached or
    /// detached); a new sink gets the latest frame even if production is idle.
    pub fn set_sinks(&self, sinks: CpuSinks) {
        self.control.update(|orders| {
            orders.sinks.sinks = sinks;
            orders.sinks.order += 1;
            orders.kick = true;
        });
    }

    /// `present-kick`: the latest frame again, even if already shown.
    pub fn kick(&self) {
        self.control.update(|orders| orders.kick = true);
    }

    pub fn stop(mut self) {
        self.control.update(|orders| orders.stop = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for CpuFrameSource {
    fn drop(&mut self) {
        self.control.update(|orders| orders.stop = true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Reader {
    control: Arc<Control>,
    sinks: CpuSinks,
    sinks_order: u64,
    telemetry: Arc<Mutex<Telemetry>>,
    logger: Logger,
    requests: mpsc::UnboundedSender<CpuRequest>,
    runtime: tokio::runtime::Handle,
    textures: Vec<wgpu::Texture>,
    texture_size: (u32, u32),
    next_texture: usize,
    /// The ring mapped now (a duplicate of its descriptor and the layout),
    /// for the presenter's own buffers over it.
    #[cfg(target_os = "linux")]
    current_ring: Option<(std::os::fd::OwnedFd, videorc_preview_ring::RingInfo)>,
}

impl Reader {
    fn stopped(&self) -> bool {
        self.control.orders().stop
    }

    /// Takes a newer sink order, telling a new presenter the ring.
    fn refresh_sinks(&mut self) {
        let (order, sinks) = {
            let orders = self.control.orders();
            let current = &orders.sinks;
            if current.order == self.sinks_order {
                return;
            }
            (current.order, current.sinks.clone())
        };
        self.sinks_order = order;
        self.sinks = sinks;
        self.tell_presenter_ring();
        if let Ok(mut t) = self.telemetry.lock() {
            t.cpu_backing = Some(self.sinks.backing());
        }
    }

    /// The presenter maps its buffers over the ring the reader has: a
    /// duplicate of the memory file's descriptor (the backend may retire
    /// and close its own any time; the duplicate keeps the file).
    fn tell_presenter_ring(&self) {
        // GPUI's image copies each frame as it comes: no ring to map.
        #[cfg(target_os = "linux")]
        if let Some(crate::CpuPresenterClient::Child(presenter)) = &self.sinks.presenter {
            let mapping = self
                .current_ring
                .as_ref()
                .and_then(|(fd, info)| match fd.try_clone() {
                    Ok(fd) => Some(crate::linux::RingMapping { fd, info: *info }),
                    Err(error) => {
                        self.logger.log(
                            Level::Error,
                            &format!(
                                "[preview] the ring's descriptor could not be duplicated for the presenter: {error}"
                            ),
                        );
                        None
                    }
                });
            let control = Arc::downgrade(&self.control);
            presenter.wake_on_release(Arc::new(move || {
                if let Some(control) = control.upgrade() {
                    control.update(|orders| orders.kick = true);
                }
            }));
            presenter.set_ring(mapping);
        }
    }

    /// Waits for a ring order newer than `seen`; `None` on stop.
    fn next_order(&self, seen: u64) -> Option<RingOrder> {
        let mut orders = self
            .control
            .changed
            .wait_while(self.control.orders(), |orders| {
                !orders.stop && orders.ring.order == seen
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (!orders.stop).then(|| {
            let order = orders.ring.clone();
            orders.ring.detach_picture = false;
            order
        })
    }

    /// Let the backend publish a ring before asking again. A new ring order
    /// supersedes the retry immediately.
    fn retry_reopen(&self, seen: u64) {
        let (orders, _) = self
            .control
            .changed
            .wait_timeout_while(self.control.orders(), REOPEN_SPACING, |orders| {
                !orders.stop && orders.ring.order == seen
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !orders.stop && orders.ring.order == seen {
            let _ = self.requests.send(CpuRequest::Reopen);
        }
    }

    fn run(mut self) {
        let mut seen = 0_u64;
        // The generation that last retired: a handover of it again is the
        // backend not having moved on yet.
        let mut retired: Option<u64> = None;
        self.refresh_sinks();
        while let Some(RingOrder {
            handle,
            retain_picture,
            detach_picture,
            order,
        }) = self.next_order(seen)
        {
            seen = order;
            if detach_picture || handle.is_none() {
                self.set_current_ring(None, retain_picture && !detach_picture);
            }
            let Some(ring) = handle else {
                // No ring yet (the backend waits for its first frame with
                // pixels): ask again shortly.
                self.note_ring(false, 0);
                self.retry_reopen(seen);
                continue;
            };
            if stale_handover(retired, ring.generation) {
                // The status had not moved past the retired ring: ask again
                // after a moment.
                self.retry_reopen(seen);
                continue;
            }
            let handle = RingHandle {
                // An unknown kind is refused by the platform's open below,
                // by name.
                kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap_or("unknown"),
                name: ring.handle.clone(),
                bytes: ring.bytes,
            };
            let reader = match RingReader::open(&handle) {
                Ok(reader) => Arc::new(reader),
                Err(error) => {
                    self.logger.log(
                        Level::Error,
                        &format!(
                            "[preview] the CPU preview ring (generation {}) could not be mapped: {error}",
                            ring.generation
                        ),
                    );
                    if let Ok(mut t) = self.telemetry.lock() {
                        t.last_error = Some(format!("CPU preview ring: {error}"));
                    }
                    self.note_ring(false, 0);
                    self.set_current_ring(None, false);
                    self.retry_reopen(seen);
                    continue;
                }
            };
            self.logger.log(
                Level::Info,
                &format!(
                    "[preview] CPU preview ring generation {} mapped: {}x{} bgra8, {} slots, {} bytes ({})",
                    ring.generation,
                    ring.width,
                    ring.height,
                    ring.slot_count,
                    ring.bytes,
                    ring.handle_kind
                ),
            );
            self.note_ring(true, ring.generation);
            self.set_current_ring(Some(&reader), false);
            #[cfg(target_os = "linux")]
            {
                self.control.orders().presenting = Some(reader.clone());
            }
            let exit = self.present_from(&reader, seen);
            #[cfg(target_os = "linux")]
            {
                self.control.orders().presenting = None;
            }
            self.note_ring(false, ring.generation);
            if exit == PresentExit::Retired {
                self.set_current_ring(None, false);
            }
            if exit == PresentExit::Stopped || self.stopped() {
                break;
            }
            let (stale, reopen) = after_present(exit, ring.generation);
            retired = stale;
            if reopen {
                let _ = self.requests.send(CpuRequest::Reopen);
            }
        }
        self.set_current_ring(None, false);
    }

    /// The ring the presenter builds its buffers over follows the one the
    /// reader has (a duplicate of the descriptor; nothing on Windows).
    #[cfg(target_os = "linux")]
    fn set_current_ring(&mut self, reader: Option<&RingReader>, retain_picture: bool) {
        self.current_ring = reader.and_then(|reader| match reader.fd().try_clone_to_owned() {
            Ok(fd) => Some((fd, *reader.info())),
            Err(error) => {
                self.logger.log(
                    Level::Error,
                    &format!("[preview] the ring's descriptor could not be duplicated: {error}"),
                );
                None
            }
        });
        if retain_picture {
            if let Some(crate::CpuPresenterClient::Child(presenter)) = &self.sinks.presenter {
                presenter.rest_ring();
            }
        } else {
            self.tell_presenter_ring();
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn set_current_ring(&mut self, _reader: Option<&RingReader>, _retain_picture: bool) {}

    fn note_ring(&self, open: bool, generation: u64) {
        if let Ok(mut t) = self.telemetry.lock() {
            t.cpu_ring_open = open;
            t.cpu_ring_generation = generation;
            if !open {
                t.cpu_last_source_sequence = None;
                t.cpu_ring_frame = None;
                t.cpu_source_live = None;
                t.presented_scene_revision = None;
            }
            // The frame target the contracts ask for: the ring, here.
            t.metal_target_present = open;
        }
    }

    /// Presents frames from `reader` until it retires, a new order arrives
    /// or the stop, and says which.
    fn present_from(&mut self, reader: &Arc<RingReader>, order: u64) -> PresentExit {
        let mut last_id = 0_u64;
        let mut last_shown_id = None;
        loop {
            if self.stopped() {
                return PresentExit::Stopped;
            }
            if self.control.orders().ring.order != order {
                return PresentExit::NewOrder;
            }
            self.refresh_sinks();
            match self.control.wait_for_frame(
                reader,
                last_id,
                order,
                self.sinks_order,
                !self.sinks.is_empty(),
                FRAME_WAIT_MODE,
            ) {
                Wait::Retired => return PresentExit::Retired,
                Wait::Timeout => continue,
                Wait::NewFrame(_) => {}
            }
            let Some(leased) = reader.lease_latest() else {
                continue;
            };
            let leased_id = leased.frame_id;
            if last_id > 0
                && leased_id > last_id + 1
                && let Ok(mut t) = self.telemetry.lock()
            {
                t.skipped += leased_id - last_id - 1;
            }
            let (width, height, stride) = (leased.width(), leased.height(), leased.stride());
            let captured_at_micros = leased.captured_at_micros;
            let source_sequence = leased.source_sequence;
            let scene_revision = leased.scene_revision;
            let source_live = leased.source_live;
            let held_total_ms = leased.held_total_ms;
            // S4.2c: the presenter first (it only needs the slot's index and
            // answers when the server has read it), then the upload.
            // B1: GPUI's image presenter (Windows', and Linux's without a
            // child, P143) copies the slot here, on this thread, and answers
            // at once.
            #[cfg(target_os = "linux")]
            let (native, image) = match self.sinks.presenter.as_ref() {
                Some(crate::CpuPresenterClient::Child(presenter)) => {
                    (Some(presenter.present(leased.slot(), leased_id)), None)
                }
                Some(crate::CpuPresenterClient::Image(presenter)) => (
                    None,
                    Some(presenter.present(leased.pixels(), width, height, stride, leased_id)),
                ),
                None => (None, None),
            };
            #[cfg(not(target_os = "linux"))]
            let image = self.sinks.presenter.as_ref().map(|presenter| {
                presenter.present(leased.pixels(), width, height, stride, leased_id)
            });
            let mut shown = false;
            // The presenter took the frame but drew nothing (hidden).
            let mut held = false;
            let mut commit_at: Option<Instant> = None;
            if let Some(sink) = self.sinks.texture.clone() {
                let texture = self.texture_for(&sink, width, height);
                let uploaded_at = Instant::now();
                sink.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    leased.pixels(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(stride),
                        rows_per_image: Some(height),
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                let (bound, bound_rx) = oneshot::channel();
                (sink.deliver)(TextureFrame {
                    frame_id: leased_id,
                    iosurface_id: 0,
                    width,
                    height,
                    texture,
                    bound,
                });
                // The timeout is built inside the runtime's context (a timer
                // needs the reactor), on this thread.
                let bound_at = self
                    .runtime
                    .block_on(async { tokio::time::timeout(BIND_DEADLINE, bound_rx).await });
                match bound_at {
                    Ok(Ok(at)) => {
                        shown = true;
                        commit_at = Some(at);
                        if let Ok(mut t) = self.telemetry.lock() {
                            t.texture_frames += 1;
                            t.cpu_upload_to_bind_ms =
                                at.saturating_duration_since(uploaded_at).as_secs_f64() * 1000.0;
                        }
                    }
                    Ok(Err(_)) | Err(_) => {
                        if let Ok(mut t) = self.telemetry.lock() {
                            t.dropped += 1;
                            t.last_error = Some(format!(
                                "the UI did not bind frame {leased_id} within {BIND_DEADLINE:?}"
                            ));
                        }
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if let Some(native) = native {
                match self.await_native(&native, leased_id) {
                    NativeAnswer::Report(report) => match self.note_report(report, leased_id) {
                        Answer::Shown(at) => {
                            shown = true;
                            commit_at = commit_at.or(Some(at));
                        }
                        Answer::Held => held = true,
                        Answer::Lost => {}
                    },
                    NativeAnswer::Gone => {
                        if let Ok(mut t) = self.telemetry.lock() {
                            t.dropped += 1;
                            t.last_error = Some(format!(
                                "the presenter ended before it answered for frame {leased_id}"
                            ));
                        }
                    }
                    NativeAnswer::Stopped => {
                        // The display server may still read the slot: the
                        // lease stays in the ring's header (the writer keeps
                        // off that slot) instead of going back with the
                        // guard. Only the stop gets here.
                        std::mem::forget(leased);
                        return PresentExit::Stopped;
                    }
                }
            }
            if let Some(report) = image {
                match self.note_report(report, leased_id) {
                    Answer::Shown(at) => {
                        shown = true;
                        commit_at = commit_at.or(Some(at));
                    }
                    Answer::Held => held = true,
                    Answer::Lost => {}
                }
            }
            // The upload's staging copy is done and the presenter no longer
            // reads the slot: it goes back to the writer.
            drop(leased);
            // The host's words cover the picture: the frame the presenter
            // holds is still the watchdog's evidence that the feed is
            // healthy, though nothing reached the screen.
            if !shown
                && held
                && let Ok(mut t) = self.telemetry.lock()
                && t.covered
            {
                t.note_covered_frame(source_sequence, source_live);
                t.cpu_ring_frame = Some(CpuRingFrame {
                    ring: Arc::downgrade(reader),
                    frame_id: leased_id,
                });
            }
            let mut scene_proof: Option<(u64, f64)> = None;
            if shown && let Ok(mut t) = self.telemetry.lock() {
                let aged_at = Instant::now();
                let age_ms = videorc_preview_ring::now_micros().saturating_sub(captured_at_micros)
                    as f64
                    / 1000.0;
                t.note_cpu_frame(
                    source_sequence,
                    scene_revision,
                    source_live,
                    last_shown_id != Some(leased_id),
                );
                last_shown_id = Some(leased_id);
                t.cpu_ring_frame = Some(CpuRingFrame {
                    ring: Arc::downgrade(reader),
                    frame_id: leased_id,
                });
                t.frame_width = width;
                t.frame_height = height;
                let committed_at = commit_at.unwrap_or_else(Instant::now);
                t.note_picture(committed_at, source_sequence, held_total_ms);
                t.note_latency(aged_at, age_ms);
                // Only a frame with live (or unreported) sources can prove
                // the layout reached the screen.
                if source_live != Some(false)
                    && let Some(revision) = scene_revision
                    && let Some(commit) = t.last_scene_commit.as_mut()
                    && commit.on_screen_at.is_none()
                    && revision >= commit.revision
                {
                    commit.on_screen_at = Some(committed_at);
                    if let Some(ms) = commit.latency_ms() {
                        scene_proof = Some((commit.revision, ms));
                    }
                }
            }
            if let Some((revision, ms)) = scene_proof {
                self.logger.log(
                    Level::Info,
                    &format!(
                        "[preview] scene revision {revision} on screen {ms:.0} ms after its commit"
                    ),
                );
            }
            last_id = leased_id;
        }
    }

    /// Counts a presenter's answer for one frame.
    fn note_report(&self, report: PresentReport, frame_id: u64) -> Answer {
        match (report.committed_at, report.error) {
            (Some(at), None) if report.shown => {
                if let Ok(mut t) = self.telemetry.lock() {
                    t.layer_presented += 1;
                    t.layer_delivered += 1;
                    t.cpu_present_to_release_ms =
                        report.released.then(|| at.elapsed().as_secs_f64() * 1000.0);
                }
                Answer::Shown(at)
            }
            // Hidden or unplaced: acknowledged, not drawn. Neither a present
            // nor a drop; a frame the texture route bound still counts. The
            // presenter holds it, so showing the presenter now shows this
            // frame.
            (Some(_), None) => {
                if let Ok(mut t) = self.telemetry.lock() {
                    t.layer_delivered += 1;
                }
                Answer::Held
            }
            (_, error) => {
                if let Ok(mut t) = self.telemetry.lock() {
                    t.dropped += 1;
                    t.last_error = Some(error.unwrap_or_else(|| {
                        format!("the presenter showed nothing for frame {frame_id}")
                    }));
                }
                Answer::Lost
            }
        }
    }

    /// The presenter's answer for one frame, however late: only the answer
    /// (or the presenter's thread ending, which takes its child down) says
    /// the slot is no longer read. The stop ends the wait.
    #[cfg(target_os = "linux")]
    fn await_native(
        &self,
        native: &std::sync::mpsc::Receiver<crate::linux::PresentReport>,
        frame_id: u64,
    ) -> NativeAnswer {
        let mut wait = PRESENT_DEADLINE;
        let mut late = false;
        loop {
            match native.recv_timeout(wait) {
                Ok(report) => return NativeAnswer::Report(report),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return NativeAnswer::Gone,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if self.stopped() {
                        return NativeAnswer::Stopped;
                    }
                    if !late {
                        late = true;
                        self.logger.log(
                            Level::Warn,
                            &format!(
                                "[preview] the presenter has not answered for frame {frame_id} within {PRESENT_DEADLINE:?}; the slot stays leased until it does"
                            ),
                        );
                    }
                    wait = FRAME_WAIT;
                }
            }
        }
    }

    /// The next texture of the pool, rebuilt for a new size.
    fn texture_for(&mut self, sink: &TextureSink, width: u32, height: u32) -> wgpu::Texture {
        if self.texture_size != (width, height) || self.textures.len() != TEXTURE_POOL {
            self.textures = (0..TEXTURE_POOL)
                .map(|index| {
                    sink.device.create_texture(&wgpu::TextureDescriptor {
                        label: Some(match index {
                            0 => "videorc-cpu-preview-0",
                            1 => "videorc-cpu-preview-1",
                            _ => "videorc-cpu-preview-2",
                        }),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Bgra8Unorm,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_DST
                            | wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    })
                })
                .collect();
            self.texture_size = (width, height);
            self.next_texture = 0;
        }
        let texture = self.textures[self.next_texture].clone();
        self.next_texture = (self.next_texture + 1) % TEXTURE_POOL;
        texture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B1 (route (d)): a real ring (posix-shm on macOS, a file mapping on
    /// Windows, a memfd on Linux, whose Preview takes this route when the
    /// window system takes no child, P143) read into the GPUI image
    /// presenter: a shown slot gets each frame whole and counts it presented;
    /// a hidden slot's frame is acknowledged, not presented, and kept until
    /// the slot shows again.
    #[test]
    fn the_image_presenter_gets_each_ring_frame_and_a_hidden_slot_keeps_its_last() {
        use videorc_preview_ring::RingWriter;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let mut writer = RingWriter::create(7, 64, 36, 3).expect("ring");
        let (info, handle) = (*writer.info(), writer.handle().clone());
        let ring = PreviewCpuRing {
            handle_kind: handle.kind.to_string(),
            handle: handle.name.clone(),
            bytes: handle.bytes,
            pid: std::process::id(),
            generation: info.generation,
            slot_count: info.slot_count,
            width: info.width,
            height: info.height,
            stride: info.stride,
            pixel_format: "bgra8".to_string(),
            header_bytes: info.header_bytes,
            slot_offset: info.slot_offset,
            slot_bytes: info.slot_bytes,
        };
        let mut presenter = crate::gpui_image::Presenter::start();
        presenter.set_placement(crate::LayerRect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 36.0,
        });
        presenter.set_hidden(false);
        let telemetry = Arc::new(Mutex::new(Telemetry::default()));
        let (requests, _requests_rx) = mpsc::unbounded_channel();
        #[cfg(target_os = "linux")]
        let client = crate::CpuPresenterClient::Image(presenter.client());
        #[cfg(not(target_os = "linux"))]
        let client = presenter.client();
        let source = CpuFrameSource::start(
            CpuSinks {
                texture: None,
                presenter: Some(client),
            },
            telemetry.clone(),
            Logger::new(None, false),
            requests,
            runtime.handle().clone(),
        )
        .expect("reader");
        source.set_ring(Some(ring));
        let publish = |writer: &mut RingWriter, value: u8, sequence: u64| {
            let mut slot = writer.begin().expect("a free slot");
            slot.pixels_mut().fill(value);
            slot.publish(sequence, 0)
        };
        let counts = || {
            let t = telemetry.lock().unwrap();
            (t.presented, t.layer_delivered)
        };
        let until = |what: &str, holds: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !holds() {
                assert!(Instant::now() < deadline, "timed out: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        // Shown: the frame arrives whole and tight, and counts as presented.
        publish(&mut writer, 0x11, 1);
        let frame = {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(frame) = presenter.take_latest() {
                    break frame;
                }
                assert!(Instant::now() < deadline, "no frame reached the mailbox");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let shown = frame.frame_id;
        assert_eq!((frame.width, frame.height), (64, 36));
        assert_eq!(frame.pixels.len(), 64 * 36 * 4);
        assert!(frame.pixels.iter().all(|&byte| byte == 0x11));
        let (presented, _) = counts();
        assert!(presented >= 1, "a shown slot's frame counts as presented");

        // Hidden: acknowledged (the lease goes back), not presented, kept.
        presenter.set_hidden(true);
        let (presented_before, delivered_before) = counts();
        publish(&mut writer, 0x22, 2);
        until("the hidden frame acknowledged", &|| {
            counts().1 > delivered_before
        });
        assert_eq!(
            counts().0,
            presented_before,
            "a hidden slot presents nothing"
        );
        presenter.set_hidden(false);
        let kept = presenter
            .take_latest()
            .expect("the hidden slot's frame is kept");
        assert!(kept.pixels.iter().all(|&byte| byte == 0x22));
        assert_ne!(kept.frame_id, shown);
        source.stop();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kick_interrupts_the_frame_wait_and_replays_an_idle_ring() {
        use videorc_preview_ring::RingWriter;

        let mut writer = RingWriter::create(77, 2, 2, 4).expect("ring");
        let frame_id = writer.begin().unwrap().publish(1, 0);
        let reader = Arc::new(RingReader::open(writer.handle()).unwrap());
        let control = Arc::new(Control::default());
        control.orders().presenting = Some(reader.clone());
        let reader_control = control.clone();
        let (waiting, ready) = std::sync::mpsc::channel();
        let (answer, replayed) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut waiting = Some(waiting);
            // A 5 s sleep ensures this fails if the kick only sets the flag
            // without ending it. Signaling from the hook while holding
            // `orders` guarantees `kick()` runs only once the lock is free:
            // before the sleep it finds the word changed, after it a wake.
            let result = reader_control.wait_for_frame_with_hook(
                &reader,
                frame_id,
                0,
                0,
                true,
                FrameWait::RingInterrupt(Duration::from_secs(5)),
                || {
                    if let Some(tx) = waiting.take() {
                        let _ = tx.send(());
                    }
                },
            );
            answer.send(result).unwrap();
        });
        let source = CpuFrameSource {
            control,
            thread: Some(thread),
        };
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        source.kick();
        assert_eq!(
            replayed.recv_timeout(Duration::from_millis(500)).unwrap(),
            Wait::NewFrame(frame_id)
        );
    }

    /// Plan 280: an idle ring wakes the Linux reader only when its sleep runs
    /// out, and a frame published meanwhile ends that sleep at once.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_idle_ring_sleeps_until_a_frame_is_published() {
        use videorc_preview_ring::RingWriter;

        let mut writer = RingWriter::create(76, 2, 2, 4).expect("ring");
        let first = writer.begin().unwrap().publish(1, 0);
        let reader = RingReader::open(writer.handle()).unwrap();
        let (looked, looks) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            Control::default().wait_for_frame_with_hook(
                &reader,
                first,
                0,
                0,
                true,
                FrameWait::RingInterrupt(Duration::from_secs(5)),
                || {
                    let _ = looked.send(());
                },
            )
        });
        looks.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            looks.recv_timeout(Duration::from_millis(300)).is_err(),
            "the reader looked again with nothing to see"
        );
        let started = Instant::now();
        let next = writer.begin().unwrap().publish(2, 0);
        assert_eq!(waiting.join().unwrap(), Wait::NewFrame(next));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// Runs one `RingWake` frame wait on its own thread, after a first frame
    /// was published and seen; `on_wait` runs once the thread is about to
    /// sleep. Returns what the wait ended with, the first frame's id, and how
    /// long the wait took after `on_wait` started.
    fn ring_wake_wait(
        generation: u64,
        ring_timeout: Duration,
        on_wait: impl FnOnce(&mut videorc_preview_ring::RingWriter, &CpuFrameSource),
    ) -> (Wait, u64, Duration) {
        use videorc_preview_ring::RingWriter;

        // Each test its own generation: the macOS ring is named by pid and
        // generation, so tests running side by side must not share one.
        let mut writer = RingWriter::create(generation, 2, 2, 4).expect("ring");
        let first = writer.begin().unwrap().publish(1, 0);
        let handle = writer.handle().clone();
        let control = Arc::new(Control::default());
        let reader_control = control.clone();
        let (waiting, ready) = std::sync::mpsc::channel();
        let (answer, result) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let reader = RingReader::open(&handle).unwrap();
            let mut waiting = Some(waiting);
            let wait = reader_control.wait_for_frame_with_hook(
                &reader,
                first,
                0,
                0,
                true,
                FrameWait::RingWake(ring_timeout),
                || {
                    if let Some(tx) = waiting.take() {
                        let _ = tx.send(());
                    }
                },
            );
            answer.send(wait).unwrap();
        });
        let source = CpuFrameSource {
            control,
            thread: Some(thread),
        };
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        let started = Instant::now();
        on_wait(&mut writer, &source);
        let wait = result.recv_timeout(Duration::from_secs(10)).unwrap();
        (wait, first, started.elapsed())
    }

    #[test]
    fn the_ring_wake_picks_up_a_published_frame_at_once() {
        // A 5 s ring sleep: only the ring's own wake can end it in time.
        let (wait, first, took) = ring_wake_wait(78, Duration::from_secs(5), |writer, _| {
            writer.begin().unwrap().publish(2, 0);
        });
        assert!(matches!(wait, Wait::NewFrame(id) if id > first), "{wait:?}");
        assert!(took < Duration::from_secs(1), "took {took:?}");
    }

    #[test]
    fn the_ring_wake_replays_on_a_kick_within_one_ring_sleep() {
        // No frame is published: the kick is read when the ring sleep ends.
        let (wait, first, took) = ring_wake_wait(79, Duration::from_millis(50), |_, source| {
            source.kick();
        });
        assert_eq!(wait, Wait::NewFrame(first));
        assert!(took < Duration::from_secs(1), "took {took:?}");
    }

    #[test]
    fn a_ring_handed_over_again_while_it_shows_is_mapped_again() {
        // ogre, 2026-11-25: a closed Preview opened and the session handed
        // the same ring (generation 6) over again. That is no retirement:
        // nothing is stale, and nothing is asked of the session.
        let (retired, reopen) = after_present(PresentExit::NewOrder, 6);
        assert_eq!(retired, None);
        assert!(!reopen);
        assert!(!stale_handover(retired, 6));
    }

    #[test]
    fn a_retired_ring_handed_back_is_stale_until_the_status_moves_on() {
        let (retired, reopen) = after_present(PresentExit::Retired, 6);
        assert!(reopen);
        assert!(stale_handover(retired, 6));
        assert!(!stale_handover(retired, 7));
    }

    #[test]
    fn the_stop_asks_for_nothing() {
        assert_eq!(after_present(PresentExit::Stopped, 3), (None, false));
        assert!(!stale_handover(None, 1));
    }
}

//! Plan 260 S1.7 (ported from plan 220 S4.1d): the backend writes the
//! CPU preview ring, the program as whole BGRA frames over shared memory.
//!
//! This is preview route (d): the app maps one `videorc-preview-ring` and
//! draws the newest frame (`videorc-preview`'s `cpu_frames.rs` is the
//! reader). It is the backend half S0.2c measures on Windows, and the
//! producer the Linux and macOS readers open.
//!
//! - **Which frames.** The program frame the Preview would show
//!   (`presented_frame_store`: the hold, the program leg, the backstop, the
//!   primary). Where the compositor composes on the CPU (Linux; Windows
//!   without the D3D11 path) the frame is I420 and is converted here. On
//!   macOS the Metal compositor's target is BGRA already and is copied
//!   straight into the slot. A Windows session on the D3D11 media path keeps
//!   its frames on the GPU (`D3d11Bgra8`/`D3d11Nv12`): the ring counts them
//!   as frames without pixels; routes (a) and (b) serve that session.
//! - **Pixels on demand.** The metadata-only preview (no GPU compositor)
//!   composes nothing while nobody reads; an open ring holds the
//!   compositor's [`DisplayDemand`] so every tick it publishes has pixels,
//!   and releases it on close. The ring only shows frames, so unlike Videorc
//!   Camera's `PixelDemand` it lets the compositor hold an unchanged picture
//!   (plan 272); this thread's own checks then find nothing new to write.
//!   While Clips, a recording or a stream needs every frame, this thread
//!   leaves out the pictures the app already has (`preview_cpu_unchanged.rs`).
//! - **Off the compositor's tick.** The tick only notifies; this module's
//!   thread re-picks the store, writes the newest frame into a free slot and
//!   publishes it, latest wins. A slow reader or a slow conversion costs the
//!   recording nothing: the tick never waits on this thread, and the frame
//!   handle it holds is the store's own retained `Arc`.
//! - **The contracts the reader expects.** The reader leases the frame it
//!   draws (`reader_lease`); the writer never touches that slot or the
//!   latest one. A new frame size is a new ring with the next `generation`;
//!   the old one is retired (its reader wakes and asks again) and its memory
//!   stays open for [`RETIRED_GRACE`]. The first frame with pixels creates
//!   the first ring; until then the status says the ring is waiting for one,
//!   which is what the reader's first-frame contract reads.
//! - **Socket-owned.** `preview.cpu.open` and `preview.cpu.close` run inside
//!   the admin socket's loop like the frame leases and the Windows
//!   hand-over, so a client that goes away takes the ring with it;
//!   `preview.cpu.status` is a plain observation.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rayon::prelude::*;
#[cfg(not(target_os = "linux"))]
use videorc_preview_ring::DEFAULT_SLOTS;
use videorc_preview_ring::RingWriter;
use videorc_protocol::{PreviewCpuRing, PreviewCpuRingStatus};

use crate::backend_authority::BackendRole;
use crate::compositor::{CompositorFrameStore, CompositorPixelFormat, HeldTotal};
use crate::preview_cpu_readback::{CpuPreviewReadback, ReadbackDemand, ReadbackFrame};
use crate::preview_cpu_unchanged::{Picture, UnchangedPictures};
use crate::protocol::{ClientCommand, ServerResponse};
use crate::state::AppState;

/// How long the writer sleeps without a tick before looking again (a
/// compositor can stop without sending another tick).
const IDLE_WAIT: Duration = Duration::from_millis(250);

fn trial_gap(name: &str, ms: u64) {
    if std::env::var("TRIAL_GAP").as_deref() == Ok(name) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// Plan 272: the Preview's CPU ring asks the compositor for pixels to show.
///
/// One word, so a reader sees both halves of one moment: the low 32 bits
/// count the open rings, the high 32 bits every open there ever was.
#[derive(Debug, Clone, Default)]
pub(crate) struct DisplayDemand(Arc<AtomicU64>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DisplayDemandView {
    pub demanded: bool,
    /// Changes with every open, so a close and an open between two ticks
    /// still read as a new reader.
    pub opens: u32,
}

const ONE_OPEN: u64 = 1 << 32;

impl DisplayDemand {
    pub(crate) fn hold(&self) -> DisplayDemandGuard {
        self.0.fetch_add(ONE_OPEN + 1, Ordering::AcqRel);
        DisplayDemandGuard(self.0.clone())
    }

    pub(crate) fn view(&self) -> DisplayDemandView {
        let packed = self.0.load(Ordering::Acquire);
        DisplayDemandView {
            demanded: packed as u32 > 0,
            opens: (packed >> 32) as u32,
        }
    }
}

#[derive(Debug)]
pub(crate) struct DisplayDemandGuard(Arc<AtomicU64>);

impl Drop for DisplayDemandGuard {
    fn drop(&mut self) {
        let previous = self.0.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous as u32 > 0, "display demand underflow");
    }
}

/// Which store the writer reads each tick (the virtual camera's picker).
pub type StorePicker = Box<dyn FnMut() -> Option<CompositorFrameStore> + Send>;

/// The scene revision a program frame (by its sequence) was drawn from, read
/// from the compositor's frame evidence; `None` when it is not known (a
/// playback ring, an evidence entry already dropped, a busy compositor).
pub type SceneOfFrame = Box<dyn FnMut(u64) -> Option<u64> + Send>;

/// Counters the status reads; the thread writes them.
#[derive(Debug, Default)]
struct Counters {
    rings_created: AtomicU64,
    frames_written: AtomicU64,
    frames_idle: AtomicU64,
    frames_without_pixels: AtomicU64,
    frames_skipped: AtomicU64,
    convert_us_last: AtomicU64,
    convert_us_max: AtomicU64,
    last_source_sequence: AtomicU64,
}

/// The thread's shared state: the stop flag, the tick's wake and the ring
/// the app should map now.
struct Shared {
    stop: AtomicBool,
    target_size: Arc<AtomicU64>,
    viewport_scaling: bool,
    tick: SyncSender<()>,
    ticks: StdMutex<Receiver<()>>,
    ring: StdMutex<Option<PreviewCpuRing>>,
    counters: Counters,
}

impl Default for Shared {
    fn default() -> Self {
        let (tick, ticks) = sync_channel(1);
        Self {
            stop: AtomicBool::default(),
            target_size: Arc::default(),
            viewport_scaling: false,
            tick,
            ticks: StdMutex::new(ticks),
            ring: StdMutex::default(),
            counters: Counters::default(),
        }
    }
}

impl Shared {
    fn wake(&self) {
        // One queued tick is enough: the writer always picks the latest frame.
        // The compositor never needs the receiver's lock.
        let _ = self.tick.try_send(());
    }

    /// Waits for a tick, the stop, or the next scheduled check.
    fn wait_tick(&self, timeout: Duration) {
        if !self.stop.load(Ordering::Acquire) {
            let _ = self
                .ticks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .recv_timeout(timeout);
        }
    }
}

/// The running writer: its thread, stopped and joined on drop; the display
/// demand it holds goes with it.
struct Output {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// The compositor's display demand (the preview's ring); none for a ring
    /// whose frames come from elsewhere (the playback's, `playback_cpu_ring`).
    _demand: Option<DisplayDemandGuard>,
    /// The Preview's ring asks a Windows D3D11 session for its frames.
    _readback: Option<ReadbackDemand>,
    /// The writer's wake, held strongly here only (the read-back holds it
    /// weakly).
    _waker: Arc<dyn Fn() + Send + Sync>,
}

impl Drop for Output {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One per process, on `AppState`.
#[derive(Default)]
pub struct PreviewCpuRingService {
    output: StdMutex<Option<Output>>,
    // Shared with each writer so a viewport set before open survives a reopen.
    target_size: Arc<AtomicU64>,
    /// The socket that opened the ring (its `owner` tag); a second socket's
    /// open is refused as busy.
    owner: StdMutex<Option<u64>>,
}

impl std::fmt::Debug for PreviewCpuRingService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreviewCpuRingService")
            .field("open", &self.is_open())
            .finish()
    }
}

/// What `open` answered with, for the socket's own guard.
pub struct PreviewCpuRingOwner {
    service: Arc<PreviewCpuRingService>,
    owner: u64,
}

impl Drop for PreviewCpuRingOwner {
    fn drop(&mut self) {
        self.service.close_for(self.owner);
    }
}

impl PreviewCpuRingService {
    pub fn is_open(&self) -> bool {
        self.output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    /// Opens the ring for `owner` (a socket's tag): the writer thread starts
    /// and holds display demand. A second open by the same owner answers the
    /// current status; another owner's is refused.
    ///
    /// With `readback`, the ring also asks a Windows D3D11 session for its
    /// Preview read back (`preview_cpu_readback.rs`) and writes those frames
    /// while they are fresh: the CPU compositor is suspended for the session.
    pub(crate) fn open(
        self: &Arc<Self>,
        owner: u64,
        display_demand: DisplayDemand,
        picker: StorePicker,
        scene_of: SceneOfFrame,
        readback: Option<Arc<CpuPreviewReadback>>,
        held_total: HeldTotal,
    ) -> Result<(PreviewCpuRingStatus, PreviewCpuRingOwner), String> {
        self.open_with(
            owner,
            Some(display_demand),
            picker,
            Some(scene_of),
            readback,
            WriterOptions {
                viewport_scaling: default_viewport_scaling(cfg!(target_os = "linux")),
                unchanged: UnchangedPictures::for_preview(held_total),
            },
        )
    }

    /// [`Self::open`] for a ring whose frames come from a store something
    /// else fills (the playback's decoder): nothing is demanded of the
    /// compositor.
    pub fn open_without_demand(
        self: &Arc<Self>,
        owner: u64,
        picker: StorePicker,
    ) -> Result<(PreviewCpuRingStatus, PreviewCpuRingOwner), String> {
        self.open_with(owner, None, picker, None, None, WriterOptions::default())
    }

    fn open_with(
        self: &Arc<Self>,
        owner: u64,
        display_demand: Option<DisplayDemand>,
        picker: StorePicker,
        scene_of: Option<SceneOfFrame>,
        readback: Option<Arc<CpuPreviewReadback>>,
        options: WriterOptions,
    ) -> Result<(PreviewCpuRingStatus, PreviewCpuRingOwner), String> {
        {
            let mut current = self
                .owner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match *current {
                Some(existing) if existing != owner => {
                    return Err(
                        "another client holds the CPU preview ring; close it first".to_string()
                    );
                }
                Some(_) => {
                    return Ok((
                        self.status(),
                        PreviewCpuRingOwner {
                            service: self.clone(),
                            owner,
                        },
                    ));
                }
                None => *current = Some(owner),
            }
        }
        let shared = Arc::new(Shared {
            target_size: self.target_size.clone(),
            viewport_scaling: options.viewport_scaling,
            ..Shared::default()
        });
        let demand = display_demand.map(|demand| demand.hold());
        // The read-back's publish wakes this writer; the Output holds the
        // only strong reference, so a closed ring is never woken.
        let wake_shared = Arc::downgrade(&shared);
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(shared) = wake_shared.upgrade() {
                shared.wake();
            }
        });
        let readback_demand = readback
            .as_ref()
            .map(|readback| readback.hold(Arc::downgrade(&waker)));
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("videorc-preview-ring".to_string())
            .spawn(move || {
                Writer::new(thread_shared, picker, scene_of, readback, options).run();
            })
            .map_err(|error| {
                *self
                    .owner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                format!("the CPU preview ring's writer thread did not start: {error}")
            })?;
        *self
            .output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Output {
            shared: shared.clone(),
            thread: Some(thread),
            _demand: demand,
            _readback: readback_demand,
            _waker: waker,
        });
        // A viewport change during startup may have happened before Output was
        // visible to the setter. Make sure the writer checks the latest size.
        shared.wake();
        Ok((
            self.status(),
            PreviewCpuRingOwner {
                service: self.clone(),
                owner,
            },
        ))
    }

    /// Closes the ring if `owner` holds it (the socket's guard, or its
    /// explicit close).
    pub fn close_for(&self, owner: u64) -> bool {
        let mine = {
            let mut current = self
                .owner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *current == Some(owner) {
                *current = None;
                true
            } else {
                false
            }
        };
        if !mine {
            return false;
        }
        let output = self
            .output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        // Joins the thread outside the service lock.
        drop(output);
        true
    }

    /// The compositor's tick: wake the writer (never blocks).
    pub fn notify_frame(&self) {
        if let Ok(output) = self.output.try_lock()
            && let Some(output) = output.as_ref()
        {
            output.shared.wake();
        }
    }

    /// Fits CPU frames to the viewport in pixels on platforms that enable
    /// viewport-bounded ring scaling (Linux live preview). A zero side clears
    /// the target.
    pub fn set_target_size(&self, width: u32, height: u32) {
        let packed = if width == 0 || height == 0 {
            0
        } else {
            (u64::from(width) << 32) | u64::from(height)
        };
        if self.target_size.swap(packed, Ordering::Relaxed) != packed
            && let Some(output) = self
                .output
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
            && output.shared.viewport_scaling
        {
            output.shared.wake();
        }
    }

    /// Returns to the platform's default sizing for CPU frames.
    pub fn clear_target_size(&self) {
        self.set_target_size(0, 0);
    }

    pub fn status(&self) -> PreviewCpuRingStatus {
        let output = self
            .output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(output) = output.as_ref() else {
            return PreviewCpuRingStatus {
                open: false,
                message: Some(
                    "No CPU preview ring: no client has opened one (preview.cpu.open).".to_string(),
                ),
                ..PreviewCpuRingStatus::default()
            };
        };
        let counters = &output.shared.counters;
        let ring = output
            .shared
            .ring
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        // Hold a status without a ring until the writer has counted a frame.
        if ring.is_none() && std::env::var("TRIAL_GAP").as_deref() == Ok("status") {
            let until = std::time::Instant::now() + Duration::from_millis(600);
            while counters.frames_written.load(Ordering::Relaxed) == 0
                && std::time::Instant::now() < until
            {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let last_sequence = counters.last_source_sequence.load(Ordering::Relaxed);
        PreviewCpuRingStatus {
            open: true,
            message: ring.is_none().then(|| {
                "CPU preview ring open: waiting for the first program frame with pixels."
                    .to_string()
            }),
            ring,
            rings_created: counters.rings_created.load(Ordering::Relaxed),
            frames_written: counters.frames_written.load(Ordering::Relaxed),
            frames_idle: counters.frames_idle.load(Ordering::Relaxed),
            frames_without_pixels: counters.frames_without_pixels.load(Ordering::Relaxed),
            frames_skipped: counters.frames_skipped.load(Ordering::Relaxed),
            convert_ms_last: counters.convert_us_last.load(Ordering::Relaxed) as f64 / 1000.0,
            convert_ms_max: counters.convert_us_max.load(Ordering::Relaxed) as f64 / 1000.0,
            last_source_sequence: (last_sequence > 0).then_some(last_sequence),
        }
    }
}

/// `preview.cpu.open` from the socket loop: the demand and the picker come
/// from the compositor runtime.
pub async fn open(
    state: &AppState,
    owner: u64,
) -> Result<(PreviewCpuRingStatus, PreviewCpuRingOwner), String> {
    let display_demand = crate::compositor::display_demand(state).await;
    let held_total = crate::compositor::held_total(state).await;
    let compositor = state.compositor.clone();
    let picker: StorePicker = Box::new(move || {
        compositor.try_lock().ok().map(|compositor| {
            crate::compositor::preview_frame_lease::presented_frame_store(&compositor)
        })
    });
    let evidence_compositor = state.compositor.clone();
    let scene_of: SceneOfFrame = Box::new(move |sequence| {
        evidence_compositor
            .try_lock()
            .ok()
            .and_then(|compositor| compositor.scene_revision_of_frame(sequence))
    });
    state.preview_cpu_ring.open(
        owner,
        display_demand,
        picker,
        scene_of,
        Some(crate::preview_cpu_readback::readback().clone()),
        held_total,
    )
}

/// The compositor's tick, after a publish.
pub fn notify_frame(state: &AppState) {
    state.preview_cpu_ring.notify_frame();
}

/// A fresh owner tag for one socket (the ring's owner is the socket that
/// opened it; another socket's `preview.cpu.open` is refused as busy).
pub(crate) fn next_owner_tag() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// `preview.cpu.open` and `preview.cpu.close`, on the socket's own task (like
/// `preview_handover`): `None` for every other message. Main-process (admin)
/// credential only: the answer names shared memory another process maps.
pub(crate) async fn handle_preview_cpu_ring_control(
    state: &AppState,
    role: BackendRole,
    owner_tag: u64,
    owner: &mut Option<PreviewCpuRingOwner>,
    text: &str,
) -> Option<ServerResponse> {
    if !text.contains("preview.cpu.") {
        return None;
    }
    let command = serde_json::from_str::<ClientCommand>(text).ok()?;
    if !matches!(
        command.method.as_str(),
        "preview.cpu.open" | "preview.cpu.close"
    ) {
        return None;
    }
    if role != BackendRole::Admin {
        return Some(ServerResponse::error(
            command.id,
            "forbidden",
            "The CPU preview ring requires the main-process credential.",
        ));
    }
    Some(if command.method == "preview.cpu.open" {
        if owner.is_some() {
            // This socket holds the ring already: answer its status. (A new
            // guard here would drop the held one and close the ring.)
            return Some(ServerResponse::ok(
                command.id,
                state.preview_cpu_ring.status(),
            ));
        }
        match open(state, owner_tag).await {
            Ok((status, guard)) => {
                *owner = Some(guard);
                ServerResponse::ok(command.id, status)
            }
            Err(message) => {
                ServerResponse::error(command.id, "preview-cpu-ring-unavailable", message)
            }
        }
    } else {
        let closed = owner.take().is_some();
        ServerResponse::ok(command.id, closed)
    })
}

/// What sets one ring's writer apart; the default is a playback's.
#[derive(Default)]
struct WriterOptions {
    viewport_scaling: bool,
    unchanged: UnchangedPictures,
}

/// The writer thread's state.
struct Writer {
    shared: Arc<Shared>,
    picker: StorePicker,
    scene_of: Option<SceneOfFrame>,
    last_store: Option<CompositorFrameStore>,
    last_frame: Option<FramePublication>,
    viewport_scaling: bool,
    viewport_target: u64,
    last_viewport_change: Option<Instant>,
    resize_settle_at: Option<Instant>,
    sampling: Option<SamplingIndices>,
    ring: Option<RingWriter>,
    /// Plan 220 S4.2c: rings replaced by a newer size stay open (retired)
    /// for [`RETIRED_GRACE`], so a reader that opens the old handle a moment
    /// late still finds the file and reads "retired" instead of ENOENT (a
    /// slot moving between windows changes size several times in a second).
    retired: Vec<(Instant, RingWriter)>,
    generation: u64,
    /// A Windows D3D11 session's Preview, read back (the Preview's ring).
    readback: Option<Arc<CpuPreviewReadback>>,
    last_readback: Option<FramePublication>,
    /// The last picture written: the same one again is not (plan 272).
    unchanged: UnchangedPictures,
    /// `last_frame` was not written: it looks like the picture before it.
    last_frame_held: bool,
    #[cfg(test)]
    fail_replace: bool,
}

/// Retains the evidence of a held frame when it moves to a new ring.
#[derive(Clone, Copy)]
struct FramePublication {
    id: u64,
    ring_generation: Option<u64>,
    evidence: Option<FrameEvidence>,
}

#[derive(Clone, Copy)]
struct FrameEvidence {
    captured_at_micros: u64,
    scene_revision: Option<u64>,
}

fn captured_at_micros(captured_at: Instant) -> u64 {
    let age = captured_at.elapsed();
    videorc_preview_ring::now_micros().saturating_sub(age.as_micros() as u64)
}

fn unpack_target_size(packed: u64) -> Option<(u32, u32)> {
    (packed != 0).then_some(((packed >> 32) as u32, packed as u32))
}

/// Fits the source to the viewport and the preview's resolution limit.
fn preview_ring_target_dimensions(
    source_width: u32,
    source_height: u32,
    viewport_target: Option<(u32, u32)>,
    apply_default_cap: bool,
) -> (u32, u32) {
    let source = (source_width, source_height);
    if source_width == 0 || source_height == 0 {
        return source;
    }
    let (cap_width, cap_height) = if source_width >= source_height {
        (1280, 720)
    } else {
        (720, 1280)
    };
    let (max_width, max_height) = match viewport_target {
        Some((width, height)) if width > 0 && height > 0 => {
            (width.min(cap_width), height.min(cap_height))
        }
        _ if apply_default_cap && (source_width > cap_width || source_height > cap_height) => {
            (cap_width, cap_height)
        }
        _ => return source,
    };
    // A one-pixel viewport side uses the smallest even output when possible.
    let max_width = max_width.max(2).min(source_width);
    let max_height = max_height.max(2).min(source_height);
    let (numerator, denominator) = if u64::from(max_width) * u64::from(source_height)
        <= u64::from(max_height) * u64::from(source_width)
    {
        (u64::from(max_width), u64::from(source_width))
    } else {
        (u64::from(max_height), u64::from(source_height))
    };
    // Round to the nearest even dimension, bounded by the source and the box.
    let fit = |source: u32, limit: u32| {
        if source < 2 {
            return source;
        }
        let pairs = (u64::from(source) * numerator + denominator) / (2 * denominator);
        ((pairs * 2) as u32).clamp(2, limit & !1)
    };
    (fit(source_width, max_width), fit(source_height, max_height))
}

/// Linux zero-copy Wayland/X11 presenters pin the displayed + in-flight ring
/// slots until the display server releases them, so Linux allocates 4 slots
/// (displayed + in-flight + latest + writing) to guarantee 0 skipped frames.
#[cfg(target_os = "linux")]
const PREVIEW_RING_SLOTS: u32 = 4;
#[cfg(not(target_os = "linux"))]
const PREVIEW_RING_SLOTS: u32 = DEFAULT_SLOTS;

/// Viewport-bounded CPU ring scaling and the 720p default cap are Linux-only;
/// Windows and macOS keep full program / D3D11 read-back ring sizing without
/// nearest-neighbor downscaling or named-mapping churn during window resize.
const fn default_viewport_scaling(linux: bool) -> bool {
    linux
}

/// Persistent worker count for I420->BGRA conversion: Linux uses up to 6
/// threads; macOS and Windows keep the thermal cap of 4 from main.
fn default_preview_ring_convert_threads(cores: usize, linux: bool) -> usize {
    let cap = if linux { 6 } else { 4 };
    cores.clamp(1, cap)
}

/// Persistent worker pool for multi-band I420->BGRA conversion so frames never
/// spawn/join fresh OS threads (`std::thread::scope`) 60 times a second.
fn preview_ring_convert_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism()
            .map(|cores| cores.get())
            .unwrap_or(1);
        let threads = default_preview_ring_convert_threads(cores, cfg!(target_os = "linux"));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|index| format!("videorc-ring-cvt-{index}"))
            .build()
            .expect("build preview ring conversion thread pool")
    })
}

/// How long a replaced ring's memory file stays open after its retirement.
const RETIRED_GRACE: Duration = Duration::from_secs(3);

/// Apply the first resize immediately, then wait for a drag to settle so
/// a burst does not accumulate a new shared-memory file on every tick.
const RESIZE_COALESCE_INTERVAL: Duration = Duration::from_millis(150);

impl Writer {
    fn new(
        shared: Arc<Shared>,
        picker: StorePicker,
        scene_of: Option<SceneOfFrame>,
        readback: Option<Arc<CpuPreviewReadback>>,
        options: WriterOptions,
    ) -> Self {
        Self {
            shared,
            picker,
            scene_of,
            last_store: None,
            last_frame: None,
            viewport_scaling: options.viewport_scaling,
            viewport_target: 0,
            last_viewport_change: None,
            resize_settle_at: None,
            sampling: None,
            ring: None,
            retired: Vec::new(),
            generation: 0,
            readback,
            last_readback: None,
            last_frame_held: false,
            unchanged: options.unchanged,
            #[cfg(test)]
            fail_replace: false,
        }
    }

    /// While a Windows D3D11 session's read-back is fresh, it is the program:
    /// its newest frame is written in the compositor's place (the compositor
    /// is suspended for the session, and a stray frame of its own would
    /// flip the ring between two sizes). `false` when there is none and the
    /// compositor's frames are looked at instead.
    fn write_readback(&mut self, now: Instant) -> bool {
        let Some(frame) = self
            .readback
            .as_ref()
            .and_then(|readback| readback.newer_than(None))
        else {
            return false;
        };
        self.write_readback_frame(&frame, now);
        true
    }

    fn write_readback_frame(&mut self, frame: &Arc<ReadbackFrame>, now: Instant) {
        let readback_size = frame.ring_dimensions();
        let source_size = (frame.width, frame.height);
        let requested = if let Some(target) = unpack_target_size(self.viewport_target) {
            preview_ring_target_dimensions(frame.width, frame.height, Some(target), false)
        } else {
            readback_size
        };
        if !self.ensure_ring(requested, true) {
            return;
        }
        let Some(ring) = self.ring.as_mut() else {
            return;
        };
        let (width, height) = (ring.info().width, ring.info().height);
        let generation = ring.info().generation;
        if self
            .last_readback
            .is_some_and(|last| last.id == frame.id && last.ring_generation == Some(generation))
        {
            self.shared
                .counters
                .frames_idle
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let evidence = self
            .last_readback
            .filter(|last| last.id == frame.id)
            .and_then(|last| last.evidence)
            .unwrap_or_else(|| FrameEvidence {
                captured_at_micros: captured_at_micros(frame.captured_at),
                scene_revision: frame.scene_revision,
            });
        let picture = Picture::Readback(frame.clone());
        if self
            .unchanged
            .hold(&picture, generation, || evidence.scene_revision, now)
        {
            self.last_readback = Some(FramePublication {
                id: frame.id,
                ring_generation: Some(generation),
                evidence: Some(evidence),
            });
            self.shared
                .counters
                .frames_idle
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(mut slot) = ring.begin() else {
            self.shared
                .counters
                .frames_skipped
                .fetch_add(1, Ordering::Relaxed);
            return;
        };
        let started = Instant::now();
        let dest = slot.pixels_mut();
        let written = if (width, height) == readback_size {
            crate::preview_cpu_readback::write_ring_bgra(frame, dest)
        } else {
            let sampling =
                SamplingIndices::cached(&mut self.sampling, source_size, (width, height));
            bgra_to_bgra_scaled_into(sampling, &frame.bgra, dest)
        };
        if !written {
            self.shared
                .counters
                .frames_without_pixels
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let convert_us = started.elapsed().as_micros() as u64;
        if let Some(held_total_ms) = self.unchanged.held_total_ms() {
            slot.set_held_total_ms(held_total_ms);
        }
        slot.publish_with_evidence(
            frame.sequence,
            evidence.captured_at_micros,
            evidence.scene_revision,
            Some(frame.source_live),
        );
        self.unchanged
            .written(picture, generation, evidence.scene_revision, now);
        self.last_readback = Some(FramePublication {
            id: frame.id,
            ring_generation: Some(generation),
            evidence: Some(evidence),
        });
        let counters = &self.shared.counters;
        counters.frames_written.fetch_add(1, Ordering::Relaxed);
        trial_gap("stores", 40);
        counters
            .convert_us_last
            .store(convert_us, Ordering::Relaxed);
        counters
            .convert_us_max
            .fetch_max(convert_us, Ordering::Relaxed);
        counters
            .last_source_sequence
            .store(frame.sequence, Ordering::Relaxed);
    }

    fn run(mut self) {
        while !self.shared.stop.load(Ordering::Acquire) {
            let now = Instant::now();
            self.tick(now);
            // A deadline that passed was tried by this tick.
            let rewrite_at = self
                .unchanged
                .rewrite_at()
                .filter(|deadline| self.last_frame_held && *deadline > now);
            let timeout = self
                .resize_settle_at
                .into_iter()
                .chain(rewrite_at)
                .min()
                .map_or(IDLE_WAIT, |deadline| {
                    deadline.saturating_duration_since(Instant::now())
                });
            self.shared.wait_tick(timeout.min(IDLE_WAIT));
        }
        // The drop of the ring retires it, which wakes a waiting reader.
    }

    /// One look at the newest program frame.
    fn tick(&mut self, now: Instant) {
        self.retired
            .retain(|(retired_at, _)| retired_at.elapsed() < RETIRED_GRACE);
        if self.viewport_scaling {
            let viewport_target = self.shared.target_size.load(Ordering::Relaxed);
            if viewport_target != self.viewport_target {
                self.viewport_target = viewport_target;
                // The initial ring doesn't count as a resize. Every later change
                // during a burst extends the wait, even if it fits the old ring.
                if self.ring.is_some() {
                    self.resize_settle_at = self
                        .last_viewport_change
                        .filter(|last| now.duration_since(*last) < RESIZE_COALESCE_INTERVAL)
                        .map(|_| now + RESIZE_COALESCE_INTERVAL);
                    self.last_viewport_change = Some(now);
                }
            } else if self
                .resize_settle_at
                .is_some_and(|deadline| now >= deadline)
            {
                self.resize_settle_at = None;
            }
        }
        if self.write_readback(now) {
            return;
        }
        if let Some(store) = (self.picker)() {
            let changed = self
                .last_store
                .as_ref()
                .is_none_or(|last| !Arc::ptr_eq(last, &store));
            if changed {
                self.last_frame = None;
                self.last_store = Some(store);
            }
        }
        let Some(store) = self.last_store.as_ref() else {
            self.shared
                .counters
                .frames_idle
                .fetch_add(1, Ordering::Relaxed);
            return;
        };
        let latest = store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .latest();
        let Some(frame) = latest else {
            self.shared
                .counters
                .frames_idle
                .fetch_add(1, Ordering::Relaxed);
            return;
        };
        let source = FramePixels::of(&frame);
        // Metal targets provide a whole-frame copy. CPU frames can be sampled
        // directly at the viewport size.
        let can_scale = matches!(source, Some((FramePixels::CpuI420, _, _)));
        let previous = self.last_frame.filter(|last| last.id == frame.sequence);
        let Some((source, source_width, source_height)) = source else {
            let counter = if previous.is_some() {
                &self.shared.counters.frames_idle
            } else {
                &self.shared.counters.frames_without_pixels
            };
            self.last_frame = Some(FramePublication {
                id: frame.sequence,
                ring_generation: None,
                evidence: None,
            });
            counter.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let viewport_target = if can_scale {
            unpack_target_size(self.viewport_target)
        } else {
            None
        };
        let requested = preview_ring_target_dimensions(
            source_width,
            source_height,
            viewport_target,
            self.viewport_scaling,
        );
        if !self.ensure_ring(requested, can_scale) {
            return;
        }
        let Some(ring) = self.ring.as_mut() else {
            return;
        };
        let (width, height) = (ring.info().width, ring.info().height);
        let generation = ring.info().generation;
        // The compositor may have gone quiet on a picture that was held here:
        // the app then gets that one, so the two waits don't add up.
        let rewrite = previous.is_some()
            && self.last_frame_held
            && self
                .unchanged
                .rewrite_at()
                .is_some_and(|deadline| now >= deadline);
        if !rewrite && previous.is_some_and(|last| last.ring_generation == Some(generation)) {
            self.shared
                .counters
                .frames_idle
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let previous_evidence = previous.and_then(|last| last.evidence);
        let mut frame_captured_at = previous_evidence.map_or_else(
            || {
                captured_at_micros(
                    frame
                        .metadata
                        .content_current_at()
                        .unwrap_or(frame.captured_at),
                )
            },
            |evidence| evidence.captured_at_micros,
        );
        if rewrite && let Some(at) = self.unchanged.known_current_until(now) {
            frame_captured_at = frame_captured_at.max(captured_at_micros(at));
        }
        let captured_at_micros = frame_captured_at;
        let mut scene_asked = previous_evidence.is_some();
        let mut scene_revision = previous_evidence.and_then(|evidence| evidence.scene_revision);
        // Only a CPU frame's bytes can be compared here.
        let picture = can_scale.then(|| Picture::Compositor(frame.clone()));
        if let Some(picture) = picture.as_ref() {
            let scene_of = &mut self.scene_of;
            let held = self.unchanged.hold(
                picture,
                generation,
                || {
                    if !scene_asked {
                        scene_asked = true;
                        scene_revision = scene_of
                            .as_mut()
                            .and_then(|scene_of| scene_of(frame.sequence));
                    }
                    scene_revision
                },
                now,
            );
            if held {
                ring.note_held(frame.sequence);
                self.last_frame_held = true;
                self.last_frame = Some(FramePublication {
                    id: frame.sequence,
                    ring_generation: Some(generation),
                    evidence: Some(FrameEvidence {
                        captured_at_micros,
                        scene_revision,
                    }),
                });
                self.shared
                    .counters
                    .frames_idle
                    .fetch_add(1, Ordering::Relaxed);
                return;
            }
        }
        let Some(mut slot) = ring.begin() else {
            self.shared
                .counters
                .frames_skipped
                .fetch_add(1, Ordering::Relaxed);
            return;
        };
        let started = Instant::now();
        let dest = slot.pixels_mut();
        let written = if (width, height) == (source_width, source_height) {
            source.write_bgra(&frame, width, height, dest)
        } else {
            let sampling = SamplingIndices::cached(
                &mut self.sampling,
                (source_width, source_height),
                (width, height),
            );
            yuv420p_to_bgra_scaled_into(sampling, &frame.bytes, dest)
        };
        if !written {
            // The slot is dropped unpublished: the reader keeps the frame it
            // has, and the next tick tries again.
            self.shared
                .counters
                .frames_without_pixels
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let convert_us = started.elapsed().as_micros() as u64;
        if !scene_asked {
            scene_revision = self
                .scene_of
                .as_mut()
                .and_then(|scene_of| scene_of(frame.sequence));
        }
        // The same total, with what this writer has added since the draw.
        let held_total_ms = frame
            .metadata
            .held_total_ms()
            .max(self.unchanged.held_total_ms().unwrap_or(0));
        slot.set_held_total_ms(held_total_ms);
        slot.publish_with_scene(frame.sequence, captured_at_micros, scene_revision);
        self.last_frame_held = false;
        if let Some(picture) = picture {
            self.unchanged
                .written(picture, generation, scene_revision, now);
        }
        self.last_frame = Some(FramePublication {
            id: frame.sequence,
            ring_generation: Some(generation),
            evidence: Some(FrameEvidence {
                captured_at_micros,
                scene_revision,
            }),
        });
        let counters = &self.shared.counters;
        counters.frames_written.fetch_add(1, Ordering::Relaxed);
        trial_gap("stores", 40);
        counters
            .convert_us_last
            .store(convert_us, Ordering::Relaxed);
        counters
            .convert_us_max
            .fetch_max(convert_us, Ordering::Relaxed);
        counters
            .last_source_sequence
            .store(frame.sequence, Ordering::Relaxed);
    }

    /// Keep publishing at the active size while the viewport is changing, or
    /// when a scalable replacement allocation fails so the retained ring does
    /// not freeze while subsequent ticks retry replacement.
    fn ensure_ring(&mut self, (width, height): (u32, u32), can_scale: bool) -> bool {
        let keep_ring = self.ring.as_ref().is_some_and(|ring| {
            (ring.info().width, ring.info().height) == (width, height)
                || (can_scale && self.resize_settle_at.is_some())
        });
        keep_ring || self.replace_ring(width, height) || (can_scale && self.ring.is_some())
    }

    /// A new ring for a new frame size; the old one retires (its reader
    /// wakes and asks for the new handle).
    fn replace_ring(&mut self, width: u32, height: u32) -> bool {
        #[cfg(test)]
        if self.fail_replace {
            return false;
        }
        // Longer than one held status: `open` takes one of its own first.
        if self.generation == 0 {
            trial_gap("status", 650);
        }
        self.generation += 1;
        match RingWriter::create(self.generation, width, height, PREVIEW_RING_SLOTS) {
            Ok(ring) => {
                let info = *ring.info();
                let handle = ring.handle().clone();
                // The old ring retires now (its reader wakes and asks for
                // the new handle) and its file stays open for the grace.
                if let Some(old) = self.ring.replace(ring) {
                    old.retire();
                    self.retired.push((Instant::now(), old));
                }
                *self
                    .shared
                    .ring
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PreviewCpuRing {
                    handle_kind: handle.kind.to_string(),
                    handle: handle.name,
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
                });
                self.shared
                    .counters
                    .rings_created
                    .fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(error) => {
                // The reader can keep using the current handle while we retry.
                eprintln!("[preview-cpu-ring] no ring for {width}x{height}: {error}");
                false
            }
        }
    }
}

pub(crate) type CompositorFrame = crate::frame_store::FrameHandle<
    CompositorPixelFormat,
    crate::compositor::CompositorFrameExportHandle,
>;

/// Where a program frame's pixels are, and the size the ring takes.
#[derive(Clone, Copy)]
enum FramePixels {
    /// The CPU compositor's I420 bytes (Linux; Windows off the D3D11 path).
    CpuI420,
    /// The Metal compositor's BGRA target (macOS).
    #[cfg(target_os = "macos")]
    MetalTarget,
}

impl FramePixels {
    /// `None` for a frame with no pixels to give: the metadata-only tick
    /// before pixel demand reached it, or a GPU-only frame (D3D11).
    fn of(frame: &CompositorFrame) -> Option<(Self, u32, u32)> {
        match frame.pixel_format {
            CompositorPixelFormat::Yuv420p {
                export: crate::compositor::CompositorFrameExportKind::CpuYuv420p,
            } => (frame.bytes.len() >= i420_len(frame.width, frame.height)
                && frame.width > 0
                && frame.height > 0)
                .then_some((Self::CpuI420, frame.width, frame.height)),
            #[cfg(target_os = "macos")]
            CompositorPixelFormat::Yuv420p {
                export: crate::compositor::CompositorFrameExportKind::MetalIosurfaceTarget { .. },
            } => {
                let target = frame.metadata.metal_target.as_ref()?;
                let width = u32::try_from(target.width()).ok()?;
                let height = u32::try_from(target.height()).ok()?;
                (width > 0 && height > 0).then_some((Self::MetalTarget, width, height))
            }
            _ => None,
        }
    }

    /// Writes the frame as BGRA rows into `dest`; `false` when it could not
    /// (the slot is then not published).
    fn write_bgra(self, frame: &CompositorFrame, width: u32, height: u32, dest: &mut [u8]) -> bool {
        match self {
            Self::CpuI420 => {
                yuv420p_to_bgra_into(width, height, &frame.bytes, dest);
                true
            }
            #[cfg(target_os = "macos")]
            Self::MetalTarget => frame
                .metadata
                .metal_target
                .as_ref()
                .is_some_and(|target| target.copy_bgra_into(dest)),
        }
    }
}

fn i420_len(width: u32, height: u32) -> usize {
    let width = width.max(1) as usize;
    let height = height.max(1) as usize;
    width * height + width.div_ceil(2) * height.div_ceil(2) * 2
}

// BT.709 video range, the compositor's `yuv420p_to_rgb` in 16.16 fixed point:
// R = 1.1644 (Y - 16) + 1.7927 (V - 128)
// G = 1.1644 (Y - 16) - 0.2132 (U - 128) - 0.5329 (V - 128)
// B = 1.1644 (Y - 16) + 2.1124 (U - 128)
const Y_SCALE: i32 = 76_309;
const R_CR: i32 = 117_489;
const G_CB: i32 = -13_975;
const G_CR: i32 = -34_925;
const B_CB: i32 = 138_438;
const ROUND: i32 = 1 << 15;

/// Source coordinates of destination pixel centers, shared by both scalers.
struct SamplingIndices {
    source: (u32, u32),
    destination: (u32, u32),
    x: Vec<usize>,
    y: Vec<usize>,
}

impl SamplingIndices {
    fn new(source: (u32, u32), destination: (u32, u32)) -> Self {
        let indices = |source: u32, destination: u32| {
            let source = u64::from(source);
            (0..u64::from(destination))
                .map(|index| ((index * source + source / 2) / u64::from(destination)) as usize)
                .collect()
        };
        Self {
            source,
            destination,
            x: indices(source.0, destination.0),
            y: indices(source.1, destination.1),
        }
    }

    fn cached(cache: &mut Option<Self>, source: (u32, u32), destination: (u32, u32)) -> &Self {
        let sampling = cache.get_or_insert_with(|| Self::new(source, destination));
        if sampling.source != source || sampling.destination != destination {
            *sampling = Self::new(source, destination);
        }
        sampling
    }

    fn write_rows(&self, dest: &mut [u8], write: impl Fn(usize, &mut [u8]) + Sync) -> bool {
        let row_bytes = self.x.len() * 4;
        let height = self.y.len();
        let Some(dest) = dest.get_mut(..height * row_bytes) else {
            return false;
        };
        if dest.is_empty() {
            return false;
        }
        let write_band = |first, band: &mut [u8]| {
            for (out_row, &source_y) in band.chunks_exact_mut(row_bytes).zip(&self.y[first..]) {
                write(source_y, out_row);
            }
        };
        if dest.len() >= 640 * 360 * 4 {
            let pool = preview_ring_convert_pool();
            let band_rows = height.div_ceil(pool.current_num_threads());
            pool.install(|| {
                dest.par_chunks_mut(band_rows * row_bytes)
                    .enumerate()
                    .for_each(|(band, rows)| write_band(band * band_rows, rows));
            });
        } else {
            write_band(0, dest);
        }
        true
    }
}

/// Samples I420 and converts into the destination BGRA rows. Each sampled luma
/// coordinate selects its original 2x2 chroma block.
///
/// Plan 280: each row's samples are gathered first, so the arithmetic runs over
/// plain rows and the compiler vectorizes it (AVX2 where the CPU has it). One
/// thread then does a 1080p frame for a docked Preview in ~0.5 ms, sooner than
/// six pool workers did (~4.7 ms of CPU a frame), so this path wakes no pool.
fn yuv420p_to_bgra_scaled_into(sampling: &SamplingIndices, src: &[u8], dest: &mut [u8]) -> bool {
    let (width, height) = (sampling.source.0 as usize, sampling.source.1 as usize);
    let chroma_width = width.div_ceil(2);
    let chroma_len = chroma_width * height.div_ceil(2);
    if width == 0 || height == 0 || src.len() < width * height + 2 * chroma_len {
        return false;
    }
    let columns = sampling.x.len();
    let row_bytes = columns * 4;
    let Some(dest) = dest.get_mut(..sampling.y.len() * row_bytes) else {
        return false;
    };
    if dest.is_empty() {
        return false;
    }
    let (luma, chroma) = src.split_at(width * height);
    let (cb_plane, cr_plane) = chroma.split_at(chroma_len);
    let convert = sampled_row_converter();
    let mut samples = vec![0_u8; columns * 3];
    let (luma_samples, chroma_samples) = samples.split_at_mut(columns);
    let (cb_samples, cr_samples) = chroma_samples.split_at_mut(columns);
    let mut gathered_chroma_row = None;
    for (&y, out_row) in sampling.y.iter().zip(dest.chunks_exact_mut(row_bytes)) {
        let luma_row = &luma[y * width..][..width];
        for (sample, &x) in luma_samples.iter_mut().zip(&sampling.x) {
            *sample = luma_row[x];
        }
        if gathered_chroma_row != Some(y / 2) {
            gathered_chroma_row = Some(y / 2);
            let chroma_offset = (y / 2) * chroma_width;
            let cb_row = &cb_plane[chroma_offset..][..chroma_width];
            let cr_row = &cr_plane[chroma_offset..][..chroma_width];
            for ((cb, cr), &x) in cb_samples
                .iter_mut()
                .zip(cr_samples.iter_mut())
                .zip(&sampling.x)
            {
                *cb = cb_row[x / 2];
                *cr = cr_row[x / 2];
            }
        }
        convert(luma_samples, cb_samples, cr_samples, out_row);
    }
    true
}

/// Converts one row of samples, a luma and both chroma each per pixel.
type SampledRowConverter = fn(&[u8], &[u8], &[u8], &mut [u8]);

fn sampled_row_converter() -> SampledRowConverter {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        return |luma, cb, cr, out| {
            // SAFETY: the CPU reported AVX2 just above.
            unsafe { sampled_row_to_bgra_avx2(luma, cb, cr, out) }
        };
    }
    sampled_row_to_bgra
}

/// [`sampled_row_to_bgra`], compiled for AVX2: the same code, so the same bytes.
///
/// # Safety
/// The CPU must have AVX2 (`is_x86_feature_detected!("avx2")`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn sampled_row_to_bgra_avx2(luma: &[u8], cb: &[u8], cr: &[u8], out: &mut [u8]) {
    sampled_row_to_bgra(luma, cb, cr, out);
}

/// The 16.16 fixed point of [`yuv420p_to_bgra_row_scalar`], one pixel's bytes
/// written as one word so the loop vectorizes.
#[inline(always)]
fn sampled_row_to_bgra(luma: &[u8], cb: &[u8], cr: &[u8], out: &mut [u8]) {
    let samples = luma.iter().zip(cb).zip(cr);
    for (pixel, ((&y, &cb), &cr)) in out.as_chunks_mut::<4>().0.iter_mut().zip(samples) {
        let luma_value = Y_SCALE * (i32::from(y) - 16) + ROUND;
        let cb = i32::from(cb) - 128;
        let cr = i32::from(cr) - 128;
        let level = |value: i32| (value >> 16).clamp(0, 255) as u32;
        let b = level(luma_value + B_CB * cb);
        let g = level(luma_value + G_CB * cb + G_CR * cr);
        let r = level(luma_value + R_CR * cr);
        *pixel = (b | (g << 8) | (r << 16) | 0xFF00_0000).to_le_bytes();
    }
}

/// Copies sampled BGRA pixels, including alpha, straight into the ring slot.
fn bgra_to_bgra_scaled_into(sampling: &SamplingIndices, src: &[u8], dest: &mut [u8]) -> bool {
    let (width, height) = (sampling.source.0 as usize, sampling.source.1 as usize);
    let pixels = src.as_chunks::<4>().0;
    if width == 0 || height == 0 || pixels.len() < width * height {
        return false;
    }
    sampling.write_rows(dest, |y, row| {
        let src_row = &pixels[y * width..][..width];
        for (pixel, &x) in row.as_chunks_mut::<4>().0.iter_mut().zip(&sampling.x) {
            *pixel = src_row[x];
        }
    })
}

/// Converts one I420 frame into `dest`'s BGRA8 rows (`width * 4` bytes
/// each, at least `height` of them), within one level of the compositor's
/// float conversion. Plan 220 S4.2c: the rows go out in bands to a few
/// threads (`band_count`), and each row runs the AVX2 kernel where the CPU
/// has it, the scalar reference ([`yuv420p_to_bgra_row_scalar`]) for the
/// tail and everywhere else. The bytes are the reference's, bit for bit
/// (the tests prove it), so nothing downstream of the ring can tell.
pub(crate) fn yuv420p_to_bgra_into(width: u32, height: u32, src: &[u8], dest: &mut [u8]) {
    let (width, height) = (width as usize, height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let luma_len = width * height;
    let chroma_len = chroma_width * chroma_height;
    if src.len() < luma_len + 2 * chroma_len || dest.len() < width * height * 4 {
        return;
    }
    let (luma, chroma) = src.split_at(luma_len);
    let (cb_plane, cr_plane) = chroma.split_at(chroma_len);
    let planes = Planes {
        width,
        height,
        chroma_width,
        luma,
        cb_plane,
        cr_plane,
    };
    let row_bytes = width * 4;
    let dest = &mut dest[..height * row_bytes];
    let bands = band_count(chroma_height);
    if bands <= 1 {
        convert_chroma_rows(&planes, 0, chroma_height, dest);
        return;
    }
    let band_chroma_rows = chroma_height.div_ceil(bands);
    let band_bytes = band_chroma_rows * 2 * row_bytes;
    preview_ring_convert_pool().install(|| {
        dest.par_chunks_mut(band_bytes)
            .enumerate()
            .for_each(|(index, band)| {
                let start = index * band_chroma_rows;
                let end = (start + band_chroma_rows).min(chroma_height);
                convert_chroma_rows(&planes, start, end, band);
            });
    });
}

/// The source planes of one frame.
struct Planes<'a> {
    width: usize,
    height: usize,
    chroma_width: usize,
    luma: &'a [u8],
    cb_plane: &'a [u8],
    cr_plane: &'a [u8],
}

/// How many bands a frame of `chroma_height` chroma rows is split into:
/// - Single-threaded under 540 lines, and on x86_64 AVX2 up through 1080p
///   (`chroma_height <= 540`) where one thread converts 1080p in ~0.3-1.5 ms
///   without waking worker threads or thrashing cache lines.
/// - Up to 4 persistent worker bands above that (1440p/4K or non-AVX2).
fn band_count(chroma_height: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    let single_thread_ceiling = if std::arch::is_x86_feature_detected!("avx2") {
        540
    } else {
        269
    };
    #[cfg(not(target_arch = "x86_64"))]
    let single_thread_ceiling = 269;
    if chroma_height <= single_thread_ceiling {
        return 1;
    }
    let cores = std::thread::available_parallelism()
        .map(|cores| cores.get())
        .unwrap_or(1);
    cores.clamp(1, 4)
}

/// Converts chroma rows `start..end` (two luma rows each) into `out`, whose
/// first row is luma row `2 * start`.
fn convert_chroma_rows(planes: &Planes<'_>, start: usize, end: usize, out: &mut [u8]) {
    let row_bytes = planes.width * 4;
    #[cfg(target_arch = "x86_64")]
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;
    for chroma_row in start..end {
        let cb_row = &planes.cb_plane
            [chroma_row * planes.chroma_width..(chroma_row + 1) * planes.chroma_width];
        let cr_row = &planes.cr_plane
            [chroma_row * planes.chroma_width..(chroma_row + 1) * planes.chroma_width];
        let top = chroma_row * 2;
        let rows = (planes.height - top).min(2);
        for row in top..top + rows {
            let luma_row = &planes.luma[row * planes.width..(row + 1) * planes.width];
            let out_row =
                &mut out[(row - 2 * start) * row_bytes..(row - 2 * start + 1) * row_bytes];
            let done = if avx2 {
                #[cfg(target_arch = "x86_64")]
                // SAFETY: the CPU reported AVX2 just above.
                unsafe {
                    yuv420p_to_bgra_row_avx2(luma_row, cb_row, cr_row, out_row)
                }
                #[cfg(not(target_arch = "x86_64"))]
                0
            } else {
                0
            };
            if done < planes.width {
                yuv420p_to_bgra_row_scalar(
                    &luma_row[done..],
                    &cb_row[done / 2..],
                    &cr_row[done / 2..],
                    &mut out_row[done * 4..],
                );
            }
        }
    }
}

/// The scalar reference for one row: one chroma sample per pixel pair, the
/// 16.16 fixed point above. S4.1d's conversion, row by row.
pub(crate) fn yuv420p_to_bgra_row_scalar(
    luma_row: &[u8],
    cb_row: &[u8],
    cr_row: &[u8],
    out_row: &mut [u8],
) {
    for (block, (out, luma_pair)) in out_row.chunks_mut(8).zip(luma_row.chunks(2)).enumerate() {
        let cb = i32::from(cb_row[block]) - 128;
        let cr = i32::from(cr_row[block]) - 128;
        let r_add = R_CR * cr + ROUND;
        let g_add = G_CB * cb + G_CR * cr + ROUND;
        let b_add = B_CB * cb + ROUND;
        for (pixel, &y) in out.chunks_mut(4).zip(luma_pair) {
            let luma_value = Y_SCALE * (i32::from(y) - 16);
            pixel[0] = ((luma_value + b_add) >> 16).clamp(0, 255) as u8;
            pixel[1] = ((luma_value + g_add) >> 16).clamp(0, 255) as u8;
            pixel[2] = ((luma_value + r_add) >> 16).clamp(0, 255) as u8;
            pixel[3] = 255;
        }
    }
}

/// The AVX2 kernel for one row: sixteen pixels (eight chroma samples) per
/// step, the same 32-bit integer arithmetic as the scalar reference (a
/// low-32 multiply, an arithmetic shift by 16, a clamp to 0..=255), so the
/// bytes are identical. Returns how many pixels it converted; the scalar
/// reference takes the tail.
///
/// # Safety
/// The CPU must have AVX2 (`is_x86_feature_detected!("avx2")`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn yuv420p_to_bgra_row_avx2(
    luma_row: &[u8],
    cb_row: &[u8],
    cr_row: &[u8],
    out_row: &mut [u8],
) -> usize {
    use std::arch::x86_64::*;
    let pixels = luma_row.len().min(out_row.len() / 4);
    let blocks = pixels / 16;
    if blocks == 0 {
        return 0;
    }
    // The chroma rows cover `pixels.div_ceil(2)` samples; each block reads 8.
    debug_assert!(cb_row.len() >= blocks * 8 && cr_row.len() >= blocks * 8);
    // SAFETY (for every intrinsic below): the loads read 8 bytes at offsets
    // under the slices' lengths checked above, and the stores write 32 bytes
    // at offsets under `pixels * 4`.
    unsafe {
        let y_scale = _mm256_set1_epi32(Y_SCALE);
        let y_bias = _mm256_set1_epi32(16);
        let c_bias = _mm256_set1_epi32(128);
        let r_cr = _mm256_set1_epi32(R_CR);
        let g_cb = _mm256_set1_epi32(G_CB);
        let g_cr = _mm256_set1_epi32(G_CR);
        let b_cb = _mm256_set1_epi32(B_CB);
        let round = _mm256_set1_epi32(ROUND);
        let zero = _mm256_setzero_si256();
        let max = _mm256_set1_epi32(255);
        let alpha = _mm256_set1_epi32(0xFF00_0000_u32 as i32);
        // Each chroma sample serves two pixels: lanes a b c d e f g h become
        // a a b b c c d d for the first eight pixels, e e f f g g h h for
        // the next.
        let dup_lo = _mm256_setr_epi32(0, 0, 1, 1, 2, 2, 3, 3);
        let dup_hi = _mm256_setr_epi32(4, 4, 5, 5, 6, 6, 7, 7);
        for block in 0..blocks {
            let cb = _mm256_sub_epi32(
                _mm256_cvtepu8_epi32(_mm_loadl_epi64(
                    cb_row.as_ptr().add(block * 8) as *const __m128i
                )),
                c_bias,
            );
            let cr = _mm256_sub_epi32(
                _mm256_cvtepu8_epi32(_mm_loadl_epi64(
                    cr_row.as_ptr().add(block * 8) as *const __m128i
                )),
                c_bias,
            );
            let r_add = _mm256_add_epi32(_mm256_mullo_epi32(r_cr, cr), round);
            let g_add = _mm256_add_epi32(
                _mm256_add_epi32(_mm256_mullo_epi32(g_cb, cb), _mm256_mullo_epi32(g_cr, cr)),
                round,
            );
            let b_add = _mm256_add_epi32(_mm256_mullo_epi32(b_cb, cb), round);
            for (half, dup) in [dup_lo, dup_hi].into_iter().enumerate() {
                let first = block * 16 + half * 8;
                let r_add = _mm256_permutevar8x32_epi32(r_add, dup);
                let g_add = _mm256_permutevar8x32_epi32(g_add, dup);
                let b_add = _mm256_permutevar8x32_epi32(b_add, dup);
                let y = _mm256_mullo_epi32(
                    _mm256_sub_epi32(
                        _mm256_cvtepu8_epi32(_mm_loadl_epi64(
                            luma_row.as_ptr().add(first) as *const __m128i
                        )),
                        y_bias,
                    ),
                    y_scale,
                );
                let b = _mm256_max_epi32(
                    _mm256_min_epi32(_mm256_srai_epi32::<16>(_mm256_add_epi32(y, b_add)), max),
                    zero,
                );
                let g = _mm256_max_epi32(
                    _mm256_min_epi32(_mm256_srai_epi32::<16>(_mm256_add_epi32(y, g_add)), max),
                    zero,
                );
                let r = _mm256_max_epi32(
                    _mm256_min_epi32(_mm256_srai_epi32::<16>(_mm256_add_epi32(y, r_add)), max),
                    zero,
                );
                let pixel = _mm256_or_si256(
                    _mm256_or_si256(b, _mm256_slli_epi32::<8>(g)),
                    _mm256_or_si256(_mm256_slli_epi32::<16>(r), alpha),
                );
                _mm256_storeu_si256(out_row.as_mut_ptr().add(first * 4) as *mut __m256i, pixel);
            }
        }
    }
    blocks * 16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::CompositorFrameExportHandle;
    use crate::frame_store::FrameStore;
    use std::sync::Mutex as StdMutex;

    /// One writer test at a time: a ring's shared-memory name is the
    /// process id and its generation, so two services in one test process
    /// would both create generation 1 under the same name.
    static RING_TESTS: StdMutex<()> = StdMutex::new(());

    #[test]
    fn wake_is_queued_while_the_waiter_holds_the_mutex() {
        let shared = Shared::default();
        let ticks = shared.ticks.lock().unwrap();
        shared.wake();
        shared.wake();
        assert_eq!(ticks.try_recv(), Ok(()));
        assert_eq!(ticks.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    }

    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 33) as u8
            })
            .collect()
    }

    #[test]
    fn preview_dimensions_fit_the_viewport_and_platform_cap() {
        assert_eq!(
            preview_ring_target_dimensions(3840, 2160, None, true),
            (1280, 720)
        );
        assert_eq!(
            preview_ring_target_dimensions(2160, 3840, None, true),
            (720, 1280)
        );
        assert_eq!(
            preview_ring_target_dimensions(3840, 2160, Some((868, 488)), false),
            (868, 488)
        );
        assert_eq!(
            preview_ring_target_dimensions(640, 360, Some((868, 488)), true),
            (640, 360)
        );
        assert_eq!(
            preview_ring_target_dimensions(3840, 2160, Some((4000, 4000)), false),
            (1280, 720)
        );
        assert_eq!(
            preview_ring_target_dimensions(3840, 2160, Some((869, 489)), true),
            (868, 488)
        );
        assert_eq!(
            preview_ring_target_dimensions(3840, 2160, None, false),
            (3840, 2160)
        );
        assert_eq!(
            preview_ring_target_dimensions(641, 361, None, true),
            (641, 361)
        );
        assert_eq!(
            preview_ring_target_dimensions(1, 9, Some((1, 1)), true),
            (1, 2)
        );
    }

    #[test]
    fn scaled_i420_matches_sampling_the_full_size_conversion() {
        for ((width, height), smaller) in [((35, 19), (14, 8)), ((1281, 721), (640, 360))] {
            let (w, h) = (width as usize, height as usize);
            for gradient in [false, true] {
                let plane = |width: usize, height: usize, range: usize, base: u8, phase: usize| {
                    (0..width * height).map(move |i| {
                        if gradient {
                            base + ((i % width * 3 + i / width * 5 + phase) % range) as u8
                        } else {
                            base + phase as u8
                        }
                    })
                };
                let chroma = (w.div_ceil(2), h.div_ceil(2));
                let src: Vec<_> = plane(w, h, 220, 16, 110)
                    .chain(plane(chroma.0, chroma.1, 225, 16, 114))
                    .chain(plane(chroma.0, chroma.1, 225, 16, 85))
                    .collect();
                let mut full = vec![0; w * h * 4];
                yuv420p_to_bgra_into(width, height, &src, &mut full);
                for (dst_width, dst_height) in [(width, height), smaller] {
                    let sampling = SamplingIndices::new((width, height), (dst_width, dst_height));
                    let (dw, dh) = (dst_width as usize, dst_height as usize);
                    let mut scaled = vec![0; dw * dh * 4];
                    assert!(yuv420p_to_bgra_scaled_into(&sampling, &src, &mut scaled));
                    for (index, pixel) in scaled.chunks_exact(4).enumerate() {
                        let x = (2 * (index % dw) + 1) * w / (2 * dw);
                        let y = (2 * (index / dw) + 1) * h / (2 * dh);
                        let offset = (y * w + x) * 4;
                        assert_eq!(pixel, &full[offset..offset + 4], "pixel {index}");
                    }
                }
            }
        }
    }

    /// Plan 280: the row converter this CPU picks and the plain one agree on
    /// noise, whatever the row's length leaves for a vector's tail.
    #[test]
    fn every_sampled_row_converter_gives_the_reference_bytes() {
        for columns in [1_usize, 7, 16, 31, 868] {
            let samples = noise(columns * 3, columns as u64 + 1);
            let (luma, chroma) = samples.split_at(columns);
            let (cb, cr) = chroma.split_at(columns);
            // The reference takes one chroma sample a pixel pair: give it
            // each pixel as a pair of its own.
            let mut expected = Vec::new();
            for ((&y, &cb), &cr) in luma.iter().zip(cb).zip(cr) {
                let mut pixel = [0_u8; 4];
                yuv420p_to_bgra_row_scalar(&[y], &[cb], &[cr], &mut pixel);
                expected.extend(pixel);
            }
            for convert in [
                sampled_row_to_bgra as SampledRowConverter,
                sampled_row_converter(),
            ] {
                let mut out = vec![0_u8; columns * 4];
                convert(luma, cb, cr, &mut out);
                assert_eq!(out, expected, "{columns} columns");
            }
        }
    }

    #[test]
    fn scaled_bgra_copies_the_selected_pixels_including_alpha() {
        let src: Vec<_> = (0_u8..24)
            .flat_map(|pixel| [pixel, pixel + 24, pixel + 48, pixel + 72])
            .collect();
        let sampling = SamplingIndices::new((6, 4), (3, 2));
        let mut scaled = [0; 24];
        assert!(bgra_to_bgra_scaled_into(&sampling, &src, &mut scaled));
        let expected: Vec<_> = [7, 9, 11, 19, 21, 23]
            .into_iter()
            .flat_map(|i| &src[i * 4..i * 4 + 4])
            .copied()
            .collect();
        assert_eq!(scaled.as_slice(), expected.as_slice());
    }

    #[test]
    fn the_fixed_point_conversion_matches_the_float_one_within_a_level() {
        for (width, height) in [(2, 2), (3, 3), (64, 36), (1920, 2)] {
            let src = noise(i420_len(width, height), u64::from(width * height));
            let rgb = crate::compositor::yuv420p_to_rgb(width, height, &src).unwrap();
            let mut bgra = vec![0_u8; width as usize * height as usize * 4];
            yuv420p_to_bgra_into(width, height, &src, &mut bgra);
            let mut worst = 0_u8;
            for (pixel, expected) in bgra.chunks(4).zip(rgb.chunks(3)) {
                assert_eq!(pixel[3], 255);
                worst = worst
                    .max(pixel[2].abs_diff(expected[0]))
                    .max(pixel[1].abs_diff(expected[1]))
                    .max(pixel[0].abs_diff(expected[2]));
            }
            assert!(worst <= 1, "{width}x{height}: {worst} levels off");
        }
    }

    /// The scalar reference, row by row on one thread: what S4.1d wrote.
    fn reference(width: u32, height: u32, src: &[u8]) -> Vec<u8> {
        let (width, height) = (width as usize, height as usize);
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        let (luma, chroma) = src.split_at(width * height);
        let (cb_plane, cr_plane) = chroma.split_at(chroma_width * chroma_height);
        let mut out = vec![0_u8; width * height * 4];
        for row in 0..height {
            let chroma_row = row / 2;
            yuv420p_to_bgra_row_scalar(
                &luma[row * width..(row + 1) * width],
                &cb_plane[chroma_row * chroma_width..(chroma_row + 1) * chroma_width],
                &cr_plane[chroma_row * chroma_width..(chroma_row + 1) * chroma_width],
                &mut out[row * width * 4..(row + 1) * width * 4],
            );
        }
        out
    }

    /// Plan 220 S4.2c: the banded, AVX2 conversion writes the scalar
    /// reference's bytes, bit for bit, at every size that exercises a
    /// band split, an odd width or height, and a SIMD tail.
    #[test]
    fn the_fast_conversion_is_bit_identical_to_the_scalar_reference() {
        for (width, height) in [
            (2, 2),
            (3, 3),
            (17, 5),
            (33, 7),
            (64, 36),
            (640, 360),
            (1919, 1079),
            (1920, 1080),
            (1920, 1081),
        ] {
            let src = noise(
                i420_len(width, height),
                u64::from(width) * 7919 + u64::from(height),
            );
            let expected = reference(width, height, &src);
            let mut actual = vec![0xAA_u8; width as usize * height as usize * 4];
            yuv420p_to_bgra_into(width, height, &src, &mut actual);
            assert!(
                actual == expected,
                "{width}x{height}: the fast conversion differs from the scalar reference at byte {}",
                actual
                    .iter()
                    .zip(&expected)
                    .position(|(a, b)| a != b)
                    .unwrap_or(0)
            );
        }
        // The edge values too: every luma and chroma level at a width that
        // takes both the AVX2 path and the scalar tail.
        let (width, height) = (48, 2);
        let mut src = Vec::new();
        for level in 0..=255_u8 {
            src.clear();
            src.extend(std::iter::repeat_n(level, 96));
            src.extend(std::iter::repeat_n(255 - level, 24));
            src.extend(std::iter::repeat_n(level ^ 0x55, 24));
            let expected = reference(width, height, &src);
            let mut actual = vec![0_u8; 48 * 2 * 4];
            yuv420p_to_bgra_into(width, height, &src, &mut actual);
            assert_eq!(actual, expected, "level {level}");
        }
    }

    /// `VIDEORC_CONVERT_BENCH=1 cargo test … the_conversion_bench -- --nocapture`:
    /// the reference against the banded AVX2 conversion at 1080p, with the
    /// CPU clock the run saw (ogre throttles to 800 MHz after long compiles;
    /// the record names the clock beside every number).
    #[test]
    fn the_conversion_bench_when_asked() {
        if std::env::var("VIDEORC_CONVERT_BENCH").as_deref() != Ok("1") {
            return;
        }
        let (width, height) = (1920, 1080);
        let src = noise(i420_len(width, height), 42);
        let mut out = vec![0_u8; width as usize * height as usize * 4];
        let frames = 120;
        let clock = || {
            std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")
                .ok()
                .and_then(|text| text.trim().parse::<u64>().ok())
                .map(|khz| format!("{:.2} GHz", khz as f64 / 1e6))
                .unwrap_or_else(|| "unknown clock".to_string())
        };
        let started = Instant::now();
        for _ in 0..frames {
            let _ = reference(width, height, &src);
        }
        let scalar_ms = started.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        let started = Instant::now();
        for _ in 0..frames {
            yuv420p_to_bgra_into(width, height, &src, &mut out);
        }
        let fast_ms = started.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        #[cfg(target_arch = "x86_64")]
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let avx2 = false;
        println!(
            "convert bench 1920x1080 over {frames} frames: scalar reference {scalar_ms:.2} ms/frame, banded AVX2 {fast_ms:.2} ms/frame ({} bands, avx2 {avx2}), clock {}",
            band_count(540),
            clock()
        );
    }

    #[test]
    fn a_short_source_or_destination_is_left_alone() {
        let mut dest = vec![7_u8; 16];
        yuv420p_to_bgra_into(2, 2, &[0; 5], &mut dest);
        assert!(dest.iter().all(|&byte| byte == 7));
        let mut short = vec![7_u8; 8];
        yuv420p_to_bgra_into(2, 2, &[128; 6], &mut short);
        assert!(short.iter().all(|&byte| byte == 7));
    }

    /// The shared wire fixture: absent fields are omitted, never `null`.
    #[test]
    fn the_wire_fixture_matches_the_types_field_for_field() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../protocol-fixtures/preview-cpu-ring.json"
        ))
        .expect("protocol-fixtures/preview-cpu-ring.json is valid JSON");
        let closed = serde_json::to_value(PreviewCpuRingService::default().status()).unwrap();
        assert_eq!(closed, fixture["closed"]);
        let open = PreviewCpuRingStatus {
            open: true,
            ring: Some(PreviewCpuRing {
                handle_kind: "memfd-path".to_string(),
                handle: "/proc/4242/fd/17".to_string(),
                bytes: 4096 + 3 * 8_294_400,
                pid: 4242,
                generation: 1,
                slot_count: 3,
                width: 1920,
                height: 1080,
                stride: 7680,
                pixel_format: "bgra8".to_string(),
                header_bytes: 4096,
                slot_offset: 4096,
                slot_bytes: 8_294_400,
            }),
            rings_created: 1,
            frames_written: 300,
            frames_idle: 12,
            frames_without_pixels: 2,
            frames_skipped: 0,
            convert_ms_last: 1.8,
            convert_ms_max: 4.2,
            last_source_sequence: Some(314),
            message: None,
        };
        assert_eq!(
            serde_json::to_value(&open).unwrap(),
            fixture["openWithRing"]
        );
        let round_trip: PreviewCpuRingStatus =
            serde_json::from_value(fixture["openWithRing"].clone()).unwrap();
        assert_eq!(round_trip, open);
    }

    #[test]
    fn the_status_names_the_absent_ring() {
        let service = PreviewCpuRingService::default();
        let status = service.status();
        assert!(!status.open);
        assert!(status.ring.is_none());
        assert!(status.message.unwrap().contains("No CPU preview ring"));
        assert!(!service.close_for(1));
    }

    fn publish_i420(store: &CompositorFrameStore, sequence: u64, width: u32, height: u32) {
        store.lock().unwrap().publish(
            sequence,
            width,
            height,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            Instant::now(),
            vec![128; i420_len(width, height)],
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn playback_ring_keeps_the_decoder_resolution_on_linux() {
        let store = Arc::new(StdMutex::new(FrameStore::new(2)));
        publish_i420(&store, 1, 1920, 1080);
        let service = Arc::new(PreviewCpuRingService::default());
        let (_, _owner) = service
            .open_without_demand(1, Box::new(move || Some(store.clone())))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let ring = loop {
            let status = service.status();
            // The status reads the ring before the count, so it can have the
            // count of a frame whose ring it missed.
            if status.frames_written > 0
                && let Some(ring) = status.ring
            {
                break ring;
            }
            assert!(Instant::now() < deadline, "no playback frame within 5 s");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((ring.width, ring.height), (1920, 1080));
    }

    #[test]
    fn viewport_drag_coalesces_rings_until_the_exact_final_size() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store = Arc::new(StdMutex::new(FrameStore::new(2)));
        publish_i420(&store, 1, 256, 128);
        let service = PreviewCpuRingService::default();
        let shared = Arc::new(Shared {
            target_size: service.target_size.clone(),
            viewport_scaling: true,
            ..Shared::default()
        });
        let picker_store = store.clone();
        let mut writer = Writer::new(
            shared.clone(),
            Box::new(move || Some(picker_store.clone())),
            None,
            None,
            WriterOptions {
                viewport_scaling: true,
                ..WriterOptions::default()
            },
        );
        let started = Instant::now();
        writer.tick(started);

        service.set_target_size(252, 126);
        writer.tick(started + Duration::from_millis(50));
        let active = shared.ring.lock().unwrap().clone().unwrap();
        assert_eq!((active.width, active.height), (252, 126));

        publish_i420(&store, 2, 256, 128);
        for step in 2..=60 {
            service.set_target_size(256 - 4 * step, 128 - 2 * step);
            writer.tick(started + Duration::from_millis(u64::from(step) * 50));
            assert_eq!(shared.ring.lock().unwrap().as_ref(), Some(&active));
        }
        assert_eq!(writer.retired.len(), 1);
        assert_eq!(shared.counters.frames_written.load(Ordering::Relaxed), 3);

        let settled_at = started + Duration::from_secs(3) + RESIZE_COALESCE_INTERVAL;
        assert_eq!(writer.resize_settle_at, Some(settled_at));
        writer.tick(settled_at - Duration::from_millis(1));
        assert_eq!(shared.ring.lock().unwrap().as_ref(), Some(&active));
        writer.tick(settled_at);
        let final_ring = shared.ring.lock().unwrap().clone().unwrap();
        assert_eq!((final_ring.width, final_ring.height), (16, 8));
        assert_eq!(final_ring.generation, active.generation + 1);
        assert_eq!(shared.counters.frames_written.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn failed_ring_resize_keeps_the_working_ring_and_handle() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store = Arc::new(StdMutex::new(FrameStore::new(2)));
        publish_i420(&store, 1, 16, 8);
        let shared = Arc::new(Shared {
            viewport_scaling: true,
            ..Shared::default()
        });
        let picker_store = store.clone();
        let mut writer = Writer::new(
            shared.clone(),
            Box::new(move || Some(picker_store.clone())),
            None,
            None,
            WriterOptions {
                viewport_scaling: true,
                ..WriterOptions::default()
            },
        );
        let started = Instant::now();
        writer.tick(started);
        let active = shared.ring.lock().unwrap().clone().unwrap();
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&active.handle_kind).unwrap(),
            name: active.handle.clone(),
            bytes: active.bytes,
        })
        .unwrap();
        let videorc_preview_ring::Wait::NewFrame(id) = reader.wait_newer(0, Duration::from_secs(5))
        else {
            panic!("the working ring has no initial frame");
        };

        assert!(!writer.replace_ring(0, 8));
        assert!(writer.ensure_ring((0, 8), true));
        assert!(!writer.ensure_ring((0, 8), false));
        assert_eq!(shared.ring.lock().unwrap().as_ref(), Some(&active));
        assert!(writer.retired.is_empty());
        assert_eq!(
            writer.last_frame.unwrap().ring_generation,
            Some(active.generation)
        );

        // Simulate EMFILE on a real viewport resize: tick() must keep
        // publishing scalable frames into the retained ring rather than
        // freezing, then replace the ring once allocation recovers.
        writer.fail_replace = true;
        shared
            .target_size
            .store((8_u64 << 32) | 4_u64, Ordering::Relaxed);
        publish_i420(&store, 2, 16, 8);
        writer.tick(started);
        assert_eq!(shared.ring.lock().unwrap().as_ref(), Some(&active));
        assert!(matches!(
            reader.wait_newer(id, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(_)
        ));
        assert_eq!(reader.lease_latest().unwrap().source_sequence, 2);

        writer.fail_replace = false;
        publish_i420(&store, 3, 16, 8);
        writer.tick(started);
        let resized = shared.ring.lock().unwrap().clone().unwrap();
        assert_ne!(resized.generation, active.generation);
        assert_eq!((resized.width, resized.height), (8, 4));
    }

    #[test]
    fn non_linux_keeps_full_ring_sizing_and_four_thread_convert_cap() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(default_viewport_scaling(true));
        assert!(!default_viewport_scaling(false));
        for (cores, linux, other) in [(0, 1, 1), (1, 1, 1), (4, 4, 4), (6, 6, 4), (16, 6, 4)] {
            assert_eq!(default_preview_ring_convert_threads(cores, true), linux);
            assert_eq!(default_preview_ring_convert_threads(cores, false), other);
        }

        // With viewport scaling disabled (Windows/macOS and Library playback),
        // viewport target updates do not clamp CPU frames to 720p and do not
        // override Windows D3D11 read-back's box-filtered ring_dimensions().
        let store = Arc::new(StdMutex::new(FrameStore::new(2)));
        publish_i420(&store, 1, 1920, 1080);
        let readback = Arc::new(CpuPreviewReadback::default());
        let service = PreviewCpuRingService::default();
        service.set_target_size(640, 360);
        let shared = Arc::new(Shared {
            target_size: service.target_size.clone(),
            viewport_scaling: false,
            ..Shared::default()
        });
        let picker_store = store.clone();
        let mut writer = Writer::new(
            shared.clone(),
            Box::new(move || Some(picker_store.clone())),
            None,
            Some(readback.clone()),
            WriterOptions::default(),
        );
        let _demand = readback.hold(std::sync::Weak::<fn()>::new());
        let started = Instant::now();

        // CPU frame stays full 1920x1080 despite the 640x360 viewport target.
        writer.tick(started);
        let cpu_ring = shared.ring.lock().unwrap().clone().unwrap();
        assert_eq!((cpu_ring.width, cpu_ring.height), (1920, 1080));

        // Full 1920x1080 D3D11 readback uses ring_dimensions() (960x540 2x2 box),
        // not the 640x360 viewport target or 1280x720 nearest-neighbor clamp.
        let mut bgra = vec![0u8; 1920 * 1080 * 4];
        // Checkerboard top-left 2x2 block: [0, 0, 0, 255] and [200, 200, 200, 255]
        // -> 2x2 box average is 100, whereas nearest-neighbor would pick 0 or 200.
        bgra[0..4].copy_from_slice(&[0, 0, 0, 255]);
        bgra[4..8].copy_from_slice(&[200, 200, 200, 255]);
        let stride = 1920 * 4;
        bgra[stride..stride + 4].copy_from_slice(&[200, 200, 200, 255]);
        bgra[stride + 4..stride + 8].copy_from_slice(&[0, 0, 0, 255]);
        readback.publish(ReadbackFrame {
            id: 0,
            sequence: 2,
            width: 1920,
            height: 1080,
            bgra,
            at_ring_size: false,
            scene_revision: Some(9),
            source_live: true,
            captured_at: Instant::now(),
        });
        writer.tick(started + Duration::from_millis(16));
        let rb_ring = shared.ring.lock().unwrap().clone().unwrap();
        assert_eq!((rb_ring.width, rb_ring.height), (960, 540));
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&rb_ring.handle_kind).unwrap(),
            name: rb_ring.handle.clone(),
            bytes: rb_ring.bytes,
        })
        .unwrap();
        let lease = reader.lease_latest().unwrap();
        assert_eq!(&lease.pixels()[..4], &[100, 100, 100, 255]);
    }

    #[test]
    fn display_demand_counts_readers_and_never_repeats_an_open() {
        let demand = DisplayDemand::default();
        assert_eq!(
            demand.view(),
            DisplayDemandView {
                demanded: false,
                opens: 0
            }
        );
        // Overlapping guards, dropped in either order.
        for first_out in [0, 1] {
            let before = demand.view().opens;
            let mut guards = vec![demand.hold(), demand.hold()];
            assert_eq!(demand.view().opens, before + 2);
            drop(guards.remove(first_out));
            assert!(demand.view().demanded, "one reader is left");
            drop(guards);
            assert!(!demand.view().demanded);
            assert_eq!(demand.view().opens, before + 2, "a close is no open");
        }
        // Closed and opened again: demanded both times, told apart.
        let guard = demand.hold();
        let earlier = demand.view();
        drop(guard);
        let _guard = demand.hold();
        assert!(earlier.demanded && demand.view().demanded);
        assert_ne!(earlier.opens, demand.view().opens);
    }

    #[test]
    fn the_writer_publishes_the_stores_cpu_frames_and_retires_on_close() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let (width, height) = (8_u32, 4_u32);
        let publish = |sequence: u64, fill: u8| {
            let bytes = vec![fill; i420_len(width, height)];
            store.lock().unwrap().publish_with_metadata(
                sequence,
                width,
                height,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                // Held for 967 ms between the two.
                CompositorFrameExportHandle::default().with_held_total_ms(if sequence == 2 {
                    967
                } else {
                    0
                }),
                Instant::now(),
                bytes,
            );
        };
        publish(1, 128);
        let service = Arc::new(PreviewCpuRingService::default());
        let demand = DisplayDemand::default();
        let picker_store = store.clone();
        let (status, owner) = service
            .open(
                7,
                demand.clone(),
                Box::new(move || Some(picker_store.clone())),
                // Frame 1 was drawn from scene 5000, frame 2 from none known.
                Box::new(|sequence| (sequence == 1).then_some(5000)),
                None,
                HeldTotal::default(),
            )
            .unwrap();
        assert!(status.open);
        assert!(demand.view().demanded, "an open ring demands pixels");
        // The thread's first tick runs at once; the ring appears with the
        // frame's size.
        let deadline = Instant::now() + Duration::from_secs(5);
        let ring = loop {
            if let Some(ring) = service.status().ring {
                break ring;
            }
            assert!(Instant::now() < deadline, "no ring within 5 s");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((ring.width, ring.height, ring.stride), (8, 4, 32));
        assert_eq!(ring.pixel_format, "bgra8");
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();
        assert!(matches!(
            reader.wait_newer(0, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(1)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 1);
            assert_eq!(leased.scene_revision, Some(5000));
            assert_eq!(leased.held_total_ms, Some(0));
            // Y=U=V=128 is mid grey in video range: 1.1644*112 = 130.4.
            assert_eq!(&leased.pixels()[..4], &[130, 130, 130, 255]);
        }
        // A second frame wakes the thread through the tick notify.
        publish(2, 16);
        service.notify_frame();
        assert!(matches!(
            reader.wait_newer(1, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(2)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 2);
            assert_eq!(leased.scene_revision, None);
            // Known without the evidence: that lookup fails while the
            // compositor's lock is busy.
            assert_eq!(leased.held_total_ms, Some(967));
            // Y=U=V=16: black luma, chroma at -112 each: G = 0.2132*112 +
            // 0.5329*112 = 83.6 (the float reference rounds to 84).
            assert_eq!(&leased.pixels()[..4], &[0, 84, 0, 255]);
        }
        // The writer publishes a frame before it counts it, and names its
        // sequence last, so a reader can see frame 2 a moment before the
        // status does: wait for both.
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            let status = service.status();
            let counted = status.frames_written >= 2 && status.last_source_sequence == Some(2);
            if counted || Instant::now() >= deadline {
                break status;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.frames_written, 2);
        assert_eq!(status.rings_created, 1);
        assert_eq!(status.last_source_sequence, Some(2));
        // Another owner is refused; the same owner gets the status.
        assert!(
            service
                .open(
                    8,
                    DisplayDemand::default(),
                    Box::new(|| None),
                    Box::new(|_| None),
                    None,
                    HeldTotal::default(),
                )
                .is_err()
        );
        drop(owner);
        assert!(!service.is_open());
        assert!(
            !demand.view().demanded,
            "the close released the display demand"
        );
        assert!(matches!(
            reader.wait_newer(2, Duration::from_secs(5)),
            videorc_preview_ring::Wait::Retired
        ));
    }

    #[test]
    fn resizing_a_held_frame_retires_the_ring_and_preserves_its_evidence() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        store.lock().unwrap().publish_with_metadata(
            42,
            16,
            8,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            // Captured nine seconds ago, and known to be right now.
            CompositorFrameExportHandle::default()
                .with_held_total_ms(967)
                .with_content_current_at(Instant::now()),
            Instant::now() - Duration::from_secs(9),
            vec![128; i420_len(16, 8)],
        );
        let service = Arc::new(PreviewCpuRingService::default());
        service.set_target_size(12, 6);
        let mut scene_revision = Some(5000);
        let (_, _owner) = service
            .open_with(
                11,
                Some(DisplayDemand::default()),
                Box::new(move || Some(store.clone())),
                Some(Box::new(move |_| scene_revision.take())),
                None,
                WriterOptions {
                    viewport_scaling: true,
                    ..WriterOptions::default()
                },
            )
            .unwrap();
        let wait_ring = |size| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(ring) = service.status().ring
                    && (ring.width, ring.height) == size
                {
                    let reader =
                        videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
                            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
                            name: ring.handle,
                            bytes: ring.bytes,
                        })
                        .unwrap();
                    let videorc_preview_ring::Wait::NewFrame(id) =
                        reader.wait_newer(0, Duration::from_secs(5))
                    else {
                        panic!("no frame at size {size:?}");
                    };
                    break (ring.generation, reader, id);
                }
                assert!(Instant::now() < deadline, "no ring at size {size:?}");
                std::thread::yield_now();
            }
        };
        let (generation, old_reader, id) = wait_ring((12, 6));
        let old_lease = old_reader.lease_latest().unwrap();
        assert_eq!(old_lease.source_sequence, 42);
        assert_eq!(old_lease.scene_revision, Some(5000));
        assert_eq!(old_lease.held_total_ms, Some(967));
        let captured_at = old_lease.captured_at_micros;
        let age = videorc_preview_ring::now_micros().saturating_sub(captured_at);
        assert!(age < 9_000_000, "aged from its last confirmation: {age} us");

        service.set_target_size(8, 4);
        let (resized, reader, _) = wait_ring((8, 4));
        assert_eq!(resized, generation + 1);
        let lease = reader.lease_latest().unwrap();
        assert_eq!(lease.source_sequence, 42);
        assert_eq!(lease.scene_revision, Some(5000));
        assert_eq!(lease.held_total_ms, Some(967));
        assert_eq!(lease.captured_at_micros, captured_at);
        assert_eq!(&lease.pixels()[..4], &[130, 130, 130, 255]);
        assert_eq!(&old_lease.pixels()[..4], &[130, 130, 130, 255]);
        drop(old_lease);
        assert!(matches!(
            old_reader.wait_newer(id, Duration::from_secs(5)),
            videorc_preview_ring::Wait::Retired
        ));

        service.clear_target_size();
        let (cleared, reader, _) = wait_ring((16, 8));
        assert_eq!(cleared, resized + 1);
        let lease = reader.lease_latest().unwrap();
        assert_eq!(lease.source_sequence, 42);
        assert_eq!(lease.scene_revision, Some(5000));
        assert_eq!(lease.held_total_ms, Some(967));
        assert_eq!(lease.captured_at_micros, captured_at);
    }

    /// Clips, a recording or a stream has every frame drawn: the app is given
    /// only the ones that look different, or are of another scene.
    #[test]
    fn the_app_gets_no_picture_it_already_has() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let service = Arc::new(PreviewCpuRingService::default());
        let readback = Arc::new(CpuPreviewReadback::default());
        let picker_store = store.clone();
        let (_, _owner) = service
            .open_with(
                12,
                Some(DisplayDemand::default()),
                Box::new(move || Some(picker_store.clone())),
                // Scene 5000 up to frame 9, 5001 from frame 10.
                Some(Box::new(|sequence| Some(5000 + sequence / 10))),
                Some(readback.clone()),
                WriterOptions {
                    viewport_scaling: false,
                    unchanged: UnchangedPictures::enabled_for_test(HeldTotal::default()),
                },
            )
            .unwrap();
        let wait_until = |what: &str, done: &dyn Fn(&PreviewCpuRingStatus) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let status = service.status();
                if done(&status) {
                    break status;
                }
                assert!(Instant::now() < deadline, "{what}: {status:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let publish = |sequence: u64, fill: u8| {
            store.lock().unwrap().publish(
                sequence,
                8,
                4,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                Instant::now(),
                vec![fill; i420_len(8, 4)],
            );
            service.notify_frame();
        };
        publish(1, 128);
        // The status reads the ring before the count, so it can have the count
        // of a frame whose ring it missed.
        let ring = wait_until("the first picture", &|status| {
            status.frames_written == 1 && status.ring.is_some()
        })
        .ring
        .unwrap();
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();

        let idle = service.status().frames_idle;
        publish(2, 128);
        let status = wait_until("the same picture", &|status| status.frames_idle > idle);
        assert_eq!(status.frames_written, 1, "the app has it already");
        assert_eq!(reader.latest_frame_id(), 1);

        publish(3, 16);
        wait_until("a new picture", &|status| status.frames_written == 2);
        assert_eq!(reader.lease_latest().unwrap().source_sequence, 3);

        // The same pixels, but the app waits to see scene 5001.
        publish(10, 16);
        wait_until("a new scene", &|status| status.frames_written == 3);
        assert_eq!(reader.lease_latest().unwrap().scene_revision, Some(5001));

        // A D3D11 session's frames, read back: the same rule.
        let read_back = |sequence: u64, source_live: bool| {
            readback.publish(ReadbackFrame {
                id: 0,
                sequence,
                width: 8,
                height: 4,
                bgra: vec![200; 8 * 4 * 4],
                at_ring_size: false,
                scene_revision: Some(5001),
                source_live,
                captured_at: Instant::now(),
            });
        };
        read_back(40, false);
        wait_until("a read-back picture", &|status| status.frames_written == 4);
        let idle = service.status().frames_idle;
        read_back(41, false);
        let status = wait_until("the same, read back", &|status| status.frames_idle > idle);
        assert_eq!(status.frames_written, 4);
        read_back(42, true);
        wait_until("live sources", &|status| status.frames_written == 5);
        assert_eq!(reader.lease_latest().unwrap().source_live, Some(true));
    }

    /// The compositor goes quiet right after a picture that was held here: the
    /// app gets that one 900 ms after the last, not at the compositor's next
    /// heartbeat up to 1.9 s later. Ticked by hand, so no clock decides.
    #[test]
    fn a_picture_held_before_the_compositor_went_quiet_is_written_in_time() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The ring's clock starts with its first use on Windows.
        videorc_preview_ring::now_micros();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let publish = |sequence, ms| {
            store.lock().unwrap().publish(
                sequence,
                8,
                4,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                at(ms),
                vec![128; i420_len(8, 4)],
            );
        };
        let held_total = HeldTotal::default();
        let picker_store = store.clone();
        let mut writer = Writer::new(
            Arc::new(Shared::default()),
            Box::new(move || Some(picker_store.clone())),
            Some(Box::new(|_| Some(5000))),
            None,
            WriterOptions {
                viewport_scaling: false,
                unchanged: UnchangedPictures::enabled_for_test(held_total.clone()),
            },
        );
        writer.generation = 700;
        publish(1, 0);
        writer.tick(at(0));
        let reader = videorc_preview_ring::RingReader::open(writer.ring.as_ref().unwrap().handle())
            .expect("the ring");
        assert_eq!(reader.latest_frame_id(), 1);
        assert_eq!(reader.held_sequence(1), None);

        publish(2, 100);
        writer.tick(at(100));
        assert_eq!(reader.latest_frame_id(), 1, "the app has it already");
        assert_eq!(reader.held_sequence(1), Some(2));
        writer.tick(at(899));
        assert_eq!(reader.latest_frame_id(), 1);

        // The compositor holds frame 2 from here on, and counts it.
        held_total.add(Duration::from_millis(800));
        // Its stamp is an age, so 900 ms has to be in the past.
        std::thread::sleep(at(900).saturating_duration_since(Instant::now()));
        writer.tick(at(900));
        assert_eq!(reader.latest_frame_id(), 2);
        let lease = reader.lease_latest().unwrap();
        assert_eq!(lease.source_sequence, 2);
        assert_eq!(lease.scene_revision, Some(5000));
        let age_ms = (videorc_preview_ring::now_micros() - lease.captured_at_micros) / 1000;
        let since = at(900).elapsed().as_millis() as u64;
        assert!(
            age_ms.abs_diff(since) < 400,
            "right until 900 ms, so aged from there: {age_ms} ms, not {since}"
        );
        drop(lease);

        // Written once; the compositor's own heartbeat is next.
        writer.tick(at(1_800));
        writer.tick(at(1_849));
        assert_eq!(reader.latest_frame_id(), 2);
        publish(3, 1_850);
        writer.tick(at(1_850));
        assert_eq!(reader.latest_frame_id(), 3);
    }

    /// Plan 260 D17/R2: during a Windows D3D11 session the compositor's
    /// frames carry no pixels; the session's Preview, read back, is written
    /// instead (halved above 1280 wide), and the ring goes back to the
    /// compositor once the read-back stops.
    #[test]
    fn a_d3d11_sessions_read_back_preview_is_written_in_the_compositors_place() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let (width, height) = (8_u32, 4_u32);
        store.lock().unwrap().publish(
            1,
            width,
            height,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            Instant::now(),
            vec![128; i420_len(width, height)],
        );
        let readback = Arc::new(CpuPreviewReadback::default());
        let service = Arc::new(PreviewCpuRingService::default());
        let picker_store = store.clone();
        let (_, owner) = service
            .open(
                9,
                DisplayDemand::default(),
                Box::new(move || Some(picker_store.clone())),
                Box::new(|_| None),
                Some(readback.clone()),
                HeldTotal::default(),
            )
            .unwrap();
        assert!(
            readback.wanted(),
            "the Preview's ring asks for the read-back"
        );
        let wait_ring = |width: u32| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(ring) = service.status().ring
                    && ring.width == width
                {
                    break ring;
                }
                assert!(Instant::now() < deadline, "no {width}-wide ring within 5 s");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_ring(8);

        // The session's 1282x4 Preview (blue-green): a 641x2 ring.
        let mut bgra = Vec::new();
        for _ in 0..1282 * 4 {
            bgra.extend_from_slice(&[200, 100, 0, 255]);
        }
        readback.publish(ReadbackFrame {
            id: 0,
            sequence: 40,
            width: 1282,
            height: 4,
            bgra,
            at_ring_size: false,
            scene_revision: Some(77),
            source_live: false,
            captured_at: Instant::now(),
        });
        let ring = wait_ring(641);
        assert_eq!(ring.height, 2);
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();
        assert!(matches!(
            reader.wait_newer(0, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(_)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 40);
            assert_eq!(leased.scene_revision, Some(77));
            assert_eq!(leased.source_live, Some(false));
            // Counted only where the ring holds pictures itself.
            assert_eq!(leased.held_total_ms, cfg!(windows).then_some(0));
            assert_eq!(&leased.pixels()[..4], &[200, 100, 0, 255]);
        }

        // A frame the GPU already halved, still wider than 1280 (a 4K
        // program's 1920 wide), is copied as it is: the ring takes its own
        // size, not half of it.
        let mut halved = Vec::new();
        for _ in 0..1300 * 2 {
            halved.extend_from_slice(&[10, 20, 30, 255]);
        }
        readback.publish(ReadbackFrame {
            id: 0,
            sequence: 41,
            width: 1300,
            height: 2,
            bgra: halved,
            at_ring_size: true,
            scene_revision: Some(78),
            source_live: true,
            captured_at: Instant::now(),
        });
        let ring = wait_ring(1300);
        assert_eq!(ring.height, 2);
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();
        assert!(matches!(
            reader.wait_newer(0, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(_)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 41);
            assert_eq!(leased.scene_revision, Some(78));
            assert_eq!(&leased.pixels()[..4], &[10, 20, 30, 255]);
            let pixels = leased.pixels();
            assert_eq!(&pixels[pixels.len() - 4..], &[10, 20, 30, 255]);
        }

        // A compositor frame while the read-back is fresh is not written:
        // the ring keeps the session's size.
        store.lock().unwrap().publish(
            2,
            width,
            height,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            Instant::now(),
            vec![16; i420_len(width, height)],
        );
        let idle_before = service.status().frames_idle;
        service.notify_frame();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = service.status();
            assert_eq!(status.ring.map(|ring| ring.width), Some(1300));
            if status.frames_idle > idle_before {
                break;
            }
            assert!(Instant::now() < deadline, "writer did not handle the wake");
            std::thread::yield_now();
        }

        // The session ends: once the read-back is stale the compositor's
        // newest frame is written again.
        readback.clear();
        service.notify_frame();
        wait_ring(8);
        drop(owner);
        assert!(!readback.wanted(), "the close let go of the read-back");
    }

    #[test]
    fn old_playback_ring_keeps_the_decoder_resolution_on_linux() {
        let store = Arc::new(StdMutex::new(FrameStore::new(2)));
        publish_i420(&store, 1, 1920, 1080);
        let service = Arc::new(PreviewCpuRingService::default());
        let (_, _owner) = service
            .open_without_demand(1, Box::new(move || Some(store.clone())))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let ring = loop {
            let status = service.status();
            if status.frames_written > 0 {
                break status.ring.unwrap();
            }
            assert!(Instant::now() < deadline, "no playback frame within 5 s");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((ring.width, ring.height), (1920, 1080));
    }

    #[test]
    fn old_the_writer_publishes_the_stores_cpu_frames_and_retires_on_close() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let (width, height) = (8_u32, 4_u32);
        let publish = |sequence: u64, fill: u8| {
            let bytes = vec![fill; i420_len(width, height)];
            store.lock().unwrap().publish_with_metadata(
                sequence,
                width,
                height,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                // Held for 967 ms between the two.
                CompositorFrameExportHandle::default().with_held_total_ms(if sequence == 2 {
                    967
                } else {
                    0
                }),
                Instant::now(),
                bytes,
            );
        };
        publish(1, 128);
        let service = Arc::new(PreviewCpuRingService::default());
        let demand = DisplayDemand::default();
        let picker_store = store.clone();
        let (status, owner) = service
            .open(
                7,
                demand.clone(),
                Box::new(move || Some(picker_store.clone())),
                // Frame 1 was drawn from scene 5000, frame 2 from none known.
                Box::new(|sequence| (sequence == 1).then_some(5000)),
                None,
                HeldTotal::default(),
            )
            .unwrap();
        assert!(status.open);
        assert!(demand.view().demanded, "an open ring demands pixels");
        // The thread's first tick runs at once; the ring appears with the
        // frame's size.
        let deadline = Instant::now() + Duration::from_secs(5);
        let ring = loop {
            if let Some(ring) = service.status().ring {
                break ring;
            }
            assert!(Instant::now() < deadline, "no ring within 5 s");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((ring.width, ring.height, ring.stride), (8, 4, 32));
        assert_eq!(ring.pixel_format, "bgra8");
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();
        assert!(matches!(
            reader.wait_newer(0, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(1)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 1);
            assert_eq!(leased.scene_revision, Some(5000));
            assert_eq!(leased.held_total_ms, Some(0));
            // Y=U=V=128 is mid grey in video range: 1.1644*112 = 130.4.
            assert_eq!(&leased.pixels()[..4], &[130, 130, 130, 255]);
        }
        // A second frame wakes the thread through the tick notify.
        publish(2, 16);
        service.notify_frame();
        assert!(matches!(
            reader.wait_newer(1, Duration::from_secs(5)),
            videorc_preview_ring::Wait::NewFrame(2)
        ));
        {
            let leased = reader.lease_latest().unwrap();
            assert_eq!(leased.source_sequence, 2);
            assert_eq!(leased.scene_revision, None);
            // Known without the evidence: that lookup fails while the
            // compositor's lock is busy.
            assert_eq!(leased.held_total_ms, Some(967));
            // Y=U=V=16: black luma, chroma at -112 each: G = 0.2132*112 +
            // 0.5329*112 = 83.6 (the float reference rounds to 84).
            assert_eq!(&leased.pixels()[..4], &[0, 84, 0, 255]);
        }
        // The writer publishes a frame before it counts it, so a reader can
        // see frame 2 a moment before the status does: wait for the count.
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            let status = service.status();
            if status.frames_written >= 2 || Instant::now() >= deadline {
                break status;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.frames_written, 2);
        assert_eq!(status.rings_created, 1);
        assert_eq!(status.last_source_sequence, Some(2));
        // Another owner is refused; the same owner gets the status.
        assert!(
            service
                .open(
                    8,
                    DisplayDemand::default(),
                    Box::new(|| None),
                    Box::new(|_| None),
                    None,
                    HeldTotal::default(),
                )
                .is_err()
        );
        drop(owner);
        assert!(!service.is_open());
        assert!(
            !demand.view().demanded,
            "the close released the display demand"
        );
        assert!(matches!(
            reader.wait_newer(2, Duration::from_secs(5)),
            videorc_preview_ring::Wait::Retired
        ));
    }

    #[test]
    fn old_the_app_gets_no_picture_it_already_has() {
        let _one_ring = RING_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let store: CompositorFrameStore = Arc::new(StdMutex::new(FrameStore::new(2)));
        let service = Arc::new(PreviewCpuRingService::default());
        let readback = Arc::new(CpuPreviewReadback::default());
        let picker_store = store.clone();
        let (_, _owner) = service
            .open_with(
                12,
                Some(DisplayDemand::default()),
                Box::new(move || Some(picker_store.clone())),
                // Scene 5000 up to frame 9, 5001 from frame 10.
                Some(Box::new(|sequence| Some(5000 + sequence / 10))),
                Some(readback.clone()),
                WriterOptions {
                    viewport_scaling: false,
                    unchanged: UnchangedPictures::enabled_for_test(HeldTotal::default()),
                },
            )
            .unwrap();
        let wait_until = |what: &str, done: &dyn Fn(&PreviewCpuRingStatus) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let status = service.status();
                if done(&status) {
                    break status;
                }
                assert!(Instant::now() < deadline, "{what}: {status:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let publish = |sequence: u64, fill: u8| {
            store.lock().unwrap().publish(
                sequence,
                8,
                4,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                Instant::now(),
                vec![fill; i420_len(8, 4)],
            );
            service.notify_frame();
        };
        publish(1, 128);
        let ring = wait_until("the first picture", &|status| status.frames_written == 1)
            .ring
            .unwrap();
        let reader = videorc_preview_ring::RingReader::open(&videorc_preview_ring::RingHandle {
            kind: videorc_preview_ring::handle_kind(&ring.handle_kind).unwrap(),
            name: ring.handle.clone(),
            bytes: ring.bytes,
        })
        .unwrap();

        let idle = service.status().frames_idle;
        publish(2, 128);
        let status = wait_until("the same picture", &|status| status.frames_idle > idle);
        assert_eq!(status.frames_written, 1, "the app has it already");
        assert_eq!(reader.latest_frame_id(), 1);

        publish(3, 16);
        wait_until("a new picture", &|status| status.frames_written == 2);
        assert_eq!(reader.lease_latest().unwrap().source_sequence, 3);

        // The same pixels, but the app waits to see scene 5001.
        publish(10, 16);
        wait_until("a new scene", &|status| status.frames_written == 3);
        assert_eq!(reader.lease_latest().unwrap().scene_revision, Some(5001));

        // A D3D11 session's frames, read back: the same rule.
        let read_back = |sequence: u64, source_live: bool| {
            readback.publish(ReadbackFrame {
                id: 0,
                sequence,
                width: 8,
                height: 4,
                bgra: vec![200; 8 * 4 * 4],
                at_ring_size: false,
                scene_revision: Some(5001),
                source_live,
                captured_at: Instant::now(),
            });
        };
        read_back(40, false);
        wait_until("a read-back picture", &|status| status.frames_written == 4);
        let idle = service.status().frames_idle;
        read_back(41, false);
        let status = wait_until("the same, read back", &|status| status.frames_idle > idle);
        assert_eq!(status.frames_written, 4);
        read_back(42, true);
        wait_until("live sources", &|status| status.frames_written == 5);
        assert_eq!(reader.lease_latest().unwrap().source_live, Some(true));
    }

    /// Trial only, never merged. Runs each test ten times in a process of its
    /// own, with a sleep planted at one of the two gaps.
    #[test]
    fn ring_trial_old_tests_fail_and_new_tests_pass() {
        let module = module_path!().split_once("::").unwrap().1;
        let run = |gap: &str, args: &[&str]| {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .env("TRIAL_GAP", gap)
                .args(args)
                .output()
                .unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            (output.status.success(), text)
        };
        let writer = "the_writer_publishes_the_stores_cpu_frames_and_retires_on_close";
        let playback = "playback_ring_keeps_the_decoder_resolution_on_linux";
        let pictures = "the_app_gets_no_picture_it_already_has";
        let mut wrong = Vec::new();
        for (gap, test) in [
            ("stores", writer),
            ("status", playback),
            ("status", pictures),
            ("none", writer),
            ("none", playback),
            ("none", pictures),
        ] {
            for age in ["old_", ""] {
                let name = format!("{module}::{age}{test}");
                let mut passed = 0;
                let mut why = String::new();
                for _ in 0..10 {
                    let (ok, text) = run(gap, &["--exact", &name]);
                    assert!(
                        text.contains("running 1 test"),
                        "{name} did not run: {text}"
                    );
                    passed += usize::from(ok);
                    if let (false, Some(at)) = (ok, text.find("panicked at")) {
                        why = text[at..].lines().take(4).collect::<Vec<_>>().join(" | ");
                    }
                }
                println!("TRIAL gap={gap} {age}{test}: {passed} of 10 passed {why}");
                let expected = if age == "old_" && gap != "none" {
                    0
                } else {
                    10
                };
                if passed != expected {
                    wrong.push(format!("gap={gap} {name}: {passed}, expected {expected}"));
                }
            }
        }
        for gap in ["none", "stores"] {
            let all = format!("{module}::");
            let (ok, text) = run(gap, &[&all, "--skip", "old_", "--skip", "ring_trial_"]);
            let result = text.lines().find(|line| line.starts_with("test result"));
            println!("TRIAL gap={gap} whole file: {result:?}");
            if !ok {
                wrong.push(format!("gap={gap} whole file: {text}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}

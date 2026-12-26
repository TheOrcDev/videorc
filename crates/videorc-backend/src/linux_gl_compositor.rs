//! Headless GLES scene compositor. All GL names, mappings and fences live on
//! one thread. Row zero in every texture represents the top of the picture,
//! including in clip space (logical top maps to GL's bottom at every pass).
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use glow::HasContext;

use crate::linux_vaapi::{ProbeQuarantine, render_node_candidates};
use crate::live_background::gl::{
    HeadlessGlesContext, UnmapBuffer, compositor_quarantine, is_software_renderer, link_program,
    pick_compositor_node,
};
use crate::protocol::LiveBackgroundStillReason;
use crate::scene_geometry::{
    CHROMA_KEY_REDUCTION_LEVEL_MAX, ChromaKeySpec, chroma_key_matte_cell, chroma_key_speck_cell,
    chroma_key_spill_cell,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuCompositorMode {
    Auto,
    Disabled,
}

impl GpuCompositorMode {
    fn parse(value: Option<&str>) -> Self {
        match value.unwrap_or("auto").trim().to_ascii_lowercase().as_str() {
            "auto" | "1" | "on" | "true" => Self::Auto,
            _ => Self::Disabled,
        }
    }
    pub(crate) fn from_env() -> Self {
        Self::parse(
            std::env::var("VIDEORC_LINUX_GPU_COMPOSITOR")
                .ok()
                .as_deref(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GpuFallbackReason {
    Disabled,
    ZeroCanvas,
    EditorChrome,
    NoHardware,
    Quarantined,
    SoftwareRenderer,
    ContextLost,
    InvalidInput,
}

impl GpuFallbackReason {
    /// Non-`None` only when an eligible hardware GLES path failed unexpectedly
    /// (reported as `CpuFallback`); disabled, unavailable, or ineligible paths
    /// stay on the expected `Cpu` backend.
    pub(crate) fn fallback_message(self) -> Option<&'static str> {
        match self {
            Self::ContextLost => Some("Linux GLES compositor lost its context"),
            Self::InvalidInput => Some("Linux GLES compositor rejected an eligible scene"),
            Self::Disabled
            | Self::ZeroCanvas
            | Self::EditorChrome
            | Self::NoHardware
            | Self::Quarantined
            | Self::SoftwareRenderer => None,
        }
    }
}

/// Pass the worker's startup/health result here so scene selection requires no
/// GL calls on the compositor thread.
pub(crate) fn preflight(
    mode: GpuCompositorMode,
    canvas: (u32, u32),
    editor_chrome: bool,
    hardware: Result<(), GpuFallbackReason>,
) -> Result<(), GpuFallbackReason> {
    if mode == GpuCompositorMode::Disabled {
        return Err(GpuFallbackReason::Disabled);
    }
    if canvas.0 == 0 || canvas.1 == 0 {
        return Err(GpuFallbackReason::ZeroCanvas);
    }
    if editor_chrome {
        return Err(GpuFallbackReason::EditorChrome);
    }
    hardware
}

#[derive(Clone, Copy)]
pub(crate) enum GpuLayerMask {
    None,
    RoundedRect { radius_px: f32 },
    Circle,
}

/// Affine adjustments in gamma-encoded RGB. Neutral settings are (0, 1, 1).
#[derive(Clone, Copy)]
pub(crate) struct GpuCameraLook {
    pub(crate) brightness: f32,
    pub(crate) contrast: f32,
    pub(crate) saturation: f32,
}

impl GpuCameraLook {
    fn key_bits(self) -> [u32; 3] {
        [
            self.brightness.to_bits(),
            self.contrast.to_bits(),
            self.saturation.to_bits(),
        ]
    }
}

/// GLES projection of `scene_geometry::ChromaKeySpec` plus reduction level.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GpuChromaKey {
    /// Unit `(cb, cr)` direction of the key color in centred BT.601 chroma
    /// space, or `None` when the key color is near-grey (nothing keys).
    pub(crate) key_dir: Option<[f32; 2]>,
    pub(crate) max_angle_rad: f32,
    pub(crate) band_rad: f32,
    pub(crate) spill: f32,
    pub(crate) spill_is_blue: bool,
    /// Kept UV box `[u_min, v_min, u_max, v_max]` in source texture space
    /// (mirror already resolved by `camera_chroma_key`).
    pub(crate) kept_uv: [f32; 4],
    pub(crate) reduction_level: u32,
}

impl GpuChromaKey {
    pub(crate) fn from_spec(spec: &ChromaKeySpec, reduction_level: u32) -> Self {
        Self {
            key_dir: spec.key_direction().map(|(cb, cr)| [cb as f32, cr as f32]),
            max_angle_rad: spec.max_angle_deg.to_radians() as f32,
            band_rad: spec.band_deg.to_radians() as f32,
            spill: spec.spill as f32,
            spill_is_blue: spec.spill_is_blue(),
            kept_uv: spec.edges.kept_uv().map(|v| v as f32),
            reduction_level: reduction_level.min(CHROMA_KEY_REDUCTION_LEVEL_MAX),
        }
    }

    fn is_valid(&self) -> bool {
        self.key_dir
            .is_none_or(|[cb, cr]| cb.is_finite() && cr.is_finite())
            && self.max_angle_rad.is_finite()
            && self.max_angle_rad >= 0.0
            && self.band_rad.is_finite()
            && self.band_rad >= 0.0
            && self.spill.is_finite()
            && (0.0..=1.0).contains(&self.spill)
            && self.kept_uv.iter().all(|v| v.is_finite())
            && self.kept_uv[0] >= 0.0
            && self.kept_uv[1] >= 0.0
            && self.kept_uv[2] <= 1.0
            && self.kept_uv[3] <= 1.0
            && self.kept_uv[0] <= self.kept_uv[2]
            && self.kept_uv[1] <= self.kept_uv[3]
            && self.reduction_level <= CHROMA_KEY_REDUCTION_LEVEL_MAX
    }

    pub(crate) fn key_bits(&self) -> [u32; 11] {
        let [cb, cr] = self.key_dir.unwrap_or([0.0, 0.0]);
        [
            cb.to_bits(),
            cr.to_bits(),
            self.max_angle_rad.to_bits(),
            self.band_rad.to_bits(),
            self.spill.to_bits(),
            u32::from(self.spill_is_blue),
            self.kept_uv[0].to_bits(),
            self.kept_uv[1].to_bits(),
            self.kept_uv[2].to_bits(),
            self.kept_uv[3].to_bits(),
            self.reduction_level,
        ]
    }
}

#[derive(Clone)]
pub(crate) struct GpuTextureSource {
    pub(crate) source_key: u64,
    pub(crate) frame_id: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) is_bgra: bool,
    pub(crate) pixels: Arc<dyn AsRef<[u8]> + Send + Sync>,
}

#[derive(Clone)]
pub(crate) struct GpuLayer {
    pub(crate) source: GpuTextureSource,
    /// x, y, width, height in top-down canvas pixels.
    pub(crate) dest_rect: [i32; 4],
    /// Origin and extent in top-down source pixels, before normalization.
    pub(crate) src_pixel_rect: [f64; 4],
    /// Drawn 1:1 with nothing done to it: the processor copies such a layer and
    /// asks no rule which column or row to read.
    pub(crate) copied: bool,
    pub(crate) mirror_x: bool,
    pub(crate) bilinear: bool,
    pub(crate) mask: GpuLayerMask,
    pub(crate) camera_look: Option<GpuCameraLook>,
    pub(crate) chroma_key: Option<GpuChromaKey>,
    pub(crate) opaque: bool,
    pub(crate) premultiplied_alpha: bool,
}

pub(crate) struct GpuCompositeRequest {
    pub(crate) canvas_width: u32,
    pub(crate) canvas_height: u32,
    pub(crate) background_rgba: [u8; 4],
    pub(crate) layers: Vec<GpuLayer>,
    pub(crate) preview_size: Option<(u32, u32)>,
    /// Match the CPU scene blit's pixel origins, alpha threshold and co-sited chroma.
    pub(crate) cpu_scene_sampling: bool,
    pub(crate) privacy_generation: u64,
    /// How long all waits for the chip inside this picture may take together,
    /// if it is shown.
    pub(crate) may_wait: Duration,
    pub(crate) output_i420: Vec<u8>,
    pub(crate) output_preview_bgra: Option<Vec<u8>>,
}

impl GpuCompositeRequest {
    pub(crate) fn scene(
        canvas: (u32, u32),
        layers: Vec<GpuLayer>,
        privacy_generation: u64,
        max_size: u32,
        bytes: &mut Vec<u8>,
    ) -> Option<Self> {
        if !valid_texture_size(canvas, max_size)
            || layers.iter().any(|layer| {
                !valid_texture_size((layer.source.width, layer.source.height), max_size)
            })
        {
            return None;
        }
        Some(Self {
            canvas_width: canvas.0,
            canvas_height: canvas.1,
            background_rgba: [0, 0, 0, 255],
            layers,
            preview_size: None,
            cpu_scene_sampling: true,
            privacy_generation,
            may_wait: COMMAND_TIMEOUT,
            output_i420: std::mem::take(bytes),
            output_preview_bgra: None,
        })
    }
}

pub(crate) struct GpuCompositeOutput {
    pub(crate) i420: Vec<u8>,
    #[cfg_attr(not(test), allow(dead_code, reason = "optional preview readback"))]
    pub(crate) preview_bgra: Option<Vec<u8>>,
    pub(crate) upload_us: u64,
    pub(crate) render_us: u64,
    pub(crate) readback_us: u64,
    /// Of that, how long the chip was waited for. The rest is the thread's own
    /// work, which takes longer when it gets no core.
    pub(crate) waited: Duration,
    pub(crate) cache_hits: usize,
    pub(crate) cache_misses: usize,
}

const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
const FENCE_TIMEOUT: Duration = Duration::from_millis(250);
/// Time for practice pictures before the chip rests: for one that does not
/// come, and for slow ones together.
pub(crate) const PRACTICE_LIMIT: Duration = Duration::from_secs(5);
/// A practice picture slower than this is a slow chip, however slow the
/// processor is: one wait inside a shown picture may take 250 ms. Not much
/// less, as the processor draws beside it, and on a busy machine both are slow
/// for the same reason.
pub(crate) const PRACTICE_SLOW: Duration = Duration::from_millis(200);
/// A practice picture waits in slices of this, and looks in between whether
/// it is still wanted. The driver's own limit is 2.1 s in one go.
const PRACTICE_SLICE: Duration = Duration::from_millis(100);
const TEARDOWN_TIMEOUT: Duration = Duration::from_millis(500);

#[cfg(test)]
static HARDWARE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Explicit opt-in gate for tests that touch live Linux GLES hardware: requires
/// a known-safe device pin (`VIDEORC_LINUX_GPU_COMPOSITOR_DEVICE`) and an
/// isolated writable quarantine profile (never the developer's real profile).
#[cfg(test)]
pub(crate) fn hardware_test_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
    use crate::linux_vaapi::{ProbeQuarantine, parse_device_pin};
    use crate::live_background::gl::COMPOSITOR_DEVICE_PIN;

    let pin = std::env::var(COMPOSITOR_DEVICE_PIN).ok();
    let Ok(Some(_)) = parse_device_pin(pin.as_deref()) else {
        eprintln!(
            "SKIP Linux GLES hardware test (set {COMPOSITOR_DEVICE_PIN}=/dev/dri/renderD* to opt in)"
        );
        return None;
    };
    let profile_dir = ProbeQuarantine::default_directory();
    let machine_db = crate::storage::platform_default_database_path();
    if profile_dir.parent().is_some() && profile_dir.parent() == machine_db.parent() {
        eprintln!(
            "SKIP Linux GLES hardware test (refusing to use the real profile directory {})",
            profile_dir.display()
        );
        return None;
    }
    let guard = HARDWARE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let quarantine_dir = profile_dir.with_file_name("linux-gpu-compositor");
    let write_check = quarantine_dir.join(".write-check");
    if let Err(error) = std::fs::create_dir_all(&quarantine_dir)
        .and_then(|_| std::fs::write(&write_check, b""))
        .and_then(|_| std::fs::remove_file(&write_check))
    {
        eprintln!(
            "SKIP Linux GLES hardware test (isolated profile {} is not writable: {error})",
            quarantine_dir.display()
        );
        return None;
    }
    Some(guard)
}

/// Tracks in-flight worker teardown independently of the render thread so
/// normal stop stays bounded and a stalled driver teardown cannot be bypassed
/// by a replacement worker reopening EGL.
#[derive(Debug, Default)]
struct CleanupTracker {
    in_flight: Mutex<usize>,
    finished: Condvar,
}

impl CleanupTracker {
    fn acquire(self: &Arc<Self>, timeout: Duration) -> Option<WorkerLease> {
        let deadline = Instant::now() + timeout;
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *in_flight > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (guard, result) = self
                .finished
                .wait_timeout(in_flight, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            in_flight = guard;
            if result.timed_out() && *in_flight > 0 {
                return None;
            }
        }
        *in_flight += 1;
        Some(WorkerLease {
            tracker: Arc::clone(self),
        })
    }
}

struct WorkerLease {
    tracker: Arc<CleanupTracker>,
}

impl Drop for WorkerLease {
    fn drop(&mut self) {
        let mut in_flight = self
            .tracker
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *in_flight = in_flight.saturating_sub(1);
        self.tracker.finished.notify_all();
    }
}

static COMPOSITOR_CLEANUP: LazyLock<Arc<CleanupTracker>> = LazyLock::new(Default::default);

/// How many workers have a probe sentinel armed: from before the driver is
/// opened until the first picture, or until the worker is gone.
#[derive(Debug, Default)]
struct ArmedProbes {
    state: Mutex<ArmedState>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct ArmedState {
    armed: usize,
    ending: bool,
}

impl ArmedProbes {
    fn lock(&self) -> std::sync::MutexGuard<'_, ArmedState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `None` once the engine is ending: no sentinel is armed any more.
    fn arm(self: &Arc<Self>) -> Option<Armed> {
        let mut state = self.lock();
        if state.ending {
            return None;
        }
        state.armed += 1;
        Some(Armed(Arc::clone(self)))
    }

    /// Refuse new ones and wait for the others. False when one is left.
    fn end(&self, limit: Duration) -> bool {
        let mut state = self.lock();
        state.ending = true;
        let (state, _) = self
            .changed
            .wait_timeout_while(state, limit, |state| state.armed > 0)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.armed == 0
    }
}

struct Armed(Arc<ArmedProbes>);

impl Drop for Armed {
    fn drop(&mut self) {
        self.0.lock().armed -= 1;
        self.0.changed.notify_all();
    }
}

static ARMED_PROBES: LazyLock<Arc<ArmedProbes>> = LazyLock::new(Default::default);

/// How often the user got a chip back that was locked out.
static RELEASES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn releases() -> u64 {
    RELEASES.load(Ordering::Relaxed)
}

/// With the Preview closed nobody has asked for the chip since the engine
/// started, so what the last one left behind is still to be judged.
fn adopt_what_was_left(quarantine: &ProbeQuarantine) {
    if let Err(error) = quarantine.adopt_stale_sentinel() {
        tracing::warn!(%error, "Could not adopt the compositor probe sentinel");
    }
}

/// Whether a chip of this computer is left alone because a probe of it never
/// came back, and asking for it again can change that: only the compositor's
/// own list counts, not what a hardware encoder's probe found.
pub(crate) fn locked_out() -> bool {
    let quarantine = compositor_quarantine();
    adopt_what_was_left(&quarantine);
    let entries = quarantine.quarantined();
    !entries.is_empty()
        && render_node_candidates(Path::new("/dev/dri"), Path::new("/sys/class/drm"))
            .iter()
            .any(|node| entries.iter().any(|entry| entry.matches(node)))
}

/// The user asks for the chip again: open it, draw one picture and close it,
/// here and now. With the Preview closed the next picture is the first one of
/// a recording, which a computer that freezes would take with it. True when
/// the chip drew it; otherwise it is locked out as before.
pub(crate) fn try_again() -> std::io::Result<bool> {
    let quarantine = compositor_quarantine();
    adopt_what_was_left(&quarantine);
    let entries = quarantine.release_all()?;
    if entries.is_empty() {
        return Ok(true); // Nothing keeps it away.
    }
    tracing::info!("The user asked for the graphics chip again");
    match LinuxGlCompositor::draw_one_picture() {
        Ok(()) => {
            RELEASES.fetch_add(1, Ordering::Relaxed);
            tracing::info!("The graphics chip works again");
            Ok(true)
        }
        Err(failure) => {
            tracing::warn!(?failure, "The graphics chip stays locked out");
            quarantine.put_back(entries)?;
            Ok(false)
        }
    }
}

/// The last thing the engine does with the chip, after every run has ended. A
/// probe sentinel that outlives the engine locks the chip out at the next
/// start, so a worker that is opening or closing gets the time to clear its
/// own. The end of a run does not wait for that: a run that takes 2 s to end
/// has the next recording refused.
pub(crate) fn leave_no_probe_behind() {
    if !ARMED_PROBES.end(STARTUP_TIMEOUT + TEARDOWN_TIMEOUT) {
        tracing::warn!("The graphics chip did not answer before the engine ended");
    }
}

/// Which limit the graphics chip passed, as the log names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChipLimit {
    /// The waits inside a picture that is shown: one of them
    /// ([`FENCE_TIMEOUT`]), or all ([`GpuCompositeRequest::may_wait`]).
    Wait,
    /// A whole picture ([`COMMAND_TIMEOUT`]).
    Picture,
    /// None by itself, but several shown pictures were late.
    Late,
    /// Opening a worker ([`STARTUP_TIMEOUT`]).
    Start,
    /// Practice pictures of a worker that is not used yet ([`PRACTICE_LIMIT`]).
    Practice,
    /// No limit: the driver refused something.
    Error,
}

impl ChipLimit {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::Picture => "picture",
            Self::Late => "late",
            Self::Start => "start",
            Self::Practice => "practice",
            Self::Error => "error",
        }
    }
}

/// Why the graphics chip was left, and how long that took to find out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChipLoss {
    pub(crate) limit: ChipLimit,
    pub(crate) waited: Duration,
    pub(crate) detail: Option<String>,
}

impl ChipLoss {
    pub(crate) fn new(limit: ChipLimit, waited: Duration) -> Self {
        Self {
            limit,
            waited,
            detail: None,
        }
    }

    pub(crate) fn error(detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ..Self::new(ChipLimit::Error, Duration::ZERO)
        }
    }
}

/// A worker that did not start: for good, or this time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OpenFailure {
    /// There is nothing to try again: switched off, no usable chip, or a chip
    /// that is locked out.
    Final(GpuFallbackReason),
    Lost(ChipLoss),
}

/// What became of a practice picture. The picture itself never leaves the
/// worker.
#[derive(Debug)]
pub(crate) struct PracticeAnswer {
    /// Until its last byte was read back: from handing it over, or from the
    /// end of the picture before it.
    pub(crate) took: Duration,
    pub(crate) outcome: PracticeOutcome,
    /// The last one of those that were asked for together.
    pub(crate) last: bool,
}

/// What a look at a practising worker finds.
#[derive(Debug)]
pub(crate) enum PracticeNews {
    Waiting,
    Answer(PracticeAnswer),
    /// It stopped before the last one, as it was told to clear its pictures.
    Over,
}

#[derive(Debug)]
pub(crate) enum PracticeOutcome {
    Drawn,
    /// This one scene cannot be drawn; it says nothing about the chip.
    Rejected,
    Lost(ChipLoss),
}

/// Nobody waits for a practice picture, so a slow one is only slow.
fn practice_outcome(drawn: Result<(), RenderFault>, took: Duration) -> PracticeOutcome {
    match drawn {
        Ok(()) => PracticeOutcome::Drawn,
        Err(RenderFault::Wait(_)) => {
            PracticeOutcome::Lost(ChipLoss::new(ChipLimit::Practice, took))
        }
        Err(fault) => fault
            .into_loss()
            .map_or(PracticeOutcome::Rejected, PracticeOutcome::Lost),
    }
}

/// How long a picture may wait for the chip.
#[derive(Debug)]
enum ChipWait {
    /// One that is shown: [`FENCE_TIMEOUT`] for a wait, and a limit for all of
    /// them, as a recording cannot wait for it. Only waiting counts: a thread
    /// that gets no core says nothing about the chip.
    Shown {
        may_wait: Duration,
        waited: Cell<Duration>,
    },
    /// A practice picture: until [`PRACTICE_LIMIT`] after it was handed over,
    /// all its waits together, or until its worker is let go: the engine may
    /// be ending, and waits for its sentinel ([`leave_no_probe_behind`]).
    Practice {
        asked_at: Instant,
        let_go: Arc<AtomicBool>,
    },
}

impl ChipWait {
    fn shown(may_wait: Duration) -> Self {
        Self::Shown {
            may_wait,
            waited: Cell::default(),
        }
    }

    /// Counted for a picture that is shown.
    fn waited(&self) -> Duration {
        match self {
            Self::Shown { waited, .. } => waited.get(),
            Self::Practice { .. } => Duration::ZERO,
        }
    }

    /// Ask `wait` for one slice after the other until the chip is done or the
    /// time is up.
    fn run(&self, mut wait: impl FnMut(Duration) -> u32) -> Result<(), RenderFault> {
        let started = Instant::now();
        loop {
            let slice = match self {
                Self::Shown { may_wait, waited } => {
                    may_wait.saturating_sub(waited.get()).min(FENCE_TIMEOUT)
                }
                Self::Practice { asked_at, .. } => PRACTICE_LIMIT
                    .saturating_sub(asked_at.elapsed())
                    .min(PRACTICE_SLICE),
            };
            let status = wait(slice);
            if let Self::Shown { waited, .. } = self {
                waited.set(waited.get() + started.elapsed());
            }
            match status {
                glow::ALREADY_SIGNALED | glow::CONDITION_SATISFIED => return Ok(()),
                glow::TIMEOUT_EXPIRED => {}
                status => {
                    return Err(format!("pixel-pack fence wait returned {status:#x}").into());
                }
            }
            let go_on = match self {
                Self::Shown { waited, .. } => {
                    return Err(RenderFault::Wait(waited.get()));
                }
                Self::Practice { asked_at, let_go } => {
                    !let_go.load(Ordering::Relaxed) && asked_at.elapsed() < PRACTICE_LIMIT
                }
            };
            if !go_on {
                return Err(RenderFault::Wait(started.elapsed()));
            }
        }
    }
}

impl PracticeRequest {
    /// Draw until the last one, or until one shows that the chip is not quick
    /// now. Only how each went is told; the pictures are dropped here. True
    /// once the chip was lost.
    fn run(
        mut self,
        mut draw: impl FnMut(&mut GpuCompositeRequest, ChipWait, bool) -> Result<(), RenderFault>,
    ) -> bool {
        let mut since = self.asked_at;
        for nth in 1..=self.pictures {
            let stopped =
                || self.cut.load(Ordering::Relaxed) || self.let_go.load(Ordering::Relaxed);
            if nth > 1 && stopped() {
                break;
            }
            let wait = ChipWait::Practice {
                asked_at: self.asked_at,
                let_go: self.let_go.clone(),
            };
            let drawn = draw(&mut self.scene, wait, nth == 1);
            let took = since.elapsed();
            since = Instant::now();
            let outcome = practice_outcome(drawn, took);
            let lost = matches!(outcome, PracticeOutcome::Lost(_));
            let last = nth == self.pictures
                || took > PRACTICE_SLOW
                || !matches!(outcome, PracticeOutcome::Drawn);
            let _ = self.reply.send(PracticeAnswer {
                took,
                outcome,
                last,
            });
            if last {
                return lost;
            }
        }
        false
    }
}

struct WorkerFailure {
    reason: GpuFallbackReason,
    recycled: Vec<u8>,
    loss: Option<ChipLoss>,
}

type WorkerResult = Result<GpuCompositeOutput, WorkerFailure>;
type CompositeResult = Result<GpuCompositeOutput, (GpuFallbackReason, Option<Vec<u8>>)>;
enum Command {
    Composite(GpuCompositeRequest, mpsc::Sender<WorkerResult>),
    Practise(PracticeRequest),
    Invalidate(mpsc::Sender<()>),
    Stop,
}

/// One scene, drawn `pictures` times one after the other.
struct PracticeRequest {
    scene: GpuCompositeRequest,
    pictures: u32,
    asked_at: Instant,
    /// The worker was let go.
    let_go: Arc<AtomicBool>,
    /// Its sources have to be cleared: no other picture after this one.
    cut: Arc<AtomicBool>,
    reply: mpsc::Sender<PracticeAnswer>,
}

/// The practice pictures a worker has been asked for.
#[derive(Debug)]
struct Practice {
    answers: mpsc::Receiver<PracticeAnswer>,
    answered: bool,
    cut: Arc<AtomicBool>,
}

#[derive(Debug)]
pub(crate) struct LinuxGlCompositor {
    commands: Option<mpsc::SyncSender<Command>>,
    done: Option<mpsc::Receiver<()>>,
    worker: Option<JoinHandle<()>>,
    teardown_timeout: Duration,
    max_texture_size: u32,
    healthy: bool,
    loss: Option<ChipLoss>,
    practice: Option<Practice>,
    /// The clearing the worker has not got to yet.
    clearing: Option<mpsc::Receiver<()>>,
    /// Set when this handle goes: a practice picture stops waiting.
    let_go: Arc<AtomicBool>,
}

impl LinuxGlCompositor {
    /// Blocks for up to [`TEARDOWN_TIMEOUT`] plus [`STARTUP_TIMEOUT`]: never
    /// call it on the drawing thread, use [`Self::open_aside`].
    fn open() -> Result<Self, OpenFailure> {
        if GpuCompositorMode::from_env() == GpuCompositorMode::Disabled {
            return Err(OpenFailure::Final(GpuFallbackReason::Disabled));
        }
        Self::start()
    }

    /// Open a worker on a thread of its own, and have it practise on `scene`
    /// at once: the drawing thread may be busy with one picture for longer
    /// than all of that takes. A caller that stopped listening has the worker
    /// closed on that thread too.
    pub(crate) fn open_aside(
        scene: GpuCompositeRequest,
        pictures: u32,
    ) -> mpsc::Receiver<Result<Self, OpenFailure>> {
        Self::aside(move || {
            let mut worker = Self::open()?;
            worker.practise(scene, pictures);
            Ok(worker)
        })
    }

    fn aside(
        open: impl FnOnce() -> Result<Self, OpenFailure> + Send + 'static,
    ) -> mpsc::Receiver<Result<Self, OpenFailure>> {
        let (opened, answer) = mpsc::channel();
        // A thread that cannot be made drops `opened`, which the caller reads
        // as a start that failed.
        let _ = thread::Builder::new()
            .name("linux-gpu-open".into())
            .spawn(move || {
                let _ = opened.send(open());
            });
        answer
    }

    /// Whether the chip draws at all: the try of [`try_again`].
    fn draw_one_picture() -> Result<(), OpenFailure> {
        let mut worker = Self::open()?;
        let largest = worker.max_texture_size();
        let scene =
            GpuCompositeRequest::scene((1280, 720), Vec::new(), 0, largest, &mut Vec::new())
                .ok_or(OpenFailure::Final(GpuFallbackReason::NoHardware))?;
        worker.practise(scene, 1);
        let asked_at = Instant::now();
        loop {
            match worker.practice_news() {
                PracticeNews::Answer(PracticeAnswer {
                    outcome: PracticeOutcome::Drawn,
                    ..
                }) => return Ok(()),
                PracticeNews::Answer(PracticeAnswer {
                    outcome: PracticeOutcome::Lost(loss),
                    ..
                }) => {
                    worker.abandon();
                    return Err(OpenFailure::Lost(loss));
                }
                PracticeNews::Waiting if asked_at.elapsed() < STARTUP_TIMEOUT => {
                    thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    worker.abandon();
                    return Err(OpenFailure::Lost(ChipLoss::new(
                        ChipLimit::Practice,
                        asked_at.elapsed(),
                    )));
                }
            }
        }
    }

    fn start() -> Result<Self, OpenFailure> {
        Self::start_on(&COMPOSITOR_CLEANUP, run_worker)
    }

    fn start_on(
        cleanup: &Arc<CleanupTracker>,
        run: impl FnOnce(
            &mpsc::Sender<Result<u32, OpenFailure>>,
            mpsc::Receiver<Command>,
        ) -> Result<(), OpenFailure>
        + Send
        + 'static,
    ) -> Result<Self, OpenFailure> {
        // A worker stuck in the driver keeps its lease. Opening a second one
        // beside it is what this refuses.
        let Some(lease) = cleanup.acquire(TEARDOWN_TIMEOUT) else {
            return Err(OpenFailure::Lost(ChipLoss {
                detail: Some("the worker before it is still busy".into()),
                ..ChipLoss::new(ChipLimit::Start, TEARDOWN_TIMEOUT)
            }));
        };
        // A clearing and the picture after it: neither may find it full.
        let (commands, rx) = mpsc::sync_channel(2);
        let (ready, startup) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("linux-gpu-compositor".into())
            .spawn(move || {
                let outcome = run(&ready, rx);
                // Release the cleanup lease only after Renderer, EGL context,
                // and ArmedProbe have all finished dropping, and before telling
                // Drop/startup callers that teardown is done.
                drop(lease);
                let _ = done_tx.send(());
                if let Err(failure) = outcome {
                    let _ = ready.send(Err(failure));
                }
            })
            .map_err(|error| OpenFailure::Lost(ChipLoss::error(error.to_string())))?;
        // Until startup succeeds the handle is detached on error. EGL setup or
        // cleanup may still be inside the driver when the deadline expires;
        // `lease` stays held by the worker until it exits.
        let max_texture_size = startup
            .recv_timeout(STARTUP_TIMEOUT)
            .map_err(|_| OpenFailure::Lost(ChipLoss::new(ChipLimit::Start, STARTUP_TIMEOUT)))??;
        Ok(Self {
            commands: Some(commands),
            done: Some(done_rx),
            worker: Some(worker),
            teardown_timeout: TEARDOWN_TIMEOUT,
            max_texture_size,
            healthy: true,
            loss: None,
            practice: None,
            clearing: None,
            let_go: Arc::default(),
        })
    }

    pub(crate) fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    fn round_trip(
        &mut self,
        command: Command,
        reply: mpsc::Receiver<WorkerResult>,
    ) -> Result<WorkerResult, Option<Vec<u8>>> {
        let asked_at = Instant::now();
        let deadline = asked_at + COMMAND_TIMEOUT;
        let unsent = if self.healthy
            && let Some(commands) = self.commands.as_ref()
        {
            match commands.try_send(command) {
                Ok(()) => {
                    return reply
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .map_err(|error| {
                            self.healthy = false;
                            self.loss = Some(match error {
                                mpsc::RecvTimeoutError::Timeout => {
                                    ChipLoss::new(ChipLimit::Picture, asked_at.elapsed())
                                }
                                mpsc::RecvTimeoutError::Disconnected => {
                                    ChipLoss::error(WORKER_ENDED)
                                }
                            });
                            None
                        });
                }
                Err(
                    mpsc::TrySendError::Full(command) | mpsc::TrySendError::Disconnected(command),
                ) => command,
            }
        } else {
            command
        };
        self.healthy = false;
        self.loss
            .get_or_insert_with(|| ChipLoss::error(WORKER_ENDED));
        Err(match unsent {
            Command::Composite(request, _) => Some(request.output_i420),
            _ => None,
        })
    }

    pub(crate) fn composite(&mut self, request: GpuCompositeRequest) -> CompositeResult {
        let (reply, rx) = mpsc::channel();
        self.round_trip(Command::Composite(request, reply), rx)
            .map_err(|bytes| (GpuFallbackReason::ContextLost, bytes))?
            .map_err(|failure| {
                if failure.loss.is_some() {
                    self.healthy = false;
                    self.loss = failure.loss;
                }
                (failure.reason, Some(failure.recycled))
            })
    }

    /// Why the worker stopped being usable, once it did.
    pub(crate) fn take_loss(&mut self) -> ChipLoss {
        self.loss
            .take()
            .unwrap_or_else(|| ChipLoss::error(WORKER_ENDED))
    }

    /// Hand practice pictures over without waiting. False while the worker has
    /// some, or has no room; try again on a later tick.
    pub(crate) fn practise(&mut self, scene: GpuCompositeRequest, pictures: u32) -> bool {
        let Some(commands) = self.commands.as_ref().filter(|_| self.practice.is_none()) else {
            return false;
        };
        let (reply, answers) = mpsc::channel();
        let cut = Arc::<AtomicBool>::default();
        match commands.try_send(Command::Practise(PracticeRequest {
            scene,
            pictures,
            asked_at: Instant::now(),
            let_go: self.let_go.clone(),
            cut: cut.clone(),
            reply,
        })) {
            Err(mpsc::TrySendError::Full(_)) => false,
            // A worker that ended drops `reply`: the next look says so.
            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => {
                self.practice = Some(Practice {
                    answers,
                    answered: false,
                    cut,
                });
                true
            }
        }
    }

    /// The next answer to [`Self::practise`], if it is there. Never waits.
    pub(crate) fn practice_news(&mut self) -> PracticeNews {
        let Some(practice) = &mut self.practice else {
            return PracticeNews::Over;
        };
        match practice.answers.try_recv() {
            Ok(answer) => {
                practice.answered = true;
                if answer.last {
                    self.practice = None;
                }
                PracticeNews::Answer(answer)
            }
            Err(mpsc::TryRecvError::Empty) => PracticeNews::Waiting,
            Err(mpsc::TryRecvError::Disconnected) => {
                let answered = practice.answered;
                self.practice = None;
                if answered {
                    return PracticeNews::Over;
                }
                PracticeNews::Answer(PracticeAnswer {
                    took: Duration::ZERO,
                    outcome: PracticeOutcome::Lost(ChipLoss::error(WORKER_ENDED)),
                    last: true,
                })
            }
        }
    }

    /// Have the worker forget every picture it holds, before the next one it
    /// draws. Never waits. False while it has not got to the clearing before
    /// this one; ask again on a later tick.
    pub(crate) fn forget_sources(&mut self) -> bool {
        if let Some(practice) = &self.practice {
            practice.cut.store(true, Ordering::Relaxed);
        }
        if let Some(clearing) = &self.clearing
            && matches!(clearing.try_recv(), Err(mpsc::TryRecvError::Empty))
        {
            return false;
        }
        self.clearing = None;
        let (reply, cleared) = mpsc::channel();
        let Some(commands) = self.commands.as_ref() else {
            return true;
        };
        match commands.try_send(Command::Invalidate(reply)) {
            Ok(()) => {
                self.clearing = Some(cleared);
                true
            }
            Err(mpsc::TrySendError::Full(_)) => false,
            // A worker that ended holds nothing.
            Err(mpsc::TrySendError::Disconnected(_)) => true,
        }
    }

    /// Let go without waiting for the worker. It ends after what it is doing
    /// (a practice picture stops waiting for the chip), and its lease keeps
    /// the next one away until then.
    pub(crate) fn abandon(mut self) {
        self.healthy = false;
    }
}

const WORKER_ENDED: &str = "the graphics worker ended";

/// `VIDEORC_TEST_GL_STALL=first:700` or `after:100:600`: hold one picture of
/// this process back by that many milliseconds, for the lab's before and
/// after. Debug builds only; packaged builds refuse it.
const TEST_STALL_ENV: &str = "VIDEORC_TEST_GL_STALL";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TestStall {
    /// Pictures drawn before the one that is held back.
    after: u64,
    hold: Duration,
}

impl TestStall {
    /// Pure: the stall a build honours for [`TEST_STALL_ENV`].
    fn resolve(dev_build: bool, value: Option<&str>) -> Result<Option<Self>, String> {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        if !dev_build {
            return Err(format!("{TEST_STALL_ENV} is refused in packaged builds."));
        }
        let parts: Vec<&str> = value.split(':').collect();
        let stall = match parts.as_slice() {
            ["first", hold] => hold.parse().ok().map(|hold| (0, hold)),
            ["after", after, hold] => after.parse().ok().zip(hold.parse().ok()),
            _ => None,
        };
        stall
            .map(|(after, hold)| {
                Some(Self {
                    after,
                    hold: Duration::from_millis(hold),
                })
            })
            .ok_or_else(|| {
                format!(
                    "{TEST_STALL_ENV} must be first:<ms> or after:<pictures>:<ms>, got {value}."
                )
            })
    }

    fn from_env() -> Option<Self> {
        let value = std::env::var(TEST_STALL_ENV).ok();
        Self::resolve(cfg!(debug_assertions), value.as_deref()).unwrap_or_else(|problem| {
            tracing::warn!(%problem, "Graphics stall for tests is off");
            None
        })
    }

    /// Counted over the whole process, so a worker opened after the stall is
    /// not held back again.
    fn before_picture(self) {
        static PICTURES: AtomicU64 = AtomicU64::new(0);
        if PICTURES.fetch_add(1, Ordering::Relaxed) == self.after {
            thread::sleep(self.hold);
        }
    }
}

fn run_worker(
    ready: &mpsc::Sender<Result<u32, OpenFailure>>,
    rx: mpsc::Receiver<Command>,
) -> Result<(), OpenFailure> {
    let stall = TestStall::from_env();
    let node = pick_compositor_node().map_err(|reason| {
        OpenFailure::Final(match reason {
            LiveBackgroundStillReason::QuarantinedNode => GpuFallbackReason::Quarantined,
            _ => GpuFallbackReason::NoHardware,
        })
    })?;
    let quarantine = compositor_quarantine();
    let Some(armed) = ARMED_PROBES.arm() else {
        return Err(OpenFailure::Lost(ChipLoss::error("the engine is ending")));
    };
    let probe = quarantine
        .begin_probe(&node, "linux-gpu-compositor-gles")
        .map_err(|error| {
            OpenFailure::Lost(ChipLoss::error(format!(
                "could not arm the probe sentinel: {error}"
            )))
        })?;
    // In this order: the sentinel is gone before it is said to be.
    let mut startup_probe = Some((probe, armed));
    let context = HeadlessGlesContext::open(&node.path).map_err(|detail| {
        tracing::warn!(%detail, "Could not open compositor EGL context");
        OpenFailure::Final(GpuFallbackReason::NoHardware)
    })?;
    if is_software_renderer(&context.renderer_name()) {
        return Err(OpenFailure::Final(GpuFallbackReason::SoftwareRenderer));
    }
    let mut state =
        Renderer::new(&context).map_err(|detail| OpenFailure::Lost(ChipLoss::error(detail)))?;
    if ready.send(Ok(state.max_size)).is_err() {
        return Ok(());
    }
    // The first good picture, practice or not, proves the chip.
    let mut draw = |state: &mut Renderer<'_>, request: &mut GpuCompositeRequest, wait: ChipWait| {
        if let Some(stall) = stall {
            stall.before_picture();
        }
        let result = state.render(request, &wait);
        if result.is_ok()
            && let Some((probe, armed)) = startup_probe.take()
        {
            if let Err(error) = probe.finish() {
                tracing::warn!(%error, "Could not clear the compositor probe sentinel");
            }
            drop(armed);
        }
        result
    };
    while let Ok(command) = rx.recv() {
        match command {
            Command::Composite(mut request, reply) => {
                let wait = ChipWait::shown(request.may_wait);
                let result = draw(&mut state, &mut request, wait).map_err(|fault| WorkerFailure {
                    reason: fault.reason(),
                    recycled: request.output_i420,
                    loss: fault.into_loss(),
                });
                let lost = matches!(&result, Err(failure) if failure.loss.is_some());
                let _ = reply.send(result);
                if lost {
                    break;
                }
            }
            Command::Practise(practice) => {
                let lost = practice.run(|scene, wait, first| {
                    if !first {
                        // It pays for its uploads, as a new picture does.
                        state.forget_uploads();
                    }
                    draw(&mut state, scene, wait).map(drop)
                });
                if lost {
                    break;
                }
            }
            Command::Invalidate(reply) => {
                state.clear_sources();
                let _ = reply.send(());
            }
            Command::Stop => break,
        }
    }
    Ok(())
}

impl Drop for LinuxGlCompositor {
    fn drop(&mut self) {
        self.let_go.store(true, Ordering::Relaxed);
        let commands = self.commands.take();
        if !self.healthy {
            drop(commands);
            return; // Detach immediately; the worker's lease still tracks cleanup.
        }
        if let Some(commands) = commands {
            let _ = commands.try_send(Command::Stop);
            drop(commands);
        }
        if let Some(done) = self.done.take()
            && done.recv_timeout(self.teardown_timeout).is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

const QUAD: &str = "#version 300 es
uniform vec4 rect; // normalized offset and extent in the canvas
out highp vec2 local;
void main() {
    local = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    gl_Position = vec4(2.0 * (rect.xy + local * rect.zw) - 1.0, 0.0, 1.0);
}";

const DRAW: &str = "#version 300 es
precision highp float;
uniform highp sampler2D src;
uniform vec4 pixelCrop;
uniform vec2 extent;
uniform float radius;
uniform bool mirrorX, bgra, opaque, premult, cpuScene, linearSample, keyed;
uniform vec3 look;
// The source column (row) for each one of the layer: see Axis.
uniform highp sampler2D columns, rows;
in highp vec2 local;
out vec4 color;
float listed(highp sampler2D list, float at) {
    int i = int(at);
    vec2 bytes = floor(texelFetch(list, ivec2(i & 2047, i >> 11), 0).rg * 255.0 + 0.5);
    return bytes.x + bytes.y * 256.0;
}
void main() {
    vec2 halfSize = extent * 0.5;
    // Whole pixels and squares, as SceneMaskTester has it: no root is rounded
    // for one that lies right on the edge.
    vec2 fromCenter = abs(floor(local * extent) + 0.5 - halfSize);
    if (radius < 0.0) {
        float r = min(halfSize.x, halfSize.y);
        if (dot(fromCenter, fromCenter) > r * r) discard;
    } else if (radius > 0.0) {
        float r = min(radius, min(halfSize.x, halfSize.y));
        vec2 corner = max(fromCenter - halfSize + r, 0.0);
        if (dot(corner, corner) > r * r) discard;
    }
    vec2 uv = vec2(mirrorX ? 1.0-local.x : local.x, local.y);
    vec2 size = vec2(textureSize(src, 0));
    uv = (pixelCrop.xy + pixelCrop.zw * uv) / size;
    if (cpuScene) {
        vec2 origin = pixelCrop.xy;
        vec2 span = pixelCrop.zw;
        // The crop is of the unmirrored picture (compositor::mirrored_origin).
        if (mirrorX) origin.x = size.x - origin.x - span.x;
        vec2 index = floor(local * extent);
        if (linearSample) {
            vec2 lo = clamp(origin, vec2(0), size - 1.0);
            vec2 hi = clamp(origin + span - 1.0, vec2(0), size - 1.0);
            vec2 pos = origin + (index + 0.5) * span / extent - 0.5;
            // A sub-texel crop samples its midpoint (linear_source_tap).
            vec2 mid = (lo + hi) * 0.5;
            uv = (clamp(pos, min(lo, mid), max(hi, mid)) + 0.5) / size;
        } else {
            uv = (vec2(listed(columns, index.x), listed(rows, index.y)) + 0.5) / size;
        }
        if (mirrorX) uv.x = 1.0 - uv.x;
    }
    vec4 pixel = texture(src, uv);
    if (keyed) {
        color = pixel;
        return;
    }
    if (cpuScene && pixel.a * 255.0 < 15.5) discard;
    vec3 rgb = bgra ? pixel.bgr : pixel.rgb;
    if (premult && !opaque && pixel.a > 0.0) rgb /= pixel.a;
    float luma = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    rgb = clamp(vec3(luma + look.x + (look.y - 1.0) * (luma - 0.5))
                + look.z * (rgb - luma), 0.0, 1.0);
    float alpha = opaque ? 1.0 : pixel.a;
    color = vec4(rgb * alpha, alpha);
}";

// Pass 1 of the chroma-key plane (mirrors compositor::KeyedLevelPlane and
// metal_compositor::k_key_reduce): keys each camera texel using its 5x5
// binomial neighbourhood (nine bilinear taps at 0 and +-1.2 texels), averages
// premultiplied RGBA over block x block texels, and emits unkeyed guide luma.
const KEY_REDUCE: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform bool bgra;
uniform int block;
uniform vec2 keyDir;
uniform vec2 angleParams;
uniform vec4 keptUv;
layout(location = 0) out vec4 outReduced;
layout(location = 1) out vec4 outGuide;

float keyAlpha(vec3 judged) {
    if (dot(keyDir, keyDir) < 0.5) {
        return 1.0;
    }
    vec3 bytes = judged * 255.0;
    float cb = dot(bytes, vec3(-43.0, -85.0, 128.0)) / 256.0;
    float cr = dot(bytes, vec3(128.0, -107.0, -21.0)) / 256.0;
    float sat = sqrt(cb * cb + cr * cr);
    float luma = dot(bytes, vec3(77.0, 150.0, 29.0)) / 256.0;
    float floorVal = clamp(0.15 * luma, 5.0, 14.0);
    if (sat <= floorVal) {
        return 1.0;
    }
    float ramp = max(floorVal * (6.0 / 14.0), 1e-4);
    float cosTheta = clamp((cb * keyDir.x + cr * keyDir.y) / sat, -1.0, 1.0);
    float theta = acos(cosTheta);
    float angleAlpha = angleParams.y > 0.0
        ? clamp((theta - angleParams.x) / angleParams.y, 0.0, 1.0)
        : (theta <= angleParams.x ? 0.0 : 1.0);
    float eligibility = clamp((sat - floorVal) / ramp, 0.0, 1.0);
    return 1.0 - eligibility * (1.0 - angleAlpha);
}

void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 camSize = textureSize(src, 0);
    vec2 invCam = 1.0 / vec2(camSize);
    ivec2 camOrigin = gid * block;
    vec2 tapStep = vec2(1.2) * invCam;
    vec3 w = vec3(5.0 / 16.0, 6.0 / 16.0, 5.0 / 16.0);
    vec4 sum = vec4(0.0);
    float lumaSum = 0.0;
    float count = 0.0;
    for (int j = 0; j < block; ++j) {
        int y = camOrigin.y + j;
        if (y >= camSize.y) break;
        float v = (float(y) + 0.5) * invCam.y;
        for (int i = 0; i < block; ++i) {
            int x = camOrigin.x + i;
            if (x >= camSize.x) break;
            vec4 texel = texelFetch(src, ivec2(x, y), 0);
            vec3 rgb = bgra ? texel.bgr : texel.rgb;
            lumaSum += dot(rgb, vec3(77.0, 150.0, 29.0) / 256.0);
            float u = (float(x) + 0.5) * invCam.x;
            if (texel.a * 255.0 >= 15.5
                && u >= keptUv.x && u <= keptUv.z
                && v >= keptUv.y && v <= keptUv.w) {
                vec2 centerUv = vec2(u, v);
                vec3 judged = vec3(0.0);
                for (int ty = -1; ty <= 1; ++ty) {
                    for (int tx = -1; tx <= 1; ++tx) {
                        vec4 s = textureLod(src, centerUv + vec2(float(tx), float(ty)) * tapStep, 0.0);
                        vec3 srgb = bgra ? s.bgr : s.rgb;
                        judged += (w[tx + 1] * w[ty + 1]) * srgb;
                    }
                }
                float alpha = floor(keyAlpha(judged) * 255.0 + 0.5) / 255.0;
                sum += vec4(rgb * alpha, alpha);
            }
            count += 1.0;
        }
    }
    float inv = 1.0 / max(count, 1.0);
    outReduced = sum * inv;
    outGuide = vec4(lumaSum * inv, 0.0, 0.0, 1.0);
}";

const SPECK_COVER: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform int cell;
out vec4 color;
void main() {
    ivec2 size = textureSize(src, 0);
    ivec2 origin = ivec2(gl_FragCoord.xy) * cell;
    float most = 0.0;
    for (int j = 0; j < cell; ++j) {
        int y = origin.y + j;
        if (y >= size.y) break;
        for (int i = 0; i < cell; ++i) {
            int x = origin.x + i;
            if (x >= size.x) break;
            most = max(most, texelFetch(src, ivec2(x, y), 0).a);
        }
    }
    color = vec4(most > 0.03125 ? 1.0 : 0.0, 0.0, 0.0, 1.0);
}";

const SPECK_RING: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
out vec4 color;
void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 size = textureSize(src, 0);
    bool clear = true;
    for (int dy = -3; dy <= 3 && clear; ++dy) {
        int step = abs(dy) == 3 ? 1 : 6;
        for (int dx = -3; dx <= 3; dx += step) {
            ivec2 at = gid + ivec2(dx, dy);
            if (at.x < 0 || at.y < 0 || at.x >= size.x || at.y >= size.y
                || texelFetch(src, at, 0).r > 0.5) {
                clear = false;
                break;
            }
        }
    }
    color = vec4(clear ? 1.0 : 0.0, 0.0, 0.0, 1.0);
}";

const SPECK_DROP: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
out vec4 color;
void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 size = textureSize(src, 0);
    bool dropCell = false;
    for (int dy = -2; dy <= 2 && !dropCell; ++dy) {
        for (int dx = -2; dx <= 2; ++dx) {
            ivec2 at = gid + ivec2(dx, dy);
            if (at.x >= 0 && at.y >= 0 && at.x < size.x && at.y < size.y
                && texelFetch(src, at, 0).r > 0.5) {
                dropCell = true;
                break;
            }
        }
    }
    color = vec4(dropCell ? 1.0 : 0.0, 0.0, 0.0, 1.0);
}";

const SPILL_COVER: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform int cell;
out vec4 color;
void main() {
    ivec2 size = textureSize(src, 0);
    ivec2 origin = ivec2(gl_FragCoord.xy) * cell;
    float sum = 0.0;
    float count = 0.0;
    for (int j = 0; j < cell; ++j) {
        int y = origin.y + j;
        if (y >= size.y) break;
        for (int i = 0; i < cell; ++i) {
            int x = origin.x + i;
            if (x >= size.x) break;
            sum += texelFetch(src, ivec2(x, y), 0).a;
            count += 1.0;
        }
    }
    color = vec4(count > 0.0 ? sum / count : 1.0, 0.0, 0.0, 1.0);
}";

const SPILL_BLUR: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
out vec4 color;
void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 last = textureSize(src, 0) - 1;
    float sum = 0.0;
    for (int dy = -1; dy <= 1; ++dy) {
        for (int dx = -1; dx <= 1; ++dx) {
            ivec2 at = clamp(gid + ivec2(dx, dy), ivec2(0), last);
            float weight = float((2 - abs(dx)) * (2 - abs(dy)));
            sum += weight * texelFetch(src, at, 0).r;
        }
    }
    color = vec4(sum / 16.0, 0.0, 0.0, 1.0);
}";

const MATTE_COVER: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D guide;
uniform highp sampler2D reduced;
uniform highp sampler2D specks;
uniform int matteCell;
uniform int speckCell;
out vec4 color;
void main() {
    ivec2 size = textureSize(reduced, 0);
    ivec2 origin = ivec2(gl_FragCoord.xy) * matteCell;
    float sumI = 0.0;
    float sumP = 0.0;
    float count = 0.0;
    for (int j = 0; j < matteCell; ++j) {
        int y = origin.y + j;
        if (y >= size.y) break;
        for (int i = 0; i < matteCell; ++i) {
            int x = origin.x + i;
            if (x >= size.x) break;
            ivec2 pos = ivec2(x, y);
            sumI += texelFetch(guide, pos, 0).r;
            bool dropped = texelFetch(specks, pos / speckCell, 0).r > 0.5;
            sumP += dropped ? 0.0 : texelFetch(reduced, pos, 0).a;
            count += 1.0;
        }
    }
    float inv = count > 0.0 ? 1.0 / count : 0.0;
    color = vec4(sumI * inv, sumP * inv, 0.0, 1.0);
}";

const MATTE_AB: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
out vec4 color;
void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 last = textureSize(src, 0) - 1;
    float sumI = 0.0;
    float sumP = 0.0;
    float sumII = 0.0;
    float sumIP = 0.0;
    for (int dy = -3; dy <= 3; ++dy) {
        for (int dx = -3; dx <= 3; ++dx) {
            ivec2 at = clamp(gid + ivec2(dx, dy), ivec2(0), last);
            vec2 ip = texelFetch(src, at, 0).rg;
            sumI += ip.x;
            sumP += ip.y;
            sumII += ip.x * ip.x;
            sumIP += ip.x * ip.y;
        }
    }
    const float inv = 1.0 / 49.0;
    float meanI = sumI * inv;
    float meanP = sumP * inv;
    float varI = max(sumII * inv - meanI * meanI, 0.0);
    float covIp = sumIP * inv - meanI * meanP;
    float a = covIp / (varI + 2.0e-3);
    float b = meanP - a * meanI;
    color = vec4(a, b, 0.0, 1.0);
}";

const MATTE_BLUR: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform ivec2 dir;
out vec4 color;
void main() {
    ivec2 gid = ivec2(gl_FragCoord.xy);
    ivec2 last = textureSize(src, 0) - 1;
    vec2 sum = vec2(0.0);
    for (int d = -3; d <= 3; ++d) {
        ivec2 at = clamp(gid + dir * d, ivec2(0), last);
        sum += texelFetch(src, at, 0).rg;
    }
    color = vec4(sum / 7.0, 0.0, 1.0);
}";

const KEY_FINISH: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D reduced;
uniform highp sampler2D specks;
uniform highp sampler2D spill;
uniform highp sampler2D guide;
uniform highp sampler2D matte;
uniform ivec3 cells; // x = speckCell, y = spillCell, z = matteCell (0 = disabled)
uniform vec4 keptUv;
uniform float spillStrength;
uniform bool spillIsBlue;
uniform vec3 look;
out vec4 color;
void main() {
    ivec2 pos = ivec2(gl_FragCoord.xy);
    int speckCell = cells.x;
    if (texelFetch(specks, pos / speckCell, 0).r > 0.5) {
        color = vec4(0.0);
        return;
    }
    ivec2 ksize = textureSize(reduced, 0);
    vec4 texel = texelFetch(reduced, pos, 0);
    float alpha = texel.a;
    int matteCell = cells.z;
    if (matteCell > 0) {
        vec2 uv = (vec2(pos) + 0.5) / vec2(ksize);
        if (uv.x < keptUv.x || uv.x > keptUv.z || uv.y < keptUv.y || uv.y > keptUv.w) {
            color = vec4(0.0);
            return;
        }
        ivec2 msize = textureSize(matte, 0);
        vec2 mat = clamp((vec2(pos) + 0.5) / float(matteCell) - 0.5, vec2(0.0), vec2(msize - 1));
        ivec2 m0 = ivec2(floor(mat));
        ivec2 m1 = min(m0 + 1, msize - 1);
        vec2 mw = mat - vec2(m0);
        vec2 mtop = mix(texelFetch(matte, m0, 0).rg, texelFetch(matte, ivec2(m1.x, m0.y), 0).rg, mw.x);
        vec2 mbot = mix(texelFetch(matte, ivec2(m0.x, m1.y), 0).rg, texelFetch(matte, m1, 0).rg, mw.x);
        vec2 ab = mix(mtop, mbot, mw.y);
        float luma = texelFetch(guide, pos, 0).r;
        alpha = clamp((ab.x * luma + ab.y - 0.2) / 0.6, 0.0, 1.0);
    }
    if (alpha <= 0.0) {
        color = vec4(0.0);
        return;
    }
    vec3 rgb;
    if (texel.a > 1e-4) {
        rgb = texel.rgb / texel.a;
    } else {
        int step = max(matteCell, 1);
        vec4 nbr = vec4(0.0);
        for (int dy = -3; dy <= 3; ++dy) {
            for (int dx = -3; dx <= 3; ++dx) {
                ivec2 at = clamp(pos + ivec2(dx, dy) * step, ivec2(0), ksize - 1);
                if (texelFetch(specks, at / speckCell, 0).r > 0.5) continue;
                nbr += texelFetch(reduced, at, 0);
            }
        }
        if (nbr.a <= 1e-4) {
            color = vec4(0.0);
            return;
        }
        rgb = nbr.rgb / nbr.a;
    }
    ivec2 ssize = textureSize(spill, 0);
    vec2 sat = clamp((vec2(pos) + 0.5) / float(cells.y) - 0.5, vec2(0.0), vec2(ssize - 1));
    ivec2 s0 = ivec2(floor(sat));
    ivec2 s1 = min(s0 + 1, ssize - 1);
    vec2 sw = sat - vec2(s0);
    float stop = mix(texelFetch(spill, s0, 0).r, texelFetch(spill, ivec2(s1.x, s0.y), 0).r, sw.x);
    float sbot = mix(texelFetch(spill, ivec2(s0.x, s1.y), 0).r, texelFetch(spill, s1, 0).r, sw.x);
    float proximity = clamp((1.0 - mix(stop, sbot, sw.y)) * 6.0, 0.0, 1.0);
    float key = spillIsBlue ? rgb.b : rgb.g;
    float other = spillIsBlue ? rgb.g : rgb.b;
    float floorLimit = max(rgb.r, other);
    float floorCut = key > floorLimit ? max(spillStrength, 0.0) * (key - floorLimit) : 0.0;
    float edgeLimit = max(other, (rgb.r + other) * 0.5);
    float edgeCut = key > edgeLimit ? proximity * (key - edgeLimit) : 0.0;
    key -= max(floorCut, edgeCut);
    if (spillIsBlue) {
        rgb.b = key;
    } else {
        rgb.g = key;
    }
    float ly = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    rgb = clamp(vec3(ly + look.x + (look.y - 1.0) * (ly - 0.5)) + look.z * (rgb - ly), 0.0, 1.0);
    color = vec4(rgb * alpha, alpha);
}";

// Plane byte packing uses color.rs's fixed-point studio-swing matrix. Pad a
// partial last chroma block by extending its final column/row.
const PACK: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D src;
uniform int plane;
uniform bool cpuScene;
out vec4 color;
ivec3 rgb(ivec2 p) {
    p = min(p, textureSize(src, 0) - 1);
    return ivec3(texelFetch(src, p, 0).rgb * 255.0 + 0.5);
}
int sampleByte(ivec2 p) {
    if (plane == 0) {
        ivec3 c = rgb(p);
        return 16 + ((11968*c.r + 40258*c.g + 4064*c.b + 32768) >> 16);
    }
    p *= 2;
    ivec3 c = cpuScene ? rgb(p) : (rgb(p) + rgb(p+ivec2(1,0)) + rgb(p+ivec2(0,1)) + rgb(p+1) + 2) / 4;
    if (plane == 1) return 128 + ((-6596*c.r - 22189*c.g + 28785*c.b + 32768) >> 16);
    return 128 + ((28785*c.r - 26147*c.g - 2638*c.b + 32768) >> 16);
}
void main() {
    ivec2 p = ivec2(gl_FragCoord.xy) * ivec2(4,1);
    color = vec4(sampleByte(p), sampleByte(p+ivec2(1,0)),
                 sampleByte(p+ivec2(2,0)), sampleByte(p+ivec2(3,0))) / 255.0;
}";

const PREVIEW: &str = "#version 300 es
precision highp float;
uniform highp sampler2D src;
in highp vec2 local;
out vec4 color;
void main() { color = texture(src, local).bgra; }";

type Size = (u32, u32);
type SourceKey = (u64, u64, u32, u32);
const CACHE_ENTRIES: usize = 32;
const CACHE_BYTES: u64 = 128 << 20;
const KEYED_CACHE_ENTRIES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextureFormat {
    Rgba8,
    Rgba16f,
    Rg16f,
    R16f,
    R8,
}

impl TextureFormat {
    fn gl_params(self) -> (i32, u32, u32) {
        match self {
            Self::Rgba8 => (glow::RGBA8 as i32, glow::RGBA, glow::UNSIGNED_BYTE),
            Self::Rgba16f => (glow::RGBA16F as i32, glow::RGBA, glow::HALF_FLOAT),
            Self::Rg16f => (glow::RG16F as i32, glow::RG, glow::HALF_FLOAT),
            Self::R16f => (glow::R16F as i32, glow::RED, glow::HALF_FLOAT),
            Self::R8 => (glow::R8 as i32, glow::RED, glow::UNSIGNED_BYTE),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyedCacheKey {
    source_key: u64,
    frame_id: u64,
    width: u32,
    height: u32,
    is_bgra: bool,
    chroma_key: [u32; 11],
    look: [u32; 3],
}

impl KeyedCacheKey {
    /// Matches the same source and keying variant across camera frames (all
    /// fields except `frame_id`), so distinct variants of one camera (such as
    /// full-size and thumbnail reduction levels) coexist in the keyed cache
    /// while new frames still recycle their matching variant's target.
    fn same_variant(&self, other: &Self) -> bool {
        self.source_key == other.source_key
            && self.width == other.width
            && self.height == other.height
            && self.is_bgra == other.is_bgra
            && self.chroma_key == other.chroma_key
            && self.look == other.look
    }
}

fn rgba_bytes(size: Size) -> u64 {
    u64::from(size.0) * u64::from(size.1) * 4
}

fn valid_texture_size(size: Size, max_size: u32) -> bool {
    size.0 > 0
        && size.1 > 0
        && size.0 <= max_size
        && size.1 <= max_size
        && rgba_bytes(size) <= i32::MAX as u64
}

fn filter(gl: &glow::Context, bilinear: bool) {
    let value = if bilinear {
        glow::LINEAR
    } else {
        glow::NEAREST
    };
    unsafe {
        for pname in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, pname, value as i32);
        }
    }
}

struct Texture<'g> {
    gl: &'g glow::Context,
    name: glow::Texture,
    size: Size,
    format: TextureFormat,
}

impl<'g> Texture<'g> {
    fn new(gl: &'g glow::Context, size: Size, data: Option<&[u8]>) -> Result<Self, String> {
        Self::with_format(gl, size, TextureFormat::Rgba8, data)
    }

    fn with_format(
        gl: &'g glow::Context,
        size: Size,
        format: TextureFormat,
        data: Option<&[u8]>,
    ) -> Result<Self, String> {
        let (internal_format, pixel_format, pixel_type) = format.gl_params();
        unsafe {
            let texture = Self {
                gl,
                name: gl.create_texture()?,
                size,
                format,
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(texture.name));
            filter(gl, true);
            for pname in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, pname, glow::CLAMP_TO_EDGE as i32);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal_format,
                size.0 as i32,
                size.1 as i32,
                0,
                pixel_format,
                pixel_type,
                glow::PixelUnpackData::Slice(data),
            );
            check_gl(gl)?;
            Ok(texture)
        }
    }
}
impl Drop for Texture<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_texture(self.name);
        }
    }
}

struct Target<'g> {
    texture: Texture<'g>,
    fbo: glow::Framebuffer,
}
impl<'g> Target<'g> {
    fn with_format(
        gl: &'g glow::Context,
        size: Size,
        format: TextureFormat,
    ) -> Result<Self, String> {
        let texture = Texture::with_format(gl, size, format, None)?;
        unsafe {
            let target = Self {
                texture,
                fbo: gl.create_framebuffer()?,
            };
            target.bind();
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(target.texture.name),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("incomplete framebuffer {status:#x}"));
            }
            Ok(target)
        }
    }

    fn bind(&self) {
        let gl = self.texture.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.texture.size.0 as i32, self.texture.size.1 as i32);
        }
    }
}
impl Drop for Target<'_> {
    fn drop(&mut self) {
        unsafe {
            self.texture.gl.delete_framebuffer(self.fbo);
        }
    }
}

struct KeyReduceTarget<'g> {
    reduced: Texture<'g>,
    guide: Texture<'g>,
    fbo: glow::Framebuffer,
}

impl<'g> KeyReduceTarget<'g> {
    fn new(
        gl: &'g glow::Context,
        size: Size,
        reduced_format: TextureFormat,
        guide_format: TextureFormat,
    ) -> Result<Self, String> {
        let reduced = Texture::with_format(gl, size, reduced_format, None)?;
        let guide = Texture::with_format(gl, size, guide_format, None)?;
        unsafe {
            let target = Self {
                reduced,
                guide,
                fbo: gl.create_framebuffer()?,
            };
            target.bind();
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(target.reduced.name),
                0,
            );
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT1,
                glow::TEXTURE_2D,
                Some(target.guide.name),
                0,
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1]);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("incomplete key-reduce framebuffer {status:#x}"));
            }
            Ok(target)
        }
    }

    fn bind(&self) {
        let gl = self.reduced.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.reduced.size.0 as i32, self.reduced.size.1 as i32);
        }
    }
}

impl Drop for KeyReduceTarget<'_> {
    fn drop(&mut self) {
        unsafe {
            self.reduced.gl.delete_framebuffer(self.fbo);
        }
    }
}

#[derive(Default)]
struct KeyScratch<'g> {
    reduce: Option<KeyReduceTarget<'g>>,
    speck_cover: Option<Target<'g>>,
    speck_enclosed: Option<Target<'g>>,
    speck_dropped: Option<Target<'g>>,
    spill_cover: Option<Target<'g>>,
    spill_blur: Option<Target<'g>>,
    matte_cells: Option<Target<'g>>,
    matte_ab: Option<Target<'g>>,
    matte_blur_h: Option<Target<'g>>,
    matte_smooth: Option<Target<'g>>,
}

struct KeyPrograms<'g> {
    reduce: Program<'g>,
    speck_cover: Program<'g>,
    speck_ring: Program<'g>,
    speck_drop: Program<'g>,
    spill_cover: Program<'g>,
    spill_blur: Program<'g>,
    matte_cover: Program<'g>,
    matte_ab: Program<'g>,
    matte_blur: Program<'g>,
    finish: Program<'g>,
}

impl<'g> KeyPrograms<'g> {
    fn new(gl: &'g glow::Context) -> Result<Self, String> {
        let reduce = Program::new(
            gl,
            KEY_REDUCE,
            &["rect", "bgra", "block", "keyDir", "angleParams", "keptUv"],
        )?;
        let speck_cover = Program::new(gl, SPECK_COVER, &["rect", "cell"])?;
        let speck_ring = Program::new(gl, SPECK_RING, &["rect"])?;
        let speck_drop = Program::new(gl, SPECK_DROP, &["rect"])?;
        let spill_cover = Program::new(gl, SPILL_COVER, &["rect", "cell"])?;
        let spill_blur = Program::new(gl, SPILL_BLUR, &["rect"])?;
        let matte_cover = Program::new(
            gl,
            MATTE_COVER,
            &[
                "rect",
                "guide",
                "reduced",
                "specks",
                "matteCell",
                "speckCell",
            ],
        )?;
        let matte_ab = Program::new(gl, MATTE_AB, &["rect"])?;
        let matte_blur = Program::new(gl, MATTE_BLUR, &["rect", "dir"])?;
        let finish = Program::new(
            gl,
            KEY_FINISH,
            &[
                "rect",
                "reduced",
                "specks",
                "spill",
                "guide",
                "matte",
                "cells",
                "keptUv",
                "spillStrength",
                "spillIsBlue",
                "look",
            ],
        )?;
        unsafe {
            gl.use_program(Some(matte_cover.name));
            gl.uniform_1_i32(matte_cover.at("guide"), 0);
            gl.uniform_1_i32(matte_cover.at("reduced"), 1);
            gl.uniform_1_i32(matte_cover.at("specks"), 2);
            gl.use_program(Some(finish.name));
            gl.uniform_1_i32(finish.at("reduced"), 0);
            gl.uniform_1_i32(finish.at("specks"), 1);
            gl.uniform_1_i32(finish.at("spill"), 2);
            gl.uniform_1_i32(finish.at("guide"), 3);
            gl.uniform_1_i32(finish.at("matte"), 4);
        }
        Ok(Self {
            reduce,
            speck_cover,
            speck_ring,
            speck_drop,
            spill_cover,
            spill_blur,
            matte_cover,
            matte_ab,
            matte_blur,
            finish,
        })
    }
}

struct Program<'g> {
    gl: &'g glow::Context,
    name: glow::Program,
    uniforms: std::collections::HashMap<&'static str, glow::UniformLocation>,
}
impl<'g> Program<'g> {
    fn new(
        gl: &'g glow::Context,
        fragment: &str,
        uniforms: &[&'static str],
    ) -> Result<Self, String> {
        let name = unsafe { link_program(gl, QUAD, fragment)? };
        let mut program = Self {
            gl,
            name,
            uniforms: Default::default(),
        };
        for &uniform in uniforms {
            let location = unsafe { gl.get_uniform_location(name, uniform) }
                .ok_or_else(|| format!("missing shader uniform {uniform}"))?;
            program.uniforms.insert(uniform, location);
        }
        Ok(program)
    }
    fn at(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.uniforms.get(name)
    }

    fn bind(&self, rect: [f32; 4]) {
        unsafe {
            self.gl.use_program(Some(self.name));
            self.gl.uniform_4_f32_slice(self.at("rect"), &rect);
        }
    }
}
impl Drop for Program<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_program(self.name);
        }
    }
}

fn check_gl(gl: &glow::Context) -> Result<(), String> {
    let error = unsafe { gl.get_error() };
    if error == glow::NO_ERROR {
        Ok(())
    } else {
        Err(format!("GL error {error:#x}"))
    }
}

/// Why a picture did not come out of the renderer.
#[derive(Debug)]
enum RenderFault {
    Input(GpuFallbackReason),
    /// The chip was not done when the time of [`ChipWait`] was up.
    Wait(Duration),
    Driver(String),
}

impl RenderFault {
    fn reason(&self) -> GpuFallbackReason {
        match self {
            Self::Input(reason) => *reason,
            Self::Wait(_) | Self::Driver(_) => GpuFallbackReason::ContextLost,
        }
    }

    /// `None` when only this scene was at fault.
    fn into_loss(self) -> Option<ChipLoss> {
        match self {
            Self::Input(_) => None,
            Self::Wait(waited) => Some(ChipLoss::new(ChipLimit::Wait, waited)),
            Self::Driver(detail) => Some(ChipLoss::error(detail)),
        }
    }
}

impl From<String> for RenderFault {
    fn from(detail: String) -> Self {
        Self::Driver(detail)
    }
}

/// Number of meaningful bytes and padded bytes per row in each PBO transfer.
#[derive(Clone, Copy)]
struct Transfer {
    row: usize,
    stride: usize,
    rows: usize,
    preview: bool,
}

struct PackBuffer<'g> {
    gl: &'g glow::Context,
    buffer: glow::Buffer,
    unmap_buffer: UnmapBuffer,
    capacity: usize,
    pending: Option<(glow::Fence, Transfer)>,
}

impl<'g> PackBuffer<'g> {
    fn new(gl: &'g glow::Context, unmap_buffer: UnmapBuffer) -> Result<Self, String> {
        Ok(Self {
            gl,
            buffer: unsafe { gl.create_buffer()? },
            unmap_buffer,
            capacity: 0,
            pending: None,
        })
    }

    fn issue(&mut self, transfer: Transfer) -> Result<(), String> {
        debug_assert!(self.pending.is_none());
        let gl = self.gl;
        let bytes = transfer.stride * transfer.rows;
        unsafe {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffer));
            if bytes > self.capacity {
                gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, bytes as i32, glow::STREAM_READ);
                self.capacity = bytes;
            }
            gl.read_pixels(
                0,
                0,
                (transfer.stride / 4) as i32,
                transfer.rows as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::BufferOffset(0),
            );
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            self.pending = Some((
                gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0)?,
                transfer,
            ));
            check_gl(gl)
        }
    }

    /// Give the bytes of the last picture back to the driver.
    fn forget(&mut self) {
        unsafe {
            self.gl
                .bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffer));
            self.gl
                .buffer_data_size(glow::PIXEL_PACK_BUFFER, 0, glow::STREAM_READ);
            self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        }
        self.capacity = 0;
    }

    fn collect(
        &mut self,
        i420: &mut Vec<u8>,
        preview: &mut Option<Vec<u8>>,
        wait: &ChipWait,
    ) -> Result<(), RenderFault> {
        let Some((fence, transfer)) = self.pending.take() else {
            return Ok(());
        };
        let gl = self.gl;
        let bytes = transfer.stride * transfer.rows;
        let out = if transfer.preview {
            preview.as_mut().expect("requested preview")
        } else {
            i420
        };
        out.reserve(transfer.row * transfer.rows);
        unsafe {
            let waited = wait.run(|slice| {
                gl.client_wait_sync(
                    fence,
                    glow::SYNC_FLUSH_COMMANDS_BIT,
                    slice.as_nanos() as i32,
                )
            });
            gl.delete_sync(fence);
            waited?;
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(self.buffer));
            let ptr =
                gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, bytes as i32, glow::MAP_READ_BIT);
            if ptr.is_null() {
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
                return Err("could not map pixel pack buffer".to_string().into());
            }
            let pixels = std::slice::from_raw_parts(ptr, bytes);
            if transfer.stride == transfer.row {
                out.extend_from_slice(pixels);
            } else {
                for row in pixels.chunks_exact(transfer.stride) {
                    out.extend_from_slice(&row[..transfer.row]);
                }
            }
            let unmapped = (self.unmap_buffer)(glow::PIXEL_PACK_BUFFER);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            if unmapped == glow::FALSE {
                return Err("pixel pack buffer data store was corrupted"
                    .to_string()
                    .into());
            }
            check_gl(gl)?;
        }
        Ok(())
    }
}

impl Drop for PackBuffer<'_> {
    fn drop(&mut self) {
        unsafe {
            if let Some((fence, _)) = self.pending.take() {
                self.gl.delete_sync(fence);
            }
            self.gl.delete_buffer(self.buffer);
        }
    }
}

struct Renderer<'g> {
    gl: &'g glow::Context,
    draw: Program<'g>,
    pack: Program<'g>,
    preview: Program<'g>,
    key: KeyPrograms<'g>,
    vao: glow::VertexArray,
    max_size: u32,
    float_targets: bool,
    sources: VecDeque<(SourceKey, Texture<'g>)>,
    cache_bytes: u64,
    keyed_cache: VecDeque<(KeyedCacheKey, Target<'g>)>,
    /// They hold numbers and nothing of a picture, so a clearing leaves them.
    axis_lists: VecDeque<(Axis, Texture<'g>)>,
    key_scratch: KeyScratch<'g>,
    generation: Option<u64>,
    scene: Option<Target<'g>>,
    // Luma, chroma (reused for U and V), and preview.
    targets: [Option<Target<'g>>; 3],
    pbos: [PackBuffer<'g>; 2],
}

/// The columns (or rows) of a layer that is not read bilinear. Where one falls
/// exactly between two of the source, rounding decides which is shown, and a
/// chip rounds in another place than the processor: single rows of a screen
/// then jump when one takes over from the other. So the processor's own rule
/// makes a list, and the chip reads from it.
#[derive(Clone, Copy, PartialEq)]
struct Axis {
    origin: f64,
    span: f64,
    extent: u32,
    source_len: u32,
    /// Pixel for pixel. The rule would round a few of these to the one before.
    copied: bool,
}

/// Columns in one row of a list; every GLES 3 chip takes a texture this wide.
const AXIS_LIST_WIDTH: u32 = 2048;
/// Two for each layer that is not read bilinear, and some to spare.
const AXIS_LISTS: usize = 32;

impl Axis {
    /// Four bytes for each: low, high, and two that are not used.
    fn list(self) -> (Size, Vec<u8>) {
        let size = (
            AXIS_LIST_WIDTH,
            self.extent.div_ceil(AXIS_LIST_WIDTH).max(1),
        );
        let mut bytes = Vec::with_capacity(rgba_bytes(size) as usize);
        for at in 0..self.extent {
            let source = if self.copied {
                Some(at)
            } else {
                crate::compositor::map_source_axis(
                    at,
                    0,
                    self.extent,
                    self.origin,
                    self.span,
                    self.source_len,
                )
            };
            bytes.extend(source.unwrap_or(0).to_le_bytes());
        }
        bytes.resize(rgba_bytes(size) as usize, 0);
        (size, bytes)
    }
}

struct PreparedLayer {
    layer_index: usize,
    texture: glow::Texture,
    keyed_size: Option<Size>,
}

/// Probe whether the driver supports all half-float FBO attachments used by the
/// chroma-key pipeline (`RGBA16F` + `R16F` MRT and `RG16F`).
/// `GL_EXT_color_buffer_half_float` alone does not guarantee `R16F`/`RG16F`
/// color-renderability on every GLES3 driver; probing upfront prevents an
/// unsupported attachment from failing with `ContextLost` on a keyed frame.
fn probe_float_targets(gl: &glow::Context) -> bool {
    if !gl
        .supported_extensions()
        .contains("GL_EXT_color_buffer_float")
    {
        return false;
    }
    let supported = KeyReduceTarget::new(gl, (1, 1), TextureFormat::Rgba16f, TextureFormat::R16f)
        .and_then(|_| Target::with_format(gl, (1, 1), TextureFormat::Rg16f))
        .is_ok();
    unsafe {
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        for _ in 0..16 {
            if gl.get_error() == glow::NO_ERROR {
                break;
            }
        }
    }
    supported
}

impl<'g> Renderer<'g> {
    fn new(context: &'g HeadlessGlesContext) -> Result<Self, String> {
        let gl = context.gl();
        let max_size =
            u32::try_from(unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }).unwrap_or(0);
        if max_size == 0 {
            return Err("invalid GL_MAX_TEXTURE_SIZE".into());
        }
        let float_targets = probe_float_targets(gl);
        let unmap_buffer = context.unmap_buffer_proc()?;
        let draw = Program::new(
            gl,
            DRAW,
            &[
                "rect",
                "pixelCrop",
                "extent",
                "radius",
                "mirrorX",
                "bgra",
                "opaque",
                "premult",
                "look",
                "cpuScene",
                "linearSample",
                "keyed",
                "columns",
                "rows",
            ],
        )?;
        let pack = Program::new(gl, PACK, &["rect", "plane", "cpuScene"])?;
        let preview = Program::new(gl, PREVIEW, &["rect"])?;
        let key = KeyPrograms::new(gl)?;
        let pbos = [
            PackBuffer::new(gl, unmap_buffer)?,
            PackBuffer::new(gl, unmap_buffer)?,
        ];
        let vao = unsafe {
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            gl.disable(glow::DITHER);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            vao
        };
        let renderer = Self {
            gl,
            draw,
            pack,
            preview,
            key,
            vao,
            max_size,
            float_targets,
            sources: VecDeque::new(),
            cache_bytes: 0,
            keyed_cache: VecDeque::new(),
            axis_lists: VecDeque::new(),
            key_scratch: KeyScratch::default(),
            generation: None,
            scene: None,
            targets: [None, None, None],
            pbos,
        };
        check_gl(gl)?;
        Ok(renderer)
    }

    /// Forget every picture: the sources, and what was last drawn from them.
    fn clear_sources(&mut self) {
        self.sources.clear();
        self.cache_bytes = 0;
        self.keyed_cache.clear();
        self.key_scratch = KeyScratch::default();
        self.scene = None;
        self.targets = [None, None, None];
        for buffer in &mut self.pbos {
            buffer.forget();
        }
    }

    /// The next picture uploads its sources again. What it draws into stays, as
    /// it does from one shown picture to the next.
    fn forget_uploads(&mut self) {
        self.sources.clear();
        self.cache_bytes = 0;
        self.keyed_cache.clear();
    }

    /// A cache hit returns no upload time. Sources above the byte budget live
    /// only for this frame, so a large layer can coexist with cached overlays.
    fn resolve_source(
        &mut self,
        src: &GpuTextureSource,
        transient: &mut Vec<Texture<'g>>,
    ) -> Result<(glow::Texture, Option<std::time::Duration>), String> {
        let key = (src.source_key, src.frame_id, src.width, src.height);
        if let Some(index) = self
            .sources
            .iter()
            .position(|(cached, _)| cached.0 == src.source_key)
        {
            let (cached, texture) = self.sources.remove(index).expect("cached source");
            if cached == key {
                let name = texture.name;
                self.sources.push_back((cached, texture));
                return Ok((name, None));
            }
            // Keep evicted textures alive until this frame finishes drawing.
            self.cache_bytes -= rgba_bytes(texture.size);
            transient.push(texture);
        }
        let size = (src.width, src.height);
        let bytes = rgba_bytes(size);
        let cacheable = bytes <= CACHE_BYTES;
        if cacheable {
            while self.sources.len() >= CACHE_ENTRIES || self.cache_bytes + bytes > CACHE_BYTES {
                let (_, oldest) = self.sources.pop_front().expect("nonempty cache");
                self.cache_bytes -= rgba_bytes(oldest.size);
                transient.push(oldest);
            }
        }
        let before = Instant::now();
        let texture = Texture::new(self.gl, size, Some(src.pixels.as_ref().as_ref()))?;
        let upload = before.elapsed();
        let name = texture.name;
        if cacheable {
            self.sources.push_back((key, texture));
            self.cache_bytes += bytes;
        } else {
            transient.push(texture);
        }
        Ok((name, Some(upload)))
    }

    fn prepare_keyed(
        &mut self,
        layer: &GpuLayer,
        src_texture: glow::Texture,
        key: GpuChromaKey,
        in_use: &[PreparedLayer],
        transient_targets: &mut Vec<Target<'g>>,
    ) -> Result<(glow::Texture, Size), String> {
        let src = &layer.source;
        let look = layer.camera_look.unwrap_or(GpuCameraLook {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        let cache_key = KeyedCacheKey {
            source_key: src.source_key,
            frame_id: src.frame_id,
            width: src.width,
            height: src.height,
            is_bgra: src.is_bgra,
            chroma_key: key.key_bits(),
            look: look.key_bits(),
        };
        if let Some(index) = self
            .keyed_cache
            .iter()
            .position(|(cached, _)| *cached == cache_key)
        {
            let (cached, target) = self.keyed_cache.remove(index).expect("cached keyed");
            let result = (target.texture.name, target.texture.size);
            self.keyed_cache.push_back((cached, target));
            return Ok(result);
        }

        let block = 1u32 << key.reduction_level.min(CHROMA_KEY_REDUCTION_LEVEL_MAX);
        let level_size = (src.width.div_ceil(block), src.height.div_ceil(block));
        let speck_cell = chroma_key_speck_cell(src.width, src.height, block) as u32;
        let speck_size = (
            level_size.0.div_ceil(speck_cell).max(1),
            level_size.1.div_ceil(speck_cell).max(1),
        );
        let spill_cell = chroma_key_spill_cell(src.width, src.height, block) as u32;
        let spill_size = (
            level_size.0.div_ceil(spill_cell).max(1),
            level_size.1.div_ceil(spill_cell).max(1),
        );
        let matte_cell = if self.float_targets {
            chroma_key_matte_cell(src.width, src.height, block) as u32
        } else {
            0
        };

        let rgba_fmt = if self.float_targets {
            TextureFormat::Rgba16f
        } else {
            TextureFormat::Rgba8
        };
        let r_fmt = if self.float_targets {
            TextureFormat::R16f
        } else {
            TextureFormat::R8
        };

        // Reuse a previous frame's keyed target for this source and variant
        // when dimensions match and it is not referenced by an earlier layer in
        // the same frame. Distinct variants of the same camera stay cached up
        // to KEYED_CACHE_ENTRIES and are evicted by the LRU limit below.
        let mut reusable = None;
        if let Some(index) = self
            .keyed_cache
            .iter()
            .position(|(cached, _)| cached.same_variant(&cache_key))
        {
            let (_, target) = self.keyed_cache.remove(index).expect("keyed entry");
            let referenced = in_use
                .iter()
                .any(|item| item.texture == target.texture.name);
            if !referenced && target.texture.size == level_size && target.texture.format == rgba_fmt
            {
                reusable = Some(target);
            } else {
                transient_targets.push(target);
            }
        }
        while self.keyed_cache.len() >= KEYED_CACHE_ENTRIES {
            if let Some((_, oldest)) = self.keyed_cache.pop_front() {
                transient_targets.push(oldest);
            }
        }
        let keyed_target = match reusable.take() {
            Some(target) => target,
            None => Target::with_format(self.gl, level_size, rgba_fmt)?,
        };

        let gl = self.gl;
        let full_quad = [0.0, 0.0, 1.0, 1.0];
        unsafe {
            gl.disable(glow::BLEND);
            gl.active_texture(glow::TEXTURE0);
        }

        // Pass 1: key every camera texel, average block x block, emit guide luma.
        if self
            .key_scratch
            .reduce
            .as_ref()
            .is_none_or(|t| t.reduced.size != level_size || t.reduced.format != rgba_fmt)
        {
            self.key_scratch.reduce = Some(KeyReduceTarget::new(gl, level_size, rgba_fmt, r_fmt)?);
        }
        let reduce_target = self.key_scratch.reduce.as_ref().expect("reduce target");
        reduce_target.bind();
        self.key.reduce.bind(full_quad);
        let [dir_cb, dir_cr] = key.key_dir.unwrap_or([0.0, 0.0]);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(src_texture));
            filter(gl, true);
            gl.uniform_1_i32(self.key.reduce.at("bgra"), i32::from(src.is_bgra));
            gl.uniform_1_i32(self.key.reduce.at("block"), block as i32);
            gl.uniform_2_f32(self.key.reduce.at("keyDir"), dir_cb, dir_cr);
            gl.uniform_2_f32(
                self.key.reduce.at("angleParams"),
                key.max_angle_rad,
                key.band_rad,
            );
            gl.uniform_4_f32_slice(self.key.reduce.at("keptUv"), &key.kept_uv);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
        let reduced_tex = reduce_target.reduced.name;
        let guide_tex = reduce_target.guide.name;

        // Speck cleanup: cover -> ring -> drop.
        let speck_cover_tex = Self::target_with_format(
            gl,
            &mut self.key_scratch.speck_cover,
            speck_size,
            TextureFormat::R8,
        )?;
        self.key.speck_cover.bind(full_quad);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(reduced_tex));
            gl.uniform_1_i32(self.key.speck_cover.at("cell"), speck_cell as i32);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }

        let speck_enclosed_tex = Self::target_with_format(
            gl,
            &mut self.key_scratch.speck_enclosed,
            speck_size,
            TextureFormat::R8,
        )?;
        self.key.speck_ring.bind(full_quad);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(speck_cover_tex));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }

        let specks_tex = Self::target_with_format(
            gl,
            &mut self.key_scratch.speck_dropped,
            speck_size,
            TextureFormat::R8,
        )?;
        self.key.speck_drop.bind(full_quad);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(speck_enclosed_tex));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }

        // Spill zone: cover -> 3x3 binomial blur.
        let spill_cover_tex =
            Self::target_with_format(gl, &mut self.key_scratch.spill_cover, spill_size, r_fmt)?;
        self.key.spill_cover.bind(full_quad);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(reduced_tex));
            gl.uniform_1_i32(self.key.spill_cover.at("cell"), spill_cell as i32);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }

        let spill_tex =
            Self::target_with_format(gl, &mut self.key_scratch.spill_blur, spill_size, r_fmt)?;
        self.key.spill_blur.bind(full_quad);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(spill_cover_tex));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }

        // Guided luma matte refinement (when active and half-float FBOs exist).
        let matte_tex = if matte_cell > 0 {
            let matte_size = (
                level_size.0.div_ceil(matte_cell).max(1),
                level_size.1.div_ceil(matte_cell).max(1),
            );
            let matte_cells_tex = Self::target_with_format(
                gl,
                &mut self.key_scratch.matte_cells,
                matte_size,
                TextureFormat::Rg16f,
            )?;
            self.key.matte_cover.bind(full_quad);
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(guide_tex));
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_2D, Some(reduced_tex));
                gl.active_texture(glow::TEXTURE2);
                gl.bind_texture(glow::TEXTURE_2D, Some(specks_tex));
                gl.uniform_1_i32(self.key.matte_cover.at("matteCell"), matte_cell as i32);
                gl.uniform_1_i32(self.key.matte_cover.at("speckCell"), speck_cell as i32);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                for unit in [glow::TEXTURE2, glow::TEXTURE1] {
                    gl.active_texture(unit);
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
                gl.active_texture(glow::TEXTURE0);
            }

            let matte_ab_tex = Self::target_with_format(
                gl,
                &mut self.key_scratch.matte_ab,
                matte_size,
                TextureFormat::Rg16f,
            )?;
            self.key.matte_ab.bind(full_quad);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(matte_cells_tex));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }

            let matte_blur_h_tex = Self::target_with_format(
                gl,
                &mut self.key_scratch.matte_blur_h,
                matte_size,
                TextureFormat::Rg16f,
            )?;
            self.key.matte_blur.bind(full_quad);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(matte_ab_tex));
                gl.uniform_2_i32(self.key.matte_blur.at("dir"), 1, 0);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }

            let matte_smooth_tex = Self::target_with_format(
                gl,
                &mut self.key_scratch.matte_smooth,
                matte_size,
                TextureFormat::Rg16f,
            )?;
            self.key.matte_blur.bind(full_quad);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(matte_blur_h_tex));
                gl.uniform_2_i32(self.key.matte_blur.at("dir"), 0, 1);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            matte_smooth_tex
        } else {
            reduced_tex
        };

        // Pass 2: matte application, foreground colour recovery, edge despill, look.
        keyed_target.bind();
        self.key.finish.bind(full_quad);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(reduced_tex));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(specks_tex));
            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(spill_tex));
            gl.active_texture(glow::TEXTURE3);
            gl.bind_texture(glow::TEXTURE_2D, Some(guide_tex));
            gl.active_texture(glow::TEXTURE4);
            gl.bind_texture(glow::TEXTURE_2D, Some(matte_tex));
            gl.uniform_3_i32(
                self.key.finish.at("cells"),
                speck_cell as i32,
                spill_cell as i32,
                matte_cell as i32,
            );
            gl.uniform_4_f32_slice(self.key.finish.at("keptUv"), &key.kept_uv);
            gl.uniform_1_f32(self.key.finish.at("spillStrength"), key.spill);
            gl.uniform_1_i32(
                self.key.finish.at("spillIsBlue"),
                i32::from(key.spill_is_blue),
            );
            gl.uniform_3_f32(
                self.key.finish.at("look"),
                look.brightness,
                look.contrast,
                look.saturation,
            );
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            for unit in [
                glow::TEXTURE4,
                glow::TEXTURE3,
                glow::TEXTURE2,
                glow::TEXTURE1,
            ] {
                gl.active_texture(unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        check_gl(gl)?;

        let result = (keyed_target.texture.name, keyed_target.texture.size);
        self.keyed_cache.push_back((cache_key, keyed_target));
        Ok(result)
    }

    fn axis_list(&mut self, axis: Axis) -> Result<glow::Texture, String> {
        let list = match self.axis_lists.iter().position(|(known, _)| *known == axis) {
            Some(index) => self.axis_lists.remove(index).expect("a known list").1,
            None => {
                let (size, bytes) = axis.list();
                Texture::new(self.gl, size, Some(&bytes))?
            }
        };
        let name = list.name;
        self.axis_lists.push_back((axis, list));
        while self.axis_lists.len() > AXIS_LISTS {
            self.axis_lists.pop_front();
        }
        Ok(name)
    }

    fn draw_layer(
        &mut self,
        layer: &GpuLayer,
        texture: glow::Texture,
        keyed_size: Option<Size>,
        canvas: Size,
    ) -> Result<(), String> {
        let gl = self.gl;
        let rect = layer.src_pixel_rect.map(|n| n as f32);
        let lists = if layer.bilinear || keyed_size.is_some() {
            None
        } else {
            let [mut x, y, width, height] = layer.src_pixel_rect;
            if layer.mirror_x {
                x = crate::compositor::mirrored_origin(x, width, layer.source.width);
            }
            let mut list = |origin, span, extent: i32, source_len| {
                self.axis_list(Axis {
                    origin,
                    span,
                    extent: extent.max(0) as u32,
                    source_len,
                    copied: layer.copied,
                })
            };
            Some([
                list(x, width, layer.dest_rect[2], layer.source.width)?,
                list(y, height, layer.dest_rect[3], layer.source.height)?,
            ])
        };
        let [x, y, w, h] = layer.dest_rect.map(|n| n as f32);
        self.draw.bind([
            x / canvas.0 as f32,
            y / canvas.1 as f32,
            w / canvas.0 as f32,
            h / canvas.1 as f32,
        ]);
        let radius = match layer.mask {
            GpuLayerMask::None => 0.0,
            GpuLayerMask::RoundedRect { radius_px } => radius_px.max(0.0),
            GpuLayerMask::Circle => -1.0,
        };
        let look = layer.camera_look.unwrap_or(GpuCameraLook {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        let (pixel_crop, bilinear, keyed) = if let Some(size) = keyed_size {
            let sx = size.0 as f32 / layer.source.width as f32;
            let sy = size.1 as f32 / layer.source.height as f32;
            (
                [rect[0] * sx, rect[1] * sy, rect[2] * sx, rect[3] * sy],
                true,
                true,
            )
        } else {
            (rect, layer.bilinear, false)
        };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            filter(gl, bilinear);
            gl.uniform_4_f32_slice(self.draw.at("pixelCrop"), &pixel_crop);
            gl.uniform_2_f32(self.draw.at("extent"), w, h);
            gl.uniform_1_f32(self.draw.at("radius"), radius);
            gl.uniform_3_f32(
                self.draw.at("look"),
                look.brightness,
                look.contrast,
                look.saturation,
            );
            for (name, flag) in [
                ("mirrorX", layer.mirror_x),
                ("linearSample", bilinear),
                ("bgra", !keyed && layer.source.is_bgra),
                ("opaque", !keyed && layer.opaque),
                ("premult", keyed || layer.premultiplied_alpha),
                ("keyed", keyed),
            ] {
                gl.uniform_1_i32(self.draw.at(name), i32::from(flag));
            }
            if let Some([columns, rows]) = lists {
                for (unit, name, list) in [(1, "columns", columns), (2, "rows", rows)] {
                    gl.active_texture(glow::TEXTURE0 + unit);
                    gl.bind_texture(glow::TEXTURE_2D, Some(list));
                    gl.uniform_1_i32(self.draw.at(name), unit as i32);
                }
                gl.active_texture(glow::TEXTURE0);
            }
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
        Ok(())
    }

    fn target(
        gl: &'g glow::Context,
        slot: &mut Option<Target<'g>>,
        size: Size,
    ) -> Result<glow::Texture, String> {
        Self::target_with_format(gl, slot, size, TextureFormat::Rgba8)
    }

    fn target_with_format(
        gl: &'g glow::Context,
        slot: &mut Option<Target<'g>>,
        size: Size,
        format: TextureFormat,
    ) -> Result<glow::Texture, String> {
        if slot
            .as_ref()
            .is_none_or(|t| t.texture.size != size || t.texture.format != format)
        {
            *slot = Some(Target::with_format(gl, size, format)?);
        }
        let target = slot.as_ref().expect("allocated target");
        target.bind();
        Ok(target.texture.name)
    }

    fn render(
        &mut self,
        request: &mut GpuCompositeRequest,
        wait: &ChipWait,
    ) -> Result<GpuCompositeOutput, RenderFault> {
        if self.generation != Some(request.privacy_generation) {
            self.clear_sources();
            self.generation = Some(request.privacy_generation);
        }
        let canvas = (request.canvas_width, request.canvas_height);
        preflight(GpuCompositorMode::Auto, canvas, false, Ok(())).map_err(RenderFault::Input)?;
        if !valid_texture_size(canvas, self.max_size)
            || request
                .preview_size
                .is_some_and(|size| !valid_texture_size(size, self.max_size))
            || request.layers.iter().any(|layer| {
                let src = &layer.source;
                let size = (src.width, src.height);
                !valid_texture_size(size, self.max_size)
                    || src.pixels.as_ref().as_ref().len() as u64 != rgba_bytes(size)
                    || layer.chroma_key.is_some_and(|key| !key.is_valid())
            })
        {
            return Err(RenderFault::Input(GpuFallbackReason::InvalidInput));
        }
        self.render_frame(request, canvas, wait)
    }

    fn render_frame(
        &mut self,
        request: &mut GpuCompositeRequest,
        canvas: Size,
        wait: &ChipWait,
    ) -> Result<GpuCompositeOutput, RenderFault> {
        let started = Instant::now();
        let mut hits = 0;
        let mut misses = 0;
        let mut upload = std::time::Duration::ZERO;
        let mut transient_sources = Vec::new();
        let mut transient_targets = Vec::new();
        let mut prepared = Vec::with_capacity(request.layers.len());
        for (layer_index, layer) in request.layers.iter().enumerate() {
            if layer.dest_rect[2] <= 0 || layer.dest_rect[3] <= 0 {
                continue;
            }
            let (src_texture, elapsed) =
                self.resolve_source(&layer.source, &mut transient_sources)?;
            if let Some(elapsed) = elapsed {
                misses += 1;
                upload += elapsed;
            } else {
                hits += 1;
            }
            let (texture, keyed_size) = if let Some(key) = layer.chroma_key {
                let (tex, size) =
                    self.prepare_keyed(layer, src_texture, key, &prepared, &mut transient_targets)?;
                (tex, Some(size))
            } else {
                (src_texture, None)
            };
            prepared.push(PreparedLayer {
                layer_index,
                texture,
                keyed_size,
            });
        }
        let gl = self.gl;
        let scene = Self::target(gl, &mut self.scene, canvas)?;
        let [r, g, b, a] = request.background_rgba.map(|b| f32::from(b) / 255.0);
        unsafe {
            gl.clear_color(r * a, g * a, b * a, a);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::BLEND);
            for program in [&self.draw, &self.pack] {
                gl.use_program(Some(program.name));
                gl.uniform_1_i32(
                    program.at("cpuScene"),
                    i32::from(request.cpu_scene_sampling),
                );
            }
        }
        for item in &prepared {
            self.draw_layer(
                &request.layers[item.layer_index],
                item.texture,
                item.keyed_size,
                canvas,
            )?;
        }
        drop(transient_targets);
        drop(transient_sources);
        unsafe {
            gl.disable(glow::BLEND);
        }
        let i420 = &mut request.output_i420;
        i420.clear();
        let mut preview = request
            .preview_size
            .map(|_| request.output_preview_bgra.take().unwrap_or_default());
        if let Some(bytes) = &mut preview {
            bytes.clear();
        }
        let mut readback = std::time::Duration::ZERO;
        let chroma = (canvas.0.div_ceil(2), canvas.1.div_ceil(2));
        let passes = if preview.is_some() { 4 } else { 3 };
        // Submit the next plane before collecting the preceding one. At most
        // two transfers are outstanding, and every result belongs to this frame.
        for plane in 0..passes {
            let (target, size, row) = match plane {
                0 => (0, (canvas.0.div_ceil(4), canvas.1), canvas.0),
                1 | 2 => (1, (chroma.0.div_ceil(4), chroma.1), chroma.0),
                _ => {
                    let size = request.preview_size.expect("preview pass");
                    (2, size, size.0 * 4)
                }
            };
            Self::target(gl, &mut self.targets[target], size)?;
            let program = if plane == 3 {
                &self.preview
            } else {
                &self.pack
            };
            program.bind([0.0, 0.0, 1.0, 1.0]);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(scene));
                gl.uniform_1_i32(program.at("plane"), plane as i32);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            let before = Instant::now();
            self.pbos[plane % 2].issue(Transfer {
                row: row as usize,
                stride: size.0 as usize * 4,
                rows: size.1 as usize,
                preview: plane == 3,
            })?;
            if plane > 0 {
                self.pbos[(plane - 1) % 2].collect(i420, &mut preview, wait)?;
            }
            readback += before.elapsed();
        }
        let before = Instant::now();
        self.pbos[(passes - 1) % 2].collect(i420, &mut preview, wait)?;
        readback += before.elapsed();
        let render = started.elapsed().saturating_sub(upload + readback);
        Ok(GpuCompositeOutput {
            i420: std::mem::take(i420),
            preview_bgra: preview,
            upload_us: upload.as_micros() as u64,
            render_us: render.as_micros() as u64,
            readback_us: readback.as_micros() as u64,
            waited: wait.waited(),
            cache_hits: hits,
            cache_misses: misses,
        })
    }
}

impl Drop for Renderer<'_> {
    fn drop(&mut self) {
        unsafe {
            self.gl.delete_vertex_array(self.vao);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_to_yuv_video_range_bt709;
    use crate::linux_vaapi::{QuarantineEntry, RenderNodeCandidate};
    use crate::live_background::gl::choose_compositor_node;

    #[test]
    fn mode_and_preflight() {
        use GpuCompositorMode::{Auto, Disabled};
        use GpuFallbackReason::*;
        for value in [None, Some("on"), Some("TRUE"), Some("1"), Some("auto")] {
            assert_eq!(GpuCompositorMode::parse(value), Auto);
        }
        for value in ["0", "off", "False", "invalid"] {
            assert_eq!(GpuCompositorMode::parse(Some(value)), Disabled);
        }
        assert_eq!(
            preflight(Disabled, (1, 1), false, Ok(())),
            Err(GpuFallbackReason::Disabled)
        );
        for size in [(0, 1), (1, 0)] {
            assert_eq!(preflight(Auto, size, false, Ok(())), Err(ZeroCanvas));
        }
        assert_eq!(preflight(Auto, (1, 1), true, Ok(())), Err(EditorChrome));
        for reason in [SoftwareRenderer, ContextLost, Quarantined, NoHardware] {
            assert_eq!(preflight(Auto, (1, 1), false, Err(reason)), Err(reason));
        }
        assert_eq!(preflight(Auto, (1, 1), false, Ok(())), Ok(()));
    }

    #[test]
    fn gpu_chroma_key_validates_bounds_and_finite_fields() {
        let spec = ChromaKeySpec {
            key_rgb: [0, 0, 255],
            max_angle_deg: 24.0,
            band_deg: 4.8,
            spill: 0.1,
            edges: crate::scene_geometry::ChromaKeyEdges::NONE,
        };
        let valid = GpuChromaKey::from_spec(&spec, 0);
        assert!(valid.is_valid());
        assert!(valid.spill_is_blue);
        assert!(valid.key_dir.is_some());

        let grey = GpuChromaKey::from_spec(
            &ChromaKeySpec {
                key_rgb: [128, 128, 128],
                ..spec
            },
            0,
        );
        assert!(grey.is_valid());
        assert!(grey.key_dir.is_none());

        for bad in [
            GpuChromaKey {
                max_angle_rad: f32::NAN,
                ..valid
            },
            GpuChromaKey {
                band_rad: -0.1,
                ..valid
            },
            GpuChromaKey {
                spill: 1.5,
                ..valid
            },
            GpuChromaKey {
                kept_uv: [0.6, 0.0, 0.4, 1.0],
                ..valid
            },
            GpuChromaKey {
                reduction_level: CHROMA_KEY_REDUCTION_LEVEL_MAX + 1,
                ..valid
            },
        ] {
            assert!(!bad.is_valid(), "expected invalid chroma key: {bad:?}");
        }
    }

    #[test]
    fn keyed_cache_variant_matching_preserves_distinct_reduction_levels() {
        let spec = ChromaKeySpec {
            key_rgb: [0, 0, 255],
            max_angle_deg: 24.0,
            band_deg: 4.8,
            spill: 0.1,
            edges: crate::scene_geometry::ChromaKeyEdges::NONE,
        };
        let neutral = GpuCameraLook {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
        };
        let make_key = |frame_id, level| KeyedCacheKey {
            source_key: 4,
            frame_id,
            width: 1920,
            height: 1080,
            is_bgra: true,
            chroma_key: GpuChromaKey::from_spec(&spec, level).key_bits(),
            look: neutral.key_bits(),
        };
        let full_f1 = make_key(1, 0);
        let full_f2 = make_key(2, 0);
        let thumb_f1 = make_key(1, 1);
        let thumb_f2 = make_key(2, 1);

        // Same variant across frames recycles its predecessor's entry.
        assert!(full_f1.same_variant(&full_f2));
        assert!(thumb_f1.same_variant(&thumb_f2));
        // Different reduction levels for the same camera do not evict each other.
        assert!(!full_f1.same_variant(&thumb_f1));
        assert!(!full_f1.same_variant(&thumb_f2));

        // Simulate cache insertion/recycling with both variants active in one frame.
        fn touch(cache: &mut VecDeque<KeyedCacheKey>, candidate: KeyedCacheKey) -> bool {
            if let Some(index) = cache.iter().position(|cached| *cached == candidate) {
                let entry = cache.remove(index).unwrap();
                cache.push_back(entry);
                return true;
            }
            if let Some(index) = cache
                .iter()
                .position(|cached| cached.same_variant(&candidate))
            {
                let _ = cache.remove(index);
            }
            while cache.len() >= KEYED_CACHE_ENTRIES {
                let _ = cache.pop_front();
            }
            cache.push_back(candidate);
            false
        }
        let mut cache: VecDeque<KeyedCacheKey> = VecDeque::new();

        assert!(!touch(&mut cache, full_f1));
        assert!(!touch(&mut cache, thumb_f1));
        assert_eq!(cache.len(), 2);
        // Unchanged frame hits both variants.
        assert!(touch(&mut cache, full_f1));
        assert!(touch(&mut cache, thumb_f1));
        // Next frame recycles each variant independently without growing the cache.
        assert!(!touch(&mut cache, full_f2));
        assert!(!touch(&mut cache, thumb_f2));
        assert_eq!(cache.len(), 2);
        assert!(touch(&mut cache, full_f2));
        assert!(touch(&mut cache, thumb_f2));
    }

    #[test]
    fn inherited_vaapi_pin_never_overrides_either_quarantine() {
        let gpu = |number| RenderNodeCandidate {
            path: format!("/dev/dri/renderD{number}").into(),
            driver: None,
            device: None,
        };
        let nodes = [gpu(128), gpu(129)];
        let pin = Some(nodes[0].path.as_path());
        let entry = [QuarantineEntry {
            node: nodes[0].node_name(),
            driver: None,
            device: None,
            ffmpeg_path: String::new(),
            probe_started_at_unix_secs: 0,
            quarantined_at_unix_secs: 1,
            timed_out_after_secs: None,
            boot_id: None,
        }];
        for (vaapi, compositor) in [(entry.as_slice(), &[][..]), (&[][..], entry.as_slice())] {
            assert_eq!(
                choose_compositor_node(&nodes, None, pin, vaapi, compositor),
                Err(LiveBackgroundStillReason::QuarantinedNode)
            );
            assert_eq!(
                choose_compositor_node(&nodes, None, None, vaapi, compositor),
                Ok(nodes[1].clone())
            );
            assert_eq!(
                choose_compositor_node(&nodes, pin, None, vaapi, compositor),
                Ok(nodes[0].clone())
            );
        }
    }

    /// The processor copies a layer that is drawn 1:1. Its rule for all others
    /// rounds some columns of the usual sizes to the one before.
    #[test]
    fn a_copied_layer_reads_every_column_once() {
        let listed = |extent: u32, copied| {
            let (_, bytes) = Axis {
                origin: 0.0,
                span: f64::from(extent),
                extent,
                source_len: extent,
                copied,
            }
            .list();
            let (columns, _) = bytes.as_chunks::<4>();
            let mut columns: Vec<_> = columns.iter().map(|at| u32::from_le_bytes(*at)).collect();
            columns.truncate(extent as usize);
            columns
        };
        for extent in [360, 640, 720, 1080, 1280, 1440, 1920, 2160, 2560, 3840] {
            assert!(listed(extent, true).into_iter().eq(0..extent), "{extent}");
        }
        // A mirrored or cut 1:1 layer is not copied, and stays as the
        // processor draws it: column 123 of 1920 shows 122.
        assert_eq!(listed(1920, false)[123], 122);
    }

    fn layer(size: Size, pixels: Vec<u8>) -> GpuLayer {
        GpuLayer {
            source: GpuTextureSource {
                source_key: 1,
                frame_id: 1,
                width: size.0,
                height: size.1,
                is_bgra: false,
                pixels: Arc::new(pixels),
            },
            dest_rect: [0, 0, size.0 as i32, size.1 as i32],
            src_pixel_rect: [0.0, 0.0, f64::from(size.0), f64::from(size.1)],
            copied: false,
            mirror_x: false,
            bilinear: false,
            mask: GpuLayerMask::None,
            camera_look: None,
            chroma_key: None,
            opaque: true,
            premultiplied_alpha: false,
        }
    }

    fn request(
        size: Size,
        layer: GpuLayer,
        preview: Option<Size>,
        generation: u64,
    ) -> GpuCompositeRequest {
        GpuCompositeRequest {
            canvas_width: size.0,
            canvas_height: size.1,
            background_rgba: [0, 0, 0, 255],
            layers: vec![layer],
            preview_size: preview,
            cpu_scene_sampling: false,
            privacy_generation: generation,
            may_wait: COMMAND_TIMEOUT,
            output_i420: vec![0xee; 23],
            output_preview_bgra: Some(vec![0xee; 17]),
        }
    }

    #[test]
    fn unsent_frames_keep_their_buffers_and_retire_the_worker() {
        for disconnected in [false, true] {
            let (commands, rx) = mpsc::sync_channel(1);
            if disconnected {
                drop(rx);
            } else {
                assert!(commands.try_send(Command::Stop).is_ok());
            }
            let mut compositor = LinuxGlCompositor {
                commands: Some(commands),
                done: None,
                worker: None,
                teardown_timeout: TEARDOWN_TIMEOUT,
                max_texture_size: 8,
                healthy: true,
                loss: None,
                practice: None,
                clearing: None,
                let_go: Arc::default(),
            };
            // The first call encounters the send error. The second is already unhealthy.
            for _ in 0..2 {
                let frame = request((1, 1), layer((1, 1), vec![0; 4]), None, 0);
                let allocation = frame.output_i420.as_ptr();
                let Err((GpuFallbackReason::ContextLost, Some(bytes))) =
                    compositor.composite(frame)
                else {
                    panic!("an unsent request must return its buffer");
                };
                assert_eq!(bytes.as_ptr(), allocation);
                assert!(!compositor.healthy);
            }
        }
    }

    #[test]
    fn stalled_composite_times_out_and_detaches_on_drop() {
        let (commands, rx) = mpsc::sync_channel(1);
        let (release, stalled) = mpsc::channel::<()>();
        let worker = thread::spawn(move || {
            let command = rx.recv().unwrap();
            // Keep the reply sender alive as a stalled driver would. The outer
            // limit also lets the test finish if Drop regresses to joining.
            let _ = stalled.recv_timeout(Duration::from_secs(5));
            drop(command);
        });
        let mut compositor = LinuxGlCompositor {
            commands: Some(commands),
            done: None,
            worker: Some(worker),
            teardown_timeout: TEARDOWN_TIMEOUT,
            max_texture_size: 8,
            healthy: true,
            loss: None,
            practice: None,
            clearing: None,
            let_go: Arc::default(),
        };
        let frame = request((1, 1), layer((1, 1), vec![0; 4]), None, 0);
        assert!(matches!(
            compositor.composite(frame),
            Err((GpuFallbackReason::ContextLost, None))
        ));
        assert!(!compositor.healthy);
        drop(compositor);
        release
            .send(())
            .expect("render thread waited for the stalled worker");
    }

    #[test]
    fn healthy_stop_bounds_stalled_teardown_and_blocks_reopen_until_release() {
        let tracker = Arc::new(CleanupTracker::default());
        let lease = tracker.acquire(Duration::from_millis(50)).unwrap();
        let (commands, rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::channel();
        let (release, stalled) = mpsc::channel::<()>();
        let worker = thread::spawn(move || {
            let _lease = lease;
            let _ = rx.recv();
            let _ = stalled.recv_timeout(Duration::from_secs(5));
            drop(_lease);
            let _ = done_tx.send(());
        });
        let compositor = LinuxGlCompositor {
            commands: Some(commands),
            done: Some(done_rx),
            worker: Some(worker),
            teardown_timeout: Duration::from_millis(40),
            max_texture_size: 8,
            healthy: true,
            loss: None,
            practice: None,
            clearing: None,
            let_go: Arc::default(),
        };
        let started = Instant::now();
        drop(compositor);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "normal stop must detach when teardown stalls"
        );
        // While teardown is still stalled, reopening must be refused.
        assert!(tracker.acquire(Duration::from_millis(20)).is_none());
        release
            .send(())
            .expect("drop waited for the stalled teardown");
        // Once teardown returns, a replacement worker can acquire the lease.
        let replacement = tracker
            .acquire(Duration::from_secs(1))
            .expect("reopen should succeed after teardown finishes");
        drop(replacement);
    }

    /// A worker thread that answers as `serve` says, without a chip.
    fn start_fake(
        cleanup: &Arc<CleanupTracker>,
        serve: impl FnOnce(mpsc::Receiver<Command>) + Send + 'static,
    ) -> Result<LinuxGlCompositor, OpenFailure> {
        LinuxGlCompositor::start_on(cleanup, move |ready, rx| {
            let _ = ready.send(Ok(4096));
            serve(rx);
            Ok(())
        })
    }

    fn small_request(generation: u64) -> GpuCompositeRequest {
        request((1, 1), layer((1, 1), vec![0; 4]), None, generation)
    }

    /// Waits for what another thread is about to have ready.
    fn soon<T>(mut look: impl FnMut() -> Option<T>) -> T {
        let given_up_at = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < given_up_at, "it never came");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// How a round of four went whose pictures take these times: how many were
    /// drawn, and whether the chip was lost.
    fn round_of_four(
        mut draw: impl FnMut(usize, &AtomicBool) -> Result<(), RenderFault>,
    ) -> (Vec<PracticeAnswer>, usize, bool) {
        let (reply, answers) = mpsc::channel();
        let cut = Arc::<AtomicBool>::default();
        let practice = PracticeRequest {
            scene: small_request(1),
            pictures: 4,
            asked_at: Instant::now(),
            let_go: Arc::default(),
            cut: cut.clone(),
            reply,
        };
        let mut drawn = 0;
        let lost = practice.run(|_, _, first| {
            assert_eq!(first, drawn == 0, "all others upload again");
            drawn += 1;
            draw(drawn, &cut)
        });
        (answers.iter().collect(), drawn, lost)
    }

    #[test]
    fn a_practice_round_goes_on_only_while_the_chip_is_quick() {
        let (answers, drawn, lost) = round_of_four(|_, _| Ok(()));
        assert_eq!((drawn, lost), (4, false));
        let last: Vec<_> = answers.iter().map(|answer| answer.last).collect();
        assert_eq!(last, [false, false, false, true]);
        // Each is timed by itself, not from the start of the round.
        let (answers, drawn, _) = round_of_four(|nth, _| {
            thread::sleep(Duration::from_millis(if nth == 1 { 60 } else { 0 }));
            Ok(())
        });
        assert_eq!(drawn, 4);
        assert!(answers[0].took >= Duration::from_millis(60));
        // A slow one ends the round: it has to start again anyway.
        let (answers, drawn, lost) = round_of_four(|nth, _| {
            thread::sleep(if nth == 2 {
                PRACTICE_SLOW * 2
            } else {
                Duration::ZERO
            });
            Ok(())
        });
        assert_eq!((answers.len(), drawn, lost), (2, 2, false));
        assert!(answers[1].last && answers[1].took > PRACTICE_SLOW);
        let (answers, drawn, lost) =
            round_of_four(|_, _| Err(RenderFault::Input(GpuFallbackReason::InvalidInput)));
        assert_eq!((answers.len(), drawn, lost), (1, 1, false));
        assert!(matches!(answers[0].outcome, PracticeOutcome::Rejected));
        let (_, drawn, lost) = round_of_four(|_, _| Err("a driver error".to_string().into()));
        assert_eq!((drawn, lost), (1, true));
        // A clearing: no other picture of what has to go.
        let (answers, drawn, lost) = round_of_four(|nth, cut| {
            cut.store(nth == 2, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!((answers.len(), drawn, lost), (2, 2, false));
        assert!(!answers[1].last);
    }

    #[test]
    fn practice_and_clearing_never_wait_for_a_busy_worker() {
        let cleanup = Arc::new(CleanupTracker::default());
        let (release, busy) = mpsc::channel::<()>();
        let (seen, commands) = mpsc::channel();
        let mut worker = start_fake(&cleanup, move |rx| {
            while let Ok(command) = rx.recv() {
                match command {
                    Command::Practise(practice) => {
                        practice.run(|scene, _, _| {
                            let _ = seen.send(("practise", scene.privacy_generation));
                            let _ = busy.recv();
                            Ok(())
                        });
                    }
                    Command::Invalidate(_) => {
                        let _ = seen.send(("clear", 0));
                    }
                    _ => break,
                }
            }
        })
        .unwrap();
        // The worker is inside its first picture until it is released, and
        // every one of these returns all the same.
        assert!(worker.practise(small_request(1), 4));
        assert_eq!(commands.recv().unwrap(), ("practise", 1));
        assert!(matches!(worker.practice_news(), PracticeNews::Waiting));
        assert!(worker.forget_sources());
        assert!(!worker.forget_sources(), "one clearing at a time");
        assert!(!worker.practise(small_request(2), 4));
        assert!(matches!(worker.practice_news(), PracticeNews::Waiting));
        release.send(()).unwrap();
        let mut news = || {
            soon(|| match worker.practice_news() {
                PracticeNews::Waiting => None,
                news => Some(news),
            })
        };
        // The clearing ends the round after the picture it was at.
        assert!(matches!(news(), PracticeNews::Answer(answer) if !answer.last));
        assert!(matches!(news(), PracticeNews::Over));
        assert_eq!(commands.recv().unwrap(), ("clear", 0));
        soon(|| worker.practise(small_request(3), 4).then_some(()));
        assert_eq!(commands.recv().unwrap(), ("practise", 3));
        // Letting go does not wait for that picture either; the lease does.
        worker.abandon();
        assert!(cleanup.acquire(Duration::ZERO).is_none());
        release.send(()).unwrap();
        assert!(cleanup.acquire(Duration::from_secs(20)).is_some());
    }

    #[test]
    fn the_engine_ends_only_once_no_probe_is_armed() {
        let probes = Arc::new(ArmedProbes::default());
        // One worker clears its sentinel after 700 ms, one never does.
        let (slow, stuck) = (probes.arm().unwrap(), probes.arm().unwrap());
        let cleared = Arc::new(AtomicBool::new(false));
        let clearing = {
            let cleared = cleared.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(700));
                cleared.store(true, Ordering::SeqCst);
                drop(slow);
            })
        };
        assert!(!probes.end(Duration::from_millis(20)), "both are armed");
        assert!(probes.arm().is_none(), "an engine that ends arms no more");
        drop(stuck);
        assert!(probes.end(Duration::from_secs(20)));
        assert!(cleared.load(Ordering::SeqCst), "it did not wait");
        clearing.join().unwrap();
        // Nothing armed, nothing to wait for.
        assert!(ArmedProbes::default().end(Duration::ZERO));
    }

    #[test]
    fn a_worker_is_armed_until_its_first_picture() {
        let Some(_guard) = hardware_test_guard() else {
            return;
        };
        let armed = || ARMED_PROBES.lock().armed;
        for draws in [true, false] {
            assert_eq!(armed(), 0);
            let mut worker = LinuxGlCompositor::start().unwrap();
            assert_eq!(armed(), 1);
            if draws {
                // Practice, as in a run: on a full chip a shown one can be too
                // late when it is the first.
                assert!(worker.practise(small_request(1), 1));
                let news = soon(|| match worker.practice_news() {
                    PracticeNews::Waiting => None,
                    news => Some(news),
                });
                // A worker that was lost is not armed either.
                assert!(matches!(
                    news,
                    PracticeNews::Answer(PracticeAnswer {
                        outcome: PracticeOutcome::Drawn,
                        ..
                    })
                ));
                assert_eq!(armed(), 0);
            }
            worker.abandon();
            soon(|| (armed() == 0).then_some(()));
            assert!(
                COMPOSITOR_CLEANUP
                    .acquire(Duration::from_secs(20))
                    .is_some()
            );
        }
    }

    #[test]
    fn a_practice_picture_may_take_far_longer_than_a_shown_one() {
        let practice = |asked_at| ChipWait::Practice {
            asked_at,
            let_go: Arc::default(),
        };
        // The chip is done in the eighth slice, after 700 ms.
        let done_in_the_eighth = |slices: &mut Vec<Duration>, slice| {
            slices.push(slice);
            match slices.len() {
                8 => glow::CONDITION_SATISFIED,
                _ => glow::TIMEOUT_EXPIRED,
            }
        };
        let mut slices = Vec::new();
        let shown =
            ChipWait::shown(COMMAND_TIMEOUT).run(|slice| done_in_the_eighth(&mut slices, slice));
        assert!(matches!(shown, Err(RenderFault::Wait(_))));
        assert_eq!(slices, [FENCE_TIMEOUT]);
        slices.clear();
        practice(Instant::now())
            .run(|slice| done_in_the_eighth(&mut slices, slice))
            .unwrap();
        assert_eq!(slices, [PRACTICE_SLICE; 8]);
        // One that never comes ends at the limit, counted from handing it
        // over, whichever of its waits that is.
        let asked_at = Instant::now() - (PRACTICE_LIMIT - Duration::from_millis(250));
        let never = practice(asked_at).run(|slice| {
            assert!(slice <= PRACTICE_SLICE);
            thread::sleep(slice);
            glow::TIMEOUT_EXPIRED
        });
        assert!(matches!(never, Err(RenderFault::Wait(_))));
        let took = asked_at.elapsed();
        assert!(took >= PRACTICE_LIMIT);
        let PracticeOutcome::Lost(loss) = practice_outcome(never, took) else {
            panic!("a picture that never comes is a loss");
        };
        assert_eq!((loss.limit, loss.waited), (ChipLimit::Practice, took));
        // A driver that refuses to wait is not asked again.
        let mut asked = 0;
        let refused = practice(Instant::now()).run(|_| {
            asked += 1;
            glow::WAIT_FAILED
        });
        assert!(matches!(refused, Err(RenderFault::Driver(_))));
        assert_eq!(asked, 1);
    }

    #[test]
    fn the_waits_of_a_shown_picture_share_one_limit() {
        let limit = Duration::from_millis(240);
        let wait = ChipWait::shown(limit);
        wait.run(|slice| {
            assert_eq!(slice, limit);
            thread::sleep(Duration::from_millis(40));
            glow::CONDITION_SATISFIED
        })
        .unwrap();
        // The thread gets no core for longer than the limit: that is not the
        // chip's.
        thread::sleep(limit);
        let first = wait.waited();
        assert!(
            first >= Duration::from_millis(40) && first < limit,
            "{first:?}"
        );
        let late = wait.run(|slice| {
            assert_eq!(slice, limit - first);
            thread::sleep(slice);
            glow::TIMEOUT_EXPIRED
        });
        let Err(RenderFault::Wait(waited)) = late else {
            panic!("over the limit: {late:?}");
        };
        // Both waits, not the last one alone.
        assert!(waited >= limit, "{waited:?}");
        // The limit is used up, and the chip is done: no loss.
        wait.run(|slice| {
            assert_eq!(slice, Duration::ZERO);
            glow::ALREADY_SIGNALED
        })
        .unwrap();
    }

    #[test]
    fn a_worker_that_is_let_go_stops_waiting_for_its_practice_picture() {
        // It may be the end of the engine: the probe sentinel goes with the
        // worker, so the worker has to go.
        for close in [true, false] {
            let cleanup = Arc::new(CleanupTracker::default());
            let (waiting, is_waiting) = mpsc::channel();
            let mut worker = start_fake(&cleanup, move |rx| {
                let Ok(Command::Practise(practice)) = rx.recv() else {
                    panic!("a practice picture comes first");
                };
                practice.run(|_, wait, _| {
                    wait.run(|slice| {
                        let _ = waiting.send(());
                        thread::sleep(slice);
                        glow::TIMEOUT_EXPIRED
                    })
                });
            })
            .unwrap();
            assert!(worker.practise(small_request(1), 4));
            is_waiting.recv().unwrap();
            let let_go_at = Instant::now();
            if close {
                drop(worker);
            } else {
                worker.abandon();
            }
            assert!(cleanup.acquire(PRACTICE_LIMIT).is_some());
            assert!(let_go_at.elapsed() < PRACTICE_LIMIT / 2);
        }
    }

    #[test]
    fn a_picture_right_after_a_clearing_is_no_loss() {
        let cleanup = Arc::new(CleanupTracker::default());
        let (release, busy) = mpsc::channel::<()>();
        let mut worker = start_fake(&cleanup, move |rx| {
            // Not even the clearing is read before the picture is there.
            let _ = busy.recv();
            let mut cleared = 0;
            while let Ok(command) = rx.recv() {
                match command {
                    Command::Invalidate(reply) => {
                        cleared += 1;
                        let _ = reply.send(());
                    }
                    Command::Composite(request, reply) => {
                        let _ = reply.send(Err(WorkerFailure {
                            reason: GpuFallbackReason::InvalidInput,
                            recycled: vec![cleared; request.output_i420.len()],
                            loss: None,
                        }));
                    }
                    _ => break,
                }
            }
        })
        .unwrap();
        assert!(worker.forget_sources());
        assert!(!worker.forget_sources());
        let releasing = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            release.send(()).unwrap();
        });
        let Err((GpuFallbackReason::InvalidInput, Some(bytes))) =
            worker.composite(small_request(1))
        else {
            panic!("the picture found no room behind the clearing");
        };
        assert_eq!(bytes[0], 1, "cleared before the picture");
        assert!(worker.healthy);
        releasing.join().unwrap();
    }

    #[test]
    fn a_stuck_worker_is_never_joined_by_a_second_one() {
        let cleanup = Arc::new(CleanupTracker::default());
        let (release, stuck) = mpsc::channel::<()>();
        let mut worker = start_fake(&cleanup, move |rx| {
            let command = rx.recv();
            let _ = stuck.recv();
            drop(command);
        })
        .unwrap();
        assert!(worker.composite(small_request(1)).is_err());
        let loss = worker.take_loss();
        assert_eq!(loss.limit, ChipLimit::Picture);
        assert!(loss.waited >= COMMAND_TIMEOUT);
        drop(worker);
        // The next one is asked for on a thread of its own, and refused there
        // before anything of it runs.
        let started = Arc::new(Mutex::new(0));
        let (tracker, count) = (cleanup.clone(), started.clone());
        let opening = LinuxGlCompositor::aside(move || {
            start_fake(&tracker, move |_| *count.lock().unwrap() += 1)
        });
        let Err(OpenFailure::Lost(loss)) = soon(|| opening.try_recv().ok()) else {
            panic!("a second worker opened beside the stuck one");
        };
        assert_eq!(loss.limit, ChipLimit::Start);
        assert_eq!(*started.lock().unwrap(), 0);
        // Once the driver lets go, a new one may open.
        release.send(()).unwrap();
        assert!(cleanup.acquire(Duration::from_secs(20)).is_some());
    }

    #[test]
    fn a_loss_names_its_limit() {
        for (fault, limit, waited) in [
            (
                RenderFault::Wait(Duration::from_millis(251)),
                ChipLimit::Wait,
                Duration::from_millis(251),
            ),
            (
                RenderFault::Driver("GL error 0x505".into()),
                ChipLimit::Error,
                Duration::ZERO,
            ),
        ] {
            assert_eq!(fault.reason(), GpuFallbackReason::ContextLost);
            let loss = fault.into_loss().unwrap();
            assert_eq!((loss.limit, loss.waited), (limit, waited));
        }
        let input = RenderFault::Input(GpuFallbackReason::InvalidInput);
        assert_eq!(input.reason(), GpuFallbackReason::InvalidInput);
        assert_eq!(input.into_loss(), None, "one scene is no loss");
        // A worker that ends without a word is an error, not a slow chip.
        let cleanup = Arc::new(CleanupTracker::default());
        let mut worker = start_fake(&cleanup, |rx| drop(rx.recv())).unwrap();
        assert!(worker.composite(small_request(1)).is_err());
        assert_eq!(worker.take_loss(), ChipLoss::error(WORKER_ENDED));
    }

    #[test]
    fn the_stall_for_tests_is_refused_in_packaged_builds() {
        let stall = |after, hold| {
            Ok(Some(TestStall {
                after,
                hold: Duration::from_millis(hold),
            }))
        };
        assert_eq!(TestStall::resolve(true, Some("first:700")), stall(0, 700));
        assert_eq!(
            TestStall::resolve(true, Some("after:100:600")),
            stall(100, 600)
        );
        for unset in [None, Some(" ")] {
            assert_eq!(TestStall::resolve(false, unset), Ok(None));
        }
        assert!(TestStall::resolve(false, Some("first:700")).is_err());
        for wrong in ["700", "first", "first:x", "after:100", "later:1:2"] {
            assert!(TestStall::resolve(true, Some(wrong)).is_err(), "{wrong}");
        }
    }

    fn parity(worker: &mut LinuxGlCompositor, size: Size) {
        let (w, h) = size;
        // Vary both axes and all four members of each 2x2 chroma footprint.
        let rgb = |x: u32, y: u32| {
            [
                (7 * x + y) as u8,
                (91 * x + 13 * y) as u8,
                (x + 31 * y) as u8,
            ]
        };
        let mut pixels = Vec::new();
        let mut expected = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = rgb(x, y);
                pixels.extend([r, g, b, 255]);
                expected.push(rgb_to_yuv_video_range_bt709(r, g, b).0);
            }
        }
        let mut v_plane = Vec::new();
        for y in (0..h).step_by(2) {
            for x in (0..w).step_by(2) {
                let block = [
                    rgb(x, y),
                    rgb((x + 1).min(w - 1), y),
                    rgb(x, (y + 1).min(h - 1)),
                    rgb((x + 1).min(w - 1), (y + 1).min(h - 1)),
                ];
                let [r, g, b] = std::array::from_fn(|i| {
                    ((block.iter().map(|pixel| u16::from(pixel[i])).sum::<u16>() + 2) / 4) as u8
                });
                let (_, u, v) = rgb_to_yuv_video_range_bt709(r, g, b);
                expected.push(u);
                v_plane.push(v);
            }
        }
        expected.extend(v_plane);
        let frame = worker
            .composite(request(size, layer(size, pixels), None, 0))
            .unwrap();
        assert!(frame.preview_bgra.is_none());
        assert_eq!(frame.i420.len(), expected.len());
        for (index, (actual, reference)) in frame.i420.iter().zip(expected).enumerate() {
            assert!(
                actual.abs_diff(reference) <= 2,
                "{size:?} byte {index}: {actual} vs {reference}"
            );
        }
    }

    fn cache_and_preview(worker: &mut LinuxGlCompositor) {
        // Bilinear 2:1 downsampling averages each asymmetric BGRA block.
        let mut src = layer(
            (4, 4),
            (0..4)
                .flat_map(|y| (0..4).flat_map(move |x| [x * 40, y * 60, 150, 255]))
                .collect(),
        );
        src.source.is_bgra = true;
        let composite = |worker: &mut LinuxGlCompositor, src: &GpuLayer, generation| {
            worker
                .composite(request((4, 4), src.clone(), Some((2, 2)), generation))
                .unwrap()
        };
        let original = composite(worker, &src, 1);
        let expected = [
            20, 30, 150, 255, 100, 30, 150, 255, 20, 150, 150, 255, 100, 150, 150, 255,
        ];
        assert_eq!(original.preview_bgra.as_deref().unwrap(), expected);
        assert_eq!((original.cache_hits, original.cache_misses), (0, 1));

        src.source.pixels = Arc::new([51, 71, 91, 255].repeat(16));
        let cached = composite(worker, &src, 1);
        assert_eq!(
            (cached.cache_hits, cached.cache_misses, cached.upload_us),
            (1, 0, 0)
        );
        assert_eq!(cached.preview_bgra, original.preview_bgra);
        let fresh = composite(worker, &src, 2);
        assert_eq!((fresh.cache_hits, fresh.cache_misses), (0, 1));
        assert_eq!(fresh.preview_bgra.unwrap(), [51, 71, 91, 255].repeat(4));
        assert!(worker.forget_sources());
        let fresh = composite(worker, &src, 2);
        assert_eq!((fresh.cache_hits, fresh.cache_misses), (0, 1));

        // A new frame for this source evicts its predecessor in the same generation.
        src.source.frame_id = 2;
        assert_eq!(composite(worker, &src, 2).cache_misses, 1);
        src.source.frame_id = 1;
        assert_eq!(composite(worker, &src, 2).cache_misses, 1);
    }

    fn masks_and_look(worker: &mut LinuxGlCompositor) {
        let mut src = layer((1, 1), vec![200, 120, 40, 255]);
        src.dest_rect = [0, 0, 12, 12];
        src.camera_look = Some(GpuCameraLook {
            brightness: 0.05,
            contrast: 1.2,
            saturation: 0.65,
        });
        // camera_look_rgb_f64 for RGB(200, 120, 40) with the settings above,
        // rounded to bytes in preview BGRA order. Contrast adjusts luma only.
        let expected = [85, 137, 189];
        for (mask, top_edge_colored) in [
            (GpuLayerMask::RoundedRect { radius_px: 3.0 }, true),
            (GpuLayerMask::Circle, false),
        ] {
            src.mask = mask;
            let frame = worker
                .composite(request((12, 12), src.clone(), Some((12, 12)), 4))
                .unwrap();
            let pixels = frame.preview_bgra.unwrap();
            assert_eq!(&pixels[0..4], &[0, 0, 0, 255]);
            assert_eq!(pixels[8] != 0, top_edge_colored);
            let center = (6 * 12 + 6) * 4;
            for (byte, expected) in pixels[center..center + 3].iter().zip(expected) {
                assert!(
                    byte.abs_diff(expected) <= 1,
                    "look channel {byte} vs {expected}"
                );
            }
        }
    }

    fn layer_order_and_alpha(worker: &mut LinuxGlCompositor) {
        let mut base = layer((1, 1), vec![0, 0, 100, 255]);
        base.dest_rect = [0, 0, 3, 1];
        for premult in [false, true] {
            // After cropping to the first three texels, mirroring and clipping
            // the left edge, the visible overlay samples are green then red.
            let v = if premult { 100 } else { 200 };
            let mut overlay = layer(
                (4, 1),
                vec![v, 0, 0, 128, 0, v, 0, 128, 0, 0, v, 128, 255, 255, 255, 255],
            );
            overlay.source.frame_id = u64::from(premult);
            overlay.dest_rect = [-1, 0, 3, 1];
            overlay.src_pixel_rect = [0.0, 0.0, 3.0, 1.0];
            overlay.mirror_x = true;
            overlay.opaque = false;
            overlay.premultiplied_alpha = premult;
            let mut req = request((3, 1), base.clone(), Some((3, 1)), 5);
            req.layers.push(overlay);
            let pixels = worker.composite(req).unwrap().preview_bgra.unwrap();
            for (actual, expected) in pixels
                .iter()
                .zip([50, 100, 0, 255, 50, 0, 100, 255, 100, 0, 0, 255])
            {
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "alpha channel {actual} vs {expected}"
                );
            }
        }
    }

    fn chroma_key_composites_and_caches(worker: &mut LinuxGlCompositor) {
        let spec = ChromaKeySpec {
            key_rgb: [0, 0, 255],
            max_angle_deg: 24.0,
            band_deg: 4.8,
            spill: 0.5,
            edges: crate::scene_geometry::ChromaKeyEdges::NONE,
        };
        let (w, h) = (32u32, 32u32);
        let mut base = layer((w, h), [200, 30, 20, 255].repeat((w * h) as usize));
        base.source.source_key = 10;
        // Left half pure blue screen, right half warm subject in BGRA order.
        let mut cam_pixels = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                if x < w / 2 {
                    cam_pixels.extend([240, 20, 10, 255]); // BGRA blue screen
                } else {
                    cam_pixels.extend([40, 110, 210, 255]); // BGRA warm subject
                }
            }
        }
        let mut cam = layer((w, h), cam_pixels);
        cam.source.source_key = 11;
        cam.source.is_bgra = true;
        cam.bilinear = true;
        cam.opaque = false;
        cam.chroma_key = Some(GpuChromaKey::from_spec(&spec, 0));

        let mut req = request((w, h), base.clone(), Some((w, h)), 6);
        req.layers.push(cam.clone());
        let first = worker.composite(req).unwrap();
        let pixels = first.preview_bgra.unwrap();
        // Far-left column keys out to show the red base (BGRA: B=20, G=30, R=200).
        let left = (16 * w as usize + 2) * 4;
        assert!(
            pixels[left].abs_diff(20) <= 2
                && pixels[left + 1].abs_diff(30) <= 2
                && pixels[left + 2].abs_diff(200) <= 2,
            "keyed background pixel: {:?}",
            &pixels[left..left + 4]
        );
        // Far-right column keeps the warm subject (BGRA: B=40, G=110, R=210).
        let right = (16 * w as usize + (w as usize - 3)) * 4;
        assert!(
            pixels[right].abs_diff(40) <= 2
                && pixels[right + 1].abs_diff(110) <= 2
                && pixels[right + 2].abs_diff(210) <= 2,
            "kept subject pixel: {:?}",
            &pixels[right..right + 4]
        );

        // Second tick with the same frame hits both source and keyed caches.
        let mut req2 = request((w, h), base.clone(), Some((w, h)), 6);
        req2.layers.push(cam.clone());
        let cached = worker.composite(req2).unwrap();
        assert_eq!((cached.cache_hits, cached.cache_misses), (2, 0));
        assert_eq!(cached.preview_bgra.unwrap(), pixels);

        // Two layers sharing the same camera at different reduction levels
        // coexist in the keyed cache without evicting each other.
        let mut thumb = cam.clone();
        thumb.dest_rect = [0, 0, (w / 2) as i32, (h / 2) as i32];
        thumb.chroma_key = Some(GpuChromaKey::from_spec(&spec, 1));
        let mut multi = request((w, h), base.clone(), Some((w, h)), 6);
        multi.layers.push(cam.clone());
        multi.layers.push(thumb.clone());
        let multi_first = worker.composite(multi).unwrap();
        let mut multi_again = request((w, h), base, Some((w, h)), 6);
        multi_again.layers.push(cam);
        multi_again.layers.push(thumb);
        let multi_cached = worker.composite(multi_again).unwrap();
        assert_eq!((multi_cached.cache_hits, multi_cached.cache_misses), (3, 0));
        assert_eq!(
            multi_cached.preview_bgra.unwrap(),
            multi_first.preview_bgra.unwrap()
        );

        // Reject invalid chroma key without corrupting worker health.
        let mut bad_layer = layer((4, 4), vec![0; 64]);
        bad_layer.chroma_key = Some(GpuChromaKey {
            spill: 2.0,
            ..GpuChromaKey::from_spec(&spec, 0)
        });
        assert!(matches!(
            worker.composite(request((4, 4), bad_layer, None, 6)),
            Err((GpuFallbackReason::InvalidInput, Some(_)))
        ));
    }

    #[test]
    fn hardware_compositor_pixels_and_privacy() {
        let Some(_probe) = hardware_test_guard() else {
            return;
        };
        let mut worker = match LinuxGlCompositor::start() {
            Ok(worker) => worker,
            Err(OpenFailure::Final(reason)) => {
                eprintln!("SKIP compositor hardware tests: {reason:?}");
                return;
            }
            Err(OpenFailure::Lost(loss)) => panic!("GPU compositor startup: {loss:?}"),
        };
        let invalid = request((2, 2), layer((2, 2), vec![]), None, 0);
        let allocation = invalid.output_i420.as_ptr();
        let Err((GpuFallbackReason::InvalidInput, Some(bytes))) = worker.composite(invalid) else {
            panic!("invalid texture must return the supplied I420 buffer");
        };
        assert_eq!(bytes.as_ptr(), allocation);
        // Awake first, as in a run: on a busy machine the first picture can
        // take longer than a shown one may.
        assert!(worker.practise(small_request(0), 1));
        soon(|| matches!(worker.practice_news(), PracticeNews::Answer(_)).then_some(()));
        for size in [(640, 360), (322, 182), (17, 9)] {
            parity(&mut worker, size);
        }
        cache_and_preview(&mut worker);
        masks_and_look(&mut worker);
        layer_order_and_alpha(&mut worker);
        chroma_key_composites_and_caches(&mut worker);
    }
}

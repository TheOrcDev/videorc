use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex as StdMutex, TryLockError, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::FutureExt;
use image::ImageEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
#[cfg(any(target_os = "macos", test))]
use rayon::prelude::*;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use uuid::Uuid;

use crate::camera_capture::{
    CameraFormatSummary, camera_capability_matrix_for_id, parse_native_camera_id,
    parse_windows_dshow_camera_id,
};
#[cfg(target_os = "macos")]
use crate::camera_capture::{CameraFrameRateEndpoint, resolve_camera_frame_rate};
use crate::camera_pool::room::PortRoom;
#[cfg(any(target_os = "macos", test))]
use crate::color::{ycbcr_bt709_full_to_bgr, ycbcr_bt709_video_to_bgr};
use crate::diagnostics::{
    PreviewCameraCaptureStats, PreviewCameraCaptureTimingStats,
    apply_preview_camera_capability_stats, apply_preview_camera_capture_stats,
    apply_preview_camera_capture_timing_stats, apply_preview_camera_source_stats,
    apply_preview_source_frame_store_stats,
};
use crate::ffmpeg::resolve_ffmpeg_path;
use crate::frame_store::{FrameHandle, FrameStore, FrameStoreStats, SurfaceBackingTrackerHandle};
use crate::preview_bmp::{LatestPreviewBmpPoll, PreviewBmpCursor, encode_latest_bgra_bmp};
use crate::protocol::{
    CameraCapabilityFormat, LayoutSettings, PreviewCameraDropReasonStats, PreviewCameraStartParams,
    PreviewCameraState, PreviewCameraStatus, SourceSelection, VideoSettings,
};
use crate::source_registry::{SourceConsumerReason, SourceKey};
use crate::source_status::SourceLifecycleStatus;
use crate::state::{AppState, CaptureRecoveryExplicitCameraMutationLease};

const PREVIEW_CAMERA_DEFAULT_PNG_WIDTH: u32 = 1280;
const PREVIEW_CAMERA_MAX_PNG_WIDTH: u32 = 1920;
/// The Cameras strip's pictures (plan 279).
const CAMERA_PICTURE_DEFAULT_WIDTH: u32 = 320;
const CAMERA_PICTURE_MAX_WIDTH: u32 = 640;
#[cfg(target_os = "macos")]
const CAMERA_CAPTURE_CPU_COPY_ENV: &str = "VIDEORC_CAMERA_CAPTURE_CPU_COPY";
/// Must stay inside the 10 s mutation contract together with the up-to-2 s
/// device inventory that precedes it: past that contract the whole backend
/// restarts (UHD 620 field log: two restarts, preview never came up). The
/// native thread bounds itself to `WINDOWS_CAMERA_START_BUDGET`; this is only
/// the backstop.
const WINDOWS_CAMERA_PREVIEW_STARTUP_TIMEOUT: Duration = Duration::from_secs(7);
#[cfg(target_os = "windows")]
const WINDOWS_CAMERA_START_BUDGET: Duration = Duration::from_secs(6);
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_ATTEMPT_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(4);
/// Kept free for the `-framerate`/default-format attempts so a stalled MJPEG
/// mode cannot spend them; the HP HD Camera's default format delivered its
/// first frame in ~1.0-1.3 s.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_DEFAULT_FORMAT_RESERVE: Duration = Duration::from_millis(2500);
/// Kept free by the `-framerate` attempt for the final negotiated-default
/// attempt, so a stalled exact rate cannot leave it no time. The reserve must
/// cover the stalled attempt's own teardown (kill, wait, killer join) and
/// still leave the ~1.0-1.3 s the HP HD Camera's default format needs for
/// its first frame.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_NEGOTIATED_DEFAULT_RESERVE: Duration = Duration::from_millis(1500);
/// An attempt that still has a fallback after it is skipped below this: it
/// cannot realistically go live, and the fallback gets the time instead.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_MIN_EARLY_ATTEMPT: Duration = Duration::from_secs(1);
const LINUX_CAMERA_PREVIEW_STARTUP_TIMEOUT: Duration = Duration::from_secs(12);
/// One DirectShow inventory or mode probe (`-list_devices` / `-list_options`).
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_INVENTORY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long `preview.camera.start` waits for the transition before it replies
/// Starting; the detached supervisor keeps owning the start. With the Windows
/// inventory ahead of it, the reply must land inside the 10 s mutation
/// execution contract, past which the backend restarts (a C920 start of
/// 10-15 s did, when this was 15 s).
pub(crate) const CAMERA_COMMAND_TRANSITION_TIMEOUT: Duration = Duration::from_secs(7);
/// The command-facing worst case: inventory, then the bounded transition wait.
#[cfg(test)]
pub(crate) const CAMERA_COMMAND_RESPONSE_BUDGET: Duration = Duration::from_secs(
    WINDOWS_CAMERA_INVENTORY_TIMEOUT.as_secs() + CAMERA_COMMAND_TRANSITION_TIMEOUT.as_secs(),
);
const CAMERA_STOP_RESPONSE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_RATE_CAP_EPSILON_SECONDS: f64 = 0.000_001;
/// A DirectShow mode listed this close under the target rate still reaches
/// it (29.97 for 30), the same tolerance the Sources shortfall check uses.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_MODE_FPS_TOLERANCE: f64 = 1.0;
/// How many of the camera's own modes the start ladder tries before the
/// exact-rate and negotiated fallbacks. Each failing rung costs about a
/// quarter second, and the budget reserve skips any that would eat the
/// fallbacks' time.
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_EXPLICIT_MODE_RUNGS: usize = 3;

/// The native thread never answered its start. A thread that outlived the
/// startup timeout is stopped next, and its stop path keeps the DirectShow
/// modes cached for this camera, so a timeout forgets them here: whatever
/// made the start that slow (a replugged or re-driven device) may have
/// changed them. A deliberate stop disconnects the channel instead, and keeps
/// the cache.
fn native_camera_startup_unanswered(
    error: std_mpsc::RecvTimeoutError,
    device_unique_id: &str,
) -> NativeCameraStartup {
    #[cfg(target_os = "windows")]
    if error == std_mpsc::RecvTimeoutError::Timeout {
        windows::forget_dshow_modes(device_unique_id);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (error, device_unique_id);
    NativeCameraStartup::Failed("Timed out while starting native camera preview.".to_string())
}

fn native_camera_preview_thread_startup_timeout() -> Duration {
    // FFmpeg-fed cameras (DirectShow, V4L2) pay a child spawn plus device
    // negotiation per attempt before the first frame.
    if cfg!(target_os = "windows") {
        WINDOWS_CAMERA_PREVIEW_STARTUP_TIMEOUT
    } else if cfg!(target_os = "linux") {
        LINUX_CAMERA_PREVIEW_STARTUP_TIMEOUT
    } else {
        Duration::from_secs(4)
    }
}

#[cfg(target_os = "macos")]
fn native_preview_surface_env_enabled() -> bool {
    // v1 default: the native CAMetalLayer surface IS the production preview. The env
    // var remains a developer kill switch only (VIDEORC_NATIVE_PREVIEW_SURFACE=0).
    match std::env::var("VIDEORC_NATIVE_PREVIEW_SURFACE").ok() {
        Some(value) => truthy_env_value(Some(value.as_str())),
        None => true,
    }
}

#[cfg(target_os = "macos")]
fn forced_camera_capture_cpu_copy_enabled() -> bool {
    truthy_env_value(std::env::var(CAMERA_CAPTURE_CPU_COPY_ENV).ok().as_deref())
}

#[cfg(target_os = "macos")]
fn truthy_env_value(value: Option<&str>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(value) if matches!(value.as_str(), "1" | "true" | "yes" | "on")
    )
}

#[cfg(any(target_os = "macos", test))]
fn should_skip_camera_capture_cpu_copy_for_config(
    zero_copy_source_handle_available: bool,
    source_zerocopy_enabled: bool,
    native_preview_surface_enabled: bool,
    forced_cpu_copy_enabled: bool,
) -> bool {
    zero_copy_source_handle_available
        && source_zerocopy_enabled
        && native_preview_surface_enabled
        && !forced_cpu_copy_enabled
}

#[cfg(target_os = "macos")]
fn should_skip_camera_capture_cpu_copy(zero_copy_source_handle_available: bool) -> bool {
    should_skip_camera_capture_cpu_copy_for_config(
        zero_copy_source_handle_available,
        source_zerocopy_enabled(),
        native_preview_surface_env_enabled(),
        forced_camera_capture_cpu_copy_enabled(),
    )
}

#[cfg(target_os = "macos")]
use crate::metal_compositor::source_zerocopy_enabled;

/// Plan 258 S3: put the camera's own background on its session's stage: what
/// the app last said about this camera, whatever layout it is started, restarted
/// or shown with (plan 279). `layout` counts only for a camera the app has said
/// nothing about yet. A picture resolves through the managed background
/// registry; one that does not resolve still arms, and its cover shows the
/// neutral ground.
pub(crate) fn apply_camera_background_to_shared(
    state: &AppState,
    camera_id: &str,
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    layout: &LayoutSettings,
) {
    let look = state.cameras.look_or(camera_id, layout);
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .last_guard
        .watch(camera_id, look.plain);
    effect_stage::arm_camera_background(
        &state.resource_authority,
        shared,
        look.background.as_ref(),
        look.mirror,
    );
}

/// The app's word about `camera_id`, in a layout it made for that camera: kept
/// for every later start, and on the running session now. No camera, no word:
/// with several open (plan 279) a background must never land on another one.
#[cfg(test)]
pub(crate) async fn apply_camera_background(
    state: &AppState,
    camera_id: Option<&str>,
    layout: &LayoutSettings,
) {
    let Some(camera_id) = camera_id else { return };
    state.cameras.note_background(camera_id, layout);
    renew_camera_background(state, camera_id, layout).await;
}

/// The app's word about `camera_id`, in a layout it made for that camera. An
/// effect it names starts now: what comes next may wait for a source, or fail,
/// and until the effect runs the last guard shows nothing but its ground. An
/// Off waits for the commit it came with.
pub(crate) async fn note_camera_background(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
) {
    state.cameras.note_background(camera_id, layout);
    if state.cameras.wants_effect(camera_id) {
        renew_camera_background(state, camera_id, layout).await;
    }
}

/// Plan 258 S3: a commit reaches the live camera's stage even when it does not
/// restart or reuse the camera (a scene switch mid-session leaves it alone).
/// The camera gets its own background, never the layout's
/// ([`apply_camera_background_to_shared`]). The entry stays held, so of two at
/// once the last one puts the newest word on.
pub(crate) async fn renew_camera_background(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
) {
    let camera = state.cameras.entry_showing(Some(camera_id));
    let slot = camera.lock().await;
    // By either id: an effect turned on under the camera's new id must reach
    // the session that runs under the old one.
    if let Some(active) = slot
        .active
        .as_ref()
        .filter(|active| state.cameras.same_camera(&active.camera_id, camera_id))
    {
        apply_camera_background_to_shared(state, camera_id, &active.shared, layout);
    }
}

/// `preview.camera.status` is the main camera's. A camera that is only ready
/// says how it is in `cameras.status.changed`, which the pool sends.
fn emit_camera_status(state: &AppState, camera: &PreviewCameraSlot, status: PreviewCameraStatus) {
    if state.cameras.is_main(camera) {
        state.emit_event("preview.camera.status", status);
    }
    state.cameras.wake();
}

/// Diagnostics describe the main camera only.
async fn record_camera_source_stats(
    state: &AppState,
    camera: &PreviewCameraSlot,
    status: &PreviewCameraStatus,
) {
    if state.cameras.is_main(camera) {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_camera_source_stats(diagnostics.clone(), status);
    }
}

/// Plan 258 S3: the camera effect stage at this module's publish points.
#[path = "camera_effect_stage.rs"]
pub(crate) mod effect_stage;

/// Plan 279: no plain picture of a camera with an effect leaves this module.
#[path = "camera_guard.rs"]
pub(crate) mod guard;

/// Plan 278 F1: reading a camera's newest frame, beside the compositor.
#[path = "camera_frames.rs"]
pub(crate) mod camera_frames;

/// One entry of the camera pool (`camera_pool.rs`).
pub type PreviewCameraSlot = Arc<tokio::sync::Mutex<PreviewCameraRuntime>>;

/// Stable per-slot identity for USB bandwidth reservations (`G2a7l` point #3:
/// keyed per entry rather than per camera id so a twin's id flip never counts
/// itself as a peer or leaks a reservation).
pub(crate) fn camera_slot_id(camera: &PreviewCameraSlot) -> usize {
    Arc::as_ptr(camera) as usize
}

#[derive(Debug)]
pub struct PreviewCameraRuntime {
    #[cfg(all(test, target_os = "windows"))]
    test_dshow_inventory: Option<String>,
    pub status: PreviewCameraStatus,
    /// Plan 224 D6: the camera is lent to the talk show's room (the renderer
    /// publishes it). Every start is refused until the room gives it back.
    pub(crate) lent_to_talk_show: bool,
    /// Source-level ownership keeps surface-backed frames observable while a
    /// capture session replaces its per-session `FrameStore`.
    surface_backing_tracker: SurfaceBackingTrackerHandle,
    run_id: Option<String>,
    /// Bumped by every mutable access to the publication identity fields
    /// below (`PublicationField`); frame source handles carry it.
    publication_epoch: PublicationEpoch,
    source_key: PublicationField<Option<SourceKey>>,
    starting: Option<PreviewCameraStartKey>,
    /// Completion boundary for the persistent supervisor that owns the current
    /// Starting generation. Layout work that holds shutdown admission across a
    /// delayed transition clones this token before runtime ownership can move.
    starting_transition_completion: Option<Arc<PreviewCameraTransitionCompletion>>,
    /// Present only when `starting` was admitted by capture recovery. An
    /// operator start with the same exact key must supersede that lease instead
    /// of joining a worker whose recovery ticket has just been invalidated.
    starting_recovery_epoch: Option<u64>,
    /// Layout intent that currently owns cancellation authority for this
    /// Starting generation. Same-key layout joins transfer this owner; a public
    /// camera command clears it so stale layout timeouts cannot stop that
    /// operator-owned generation.
    starting_layout_intent_id: Option<u64>,
    start_generation: u64,
    /// Desired stop generation. The native owner is deliberately retained in
    /// `active` until the transition supervisor has stopped and joined it.
    /// This lets command callers time out without losing physical ownership.
    pending_stop_generation: Option<u64>,
    /// Generation of `active`. Kept separate from the next/in-flight start
    /// lease so readers can never observe an old session under a new identity.
    active_generation: PublicationField<Option<u64>>,
    /// Serializes stop/join/start transitions. A recovery restart must never
    /// overlap the native session it is replacing (or a concurrent user start).
    transition_gate: Arc<tokio::sync::Mutex<()>>,
    /// Opaque authority for retrying a recovery start that reached a terminal
    /// Failed state before publishing a replacement session. The token is
    /// generation-bound and is invalidated by every ordinary start/stop.
    failed_recovery_retry: Option<PreviewCameraFailedRecoveryRetry>,
    /// Native ownership registered immediately after a successful thread spawn
    /// and before startup readiness can suspend or panic.
    pending_native: Option<PendingNativeCameraThread>,
    disconnected: Option<PreviewCameraRestartSnapshot>,
    active: PublicationField<Option<NativeCameraPreviewThread>>,
    poll_task: Option<JoinHandle<()>>,
    /// When the current session acked Live. macOS acks Live as soon as
    /// startRunning() returns — before any frame exists — so a session can be
    /// "live" and frameless. This timestamp bounds how long that is treated
    /// as normal startup rather than a dead session (see
    /// camera_live_session_is_frameless_zombie).
    live_acked_at: Option<Instant>,
    /// Plan 279 M4: USB bandwidth reason reported by the planner or start
    /// failure classifier (`UsbShared` while running lowered, `UsbFull` after
    /// planned rungs fail on a known shared USB bucket).
    pub(crate) bandwidth_reason: Option<videorc_protocol::cameras::PoolCameraReason>,
    /// Plan 279 M4: unconstrained full-canvas mode this camera would use alone.
    pub(crate) bandwidth_full_mode: Option<videorc_protocol::cameras::PoolCameraMode>,
    /// Plan 279 M4: `BucketReservationTable::revision()` when `UsbFull` was
    /// recorded; the keeper skips reopening until that revision advances.
    pub(crate) usb_full_revision: Option<u64>,
    /// Plan 279 M4 (macOS): rung offset used when stepping down a zero-frame
    /// session before frame 1 arrives (capped at `MAX_BUS_FULL_STEP_DOWNS`).
    pub(crate) macos_warmup_rung_offset: usize,
    /// Plan 279 M4: number of planned rungs produced for the active session
    /// (0 when unconstrained), so macOS warm-up never reopens a single-rung
    /// camera at the same size (G13dw M4b note 4).
    pub(crate) planned_rung_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewCameraStartKey {
    pub(crate) source_key: SourceKey,
    pub(crate) ffmpeg_path: String,
    pub(crate) video: VideoSettings,
    target_fps: u32,
    /// Derived capture box (inset overlay vs full canvas). Two starts that
    /// agree on everything else but need different capture geometry must not
    /// join each other's in-flight session.
    capture_target: (u32, u32),
}

#[derive(Debug, Clone)]
struct PreviewCameraStartLease {
    /// The pool entry this generation belongs to (plan 279). Work that holds
    /// a lease locks this entry, never "the main camera of the moment".
    camera: PreviewCameraSlot,
    /// `Preview` for the camera a scene shows, `Ready` for one kept open.
    consumer: SourceConsumerReason,
    key: PreviewCameraStartKey,
    generation: u64,
    transition_completion: Arc<PreviewCameraTransitionCompletion>,
}

impl PreviewCameraStartLease {
    fn new(camera: &PreviewCameraSlot, key: PreviewCameraStartKey, generation: u64) -> Self {
        Self {
            camera: Arc::clone(camera),
            consumer: SourceConsumerReason::Preview,
            key,
            generation,
            transition_completion: Arc::new(PreviewCameraTransitionCompletion::default()),
        }
    }
}

impl PartialEq for PreviewCameraStartLease {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.generation == other.generation
    }
}

impl Eq for PreviewCameraStartLease {}

#[derive(Debug, Default)]
struct PreviewCameraTransitionCompletion {
    completed: AtomicBool,
    notify: Notify,
}

impl PreviewCameraTransitionCompletion {
    fn complete(&self) {
        if !self.completed.swap(true, AtomicOrdering::AcqRel) {
            self.notify.notify_waiters();
        }
    }

    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            if self.completed.load(AtomicOrdering::Acquire) {
                return;
            }
            notified.await;
        }
    }
}

struct PreviewCameraTransitionCompletionGuard {
    completion: Arc<PreviewCameraTransitionCompletion>,
}

impl PreviewCameraTransitionCompletionGuard {
    fn new(completion: Arc<PreviewCameraTransitionCompletion>) -> Self {
        Self { completion }
    }
}

impl Drop for PreviewCameraTransitionCompletionGuard {
    fn drop(&mut self) {
        self.completion.complete();
    }
}

/// Exact authority for cancelling one camera generation that was observed
/// while it was still Starting. Layout timeout cleanup must carry this token
/// from its readiness sample to the stop CAS: a newer public camera start does
/// not share the layout-intent mutex and must never be mistaken for the expired
/// generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewCameraStartingIdentity {
    pub source_key: SourceKey,
    pub generation: u64,
    pub layout_intent_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreviewCameraLayoutStart {
    pub status: PreviewCameraStatus,
    /// Present only when this layout request admitted a fresh generation. A
    /// joined/reused public generation remains owned by that independent
    /// request and layout timeout cleanup must leave it alone.
    pub admitted_starting_identity: Option<PreviewCameraStartingIdentity>,
}

impl PreviewCameraLayoutStart {
    fn without_admission(status: PreviewCameraStatus) -> Self {
        Self {
            status,
            admitted_starting_identity: None,
        }
    }
}

#[derive(Debug, Clone)]
enum PreviewCameraStartRegistration {
    JoinExisting {
        admitted_starting_identity: Option<PreviewCameraStartingIdentity>,
        transition_completion: Arc<PreviewCameraTransitionCompletion>,
    },
    Reused(PreviewCameraStatus),
    RejectedSuperseded(PreviewCameraStatus),
    RejectedShutdown(PreviewCameraStatus),
    Started {
        lease: PreviewCameraStartLease,
    },
}

impl PartialEq for PreviewCameraStartRegistration {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::JoinExisting {
                    admitted_starting_identity: left,
                    ..
                },
                Self::JoinExisting {
                    admitted_starting_identity: right,
                    ..
                },
            ) => left == right,
            (Self::Reused(left), Self::Reused(right)) => left == right,
            (Self::RejectedSuperseded(left), Self::RejectedSuperseded(right)) => left == right,
            (Self::RejectedShutdown(left), Self::RejectedShutdown(right)) => left == right,
            (Self::Started { lease: left }, Self::Started { lease: right }) => left == right,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewCameraStartWait {
    /// Reply once the persistent transition supervisor owns the admitted
    /// generation. Live, failed and every later state reach the client as
    /// `preview.camera.status` events. `session.start` still drains that
    /// supervisor through `source_transition_fence`, not through this reply.
    Admitted,
    Bounded,
    TransitionComplete,
}

/// The wait behind the public `preview.camera.start` command (issue #1068).
/// The command sits on the ordered WebSocket lane, so every later ordered
/// command used to wait out the whole native open: about 2–4 s for a
/// DirectShow camera on Windows. Windows replies at admission instead. macOS
/// and Linux keep the bounded wait: their `permission-needed` result is
/// discovered by the supervisor and the renderer reports it from the reply.
const fn public_camera_start_wait() -> PreviewCameraStartWait {
    if cfg!(target_os = "windows") {
        PreviewCameraStartWait::Admitted
    } else {
        PreviewCameraStartWait::Bounded
    }
}

#[derive(Debug, Clone, PartialEq)]
struct PreviewCameraRestartConfig {
    camera_id: String,
    device_unique_id: String,
    ffmpeg_path: String,
    layout: LayoutSettings,
    video: VideoSettings,
    target_fps: u32,
}

#[derive(Debug, Clone, PartialEq)]
struct PreviewCameraFailedRecoveryRetry {
    source_key: SourceKey,
    generation: u64,
    config_fingerprint: u64,
    config: PreviewCameraRestartConfig,
}

/// Generation-bound authority to restart the exact live camera configuration.
/// The configuration stays private to this module so recovery never has to
/// reconstruct capture parameters from renderer state.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreviewCameraRestartSnapshot {
    pub source_key: SourceKey,
    pub generation: u64,
    pub config_fingerprint: u64,
    config: PreviewCameraRestartConfig,
}

#[derive(Debug, Clone, PartialEq)]
// Recovery consumes this result immediately. Keeping the generation-bound
// status snapshot inline avoids adding heap ownership to the restart handoff.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PreviewCameraForceRestartResult {
    Restarted {
        status: PreviewCameraStatus,
        generation: u64,
    },
    RejectedStale,
}

/// A recovery generation whose source-transition ownership has already been
/// registered with the process-wide fence. Session startup may safely snapshot
/// that fence after this value is returned; waiting for native stop/start is a
/// separate, potentially blocking completion phase.
pub(crate) struct PreviewCameraForceRestartAttempt {
    camera: PreviewCameraSlot,
    generation: u64,
    source_key: SourceKey,
    completion: JoinHandle<PreviewCameraStatus>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreviewCameraRecoveryEvidence {
    pub source_key: SourceKey,
    pub generation: u64,
    pub target_fps: u32,
    pub source_fps: Option<f64>,
    pub capture_callback_count: u64,
    pub frame_store_publications: u64,
    pub did_drop_callback_count: u64,
    pub out_of_buffers: u64,
    pub surface_backing_live_count: u64,
    pub surface_backing_peak_count: u64,
    pub latest_sequence: Option<u64>,
    pub frame_age_ms: Option<u64>,
    pub requested_width: Option<u32>,
    pub requested_height: Option<u32>,
    pub configured_width: Option<u32>,
    pub configured_height: Option<u32>,
    pub actual_width: Option<u32>,
    pub actual_height: Option<u32>,
}

#[derive(Clone)]
struct PreparedCameraStart {
    camera_id: String,
    device_unique_id: String,
    ffmpeg_path: String,
    target_fps: u32,
    source_key: SourceKey,
    params: PreviewCameraStartParams,
    lease: PreviewCameraStartLease,
    layout_intent_id: Option<u64>,
    recovery: Option<PreparedCameraRecoveryAdmission>,
}

#[derive(Clone)]
struct PreparedCameraRecoveryAdmission {
    epoch: u64,
    previous_status: PreviewCameraStatus,
    previous_run_id: Option<String>,
    previous_live_acked_at: Option<Instant>,
}

#[derive(Debug)]
struct NativeCameraPreviewThread {
    stop_tx: std_mpsc::Sender<()>,
    join_handle: Option<thread::JoinHandle<()>>,
    shared: Arc<StdMutex<PreviewCameraShared>>,
    camera_id: String,
    device_unique_id: String,
    ffmpeg_path: String,
    layout: LayoutSettings,
    video: VideoSettings,
    /// Stable cadence negotiated when this generation started. This is never
    /// replaced with the observed delivery rate: doing so would let a decaying
    /// source lower its own liveness threshold.
    effective_fps: u32,
    /// Immutable output geometry selected at startup for this generation.
    /// Recovery compares direct FrameStore dimensions against this exact box.
    configured_output: (u32, u32),
    /// The capture target box this session's AVFoundation output geometry was
    /// derived from at start. `layout` above is refreshed on reuse as
    /// bookkeeping, so it cannot answer "what geometry is this session
    /// actually delivering" — this field can.
    capture_target: (u32, u32),
}

#[derive(Debug)]
struct PendingNativeCameraThread {
    generation: u64,
    stop_tx: std_mpsc::Sender<()>,
    join_handle: Option<thread::JoinHandle<()>>,
}

/// Wait handle for a camera stop that was admitted and handed to a persistent
/// transition supervisor. Dropping this value only detaches the waiter; the
/// supervisor continues to own and retire the native session.
pub(crate) struct PreviewCameraStop {
    status: PreviewCameraStatus,
    completion: Option<JoinHandle<PreviewCameraStatus>>,
}

#[cfg(test)]
pub(crate) type PreviewCameraTransitionGuard = tokio::sync::OwnedMutexGuard<()>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewCameraPixelFormat {
    Bgra8,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
enum CameraCaptureDropReason {
    FrameWasLate,
    OutOfBuffers,
    Discontinuity,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CameraCaptureDropReasonCounts {
    frame_was_late: u64,
    out_of_buffers: u64,
    discontinuity: u64,
    unknown: u64,
}

impl CameraCaptureDropReasonCounts {
    #[cfg(any(target_os = "macos", test))]
    fn record(&mut self, reason: CameraCaptureDropReason) {
        let counter = match reason {
            CameraCaptureDropReason::FrameWasLate => &mut self.frame_was_late,
            CameraCaptureDropReason::OutOfBuffers => &mut self.out_of_buffers,
            CameraCaptureDropReason::Discontinuity => &mut self.discontinuity,
            CameraCaptureDropReason::Unknown => &mut self.unknown,
        };
        *counter = counter.saturating_add(1);
    }

    fn total(self) -> u64 {
        self.frame_was_late
            .saturating_add(self.out_of_buffers)
            .saturating_add(self.discontinuity)
            .saturating_add(self.unknown)
    }

    fn diagnostic_stats(self) -> PreviewCameraDropReasonStats {
        PreviewCameraDropReasonStats {
            frame_was_late: self.frame_was_late,
            out_of_buffers: self.out_of_buffers,
            discontinuity: self.discontinuity,
            unknown: self.unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewCameraFrameInfo {
    pub sequence: u64,
    pub width: u32,
    pub height: u32,
    pub frame_age_ms: u64,
}

/// The camera runtime's publication identity epoch: bumped by every mutable
/// access to the fields that decide which capture may publish camera pixels
/// (`source_key`, `active`, `active_generation`). A frame source handle
/// remembers the epoch it was read at, so a reader that cannot take the
/// runtime lock can still tell, without waiting, that nothing could have
/// stopped or replaced the camera since it last verified the handle.
#[derive(Debug, Clone, Default)]
struct PublicationEpoch(Arc<AtomicU64>);

impl PublicationEpoch {
    fn current(&self) -> u64 {
        self.0.load(AtomicOrdering::SeqCst)
    }

    fn bump(&self) {
        self.0.fetch_add(1, AtomicOrdering::SeqCst);
    }
}

/// A publication identity field. Reading goes through `Deref`; any mutable
/// access (assignment, `take`, `as_mut`, a `&mut` borrow) goes through
/// `DerefMut` and bumps the runtime's [`PublicationEpoch`] first, so the
/// compiler guarantees no identity change escapes the epoch.
#[derive(Debug)]
struct PublicationField<T> {
    value: T,
    epoch: PublicationEpoch,
}

impl<T> PublicationField<T> {
    fn new(value: T, epoch: &PublicationEpoch) -> Self {
        Self {
            value,
            epoch: epoch.clone(),
        }
    }
}

impl<T> std::ops::Deref for PublicationField<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> std::ops::DerefMut for PublicationField<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.epoch.bump();
        &mut self.value
    }
}

#[derive(Debug, Clone)]
pub struct PreviewCameraFrameSource {
    shared: Arc<StdMutex<PreviewCameraShared>>,
    layout: LayoutSettings,
    source_key: Option<SourceKey>,
    target_fps: u32,
    generation: u64,
    publication_epoch: PublicationEpoch,
    /// The runtime's publication epoch when this handle was read.
    publication_epoch_at: u64,
}

impl PreviewCameraFrameSource {
    #[cfg(test)]
    pub(crate) fn for_test(camera_id: &str) -> Self {
        Self {
            shared: Arc::default(),
            layout: crate::protocol::default_layout_settings(),
            source_key: Some(SourceKey::camera(camera_id)),
            target_fps: 30,
            generation: 1,
            publication_epoch: PublicationEpoch::default(),
            publication_epoch_at: 0,
        }
    }

    /// No publication identity field of the runtime this handle was read
    /// from has been touched mutably since: the camera it names was neither
    /// stopped, replaced nor re-keyed in between. Lock-free, for the
    /// compositor tick that finds the runtime held by a routine reader.
    pub(crate) fn publication_unchanged(&self) -> bool {
        self.publication_epoch.current() == self.publication_epoch_at
    }

    pub fn source_key(&self) -> Option<&SourceKey> {
        self.source_key.as_ref()
    }

    pub fn target_fps(&self) -> u32 {
        self.target_fps
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The camera's frame for an output, now: its newest one, or a little
    /// earlier on a camera held back to the slowest one (plan 279 M8). The one
    /// pick every output shares.
    pub fn try_latest_frame_result(
        &self,
    ) -> Result<Option<(FrameHandle<PreviewCameraPixelFormat>, LayoutSettings)>, ()> {
        let mut guard = match self.shared.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return Err(()),
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        let frame = guard.on_show();
        Ok(frame.map(|frame| (frame, self.layout.clone())))
    }

    /// [`Self::try_latest_frame_result`], waiting for the store's lock.
    pub fn latest_frame_blocking(
        &self,
    ) -> Option<(FrameHandle<PreviewCameraPixelFormat>, LayoutSettings)> {
        let frame = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .on_show()?;
        Some((frame, self.layout.clone()))
    }

    /// The camera's newest frame, held back or not: for a talk-show room, whose
    /// microphone is not moved to match.
    pub fn newest_frame_blocking(&self) -> Option<FrameHandle<PreviewCameraPixelFormat>> {
        self.shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .newest()
    }
}

#[derive(Debug, Default)]
pub struct PreviewCameraShared {
    frame_store: FrameStore<PreviewCameraPixelFormat>,
    capture_callback_count: u64,
    frames_captured: u64,
    dropped_frames: u64,
    capture_drop_reasons: CameraCaptureDropReasonCounts,
    capture_pixel_format: Option<u32>,
    frames_in_window: u64,
    window_started_at: Option<Instant>,
    source_fps: Option<f64>,
    capture_timings: CameraCaptureTimingWindow,
    /// Plan 258 S4: the system's own effects on this camera, as the camera
    /// thread last read them from the device.
    system_effect: Option<crate::protocol::CameraSystemEffect>,
    /// Plan 258 S3: the camera effect stage. Kept behind this lock, so the
    /// store's lock is the stage's: a raw publish and an arm never race.
    effect: effect_stage::CameraEffectStage,
    /// Plan 279: what every frame passes on its way out of `frame_store`.
    last_guard: guard::LastGuard,
    /// Plan 278 D2: small grey copies from before the effect, made only while
    /// somebody reads them. Never in `frame_store`, so no output can draw one.
    grey_tap: camera_frames::GreyTap,
    /// Plan 279 M4: bandwidth status written by the native capture thread
    /// before sending `NativeCameraStartup::Live` / `Failed`.
    bandwidth_reason: Option<videorc_protocol::cameras::PoolCameraReason>,
    bandwidth_full_mode: Option<videorc_protocol::cameras::PoolCameraMode>,
    planned_rung_count: usize,
    /// Last monotonic capture instant published on macOS after CMIO host-PTS
    /// compensation, preventing backward timestamp jumps across callbacks.
    #[cfg(target_os = "macos")]
    last_captured_at: Option<Instant>,
    /// Plan 279 M8: where a held camera's zero-copy frames wait.
    #[cfg(target_os = "macos")]
    held_pictures: Arc<StdMutex<crate::camera_effect_metal::HeldPictures>>,
    /// Ensures the initial CMIO host-PTS alignment log prints once per session.
    #[cfg(target_os = "macos")]
    logged_host_pts_alignment: bool,
}

/// Upper bound for backing out macOS CMIO / UVCAssistant host-side delivery
/// delay between `CMSampleBufferGetPresentationTimeStamp` and callback entry.
/// Clamping to 250 ms handles extreme load spikes while keeping `captured_at`
/// tightly bounded.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
const MAX_CAMERA_HOST_PTS_LAG: Duration = Duration::from_millis(250);

/// Maximum positive host-clock delta still considered to be in the same host
/// clock domain as `CMClockGetHostTimeClock()`. Deltas past 1 s indicate a
/// non-host device timebase (for example 0-based virtual camera timestamps)
/// and fall back to callback time rather than injecting a fake 250 ms shift.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
const MAX_COMPARABLE_CAMERA_HOST_PTS_LAG_SECS: f64 = 1.0;

/// Small negative host-clock skew tolerated as zero lag (for example minor
/// rate-conversion jitter between `synchronizationClock` and host time).
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
const MAX_CAMERA_HOST_PTS_AHEAD_SKEW_SECS: f64 = 0.050;

/// Resolves the monotonic capture instant for a camera frame from the host
/// clock delta `(host_now_seconds - host_pts_seconds)`.
///
/// Falls back to `callback_at` (reporting `None` lag) when either timestamp is
/// missing/non-finite or outside the comparable host-clock window. Never moves
/// into the future past `callback_at` and never moves backward before
/// `previous_captured_at`.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
fn resolve_camera_captured_at(
    callback_at: Instant,
    host_now_seconds: Option<f64>,
    host_pts_seconds: Option<f64>,
    previous_captured_at: Option<Instant>,
) -> (Instant, Option<Duration>) {
    let clamp_monotonic = |candidate: Instant| {
        previous_captured_at.map_or(candidate, |previous| candidate.max(previous))
    };
    let (Some(host_now), Some(host_pts)) = (host_now_seconds, host_pts_seconds) else {
        return (clamp_monotonic(callback_at), None);
    };
    if !host_now.is_finite() || !host_pts.is_finite() {
        return (clamp_monotonic(callback_at), None);
    }
    let lag_secs = host_now - host_pts;
    if !lag_secs.is_finite()
        || lag_secs < -MAX_CAMERA_HOST_PTS_AHEAD_SKEW_SECS
        || lag_secs > MAX_COMPARABLE_CAMERA_HOST_PTS_LAG_SECS
    {
        return (clamp_monotonic(callback_at), None);
    }
    let lag = if lag_secs <= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64(lag_secs).min(MAX_CAMERA_HOST_PTS_LAG)
    };
    let candidate = callback_at.checked_sub(lag).unwrap_or(callback_at);
    (clamp_monotonic(candidate), Some(lag))
}

impl PreviewCameraShared {
    fn with_surface_backing_tracker(tracker: SurfaceBackingTrackerHandle) -> Self {
        Self {
            frame_store: FrameStore::new_with_surface_backing_tracker(1, tracker),
            ..Self::default()
        }
    }

    /// The frame an output shows now, past the last guard.
    fn on_show(&mut self) -> Option<FrameHandle<PreviewCameraPixelFormat>> {
        let frame = self.frame_store.on_show()?;
        Some(self.last_guard.pass(frame))
    }

    /// The camera's newest frame, past the last guard.
    fn newest(&mut self) -> Option<FrameHandle<PreviewCameraPixelFormat>> {
        let frame = self.frame_store.latest()?;
        Some(self.last_guard.pass(frame))
    }

    /// The camera's newest frame, once an output has one to show: a camera held
    /// back (plan 279 M8) that has just opened has none yet, and a cut or a
    /// session must not take it for ready.
    fn newest_of_a_shown_camera(&mut self) -> Option<FrameHandle<PreviewCameraPixelFormat>> {
        self.frame_store.on_show()?;
        self.frame_store.latest()
    }

    /// A frame read from the capture process pipe (Windows dshow, Linux v4l2)
    /// or drawn by the plan 258 fixture camera is that source's capture
    /// callback. Count it like the AVFoundation sample-buffer callback:
    /// capture recovery verifies a restarted camera by this counter, and a
    /// pipe camera that never advanced it was restarted while live and
    /// latched Failed.
    fn record_pipe_frame_callback(&mut self, at: Instant) {
        self.capture_timings.record_callback_at(at);
        self.capture_callback_count = self.capture_callback_count.saturating_add(1);
    }
}

#[derive(Debug, Default)]
struct CameraCaptureTimingWindow {
    last_callback_at: Option<Instant>,
    last_sample_pts_seconds: Option<f64>,
    callback_gap_ms: Vec<f64>,
    sample_pts_gap_ms: Vec<f64>,
    pixel_buffer_lock_ms: Vec<f64>,
    row_copy_ms: Vec<f64>,
    publish_ms: Vec<f64>,
    frame_bytes: u64,
}

impl CameraCaptureTimingWindow {
    fn record_callback_at(&mut self, now: Instant) {
        if let Some(previous) = self.last_callback_at.replace(now) {
            push_timing_sample(
                &mut self.callback_gap_ms,
                now.duration_since(previous).as_secs_f64() * 1000.0,
            );
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn record_sample_pts(&mut self, sample_pts_seconds: Option<f64>) {
        let Some(sample_pts_seconds) = sample_pts_seconds else {
            return;
        };
        if let Some(previous) = self.last_sample_pts_seconds.replace(sample_pts_seconds) {
            let gap_ms = (sample_pts_seconds - previous).abs() * 1000.0;
            if gap_ms.is_finite() {
                push_timing_sample(&mut self.sample_pts_gap_ms, gap_ms);
            }
        }
    }

    fn record_valid_frame(
        &mut self,
        pixel_buffer_lock_ms: f64,
        row_copy_ms: f64,
        publish_ms: f64,
        frame_bytes: u64,
    ) {
        push_timing_sample(&mut self.pixel_buffer_lock_ms, pixel_buffer_lock_ms);
        push_timing_sample(&mut self.row_copy_ms, row_copy_ms);
        push_timing_sample(&mut self.publish_ms, publish_ms);
        self.frame_bytes = frame_bytes;
    }

    /// Gap samples available for a cadence verdict (the larger of the two
    /// windows; AVFoundation feeds sample PTS, dshow only callbacks).
    fn gap_sample_count(&self) -> usize {
        self.sample_pts_gap_ms.len().max(self.callback_gap_ms.len())
    }

    fn reset(&mut self) {
        self.last_callback_at = None;
        self.last_sample_pts_seconds = None;
        self.callback_gap_ms.clear();
        self.sample_pts_gap_ms.clear();
        self.pixel_buffer_lock_ms.clear();
        self.row_copy_ms.clear();
        self.publish_ms.clear();
    }

    fn snapshot(&self) -> PreviewCameraCaptureTimingStats {
        PreviewCameraCaptureTimingStats {
            capture_gap_p95_ms: percentile(&self.callback_gap_ms, 95),
            capture_gap_p99_ms: percentile(&self.callback_gap_ms, 99),
            capture_gap_max_ms: max_sample(&self.callback_gap_ms),
            sample_pts_gap_p95_ms: percentile(&self.sample_pts_gap_ms, 95),
            sample_pts_gap_p99_ms: percentile(&self.sample_pts_gap_ms, 99),
            sample_pts_gap_max_ms: max_sample(&self.sample_pts_gap_ms),
            pixel_buffer_lock_p95_ms: percentile(&self.pixel_buffer_lock_ms, 95),
            row_copy_p95_ms: percentile(&self.row_copy_ms, 95),
            publish_p95_ms: percentile(&self.publish_ms, 95),
            frame_bytes: self.frame_bytes,
        }
    }
}

fn push_timing_sample(samples: &mut Vec<f64>, value: f64) {
    const MAX_SAMPLES: usize = 240;
    if samples.len() >= MAX_SAMPLES {
        samples.remove(0);
    }
    samples.push(value);
}

fn percentile(samples: &[f64], p: u32) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|left, right| left.total_cmp(right));
    let index = (((p as f64 / 100.0) * sorted.len() as f64).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    Some(sorted[index])
}

fn max_sample(samples: &[f64]) -> Option<f64> {
    samples.iter().copied().max_by(f64::total_cmp)
}

fn stable_capture_config_fingerprint(bytes: &[u8]) -> u64 {
    // Explicit FNV-1a keeps the diagnostic stable across processes and Rust
    // versions (unlike DefaultHasher, whose algorithm is not a contract).
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn camera_config_fingerprint(start_key: &PreviewCameraStartKey, layout: &LayoutSettings) -> u64 {
    let encoded = serde_json::to_vec(&(
        &start_key.source_key,
        &start_key.ffmpeg_path,
        &start_key.video,
        start_key.target_fps,
        start_key.capture_target,
        layout,
    ))
    .unwrap_or_default();
    stable_capture_config_fingerprint(&encoded)
}

fn camera_restart_start_key(
    source_key: &SourceKey,
    config: &PreviewCameraRestartConfig,
) -> PreviewCameraStartKey {
    PreviewCameraStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: config.ffmpeg_path.clone(),
        video: config.video.clone(),
        target_fps: config.target_fps,
        capture_target: camera_capture_target_dimensions(&config.layout, &config.video),
    }
}

fn camera_restart_config_fingerprint(
    source_key: &SourceKey,
    config: &PreviewCameraRestartConfig,
) -> u64 {
    camera_config_fingerprint(
        &camera_restart_start_key(source_key, config),
        &config.layout,
    )
}

fn stable_effective_camera_fps(selected_fps: f64, requested_fps: u32) -> u32 {
    if selected_fps.is_finite() && selected_fps > 0.0 {
        selected_fps.round().clamp(1.0, 120.0) as u32
    } else {
        requested_fps.clamp(1, 120)
    }
}

/// Separate health baseline for the active camera session: prefer the actual
/// negotiated rate, fall back to the mode's listed maximum (capped at the
/// request) when negotiation is unknown, and finally the requested rate.
fn effective_camera_health_fps(
    selected_fps: f64,
    selected_format_max_fps: f64,
    requested_fps: u32,
) -> u32 {
    if selected_fps.is_finite() && selected_fps > 0.0 {
        stable_effective_camera_fps(selected_fps, requested_fps)
    } else if selected_format_max_fps.is_finite() && selected_format_max_fps >= 1.0 {
        stable_effective_camera_fps(
            selected_format_max_fps.min(f64::from(requested_fps)),
            requested_fps,
        )
    } else {
        requested_fps.clamp(1, 120)
    }
}

#[cfg(any(target_os = "macos", test))]
fn negotiated_camera_fps(
    active_duration_fps: Option<f64>,
    applied_fps: Option<f64>,
    native_format_fallback_fps: f64,
) -> f64 {
    active_duration_fps
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .or_else(|| applied_fps.filter(|fps| fps.is_finite() && *fps > 0.0))
        .unwrap_or_else(|| {
            if native_format_fallback_fps.is_finite() && native_format_fallback_fps > 0.0 {
                native_format_fallback_fps
            } else {
                30.0
            }
        })
}

fn log_camera_generation(
    generation: u64,
    reason: &'static str,
    start_key: &PreviewCameraStartKey,
    layout: &LayoutSettings,
) {
    tracing::info!(
        "[capture-generation] source=camera generation={} reason={} config={:016x}",
        generation,
        reason,
        camera_config_fingerprint(start_key, layout),
    );
}

pub fn initial_preview_camera_state() -> PreviewCameraRuntime {
    let publication_epoch = PublicationEpoch::default();
    PreviewCameraRuntime {
        #[cfg(all(test, target_os = "windows"))]
        test_dshow_inventory: None,
        status: idle_status(Some("Native camera preview is not running.".to_string())),
        lent_to_talk_show: false,
        surface_backing_tracker: SurfaceBackingTrackerHandle::default(),
        run_id: None,
        source_key: PublicationField::new(None, &publication_epoch),
        starting: None,
        starting_transition_completion: None,
        starting_recovery_epoch: None,
        starting_layout_intent_id: None,
        start_generation: 0,
        pending_stop_generation: None,
        active_generation: PublicationField::new(None, &publication_epoch),
        transition_gate: Arc::new(tokio::sync::Mutex::new(())),
        failed_recovery_retry: None,
        pending_native: None,
        disconnected: None,
        active: PublicationField::new(None, &publication_epoch),
        poll_task: None,
        live_acked_at: None,
        bandwidth_reason: None,
        bandwidth_full_mode: None,
        usb_full_revision: None,
        macos_warmup_rung_offset: 0,
        planned_rung_count: 0,
        publication_epoch,
    }
}

/// Reconcile operator-owned camera configuration truth on the process runtime.
/// Awaiting the returned JoinHandle preserves prompt command semantics, while
/// cancellation of a disposable caller drops only its waiter: the recovery
/// reset itself still completes.
pub(crate) async fn reconcile_explicit_camera_configuration_change(state: &AppState) {
    let reconciliation_state = state.clone();
    let completion = state.spawn_process_task(async move {
        crate::capture_recovery::note_explicit_camera_configuration_changed(&reconciliation_state)
            .await;
    });
    if let Err(error) = completion.await {
        tracing::error!("Explicit camera recovery reconciliation task failed: {error}");
    }
}

/// Order an explicit scene/configuration intent against the final native
/// camera install boundary. The synchronous recovery-admission gate advances
/// the sampled camera-mutation epoch and clears physical admission together,
/// while this preview lock orders that publication against installation.
pub(crate) async fn begin_capture_recovery_explicit_camera_configuration_mutation(
    state: &AppState,
) -> CaptureRecoveryExplicitCameraMutationLease {
    let _camera_authority = state.cameras.lock_main().await;
    state.begin_capture_recovery_explicit_camera_mutation()
}

async fn finish_capture_recovery_explicit_camera_configuration_mutation(
    state: &AppState,
    mutation: CaptureRecoveryExplicitCameraMutationLease,
) {
    mutation.finish();
    reconcile_explicit_camera_configuration_change(state).await;
}

fn camera_start_rejected_for_shutdown(mut status: PreviewCameraStatus) -> PreviewCameraStatus {
    status.updated_at = Utc::now().to_rfc3339();
    status.message =
        Some("Camera start rejected because backend shutdown is already in progress.".to_string());
    status
}

/// The app's own start. Its layout is the app's word about the camera it names.
/// No other start is: they pass a layout kept from before, or one that was made
/// for another camera, and the camera keeps the background it has.
pub async fn start_preview_camera(
    state: AppState,
    params: PreviewCameraStartParams,
) -> PreviewCameraStatus {
    note_started_camera(&state, &params).await;
    reopen_preview_camera(state, params).await
}

async fn note_started_camera(state: &AppState, params: &PreviewCameraStartParams) {
    if let Some(camera_id) = params.sources.camera_id.as_deref() {
        note_camera_background(state, camera_id, &params.layout).await;
    }
}

/// [`start_preview_camera`], waiting for the outcome on every system.
#[cfg(test)]
pub(crate) async fn start_preview_camera_and_wait(
    state: AppState,
    params: PreviewCameraStartParams,
) -> PreviewCameraStatus {
    note_started_camera(&state, &params).await;
    reopen_preview_camera_and_wait(state, params).await
}

/// The backend starts the camera again with a layout it kept.
pub(crate) async fn reopen_preview_camera(
    state: AppState,
    params: PreviewCameraStartParams,
) -> PreviewCameraStatus {
    start_preview_camera_with_owner(state, params, None, None, public_camera_start_wait())
        .await
        .status
}

/// A backend start whose caller needs the camera's outcome before it goes on
/// (Separate source recordings arming the Camera file, #1631). It waits within
/// the command budget on every platform, where the public command on Windows
/// replies at admission (`public_camera_start_wait`), so a DirectShow camera
/// still opening would read as `Starting` and refuse the take.
pub(crate) async fn reopen_preview_camera_and_wait(
    state: AppState,
    params: PreviewCameraStartParams,
) -> PreviewCameraStatus {
    start_preview_camera_with_owner(state, params, None, None, PreviewCameraStartWait::Bounded)
        .await
        .status
}

pub(crate) async fn start_preview_camera_for_layout(
    state: AppState,
    params: PreviewCameraStartParams,
    layout_intent_id: u64,
    admission_ready: oneshot::Sender<Option<PreviewCameraStartingIdentity>>,
) -> PreviewCameraLayoutStart {
    start_preview_camera_with_owner(
        state,
        params,
        Some(layout_intent_id),
        Some(admission_ready),
        PreviewCameraStartWait::Bounded,
    )
    .await
}

/// Layout-owned start whose caller also owns a shutdown-admission fence. Unlike
/// the command-facing start, this does not release its caller at the 15-second
/// response boundary: it waits for the persistent transition supervisor that
/// owns the exact admitted generation to finish. Same-key joins share that
/// generation completion boundary, even if runtime `starting` is superseded.
pub(crate) async fn start_preview_camera_for_layout_until_transition_complete(
    state: AppState,
    params: PreviewCameraStartParams,
    layout_intent_id: u64,
    admission_ready: oneshot::Sender<Option<PreviewCameraStartingIdentity>>,
) -> PreviewCameraLayoutStart {
    start_preview_camera_with_owner(
        state,
        params,
        Some(layout_intent_id),
        Some(admission_ready),
        PreviewCameraStartWait::TransitionComplete,
    )
    .await
}

#[cfg(any(target_os = "windows", test))]
type DshowInventoryFlight = crate::devices::FreshSingleFlight<Result<String, String>>;

/// The DirectShow device list behind an open (plan 279 M2a). Opens that ask
/// at the same time share a read that began after they asked, so N cameras
/// starting together cost at most two reads, one after the other, and none is
/// refused because another one is still reading.
#[cfg(any(target_os = "windows", test))]
async fn shared_dshow_inventory<F>(
    flight: &DshowInventoryFlight,
    ffmpeg: &str,
    read: F,
) -> Result<String, String>
where
    F: FnOnce(String) -> Result<String, String> + Send + 'static,
{
    flight
        .run(ffmpeg, || {
            let ffmpeg = ffmpeg.to_string();
            async move {
                tokio::task::spawn_blocking(move || read(ffmpeg))
                    .await
                    .unwrap_or_else(|error| Err(format!("Camera inventory owner failed: {error}")))
            }
        })
        .await
}

#[cfg(target_os = "windows")]
fn read_dshow_inventory(ffmpeg: String) -> Result<String, String> {
    let output = crate::process_job::output_owned_std_with_timeout(
        std::process::Command::new(ffmpeg).args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ]),
        WINDOWS_CAMERA_INVENTORY_TIMEOUT,
    )
    .map_err(|error| format!("Could not verify the selected camera: {error}"))?;
    Ok(String::from_utf8_lossy(&output.stderr).into_owned())
}

#[cfg(target_os = "windows")]
fn resolve_windows_camera_in_inventory(
    inventory: &str,
    camera_id: &str,
    fallback_name: &str,
) -> Result<String, String> {
    let owner_ctx = crate::camera_capture::parse_windows_dshow_camera_identity(camera_id)
        .filter(|identity| identity.instance_hash.is_none())
        .map(|identity| {
            crate::camera_capture::windows_in_run_legacy_owner_context(&identity.friendly_name)
        })
        .unwrap_or_default();
    resolve_windows_camera_in_inventory_with_owner(inventory, camera_id, fallback_name, &owner_ctx)
}

#[cfg(any(test, target_os = "windows"))]
fn resolve_windows_camera_in_inventory_with_owner(
    inventory: &str,
    camera_id: &str,
    fallback_name: &str,
    owner_ctx: &crate::camera_capture::WindowsLegacyOwnerContext,
) -> Result<String, String> {
    if let Some(identity) = crate::camera_capture::parse_windows_dshow_camera_identity(camera_id) {
        // Plan 279 M1 (Blocker 1c & 5): for a legacy id with a remembered
        // in-run owner, resolve the owner FIRST so unplugging the owner while
        // its twin remains never silently opens the twin.
        if identity.instance_hash.is_none()
            && let Some(owner_hash) = owner_ctx.owner_hash.as_deref()
        {
            let owner_identity = crate::camera_capture::WindowsDshowCameraIdentity {
                friendly_name: identity.friendly_name.clone(),
                instance_hash: Some(owner_hash.to_string()),
            };
            if let Ok(target) = crate::audio_capture_adapter::resolve_dshow_video_identity(
                inventory,
                &owner_identity,
            ) {
                return Ok(target);
            }
            // Owner is gone. Fall back to name lookup ONLY if the unique match
            // is NOT a camera already known as another twin in this run (so
            // replugging the same camera into another USB port still works,
            // while a remaining twin is refused).
            let target =
                crate::audio_capture_adapter::resolve_dshow_video_identity(inventory, &identity)
                    .map_err(|error| error.to_string())?;
            if let Some(target_hash) =
                crate::camera_capture::windows_pnp_device_instance_path(&target)
                    .map(|inst| crate::camera_capture::windows_pnp_instance_hash(&inst))
                && owner_ctx
                    .known_other_twin_hashes
                    .iter()
                    .any(|known| known == &target_hash)
            {
                return Err(format!(
                    "`{}` isn't connected on its saved USB port. Plug it back into the port it used, or choose another camera in Sources.",
                    identity.friendly_name
                ));
            }
            return Ok(target);
        }
        crate::audio_capture_adapter::resolve_dshow_video_identity(inventory, &identity)
            .map_err(|error| error.to_string())
    } else {
        crate::audio_capture_adapter::resolve_dshow_video_name(inventory, fallback_name)
            .map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "windows")]
async fn resolve_windows_camera_target(
    state: &AppState,
    ffmpeg: &str,
    camera_id: &str,
    selected: &str,
) -> Result<String, String> {
    #[cfg(test)]
    if let Some(inventory) = state.cameras.lock_main().await.test_dshow_inventory.clone() {
        return resolve_windows_camera_in_inventory(&inventory, camera_id, selected);
    }
    #[cfg(not(test))]
    let _ = state;
    static INVENTORY: DshowInventoryFlight = DshowInventoryFlight::new();
    let inventory = shared_dshow_inventory(&INVENTORY, ffmpeg, read_dshow_inventory).await?;
    resolve_windows_camera_in_inventory(&inventory, camera_id, selected)
}

async fn start_preview_camera_with_owner(
    state: AppState,
    params: PreviewCameraStartParams,
    layout_intent_id: Option<u64>,
    mut admission_ready: Option<oneshot::Sender<Option<PreviewCameraStartingIdentity>>>,
    wait: PreviewCameraStartWait,
) -> PreviewCameraLayoutStart {
    #[cfg(test)]
    if params.sources.camera_id.as_deref() == Some("camera:iso-runtime") {
        if preview_camera_frame_source(&state).await.is_none() {
            test_install_live_camera_for_layout(
                &state,
                "camera:iso-runtime",
                &params.layout,
                &params.video,
            )
            .await;
        }
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(preview_camera_status(&state).await);
    }
    if state.process_shutdown_requested() {
        let status = camera_start_rejected_for_shutdown(preview_camera_status(&state).await);
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(status);
    }
    // Plan 224 D6: one owner at a time. While the room holds the camera, a
    // layout transaction or the Sources page must not take it back under
    // the renderer's `getUserMedia`; the status says why.
    if camera_lent_to_talk_show(&state).await {
        let mut status = preview_camera_status(&state).await;
        status.message = Some(CAMERA_LENT_TO_TALK_SHOW_MESSAGE.to_string());
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(status);
    }
    if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
        let status = preview_camera_status(&state).await;
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(status);
    }
    let Some(camera_id) = params.sources.camera_id.clone() else {
        let status = status_for_missing_camera(None, "No camera is selected.");
        if layout_intent_id.is_some() {
            signal_camera_layout_admission(&mut admission_ready, None);
            return PreviewCameraLayoutStart::without_admission(status);
        }
        let explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        let stop = begin_preview_camera_stop(&state).await;
        let _ = finish_preview_camera_stop(stop).await;
        refresh_camera_capability_diagnostics(&state, None).await;
        set_camera_status(&state, status.clone()).await;
        finish_capture_recovery_explicit_camera_configuration_mutation(&state, explicit_mutation)
            .await;
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(status);
    };
    let Some(camera_source) = selected_camera_source(&camera_id) else {
        let status = status_for_missing_camera(
            Some(camera_id.clone()),
            "Selected camera is not a supported Videorc camera source.",
        );
        if layout_intent_id.is_some() {
            signal_camera_layout_admission(&mut admission_ready, None);
            return PreviewCameraLayoutStart::without_admission(status);
        }
        let explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        let stop = begin_preview_camera_stop(&state).await;
        let _ = finish_preview_camera_stop(stop).await;
        refresh_camera_capability_diagnostics(&state, Some(camera_id.clone())).await;
        set_camera_status(&state, status.clone()).await;
        finish_capture_recovery_explicit_camera_configuration_mutation(&state, explicit_mutation)
            .await;
        signal_camera_layout_admission(&mut admission_ready, None);
        return PreviewCameraLayoutStart::without_admission(status);
    };
    let unique_id = camera_source.device_unique_id().to_string();
    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path.clone());
    #[cfg(target_os = "windows")]
    let unique_id = match if crate::camera_fixture::is_fixture_unique_id(&unique_id) {
        // Plan 258 S2: the fixture camera has no DirectShow device to resolve.
        Ok(unique_id)
    } else {
        resolve_windows_camera_target(&state, &ffmpeg_path, &camera_id, &unique_id).await
    } {
        Ok(target) => target,
        Err(error) => {
            // Inventory admission precedes old-owner retirement. A missing or
            // ambiguous DirectShow target cannot evict a healthy camera.
            let status = status_for_missing_camera(Some(camera_id.clone()), &error);
            signal_camera_layout_admission(&mut admission_ready, None);
            return PreviewCameraLayoutStart::without_admission(status);
        }
    };
    let explicit_mutation =
        begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
    refresh_camera_capability_diagnostics(&state, Some(camera_id.clone())).await;

    let target_fps = params.video.fps.clamp(1, 120);
    let source_key = SourceKey::camera(camera_id.clone());
    let starting = PreviewCameraStatus {
        state: PreviewCameraState::Starting,
        camera_id: Some(camera_id.clone()),
        device_unique_id: Some(unique_id.clone()),
        target_fps,
        width: None,
        height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        selected_format_width: None,
        selected_format_height: None,
        selected_format_min_fps: None,
        selected_format_max_fps: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        updated_at: Utc::now().to_rfc3339(),
        message: Some("Starting native camera preview.".to_string()),
        no_video: None,
        system_effect: None,
        camera_background: None,
    };
    let start_key = PreviewCameraStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: ffmpeg_path.clone(),
        video: params.video.clone(),
        target_fps,
        capture_target: camera_capture_target_dimensions(&params.layout, &params.video),
    };
    let start_lease = match begin_camera_start(
        &state,
        start_key.clone(),
        &params.layout,
        starting,
        layout_intent_id,
    )
    .await
    {
        PreviewCameraStartRegistration::JoinExisting {
            admitted_starting_identity,
            transition_completion,
        } => {
            signal_camera_layout_admission(
                &mut admission_ready,
                admitted_starting_identity.clone(),
            );
            let status = match wait {
                // The joined generation's own supervisor publishes its result.
                PreviewCameraStartWait::Admitted => preview_camera_status(&state).await,
                PreviewCameraStartWait::Bounded => wait_for_camera_start(&state, &start_key).await,
                PreviewCameraStartWait::TransitionComplete => {
                    transition_completion.wait().await;
                    preview_camera_status(&state).await
                }
            };
            finish_capture_recovery_explicit_camera_configuration_mutation(
                &state,
                explicit_mutation,
            )
            .await;
            return PreviewCameraLayoutStart {
                status,
                admitted_starting_identity,
            };
        }
        PreviewCameraStartRegistration::Reused(status) => {
            signal_camera_layout_admission(&mut admission_ready, None);
            finish_capture_recovery_explicit_camera_configuration_mutation(
                &state,
                explicit_mutation,
            )
            .await;
            return PreviewCameraLayoutStart::without_admission(status);
        }
        PreviewCameraStartRegistration::RejectedSuperseded(status)
        | PreviewCameraStartRegistration::RejectedShutdown(status) => {
            signal_camera_layout_admission(&mut admission_ready, None);
            finish_capture_recovery_explicit_camera_configuration_mutation(
                &state,
                explicit_mutation,
            )
            .await;
            return PreviewCameraLayoutStart::without_admission(status);
        }
        PreviewCameraStartRegistration::Started { lease } => lease,
    };

    log_camera_generation(
        start_lease.generation,
        "normal-start",
        &start_key,
        &params.layout,
    );
    let lease = start_lease.clone();
    let completion = queue_registered_preview_camera(
        state.clone(),
        PreparedCameraStart {
            camera_id,
            device_unique_id: unique_id,
            ffmpeg_path,
            target_fps,
            source_key,
            params,
            lease: start_lease,
            layout_intent_id,
            recovery: None,
        },
        Some(explicit_mutation),
    );
    // The detached process supervisor already owns the admitted generation,
    // including the explicit-mutation lease. Cancelling the command waiter
    // cannot expose recovery while native startup is still in flight. Private
    // force-recovery/retry paths bypass this public operator boundary.
    let admitted_starting_identity =
        layout_intent_id.map(|layout_intent_id| PreviewCameraStartingIdentity {
            source_key: lease.key.source_key.clone(),
            generation: lease.generation,
            layout_intent_id: Some(layout_intent_id),
        });
    signal_camera_layout_admission(&mut admission_ready, admitted_starting_identity.clone());
    PreviewCameraLayoutStart {
        status: match wait {
            PreviewCameraStartWait::Admitted => {
                // Dropping the handle detaches the supervisor; it keeps the
                // generation, the explicit-mutation lease and the source
                // transition guard until the camera is live or has failed.
                drop(completion);
                preview_camera_status(&state).await
            }
            PreviewCameraStartWait::Bounded => {
                wait_for_camera_transition_response(&state, completion, &lease).await
            }
            PreviewCameraStartWait::TransitionComplete => {
                wait_for_camera_transition_completion(&state, completion, &lease).await
            }
        },
        admitted_starting_identity,
    }
}

fn signal_camera_layout_admission(
    admission_ready: &mut Option<oneshot::Sender<Option<PreviewCameraStartingIdentity>>>,
    identity: Option<PreviewCameraStartingIdentity>,
) {
    if let Some(admission_ready) = admission_ready.take() {
        let _ = admission_ready.send(identity);
    }
}

/// Synchronously transfers a registered generation into a persistent Tokio
/// supervisor. There is intentionally no await between registration and this
/// spawn: cancellation of the command waiter can never strand a Starting lease
/// without an owner.
fn queue_registered_preview_camera(
    state: AppState,
    prepared: PreparedCameraStart,
    explicit_mutation: Option<CaptureRecoveryExplicitCameraMutationLease>,
) -> JoinHandle<PreviewCameraStatus> {
    // Record waits for the source transitions of its own scene. A camera that
    // is only being made ready must never hold it up (plan 279, rule 1).
    let source_transition_guard = (prepared.lease.consumer != SourceConsumerReason::Ready)
        .then(|| state.source_transition_fence.begin());
    let panic_prepared = prepared.clone();
    let panic_lease = prepared.lease.clone();
    let transition_completion =
        PreviewCameraTransitionCompletionGuard::new(Arc::clone(&panic_lease.transition_completion));
    let panic_status = failed_status(
        Some(prepared.camera_id.clone()),
        Some(prepared.device_unique_id.clone()),
        prepared.target_fps,
        "Native camera transition panicked after capture ownership was registered.".to_string(),
    );
    let supervisor_state = state.clone();
    state.spawn_process_task(async move {
        let _source_transition_guard = source_transition_guard;
        let _transition_completion = transition_completion;
        let transition = async {
            let transition_gate = {
                let slot = prepared.lease.camera.lock().await;
                Arc::clone(&slot.transition_gate)
            };
            let _transition = transition_gate.lock().await;
            if let Err(status) =
                ensure_registered_preview_camera_start_is_current(&supervisor_state, &prepared)
                    .await
            {
                return *status;
            }
            publish_camera_start_admission(&supervisor_state, &prepared).await;
            if !camera_start_lease_is_current(&prepared.lease).await {
                return preview_camera_status(&supervisor_state).await;
            }
            start_registered_preview_camera(supervisor_state.clone(), prepared).await
        };
        let status = match std::panic::AssertUnwindSafe(transition)
            .catch_unwind()
            .await
        {
            Ok(status) => status,
            Err(_) => {
                retire_panicked_camera_generation(
                    &supervisor_state,
                    &panic_lease,
                    panic_status,
                    Some(&panic_prepared),
                )
                .await
            }
        };
        if let Some(explicit_mutation) = explicit_mutation {
            finish_capture_recovery_explicit_camera_configuration_mutation(
                &supervisor_state,
                explicit_mutation,
            )
            .await;
        }
        status
    })
}

async fn ensure_registered_preview_camera_start_is_current(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> std::result::Result<(), Box<PreviewCameraStatus>> {
    if !prepared_camera_admission_is_current(state, prepared) {
        return Err(Box::new(
            retire_superseded_camera_start(state, prepared).await,
        ));
    }
    ensure_prepared_camera_layout_is_current(state, prepared).await
}

fn prepared_camera_admission_is_current(state: &AppState, prepared: &PreparedCameraStart) -> bool {
    !state.process_shutdown_requested()
        && prepared
            .recovery
            .as_ref()
            .is_none_or(|recovery| state.capture_recovery_admission_is_current(recovery.epoch))
}

fn prepared_camera_layout_is_current_locked(
    state: &AppState,
    slot: &PreviewCameraRuntime,
    prepared: &PreparedCameraStart,
) -> bool {
    let Some(prepared_intent_id) = prepared.layout_intent_id else {
        return true;
    };
    let latest_intent_id = state.latest_layout_intent_id();
    prepared_intent_id == latest_intent_id
        || (slot.start_generation == prepared.lease.generation
            && slot.starting.as_ref() == Some(&prepared.lease.key)
            && slot.starting_layout_intent_id != Some(prepared_intent_id))
}

async fn prepared_camera_layout_is_current(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> bool {
    let slot = prepared.lease.camera.lock().await;
    prepared_camera_layout_is_current_locked(state, &slot, prepared)
}

async fn ensure_prepared_camera_layout_is_current(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> std::result::Result<(), Box<PreviewCameraStatus>> {
    if prepared_camera_layout_is_current(state, prepared).await {
        return Ok(());
    }
    let Some(layout_intent_id) = prepared.layout_intent_id else {
        return Ok(());
    };
    let expected = PreviewCameraStartingIdentity {
        source_key: prepared.lease.key.source_key.clone(),
        generation: prepared.lease.generation,
        layout_intent_id: Some(layout_intent_id),
    };
    if let Some(stop) = begin_preview_camera_stop_if_starting(state, &expected).await {
        return Err(Box::new(stop.status));
    }
    if prepared_camera_layout_is_current(state, prepared).await {
        Ok(())
    } else {
        Err(Box::new(preview_camera_status(state).await))
    }
}

fn camera_start_admission_is_current_locked(
    state: &AppState,
    slot: &PreviewCameraRuntime,
    lease: Option<&PreviewCameraStartLease>,
    recovery_epoch: Option<u64>,
) -> bool {
    !state.process_shutdown_requested()
        && recovery_epoch.is_none_or(|epoch| state.capture_recovery_admission_is_current(epoch))
        && lease.is_none_or(|lease| {
            slot.start_generation == lease.generation
                && slot.pending_stop_generation.is_none()
                && slot.starting.as_ref() == Some(&lease.key)
        })
}

fn claim_camera_start_if_admitted(
    state: &AppState,
    slot: &mut PreviewCameraRuntime,
    lease: &PreviewCameraStartLease,
    recovery_epoch: Option<u64>,
) -> bool {
    camera_start_admission_is_current_locked(state, slot, Some(lease), recovery_epoch)
        && claim_camera_start(slot, lease)
}

async fn retire_superseded_camera_recovery(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> PreviewCameraStatus {
    let Some(recovery) = prepared.recovery.as_ref() else {
        return camera_start_rejected_for_shutdown(preview_camera_status(state).await);
    };
    let (status, lifecycle, release_source) = {
        let mut slot = prepared.lease.camera.lock().await;
        if slot.start_generation != prepared.lease.generation
            || slot.starting.as_ref() != Some(&prepared.lease.key)
            || slot.starting_recovery_epoch != Some(recovery.epoch)
        {
            return slot.status.clone();
        }
        slot.starting = None;
        slot.starting_transition_completion = None;
        slot.starting_recovery_epoch = None;
        slot.starting_layout_intent_id = None;
        slot.failed_recovery_retry = None;
        if slot.active.is_some() {
            slot.status = recovery.previous_status.clone();
            slot.run_id = recovery.previous_run_id.clone();
            slot.live_acked_at = recovery.previous_live_acked_at;
            (slot.status.clone(), SourceLifecycleStatus::Live, false)
        } else if recovery.previous_status.state == PreviewCameraState::Failed {
            slot.status = recovery.previous_status.clone();
            slot.run_id = None;
            slot.live_acked_at = None;
            (slot.status.clone(), SourceLifecycleStatus::Failed, false)
        } else {
            let status = idle_status(Some(
                "Camera recovery was superseded after the previous native session retired; no replacement was started."
                    .to_string(),
            ));
            slot.status = status.clone();
            slot.run_id = None;
            *slot.source_key = None;
            *slot.active_generation = None;
            slot.live_acked_at = None;
            (status, SourceLifecycleStatus::Stopped, true)
        }
    };
    {
        let mut registry = state.source_registry.lock().await;
        if release_source {
            registry.release(
                &prepared.lease.key.source_key,
                &SourceConsumerReason::Preview,
            );
        }
        registry.set_status(prepared.lease.key.source_key.clone(), lifecycle);
    }
    record_camera_source_stats(state, &prepared.lease.camera, &status).await;
    emit_camera_status(state, &prepared.lease.camera, status.clone());
    status
}

async fn retire_superseded_camera_start(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> PreviewCameraStatus {
    if prepared.recovery.is_some() {
        return retire_superseded_camera_recovery(state, prepared).await;
    }
    if let Some(layout_intent_id) = prepared.layout_intent_id {
        let expected = PreviewCameraStartingIdentity {
            source_key: prepared.lease.key.source_key.clone(),
            generation: prepared.lease.generation,
            layout_intent_id: Some(layout_intent_id),
        };
        if let Some(stop) = begin_preview_camera_stop_if_starting(state, &expected).await {
            // The current transition supervisor may own the physical gate.
            // Stop completion is independently process-owned and will run as
            // soon as that supervisor returns, so never wait here.
            return stop.status;
        }
        return preview_camera_status(state).await;
    }
    camera_start_rejected_for_shutdown(preview_camera_status(state).await)
}

async fn current_or_retire_superseded_camera_start(
    state: &AppState,
    prepared: &PreparedCameraStart,
) -> PreviewCameraStatus {
    if !prepared_camera_admission_is_current(state, prepared) {
        retire_superseded_camera_start(state, prepared).await
    } else if let Err(status) = ensure_prepared_camera_layout_is_current(state, prepared).await {
        *status
    } else {
        preview_camera_status(state).await
    }
}

async fn wait_for_camera_transition_response(
    state: &AppState,
    mut completion: JoinHandle<PreviewCameraStatus>,
    lease: &PreviewCameraStartLease,
) -> PreviewCameraStatus {
    match tokio::time::timeout(CAMERA_COMMAND_TRANSITION_TIMEOUT, &mut completion).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            tracing::error!(
                "Camera transition supervisor failed for generation {}: {error}",
                lease.generation
            );
            preview_camera_status(state).await
        }
        Err(_) => delayed_camera_transition_status(state, lease).await,
    }
}

async fn wait_for_camera_transition_completion(
    state: &AppState,
    completion: JoinHandle<PreviewCameraStatus>,
    lease: &PreviewCameraStartLease,
) -> PreviewCameraStatus {
    match completion.await {
        Ok(status) => status,
        Err(error) => {
            tracing::error!(
                "Camera transition supervisor failed for fenced generation {}: {error}",
                lease.generation
            );
            preview_camera_status(state).await
        }
    }
}

async fn start_registered_preview_camera(
    state: AppState,
    prepared: PreparedCameraStart,
) -> PreviewCameraStatus {
    let beside = prepared.lease.consumer == SourceConsumerReason::Ready;
    let mut room = PortRoom::new(&state, &prepared.camera_id, beside);
    loop {
        let status =
            try_registered_preview_camera(state.clone(), prepared.clone(), &mut room).await;
        if !room.take_try_again() {
            // A start another one replaced answers with the main camera's status.
            let live = status.state == PreviewCameraState::Live
                && status.camera_id.as_ref() == Some(&prepared.camera_id);
            room.settle(live).await;
            return status;
        }
    }
}

/// One try. When a ready camera gave way to this one on a full USB port, `room`
/// asks for another, and the status says only that the camera is starting.
async fn try_registered_preview_camera(
    state: AppState,
    prepared: PreparedCameraStart,
    room: &mut PortRoom,
) -> PreviewCameraStatus {
    if !prepared_camera_admission_is_current(&state, &prepared) {
        return retire_superseded_camera_start(&state, &prepared).await;
    }
    if let Err(status) = ensure_prepared_camera_layout_is_current(&state, &prepared).await {
        return *status;
    }
    let retirement_prepared = prepared.clone();
    let PreparedCameraStart {
        camera_id,
        device_unique_id: unique_id,
        ffmpeg_path,
        target_fps,
        source_key,
        params,
        lease: start_lease,
        layout_intent_id: _,
        recovery: _,
    } = prepared;

    if !camera_start_lease_is_current(&start_lease).await {
        return preview_camera_status(&state).await;
    }
    let recovery_epoch = retirement_prepared
        .recovery
        .as_ref()
        .map(|recovery| recovery.epoch);
    if !stop_current_camera_for_restart_if_admitted(&state, Some(&start_lease), recovery_epoch)
        .await
    {
        if !prepared_camera_admission_is_current(&state, &retirement_prepared) {
            return retire_superseded_camera_start(&state, &retirement_prepared).await;
        }
        if let Err(status) =
            ensure_prepared_camera_layout_is_current(&state, &retirement_prepared).await
        {
            return *status;
        }
        return preview_camera_status(&state).await;
    }
    // A stop or newer start can supersede this generation while the old
    // native session is synchronously stopping. Never create its replacement
    // unless the lease is still desired after the join completes.
    if !prepared_camera_admission_is_current(&state, &retirement_prepared) {
        return retire_superseded_camera_start(&state, &retirement_prepared).await;
    }
    if let Err(status) =
        ensure_prepared_camera_layout_is_current(&state, &retirement_prepared).await
    {
        return *status;
    }
    if !camera_start_lease_is_current(&start_lease).await {
        return preview_camera_status(&state).await;
    }

    let run_id = Uuid::new_v4().to_string();
    let (surface_backing_tracker, initial_rung_offset) = {
        let slot = start_lease.camera.lock().await;
        (
            slot.surface_backing_tracker.clone(),
            slot.macos_warmup_rung_offset,
        )
    };
    let shared = Arc::new(StdMutex::new(
        PreviewCameraShared::with_surface_backing_tracker(surface_backing_tracker),
    ));
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frame_store
        .set_hold(state.cameras.hold_for(&camera_id));
    // Plan 258 S3: arm before the first frame, so a camera switch, a session
    // start or a relaunch with an effect on starts on the cover (invariant 2).
    apply_camera_background_to_shared(
        &state,
        &start_lease.key.source_key.id,
        &shared,
        &params.layout,
    );
    let (stop_tx, stop_rx) = std_mpsc::channel();
    let (startup_tx, startup_rx) = std_mpsc::channel();
    let thread_shared = Arc::clone(&shared);
    // Issue #1066: the camera keeps its frame rate in low light unless the
    // user turned compensation on. Written beside the start, never before it.
    crate::camera_low_light::apply_stored_on_open(&state.database, &camera_id);
    let bandwidth_canvas = camera_capture_target_dimensions(&params.layout, &params.video);
    let bandwidth = build_camera_bandwidth_context(
        &state,
        &start_lease.camera,
        &camera_id,
        bandwidth_canvas,
        target_fps,
        initial_rung_offset,
    );
    let thread_config = NativeCameraPreviewConfig {
        camera_id: camera_id.clone(),
        unique_id: unique_id.clone(),
        ffmpeg_path: ffmpeg_path.clone(),
        video: params.video.clone(),
        layout: params.layout.clone(),
        bandwidth,
        // Plan 258 D12: Videorc's own background effect never runs on a
        // Windows camera until the Windows stage (S10), so Studio Effects is
        // only reported for now; S10 sets `turn_off_background_blur` while it
        // processes this camera.
        studio_effects: crate::camera_system_effect::StudioEffectsPolicy {
            turn_off_background_blur: false,
            restore_ledger: Some(state.database.clone()),
        },
    };

    // Acquire the runtime before spawning so there is no suspension point
    // between a successful native spawn and registration of its stop/join
    // ownership. Cancellation before this guard arrives creates no thread.
    let (mut ownership_slot, join_handle) = loop {
        let ownership_slot = start_lease.camera.lock().await;
        let layout_admission = state.lock_layout_source_admission();
        let recovery_is_stale =
            recovery_epoch.is_some_and(|epoch| !state.capture_recovery_admission_is_current(epoch));
        let physical_admission_is_current = camera_start_admission_is_current_locked(
            &state,
            &ownership_slot,
            Some(&start_lease),
            recovery_epoch,
        );
        if !prepared_camera_admission_is_current(&state, &retirement_prepared)
            || !physical_admission_is_current
        {
            let status = ownership_slot.status.clone();
            drop(ownership_slot);
            drop(layout_admission);
            if recovery_is_stale {
                return retire_superseded_camera_start(&state, &retirement_prepared).await;
            }
            return status;
        }
        if !prepared_camera_layout_is_current_locked(&state, &ownership_slot, &retirement_prepared)
        {
            drop(ownership_slot);
            drop(layout_admission);
            match ensure_prepared_camera_layout_is_current(&state, &retirement_prepared).await {
                Ok(()) => continue,
                Err(status) => return *status,
            }
        }
        let join_handle = thread::Builder::new()
            .name("videorc-preview-camera".to_string())
            .spawn(move || {
                run_native_camera_preview(thread_config, thread_shared, stop_rx, startup_tx)
            });
        drop(layout_admission);
        break (ownership_slot, join_handle);
    };

    match join_handle {
        Ok(join_handle) => {
            ownership_slot.pending_native = Some(PendingNativeCameraThread {
                generation: start_lease.generation,
                stop_tx,
                join_handle: Some(join_handle),
            });
            drop(ownership_slot);
        }
        Err(error) => {
            drop(ownership_slot);
            let status = failed_status(
                Some(camera_id),
                Some(unique_id),
                target_fps,
                format!("Could not start camera thread: {error}"),
            );
            if set_camera_status_for_start(&state, &start_lease, recovery_epoch, status.clone())
                .await
            {
                acquire_preview_camera_source(
                    &state,
                    &start_lease,
                    source_key,
                    SourceLifecycleStatus::Failed,
                )
                .await;
                return status;
            }
            return current_or_retire_superseded_camera_start(&state, &retirement_prepared).await;
        }
    }

    let startup_camera = unique_id.clone();
    let startup = tokio::task::spawn_blocking(move || {
        startup_rx
            .recv_timeout(native_camera_preview_thread_startup_timeout())
            .unwrap_or_else(|error| native_camera_startup_unanswered(error, &startup_camera))
    })
    .await
    .unwrap_or_else(|error| {
        NativeCameraStartup::Failed(format!("Camera startup task failed: {error}"))
    });

    match startup {
        NativeCameraStartup::Live {
            requested_width,
            requested_height,
            selected_format_width,
            selected_format_height,
            selected_format_min_fps,
            selected_format_max_fps,
            width,
            height,
            selected_fps,
            message,
        } => {
            let effective_fps =
                effective_camera_health_fps(selected_fps, selected_format_max_fps, target_fps);
            let status = PreviewCameraStatus {
                state: PreviewCameraState::Live,
                camera_id: Some(camera_id.clone()),
                device_unique_id: Some(unique_id.clone()),
                target_fps,
                width: Some(width),
                height: Some(height),
                requested_width: Some(requested_width),
                requested_height: Some(requested_height),
                actual_width: None,
                actual_height: None,
                selected_format_width: Some(selected_format_width),
                selected_format_height: Some(selected_format_height),
                selected_format_min_fps: Some(selected_format_min_fps),
                selected_format_max_fps: Some(selected_format_max_fps),
                source_fps: (selected_fps > 0.0).then_some(selected_fps),
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                updated_at: Utc::now().to_rfc3339(),
                message,
                no_video: None,
                system_effect: None,
                camera_background: None,
            };
            let (bandwidth_reason, bandwidth_full_mode, planned_rung_count) = {
                let guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (
                    guard.bandwidth_reason.clone(),
                    guard.bandwidth_full_mode,
                    guard.planned_rung_count,
                )
            };
            let capture_target = camera_capture_target_dimensions(&params.layout, &params.video);
            #[cfg(test)]
            state.cameras.test_before_install().await;
            let installed = {
                let mut slot = start_lease.camera.lock().await;
                let pending_matches = slot
                    .pending_native
                    .as_ref()
                    .is_some_and(|pending| pending.generation == start_lease.generation);
                if !pending_matches
                    || !claim_camera_start_if_admitted(
                        &state,
                        &mut slot,
                        &start_lease,
                        recovery_epoch,
                    )
                {
                    false
                } else {
                    // What the app said while the camera opened, before
                    // anybody can read a frame of it.
                    apply_camera_background_to_shared(&state, &camera_id, &shared, &params.layout);
                    let mut owned = slot
                        .pending_native
                        .take()
                        .expect("matching pending camera owner");
                    slot.status = status.clone();
                    slot.run_id = Some(run_id.clone());
                    *slot.source_key = Some(source_key.clone());
                    *slot.active = Some(NativeCameraPreviewThread {
                        stop_tx: owned.stop_tx,
                        join_handle: owned.join_handle.take(),
                        shared: Arc::clone(&shared),
                        camera_id,
                        device_unique_id: unique_id,
                        ffmpeg_path,
                        layout: params.layout,
                        video: params.video,
                        effective_fps,
                        configured_output: (width, height),
                        capture_target,
                    });
                    *slot.active_generation = Some(start_lease.generation);
                    slot.failed_recovery_retry = None;
                    slot.live_acked_at = Some(Instant::now());
                    slot.bandwidth_reason = bandwidth_reason;
                    slot.bandwidth_full_mode = bandwidth_full_mode;
                    slot.usb_full_revision = None;
                    slot.planned_rung_count = planned_rung_count;
                    true
                }
            };
            if !installed {
                stop_pending_camera_generation(
                    &start_lease.camera,
                    start_lease.generation,
                    "stale-start",
                )
                .await;
                return current_or_retire_superseded_camera_start(&state, &retirement_prepared)
                    .await;
            }
            let poll_task = state.spawn_process_task(poll_camera_metrics(
                state.clone(),
                Arc::clone(&start_lease.camera),
                run_id.clone(),
                Arc::clone(&shared),
            ));
            {
                let mut slot = start_lease.camera.lock().await;
                if slot.run_id.as_deref() == Some(run_id.as_str()) {
                    slot.poll_task = Some(poll_task);
                } else {
                    poll_task.abort();
                }
            }
            acquire_preview_camera_source(
                &state,
                &start_lease,
                source_key,
                SourceLifecycleStatus::Live,
            )
            .await;
            emit_camera_status(&state, &start_lease.camera, status.clone());
            status
        }
        NativeCameraStartup::PermissionNeeded(message) => {
            stop_pending_camera_generation(
                &start_lease.camera,
                start_lease.generation,
                "permission-needed",
            )
            .await;
            let status = PreviewCameraStatus {
                state: PreviewCameraState::PermissionNeeded,
                camera_id: Some(camera_id),
                device_unique_id: Some(unique_id),
                target_fps,
                width: None,
                height: None,
                requested_width: None,
                requested_height: None,
                actual_width: None,
                actual_height: None,
                selected_format_width: None,
                selected_format_height: None,
                selected_format_min_fps: None,
                selected_format_max_fps: None,
                source_fps: None,
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                updated_at: Utc::now().to_rfc3339(),
                message: Some(message),
                no_video: None,
                system_effect: None,
                camera_background: None,
            };
            if set_camera_status_for_start(&state, &start_lease, recovery_epoch, status.clone())
                .await
            {
                acquire_preview_camera_source(
                    &state,
                    &start_lease,
                    source_key,
                    SourceLifecycleStatus::PermissionNeeded,
                )
                .await;
                status
            } else {
                current_or_retire_superseded_camera_start(&state, &retirement_prepared).await
            }
        }
        NativeCameraStartup::DeviceMissing(message) => {
            stop_pending_camera_generation(
                &start_lease.camera,
                start_lease.generation,
                "device-missing",
            )
            .await;
            let status = PreviewCameraStatus {
                state: PreviewCameraState::DeviceMissing,
                camera_id: Some(camera_id),
                device_unique_id: Some(unique_id),
                target_fps,
                width: None,
                height: None,
                requested_width: None,
                requested_height: None,
                actual_width: None,
                actual_height: None,
                selected_format_width: None,
                selected_format_height: None,
                selected_format_min_fps: None,
                selected_format_max_fps: None,
                source_fps: None,
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                updated_at: Utc::now().to_rfc3339(),
                message: Some(message),
                no_video: None,
                system_effect: None,
                camera_background: None,
            };
            if set_camera_status_for_start(&state, &start_lease, recovery_epoch, status.clone())
                .await
            {
                acquire_preview_camera_source(
                    &state,
                    &start_lease,
                    source_key,
                    SourceLifecycleStatus::SourceMissing,
                )
                .await;
                status
            } else {
                current_or_retire_superseded_camera_start(&state, &retirement_prepared).await
            }
        }
        NativeCameraStartup::Failed(message) => {
            stop_pending_camera_generation(
                &start_lease.camera,
                start_lease.generation,
                "failed-start",
            )
            .await;
            let (bandwidth_reason, bandwidth_full_mode) = {
                let guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (guard.bandwidth_reason.clone(), guard.bandwidth_full_mode)
            };
            if let Some(reason) = bandwidth_reason.as_ref()
                && camera_start_lease_is_current(&start_lease).await
                && room
                    .make(&start_lease.camera, reason, recovery_epoch.is_some())
                    .await
            {
                return preview_camera_status(&state).await;
            }
            let status = failed_status(Some(camera_id), Some(unique_id), target_fps, message);
            if set_camera_status_for_start(&state, &start_lease, recovery_epoch, status.clone())
                .await
            {
                {
                    let mut slot = start_lease.camera.lock().await;
                    let is_usb_full = matches!(
                        bandwidth_reason,
                        Some(videorc_protocol::cameras::PoolCameraReason::UsbFull { .. })
                    );
                    slot.bandwidth_reason = if is_usb_full { bandwidth_reason } else { None };
                    slot.bandwidth_full_mode = if is_usb_full {
                        bandwidth_full_mode
                    } else {
                        None
                    };
                    slot.usb_full_revision =
                        is_usb_full.then(|| state.camera_reservations.revision());
                    slot.planned_rung_count = 0;
                    if !is_usb_full {
                        slot.macos_warmup_rung_offset = 0;
                    }
                }
                acquire_preview_camera_source(
                    &state,
                    &start_lease,
                    source_key,
                    SourceLifecycleStatus::Failed,
                )
                .await;
                status
            } else {
                current_or_retire_superseded_camera_start(&state, &retirement_prepared).await
            }
        }
    }
}

async fn stop_pending_camera_generation(
    camera: &PreviewCameraSlot,
    generation: u64,
    reason: &'static str,
) {
    let pending = {
        let mut slot = camera.lock().await;
        if slot
            .pending_native
            .as_ref()
            .is_some_and(|pending| pending.generation == generation)
        {
            slot.pending_native.take()
        } else {
            None
        }
    };
    if let Some(mut pending) = pending {
        let _ = pending.stop_tx.send(());
        if let Some(join_handle) = pending.join_handle.take() {
            join_camera_capture_thread(join_handle, Some(generation), reason).await;
        }
    }
}

async fn retire_panicked_camera_generation(
    state: &AppState,
    lease: &PreviewCameraStartLease,
    failed: PreviewCameraStatus,
    prepared: Option<&PreparedCameraStart>,
) -> PreviewCameraStatus {
    let (pending, active, poll_task, terminal_candidate, owns_active, recovery_was_superseded) = {
        let mut slot = lease.camera.lock().await;
        // Explicit configuration invalidation shares this runtime lock. Check
        // the recovery epoch while holding it so the panic terminal cannot win
        // a TOCTOU race after an operator mutation has already been admitted.
        let recovery_was_superseded = prepared
            .and_then(|prepared| prepared.recovery.as_ref())
            .is_some_and(|recovery| !state.capture_recovery_admission_is_current(recovery.epoch));
        if recovery_was_superseded {
            (None, None, None, false, false, true)
        } else {
            // While this function runs the physical transition gate is still held.
            // Any registered pending owner, or any active owner, is therefore the
            // predecessor/current native session this panicked transition must
            // reconcile before a replacement is admitted physically.
            let pending = slot.pending_native.take();
            let owns_active = *slot.active_generation == Some(lease.generation);
            let active = slot.active.take();
            let had_active = active.is_some();
            if had_active {
                *slot.active_generation = None;
                slot.run_id = None;
                slot.live_acked_at = None;
            }
            let terminal_candidate = slot.start_generation == lease.generation
                && slot.pending_stop_generation.is_none()
                && (slot.starting.as_ref() == Some(&lease.key) || owns_active);
            (
                pending,
                active,
                if had_active {
                    slot.poll_task.take()
                } else {
                    None
                },
                terminal_candidate,
                owns_active,
                false,
            )
        }
    };
    if recovery_was_superseded {
        stop_pending_camera_generation(&lease.camera, lease.generation, "stale-recovery-panic")
            .await;
        return retire_superseded_camera_recovery_after_panic(
            state,
            prepared.expect("superseded recovery panic retains its prepared admission"),
            lease,
        )
        .await;
    }
    if let Some(poll_task) = poll_task {
        poll_task.abort();
    }
    if let Some(mut pending) = pending {
        let pending_generation = pending.generation;
        let _ = pending.stop_tx.send(());
        if let Some(join_handle) = pending.join_handle.take() {
            join_camera_capture_thread(join_handle, Some(pending_generation), "panic").await;
        }
    }
    if let Some(mut active) = active {
        let _ = active.stop_tx.send(());
        if let Some(join_handle) = active.join_handle.take() {
            join_camera_capture_thread(join_handle, Some(lease.generation), "panic").await;
        }
    }

    // Native joins are intentionally unbounded. A newer operator start can be
    // admitted while this supervisor waits, so Failed is committed only after
    // teardown and only while the exact lease/admission still owns public truth.
    let mut slot = lease.camera.lock().await;
    if prepared
        .and_then(|prepared| prepared.recovery.as_ref())
        .is_some_and(|recovery| !state.capture_recovery_admission_is_current(recovery.epoch))
    {
        drop(slot);
        return retire_superseded_camera_recovery_after_panic(
            state,
            prepared.expect("superseded recovery panic retains its prepared admission"),
            lease,
        )
        .await;
    }
    if !terminal_candidate
        || !panicked_camera_terminal_is_current_locked(state, &slot, lease, prepared, owns_active)
    {
        return slot.status.clone();
    }

    // Start admission already establishes preview-camera -> registry order.
    // Hold the same authority through diagnostics/event publication so no
    // newer Starting state can be followed by this older Failed terminal.
    let mut registry = state.source_registry.lock().await;
    let mut diagnostics = state.diagnostics.lock().await;
    if !panicked_camera_terminal_is_current_locked(state, &slot, lease, prepared, owns_active) {
        return slot.status.clone();
    }
    slot.starting = None;
    slot.starting_transition_completion = None;
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = None;
    *slot.source_key = Some(lease.key.source_key.clone());
    slot.status = failed.clone();
    registry.acquire(lease.key.source_key.clone(), lease.consumer.clone());
    registry.set_status(lease.key.source_key.clone(), SourceLifecycleStatus::Failed);
    if state.cameras.is_main(&lease.camera) {
        *diagnostics = apply_preview_camera_source_stats(diagnostics.clone(), &failed);
    }
    emit_camera_status(state, &lease.camera, failed.clone());
    failed
}

fn panicked_camera_terminal_is_current_locked(
    state: &AppState,
    slot: &PreviewCameraRuntime,
    lease: &PreviewCameraStartLease,
    prepared: Option<&PreparedCameraStart>,
    owns_active: bool,
) -> bool {
    if state.process_shutdown_requested()
        || slot.start_generation != lease.generation
        || slot.pending_stop_generation.is_some()
        || slot.pending_native.is_some()
        || prepared
            .and_then(|prepared| prepared.recovery.as_ref())
            .is_some_and(|recovery| !state.capture_recovery_admission_is_current(recovery.epoch))
    {
        return false;
    }
    if slot.starting.as_ref() == Some(&lease.key) {
        return match prepared.and_then(|prepared| prepared.recovery.as_ref()) {
            Some(recovery) => slot.starting_recovery_epoch == Some(recovery.epoch),
            None => slot.starting_recovery_epoch.is_none(),
        };
    }
    owns_active
        && slot.starting.is_none()
        && slot.source_key.as_ref() == Some(&lease.key.source_key)
        && slot.active.is_none()
        && slot.active_generation.is_none()
}

async fn retire_superseded_camera_recovery_after_panic(
    state: &AppState,
    prepared: &PreparedCameraStart,
    lease: &PreviewCameraStartLease,
) -> PreviewCameraStatus {
    let status = retire_superseded_camera_recovery(state, prepared).await;
    let mut slot = lease.camera.lock().await;
    let orphaned_installed_generation = slot.start_generation == lease.generation
        && slot.pending_stop_generation.is_none()
        && slot.starting.is_none()
        && slot.active.is_none()
        && slot.active_generation.is_none()
        && slot.source_key.as_ref() == Some(&lease.key.source_key);
    if !orphaned_installed_generation {
        return status;
    }
    let mut registry = state.source_registry.lock().await;
    let mut diagnostics = state.diagnostics.lock().await;
    if slot.start_generation != lease.generation
        || slot.pending_stop_generation.is_some()
        || slot.starting.is_some()
        || slot.active.is_some()
        || slot.active_generation.is_some()
        || slot.source_key.as_ref() != Some(&lease.key.source_key)
    {
        return slot.status.clone();
    }
    let status = idle_status(Some(
        "Camera recovery was superseded after its panicked native generation retired.".to_string(),
    ));
    slot.status = status.clone();
    slot.run_id = None;
    *slot.source_key = None;
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = None;
    slot.failed_recovery_retry = None;
    slot.live_acked_at = None;
    registry.release(&lease.key.source_key, &SourceConsumerReason::Preview);
    registry.set_status(lease.key.source_key.clone(), SourceLifecycleStatus::Stopped);
    if state.cameras.is_main(&lease.camera) {
        *diagnostics = apply_preview_camera_source_stats(diagnostics.clone(), &status);
    }
    emit_camera_status(state, &lease.camera, status.clone());
    status
}

#[cfg(test)]
async fn retire_uninstalled_camera_thread(
    mut stale_thread: NativeCameraPreviewThread,
    generation: u64,
) {
    let _ = stale_thread.stop_tx.send(());
    if let Some(join_handle) = stale_thread.join_handle.take() {
        join_camera_capture_thread(join_handle, Some(generation), "stale-start").await;
    }
}

pub(crate) async fn preview_camera_restart_snapshot(
    state: &AppState,
) -> Option<PreviewCameraRestartSnapshot> {
    let slot = state.cameras.lock_main().await;
    camera_restart_snapshot_from_slot(&slot)
}

/// True only when `expected` still names the exact stable Live generation and
/// that generation has remained frameless past the existing startup grace.
/// Health recovery uses this identity-bound query so a delayed sample from a
/// retired source cannot make its replacement immediately restartable.
pub(crate) async fn preview_camera_restart_snapshot_is_frameless_zombie(
    state: &AppState,
    expected: &PreviewCameraRestartSnapshot,
) -> bool {
    let slot = state.cameras.lock_main().await;
    camera_restart_snapshot_from_slot(&slot).as_ref() == Some(expected)
        && camera_slot_is_frameless_zombie(&slot)
}

/// Read recovery proof directly from the exact active capture generation.
/// Diagnostics are intentionally bypassed because their asynchronously-updated
/// counters may still describe the session that recovery just retired.
pub(crate) async fn preview_camera_recovery_evidence(
    state: &AppState,
    expected: &PreviewCameraRestartSnapshot,
) -> Option<PreviewCameraRecoveryEvidence> {
    let (
        shared,
        target_fps,
        requested_width,
        requested_height,
        configured_width,
        configured_height,
    ) = {
        let slot = state.cameras.lock_main().await;
        if camera_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return None;
        }
        let active = slot.active.as_ref()?;
        (
            Arc::clone(&active.shared),
            active.effective_fps,
            slot.status.requested_width,
            slot.status.requested_height,
            Some(active.configured_output.0),
            Some(active.configured_output.1),
        )
    };
    let (
        source_fps,
        capture_callback_count,
        frame_store_publications,
        did_drop_callback_count,
        out_of_buffers,
        surface_backing_live_count,
        surface_backing_peak_count,
        latest_sequence,
        frame_age_ms,
        actual_width,
        actual_height,
    ) = {
        let shared = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let latest = shared.frame_store.latest();
        let frame_store_stats = shared.frame_store.stats();
        (
            shared.source_fps,
            shared.capture_callback_count,
            shared.frames_captured,
            shared.capture_drop_reasons.total(),
            shared.capture_drop_reasons.out_of_buffers,
            frame_store_stats.surface_backing_live_count,
            frame_store_stats.surface_backing_peak_count,
            latest.as_ref().map(|frame| frame.sequence),
            latest
                .as_ref()
                .map(|frame| frame.captured_at.elapsed().as_millis() as u64),
            latest.as_ref().map(|frame| frame.width),
            latest.as_ref().map(|frame| frame.height),
        )
    };
    {
        let slot = state.cameras.lock_main().await;
        if camera_restart_snapshot_from_slot(&slot).as_ref() != Some(expected)
            || !slot
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(&active.shared, &shared))
        {
            return None;
        }
    }
    Some(PreviewCameraRecoveryEvidence {
        source_key: expected.source_key.clone(),
        generation: expected.generation,
        target_fps,
        source_fps,
        capture_callback_count,
        frame_store_publications,
        did_drop_callback_count,
        out_of_buffers,
        surface_backing_live_count,
        surface_backing_peak_count,
        latest_sequence,
        frame_age_ms,
        requested_width,
        requested_height,
        configured_width,
        configured_height,
        actual_width,
        actual_height,
    })
}

/// Force-restart the exact camera session named by `expected`.
///
/// The compare-and-swap happens before the old session is touched. A user
/// source/config change or another restart therefore wins cleanly and makes
/// this request a no-op instead of restarting the wrong device.
#[cfg(test)]
pub(crate) async fn force_restart_preview_camera(
    state: AppState,
    expected: &PreviewCameraRestartSnapshot,
    recovery_epoch: u64,
) -> PreviewCameraForceRestartResult {
    let Some(attempt) = admit_force_restart_preview_camera(&state, expected, recovery_epoch).await
    else {
        return PreviewCameraForceRestartResult::RejectedStale;
    };
    complete_force_restart_preview_camera(attempt).await
}

/// Compare-and-swap the exact Live camera generation and synchronously queue
/// its process-lifetime transition supervisor. No native stop/start work is
/// awaited here; callers that serialize admission with session startup must
/// release that short-lived mutex before awaiting completion.
pub(crate) async fn admit_force_restart_preview_camera(
    state: &AppState,
    expected: &PreviewCameraRestartSnapshot,
    recovery_epoch: u64,
) -> Option<PreviewCameraForceRestartAttempt> {
    if state.process_shutdown_requested()
        || !state.capture_recovery_admission_is_current(recovery_epoch)
    {
        return None;
    }
    let prepared = begin_forced_camera_restart(state, expected, recovery_epoch).await?;
    let camera = Arc::clone(&prepared.lease.camera);
    let generation = prepared.lease.generation;
    let source_key = prepared.lease.key.source_key.clone();
    log_camera_generation(
        generation,
        "force-recovery",
        &prepared.lease.key,
        &prepared.params.layout,
    );
    let completion = queue_registered_preview_camera(state.clone(), prepared, None);
    Some(PreviewCameraForceRestartAttempt {
        camera,
        generation,
        source_key,
        completion,
    })
}

/// Await the native transition of an already-admitted recovery generation.
/// Dropping this future detaches only the waiter; the process-lifetime
/// supervisor and its source-transition guard remain authoritative.
pub(crate) async fn complete_force_restart_preview_camera(
    attempt: PreviewCameraForceRestartAttempt,
) -> PreviewCameraForceRestartResult {
    let PreviewCameraForceRestartAttempt {
        camera,
        generation,
        source_key,
        completion,
    } = attempt;
    // Awaiting the handle preserves the recovery API's exact result contract.
    // If its watchdog cancels this future, dropping the handle detaches only
    // the waiter; the transition supervisor and native ownership continue.
    let Ok(status) = completion.await else {
        return PreviewCameraForceRestartResult::RejectedStale;
    };
    let restart_still_current = {
        let slot = camera.lock().await;
        slot.start_generation == generation
            && slot.source_key.as_ref() == Some(&source_key)
            && slot.starting.is_none()
    };
    if !restart_still_current {
        return PreviewCameraForceRestartResult::RejectedStale;
    }
    PreviewCameraForceRestartResult::Restarted { status, generation }
}

/// True only while `expected_generation` still names the untouched terminal
/// failure produced by a recovery restart. This is the read-only half used to
/// keep the externally reported `retryable` bit truthful; the retry operation
/// repeats the same checks while holding the transition gate.
pub(crate) async fn failed_preview_camera_retry_is_current(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
) -> bool {
    let slot = state.cameras.lock_main().await;
    failed_camera_recovery_retry_from_slot(&slot, expected_source_key, expected_generation)
        .is_some()
}

/// Reserve and queue the exact retained failed-recovery configuration without
/// awaiting native completion. This mirrors `admit_force_restart_preview_camera`
/// for the one-click retry path.
pub(crate) async fn admit_failed_preview_camera_recovery_retry(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
    recovery_epoch: u64,
) -> Option<PreviewCameraForceRestartAttempt> {
    if state.process_shutdown_requested()
        || !state.capture_recovery_admission_is_current(recovery_epoch)
    {
        return None;
    }
    let prepared = begin_failed_camera_recovery_retry(
        state,
        expected_source_key,
        expected_generation,
        recovery_epoch,
    )
    .await?;
    let camera = Arc::clone(&prepared.lease.camera);
    let generation = prepared.lease.generation;
    let source_key = prepared.lease.key.source_key.clone();
    log_camera_generation(
        generation,
        "force-recovery-retry",
        &prepared.lease.key,
        &prepared.params.layout,
    );
    let completion = queue_registered_preview_camera(state.clone(), prepared, None);
    Some(PreviewCameraForceRestartAttempt {
        camera,
        generation,
        source_key,
        completion,
    })
}

fn camera_restart_snapshot_from_slot(
    slot: &PreviewCameraRuntime,
) -> Option<PreviewCameraRestartSnapshot> {
    if slot.status.state != PreviewCameraState::Live
        || slot.starting.is_some()
        || slot.pending_stop_generation.is_some()
    {
        return None;
    }
    let active = slot.active.as_ref()?;
    let generation = (*slot.active_generation)?;
    let source_key = slot.source_key.clone()?;
    let camera_id = active.camera_id.clone();
    if source_key != SourceKey::camera(camera_id.clone()) {
        return None;
    }
    let device_unique_id = active.device_unique_id.clone();
    if slot.status.camera_id.as_ref() != Some(&camera_id)
        || slot.status.device_unique_id.as_ref() != Some(&device_unique_id)
    {
        return None;
    }
    let config = PreviewCameraRestartConfig {
        camera_id,
        device_unique_id,
        ffmpeg_path: active.ffmpeg_path.clone(),
        layout: active.layout.clone(),
        video: active.video.clone(),
        target_fps: slot.status.target_fps,
    };
    let mut start_key = camera_restart_start_key(&source_key, &config);
    // Preserve the session's immutable start geometry even if later layout
    // bookkeeping changed presentation-only fields.
    start_key.capture_target = active.capture_target;
    Some(PreviewCameraRestartSnapshot {
        source_key,
        generation,
        config_fingerprint: camera_config_fingerprint(&start_key, &config.layout),
        config,
    })
}

fn failed_camera_recovery_retry_from_slot<'a>(
    slot: &'a PreviewCameraRuntime,
    expected_source_key: &SourceKey,
    expected_generation: u64,
) -> Option<&'a PreviewCameraFailedRecoveryRetry> {
    let retry = slot.failed_recovery_retry.as_ref()?;
    if slot.status.state != PreviewCameraState::Failed
        || slot.active.is_some()
        || slot.active_generation.is_some()
        || slot.starting.is_some()
        || slot.pending_stop_generation.is_some()
        || slot.run_id.is_some()
        || slot.start_generation != expected_generation
        || retry.generation != expected_generation
        || &retry.source_key != expected_source_key
        || slot.source_key.as_ref() != Some(expected_source_key)
        || expected_source_key != &SourceKey::camera(retry.config.camera_id.clone())
        || slot.status.camera_id.as_ref() != Some(&retry.config.camera_id)
        || slot.status.device_unique_id.as_ref() != Some(&retry.config.device_unique_id)
        || slot.status.target_fps != retry.config.target_fps
        || retry.config_fingerprint
            != camera_restart_config_fingerprint(&retry.source_key, &retry.config)
    {
        return None;
    }
    Some(retry)
}

async fn begin_forced_camera_restart(
    state: &AppState,
    expected: &PreviewCameraRestartSnapshot,
    recovery_epoch: u64,
) -> Option<PreparedCameraStart> {
    let (prepared, starting) = {
        let camera = state.cameras.main();
        let mut slot = camera.lock().await;
        if state.process_shutdown_requested()
            || !state.capture_recovery_admission_is_current(recovery_epoch)
        {
            return None;
        }
        if camera_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return None;
        }

        let recovery = PreparedCameraRecoveryAdmission {
            epoch: recovery_epoch,
            previous_status: slot.status.clone(),
            previous_run_id: slot.run_id.clone(),
            previous_live_acked_at: slot.live_acked_at,
        };

        let config = expected.config.clone();
        let start_key = camera_restart_start_key(&expected.source_key, &config);
        {
            let mut registry = state.source_registry.lock().await;
            registry.acquire(expected.source_key.clone(), SourceConsumerReason::Preview);
            registry.set_status(expected.source_key.clone(), SourceLifecycleStatus::Starting);
        }
        slot.disconnected = None;
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let lease = PreviewCameraStartLease::new(&camera, start_key.clone(), slot.start_generation);
        slot.starting_transition_completion = Some(Arc::clone(&lease.transition_completion));
        slot.pending_stop_generation = None;
        slot.failed_recovery_retry = Some(PreviewCameraFailedRecoveryRetry {
            source_key: expected.source_key.clone(),
            generation: lease.generation,
            config_fingerprint: camera_config_fingerprint(&start_key, &config.layout),
            config: config.clone(),
        });
        let starting = PreviewCameraStatus {
            state: PreviewCameraState::Starting,
            camera_id: Some(config.camera_id.clone()),
            device_unique_id: Some(config.device_unique_id.clone()),
            target_fps: config.target_fps,
            width: None,
            height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            selected_format_width: None,
            selected_format_height: None,
            selected_format_min_fps: None,
            selected_format_max_fps: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(
                "Restarting native camera capture after verified degradation.".to_string(),
            ),
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        slot.status = starting.clone();
        slot.run_id = None;
        *slot.source_key = Some(expected.source_key.clone());
        slot.starting = Some(start_key);
        slot.starting_recovery_epoch = Some(recovery_epoch);
        slot.starting_layout_intent_id = None;

        let params = PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: Some(config.camera_id.clone()),
                microphone_id: None,
                test_pattern: false,
            },
            layout: config.layout,
            video: config.video,
            ffmpeg_path: Some(config.ffmpeg_path.clone()),
        };
        (
            PreparedCameraStart {
                camera_id: config.camera_id,
                device_unique_id: config.device_unique_id,
                ffmpeg_path: config.ffmpeg_path,
                target_fps: config.target_fps,
                source_key: expected.source_key.clone(),
                params,
                lease,
                layout_intent_id: None,
                recovery: Some(recovery),
            },
            starting,
        )
    };

    // No await is allowed after the lease becomes visible: the caller queues
    // its persistent supervisor immediately after this function returns.
    state.emit_event("preview.camera.status", starting);
    Some(prepared)
}

async fn begin_failed_camera_recovery_retry(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
    recovery_epoch: u64,
) -> Option<PreparedCameraStart> {
    let (prepared, starting) = {
        let camera = state.cameras.main();
        let mut slot = camera.lock().await;
        if state.process_shutdown_requested()
            || !state.capture_recovery_admission_is_current(recovery_epoch)
        {
            return None;
        }
        let config = failed_camera_recovery_retry_from_slot(
            &slot,
            expected_source_key,
            expected_generation,
        )?
        .config
        .clone();
        let recovery = PreparedCameraRecoveryAdmission {
            epoch: recovery_epoch,
            previous_status: slot.status.clone(),
            previous_run_id: slot.run_id.clone(),
            previous_live_acked_at: slot.live_acked_at,
        };
        let start_key = camera_restart_start_key(expected_source_key, &config);
        {
            let mut registry = state.source_registry.lock().await;
            registry.acquire(expected_source_key.clone(), SourceConsumerReason::Preview);
            registry.set_status(expected_source_key.clone(), SourceLifecycleStatus::Starting);
        }
        slot.disconnected = None;
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let lease = PreviewCameraStartLease::new(&camera, start_key.clone(), slot.start_generation);
        slot.starting_transition_completion = Some(Arc::clone(&lease.transition_completion));
        slot.pending_stop_generation = None;
        slot.failed_recovery_retry = Some(PreviewCameraFailedRecoveryRetry {
            source_key: expected_source_key.clone(),
            generation: lease.generation,
            config_fingerprint: camera_config_fingerprint(&start_key, &config.layout),
            config: config.clone(),
        });
        let starting = PreviewCameraStatus {
            state: PreviewCameraState::Starting,
            camera_id: Some(config.camera_id.clone()),
            device_unique_id: Some(config.device_unique_id.clone()),
            target_fps: config.target_fps,
            width: None,
            height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            selected_format_width: None,
            selected_format_height: None,
            selected_format_min_fps: None,
            selected_format_max_fps: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Retrying the failed native camera recovery generation.".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        slot.status = starting.clone();
        slot.run_id = None;
        *slot.source_key = Some(expected_source_key.clone());
        slot.starting = Some(start_key);
        slot.starting_recovery_epoch = Some(recovery_epoch);
        slot.starting_layout_intent_id = None;

        let params = PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: Some(config.camera_id.clone()),
                microphone_id: None,
                test_pattern: false,
            },
            layout: config.layout,
            video: config.video,
            ffmpeg_path: Some(config.ffmpeg_path.clone()),
        };
        (
            PreparedCameraStart {
                camera_id: config.camera_id,
                device_unique_id: config.device_unique_id,
                ffmpeg_path: config.ffmpeg_path,
                target_fps: config.target_fps,
                source_key: expected_source_key.clone(),
                params,
                lease,
                layout_intent_id: None,
                recovery: Some(recovery),
            },
            starting,
        )
    };

    state.emit_event("preview.camera.status", starting);
    Some(prepared)
}

pub async fn stop_preview_camera(state: &AppState) -> PreviewCameraStatus {
    let stop = begin_preview_camera_stop(state).await;
    finish_preview_camera_stop(stop).await
}

/// The status message when the renderer's stop is refused because a separate
/// source take still records the camera.
pub const CAMERA_STOP_REFUSED_BY_SOURCE_TAKE_MESSAGE: &str =
    "Camera kept running: the separate Camera file of the current take records it.";

/// `preview.camera.stop` from a client. The renderer stops the preview camera
/// whenever its own scene shows none (an app scene, screen-only), but a
/// record+stream take armed with Separate source recordings and a camera
/// composes that camera into its Camera file on every tick: the compositor's
/// completed-batch store promotes a tick only when every live member rendered
/// (`SourceIsoBatchStore::publish`), so a torn-down camera leaves the Combined
/// recording, the Screen file and the Clips ring on their first frame for the
/// whole take while the stream leg stays live (2026-11-03, smoke:smart-scenes
/// `hide`). Layout transactions own source retirement during a take
/// (`retire_unused_camera_after_grace` rechecks the take's demand); the
/// client's stop honours the same demand and is refused while the take needs
/// the camera. The status reports the refusal.
pub async fn stop_preview_camera_from_client(state: &AppState) -> PreviewCameraStatus {
    if source_take_records_camera(state).await {
        let mut status = preview_camera_status(state).await;
        status.message = Some(CAMERA_STOP_REFUSED_BY_SOURCE_TAKE_MESSAGE.to_string());
        return status;
    }
    stop_preview_camera(state).await
}

/// Plan 224 D6: the status message while the room holds the camera.
pub const CAMERA_LENT_TO_TALK_SHOW_MESSAGE: &str =
    "Camera lent to the talk show. It comes back when the room closes.";
/// Plan 224 D6: "Open the room" refused because a take still records the
/// camera (the ISO-take trap, 2026-11-03).
pub const CAMERA_LEND_REFUSED_BY_SOURCE_TAKE_MESSAGE: &str = "Camera kept running: the separate Camera file of the current take records it. Stop the take, then open the room.";
pub const CAMERA_RETURNED_FROM_TALK_SHOW_MESSAGE: &str = "Camera returned by the talk show.";

/// True while the talk show's room holds the camera.
pub async fn camera_lent_to_talk_show(state: &AppState) -> bool {
    state.cameras.lock_main().await.lent_to_talk_show
}

/// "Open the room" (plan 224 D6): stop the preview camera with reason
/// `talk-show` and refuse every start until `return_camera_from_talk_show`.
/// Refused while a separate-source take records the camera, like the
/// renderer's own stop: the Combined recording, the Screen file and the
/// Clips ring would freeze on their first frame.
pub async fn lend_camera_to_talk_show(state: &AppState) -> std::result::Result<(), String> {
    if source_take_records_camera(state).await {
        return Err(CAMERA_LEND_REFUSED_BY_SOURCE_TAKE_MESSAGE.to_string());
    }
    {
        let mut slot = state.cameras.lock_main().await;
        if slot.lent_to_talk_show {
            return Ok(());
        }
        slot.lent_to_talk_show = true;
    }
    // The room opens the device itself, so the ready list must not keep it.
    let camera = state.cameras.main();
    let stop = try_begin_preview_camera_stop_supervised(
        state,
        &camera,
        CameraStopForce::Device,
        None,
        None,
    )
    .await
    .expect("unconditional camera stop admission");
    let _ = finish_preview_camera_stop(stop).await;
    let status = {
        let mut slot = state.cameras.lock_main().await;
        slot.status.message = Some(CAMERA_LENT_TO_TALK_SHOW_MESSAGE.to_string());
        slot.status.clone()
    };
    state.emit_event("preview.camera.status", status);
    Ok(())
}

/// The room closed (plan 224 D6): the preview camera may run again. The
/// renderer restarts it for the scene that shows one; nothing starts here.
pub async fn return_camera_from_talk_show(state: &AppState) {
    let status = {
        let mut slot = state.cameras.lock_main().await;
        if !slot.lent_to_talk_show {
            return;
        }
        slot.lent_to_talk_show = false;
        slot.status.message = Some(CAMERA_RETURNED_FROM_TALK_SHOW_MESSAGE.to_string());
        slot.status.clone()
    };
    state.emit_event("preview.camera.status", status);
    state.cameras.wake();
}

/// True while the installed program scene names a camera that an armed
/// separate source take still records (the Camera member is active).
pub(crate) async fn source_take_records_camera(state: &AppState) -> bool {
    state
        .compositor
        .lock()
        .await
        .source_iso_capture_needs()
        .camera
}

pub(crate) async fn begin_preview_camera_stop(state: &AppState) -> PreviewCameraStop {
    try_begin_preview_camera_stop_supervised(
        state,
        &state.cameras.main(),
        CameraStopForce::No,
        None,
        None,
    )
    .await
    .expect("unconditional camera stop admission")
}

/// Cancel only the exact generation sampled while it was pending startup. The
/// identity CAS, Starting check, and desired-generation invalidation share the
/// preview-runtime lock, so neither a native Live callback nor a newer camera
/// start can be torn down by a stale layout-readiness sample.
pub(crate) async fn begin_preview_camera_stop_if_starting(
    state: &AppState,
    expected: &PreviewCameraStartingIdentity,
) -> Option<PreviewCameraStop> {
    try_begin_preview_camera_stop_supervised(
        state,
        &state.cameras.main(),
        CameraStopForce::No,
        Some(expected),
        None,
    )
    .await
}

fn camera_starting_identity_from_slot(
    slot: &PreviewCameraRuntime,
) -> Option<PreviewCameraStartingIdentity> {
    let starting = slot.starting.as_ref()?;
    (slot.status.state == PreviewCameraState::Starting && slot.pending_stop_generation.is_none())
        .then(|| PreviewCameraStartingIdentity {
            source_key: starting.source_key.clone(),
            generation: slot.start_generation,
            layout_intent_id: slot.starting_layout_intent_id,
        })
}

/// Return status and its pending-start identity from one runtime-lock sample.
/// Keeping these together prevents timeout code from pairing an old status
/// with a newer generation.
#[cfg(test)]
pub(crate) async fn preview_camera_status_and_starting_identity(
    state: &AppState,
) -> (PreviewCameraStatus, Option<PreviewCameraStartingIdentity>) {
    let slot = state.cameras.lock_main().await;
    (
        slot.status.clone(),
        camera_starting_identity_from_slot(&slot),
    )
}

#[cfg(test)]
impl PreviewCameraRuntime {
    /// Test seam: clear the publication key as stop admission does, while the
    /// caller keeps holding the runtime.
    pub(crate) fn take_source_key_for_test(&mut self) -> Option<SourceKey> {
        self.source_key.take()
    }

    pub(crate) fn restore_source_key_for_test(&mut self, key: Option<SourceKey>) {
        *self.source_key = key;
    }
}

/// Legacy test seam for proving physical exclusivity. Production callers must
/// not wait for this gate before registering intent: stop/start supersession is
/// admitted under the runtime lock and the persistent supervisor waits here.
#[cfg(test)]
pub(crate) async fn acquire_preview_camera_transition(
    state: &AppState,
) -> PreviewCameraTransitionGuard {
    let transition_gate = {
        let slot = state.cameras.lock_main().await;
        Arc::clone(&slot.transition_gate)
    };
    transition_gate.lock_owned().await
}

/// Release only an abandoned, already-live source generation. A replacement
/// owner can never be stopped by a late transaction cleanup.
pub(crate) async fn stop_abandoned_camera_generation(
    state: &AppState,
    expected: &(SourceKey, u64),
) -> Option<PreviewCameraStop> {
    try_begin_preview_camera_stop_supervised(
        state,
        &state.cameras.main(),
        CameraStopForce::No,
        None,
        Some(expected),
    )
    .await
}

/// What a stop may close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CameraStopForce {
    /// A camera in the ready list, or one another consumer uses, keeps running.
    No,
    /// The device itself is wanted (a talk-show room): the ready list does not
    /// keep it.
    Device,
    /// Nobody needs a camera beside the main one any more. One that has become
    /// the main camera by now stays open.
    Beside,
    /// The app is closing: everything stops.
    Shutdown,
}

async fn try_begin_preview_camera_stop_supervised(
    state: &AppState,
    camera: &PreviewCameraSlot,
    force: CameraStopForce,
    expected_starting: Option<&PreviewCameraStartingIdentity>,
    expected_active: Option<&(SourceKey, u64)>,
) -> Option<PreviewCameraStop> {
    let (status, generation, poll_task, explicit_mutation) = {
        // Same preview-runtime -> source-registry order as start admission.
        // No mutation precedes the registry await, and there is no suspension
        // between consumer release and desired-generation invalidation.
        let mut slot = camera.lock().await;
        if expected_active
            .is_some_and(|expected| source_identity_locked(&slot).as_ref() != Some(expected))
        {
            return None;
        }

        if let Some(expected) = expected_starting
            && camera_starting_identity_from_slot(&slot).as_ref() != Some(expected)
        {
            return None;
        }
        // Closing a camera that is not on air is no reason to call off the
        // recovery of the one that is (plan 279, rule 1).
        let is_main = state.cameras.is_main(camera);
        if is_main && force == CameraStopForce::Beside {
            return None;
        }
        let explicit_mutation = (force != CameraStopForce::Shutdown && is_main)
            .then(|| state.begin_capture_recovery_explicit_camera_mutation());
        let kept_ready = (force == CameraStopForce::No && is_main)
            .then(|| state.cameras.set_main_aside_if_ready(camera))
            .flatten();
        if let Some(emptied_main) = kept_ready {
            // The camera is in the ready list: it leaves the scene and keeps
            // running. The main entry starts empty, as after a real stop.
            if let Some(source_key) = slot.source_key.as_ref() {
                state
                    .source_registry
                    .lock()
                    .await
                    .release(source_key, &SourceConsumerReason::Preview);
            }
            slot.starting_layout_intent_id = None;
            slot.failed_recovery_retry = None;
            drop(slot);
            let status = emptied_main.lock().await.status.clone();
            record_camera_source_stats(state, &emptied_main, &status).await;
            emit_camera_status(state, &emptied_main, status.clone());
            if let Some(explicit_mutation) = explicit_mutation {
                finish_capture_recovery_explicit_camera_configuration_mutation(
                    state,
                    explicit_mutation,
                )
                .await;
            }
            return Some(PreviewCameraStop {
                status,
                completion: None,
            });
        }
        let keep_alive = if let Some(source_key) = slot.source_key.as_ref() {
            let snapshot = state
                .source_registry
                .lock()
                .await
                .release(source_key, &SourceConsumerReason::Preview);
            force != CameraStopForce::Shutdown
                && snapshot
                    .entries
                    .iter()
                    .find(|entry| &entry.key == source_key)
                    .is_some_and(|entry| {
                        entry
                            .consumers
                            .iter()
                            .any(|consumer| *consumer != SourceConsumerReason::Ready)
                    })
        } else {
            false
        };
        slot.failed_recovery_retry = None;
        if keep_alive {
            let mut status = slot.status.clone();
            status.updated_at = Utc::now().to_rfc3339();
            status.message =
                Some("Preview consumer released; camera source is still in use.".to_string());
            slot.status = status.clone();
            slot.starting = None;
            slot.starting_transition_completion = None;
            slot.starting_recovery_epoch = None;
            slot.starting_layout_intent_id = None;
            (status, None, None, explicit_mutation)
        } else {
            slot.disconnected = None;
            slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
            let generation = slot.start_generation;
            slot.pending_stop_generation = Some(generation);
            let status = idle_status(Some(
                "Stopping native camera preview; teardown remains exclusively owned.".to_string(),
            ));
            slot.status = status.clone();
            slot.run_id = None;
            *slot.source_key = None;
            slot.starting = None;
            slot.starting_transition_completion = None;
            slot.starting_recovery_epoch = None;
            slot.starting_layout_intent_id = None;
            let poll_task = slot.poll_task.take();
            (status, Some(generation), poll_task, explicit_mutation)
        }
    };

    if let Some(task) = poll_task {
        task.abort();
    }
    emit_camera_status(state, camera, status.clone());

    let completion = if let Some(generation) = generation {
        let source_transition_guard = state
            .cameras
            .is_main(camera)
            .then(|| state.source_transition_fence.begin());
        let supervisor_state = state.clone();
        let supervisor_camera = Arc::clone(camera);
        let admitted_status = status.clone();
        // Spawn is synchronous and immediately follows admission. Dropping the
        // returned wait handle never cancels this process-lifetime physical
        // owner, even when admission originated on a disposable compositor
        // runtime.
        Some(state.spawn_process_task(async move {
            let _source_transition_guard = source_transition_guard;
            let status = run_camera_stop_supervisor(
                supervisor_state.clone(),
                supervisor_camera,
                generation,
                admitted_status,
            )
            .await;
            if let Some(explicit_mutation) = explicit_mutation {
                finish_capture_recovery_explicit_camera_configuration_mutation(
                    &supervisor_state,
                    explicit_mutation,
                )
                .await;
            }
            status
        }))
    } else {
        if let Some(explicit_mutation) = explicit_mutation {
            finish_capture_recovery_explicit_camera_configuration_mutation(
                state,
                explicit_mutation,
            )
            .await;
        }
        None
    };
    Some(PreviewCameraStop { status, completion })
}

async fn run_camera_stop_supervisor(
    state: AppState,
    camera: PreviewCameraSlot,
    generation: u64,
    admitted_status: PreviewCameraStatus,
) -> PreviewCameraStatus {
    record_camera_source_stats(&state, &camera, &admitted_status).await;

    let transition_gate = {
        let slot = camera.lock().await;
        Arc::clone(&slot.transition_gate)
    };
    let _transition = transition_gate.lock().await;
    let (previous, active_generation) = {
        let mut slot = camera.lock().await;
        if slot.start_generation != generation || slot.pending_stop_generation != Some(generation) {
            return slot.status.clone();
        }
        let active_generation = slot.active_generation.take();
        slot.live_acked_at = None;
        slot.bandwidth_reason = None;
        slot.bandwidth_full_mode = None;
        slot.usb_full_revision = None;
        slot.macos_warmup_rung_offset = 0;
        slot.planned_rung_count = 0;
        (slot.active.take(), active_generation)
    };

    if let Some(mut previous) = previous {
        let _ = previous.stop_tx.send(());
        if let Some(join_handle) = previous.join_handle.take() {
            join_camera_capture_thread(join_handle, active_generation, "stop").await;
        }
    }

    let status = {
        let mut slot = camera.lock().await;
        if slot.start_generation != generation || slot.pending_stop_generation != Some(generation) {
            return slot.status.clone();
        }
        slot.pending_stop_generation = None;
        if slot.status == admitted_status {
            let status = idle_status(Some("Native camera preview stopped.".to_string()));
            slot.status = status.clone();
            status
        } else {
            // A later explicit selection error may have replaced the admitted
            // stopping copy while physical teardown was in flight. Preserve
            // that newer public status; only native ownership is finalized.
            slot.status.clone()
        }
    };
    record_camera_source_stats(&state, &camera, &status).await;
    emit_camera_status(&state, &camera, status.clone());
    #[cfg(target_os = "linux")]
    crate::linux_memory::give_back_soon(&state);
    status
}

pub(crate) async fn finish_preview_camera_stop(stop: PreviewCameraStop) -> PreviewCameraStatus {
    finish_preview_camera_stop_with_timeout(stop, CAMERA_STOP_RESPONSE_TIMEOUT).await
}

/// Graceful application shutdown must request native release and wait for the
/// supervised join, even if another logical consumer was still registered.
/// The wait remains bounded; on an unusually slow driver teardown the detached
/// supervisor retains the physical owner while the process shutdown continues.
pub(crate) async fn shutdown_preview_camera(state: &AppState) -> bool {
    shutdown_preview_camera_with_timeout(state, CAMERA_STOP_RESPONSE_TIMEOUT).await
}

async fn shutdown_preview_camera_with_timeout(state: &AppState, timeout: Duration) -> bool {
    let stops = state
        .cameras
        .entries()
        .into_iter()
        .map(|camera| async move {
            let mut stop = try_begin_preview_camera_stop_supervised(
                state,
                &camera,
                CameraStopForce::Shutdown,
                None,
                None,
            )
            .await
            .expect("unconditional camera shutdown admission");
            let Some(mut completion) = stop.completion.take() else {
                return true;
            };
            matches!(
                tokio::time::timeout(timeout, &mut completion).await,
                Ok(Ok(_))
            )
        });
    futures_util::future::join_all(stops)
        .await
        .into_iter()
        .all(|stopped| stopped)
}

async fn finish_preview_camera_stop_with_timeout(
    mut stop: PreviewCameraStop,
    response_timeout: Duration,
) -> PreviewCameraStatus {
    let Some(mut completion) = stop.completion.take() else {
        return stop.status;
    };
    match tokio::time::timeout(response_timeout, &mut completion).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            tracing::error!("Camera stop supervisor failed: {error}");
            stop.status
        }
        Err(_) => stop.status,
    }
}

// Disconnects retain the native owner and its frame store. Reconnect admission
// compares the saved generation under the same lock as ordinary start/stop.
pub(crate) async fn camera_connection_changed(
    state: &AppState,
    event: &crate::device_watch::CameraConnectionEvent,
) {
    state.camera_reservations.note_topology_or_ready_change();
    for camera in state.cameras.entries() {
        camera_entry_connection_changed(state, &camera, event).await;
    }
    state.cameras.wake();
}

async fn camera_entry_connection_changed(
    state: &AppState,
    camera: &PreviewCameraSlot,
    event: &crate::device_watch::CameraConnectionEvent,
) {
    let mut slot = camera.lock().await;
    if !camera_event_matches_slot(&slot, event)
        || slot.starting.is_some()
        || slot.pending_stop_generation.is_some()
        || state.process_shutdown_requested()
    {
        return;
    }
    if !event.connected {
        let Some(snapshot) = camera_restart_snapshot_from_slot(&slot) else {
            return;
        };
        let mutation = state
            .cameras
            .is_main(camera)
            .then(|| state.begin_capture_recovery_explicit_camera_mutation());
        slot.disconnected = Some(snapshot);
        slot.status.state = PreviewCameraState::Disconnected;
        slot.status.message = Some(format!("{} disconnected", camera_event_label(&slot, event)));
        slot.status.updated_at = Utc::now().to_rfc3339();
        let status = slot.status.clone();
        drop(slot);
        emit_camera_status(state, camera, status);
        if let Some(mutation) = mutation {
            finish_capture_recovery_explicit_camera_configuration_mutation(state, mutation).await;
        }
        return;
    }
    let Some((prepared, mutation)) = prepare_camera_reconnect(state, camera, &mut slot, event)
    else {
        return;
    };
    let status = slot.status.clone();
    drop(slot);
    emit_camera_status(state, camera, status);
    queue_registered_preview_camera(state.clone(), prepared, mutation);
}

/// The camera's name for a connection message. A Windows edge names only a
/// device interface, so the running camera's DirectShow name stands in.
fn camera_event_label(
    slot: &PreviewCameraRuntime,
    event: &crate::device_watch::CameraConnectionEvent,
) -> String {
    let dshow_name = if crate::device_watch::is_windows_device_interface(event) {
        slot.status
            .camera_id
            .as_deref()
            .and_then(parse_windows_dshow_camera_id)
    } else {
        None
    };
    dshow_name.unwrap_or_else(|| event.name.clone())
}

fn linux_by_id_camera_path(camera_id: Option<&str>) -> Option<String> {
    let path = crate::linux_v4l2_camera::parse_linux_v4l2_camera_id(camera_id?)?;
    path.contains("/by-id/").then_some(path)
}

fn camera_event_matches_slot(
    slot: &PreviewCameraRuntime,
    event: &crate::device_watch::CameraConnectionEvent,
) -> bool {
    if crate::device_watch::camera_event_matches(slot.status.device_unique_id.as_deref(), event) {
        return true;
    }
    // Plan 279 M1: on Linux a single webcam started under its `by-id` id pins
    // its running path to `by-path` so a later twin cannot hijack it. If that
    // single webcam is unplugged and moved to another USB port, the connect
    // edge carries the same `by-id` as `unique_id` with the new port's
    // `by-path` as `alternate_unique_id`. Once two cameras shared a `by-id` in
    // this run, neither is listed under it again (`shared_by_id`), so a moved
    // twin cannot match here: this camera stays missing (plan 279 M2b).
    event.connected
        && slot.status.state == PreviewCameraState::Disconnected
        && linux_by_id_camera_path(slot.status.camera_id.as_deref()).as_deref()
            == Some(event.unique_id.as_str())
}

fn reconnect_device_unique_id(
    previous_device_unique_id: String,
    camera_id: Option<&str>,
    event: &crate::device_watch::CameraConnectionEvent,
) -> String {
    if !event.connected
        || crate::device_watch::camera_event_matches(Some(&previous_device_unique_id), event)
    {
        return previous_device_unique_id;
    }
    if linux_by_id_camera_path(camera_id).as_deref() == Some(event.unique_id.as_str()) {
        if let Some(new_by_path) = event
            .alternate_unique_id
            .as_deref()
            .filter(|path| path.contains("/by-path/"))
        {
            return new_by_path.to_string();
        }
        #[cfg(target_os = "linux")]
        {
            return crate::linux_v4l2_camera::resolve_linux_v4l2_running_path(&event.unique_id)
                .unwrap_or(previous_device_unique_id);
        }
        #[cfg(not(target_os = "linux"))]
        {
            return event.unique_id.clone();
        }
    }
    previous_device_unique_id
}

fn prepare_camera_reconnect(
    state: &AppState,
    camera: &PreviewCameraSlot,
    slot: &mut PreviewCameraRuntime,
    event: &crate::device_watch::CameraConnectionEvent,
) -> Option<(
    PreparedCameraStart,
    Option<CaptureRecoveryExplicitCameraMutationLease>,
)> {
    if !event.connected || !camera_event_matches_slot(slot, event) {
        return None;
    }
    let label = camera_event_label(slot, event);
    let expected = slot.disconnected.take()?;
    if *slot.active_generation != Some(expected.generation)
        || slot.source_key.as_ref() != Some(&expected.source_key)
        || slot.status.state != PreviewCameraState::Disconnected
    {
        return None;
    }
    let is_main = state.cameras.is_main(camera);
    let mutation = is_main.then(|| state.begin_capture_recovery_explicit_camera_mutation());
    let mut config = expected.config;
    config.device_unique_id = reconnect_device_unique_id(
        config.device_unique_id,
        slot.status.camera_id.as_deref(),
        event,
    );
    let mut key = camera_restart_start_key(&expected.source_key, &config);
    key.capture_target = slot.active.as_ref().unwrap().capture_target;
    slot.disconnected = None;
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    let mut lease = PreviewCameraStartLease::new(camera, key.clone(), slot.start_generation);
    if !is_main {
        lease.consumer = SourceConsumerReason::Ready;
    }
    slot.starting_transition_completion = Some(Arc::clone(&lease.transition_completion));
    slot.status.state = PreviewCameraState::Starting;
    slot.status.device_unique_id = Some(config.device_unique_id.clone());
    slot.status.message = Some(format!("Reconnecting {label}"));
    slot.run_id = None;
    slot.starting = Some(key);
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = None;
    slot.failed_recovery_retry = None;
    let prepared = PreparedCameraStart {
        camera_id: config.camera_id.clone(),
        device_unique_id: config.device_unique_id,
        ffmpeg_path: config.ffmpeg_path.clone(),
        target_fps: config.target_fps,
        source_key: expected.source_key,
        params: PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                camera_id: Some(config.camera_id),
                screen_id: None,
                window_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            layout: config.layout,
            video: config.video,
            ffmpeg_path: Some(config.ffmpeg_path),
        },
        lease,
        layout_intent_id: None,
        recovery: None,
    };
    Some((prepared, mutation))
}

pub async fn preview_camera_status(state: &AppState) -> PreviewCameraStatus {
    state.cameras.lock_main().await.status.clone()
}

pub async fn preview_camera_frame_store_stats(state: &AppState) -> FrameStoreStats {
    let shared = {
        let slot = state.cameras.lock_main().await;
        let Some(active) = slot.active.as_ref() else {
            return FrameStoreStats::from_surface_backing(slot.surface_backing_tracker.snapshot());
        };
        Arc::clone(&active.shared)
    };

    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frame_store
        .stats()
}

pub async fn preview_camera_latest_frame_info(state: &AppState) -> Option<PreviewCameraFrameInfo> {
    let shared = {
        let slot = state.cameras.lock_main().await;
        Arc::clone(&slot.active.as_ref()?.shared)
    };
    let frame = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .newest_of_a_shown_camera()?;
    Some(PreviewCameraFrameInfo {
        sequence: frame.sequence,
        width: frame.width,
        height: frame.height,
        frame_age_ms: frame.captured_at.elapsed().as_millis() as u64,
    })
}

/// Plan 279 M8: holds the camera an entry runs back as the pool says.
pub(crate) async fn hold_camera(state: &AppState, camera: &PreviewCameraSlot) {
    let slot = camera.lock().await;
    let Some(active) = slot.active.as_ref() else {
        return;
    };
    let hold = state.cameras.hold_for(&active.camera_id);
    active
        .shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frame_store
        .set_hold(hold);
}

pub(crate) fn source_identity_locked(slot: &PreviewCameraRuntime) -> Option<(SourceKey, u64)> {
    slot.active.as_ref()?;
    Some((slot.source_key.clone()?, (*slot.active_generation)?))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn available_frame_source_locked(
    slot: &PreviewCameraRuntime,
) -> Option<PreviewCameraFrameSource> {
    (slot.status.state == PreviewCameraState::Live)
        .then(|| frame_source_locked(slot))
        .flatten()
}

pub(crate) fn frame_source_locked(slot: &PreviewCameraRuntime) -> Option<PreviewCameraFrameSource> {
    let active = slot.active.as_ref()?;
    let generation = (*slot.active_generation)?;
    Some(PreviewCameraFrameSource {
        shared: Arc::clone(&active.shared),
        layout: active.layout.clone(),
        // Admission can name replacement B while active A still owns this
        // store/generation. Frames retain A's immutable canonical identity;
        // a missing desired key still makes explicit stop admission keyless.
        source_key: slot
            .source_key
            .as_ref()
            .map(|_| SourceKey::camera(active.camera_id.clone())),
        target_fps: active.effective_fps,
        generation,
        publication_epoch: slot.publication_epoch.clone(),
        publication_epoch_at: slot.publication_epoch.current(),
    })
}

pub async fn preview_camera_frame_source(state: &AppState) -> Option<PreviewCameraFrameSource> {
    frame_source_locked(&*state.cameras.lock_main().await)
}

/// The frame source of the camera a scene names, on air or not. A camera the
/// pool does not hold reads as the main camera, whose key then does not match
/// the scene's, as before plan 279.
pub async fn camera_frame_source_showing(
    state: &AppState,
    camera_id: Option<&str>,
) -> Option<PreviewCameraFrameSource> {
    let camera = state.cameras.entry_showing(camera_id);
    let slot = camera.lock().await;
    frame_source_locked(&slot)
}

pub fn try_camera_frame_source_showing(
    state: &AppState,
    camera_id: Option<&str>,
) -> Result<Option<PreviewCameraFrameSource>, ()> {
    let camera = state.cameras.entry_showing(camera_id);
    let slot = camera.try_lock().map_err(|_| ())?;
    Ok(frame_source_locked(&slot))
}

/// Rolling camera cadence evidence read straight from the active capture
/// session (instant-record P3). The record start used to wipe this window and
/// then wait on the 250 ms diagnostics ticker to refill it; reading it directly
/// gives an instant verdict on a camera that has been delivering steadily.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraCadenceEvidence {
    pub sample_pts_gap_p95_ms: Option<f64>,
    pub callback_gap_p95_ms: Option<f64>,
    pub frame_age_ms: Option<u64>,
    pub source_fps: Option<f64>,
    pub gap_sample_count: usize,
}

pub async fn preview_camera_cadence_evidence(state: &AppState) -> Option<CameraCadenceEvidence> {
    let shared = {
        let slot = state.cameras.lock_main().await;
        slot.active
            .as_ref()
            .map(|active| Arc::clone(&active.shared))
    }?;
    let guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let timings = guard.capture_timings.snapshot();
    let frame_age_ms = guard
        .frame_store
        .latest()
        .map(|frame| frame.captured_at.elapsed().as_millis() as u64);
    Some(CameraCadenceEvidence {
        sample_pts_gap_p95_ms: timings.sample_pts_gap_p95_ms,
        callback_gap_p95_ms: timings.capture_gap_p95_ms,
        frame_age_ms,
        source_fps: guard.source_fps,
        gap_sample_count: guard.capture_timings.gap_sample_count(),
    })
}

pub async fn reset_preview_camera_capture_timings(state: &AppState) {
    let shared = {
        let slot = state.cameras.lock_main().await;
        slot.active
            .as_ref()
            .map(|active| Arc::clone(&active.shared))
    };
    if let Some(shared) = shared {
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.capture_timings.reset();
    }
}

pub async fn latest_preview_camera_png(
    state: &AppState,
    requested_max_width: Option<u32>,
) -> Option<Vec<u8>> {
    let (frame, layout) = {
        let slot = state.cameras.lock_main().await;
        let active = slot.active.as_ref()?;
        let shared = Arc::clone(&active.shared);
        let layout = active.layout.clone();
        drop(slot);
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (guard.newest()?, layout)
    };

    let max_width = preview_camera_png_max_width(requested_max_width);
    tokio::task::spawn_blocking(move || encode_preview_camera_png(frame, layout, max_width))
        .await
        .ok()
        .flatten()
}

/// Latest-wins BGRA/BMP transport used by the production Windows proof
/// surface. Unlike the debug PNG route this performs no compression and
/// preserves the capture frame sequence for duplicate suppression.
pub async fn latest_preview_camera_bmp(
    state: &AppState,
    requested_max_width: Option<u32>,
    cursor: Option<PreviewBmpCursor>,
    format: crate::preview_bmp::PreviewFrameFormat,
) -> Option<LatestPreviewBmpPoll> {
    let slot = state.cameras.lock_main().await;
    latest_camera_bmp(slot, requested_max_width, cursor, format).await
}

/// A small picture of one open camera, on air or only ready, for the Cameras
/// strip. Its background effect is already in it. `None` for a camera that is
/// not open: never another camera's picture.
pub async fn latest_camera_picture(
    state: &AppState,
    camera_id: &str,
    requested_max_width: Option<u32>,
    cursor: Option<PreviewBmpCursor>,
) -> Option<LatestPreviewBmpPoll> {
    let slot = state
        .cameras
        .entry_showing(Some(camera_id))
        .lock_owned()
        .await;
    // While a camera is replaced its entry still runs the one before it.
    let shown = &slot.active.as_ref()?.camera_id;
    if !state.cameras.same_camera(shown, camera_id) {
        return None;
    }
    let max_width = requested_max_width
        .unwrap_or(CAMERA_PICTURE_DEFAULT_WIDTH)
        .min(CAMERA_PICTURE_MAX_WIDTH);
    let format = crate::preview_bmp::PreviewFrameFormat::Bmp;
    latest_camera_bmp(slot, Some(max_width), cursor, format).await
}

async fn latest_camera_bmp(
    slot: tokio::sync::OwnedMutexGuard<PreviewCameraRuntime>,
    requested_max_width: Option<u32>,
    mut cursor: Option<PreviewBmpCursor>,
    format: crate::preview_bmp::PreviewFrameFormat,
) -> Option<LatestPreviewBmpPoll> {
    let (generation, frame, shared, raw_epoch) = {
        let active = slot.active.as_ref()?;
        let generation = slot.run_id.clone()?;
        let shared = Arc::clone(&active.shared);
        drop(slot);
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let frame = guard.newest()?;
        // The last guard's ground has the number of the frame it stands in for,
        // and the client may have that one: it is never "unchanged".
        let replaced =
            (guard.frame_store.latest()).is_some_and(|newest| newest.as_ptr() != frame.as_ptr());
        cursor = cursor.filter(|_| !replaced);
        let raw_epoch = guard.effect.raw_read_epoch();
        drop(guard);
        (generation, frame, shared, raw_epoch)
    };
    // Plan 257 S3: a frame the client already has answers 204 here, without a
    // blocking task, so a waiting request can look again every few ms.
    if crate::preview_bmp::cursor_names_frame(cursor.as_ref(), &generation, frame.sequence) {
        return Some(LatestPreviewBmpPoll::Unchanged {
            generation,
            sequence: frame.sequence,
        });
    }

    let captured_at = frame.captured_at;
    let max_width = preview_camera_png_max_width(requested_max_width);
    tokio::task::spawn_blocking(move || {
        let poll = camera_bmp_poll(&generation, &frame, cursor.as_ref(), max_width, format)?;
        // Plan 258 S5 (D2): a frame read while the stage was off is raw. If
        // an effect armed while it was being copied, arming replaced it in
        // the store, so this copy must never be served: the next poll reads
        // the cover. Checked after the copy, under the store's lock. The same
        // for one the last guard would replace by now.
        if guard::must_hide(&frame) {
            return None;
        }
        if let Some(epoch) = raw_epoch {
            let guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.effect.raw_read_epoch() != Some(epoch) {
                return None;
            }
        }
        Some(poll)
    })
    .await
    .ok()
    .flatten()
    .map(|poll| poll.captured_at(captured_at))
}

/// The BMP poll for one stored camera frame (`None` when it can't be read).
fn camera_bmp_poll(
    generation: &str,
    frame: &FrameHandle<PreviewCameraPixelFormat>,
    cursor: Option<&PreviewBmpCursor>,
    max_width: u32,
    format: crate::preview_bmp::PreviewFrameFormat,
) -> Option<LatestPreviewBmpPoll> {
    // Plan 258 S5: on macOS the store's frames are zero-copy pixel
    // buffers with no CPU bytes (the stage's processed buffers too), so
    // the Studio's "What viewers see" picture reads the buffer itself.
    // Only for a frame the caller has not seen: an unchanged poll copies
    // nothing.
    let unchanged = cursor
        .is_some_and(|cursor| cursor.generation == generation && frame.sequence <= cursor.sequence);
    let surface_bytes = if frame.bytes.is_empty() && !unchanged {
        camera_frame_surface_bgra(frame)
    } else {
        None
    };
    let bytes = surface_bytes.as_deref().unwrap_or(&frame.bytes);
    match format {
        crate::preview_bmp::PreviewFrameFormat::Bmp => encode_latest_bgra_bmp(
            cursor,
            generation.to_string(),
            frame.sequence,
            frame.width,
            frame.height,
            bytes,
            max_width,
        ),
        // Plan 257 S3: the Linux Preview's planar frames.
        crate::preview_bmp::PreviewFrameFormat::I420 => crate::preview_bmp::encode_latest_i420(
            cursor,
            generation.to_string(),
            frame.sequence,
            frame.width,
            frame.height,
            bytes,
            max_width,
        ),
    }
}

/// A zero-copy camera frame's BGRA, read from its retained pixel buffer
/// (locked read-only). `None` off macOS, for a frame without one, or for a
/// buffer that is not the frame's size in BGRA.
fn camera_frame_surface_bgra(frame: &FrameHandle<PreviewCameraPixelFormat>) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        let expected = frame.width as usize * frame.height as usize * 4;
        frame
            .source_pixel_buffer
            .as_ref()
            .and_then(|buffer| crate::camera_effect_metal::read_bgra(buffer.pixel_buffer()))
            .filter(|bytes| bytes.len() == expected)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = frame;
        None
    }
}

fn encode_preview_camera_png(
    frame: FrameHandle<PreviewCameraPixelFormat>,
    layout: LayoutSettings,
    max_width: u32,
) -> Option<Vec<u8>> {
    let expected_len = frame.width as usize * frame.height as usize * 4;
    if frame.bytes.len() < expected_len {
        return None;
    }
    let mut rgba = Vec::with_capacity(frame.bytes.len());
    for pixel in frame.bytes.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    if layout.camera_mirror {
        mirror_rgba_in_place(&mut rgba, frame.width as usize, frame.height as usize);
    }
    let (rgba, width, height) =
        downscale_rgba_for_preview(rgba, frame.width, frame.height, max_width);

    let mut png = Vec::new();
    let encoder = PngEncoder::new(&mut png);
    encoder
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

async fn refresh_camera_capability_diagnostics(state: &AppState, camera_id: Option<String>) {
    let (formats, error) = match camera_id.as_deref() {
        Some(camera_id) => match camera_capability_matrix_for_id(camera_id) {
            Ok(formats) => (
                formats
                    .into_iter()
                    .map(camera_capability_format_for_protocol)
                    .collect(),
                None,
            ),
            Err(error) => (Vec::new(), Some(error)),
        },
        None => (Vec::new(), None),
    };

    let mut diagnostics = state.diagnostics.lock().await;
    *diagnostics =
        apply_preview_camera_capability_stats(diagnostics.clone(), camera_id, formats, error);
}

fn camera_capability_format_for_protocol(format: CameraFormatSummary) -> CameraCapabilityFormat {
    CameraCapabilityFormat {
        width: format.width,
        height: format.height,
        min_fps: format.min_fps,
        max_fps: format.max_fps,
    }
}

fn preview_camera_png_max_width(requested_max_width: Option<u32>) -> u32 {
    requested_max_width
        .unwrap_or(PREVIEW_CAMERA_DEFAULT_PNG_WIDTH)
        .clamp(1, PREVIEW_CAMERA_MAX_PNG_WIDTH)
}

async fn set_camera_status(state: &AppState, status: PreviewCameraStatus) {
    {
        let mut slot = state.cameras.lock_main().await;
        slot.status = status.clone();
        slot.run_id = None;
        *slot.source_key = status.camera_id.clone().map(SourceKey::camera);
        slot.starting = None;
        slot.starting_transition_completion = None;
        slot.starting_recovery_epoch = None;
        slot.starting_layout_intent_id = None;
        slot.failed_recovery_retry = None;
        if slot.active.is_none() {
            *slot.active_generation = None;
        }
    }
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_camera_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.camera.status", status);
}

#[cfg(test)]
async fn stop_current_camera_for_restart(state: &AppState) {
    let _ = stop_current_camera_for_restart_if_admitted(state, None, None).await;
}

async fn stop_current_camera_for_restart_if_admitted(
    state: &AppState,
    lease: Option<&PreviewCameraStartLease>,
    recovery_epoch: Option<u64>,
) -> bool {
    let camera = lease.map_or_else(|| state.cameras.main(), |lease| Arc::clone(&lease.camera));
    let (previous, poll_task, generation) = {
        let mut slot = camera.lock().await;
        if !camera_start_admission_is_current_locked(state, &slot, lease, recovery_epoch) {
            return false;
        }
        let generation = *slot.active_generation;
        slot.run_id = None;
        *slot.active_generation = None;
        slot.live_acked_at = None;
        (slot.active.take(), slot.poll_task.take(), generation)
    };

    if let Some(task) = poll_task {
        task.abort();
    }

    if let Some(mut previous) = previous {
        let _ = previous.stop_tx.send(());
        if let Some(join_handle) = previous.join_handle.take() {
            join_camera_capture_thread(join_handle, generation, "restart").await;
        }
        #[cfg(target_os = "linux")]
        crate::linux_memory::give_back_soon(state);
    }
    true
}

async fn join_camera_capture_thread(
    join_handle: thread::JoinHandle<()>,
    generation: Option<u64>,
    reason: &'static str,
) {
    let started_at = Instant::now();
    // AVCaptureSession::stopRunning is synchronous and exposes no independent
    // cancellation handle. A Tokio timeout would only abandon this join while
    // the native session kept the device; starting its replacement then would
    // overlap exclusive capture sessions. Preserve the no-overlap invariant and
    // make any over-target Apple stop explicit in diagnostics instead.
    let _ = tokio::task::spawn_blocking(move || join_handle.join()).await;
    let elapsed_ms = started_at.elapsed().as_millis() as u64;
    if elapsed_ms > 2_000 {
        tracing::warn!(
            "[capture-generation] source=camera generation={} reason={} stop_join_ms={} target_ms=2000 bounded=false",
            generation.unwrap_or_default(),
            reason,
            elapsed_ms,
        );
    } else {
        tracing::info!(
            "[capture-generation] source=camera generation={} reason={} stop_join_ms={}",
            generation.unwrap_or_default(),
            reason,
            elapsed_ms,
        );
    }
}

async fn begin_camera_start(
    state: &AppState,
    start_key: PreviewCameraStartKey,
    layout: &LayoutSettings,
    status: PreviewCameraStatus,
    layout_intent_id: Option<u64>,
) -> PreviewCameraStartRegistration {
    // Lock-order invariant for atomic admission: a preview runtime may acquire
    // the source registry, but code holding the source registry must never wait
    // for a preview runtime. Cancellation while this function waits for the
    // registry therefore happens before any observable admission mutation.
    // The camera may already be open beside the main one (plan 279 M2b): then
    // its own entry becomes the main one. Nothing moves until the start is
    // admitted below.
    let (camera, mut slot) = state.cameras.lock_for_start(&start_key.source_key).await;
    if state.process_shutdown_requested() {
        return PreviewCameraStartRegistration::RejectedShutdown(
            camera_start_rejected_for_shutdown(slot.status.clone()),
        );
    }
    {
        let _layout_admission = state.lock_layout_source_admission();
        if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
            return PreviewCameraStartRegistration::RejectedSuperseded(slot.status.clone());
        }
        if slot.starting.as_ref() == Some(&start_key) && slot.starting_recovery_epoch.is_none() {
            let transition_completion = Arc::clone(
                slot.starting_transition_completion
                    .as_ref()
                    .expect("Starting camera generation must retain its transition completion"),
            );
            let admitted_starting_identity =
                match (slot.starting_layout_intent_id, layout_intent_id) {
                    // A newer layout joining an older layout-owned generation becomes
                    // its sole timeout owner. The stale intent's token stops matching.
                    (Some(current_owner), Some(intent_id)) if intent_id >= current_owner => {
                        slot.starting_layout_intent_id = Some(intent_id);
                        Some(PreviewCameraStartingIdentity {
                            source_key: start_key.source_key.clone(),
                            generation: slot.start_generation,
                            layout_intent_id: Some(intent_id),
                        })
                    }
                    // A superseded layout task can reach admission after the winning
                    // task because both transition supervisors are detached. Never
                    // transfer authority backward to that stale intent.
                    (Some(_), Some(_)) => None,
                    // A public camera command takes durable ownership from any layout
                    // warm-up. No layout timeout may cancel it afterward.
                    (Some(_), None) => {
                        slot.starting_layout_intent_id = None;
                        None
                    }
                    // A layout may observe a matching public-owned warm-up, but it
                    // does not acquire cancellation authority over that command.
                    (None, Some(_)) | (None, None) => None,
                };
            state.cameras.make_main(&camera, &start_key, layout);
            return PreviewCameraStartRegistration::JoinExisting {
                admitted_starting_identity,
                transition_completion,
            };
        }
    }
    let can_reuse = slot.pending_stop_generation.is_none()
        && slot.starting.is_none()
        && slot.status.state == PreviewCameraState::Live
        && slot.source_key.as_ref() == Some(&start_key.source_key)
        && !camera_slot_is_frameless_zombie(&slot)
        && slot.active.as_ref().is_some_and(|active| {
            active.ffmpeg_path == start_key.ffmpeg_path
                && active.video == start_key.video
                && slot.status.target_fps == start_key.target_fps
                && active.capture_target == start_key.capture_target
        });
    if can_reuse {
        // Reacquiring the preview consumer and committing reuse happen under
        // the same fast admission authority. A concurrent stop/new start
        // cannot invalidate the active generation between the check and the
        // Live result returned to this caller.
        let mut registry = state.source_registry.lock().await;
        let _layout_admission = state.lock_layout_source_admission();
        if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
            return PreviewCameraStartRegistration::RejectedSuperseded(slot.status.clone());
        }
        registry.acquire(start_key.source_key.clone(), SourceConsumerReason::Preview);
        registry.set_status(start_key.source_key.clone(), SourceLifecycleStatus::Live);
        state.cameras.make_main(&camera, &start_key, layout);
        if let Some(active) = slot.active.as_mut() {
            active.layout = layout.clone();
            let camera_id = &start_key.source_key.id;
            apply_camera_background_to_shared(state, camera_id, &active.shared, layout);
        }
        let mut reused = slot.status.clone();
        reused.updated_at = Utc::now().to_rfc3339();
        reused.message = Some("Native camera preview source reused.".to_string());
        slot.status = reused.clone();
        log_camera_generation(
            slot.active_generation.unwrap_or(slot.start_generation),
            "reuse",
            &start_key,
            layout,
        );
        drop(slot);
        emit_camera_status(state, &camera, reused.clone());
        return PreviewCameraStartRegistration::Reused(reused);
    }
    let previous_source_key = slot.source_key.clone();
    let mut registry = state.source_registry.lock().await;
    let _layout_admission = state.lock_layout_source_admission();
    if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
        return PreviewCameraStartRegistration::RejectedSuperseded(slot.status.clone());
    }
    if let Some(previous_source_key) = previous_source_key.as_ref()
        && previous_source_key != &start_key.source_key
    {
        registry.release(previous_source_key, &SourceConsumerReason::Preview);
    }
    registry.acquire(start_key.source_key.clone(), SourceConsumerReason::Preview);
    registry.set_status(
        start_key.source_key.clone(),
        SourceLifecycleStatus::Starting,
    );
    state.cameras.make_main(&camera, &start_key, layout);
    slot.failed_recovery_retry = None;
    slot.disconnected = None;
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    slot.pending_stop_generation = None;
    let lease = PreviewCameraStartLease::new(&camera, start_key.clone(), slot.start_generation);
    slot.starting_transition_completion = Some(Arc::clone(&lease.transition_completion));
    slot.status = status.clone();
    slot.run_id = None;
    *slot.source_key = Some(start_key.source_key.clone());
    slot.starting = Some(start_key);
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = layout_intent_id;
    drop(registry);
    drop(_layout_admission);
    drop(slot);
    // Emission is synchronous, so registration is followed by an immediate
    // return to the caller, which queues the persistent supervisor without a
    // cancellation point.
    emit_camera_status(state, &camera, status);
    PreviewCameraStartRegistration::Started { lease }
}

async fn camera_start_lease_is_current(lease: &PreviewCameraStartLease) -> bool {
    let slot = lease.camera.lock().await;
    slot.start_generation == lease.generation
        && slot.pending_stop_generation.is_none()
        && slot.starting.as_ref() == Some(&lease.key)
}

async fn publish_camera_start_admission(state: &AppState, prepared: &PreparedCameraStart) {
    if !camera_start_lease_is_current(&prepared.lease).await {
        return;
    }
    let status = {
        let slot = prepared.lease.camera.lock().await;
        if slot.start_generation != prepared.lease.generation
            || slot.starting.as_ref() != Some(&prepared.lease.key)
        {
            return;
        }
        slot.status.clone()
    };
    record_camera_source_stats(state, &prepared.lease.camera, &status).await;
}

async fn delayed_camera_transition_status(
    state: &AppState,
    lease: &PreviewCameraStartLease,
) -> PreviewCameraStatus {
    let status = {
        let mut slot = lease.camera.lock().await;
        if slot.start_generation == lease.generation && slot.starting.as_ref() == Some(&lease.key) {
            slot.status.updated_at = Utc::now().to_rfc3339();
            slot.status.message = Some(
                "Camera is still starting; its status updates when the native session goes live or fails, without overlapping capture."
                    .to_string(),
            );
        }
        slot.status.clone()
    };
    emit_camera_status(state, &lease.camera, status.clone());
    status
}

fn claim_camera_start(slot: &mut PreviewCameraRuntime, lease: &PreviewCameraStartLease) -> bool {
    if slot.start_generation != lease.generation
        || slot.pending_stop_generation.is_some()
        || slot.starting.as_ref() != Some(&lease.key)
    {
        return false;
    }
    slot.starting = None;
    slot.starting_transition_completion = None;
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = None;
    true
}

async fn wait_for_camera_start(
    state: &AppState,
    start_key: &PreviewCameraStartKey,
) -> PreviewCameraStatus {
    // A join replies inside the same command budget as the owning start.
    let timeout = CAMERA_COMMAND_TRANSITION_TIMEOUT;
    let started_at = Instant::now();
    let camera = state.cameras.entry_showing(Some(&start_key.source_key.id));
    loop {
        let (still_starting, status) = {
            let slot = camera.lock().await;
            (
                slot.starting.as_ref() == Some(start_key)
                    && matches!(slot.status.state, PreviewCameraState::Starting),
                slot.status.clone(),
            )
        };
        if !still_starting || started_at.elapsed() >= timeout {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn set_camera_status_for_start(
    state: &AppState,
    lease: &PreviewCameraStartLease,
    recovery_epoch: Option<u64>,
    status: PreviewCameraStatus,
) -> bool {
    let source_key = status.camera_id.clone().map(SourceKey::camera);
    {
        let mut slot = lease.camera.lock().await;
        if !claim_camera_start_if_admitted(state, &mut slot, lease, recovery_epoch) {
            return false;
        }
        slot.status = status.clone();
        slot.run_id = None;
        *slot.source_key = source_key;
        if status.state != PreviewCameraState::Failed {
            slot.failed_recovery_retry = None;
        }
        if slot.active.is_none() {
            *slot.active_generation = None;
        }
    }
    record_camera_source_stats(state, &lease.camera, &status).await;
    emit_camera_status(state, &lease.camera, status);
    true
}

#[cfg(test)]
async fn current_camera_source_key(state: &AppState) -> Option<SourceKey> {
    state.cameras.lock_main().await.source_key.clone()
}

async fn acquire_preview_camera_source(
    state: &AppState,
    lease: &PreviewCameraStartLease,
    source_key: SourceKey,
    status: SourceLifecycleStatus,
) {
    let mut registry = state.source_registry.lock().await;
    registry.acquire(source_key.clone(), lease.consumer.clone());
    registry.set_status(source_key, status);
}

#[cfg(test)]
async fn release_current_preview_camera_source(state: &AppState) -> bool {
    let Some(source_key) = current_camera_source_key(state).await else {
        return false;
    };
    release_preview_camera_source(state, &source_key).await
}

#[cfg(test)]
async fn release_preview_camera_source(state: &AppState, source_key: &SourceKey) -> bool {
    let snapshot = state
        .source_registry
        .lock()
        .await
        .release(source_key, &SourceConsumerReason::Preview);
    snapshot
        .entries
        .iter()
        .find(|entry| &entry.key == source_key)
        .is_some_and(|entry| !entry.consumers.is_empty())
}

/// How long a Live-acked session may stay frameless before reuse treats it as
/// dead. This MUST exceed the camera's layout warm-start budget
/// (`live_layout::WARM_CAMERA_START_TIMEOUT`): a readiness bail deliberately
/// leaves the still-warming session in place, and the next switch attempt has
/// to JOIN that warm-up — tearing it down restarts the device clock from zero,
/// so a camera whose first frame is slower than the grace could never come
/// back (0.9.51 Cam Link retry-storm regression). Only a session frameless
/// longer than any legitimate warm-up is treated as dead.
pub(crate) const CAMERA_FIRST_FRAME_REUSE_GRACE: Duration = Duration::from_secs(20);

/// True when the current camera session acked Live, has never produced any
/// frame evidence (no captured-frame count, nothing in the frame store), and
/// has been in that state longer than the first-frame grace.
#[cfg(test)]
async fn camera_live_session_is_frameless_zombie(state: &AppState) -> bool {
    let slot = state.cameras.lock_main().await;
    camera_slot_is_frameless_zombie(&slot)
}

fn camera_slot_is_frameless_zombie(slot: &PreviewCameraRuntime) -> bool {
    if slot.status.state != PreviewCameraState::Live {
        return false;
    }
    let has_frame_evidence = slot.status.frames_captured > 0
        || slot.status.sequence.is_some()
        || slot.active.as_ref().is_some_and(|active| {
            // WouldBlock means the capture thread holds the frame lock right
            // now — that is evidence of life, not a zombie.
            match active.shared.try_lock() {
                Ok(shared) => shared.frame_store.latest().is_some(),
                Err(TryLockError::WouldBlock) => true,
                Err(TryLockError::Poisoned(poisoned)) => {
                    poisoned.into_inner().frame_store.latest().is_some()
                }
            }
        });
    if has_frame_evidence {
        return false;
    }
    slot.live_acked_at
        .is_none_or(|acked| acked.elapsed() >= CAMERA_FIRST_FRAME_REUSE_GRACE)
}

/// Plan 216 D2: mark the status of a Live session that has sent no frame
/// past the grace, by the same rule reuse and capture recovery use, so the
/// streamer is told which camera sends no video. The metrics poll calls this
/// every tick; any frame evidence clears it.
fn refresh_camera_no_video(slot: &mut PreviewCameraRuntime) {
    slot.status.no_video = camera_slot_is_frameless_zombie(slot).then_some(true);
}

/// Test-only: install a healthy Live camera slot whose capture target was
/// derived from `layout`, so cross-module tests (live_layout's geometry
/// resync) can arm a staleness scenario without reaching into private slot
/// fields.
#[cfg(test)]
pub(crate) async fn test_install_live_camera_for_layout(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
) {
    test_install_live_camera_slot_for_layout(state, camera_id, layout, video, true).await;
}

/// Test-only: a camera that acked Live and never delivered a frame, past the
/// reuse grace (the streamer's MacBook camera in plan 216). Zero frames and
/// sequence, an empty frame store, and a `live_acked_at` old enough that
/// `camera_live_session_is_frameless_zombie` says so.
#[cfg(test)]
pub(crate) async fn test_install_frameless_live_camera_for_layout(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
) {
    test_install_live_camera_slot_for_layout(state, camera_id, layout, video, false).await;
}

#[cfg(test)]
async fn test_install_live_camera_slot_for_layout(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
    fresh_frame: bool,
) {
    let (stop_tx, _stop_rx) = std_mpsc::channel();
    let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
    if fresh_frame {
        shared.lock().unwrap().frame_store.publish(
            42,
            video.width,
            video.height,
            PreviewCameraPixelFormat::Bgra8,
            Instant::now(),
            vec![0; video.width as usize * video.height as usize * 4],
        );
    }
    let mut slot = state.cameras.lock_main().await;
    *slot.source_key = Some(SourceKey::camera(camera_id.to_string()));
    slot.status.state = PreviewCameraState::Live;
    slot.status.camera_id = Some(camera_id.to_string());
    slot.status.device_unique_id = Some(camera_id.to_string());
    slot.status.target_fps = video.fps;
    slot.status.width = Some(video.width);
    slot.status.height = Some(video.height);
    slot.status.requested_width = Some(video.width);
    slot.status.requested_height = Some(video.height);
    slot.status.actual_width = Some(video.width);
    slot.status.actual_height = Some(video.height);
    slot.status.frames_captured = if fresh_frame { 42 } else { 0 };
    slot.status.sequence = fresh_frame.then_some(42);
    slot.disconnected = None;
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    *slot.active_generation = Some(slot.start_generation);
    slot.live_acked_at = Some(if fresh_frame {
        Instant::now()
    } else {
        Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_secs(1)
    });
    *slot.active = Some(NativeCameraPreviewThread {
        stop_tx,
        join_handle: None,
        shared,
        camera_id: camera_id.to_string(),
        device_unique_id: camera_id.to_string(),
        ffmpeg_path: "ffmpeg".to_string(),
        layout: layout.clone(),
        video: video.clone(),
        effective_fps: video.fps,
        configured_output: (video.width, video.height),
        capture_target: camera_capture_target_dimensions(layout, video),
    });
}

/// Admit through the real start boundary without opening a native device.
/// The caller retains the transition gate and must stop the admitted runtime;
/// this seam isolates desired-key registration from active-producer retirement.
#[cfg(test)]
pub(crate) async fn test_admit_camera_start_for_layout(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
) -> Option<u64> {
    let source_key = SourceKey::camera(camera_id);
    let mut status = idle_status(Some("Controlled camera start admission.".into()));
    status.state = PreviewCameraState::Starting;
    status.camera_id = Some(camera_id.into());
    status.device_unique_id = Some(camera_id.into());
    status.target_fps = video.fps.clamp(1, 120);
    let key = PreviewCameraStartKey {
        source_key,
        ffmpeg_path: "ffmpeg".into(),
        video: video.clone(),
        target_fps: status.target_fps,
        capture_target: camera_capture_target_dimensions(layout, video),
    };
    match begin_camera_start(state, key, layout, status, None).await {
        PreviewCameraStartRegistration::Started { lease } => Some(lease.generation),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) async fn test_publish_camera_pixels(
    state: &AppState,
    sequence: u64,
    pixel: [u8; 4],
    captured_at: Instant,
) -> [u64; 4] {
    let began = Instant::now();
    let (width, height, shared, fixture_camera) = {
        let slot = state.cameras.lock_main().await;
        let Some(active) = slot.active.as_ref() else {
            return [0; 4];
        };
        let video = &active.video;
        (
            video.width,
            video.height,
            Arc::clone(&active.shared),
            active.camera_id == "camera:iso-runtime",
        )
    };
    let admitted = Instant::now();
    // The frame's buffer comes from the store's recycled ones and is filled
    // outside the lock, as the native callback does. A fresh 8.3 MB
    // allocation every 10 ms once stalled this fixture 66 ms on a busy Mac,
    // which read as an A/V miss in the separate-source runtime (S2.5).
    let mut bytes = shared
        .lock()
        .unwrap()
        .frame_store
        .checkout_overwrite_buffer((width * height) as usize * pixel.len());
    crate::frame_store::fill_with_pixel(&mut bytes, &pixel);
    // Native callbacks own this generation's shared store and never retain
    // the admission authority while publishing. A replaced generation may
    // finish its callback, but cannot publish into the replacement's store.
    let allocated = Instant::now();
    let mut shared = shared.lock().unwrap();
    let locked = Instant::now();
    if fixture_camera {
        shared.capture_timings.record_callback_at(captured_at);
        shared
            .capture_timings
            .record_sample_pts(Some(sequence as f64 / 100.0));
        shared.source_fps = Some(100.0);
    }
    shared.frame_store.publish(
        sequence,
        width,
        height,
        PreviewCameraPixelFormat::Bgra8,
        captured_at,
        bytes,
    );
    let published = Instant::now();
    [
        admitted.duration_since(began).as_micros() as u64,
        allocated.duration_since(admitted).as_micros() as u64,
        locked.duration_since(allocated).as_micros() as u64,
        published.duration_since(locked).as_micros() as u64,
    ]
}

/// Test-only: register a fully identified Starting generation without touching
/// a physical camera. Cross-module race tests use the returned identity to
/// exercise the same generation-and-key CAS as production timeout cleanup.
#[cfg(test)]
pub(crate) async fn test_install_starting_camera_generation(
    state: &AppState,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
    layout_intent_id: Option<u64>,
) -> PreviewCameraStartingIdentity {
    let source_key = SourceKey::camera(camera_id.to_string());
    let start_key = PreviewCameraStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: "ffmpeg".to_string(),
        video: video.clone(),
        target_fps: video.fps,
        capture_target: camera_capture_target_dimensions(layout, video),
    };
    let mut slot = state.cameras.lock_main().await;
    slot.disconnected = None;
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    slot.pending_stop_generation = None;
    *slot.active_generation = None;
    *slot.source_key = Some(source_key.clone());
    slot.starting = Some(start_key);
    slot.starting_recovery_epoch = None;
    slot.starting_layout_intent_id = layout_intent_id;
    slot.status.state = PreviewCameraState::Starting;
    slot.status.camera_id = Some(camera_id.to_string());
    slot.status.device_unique_id = Some(camera_id.to_string());
    slot.status.target_fps = video.fps;
    slot.status.frames_captured = 0;
    slot.status.sequence = None;
    *slot.active = None;
    PreviewCameraStartingIdentity {
        source_key,
        generation: slot.start_generation,
        layout_intent_id,
    }
}

/// Test-only: publish Live for the exact Starting generation without advancing
/// its identity. This models the native callback racing timeout cancellation.
#[cfg(test)]
pub(crate) async fn test_publish_starting_camera_live(
    state: &AppState,
    expected: &PreviewCameraStartingIdentity,
    camera_id: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
) {
    let (stop_tx, _stop_rx) = std_mpsc::channel();
    let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
    shared.lock().unwrap().frame_store.publish(
        42,
        video.width,
        video.height,
        PreviewCameraPixelFormat::Bgra8,
        Instant::now(),
        vec![0; video.width as usize * video.height as usize * 4],
    );
    let mut slot = state.cameras.lock_main().await;
    assert_eq!(
        camera_starting_identity_from_slot(&slot).as_ref(),
        Some(expected),
        "test callback must publish the sampled generation"
    );
    slot.status.state = PreviewCameraState::Live;
    slot.status.camera_id = Some(camera_id.to_string());
    slot.status.device_unique_id = Some(camera_id.to_string());
    slot.status.target_fps = video.fps;
    slot.status.width = Some(video.width);
    slot.status.height = Some(video.height);
    slot.status.actual_width = Some(video.width);
    slot.status.actual_height = Some(video.height);
    slot.status.frames_captured = 42;
    slot.status.sequence = Some(42);
    *slot.active_generation = Some(expected.generation);
    slot.starting = None;
    slot.starting_transition_completion = None;
    slot.starting_layout_intent_id = None;
    slot.live_acked_at = Some(Instant::now());
    *slot.active = Some(NativeCameraPreviewThread {
        stop_tx,
        join_handle: None,
        shared,
        camera_id: camera_id.to_string(),
        device_unique_id: camera_id.to_string(),
        ffmpeg_path: "ffmpeg".to_string(),
        layout: layout.clone(),
        video: video.clone(),
        effective_fps: video.fps,
        configured_output: (video.width, video.height),
        capture_target: camera_capture_target_dimensions(layout, video),
    });
}

/// Test-only: replace a Live camera session with a same-key, new-generation
/// owner and a deterministic frame. Cross-module compositor tests use this to
/// prove held-frame/fetch state is reset on generation identity, not source key.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) async fn test_advance_live_camera_generation(state: &AppState, sequence: u64) -> u64 {
    let mut slot = state.cameras.lock_main().await;
    let active = slot.active.as_ref().expect("test live camera");
    let camera_id = active.camera_id.clone();
    let device_unique_id = active.device_unique_id.clone();
    let ffmpeg_path = active.ffmpeg_path.clone();
    let layout = active.layout.clone();
    let video = active.video.clone();
    let effective_fps = active.effective_fps;
    let configured_output = active.configured_output;
    let capture_target = active.capture_target;
    let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
    shared.lock().unwrap().frame_store.publish(
        sequence,
        configured_output.0,
        configured_output.1,
        PreviewCameraPixelFormat::Bgra8,
        Instant::now(),
        vec![0; configured_output.0 as usize * configured_output.1 as usize * 4],
    );
    let (stop_tx, _stop_rx) = std_mpsc::channel();
    slot.disconnected = None;
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    let generation = slot.start_generation;
    *slot.active_generation = Some(generation);
    slot.failed_recovery_retry = None;
    slot.status.state = PreviewCameraState::Live;
    slot.status.frames_captured = sequence;
    slot.status.sequence = Some(sequence);
    slot.status.actual_width = Some(configured_output.0);
    slot.status.actual_height = Some(configured_output.1);
    *slot.active = Some(NativeCameraPreviewThread {
        stop_tx,
        join_handle: None,
        shared,
        camera_id,
        device_unique_id,
        ffmpeg_path,
        layout,
        video,
        effective_fps,
        configured_output,
        capture_target,
    });
    generation
}

/// True when the live camera session's configured capture box no longer
/// matches what `layout`/`video` require. A hot preset switch (inset overlay
/// <-> full canvas) keeps the session alive while its AVFoundation output
/// stays sized for the old scene; only a restart re-derives the geometry.
pub(crate) async fn camera_capture_geometry_is_stale(
    state: &AppState,
    layout: &LayoutSettings,
    video: &VideoSettings,
) -> bool {
    let slot = state.cameras.lock_main().await;
    if slot.status.state != PreviewCameraState::Live {
        return false;
    }
    slot.active.as_ref().is_some_and(|active| {
        active.capture_target != camera_capture_target_dimensions(layout, video)
    })
}

#[cfg(test)]
async fn reuse_current_camera_source(
    state: &AppState,
    source_key: &SourceKey,
    ffmpeg_path: &str,
    layout: &LayoutSettings,
    video: &VideoSettings,
    target_fps: u32,
) -> Option<PreviewCameraStatus> {
    let mut slot = state.cameras.lock_main().await;
    if slot.source_key.as_ref() != Some(source_key)
        || slot.starting.is_some()
        || slot.pending_stop_generation.is_some()
        || camera_slot_is_frameless_zombie(&slot)
    {
        return None;
    }
    let can_reuse = slot.active.as_ref().is_some_and(|active| {
        active.ffmpeg_path == ffmpeg_path
            && active.video == *video
            && slot.status.target_fps == target_fps
            // AVFoundation output geometry is fixed at session start; a layout
            // whose capture box differs (inset overlay vs full canvas) must
            // restart the session, not adopt frames sized for the old scene.
            && active.capture_target == camera_capture_target_dimensions(layout, video)
    });
    if !can_reuse {
        return None;
    }

    if let Some(active) = slot.active.as_mut() {
        active.layout = layout.clone();
        apply_camera_background_to_shared(state, &source_key.id, &active.shared, layout);
    }
    let mut status = slot.status.clone();
    status.updated_at = Utc::now().to_rfc3339();
    status.message = Some("Native camera preview source reused.".to_string());
    slot.status = status.clone();
    let start_key = PreviewCameraStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: ffmpeg_path.to_string(),
        video: video.clone(),
        target_fps,
        capture_target: camera_capture_target_dimensions(layout, video),
    };
    log_camera_generation(
        slot.active_generation.unwrap_or(slot.start_generation),
        "reuse",
        &start_key,
        layout,
    );
    Some(status)
}

fn apply_polled_camera_metrics(status: &mut PreviewCameraStatus, snapshot: &CameraSharedSnapshot) {
    status.frames_captured = snapshot.frames_captured;
    status.dropped_frames = snapshot.dropped_frames;
    // Keep the initial rate (including `None` when negotiation is unknown)
    // until the first measurement window produces a sample.
    if let Some(measured_fps) = snapshot.source_fps {
        status.source_fps = Some(measured_fps);
    }
    status.system_effect = snapshot.system_effect;
    status.camera_background = snapshot.camera_background.clone();
    if let Some(frame) = snapshot.latest_frame.as_ref() {
        if status.state != PreviewCameraState::Disconnected {
            status.state = PreviewCameraState::Live;
        }
        status.width = Some(frame.width);
        status.height = Some(frame.height);
        status.actual_width = Some(frame.width);
        status.actual_height = Some(frame.height);
        status.sequence = Some(frame.sequence);
        let _frame_bytes = frame.bytes.len();
        status.frame_age_ms = Some(frame.captured_at.elapsed().as_millis() as u64);
        match frame.pixel_format {
            PreviewCameraPixelFormat::Bgra8 => {}
        }
    }
}

async fn poll_camera_metrics(
    state: AppState,
    camera: PreviewCameraSlot,
    run_id: String,
    shared: Arc<StdMutex<PreviewCameraShared>>,
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        ticker.tick().await;
        let snapshot = {
            let guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let latest_frame = guard.frame_store.latest();
            CameraSharedSnapshot {
                frames_captured: guard.frames_captured,
                dropped_frames: guard.dropped_frames,
                source_fps: guard.source_fps,
                capture: PreviewCameraCaptureStats {
                    callback_count: guard.capture_callback_count,
                    did_drop_callback_count: guard.capture_drop_reasons.total(),
                    frame_store_publications: guard.frames_captured,
                    callback_age_ms: guard
                        .capture_timings
                        .last_callback_at
                        .map(|at| at.elapsed().as_millis() as u64),
                    latest_sequence: latest_frame.as_ref().map(|frame| frame.sequence),
                    pixel_format: camera_capture_pixel_format_label(guard.capture_pixel_format),
                    drop_reasons: guard.capture_drop_reasons.diagnostic_stats(),
                },
                latest_frame,
                frame_store_stats: guard.frame_store.stats(),
                capture_timings: guard.capture_timings.snapshot(),
                system_effect: guard.system_effect,
                camera_background: guard.effect.status(Instant::now()),
            }
        };

        let status = {
            let mut slot = camera.lock().await;
            if slot.run_id.as_deref() != Some(run_id.as_str()) {
                break;
            }
            apply_polled_camera_metrics(&mut slot.status, &snapshot);
            if snapshot.frames_captured > 0 {
                slot.macos_warmup_rung_offset = 0;
            }
            refresh_camera_no_video(&mut slot);
            slot.status.updated_at = Utc::now().to_rfc3339();
            slot.status.clone()
        };
        if snapshot.frames_captured > 0 {
            state
                .camera_reservations
                .mark_slot_delivered(camera_slot_id(&camera));
        }
        // A camera that is only ready keeps its own numbers; the pool reads
        // them for `cameras.status.changed`.
        if !state.cameras.is_main(&camera) {
            continue;
        }
        {
            let screen_frame_store_stats =
                crate::preview_screen::preview_screen_frame_store_stats(&state).await;
            let mut diagnostics = state.diagnostics.lock().await;
            let stats = apply_preview_camera_source_stats(diagnostics.clone(), &status);
            let stats = apply_preview_camera_capture_stats(stats, snapshot.capture);
            let stats = apply_preview_camera_capture_timing_stats(stats, snapshot.capture_timings);
            *diagnostics = apply_preview_source_frame_store_stats(
                stats,
                snapshot.frame_store_stats,
                screen_frame_store_stats,
            );
        }
        state.emit_event("preview.camera.status", status);
    }
}

#[derive(Debug)]
struct CameraSharedSnapshot {
    system_effect: Option<crate::protocol::CameraSystemEffect>,
    camera_background: Option<crate::protocol::CameraBackgroundStatus>,
    frames_captured: u64,
    dropped_frames: u64,
    source_fps: Option<f64>,
    capture: PreviewCameraCaptureStats,
    latest_frame: Option<FrameHandle<PreviewCameraPixelFormat>>,
    frame_store_stats: FrameStoreStats,
    capture_timings: PreviewCameraCaptureTimingStats,
}

#[cfg(target_os = "macos")]
fn camera_capture_pixel_format_label(pixel_format: Option<u32>) -> Option<String> {
    pixel_format.map(macos::format_fourcc)
}

/// Plan 257 S2: the V4L2 fourcc of the mode the camera streams.
#[cfg(target_os = "linux")]
fn camera_capture_pixel_format_label(pixel_format: Option<u32>) -> Option<String> {
    pixel_format.map(crate::linux_v4l2_camera::fourcc_label)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn camera_capture_pixel_format_label(_pixel_format: Option<u32>) -> Option<String> {
    None
}

fn idle_status(message: Option<String>) -> PreviewCameraStatus {
    PreviewCameraStatus {
        state: PreviewCameraState::DeviceMissing,
        camera_id: None,
        device_unique_id: None,
        target_fps: 0,
        width: None,
        height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        selected_format_width: None,
        selected_format_height: None,
        selected_format_min_fps: None,
        selected_format_max_fps: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        updated_at: Utc::now().to_rfc3339(),
        message,
        no_video: None,
        system_effect: None,
        camera_background: None,
    }
}

fn status_for_missing_camera(camera_id: Option<String>, message: &str) -> PreviewCameraStatus {
    PreviewCameraStatus {
        state: PreviewCameraState::DeviceMissing,
        camera_id,
        device_unique_id: None,
        target_fps: 0,
        width: None,
        height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        selected_format_width: None,
        selected_format_height: None,
        selected_format_min_fps: None,
        selected_format_max_fps: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(message.to_string()),
        no_video: None,
        system_effect: None,
        camera_background: None,
    }
}

fn failed_status(
    camera_id: Option<String>,
    unique_id: Option<String>,
    target_fps: u32,
    message: String,
) -> PreviewCameraStatus {
    PreviewCameraStatus {
        state: PreviewCameraState::Failed,
        camera_id,
        device_unique_id: unique_id,
        target_fps,
        width: None,
        height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        selected_format_width: None,
        selected_format_height: None,
        selected_format_min_fps: None,
        selected_format_max_fps: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(message),
        no_video: None,
        system_effect: None,
        camera_background: None,
    }
}

fn mirror_rgba_in_place(bytes: &mut [u8], width: usize, height: usize) {
    let row_bytes = width.saturating_mul(4);
    if row_bytes == 0 || bytes.len() < row_bytes.saturating_mul(height) {
        return;
    }
    for row in 0..height {
        let start = row * row_bytes;
        let end = start + row_bytes;
        let row = &mut bytes[start..end];
        for column in 0..(width / 2) {
            let left = column * 4;
            let right = (width - 1 - column) * 4;
            for channel in 0..4 {
                row.swap(left + channel, right + channel);
            }
        }
    }
}

fn downscale_rgba_for_preview(
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    max_width: u32,
) -> (Vec<u8>, u32, u32) {
    if width <= max_width || width == 0 || height == 0 {
        return (bytes, width, height);
    }

    let next_width = max_width.max(1);
    let next_height = ((u64::from(height) * u64::from(next_width)) / u64::from(width))
        .clamp(1, u64::from(u32::MAX)) as u32;

    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    if expected_len != Some(bytes.len()) {
        return (bytes, width, height);
    }
    let image = image::RgbaImage::from_raw(width, height, bytes).expect("valid RGBA buffer length");
    let next = image::imageops::resize(&image, next_width, next_height, FilterType::Lanczos3);

    (next.into_raw(), next_width, next_height)
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn fit_camera_source_in_target_box(
    source_width: u32,
    source_height: u32,
    target_width: u32,
    target_height: u32,
) -> (u32, u32) {
    if source_width == 0 || source_height == 0 || target_width == 0 || target_height == 0 {
        return (source_width, source_height);
    }

    let box_width = target_width.min(source_width).max(1);
    let box_height = target_height.min(source_height).max(1);
    let height_for_width = scale_preserving_aspect(source_height, box_width, source_width);
    if height_for_width <= box_height {
        return (box_width, height_for_width.max(1));
    }

    (
        scale_preserving_aspect(source_width, box_height, source_height).max(1),
        box_height,
    )
}

/// The size a Windows or Linux fallback rung pipes at, when the driver picks
/// the mode and the frame is scaled and padded into this box: the canvas's
/// shape, turned to the orientation of the camera's largest listed mode and
/// shrunk to fit it. A landscape camera on a 1080x1920 canvas pipes
/// 1920x1080, not a 608x1080 box with its picture barred inside. Without a
/// listing the canvas is all there is to go on.
#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn camera_fallback_capture_box(target: (u32, u32), largest: Option<(u32, u32)>) -> (u32, u32) {
    match largest {
        Some((largest_width, largest_height)) => {
            let (width, height) =
                crate::camera_capture::orient_like(target, (largest_width, largest_height));
            fit_camera_source_in_target_box(width, height, largest_width, largest_height)
        }
        None => target,
    }
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn scale_preserving_aspect(source_dimension: u32, target_dimension: u32, source_basis: u32) -> u32 {
    if source_basis == 0 {
        return target_dimension;
    }
    ((u64::from(source_dimension) * u64::from(target_dimension) + (u64::from(source_basis) / 2))
        / u64::from(source_basis))
    .clamp(1, u64::from(u32::MAX)) as u32
}

#[derive(Clone)]
struct NativeCameraPreviewConfig {
    camera_id: String,
    unique_id: String,
    ffmpeg_path: String,
    video: VideoSettings,
    layout: LayoutSettings,
    /// Plan 279 M4: cached topology, peer snapshot, and reservation table for
    /// shared-bus mode planning and bounded step-down.
    bandwidth: crate::camera_topology::CameraBandwidthStartContext,
    /// Plan 258 S4: what to do with Windows Studio Effects on this camera.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    studio_effects: crate::camera_system_effect::StudioEffectsPolicy,
}

fn build_camera_bandwidth_context(
    state: &AppState,
    slot: &PreviewCameraSlot,
    camera_id: &str,
    canvas: (u32, u32),
    target_fps: u32,
    initial_rung_offset: usize,
) -> crate::camera_topology::CameraBandwidthStartContext {
    let topology = state.camera_topology_for(camera_id);
    let configured_peers = match topology.bucket_key() {
        Some(bucket) => {
            let side = match &topology {
                crate::camera_topology::CameraBusTopology::Usb { side, .. } => match side {
                    crate::camera_topology::UsbSide::Unknown => {
                        crate::camera_topology::UsbSide::Usb2
                    }
                    other => *other,
                },
                _ => crate::camera_topology::UsbSide::Unknown,
            };
            let peer_full_mbps = crate::camera_topology::estimate_mode_bandwidth_mbps(
                crate::camera_topology::CameraModeSpec {
                    width: canvas.0,
                    height: canvas.1,
                    fps: target_fps,
                    format: crate::camera_topology::CameraPixelFormat::Mjpeg,
                },
                side,
            );
            state
                .cameras
                .bandwidth_peer_ids(slot)
                .into_iter()
                .filter(|peer_id| {
                    state.camera_topology_for(peer_id).bucket_key().as_ref() == Some(&bucket)
                })
                .map(|peer_id| crate::camera_topology::BucketPeer {
                    camera_id: peer_id,
                    reserved_mbps: None,
                    full_mode_mbps: peer_full_mbps,
                })
                .collect()
        }
        None => Vec::new(),
    };
    crate::camera_topology::CameraBandwidthStartContext {
        slot_id: camera_slot_id(slot),
        topology,
        configured_peers,
        reservations: Arc::clone(&state.camera_reservations),
        initial_rung_offset,
    }
}

fn set_shared_bandwidth_status(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    reason: Option<videorc_protocol::cameras::PoolCameraReason>,
    full_mode: Option<videorc_protocol::cameras::PoolCameraMode>,
) {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.bandwidth_reason = reason;
    guard.bandwidth_full_mode = full_mode;
}

fn set_shared_planned_rung_count(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    planned_rung_count: usize,
) {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.planned_rung_count = planned_rung_count;
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SelectedCameraSource {
    MacAvFoundation {
        unique_id: String,
    },
    WindowsDshow {
        device_name: String,
    },
    LinuxV4l2 {
        device_path: String,
    },
    /// Plan 255: the SRT Camera, while its setting is on.
    SrtInput,
}

impl SelectedCameraSource {
    fn device_unique_id(&self) -> &str {
        match self {
            SelectedCameraSource::MacAvFoundation { unique_id } => unique_id,
            SelectedCameraSource::WindowsDshow { device_name } => device_name,
            SelectedCameraSource::LinuxV4l2 { device_path } => device_path,
            SelectedCameraSource::SrtInput => crate::srt_camera::SRT_CAMERA_ID,
        }
    }
}

fn selected_camera_source(camera_id: &str) -> Option<SelectedCameraSource> {
    if crate::srt_camera::is_srt_camera_id(camera_id) {
        return crate::srt_camera::listen_config()
            .1
            .enabled
            .then_some(SelectedCameraSource::SrtInput);
    }
    parse_native_camera_id(camera_id)
        .map(|unique_id| SelectedCameraSource::MacAvFoundation { unique_id })
        .or_else(|| {
            parse_windows_dshow_camera_id(camera_id)
                .map(|device_name| SelectedCameraSource::WindowsDshow { device_name })
        })
        .or_else(|| {
            let device_path = crate::linux_v4l2_camera::parse_linux_v4l2_camera_id(camera_id)?;
            // `None`: two cameras shared this id, and which one is meant
            // cannot be told. A missing camera, never a guess (plan 279 M2b).
            #[cfg(target_os = "linux")]
            let device_path =
                crate::linux_v4l2_camera::resolve_linux_v4l2_running_path(&device_path)?;
            Some(SelectedCameraSource::LinuxV4l2 { device_path })
        })
        // Plan 214 A5: a saved id naming Videorc Camera resolves to nothing
        // (no silent substitute, plan 213 E): the camera never captures itself.
        .filter(|source| !source.is_videorc_camera())
}

impl SelectedCameraSource {
    fn is_videorc_camera(&self) -> bool {
        match self {
            Self::MacAvFoundation { unique_id } => {
                crate::virtual_camera::is_videorc_camera_macos(unique_id, "")
            }
            Self::WindowsDshow { device_name } => {
                crate::virtual_camera::is_videorc_camera_windows(None, device_name)
            }
            Self::LinuxV4l2 { device_path } => {
                crate::virtual_camera::is_videorc_camera_linux_path(device_path)
            }
            Self::SrtInput => false,
        }
    }
}

/// The box a Windows camera fills: the full output canvas for every preset,
/// the same layout-invariant box `camera_capture_target_dimensions` gives the
/// restart key (issue #1066). The inset presets used to pipe an overlay-sized
/// frame, but a preset switch never restarts the camera, so a camera started
/// under Screen + Camera kept piping ~540x304 after a switch to camera-only
/// and the compositor stretched it to the canvas (a custom inset enlarged by
/// hand did the same). Each attempt pipes its mode's native shape, its long
/// side capped at this box's long side
/// (`windows_camera_attempt_output_dimensions`), and the compositor fits that
/// frame into whatever box the scene gives it.
#[cfg(any(target_os = "windows", test))]
fn windows_camera_preview_output_dimensions(config: &NativeCameraPreviewConfig) -> (u32, u32) {
    camera_capture_target_dimensions(&config.layout, &config.video)
}

/// The size an attempt pipes its frames at (issue #1271). An explicit mode
/// keeps the camera's native size and shape, its long side capped at the
/// canvas's long side and never enlarged, as the macOS path does
/// (`camera_capture::camera_capture_box`): the compositor fits or covers
/// each frame by its own size, so a 720p webcam on a 1440p canvas pipes
/// 1280x720 (3.7 MB a frame), not 2560x1440 (14.7 MB), and a 1080p webcam on
/// a 1080x1920 canvas pipes 1920x1080, not 1080x608. The fallbacks don't know
/// the mode DirectShow will pick (`camera_fallback_capture_box`).
#[cfg(any(target_os = "windows", test))]
fn windows_camera_attempt_output_dimensions(
    attempt: &WindowsCameraCaptureAttempt,
    target: (u32, u32),
    advertised: Option<&DshowAdvertisedVideoModes>,
) -> (u32, u32) {
    match attempt {
        WindowsCameraCaptureAttempt::Mode { mode, .. } => {
            crate::camera_capture::camera_capture_box(target, mode.width, mode.height)
        }
        WindowsCameraCaptureAttempt::ExactRate(_)
        | WindowsCameraCaptureAttempt::NegotiatedDefault => camera_fallback_capture_box(
            target,
            advertised.and_then(DshowAdvertisedVideoModes::largest_size),
        ),
    }
}

/// What a Windows start that went live reports (issue #1271): the mode that
/// actually runs, not the size it is piped at. "Selected format" used to
/// name the output size when no MJPEG size was used, so a support bundle
/// read "2560x1440 @30" for a camera running something else at 15 fps.
///
/// A mode short of the target, in rate or in size, says so in the words the
/// macOS start uses (`camera_capture::select_camera_format`), which the
/// Sources shortfall warning reads. The fallbacks don't know their mode, so
/// they report the piped size at the requested rate, as before.
#[cfg(any(target_os = "windows", test))]
fn windows_camera_live_startup(
    attempt: &WindowsCameraCaptureAttempt,
    (target_width, target_height): (u32, u32),
    (width, height): (u32, u32),
    fps: u32,
) -> NativeCameraStartup {
    let (selected_format, selected_fps, message) = match attempt {
        WindowsCameraCaptureAttempt::Mode {
            mode,
            fps: request_fps,
            ..
        } => {
            let label = format!(
                "{} {}x{}@{}",
                mode.format.label(),
                mode.width,
                mode.height,
                format_dshow_fps(*request_fps)
            );
            let short =
                !mode.sustains(fps) || mode.width < target_width || mode.height < target_height;
            let message = if short {
                format!(
                    "Requested {target_width}x{target_height}@{fps} was not available; selected native {}x{} at {:.0}-{:.0} fps. Windows camera preview is using {label}, piped at {width}x{height}.",
                    mode.width, mode.height, mode.min_fps, mode.max_fps
                )
            } else {
                format!(
                    "Windows camera preview is using the camera's native {label}, piped at {width}x{height}."
                )
            };
            (
                (mode.width, mode.height, mode.min_fps, mode.max_fps),
                *request_fps,
                message,
            )
        }
        WindowsCameraCaptureAttempt::ExactRate(_) => (
            (width, height, f64::from(fps), f64::from(fps)),
            f64::from(fps),
            format!(
                "Windows camera preview is using the driver's default format at {fps} fps, piped at {width}x{height}."
            ),
        ),
        WindowsCameraCaptureAttempt::NegotiatedDefault => (
            (width, height, f64::from(fps), f64::from(fps)),
            f64::from(fps),
            format!(
                "Windows camera preview is using the driver's negotiated default format, piped at {width}x{height}."
            ),
        ),
    };
    let (selected_format_width, selected_format_height, min_fps, max_fps) = selected_format;
    NativeCameraStartup::Live {
        requested_width: target_width,
        requested_height: target_height,
        selected_format_width,
        selected_format_height,
        selected_format_min_fps: min_fps,
        selected_format_max_fps: max_fps,
        width,
        height,
        selected_fps,
        message: Some(message),
    }
}

/// What the Windows camera FFmpeg writes to its pipe (issue #2947). Packed
/// 4:2:2 whenever the width allows it: FFmpeg then skips its BGRA
/// conversion (most of its CPU) and pipes half the bytes, and the backend
/// converts (`camera_yuyv`). An odd width can't hold whole YUYV pixel pairs
/// and keeps the old BGRA pipe.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsCameraPipeFormat {
    Yuyv422,
    Bgra,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCameraPipeFormat {
    fn for_output((width, _height): (u32, u32)) -> Self {
        if width.is_multiple_of(2) {
            Self::Yuyv422
        } else {
            Self::Bgra
        }
    }

    fn pix_fmt(self) -> &'static str {
        match self {
            Self::Yuyv422 => "yuyv422",
            Self::Bgra => "bgra",
        }
    }

    /// The bytes of one piped frame.
    fn frame_len(self, (width, height): (u32, u32)) -> Option<usize> {
        match self {
            Self::Yuyv422 => crate::camera_yuyv::yuyv_frame_len(width, height),
            Self::Bgra => (width as usize)
                .checked_mul(height as usize)?
                .checked_mul(4),
        }
    }
}

/// What a YUYV pipe's filter may skip for one attempt (issue #2947).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct WindowsCameraYuyvFit {
    /// The requested mode has the pipe's aspect, so scaling alone fills it.
    same_aspect: bool,
}

/// The YUYV pipe's scale options: every frame reaches the pipe as BT.601
/// video range, the one matrix and range the backend's conversion reads
/// (`camera_yuyv.rs`). The raw pipe drops FFmpeg's color tags, so a frame
/// tagged otherwise (MJPEG's full range, or a mode DirectShow reports as
/// BT.709 or full range) must be converted here. An untagged or BT.601
/// video-range frame comes out byte for byte as it went in (FFmpeg 8.1).
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_YUYV_COLOR: &str = ":out_color_matrix=bt601:out_range=tv";

/// The camera FFmpeg's filter threads; see the argument's note in
/// [`windows_camera_preview_ffmpeg_args_for`].
#[cfg(any(target_os = "windows", test))]
const WINDOWS_CAMERA_FILTER_THREADS: &str = "1";

/// Whether the camera's own packets are already the pipe's frames: YUYV at the
/// pipe's exact size, with no color tag to convert from (see
/// [`WINDOWS_CAMERA_YUYV_COLOR`]). FFmpeg then hands them on as they are.
/// Decoding, filtering and encoding them again gave the same bytes, but copied
/// each 4 MB frame at every step: with a C920 at 1080p30, FFmpeg took 19.9% of
/// a core, against 15.5% this way.
#[cfg(any(target_os = "windows", test))]
fn windows_camera_packets_fit_pipe(
    attempt: &WindowsCameraCaptureAttempt,
    (width, height): (u32, u32),
) -> bool {
    let WindowsCameraCaptureAttempt::Mode { mode, .. } = attempt else {
        return false;
    };
    WindowsCameraPipeFormat::for_output((width, height)) == WindowsCameraPipeFormat::Yuyv422
        && mode.format == DshowModeFormat::Raw("yuyv422".to_string())
        && (mode.width, mode.height) == (width, height)
        && !mode.color_tagged
        && !mode.packets_refused
}

#[cfg(any(target_os = "windows", test))]
fn windows_camera_yuyv_fit(
    attempt: &WindowsCameraCaptureAttempt,
    (width, height): (u32, u32),
) -> WindowsCameraYuyvFit {
    let WindowsCameraCaptureAttempt::Mode { mode, .. } = attempt else {
        // The driver picks the format and its shape, so keep the pad.
        return WindowsCameraYuyvFit::default();
    };
    WindowsCameraYuyvFit {
        same_aspect: u64::from(mode.width) * u64::from(height)
            == u64::from(mode.height) * u64::from(width),
    }
}

/// The FFmpeg arguments for one attempt. A camera whose packets already are the
/// pipe's frames is passed through ([`windows_camera_packets_fit_pipe`]).
/// Otherwise the scale stays even when the output is the mode's own size: the
/// raw pipe has no frame header, so a camera that changes size mid-stream must
/// not misalign the frames (a plain `scale=W:H` pins the size too: a later
/// aspect change would stretch, never misalign). On a YUYV pipe the scale also
/// brings every frame to BT.601 video range, the one the backend's conversion
/// reads ([`WINDOWS_CAMERA_YUYV_COLOR`]).
#[cfg(any(target_os = "windows", test))]
fn windows_camera_preview_ffmpeg_args_for(
    config: &NativeCameraPreviewConfig,
    attempt: &WindowsCameraCaptureAttempt,
    (width, height): (u32, u32),
    fps: u32,
) -> Vec<String> {
    let pipe = WindowsCameraPipeFormat::for_output((width, height));
    use crate::capture_input::WindowsDshowInputFormat;

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-nostdin".to_string(),
    ];
    let (framerate, video_size, format) = match attempt {
        WindowsCameraCaptureAttempt::Mode { mode, fps, .. } => (
            Some(format_dshow_fps(*fps)),
            Some((mode.width, mode.height)),
            match &mode.format {
                DshowModeFormat::Mjpeg => Some(WindowsDshowInputFormat::Codec("mjpeg")),
                DshowModeFormat::Raw(pixel_format) => {
                    Some(WindowsDshowInputFormat::PixelFormat(pixel_format.as_str()))
                }
                DshowModeFormat::OtherCodec(codec) => {
                    Some(WindowsDshowInputFormat::Codec(codec.as_str()))
                }
            },
        ),
        WindowsCameraCaptureAttempt::ExactRate(fps) => (Some(fps.to_string()), None, None),
        WindowsCameraCaptureAttempt::NegotiatedDefault => (None, None, None),
    };
    crate::capture_input::append_windows_dshow_video_input_native_mode(
        &mut args,
        &config.unique_id,
        framerate.as_deref(),
        video_size,
        format,
    );
    if windows_camera_packets_fit_pipe(attempt, (width, height)) {
        args.push("-an".to_string());
        args.extend(crate::camera_packet_pipe::CAMERA_PACKET_PIPE_ARGS.map(str::to_string));
        return args;
    }
    let mut filters = Vec::with_capacity(3);
    if *attempt == WindowsCameraCaptureAttempt::NegotiatedDefault {
        // The retry lets dshow negotiate a native cadence. Cap devices whose
        // default exceeds the session target without manufacturing duplicates
        // for 10/15/25fps cameras (the `fps` filter does both).
        filters.push(format!(
            "select='isnan(prev_selected_t)+gte(t-prev_selected_t+{WINDOWS_CAMERA_RATE_CAP_EPSILON_SECONDS:.6}\\,1/{fps})'"
        ));
    }
    let fit = match pipe {
        WindowsCameraPipeFormat::Yuyv422 => windows_camera_yuyv_fit(attempt, (width, height)),
        WindowsCameraPipeFormat::Bgra => WindowsCameraYuyvFit::default(),
    };
    let color = match pipe {
        WindowsCameraPipeFormat::Yuyv422 => WINDOWS_CAMERA_YUYV_COLOR,
        WindowsCameraPipeFormat::Bgra => "",
    };
    if fit.same_aspect {
        // A plain scale pins every frame to the pipe's size on its own, and
        // skips `pad`'s copy (8 points of a core at 1080p30).
        filters.push(format!("scale={width}:{height}{color}"));
    } else if pipe == WindowsCameraPipeFormat::Bgra {
        // An odd-width box (the BGRA pipe's only case): convert before the
        // pad, as Linux does, since a 4:2:x picture cannot pad to an odd
        // width.
        filters.push(format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease,format=bgra,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
        ));
    } else {
        filters.push(format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease{color},pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
        ));
    }
    filters.push(format!("format={}", pipe.pix_fmt()));
    args.extend([
        "-an".to_string(),
        // One filter thread (issue #2970). FFmpeg's default is a slice thread
        // per core, and at a camera's rate waking them costs more than the
        // work they share: a full-range 1080p30 frame (an MJPEG mode) took
        // 42% of a core on a 24-thread host and 19% on one thread. One
        // thread has the room: the slowest case measured, 4K down to 1080p,
        // ran at 159 fps.
        "-filter_threads".to_string(),
        WINDOWS_CAMERA_FILTER_THREADS.to_string(),
        "-vf".to_string(),
        filters.join(","),
        "-fps_mode".to_string(),
        "passthrough".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        pipe.pix_fmt().to_string(),
        "-".to_string(),
    ]);
    args
}

#[cfg(any(target_os = "windows", test))]
fn windows_camera_mjpeg_capture_modes(width: u32, height: u32) -> Vec<(u32, u32)> {
    const COMMON_MODES: &[(u32, u32)] = &[
        (160, 90),
        (160, 120),
        (176, 144),
        (320, 180),
        (320, 240),
        (352, 288),
        (432, 240),
        (640, 360),
        (640, 480),
        (800, 448),
        (800, 600),
        (864, 480),
        (960, 720),
        (1024, 576),
        (1280, 720),
        (1600, 896),
        (1920, 1080),
    ];
    sort_windows_camera_capture_modes(COMMON_MODES.to_vec(), width, height)
}

/// Closest usable capture shape first: not undersized, then aspect, then area.
#[cfg(any(target_os = "windows", test))]
fn sort_windows_camera_capture_modes(
    mut modes: Vec<(u32, u32)>,
    width: u32,
    height: u32,
) -> Vec<(u32, u32)> {
    // The modes are landscape camera sizes, and the capture keeps the
    // camera's shape (`camera_capture::camera_capture_box`), so a portrait
    // target ranks them as its landscape twin: 1920x1080 first on 1080x1920,
    // not 160x120.
    let (width, height) = crate::camera_capture::orient_like((width, height), (16, 9));
    let target_width = u64::from(width.max(1));
    let target_height = u64::from(height.max(1));
    let target_pixels = target_width.saturating_mul(target_height);
    modes.sort_by_key(|&(mode_width, mode_height)| {
        let mode_width = u64::from(mode_width);
        let mode_height = u64::from(mode_height);
        let mode_pixels = mode_width.saturating_mul(mode_height);
        let undersized = u8::from(mode_width < target_width || mode_height < target_height);
        // |mode aspect - target aspect| relative to the target's, in parts
        // per million: unnormalised, the difference of cross products grows
        // with the mode's size and ranked tiny modes first.
        let aspect_error = mode_width
            .saturating_mul(target_height)
            .abs_diff(target_width.saturating_mul(mode_height))
            .saturating_mul(1_000_000)
            / mode_height.max(1).saturating_mul(target_width);
        (
            undersized,
            aspect_error,
            mode_pixels.abs_diff(target_pixels),
        )
    });
    modes
}

/// How a DirectShow mode delivers pixels: MJPEG, a raw pixel format by
/// FFmpeg's name (`yuyv422`, `nv12`, ...), or another codec (H.264 on some
/// webcams) that the preview does not ask for explicitly.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum DshowModeFormat {
    Mjpeg,
    Raw(String),
    OtherCodec(String),
}

#[cfg(any(target_os = "windows", test))]
impl DshowModeFormat {
    fn label(&self) -> String {
        match self {
            Self::Mjpeg => "MJPEG".to_string(),
            Self::Raw(name) | Self::OtherCodec(name) => name.to_ascii_uppercase(),
        }
    }
}

/// One native capture mode a DirectShow camera advertises: a format at one
/// size, with the frame-rate range the driver lists for it.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq)]
struct DshowVideoMode {
    format: DshowModeFormat,
    width: u32,
    height: u32,
    min_fps: f64,
    max_fps: f64,
    /// The camera names a color range or matrix for this mode, or nothing
    /// says it doesn't (a mode the listing never showed). Its frames may then
    /// need the conversion in [`WINDOWS_CAMERA_YUYV_COLOR`].
    color_tagged: bool,
    /// Its packets were tried as they are and are not the pipe's frames.
    packets_refused: bool,
}

#[cfg(any(target_os = "windows", test))]
impl DshowVideoMode {
    fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Whether the mode's listed rate reaches `fps`. A mode listed at 29.97
    /// keeps a 30 fps target, as the Sources shortfall check rounds it.
    fn sustains(&self, fps: u32) -> bool {
        self.max_fps + WINDOWS_CAMERA_MODE_FPS_TOLERANCE >= f64::from(fps)
    }

    /// The `-framerate` to ask this mode for: the target, or the mode's own
    /// top rate when it lists less. DirectShow refuses a rate outside the
    /// mode's range, so 30 on a 29.97 mode would fail the rung.
    fn request_fps(&self, fps: u32) -> f64 {
        let fps = f64::from(fps);
        if self.max_fps < fps {
            self.max_fps
        } else {
            fps.max(self.min_fps)
        }
    }

    /// The area of the largest `target` shaped picture this mode yields once
    /// captured, capped at the target's own area: the rule every platform
    /// shares (`camera_capture::camera_mode_usable_pixels`). A 1280x960
    /// camera on a 16:9 target is worth 1280x720, a mode bigger than the
    /// target is worth no more than one that just covers it, and on a
    /// 1080x1920 target a 4K mode (captured at 1920x1080) is worth less than
    /// a 1920x1440 one.
    fn usable_pixels(&self, target_width: u32, target_height: u32) -> u64 {
        crate::camera_capture::camera_mode_usable_pixels(
            (target_width, target_height),
            self.width,
            self.height,
        )
    }
}

/// The capture modes one DirectShow camera advertises (`-list_options true`),
/// in the order it lists them, one per format and size.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Default, PartialEq)]
struct DshowAdvertisedVideoModes {
    modes: Vec<DshowVideoMode>,
}

#[cfg(any(target_os = "windows", test))]
impl DshowAdvertisedVideoModes {
    fn is_empty(&self) -> bool {
        self.modes.is_empty()
    }

    fn mjpeg_count(&self) -> usize {
        self.modes
            .iter()
            .filter(|mode| mode.format == DshowModeFormat::Mjpeg)
            .count()
    }

    /// The largest size the camera lists, in any format.
    fn largest_size(&self) -> Option<(u32, u32)> {
        self.modes
            .iter()
            .max_by_key(|mode| mode.pixels())
            .map(|mode| (mode.width, mode.height))
    }

    /// One line for the log: every mode, as `YUY2 1280x720@5-30`.
    fn summary(&self) -> String {
        self.modes
            .iter()
            .map(|mode| {
                format!(
                    "{} {}x{}@{}",
                    mode.format.label(),
                    mode.width,
                    mode.height,
                    format_dshow_fps_range(mode.min_fps, mode.max_fps)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_dshow_fps(fps: f64) -> String {
    let rounded = (fps * 1000.0).round() / 1000.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_dshow_fps_range(min_fps: f64, max_fps: f64) -> String {
    if (max_fps - min_fps).abs() < 0.001 {
        format_dshow_fps(max_fps)
    } else {
        format!(
            "{}-{}",
            format_dshow_fps(min_fps),
            format_dshow_fps(max_fps)
        )
    }
}

/// Parses the stderr of `ffmpeg -list_options true -f dshow -i video=...`:
/// one `vcodec=` or `pixel_format=` line per mode, each with
/// `min s=WxH fps=A max s=WxH fps=B`. The two rates are the ends of the
/// mode's frame-rate range (FFmpeg prints them from the longest and shortest
/// frame interval), not one per size. A format listed twice at one size (a
/// fixed-rate line and a range line) keeps the widest range.
#[cfg(any(target_os = "windows", test))]
fn parse_dshow_advertised_video_modes(stderr: &str) -> DshowAdvertisedVideoModes {
    fn format_of(line: &str) -> Option<DshowModeFormat> {
        let value_after = |key: &str| {
            let rest = &line[line.find(key)? + key.len()..];
            rest.split_whitespace().next().map(str::to_string)
        };
        if let Some(codec) = value_after("vcodec=") {
            return Some(if codec == "mjpeg" {
                DshowModeFormat::Mjpeg
            } else {
                DshowModeFormat::OtherCodec(codec)
            });
        }
        value_after("pixel_format=").map(DshowModeFormat::Raw)
    }

    /// FFmpeg ends a mode's line with `(range, space/primaries/transfer)`
    /// when the camera names any of them, and with nothing when it names none.
    fn color_tagged(line: &str) -> bool {
        line.rfind("fps=").is_none_or(|at| line[at..].contains('('))
    }

    /// `(size, fps)` after `min` or `max`: the `s=WxH` and `fps=F` tokens.
    fn end_after(line: &str, key: &str) -> Option<((u32, u32), Option<f64>)> {
        let mut tokens = line[line.find(key)? + key.len()..].split_whitespace();
        let (width, height) = tokens.next()?.strip_prefix("s=")?.split_once('x')?;
        let size = (width.parse().ok()?, height.parse().ok()?);
        let fps = tokens
            .next()
            .and_then(|token| token.strip_prefix("fps="))
            .and_then(|fps| fps.parse::<f64>().ok())
            .filter(|fps| fps.is_finite() && *fps > 0.0);
        Some((size, fps))
    }

    let mut advertised = DshowAdvertisedVideoModes::default();
    for line in stderr.lines() {
        let Some(format) = format_of(line) else {
            continue;
        };
        let min = end_after(line, "min ");
        let max = end_after(line, "max ");
        if min.is_none() && max.is_none() {
            continue;
        }
        let rates = [min.and_then(|end| end.1), max.and_then(|end| end.1)];
        let rates = rates.iter().flatten().copied();
        let (min_fps, max_fps) = rates.fold((f64::INFINITY, 0.0_f64), |(lo, hi), fps| {
            (lo.min(fps), hi.max(fps))
        });
        // A line without a readable rate still names a mode the camera has;
        // its range is unknown, so it never claims to reach a target.
        let (min_fps, max_fps) = if max_fps > 0.0 {
            (min_fps, max_fps)
        } else {
            (0.0, 0.0)
        };
        for (width, height) in [min.map(|end| end.0), max.map(|end| end.0)]
            .into_iter()
            .flatten()
        {
            if let Some(known) = advertised
                .modes
                .iter_mut()
                .find(|mode| mode.format == format && mode.width == width && mode.height == height)
            {
                known.min_fps = known.min_fps.min(min_fps);
                known.max_fps = known.max_fps.max(max_fps);
                // FFmpeg may open either line's mode.
                known.color_tagged |= color_tagged(line);
                continue;
            }
            advertised.modes.push(DshowVideoMode {
                format: format.clone(),
                width,
                height,
                min_fps,
                max_fps,
                color_tagged: color_tagged(line),
                packets_refused: false,
            });
        }
    }
    advertised
}

/// The camera's advertised modes, best first, for a `width`x`height` target
/// at `fps` (issue #1271).
///
/// - A mode that reaches the target rate beats one that does not.
/// - Among modes that reach it: a mode bigger than the target's long side
///   goes last when a mode within it reaches it (a 1080p mode beats a 4:3
///   4032x3024 one on a 1080x1920 target), then the most usable picture for
///   the target's shape, then the fewest pixels (a mode that just covers the target beats
///   a bigger one), then MJPEG before raw (the start ladder's long-standing
///   order), then the camera's own listing order.
/// - When no mode reaches the target rate, the fastest wins, then the most
///   usable picture. A smooth smaller picture the compositor scales up beats
///   a sharp one at half the rate: a 720p webcam that offers YUY2 1280x720 at
///   10 fps and 640x480 at 30 runs at 640x480.
///
/// Other codecs (H.264 webcams) are never asked for explicitly.
#[cfg(any(target_os = "windows", test))]
fn rank_windows_camera_modes(
    advertised: &DshowAdvertisedVideoModes,
    width: u32,
    height: u32,
    fps: u32,
) -> Vec<DshowVideoMode> {
    let mut modes = advertised
        .modes
        .iter()
        .filter(|mode| !matches!(mode.format, DshowModeFormat::OtherCodec(_)))
        .cloned()
        .collect::<Vec<_>>();
    let canvas = (width, height);
    // Within each rate group, a mode bigger than the canvas's long side goes
    // after the modes within it when one of those reaches it
    // (`camera_capture::camera_oversized_modes_give_way`).
    let gives_way = |reaches: bool| {
        crate::camera_capture::camera_oversized_modes_give_way(
            canvas,
            modes
                .iter()
                .filter(|mode| mode.sustains(fps) == reaches)
                .map(|mode| (mode.width, mode.height)),
        )
    };
    let (reaching_give_way, others_give_way) = (gives_way(true), gives_way(false));
    let demoted = |mode: &DshowVideoMode| {
        let group_gives_way = if mode.sustains(fps) {
            reaching_give_way
        } else {
            others_give_way
        };
        group_gives_way
            && crate::camera_capture::camera_mode_is_oversized(canvas, mode.width, mode.height)
    };
    modes.sort_by(|a, b| {
        let (a_reaches, b_reaches) = (a.sustains(fps), b.sustains(fps));
        b_reaches.cmp(&a_reaches).then_with(|| {
            let by_picture = demoted(a)
                .cmp(&demoted(b))
                .then_with(|| {
                    b.usable_pixels(width, height)
                        .cmp(&a.usable_pixels(width, height))
                })
                .then_with(|| a.pixels().cmp(&b.pixels()));
            let by_format = || {
                let raw = |mode: &DshowVideoMode| u8::from(mode.format != DshowModeFormat::Mjpeg);
                raw(a).cmp(&raw(b))
            };
            if a_reaches {
                by_picture.then_with(by_format)
            } else {
                b.max_fps
                    .total_cmp(&a.max_fps)
                    .then(by_picture)
                    .then_with(by_format)
            }
        })
    });
    modes
}

/// One DirectShow rung: an explicit native mode at a rate, the exact target
/// rate in the driver's default format, or the driver's negotiated default.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq)]
enum WindowsCameraCaptureAttempt {
    Mode {
        mode: DshowVideoMode,
        fps: f64,
        /// The best mode the camera itself listed: not a guess, so it gets
        /// the exact-rate rung's deadline (see `WindowsCameraAttemptKind`).
        best_listed: bool,
    },
    ExactRate(u32),
    NegotiatedDefault,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCameraCaptureAttempt {
    fn kind(&self) -> WindowsCameraAttemptKind {
        match self {
            Self::Mode { mode, .. } if mode.packets_refused => {
                WindowsCameraAttemptKind::DecodedRetry
            }
            Self::Mode {
                best_listed: true, ..
            } => WindowsCameraAttemptKind::BestListedMode,
            Self::Mode { .. } => WindowsCameraAttemptKind::ExplicitMode,
            Self::ExactRate(_) => WindowsCameraAttemptKind::ExactRate,
            Self::NegotiatedDefault => WindowsCameraAttemptKind::NegotiatedDefault,
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Mode { mode, fps, .. } => format!(
                "{} {}x{}@{}",
                mode.format.label(),
                mode.width,
                mode.height,
                format_dshow_fps(*fps)
            ),
            Self::ExactRate(fps) => format!("default format @{fps}"),
            Self::NegotiatedDefault => "negotiated default format".to_string(),
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn dshow_format_to_pixel_format(
    format: &DshowModeFormat,
) -> crate::camera_topology::CameraPixelFormat {
    match format {
        DshowModeFormat::Mjpeg => crate::camera_topology::CameraPixelFormat::Mjpeg,
        DshowModeFormat::Raw(name) => match name.to_ascii_lowercase().as_str() {
            "nv12" => crate::camera_topology::CameraPixelFormat::Nv12,
            "yuv420p" | "i420" | "iyuv" => crate::camera_topology::CameraPixelFormat::Yuv420p,
            "yuyv422" | "yuy2" | "uyvy422" | "uyvy" => {
                crate::camera_topology::CameraPixelFormat::Yuyv
            }
            "bgr24" | "rgb24" => crate::camera_topology::CameraPixelFormat::Rgb24,
            "bgra" | "argb" | "rgb32" => crate::camera_topology::CameraPixelFormat::Bgra,
            _ => crate::camera_topology::CameraPixelFormat::Yuyv,
        },
        DshowModeFormat::OtherCodec(_) => crate::camera_topology::CameraPixelFormat::Other,
    }
}

#[cfg(any(target_os = "windows", test))]
fn dshow_mode_to_spec(
    mode: &DshowVideoMode,
    target_fps: u32,
) -> crate::camera_topology::CameraModeSpec {
    let fps = mode.request_fps(target_fps).round().clamp(1.0, 240.0) as u32;
    crate::camera_topology::CameraModeSpec {
        width: mode.width,
        height: mode.height,
        fps,
        format: dshow_format_to_pixel_format(&mode.format),
    }
}

/// Plan 279 M4 (#3437 5-point rule): extracts only the step-down rungs after
/// rung 0 (ending at the smallest useful compressed mode) for use AFTER a real
/// DirectShow bus refusal. Every camera still starts on today's normal first
/// try (`windows_camera_capture_attempts(...)[0]`).
#[cfg(any(target_os = "windows", test))]
fn windows_bus_step_down_attempts(
    advertised: Option<&DshowAdvertisedVideoModes>,
    plan: &crate::camera_topology::PlannedCameraMode,
    first_attempt: Option<&WindowsCameraCaptureAttempt>,
) -> Vec<WindowsCameraCaptureAttempt> {
    let crate::camera_topology::PlannedCameraMode::Planned { rungs, .. } = plan else {
        return Vec::new();
    };
    let mut step_downs = Vec::new();
    for rung in rungs.iter().skip(1) {
        let matched = advertised.and_then(|modes| {
            modes
                .modes
                .iter()
                .filter(|mode| {
                    !matches!(mode.format, DshowModeFormat::OtherCodec(_))
                        && mode.width == rung.width
                        && mode.height == rung.height
                        && dshow_format_to_pixel_format(&mode.format) == rung.format
                })
                .max_by_key(|mode| {
                    (
                        mode.max_fps + 0.5 >= f64::from(rung.fps),
                        (mode.max_fps * 100.0) as u64,
                    )
                })
                .cloned()
        });
        let mode = matched.unwrap_or(DshowVideoMode {
            format: match rung.format {
                crate::camera_topology::CameraPixelFormat::Mjpeg => DshowModeFormat::Mjpeg,
                crate::camera_topology::CameraPixelFormat::Yuyv => {
                    DshowModeFormat::Raw("yuyv422".to_string())
                }
                crate::camera_topology::CameraPixelFormat::Nv12 => {
                    DshowModeFormat::Raw("nv12".to_string())
                }
                _ => DshowModeFormat::Mjpeg,
            },
            width: rung.width,
            height: rung.height,
            min_fps: f64::from(rung.fps),
            max_fps: f64::from(rung.fps),
            color_tagged: true,
            packets_refused: false,
        });
        let same_as_first = matches!(
            first_attempt,
            Some(WindowsCameraCaptureAttempt::Mode {
                mode: first_mode, ..
            }) if first_mode.width == mode.width
                && first_mode.height == mode.height
                && dshow_format_to_pixel_format(&first_mode.format)
                    == dshow_format_to_pixel_format(&mode.format)
        );
        if same_as_first {
            continue;
        }
        let already_listed = step_downs.iter().any(|existing| {
            matches!(
                existing,
                WindowsCameraCaptureAttempt::Mode { mode: m, .. }
                    if m.width == mode.width
                        && m.height == mode.height
                        && dshow_format_to_pixel_format(&m.format)
                            == dshow_format_to_pixel_format(&mode.format)
            )
        });
        if already_listed {
            continue;
        }
        let request_fps = mode.request_fps(rung.fps);
        step_downs.push(WindowsCameraCaptureAttempt::Mode {
            mode,
            fps: request_fps,
            best_listed: false,
        });
    }
    step_downs
}

/// Adaptive Windows start ladder (Plan 279 M4, #3437 5-point rule):
/// - First try is ALWAYS today's normal `windows_camera_capture_attempts()[0]`.
/// - On a real bus refusal in a shared USB bucket, switches to `step_downs`
///   (ending at the smallest useful compressed mode, e.g. 640x360).
/// - On any non-refusal failure, continues through today's normal tries
///   (including `ExactRate` and `NegotiatedDefault`) within the same start
///   budget.
#[cfg(any(target_os = "windows", test))]
struct WindowsAttemptLadder {
    normal: std::collections::VecDeque<WindowsCameraCaptureAttempt>,
    step_downs: std::collections::VecDeque<WindowsCameraCaptureAttempt>,
    on_bus_step_down: bool,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsAttemptLadder {
    fn new(
        width: u32,
        height: u32,
        fps: u32,
        advertised: Option<&DshowAdvertisedVideoModes>,
        plan: &crate::camera_topology::PlannedCameraMode,
    ) -> Self {
        let normal = std::collections::VecDeque::from(windows_camera_capture_attempts(
            width, height, fps, advertised,
        ));
        let step_downs = std::collections::VecDeque::from(windows_bus_step_down_attempts(
            advertised,
            plan,
            normal.front(),
        ));
        Self {
            normal,
            step_downs,
            on_bus_step_down: false,
        }
    }

    fn next_attempt(&mut self) -> Option<(WindowsCameraCaptureAttempt, bool)> {
        if self.on_bus_step_down {
            let attempt = self.step_downs.pop_front()?;
            let is_final_bus_step_down = self.step_downs.is_empty();
            Some((attempt, is_final_bus_step_down))
        } else {
            Some((self.normal.pop_front()?, false))
        }
    }

    fn on_failure(&mut self, is_bus_refusal: bool) {
        if is_bus_refusal && !self.on_bus_step_down && !self.step_downs.is_empty() {
            self.on_bus_step_down = true;
        } else if !is_bus_refusal && self.on_bus_step_down {
            self.on_bus_step_down = false;
        }
    }

    /// The camera opened in this mode, but its packets are not the pipe's
    /// frames. The same mode through FFmpeg's decoder and filter comes next,
    /// before any other mode: this camera ran that way before packets were
    /// passed through.
    fn on_packets_refused(&mut self, mut attempt: WindowsCameraCaptureAttempt) {
        self.on_failure(false);
        if let WindowsCameraCaptureAttempt::Mode { mode, .. } = &mut attempt {
            mode.packets_refused = true;
            self.normal.push_front(attempt);
        }
    }
}

/// The DirectShow attempt ladder (issue #1271): the camera's own modes, best
/// first, then the exact rate, then the negotiated default.
///
/// With the camera's advertised modes the explicit rungs are the best
/// `WINDOWS_CAMERA_EXPLICIT_MODE_RUNGS` of them, raw formats included: a
/// camera that lists only YUY2 used to fall through to `-framerate 30`, where
/// DirectShow chose its own mode (a LifeCam HD-3000 ran at 15 fps that way).
/// Without them (the probe failed or parsed nothing) the ladder keeps every
/// common MJPEG size.
#[cfg(any(target_os = "windows", test))]
fn windows_camera_capture_attempts(
    width: u32,
    height: u32,
    fps: u32,
    advertised: Option<&DshowAdvertisedVideoModes>,
) -> Vec<WindowsCameraCaptureAttempt> {
    let modes = match advertised.filter(|modes| !modes.is_empty()) {
        Some(advertised) => rank_windows_camera_modes(advertised, width, height, fps)
            .into_iter()
            .take(WINDOWS_CAMERA_EXPLICIT_MODE_RUNGS)
            .collect::<Vec<_>>(),
        None => windows_camera_mjpeg_capture_modes(width, height)
            .into_iter()
            .map(|(width, height)| DshowVideoMode {
                format: DshowModeFormat::Mjpeg,
                width,
                height,
                min_fps: f64::from(fps),
                max_fps: f64::from(fps),
                color_tagged: true,
                packets_refused: false,
            })
            .collect(),
    };
    let listed = advertised.is_some_and(|modes| !modes.is_empty());
    let mut attempts = modes
        .into_iter()
        .enumerate()
        .map(|(index, mode)| {
            let fps = mode.request_fps(fps);
            WindowsCameraCaptureAttempt::Mode {
                mode,
                fps,
                best_listed: listed && index == 0,
            }
        })
        .collect::<Vec<_>>();
    attempts.extend([
        WindowsCameraCaptureAttempt::ExactRate(fps),
        WindowsCameraCaptureAttempt::NegotiatedDefault,
    ]);
    attempts
}

/// What the DirectShow `-list_options true` probe learned about a camera.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq)]
enum WindowsDshowModeProbe {
    /// The camera listed its modes, possibly without any MJPEG.
    Modes(DshowAdvertisedVideoModes),
    /// No modes and no known cause: the ladder keeps every common mode.
    Unreadable,
    /// A failure no capture mode can fix; no attempt should be spawned.
    ModeIndependentError(String),
}

/// Classifies `-list_options true` output. A camera that lists only raw modes
/// (the UHD 620 field laptop's YUY2-only "HP HD Camera", the frame-server
/// C920) gets no MJPEG rung; a busy, missing or refused one gets no rung.
#[cfg(any(target_os = "windows", test))]
fn classify_windows_dshow_mode_probe(stderr: &str) -> WindowsDshowModeProbe {
    let modes = parse_dshow_advertised_video_modes(stderr);
    if !modes.is_empty() {
        return WindowsDshowModeProbe::Modes(modes);
    }
    match stderr
        .lines()
        .find(|line| windows_dshow_error_is_mode_independent(line))
    {
        Some(line) => WindowsDshowModeProbe::ModeIndependentError(line.trim().to_string()),
        None => WindowsDshowModeProbe::Unreadable,
    }
}

/// #1068 step 3: the modes each DirectShow camera advertised, by moniker, for
/// the life of the backend. The `-list_options` probe cost about 1.45 s of
/// every Windows camera start (C920 behind the Frame Server) while the ordered
/// lane waited; a camera's modes don't change while it stays plugged in. Only
/// a probe that listed modes is kept, and a start that finds no working mode
/// or hits a device error forgets the camera, so the next start probes again.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct DshowModeCache {
    modes: StdMutex<std::collections::HashMap<String, DshowAdvertisedVideoModes>>,
}

#[cfg(any(target_os = "windows", test))]
impl DshowModeCache {
    /// The camera's remembered modes, or the probe's answer (remembered when
    /// it listed modes). The flag says whether the probe was skipped.
    fn probe_through(
        &self,
        camera: &str,
        probe: impl FnOnce() -> WindowsDshowModeProbe,
    ) -> (WindowsDshowModeProbe, bool) {
        if let Some(modes) = self
            .modes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(camera)
            .cloned()
        {
            return (WindowsDshowModeProbe::Modes(modes), true);
        }
        let probed = probe();
        if let WindowsDshowModeProbe::Modes(modes) = &probed {
            self.modes
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(camera.to_string(), modes.clone());
        }
        (probed, false)
    }

    /// Drops the camera's modes; its next start probes again.
    fn forget(&self, camera: &str) -> bool {
        self.modes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(camera)
            .is_some()
    }
}

/// DirectShow failures no other capture mode can fix: retrying them only
/// burns the start budget.
#[cfg(any(target_os = "windows", test))]
fn windows_dshow_error_is_mode_independent(stderr: &str) -> bool {
    // Not "already in use": FFmpeg's dshow appends that hint to every
    // `Could not run graph`, whatever the cause, and a later rung can still
    // run.
    let stderr = stderr.to_ascii_lowercase();
    stderr.contains("access is denied")
        || stderr.contains("permission denied")
        || stderr.contains("could not find video device")
}

/// The Windows camera start ladder: explicit native modes, then the exact
/// rate in the default format, then whatever the driver negotiates.
///
/// The best mode the camera listed is not a guess the way a common MJPEG
/// size is: it reserves only the negotiated default's share, like the
/// exact-rate rung it replaces as the first try. The HP HD Camera (YUY2 only)
/// needs 1.6-2.8 s to its first frame; with the speculative reserve, a cold
/// 1.9 s mode probe left it 1.6 s and the start failed (issue #1271 field
/// check).
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowsCameraAttemptKind {
    BestListedMode,
    /// The mode the camera just sent packets in, now through FFmpeg's decoder.
    DecodedRetry,
    ExplicitMode,
    ExactRate,
    NegotiatedDefault,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsCameraAttemptKind {
    /// Start budget this attempt must leave for the attempts after it.
    fn reserve(self) -> Duration {
        match self {
            Self::ExplicitMode => WINDOWS_CAMERA_DEFAULT_FORMAT_RESERVE,
            Self::BestListedMode | Self::DecodedRetry | Self::ExactRate => {
                WINDOWS_CAMERA_NEGOTIATED_DEFAULT_RESERVE
            }
            Self::NegotiatedDefault => Duration::ZERO,
        }
    }
}

/// First-frame deadline for one attempt, or `None` to skip it. Every attempt
/// but the last leaves its kind's reserve of the start budget unspent. A
/// decoded retry is never skipped for it: the camera has shown that it opens
/// and sends in this mode, which no attempt after it has, so when both don't
/// fit the retry takes what is left.
#[cfg(any(target_os = "windows", test))]
fn windows_camera_attempt_first_frame_timeout(
    remaining: Duration,
    kind: WindowsCameraAttemptKind,
) -> Option<Duration> {
    let timeout = remaining
        .saturating_sub(kind.reserve())
        .min(WINDOWS_CAMERA_ATTEMPT_FIRST_FRAME_TIMEOUT);
    let has_fallback = kind != WindowsCameraAttemptKind::NegotiatedDefault;
    if timeout.is_zero() || (has_fallback && timeout < WINDOWS_CAMERA_MIN_EARLY_ATTEMPT) {
        return (kind == WindowsCameraAttemptKind::DecodedRetry && !remaining.is_zero())
            .then(|| remaining.min(WINDOWS_CAMERA_ATTEMPT_FIRST_FRAME_TIMEOUT));
    }
    Some(timeout)
}

fn camera_capture_target_dimensions(_layout: &LayoutSettings, video: &VideoSettings) -> (u32, u32) {
    // Capture geometry is LAYOUT-INVARIANT on purpose: always the full output
    // canvas, for every preset. The inset scenes used to capture a small
    // overlay box as an optimization, which made camera-only <-> screen+camera
    // the one preset pair whose capture boxes differed — so exactly those
    // switches force-restarted the camera (device power-cycles, renegotiation
    // garbage on screen; owner-reported through 0.9.64). The compositor's
    // scene math scales the full-size frame into any inset, capturing big and
    // scaling down only improves inset quality, and a preset switch can now
    // NEVER invalidate a running camera session. Only genuine output-canvas
    // changes (video preset/orientation) re-derive capture geometry.
    // Windows uses the same box (windows_camera_preview_output_dimensions).
    (video.width, video.height)
}

#[derive(Debug)]
enum NativeCameraStartup {
    Live {
        requested_width: u32,
        requested_height: u32,
        selected_format_width: u32,
        selected_format_height: u32,
        selected_format_min_fps: f64,
        selected_format_max_fps: f64,
        width: u32,
        height: u32,
        selected_fps: f64,
        message: Option<String>,
    },
    #[cfg_attr(target_os = "windows", allow(dead_code))] // macOS and Linux startups report it
    PermissionNeeded(String),
    #[cfg_attr(target_os = "windows", allow(dead_code))] // macOS and Linux startups report it
    DeviceMissing(String),
    Failed(String),
}

/// The Linux and Windows pipe readers and the plan 258 fixture camera: one
/// BGRA frame into the camera `FrameStore`, returning the next buffer.
fn publish_bgra_frame(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
) -> Vec<u8> {
    publish_bgra_frame_at(shared, width, height, bytes, Instant::now())
}

fn publish_bgra_frame_at(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    captured_at: Instant,
) -> Vec<u8> {
    let callback_started_at = Instant::now();
    let frame_len = bytes.len();
    let grey = camera_frames::pre_effect_bgra(shared, captured_at, (width, height), &bytes);
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.grey_tap.store(captured_at, grey);
    guard.record_pipe_frame_callback(callback_started_at);
    let now = Instant::now();
    guard.frames_captured = guard.frames_captured.saturating_add(1);
    guard.frames_in_window = guard.frames_in_window.saturating_add(1);
    let window_started = *guard.window_started_at.get_or_insert(now);
    let elapsed = window_started.elapsed();
    if elapsed >= Duration::from_millis(500) {
        guard.source_fps = Some(guard.frames_in_window as f64 / elapsed.as_secs_f64().max(0.001));
        guard.frames_in_window = 0;
        guard.window_started_at = Some(now);
    }
    let sequence = guard.frames_captured;
    // Plan 258 S3 (D2): with an effect on, the stage takes the frame and the
    // store only ever gets it processed or the cover.
    if guard.effect.is_armed() {
        let frame = effect_stage::EffectFrame {
            width,
            height,
            pixels: effect_stage::EffectPixels::Bytes(bytes),
        };
        let pending = effect_stage::on_armed_capture(&mut guard, frame, sequence, captured_at);
        let next_buffer = guard.frame_store.checkout_overwrite_buffer(frame_len);
        drop(guard);
        if let Some(pending) = pending {
            effect_stage::finish_cover(shared, pending);
        }
        return next_buffer;
    }
    guard.frame_store.publish_with_metadata(
        sequence,
        width,
        height,
        PreviewCameraPixelFormat::Bgra8,
        (),
        captured_at,
        bytes,
    );
    let next_buffer = guard.frame_store.checkout_overwrite_buffer(frame_len);
    let publish_ms = callback_started_at.elapsed().as_secs_f64() * 1000.0;
    guard
        .capture_timings
        .record_valid_frame(0.0, 0.0, publish_ms, frame_len as u64);
    next_buffer
}

/// Plan 255: what the SRT Camera's pacer publishes.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SrtPicture {
    /// The sender's picture: it takes the camera's background effect.
    Sender,
    /// Videorc's own still: never the camera's, so no effect hides its text.
    Still,
}

/// Plan 255: one SRT Camera frame or still from its pacer, counted like a
/// capture callback so cadence checks and recovery see a live camera.
/// False when an effect's stage took it: it reaches the store later.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn publish_srt_frame(
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    picture: SrtPicture,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    pixel_buffer: Option<crate::frame_store::RetainedPixelBuffer>,
) -> bool {
    let started_at = Instant::now();
    let grey = match (picture, pixel_buffer.as_ref()) {
        (SrtPicture::Still, _) => None,
        #[cfg(target_os = "macos")]
        (SrtPicture::Sender, Some(buffer)) => {
            camera_frames::pre_effect_grey(shared, started_at, (width, height), |max_side| {
                macos::grey_of_pixel_buffer(buffer.pixel_buffer(), max_side)
            })
        }
        (SrtPicture::Sender, _) => {
            camera_frames::pre_effect_bgra(shared, started_at, (width, height), &bytes)
        }
    };
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.grey_tap.store(started_at, grey);
    guard.record_pipe_frame_callback(started_at);
    guard.frames_captured = guard.frames_captured.saturating_add(1);
    guard.frames_in_window = guard.frames_in_window.saturating_add(1);
    let window_started = *guard.window_started_at.get_or_insert(started_at);
    let elapsed = window_started.elapsed();
    if elapsed >= Duration::from_millis(500) {
        guard.source_fps = Some(guard.frames_in_window as f64 / elapsed.as_secs_f64().max(0.001));
        guard.frames_in_window = 0;
        guard.window_started_at = Some(started_at);
    }
    let frame_bytes = bytes.len() as u64;
    let sequence = guard.frames_captured;
    if picture == SrtPicture::Sender && guard.effect.is_armed() {
        let pixels = match pixel_buffer {
            #[cfg(target_os = "macos")]
            Some(pixel_buffer) => effect_stage::EffectPixels::PixelBuffer(pixel_buffer),
            _ => effect_stage::EffectPixels::Bytes(bytes),
        };
        let frame = effect_stage::EffectFrame {
            width,
            height,
            pixels,
        };
        let pending = effect_stage::on_armed_capture(&mut guard, frame, sequence, started_at);
        drop(guard);
        if let Some(pending) = pending {
            effect_stage::finish_cover(shared, pending);
        }
        return false;
    }
    let frame = guard.frame_store.publish_with_source_handles(
        sequence,
        width,
        height,
        PreviewCameraPixelFormat::Bgra8,
        started_at,
        bytes,
        None,
        pixel_buffer,
    );
    if picture == SrtPicture::Still {
        frame.mark_camera_picture(crate::frame_store::CameraPicture::Safe);
    }
    let publish_ms = started_at.elapsed().as_secs_f64() * 1000.0;
    guard
        .capture_timings
        .record_valid_frame(0.0, 0.0, publish_ms, frame_bytes);
    true
}

/// Plan 255: the SRT Camera's waiting still, drawn once per text and
/// mirroring. The pacer still publishes it on every canvas tick, like any
/// camera frame: a camera frame older than 1 s is refreshed under a blocking
/// lock, one older than 2 s draws the placeholder, and capture health reads
/// a slower camera as starved, or stalled and worth a restart. So each tick
/// copies the drawn still into one of the store's recycled buffers instead
/// of allocating a new frame (3.7 MB at 1280×720).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
struct SrtStill {
    drawn: Option<((String, bool), Vec<u8>)>,
}

impl SrtStill {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn publish(
        &mut self,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
        (width, height): (u32, u32),
        text: &str,
        mirrored: bool,
        draw: impl FnOnce(&str, bool) -> Vec<u8>,
    ) {
        let stale = self
            .drawn
            .as_ref()
            .is_none_or(|((shown, flipped), _)| shown != text || *flipped != mirrored);
        if stale {
            self.drawn = Some(((text.to_string(), mirrored), draw(text, mirrored)));
        }
        let Some((_, still)) = self.drawn.as_ref() else {
            return;
        };
        let mut bytes = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .frame_store
            .checkout_overwrite_buffer(still.len());
        // Copied outside the lock: the compositor reads frames under it.
        bytes.copy_from_slice(still);
        publish_srt_frame(shared, SrtPicture::Still, width, height, bytes, None);
    }
}

/// Plan 258 S2: the fixture camera's capture loop. It draws the fixture at
/// the capture box and the requested rate and publishes each frame like a
/// pipe camera, until the stop channel fires or its sender drops.
fn run_fixture_camera_preview(
    spec: crate::camera_fixture::FixtureSpec,
    config: NativeCameraPreviewConfig,
    shared: Arc<StdMutex<PreviewCameraShared>>,
    stop_rx: std_mpsc::Receiver<()>,
    startup_tx: std_mpsc::Sender<NativeCameraStartup>,
) {
    let (width, height) = fixture_dimensions(&config);
    let renderer = crate::camera_fixture::FixtureRenderer::new(spec, width, height);
    run_fixture_frames(
        &config,
        &shared,
        &stop_rx,
        &startup_tx,
        renderer.frame_len(),
        format!(
            "{} (plan 258 S2)",
            crate::camera_fixture::FIXTURE_CAMERA_NAME
        ),
        |elapsed, _, buffer| renderer.render_into(elapsed.as_secs_f64(), buffer),
    );
}

fn run_numbered_fixture_preview(
    number: usize,
    config: NativeCameraPreviewConfig,
    shared: Arc<StdMutex<PreviewCameraShared>>,
    stop_rx: std_mpsc::Receiver<()>,
    startup_tx: std_mpsc::Sender<NativeCameraStartup>,
) {
    let (width, height) = fixture_dimensions(&config);
    let renderer = crate::camera_fixture::NumberedFixtureRenderer::new(number, width, height);
    if let Some(delay) = crate::camera_fixture::fixture_delay(number) {
        let every = Duration::from_secs(1) / config.video.fps.clamp(1, 120);
        std::thread::sleep(crate::camera_fixture::before_first_clapping_frame(
            Instant::now(),
            delay,
            every,
        ));
    }
    run_fixture_frames(
        &config,
        &shared,
        &stop_rx,
        &startup_tx,
        renderer.frame_len(),
        format!("Fixture camera {number} (plan 279 M2b)"),
        |_, frame, buffer| {
            renderer.render_into(frame, buffer);
            // Plan 279 M8: the hands, as they were `delay` ago.
            if let Some(delay) = crate::camera_fixture::fixture_delay(number)
                && let Some(shown) = Instant::now().checked_sub(delay)
            {
                renderer.clap_into(crate::camera_fixture::since_clap(shown), buffer);
            }
        },
    );
}

fn fixture_dimensions(config: &NativeCameraPreviewConfig) -> (u32, u32) {
    let (width, height) = camera_capture_target_dimensions(&config.layout, &config.video);
    (width.max(2), height.max(2))
}

/// The fixture cameras' capture thread: draw, publish, keep the cadence.
fn run_fixture_frames(
    config: &NativeCameraPreviewConfig,
    shared: &Arc<StdMutex<PreviewCameraShared>>,
    stop_rx: &std_mpsc::Receiver<()>,
    startup_tx: &std_mpsc::Sender<NativeCameraStartup>,
    frame_len: usize,
    label: String,
    render: impl Fn(Duration, u64, &mut Vec<u8>),
) {
    let (width, height) = fixture_dimensions(config);
    let fps = config.video.fps.clamp(1, 120);
    // In production fixture cameras have `NonUsb` topology (no reservation).
    // M4 integration tests may inject a fake USB topology via
    // `state.camera_topology` to exercise end-to-end pool planning & guards.
    let (selected_width, selected_height, selected_fps, reservation_guard) =
        if config.bandwidth.topology != crate::camera_topology::CameraBusTopology::NonUsb {
            let modes = vec![
                crate::camera_topology::CameraModeSpec {
                    width: width.max(1920),
                    height: height.max(1080),
                    fps,
                    format: crate::camera_topology::CameraPixelFormat::Mjpeg,
                },
                crate::camera_topology::CameraModeSpec {
                    width: 1280,
                    height: 720,
                    fps,
                    format: crate::camera_topology::CameraPixelFormat::Mjpeg,
                },
                crate::camera_topology::CameraModeSpec {
                    width: 640,
                    height: 480,
                    fps,
                    format: crate::camera_topology::CameraPixelFormat::Mjpeg,
                },
            ];
            let (plan, guard) = config.bandwidth.reservations.plan_and_reserve(
                config.bandwidth.slot_id,
                config.camera_id.clone(),
                config.bandwidth.topology.clone(),
                (width, height),
                None,
                1.0,
                fps,
                modes,
                config.bandwidth.configured_peers.clone(),
            );
            match plan {
                crate::camera_topology::PlannedCameraMode::Planned {
                    rungs,
                    full_mode,
                    reason,
                    ..
                } => {
                    set_shared_bandwidth_status(shared, reason, full_mode.map(Into::into));
                    set_shared_planned_rung_count(shared, rungs.len());
                    if let Some(primary) = rungs.first() {
                        (primary.width, primary.height, primary.fps, guard)
                    } else {
                        (width, height, fps, guard)
                    }
                }
                crate::camera_topology::PlannedCameraMode::Unconstrained { .. } => {
                    (width, height, fps, guard)
                }
            }
        } else {
            (width, height, fps, None)
        };
    #[cfg(test)]
    if matches!(
        &config.bandwidth.topology,
        crate::camera_topology::CameraBusTopology::Usb {
            port_path: Some(path),
            ..
        } if path == "test-refuse-usb-full"
            || path.strip_prefix("test-room-for-").is_some_and(|room| {
                let peers = config.bandwidth.reservations.open_peer_ids_for_topology(
                    &config.bandwidth.topology,
                    config.bandwidth.slot_id,
                );
                peers.len() >= room.parse::<usize>().unwrap()
            })
    ) {
        let open_peer_ids = config
            .bandwidth
            .reservations
            .open_peer_ids_for_topology(&config.bandwidth.topology, config.bandwidth.slot_id);
        set_shared_bandwidth_status(
            shared,
            Some(videorc_protocol::cameras::PoolCameraReason::UsbFull {
                other_camera_ids: open_peer_ids,
                suspected: false,
            }),
            None,
        );
        drop(reservation_guard);
        let _ = startup_tx.send(NativeCameraStartup::Failed(
            "USB bandwidth exhausted (test fixture).".to_string(),
        ));
        return;
    }
    let mut buffer = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frame_store
        .checkout_overwrite_buffer(frame_len);
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let started = Instant::now();
    let mut next = started;
    let mut frame = 0u64;
    loop {
        render(started.elapsed(), frame, &mut buffer);
        buffer = publish_bgra_frame(shared, width, height, buffer);
        if frame == 0 {
            if let Some(guard) = reservation_guard.as_ref() {
                guard.mark_delivered();
            }
            let _ = startup_tx.send(NativeCameraStartup::Live {
                requested_width: width,
                requested_height: height,
                selected_format_width: selected_width,
                selected_format_height: selected_height,
                selected_format_min_fps: f64::from(selected_fps),
                selected_format_max_fps: f64::from(selected_fps),
                width,
                height,
                selected_fps: f64::from(selected_fps),
                message: Some(format!(
                    "{label} at {selected_width}x{selected_height}@{selected_fps}."
                )),
            });
        }
        frame += 1;
        // Keep the cadence; after a stall, resume from now instead of bursting.
        next += interval;
        let now = Instant::now();
        if next < now {
            next = now;
        }
        match stop_rx.recv_timeout(next - now) {
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_native_camera_preview(
    config: NativeCameraPreviewConfig,
    shared: Arc<StdMutex<PreviewCameraShared>>,
    stop_rx: std_mpsc::Receiver<()>,
    startup_tx: std_mpsc::Sender<NativeCameraStartup>,
) {
    let _ = config.ffmpeg_path.as_str();

    if crate::srt_camera::is_srt_camera_id(&config.camera_id) {
        srt::run_srt_camera_preview(&config, shared, stop_rx, startup_tx);
        return;
    }

    // Plan 279 M2b: a numbered fixture camera.
    if let Some(number) = crate::camera_fixture::numbered_fixture(&config.unique_id) {
        if crate::camera_fixture::numbered_fixture_is_listed(number) {
            run_numbered_fixture_preview(number, config, shared, stop_rx, startup_tx);
        } else {
            let _ = startup_tx.send(NativeCameraStartup::DeviceMissing(format!(
                "Fixture camera {number} needs {} in a debug build.",
                crate::camera_fixture::FIXTURE_CAMERAS_ENV
            )));
        }
        return;
    }

    // Plan 258 S2: the dev-only fixture camera stands in for the device.
    if crate::camera_fixture::is_fixture_unique_id(&config.unique_id) {
        match crate::camera_fixture::active_fixture() {
            Some((_, spec)) => {
                run_fixture_camera_preview(spec.clone(), config, shared, stop_rx, startup_tx)
            }
            None => {
                let _ = startup_tx.send(NativeCameraStartup::DeviceMissing(format!(
                    "{} needs {} pointing at its fixture in a debug build.",
                    crate::camera_fixture::FIXTURE_CAMERA_NAME,
                    crate::camera_fixture::FIXTURE_CAMERA_ENV
                )));
            }
        }
        return;
    }

    #[cfg(target_os = "macos")]
    macos::run_native_camera_preview(config, shared, stop_rx, startup_tx);

    #[cfg(target_os = "windows")]
    {
        windows::run_native_camera_preview(config, shared, stop_rx, startup_tx);
    }

    #[cfg(target_os = "linux")]
    {
        linux::run_native_camera_preview(config, shared, stop_rx, startup_tx);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = config;
        let _ = shared;
        let _ = stop_rx;
        let _ = startup_tx.send(NativeCameraStartup::Failed(
            "Native camera preview is only available on macOS, Windows and Linux.".to_string(),
        ));
    }
}

/// Plan 255: the SRT Camera. No device and no camera grant: the listener
/// and the pacer run for exactly as long as this camera session (D16).
mod srt {
    use super::*;

    pub fn run_srt_camera_preview(
        config: &NativeCameraPreviewConfig,
        camera: Arc<StdMutex<PreviewCameraShared>>,
        stop_rx: std_mpsc::Receiver<()>,
        startup_tx: std_mpsc::Sender<NativeCameraStartup>,
    ) {
        #[cfg(target_os = "macos")]
        {
            use crate::srt_camera::apple_decode::{DecodedFrame, VideoToolboxDecoder, copy_bgra};
            use crate::srt_camera::camera::{CameraState, Shared};
            use crate::srt_camera::still::{STILL_HEIGHT, STILL_WIDTH, render_still};
            use std::sync::atomic::{AtomicBool, Ordering};

            let fps = config.video.fps.clamp(1, 120);
            let stop = Arc::new(AtomicBool::new(false));
            let shared: Shared<DecodedFrame> = Arc::new(StdMutex::new(CameraState::default()));
            let receiver = {
                let shared = Arc::clone(&shared);
                let stop = Arc::clone(&stop);
                thread::Builder::new()
                    .name("videorc-srt-camera".to_string())
                    .spawn(move || {
                        // A panic in the receiver must not leave a dead
                        // port behind a "Waiting" still: start it again.
                        loop {
                            let receiver = crate::srt_camera::camera::Receiver::new(
                                VideoToolboxDecoder::default(),
                            );
                            // A development tap on the decoded frames, when set.
                            #[cfg(debug_assertions)]
                            let receiver = match crate::srt_camera::frame_tap::FrameTap::from_env()
                            {
                                Some(mut tap) => {
                                    receiver.with_frame_hook(Box::new(move |frame, meta| {
                                        tap.on_frame(frame, meta)
                                    }))
                                }
                                None => receiver,
                            };
                            let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
                            let run =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    crate::srt_camera::camera::receive_loop(
                                        receiver,
                                        Arc::clone(&shared),
                                        Arc::clone(&stop),
                                    );
                                }));
                            if run.is_ok() || stop.load(Ordering::Acquire) {
                                break;
                            }
                            tracing::error!("[srt-camera] the receiver panicked; it starts again");
                            let mut state = shared
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            state.listening = false;
                            state.tracker.on_sender_left();
                            drop(state);
                            thread::sleep(Duration::from_secs(1));
                        }
                    })
            };
            let Ok(receiver) = receiver else {
                let _ = startup_tx.send(NativeCameraStartup::Failed(
                    "The SRT Camera could not start its receiver.".to_string(),
                ));
                return;
            };
            {
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    let _ = stop_rx.recv();
                    stop.store(true, Ordering::Release);
                });
            }
            let _ = startup_tx.send(NativeCameraStartup::Live {
                requested_width: STILL_WIDTH,
                requested_height: STILL_HEIGHT,
                selected_format_width: STILL_WIDTH,
                selected_format_height: STILL_HEIGHT,
                selected_format_min_fps: f64::from(fps),
                selected_format_max_fps: f64::from(fps),
                width: STILL_WIDTH,
                height: STILL_HEIGHT,
                selected_fps: f64::from(fps),
                message: Some(
                    "SRT Camera: the sender picks the size and rate; Videorc fits them to the canvas."
                        .to_string(),
                ),
            });
            let mut still = super::SrtStill::default();
            // Frames in a row whose pixels could not be read: one warning per
            // streak, as a readable frame resets it.
            let mut unreadable = 0_u32;
            crate::srt_camera::camera::pace_loop(
                shared,
                Arc::clone(&stop),
                fps,
                |frame: &DecodedFrame| {
                    // Plan 260 S1.8c: while a room keeps the camera (the
                    // backend publishes it), the frames keep their CPU bytes.
                    let zero_copy = should_skip_camera_capture_cpu_copy(true)
                        && !crate::room_camera_source::kept_for_room();
                    let bytes = if zero_copy {
                        Vec::new()
                    } else {
                        match copy_bgra(frame) {
                            Some(bytes) => {
                                unreadable = 0;
                                bytes
                            }
                            None => {
                                if unreadable == 0 {
                                    tracing::warn!(
                                        "[srt-camera] a frame's pixels could not be read"
                                    );
                                }
                                unreadable += 1;
                                return false;
                            }
                        }
                    };
                    super::publish_srt_frame(
                        &camera,
                        super::SrtPicture::Sender,
                        frame.width,
                        frame.height,
                        bytes,
                        zero_copy.then(|| frame.pixel_buffer.clone()),
                    )
                },
                |text: &str| {
                    let mirrored = crate::srt_camera::scene_mirrors_camera();
                    still.publish(
                        &camera,
                        (STILL_WIDTH, STILL_HEIGHT),
                        text,
                        mirrored,
                        |text, mirrored| render_still(STILL_WIDTH, STILL_HEIGHT, text, mirrored),
                    );
                },
            );
            let _ = receiver.join();
            crate::srt_camera::camera_session_ended();
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (config, camera, stop_rx);
            let _ = startup_tx.send(NativeCameraStartup::Failed(
                "The SRT Camera is not available on this computer.".to_string(),
            ));
        }
    }
}

/// Linux V4L2 capture uses mmap for MJPEG and YUYV, with an owned FFmpeg
/// child as the fallback. Plan 257 S2: the preview asks
/// for one of the camera's own modes (`-input_format`, size, rate) and pipes
/// it at its native size and shape, its long side capped at the canvas's
/// long side and never enlarged (`camera_capture::camera_capture_box`);
/// the compositor scales it like any other camera frame. The capture box
/// stays the full canvas (`camera_capture_target_dimensions`), so a layout
/// switch never restarts the device.
#[cfg(target_os = "linux")]
mod linux {
    use std::io::{self, Read};
    use std::os::fd::AsRawFd;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::linux_v4l2_camera::{
        V4l2CaptureRequest, V4l2Mode, V4l2StartFailure, cached_v4l2_modes, choose_v4l2_mode,
        classify_v4l2_failure, forget_v4l2_modes, fourcc_label, largest_v4l2_size, native,
        v4l2_preview_ffmpeg_args,
    };
    use crate::process_job::spawn_owned_std;

    pub(super) enum Attempt {
        ProducedFrames,
        Stopped,
        FailedBeforeFirstFrame(String),
    }

    /// The size an attempt pipes at: a listed mode keeps its own size and
    /// shape, its long side capped at the canvas's long side
    /// (`camera_capture_box`); the fallbacks don't know the mode the driver
    /// will pick, so they keep the canvas shape, turned like the camera's
    /// largest listed mode and shrunk to it (the Windows rule, issue #1271).
    pub(super) fn linux_camera_attempt_output(
        request: &V4l2CaptureRequest,
        target: (u32, u32),
        modes: Option<&[V4l2Mode]>,
    ) -> (u32, u32) {
        match request {
            V4l2CaptureRequest::Mode(mode) => {
                crate::camera_capture::camera_capture_box(target, mode.width, mode.height)
            }
            V4l2CaptureRequest::Size { .. } | V4l2CaptureRequest::DeviceDefault => {
                camera_fallback_capture_box(target, modes.and_then(largest_v4l2_size))
            }
        }
    }

    pub(super) fn v4l2_mode_to_spec(
        mode: &V4l2Mode,
        target_fps: u32,
    ) -> crate::camera_topology::CameraModeSpec {
        let fps = if mode.max_fps.is_finite() && mode.max_fps > 0.0 {
            (mode.max_fps.round() as u32).clamp(1, target_fps.max(1))
        } else {
            target_fps.max(1)
        };
        crate::camera_topology::CameraModeSpec {
            width: mode.width,
            height: mode.height,
            fps,
            format: crate::camera_topology::CameraPixelFormat::from_fourcc(
                &mode.fourcc.to_le_bytes(),
            ),
        }
    }

    /// Plan 279 M4 (#3437 5-point rule): extracts only the step-down rungs
    /// after rung 0 (ending at the smallest useful compressed mode) for use
    /// AFTER a real Linux `ENOSPC` bus refusal. Every camera still starts on
    /// today's normal first try (`linux_camera_attempts(...)[0]`).
    pub(super) fn linux_bus_step_down_attempts(
        modes: Option<&[V4l2Mode]>,
        plan: &crate::camera_topology::PlannedCameraMode,
        first_attempt: Option<&V4l2CaptureRequest>,
    ) -> Vec<V4l2CaptureRequest> {
        let crate::camera_topology::PlannedCameraMode::Planned { rungs, .. } = plan else {
            return Vec::new();
        };
        let Some(modes) = modes.filter(|m| !m.is_empty()) else {
            return Vec::new();
        };
        let mut step_downs = Vec::new();
        for rung in rungs.iter().skip(1) {
            if let Some(matched) = modes
                .iter()
                .filter(|mode| {
                    crate::linux_v4l2_camera::ffmpeg_input_format(mode.fourcc).is_some()
                        && mode.width == rung.width
                        && mode.height == rung.height
                        && crate::camera_topology::CameraPixelFormat::from_fourcc(
                            &mode.fourcc.to_le_bytes(),
                        ) == rung.format
                })
                .max_by_key(|mode| {
                    (
                        mode.max_fps + 0.5 >= f64::from(rung.fps),
                        (mode.max_fps * 100.0) as u64,
                    )
                })
            {
                let req = V4l2CaptureRequest::Mode(*matched);
                if first_attempt != Some(&req) && !step_downs.contains(&req) {
                    step_downs.push(req);
                }
            }
        }
        step_downs
    }

    /// The start ladder: the camera's own mode when it lists one, then the
    /// canvas size at the session rate (the driver settles on its nearest
    /// mode), then the device default.
    pub(super) fn linux_camera_attempts(
        target: (u32, u32),
        fps: u32,
        modes: Option<&[V4l2Mode]>,
    ) -> Vec<V4l2CaptureRequest> {
        let mut attempts = Vec::new();
        if let Some(mode) = modes.and_then(|modes| choose_v4l2_mode(modes, target, fps)) {
            attempts.push(V4l2CaptureRequest::Mode(mode));
        }
        // Asked in the orientation of the camera's own modes: a landscape
        // camera has no 1080x1920 size for the driver to settle near.
        let (width, height) = match modes.and_then(largest_v4l2_size) {
            Some(largest) => crate::camera_capture::orient_like(target, largest),
            None => target,
        };
        attempts.push(V4l2CaptureRequest::Size { width, height, fps });
        attempts.push(V4l2CaptureRequest::DeviceDefault);
        attempts
    }

    pub fn run_native_camera_preview(
        config: NativeCameraPreviewConfig,
        shared: Arc<StdMutex<PreviewCameraShared>>,
        stop_rx: std_mpsc::Receiver<()>,
        startup_tx: std_mpsc::Sender<NativeCameraStartup>,
    ) {
        let target = camera_capture_target_dimensions(&config.layout, &config.video);
        let fps = config.video.fps.clamp(1, 120);

        let Some(stop_flag) = StopFlag::claim(&config.unique_id, stop_rx) else {
            let _ = startup_tx.send(NativeCameraStartup::Failed(format!(
                "A previous camera capture still owns {}.",
                config.unique_id
            )));
            return;
        };

        let probe_started_at = Instant::now();
        let modes = match cached_v4l2_modes(&config.unique_id) {
            Ok(modes) => {
                tracing::info!(
                    camera = %config.unique_id,
                    probe_ms = probe_started_at.elapsed().as_millis() as u64,
                    "[camera-modes] V4L2 lists {} mode(s): {}",
                    modes.len(),
                    modes
                        .iter()
                        .map(|mode| format!(
                            "{} {}x{}@{:.0}",
                            fourcc_label(mode.fourcc),
                            mode.width,
                            mode.height,
                            mode.max_fps
                        ))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                Some(modes)
            }
            Err(error) => {
                tracing::warn!(
                    camera = %config.unique_id,
                    "[camera-modes] V4L2 mode probe failed; negotiating instead: {error}"
                );
                None
            }
        };

        // Plan 279 M4: serialize bucket claims and build planned rungs before
        // opening the camera. `reservation_guard` stays alive for the whole
        // session and releases automatically when the thread exits.
        let available_specs: Vec<crate::camera_topology::CameraModeSpec> = modes
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|mode| {
                crate::linux_v4l2_camera::ffmpeg_input_format(mode.fourcc).is_some()
                    && mode.width > 0
                    && mode.height > 0
            })
            .map(|mode| v4l2_mode_to_spec(mode, fps))
            .filter(|spec| spec.format.is_supported_for_planning())
            .collect();
        let (plan, reservation_guard) = config.bandwidth.reservations.plan_and_reserve(
            config.bandwidth.slot_id,
            config.camera_id.clone(),
            config.bandwidth.topology.clone(),
            target,
            None,
            1.0,
            fps,
            available_specs,
            config.bandwidth.configured_peers.clone(),
        );
        let shared_bucket = matches!(
            plan,
            crate::camera_topology::PlannedCameraMode::Planned { .. }
        );
        if let crate::camera_topology::PlannedCameraMode::Planned { rungs, .. } = &plan {
            set_shared_planned_rung_count(&shared, rungs.len());
        }
        let planned_full_mode = match &plan {
            crate::camera_topology::PlannedCameraMode::Planned { full_mode, .. } => *full_mode,
            crate::camera_topology::PlannedCameraMode::Unconstrained { .. } => None,
        };
        let side = match &config.bandwidth.topology {
            crate::camera_topology::CameraBusTopology::Usb { side, .. } => match side {
                crate::camera_topology::UsbSide::Unknown => crate::camera_topology::UsbSide::Usb2,
                other => *other,
            },
            _ => crate::camera_topology::UsbSide::Unknown,
        };

        // Every rung shares ONE start time limit (LINUX_CAMERA_START_BUDGET):
        // first try is always today's normal mode; real ENOSPC switches to bus
        // step-down rungs (ending at 640x360), while any non-refusal error
        // continues with today's normal Size / DeviceDefault tries.
        let start_deadline = Instant::now() + LINUX_CAMERA_START_BUDGET;
        let normal_attempts = linux_camera_attempts(target, fps, modes.as_deref());
        let step_down_attempts =
            linux_bus_step_down_attempts(modes.as_deref(), &plan, normal_attempts.first());
        let mut last_native_errno: Option<i32> = None;
        let last_attempt_was_bus_refusal = std::cell::Cell::new(false);
        let outcome = run_linux_camera_ladder_adaptive(
            &config.unique_id,
            &normal_attempts,
            &step_down_attempts,
            target,
            modes.as_deref(),
            start_deadline,
            Instant::now,
            || stop_flag.is_stopped(),
            |request, output, first_frame_timeout, later_rungs| {
                last_native_errno = None;
                last_attempt_was_bus_refusal.set(false);
                if shared_bucket && let V4l2CaptureRequest::Mode(mode) = request {
                    let spec = v4l2_mode_to_spec(mode, fps);
                    let mbps = crate::camera_topology::estimate_mode_bandwidth_mbps(spec, side);
                    let full_mbps = planned_full_mode
                        .map(|m| crate::camera_topology::estimate_mode_bandwidth_mbps(m, side))
                        .unwrap_or(mbps);
                    if let (Some(guard), Some(bucket)) =
                        (&reservation_guard, config.bandwidth.topology.bucket_key())
                    {
                        guard.update(config.camera_id.clone(), bucket, mbps, full_mbps);
                    }
                    let mut peers = config
                        .bandwidth
                        .topology
                        .bucket_key()
                        .map(|bucket| {
                            config
                                .bandwidth
                                .reservations
                                .open_peers_in_bucket(&bucket, config.bandwidth.slot_id)
                        })
                        .unwrap_or_default();
                    for peer in &config.bandwidth.configured_peers {
                        if !peers.iter().any(|p| p.camera_id == peer.camera_id) {
                            peers.push(peer.clone());
                        }
                    }
                    let reason = crate::camera_topology::usb_shared_reason_for_mode(
                        &config.bandwidth.topology,
                        planned_full_mode,
                        spec,
                        &peers,
                    );
                    set_shared_bandwidth_status(&shared, reason, planned_full_mode.map(Into::into));
                }
                let Some(frame_len) = (output.0 as usize)
                    .checked_mul(output.1 as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                else {
                    let _ = startup_tx.send(NativeCameraStartup::Failed(
                        "Linux camera preview dimensions are too large.".to_string(),
                    ));
                    return Attempt::Stopped;
                };
                let attempt_outcome = run_attempt(
                    &config,
                    &shared,
                    &startup_tx,
                    &stop_flag,
                    request,
                    shared_bucket,
                    &mut last_native_errno,
                    AttemptSettings {
                        target,
                        output,
                        fps,
                        frame_len,
                        first_frame_timeout,
                        start_deadline,
                        later_rungs,
                    },
                );
                if matches!(attempt_outcome, Attempt::ProducedFrames)
                    && let Some(guard) = reservation_guard.as_ref()
                {
                    guard.mark_delivered();
                }
                let is_bus_refusal = shared_bucket
                    && last_native_errno.is_some_and(|errno| {
                        let open_peer_ids =
                            config.bandwidth.reservations.open_peer_ids_for_topology(
                                &config.bandwidth.topology,
                                config.bandwidth.slot_id,
                            );
                        let evidence =
                            crate::camera_topology::CameraStartFailureEvidence::LinuxStreamOnErrno(
                                errno,
                            );
                        let action = crate::camera_topology::classify_bus_full_start_failure(
                            evidence,
                            &config.bandwidth.topology,
                            &open_peer_ids,
                        );
                        !matches!(
                            action,
                            crate::camera_topology::BusFailureAction::NotBusBandwidth
                        )
                    });
                last_attempt_was_bus_refusal.set(is_bus_refusal);
                attempt_outcome
            },
            || last_attempt_was_bus_refusal.get(),
        );
        drop(reservation_guard);
        let Err(last_stderr) = outcome else {
            return;
        };
        if shared_bucket
            && last_attempt_was_bus_refusal.get()
            && let Some(errno) = last_native_errno
        {
            let open_peer_ids = config
                .bandwidth
                .reservations
                .open_peer_ids_for_topology(&config.bandwidth.topology, config.bandwidth.slot_id);
            if let crate::camera_topology::BusFailureAction::StepDownOrUsbFull(reason) =
                crate::camera_topology::classify_bus_full_start_failure(
                    crate::camera_topology::CameraStartFailureEvidence::LinuxStreamOnErrno(errno),
                    &config.bandwidth.topology,
                    &open_peer_ids,
                )
            {
                set_shared_bandwidth_status(
                    &shared,
                    Some(reason),
                    planned_full_mode.map(Into::into),
                );
            }
        }
        // The modes may be what failed (another driver, a replugged
        // device): probe again next time.
        forget_v4l2_modes(Some(&config.unique_id));
        let _ = startup_tx.send(
            match classify_v4l2_failure(&config.unique_id, &last_stderr) {
                V4l2StartFailure::PermissionNeeded(message) => {
                    NativeCameraStartup::PermissionNeeded(message)
                }
                V4l2StartFailure::DeviceMissing(message) => {
                    NativeCameraStartup::DeviceMissing(message)
                }
                V4l2StartFailure::Failed(message) => NativeCameraStartup::Failed(message),
            },
        );
    }

    fn record_budget_exhausted(last_stderr: String, request: &V4l2CaptureRequest) -> String {
        let note = format!(
            "start budget of {} s spent before {request:?}",
            LINUX_CAMERA_START_BUDGET.as_secs()
        );
        if last_stderr.trim().is_empty() {
            note
        } else {
            // Preserve the more specific earlier failure as the final non-empty
            // line so `classify_v4l2_failure` surfaces it instead of the budget note.
            format!("{note}\n{last_stderr}")
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(test), allow(dead_code))]
    fn run_linux_camera_ladder<F>(
        device: &str,
        attempts: &[V4l2CaptureRequest],
        target: (u32, u32),
        modes: Option<&[V4l2Mode]>,
        start_deadline: Instant,
        now: impl FnMut() -> Instant,
        is_stopped: impl FnMut() -> bool,
        run_rung: F,
    ) -> Result<(), String>
    where
        F: FnMut(&V4l2CaptureRequest, (u32, u32), Duration, usize) -> Attempt,
    {
        run_linux_camera_ladder_adaptive(
            device,
            attempts,
            &[],
            target,
            modes,
            start_deadline,
            now,
            is_stopped,
            run_rung,
            || false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_linux_camera_ladder_adaptive<F>(
        device: &str,
        normal_attempts: &[V4l2CaptureRequest],
        step_down_attempts: &[V4l2CaptureRequest],
        target: (u32, u32),
        modes: Option<&[V4l2Mode]>,
        start_deadline: Instant,
        mut now: impl FnMut() -> Instant,
        mut is_stopped: impl FnMut() -> bool,
        mut run_rung: F,
        mut last_was_bus_refusal: impl FnMut() -> bool,
    ) -> Result<(), String>
    where
        F: FnMut(&V4l2CaptureRequest, (u32, u32), Duration, usize) -> Attempt,
    {
        let mut normal = std::collections::VecDeque::from(normal_attempts.to_vec());
        let mut step_downs = std::collections::VecDeque::from(step_down_attempts.to_vec());
        let mut on_bus_step_down = false;
        let mut last_stderr = String::new();
        loop {
            if is_stopped() {
                return Ok(());
            }
            let (request, later_rungs) = if on_bus_step_down {
                let Some(req) = step_downs.pop_front() else {
                    break;
                };
                (req, step_downs.len())
            } else {
                let Some(req) = normal.pop_front() else {
                    break;
                };
                (req, normal.len())
            };
            let remaining = start_deadline.saturating_duration_since(now());
            if remaining < LINUX_CAMERA_MIN_ATTEMPT {
                last_stderr = record_budget_exhausted(last_stderr, &request);
                break;
            }
            let Some(first_frame_timeout) =
                linux_camera_rung_first_frame_timeout(remaining, later_rungs)
            else {
                // Keep the remaining budget for later rungs (notably DeviceDefault).
                tracing::warn!(
                    camera = %device,
                    remaining_ms = remaining.as_millis() as u64,
                    "Skipping {request:?} to preserve startup budget for later fallback rungs"
                );
                continue;
            };
            let output = linux_camera_attempt_output(&request, target, modes);
            match run_rung(&request, output, first_frame_timeout, later_rungs) {
                Attempt::ProducedFrames | Attempt::Stopped => return Ok(()),
                Attempt::FailedBeforeFirstFrame(stderr) => {
                    tracing::warn!(
                        camera = %device,
                        "Linux camera preview attempt {request:?} produced no frame: {}",
                        stderr
                            .lines()
                            .rev()
                            .find(|line| !line.trim().is_empty())
                            .unwrap_or("")
                    );
                    let fatal = matches!(
                        classify_v4l2_failure(device, &stderr),
                        V4l2StartFailure::PermissionNeeded(_) | V4l2StartFailure::DeviceMissing(_)
                    );
                    last_stderr = stderr;
                    if fatal {
                        break;
                    }
                    let bus_refusal = last_was_bus_refusal();
                    if bus_refusal && !on_bus_step_down && !step_downs.is_empty() {
                        on_bus_step_down = true;
                    } else if !bus_refusal && on_bus_step_down {
                        on_bus_step_down = false;
                    }
                }
            }
        }
        Err(last_stderr)
    }

    // Either capture loop polls Stop at least every 50 ms. Share the receiver
    // with the decoder so it can also observe Stop just before publication.
    // An unplug or failed start leaves no thread blocked waiting for Stop.
    struct StopFlag {
        stopped: AtomicBool,
        rx: StdMutex<std_mpsc::Receiver<()>>,
    }

    impl StopFlag {
        // A timed-out worker may still be inside STREAMON or STREAMOFF when
        // a new preview starts. Its Arc keeps this device reserved until exit.
        fn claim(path: &str, rx: std_mpsc::Receiver<()>) -> Option<Arc<Self>> {
            use std::collections::HashMap;
            use std::path::PathBuf;
            use std::sync::{LazyLock, Weak};
            static OWNERS: LazyLock<StdMutex<HashMap<PathBuf, Weak<StopFlag>>>> =
                LazyLock::new(StdMutex::default);
            let path = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
            let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
            owners.retain(|_, worker| worker.strong_count() > 0);
            let std::collections::hash_map::Entry::Vacant(entry) = owners.entry(path) else {
                return None;
            };
            let owner = Arc::new(Self {
                stopped: AtomicBool::new(false),
                rx: StdMutex::new(rx),
            });
            entry.insert(Arc::downgrade(&owner));
            Some(owner)
        }

        fn is_stopped(&self) -> bool {
            if self.stopped.load(Ordering::Acquire) {
                return true;
            }
            let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(rx.try_recv(), Err(std_mpsc::TryRecvError::Empty)) {
                self.stopped.store(true, Ordering::Release);
            }
            self.stopped.load(Ordering::Acquire)
        }
    }

    #[derive(Clone, Copy)]
    struct AttemptSettings {
        target: (u32, u32),
        output: (u32, u32),
        fps: u32,
        frame_len: usize,
        first_frame_timeout: Duration,
        start_deadline: Instant,
        later_rungs: usize,
    }

    fn ffmpeg_first_frame_deadline(
        now: Instant,
        timeout: Duration,
        native_elapsed: Option<Duration>,
        start_deadline: Instant,
        later_rungs: usize,
    ) -> Option<Instant> {
        let reserve = LINUX_CAMERA_LATER_RUNG_RESERVE.saturating_mul(later_rungs as u32);
        let available = start_deadline
            .saturating_duration_since(now)
            .saturating_sub(reserve);
        let cap = match native_elapsed {
            Some(elapsed) => timeout.saturating_sub(elapsed).max(timeout / 2),
            None => timeout,
        };
        let window = cap.min(available);
        (window >= LINUX_CAMERA_MIN_ATTEMPT).then(|| now + window)
    }

    // Ok ends the rung. An error permits fallback only after the worker
    // has released Capture, including any blocking STREAMOFF and close.
    fn try_native_capture(
        device: String,
        mode: V4l2Mode,
        settings: AttemptSettings,
        shared: Arc<StdMutex<PreviewCameraShared>>,
        startup_tx: &std_mpsc::Sender<NativeCameraStartup>,
        stop_flag: &Arc<StopFlag>,
    ) -> io::Result<Attempt> {
        let native_deadline =
            (Instant::now() + settings.first_frame_timeout / 2).min(settings.start_deadline);
        let race = Arc::new(FirstFrameRace::default());
        let worker_race = Arc::clone(&race);
        let worker_stop = Arc::clone(stop_flag);
        let startup_tx = startup_tx.clone();
        let (released_tx, released_rx) = std_mpsc::channel();
        let worker = thread::Builder::new()
            .name("v4l2-capture".into())
            .spawn(move || {
                let cancelled = || worker_stop.is_stopped() || worker_race.timed_out();
                let run = || {
                    if cancelled() || Instant::now() >= native_deadline {
                        return Ok(());
                    }
                    let capture = native::Capture::open(&device, mode, settings.fps)?;
                    if cancelled() || Instant::now() >= native_deadline {
                        return Ok(());
                    }
                    let rate = CaptureRate::Native(capture.negotiated_fps());
                    let buffer = {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        guard.capture_pixel_format = Some(mode.fourcc);
                        guard
                            .frame_store
                            .checkout_overwrite_buffer(settings.frame_len)
                    };
                    let (width, height) = settings.output;
                    let mut startup_sent = false;
                    let shared = &shared;
                    let device = &device;
                    let worker_race = &worker_race;
                    let cancelled = &cancelled;
                    capture.run(
                        settings.output,
                        buffer,
                        cancelled,
                        move |bytes, captured_at| {
                            if cancelled()
                                || (!startup_sent
                                    && (Instant::now() >= native_deadline
                                        || !worker_race.claim_live()))
                            {
                                return bytes;
                            }
                            let next =
                                publish_bgra_frame_at(shared, width, height, bytes, captured_at);
                            if !startup_sent {
                                let _ = startup_tx.send(linux_camera_live_startup(
                                    device,
                                    settings.target,
                                    settings.output,
                                    settings.fps,
                                    &V4l2CaptureRequest::Mode(mode),
                                    rate,
                                ));
                                startup_sent = true;
                            }
                            next
                        },
                    )
                };
                let _ = released_tx.send(run());
            })?;

        wait_for_native_release(
            worker,
            released_rx,
            stop_flag,
            &race,
            native_deadline,
            settings.start_deadline,
        )
    }

    fn wait_for_native_release(
        worker: thread::JoinHandle<()>,
        released_rx: std_mpsc::Receiver<io::Result<()>>,
        stop_flag: &StopFlag,
        race: &FirstFrameRace,
        native_deadline: Instant,
        start_deadline: Instant,
    ) -> io::Result<Attempt> {
        let release = loop {
            let now = Instant::now();
            if stop_flag.is_stopped() || now >= native_deadline {
                race.claim_timed_out();
            }
            if race.is_live() {
                // The worker polls Stop. A live session owns its device through teardown.
                break released_rx.recv().ok();
            }
            let deadline = if race.timed_out() {
                start_deadline
            } else {
                native_deadline
            };
            let remaining = deadline.saturating_duration_since(now);
            match released_rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
                Ok(result) => break Some(result),
                Err(std_mpsc::RecvTimeoutError::Disconnected) => break None,
                Err(std_mpsc::RecvTimeoutError::Timeout) if remaining.is_zero() => {
                    // A driver call outlived the budget. The worker's StopFlag
                    // keeps the device reserved across subsequent preview starts.
                    return Ok(if stop_flag.is_stopped() {
                        Attempt::Stopped
                    } else {
                        Attempt::FailedBeforeFirstFrame(
                            "Native capture did not release the camera within the start budget"
                                .into(),
                        )
                    });
                }
                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        let _ = worker.join();
        if stop_flag.is_stopped() {
            return Ok(Attempt::Stopped);
        }
        if race.is_live() {
            if let Some(Err(error)) = release {
                tracing::warn!(%error, "Native camera stream ended");
            }
            return Ok(Attempt::ProducedFrames);
        }
        let Some(result) = release else {
            return Ok(Attempt::FailedBeforeFirstFrame(
                "Native camera worker exited unexpectedly".into(),
            ));
        };
        result?;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "native first-frame deadline expired",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_attempt(
        config: &NativeCameraPreviewConfig,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
        startup_tx: &std_mpsc::Sender<NativeCameraStartup>,
        stop_flag: &Arc<StopFlag>,
        request: &V4l2CaptureRequest,
        shared_bucket: bool,
        last_native_errno: &mut Option<i32>,
        settings: AttemptSettings,
    ) -> Attempt {
        let AttemptSettings {
            target,
            output: (width, height),
            fps,
            frame_len,
            first_frame_timeout,
            start_deadline,
            later_rungs,
        } = settings;
        let mut native_elapsed = None;
        if let V4l2CaptureRequest::Mode(mode) = request
            && native::supports(mode.fourcc)
            && !std::env::var("VIDEORC_LINUX_CAMERA_FFMPEG")
                .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        {
            let native_started = Instant::now();
            let error = match try_native_capture(
                config.unique_id.clone(),
                *mode,
                settings,
                Arc::clone(shared),
                startup_tx,
                stop_flag,
            ) {
                Ok(outcome) => return outcome,
                Err(error) => error,
            };
            native_elapsed = Some(native_started.elapsed());
            *last_native_errno = error.raw_os_error();
            match error.raw_os_error() {
                Some(libc::EPERM | libc::EACCES) => {
                    return Attempt::FailedBeforeFirstFrame(format!("Permission denied: {error}"));
                }
                Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => {
                    return Attempt::FailedBeforeFirstFrame(format!("No such device: {error}"));
                }
                // Plan 279 M4 (G13dw v2 #6): ENOSPC from VIDIOC_STREAMON in a
                // shared bucket means the USB host controller rejected the
                // isochronous reservation — skip FFmpeg fallback on the same
                // mode and advance straight to the next planned rung.
                Some(libc::ENOSPC) if shared_bucket => {
                    return Attempt::FailedBeforeFirstFrame(format!(
                        "USB bandwidth full (ENOSPC): {error}"
                    ));
                }
                _ => {
                    tracing::warn!(camera = %config.unique_id, ?mode, %error, "Retrying V4L2 mode with FFmpeg")
                }
            }
        }
        if stop_flag.is_stopped() {
            return Attempt::Stopped;
        }
        let ffmpeg_start = Instant::now();
        let Some(first_frame_deadline) = ffmpeg_first_frame_deadline(
            ffmpeg_start,
            first_frame_timeout,
            native_elapsed,
            start_deadline,
            later_rungs,
        ) else {
            return Attempt::FailedBeforeFirstFrame(
                "Insufficient camera start budget for FFmpeg fallback".into(),
            );
        };
        let mut command = Command::new(&config.ffmpeg_path);
        command
            .args(v4l2_preview_ffmpeg_args(
                &config.unique_id,
                (width, height),
                fps,
                request,
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match spawn_owned_std(&mut command) {
            Ok(child) => child,
            Err(error) => {
                return Attempt::FailedBeforeFirstFrame(format!(
                    "Could not start {}: {error}",
                    config.ffmpeg_path
                ));
            }
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Attempt::FailedBeforeFirstFrame("FFmpeg stdout was not piped".to_string());
        };
        let stderr = child.stderr.take().map(StderrDrain::start);
        let child = Arc::new(StdMutex::new(child));
        let done = Arc::new(AtomicBool::new(false));
        let race = Arc::new(FirstFrameRace::default());
        let killer = spawn_stop_flag_killer(
            Arc::clone(&child),
            Arc::clone(&done),
            Arc::clone(stop_flag),
            (first_frame_deadline, Arc::clone(&race)),
        );

        let mut buffer = {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Health names the format the camera streams; the fallbacks
            // don't know it.
            guard.capture_pixel_format = match request {
                V4l2CaptureRequest::Mode(mode) => Some(mode.fourcc),
                _ => None,
            };
            guard.frame_store.checkout_overwrite_buffer(frame_len)
        };
        let mut startup_sent = false;
        loop {
            if stdout.read_exact(&mut buffer).is_err() {
                break;
            }
            if !startup_sent && !race.claim_live() {
                // The deadline passed while this frame was in the pipe: the
                // killer owns the attempt, and reporting Live now would hand
                // the ladder a preview that is already dead.
                let _ = child
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .kill();
                break;
            }
            buffer = publish_bgra_frame(shared, width, height, buffer);
            if !startup_sent {
                let _ = startup_tx.send(linux_camera_live_startup(
                    &config.unique_id,
                    target,
                    (width, height),
                    fps,
                    request,
                    CaptureRate::Ffmpeg,
                ));
                startup_sent = true;
            }
        }

        done.store(true, Ordering::Release);
        // Nothing reads the pipe any more; closing it lets an FFmpeg still
        // writing exit instead of blocking the `wait`.
        drop(stdout);
        let _ = child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .wait();
        let _ = killer.join();
        if startup_sent {
            Attempt::ProducedFrames
        } else if stop_flag.is_stopped() {
            Attempt::Stopped
        } else if race.timed_out() {
            Attempt::FailedBeforeFirstFrame(format!(
                "no frame within {} ms",
                (first_frame_deadline - ffmpeg_start).as_millis()
            ))
        } else {
            let stderr = stderr.map(StderrDrain::finish).unwrap_or_default();
            Attempt::FailedBeforeFirstFrame(String::from_utf8_lossy(&stderr).into_owned())
        }
    }

    #[derive(Clone, Copy)]
    pub(super) enum CaptureRate {
        Native(Option<f64>),
        Ffmpeg,
    }

    /// What the first frame reports: the mode the camera streams (Health's
    /// format line and the Sources shortfall warning, in the words the
    /// Windows start uses) and the size frames are piped at.
    pub(super) fn linux_camera_live_startup(
        device: &str,
        (target_width, target_height): (u32, u32),
        (width, height): (u32, u32),
        fps: u32,
        request: &V4l2CaptureRequest,
        capture_rate: CaptureRate,
    ) -> NativeCameraStartup {
        let (selected_format, selected_fps, message) = match request {
            V4l2CaptureRequest::Mode(mode) => {
                let rate = match capture_rate {
                    CaptureRate::Native(interval) => interval.unwrap_or(0.0),
                    CaptureRate::Ffmpeg if mode.max_fps >= 1.0 => mode.max_fps.min(f64::from(fps)),
                    CaptureRate::Ffmpeg => f64::from(fps),
                };
                let mut label = format!(
                    "{} {}x{}",
                    fourcc_label(mode.fourcc),
                    mode.width,
                    mode.height
                );
                if rate > 0.0 {
                    let rate = format!("{rate:.3}");
                    label.push('@');
                    label.push_str(rate.trim_end_matches('0').trim_end_matches('.'));
                } else {
                    label.push_str(" (frame rate unknown)");
                }
                let reported_rate = if rate > 0.0 { rate } else { mode.max_fps };
                let short = (reported_rate > 0.0 && reported_rate + 0.5 < f64::from(fps))
                    || mode.width < target_width
                    || mode.height < target_height;
                let message = if short {
                    format!(
                        "Requested {target_width}x{target_height}@{fps} was not available; selected native {}x{}. Linux V4L2 camera preview is using {label} from {device}, delivered at {width}x{height}.",
                        mode.width, mode.height
                    )
                } else {
                    format!(
                        "Linux V4L2 camera preview is using the camera's native {label} from {device}, delivered at {width}x{height}."
                    )
                };
                (
                    (mode.width, mode.height, mode.min_fps, mode.max_fps),
                    rate,
                    message,
                )
            }
            V4l2CaptureRequest::Size {
                width: asked_width,
                height: asked_height,
                ..
            } => (
                (width, height, f64::from(fps), f64::from(fps)),
                f64::from(fps),
                format!(
                    "Linux V4L2 camera preview requested {asked_width}x{asked_height}@{fps} from {device}; the driver streams its nearest mode, piped at {width}x{height}."
                ),
            ),
            V4l2CaptureRequest::DeviceDefault => (
                (width, height, f64::from(fps), f64::from(fps)),
                f64::from(fps),
                format!(
                    "Linux V4L2 camera preview is using the device default mode of {device}, piped at {width}x{height}."
                ),
            ),
        };
        let (selected_format_width, selected_format_height, min_fps, max_fps) = selected_format;
        NativeCameraStartup::Live {
            requested_width: target_width,
            requested_height: target_height,
            selected_format_width,
            selected_format_height,
            selected_format_min_fps: min_fps,
            selected_format_max_fps: max_fps,
            width,
            height,
            selected_fps,
            message: Some(message),
        }
    }

    struct StderrDrain {
        tail: Arc<StdMutex<Vec<u8>>>,
        done: std_mpsc::Receiver<()>,
    }

    impl StderrDrain {
        const GRACE: Duration = Duration::from_millis(200);

        fn start(mut stderr: impl Read + AsRawFd + Send + 'static) -> Self {
            let tail = Arc::new(StdMutex::new(Vec::new()));
            let reader_tail = Arc::downgrade(&tail);
            let (done_tx, done) = std_mpsc::channel();
            thread::spawn(move || {
                let mut chunk = [0_u8; 4096];
                let mut fd = libc::pollfd {
                    fd: stderr.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // A descendant may keep the pipe open. Poll so the reader also
                // releases its fd once finish returns the collected tail.
                while reader_tail.strong_count() > 0 {
                    let ready = unsafe { libc::poll(&mut fd, 1, Self::GRACE.as_millis() as i32) };
                    if ready == 0 {
                        continue;
                    }
                    if ready < 0 {
                        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                    let count = match stderr.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(count) => count,
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let Some(tail) = reader_tail.upgrade() else {
                        break;
                    };
                    let mut bytes = tail.lock().unwrap_or_else(|e| e.into_inner());
                    bytes.extend_from_slice(&chunk[..count]);
                    let excess = bytes.len().saturating_sub(16 * 1024);
                    bytes.drain(..excess);
                }
                let _ = done_tx.send(());
            });
            Self { tail, done }
        }

        fn finish(self) -> Vec<u8> {
            let _ = self.done.recv_timeout(Self::GRACE);
            std::mem::take(&mut *self.tail.lock().unwrap_or_else(|e| e.into_inner()))
        }
    }

    /// Kills the attempt's FFmpeg on Stop, or when it has produced no frame by
    /// the deadline: a V4L2 mode that opens but never delivers would
    /// otherwise block `read_exact` past the whole start budget.
    fn spawn_stop_flag_killer(
        child: Arc<StdMutex<Child>>,
        done: Arc<AtomicBool>,
        stop_flag: Arc<StopFlag>,
        (first_frame_deadline, race): (Instant, Arc<FirstFrameRace>),
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                // Past the deadline the killer acts only if it wins the race;
                // a reader that already claimed Live keeps its child.
                let stalled = Instant::now() >= first_frame_deadline && race.claim_timed_out();
                if stop_flag.is_stopped() || stalled {
                    let _ = child
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .kill();
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        })
    }

    /// The whole ladder's share of LINUX_CAMERA_PREVIEW_STARTUP_TIMEOUT, with
    /// a second left for the start to report.
    const LINUX_CAMERA_START_BUDGET: Duration = Duration::from_secs(11);
    /// One rung's wait for its first frame; a camera that streams starts well
    /// inside it (the FaceTime HD's first frame lands in ~1.8 s).
    const LINUX_CAMERA_ATTEMPT_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(4);
    const LINUX_CAMERA_MIN_ATTEMPT: Duration = Duration::from_secs(1);
    /// Minimum time reserved per later fallback rung (notably DeviceDefault,
    /// which can need ~1.8 s on cameras such as FaceTime HD).
    const LINUX_CAMERA_LATER_RUNG_RESERVE: Duration = Duration::from_millis(2500);

    /// A rung's first-frame deadline from what is left of the start budget;
    /// `None` when too little is left to try it.
    pub(super) fn linux_camera_attempt_first_frame_timeout(
        remaining: Duration,
    ) -> Option<Duration> {
        let timeout = remaining.min(LINUX_CAMERA_ATTEMPT_FIRST_FRAME_TIMEOUT);
        (timeout >= LINUX_CAMERA_MIN_ATTEMPT).then_some(timeout)
    }

    fn linux_camera_rung_first_frame_timeout(
        remaining: Duration,
        later_rungs: usize,
    ) -> Option<Duration> {
        let reserve = LINUX_CAMERA_LATER_RUNG_RESERVE.saturating_mul(later_rungs as u32);
        linux_camera_attempt_first_frame_timeout(remaining.saturating_sub(reserve))
    }

    const FIRST_FRAME_IDLE: u8 = 0;
    const FIRST_FRAME_LIVE: u8 = 1;
    const FIRST_FRAME_TIMED_OUT: u8 = 2;

    /// The attempt's first-frame race, settled exactly once (the Windows
    /// ladder's rule): the reader claims Live when `read_exact` hands it a
    /// frame, the killer claims TimedOut when the deadline passes first, and
    /// only the winner acts.
    #[derive(Debug, Default)]
    pub(super) struct FirstFrameRace(std::sync::atomic::AtomicU8);

    impl FirstFrameRace {
        pub(super) fn claim_live(&self) -> bool {
            self.0
                .compare_exchange(
                    FIRST_FRAME_IDLE,
                    FIRST_FRAME_LIVE,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        }

        pub(super) fn claim_timed_out(&self) -> bool {
            self.0
                .compare_exchange(
                    FIRST_FRAME_IDLE,
                    FIRST_FRAME_TIMED_OUT,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        }

        fn is_live(&self) -> bool {
            self.0.load(Ordering::Acquire) == FIRST_FRAME_LIVE
        }

        pub(super) fn timed_out(&self) -> bool {
            self.0.load(Ordering::Acquire) == FIRST_FRAME_TIMED_OUT
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::linux_v4l2_camera::fourcc;

        fn mode(code: &[u8; 4], width: u32, height: u32, max_fps: f64) -> V4l2Mode {
            V4l2Mode {
                fourcc: fourcc(code),
                width,
                height,
                min_fps: 1.0,
                max_fps,
            }
        }

        #[test]
        fn the_ladder_tries_the_native_mode_first_and_pipes_it_unscaled() {
            let facetime = [
                mode(b"NV12", 1280, 720, 30.0),
                mode(b"NV12", 640, 480, 30.0),
            ];
            let attempts = linux_camera_attempts((1920, 1080), 30, Some(&facetime));
            assert_eq!(
                attempts,
                [
                    V4l2CaptureRequest::Mode(mode(b"NV12", 1280, 720, 30.0)),
                    V4l2CaptureRequest::Size {
                        width: 1920,
                        height: 1080,
                        fps: 30
                    },
                    V4l2CaptureRequest::DeviceDefault,
                ]
            );
            // 720p native on a 1080p canvas: 3.7 MB frames, not 8.3 MB.
            assert_eq!(
                linux_camera_attempt_output(&attempts[0], (1920, 1080), Some(&facetime)),
                (1280, 720)
            );
            // The fallbacks keep the canvas shape, no bigger than the camera.
            assert_eq!(
                linux_camera_attempt_output(&attempts[1], (1920, 1080), Some(&facetime)),
                (1280, 720)
            );
            // A 4K mode on a 1080p canvas is fitted down.
            assert_eq!(
                linux_camera_attempt_output(
                    &V4l2CaptureRequest::Mode(mode(b"MJPG", 3840, 2160, 30.0)),
                    (1920, 1080),
                    None
                ),
                (1920, 1080)
            );
        }

        #[test]
        fn a_vertical_canvas_keeps_the_cameras_shape_on_every_rung() {
            let webcam = [
                mode(b"MJPG", 1920, 1080, 30.0),
                mode(b"MJPG", 1280, 720, 30.0),
            ];
            let attempts = linux_camera_attempts((1080, 1920), 30, Some(&webcam));
            // The native rung pipes 1920x1080, not 1080x608.
            assert_eq!(
                attempts[0],
                V4l2CaptureRequest::Mode(mode(b"MJPG", 1920, 1080, 30.0))
            );
            assert_eq!(
                linux_camera_attempt_output(&attempts[0], (1080, 1920), Some(&webcam)),
                (1920, 1080)
            );
            // The size rung asks in the camera's orientation and pads into it.
            assert_eq!(
                attempts[1],
                V4l2CaptureRequest::Size {
                    width: 1920,
                    height: 1080,
                    fps: 30
                }
            );
            assert_eq!(
                linux_camera_attempt_output(&attempts[1], (1080, 1920), Some(&webcam)),
                (1920, 1080)
            );
        }

        #[test]
        fn every_rung_gets_a_first_frame_deadline_inside_the_start_budget() {
            // A stalled native mode can no longer eat the whole 12 s start.
            assert_eq!(
                linux_camera_attempt_first_frame_timeout(LINUX_CAMERA_START_BUDGET),
                Some(Duration::from_secs(4))
            );
            assert_eq!(
                linux_camera_attempt_first_frame_timeout(Duration::from_millis(2500)),
                Some(Duration::from_millis(2500))
            );
            assert_eq!(
                linux_camera_attempt_first_frame_timeout(Duration::from_millis(900)),
                None
            );
            assert!(LINUX_CAMERA_START_BUDGET < super::super::LINUX_CAMERA_PREVIEW_STARTUP_TIMEOUT);
            // Three stalled rungs: 4 s + 4 s + 3 s fit the budget.
            let mut remaining = LINUX_CAMERA_START_BUDGET;
            let mut rungs = 0;
            while let Some(timeout) = linux_camera_attempt_first_frame_timeout(remaining) {
                remaining -= timeout;
                rungs += 1;
            }
            assert_eq!(rungs, 3);
        }

        #[test]
        fn ffmpeg_gets_a_fresh_window_after_native_release() {
            let start = Instant::now();
            let budget = start + Duration::from_secs(11);
            let timeout = Duration::from_secs(4);
            // With 2 later rungs (5 s reserved):
            // - quick native failure (50 ms) leaves almost the full 4 s rung cap
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    start + Duration::from_millis(50),
                    timeout,
                    Some(Duration::from_millis(50)),
                    budget,
                    2,
                ),
                Some(start + Duration::from_secs(4))
            );
            // - native 2 s timeout + prompt release caps same-mode FFmpeg at 2 s
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    start + Duration::from_secs(2),
                    timeout,
                    Some(Duration::from_secs(2)),
                    budget,
                    2,
                ),
                Some(start + Duration::from_secs(4))
            );
            // - native 2 s timeout + 3 s slow STREAMOFF leaves 1 s for same-mode FFmpeg
            //   while keeping 5 s for Size + DeviceDefault
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    start + Duration::from_secs(5),
                    timeout,
                    Some(Duration::from_secs(5)),
                    budget,
                    2,
                ),
                Some(start + Duration::from_secs(6))
            );
            // - native 2 s timeout + 4 s slow STREAMOFF skips same-mode FFmpeg so
            //   Size and DeviceDefault keep their 5 s reserve
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    start + Duration::from_secs(6),
                    timeout,
                    Some(Duration::from_secs(6)),
                    budget,
                    2,
                ),
                None
            );
            // With 0 later rungs (DeviceDefault), the whole remaining budget is usable.
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    budget - LINUX_CAMERA_MIN_ATTEMPT,
                    timeout,
                    None,
                    budget,
                    0,
                ),
                Some(budget)
            );
            assert_eq!(
                ffmpeg_first_frame_deadline(
                    budget - Duration::from_millis(999),
                    timeout,
                    None,
                    budget,
                    0,
                ),
                None
            );
        }

        #[test]
        fn ladder_reserves_time_for_working_device_default_and_preserves_release_error() {
            use std::cell::Cell;

            let modes = [mode(b"YUYV", 1280, 720, 30.0)];
            let attempts = linux_camera_attempts((1280, 720), 30, Some(&modes));
            assert_eq!(attempts.len(), 3);

            // Case 1: Mode (native 2 s + same-mode FFmpeg 2 s) and Size (4 s) both
            // fail; DeviceDefault still receives 3 s and succeeds after 1.8 s.
            for (native_total, expected_default_min) in [
                (Duration::from_secs(2), Duration::from_secs(3)),
                (Duration::from_secs(5), Duration::from_millis(2500)),
            ] {
                let start = Instant::now();
                let clock = Cell::new(start);
                let budget = start + LINUX_CAMERA_START_BUDGET;
                let mut seen = Vec::new();
                let outcome = run_linux_camera_ladder(
                    "/dev/video0",
                    &attempts,
                    (1280, 720),
                    Some(&modes),
                    budget,
                    || clock.get(),
                    || false,
                    |request, _, first_frame_timeout, later_rungs| {
                        seen.push(*request);
                        match request {
                            V4l2CaptureRequest::Mode(_) => {
                                let after_native = clock.get() + native_total;
                                clock.set(after_native);
                                if let Some(ff_deadline) = ffmpeg_first_frame_deadline(
                                    after_native,
                                    first_frame_timeout,
                                    Some(native_total),
                                    budget,
                                    later_rungs,
                                ) {
                                    clock.set(ff_deadline);
                                }
                                Attempt::FailedBeforeFirstFrame("mode timed out".into())
                            }
                            V4l2CaptureRequest::Size { .. } => {
                                clock.set(clock.get() + first_frame_timeout);
                                Attempt::FailedBeforeFirstFrame("size timed out".into())
                            }
                            V4l2CaptureRequest::DeviceDefault => {
                                assert!(
                                    first_frame_timeout >= expected_default_min,
                                    "DeviceDefault only received {first_frame_timeout:?}"
                                );
                                clock.set(clock.get() + Duration::from_millis(1800));
                                assert!(clock.get() <= budget);
                                Attempt::ProducedFrames
                            }
                        }
                    },
                );
                assert!(outcome.is_ok(), "DeviceDefault should succeed: {outcome:?}");
                assert_eq!(seen, attempts);
            }

            // Case 2: Native capture still owns the device at start_deadline: the
            // release failure must remain the final non-empty line in stderr.
            let start = Instant::now();
            let clock = Cell::new(start);
            let budget = start + LINUX_CAMERA_START_BUDGET;
            let err = run_linux_camera_ladder(
                "/dev/video0",
                &attempts,
                (1280, 720),
                Some(&modes),
                budget,
                || clock.get(),
                || false,
                |_, _, _, _| {
                    clock.set(budget);
                    Attempt::FailedBeforeFirstFrame(
                        "Native capture did not release the camera within the start budget".into(),
                    )
                },
            )
            .unwrap_err();
            let V4l2StartFailure::Failed(message) = classify_v4l2_failure("/dev/video0", &err)
            else {
                panic!("expected generic failure");
            };
            assert!(
                message
                    .contains("Native capture did not release the camera within the start budget"),
                "unexpected message: {message}"
            );

            // Case 3: No prior cause when budget is already spent keeps the budget note.
            let empty_err = run_linux_camera_ladder(
                "/dev/video0",
                &attempts,
                (1280, 720),
                Some(&modes),
                start,
                || start,
                || false,
                |_, _, _, _| unreachable!(),
            )
            .unwrap_err();
            let V4l2StartFailure::Failed(budget_msg) =
                classify_v4l2_failure("/dev/video0", &empty_err)
            else {
                panic!("expected generic failure");
            };
            assert!(
                budget_msg.contains("start budget of 11 s spent before"),
                "unexpected message: {budget_msg}"
            );
        }

        #[test]
        fn stderr_drain_keeps_the_tail_with_or_without_eof() {
            use std::io::Write;
            use std::os::unix::net::UnixStream;
            for inherited in [false, true] {
                let (reader, mut writer) = UnixStream::pair().unwrap();
                let drain = StderrDrain::start(reader);
                writer.write_all(b"last diagnostic").unwrap();
                if !inherited {
                    writer.shutdown(std::net::Shutdown::Write).unwrap();
                }
                let (tx, rx) = std_mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(drain.finish());
                });
                assert_eq!(
                    rx.recv_timeout(Duration::from_secs(2)).unwrap().as_slice(),
                    b"last diagnostic"
                );
                drop(writer);
            }
        }

        #[test]
        fn a_cancelled_worker_reserves_its_device_until_release() {
            let path = "/fixture/v4l2-cancelled-worker";
            let (stop, rx) = std_mpsc::channel();
            let session = StopFlag::claim(path, rx).unwrap();
            let worker = Arc::clone(&session);
            stop.send(()).unwrap();
            drop(session);
            assert!(worker.is_stopped());
            assert!(StopFlag::claim(path, std_mpsc::channel().1).is_none());
            drop(worker);
            assert!(StopFlag::claim(path, std_mpsc::channel().1).is_some());
        }

        #[test]
        fn stopping_joins_the_native_owner_before_restart() {
            for (path, live) in [
                ("/fixture/v4l2-stopping-live", true),
                ("/fixture/v4l2-stopping-startup", false),
            ] {
                let (stop, rx) = std_mpsc::channel();
                let session = StopFlag::claim(path, rx).unwrap();
                let race = FirstFrameRace::default();
                if live {
                    assert!(race.claim_live());
                }
                let owner = Arc::clone(&session);
                let (released, release_rx) = std_mpsc::sync_channel(0);
                let (exiting, exit_rx) = std_mpsc::channel();
                let (allow_exit, exit_gate) = std_mpsc::channel();
                let worker = thread::spawn(move || {
                    released.send(Ok(())).unwrap();
                    exiting.send(()).unwrap();
                    exit_gate.recv().unwrap();
                    drop(owner);
                });
                stop.send(()).unwrap();
                let (stopped, stopped_rx) = std_mpsc::channel();
                let waiter = thread::spawn(move || {
                    let now = Instant::now();
                    let budget = if live {
                        now
                    } else {
                        now + Duration::from_secs(5)
                    };
                    let result =
                        wait_for_native_release(worker, release_rx, &session, &race, now, budget);
                    drop(session);
                    stopped
                        .send(matches!(result, Ok(Attempt::Stopped)))
                        .unwrap();
                });
                exit_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_eq!(
                    stopped_rx.recv_timeout(Duration::from_millis(25)),
                    Err(std_mpsc::RecvTimeoutError::Timeout)
                );
                allow_exit.send(()).unwrap();
                assert!(stopped_rx.recv_timeout(Duration::from_secs(2)).unwrap());
                assert!(StopFlag::claim(path, std_mpsc::channel().1).is_some());
                waiter.join().unwrap();
            }
        }

        #[test]
        fn native_startup_reports_the_driver_interval_or_unknown() {
            let request = V4l2CaptureRequest::Mode(mode(b"YUYV", 1280, 720, 30.0));
            for (negotiated, expected, label) in [
                (Some(15.0), 15.0, "YUYV 1280x720@15"),
                (Some(29.97), 29.97, "YUYV 1280x720@29.97"),
                (None, 0.0, "YUYV 1280x720 (frame rate unknown)"),
            ] {
                let NativeCameraStartup::Live {
                    selected_fps,
                    message,
                    ..
                } = linux_camera_live_startup(
                    "/dev/video0",
                    (1280, 720),
                    (1280, 720),
                    30,
                    &request,
                    CaptureRate::Native(negotiated),
                )
                else {
                    panic!("live")
                };
                assert_eq!(selected_fps, expected);
                assert!(message.unwrap().contains(label));
            }
            let NativeCameraStartup::Live {
                message,
                selected_fps,
                selected_format_max_fps,
                ..
            } = linux_camera_live_startup(
                "/dev/video0",
                (1280, 720),
                (1280, 720),
                30,
                &V4l2CaptureRequest::Mode(mode(b"YUYV", 1280, 720, 15.0)),
                CaptureRate::Native(None),
            )
            else {
                panic!("live")
            };
            assert_eq!(selected_fps, 0.0);
            assert_eq!(selected_format_max_fps, 15.0);
            assert_eq!(
                effective_camera_health_fps(selected_fps, selected_format_max_fps, 30),
                15
            );
            assert_eq!(effective_camera_health_fps(0.0, 60.0, 30), 30);
            assert_eq!(effective_camera_health_fps(24.0, 60.0, 30), 24);
            assert!(
                message
                    .unwrap()
                    .starts_with("Requested 1280x720@30 was not available")
            );

            // Metrics polling before the first sample window completes must keep
            // `source_fps: None` instead of overwriting it with the configured rate.
            let mut status = PreviewCameraStatus {
                state: PreviewCameraState::Live,
                camera_id: Some("cam".into()),
                device_unique_id: Some("/dev/video0".into()),
                target_fps: 30,
                width: Some(1280),
                height: Some(720),
                requested_width: Some(1280),
                requested_height: Some(720),
                actual_width: None,
                actual_height: None,
                selected_format_width: Some(1280),
                selected_format_height: Some(720),
                selected_format_min_fps: Some(15.0),
                selected_format_max_fps: Some(15.0),
                source_fps: None,
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                updated_at: String::new(),
                message: None,
                no_video: None,
                system_effect: None,
                camera_background: None,
            };
            let mut snapshot = CameraSharedSnapshot {
                system_effect: None,
                camera_background: None,
                frames_captured: 3,
                dropped_frames: 0,
                source_fps: None,
                capture: PreviewCameraCaptureStats {
                    callback_count: 3,
                    did_drop_callback_count: 0,
                    frame_store_publications: 3,
                    callback_age_ms: None,
                    latest_sequence: None,
                    pixel_format: None,
                    drop_reasons: Default::default(),
                },
                latest_frame: None,
                frame_store_stats: FrameStoreStats::default(),
                capture_timings: PreviewCameraCaptureTimingStats::default(),
            };
            apply_polled_camera_metrics(&mut status, &snapshot);
            assert_eq!(status.source_fps, None);
            snapshot.source_fps = Some(15.0);
            apply_polled_camera_metrics(&mut status, &snapshot);
            assert_eq!(status.source_fps, Some(15.0));
        }

        #[test]
        fn the_first_frame_race_settles_once() {
            let race = FirstFrameRace::default();
            assert!(race.claim_live());
            assert!(!race.claim_timed_out());
            assert!(!race.timed_out());
            let race = FirstFrameRace::default();
            assert!(race.claim_timed_out());
            assert!(!race.claim_live());
            assert!(race.timed_out());
        }

        #[test]
        fn an_unreadable_camera_keeps_the_old_negotiated_ladder() {
            let attempts = linux_camera_attempts((1920, 1080), 30, None);
            assert_eq!(attempts.len(), 2);
            assert_eq!(
                linux_camera_attempt_output(&attempts[0], (1920, 1080), None),
                (1920, 1080)
            );
        }

        #[test]
        fn the_first_frame_reports_the_native_mode_and_any_shortfall() {
            let NativeCameraStartup::Live {
                requested_width,
                selected_format_width,
                selected_format_height,
                selected_format_max_fps,
                width,
                height,
                selected_fps,
                message,
                ..
            } = linux_camera_live_startup(
                "/dev/video0",
                (1920, 1080),
                (1280, 720),
                30,
                &V4l2CaptureRequest::Mode(mode(b"NV12", 1280, 720, 30.0)),
                CaptureRate::Ffmpeg,
            )
            else {
                panic!("live");
            };
            assert_eq!(requested_width, 1920);
            assert_eq!(
                (
                    selected_format_width,
                    selected_format_height,
                    selected_format_max_fps
                ),
                (1280, 720, 30.0)
            );
            assert_eq!((width, height, selected_fps), (1280, 720, 30.0));
            let message = message.unwrap();
            // The Sources shortfall warning reads these words.
            assert!(
                message.starts_with(
                    "Requested 1920x1080@30 was not available; selected native 1280x720"
                ),
                "{message}"
            );
            assert!(message.contains("NV12 1280x720@30"), "{message}");

            let NativeCameraStartup::Live { message, .. } = linux_camera_live_startup(
                "/dev/video0",
                (1280, 720),
                (1280, 720),
                30,
                &V4l2CaptureRequest::Mode(mode(b"NV12", 1280, 720, 30.0)),
                CaptureRate::Ffmpeg,
            ) else {
                panic!("live");
            };
            assert!(
                message
                    .unwrap()
                    .contains("the camera's native NV12 1280x720@30")
            );
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::process_job::spawn_owned_std;

    pub fn run_native_camera_preview(
        config: NativeCameraPreviewConfig,
        shared: Arc<StdMutex<PreviewCameraShared>>,
        stop_rx: std_mpsc::Receiver<()>,
        startup_tx: std_mpsc::Sender<NativeCameraStartup>,
    ) {
        // The box the camera fills; each attempt pipes at its own size.
        let target = windows_camera_preview_output_dimensions(&config);
        let fps = config.video.fps.clamp(1, 120);

        // One stop signal shared across attempts; a per-attempt killer reacts
        // to it (the read loop unblocks when the ffmpeg child is killed).
        let stop_flag = Arc::new(AtomicBool::new(false));
        {
            let stop_flag = Arc::clone(&stop_flag);
            // Plan 258 S4: Windows Studio Effects is watched on a thread of
            // its own. The stop reaches FFmpeg first, from this thread, and
            // only then the watch (which puts back anything it turned off):
            // a driver call stalled in the watch can never hold up the stop.
            let (effects_stop_tx, effects_stop_rx) = std_mpsc::channel::<()>();
            let camera_id = config.camera_id.clone();
            let policy = config.studio_effects.clone();
            let effect_shared = Arc::clone(&shared);
            let spawned = thread::Builder::new()
                .name("videorc-camera-studio-effects".to_string())
                .spawn(move || {
                    crate::camera_system_effect::windows_device::watch_session(
                        &camera_id,
                        &policy,
                        &effects_stop_rx,
                        |effect| {
                            effect_shared
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .system_effect = effect;
                        },
                    );
                });
            if let Err(error) = spawned {
                tracing::warn!("Studio Effects watch did not start: {error}");
            }
            thread::spawn(move || {
                let _ = stop_rx.recv();
                stop_flag.store(true, Ordering::Release);
                // The watch may have ended already; nothing to tell then.
                let _ = effects_stop_tx.send(());
            });
        }

        // The whole start, mode probe included, must finish inside the
        // command contract; see WINDOWS_CAMERA_PREVIEW_STARTUP_TIMEOUT.
        let started_at = Instant::now();
        let start_deadline = started_at + WINDOWS_CAMERA_START_BUDGET;

        // Ask for one of the camera's own modes (issue #1271): the one that
        // reaches the target rate with the most picture, MJPEG or raw.
        // Consumer webcams commonly reserve 720p30 for MJPEG while their
        // uncompressed mode tops out at 5-10 fps, and a camera left to pick
        // its own mode can pick a slow one. The exact-rate and
        // negotiated-default fallbacks stay for cameras no mode works on.
        let (probe, cached) = windows_dshow_mode_cache().probe_through(&config.unique_id, || {
            probe_dshow_advertised_video_modes(&config)
        });
        if cached {
            tracing::info!(
                camera = %config.unique_id,
                "[camera-modes] reusing the modes this camera advertised earlier; probe skipped"
            );
        }
        if stop_flag.load(Ordering::Acquire) {
            return;
        }
        let advertised = match probe {
            WindowsDshowModeProbe::Modes(modes) => Some(modes),
            WindowsDshowModeProbe::Unreadable => None,
            WindowsDshowModeProbe::ModeIndependentError(reason) => {
                // Busy, missing or refused: every capture mode would fail the
                // same way, so spend none of the start budget on them.
                windows_dshow_mode_cache().forget(&config.unique_id);
                tracing::warn!(
                    camera = %config.unique_id,
                    elapsed_ms = started_at.elapsed().as_millis() as u64,
                    "Windows camera preview mode probe hit an error no capture mode can fix: {reason}"
                );
                let _ = startup_tx.send(NativeCameraStartup::Failed(format!(
                    "Windows camera preview could not open the device in {} ms: {reason}",
                    started_at.elapsed().as_millis()
                )));
                return;
            }
        };
        let available_specs: Vec<crate::camera_topology::CameraModeSpec> = advertised
            .as_ref()
            .map(|modes| {
                modes
                    .modes
                    .iter()
                    .filter(|mode| !matches!(mode.format, DshowModeFormat::OtherCodec(_)))
                    .map(|mode| dshow_mode_to_spec(mode, fps))
                    .filter(|spec| spec.format.is_supported_for_planning())
                    .collect()
            })
            .unwrap_or_else(|| {
                windows_camera_mjpeg_capture_modes(target.0, target.1)
                    .into_iter()
                    .map(|(w, h)| crate::camera_topology::CameraModeSpec {
                        width: w,
                        height: h,
                        fps,
                        format: crate::camera_topology::CameraPixelFormat::Mjpeg,
                    })
                    .collect()
            });
        let (plan, reservation_guard) = config.bandwidth.reservations.plan_and_reserve(
            config.bandwidth.slot_id,
            config.camera_id.clone(),
            config.bandwidth.topology.clone(),
            target,
            None,
            1.0,
            fps,
            available_specs,
            config.bandwidth.configured_peers.clone(),
        );
        let shared_bucket = matches!(
            plan,
            crate::camera_topology::PlannedCameraMode::Planned { .. }
        );
        if let crate::camera_topology::PlannedCameraMode::Planned { rungs, .. } = &plan {
            set_shared_planned_rung_count(&shared, rungs.len());
        }
        let planned_full_mode = match &plan {
            crate::camera_topology::PlannedCameraMode::Planned { full_mode, .. } => *full_mode,
            crate::camera_topology::PlannedCameraMode::Unconstrained { .. } => None,
        };
        let side = match &config.bandwidth.topology {
            crate::camera_topology::CameraBusTopology::Usb { side, .. } => match side {
                crate::camera_topology::UsbSide::Unknown => crate::camera_topology::UsbSide::Usb2,
                other => *other,
            },
            _ => crate::camera_topology::UsbSide::Unknown,
        };
        let mut ladder =
            WindowsAttemptLadder::new(target.0, target.1, fps, advertised.as_ref(), &plan);
        let mut attempt_index = 0usize;
        let mut failures = Vec::new();
        let mut last_failure_was_bus_refusal = false;
        while let Some((attempt, is_final_bus_step_down)) = ladder.next_attempt() {
            attempt_index += 1;
            if stop_flag.load(Ordering::Acquire) {
                return;
            }
            if shared_bucket && let WindowsCameraCaptureAttempt::Mode { mode, .. } = &attempt {
                let spec = dshow_mode_to_spec(mode, fps);
                let mbps = crate::camera_topology::estimate_mode_bandwidth_mbps(spec, side);
                let full_mbps = planned_full_mode
                    .map(|m| crate::camera_topology::estimate_mode_bandwidth_mbps(m, side))
                    .unwrap_or(mbps);
                if let (Some(guard), Some(bucket)) =
                    (&reservation_guard, config.bandwidth.topology.bucket_key())
                {
                    guard.update(config.camera_id.clone(), bucket, mbps, full_mbps);
                }
                let mut peers = config
                    .bandwidth
                    .topology
                    .bucket_key()
                    .map(|bucket| {
                        config
                            .bandwidth
                            .reservations
                            .open_peers_in_bucket(&bucket, config.bandwidth.slot_id)
                    })
                    .unwrap_or_default();
                for peer in &config.bandwidth.configured_peers {
                    if !peers.iter().any(|p| p.camera_id == peer.camera_id) {
                        peers.push(peer.clone());
                    }
                }
                let reason = crate::camera_topology::usb_shared_reason_for_mode(
                    &config.bandwidth.topology,
                    planned_full_mode,
                    spec,
                    &peers,
                );
                set_shared_bandwidth_status(&shared, reason, planned_full_mode.map(Into::into));
            }
            let remaining = start_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                failures.push(format!(
                    "start budget of {} s spent before attempt {attempt_index}",
                    WINDOWS_CAMERA_START_BUDGET.as_secs()
                ));
                break;
            }
            let timeout_kind = if is_final_bus_step_down {
                WindowsCameraAttemptKind::NegotiatedDefault
            } else {
                attempt.kind()
            };
            let Some(first_frame_timeout) =
                windows_camera_attempt_first_frame_timeout(remaining, timeout_kind)
            else {
                // An early attempt may not eat the time its fallbacks need.
                continue;
            };
            let mode = attempt.label();
            let output =
                windows_camera_attempt_output_dimensions(&attempt, target, advertised.as_ref());
            let Some(frame_len) = bgra_frame_len(output.0, output.1) else {
                failures.push(format!("{mode}: {}x{} is too large", output.0, output.1));
                continue;
            };
            let attempt_started_at = Instant::now();
            let outcome = run_windows_camera_preview_attempt(
                &config,
                &shared,
                &startup_tx,
                &stop_flag,
                WindowsCameraAttemptPlan {
                    attempt: &attempt,
                    target,
                    output,
                    fps,
                    frame_len,
                    first_frame_timeout,
                },
            );
            let attempt_ms = attempt_started_at.elapsed().as_millis() as u64;
            match outcome {
                CameraPreviewAttempt::ProducedFrames => {
                    if let Some(guard) = reservation_guard.as_ref() {
                        guard.mark_delivered();
                    }
                    tracing::info!(
                        camera = %config.unique_id,
                        attempt = attempt_index,
                        ran_ms = attempt_ms,
                        "Windows camera preview with {mode} ended after running live"
                    );
                    return;
                }
                CameraPreviewAttempt::Stopped => return,
                CameraPreviewAttempt::PacketsRefused(reason) => {
                    tracing::warn!(
                        camera = %config.unique_id,
                        attempt = attempt_index,
                        attempt_ms,
                        "Windows camera preview can't pass {mode} on as sent, trying it decoded: {reason}"
                    );
                    last_failure_was_bus_refusal = false;
                    failures.push(format!("{mode}: {reason}"));
                    ladder.on_packets_refused(attempt);
                }
                CameraPreviewAttempt::FailedBeforeFirstFrame(reason) => {
                    tracing::warn!(
                        camera = %config.unique_id,
                        attempt = attempt_index,
                        attempt_ms,
                        "Windows camera preview attempt {mode} produced no frame: {reason}"
                    );
                    let mode_independent = windows_dshow_error_is_mode_independent(&reason);
                    let is_bus_refusal = if shared_bucket {
                        let open_peer_ids =
                            config.bandwidth.reservations.open_peer_ids_for_topology(
                                &config.bandwidth.topology,
                                config.bandwidth.slot_id,
                            );
                        !matches!(
                            crate::camera_topology::classify_bus_full_start_failure(
                                crate::camera_topology::CameraStartFailureEvidence::Windows {
                                    hresult: None,
                                    stderr: &reason,
                                },
                                &config.bandwidth.topology,
                                &open_peer_ids,
                            ),
                            crate::camera_topology::BusFailureAction::NotBusBandwidth
                        )
                    } else {
                        false
                    };
                    last_failure_was_bus_refusal = is_bus_refusal;
                    failures.push(format!("{mode}: {reason}"));
                    if mode_independent {
                        break;
                    }
                    ladder.on_failure(is_bus_refusal);
                }
            }
        }
        drop(reservation_guard);
        let summary = failures
            .last()
            .cloned()
            .unwrap_or_else(|| "no capture mode was attempted".to_string());
        if shared_bucket && last_failure_was_bus_refusal {
            let open_peer_ids = config
                .bandwidth
                .reservations
                .open_peer_ids_for_topology(&config.bandwidth.topology, config.bandwidth.slot_id);
            if let crate::camera_topology::BusFailureAction::StepDownOrUsbFull(reason) =
                crate::camera_topology::classify_bus_full_start_failure(
                    crate::camera_topology::CameraStartFailureEvidence::Windows {
                        hresult: None,
                        stderr: &summary,
                    },
                    &config.bandwidth.topology,
                    &open_peer_ids,
                )
            {
                set_shared_bandwidth_status(
                    &shared,
                    Some(reason),
                    planned_full_mode.map(Into::into),
                );
            }
        }
        // Modes remembered from an earlier start may be what failed here (a
        // different driver, a replugged device): probe again next time.
        windows_dshow_mode_cache().forget(&config.unique_id);
        let _ = startup_tx.send(NativeCameraStartup::Failed(format!(
            "Windows camera preview found no working capture mode after {} attempt(s) in {} ms; last: {summary}",
            failures.len(),
            started_at.elapsed().as_millis()
        )));
    }

    pub(super) fn windows_dshow_mode_cache() -> &'static DshowModeCache {
        static CACHE: std::sync::OnceLock<DshowModeCache> = std::sync::OnceLock::new();
        CACHE.get_or_init(DshowModeCache::default)
    }

    /// For a start whose native thread outlived the startup timeout; see
    /// `native_camera_startup_unanswered`.
    pub(super) fn forget_dshow_modes(camera: &str) {
        if windows_dshow_mode_cache().forget(camera) {
            tracing::info!(
                camera,
                "[camera-modes] forgot this camera's cached modes after its start timed out"
            );
        }
    }

    /// One bounded `-list_options` probe. Unreadable when it fails or reports
    /// no modes; the ladder then keeps every common MJPEG mode.
    fn probe_dshow_advertised_video_modes(
        config: &NativeCameraPreviewConfig,
    ) -> WindowsDshowModeProbe {
        let started_at = Instant::now();
        let output = crate::process_job::output_owned_std_with_timeout(
            Command::new(&config.ffmpeg_path).args([
                "-hide_banner",
                "-list_options",
                "true",
                "-f",
                "dshow",
                "-i",
                &format!("video={}", config.unique_id),
            ]),
            WINDOWS_CAMERA_INVENTORY_TIMEOUT,
        );
        let probe = match output {
            Ok(output) => {
                classify_windows_dshow_mode_probe(&String::from_utf8_lossy(&output.stderr))
            }
            Err(error) => {
                tracing::warn!("[camera-modes] DirectShow mode probe failed: {error}");
                return WindowsDshowModeProbe::Unreadable;
            }
        };
        if let WindowsDshowModeProbe::Modes(modes) = &probe {
            tracing::info!(
                "[camera-modes] DirectShow advertises {} mode(s), {} MJPEG, in {}ms: {}",
                modes.modes.len(),
                modes.mjpeg_count(),
                started_at.elapsed().as_millis(),
                modes.summary()
            );
        }
        probe
    }

    enum CameraPreviewAttempt {
        ProducedFrames,
        Stopped,
        FailedBeforeFirstFrame(String),
        /// Packets came, but they are not the pipe's frames.
        PacketsRefused(String),
    }

    /// One rung of the start ladder, sized: the box the camera fills, the
    /// size its frames are piped at, and the session rate.
    struct WindowsCameraAttemptPlan<'a> {
        attempt: &'a WindowsCameraCaptureAttempt,
        target: (u32, u32),
        output: (u32, u32),
        fps: u32,
        frame_len: usize,
        first_frame_timeout: Duration,
    }

    fn run_windows_camera_preview_attempt(
        config: &NativeCameraPreviewConfig,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
        startup_tx: &std_mpsc::Sender<NativeCameraStartup>,
        stop_flag: &Arc<AtomicBool>,
        plan: WindowsCameraAttemptPlan<'_>,
    ) -> CameraPreviewAttempt {
        let (width, height) = plan.output;
        let frame_len = plan.frame_len;
        let pipe = WindowsCameraPipeFormat::for_output(plan.output);
        let Some(pipe_len) = pipe.frame_len(plan.output) else {
            return CameraPreviewAttempt::FailedBeforeFirstFrame(format!(
                "{width}x{height} is too large"
            ));
        };
        let first_frame_timeout = plan.first_frame_timeout;
        let attempt_started_at = Instant::now();
        // Fixed before the spawn: a slow spawn spends this attempt's budget,
        // never the startup receiver's.
        let first_frame_deadline = attempt_started_at + first_frame_timeout;
        let args =
            windows_camera_preview_ffmpeg_args_for(config, plan.attempt, plan.output, plan.fps);
        let mut command = Command::new(&config.ffmpeg_path);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match spawn_owned_std(&mut command) {
            Ok(child) => child,
            Err(error) => {
                return CameraPreviewAttempt::FailedBeforeFirstFrame(format!(
                    "could not start {}: {error}",
                    config.ffmpeg_path
                ));
            }
        };
        if Instant::now() >= first_frame_deadline {
            let _ = child.kill();
            let _ = child.wait();
            return CameraPreviewAttempt::FailedBeforeFirstFrame(format!(
                "FFmpeg took longer than {} ms to start",
                first_frame_timeout.as_millis()
            ));
        }
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return CameraPreviewAttempt::FailedBeforeFirstFrame(
                "FFmpeg exposed no stdout".to_string(),
            );
        };
        let stderr = collect_stderr(child.stderr.take());
        let child = Arc::new(StdMutex::new(child));
        let done = Arc::new(AtomicBool::new(false));
        let race = Arc::new(FirstFrameRace::default());
        let killer = spawn_stop_flag_killer(
            Arc::clone(&child),
            Arc::clone(&done),
            Arc::clone(stop_flag),
            FirstFrameDeadline {
                at: first_frame_deadline,
                race: Arc::clone(&race),
            },
        );

        let mut startup_sent = false;
        let mut buffer = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .frame_store
            .checkout_overwrite_buffer(frame_len);
        // A YUYV pipe reads into its own buffer and converts into the BGRA
        // one the store takes.
        let mut pipe_buffer = match pipe {
            WindowsCameraPipeFormat::Yuyv422 => vec![0; pipe_len],
            WindowsCameraPipeFormat::Bgra => Vec::new(),
        };
        let mut packets = windows_camera_packets_fit_pipe(plan.attempt, plan.output)
            .then(crate::camera_packet_pipe::CameraPacketReader::default);
        let mut outcome = None;
        let mut read_error = None;
        loop {
            let read = match pipe {
                WindowsCameraPipeFormat::Bgra => stdout.read_exact(&mut buffer),
                WindowsCameraPipeFormat::Yuyv422 => match &mut packets {
                    Some(packets) => packets.read_frame(&mut stdout, &mut pipe_buffer),
                    None => stdout.read_exact(&mut pipe_buffer),
                }
                .map(|()| {
                    crate::camera_yuyv::yuyv_bt601_video_to_bgra(
                        &pipe_buffer,
                        width as usize,
                        height as usize,
                        &mut buffer,
                    );
                }),
            };
            match read {
                Ok(()) => {
                    if !startup_sent && !race.claim_live() {
                        // The deadline passed while this frame was still in
                        // the pipe: the killer owns the attempt. Reporting
                        // Live now would hand the ladder a preview that is
                        // already dead and never retried. The killer may not
                        // have taken the child yet, so end FFmpeg here too:
                        // otherwise it blocks on the unread pipe and the
                        // `wait` below never returns.
                        let _ = child
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .kill();
                        break;
                    }
                    buffer = publish_bgra_frame(shared, width, height, buffer);
                    if !startup_sent {
                        let _ = startup_tx.send(windows_camera_live_startup(
                            plan.attempt,
                            plan.target,
                            plan.output,
                            plan.fps,
                        ));
                        startup_sent = true;
                        outcome = Some(CameraPreviewAttempt::ProducedFrames);
                        tracing::info!(
                            camera = %config.unique_id,
                            first_frame_ms = attempt_started_at.elapsed().as_millis() as u64,
                            "Windows camera preview went live with {}, piped at {width}x{height} {}{}",
                            plan.attempt.label(),
                            pipe.pix_fmt(),
                            if packets.is_some() { " as sent" } else { "" }
                        );
                    }
                }
                Err(error) => {
                    let refused =
                        packets.is_some() && error.kind() == std::io::ErrorKind::InvalidData;
                    if refused {
                        // The pipe did not end, so FFmpeg is still running.
                        // End it before anything else, also on Stop: the
                        // killer leaves once `done` is set, and the `wait`
                        // below has no limit.
                        let _ = child
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .kill();
                    }
                    if startup_sent {
                        // Ran and then ended (stop, unplug, or EOF); the caller
                        // must not retry a preview that already went live.
                        outcome = Some(CameraPreviewAttempt::ProducedFrames);
                    } else if stop_flag.load(Ordering::Acquire) {
                        outcome = Some(CameraPreviewAttempt::Stopped);
                    } else if refused {
                        outcome = Some(CameraPreviewAttempt::PacketsRefused(error.to_string()));
                    } else {
                        read_error = Some(error);
                    }
                    break;
                }
            }
        }

        done.store(true, Ordering::Release);
        // Nothing reads the pipe any more; closing it lets an FFmpeg still
        // writing exit instead of blocking the `wait`.
        drop(stdout);
        let _ = child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .wait();
        let _ = killer.join();
        outcome.unwrap_or_else(|| {
            let timed_out = race.timed_out();
            let cause = if timed_out {
                format!("no frame within {} ms", first_frame_timeout.as_millis())
            } else {
                read_error.map_or_else(
                    || "ended before the first frame".to_string(),
                    |error| format!("ended before the first frame ({error})"),
                )
            };
            // A killed attempt has nothing more to say; waiting for its
            // stderr would spend the time the next attempt was reserved.
            let stderr_wait = if timed_out {
                Duration::ZERO
            } else {
                STDERR_TAIL_WAIT
            };
            CameraPreviewAttempt::FailedBeforeFirstFrame(format!(
                "{cause}{}",
                stderr_tail(&stderr, stderr_wait)
            ))
        })
    }

    struct FirstFrameDeadline {
        at: Instant,
        race: Arc<FirstFrameRace>,
    }

    const FIRST_FRAME_IDLE: u8 = 0;
    const FIRST_FRAME_LIVE: u8 = 1;
    const FIRST_FRAME_TIMED_OUT: u8 = 2;

    /// The attempt's first-frame race, settled exactly once. The reader claims
    /// Live the moment `read_exact` hands it a frame; the killer claims
    /// TimedOut when the deadline passes with no claim; only the winner acts.
    /// Two separate flags let a deadline landing between the frame's arrival
    /// and the Live flag kill a preview that had just gone live, which the
    /// ladder then treated as "ran live, do not retry".
    #[derive(Debug, Default)]
    pub(super) struct FirstFrameRace(std::sync::atomic::AtomicU8);

    impl FirstFrameRace {
        pub(super) fn claim_live(&self) -> bool {
            self.0
                .compare_exchange(
                    FIRST_FRAME_IDLE,
                    FIRST_FRAME_LIVE,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        }

        pub(super) fn claim_timed_out(&self) -> bool {
            self.0
                .compare_exchange(
                    FIRST_FRAME_IDLE,
                    FIRST_FRAME_TIMED_OUT,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
        }

        pub(super) fn timed_out(&self) -> bool {
            self.0.load(Ordering::Acquire) == FIRST_FRAME_TIMED_OUT
        }
    }

    fn bgra_frame_len(width: u32, height: u32) -> Option<usize> {
        (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)
    }

    fn collect_stderr(stderr: Option<std::process::ChildStderr>) -> Arc<StdMutex<Vec<u8>>> {
        let bytes = Arc::new(StdMutex::new(Vec::new()));
        if let Some(mut stderr) = stderr {
            let target = Arc::clone(&bytes);
            thread::spawn(move || {
                let mut buffer = Vec::new();
                let _ = stderr.read_to_end(&mut buffer);
                *target
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = buffer;
            });
        }
        bytes
    }

    /// Kills the attempt's FFmpeg on Stop, or when it has produced no frame by
    /// the deadline: a dshow graph that opens but never delivers would
    /// otherwise block `read_exact` past the whole start budget.
    fn spawn_stop_flag_killer(
        child: Arc<StdMutex<Child>>,
        done: Arc<AtomicBool>,
        stop_flag: Arc<AtomicBool>,
        first_frame: FirstFrameDeadline,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                // Past the deadline the killer may act only if it wins the
                // race; a reader that already claimed Live keeps its child.
                let stalled =
                    Instant::now() >= first_frame.at && first_frame.race.claim_timed_out();
                if stop_flag.load(Ordering::Acquire) || stalled {
                    let _ = child
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .kill();
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        })
    }

    /// How long a failed attempt waits for FFmpeg's last stderr lines.
    const STDERR_TAIL_WAIT: Duration = Duration::from_millis(300);

    /// The last FFmpeg lines of a reaped attempt. The reader thread publishes
    /// only at EOF, which can trail the child's exit by a few milliseconds.
    fn stderr_tail(stderr: &Arc<StdMutex<Vec<u8>>>, wait: Duration) -> String {
        let deadline = Instant::now() + wait;
        loop {
            let message = {
                let bytes = stderr
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                String::from_utf8_lossy(&bytes).trim().to_string()
            };
            if !message.is_empty() {
                let lines = message
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                let tail = &lines[lines.len().saturating_sub(2)..];
                return format!(": {}", tail.join(" | "));
            }
            if Instant::now() >= deadline {
                return String::new();
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// NV12 (4:2:0 bi-planar Y'CbCr) -> BGRA, parallelized across output rows.
///
/// The conversion is platform-neutral even though AVFoundation is currently
/// its only production caller. Keeping it outside the macOS module makes the
/// pixel seam available to future Linux PipeWire capture without importing an
/// Apple framework module.
#[cfg(any(target_os = "macos", test))]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn nv12_to_bgra(
    y: &[u8],
    y_stride: usize,
    cbcr: &[u8],
    cbcr_stride: usize,
    width: usize,
    height: usize,
    full_range: bool,
    out: &mut [u8],
) {
    let row_bytes = width * 4;
    out.par_chunks_mut(row_bytes)
        .enumerate()
        .for_each(|(row, out_row)| {
            if row >= height {
                return;
            }
            let y_row = &y[row * y_stride..];
            let cbcr_row = &cbcr[(row / 2) * cbcr_stride..];
            for (x, pixel) in out_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let chroma = (x / 2) * 2;
                let (b, g, r) = if full_range {
                    ycbcr_bt709_full_to_bgr(y_row[x], cbcr_row[chroma], cbcr_row[chroma + 1])
                } else {
                    ycbcr_bt709_video_to_bgr(y_row[x], cbcr_row[chroma], cbcr_row[chroma + 1])
                };
                pixel[0] = b;
                pixel[1] = g;
                pixel[2] = r;
                pixel[3] = 255;
            }
        });
}

/// Packed 4:2:2 Y'CbCr -> BGRA, parallelized by row. `uyvy` selects the byte
/// order: UYVY (`2vuy`, Cb Y0 Cr Y1) when true, YUY2 (`yuvs`, Y0 Cb Y1 Cr)
/// when false.
#[cfg(any(target_os = "macos", test))]
fn yuv422_to_bgra(
    plane: &[u8],
    stride: usize,
    width: usize,
    height: usize,
    uyvy: bool,
    out: &mut [u8],
) {
    let row_bytes = width * 4;
    out.par_chunks_mut(row_bytes)
        .enumerate()
        .for_each(|(row, out_row)| {
            if row >= height {
                return;
            }
            let src = &plane[row * stride..];
            for (pair, out8) in out_row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let i = pair * 4;
                let (cb, y0, cr, y1) = if uyvy {
                    (src[i], src[i + 1], src[i + 2], src[i + 3])
                } else {
                    (src[i + 1], src[i], src[i + 3], src[i + 2])
                };
                let (b0, g0, r0) = ycbcr_bt709_video_to_bgr(y0, cb, cr);
                let (b1, g1, r1) = ycbcr_bt709_video_to_bgr(y1, cb, cr);
                out8[0] = b0;
                out8[1] = g0;
                out8[2] = r0;
                out8[3] = 255;
                out8[4] = b1;
                out8[5] = g1;
                out8[6] = r1;
                out8[7] = 255;
            }
        });
}

#[cfg(target_os = "macos")]
mod macos {
    use std::slice;

    use super::*;
    use crate::camera_capture::{CameraFormatSummary, NativeCameraPermission};
    use dispatch2::DispatchQueue;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::{AnyThread, DefinedClass, define_class, msg_send};
    use objc2_av_foundation::{
        AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceFormat,
        AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession,
        AVCaptureSessionPresetInputPriority, AVCaptureVideoDataOutput,
        AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
    };
    use objc2_core_foundation::{CFString, CFType};
    use objc2_core_media::{
        CMClock, CMSampleBuffer, CMSyncConvertTime, CMTime, CMVideoFormatDescriptionGetDimensions,
        kCMSampleBufferAttachmentKey_DroppedFrameReason,
        kCMSampleBufferDroppedFrameReason_Discontinuity,
        kCMSampleBufferDroppedFrameReason_FrameWasLate,
        kCMSampleBufferDroppedFrameReason_OutOfBuffers,
    };
    use objc2_core_video::{
        CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBaseAddressOfPlane,
        CVPixelBufferGetBytesPerRow, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
        CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount,
        CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
        CVPixelBufferUnlockBaseAddress, kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey,
        kCVPixelBufferWidthKey, kCVPixelFormatType_32BGRA,
        kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_422YpCbCr8,
        kCVPixelFormatType_422YpCbCr8_yuvs,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

    unsafe extern "C-unwind" {
        /// Borrow an existing CoreMedia attachment without retaining or allocating on the
        /// AVFoundation callback queue. objc2-core-media gates its owning wrapper behind the
        /// optional CMAttachment feature, so keep this narrow declaration local.
        #[link_name = "CMGetAttachment"]
        fn cm_get_attachment_borrowed(
            target: &CFType,
            key: &CFString,
            attachment_mode_out: *mut u32,
        ) -> *const CFType;
    }

    struct CameraDelegateIvars {
        shared: Arc<StdMutex<PreviewCameraShared>>,
        sync_clock: StdMutex<Option<Retained<CMClock>>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = AnyThread]
        #[ivars = CameraDelegateIvars]
        struct CameraPreviewDelegate;

        unsafe impl NSObjectProtocol for CameraPreviewDelegate {}

        unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraPreviewDelegate {
            #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
            fn capture_output(
                &self,
                _output: &AVCaptureOutput,
                sample_buffer: &CMSampleBuffer,
                _connection: &AVCaptureConnection,
            ) {
                let sync_clock = self
                    .ivars()
                    .sync_clock
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                copy_sample_buffer(sample_buffer, &self.ivars().shared, sync_clock.as_deref());
            }

            #[unsafe(method(captureOutput:didDropSampleBuffer:fromConnection:))]
            fn capture_drop(
                &self,
                _output: &AVCaptureOutput,
                sample_buffer: &CMSampleBuffer,
                _connection: &AVCaptureConnection,
            ) {
                let reason = capture_drop_reason(sample_buffer);
                let mut guard = self
                    .ivars()
                    .shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                guard.capture_drop_reasons.record(reason);
            }
        }
    );

    impl CameraPreviewDelegate {
        fn new(shared: Arc<StdMutex<PreviewCameraShared>>) -> Retained<Self> {
            let delegate = Self::alloc().set_ivars(CameraDelegateIvars {
                shared,
                sync_clock: StdMutex::new(None),
            });
            unsafe { msg_send![super(delegate), init] }
        }

        fn set_sync_clock(&self, clock: Option<Retained<CMClock>>) {
            *self
                .ivars()
                .sync_clock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = clock;
        }
    }

    fn session_sync_clock(session: &AVCaptureSession) -> Option<Retained<CMClock>> {
        if session.respondsToSelector(objc2::sel!(synchronizationClock)) {
            unsafe { session.synchronizationClock() }
        } else {
            #[allow(deprecated)]
            unsafe {
                session.masterClock()
            }
        }
    }

    fn capture_drop_reason(sample_buffer: &CMSampleBuffer) -> CameraCaptureDropReason {
        // SAFETY: CMSampleBuffer is a CoreFoundation attachment bearer. AVFoundation owns both the
        // sample buffer and its attachment throughout this callback, so the borrowed attachment is
        // valid for these bounded type/constant comparisons.
        let bearer = unsafe { &*(std::ptr::from_ref(sample_buffer).cast::<CFType>()) };
        let reason = unsafe {
            cm_get_attachment_borrowed(
                bearer,
                kCMSampleBufferAttachmentKey_DroppedFrameReason,
                std::ptr::null_mut(),
            )
        };
        classify_capture_drop_reason_value(unsafe { reason.as_ref() })
    }

    pub(super) fn classify_capture_drop_reason_value(
        reason: Option<&CFType>,
    ) -> CameraCaptureDropReason {
        let Some(reason) = reason else {
            return CameraCaptureDropReason::Unknown;
        };
        let Some(reason) = reason.downcast_ref::<CFString>() else {
            return CameraCaptureDropReason::Unknown;
        };
        if reason == unsafe { kCMSampleBufferDroppedFrameReason_FrameWasLate } {
            CameraCaptureDropReason::FrameWasLate
        } else if reason == unsafe { kCMSampleBufferDroppedFrameReason_OutOfBuffers } {
            CameraCaptureDropReason::OutOfBuffers
        } else if reason == unsafe { kCMSampleBufferDroppedFrameReason_Discontinuity } {
            CameraCaptureDropReason::Discontinuity
        } else {
            CameraCaptureDropReason::Unknown
        }
    }

    pub fn run_native_camera_preview(
        config: NativeCameraPreviewConfig,
        shared: Arc<StdMutex<PreviewCameraShared>>,
        stop_rx: std_mpsc::Receiver<()>,
        startup_tx: std_mpsc::Sender<NativeCameraStartup>,
    ) {
        autoreleasepool(|_| match start_session(config, Arc::clone(&shared)) {
            Ok(session) => {
                let _ = startup_tx.send(NativeCameraStartup::Live {
                    requested_width: session.requested_width,
                    requested_height: session.requested_height,
                    selected_format_width: session.selected_format_width,
                    selected_format_height: session.selected_format_height,
                    selected_format_min_fps: session.selected_format_min_fps,
                    selected_format_max_fps: session.selected_format_max_fps,
                    width: session.width,
                    height: session.height,
                    selected_fps: session.selected_fps,
                    message: session.message,
                });
                watch_system_effects_until_stop(&session.device, &shared, &stop_rx);
                unsafe {
                    session.session.stopRunning();
                    session.output.setSampleBufferDelegate_queue(None, None);
                }
            }
            Err(error) => {
                let _ = startup_tx.send(error);
            }
        });
    }

    /// Plan 258 S4: until the camera is told to stop, reads macOS Video
    /// Effects on the device every `MACOS_POLL_INTERVAL` into the shared
    /// state the status poll publishes. Apps can't turn these off, so this
    /// only reports them.
    fn watch_system_effects_until_stop(
        device: &AVCaptureDevice,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
        stop_rx: &std_mpsc::Receiver<()>,
    ) {
        loop {
            let effect = autoreleasepool(|_| read_system_effect(device));
            shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .system_effect = effect;
            match stop_rx.recv_timeout(crate::camera_system_effect::MACOS_POLL_INTERVAL) {
                Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// The device's Video Effects flags. Each getter is asked only when the
    /// running macOS has it (Portrait 12, Studio Light 13, background
    /// replacement 15); a missing one reads as off. `None` when the system
    /// has none of them, so the status stays absent.
    fn read_system_effect(device: &AVCaptureDevice) -> Option<crate::protocol::CameraSystemEffect> {
        let responds = |selector: objc2::runtime::Sel| -> bool {
            let responds: bool = unsafe { msg_send![device, respondsToSelector: selector] };
            responds
        };
        let portrait_known = responds(objc2::sel!(isPortraitEffectActive));
        let studio_light_known = responds(objc2::sel!(isStudioLightActive));
        let replacement_known = responds(objc2::sel!(isBackgroundReplacementActive));
        if !portrait_known && !studio_light_known && !replacement_known {
            return None;
        }
        let portrait = portrait_known && unsafe { device.isPortraitEffectActive() };
        let studio_light = studio_light_known && unsafe { device.isStudioLightActive() };
        #[expect(clippy::disallowed_methods, reason = "asked for just above")]
        let replacement = replacement_known && unsafe { device.isBackgroundReplacementActive() };
        Some(crate::camera_system_effect::macos_effect(
            portrait,
            replacement,
            studio_light,
        ))
    }

    struct CameraSession {
        device: Retained<AVCaptureDevice>,
        session: Retained<AVCaptureSession>,
        output: Retained<AVCaptureVideoDataOutput>,
        _input: Retained<AVCaptureDeviceInput>,
        _delegate: Retained<CameraPreviewDelegate>,
        _queue: dispatch2::DispatchRetained<DispatchQueue>,
        _reservation_guard: Option<crate::camera_topology::BandwidthReservationGuard>,
        requested_width: u32,
        requested_height: u32,
        selected_format_width: u32,
        selected_format_height: u32,
        selected_format_min_fps: f64,
        selected_format_max_fps: f64,
        width: u32,
        height: u32,
        selected_fps: f64,
        message: Option<String>,
    }

    fn start_session(
        config: NativeCameraPreviewConfig,
        shared: Arc<StdMutex<PreviewCameraShared>>,
    ) -> Result<CameraSession, NativeCameraStartup> {
        let permission = native_camera_permission();
        if permission != NativeCameraPermission::Authorized {
            return Err(NativeCameraStartup::PermissionNeeded(
                permission_message(permission).to_string(),
            ));
        }

        let unique_id = NSString::from_str(&config.unique_id);
        let Some(device) = (unsafe { AVCaptureDevice::deviceWithUniqueID(&unique_id) }) else {
            return Err(NativeCameraStartup::DeviceMissing(format!(
                "Camera device is missing: {}",
                config.camera_id
            )));
        };

        let (selected, reservation_guard) = select_camera_format(
            &device,
            &config.camera_id,
            &config.layout,
            &config.video,
            &config.bandwidth,
            &shared,
        )
        .ok_or_else(|| {
            NativeCameraStartup::Failed("Camera did not report usable formats.".to_string())
        })?;
        crate::camera_capture::record_negotiated_camera_format(
            &config.camera_id,
            selected.format.width,
            selected.format.height,
        );
        tracing::info!(
            "Camera capture format selected: {}x{}@{:.2} (requested {}x{}@{}, ceiling {:?})",
            selected.format.width,
            selected.format.height,
            selected.format.max_fps,
            selected.requested_width,
            selected.requested_height,
            config.video.fps,
            crate::camera_capture::camera_format_ceiling(&config.camera_id),
        );
        let configured_fps = configure_device(&device, &selected, config.video.fps)?;

        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }.map_err(
            |error| NativeCameraStartup::Failed(format!("Could not open camera: {error}")),
        )?;
        let session = unsafe { AVCaptureSession::new() };
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        let delegate = CameraPreviewDelegate::new(shared);
        // Camera delivery feeds the live preview and the recording. Under
        // system load (2026-08-31 field capture: load ~10/10 cores, camera
        // delivered 17fps into a healthy callback) the default QoS lets
        // macOS starve capture before our own encode/diagnostics work.
        // Targeting the UserInitiated global queue at CREATION confers that
        // QoS; a property setter after creation is a libdispatch client bug
        // that SIGTRAPs on every camera start (the 0.9.88 crash loop —
        // "dispatch queue property setter called after activation").
        let queue = DispatchQueue::new_with_target(
            "com.videorc.preview.camera",
            None,
            Some(&DispatchQueue::global_queue(
                dispatch2::GlobalQueueIdentifier::QualityOfService(
                    dispatch2::DispatchQoS::UserInitiated,
                ),
            )),
        );

        // AVCaptureSession mutators (`addInput`/`addOutput`/`startRunning`) can also
        // raise NSExceptions for sources AVFoundation refuses; guard them so a
        // refusal fails the camera gracefully instead of aborting the backend.
        let session_result = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                session.beginConfiguration();
                if session.canSetSessionPreset(AVCaptureSessionPresetInputPriority) {
                    session.setSessionPreset(AVCaptureSessionPresetInputPriority);
                }
                // VIDEORC_CAMERA_NATIVE_FORMAT=1 opts the camera out of the
                // BGRA zero-copy preference: the device's native YUV wire
                // format halves-or-better the per-frame bytes crossing the
                // system CMIO/XPC camera path AND removes the system-side
                // format conversion (UVCAssistant measured at 45% CPU
                // converting for us, 2026-08-31). Our own CPU converter
                // takes over; A/B with the self_cpu telemetry before making
                // it the default via Metal YUV ingestion.
                let camera_native_format_override =
                    std::env::var("VIDEORC_CAMERA_NATIVE_FORMAT").as_deref() == Ok("1");
                let prefer_zero_copy_source_format =
                    crate::metal_compositor::source_zerocopy_enabled()
                        && !camera_native_format_override;
                let capture_pixel_format =
                    preferred_capture_pixel_format(&output, prefer_zero_copy_source_format);
                tracing::info!(
                    "Native camera capture pixel format: {} ({})",
                    format_fourcc(capture_pixel_format),
                    if capture_pixel_format == kCVPixelFormatType_32BGRA {
                        "BGRA, zero-copy source import"
                    } else {
                        "Y'CbCr, reduced bandwidth"
                    }
                );
                set_capture_video_settings(
                    &output,
                    capture_pixel_format,
                    selected.output_width,
                    selected.output_height,
                );
                output.setAlwaysDiscardsLateVideoFrames(true);
                output.setSampleBufferDelegate_queue(
                    Some(ProtocolObject::from_ref(&*delegate)),
                    Some(&queue),
                );
                if !session.canAddInput(&input) {
                    session.commitConfiguration();
                    return Err(NativeCameraStartup::Failed(
                        "AVFoundation refused the camera input.".to_string(),
                    ));
                }
                session.addInput(&input);
                if !session.canAddOutput(&output) {
                    session.commitConfiguration();
                    return Err(NativeCameraStartup::Failed(
                        "AVFoundation refused the camera preview output.".to_string(),
                    ));
                }
                session.addOutput(&output);
                session.commitConfiguration();
                delegate.set_sync_clock(session_sync_clock(&session));
                session.startRunning();
                if let Some(clock) = session_sync_clock(&session) {
                    delegate.set_sync_clock(Some(clock));
                }
                Ok(negotiated_camera_fps(
                    active_camera_fps(&device),
                    Some(configured_fps),
                    selected.format.max_fps,
                ))
            }))
        };
        let negotiated_fps = match session_result {
            Err(exception) => {
                return Err(NativeCameraStartup::Failed(format!(
                    "Camera capture session was rejected by AVFoundation: {}",
                    describe_camera_exception(exception)
                )));
            }
            Ok(Err(startup)) => return Err(startup),
            Ok(Ok(negotiated_fps)) => negotiated_fps,
        };

        let layout_detail = layout_detail(&config.layout);
        let message = selected
            .fallback_reason
            .map(|reason| format!("{reason} {layout_detail}"))
            .or_else(|| {
                Some(format!(
                    "Native camera preview running with {}x{} at {:.0} fps. {layout_detail}",
                    selected.output_width, selected.output_height, negotiated_fps
                ))
            });

        Ok(CameraSession {
            device,
            session,
            output,
            _input: input,
            _delegate: delegate,
            _queue: queue,
            _reservation_guard: reservation_guard,
            requested_width: selected.requested_width,
            requested_height: selected.requested_height,
            selected_format_width: selected.format.width,
            selected_format_height: selected.format.height,
            selected_format_min_fps: selected.format.min_fps,
            selected_format_max_fps: selected.format.max_fps,
            width: selected.output_width,
            height: selected.output_height,
            selected_fps: negotiated_fps,
            message,
        })
    }

    struct NativeCameraFormatSelection {
        format: CameraFormatSummary,
        native_format: Retained<AVCaptureDeviceFormat>,
        requested_width: u32,
        requested_height: u32,
        output_width: u32,
        output_height: u32,
        fallback_reason: Option<String>,
    }

    fn select_camera_format(
        camera: &AVCaptureDevice,
        camera_id: &str,
        layout: &LayoutSettings,
        video: &VideoSettings,
        bandwidth: &crate::camera_topology::CameraBandwidthStartContext,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
    ) -> Option<(
        NativeCameraFormatSelection,
        Option<crate::camera_topology::BandwidthReservationGuard>,
    )> {
        let formats = unsafe { camera.formats() };
        let mut entries = Vec::new();
        let target_fps = video.fps.clamp(1, 120);

        for index in 0..formats.count() {
            let native_format = formats.objectAtIndex(index);
            let description = unsafe { native_format.formatDescription() };
            let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
            let subtype = unsafe { description.media_sub_type() };
            let pixel_format =
                crate::camera_topology::CameraPixelFormat::from_fourcc(&subtype.to_be_bytes());
            let ranges = unsafe { native_format.videoSupportedFrameRateRanges() };
            for range_index in 0..ranges.count() {
                let range = ranges.objectAtIndex(range_index);
                entries.push((
                    CameraFormatSummary {
                        width: dimensions.width.max(0) as u32,
                        height: dimensions.height.max(0) as u32,
                        min_fps: unsafe { range.minFrameRate() },
                        max_fps: unsafe { range.maxFrameRate() },
                    },
                    pixel_format,
                    native_format.clone(),
                ));
            }
        }

        let target_canvas = camera_capture_target_dimensions(layout, video);
        // Honor an armed adaptive format ceiling on shared USB ports too so a
        // slow >1080p camera still steps down (G13dw M4b blocker 5).
        let ceiling = crate::camera_capture::camera_format_ceiling(camera_id);
        let planned_canvas = ceiling.map_or(target_canvas, |c| {
            crate::camera_capture::apply_camera_step_down_ceiling(target_canvas, c)
        });
        let ceiling_max_long = ceiling.map(|(w, h)| w.max(h));
        let all_supported_specs: Vec<crate::camera_topology::CameraModeSpec> = entries
            .iter()
            .filter(|(_, pixel_format, _)| pixel_format.is_supported_for_planning())
            .map(|(summary, pixel_format, _)| {
                let mode_fps = if summary.max_fps.is_finite() && summary.max_fps > 0.0 {
                    (summary.max_fps.round() as u32).clamp(1, target_fps)
                } else {
                    target_fps
                };
                crate::camera_topology::CameraModeSpec {
                    width: summary.width,
                    height: summary.height,
                    fps: mode_fps,
                    format: *pixel_format,
                }
            })
            .collect();
        let mode_specs: Vec<crate::camera_topology::CameraModeSpec> = match ceiling_max_long {
            Some(max_long) => {
                let within_ceiling: Vec<_> = all_supported_specs
                    .iter()
                    .copied()
                    .filter(|spec| spec.long_side() <= max_long)
                    .collect();
                if within_ceiling.is_empty() {
                    all_supported_specs
                } else {
                    within_ceiling
                }
            }
            None => all_supported_specs,
        };

        let (plan, reservation_guard) = bandwidth.reservations.plan_and_reserve(
            bandwidth.slot_id,
            camera_id.to_string(),
            bandwidth.topology.clone(),
            planned_canvas,
            None,
            1.0,
            target_fps,
            mode_specs,
            bandwidth.configured_peers.clone(),
        );

        if let crate::camera_topology::PlannedCameraMode::Planned { rungs, .. } = &plan {
            set_shared_planned_rung_count(shared, rungs.len());
        }

        // Per #3437 5-point rule: every camera (on air or ready) uses today's
        // normal `choose_camera_format_under_ceiling` on its first try
        // (`initial_rung_offset == 0`). Step-down rungs run ONLY after a real
        // zero-frame warm-up refusal (`initial_rung_offset > 0`).
        if bandwidth.initial_rung_offset > 0
            && let crate::camera_topology::PlannedCameraMode::Planned {
                rungs, full_mode, ..
            } = &plan
            && let Some(chosen_rung) = rungs
                .get(bandwidth.initial_rung_offset)
                .or_else(|| rungs.last())
            && let Some((summary, _, native_format)) = entries
                .iter()
                .filter(|(summary, fmt, _)| {
                    summary.width == chosen_rung.width
                        && summary.height == chosen_rung.height
                        && *fmt == chosen_rung.format
                })
                .max_by_key(|(summary, _, _)| {
                    (
                        summary.max_fps + 0.5 >= f64::from(chosen_rung.fps),
                        (summary.max_fps * 100.0) as u64,
                    )
                })
        {
            let side = match &bandwidth.topology {
                crate::camera_topology::CameraBusTopology::Usb { side, .. } => match side {
                    crate::camera_topology::UsbSide::Unknown => {
                        crate::camera_topology::UsbSide::Usb2
                    }
                    other => *other,
                },
                _ => crate::camera_topology::UsbSide::Unknown,
            };
            let mbps = crate::camera_topology::estimate_mode_bandwidth_mbps(*chosen_rung, side);
            let full_mbps = full_mode
                .map(|m| crate::camera_topology::estimate_mode_bandwidth_mbps(m, side))
                .unwrap_or(mbps);
            if let (Some(guard), Some(bucket)) =
                (&reservation_guard, bandwidth.topology.bucket_key())
            {
                guard.update(camera_id.to_string(), bucket, mbps, full_mbps);
            }
            let mut peers = bandwidth
                .topology
                .bucket_key()
                .map(|bucket| {
                    bandwidth
                        .reservations
                        .open_peers_in_bucket(&bucket, bandwidth.slot_id)
                })
                .unwrap_or_default();
            for peer in &bandwidth.configured_peers {
                if !peers.iter().any(|p| p.camera_id == peer.camera_id) {
                    peers.push(peer.clone());
                }
            }
            let reason = crate::camera_topology::usb_shared_reason_for_mode(
                &bandwidth.topology,
                *full_mode,
                *chosen_rung,
                &peers,
            );
            set_shared_bandwidth_status(shared, reason, full_mode.map(Into::into));
            let (output_width, output_height) = crate::camera_capture::camera_capture_box(
                planned_canvas,
                summary.width,
                summary.height,
            );
            return Some((
                NativeCameraFormatSelection {
                    format: summary.clone(),
                    native_format: native_format.clone(),
                    requested_width: planned_canvas.0,
                    requested_height: planned_canvas.1,
                    output_width,
                    output_height,
                    fallback_reason: None,
                },
                reservation_guard,
            ));
        }

        let summaries = entries
            .iter()
            .map(|(summary, _, _)| summary.clone())
            .collect::<Vec<_>>();
        // An armed adaptive ceiling (Cam Link-class USB bandwidth shortfall)
        // caps the requested capture box; the chooser then prefers the
        // highest format inside it (1080p60 on the Cam Link 4K). The ceiling
        // is oriented like the box, so a portrait canvas clamps to 1080x1920,
        // and the pick under it never returns to a mode above it.
        let (choice, (target_width, target_height)) =
            crate::camera_capture::choose_camera_format_under_ceiling(
                &summaries,
                target_canvas,
                video.fps,
                crate::camera_capture::camera_format_ceiling(camera_id),
            )?;
        let selected_entry = entries
            .into_iter()
            .find(|(summary, _, _)| *summary == choice.format)?;
        let (output_width, output_height) = crate::camera_capture::camera_capture_box(
            (target_width, target_height),
            selected_entry.0.width,
            selected_entry.0.height,
        );

        Some((
            NativeCameraFormatSelection {
                format: selected_entry.0,
                native_format: selected_entry.2,
                requested_width: target_width,
                requested_height: target_height,
                output_width,
                output_height,
                fallback_reason: choice.fallback_reason,
            },
            reservation_guard,
        ))
    }

    fn configure_device(
        device: &AVCaptureDevice,
        format: &NativeCameraFormatSelection,
        requested_fps: u32,
    ) -> Result<f64, NativeCameraStartup> {
        unsafe { device.lockForConfiguration() }.map_err(|error| {
            NativeCameraStartup::Failed(format!("Could not configure camera: {error}"))
        })?;

        // `setActiveFormat` and the frame-duration setters raise Objective-C
        // NSExceptions for inputs the device rejects — capture cards such as the
        // Cam Link 4K only run at a fixed fractional rate (e.g. 59.94fps), so an
        // integer frame duration like 1/60 is "not supported". A foreign exception
        // unwinding into Rust aborts the entire backend (SIGABRT), so every
        // throwing call is guarded with `objc2::exception::catch`. The active format
        // is essential (fail gracefully if rejected); the frame-duration is
        // best-effort (keep the device's native cadence if rejected).
        let format_result = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                device.setActiveFormat(&format.native_format)
            }))
        };
        if let Err(exception) = format_result {
            unsafe { device.unlockForConfiguration() };
            return Err(NativeCameraStartup::Failed(format!(
                "Camera rejected the selected {}x{} format: {}",
                format.output_width,
                format.output_height,
                describe_camera_exception(exception)
            )));
        }

        // Resolve the requested rate against the ACTIVE format's own advertised
        // ranges, and at a range endpoint request the range's own CMTime
        // verbatim — AVFoundation validates the duration against those
        // rationals exactly, so no decimal approximation of a fractional
        // endpoint (29.97, 30.00003) survives the comparison.
        let ranges = unsafe { format.native_format.videoSupportedFrameRateRanges() };
        let range_bounds = (0..ranges.count())
            .map(|index| {
                let range = ranges.objectAtIndex(index);
                unsafe { (range.minFrameRate(), range.maxFrameRate()) }
            })
            .collect::<Vec<_>>();
        tracing::info!(
            "Camera capture configured: {}x{} (requested {}x{}), advertised ranges {:?}, requesting {} fps",
            format.format.width,
            format.format.height,
            format.requested_width,
            format.requested_height,
            range_bounds,
            requested_fps,
        );
        let mut applied_fps = None;
        if let Some(resolution) = resolve_camera_frame_rate(requested_fps, &range_bounds) {
            let range = ranges.objectAtIndex(resolution.range_index);
            let frame_duration = match resolution.endpoint {
                CameraFrameRateEndpoint::RangeMax => unsafe { range.minFrameDuration() },
                CameraFrameRateEndpoint::RangeMin => unsafe { range.maxFrameDuration() },
                CameraFrameRateEndpoint::Interior => {
                    // Nanosecond timescale keeps an interior rate within any
                    // range wide enough to contain it.
                    let timescale = 1_000_000_000_i32;
                    let value = (f64::from(timescale) / resolution.effective_fps).round() as i64;
                    unsafe { CMTime::new(value.max(1), timescale) }
                }
            };
            let effective_fps = resolution.effective_fps;
            let frame_rate_result = unsafe {
                objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                    device.setActiveVideoMinFrameDuration(frame_duration);
                    device.setActiveVideoMaxFrameDuration(frame_duration);
                }))
            };
            if let Err(exception) = frame_rate_result {
                tracing::warn!(
                    "Camera kept its native frame cadence ({effective_fps:.3} fps frame duration was rejected): {}",
                    describe_camera_exception(exception)
                );
            } else {
                tracing::info!(
                    "Camera frame duration set: {effective_fps:.3} fps ({:?} of range {})",
                    resolution.endpoint,
                    resolution.range_index,
                );
                applied_fps = Some(effective_fps);
            }
        }

        let negotiated_fps = negotiated_camera_fps(
            active_camera_fps(device),
            applied_fps,
            format.format.max_fps,
        );
        unsafe { device.unlockForConfiguration() };
        Ok(negotiated_fps)
    }

    fn active_camera_fps(device: &AVCaptureDevice) -> Option<f64> {
        unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                let seconds = device.activeVideoMinFrameDuration().seconds();
                if seconds.is_finite() && seconds > 0.0 {
                    Some(1.0 / seconds)
                } else {
                    None
                }
            }))
        }
        .ok()
        .flatten()
    }

    /// Format an Objective-C exception caught around an AVFoundation call into a
    /// human-readable reason (name + reason), for diagnostics instead of a crash.
    fn describe_camera_exception(
        exception: Option<objc2::rc::Retained<objc2::exception::Exception>>,
    ) -> String {
        match exception {
            Some(exception) => format!("{exception:?}"),
            None => "unknown Objective-C exception".to_string(),
        }
    }

    /// Whether a capture pixel format is a Y'CbCr format the conversion path handles.
    fn is_yuv_capture_format(format: u32) -> bool {
        format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            || format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
            || format == kCVPixelFormatType_422YpCbCr8
            || format == kCVPixelFormatType_422YpCbCr8_yuvs
    }

    /// Pick the best capture pixel format for the current source import mode.
    /// Source zero-copy needs a BGRA CoreVideo texture view today; otherwise keep the
    /// previous bandwidth-efficient Y'CbCr preference.
    fn preferred_capture_pixel_format(
        output: &AVCaptureVideoDataOutput,
        prefer_zero_copy_source_format: bool,
    ) -> u32 {
        let available = unsafe { output.availableVideoCVPixelFormatTypes() };
        let formats: Vec<u32> = (0..available.count())
            .map(|index| available.objectAtIndex(index).unsignedIntValue())
            .collect();
        tracing::info!(
            "Camera advertises capture formats (native first): {}",
            formats
                .iter()
                .map(|format| format_fourcc(*format))
                .collect::<Vec<_>>()
                .join(", ")
        );
        select_preferred_capture_pixel_format(&formats, prefer_zero_copy_source_format)
    }

    /// Pick the best capture pixel format from an advertised list.
    /// 4:2:0 / 4:2:2 Y'CbCr are ~3/8 and ~1/2 the bytes of BGRA, so a bandwidth-limited
    /// USB capture card (e.g. a Cam Link 4K at 4K) can deliver more frames per second.
    /// `availableVideoCVPixelFormatTypes` is ordered most-efficient-first, so without
    /// source zero-copy the first entry is the device's native wire format. Requesting a
    /// *non*-native format forces a slow host conversion (NV12 on a 4:2:2 card drops it
    /// to a few fps), so we take the first advertised format we can convert ourselves;
    /// BGRA only if no YUV is offered.
    pub(super) fn select_preferred_capture_pixel_format(
        formats: &[u32],
        prefer_zero_copy_source_format: bool,
    ) -> u32 {
        if prefer_zero_copy_source_format && formats.contains(&kCVPixelFormatType_32BGRA) {
            return kCVPixelFormatType_32BGRA;
        }
        formats
            .iter()
            .copied()
            .find(|format| is_yuv_capture_format(*format))
            .unwrap_or(kCVPixelFormatType_32BGRA)
    }

    unsafe fn set_capture_video_settings(
        output: &AVCaptureVideoDataOutput,
        pixel_format_type: u32,
        width: u32,
        height: u32,
    ) {
        let pixel_format_key: &NSString =
            unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString) };
        let width_key: &NSString =
            unsafe { &*(kCVPixelBufferWidthKey as *const _ as *const NSString) };
        let height_key: &NSString =
            unsafe { &*(kCVPixelBufferHeightKey as *const _ as *const NSString) };
        let pixel_format = NSNumber::new_u32(pixel_format_type);
        let width = NSNumber::new_u32(width);
        let height = NSNumber::new_u32(height);
        let settings = NSDictionary::<NSString, NSNumber>::from_slices(
            &[pixel_format_key, width_key, height_key],
            &[&pixel_format, &width, &height],
        );
        let settings = unsafe { settings.cast_unchecked::<NSString, AnyObject>() };
        unsafe {
            output.setVideoSettings(Some(settings));
        }
    }

    fn copy_sample_buffer(
        sample_buffer: &CMSampleBuffer,
        shared: &Arc<StdMutex<PreviewCameraShared>>,
        sync_clock: Option<&CMClock>,
    ) {
        let callback_started_at = Instant::now();
        let host_clock = unsafe { CMClock::host_time_clock() };
        let host_now_seconds = cm_time_seconds(unsafe { host_clock.time() });
        let raw_sample_pts = unsafe { sample_buffer.presentation_time_stamp() };
        let sample_pts_seconds = cm_time_seconds(raw_sample_pts);
        let host_pts = match sync_clock {
            Some(clock) => unsafe { CMSyncConvertTime(raw_sample_pts, clock, &host_clock) },
            None => raw_sample_pts,
        };
        let host_pts_seconds = cm_time_seconds(host_pts);
        // Plan 258 S3: read once here so an armed BGRA frame skips the CPU
        // copy; the publish below checks again under the same lock as arming.
        let (effect_armed, held_pictures) = {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .capture_timings
                .record_callback_at(callback_started_at);
            guard.capture_timings.record_sample_pts(sample_pts_seconds);
            guard.capture_callback_count = guard.capture_callback_count.saturating_add(1);
            let held = guard.frame_store.is_held();
            (
                guard.effect.is_armed(),
                held.then(|| Arc::clone(&guard.held_pictures)),
            )
        };

        let Some(pixel_buffer) = (unsafe { sample_buffer.image_buffer() }) else {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.dropped_frames = guard.dropped_frames.saturating_add(1);
            return;
        };

        let pixel_format = CVPixelBufferGetPixelFormatType(&pixel_buffer);
        if !is_supported_capture_format(pixel_format) {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.dropped_frames = guard.dropped_frames.saturating_add(1);
            return;
        }

        let width = CVPixelBufferGetWidth(&pixel_buffer) as u32;
        let height = CVPixelBufferGetHeight(&pixel_buffer) as u32;

        if width == 0 || height == 0 {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.dropped_frames = guard.dropped_frames.saturating_add(1);
            return;
        }

        let grey = camera_frames::pre_effect_grey(
            shared,
            callback_started_at,
            (width, height),
            |max_side| grey_of_pixel_buffer(&pixel_buffer, max_side),
        );

        let width_usize = width as usize;
        let height_usize = height as usize;
        let row_bytes = width_usize * 4;
        let frame_bytes = row_bytes * height_usize;
        let source_zerocopy_enabled = crate::metal_compositor::source_zerocopy_enabled();
        let source_pixel_buffer =
            if source_zerocopy_enabled && pixel_format == kCVPixelFormatType_32BGRA {
                match held_pictures {
                    // The stage takes this frame; the store never gets it.
                    Some(_) if effect_armed => None,
                    // Without a copy the frame goes on as bytes.
                    Some(pictures) => pictures
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .copy(&pixel_buffer),
                    None => Some(crate::frame_store::RetainedPixelBuffer::new(
                        pixel_buffer.clone(),
                    )),
                }
            } else {
                None
            };
        // Plan 260 S1.8c: while a room keeps the camera (the backend
        // publishes it), the frames keep their CPU bytes for the room.
        let raw_skip_cpu_copy = should_skip_camera_capture_cpu_copy(source_pixel_buffer.is_some())
            && !crate::room_camera_source::kept_for_room();
        // The stage reads a BGRA camera buffer in place (Vision and Metal).
        let effect_takes_buffer = effect_armed && pixel_format == kCVPixelFormatType_32BGRA;
        let skip_cpu_copy = raw_skip_cpu_copy || effect_takes_buffer;
        let (bytes, pixel_buffer_lock_ms, row_copy_ms) = if skip_cpu_copy {
            (Vec::new(), 0.0, 0.0)
        } else {
            let lock_started_at = Instant::now();
            let lock_result = unsafe {
                CVPixelBufferLockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly)
            };
            let pixel_buffer_lock_ms = lock_started_at.elapsed().as_secs_f64() * 1000.0;
            if lock_result != 0 {
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                return;
            }

            let mut bytes = {
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(buffer) = guard.frame_store.checkout_spare_buffer(frame_bytes) {
                    buffer
                } else {
                    guard.frame_store.record_buffer_allocation();
                    drop(guard);
                    vec![0; frame_bytes]
                }
            };

            // Fill `bytes` with BGRA, converting from whichever pixel format the device
            // delivers (BGRA passthrough, or NV12 / UYVY Y'CbCr -> BGRA). The downstream
            // pipeline stays BGRA, so only this fill changes per format.
            let copy_started_at = Instant::now();
            let filled = unsafe {
                fill_bgra_from_pixel_buffer(
                    &pixel_buffer,
                    pixel_format,
                    width_usize,
                    height_usize,
                    &mut bytes,
                )
            };
            let row_copy_ms = copy_started_at.elapsed().as_secs_f64() * 1000.0;
            unsafe {
                CVPixelBufferUnlockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
            }
            if !filled {
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                return;
            }
            (bytes, pixel_buffer_lock_ms, row_copy_ms)
        };

        let publish_started_at = Instant::now();
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let (captured_at, host_pts_lag) = super::resolve_camera_captured_at(
            callback_started_at,
            host_now_seconds,
            host_pts_seconds,
            guard.last_captured_at,
        );
        guard.last_captured_at = Some(captured_at);
        let arrival_lag = callback_started_at.saturating_duration_since(captured_at);
        guard.frame_store.set_arrival_lag(arrival_lag);
        guard.grey_tap.store(captured_at, grey);
        if !guard.logged_host_pts_alignment {
            guard.logged_host_pts_alignment = true;
            match host_pts_lag {
                Some(lag) => tracing::info!(
                    initial_lag_ms = lag.as_millis() as u64,
                    sync_clock_present = sync_clock.is_some(),
                    "Native camera CMIO host-PTS alignment active"
                ),
                None => tracing::info!(
                    sync_clock_present = sync_clock.is_some(),
                    "Native camera CMIO host-PTS unavailable or outside host domain; using callback clock"
                ),
            }
        }
        guard.frames_captured = guard.frames_captured.saturating_add(1);
        guard.capture_pixel_format = Some(pixel_format);
        guard.frames_in_window = guard.frames_in_window.saturating_add(1);
        let window_started = *guard.window_started_at.get_or_insert(now);
        let elapsed = window_started.elapsed();
        if elapsed >= Duration::from_millis(500) {
            guard.source_fps =
                Some(guard.frames_in_window as f64 / elapsed.as_secs_f64().max(0.001));
            guard.frames_in_window = 0;
            guard.window_started_at = Some(now);
        }
        let sequence = guard.frames_captured;
        // Plan 258 S3 (D2): with an effect on, the stage takes the frame and
        // the store only ever gets it processed or the cover.
        if guard.effect.is_armed() {
            let pixels = if pixel_format == kCVPixelFormatType_32BGRA {
                effect_stage::EffectPixels::PixelBuffer(
                    crate::frame_store::RetainedPixelBuffer::new(pixel_buffer.clone()),
                )
            } else if !bytes.is_empty() {
                effect_stage::EffectPixels::Bytes(bytes)
            } else {
                guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                return;
            };
            let frame = effect_stage::EffectFrame {
                width,
                height,
                pixels,
            };
            let pending = effect_stage::on_armed_capture(&mut guard, frame, sequence, captured_at);
            drop(guard);
            if let Some(pending) = pending {
                effect_stage::finish_cover(shared, pending);
            }
            return;
        }
        if skip_cpu_copy && !raw_skip_cpu_copy {
            // Armed when the callback began and Off now: this frame has no
            // copied bytes for the raw path; the next one does.
            guard.dropped_frames = guard.dropped_frames.saturating_add(1);
            return;
        }
        guard.frame_store.publish_with_source_handles(
            sequence,
            width,
            height,
            PreviewCameraPixelFormat::Bgra8,
            captured_at,
            bytes,
            None,
            source_pixel_buffer,
        );
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard.capture_timings.record_valid_frame(
            pixel_buffer_lock_ms,
            row_copy_ms,
            publish_ms,
            frame_bytes as u64,
        );
    }

    /// Render a CoreVideo pixel-format OSType as its FourCC string (e.g. `420v`).
    pub(super) fn format_fourcc(format: u32) -> String {
        String::from_utf8_lossy(&format.to_be_bytes()).into_owned()
    }

    /// Capture pixel formats the conversion path can turn into BGRA.
    fn is_supported_capture_format(format: u32) -> bool {
        format == kCVPixelFormatType_32BGRA || is_yuv_capture_format(format)
    }

    /// Fill `out` (width*height*4 BGRA) from a locked capture `CVPixelBuffer`,
    /// converting Y'CbCr (NV12 / UYVY) to BGRA when needed. Returns false if the
    /// buffer's planes are unexpectedly missing. The caller holds the buffer lock.
    unsafe fn fill_bgra_from_pixel_buffer(
        pixel_buffer: &CVPixelBuffer,
        pixel_format: u32,
        width: usize,
        height: usize,
        out: &mut [u8],
    ) -> bool {
        if pixel_format == kCVPixelFormatType_32BGRA {
            let base = CVPixelBufferGetBaseAddress(pixel_buffer);
            if base.is_null() {
                return false;
            }
            let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
            let row_bytes = width * 4;
            let source = base.cast::<u8>();
            for row in 0..height {
                let source_row =
                    unsafe { slice::from_raw_parts(source.add(row * stride), row_bytes) };
                out[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(source_row);
            }
            return true;
        }

        if pixel_format == kCVPixelFormatType_422YpCbCr8
            || pixel_format == kCVPixelFormatType_422YpCbCr8_yuvs
        {
            let base = CVPixelBufferGetBaseAddress(pixel_buffer);
            if base.is_null() {
                return false;
            }
            let stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
            let plane = unsafe { slice::from_raw_parts(base.cast::<u8>(), stride * height) };
            // '2vuy' is UYVY (Cb Y0 Cr Y1); 'yuvs' is YUY2 (Y0 Cb Y1 Cr).
            let uyvy = pixel_format == kCVPixelFormatType_422YpCbCr8;
            yuv422_to_bgra(plane, stride, width, height, uyvy, out);
            return true;
        }

        // Bi-planar NV12: plane 0 = Y, plane 1 = interleaved CbCr (Cb, Cr, ...).
        if CVPixelBufferGetPlaneCount(pixel_buffer) < 2 {
            return false;
        }
        let full_range = pixel_format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
        let y_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 0);
        let cbcr_base = CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 1);
        if y_base.is_null() || cbcr_base.is_null() {
            return false;
        }
        let y_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 0);
        let cbcr_stride = CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 1);
        let y_height = CVPixelBufferGetHeightOfPlane(pixel_buffer, 0);
        let cbcr_height = CVPixelBufferGetHeightOfPlane(pixel_buffer, 1);
        let y = unsafe { slice::from_raw_parts(y_base.cast::<u8>(), y_stride * y_height) };
        let cbcr =
            unsafe { slice::from_raw_parts(cbcr_base.cast::<u8>(), cbcr_stride * cbcr_height) };
        nv12_to_bgra(
            y,
            y_stride,
            cbcr,
            cbcr_stride,
            width,
            height,
            full_range,
            out,
        );
        true
    }

    /// Plan 278 D2: a capture buffer's grey at most `max_side` on its longer
    /// side, read in place. Every format this capture delivers carries it:
    /// BGRA through the shared BGRA reader's weights, Y'CbCr as its luma.
    pub(super) fn grey_of_pixel_buffer(
        pixel_buffer: &CVPixelBuffer,
        max_side: u32,
    ) -> Option<crate::screen_frames::LumaImage> {
        use camera_frames::{LumaLayout, downscale_luma};
        let width = CVPixelBufferGetWidth(pixel_buffer) as u32;
        let height = CVPixelBufferGetHeight(pixel_buffer) as u32;
        let pixel_format = CVPixelBufferGetPixelFormatType(pixel_buffer);
        if height == 0 || !is_supported_capture_format(pixel_format) {
            return None;
        }
        let layout = if pixel_format == kCVPixelFormatType_32BGRA {
            None
        } else if pixel_format == kCVPixelFormatType_422YpCbCr8 {
            Some(LumaLayout::Uyvy)
        } else if pixel_format == kCVPixelFormatType_422YpCbCr8_yuvs {
            Some(LumaLayout::Yuy2)
        } else {
            Some(LumaLayout::Plane {
                full_range: pixel_format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            })
        };
        // SAFETY: a read-only lock around one bounded read: `stride * height`
        // bytes of the packed buffer, or of the first plane, whose height is
        // the picture's.
        unsafe {
            if CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return None;
            }
            let (base, stride) = if matches!(layout, Some(LumaLayout::Plane { .. })) {
                (
                    CVPixelBufferGetBaseAddressOfPlane(pixel_buffer, 0),
                    CVPixelBufferGetBytesPerRowOfPlane(pixel_buffer, 0),
                )
            } else {
                (
                    CVPixelBufferGetBaseAddress(pixel_buffer),
                    CVPixelBufferGetBytesPerRow(pixel_buffer),
                )
            };
            let grey = (!base.is_null()).then(|| {
                let bytes = slice::from_raw_parts(base.cast::<u8>(), stride * height as usize);
                match layout {
                    Some(layout) => {
                        downscale_luma(bytes, (width, height), stride, layout, max_side)
                    }
                    None => {
                        crate::screen_frames::downscale_bgra(bytes, width, height, stride, max_side)
                            .map(|image| image.luma())
                    }
                }
            });
            CVPixelBufferUnlockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
            grey.flatten()
        }
    }

    fn cm_time_seconds(time: CMTime) -> Option<f64> {
        let seconds = unsafe { time.seconds() };
        seconds.is_finite().then_some(seconds)
    }

    fn native_camera_permission() -> NativeCameraPermission {
        let Some(video_media_type) = (unsafe { AVMediaTypeVideo }) else {
            return NativeCameraPermission::Unknown;
        };
        match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video_media_type) } {
            status if status == AVAuthorizationStatus::Authorized => {
                NativeCameraPermission::Authorized
            }
            status if status == AVAuthorizationStatus::NotDetermined => {
                NativeCameraPermission::NotDetermined
            }
            status if status == AVAuthorizationStatus::Denied => NativeCameraPermission::Denied,
            status if status == AVAuthorizationStatus::Restricted => {
                NativeCameraPermission::Restricted
            }
            _ => NativeCameraPermission::Unknown,
        }
    }

    fn permission_message(permission: NativeCameraPermission) -> &'static str {
        match permission {
            NativeCameraPermission::Authorized => "Camera permission is authorized.",
            NativeCameraPermission::NotDetermined => "Camera permission has not been granted yet.",
            NativeCameraPermission::Denied => "Camera permission is denied.",
            NativeCameraPermission::Restricted => "Camera permission is restricted by macOS.",
            NativeCameraPermission::Unknown => "Camera permission state is unknown.",
        }
    }

    fn layout_detail(layout: &LayoutSettings) -> String {
        format!(
            "Layout preserves {:?} fit, mirror {}, zoom {}%.",
            layout.camera_fit,
            if layout.camera_mirror { "on" } else { "off" },
            layout.camera_zoom
        )
    }
}

/// Plan 279 M2b: what a pool entry is doing, for `cameras.status` and the
/// keeper (`camera_pool.rs`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CameraEntryView {
    pub status: PreviewCameraStatus,
    /// A native session, or one on its way in or out, owns the device.
    pub busy: bool,
    pub starting: bool,
    pub active: bool,
    /// The session's canvas and FFmpeg, to see whether it still fits.
    pub canvas: Option<(VideoSettings, String)>,
    pub unplugged: bool,
    /// Age of the newest frame, read now rather than at the last poll. `None`
    /// until an output has a frame to show.
    pub frame_age: Option<Duration>,
    pub frame_size: Option<(u32, u32)>,
    pub live_for: Option<Duration>,
    pub lent_to_talk_show: bool,
    pub bandwidth_reason: Option<videorc_protocol::cameras::PoolCameraReason>,
    pub bandwidth_full_mode: Option<videorc_protocol::cameras::PoolCameraMode>,
    pub usb_full_revision: Option<u64>,
    pub macos_warmup_rung_offset: usize,
    pub planned_rung_count: usize,
}

/// The entry runs a camera, or is opening or closing one.
pub(crate) fn camera_slot_is_busy(slot: &PreviewCameraRuntime) -> bool {
    slot.active.is_some()
        || slot.starting.is_some()
        || slot.pending_native.is_some()
        || slot.pending_stop_generation.is_some()
}

pub(crate) async fn camera_entry_view(camera: &PreviewCameraSlot) -> CameraEntryView {
    let slot = camera.lock().await;
    let frame = slot.active.as_ref().and_then(|active| {
        active
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .newest_of_a_shown_camera()
            .map(|frame| (frame.captured_at.elapsed(), (frame.width, frame.height)))
    });
    CameraEntryView {
        status: slot.status.clone(),
        busy: camera_slot_is_busy(&slot),
        starting: slot.starting.is_some(),
        active: slot.active.is_some() && slot.pending_stop_generation.is_none(),
        canvas: slot
            .active
            .as_ref()
            .map(|active| (active.video.clone(), active.ffmpeg_path.clone())),
        unplugged: slot.disconnected.is_some(),
        frame_age: frame.map(|(age, _)| age),
        frame_size: frame.map(|(_, size)| size),
        live_for: slot.live_acked_at.map(|at| at.elapsed()),
        lent_to_talk_show: slot.lent_to_talk_show,
        bandwidth_reason: slot.bandwidth_reason.clone(),
        bandwidth_full_mode: slot.bandwidth_full_mode,
        usb_full_revision: slot.usb_full_revision,
        macos_warmup_rung_offset: slot.macos_warmup_rung_offset,
        planned_rung_count: slot.planned_rung_count,
    }
}

/// Open `params`' camera in its own entry, off air (plan 279 M2b): no layout
/// intent, no capture recovery, no `preview.camera.status`, and Record never
/// waits for it. Answers once the start is admitted or refused.
pub(crate) async fn start_ready_camera(
    state: &AppState,
    camera: &PreviewCameraSlot,
    params: PreviewCameraStartParams,
) -> Result<(), String> {
    let camera_id = params
        .sources
        .camera_id
        .clone()
        .ok_or_else(|| "No camera is selected.".to_string())?;
    let source = selected_camera_source(&camera_id)
        .ok_or_else(|| "Selected camera is not a supported Videorc camera source.".to_string())?;
    let unique_id = source.device_unique_id().to_string();
    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path.clone());
    #[cfg(target_os = "windows")]
    let unique_id = if crate::camera_fixture::is_fixture_unique_id(&unique_id) {
        unique_id
    } else {
        resolve_windows_camera_target(state, &ffmpeg_path, &camera_id, &unique_id).await?
    };
    let target_fps = params.video.fps.clamp(1, 120);
    let source_key = SourceKey::camera(camera_id.clone());
    let key = PreviewCameraStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: ffmpeg_path.clone(),
        video: params.video.clone(),
        target_fps,
        capture_target: camera_capture_target_dimensions(&params.layout, &params.video),
    };
    let lease = {
        let mut slot = camera.lock().await;
        // The scene took the camera, or someone is already starting or
        // stopping it, since the keeper looked.
        if state.process_shutdown_requested()
            || !state.cameras.holds(&source_key, camera)
            || slot.lent_to_talk_show
            || slot.starting.is_some()
            || slot.pending_stop_generation.is_some()
            // The app's own start went through first: never restart it.
            || (state.cameras.is_main(camera) && slot.active.is_some())
        {
            return Ok(());
        }
        {
            let mut registry = state.source_registry.lock().await;
            registry.acquire(source_key.clone(), SourceConsumerReason::Ready);
            registry.set_status(source_key.clone(), SourceLifecycleStatus::Starting);
        }
        slot.disconnected = None;
        slot.failed_recovery_retry = None;
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let mut lease = PreviewCameraStartLease::new(camera, key.clone(), slot.start_generation);
        lease.consumer = SourceConsumerReason::Ready;
        slot.starting_transition_completion = Some(Arc::clone(&lease.transition_completion));
        slot.status = PreviewCameraStatus {
            state: PreviewCameraState::Starting,
            camera_id: Some(camera_id.clone()),
            device_unique_id: Some(unique_id.clone()),
            target_fps,
            ..idle_status(Some("Getting this camera ready.".to_string()))
        };
        slot.run_id = None;
        *slot.source_key = Some(source_key.clone());
        slot.starting = Some(key.clone());
        slot.starting_recovery_epoch = None;
        slot.starting_layout_intent_id = None;
        slot.usb_full_revision = None;
        lease
    };
    log_camera_generation(lease.generation, "ready-start", &key, &params.layout);
    queue_registered_preview_camera(
        state.clone(),
        PreparedCameraStart {
            camera_id,
            device_unique_id: unique_id,
            ffmpeg_path,
            target_fps,
            source_key,
            params,
            lease,
            layout_intent_id: None,
            recovery: None,
        },
        None,
    );
    state.cameras.wake();
    Ok(())
}

/// Close a camera nobody needs any more. The pool drops its entry once the
/// device is released.
pub(crate) async fn close_ready_camera(state: &AppState, camera: &PreviewCameraSlot) {
    if state.cameras.is_main(camera) {
        return;
    }
    if let Some(key) = camera.lock().await.source_key.clone() {
        state
            .source_registry
            .lock()
            .await
            .release(&key, &SourceConsumerReason::Ready);
    }
    let _ = try_begin_preview_camera_stop_supervised(
        state,
        camera,
        CameraStopForce::Beside,
        None,
        None,
    )
    .await;
}

/// Plan 279 M4: stop a ready camera that has no room on its USB port (macOS:
/// it delivered zero frames on a shared USB 1/2 bucket; everywhere: it gives
/// way to the camera going on air), wait for the stop supervisor to join the
/// capture thread and clear transient fields, and only then mark the slot
/// `Failed` with `UsbFull` at the post-teardown reservation revision (G13dw M4b
/// blocker 4). Never touches the main camera.
pub(crate) async fn pause_ready_camera_usb_full(
    state: &AppState,
    camera: &PreviewCameraSlot,
    camera_id: String,
    reason: videorc_protocol::cameras::PoolCameraReason,
) -> bool {
    if state.cameras.is_main(camera) {
        return false;
    }
    let before_stop_generation = {
        let slot = camera.lock().await;
        slot.start_generation
    };
    if let Some(key) = camera.lock().await.source_key.clone() {
        state
            .source_registry
            .lock()
            .await
            .release(&key, &SourceConsumerReason::Ready);
    }
    let stop = try_begin_preview_camera_stop_supervised(
        state,
        camera,
        CameraStopForce::Beside,
        None,
        None,
    )
    .await;
    let expected_generation = match stop {
        Some(PreviewCameraStop {
            completion: Some(handle),
            ..
        }) => {
            let _ = handle.await;
            before_stop_generation.wrapping_add(1).max(1)
        }
        Some(PreviewCameraStop {
            completion: None, ..
        }) => before_stop_generation,
        None => return false,
    };
    if state.cameras.is_main(camera) {
        return false;
    }
    let revision = state.camera_reservations.revision();
    let updated = {
        let mut slot = camera.lock().await;
        if slot.start_generation != expected_generation || camera_slot_is_busy(&slot) {
            false
        } else {
            slot.status.state = PreviewCameraState::Failed;
            slot.status.camera_id = Some(camera_id);
            slot.bandwidth_reason = Some(reason);
            slot.usb_full_revision = Some(revision);
            slot.macos_warmup_rung_offset = 0;
            slot.planned_rung_count = 0;
            true
        }
    };
    if updated {
        state.cameras.wake();
    }
    updated
}

/// The camera that `paused` gave way to runs now: the port is full for certain,
/// and nothing that closed since then made room on it.
pub(crate) async fn confirm_usb_full(
    state: &AppState,
    paused: &PreviewCameraSlot,
    on_air_camera_id: &str,
) {
    let mut slot = paused.lock().await;
    if slot.status.state == PreviewCameraState::Failed && !camera_slot_is_busy(&slot) {
        slot.bandwidth_reason = Some(videorc_protocol::cameras::PoolCameraReason::UsbFull {
            other_camera_ids: vec![on_air_camera_id.to_string()],
            suspected: false,
        });
        slot.usb_full_revision = Some(state.camera_reservations.revision());
    }
}

/// The start that `paused` gave way to came to nothing: the keeper may open it
/// again, whatever else changed on the port.
pub(crate) async fn lift_usb_full_pause(paused: &PreviewCameraSlot) {
    let mut slot = paused.lock().await;
    if slot.status.state == PreviewCameraState::Failed && !camera_slot_is_busy(&slot) {
        slot.usb_full_revision = None;
    }
}

/// Put a ready camera's own background and mirror on its running session.
pub(crate) async fn apply_ready_camera_background(
    state: &AppState,
    camera: &PreviewCameraSlot,
    layout: &LayoutSettings,
) {
    let slot = camera.lock().await;
    if let Some(active) = slot.active.as_ref() {
        apply_camera_background_to_shared(state, &active.camera_id, &active.shared, layout);
    }
}

/// Goes up by one with every start and every stop.
#[cfg(test)]
pub(crate) async fn test_start_generation(camera: &PreviewCameraSlot) -> u64 {
    camera.lock().await.start_generation
}

#[cfg(test)]
pub(crate) async fn test_camera_generation(camera: &PreviewCameraSlot) -> Option<u64> {
    *camera.lock().await.active_generation
}

/// Whether the camera's store holds raw frames: its effect stage is off.
#[cfg(test)]
pub(crate) async fn test_raw_frames_reach_consumers(camera: &PreviewCameraSlot) -> bool {
    let slot = camera.lock().await;
    let shared = Arc::clone(&slot.active.as_ref().expect("a running camera").shared);
    drop(slot);
    let guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.effect.raw_read_epoch().is_some()
}

#[cfg(test)]
pub(crate) fn test_idle_status() -> PreviewCameraStatus {
    idle_status(None)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::protocol::{
        CameraCorner, CameraFit, CameraShape, CameraSize, CameraTransformMode, LayoutPreset,
        SideBySideCameraSide, SideBySideSplit, VideoPreset,
    };
    use crate::storage::Database;
    use tokio::sync::{broadcast, oneshot};

    /// Plan 255 review: the waiting still goes out on every tick, as a camera
    /// frame must, but it is drawn once per text and copied into the store's
    /// recycled buffers, never a new frame-sized allocation per tick.
    #[test]
    fn the_srt_still_is_drawn_once_and_reuses_the_stores_buffers() {
        let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
        let (width, height) = (16_u32, 9_u32);
        let len = (width * height * 4) as usize;
        let mut still = SrtStill::default();
        let mut draws = Vec::new();
        let latest = |shared: &Arc<StdMutex<PreviewCameraShared>>| {
            let guard = shared.lock().unwrap();
            let frame = guard.frame_store.latest().expect("a published still");
            (
                frame.sequence,
                frame.bytes.clone(),
                guard.frame_store.stats(),
            )
        };

        for _ in 0..30 {
            still.publish(
                &shared,
                (width, height),
                "Waiting",
                false,
                |text, mirrored| {
                    draws.push((text.to_string(), mirrored));
                    vec![0x11; len]
                },
            );
        }
        let (sequence, bytes, stats) = latest(&shared);
        assert_eq!(draws, [("Waiting".to_string(), false)]);
        assert_eq!(
            sequence, 30,
            "every tick publishes, so the camera stays live"
        );
        assert_eq!(bytes, vec![0x11; len]);
        // The one on air and the one being filled: the rest are recycled.
        assert_eq!(stats.buffer_allocations, 2);

        // A new text or mirroring draws once more, and the frame shows it.
        for _ in 0..3 {
            still.publish(
                &shared,
                (width, height),
                "Waiting",
                true,
                |text, mirrored| {
                    draws.push((text.to_string(), mirrored));
                    vec![0x22; len]
                },
            );
        }
        still.publish(
            &shared,
            (width, height),
            "No signal",
            true,
            |text, mirrored| {
                draws.push((text.to_string(), mirrored));
                vec![0x33; len]
            },
        );
        let (sequence, bytes, stats) = latest(&shared);
        assert_eq!(draws.len(), 3);
        assert_eq!(sequence, 34);
        assert_eq!(bytes, vec![0x33; len]);
        assert_eq!(stats.buffer_allocations, 2);
    }

    #[test]
    fn capture_drop_reason_counts_preserve_every_bucket() {
        let mut counts = CameraCaptureDropReasonCounts::default();
        for reason in [
            CameraCaptureDropReason::FrameWasLate,
            CameraCaptureDropReason::OutOfBuffers,
            CameraCaptureDropReason::Discontinuity,
            CameraCaptureDropReason::Unknown,
        ] {
            counts.record(reason);
        }

        assert_eq!(counts.frame_was_late, 1);
        assert_eq!(counts.out_of_buffers, 1);
        assert_eq!(counts.discontinuity, 1);
        assert_eq!(counts.unknown, 1);
        assert_eq!(counts.total(), 4);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn capture_drop_reason_classifies_every_apple_fixture() {
        use objc2_core_foundation::{CFString, CFType};
        use objc2_core_media::{
            kCMSampleBufferAttachmentKey_DroppedFrameReason,
            kCMSampleBufferDroppedFrameReason_Discontinuity,
            kCMSampleBufferDroppedFrameReason_FrameWasLate,
            kCMSampleBufferDroppedFrameReason_OutOfBuffers,
        };

        fn as_cf_type(value: &CFString) -> &CFType {
            // SAFETY: Every concrete CoreFoundation value has the CFType root representation.
            unsafe { &*(std::ptr::from_ref(value).cast::<CFType>()) }
        }

        for (value, expected) in [
            (
                unsafe { kCMSampleBufferDroppedFrameReason_FrameWasLate },
                CameraCaptureDropReason::FrameWasLate,
            ),
            (
                unsafe { kCMSampleBufferDroppedFrameReason_OutOfBuffers },
                CameraCaptureDropReason::OutOfBuffers,
            ),
            (
                unsafe { kCMSampleBufferDroppedFrameReason_Discontinuity },
                CameraCaptureDropReason::Discontinuity,
            ),
            (
                unsafe { kCMSampleBufferAttachmentKey_DroppedFrameReason },
                CameraCaptureDropReason::Unknown,
            ),
        ] {
            assert_eq!(
                macos::classify_capture_drop_reason_value(Some(as_cf_type(value))),
                expected
            );
        }
        assert_eq!(
            macos::classify_capture_drop_reason_value(None),
            CameraCaptureDropReason::Unknown
        );
    }

    fn test_state() -> AppState {
        let (events, _) = broadcast::channel(16);
        AppState::new(
            "test-token".to_string(),
            1234,
            events,
            Database::open_in_memory_for_tests(),
        )
    }

    fn test_layout(camera_mirror: bool) -> LayoutSettings {
        LayoutSettings {
            camera_options: Default::default(),
            layout_preset: LayoutPreset::CameraOnly,
            camera_transform_mode: CameraTransformMode::Preset,
            camera_transform: None,
            camera_corner: CameraCorner::TopRight,
            camera_size: CameraSize::Medium,
            camera_shape: CameraShape::Rectangle,
            camera_corner_radius_pct: 12,
            camera_aspect: crate::protocol::CameraAspect::Source,
            camera_margin: 24,
            camera_fit: CameraFit::Fill,
            camera_mirror,
            camera_zoom: 100,
            camera_offset_x: 0,
            camera_offset_y: 0,
            side_by_side_split: SideBySideSplit::Even,
            side_by_side_camera_side: SideBySideCameraSide::Right,
            vertical_screen_framing: crate::protocol::VerticalScreenFraming::Fill,
            vertical_camera_framing: crate::protocol::VerticalCameraFraming::Fill,
            horizontal_screen_framing: crate::protocol::HorizontalScreenFraming::Fit,
            arrangement_mode: crate::protocol::ArrangementMode::Preset,
            source_transform_overrides: std::collections::BTreeMap::new(),
            source_visibility: Default::default(),
            camera_look: Default::default(),
            camera_background: None,
            camera_close_up: None,
            camera_chroma_key_enabled: false,
            camera_chroma_key_color: "#00FF00".to_string(),
            camera_chroma_key_similarity_pct: 40,
            camera_chroma_key_smoothness_pct: 8,
            camera_chroma_key_spill_pct: 10,
            camera_chroma_key_edges: Default::default(),
        }
    }

    fn test_video() -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Stream1080p60,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 9000,
        }
    }

    fn test_camera_start_key(
        source_key: SourceKey,
        layout: &LayoutSettings,
        video: &VideoSettings,
    ) -> PreviewCameraStartKey {
        PreviewCameraStartKey {
            source_key,
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            capture_target: camera_capture_target_dimensions(layout, video),
        }
    }

    fn test_camera_starting_status(
        source_key: &SourceKey,
        video: &VideoSettings,
    ) -> PreviewCameraStatus {
        PreviewCameraStatus {
            state: PreviewCameraState::Starting,
            camera_id: Some(source_key.id.clone()),
            device_unique_id: Some("fake-supervisor".to_string()),
            target_fps: video.fps,
            width: None,
            height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            selected_format_width: None,
            selected_format_height: None,
            selected_format_min_fps: None,
            selected_format_max_fps: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Starting fake native camera.".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        }
    }

    fn test_camera_params(
        camera_id: Option<&str>,
        layout: &LayoutSettings,
        video: &VideoSettings,
    ) -> PreviewCameraStartParams {
        PreviewCameraStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: camera_id.map(str::to_string),
                microphone_id: None,
                test_pattern: false,
            },
            layout: layout.clone(),
            video: video.clone(),
            ffmpeg_path: Some("ffmpeg".to_string()),
        }
    }

    fn test_prepared_camera_start(
        source_key: &SourceKey,
        layout: &LayoutSettings,
        video: &VideoSettings,
        lease: PreviewCameraStartLease,
        layout_intent_id: Option<u64>,
    ) -> PreparedCameraStart {
        PreparedCameraStart {
            camera_id: source_key.id.clone(),
            device_unique_id: "fake-supervisor".to_string(),
            ffmpeg_path: "ffmpeg".to_string(),
            target_fps: video.fps,
            source_key: source_key.clone(),
            params: test_camera_params(Some(&source_key.id), layout, video),
            lease,
            layout_intent_id,
            recovery: None,
        }
    }

    async fn assert_queued_camera_supervisor_survives_owner_transfer(
        next_layout_intent_id: Option<u64>,
    ) {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:queued-owner-transfer");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        state.publish_latest_layout_intent_id(100);
        let held_transition = acquire_preview_camera_transition(&state).await;
        let lease = match begin_camera_start(
            &state,
            start_key.clone(),
            &layout,
            test_camera_starting_status(&source_key, &video),
            Some(100),
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("first layout must own the queued generation: {other:?}"),
        };
        let prepared =
            test_prepared_camera_start(&source_key, &layout, &video, lease.clone(), Some(100));
        let transition_gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let queued_state = state.clone();
        let (queued_tx, queued_rx) = oneshot::channel();
        let queued = tokio::spawn(async move {
            let mut transition = Box::pin(transition_gate.lock_owned());
            assert!(
                futures_util::poll!(&mut transition).is_pending(),
                "the held physical gate must queue the registered supervisor"
            );
            let _ = queued_tx.send(());
            let _transition = transition.await;
            ensure_registered_preview_camera_start_is_current(&queued_state, &prepared).await
        });
        queued_rx.await.expect("camera supervisor queued");

        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(101);
        }
        let transfer = begin_camera_start(
            &state,
            start_key,
            &layout,
            test_camera_starting_status(&source_key, &video),
            next_layout_intent_id,
        )
        .await;
        match next_layout_intent_id {
            Some(101) => assert!(matches!(
                transfer,
                PreviewCameraStartRegistration::JoinExisting {
                    admitted_starting_identity: Some(_),
                    ..
                }
            )),
            None => assert!(matches!(
                transfer,
                PreviewCameraStartRegistration::JoinExisting {
                    admitted_starting_identity: None,
                    ..
                }
            )),
            other => panic!("unexpected test owner transfer: {other:?}"),
        }

        drop(held_transition);
        tokio::time::timeout(Duration::from_secs(1), queued)
            .await
            .expect("queued camera supervisor must resume")
            .expect("queued camera supervisor task")
            .expect("owner transfer must preserve the registered generation");
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.start_generation, lease.generation);
        assert_eq!(slot.starting.as_ref(), Some(&lease.key));
        assert_eq!(slot.starting_layout_intent_id, next_layout_intent_id);
    }

    struct FakeNativeCameraControl {
        release_tx: std_mpsc::Sender<()>,
        stop_seen_rx: oneshot::Receiver<()>,
        exited_rx: oneshot::Receiver<()>,
    }

    async fn install_blocking_fake_native_camera(
        state: &AppState,
        live_sessions: Arc<AtomicUsize>,
        max_live_sessions: Arc<AtomicUsize>,
    ) -> FakeNativeCameraControl {
        let layout = test_layout(false);
        let video = test_video();
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        let (stop_tx, stop_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_seen_tx, stop_seen_rx) = oneshot::channel();
        let (exited_tx, exited_rx) = oneshot::channel();
        let thread_live_sessions = Arc::clone(&live_sessions);
        let thread_max_live_sessions = Arc::clone(&max_live_sessions);
        let join_handle = thread::Builder::new()
            .name("videorc-test-fake-camera".to_string())
            .spawn(move || {
                let live = thread_live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
                thread_max_live_sessions.fetch_max(live, Ordering::SeqCst);
                let _ = ready_tx.send(());
                let _ = stop_rx.recv();
                let _ = stop_seen_tx.send(());
                let _ = release_rx.recv();
                thread_live_sessions.fetch_sub(1, Ordering::SeqCst);
                let _ = exited_tx.send(());
            })
            .expect("spawn fake camera native thread");
        tokio::time::timeout(Duration::from_secs(1), ready_rx)
            .await
            .expect("fake native camera readiness deadline")
            .expect("fake native camera readiness sender");

        let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
        let mut slot = state.cameras.lock_main().await;
        slot.disconnected = None;
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let generation = slot.start_generation;
        slot.pending_stop_generation = None;
        *slot.active_generation = Some(generation);
        *slot.source_key = Some(source_key.clone());
        slot.status = PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some(source_key.id.clone()),
            device_unique_id: Some("fake-supervisor".to_string()),
            target_fps: video.fps,
            width: Some(video.width),
            height: Some(video.height),
            requested_width: Some(video.width),
            requested_height: Some(video.height),
            actual_width: Some(video.width),
            actual_height: Some(video.height),
            selected_format_width: Some(video.width),
            selected_format_height: Some(video.height),
            selected_format_min_fps: Some(f64::from(video.fps)),
            selected_format_max_fps: Some(f64::from(video.fps)),
            source_fps: Some(f64::from(video.fps)),
            frame_age_ms: Some(0),
            frames_captured: 1,
            dropped_frames: 0,
            sequence: Some(1),
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Fake native camera live.".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        *slot.active = Some(NativeCameraPreviewThread {
            stop_tx,
            join_handle: Some(join_handle),
            shared,
            camera_id: source_key.id,
            device_unique_id: "fake-supervisor".to_string(),
            ffmpeg_path: "ffmpeg".to_string(),
            layout: layout.clone(),
            video: video.clone(),
            effective_fps: video.fps,
            configured_output: (video.width, video.height),
            capture_target: camera_capture_target_dimensions(&layout, &video),
        });
        drop(slot);

        FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        }
    }

    #[test]
    fn rejected_requested_duration_freezes_the_observed_native_camera_cadence() {
        let observed_fractional_fps = 60_000.0 / 1_001.0;
        let selected = negotiated_camera_fps(Some(observed_fractional_fps), None, 60.0);

        assert!((selected - observed_fractional_fps).abs() < f64::EPSILON);
        assert_ne!(
            selected, 60.0,
            "the rejected requested cadence must not leak"
        );
        assert_eq!(stable_effective_camera_fps(selected, 60), 60);
        assert_eq!(
            negotiated_camera_fps(None, None, observed_fractional_fps),
            observed_fractional_fps,
            "getter failure must fall back to the native format range, not the request"
        );
    }

    #[tokio::test]
    async fn same_key_camera_start_joins_while_the_physical_gate_is_busy() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        let transition_gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let physical_guard = transition_gate.lock_owned().await;

        let first = begin_camera_start(
            &state,
            start_key.clone(),
            &layout,
            test_camera_starting_status(&source_key, &video),
            None,
        )
        .await;
        let lease = match first {
            PreviewCameraStartRegistration::Started { lease, .. } => lease,
            PreviewCameraStartRegistration::JoinExisting { .. } => {
                panic!("first start must own")
            }
            PreviewCameraStartRegistration::Reused(_) => panic!("first start cannot reuse"),
            PreviewCameraStartRegistration::RejectedSuperseded(_)
            | PreviewCameraStartRegistration::RejectedShutdown(_) => {
                panic!("test process is not shutting down")
            }
        };
        let joined = tokio::time::timeout(
            Duration::from_millis(100),
            begin_camera_start(
                &state,
                start_key,
                &layout,
                test_camera_starting_status(&source_key, &video),
                None,
            ),
        )
        .await
        .expect("same-key admission must not wait for native teardown");
        assert!(matches!(
            joined,
            PreviewCameraStartRegistration::JoinExisting { .. }
        ));

        let stop = begin_preview_camera_stop(&state).await;
        assert!(
            !state
                .cameras
                .lock_main()
                .await
                .starting
                .as_ref()
                .is_some_and(|starting| starting == &lease.key),
            "stop admission must invalidate the abandoned test lease"
        );
        drop(physical_guard);
        let _ = finish_preview_camera_stop(stop).await;
    }

    #[tokio::test]
    async fn published_camera_producer_identity_readers_ignore_different_desired_key() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let camera_a = "camera:avfoundation-native:producer-a";
        let camera_b = "camera:avfoundation-native:desired-b";
        test_install_live_camera_for_layout(&state, camera_a, &layout, &video).await;
        let captured_at = Instant::now();
        test_publish_camera_pixels(&state, 7, [0, 0, 255, 255], captured_at).await;
        let old_generation = preview_camera_frame_source(&state)
            .await
            .unwrap()
            .generation();
        let gate = acquire_preview_camera_transition(&state).await;
        let registered =
            test_admit_camera_start_for_layout(&state, camera_b, &layout, &video).await;
        let admission_identity = {
            let slot = state.cameras.lock_main().await;
            (
                slot.source_key.clone(),
                slot.active.as_ref().map(|active| active.camera_id.clone()),
                source_identity_locked(&slot),
            )
        };
        let async_reader =
            tokio::time::timeout(Duration::from_secs(1), preview_camera_frame_source(&state)).await;
        let nonblocking_reader = try_camera_frame_source_showing(&state, None);
        let stop = begin_preview_camera_stop(&state).await;
        drop(gate);
        let _ = tokio::time::timeout(Duration::from_secs(1), finish_preview_camera_stop(stop))
            .await
            .expect("owned admitted runtime must stop");

        assert_ne!(
            registered.expect("actual B start admission"),
            old_generation
        );
        assert_eq!(
            admission_identity,
            (
                Some(SourceKey::camera(camera_b)),
                Some(camera_a.into()),
                Some((SourceKey::camera(camera_b), old_generation)),
            ),
            "desired-key admission/CAS remains independent of the active producer"
        );
        for reader in [
            async_reader
                .expect("bounded async reader")
                .expect("active A"),
            nonblocking_reader
                .expect("available runtime")
                .expect("active A"),
        ] {
            assert_eq!(reader.source_key(), Some(&SourceKey::camera(camera_a)));
            assert_eq!(reader.generation(), old_generation);
            let (frame, _) = reader.try_latest_frame_result().unwrap().unwrap();
            assert_eq!(frame.sequence, 7);
            assert_eq!(frame.captured_at, captured_at);
        }
        assert!(preview_camera_frame_source(&state).await.is_none());
    }

    #[tokio::test]
    async fn layout_join_transfers_timeout_owner_forward_and_never_backward() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:layout-transfer");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);

        let first_lease = match begin_camera_start(
            &state,
            start_key.clone(),
            &layout,
            test_camera_starting_status(&source_key, &video),
            Some(100),
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("first layout must own a fresh generation: {other:?}"),
        };
        let stale_owner = PreviewCameraStartingIdentity {
            source_key: source_key.clone(),
            generation: first_lease.generation,
            layout_intent_id: Some(100),
        };

        let winner = match begin_camera_start(
            &state,
            start_key.clone(),
            &layout,
            test_camera_starting_status(&source_key, &video),
            Some(101),
        )
        .await
        {
            PreviewCameraStartRegistration::JoinExisting {
                admitted_starting_identity: Some(identity),
                ..
            } => identity,
            other => panic!("same-key winner must inherit the generation: {other:?}"),
        };
        assert_eq!(winner.generation, first_lease.generation);
        assert_eq!(winner.layout_intent_id, Some(101));

        let delayed_stale = begin_camera_start(
            &state,
            start_key,
            &layout,
            test_camera_starting_status(&source_key, &video),
            Some(100),
        )
        .await;
        assert!(matches!(
            delayed_stale,
            PreviewCameraStartRegistration::JoinExisting {
                admitted_starting_identity: None,
                ..
            }
        ));
        assert_eq!(
            state.cameras.lock_main().await.starting_layout_intent_id,
            Some(101),
            "a delayed superseded source task must not steal timeout ownership backward"
        );
        assert!(
            begin_preview_camera_stop_if_starting(&state, &stale_owner)
                .await
                .is_none(),
            "superseded layout token must stop matching after ownership transfer"
        );

        let stop = begin_preview_camera_stop_if_starting(&state, &winner)
            .await
            .expect("winning layout retains exact timeout cleanup authority");
        let status = finish_preview_camera_stop(stop).await;
        assert_ne!(status.state, PreviewCameraState::Starting);
    }

    #[tokio::test]
    async fn different_key_layout_rechecks_supersession_after_registry_wait() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let current_key = SourceKey::camera("camera:avfoundation-native:current-layout");
        let stale_key = SourceKey::camera("camera:avfoundation-native:blocked-layout");
        state.publish_latest_layout_intent_id(300);

        let current_lease = match begin_camera_start(
            &state,
            test_camera_start_key(current_key.clone(), &layout, &video),
            &layout,
            test_camera_starting_status(&current_key, &video),
            Some(300),
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("current layout must own a fresh generation: {other:?}"),
        };
        let registry_guard = state.source_registry.lock().await;
        let registry_before = registry_guard.snapshot();
        let blocked_state = state.clone();
        let blocked_layout = layout.clone();
        let blocked_video = video.clone();
        let blocked_key = stale_key.clone();
        let blocked = tokio::spawn(async move {
            begin_camera_start(
                &blocked_state,
                test_camera_start_key(blocked_key.clone(), &blocked_layout, &blocked_video),
                &blocked_layout,
                test_camera_starting_status(&blocked_key, &blocked_video),
                Some(300),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while state.cameras.try_lock_main().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("different-key camera admission must reach the registry wait");
        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(301);
        }
        drop(registry_guard);
        let stale = blocked.await.expect("blocked camera admission task");

        assert!(matches!(
            stale,
            PreviewCameraStartRegistration::RejectedSuperseded(_)
        ));
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.start_generation, current_lease.generation);
        assert_eq!(slot.starting.as_ref(), Some(&current_lease.key));
        assert_eq!(slot.source_key.as_ref(), Some(&current_key));
        drop(slot);
        assert_eq!(
            state.source_registry.lock().await.snapshot(),
            registry_before
        );
    }

    #[tokio::test]
    async fn queued_camera_supervisor_survives_newer_layout_adoption() {
        assert_queued_camera_supervisor_survives_owner_transfer(Some(101)).await;
    }

    #[tokio::test]
    async fn queued_camera_supervisor_survives_public_owner_transfer() {
        assert_queued_camera_supervisor_survives_owner_transfer(None).await;
    }

    #[tokio::test(start_paused = true)]
    async fn camera_start_response_timeout_does_not_release_source_transition_fence() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:fenced-timeout");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        let held_transition = acquire_preview_camera_transition(&state).await;
        let lease = match begin_camera_start(
            &state,
            start_key,
            &layout,
            test_camera_starting_status(&source_key, &video),
            None,
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("camera timeout test must own a fresh generation: {other:?}"),
        };
        let completion = queue_registered_preview_camera(
            state.clone(),
            test_prepared_camera_start(&source_key, &layout, &video, lease.clone(), None),
            None,
        );
        let transition_snapshot = state.source_transition_fence.observe();
        let response_state = state.clone();
        let response_lease = lease.clone();
        let response = tokio::spawn(async move {
            wait_for_camera_transition_response(&response_state, completion, &response_lease).await
        });

        tokio::time::advance(CAMERA_COMMAND_TRANSITION_TIMEOUT + Duration::from_secs(1)).await;
        let status = response.await.expect("bounded camera response task");
        assert_eq!(status.state, PreviewCameraState::Starting);
        let mut transition_wait = Box::pin(transition_snapshot.wait());
        assert!(
            futures_util::poll!(&mut transition_wait).is_pending(),
            "caller timeout must not release physical camera transition ownership"
        );

        {
            let mut slot = state.cameras.lock_main().await;
            slot.disconnected = None;
            slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
            slot.starting = None;
            slot.starting_transition_completion = None;
            slot.starting_layout_intent_id = None;
        }
        drop(held_transition);
        transition_wait.await;
    }

    #[tokio::test(start_paused = true)]
    async fn admitted_camera_start_replies_before_the_native_open_and_keeps_the_fence() {
        // Issue #1068: the public start replies once its generation is owned,
        // so the ordered command lane is not held for the native open. The
        // supervisor still owns the generation and the source transition fence
        // that `session.start` drains.
        let state = test_state();
        #[cfg(target_os = "windows")]
        {
            state.cameras.lock_main().await.test_dshow_inventory = Some(
                "[dshow] \"abc\" (video)\n[dshow]   Alternative name \"@device_pnp_test_abc\"\n"
                    .into(),
            );
        }
        let video = test_video();
        let layout = test_layout(false);
        let camera_id = "camera:avfoundation-native:616263";
        let held_transition = acquire_preview_camera_transition(&state).await;
        let generation_before = state.cameras.lock_main().await.start_generation;

        let replied_at = tokio::time::Instant::now();
        let result = start_preview_camera_with_owner(
            state.clone(),
            test_camera_params(Some(camera_id), &layout, &video),
            None,
            None,
            PreviewCameraStartWait::Admitted,
        )
        .await;
        assert_eq!(
            replied_at.elapsed(),
            Duration::ZERO,
            "the admitted reply must not wait on the held native transition"
        );
        assert_eq!(result.status.state, PreviewCameraState::Starting);
        assert_eq!(result.status.camera_id.as_deref(), Some(camera_id));
        {
            let slot = state.cameras.lock_main().await;
            assert_ne!(slot.start_generation, generation_before);
            assert_eq!(
                slot.starting.as_ref().map(|key| &key.source_key),
                Some(&SourceKey::camera(camera_id)),
                "the supervisor, not the reply, owns the starting generation"
            );
        }
        let transition_snapshot = state.source_transition_fence.observe();
        let mut transition_wait = Box::pin(transition_snapshot.wait());
        assert!(
            futures_util::poll!(&mut transition_wait).is_pending(),
            "an early reply must not release the source transition session.start drains"
        );

        {
            let mut slot = state.cameras.lock_main().await;
            slot.disconnected = None;
            slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
            slot.starting = None;
            slot.starting_transition_completion = None;
            slot.starting_layout_intent_id = None;
        }
        drop(held_transition);
        transition_wait.await;
    }

    #[tokio::test]
    async fn four_opens_at_once_share_the_inventory_and_none_is_refused() {
        // Plan 279 M2a: the read took one of two permits, so a third camera
        // opening beside two others was refused "still closing".
        static FLIGHT: DshowInventoryFlight = DshowInventoryFlight::new();
        static READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static READING: AtomicBool = AtomicBool::new(false);
        let opens = (0..4).map(|_| {
            tokio::spawn(shared_dshow_inventory(&FLIGHT, "ffmpeg", |ffmpeg| {
                assert_eq!(ffmpeg, "ffmpeg");
                assert!(
                    !READING.swap(true, AtomicOrdering::SeqCst),
                    "two inventory reads ran at once"
                );
                READS.fetch_add(1, AtomicOrdering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
                READING.store(false, AtomicOrdering::SeqCst);
                Ok("[dshow] \"abc\" (video)".to_string())
            }))
        });
        for open in futures_util::future::join_all(opens).await {
            assert_eq!(open.unwrap().as_deref(), Ok("[dshow] \"abc\" (video)"));
        }
        let reads = READS.load(AtomicOrdering::SeqCst);
        assert!((1..=2).contains(&reads), "four opens cost {reads} reads");
    }

    #[tokio::test]
    async fn a_layout_puts_its_background_only_on_the_camera_it_shows() {
        // Plan 279, rule 4: with two cameras open, a layout committed for one
        // must not take the effect off the other.
        let state = test_state();
        let (first, second) = (
            "camera:avfoundation-native:616263",
            "camera:avfoundation-native:646566",
        );
        let video = test_video();
        let mut layout = test_layout(false);
        layout.camera_background = Some(crate::protocol::CameraBackground {
            mode: crate::protocol::CameraBackgroundMode::Blur,
            blur_pct: 70,
            edges: crate::protocol::CameraBackgroundEdges::Balanced,
            asset_id: None,
            key: None,
        });
        test_install_live_camera_for_layout(&state, first, &layout, &video).await;
        apply_camera_background(&state, Some(first), &layout).await;
        let armed = || async {
            let slot = state.cameras.lock_main().await;
            let shared = Arc::clone(&slot.active.as_ref().unwrap().shared);
            drop(slot);
            let guard = shared.lock().unwrap();
            guard.effect.status(Instant::now()).is_some()
        };
        assert!(armed().await, "the first camera's own layout arms it");
        let plain = test_layout(false);
        apply_camera_background(&state, Some(second), &plain).await;
        assert!(armed().await, "another camera's layout leaves it armed");
        // A twin was plugged in and the first camera has a new id, which the
        // app has no setting for: the plain picture must not show.
        let renamed = "camera:avfoundation-native:616264";
        state.cameras.test_alias(first, renamed);
        for _ in 0..2 {
            apply_camera_background(&state, Some(renamed), &plain).await;
            assert!(armed().await, "a new id does not take the effect off");
        }
        apply_camera_background(&state, Some(first), &plain).await;
        assert!(!armed().await, "its own layout takes it off");
        apply_camera_background(&state, Some(renamed), &layout).await;
        assert!(armed().await, "the new id reaches the running camera");
        apply_camera_background(&state, Some(renamed), &plain).await;
        assert!(!armed().await, "given under the new id, it goes under it");
    }

    #[tokio::test]
    async fn an_open_after_a_failed_inventory_read_reads_again() {
        static FLIGHT: DshowInventoryFlight = DshowInventoryFlight::new();
        let failed =
            shared_dshow_inventory(&FLIGHT, "ffmpeg", |_| Err("timed out".to_string())).await;
        assert_eq!(failed, Err("timed out".to_string()));
        let next = shared_dshow_inventory(&FLIGHT, "ffmpeg", |_| Ok("fresh".to_string())).await;
        assert_eq!(next, Ok("fresh".to_string()));
    }

    #[test]
    fn only_windows_replies_to_a_public_camera_start_at_admission() {
        let expected = if cfg!(target_os = "windows") {
            PreviewCameraStartWait::Admitted
        } else {
            PreviewCameraStartWait::Bounded
        };
        assert_eq!(public_camera_start_wait(), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn fenced_layout_join_waits_past_command_timeout_and_starting_clear() {
        let state = test_state();
        // This ownership test seeds a known in-flight generation. Its exact
        // inventory is scoped to this AppState, never real host hardware or a
        // process-global bypass; production still resolves before retirement.
        #[cfg(target_os = "windows")]
        {
            state.cameras.lock_main().await.test_dshow_inventory = Some(
                "[dshow] \"abc\" (video)\n[dshow]   Alternative name \"@device_cm_test_abc\"\n"
                    .into(),
            );
        }
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:616263");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        state.publish_latest_layout_intent_id(100);
        let lease = match begin_camera_start(
            &state,
            start_key,
            &layout,
            test_camera_starting_status(&source_key, &video),
            Some(100),
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("first layout must own the fenced generation: {other:?}"),
        };

        // Deterministic stand-in for the persistent transition owner. The
        // completion token, not the mutable runtime `starting` field, is the
        // physical ownership boundary used by the fenced join below.
        let completion_guard =
            PreviewCameraTransitionCompletionGuard::new(Arc::clone(&lease.transition_completion));
        let (release_tx, release_rx) = oneshot::channel();
        let supervisor = tokio::spawn(async move {
            let _completion_guard = completion_guard;
            let _ = release_rx.await;
        });

        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(101);
        }
        let (admission_tx, admission_rx) = oneshot::channel();
        let fenced_state = state.clone();
        let fenced_layout = layout.clone();
        let fenced_video = video.clone();
        let fenced_source_id = source_key.id.clone();
        let fenced = tokio::spawn(async move {
            start_preview_camera_for_layout_until_transition_complete(
                fenced_state,
                test_camera_params(Some(&fenced_source_id), &fenced_layout, &fenced_video),
                101,
                admission_tx,
            )
            .await
        });
        let admitted = admission_rx
            .await
            .expect("fenced layout join admission")
            .expect("newer layout adopts the starting generation");
        assert_eq!(admitted.generation, lease.generation);
        assert_eq!(admitted.layout_intent_id, Some(101));

        tokio::time::advance(CAMERA_COMMAND_TRANSITION_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(
            !fenced.is_finished(),
            "fenced layout work must remain live beyond the command response cap"
        );

        {
            let mut slot = state.cameras.lock_main().await;
            slot.disconnected = None;
            slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
            slot.starting = None;
            slot.starting_transition_completion = None;
            slot.starting_layout_intent_id = None;
            *slot.source_key = None;
            slot.status = idle_status(Some("Fenced generation superseded.".to_string()));
        }
        tokio::task::yield_now().await;
        assert!(
            !fenced.is_finished(),
            "clearing logical Starting must not outrun physical supervisor completion"
        );

        release_tx
            .send(())
            .expect("release fake persistent transition owner");
        supervisor.await.expect("fake persistent transition owner");
        let result = fenced.await.expect("fenced layout join task");
        assert_eq!(result.status.state, PreviewCameraState::DeviceMissing);
        assert_eq!(result.admitted_starting_identity, Some(admitted));
    }

    #[tokio::test]
    async fn layout_invalid_camera_sources_do_not_mutate_public_start() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let public_key = SourceKey::camera("camera:avfoundation-native:public-owner");
        let public_lease = match begin_camera_start(
            &state,
            test_camera_start_key(public_key.clone(), &layout, &video),
            &layout,
            test_camera_starting_status(&public_key, &video),
            None,
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            other => panic!("public camera start must own a generation: {other:?}"),
        };
        let public_status = state.cameras.lock_main().await.status.clone();
        let registry_before = state.source_registry.lock().await.snapshot();
        let mutation_epoch_before = state.capture_recovery_camera_mutation_epoch();
        state.publish_latest_layout_intent_id(400);

        for invalid_camera_id in [None, Some("camera:unsupported:device")] {
            let result = start_preview_camera_with_owner(
                state.clone(),
                test_camera_params(invalid_camera_id, &layout, &video),
                Some(400),
                None,
                PreviewCameraStartWait::Bounded,
            )
            .await;
            assert_eq!(result.status.state, PreviewCameraState::DeviceMissing);
            assert!(result.admitted_starting_identity.is_none());
            let slot = state.cameras.lock_main().await;
            assert_eq!(slot.start_generation, public_lease.generation);
            assert_eq!(slot.starting.as_ref(), Some(&public_lease.key));
            assert_eq!(slot.starting_layout_intent_id, None);
            assert_eq!(slot.source_key.as_ref(), Some(&public_key));
            assert_eq!(slot.status, public_status);
            drop(slot);
            assert_eq!(
                state.source_registry.lock().await.snapshot(),
                registry_before
            );
            assert_eq!(
                state.capture_recovery_camera_mutation_epoch(),
                mutation_epoch_before,
                "layout validation failures must not enter the public camera mutation path"
            );
        }
    }

    #[tokio::test]
    async fn public_invalid_camera_sources_still_stop_and_publish_missing_status() {
        let video = test_video();
        let layout = test_layout(false);
        for invalid_camera_id in [None, Some("camera:unsupported:device")] {
            let state = test_state();
            let public_key = SourceKey::camera("camera:avfoundation-native:public-owner");
            assert!(matches!(
                begin_camera_start(
                    &state,
                    test_camera_start_key(public_key.clone(), &layout, &video),
                    &layout,
                    test_camera_starting_status(&public_key, &video),
                    None,
                )
                .await,
                PreviewCameraStartRegistration::Started { .. }
            ));
            let mutation_epoch_before = state.capture_recovery_camera_mutation_epoch();

            let status = start_preview_camera(
                state.clone(),
                test_camera_params(invalid_camera_id, &layout, &video),
            )
            .await;

            assert_eq!(status.state, PreviewCameraState::DeviceMissing);
            let slot = state.cameras.lock_main().await;
            assert!(slot.starting.is_none());
            assert_eq!(slot.status, status);
            drop(slot);
            assert!(
                state.capture_recovery_camera_mutation_epoch() > mutation_epoch_before,
                "public validation failures retain explicit stop/recovery reconciliation"
            );
            let snapshot = state.source_registry.lock().await.snapshot();
            assert!(snapshot.entries.iter().all(|entry| {
                entry.key != public_key || !entry.consumers.contains(&SourceConsumerReason::Preview)
            }));
        }
    }

    #[tokio::test]
    async fn queued_camera_start_retains_explicit_mutation_until_terminal_supervisor_state() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        let held_transition = acquire_preview_camera_transition(&state).await;
        let explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        let lease = match begin_camera_start(
            &state,
            start_key,
            &layout,
            test_camera_starting_status(&source_key, &video),
            None,
        )
        .await
        {
            PreviewCameraStartRegistration::Started { lease } => lease,
            PreviewCameraStartRegistration::JoinExisting { .. } => {
                panic!("first start must own")
            }
            PreviewCameraStartRegistration::Reused(_) => panic!("first start cannot reuse"),
            PreviewCameraStartRegistration::RejectedSuperseded(_)
            | PreviewCameraStartRegistration::RejectedShutdown(_) => {
                panic!("test process is not shutting down")
            }
        };
        let completion = queue_registered_preview_camera(
            state.clone(),
            PreparedCameraStart {
                camera_id: source_key.id.clone(),
                device_unique_id: "fake-supervisor".to_string(),
                ffmpeg_path: "ffmpeg".to_string(),
                target_fps: video.fps,
                source_key: source_key.clone(),
                params: PreviewCameraStartParams {
                    sources: SourceSelection {
                        cameras: Vec::new(),
                        screen_id: None,
                        window_id: None,
                        camera_id: Some(source_key.id.clone()),
                        microphone_id: None,
                        test_pattern: false,
                    },
                    layout,
                    video,
                    ffmpeg_path: Some("ffmpeg".to_string()),
                },
                lease: lease.clone(),
                layout_intent_id: None,
                recovery: None,
            },
            Some(explicit_mutation),
        );
        let in_flight_mutation_epoch = state.capture_recovery_camera_mutation_epoch();
        assert!(
            state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active(),
            "the queued process supervisor must own the start mutation lease"
        );

        // End this generation deterministically before releasing the physical
        // gate, so the test never opens a platform camera device.
        {
            let mut slot = state.cameras.lock_main().await;
            slot.disconnected = None;
            slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
            slot.starting = None;
        }
        drop(held_transition);
        tokio::time::timeout(Duration::from_secs(1), completion)
            .await
            .expect("superseded start supervisor deadline")
            .expect("superseded start supervisor task");
        assert!(
            !state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active(),
            "terminal supervisor state must release the start mutation lease"
        );
        assert!(
            state.capture_recovery_camera_mutation_epoch() > in_flight_mutation_epoch,
            "terminal start must stale health sampled while the transition gate was blocked"
        );
    }

    #[tokio::test]
    async fn camera_cancellation_at_registry_admission_preserves_old_runtime_and_consumer() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let old_source_key = SourceKey::camera("camera:avfoundation-native:old");
        let new_source_key = SourceKey::camera("camera:avfoundation-native:new");
        let mut old_status = test_camera_starting_status(&old_source_key, &video);
        old_status.state = PreviewCameraState::Live;
        old_status.message = Some("Existing camera session remains live.".to_string());
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(old_source_key.clone());
            slot.status = old_status.clone();
            slot.start_generation = 7;
        }

        let mut registry_guard = state.source_registry.lock().await;
        registry_guard.acquire(old_source_key.clone(), SourceConsumerReason::Preview);
        registry_guard.set_status(old_source_key.clone(), SourceLifecycleStatus::Live);

        let caller_state = state.clone();
        let caller_new_source_key = new_source_key.clone();
        let caller_video = video.clone();
        let caller_layout = layout.clone();
        let caller = tokio::spawn(async move {
            begin_camera_start(
                &caller_state,
                test_camera_start_key(caller_new_source_key.clone(), &caller_layout, &caller_video),
                &caller_layout,
                test_camera_starting_status(&caller_new_source_key, &caller_video),
                None,
            )
            .await
        });

        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if state.cameras.try_lock_main().is_err() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("camera admission must reach the registry boundary");
        caller.abort();
        assert!(
            caller
                .await
                .expect_err("camera admission caller must abort")
                .is_cancelled()
        );
        drop(registry_guard);

        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.source_key.as_ref(), Some(&old_source_key));
        assert_eq!(slot.status, old_status);
        assert_eq!(slot.start_generation, 7);
        assert!(slot.starting.is_none());
        assert!(slot.pending_stop_generation.is_none());
        drop(slot);

        let snapshot = state.source_registry.lock().await.snapshot();
        let old_entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.key == old_source_key)
            .expect("old camera registry entry");
        assert_eq!(old_entry.consumers, vec![SourceConsumerReason::Preview]);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.key != new_source_key),
            "a cancelled camera admission must not register the new Preview consumer"
        );
    }

    #[tokio::test]
    async fn cancelling_camera_stop_waiter_does_not_abandon_native_ownership() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let stop = begin_preview_camera_stop(&state).await;
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("supervisor must signal the fake native stop")
            .expect("fake native stop sender");
        let waiter = tokio::spawn(async move { finish_preview_camera_stop(stop).await });
        tokio::task::yield_now().await;
        assert!(
            !waiter.is_finished(),
            "native join is still deliberately blocked"
        );
        waiter.abort();
        assert!(waiter.await.expect_err("waiter must abort").is_cancelled());

        release_tx.send(()).expect("release fake native join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("fake native must exit after caller cancellation")
            .expect("fake native exit sender");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let finished = {
                    let slot = state.cameras.lock_main().await;
                    slot.active.is_none() && slot.pending_stop_generation.is_none()
                };
                if finished {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("detached stop supervisor must finish cleanup");
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let _guard = tokio::time::timeout(Duration::from_secs(1), gate.lock_owned())
            .await
            .expect("physical transition authority must be released");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn graceful_camera_shutdown_forces_release_and_joins_the_native_owner() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        {
            let mut registry = state.source_registry.lock().await;
            registry.acquire(source_key.clone(), SourceConsumerReason::Preview);
            registry.acquire(source_key, SourceConsumerReason::Recording);
        }

        let shutdown_state = state.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_preview_camera_with_timeout(&shutdown_state, Duration::from_secs(1)).await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("graceful shutdown must signal the camera owner")
            .expect("fake camera stop sender");
        assert!(
            !shutdown.is_finished(),
            "shutdown must retain the join until native teardown completes"
        );

        release_tx.send(()).expect("release shutdown camera join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("shutdown camera exit deadline")
            .expect("shutdown camera exit sender");
        assert!(
            shutdown.await.expect("camera shutdown supervisor"),
            "the graceful shutdown deadline must observe the completed join"
        );
        let slot = state.cameras.lock_main().await;
        assert!(slot.active.is_none());
        assert!(slot.pending_native.is_none());
        assert!(slot.pending_stop_generation.is_none());
        assert_eq!(slot.status.state, PreviewCameraState::DeviceMissing);
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn graceful_camera_shutdown_deadline_keeps_slow_join_process_owned() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let started_at = Instant::now();
        assert!(
            !shutdown_preview_camera_with_timeout(&state, Duration::from_millis(20)).await,
            "a blocked native join must be reported as continuing"
        );
        assert!(started_at.elapsed() < Duration::from_millis(500));
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("bounded shutdown must still signal the camera owner")
            .expect("fake camera stop sender");
        {
            let slot = state.cameras.lock_main().await;
            assert!(slot.active.is_none());
            assert!(slot.pending_stop_generation.is_some());
            assert!(
                slot.status
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("exclusively owned"))
            );
        }

        release_tx
            .send(())
            .expect("release slow graceful camera join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("slow graceful camera exit deadline")
            .expect("slow graceful camera exit sender");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.cameras.lock_main().await;
                    slot.pending_stop_generation.is_none()
                        && slot.status.state == PreviewCameraState::DeviceMissing
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("process-owned camera join must finish after deadline return");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shutdown_latch_rejects_late_camera_start_and_recovery_without_new_native_generation() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let restart = preview_camera_restart_snapshot(&state)
            .await
            .expect("fake live camera must expose an exact restart snapshot");
        let generation = state.cameras.lock_main().await.start_generation;

        assert!(state.request_process_shutdown());
        let rejected = start_preview_camera(
            state.clone(),
            PreviewCameraStartParams {
                sources: SourceSelection {
                    cameras: Vec::new(),
                    screen_id: None,
                    window_id: None,
                    camera_id: Some("camera:avfoundation-native:fake-supervisor".to_string()),
                    microphone_id: None,
                    test_pattern: false,
                },
                layout: test_layout(false),
                video: test_video(),
                ffmpeg_path: Some("ffmpeg".to_string()),
            },
        )
        .await;
        assert!(
            rejected
                .message
                .as_deref()
                .is_some_and(|message| message.contains("shutdown"))
        );
        assert_eq!(state.cameras.lock_main().await.start_generation, generation);
        assert_eq!(
            force_restart_preview_camera(state.clone(), &restart, 1).await,
            PreviewCameraForceRestartResult::RejectedStale
        );
        assert_eq!(state.cameras.lock_main().await.start_generation, generation);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);

        let started_at = Instant::now();
        assert!(
            !shutdown_preview_camera_with_timeout(&state, Duration::from_millis(20)).await,
            "the process shutdown drain must stay bounded while the fake driver is blocked"
        );
        assert!(started_at.elapsed() < Duration::from_millis(500));
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("shutdown must signal the original camera generation")
            .expect("fake camera stop sender");
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);

        release_tx
            .send(())
            .expect("release shutdown-latched camera join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("shutdown-latched camera exit deadline")
            .expect("shutdown-latched camera exit sender");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.cameras.lock_main().await;
                    slot.pending_stop_generation.is_none()
                        && slot.status.state == PreviewCameraState::DeviceMissing
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("process-owned camera drain must reach terminal state");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn camera_stop_survives_disposable_caller_runtime_drop_without_overlap() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let caller_state = state.clone();
        let caller = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("disposable camera caller runtime");
            runtime.block_on(async move {
                let stop = begin_preview_camera_stop(&caller_state).await;
                // Dropping both the waiter and this runtime must not own or
                // cancel the process-lifetime physical transition.
                drop(stop);
            });
        });
        tokio::task::spawn_blocking(move || caller.join())
            .await
            .expect("disposable camera caller join task")
            .expect("disposable camera caller thread");

        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("process supervisor must outlive the caller runtime")
            .expect("fake camera stop sender");
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let replacement_live = Arc::clone(&live_sessions);
        let replacement_max = Arc::clone(&max_live_sessions);
        let (replacement_started_tx, mut replacement_started_rx) = oneshot::channel();
        let replacement = tokio::spawn(async move {
            let _physical_guard = gate.lock_owned().await;
            let live = replacement_live.fetch_add(1, Ordering::SeqCst) + 1;
            replacement_max.fetch_max(live, Ordering::SeqCst);
            let _ = replacement_started_tx.send(());
            replacement_live.fetch_sub(1, Ordering::SeqCst);
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut replacement_started_rx)
                .await
                .is_err(),
            "runtime drop must not release the gate before the native join"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);

        release_tx
            .send(())
            .expect("release camera join after caller runtime drop");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("camera exit after caller runtime drop")
            .expect("fake camera exit sender");
        replacement_started_rx
            .await
            .expect("replacement starts after old camera joins");
        replacement.await.expect("replacement camera task");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.cameras.lock_main().await;
                    slot.active.is_none()
                        && slot.pending_native.is_none()
                        && slot.pending_stop_generation.is_none()
                        && slot.status.state == PreviewCameraState::DeviceMissing
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("camera supervisor publishes terminal state");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stop_supersession_promptly_blocks_same_session_reuse_and_stale_install() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        let start_key = test_camera_start_key(source_key.clone(), &layout, &video);
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let physical_guard = gate.lock_owned().await;

        let first_stop = begin_preview_camera_stop(&state).await;
        let registration = tokio::time::timeout(
            Duration::from_millis(100),
            begin_camera_start(
                &state,
                start_key,
                &layout,
                test_camera_starting_status(&source_key, &video),
                None,
            ),
        )
        .await
        .expect("superseding start admission must not wait for physical teardown");
        let lease = match registration {
            PreviewCameraStartRegistration::Started { lease, .. } => lease,
            PreviewCameraStartRegistration::JoinExisting { .. } => {
                panic!("the stopped generation must not remain joinable")
            }
            PreviewCameraStartRegistration::Reused(_) => {
                panic!("a teardown-pending native session must never be reused")
            }
            PreviewCameraStartRegistration::RejectedSuperseded(_)
            | PreviewCameraStartRegistration::RejectedShutdown(_) => {
                panic!("test process is not shutting down")
            }
        };
        let final_stop = begin_preview_camera_stop(&state).await;
        let stale_install_claimed = {
            let mut slot = state.cameras.lock_main().await;
            claim_camera_start(&mut slot, &lease)
        };
        assert!(
            !stale_install_claimed,
            "newer stop intent must immediately invalidate the unstarted lease"
        );

        drop(physical_guard);
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("the current stop generation must retire the old native owner")
            .expect("fake native stop sender");
        release_tx.send(()).expect("release fake native join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("fake native exit deadline")
            .expect("fake native exit sender");
        let (_first_status, _final_status) = tokio::join!(
            finish_preview_camera_stop(first_stop),
            finish_preview_camera_stop(final_stop),
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn bounded_camera_stop_response_keeps_the_next_native_session_exclusive() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let stop = begin_preview_camera_stop(&state).await;
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("fake native must receive stop")
            .expect("fake native stop sender");
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let next_live_sessions = Arc::clone(&live_sessions);
        let next_max_live_sessions = Arc::clone(&max_live_sessions);
        let (next_started_tx, mut next_started_rx) = oneshot::channel();
        let next_session = tokio::spawn(async move {
            let _physical_guard = gate.lock_owned().await;
            let live = next_live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
            next_max_live_sessions.fetch_max(live, Ordering::SeqCst);
            let _ = next_started_tx.send(());
            next_live_sessions.fetch_sub(1, Ordering::SeqCst);
        });

        let returned =
            finish_preview_camera_stop_with_timeout(stop, Duration::from_millis(20)).await;
        assert!(
            returned
                .message
                .as_deref()
                .is_some_and(|message| message.contains("exclusively owned")),
            "the bounded response must truthfully report delayed teardown"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut next_started_rx)
                .await
                .is_err(),
            "a replacement native session must remain behind the blocked join"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
        let in_flight_mutation_epoch = state.capture_recovery_camera_mutation_epoch();
        assert!(
            state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active(),
            "the explicit stop mutation must remain active after its bounded waiter detaches"
        );

        release_tx.send(()).expect("release fake native join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("old native session exit deadline")
            .expect("old native session exit sender");
        tokio::time::timeout(Duration::from_secs(1), &mut next_started_rx)
            .await
            .expect("next native session starts after retirement")
            .expect("next native start sender");
        next_session.await.expect("next fake native session task");
        tokio::time::timeout(Duration::from_secs(1), async {
            while state
                .lock_capture_recovery_admission_gate()
                .explicit_camera_mutation_is_active()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the terminal stop supervisor must release its mutation lease");
        assert!(
            state.capture_recovery_camera_mutation_epoch() > in_flight_mutation_epoch,
            "the terminal stop edge must stale health sampled during native join"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn late_unneeded_live_camera_thread_is_stopped_and_joined() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let stale_thread = {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = None;
            *slot.active_generation = None;
            slot.status = idle_status(Some("The late session is no longer desired.".to_string()));
            slot.active.take().expect("fake late native thread")
        };

        let retirement =
            tokio::spawn(async move { retire_uninstalled_camera_thread(stale_thread, 99).await });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("late Live must be told to stop")
            .expect("fake native stop sender");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);
        assert!(
            !retirement.is_finished(),
            "retirement must retain the native join"
        );

        release_tx.send(()).expect("release late fake native join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("late fake native exit deadline")
            .expect("late fake native exit sender");
        tokio::time::timeout(Duration::from_secs(1), retirement)
            .await
            .expect("late native retirement deadline")
            .expect("late native retirement task");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn panic_after_camera_spawn_reaps_pending_owner_before_replacement_starts() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:fake-supervisor");
        let lease = PreviewCameraStartLease::new(
            &state.cameras.main(),
            test_camera_start_key(source_key.clone(), &layout, &video),
            99,
        );
        {
            let mut slot = state.cameras.lock_main().await;
            let mut spawned = slot.active.take().expect("fake spawned native camera");
            *slot.active_generation = None;
            slot.start_generation = lease.generation;
            slot.starting = Some(lease.key.clone());
            *slot.source_key = Some(source_key.clone());
            slot.status = test_camera_starting_status(&source_key, &video);
            slot.pending_native = Some(PendingNativeCameraThread {
                generation: lease.generation,
                stop_tx: spawned.stop_tx,
                join_handle: spawned.join_handle.take(),
            });
        }

        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let cleanup_state = state.clone();
        let cleanup_lease = lease.clone();
        let cleanup = tokio::spawn(async move {
            let _physical_guard = gate.lock_owned().await;
            let panicked = std::panic::AssertUnwindSafe(async {
                panic!("injected panic after pending camera ownership registration");
            })
            .catch_unwind()
            .await;
            assert!(panicked.is_err());
            retire_panicked_camera_generation(
                &cleanup_state,
                &cleanup_lease,
                failed_status(
                    Some(source_key.id.clone()),
                    Some("fake-supervisor".to_string()),
                    video.fps,
                    "Injected camera transition panic.".to_string(),
                ),
                None,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("panic cleanup must signal pending camera")
            .expect("fake camera stop sender");

        let replacement_gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let replacement_live_sessions = Arc::clone(&live_sessions);
        let replacement_max_live_sessions = Arc::clone(&max_live_sessions);
        let (replacement_started_tx, mut replacement_started_rx) = oneshot::channel();
        let replacement = tokio::spawn(async move {
            let _physical_guard = replacement_gate.lock_owned().await;
            let live = replacement_live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
            replacement_max_live_sessions.fetch_max(live, Ordering::SeqCst);
            let _ = replacement_started_tx.send(());
            replacement_live_sessions.fetch_sub(1, Ordering::SeqCst);
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut replacement_started_rx)
                .await
                .is_err(),
            "replacement must remain behind the panicked owner's native join"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);

        release_tx.send(()).expect("release pending camera join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("pending camera exit deadline")
            .expect("pending camera exit sender");
        let failed = cleanup.await.expect("camera panic cleanup task");
        assert_eq!(failed.state, PreviewCameraState::Failed);
        replacement_started_rx
            .await
            .expect("replacement starts after camera join");
        replacement.await.expect("replacement camera task");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
        assert!(state.cameras.lock_main().await.pending_native.is_none());
    }

    #[tokio::test]
    async fn panic_before_camera_detach_reconciles_old_native_and_runtime_owner() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:replacement");
        let lease = PreviewCameraStartLease::new(
            &state.cameras.main(),
            test_camera_start_key(source_key.clone(), &layout, &video),
            2,
        );
        {
            let mut slot = state.cameras.lock_main().await;
            slot.start_generation = lease.generation;
            slot.starting = Some(lease.key.clone());
            *slot.source_key = Some(source_key.clone());
            slot.status = test_camera_starting_status(&source_key, &video);
            assert_eq!(*slot.active_generation, Some(1));
        }

        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let cleanup_state = state.clone();
        let cleanup_lease = lease.clone();
        let cleanup = tokio::spawn(async move {
            let _physical_guard = gate.lock_owned().await;
            retire_panicked_camera_generation(
                &cleanup_state,
                &cleanup_lease,
                failed_status(
                    Some(source_key.id),
                    Some("replacement".to_string()),
                    video.fps,
                    "Injected panic before old camera detachment.".to_string(),
                ),
                None,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("pre-detach panic must stop the old camera owner")
            .expect("fake camera stop sender");
        assert!(
            !cleanup.is_finished(),
            "cleanup must retain the old native join"
        );
        {
            let slot = state.cameras.lock_main().await;
            assert!(slot.active.is_none());
            assert!(slot.active_generation.is_none());
        }

        release_tx.send(()).expect("release old camera join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("old camera exit deadline")
            .expect("old camera exit sender");
        let failed = cleanup.await.expect("pre-detach panic cleanup");
        assert_eq!(failed.state, PreviewCameraState::Failed);
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    async fn install_restartable_camera(
        state: &AppState,
        generation: u64,
        layout: &LayoutSettings,
        video: &VideoSettings,
    ) -> (SourceKey, Arc<StdMutex<PreviewCameraShared>>) {
        let source_key = SourceKey::camera("camera:avfoundation-native:test");
        let shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
        let (stop_tx, _stop_rx) = std_mpsc::channel();
        let mut slot = state.cameras.lock_main().await;
        *slot.source_key = Some(source_key.clone());
        slot.start_generation = generation;
        *slot.active_generation = Some(generation);
        slot.status = PreviewCameraStatus {
            state: PreviewCameraState::Live,
            camera_id: Some(source_key.id.clone()),
            device_unique_id: Some("test".to_string()),
            target_fps: video.fps,
            width: Some(video.width),
            height: Some(video.height),
            requested_width: Some(video.width),
            requested_height: Some(video.height),
            actual_width: Some(video.width),
            actual_height: Some(video.height),
            selected_format_width: Some(video.width),
            selected_format_height: Some(video.height),
            selected_format_min_fps: Some(1.0),
            selected_format_max_fps: Some(f64::from(video.fps)),
            source_fps: Some(f64::from(video.fps)),
            frame_age_ms: Some(1),
            frames_captured: 1,
            dropped_frames: 0,
            sequence: Some(1),
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Live".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        };
        *slot.active = Some(NativeCameraPreviewThread {
            stop_tx,
            join_handle: None,
            shared: Arc::clone(&shared),
            camera_id: source_key.id.clone(),
            device_unique_id: "test".to_string(),
            ffmpeg_path: "/resolved/ffmpeg".to_string(),
            layout: layout.clone(),
            video: video.clone(),
            effective_fps: video.fps,
            configured_output: (video.width, video.height),
            capture_target: camera_capture_target_dimensions(layout, video),
        });
        (source_key, shared)
    }

    #[tokio::test]
    async fn camera_disconnect_reconnect_retains_frames_and_fences_the_generation() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        let (_, shared) = install_restartable_camera(&state, 7, &layout, &video).await;
        let mut event = crate::device_watch::CameraConnectionEvent {
            unique_id: "other".to_string(),
            alternate_unique_id: None,
            name: "iPhone".to_string(),
            connected: false,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "AVCaptureDeviceTypeContinuityCamera".to_string(),
            transport: 0,
        };
        camera_connection_changed(&state, &event).await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Live
        );
        event.unique_id = "test".to_string();
        camera_connection_changed(&state, &event).await;
        let status = preview_camera_status(&state).await;
        assert_eq!(status.state, PreviewCameraState::Disconnected);
        assert_eq!(status.message.as_deref(), Some("iPhone disconnected"));
        assert!(preview_camera_restart_snapshot(&state).await.is_none());
        assert!(Arc::ptr_eq(
            &state
                .cameras
                .lock_main()
                .await
                .active
                .as_ref()
                .unwrap()
                .shared,
            &shared
        ));
        camera_connection_changed(&state, &event).await;
        let mut slot = state.cameras.lock_main().await;
        assert!(
            slot.disconnected.is_some(),
            "duplicate disconnect retains reconnect authority"
        );
        event.connected = true;
        let (prepared, mutation) =
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &event).unwrap();
        assert_eq!(prepared.lease.generation, 8);
        assert_eq!(prepared.params.layout, layout);
        assert_eq!(prepared.params.video, video);
        assert!(
            prepared.recovery.is_none(),
            "reconnect spends no recovery restart attempt"
        );
        assert!(
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &event).is_none()
        );
        drop(mutation);
    }

    #[tokio::test]
    async fn a_windows_interface_edge_finds_the_dshow_camera_it_names() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        install_restartable_camera(&state, 7, &layout, &video).await;
        let camera_id = crate::camera_capture::windows_dshow_camera_device_id("Logitech C920");
        let moniker = r"@device_pnp_\\?\usb#vid_046d&pid_0825&mi_00#6&2d1c4f5&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c91eb3a3}\global";
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(SourceKey::camera(camera_id.clone()));
            slot.status.camera_id = Some(camera_id.clone());
            slot.status.device_unique_id = Some(moniker.to_string());
            let active = slot.active.as_mut().unwrap();
            active.camera_id = camera_id.clone();
            active.device_unique_id = moniker.to_string();
        }
        let mut event = crate::device_watch::CameraConnectionEvent {
            // The same model in another USB port: another device instance.
            unique_id: r"\\?\USB#VID_046D&PID_0825&MI_00#6&2D1C4F5&0&0001#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL".to_string(),
            alternate_unique_id: None,
            name: "Camera".to_string(),
            connected: false,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "windows-device-interface".to_string(),
            transport: 0,
        };
        camera_connection_changed(&state, &event).await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Live
        );
        event.unique_id = r"\\?\USB#VID_046D&PID_0825&MI_00#6&2D1C4F5&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\GLOBAL".to_string();
        camera_connection_changed(&state, &event).await;
        let status = preview_camera_status(&state).await;
        assert_eq!(status.state, PreviewCameraState::Disconnected);
        assert_eq!(
            status.message.as_deref(),
            Some("Logitech C920 disconnected")
        );
        // The replug in the same port reconnects with the moniker it opened.
        event.connected = true;
        let mut slot = state.cameras.lock_main().await;
        let (prepared, mutation) =
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &event).unwrap();
        assert_eq!(prepared.device_unique_id, moniker);
        assert_eq!(prepared.camera_id, camera_id);
        assert_eq!(
            slot.status.message.as_deref(),
            Some("Reconnecting Logitech C920")
        );
        drop(mutation);
    }

    #[tokio::test]
    async fn linux_single_webcam_moved_to_another_usb_port_reconnects_on_new_by_path() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        install_restartable_camera(&state, 7, &layout, &video).await;
        let by_id = "/dev/v4l/by-id/usb-Logitech_C920_S1-video-index0";
        let port_a = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:2:1.0-video-index0";
        let port_b = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:7:1.0-video-index0";
        let camera_id = crate::linux_v4l2_camera::linux_v4l2_camera_id(by_id);
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(SourceKey::camera(camera_id.clone()));
            slot.status.camera_id = Some(camera_id.clone());
            // Started alone under `by-id`, pinned to `port_a`'s `by-path`.
            slot.status.device_unique_id = Some(port_a.to_string());
            let active = slot.active.as_mut().unwrap();
            active.camera_id = camera_id.clone();
            active.device_unique_id = port_a.to_string();
        }
        // Unplug from port A.
        let disconnect = crate::device_watch::CameraConnectionEvent {
            unique_id: by_id.to_string(),
            alternate_unique_id: Some(port_a.to_string()),
            name: "C920".to_string(),
            connected: false,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "linux-v4l2".to_string(),
            transport: 0,
        };
        camera_connection_changed(&state, &disconnect).await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Disconnected
        );
        // Plug the same single webcam into port B: `unique_id` is still `by-id`
        // and `alternate_unique_id` carries port B's `by-path`.
        let reconnect = crate::device_watch::CameraConnectionEvent {
            unique_id: by_id.to_string(),
            alternate_unique_id: Some(port_b.to_string()),
            name: "C920".to_string(),
            connected: true,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "linux-v4l2".to_string(),
            transport: 0,
        };
        let mut slot = state.cameras.lock_main().await;
        let (prepared, mutation) =
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &reconnect)
                .expect("single Linux webcam moved to another port must reconnect");
        assert_eq!(prepared.camera_id, camera_id);
        assert_eq!(prepared.device_unique_id, port_b);
        assert_eq!(slot.status.device_unique_id.as_deref(), Some(port_b));
        assert_eq!(slot.status.message.as_deref(), Some("Reconnecting C920"));
        drop(mutation);
    }

    #[tokio::test]
    async fn linux_disconnected_camera_never_reconnects_onto_known_twin_in_other_port() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        install_restartable_camera(&state, 7, &layout, &video).await;
        let by_id = "/dev/v4l/by-id/usb-USB_Camera-video-index0";
        let port_a = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:2:1.0-video-index0";
        let port_b = "/dev/v4l/by-path/pci-0000:00:14.0-usb-0:3:1.0-video-index0";
        let camera_id = crate::linux_v4l2_camera::linux_v4l2_camera_id(by_id);
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(SourceKey::camera(camera_id.clone()));
            slot.status.camera_id = Some(camera_id.clone());
            slot.status.device_unique_id = Some(port_a.to_string());
            let active = slot.active.as_mut().unwrap();
            active.camera_id = camera_id.clone();
            active.device_unique_id = port_a.to_string();
        }
        // Camera 1 disconnects from port A while twin 2 stays in port B.
        let cam1_disconnect = crate::device_watch::CameraConnectionEvent {
            unique_id: port_a.to_string(),
            alternate_unique_id: Some(by_id.to_string()),
            name: "USB Camera".to_string(),
            connected: false,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "linux-v4l2".to_string(),
            transport: 0,
        };
        camera_connection_changed(&state, &cam1_disconnect).await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Disconnected
        );
        // A connect event for twin 2 (listed under port B's `by-path`, never `by-id`)
        // must never reconnect camera 1's slot onto twin 2.
        let twin2_connect = crate::device_watch::CameraConnectionEvent {
            unique_id: port_b.to_string(),
            alternate_unique_id: None,
            name: "USB Camera".to_string(),
            connected: true,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "linux-v4l2".to_string(),
            transport: 0,
        };
        {
            let mut slot = state.cameras.lock_main().await;
            assert!(
                prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &twin2_connect)
                    .is_none(),
                "known twin in another port must never satisfy camera 1's reconnect"
            );
        }
        // Camera 1 returning to port A reconnects on port A.
        let cam1_reconnect = crate::device_watch::CameraConnectionEvent {
            unique_id: port_a.to_string(),
            alternate_unique_id: Some(by_id.to_string()),
            name: "USB Camera".to_string(),
            connected: true,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "linux-v4l2".to_string(),
            transport: 0,
        };
        let mut slot = state.cameras.lock_main().await;
        let (prepared, mutation) =
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &cam1_reconnect)
                .expect("camera 1 returning to port A must reconnect");
        assert_eq!(prepared.device_unique_id, port_a);
        assert_eq!(slot.status.device_unique_id.as_deref(), Some(port_a));
        drop(mutation);
    }

    #[tokio::test]
    async fn camera_disconnect_cannot_reconnect_a_replaced_generation() {
        let state = test_state();
        install_restartable_camera(&state, 7, &test_layout(false), &test_video()).await;
        let event = crate::device_watch::CameraConnectionEvent {
            unique_id: "test".to_string(),
            alternate_unique_id: None,
            name: "iPhone".to_string(),
            connected: false,
            timestamp: Utc::now().to_rfc3339(),
            device_type: "AVCaptureDeviceTypeContinuityCamera".to_string(),
            transport: 0,
        };
        camera_connection_changed(&state, &event).await;
        let mut slot = state.cameras.lock_main().await;
        *slot.active_generation = Some(8);
        let event = crate::device_watch::CameraConnectionEvent {
            connected: true,
            ..event
        };
        assert!(
            prepare_camera_reconnect(&state, &state.cameras.main(), &mut slot, &event).is_none()
        );
    }

    #[tokio::test]
    async fn forced_camera_restart_is_generation_and_key_cas_and_preserves_exact_config() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        let (source_key, _) = install_restartable_camera(&state, 7, &layout, &video).await;

        assert!(
            reuse_current_camera_source(
                &state,
                &source_key,
                "/resolved/ffmpeg",
                &layout,
                &video,
                video.fps,
            )
            .await
            .is_some(),
            "the fixture is intentionally eligible for ordinary same-key reuse"
        );
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        assert_eq!(expected.source_key, source_key);
        assert_eq!(expected.generation, 7);
        assert_eq!(expected.config.layout, layout);
        assert_eq!(expected.config.video, video);
        assert_eq!(expected.config.ffmpeg_path, "/resolved/ffmpeg");
        assert_eq!(expected.config.device_unique_id, "test");
        let recovery_epoch = 101;
        state.set_capture_recovery_admission_epoch(recovery_epoch);

        let mut stale_generation = expected.clone();
        stale_generation.generation = 6;
        assert!(
            begin_forced_camera_restart(&state, &stale_generation, recovery_epoch)
                .await
                .is_none()
        );
        let mut stale_key = expected.clone();
        stale_key.source_key = SourceKey::camera("camera:avfoundation-native:other");
        assert!(
            begin_forced_camera_restart(&state, &stale_key, recovery_epoch)
                .await
                .is_none()
        );

        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("exact snapshot must reserve a forced restart");
        assert_eq!(prepared.lease.generation, 8);
        assert_eq!(prepared.lease.key.source_key, source_key);
        assert_eq!(prepared.params.layout, layout);
        assert_eq!(prepared.params.video, video);
        assert_eq!(
            prepared.params.ffmpeg_path.as_deref(),
            Some("/resolved/ffmpeg")
        );
        assert_eq!(
            prepared.params.sources.camera_id.as_deref(),
            Some("camera:avfoundation-native:test")
        );
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.start_generation, 8);
        assert_eq!(*slot.active_generation, Some(7));
        assert!(
            slot.active.is_some(),
            "CAS alone must not overlap or discard the old session"
        );
        drop(slot);
        stop_current_camera_for_restart(&state).await;
    }

    #[tokio::test]
    async fn same_generation_operator_reuse_invalidates_recovery_before_force_cas() {
        let state = test_state();
        let old_layout = test_layout(false);
        let new_layout = test_layout(true);
        let video = test_video();
        let (source_key, _) = install_restartable_camera(&state, 17, &old_layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 201;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let start_key = camera_restart_start_key(&source_key, &expected.config);
        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;

        let registration = begin_camera_start(
            &state,
            start_key,
            &new_layout,
            test_camera_starting_status(&source_key, &video),
            None,
        )
        .await;
        assert!(matches!(
            registration,
            PreviewCameraStartRegistration::Reused(_)
        ));
        assert!(
            !state.capture_recovery_admission_is_current(recovery_epoch),
            "same-generation operator reuse must invalidate the queued recovery ticket"
        );
        assert_eq!(state.cameras.lock_main().await.start_generation, 17);
        assert!(
            begin_forced_camera_restart(&state, &expected, recovery_epoch)
                .await
                .is_none(),
            "the stale recovery ticket cannot turn a Hot layout reuse into a physical restart"
        );
        let slot = state.cameras.lock_main().await;
        assert_eq!(*slot.active_generation, Some(17));
        assert!(
            slot.active
                .as_ref()
                .expect("reused active camera")
                .layout
                .camera_mirror
        );
    }

    #[tokio::test]
    async fn same_key_operator_start_supersedes_recovery_owned_starting_generation() {
        let state = test_state();
        let old_layout = test_layout(false);
        let new_layout = test_layout(true);
        let video = test_video();
        let (source_key, _) = install_restartable_camera(&state, 19, &old_layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 211;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let recovery = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");
        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;

        let registration = begin_camera_start(
            &state,
            recovery.lease.key.clone(),
            &new_layout,
            test_camera_starting_status(&source_key, &video),
            None,
        )
        .await;
        let operator_lease = match registration {
            PreviewCameraStartRegistration::Started { lease } => lease,
            PreviewCameraStartRegistration::JoinExisting { .. } => {
                panic!("operator start must not join a recovery-owned generation")
            }
            PreviewCameraStartRegistration::Reused(_) => {
                panic!("a recovery-owned Starting generation cannot be reused")
            }
            PreviewCameraStartRegistration::RejectedSuperseded(_)
            | PreviewCameraStartRegistration::RejectedShutdown(_) => {
                panic!("test process is not shutting down")
            }
        };
        assert_eq!(operator_lease.generation, recovery.lease.generation + 1);
        assert!(!state.capture_recovery_admission_is_current(recovery_epoch));
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.starting.as_ref(), Some(&operator_lease.key));
        assert_eq!(slot.starting_recovery_epoch, None);
        assert_eq!(*slot.active_generation, Some(expected.generation));
    }

    #[tokio::test]
    async fn invalidated_recovery_panic_preserves_predecessor_and_rejects_failed_terminal() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let (_, old_shared) = install_restartable_camera(&state, 20, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let predecessor_status = preview_camera_status(&state).await;
        let recovery_epoch = 214;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");

        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        let status = retire_panicked_camera_generation(
            &state,
            &prepared.lease,
            failed_status(
                Some(prepared.camera_id.clone()),
                Some(prepared.device_unique_id.clone()),
                prepared.target_fps,
                "Injected stale recovery panic.".to_string(),
            ),
            Some(&prepared),
        )
        .await;

        assert_eq!(status.state, PreviewCameraState::Live);
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.status, predecessor_status);
        assert_eq!(*slot.active_generation, Some(expected.generation));
        assert!(slot.starting.is_none());
        assert!(slot.starting_recovery_epoch.is_none());
        assert!(
            slot.active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(&active.shared, &old_shared)),
            "stale panic cleanup must not detach the predecessor"
        );
    }

    #[tokio::test]
    async fn invalidation_during_blocked_recovery_panic_join_rejects_late_failed_terminal() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("blocking camera restart snapshot");
        let recovery_epoch = 215;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let cleanup_state = state.clone();
        let cleanup = tokio::spawn(async move {
            let _physical_guard = gate.lock_owned().await;
            retire_panicked_camera_generation(
                &cleanup_state,
                &prepared.lease,
                failed_status(
                    Some(prepared.camera_id.clone()),
                    Some(prepared.device_unique_id.clone()),
                    prepared.target_fps,
                    "Injected recovery panic with blocked predecessor join.".to_string(),
                ),
                Some(&prepared),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("panic cleanup must signal predecessor stop")
            .expect("blocking predecessor stop sender");

        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Starting,
            "Failed must not be committed before the native join finishes"
        );

        release_tx.send(()).expect("release blocked panic join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("predecessor exit deadline")
            .expect("predecessor exit sender");
        let status = cleanup.await.expect("panic cleanup task");
        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
        assert_ne!(status.state, PreviewCameraState::Failed);
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.status, status);
        assert!(slot.active.is_none());
        assert!(slot.starting.is_none());
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn compositor_lifecycle_churn_during_blocked_recovery_join_keeps_replacement_live() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicUsize::new(0));
        let max_live_sessions = Arc::new(AtomicUsize::new(0));
        let FakeNativeCameraControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_camera(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("blocking camera restart snapshot");
        let recovery_epoch = crate::capture_recovery::test_admit_camera_recovery_attempt(
            &state,
            expected.source_key.clone(),
            expected.generation,
        )
        .await;
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");
        let replacement_generation = prepared.lease.generation;
        let stop_state = state.clone();
        let stop_lease = prepared.lease.clone();
        let stop = tokio::spawn(async move {
            stop_current_camera_for_restart_if_admitted(
                &stop_state,
                Some(&stop_lease),
                Some(recovery_epoch),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("recovery restart must signal predecessor stop")
            .expect("blocking predecessor stop sender");
        assert!(
            state.cameras.lock_main().await.active.is_none(),
            "the predecessor must already be detached while its native join blocks"
        );

        crate::capture_recovery::note_compositor_lifecycle_changed(
            &state,
            Some("compositor-after-surface-restart".to_string()),
        )
        .await;
        assert!(
            state.capture_recovery_admission_is_current(recovery_epoch),
            "downstream compositor churn must not revoke an admitted physical camera replacement"
        );

        release_tx
            .send(())
            .expect("release blocked predecessor join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("predecessor exit deadline")
            .expect("predecessor exit sender");
        assert!(
            tokio::time::timeout(Duration::from_secs(1), stop)
                .await
                .expect("predecessor retirement deadline")
                .expect("predecessor retirement task"),
            "compositor churn must not supersede the camera restart lease"
        );

        // Exercise the exact admission claim used by the real native Live
        // install without opening a platform camera in this deterministic test.
        let layout = prepared.params.layout.clone();
        let video = prepared.params.video.clone();
        let source_key = prepared.source_key.clone();
        let mut live_status = test_camera_starting_status(&source_key, &video);
        live_status.state = PreviewCameraState::Live;
        live_status.width = Some(video.width);
        live_status.height = Some(video.height);
        live_status.actual_width = Some(video.width);
        live_status.actual_height = Some(video.height);
        live_status.frames_captured = 1;
        live_status.sequence = Some(1);
        live_status.message = Some("Replacement fake native camera live.".to_string());
        let (replacement_stop_tx, _replacement_stop_rx) = std_mpsc::channel();
        let installed = {
            let mut slot = state.cameras.lock_main().await;
            if !claim_camera_start_if_admitted(
                &state,
                &mut slot,
                &prepared.lease,
                Some(recovery_epoch),
            ) {
                false
            } else {
                slot.status = live_status.clone();
                slot.run_id = Some("replacement-camera-run".to_string());
                *slot.source_key = Some(source_key.clone());
                *slot.active = Some(NativeCameraPreviewThread {
                    stop_tx: replacement_stop_tx,
                    join_handle: None,
                    shared: Arc::new(StdMutex::new(PreviewCameraShared::default())),
                    camera_id: prepared.camera_id,
                    device_unique_id: prepared.device_unique_id,
                    ffmpeg_path: prepared.ffmpeg_path,
                    layout: layout.clone(),
                    video: video.clone(),
                    effective_fps: video.fps,
                    configured_output: (video.width, video.height),
                    capture_target: camera_capture_target_dimensions(&layout, &video),
                });
                *slot.active_generation = Some(replacement_generation);
                slot.live_acked_at = Some(Instant::now());
                true
            }
        };
        assert!(
            installed,
            "the admitted replacement must cross Live install"
        );
        acquire_preview_camera_source(
            &state,
            &prepared.lease,
            source_key,
            SourceLifecycleStatus::Live,
        )
        .await;
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::Live
        );
        assert_eq!(
            *state.cameras.lock_main().await.active_generation,
            Some(replacement_generation)
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn recovery_invalidated_after_old_stop_cannot_cross_native_spawn_boundary() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let (_, old_shared) = install_restartable_camera(&state, 21, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 212;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");

        assert!(
            stop_current_camera_for_restart_if_admitted(
                &state,
                Some(&prepared.lease),
                Some(recovery_epoch),
            )
            .await,
            "the current ticket may retire its old generation"
        );
        assert_eq!(Arc::strong_count(&old_shared), 1);
        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;

        {
            let slot = state.cameras.lock_main().await;
            assert!(
                !camera_start_admission_is_current_locked(
                    &state,
                    &slot,
                    Some(&prepared.lease),
                    Some(recovery_epoch),
                ),
                "an operator intent admitted after the old join must prevent native spawn"
            );
            assert!(slot.pending_native.is_none());
            assert!(slot.active.is_none());
        }
        let status = current_or_retire_superseded_camera_start(&state, &prepared).await;
        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
        let slot = state.cameras.lock_main().await;
        assert!(slot.starting.is_none());
        assert!(slot.pending_native.is_none());
        assert!(slot.active.is_none());
    }

    #[tokio::test]
    async fn recovery_invalidated_after_native_spawn_cannot_cross_live_install_boundary() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let _ = install_restartable_camera(&state, 25, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 213;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");
        assert!(
            stop_current_camera_for_restart_if_admitted(
                &state,
                Some(&prepared.lease),
                Some(recovery_epoch),
            )
            .await
        );

        let (stop_tx, stop_rx) = std_mpsc::channel();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.pending_native = Some(PendingNativeCameraThread {
                generation: prepared.lease.generation,
                stop_tx,
                join_handle: None,
            });
        }
        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;

        {
            let mut slot = state.cameras.lock_main().await;
            assert!(
                !claim_camera_start_if_admitted(
                    &state,
                    &mut slot,
                    &prepared.lease,
                    Some(recovery_epoch),
                ),
                "a registered pending native owner must not install after operator supersession"
            );
            assert!(slot.active.is_none());
            assert!(slot.pending_native.is_some());
        }
        stop_pending_camera_generation(
            &state.cameras.main(),
            prepared.lease.generation,
            "test-superseded",
        )
        .await;
        stop_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("superseded pending native owner receives stop");
        let status = current_or_retire_superseded_camera_start(&state, &prepared).await;
        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
        let slot = state.cameras.lock_main().await;
        assert!(slot.starting.is_none());
        assert!(slot.pending_native.is_none());
        assert!(slot.active.is_none());
    }

    #[tokio::test]
    async fn recovery_epoch_invalidated_after_queue_check_cannot_stop_old_or_spawn_new_camera() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let (_source_key, old_shared) =
            install_restartable_camera(&state, 23, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 202;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("recovery generation admitted");
        assert!(
            prepared_camera_admission_is_current(&state, &prepared),
            "fixture crosses the queue supervisor's first epoch check"
        );

        // This is the adversarial barrier: explicit configuration wins after
        // the queue-level check but before start_registered acquires physical
        // stop authority.
        let _explicit_mutation =
            begin_capture_recovery_explicit_camera_configuration_mutation(&state).await;
        let status = start_registered_preview_camera(state.clone(), prepared).await;

        assert_eq!(status.state, PreviewCameraState::Live);
        let slot = state.cameras.lock_main().await;
        assert_eq!(slot.start_generation, 24);
        assert_eq!(*slot.active_generation, Some(23));
        assert!(slot.starting.is_none());
        assert!(slot.starting_recovery_epoch.is_none());
        assert!(
            slot.active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(&active.shared, &old_shared))
        );
        assert!(slot.pending_native.is_none());
    }

    #[tokio::test]
    async fn failed_recovery_retry_is_generation_cas_and_preserves_private_config() {
        let state = test_state();
        let layout = test_layout(true);
        let video = test_video();
        let (source_key, _) = install_restartable_camera(&state, 31, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 102;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("forced reservation");
        let failed_generation = prepared.lease.generation;
        stop_current_camera_for_restart(&state).await;
        let failure = failed_status(
            Some(prepared.camera_id.clone()),
            Some(prepared.device_unique_id.clone()),
            prepared.target_fps,
            "synthetic startup failure".to_string(),
        );
        assert!(
            set_camera_status_for_start(&state, &prepared.lease, Some(recovery_epoch), failure,)
                .await
        );

        assert!(
            failed_preview_camera_retry_is_current(&state, &source_key, failed_generation).await
        );
        assert!(
            !failed_preview_camera_retry_is_current(&state, &source_key, expected.generation).await
        );
        assert!(
            !failed_preview_camera_retry_is_current(
                &state,
                &SourceKey::camera("camera:avfoundation-native:other"),
                failed_generation,
            )
            .await
        );

        let retry = begin_failed_camera_recovery_retry(
            &state,
            &source_key,
            failed_generation,
            recovery_epoch,
        )
        .await
        .expect("exact failed generation is retryable");
        assert_eq!(retry.lease.generation, failed_generation + 1);
        assert_eq!(retry.params.layout, layout);
        assert_eq!(retry.params.video, video);
        assert_eq!(retry.ffmpeg_path, "/resolved/ffmpeg");
        assert_eq!(retry.device_unique_id, "test");
        assert!(
            !failed_preview_camera_retry_is_current(&state, &source_key, failed_generation).await,
            "reserving the next generation consumes the old failed token"
        );

        stop_current_camera_for_restart(&state).await;
        let second_failure = failed_status(
            Some(retry.camera_id.clone()),
            Some(retry.device_unique_id.clone()),
            retry.target_fps,
            "synthetic retry failure".to_string(),
        );
        assert!(
            set_camera_status_for_start(
                &state,
                &retry.lease,
                Some(recovery_epoch),
                second_failure,
            )
            .await
        );
        assert!(
            failed_preview_camera_retry_is_current(&state, &source_key, retry.lease.generation)
                .await
        );

        let stop = begin_preview_camera_stop(&state).await;
        let _ = finish_preview_camera_stop(stop).await;
        assert!(
            !failed_preview_camera_retry_is_current(&state, &source_key, retry.lease.generation)
                .await,
            "an ordinary stop invalidates the opaque retry authority"
        );
    }

    #[tokio::test]
    async fn same_key_new_camera_generation_replaces_source_and_releases_old_owner() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        let (source_key, old_shared) =
            install_restartable_camera(&state, 11, &layout, &video).await;
        let old_source = preview_camera_frame_source(&state)
            .await
            .expect("old frame source");
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("restart snapshot");
        let recovery_epoch = 103;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_camera_restart(&state, &expected, recovery_epoch)
            .await
            .expect("forced restart reservation");
        stop_current_camera_for_restart(&state).await;
        assert_eq!(
            Arc::strong_count(&old_shared),
            2,
            "only test + old reader remain"
        );

        let new_shared = Arc::new(StdMutex::new(PreviewCameraShared::default()));
        let (stop_tx, _stop_rx) = std_mpsc::channel();
        {
            let mut slot = state.cameras.lock_main().await;
            assert!(claim_camera_start(&mut slot, &prepared.lease));
            slot.status.state = PreviewCameraState::Live;
            *slot.source_key = Some(source_key.clone());
            *slot.active_generation = Some(prepared.lease.generation);
            *slot.active = Some(NativeCameraPreviewThread {
                stop_tx,
                join_handle: None,
                shared: Arc::clone(&new_shared),
                camera_id: prepared.camera_id,
                device_unique_id: prepared.device_unique_id,
                ffmpeg_path: prepared.ffmpeg_path,
                layout: prepared.params.layout,
                video: prepared.params.video,
                effective_fps: prepared.target_fps,
                configured_output: (video.width, video.height),
                capture_target: prepared.lease.key.capture_target,
            });
        }
        let new_source = preview_camera_frame_source(&state)
            .await
            .expect("new frame source");
        assert_eq!(old_source.source_key(), new_source.source_key());
        assert_eq!(old_source.generation(), 11);
        assert_eq!(new_source.generation(), 12);
        assert!(!Arc::ptr_eq(&old_source.shared, &new_source.shared));

        drop(old_source);
        assert_eq!(
            Arc::strong_count(&old_shared),
            1,
            "old reader releases its session owner"
        );
    }

    #[tokio::test]
    async fn pipe_camera_frames_advance_recovery_callback_evidence() {
        let state = test_state();
        let video = test_video();
        let (_, shared) = install_restartable_camera(&state, 22, &test_layout(false), &video).await;
        let snapshot = preview_camera_restart_snapshot(&state)
            .await
            .expect("restart snapshot");
        let baseline = preview_camera_recovery_evidence(&state, &snapshot)
            .await
            .expect("baseline evidence");
        assert_eq!(baseline.capture_callback_count, 0);

        let started = Instant::now();
        {
            let mut shared = shared.lock().unwrap();
            for frame in 0..3u64 {
                shared.record_pipe_frame_callback(started + Duration::from_millis(33 * frame));
            }
        }
        let evidence = preview_camera_recovery_evidence(&state, &snapshot)
            .await
            .expect("current evidence");
        assert_eq!(
            evidence.capture_callback_count, 3,
            "a pipe camera's frames are its capture callbacks"
        );
        assert_eq!(shared.lock().unwrap().capture_timings.gap_sample_count(), 2);
    }

    #[tokio::test]
    async fn camera_recovery_evidence_is_bound_to_exact_active_generation() {
        let state = test_state();
        let video = test_video();
        let (_, shared) = install_restartable_camera(&state, 21, &test_layout(false), &video).await;
        {
            let mut shared = shared.lock().unwrap();
            shared.capture_callback_count = 4;
            shared.frames_captured = 3;
            shared.source_fps = Some(29.97);
            shared
                .capture_drop_reasons
                .record(CameraCaptureDropReason::FrameWasLate);
            shared
                .capture_drop_reasons
                .record(CameraCaptureDropReason::OutOfBuffers);
            shared
                .capture_drop_reasons
                .record(CameraCaptureDropReason::OutOfBuffers);
            shared.frame_store.publish(
                9,
                video.width,
                video.height,
                PreviewCameraPixelFormat::Bgra8,
                Instant::now(),
                vec![0; 4],
            );
        }
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.actual_width = None;
            slot.status.actual_height = None;
        }
        let snapshot = preview_camera_restart_snapshot(&state)
            .await
            .expect("restart snapshot");
        let evidence = preview_camera_recovery_evidence(&state, &snapshot)
            .await
            .expect("current evidence");
        assert_eq!(evidence.generation, 21);
        assert_eq!(evidence.capture_callback_count, 4);
        assert_eq!(evidence.frame_store_publications, 3);
        assert_eq!(evidence.source_fps, Some(29.97));
        assert_eq!(evidence.did_drop_callback_count, 3);
        assert_eq!(evidence.out_of_buffers, 2);
        assert_eq!(evidence.surface_backing_live_count, 0);
        assert_eq!(evidence.surface_backing_peak_count, 0);
        assert_eq!(evidence.latest_sequence, Some(9));
        assert_eq!(evidence.requested_width, Some(video.width));
        assert_eq!(evidence.configured_width, Some(video.width));
        assert_eq!(evidence.configured_height, Some(video.height));
        assert_eq!(evidence.actual_width, Some(video.width));
        assert_eq!(evidence.actual_height, Some(video.height));

        *state.cameras.lock_main().await.active_generation = Some(22);
        assert!(
            preview_camera_recovery_evidence(&state, &snapshot)
                .await
                .is_none(),
            "a same-key replacement must invalidate old evidence authority"
        );
    }

    #[tokio::test]
    async fn negotiated_low_camera_fps_remains_the_generation_liveness_target() {
        let state = test_state();
        let mut video = test_video();
        video.fps = 30;
        let (_, shared) = install_restartable_camera(&state, 25, &test_layout(false), &video).await;
        shared.lock().unwrap().frame_store.publish(
            2,
            video.width,
            video.height,
            PreviewCameraPixelFormat::Bgra8,
            Instant::now(),
            vec![0; 4],
        );
        {
            let mut slot = state.cameras.lock_main().await;
            slot.active.as_mut().unwrap().effective_fps =
                stable_effective_camera_fps(14.985, video.fps);
            // Dynamic delivery can decay below the negotiated cadence; it must
            // not lower the expected-rate oracle for its own generation.
            slot.status.source_fps = Some(3.0);
        }

        let source = preview_camera_frame_source(&state)
            .await
            .expect("camera frame source");
        assert_eq!(source.target_fps(), 15);
        let snapshot = preview_camera_restart_snapshot(&state)
            .await
            .expect("restart snapshot");
        let evidence = preview_camera_recovery_evidence(&state, &snapshot)
            .await
            .expect("generation evidence");
        assert_eq!(evidence.target_fps, 15);
        assert_eq!(evidence.configured_width, Some(video.width));
        assert_eq!(evidence.actual_width, Some(video.width));
    }

    #[tokio::test]
    async fn public_camera_stop_waits_for_the_capture_transition_gate() {
        let state = test_state();
        let gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let guard = gate.lock_owned().await;
        let stop_state = state.clone();
        let stop = tokio::spawn(async move { stop_preview_camera(&stop_state).await });
        tokio::task::yield_now().await;
        assert!(
            !stop.is_finished(),
            "stop must not cross an active start/restart edge"
        );

        drop(guard);
        let status = tokio::time::timeout(Duration::from_secs(1), stop)
            .await
            .expect("stop should proceed once transition completes")
            .expect("stop task");
        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
    }

    #[test]
    fn shared_nv12_conversion_preserves_bt709_video_range_pixels() {
        let y = [16, 235, 81, 145];
        let cbcr = [128, 128];
        let mut out = [0; 16];

        nv12_to_bgra(&y, 2, &cbcr, 2, 2, 2, false, &mut out);

        for (index, luma) in y.into_iter().enumerate() {
            let (b, g, r) = ycbcr_bt709_video_to_bgr(luma, 128, 128);
            assert_eq!(&out[index * 4..index * 4 + 4], &[b, g, r, 255]);
        }
    }

    #[test]
    fn shared_yuv422_conversion_accepts_uyvy_and_yuy2_ordering() {
        let mut uyvy_out = [0; 8];
        let mut yuy2_out = [0; 8];

        yuv422_to_bgra(&[128, 16, 128, 235], 4, 2, 1, true, &mut uyvy_out);
        yuv422_to_bgra(&[16, 128, 235, 128], 4, 2, 1, false, &mut yuy2_out);

        assert_eq!(uyvy_out, yuy2_out);
        assert_eq!(uyvy_out[3], 255);
        assert_eq!(uyvy_out[7], 255);
    }

    #[test]
    fn missing_camera_status_is_device_missing() {
        let status = status_for_missing_camera(None, "No camera");

        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
        assert_eq!(status.frames_captured, 0);
        assert_eq!(status.dropped_frames, 0);
    }

    #[test]
    fn idle_status_has_no_active_camera_identity() {
        let status = idle_status(None);

        assert_eq!(status.state, PreviewCameraState::DeviceMissing);
        assert_eq!(status.camera_id, None);
        assert_eq!(status.device_unique_id, None);
    }

    #[test]
    fn mirrors_rgba_rows_in_place() {
        let mut pixels = vec![1, 0, 0, 255, 2, 0, 0, 255, 3, 0, 0, 255, 4, 0, 0, 255];

        mirror_rgba_in_place(&mut pixels, 4, 1);

        assert_eq!(
            pixels,
            vec![4, 0, 0, 255, 3, 0, 0, 255, 2, 0, 0, 255, 1, 0, 0, 255]
        );
    }

    #[test]
    fn downscales_camera_preview_png_payload() {
        let bytes = vec![255; 8 * 4 * 4];

        let (scaled, width, height) = downscale_rgba_for_preview(bytes, 8, 4, 4);

        assert_eq!(width, 4);
        assert_eq!(height, 2);
        assert_eq!(scaled.len(), 4 * 2 * 4);
    }

    #[test]
    fn downscales_camera_preview_with_filtered_sampling() {
        let bytes = vec![0, 0, 0, 255, 255, 255, 255, 255];

        let (scaled, width, height) = downscale_rgba_for_preview(bytes, 2, 1, 1);

        assert_eq!(width, 1);
        assert_eq!(height, 1);
        assert!(
            scaled[0] > 0 && scaled[0] < 255,
            "expected filtered red channel, got {}",
            scaled[0]
        );
        assert_eq!(scaled[0], scaled[1]);
        assert_eq!(scaled[1], scaled[2]);
        assert_eq!(scaled[3], 255);
    }

    #[test]
    fn camera_png_width_defaults_and_clamps_requested_quality() {
        assert_eq!(preview_camera_png_max_width(None), 1280);
        assert_eq!(preview_camera_png_max_width(Some(0)), 1);
        assert_eq!(preview_camera_png_max_width(Some(1280)), 1280);
        assert_eq!(preview_camera_png_max_width(Some(4096)), 1920);
    }

    #[test]
    fn camera_capture_cpu_copy_is_skipped_only_for_native_zero_copy_source_handle() {
        assert!(should_skip_camera_capture_cpu_copy_for_config(
            true, true, true, false
        ));
        assert!(!should_skip_camera_capture_cpu_copy_for_config(
            false, true, true, false
        ));
        assert!(!should_skip_camera_capture_cpu_copy_for_config(
            true, false, true, false
        ));
        assert!(!should_skip_camera_capture_cpu_copy_for_config(
            true, true, false, false
        ));
        assert!(!should_skip_camera_capture_cpu_copy_for_config(
            true, true, true, true
        ));
    }

    #[test]
    fn camera_start_params_keep_layout_and_video_contract() {
        let params = PreviewCameraStartParams {
            sources: crate::protocol::SourceSelection {
                cameras: Vec::new(),
                screen_id: None,
                window_id: None,
                camera_id: Some("camera:avfoundation-native:abc123".to_string()),
                microphone_id: None,
                test_pattern: false,
            },
            layout: test_layout(true),
            video: test_video(),
            ffmpeg_path: None,
        };

        assert_eq!(params.video.fps, 60);
        assert!(params.layout.camera_mirror);
    }

    #[test]
    fn selects_avfoundation_camera_source() {
        assert_eq!(
            selected_camera_source("camera:avfoundation-native:616263").unwrap(),
            SelectedCameraSource::MacAvFoundation {
                unique_id: "abc".to_string()
            }
        );
    }

    #[test]
    fn selects_windows_dshow_camera_source() {
        assert_eq!(
            selected_camera_source("camera:windows-dshow:5553422043616d657261").unwrap(),
            SelectedCameraSource::WindowsDshow {
                device_name: "USB Camera".to_string()
            }
        );
    }

    #[test]
    fn windows_camera_preview_ffmpeg_args_emit_raw_yuyv_frames() {
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let (width, height) = windows_camera_preview_output_dimensions(&config);
        let args = windows_camera_preview_ffmpeg_args_for(
            &config,
            &WindowsCameraCaptureAttempt::ExactRate(config.video.fps),
            (width, height),
            config.video.fps,
        );

        assert_eq!((width, height), (1920, 1080));
        let framerate = config.video.fps.to_string();
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-framerate" && pair[1] == framerate)
        );
        assert!(args.windows(2).any(|pair| pair == ["-f", "dshow"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-i", "video=USB Camera"])
        );
        assert!(args.iter().any(|arg| arg.contains("scale=1920:1080")));
        assert!(!args.iter().any(|arg| arg.starts_with("fps=")));
        // Issue #2947: packed 4:2:2 in video range; the backend converts.
        let filter = args
            .windows(2)
            .find_map(|pair| (pair[0] == "-vf").then_some(pair[1].as_str()))
            .expect("video filter");
        assert!(filter.contains(
            "force_original_aspect_ratio=decrease:out_color_matrix=bt601:out_range=tv,pad="
        ));
        assert!(filter.ends_with(",format=yuyv422"));
        assert!(args.windows(2).any(|pair| pair == ["-pix_fmt", "yuyv422"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "rawvideo"]));
        // Issue #2970: one filter thread, as an output option before `-vf`.
        let filter_threads = args
            .iter()
            .position(|arg| arg == "-filter_threads")
            .expect("filter threads");
        assert_eq!(args[filter_threads + 1], "1");
        let input = args.iter().position(|arg| arg == "-i").unwrap();
        let vf = args.iter().position(|arg| arg == "-vf").unwrap();
        assert!(input < filter_threads && filter_threads < vf);
        assert_eq!(args.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn windows_camera_pipe_is_yuyv_unless_the_width_is_odd() {
        assert_eq!(
            WindowsCameraPipeFormat::for_output((1280, 720)),
            WindowsCameraPipeFormat::Yuyv422
        );
        assert_eq!(
            WindowsCameraPipeFormat::Yuyv422.frame_len((1280, 720)),
            Some(1280 * 720 * 2)
        );
        assert_eq!(
            WindowsCameraPipeFormat::for_output((641, 480)),
            WindowsCameraPipeFormat::Bgra
        );
        assert_eq!(
            WindowsCameraPipeFormat::Bgra.frame_len((641, 480)),
            Some(641 * 480 * 4)
        );

        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let args = windows_camera_preview_ffmpeg_args_for(
            &config,
            &WindowsCameraCaptureAttempt::ExactRate(30),
            (641, 480),
            30,
        );
        let filter = args
            .windows(2)
            .find_map(|pair| (pair[0] == "-vf").then_some(pair[1].as_str()))
            .expect("video filter");
        // FFmpeg converts to BGRA with the frame's own tags.
        assert!(!filter.contains("out_range"));
        assert!(!filter.contains("out_color_matrix"));
        assert!(filter.ends_with(",format=bgra"));
        assert!(args.windows(2).any(|pair| pair == ["-pix_fmt", "bgra"]));
        // Issue #2970: the BGRA pipe converts on one filter thread too.
        assert!(args.windows(2).any(|pair| pair == ["-filter_threads", "1"]));
    }

    #[test]
    fn windows_camera_yuyv_pipe_skips_pad_only_when_the_mode_allows_and_always_lands_in_bt601_video_range()
     {
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let filter_for = |format: DshowModeFormat, mode: (u32, u32), output: (u32, u32)| {
            let attempt = WindowsCameraCaptureAttempt::Mode {
                // Tagged, so a YUYV mode at the pipe's size is not simply
                // passed through.
                mode: DshowVideoMode {
                    color_tagged: true,
                    ..test_dshow_mode(format, mode.0, mode.1, 5.0, 30.0)
                },
                fps: 30.0,
                best_listed: true,
            };
            let args = windows_camera_preview_ffmpeg_args_for(&config, &attempt, output, 30);
            args.windows(2)
                .find_map(|pair| (pair[0] == "-vf").then(|| pair[1].clone()))
                .expect("video filter")
        };

        // A raw YUYV mode at the pipe's aspect: scale only, no pad. The
        // color options are there for a mode DirectShow tags BT.709 or full
        // range (CodeRabbit on #2951); an untagged frame passes unchanged.
        assert_eq!(
            filter_for(yuy2(), (1920, 1080), (1920, 1080)),
            "scale=1920:1080:out_color_matrix=bt601:out_range=tv,format=yuyv422"
        );
        assert_eq!(
            filter_for(yuy2(), (1920, 1080), (1280, 720)),
            "scale=1280:720:out_color_matrix=bt601:out_range=tv,format=yuyv422"
        );
        // MJPEG decodes to full range: the scale brings it to video range.
        assert_eq!(
            filter_for(DshowModeFormat::Mjpeg, (1280, 720), (1280, 720)),
            "scale=1280:720:out_color_matrix=bt601:out_range=tv,format=yuyv422"
        );
        // A 4:3 mode in a 16:9 pipe keeps the pad.
        assert_eq!(
            filter_for(yuy2(), (640, 480), (1280, 720)),
            "scale=1280:720:force_original_aspect_ratio=decrease:out_color_matrix=bt601:out_range=tv,pad=1280:720:(ow-iw)/2:(oh-ih)/2,format=yuyv422"
        );
        // An H.264 mode tagged BT.709 is converted to BT.601 too.
        assert_eq!(
            filter_for(
                DshowModeFormat::OtherCodec("h264".to_string()),
                (1280, 720),
                (1280, 720)
            ),
            "scale=1280:720:out_color_matrix=bt601:out_range=tv,format=yuyv422"
        );
    }

    /// A camera that already sends the pipe's frames is passed through; any
    /// other keeps the filter that makes them.
    #[test]
    fn windows_camera_passes_packets_through_only_when_they_are_the_pipes_frames() {
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let args_for = |mode: DshowVideoMode, output: (u32, u32)| {
            let attempt = WindowsCameraCaptureAttempt::Mode {
                mode,
                fps: 30.0,
                best_listed: true,
            };
            windows_camera_preview_ffmpeg_args_for(&config, &attempt, output, 30)
        };
        let full_hd = |format| test_dshow_mode(format, 1920, 1080, 30.0, 30.0);

        let args = args_for(full_hd(yuy2()), (1920, 1080));
        let input = args.iter().position(|arg| arg == "-i").unwrap();
        assert!(args[..input].contains(&"yuyv422".to_string()));
        assert_eq!(args[input + 2], "-an");
        assert_eq!(
            args[input + 3..],
            crate::camera_packet_pipe::CAMERA_PACKET_PIPE_ARGS
        );

        let tagged = DshowVideoMode {
            color_tagged: true,
            ..full_hd(yuy2())
        };
        for (mode, output) in [
            // The camera names its colors: they may need converting.
            (tagged, (1920, 1080)),
            // Scaled down, padded, or other pixels than the pipe's.
            (full_hd(yuy2()), (1280, 720)),
            (full_hd(yuy2()), (1920, 1200)),
            (full_hd(DshowModeFormat::Raw("nv12".into())), (1920, 1080)),
            (
                full_hd(DshowModeFormat::Raw("uyvy422".into())),
                (1920, 1080),
            ),
            (full_hd(DshowModeFormat::Mjpeg), (1920, 1080)),
            // An odd width pipes BGRA.
            (test_dshow_mode(yuy2(), 641, 480, 30.0, 30.0), (641, 480)),
        ] {
            let label = format!("{mode:?} to {output:?}");
            let args = args_for(mode, output);
            assert!(args.iter().any(|arg| arg == "-vf"), "{label}");
            assert!(!args.iter().any(|arg| arg == "copy"), "{label}");
        }
        // Nothing listed the mode, so its frames may be anything.
        for attempt in [
            WindowsCameraCaptureAttempt::ExactRate(30),
            WindowsCameraCaptureAttempt::NegotiatedDefault,
        ] {
            assert!(!windows_camera_packets_fit_pipe(&attempt, (1920, 1080)));
        }
    }

    /// A camera whose packets don't fit keeps its mode: the next try is the same
    /// one with the filter, and only then a different one.
    #[test]
    fn windows_camera_whose_packets_do_not_fit_tries_the_same_mode_decoded_next() {
        use crate::camera_topology::PlannedCameraMode;
        let advertised = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(yuy2(), 1920, 1080, 30.0, 30.0),
                test_dshow_mode(yuy2(), 1280, 720, 30.0, 30.0),
            ],
        };
        let new_ladder = || {
            WindowsAttemptLadder::new(
                1920,
                1080,
                30,
                Some(&advertised),
                &PlannedCameraMode::Unconstrained {
                    preferred: None,
                    estimated_mbps: 0.0,
                },
            )
        };
        let mut ladder = new_ladder();
        let (first, _) = ladder.next_attempt().unwrap();
        assert!(windows_camera_packets_fit_pipe(&first, (1920, 1080)));
        ladder.on_packets_refused(first.clone());
        let (decoded, _) = ladder.next_attempt().unwrap();
        assert_eq!(decoded.label(), first.label());
        assert!(!windows_camera_packets_fit_pipe(&decoded, (1920, 1080)));
        // Also late in the start budget, where the first try would be skipped.
        let late = Duration::from_millis(2300);
        let timeout = windows_camera_attempt_first_frame_timeout;
        assert_eq!(timeout(late, first.kind()), None);
        assert_eq!(timeout(late, decoded.kind()), Some(late));
        // Then what a plain failure of the first try leads to.
        ladder.on_failure(false);
        let mut plain = new_ladder();
        plain.next_attempt();
        plain.on_failure(false);
        assert_eq!(ladder.next_attempt(), plain.next_attempt());

        // A lower mode the shared USB bus made it take keeps its size too.
        let mut ladder = new_ladder();
        ladder.next_attempt();
        let lower = ladder.normal.pop_front().unwrap();
        ladder.step_downs = [
            lower.clone(),
            WindowsCameraCaptureAttempt::NegotiatedDefault,
        ]
        .into();
        ladder.on_failure(true);
        let (stepped, _) = ladder.next_attempt().unwrap();
        ladder.on_packets_refused(stepped);
        let (decoded, _) = ladder.next_attempt().unwrap();
        assert_eq!(decoded.label(), lower.label());
        assert!(!windows_camera_packets_fit_pipe(&decoded, (1280, 720)));
        assert_eq!(timeout(late, decoded.kind()), Some(late));
    }

    /// FFmpeg names a mode's colors in brackets at the end of its line, and
    /// one tagged line is enough: either line's mode may be the one it opens.
    #[test]
    fn dshow_mode_probe_reads_whether_a_mode_names_its_colors() {
        let tagged = |stderr: &str| {
            parse_dshow_advertised_video_modes(stderr)
                .modes
                .iter()
                .map(|mode| mode.color_tagged)
                .collect::<Vec<_>>()
        };
        assert_eq!(tagged(C920_FRAME_SERVER_OPTIONS), [false, false]);
        const PLAIN: &str =
            "[in#0 @ 0]   pixel_format=yuyv422  min s=1280x720 fps=30 max s=1280x720 fps=30";
        const TAGGED: &str = "[in#0 @ 0]   pixel_format=yuyv422  min s=1280x720 fps=30 max s=1280x720 fps=30 (pc, bt709/bt709/bt709, topleft)";
        assert_eq!(tagged(TAGGED), [true]);
        assert_eq!(tagged(&format!("{PLAIN}\n{TAGGED}")), [true]);
        assert_eq!(tagged(&format!("{TAGGED}\n{PLAIN}")), [true]);
        // Brackets in the log prefix are not a tag.
        assert_eq!(tagged(&PLAIN.replace("in#0", "in#0 (dshow)")), [false]);
    }

    #[test]
    fn windows_camera_preview_prefers_explicit_mjpeg_device_mode() {
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let attempt = WindowsCameraCaptureAttempt::Mode {
            mode: test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 5.0, 30.0),
            fps: 30.0,
            best_listed: true,
        };
        let args = windows_camera_preview_ffmpeg_args_for(&config, &attempt, (1280, 720), 30);

        let input_index = args
            .iter()
            .position(|arg| arg == "-i")
            .expect("DirectShow input marker");
        assert!(
            args[..input_index]
                .windows(2)
                .any(|pair| { pair == ["-video_size", "1280x720"] })
        );
        assert!(
            args[..input_index]
                .windows(2)
                .any(|pair| pair == ["-vcodec", "mjpeg"])
        );
        assert!(
            args[..input_index]
                .windows(2)
                .any(|pair| pair == ["-framerate", "30"])
        );
        assert!(!args.iter().any(|arg| arg == "-pixel_format"));
    }

    fn test_dshow_mode(
        format: DshowModeFormat,
        width: u32,
        height: u32,
        min_fps: f64,
        max_fps: f64,
    ) -> DshowVideoMode {
        DshowVideoMode {
            format,
            width,
            height,
            min_fps,
            max_fps,
            color_tagged: false,
            packets_refused: false,
        }
    }

    fn yuy2() -> DshowModeFormat {
        DshowModeFormat::Raw("yuyv422".to_string())
    }

    fn explicit_modes(attempts: &[WindowsCameraCaptureAttempt]) -> Vec<String> {
        attempts
            .iter()
            .map(WindowsCameraCaptureAttempt::label)
            .collect()
    }

    #[test]
    fn windows_camera_raw_mode_is_asked_for_by_pixel_format_size_and_listed_rate() {
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        // A mode listed at 29.97 is asked for at 29.97: DirectShow refuses
        // a rate outside the mode's range, so 30 would fail the rung.
        let mode = test_dshow_mode(yuy2(), 640, 480, 7.5, 29.97);
        assert_eq!(mode.request_fps(30), 29.97);
        let attempt = WindowsCameraCaptureAttempt::Mode {
            fps: mode.request_fps(30),
            mode,
            best_listed: true,
        };
        let args = windows_camera_preview_ffmpeg_args_for(&config, &attempt, (640, 480), 30);
        let input_index = args.iter().position(|arg| arg == "-i").unwrap();
        let input = &args[..input_index];
        assert!(
            input
                .windows(2)
                .any(|pair| pair == ["-pixel_format", "yuyv422"])
        );
        assert!(
            input
                .windows(2)
                .any(|pair| pair == ["-video_size", "640x480"])
        );
        assert!(input.windows(2).any(|pair| pair == ["-framerate", "29.97"]));
        assert!(!input.iter().any(|arg| arg == "-vcodec"));
        // Piped at the mode's own size, as the camera sent it.
        assert!(args.windows(2).any(|pair| pair == ["-c:v", "copy"]));
        assert!(!args.iter().any(|arg| arg == "-vf"));
        assert!(!args.iter().any(|arg| arg.contains("prev_selected_t")));
    }

    // `ffmpeg -list_options true -f dshow` on a Logitech C920 behind the
    // Windows camera frame server (2026-10-27): uncompressed modes only.
    const C920_FRAME_SERVER_OPTIONS: &str =
        "[dshow @ 0000025dbdd84e00] DirectShow video device options (from video devices)
[dshow @ 0000025dbdd84e00]  Pin \"Capture\" (alternative pin name \"0\")
[in#0 @ 0000025dbdd84e00]   pixel_format=yuyv422  min s=1920x1080 fps=30 max s=1920x1080 fps=30
[in#0 @ 0000025dbdd84e00]   pixel_format=nv12  min s=1920x1080 fps=30 max s=1920x1080 fps=30
[in#0 @ 0000025dbdd84e00] Error opening input file video=HD Pro Webcam C920.";

    const MJPEG_WEBCAM_OPTIONS: &str =
        "[in#0 @ 000001]   vcodec=mjpeg  min s=1280x720 fps=30 max s=1280x720 fps=30
[in#0 @ 000001]   vcodec=mjpeg  min s=640x360 fps=30 max s=640x360 fps=30
[in#0 @ 000001]   vcodec=mjpeg  min s=1280x720 fps=5 max s=1280x720 fps=30
[in#0 @ 000001]   pixel_format=yuyv422  min s=1280x720 fps=10 max s=1280x720 fps=10";

    /// A LifeCam HD-3000 style listing (issue #1271): no MJPEG, eleven raw
    /// modes, 720p only at 10 fps over USB 2.
    const LIFECAM_STYLE_OPTIONS: &str =
        "[in#0 @ 0]   pixel_format=yuyv422  min s=640x480 fps=7.5 max s=640x480 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=1280x720 fps=7.5 max s=1280x720 fps=10
[in#0 @ 0]   pixel_format=yuyv422  min s=960x544 fps=7.5 max s=960x544 fps=15
[in#0 @ 0]   pixel_format=yuyv422  min s=800x448 fps=7.5 max s=800x448 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=640x360 fps=7.5 max s=640x360 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=424x240 fps=7.5 max s=424x240 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=352x288 fps=7.5 max s=352x288 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=320x240 fps=7.5 max s=320x240 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=800x600 fps=7.5 max s=800x600 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=176x144 fps=7.5 max s=176x144 fps=30
[in#0 @ 0]   pixel_format=yuyv422  min s=160x120 fps=7.5 max s=160x120 fps=30";

    #[test]
    fn dshow_mode_probe_reads_every_mode_with_its_format_and_rate_range() {
        assert_eq!(
            parse_dshow_advertised_video_modes(C920_FRAME_SERVER_OPTIONS).modes,
            vec![
                test_dshow_mode(yuy2(), 1920, 1080, 30.0, 30.0),
                test_dshow_mode(
                    DshowModeFormat::Raw("nv12".to_string()),
                    1920,
                    1080,
                    30.0,
                    30.0
                ),
            ]
        );
        // The two 1280x720 MJPEG lines merge into the widest range.
        assert_eq!(
            parse_dshow_advertised_video_modes(MJPEG_WEBCAM_OPTIONS).modes,
            vec![
                test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 640, 360, 30.0, 30.0),
                test_dshow_mode(yuy2(), 1280, 720, 10.0, 10.0),
            ]
        );
        let lifecam = parse_dshow_advertised_video_modes(LIFECAM_STYLE_OPTIONS);
        assert_eq!(lifecam.modes.len(), 11);
        assert_eq!(lifecam.mjpeg_count(), 0);
        assert_eq!(lifecam.largest_size(), Some((1280, 720)));
        assert!(
            lifecam
                .summary()
                .starts_with("YUYV422 640x480@7.5-30, YUYV422 1280x720@7.5-10")
        );
        // A codec the preview never asks for explicitly is still listed.
        let h264 = parse_dshow_advertised_video_modes(
            "[in#0 @ 0]   vcodec=h264  min s=1920x1080 fps=30 max s=1920x1080 fps=30",
        );
        assert_eq!(
            h264.modes[0].format,
            DshowModeFormat::OtherCodec("h264".to_string())
        );
        assert!(
            parse_dshow_advertised_video_modes("Error opening input files: I/O error").is_empty()
        );
    }

    #[test]
    fn windows_camera_720p_webcam_on_a_1440p_canvas_runs_its_largest_30fps_mode() {
        // Issue #1271: the LifeCam was asked for 2560x1440 and ran at 15 fps.
        let lifecam = parse_dshow_advertised_video_modes(LIFECAM_STYLE_OPTIONS);
        let attempts = windows_camera_capture_attempts(2560, 1440, 30, Some(&lifecam));
        assert_eq!(
            explicit_modes(&attempts),
            vec![
                // 800x600 is 4:3 but holds an 800x450 16:9 picture, a
                // little more than 800x448. 640x360 and 640x480 hold the
                // same picture; the smaller one wins.
                "YUYV422 800x600@30",
                "YUYV422 800x448@30",
                "YUYV422 640x360@30",
                "default format @30",
                "negotiated default format",
            ]
        );
        // The 10 fps 720p mode is never chosen over a 30 fps one.
        assert!(
            !explicit_modes(&attempts)
                .iter()
                .any(|label| label.contains("1280x720"))
        );

        // Piped at the mode's own size, not the canvas.
        let output =
            windows_camera_attempt_output_dimensions(&attempts[0], (2560, 1440), Some(&lifecam));
        assert_eq!(output, (800, 600));
        // The fallbacks keep the canvas shape, shrunk to the camera's largest size.
        assert_eq!(
            windows_camera_attempt_output_dimensions(&attempts[3], (2560, 1440), Some(&lifecam)),
            (1280, 720)
        );
        assert_eq!(
            windows_camera_attempt_output_dimensions(&attempts[3], (2560, 1440), None),
            (2560, 1440),
            "without a listing the fallbacks keep the target"
        );
    }

    #[test]
    fn windows_camera_mode_choice_prefers_the_target_rate_then_the_picture() {
        // A camera that reaches 30 only in MJPEG: MJPEG 1080p30 beats the
        // raw 10 fps 720p mode and the bigger raw mode at 5 fps.
        let webcam = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(yuy2(), 1920, 1080, 5.0, 5.0),
                test_dshow_mode(yuy2(), 1280, 720, 10.0, 10.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1080, 30.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 30.0, 30.0),
            ],
        };
        assert_eq!(
            explicit_modes(&windows_camera_capture_attempts(
                1920,
                1080,
                30,
                Some(&webcam)
            )),
            vec![
                "MJPEG 1920x1080@30",
                "MJPEG 1280x720@30",
                "YUYV422 1280x720@10",
                "default format @30",
                "negotiated default format",
            ]
        );
        // Bigger than the target buys nothing: the mode that just covers a
        // 360x203 inset wins over 1080p, and MJPEG before raw at one size.
        let both = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(yuy2(), 640, 360, 30.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1080, 30.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 640, 360, 30.0, 30.0),
            ],
        };
        assert_eq!(
            explicit_modes(&windows_camera_capture_attempts(360, 203, 30, Some(&both)))[..3],
            [
                "MJPEG 640x360@30",
                "YUYV422 640x360@30",
                "MJPEG 1920x1080@30"
            ]
        );
        // The frame-server C920 lists only raw 1080p30: it is asked for it.
        let c920 = parse_dshow_advertised_video_modes(C920_FRAME_SERVER_OPTIONS);
        assert_eq!(
            explicit_modes(&windows_camera_capture_attempts(
                1920,
                1080,
                30,
                Some(&c920)
            )),
            vec![
                "YUYV422 1920x1080@30",
                "NV12 1920x1080@30",
                "default format @30",
                "negotiated default format",
            ]
        );
    }

    #[test]
    fn windows_camera_without_a_mode_at_the_target_rate_takes_the_fastest() {
        // Nothing reaches 60: the 30 fps mode beats the bigger 15 fps one,
        // and is asked for at its own top rate.
        let camera = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(yuy2(), 1920, 1080, 5.0, 15.0),
                test_dshow_mode(yuy2(), 1280, 720, 5.0, 30.0),
                test_dshow_mode(yuy2(), 640, 360, 5.0, 30.0),
            ],
        };
        let attempts = windows_camera_capture_attempts(1920, 1080, 60, Some(&camera));
        assert_eq!(
            explicit_modes(&attempts)[..3],
            [
                "YUYV422 1280x720@30",
                "YUYV422 640x360@30",
                "YUYV422 1920x1080@15"
            ]
        );
        // H.264 modes are never asked for explicitly.
        let h264_only = DshowAdvertisedVideoModes {
            modes: vec![test_dshow_mode(
                DshowModeFormat::OtherCodec("h264".to_string()),
                1920,
                1080,
                30.0,
                30.0,
            )],
        };
        assert_eq!(
            explicit_modes(&windows_camera_capture_attempts(
                1920,
                1080,
                30,
                Some(&h264_only)
            )),
            vec!["default format @30", "negotiated default format"]
        );
    }

    #[test]
    fn windows_camera_on_a_vertical_canvas_keeps_the_cameras_shape() {
        // Portrait camera plan, L1: a 1080p mode on a 1080x1920 canvas pipes
        // 1920x1080, not 1080x608.
        let mode_1080 = test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1080, 5.0, 30.0);
        let attempt = WindowsCameraCaptureAttempt::Mode {
            mode: mode_1080.clone(),
            fps: 30.0,
            best_listed: true,
        };
        assert_eq!(
            windows_camera_attempt_output_dimensions(&attempt, (1080, 1920), None),
            (1920, 1080)
        );
        // L2: the 4:3 mode holds more 9:16 picture than the 16:9 one.
        let webcam = DshowAdvertisedVideoModes {
            modes: vec![
                mode_1080.clone(),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1440, 5.0, 30.0),
            ],
        };
        assert_eq!(
            explicit_modes(&windows_camera_capture_attempts(
                1080,
                1920,
                30,
                Some(&webcam)
            ))[0],
            "MJPEG 1920x1440@30"
        );
        // 4K is not picked over 1920x1440 on a 1080p-class canvas.
        let with_4k = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(DshowModeFormat::Mjpeg, 3840, 2160, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1440, 5.0, 30.0),
            ],
        };
        for (width, height) in [(1080, 1920), (1920, 1080)] {
            assert_eq!(
                explicit_modes(&windows_camera_capture_attempts(
                    width,
                    height,
                    30,
                    Some(&with_4k)
                ))[0],
                "MJPEG 1920x1440@30",
                "{width}x{height} canvas"
            );
        }
        // The fallbacks pad into the canvas shape turned like the camera's
        // largest mode: 1920x1080, not a barred 608x1080.
        for fallback in [
            WindowsCameraCaptureAttempt::ExactRate(30),
            WindowsCameraCaptureAttempt::NegotiatedDefault,
        ] {
            assert_eq!(
                windows_camera_attempt_output_dimensions(&fallback, (1080, 1920), Some(&webcam)),
                (1920, 1080)
            );
        }
    }

    fn mjpeg_modes(sizes: &[(u32, u32)]) -> DshowAdvertisedVideoModes {
        DshowAdvertisedVideoModes {
            modes: sizes
                .iter()
                .map(|&(width, height)| {
                    test_dshow_mode(DshowModeFormat::Mjpeg, width, height, 5.0, 30.0)
                })
                .collect(),
        }
    }

    fn best_windows_mode(sizes: &[(u32, u32)], canvas: (u32, u32)) -> String {
        explicit_modes(&windows_camera_capture_attempts(
            canvas.0,
            canvas.1,
            30,
            Some(&mjpeg_modes(sizes)),
        ))[0]
            .clone()
    }

    #[test]
    fn windows_camera_never_takes_an_oversized_mode_over_one_that_reaches_the_long_side() {
        // Neon on #3071: capped to 1920x1440 these 4:3 modes give more 9:16
        // picture than 1080p, but open a 5-12 MP mode and scale it on the CPU.
        for big in [(2592, 1944), (3840, 2880), (4032, 3024)] {
            assert_eq!(
                best_windows_mode(&[(1920, 1080), big], (1080, 1920)),
                "MJPEG 1920x1080@30",
                "{big:?}"
            );
        }
        for big in [(2160, 3840), (2160, 2160)] {
            assert_eq!(
                best_windows_mode(&[(1920, 1440), big], (1080, 1920)),
                "MJPEG 1920x1440@30",
                "{big:?}"
            );
        }
        // Nothing within the long side reaches it: the smallest covering
        // mode, as before (the 360x203 inset keeps 640x360 above; a 1280x720
        // canvas takes 1080p, not 4K).
        assert_eq!(
            best_windows_mode(&[(640, 360), (3840, 2160), (1920, 1080)], (1280, 720)),
            "MJPEG 1920x1080@30"
        );
        // Portrait-only modes on a landscape canvas, and a square canvas.
        assert_eq!(
            best_windows_mode(&[(720, 1280), (1080, 1920)], (1920, 1080)),
            "MJPEG 1080x1920@30"
        );
        assert_eq!(
            best_windows_mode(&[(640, 480), (1920, 1080)], (1080, 1080)),
            "MJPEG 1920x1080@30"
        );
        assert_eq!(
            best_windows_mode(&[(1920, 1080), (1080, 1080)], (1080, 1080)),
            "MJPEG 1080x1080@30"
        );
    }

    #[test]
    fn windows_camera_ladder_without_a_probe_ranks_a_portrait_canvas_like_its_landscape_twin() {
        // Neon on #3071: every common mode is short of 1080x1920, and the
        // unnormalised aspect error ranked 160x120 first and 1080p last.
        assert_eq!(
            windows_camera_mjpeg_capture_modes(1080, 1920),
            windows_camera_mjpeg_capture_modes(1920, 1080)
        );
        assert_eq!(
            windows_camera_mjpeg_capture_modes(1080, 1920).first(),
            Some(&(1920, 1080))
        );
        // The landscape ladder is unchanged at its head.
        assert_eq!(
            windows_camera_mjpeg_capture_modes(1280, 720)[..2],
            [(1280, 720), (1920, 1080)]
        );
    }

    #[test]
    fn windows_camera_bgra_pipe_converts_before_an_odd_width_pad() {
        // Neon on #3071: a square camera's fallback box on a portrait canvas
        // is 873x1552; a 4:2:x picture cannot pad to an odd width.
        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let output = camera_fallback_capture_box((1080, 1920), Some((1552, 1552)));
        assert_eq!(output, (873, 1552));
        let args = windows_camera_preview_ffmpeg_args_for(
            &config,
            &WindowsCameraCaptureAttempt::ExactRate(30),
            output,
            30,
        );
        let filter = args
            .windows(2)
            .find_map(|pair| (pair[0] == "-vf").then(|| pair[1].clone()))
            .expect("video filter");
        assert!(
            filter.contains(
                "scale=873:1552:force_original_aspect_ratio=decrease,format=bgra,pad=873:1552:"
            ),
            "{filter}"
        );
        assert!(filter.ends_with(",format=bgra"), "{filter}");
    }

    #[test]
    fn camera_fallback_box_turns_the_canvas_like_the_largest_mode() {
        assert_eq!(
            camera_fallback_capture_box((1080, 1920), Some((1920, 1080))),
            (1920, 1080)
        );
        assert_eq!(
            camera_fallback_capture_box((1920, 1080), Some((1080, 1920))),
            (1080, 1920)
        );
        // Same orientation: the canvas shape, shrunk to the camera.
        assert_eq!(
            camera_fallback_capture_box((2560, 1440), Some((1280, 720))),
            (1280, 720)
        );
        assert_eq!(
            camera_fallback_capture_box((1080, 1920), Some((1280, 720))),
            (1280, 720)
        );
        // A square camera keeps the canvas orientation.
        assert_eq!(
            camera_fallback_capture_box((1080, 1920), Some((1552, 1552))),
            (873, 1552)
        );
        assert_eq!(
            camera_fallback_capture_box((1080, 1920), None),
            (1080, 1920)
        );
    }

    #[test]
    fn windows_camera_live_status_names_the_mode_that_runs() {
        let mode = test_dshow_mode(yuy2(), 800, 600, 7.5, 30.0);
        let attempt = WindowsCameraCaptureAttempt::Mode {
            mode,
            fps: 30.0,
            best_listed: true,
        };
        let NativeCameraStartup::Live {
            requested_width,
            requested_height,
            selected_format_width,
            selected_format_height,
            selected_format_min_fps,
            selected_format_max_fps,
            width,
            height,
            selected_fps,
            message,
        } = windows_camera_live_startup(&attempt, (2560, 1440), (800, 600), 30)
        else {
            panic!("a live start");
        };
        assert_eq!((requested_width, requested_height), (2560, 1440));
        assert_eq!((selected_format_width, selected_format_height), (800, 600));
        assert_eq!(
            (selected_format_min_fps, selected_format_max_fps),
            (7.5, 30.0)
        );
        assert_eq!((width, height, selected_fps), (800, 600, 30.0));
        // The Sources shortfall warning reads this sentence (plan 024 S5).
        let message = message.unwrap();
        assert!(
            message.starts_with(
                "Requested 2560x1440@30 was not available; selected native 800x600 at 8-30 fps."
            ),
            "{message}"
        );
        assert!(message.contains("YUYV422 800x600@30"), "{message}");

        // A mode that covers the target at its rate is no shortfall.
        let covering = WindowsCameraCaptureAttempt::Mode {
            mode: test_dshow_mode(DshowModeFormat::Mjpeg, 640, 360, 30.0, 30.0),
            fps: 30.0,
            best_listed: true,
        };
        let NativeCameraStartup::Live { message, .. } =
            windows_camera_live_startup(&covering, (360, 203), (360, 203), 30)
        else {
            panic!("a live start");
        };
        assert!(!message.unwrap().contains("Requested"));

        // A fallback keeps naming the piped size at the requested rate.
        let NativeCameraStartup::Live {
            selected_format_width,
            selected_format_max_fps,
            message,
            ..
        } = windows_camera_live_startup(
            &WindowsCameraCaptureAttempt::ExactRate(30),
            (2560, 1440),
            (1280, 720),
            30,
        )
        else {
            panic!("a live start");
        };
        assert_eq!(
            (selected_format_width, selected_format_max_fps),
            (1280, 30.0)
        );
        assert!(!message.unwrap().contains("Requested"));
    }

    #[test]
    fn windows_camera_ladder_keeps_every_common_mode_without_a_probe() {
        let full = windows_camera_capture_attempts(1920, 1080, 30, None);
        assert_eq!(
            full.len(),
            windows_camera_mjpeg_capture_modes(1920, 1080).len() + 2
        );
        assert_eq!(
            full.first()
                .map(WindowsCameraCaptureAttempt::label)
                .as_deref(),
            Some("MJPEG 1920x1080@30")
        );
        assert_eq!(
            windows_camera_capture_attempts(
                1920,
                1080,
                30,
                Some(&DshowAdvertisedVideoModes::default())
            ),
            full,
            "a probe that parsed nothing is no evidence"
        );
    }

    #[test]
    fn windows_camera_overlay_uses_supported_mjpeg_capture_shape() {
        let modes = windows_camera_mjpeg_capture_modes(360, 203);

        assert_eq!(modes.first().copied(), Some((640, 360)));
    }

    /// Verbatim `-list_options` answer from the UHD 620 field laptop's
    /// YUY2-only "HP HD Camera".
    const HP_HD_CAMERA_LIST_OPTIONS: &str = r#"[in#0 @ 000001f58116f6c0] DirectShow video device options (from video devices)
[in#0 @ 000001f58116f6c0]  Pin "Capture" (alternative pin name "Capture")
[in#0 @ 000001f58116f6c0]   pixel_format=yuyv422  min s=1280x720 fps=15 max s=1280x720 fps=30
[in#0 @ 000001f58116f6c0]   pixel_format=yuyv422  min s=320x180 fps=15 max s=320x180 fps=30
[in#0 @ 000001f58116f6c0]   pixel_format=yuyv422  min s=640x480 fps=15 max s=640x480 fps=30
Error opening input file video=HP HD Camera."#;

    #[test]
    fn windows_dshow_mode_probe_skips_mjpeg_on_a_yuy2_only_camera() {
        let WindowsDshowModeProbe::Modes(modes) =
            classify_windows_dshow_mode_probe(HP_HD_CAMERA_LIST_OPTIONS)
        else {
            panic!("the HP HD Camera listed its modes");
        };
        let attempts = explicit_modes(&windows_camera_capture_attempts(
            1920,
            1080,
            30,
            Some(&modes),
        ));
        assert!(
            !attempts.iter().any(|label| label.starts_with("MJPEG")),
            "a device that answered without MJPEG must not get a single MJPEG spawn"
        );
        // Its own modes instead, largest 30 fps picture first.
        assert_eq!(
            attempts,
            vec![
                "YUYV422 1280x720@30",
                "YUYV422 640x480@30",
                "YUYV422 320x180@30",
                "default format @30",
                "negotiated default format",
            ]
        );
    }

    #[test]
    fn windows_dshow_mode_probe_without_a_listing_or_known_cause_falls_back() {
        assert_eq!(
            classify_windows_dshow_mode_probe(""),
            WindowsDshowModeProbe::Unreadable
        );
        assert_eq!(
            classify_windows_dshow_mode_probe("[in#0 @ 0] Error opening input: I/O error"),
            WindowsDshowModeProbe::Unreadable
        );
    }

    #[test]
    fn windows_dshow_mode_probe_stops_on_a_mode_independent_error() {
        assert_eq!(
            classify_windows_dshow_mode_probe(
                "[dshow @ 0] Could not find video device with name [Gone] among source devices of type video.\n\
                 Error opening input file video=Gone."
            ),
            WindowsDshowModeProbe::ModeIndependentError(
                "[dshow @ 0] Could not find video device with name [Gone] among source devices of type video."
                    .to_string()
            )
        );
        // A listing wins over an error line: the device did answer.
        assert!(matches!(
            classify_windows_dshow_mode_probe(HP_HD_CAMERA_LIST_OPTIONS),
            WindowsDshowModeProbe::Modes(_)
        ));
    }

    /// A start whose native thread outlived the startup timeout is stopped,
    /// and the thread's stop path keeps the cache, so the timeout forgets the
    /// camera's modes. A deliberate stop (the channel disconnects) keeps them.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_timed_out_windows_camera_start_forgets_its_cached_modes() {
        let cache = windows::windows_dshow_mode_cache();
        let listing = || classify_windows_dshow_mode_probe(HP_HD_CAMERA_LIST_OPTIONS);
        for camera in ["@device_pnp_timed_out_start", "@device_pnp_stopped_start"] {
            let _ = cache.probe_through(camera, listing);
            assert!(cache.probe_through(camera, listing).1, "{camera} is cached");
        }

        let startup = native_camera_startup_unanswered(
            std_mpsc::RecvTimeoutError::Timeout,
            "@device_pnp_timed_out_start",
        );
        assert!(matches!(startup, NativeCameraStartup::Failed(_)));
        assert!(
            !cache.forget("@device_pnp_timed_out_start"),
            "a timed-out start must forget the camera's modes"
        );

        let _ = native_camera_startup_unanswered(
            std_mpsc::RecvTimeoutError::Disconnected,
            "@device_pnp_stopped_start",
        );
        assert!(
            cache.forget("@device_pnp_stopped_start"),
            "a deliberately stopped start keeps the camera's modes"
        );
    }

    /// #1068 step 3: a camera's `-list_options` probe runs once; later starts
    /// reuse its modes until a failed start forgets them. Only a listing is
    /// kept, never an unreadable or error result.
    #[test]
    fn windows_dshow_mode_probe_runs_once_per_camera_until_forgotten() {
        let cache = DshowModeCache::default();
        let probes = std::cell::Cell::new(0);
        let listing = || {
            probes.set(probes.get() + 1);
            classify_windows_dshow_mode_probe(HP_HD_CAMERA_LIST_OPTIONS)
        };
        let (first, cached) = cache.probe_through("@device_pnp_cam", listing);
        assert!(matches!(first, WindowsDshowModeProbe::Modes(_)) && !cached);
        let (second, cached) = cache.probe_through("@device_pnp_cam", listing);
        assert!(cached, "the second start reuses the modes");
        assert_eq!(first, second);
        assert_eq!(probes.get(), 1);

        // Another camera has its own entry.
        let (_, cached) = cache.probe_through("@device_pnp_other", listing);
        assert!(!cached);
        assert_eq!(probes.get(), 2);

        // A failed start forgets; the next start probes again.
        assert!(cache.forget("@device_pnp_cam"));
        assert!(!cache.forget("@device_pnp_cam"));
        let (_, cached) = cache.probe_through("@device_pnp_cam", listing);
        assert!(!cached);
        assert_eq!(probes.get(), 3);

        // Unreadable and mode-independent results are never kept.
        for answer in [
            WindowsDshowModeProbe::Unreadable,
            WindowsDshowModeProbe::ModeIndependentError("Access is denied".into()),
        ] {
            let expected = format!("{answer:?}");
            let (probed, cached) = cache.probe_through("@device_pnp_flaky", || answer);
            assert_eq!(format!("{probed:?}"), expected);
            assert!(!cached);
            assert!(!cache.forget("@device_pnp_flaky"), "{expected} was cached");
        }
    }

    #[test]
    fn windows_dshow_mode_independent_errors_stop_the_ladder() {
        // FFmpeg prints this for every graph Run failure, busy device or not.
        assert!(!windows_dshow_error_is_mode_independent(
            "ended before the first frame: Could not run graph (sometimes caused by a device already in use by other application)"
        ));
        assert!(windows_dshow_error_is_mode_independent(
            "Could not find video device with name [HP HD Camera] among source devices of type video."
        ));
        assert!(!windows_dshow_error_is_mode_independent(
            "ended before the first frame: Could not set video options | Error opening input: I/O error"
        ));
    }

    #[test]
    fn windows_camera_early_attempts_leave_time_for_their_fallbacks() {
        use WindowsCameraAttemptKind::{
            BestListedMode, DecodedRetry, ExactRate, ExplicitMode as Mjpeg, NegotiatedDefault,
        };
        let secs = Duration::from_secs_f64;
        let mode = |best_listed| WindowsCameraCaptureAttempt::Mode {
            mode: test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 30.0, 30.0),
            fps: 30.0,
            best_listed,
        };
        assert_eq!(mode(false).kind(), Mjpeg);
        assert_eq!(mode(true).kind(), BestListedMode);
        assert_eq!(WindowsCameraCaptureAttempt::ExactRate(30).kind(), ExactRate);
        assert_eq!(
            WindowsCameraCaptureAttempt::NegotiatedDefault.kind(),
            NegotiatedDefault
        );

        // Issue #1271 field check: the HP HD Camera's best listed mode
        // after a cold 1.9 s probe. It must get the exact-rate rung's 2.6 s
        // (its first frame takes 1.6-2.8 s), not the speculative 1.6 s.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(Duration::from_millis(4100), BestListedMode),
            windows_camera_attempt_first_frame_timeout(Duration::from_millis(4100), ExactRate),
        );
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(Duration::from_millis(4100), BestListedMode),
            Some(Duration::from_millis(2600))
        );
        // Only the camera's own first mode is the best listed one; the
        // common-size ladder without a probe stays speculative.
        let hp = classify_windows_dshow_mode_probe(HP_HD_CAMERA_LIST_OPTIONS);
        let WindowsDshowModeProbe::Modes(hp) = hp else {
            panic!("the HP HD Camera listed its modes");
        };
        let kinds = |attempts: Vec<WindowsCameraCaptureAttempt>| {
            attempts
                .iter()
                .map(WindowsCameraCaptureAttempt::kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            kinds(windows_camera_capture_attempts(1920, 1080, 30, Some(&hp))),
            vec![BestListedMode, Mjpeg, Mjpeg, ExactRate, NegotiatedDefault]
        );
        assert!(
            kinds(windows_camera_capture_attempts(1920, 1080, 30, None))
                .iter()
                .all(|kind| *kind != BestListedMode)
        );

        // Fresh budget: MJPEG gets its full deadline.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(6.0), Mjpeg),
            Some(secs(3.5))
        );
        // A 2 s mode probe: MJPEG is cut short so the reserve survives.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(4.0), Mjpeg),
            Some(secs(1.5))
        );
        // Too little left for MJPEG: skip it, but the fallbacks still run.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(3.0), Mjpeg),
            None
        );

        // The exact rate keeps its full deadline while the budget is fresh...
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(5.5), ExactRate),
            Some(secs(4.0))
        );
        // ...but after a 2 s probe it leaves the negotiated default its share.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(4.0), ExactRate),
            Some(secs(2.5))
        );
        // What MJPEG left behind still fits both fallbacks.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(2.5), ExactRate),
            Some(secs(1.0))
        );
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(2.0), ExactRate),
            None
        );

        // The last attempt takes whatever is left, capped at the deadline.
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(1.25), NegotiatedDefault),
            Some(secs(1.25))
        );
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(0.5), NegotiatedDefault),
            Some(secs(0.5))
        );
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(secs(9.0), NegotiatedDefault),
            Some(secs(4.0))
        );
        assert_eq!(
            windows_camera_attempt_first_frame_timeout(Duration::ZERO, NegotiatedDefault),
            None
        );

        // A decoded retry leaves the negotiated default its share when both
        // fit, and takes the rest when they don't.
        for (remaining, timeout) in [
            (6.0, Some(4.0)),
            (4.0, Some(2.5)),
            (2.5, Some(1.0)),
            (2.3, Some(2.3)),
            (0.8, Some(0.8)),
            (0.0, None),
        ] {
            assert_eq!(
                windows_camera_attempt_first_frame_timeout(secs(remaining), DecodedRetry),
                timeout.map(secs),
                "{remaining} s left"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_camera_first_frame_race_has_exactly_one_winner() {
        use super::windows::FirstFrameRace;
        // The reader's frame arrives first: the killer may not kill.
        let reader_first = FirstFrameRace::default();
        assert!(reader_first.claim_live());
        assert!(!reader_first.claim_timed_out());
        assert!(!reader_first.timed_out());
        // The deadline passes first: the frame in the pipe is not Live.
        let killer_first = FirstFrameRace::default();
        assert!(killer_first.claim_timed_out());
        assert!(!killer_first.claim_live());
        assert!(killer_first.timed_out());
        // A second claim by the same side changes nothing.
        assert!(!killer_first.claim_timed_out());
    }

    #[test]
    fn windows_camera_default_format_retry_caps_high_fps_without_duplicating_low_fps() {
        fn selected_frame_count(source_fps: u32, target_fps: u32) -> usize {
            let mut previous_selected_t = None;
            let mut selected = 0;
            for frame_index in 0..source_fps {
                let timestamp = f64::from(frame_index) / f64::from(source_fps);
                let should_select = previous_selected_t.is_none_or(|previous| {
                    timestamp - previous + WINDOWS_CAMERA_RATE_CAP_EPSILON_SECONDS
                        >= 1.0 / f64::from(target_fps)
                });
                if should_select {
                    previous_selected_t = Some(timestamp);
                    selected += 1;
                }
            }
            selected
        }

        let config = NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout: test_layout(false),
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };

        let args = windows_camera_preview_ffmpeg_args_for(
            &config,
            &WindowsCameraCaptureAttempt::NegotiatedDefault,
            (1920, 1080),
            30,
        );
        let filter = args
            .windows(2)
            .find_map(|pair| (pair[0] == "-vf").then_some(pair[1].as_str()))
            .expect("video filter");

        assert!(!args.iter().any(|arg| arg == "-framerate"));
        assert!(filter.contains("select='isnan(prev_selected_t)"));
        assert!(filter.contains("gte(t-prev_selected_t+0.000001\\,1/30)"));
        assert!(!filter.starts_with("fps="));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-fps_mode", "passthrough"])
        );
        assert_eq!(selected_frame_count(60, 30), 30);
        assert_eq!(selected_frame_count(15, 30), 15);

        let just_below_boundary = (1.0 / 30.0) - (WINDOWS_CAMERA_RATE_CAP_EPSILON_SECONDS / 2.0);
        assert!(
            just_below_boundary + WINDOWS_CAMERA_RATE_CAP_EPSILON_SECONDS >= 1.0 / 30.0,
            "the epsilon must retain a frame whose timestamp rounds just below the boundary"
        );
    }

    #[test]
    fn rejects_unsupported_camera_source_ids() {
        assert!(selected_camera_source("camera:avfoundation:0").is_none());
        assert!(selected_camera_source("camera:windows-dshow:not-hex").is_none());
        // Plan 214 A5: a saved id naming Videorc Camera resolves to nothing.
        assert!(
            selected_camera_source(&crate::camera_capture::native_camera_device_id(
                crate::virtual_camera::VIRTUAL_CAMERA_MACOS_DEVICE_UUID
            ))
            .is_none()
        );
        assert!(
            selected_camera_source(&crate::camera_capture::windows_dshow_camera_device_id(
                "Videorc Camera Windows Virtual Camera"
            ))
            .is_none()
        );
        assert!(
            selected_camera_source(&crate::linux_v4l2_camera::linux_v4l2_camera_id(
                "/dev/video42"
            ))
            .is_none()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn zero_copy_camera_capture_prefers_bgra_when_available() {
        use objc2_core_video::{kCVPixelFormatType_32BGRA, kCVPixelFormatType_422YpCbCr8};

        let selected = super::macos::select_preferred_capture_pixel_format(
            &[kCVPixelFormatType_422YpCbCr8, kCVPixelFormatType_32BGRA],
            true,
        );

        assert_eq!(selected, kCVPixelFormatType_32BGRA);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn non_zero_copy_camera_capture_keeps_yuv_preference() {
        use objc2_core_video::{kCVPixelFormatType_32BGRA, kCVPixelFormatType_422YpCbCr8};

        let selected = super::macos::select_preferred_capture_pixel_format(
            &[kCVPixelFormatType_422YpCbCr8, kCVPixelFormatType_32BGRA],
            false,
        );

        assert_eq!(selected, kCVPixelFormatType_422YpCbCr8);
    }

    #[test]
    fn camera_only_capture_target_keeps_output_resolution() {
        let layout = test_layout(false);
        let video = test_video();

        assert_eq!(
            camera_capture_target_dimensions(&layout, &video),
            (video.width, video.height)
        );
    }

    #[test]
    fn side_by_side_capture_target_keeps_output_resolution() {
        let mut layout = test_layout(false);
        layout.layout_preset = LayoutPreset::SideBySide;
        let video = test_video();

        assert_eq!(
            camera_capture_target_dimensions(&layout, &video),
            (video.width, video.height)
        );
    }

    #[test]
    fn screen_camera_capture_target_keeps_output_resolution() {
        // Capture geometry is layout-invariant: the inset preset captures the
        // SAME full canvas as every other preset, so a camera-only <->
        // screen+camera switch can never invalidate a running camera session
        // (owner-reported restarts with renegotiation garbage through 0.9.64).
        let mut layout = test_layout(false);
        layout.layout_preset = LayoutPreset::ScreenCamera;
        layout.camera_size = CameraSize::Medium;
        layout.camera_shape = CameraShape::Rectangle;
        let video = test_video();

        assert_eq!(
            camera_capture_target_dimensions(&layout, &video),
            (video.width, video.height)
        );
    }

    #[test]
    fn windows_camera_box_is_the_canvas_for_every_preset() {
        // Issue #1066: a preset switch never restarts the camera (the restart
        // key is layout-invariant), so the box a Windows camera pipes into
        // must not depend on the preset or the inset either. An inset-sized
        // box left a camera started under Screen + Camera at ~540x304 after
        // a switch to camera-only, stretched to the canvas.
        let config_for = |layout: LayoutSettings| NativeCameraPreviewConfig {
            camera_id: "camera:windows-dshow:5553422043616d657261".to_string(),
            unique_id: "USB Camera".to_string(),
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            layout,
            bandwidth: Default::default(),
            studio_effects: Default::default(),
        };
        let camera_only = test_layout(false);
        let mut inset = test_layout(false);
        inset.layout_preset = LayoutPreset::ScreenCamera;
        inset.camera_size = CameraSize::Small;
        inset.camera_shape = CameraShape::Circle;
        let mut custom = inset.clone();
        custom.camera_transform_mode = CameraTransformMode::Custom;
        custom.camera_transform = Some(crate::protocol::CameraTransform {
            x: 0.7,
            y: 0.7,
            width: 0.2,
            height: 0.2,
        });
        let mut vertical = inset.clone();
        vertical.layout_preset = LayoutPreset::VerticalScreenCamera;

        let canvas = (test_video().width, test_video().height);
        for layout in [camera_only, inset, custom, vertical] {
            let config = config_for(layout);
            assert_eq!(windows_camera_preview_output_dimensions(&config), canvas);
            assert_eq!(
                windows_camera_preview_output_dimensions(&config),
                camera_capture_target_dimensions(&config.layout, &config.video)
            );
        }

        // A 720p mode under the inset pipes its own 1280x720, not the inset.
        let mode = DshowVideoMode {
            format: DshowModeFormat::Mjpeg,
            width: 1280,
            height: 720,
            min_fps: 5.0,
            max_fps: 30.0,
            color_tagged: false,
            packets_refused: false,
        };
        assert_eq!(
            windows_camera_attempt_output_dimensions(
                &WindowsCameraCaptureAttempt::Mode {
                    mode,
                    fps: 30.0,
                    best_listed: true,
                },
                canvas,
                None,
            ),
            (1280, 720)
        );
    }

    #[test]
    fn camera_overlay_publish_dimensions_preserve_source_aspect() {
        assert_eq!(
            fit_camera_source_in_target_box(1920, 1080, 1280, 720),
            (1280, 720)
        );
        assert_eq!(
            fit_camera_source_in_target_box(1920, 1080, 1000, 720),
            (1000, 563)
        );
    }

    #[test]
    fn camera_overlay_publish_dimensions_do_not_upscale_source() {
        assert_eq!(
            fit_camera_source_in_target_box(640, 480, 1280, 720),
            (640, 480)
        );
    }

    #[test]
    fn camera_capture_timing_window_reset_drops_warmup_gaps() {
        let mut timings = CameraCaptureTimingWindow::default();
        let now = Instant::now();

        timings.record_callback_at(now);
        timings.record_callback_at(now + Duration::from_millis(180));
        timings.record_sample_pts(Some(0.0));
        timings.record_sample_pts(Some(0.180));
        assert_eq!(timings.snapshot().sample_pts_gap_p95_ms, Some(180.0));

        timings.reset();
        let reset_snapshot = timings.snapshot();
        assert_eq!(reset_snapshot.capture_gap_p95_ms, None);
        assert_eq!(reset_snapshot.sample_pts_gap_p95_ms, None);

        timings.record_callback_at(now + Duration::from_millis(220));
        timings.record_callback_at(now + Duration::from_millis(253));
        timings.record_sample_pts(Some(0.220));
        timings.record_sample_pts(Some(0.253));

        assert_eq!(timings.snapshot().capture_gap_p95_ms, Some(33.0));
        assert_eq!(timings.snapshot().sample_pts_gap_p95_ms, Some(33.0));
    }

    #[tokio::test]
    async fn camera_registry_preview_consumer_releases_on_stop() {
        let state = test_state();
        let source_key = SourceKey::camera("camera:avfoundation-native:test");
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(source_key.clone());
        }

        let lease = PreviewCameraStartLease::new(
            &state.cameras.main(),
            test_camera_start_key(source_key.clone(), &test_layout(false), &test_video()),
            1,
        );
        acquire_preview_camera_source(
            &state,
            &lease,
            source_key.clone(),
            SourceLifecycleStatus::Live,
        )
        .await;
        let keep_alive = release_current_preview_camera_source(&state).await;
        let snapshot = state.source_registry.lock().await.snapshot();
        let entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.key == source_key)
            .expect("camera source entry");

        assert!(!keep_alive);
        assert!(entry.consumers.is_empty());
        assert_eq!(entry.status, SourceLifecycleStatus::Stopped);
    }

    #[tokio::test]
    async fn camera_start_cannot_install_after_screen_only_retirement() {
        let state = test_state();
        let video = test_video();
        let layout = test_layout(false);
        let source_key = SourceKey::camera("camera:avfoundation-native:test");
        let start_key = PreviewCameraStartKey {
            source_key: source_key.clone(),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            capture_target: camera_capture_target_dimensions(&layout, &video),
        };
        let starting = PreviewCameraStatus {
            state: PreviewCameraState::Starting,
            camera_id: Some(source_key.id.clone()),
            device_unique_id: Some("test".to_string()),
            target_fps: video.fps,
            width: None,
            height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            selected_format_width: None,
            selected_format_height: None,
            selected_format_min_fps: None,
            selected_format_max_fps: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Starting native camera preview.".to_string()),
            no_video: None,
            system_effect: None,
            camera_background: None,
        };

        let lease = match begin_camera_start(&state, start_key, &layout, starting, None).await {
            PreviewCameraStartRegistration::Started { lease } => lease,
            PreviewCameraStartRegistration::JoinExisting { .. } => {
                panic!("first start must own a lease")
            }
            PreviewCameraStartRegistration::Reused(_) => panic!("first start cannot reuse"),
            PreviewCameraStartRegistration::RejectedSuperseded(_)
            | PreviewCameraStartRegistration::RejectedShutdown(_) => {
                panic!("test process is not shutting down")
            }
        };

        // Screen-only retires camera capture while the old native startup thread
        // is still discovering/starting its device.
        let stopped = stop_preview_camera(&state).await;
        assert_eq!(stopped.state, PreviewCameraState::DeviceMissing);
        #[cfg(target_os = "linux")]
        assert_eq!(crate::linux_memory::requests(&state), 1, "closed camera");
        let stale_start_claimed = {
            let mut slot = state.cameras.lock_main().await;
            claim_camera_start(&mut slot, &lease)
        };

        assert!(!stale_start_claimed);
        assert_eq!(
            preview_camera_status(&state).await.state,
            PreviewCameraState::DeviceMissing
        );
    }

    #[tokio::test]
    async fn layout_only_reuse_updates_camera_layout_without_new_run() {
        let state = test_state();
        let source_key = SourceKey::camera("camera:avfoundation-native:test");
        let (stop_tx, _stop_rx) = std_mpsc::channel();
        let video = test_video();
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(source_key.clone());
            slot.run_id = Some("run-1".to_string());
            slot.status = PreviewCameraStatus {
                state: PreviewCameraState::Live,
                camera_id: Some(source_key.id.clone()),
                device_unique_id: Some("test".to_string()),
                target_fps: video.fps,
                width: Some(video.width),
                height: Some(video.height),
                requested_width: Some(video.width),
                requested_height: Some(video.height),
                actual_width: Some(video.width),
                actual_height: Some(video.height),
                selected_format_width: Some(video.width),
                selected_format_height: Some(video.height),
                selected_format_min_fps: Some(1.0),
                selected_format_max_fps: Some(f64::from(video.fps)),
                source_fps: Some(f64::from(video.fps)),
                frame_age_ms: Some(5),
                frames_captured: 42,
                dropped_frames: 0,
                sequence: Some(42),
                updated_at: Utc::now().to_rfc3339(),
                message: Some("Live".to_string()),
                no_video: None,
                system_effect: None,
                camera_background: None,
            };
            slot.start_generation = 1;
            *slot.active_generation = Some(1);
            *slot.active = Some(NativeCameraPreviewThread {
                stop_tx,
                join_handle: None,
                shared: Arc::new(StdMutex::new(PreviewCameraShared::default())),
                camera_id: source_key.id.clone(),
                device_unique_id: "test".to_string(),
                ffmpeg_path: "ffmpeg".to_string(),
                layout: test_layout(false),
                video: video.clone(),
                effective_fps: video.fps,
                configured_output: (video.width, video.height),
                capture_target: camera_capture_target_dimensions(&test_layout(false), &video),
            });
        }

        assert!(
            reuse_current_camera_source(
                &state,
                &source_key,
                "/custom/ffmpeg",
                &test_layout(true),
                &video,
                video.fps
            )
            .await
            .is_none()
        );

        let status = reuse_current_camera_source(
            &state,
            &source_key,
            "ffmpeg",
            &test_layout(true),
            &video,
            video.fps,
        )
        .await
        .expect("camera source should be reused");
        let slot = state.cameras.lock_main().await;

        assert_eq!(status.sequence, Some(42));
        assert_eq!(slot.run_id.as_deref(), Some("run-1"));
        assert!(
            slot.active
                .as_ref()
                .expect("active camera")
                .layout
                .camera_mirror
        );
        assert_eq!(
            status.message.as_deref(),
            Some("Native camera preview source reused.")
        );
    }
    #[tokio::test]
    async fn reuse_refuses_a_session_with_stale_capture_geometry() {
        // Capture geometry is layout-invariant, so only a genuine output
        // canvas change (video preset/orientation) can make it stale. A
        // session capturing the old canvas keeps delivering frames sized for
        // it, so reuse must force a restart instead of adopting them.
        let state = test_state();
        let video = test_video();
        let mut larger_canvas = test_video();
        larger_canvas.preset = VideoPreset::Tutorial1440p30;
        larger_canvas.width = 2560;
        larger_canvas.height = 1440;
        let source_key = SourceKey::camera("camera:avfoundation-native:test");
        let full_canvas_layout = test_layout(false);
        let inset_layout = {
            let mut layout = test_layout(false);
            layout.layout_preset = LayoutPreset::ScreenCamera;
            layout
        };
        assert_eq!(
            camera_capture_target_dimensions(&full_canvas_layout, &video),
            camera_capture_target_dimensions(&inset_layout, &video),
            "presets must share ONE capture box — a preset switch never restarts the camera"
        );
        assert_ne!(
            camera_capture_target_dimensions(&full_canvas_layout, &video),
            camera_capture_target_dimensions(&full_canvas_layout, &larger_canvas),
            "an output canvas change must derive a different capture box for this test"
        );
        let (stop_tx, _stop_rx) = std_mpsc::channel();
        {
            let mut slot = state.cameras.lock_main().await;
            *slot.source_key = Some(source_key.clone());
            slot.status.state = PreviewCameraState::Live;
            slot.status.target_fps = video.fps;
            slot.start_generation = 1;
            *slot.active_generation = Some(1);
            *slot.active = Some(NativeCameraPreviewThread {
                stop_tx,
                join_handle: None,
                shared: Arc::new(StdMutex::new(PreviewCameraShared::default())),
                camera_id: source_key.id.clone(),
                device_unique_id: "test".to_string(),
                ffmpeg_path: "ffmpeg".to_string(),
                layout: inset_layout.clone(),
                video: video.clone(),
                effective_fps: video.fps,
                configured_output: (video.width, video.height),
                capture_target: camera_capture_target_dimensions(&inset_layout, &video),
            });
        }

        assert!(
            reuse_current_camera_source(
                &state,
                &source_key,
                "ffmpeg",
                &full_canvas_layout,
                &larger_canvas,
                larger_canvas.fps
            )
            .await
            .is_none(),
            "a capture-geometry mismatch must not be reused"
        );
        assert!(
            camera_capture_geometry_is_stale(&state, &full_canvas_layout, &larger_canvas).await,
            "the staleness probe must agree with reuse"
        );
        assert!(
            !camera_capture_geometry_is_stale(&state, &full_canvas_layout, &video).await,
            "the same canvas must not report stale — regardless of preset"
        );
        assert!(
            !camera_capture_geometry_is_stale(&state, &inset_layout, &video).await,
            "a preset switch alone must NEVER report stale"
        );
    }

    #[tokio::test]
    async fn frameless_live_slot_past_grace_is_a_zombie() {
        // The Cam Link failure shape: Live acked, zero frames ever, grace long
        // gone. The next same-key start must tear down and truly restart.
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Live;
            slot.status.camera_id = Some("camera:test".to_string());
            slot.status.frames_captured = 0;
            slot.status.sequence = None;
            *slot.source_key = Some(SourceKey::camera("camera:test".to_string()));
            slot.live_acked_at =
                Some(Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_millis(1));
        }
        assert!(camera_live_session_is_frameless_zombie(&state).await);
    }

    #[tokio::test]
    async fn frameless_live_slot_past_grace_reports_no_video() {
        // Plan 216 D2: the streamer's bundle shape. Live, zero callbacks,
        // nothing in the frame store, the grace gone: the status says so.
        let state = test_state();
        let mut slot = state.cameras.lock_main().await;
        slot.status.state = PreviewCameraState::Live;
        slot.status.frames_captured = 0;
        slot.status.sequence = None;
        slot.live_acked_at =
            Some(Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_millis(1));
        refresh_camera_no_video(&mut slot);
        assert_eq!(slot.status.no_video, Some(true));
        let json = serde_json::to_value(&slot.status).unwrap();
        assert_eq!(json["noVideo"], serde_json::json!(true));

        // The first frame clears it on the next tick.
        slot.status.frames_captured = 1;
        refresh_camera_no_video(&mut slot);
        assert_eq!(slot.status.no_video, None);
        let json = serde_json::to_value(&slot.status).unwrap();
        assert!(json.get("noVideo").is_none());
    }

    #[tokio::test]
    async fn frameless_live_slot_within_grace_reports_video_pending() {
        // Starting up is not "no video": macOS acks Live before any frame.
        let state = test_state();
        let mut slot = state.cameras.lock_main().await;
        slot.status.state = PreviewCameraState::Live;
        slot.status.no_video = Some(true);
        slot.live_acked_at = Some(Instant::now());
        refresh_camera_no_video(&mut slot);
        assert_eq!(slot.status.no_video, None);
    }

    #[tokio::test]
    async fn frameless_recovery_eligibility_is_live_generation_exact() {
        let state = test_state();
        let layout = crate::protocol::default_layout_settings();
        let video = test_video();
        test_install_live_camera_for_layout(&state, "camera:test", &layout, &video).await;
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.frames_captured = 0;
            slot.status.sequence = None;
            slot.status.actual_width = None;
            slot.status.actual_height = None;
            slot.live_acked_at = Some(Instant::now());
            slot.active.as_mut().unwrap().shared =
                Arc::new(StdMutex::new(PreviewCameraShared::default()));
        }
        let snapshot = preview_camera_restart_snapshot(&state)
            .await
            .expect("stable frameless Live generation");
        assert!(
            !preview_camera_restart_snapshot_is_frameless_zombie(&state, &snapshot).await,
            "the exact Live generation remains protected during first-frame warm-up"
        );

        {
            let mut slot = state.cameras.lock_main().await;
            slot.live_acked_at =
                Some(Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_millis(1));
        }
        assert!(
            preview_camera_restart_snapshot_is_frameless_zombie(&state, &snapshot).await,
            "the exact generation becomes recovery-eligible after the shared grace"
        );

        let mut stale = snapshot;
        stale.generation = stale.generation.wrapping_add(1);
        assert!(
            !preview_camera_restart_snapshot_is_frameless_zombie(&state, &stale).await,
            "a retired/source-switch generation cannot authorize recovery"
        );
    }

    #[tokio::test]
    async fn forced_recovery_registers_source_transition_before_native_completion() {
        let state = test_state();
        let layout = test_layout(false);
        let video = test_video();
        install_restartable_camera(&state, 41, &layout, &video).await;
        let expected = preview_camera_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 303;
        state.set_capture_recovery_admission_epoch(recovery_epoch);

        let transition_gate = Arc::clone(&state.cameras.lock_main().await.transition_gate);
        let held_native_transition = transition_gate.lock_owned().await;
        let prior_sequence = state.source_transition_fence.accepted_sequence();
        let attempt = admit_force_restart_preview_camera(&state, &expected, recovery_epoch)
            .await
            .expect("exact recovery admission");

        assert_eq!(
            state.source_transition_fence.accepted_sequence(),
            prior_sequence + 1,
            "admission must publish transition ownership before returning"
        );
        let transition = state.source_transition_fence.observe();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), transition.wait())
                .await
                .is_err(),
            "native completion is still blocked behind the physical transition gate"
        );

        state.request_process_shutdown();
        drop(held_native_transition);
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            complete_force_restart_preview_camera(attempt),
        )
        .await
        .expect("shutdown-latched recovery supervisor must retire");
        tokio::time::timeout(Duration::from_secs(1), transition.wait())
            .await
            .expect("source-transition guard must release after retirement");
    }

    #[tokio::test]
    async fn frameless_live_slot_within_grace_is_not_a_zombie() {
        // A camera that acked Live a moment ago is still warming up; the
        // readiness wait owns that window, not a forced restart.
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Live;
            slot.status.frames_captured = 0;
            slot.status.sequence = None;
            slot.live_acked_at = Some(Instant::now());
        }
        assert!(!camera_live_session_is_frameless_zombie(&state).await);
    }

    #[tokio::test]
    async fn frameless_live_slot_inside_the_warm_start_budget_is_not_a_zombie() {
        // The 0.9.51 Cam Link retry storm: a slow external device 10s into its
        // warm-up (past the old 4s grace) was torn down by every retry, so its
        // first frame could never arrive. A retry must JOIN this warm-up.
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Live;
            slot.status.camera_id = Some("camera:test".to_string());
            slot.status.frames_captured = 0;
            slot.status.sequence = None;
            *slot.source_key = Some(SourceKey::camera("camera:test".to_string()));
            slot.live_acked_at = Some(Instant::now() - Duration::from_secs(10));
        }
        assert!(!camera_live_session_is_frameless_zombie(&state).await);
    }

    #[tokio::test]
    async fn live_slot_with_frame_evidence_is_never_a_zombie() {
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Live;
            slot.status.frames_captured = 42;
            slot.live_acked_at =
                Some(Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_secs(60));
        }
        assert!(!camera_live_session_is_frameless_zombie(&state).await);
    }

    #[tokio::test]
    async fn non_live_slot_is_not_a_zombie() {
        // Starting/Failed/DeviceMissing states have their own handling; the
        // zombie teardown must never fire for them.
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Starting;
            slot.live_acked_at =
                Some(Instant::now() - CAMERA_FIRST_FRAME_REUSE_GRACE - Duration::from_secs(60));
        }
        assert!(!camera_live_session_is_frameless_zombie(&state).await);
    }

    #[tokio::test]
    async fn frameless_live_slot_with_no_ack_timestamp_is_a_zombie() {
        // A Live status with no recorded ack time (state restored oddly, or a
        // pre-fix session) has no claim to the warmup grace.
        let state = test_state();
        {
            let mut slot = state.cameras.lock_main().await;
            slot.status.state = PreviewCameraState::Live;
            slot.status.frames_captured = 0;
            slot.live_acked_at = None;
        }
        assert!(camera_live_session_is_frameless_zombie(&state).await);
    }

    /// Plan 258 S5: the Studio's "What viewers see" picture reads the
    /// camera store, and on macOS a zero-copy frame has no CPU bytes, so
    /// the BMP transport reads the retained pixel buffer instead.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_zero_copy_camera_frame_reads_its_pixels_from_the_buffer() {
        use crate::frame_store::RetainedPixelBuffer;
        use objc2_core_video::{
            CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress,
            CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        };
        let (width, height) = (8usize, 4usize);
        let Some(pixel_buffer) =
            crate::metal_compositor::make_test_iosurface_bgra_pixel_buffer(width, height)
        else {
            eprintln!("skipped: no local IOSurface allocation");
            return;
        };
        unsafe {
            assert_eq!(
                CVPixelBufferLockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags(0)),
                0
            );
            let base = CVPixelBufferGetBaseAddress(&pixel_buffer).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRow(&pixel_buffer);
            for y in 0..height {
                for x in 0..width {
                    let pixel = base.add(y * stride + x * 4);
                    std::ptr::copy_nonoverlapping([10u8, 20, 30, 255].as_ptr(), pixel, 4);
                }
            }
            CVPixelBufferUnlockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags(0));
        }
        let mut store = FrameStore::<PreviewCameraPixelFormat>::new(1);
        let frame = store.publish_with_source_handles(
            1,
            width as u32,
            height as u32,
            PreviewCameraPixelFormat::Bgra8,
            Instant::now(),
            Vec::new(),
            None,
            Some(RetainedPixelBuffer::new(pixel_buffer)),
        );
        assert!(frame.bytes.is_empty());
        let bytes = camera_frame_surface_bgra(&frame).expect("the buffer's pixels");
        assert_eq!(bytes.len(), width * height * 4);
        assert!(
            bytes
                .chunks_exact(4)
                .all(|pixel| pixel == [10, 20, 30, 255])
        );
    }

    #[test]
    fn resolve_camera_captured_at_backs_out_host_pts_lag() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        let (captured_at, lag) =
            resolve_camera_captured_at(callback_at, Some(1000.024), Some(1000.000), None);
        let lag = lag.expect("valid host PTS lag");
        assert!(lag >= Duration::from_millis(23) && lag <= Duration::from_millis(25));
        assert_eq!(callback_at.duration_since(captured_at), lag);
    }

    #[test]
    fn resolve_camera_captured_at_clamps_extreme_host_spike_to_cap() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        let (captured_at, lag) =
            resolve_camera_captured_at(callback_at, Some(500.420), Some(500.000), None);
        assert_eq!(lag, Some(MAX_CAMERA_HOST_PTS_LAG));
        assert_eq!(
            callback_at.duration_since(captured_at),
            MAX_CAMERA_HOST_PTS_LAG
        );
    }

    #[test]
    fn resolve_camera_captured_at_rejects_non_host_clock_domains_and_invalid_values() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        for (host_now, host_pts) in [
            (None, Some(100.0)),
            (Some(100.0), None),
            (Some(f64::NAN), Some(100.0)),
            (Some(100.0), Some(f64::INFINITY)),
            // 0-based virtual camera PTS against host uptime: must not inject fake 250 ms lag.
            (Some(432_000.0), Some(0.033)),
            // Large negative skew outside host domain.
            (Some(100.0), Some(110.0)),
        ] {
            let (captured_at, lag) =
                resolve_camera_captured_at(callback_at, host_now, host_pts, None);
            assert_eq!(lag, None, "host_now={host_now:?} host_pts={host_pts:?}");
            assert_eq!(captured_at, callback_at);
        }
    }

    #[test]
    fn resolve_camera_captured_at_clamps_small_negative_skew_to_zero() {
        let base = Instant::now();
        let callback_at = base + Duration::from_secs(1);
        let (captured_at, lag) =
            resolve_camera_captured_at(callback_at, Some(100.000), Some(100.005), None);
        assert_eq!(lag, Some(Duration::ZERO));
        assert_eq!(captured_at, callback_at);
    }

    #[test]
    fn resolve_camera_captured_at_preserves_monotonicity() {
        let base = Instant::now();
        let cb1 = base + Duration::from_secs(1);
        let (cap1, _) = resolve_camera_captured_at(cb1, Some(100.010), Some(100.000), None);
        // Frame 2 arrives 33 ms later but reports a 60 ms lag (candidate would be 17 ms earlier than cap1).
        let cb2 = cb1 + Duration::from_millis(33);
        let (cap2, lag2) =
            resolve_camera_captured_at(cb2, Some(100.060), Some(100.000), Some(cap1));
        assert!(lag2.is_some());
        assert_eq!(cap2, cap1);
        assert!(cap2 >= cap1);
    }

    /// The compositor keeps a camera verified under contention only while
    /// this epoch holds, so every identity write must move it and no read or
    /// unrelated field write may.
    #[test]
    fn publication_epoch_moves_on_identity_writes_only() {
        let mut slot = initial_preview_camera_state();
        let start = slot.publication_epoch.current();
        let _ = slot.source_key.as_ref();
        let _ = slot.active.is_some();
        let _ = *slot.active_generation;
        slot.status.message = Some("status writes are not identity".to_string());
        slot.start_generation += 1;
        assert_eq!(slot.publication_epoch.current(), start);

        *slot.active_generation = Some(3);
        let after_generation = slot.publication_epoch.current();
        assert!(after_generation > start);
        *slot.source_key = Some(SourceKey::camera("camera:avfoundation:epoch"));
        let after_key = slot.publication_epoch.current();
        assert!(after_key > after_generation);
        let _ = slot.active.take();
        assert!(slot.publication_epoch.current() > after_key);
    }

    #[test]
    fn windows_inventory_resolution_keeps_mid_show_legacy_owner_and_refuses_unknown_twins() {
        let moniker_1 = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&2800b706&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let moniker_2 = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&3a11c902&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let moniker_other_port = r"@device_pnp_\\?\usb#vid_046d&pid_0892&mi_00#6&9999aaaa&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        let both_inventory = format!(
            "[dshow @ 0x1] \"USB Camera\" (video)\n\
             [dshow @ 0x1]   Alternative name \"{moniker_1}\"\n\
             [dshow @ 0x1] \"USB Camera\" (video)\n\
             [dshow @ 0x1]   Alternative name \"{moniker_2}\"\n"
        );
        let only_twin_2_inventory = format!(
            "[dshow @ 0x1] \"USB Camera\" (video)\n\
             [dshow @ 0x1]   Alternative name \"{moniker_2}\"\n"
        );
        let unknown_port_inventory = format!(
            "[dshow @ 0x1] \"USB Camera\" (video)\n\
             [dshow @ 0x1]   Alternative name \"{moniker_other_port}\"\n"
        );
        let legacy_id = crate::camera_capture::windows_dshow_camera_device_id("USB Camera");
        let owner_hash = crate::camera_capture::windows_pnp_instance_hash(
            &crate::camera_capture::windows_pnp_device_instance_path(moniker_1).unwrap(),
        );
        let twin_2_hash = crate::camera_capture::windows_pnp_instance_hash(
            &crate::camera_capture::windows_pnp_device_instance_path(moniker_2).unwrap(),
        );
        let owner_ctx = crate::camera_capture::WindowsLegacyOwnerContext {
            owner_hash: Some(owner_hash),
            known_other_twin_hashes: vec![twin_2_hash],
        };

        // 0. Fresh launch with both twins (no owner): refuses instead of guessing.
        let refused = resolve_windows_camera_in_inventory_with_owner(
            &both_inventory,
            &legacy_id,
            "USB Camera",
            &crate::camera_capture::WindowsLegacyOwnerContext::default(),
        )
        .expect_err("ambiguous legacy id must be refused when no camera owned it alone");
        assert!(refused.contains("USB Camera"), "{refused}");

        // 1. Mid-show twin plug (both present, owner known): resolves owner first.
        let resolved = resolve_windows_camera_in_inventory_with_owner(
            &both_inventory,
            &legacy_id,
            "USB Camera",
            &owner_ctx,
        )
        .expect("camera that owned the legacy id alone earlier in this run must still resolve");
        assert_eq!(resolved, moniker_1);

        // 2. Owner unplugged while known twin 2 remains alone: REFUSES (never
        // silently opens twin 2 even though the name is now unique).
        let refused_twin = resolve_windows_camera_in_inventory_with_owner(
            &only_twin_2_inventory,
            &legacy_id,
            "USB Camera",
            &owner_ctx,
        )
        .expect_err("known twin must never be opened when the legacy owner is unplugged");
        assert!(
            refused_twin.contains("plug it back into the port it used")
                || refused_twin.contains("Plug it back into the port it used"),
            "{refused_twin}"
        );

        // 3. Owner unplugged and an UNKNOWN instance appears alone (e.g. same
        // camera replugged into another USB port): name lookup is allowed.
        let replugged = resolve_windows_camera_in_inventory_with_owner(
            &unknown_port_inventory,
            &legacy_id,
            "USB Camera",
            &owner_ctx,
        )
        .expect("unknown instance of the same camera in another port should open");
        assert_eq!(replugged, moniker_other_port);
    }

    #[test]
    fn adaptive_ladders_start_with_normal_first_try_step_down_on_refusal_and_keep_normal_fallbacks_on_other_errors()
     {
        use crate::camera_topology::{
            BucketPeer, CameraBusTopology, CameraModeSpec, CameraPixelFormat, CameraPlanRequest,
            PlannedCameraMode, UsbSide, plan_camera_modes, set_test_mjpeg_rate_scales,
        };
        struct ResetScales;
        impl Drop for ResetScales {
            fn drop(&mut self) {
                set_test_mjpeg_rate_scales(Vec::new());
            }
        }
        let _reset = ResetScales;

        let shared_usb2 = CameraBusTopology::Usb {
            controller_id: "xhci-14".into(),
            side: UsbSide::Usb2,
            link_speed_mbps: Some(480),
            port_path: Some("1-2".into()),
            root_hub: Some("usb1".into()),
        };

        // Windows: H.264 excluded, duplicate-size 30 fps preferred over 5 fps,
        // first try is ALWAYS identical to normal `windows_camera_capture_attempts`
        // across 0.25x..4x provisional rate scales.
        let advertised = DshowAdvertisedVideoModes {
            modes: vec![
                test_dshow_mode(
                    DshowModeFormat::OtherCodec("h264".to_string()),
                    1280,
                    720,
                    30.0,
                    30.0,
                ),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1920, 1080, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1600, 896, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 5.0, 5.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 1280, 720, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 800, 448, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 640, 480, 5.0, 30.0),
                test_dshow_mode(DshowModeFormat::Mjpeg, 640, 360, 5.0, 30.0),
                test_dshow_mode(yuy2(), 640, 360, 5.0, 30.0),
            ],
        };
        assert_eq!(
            dshow_mode_to_spec(&advertised.modes[1], 30),
            CameraModeSpec {
                width: 1920,
                height: 1080,
                fps: 30,
                format: CameraPixelFormat::Mjpeg,
            }
        );
        let available_specs: Vec<CameraModeSpec> = advertised
            .modes
            .iter()
            .filter(|m| !matches!(m.format, DshowModeFormat::OtherCodec(_)))
            .map(|m| dshow_mode_to_spec(m, 30))
            .collect();
        let baseline_first = windows_camera_capture_attempts(1920, 1080, 30, Some(&advertised))
            .into_iter()
            .next()
            .unwrap();

        for factor in [0.25, 0.5, 1.0, 2.0, 4.0] {
            set_test_mjpeg_rate_scales(vec![(u64::MAX, factor)]);
            let plan = plan_camera_modes(&CameraPlanRequest {
                camera_id: "win-cam-2".into(),
                topology: shared_usb2.clone(),
                canvas: (1920, 1080),
                scene_box: None,
                crop_fraction: 1.0,
                target_fps: 30,
                available_modes: available_specs.clone(),
                bucket_peers: vec![BucketPeer {
                    camera_id: "win-cam-1".into(),
                    reserved_mbps: Some(250.0 * factor),
                    full_mode_mbps: 110.0,
                }],
            });
            assert!(matches!(plan, PlannedCameraMode::Planned { .. }));

            // (a) Bus refusal ("Could not run graph") -> starts at normal first
            // try, steps down through 720p30 (picking 30 fps over 5 fps), and
            // ALWAYS tries the smallest useful compressed size (640x360).
            let mut refusal_ladder =
                WindowsAttemptLadder::new(1920, 1080, 30, Some(&advertised), &plan);
            let mut refusal_tried = Vec::new();
            while let Some((attempt, _)) = refusal_ladder.next_attempt() {
                refusal_tried.push(attempt);
                refusal_ladder.on_failure(true);
            }
            assert_eq!(refusal_tried[0], baseline_first);
            assert_eq!(refusal_tried.len(), 3, "{refusal_tried:?}");
            match &refusal_tried[1] {
                WindowsCameraCaptureAttempt::Mode { mode, fps, .. } => {
                    assert_eq!((mode.width, mode.height), (1280, 720));
                    assert_eq!(mode.format, DshowModeFormat::Mjpeg);
                    assert!(*fps >= 29.5, "should pick 30 fps over 5 fps, got {fps}");
                }
                other => panic!("expected 720p Mode step-down, got {other:?}"),
            }
            match &refusal_tried[2] {
                WindowsCameraCaptureAttempt::Mode { mode, .. } => {
                    assert_eq!((mode.width, mode.height), (640, 360));
                    assert_eq!(mode.format, DshowModeFormat::Mjpeg);
                }
                other => panic!("expected 640x360 Mode step-down, got {other:?}"),
            }

            // (b) Non-refusal failure -> reaches today's normal ExactRate and
            // NegotiatedDefault tries instead of stopping after planned rungs.
            let mut normal_ladder =
                WindowsAttemptLadder::new(1920, 1080, 30, Some(&advertised), &plan);
            let mut normal_tried = Vec::new();
            while let Some((attempt, _)) = normal_ladder.next_attempt() {
                normal_tried.push(attempt);
                normal_ladder.on_failure(false);
            }
            assert_eq!(normal_tried[0], baseline_first);
            assert!(
                normal_tried
                    .iter()
                    .any(|a| matches!(a, WindowsCameraCaptureAttempt::ExactRate { .. })),
                "non-refusal failure must reach ExactRate: {normal_tried:?}"
            );
            assert!(
                normal_tried
                    .iter()
                    .any(|a| matches!(a, WindowsCameraCaptureAttempt::NegotiatedDefault)),
                "non-refusal failure must reach NegotiatedDefault: {normal_tried:?}"
            );
        }

        // Linux: same 3 invariants inside a single LINUX_CAMERA_START_BUDGET.
        #[cfg(target_os = "linux")]
        {
            use crate::linux_v4l2_camera::{V4l2CaptureRequest, V4l2Mode, fourcc};
            let v4l2_modes = vec![
                V4l2Mode {
                    fourcc: fourcc(b"MJPG"),
                    width: 1920,
                    height: 1080,
                    min_fps: 30.0,
                    max_fps: 30.0,
                },
                V4l2Mode {
                    fourcc: fourcc(b"MJPG"),
                    width: 1600,
                    height: 896,
                    min_fps: 30.0,
                    max_fps: 30.0,
                },
                V4l2Mode {
                    fourcc: fourcc(b"MJPG"),
                    width: 1280,
                    height: 720,
                    min_fps: 30.0,
                    max_fps: 30.0,
                },
                V4l2Mode {
                    fourcc: fourcc(b"MJPG"),
                    width: 800,
                    height: 448,
                    min_fps: 30.0,
                    max_fps: 30.0,
                },
                V4l2Mode {
                    fourcc: fourcc(b"MJPG"),
                    width: 640,
                    height: 360,
                    min_fps: 30.0,
                    max_fps: 30.0,
                },
            ];
            let v4l2_specs: Vec<CameraModeSpec> = v4l2_modes
                .iter()
                .map(|m| linux::v4l2_mode_to_spec(m, 30))
                .collect();
            let linux_normal = linux::linux_camera_attempts((1920, 1080), 30, Some(&v4l2_modes));
            for factor in [0.25, 0.5, 1.0, 2.0, 4.0] {
                set_test_mjpeg_rate_scales(vec![(u64::MAX, factor)]);
                let plan = plan_camera_modes(&CameraPlanRequest {
                    camera_id: "lin-cam-2".into(),
                    topology: shared_usb2.clone(),
                    canvas: (1920, 1080),
                    scene_box: None,
                    crop_fraction: 1.0,
                    target_fps: 30,
                    available_modes: v4l2_specs.clone(),
                    bucket_peers: vec![BucketPeer {
                        camera_id: "lin-cam-1".into(),
                        reserved_mbps: Some(250.0 * factor),
                        full_mode_mbps: 110.0,
                    }],
                });
                let step_downs = linux::linux_bus_step_down_attempts(
                    Some(&v4l2_modes),
                    &plan,
                    linux_normal.first(),
                );
                let start = Instant::now();
                let deadline = start + Duration::from_secs(12);

                // (a) ENOSPC refusal -> starts at normal[0], tries 720p then 640x360.
                let clock = std::cell::Cell::new(start);
                let mut refusal_seen = Vec::new();
                let _ = linux::run_linux_camera_ladder_adaptive(
                    "/dev/video0",
                    &linux_normal,
                    &step_downs,
                    (1920, 1080),
                    Some(&v4l2_modes),
                    deadline,
                    || clock.get(),
                    || false,
                    |req, _, _, _| {
                        refusal_seen.push(*req);
                        clock.set(clock.get() + Duration::from_secs(1));
                        linux::Attempt::FailedBeforeFirstFrame("No space left on device".into())
                    },
                    || true,
                );
                assert_eq!(refusal_seen.len(), 3, "{refusal_seen:?}");
                assert_eq!(refusal_seen[0], linux_normal[0]);
                assert!(matches!(
                    refusal_seen[1],
                    V4l2CaptureRequest::Mode(m) if (m.width, m.height) == (1280, 720)
                ));
                assert!(matches!(
                    refusal_seen[2],
                    V4l2CaptureRequest::Mode(m) if (m.width, m.height) == (640, 360)
                ));

                // (b) Non-refusal error -> reaches today's Size and DeviceDefault
                // tries inside the single start time limit.
                let clock = std::cell::Cell::new(start);
                let mut other_seen = Vec::new();
                let _ = linux::run_linux_camera_ladder_adaptive(
                    "/dev/video0",
                    &linux_normal,
                    &step_downs,
                    (1920, 1080),
                    Some(&v4l2_modes),
                    deadline,
                    || clock.get(),
                    || false,
                    |req, _, _, _| {
                        other_seen.push(*req);
                        clock.set(clock.get() + Duration::from_secs(1));
                        linux::Attempt::FailedBeforeFirstFrame("Invalid argument".into())
                    },
                    || false,
                );
                assert_eq!(other_seen[0], linux_normal[0]);
                assert!(
                    other_seen
                        .iter()
                        .any(|r| matches!(r, V4l2CaptureRequest::Size { .. })),
                    "non-refusal failure must reach Size: {other_seen:?}"
                );
                assert!(
                    other_seen
                        .iter()
                        .any(|r| matches!(r, V4l2CaptureRequest::DeviceDefault)),
                    "non-refusal failure must reach DeviceDefault: {other_seen:?}"
                );
            }
        }
    }
}

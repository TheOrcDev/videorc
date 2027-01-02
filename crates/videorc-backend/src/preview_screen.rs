use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, TryLockError, Weak, mpsc as std_mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::FutureExt;
use image::ImageEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use uuid::Uuid;

#[cfg(target_os = "macos")]
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};

use crate::diagnostics::{
    PreviewScreenCaptureStats, PreviewScreenCaptureTimingStats, apply_preview_screen_capture_stats,
    apply_preview_screen_capture_timing_stats, apply_preview_screen_source_stats,
    apply_preview_source_frame_store_stats,
};
use crate::ffmpeg::resolve_ffmpeg_path;
#[cfg(target_os = "windows")]
use crate::frame_store::RetainedD3D11Texture;
use crate::frame_store::{
    ContentPlace, FrameHandle, FrameStore, FrameStoreStats, RetainedIoSurface, RetainedPixelBuffer,
    SurfaceBackingTrackerHandle,
};
use crate::linux_portal_capture::parse_portal_source_id;
use crate::preview_bmp::{LatestPreviewBmpPoll, PreviewBmpCursor, encode_latest_bgra_bmp};
use crate::protected_windows::{
    Answer, CaptureFilterGate, FILTER_SETTLE, FrameVerdict, HoldNotice, ProtectedWindows,
};
use crate::protocol::{
    PreviewScreenFrameStatusStats, PreviewScreenSourceKind, PreviewScreenStartParams,
    PreviewScreenState, PreviewScreenStatus, SourceSelection, VideoSettings,
};
use crate::screen_capture::{
    ScreenCaptureCallbackCadence, is_windows_gdigrab_desktop_screen_id,
    is_windows_monitor_screen_id, parse_screencapturekit_display_id,
    parse_screencapturekit_window_id,
};
use crate::screen_privacy::{
    ScreenFrameAdmission, ScreenFrameTime, ScreenPrivacyCursor, ScreenPrivacyGate,
    admit_screen_frame, admit_screen_frame_at, hidden_still_bgra,
};
use crate::source_registry::{
    SourceConsumerReason, SourceIdentityConfidence, SourceKey, SourceKind,
};
use crate::source_status::SourceLifecycleStatus;
use crate::state::AppState;
use crate::window_size_follow::WindowSizeWatch;
#[cfg(target_os = "macos")]
use crate::window_size_follow::{ReportedWindow, WINDOW_SIZE_SETTLE};

const PREVIEW_SCREEN_DEFAULT_DEBUG_PNG_WIDTH: u32 = 1600;
const PREVIEW_SCREEN_MAX_DEBUG_PNG_WIDTH: u32 = 2560;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_WIDTH: u32 = 3840;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
const PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_HEIGHT: u32 = 2160;
const PREVIEW_SCREEN_CAPTURE_QUEUE_DEPTH: u32 = 3;
const PREVIEW_SCREEN_TIMING_WINDOW: usize = 180;
const SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(12);
const SCREEN_CAPTUREKIT_DISCOVERY_ATTEMPTS: u32 = 2;
const SCREEN_CAPTUREKIT_STREAM_START_TIMEOUT: Duration = Duration::from_secs(30);
/// Backend callers must never inherit ScreenCaptureKit's discovery/start or
/// native shutdown latency. The transition worker keeps owning the physical
/// session after this deadline and publishes the eventual terminal status.
const SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(target_os = "macos")]
const SCREEN_CAPTURE_CPU_COPY_ENV: &str = "VIDEORC_SCREEN_CAPTURE_CPU_COPY";
#[cfg(target_os = "macos")]
const SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT_MESSAGE: &str = "ScreenCaptureKit source discovery timed out after Screen Recording permission preflight passed.";

fn native_screen_preview_thread_startup_timeout() -> Duration {
    SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT
        .saturating_mul(SCREEN_CAPTUREKIT_DISCOVERY_ATTEMPTS)
        .saturating_add(SCREEN_CAPTUREKIT_STREAM_START_TIMEOUT)
        .saturating_add(Duration::from_secs(5))
}

/// Starting copy. Linux status never claims a native preview (AGENTS.md):
/// it is portal capture shown through the proof surface.
const SCREEN_PREVIEW_STARTING_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Starting screen capture."
} else {
    "Starting native screen preview."
};
/// Status copy names the transport: Linux is portal capture shown through the
/// proof surface, never a native preview (AGENTS.md, Linux plan 0010).
const SCREEN_PREVIEW_IDLE_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Screen capture is not running."
} else {
    "Native screen preview is not running."
};
const SCREEN_PREVIEW_STOPPED_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Screen capture stopped."
} else {
    "Native screen preview stopped."
};
const SCREEN_PREVIEW_REUSED_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Screen capture source reused."
} else {
    "Native screen preview source reused."
};
const SCREEN_PREVIEW_REUSED_EXCLUSION_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Screen capture source reused; the capture exclusion set updates at the next capture start."
} else {
    "Native screen preview source reused; the capture exclusion set updates at the next capture start."
};
/// Plan 215 C2: the running ScreenCaptureKit stream took the new exclusion
/// set through `updateContentFilter`, with no restart. Only macOS applies a
/// set in place; elsewhere the Linux copy test still reads the words.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE: &str = if cfg!(target_os = "linux") {
    "Screen capture source reused; the capture exclusion set was applied to the running capture."
} else {
    "Native screen preview source reused; the capture exclusion set was applied to the running capture."
};
const SCREEN_PREVIEW_STARTUP_TIMEOUT_SUBJECT: &str = if cfg!(target_os = "linux") {
    "starting screen capture"
} else {
    "starting native screen preview"
};
/// Linux portal (plan 0010): a share dialog waits on a person, not a device,
/// so the device startup deadline does not apply to it. Videorc still stops
/// waiting eventually, so an abandoned dialog cannot hold the source forever.
const SHARE_DIALOG_WAIT: Duration = Duration::from_secs(10 * 60);
/// Linux portal: once the share is granted, PipeWire's first frame is quick.
/// A display that is asleep or off delivers none.
const PORTAL_FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(20);
const SHARE_DIALOG_PENDING_MESSAGE: &str =
    "Waiting for you to choose a screen in the share dialog.";
const SESSION_START_SHARE_DIALOG_MESSAGE: &str = "Videorc is waiting for you to choose a screen in the share dialog. Choose a screen (or close the dialog), then try again.";

/// Where a native screen start is (plan 0010). Only the Linux portal thread
/// reports the consent phases; every other platform stays in `Starting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenStartupPhase {
    Starting,
    AwaitingConsent,
    AwaitingFirstFrame,
}

impl ScreenStartupPhase {
    fn deadline(self) -> Duration {
        match self {
            Self::Starting => native_screen_preview_thread_startup_timeout(),
            Self::AwaitingConsent => SHARE_DIALOG_WAIT,
            Self::AwaitingFirstFrame => PORTAL_FIRST_FRAME_TIMEOUT,
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Starting => SCREEN_PREVIEW_STARTING_MESSAGE,
            Self::AwaitingConsent => SHARE_DIALOG_PENDING_MESSAGE,
            // Mirrored as `SCREEN_SHARE_GRANTED_MESSAGE` in the renderer's
            // replay-buffer-grants.ts: Clips waits for this run's grant.
            Self::AwaitingFirstFrame => "Screen share granted. Waiting for its first frame.",
        }
    }

    fn expired(self, waited: Duration) -> NativeScreenStartup {
        match self {
            Self::Starting => NativeScreenStartup::Failed(format!(
                "Timed out after {:.0}s while {SCREEN_PREVIEW_STARTUP_TIMEOUT_SUBJECT}.",
                waited.as_secs_f64()
            )),
            Self::AwaitingConsent => NativeScreenStartup::PermissionNeeded(format!(
                "The share dialog stayed open for {} minutes, so Videorc stopped waiting. Choose your screen again to share it.",
                waited.as_secs() / 60
            )),
            Self::AwaitingFirstFrame => NativeScreenStartup::SourceMissing(
                "The screen share started but no picture is arriving. Is the display asleep or turned off?"
                    .to_string(),
            ),
        }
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
fn forced_screen_capture_cpu_copy_enabled() -> bool {
    truthy_env_value(std::env::var(SCREEN_CAPTURE_CPU_COPY_ENV).ok().as_deref())
}

#[cfg(target_os = "macos")]
fn truthy_env_value(value: Option<&str>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(value) if matches!(value.as_str(), "1" | "true" | "yes" | "on")
    )
}

#[cfg(any(target_os = "macos", test))]
fn should_skip_screen_capture_cpu_copy_for_config(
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
fn should_skip_screen_capture_cpu_copy(zero_copy_source_handle_available: bool) -> bool {
    should_skip_screen_capture_cpu_copy_for_config(
        zero_copy_source_handle_available,
        source_zerocopy_enabled(),
        native_preview_surface_env_enabled(),
        forced_screen_capture_cpu_copy_enabled(),
    )
}

#[cfg(target_os = "macos")]
use crate::metal_compositor::source_zerocopy_enabled;

pub type PreviewScreenSlot = Arc<tokio::sync::Mutex<PreviewScreenRuntime>>;

#[derive(Debug)]
pub struct PreviewScreenRuntime {
    pub status: PreviewScreenStatus,
    // Native source retirement must not erase the exclusions needed when an
    // armed ISO reacquires a selected source omitted from the idle layout.
    protected_overlay_window_ids: Vec<u32>,
    /// Source-level ownership keeps surface-backed frames observable while a
    /// capture session replaces its per-session `FrameStore`.
    surface_backing_tracker: SurfaceBackingTrackerHandle,
    run_id: Option<String>,
    source_key: Option<SourceKey>,
    starting: Option<PreviewScreenStartKey>,
    /// Layout intent that owns timeout cancellation for the Starting
    /// generation. Same-key layout joins transfer this monotonically; public
    /// commands clear it and remain immune to stale layout cleanup.
    starting_layout_intent_id: Option<u64>,
    start_generation: u64,
    /// Generation of `active`, separate from an in-flight start lease.
    active_generation: Option<u64>,
    /// Private restart parameters retained only while an exact recovery
    /// generation is the current terminal failure. They make operator retry
    /// generation-safe without reconstructing capture config from renderer
    /// state.
    failed_recovery_retry: Option<PreviewScreenFailedRecoveryRetry>,
    /// Brief admission edge shared with live-layout intent checks. Physical
    /// shutdown/start work never owns this guard.
    transition_gate: Arc<tokio::sync::Mutex<()>>,
    /// FIFO ticket allocator for detached transition workers. A caller may be
    /// cancelled after admission without cancelling its native transition.
    transition_sequence: u64,
    transition_order: Arc<PreviewScreenTransitionOrder>,
    /// The only owner of native stop senders and thread join handles.
    native_supervisor: Arc<tokio::sync::Mutex<PreviewScreenNativeSupervisor>>,
    active: Option<NativeScreenPreviewThread>,
    poll_task: Option<JoinHandle<()>>,
    /// The startup phase a Linux portal start reported for one generation
    /// (plan 0010): a share dialog waiting on a person, then PipeWire's first
    /// frame. Session start fails fast instead of queueing behind that wait.
    startup_phase: Option<(u64, ScreenStartupPhase)>,
    /// Trips the current start's share-dialog wait (plan 0010); taken by the
    /// next transition ticket.
    /// Trips the current start's share-dialog wait (plan 0010); taken by the
    /// next transition ticket.
    consent_cancel: Option<Arc<AtomicBool>>,
    /// [`PreviewScreenShared::ended`] of the newest capture, from before its
    /// thread runs.
    capture_ended: Option<Arc<AtomicBool>>,
    /// What the last admitted start asked for. A Windows monitor that comes
    /// back is started with it again while the slot still wants that source.
    last_start: Option<PreviewScreenStartKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewScreenStartKey {
    source_key: SourceKey,
    ffmpeg_path: String,
    video: VideoSettings,
    target_fps: u32,
    protected_overlay_window_ids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewScreenStartLease {
    key: PreviewScreenStartKey,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewScreenStartingIdentity {
    pub source_key: SourceKey,
    pub generation: u64,
    pub layout_intent_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreviewScreenLayoutStart {
    pub status: PreviewScreenStatus,
    pub admitted_starting_identity: Option<PreviewScreenStartingIdentity>,
}

impl PreviewScreenLayoutStart {
    fn without_admission(status: PreviewScreenStatus) -> Self {
        Self {
            status,
            admitted_starting_identity: None,
        }
    }
}

#[derive(Debug, Clone)]
enum PreviewScreenStartRegistration {
    JoinExisting {
        admitted_starting_identity: Option<PreviewScreenStartingIdentity>,
    },
    Reused {
        status: PreviewScreenStatus,
        /// Plan 215 C2: the exclusion set the running capture still has to
        /// take in place (`apply_reused_screen_exclusion`), when it changed.
        exclusion_update: Option<Vec<u32>>,
    },
    RejectedSuperseded(PreviewScreenStatus),
    RejectedShutdown(PreviewScreenStatus),
    Started {
        lease: PreviewScreenStartLease,
        transition: PreviewScreenTransitionTicket,
    },
}

impl PartialEq for PreviewScreenStartRegistration {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::JoinExisting { .. }, Self::JoinExisting { .. }) => true,
            (Self::Reused { status: left, .. }, Self::Reused { status: right, .. }) => {
                left == right
            }
            (Self::RejectedSuperseded(left), Self::RejectedSuperseded(right)) => left == right,
            (Self::RejectedShutdown(left), Self::RejectedShutdown(right)) => left == right,
            (Self::Started { lease: left, .. }, Self::Started { lease: right, .. }) => {
                left == right
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct PreviewScreenTransitionTicket {
    sequence: u64,
    order: Arc<PreviewScreenTransitionOrder>,
    native_supervisor: Arc<tokio::sync::Mutex<PreviewScreenNativeSupervisor>>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
struct PreviewScreenRestartConfig {
    source: SelectedScreenSource,
    ffmpeg_path: String,
    video: VideoSettings,
    target_fps: u32,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    protected_overlay_window_ids: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
struct PreviewScreenFailedRecoveryRetry {
    source_key: SourceKey,
    generation: u64,
    config_fingerprint: u64,
    config: PreviewScreenRestartConfig,
}

/// Generation-bound authority to restart the module-owned live screen config.
#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) struct PreviewScreenRestartSnapshot {
    pub source_key: SourceKey,
    pub generation: u64,
    pub config_fingerprint: u64,
    config: PreviewScreenRestartConfig,
}

/// Producer truth read from the exact native screen generation named by a
/// restart snapshot. Callers must discard it when the generation changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PreviewScreenRecoveryEvidence {
    pub source_key: SourceKey,
    pub generation: u64,
    pub target_fps: u32,
    pub callback_cadence: ScreenCaptureCallbackCadence,
    pub capture_callback_count: u64,
    pub frame_store_publications: u64,
    pub latest_sequence: Option<u64>,
    pub frame_age_ms: Option<u64>,
    pub configured_width: u32,
    pub configured_height: u32,
    pub actual_width: Option<u32>,
    pub actual_height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
// Recovery consumes this result immediately. Keeping the generation-bound
// status snapshot inline avoids adding heap ownership to the restart handoff.
#[allow(clippy::large_enum_variant)]
pub(crate) enum PreviewScreenForceRestartResult {
    Restarted {
        status: PreviewScreenStatus,
        generation: u64,
    },
    RejectedStale,
}

/// A recovery generation whose process-owned screen transition has already
/// been queued. Session startup may release its short admission mutex before
/// awaiting native ScreenCaptureKit teardown/startup.
pub(crate) struct PreviewScreenForceRestartAttempt {
    generation: u64,
    source_key: SourceKey,
    /// Resolves only after the previous native ScreenCaptureKit owner has
    /// fully retired. Recovery uses this edge to give replacement discovery
    /// and stream startup their complete latency budget without allowing
    /// overlapping native owners.
    native_startup_ready: Option<oneshot::Receiver<()>>,
    completion: oneshot::Receiver<PreviewScreenStatus>,
}

impl PreviewScreenForceRestartAttempt {
    /// Wait until exclusive ownership is available for replacement startup.
    /// This remains cancellation-safe: a bounded observer may stop waiting
    /// and resume later without consuming the process-owned transition edge.
    pub(crate) async fn await_native_startup_ready(&mut self) -> bool {
        let ready = match self.native_startup_ready.as_mut() {
            Some(native_startup_ready) => native_startup_ready.await.is_ok(),
            None => return false,
        };
        self.native_startup_ready = None;
        ready
    }
}

struct PreparedScreenStart {
    #[allow(dead_code)]
    source: SelectedScreenSource,
    ffmpeg_path: String,
    target_fps: u32,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    source_key: SourceKey,
    params: PreviewScreenStartParams,
    lease: PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
    transition: PreviewScreenTransitionTicket,
    restart_ready: Option<oneshot::Sender<()>>,
    recovery: Option<PreparedScreenRecoveryAdmission>,
}

#[derive(Debug, Clone)]
struct PreparedScreenRecoveryAdmission {
    epoch: u64,
    previous_status: PreviewScreenStatus,
    previous_run_id: Option<String>,
}

#[derive(Debug)]
struct NativeScreenPreviewThread {
    shared: Arc<StdMutex<PreviewScreenShared>>,
    source: SelectedScreenSource,
    ffmpeg_path: String,
    video: VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    protected_overlay_window_ids: Vec<u32>,
}

#[derive(Debug)]
struct OwnedNativeScreenPreviewThread {
    stop_tx: Arc<std_mpsc::Sender<NativeScreenCommand>>,
    join_handle: Option<thread::JoinHandle<()>>,
}

/// What the supervisor asks of a native capture thread.
#[derive(Debug)]
enum NativeScreenCommand {
    Stop,
    /// Plan 210 S3 (macOS): change the running stream's target in place.
    /// Windows and Linux never receive one; their loops treat any command
    /// as a stop.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Swap(ScreenSwapRequest),
    /// Plan 213 F2 (macOS): the running display's new pixel size, in place.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Resize(ScreenResizeRequest),
    /// Plan 215 C2 (macOS): a new capture exclusion set for the running
    /// stream, through `updateContentFilter` alone: the Stream Manager's
    /// Hide from stream switch, applied live.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    UpdateFilter(ScreenFilterUpdateRequest),
    /// The capture saw a protected window (Notes) on its display that its
    /// filter doesn't hold (`protected_windows`): build the filter again.
    /// Sent by the frame callback, so nobody waits for an answer.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    RefreshFilter,
    /// W117: a frame shows its window at another size than the frame before
    /// it ([`crate::window_size_follow`]). Sent by the frame callback too.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    WindowSizeChanged,
    /// W162: the window switched to stands still and sent no picture: take one
    /// through the stream's own filter ([`still_picture_wanted`]).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    StillPicture {
        generation: u64,
    },
}

/// Plan 215 C2: the running stream's target again, with the new exclusion
/// set, answered on `reply` with the update's duration in ms once the stream
/// took the filter (or refused it).
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct ScreenFilterUpdateRequest {
    source: SelectedScreenSource,
    ffmpeg_path: String,
    video: VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    protected_overlay_window_ids: Vec<u32>,
    reply: std_mpsc::Sender<Result<u64, String>>,
}

/// Plan 213 F2: the capture a display's new resolution or scale calls for,
/// answered on `reply` with the session's message once the stream took it.
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct ScreenResizeRequest {
    capture_request: PreviewScreenCaptureRequest,
    display_id: Option<u32>,
    reply: std_mpsc::Sender<Result<String, String>>,
}

/// Plan 210 S3: the next window or display for a running ScreenCaptureKit
/// stream, answered on `reply` once the stream switched to it (or refused).
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct ScreenSwapRequest {
    source: SelectedScreenSource,
    ffmpeg_path: String,
    video: VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    /// The capture generation the stream stamps on frames of the new target.
    generation: u64,
    reply: std_mpsc::Sender<Result<ScreenSwapOutcome, String>>,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct ScreenSwapOutcome {
    native_width: u32,
    native_height: u32,
    requested_width: u32,
    requested_height: u32,
    selected_fps: f64,
    message: Option<String>,
    /// Whether the listing's one-second discovery cache served the content.
    content_cached: bool,
    content_ms: u64,
    /// Both ScreenCaptureKit updates, issued together, to their completions.
    update_ms: u64,
    /// When the new generation began: frames after this carry it.
    stamped_at: Instant,
}

/// Both ScreenCaptureKit updates of a swap in place must complete within
/// this, and the new target's first frame must follow within it again;
/// otherwise the switch falls back to stop-then-start under the held frame.
#[cfg(target_os = "macos")]
const SCREEN_SWAP_UPDATE_TIMEOUT: Duration = Duration::from_millis(250);
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const SCREEN_SWAP_FIRST_FRAME_TIMEOUT: Duration = Duration::from_millis(250);
/// W162: a still window's only picture comes within 35 ms of the switch or
/// never, so after this one is asked for, and gets this much longer.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const SCREEN_SWAP_STILL_PICTURE_AFTER: Duration = Duration::from_millis(100);
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const SCREEN_SWAP_STILL_PICTURE_GRACE: Duration = Duration::from_millis(150);
/// How soon a wait of the capture thread notices that its capture ended.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const SCREEN_CAPTURE_ENDED_POLL: Duration = Duration::from_millis(10);
/// A swap's bounded discovery load (when the cache is cold) plus its
/// updates, with slack, before the supervisor stops waiting for the thread.
#[cfg(target_os = "macos")]
const SCREEN_SWAP_REPLY_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Plan 215 C2: an exclusion-set change loads the shareable content fresh
/// (the window to leave out may have opened a moment ago, after the
/// listing's cache), then swaps the filter. Nothing waits on it but the
/// command thread; frames keep arriving on the stream's own queue.
#[cfg(target_os = "macos")]
const SCREEN_EXCLUSION_UPDATE_TIMEOUT: Duration = Duration::from_millis(2_000);
#[cfg(target_os = "macos")]
const SCREEN_EXCLUSION_REPLY_TIMEOUT: Duration = Duration::from_millis(3_000);

#[derive(Debug, Default)]
struct PreviewScreenNativeSupervisor {
    active: Option<OwnedNativeScreenPreviewThread>,
}

#[derive(Debug, Default)]
struct PreviewScreenTransitionOrder {
    completed: AtomicU64,
    notify: Notify,
}

/// RAII completion for one FIFO turn. Tokio task panics unwind through local
/// values, so a failed transition cannot strand every later ticket behind a
/// completion store that was never reached.
struct PreviewScreenTransitionTurn {
    order: Arc<PreviewScreenTransitionOrder>,
    ticket: u64,
}

impl PreviewScreenTransitionTurn {
    fn new(order: Arc<PreviewScreenTransitionOrder>, ticket: u64) -> Self {
        Self { order, ticket }
    }
}

impl Drop for PreviewScreenTransitionTurn {
    fn drop(&mut self) {
        finish_screen_transition_turn(&self.order, self.ticket);
    }
}

/// Fast half of a screen stop. Runtime ownership has already been detached and
/// the capture thread has been signalled; only the potentially slow thread join
/// remains. Layout retirement can therefore keep its intent check and detach on
/// one atomic edge without holding the intent mutex during the join.
pub(crate) struct PreviewScreenStop {
    status: PreviewScreenStatus,
    completion: Option<oneshot::Receiver<PreviewScreenStatus>>,
    _transition_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}

pub(crate) type PreviewScreenTransitionGuard = tokio::sync::OwnedMutexGuard<()>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewScreenPixelFormat {
    Bgra8,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
enum ScreenCaptureFrameStatus {
    Complete,
    Idle,
    Blank,
    Suspended,
    Started,
    Stopped,
    Unknown,
}

#[cfg(any(target_os = "macos", test))]
impl ScreenCaptureFrameStatus {
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    fn is_valid_current_image(self) -> bool {
        self == Self::Complete
    }

    /// A dropped screen frame is a callback that should have carried a picture
    /// and did not (#981). ScreenCaptureKit's idle, blank, suspended, started
    /// and stopped statuses say the screen has nothing new to show (unchanged
    /// content, an off-screen window, a sleeping display, a stream edge); the
    /// last complete frame stays current and nothing was lost, so they count
    /// only in the per-status tallies. An unknown status is a callback whose
    /// content cannot be trusted, so it is the one non-complete status that
    /// counts as a drop.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    fn counts_as_dropped_frame(self) -> bool {
        self == Self::Unknown
    }
}

#[cfg(any(target_os = "macos", test))]
fn classify_screen_capture_frame_status(raw: Option<i64>) -> ScreenCaptureFrameStatus {
    match raw {
        Some(0) => ScreenCaptureFrameStatus::Complete,
        Some(1) => ScreenCaptureFrameStatus::Idle,
        Some(2) => ScreenCaptureFrameStatus::Blank,
        Some(3) => ScreenCaptureFrameStatus::Suspended,
        Some(4) => ScreenCaptureFrameStatus::Started,
        Some(5) => ScreenCaptureFrameStatus::Stopped,
        _ => ScreenCaptureFrameStatus::Unknown,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ScreenCaptureFrameStatusCounts {
    complete: u64,
    idle: u64,
    blank: u64,
    suspended: u64,
    started: u64,
    stopped: u64,
    unknown: u64,
}

impl ScreenCaptureFrameStatusCounts {
    #[cfg(any(target_os = "macos", test))]
    fn record(&mut self, status: ScreenCaptureFrameStatus) {
        let counter = match status {
            ScreenCaptureFrameStatus::Complete => &mut self.complete,
            ScreenCaptureFrameStatus::Idle => &mut self.idle,
            ScreenCaptureFrameStatus::Blank => &mut self.blank,
            ScreenCaptureFrameStatus::Suspended => &mut self.suspended,
            ScreenCaptureFrameStatus::Started => &mut self.started,
            ScreenCaptureFrameStatus::Stopped => &mut self.stopped,
            ScreenCaptureFrameStatus::Unknown => &mut self.unknown,
        };
        *counter = counter.saturating_add(1);
    }

    #[cfg(test)]
    fn total(self) -> u64 {
        self.complete
            .saturating_add(self.idle)
            .saturating_add(self.blank)
            .saturating_add(self.suspended)
            .saturating_add(self.started)
            .saturating_add(self.stopped)
            .saturating_add(self.unknown)
    }

    fn diagnostic_stats(self) -> PreviewScreenFrameStatusStats {
        PreviewScreenFrameStatusStats {
            complete: self.complete,
            idle: self.idle,
            blank: self.blank,
            suspended: self.suspended,
            started: self.started,
            stopped: self.stopped,
            unknown: self.unknown,
        }
    }
}

/// Plan 210 D8: how much older than its arrival an undated ScreenCaptureKit
/// callback counts, so a frame without a capture time is never mistaken for
/// one taken after a Show it may predate.
#[cfg(target_os = "macos")]
const SCREEN_CAPTURE_TIME_UNKNOWN_MARGIN: Duration = Duration::from_millis(100);

#[cfg(any(target_os = "macos", test))]
fn record_screen_capture_callback_status(
    shared: &Arc<StdMutex<PreviewScreenShared>>,
    callback_at: Instant,
    status: ScreenCaptureFrameStatus,
) -> bool {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.capture_timings.record_callback_at(callback_at);
    guard.capture_callback_count = guard.capture_callback_count.saturating_add(1);
    guard.frame_statuses.record(status);
    if status.counts_as_dropped_frame() {
        guard.dropped_frames = guard.dropped_frames.saturating_add(1);
    }
    if !matches!(
        status,
        ScreenCaptureFrameStatus::Complete | ScreenCaptureFrameStatus::Idle
    ) {
        // Only Idle says the screen is as the last frame left it.
        forget_kept_picture(&mut guard);
    }
    status.is_valid_current_image()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewScreenFrameInfo {
    pub sequence: u64,
    pub width: u32,
    pub height: u32,
    pub frame_age_ms: u64,
}

/// A screen frame and when its capture last said it still is the screen.
pub type ConfirmedScreenFrame = (FrameHandle<PreviewScreenPixelFormat>, Option<Instant>);

#[derive(Debug, Clone)]
pub struct PreviewScreenFrameSource {
    shared: Arc<StdMutex<PreviewScreenShared>>,
    source_key: Option<SourceKey>,
    generation: u64,
}

impl PreviewScreenFrameSource {
    /// Holds the store's lock, as a capture callback does while it publishes.
    #[cfg(test)]
    pub(crate) fn hold_store_for_test(&self) -> std::sync::MutexGuard<'_, PreviewScreenShared> {
        self.shared.lock().expect("screen store")
    }

    pub fn source_key(&self) -> Option<&SourceKey> {
        self.source_key.as_ref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Slows this capture's CPU copies to the direct path's pace while the
    /// lease is held (#3113). The Windows D3D11 session takes it while its
    /// own capture draws the screen: this store's frames are then only its
    /// stand-in, and a full-size copy of every frame costs a weak GPU what
    /// the take and the Preview need.
    #[cfg(target_os = "windows")]
    pub(crate) fn slow_cpu_copies(&self) -> Arc<PreviewScreenDirectD3d11ConsumerLease> {
        PreviewScreenDirectD3d11ConsumerLease::acquire(&self.shared)
    }

    /// The store's newest frame, when it belongs to this source's capture
    /// generation (plan 210 S3). A frame the next window published into the
    /// same store is `None` here, so a compositor still on the previous
    /// scene holds the previous window's last frame instead of drawing the
    /// next window under that scene's layout.
    #[cfg(any(target_os = "windows", test))]
    pub fn try_latest_frame_result(
        &self,
    ) -> Result<Option<FrameHandle<PreviewScreenPixelFormat>>, ()> {
        match self.shared.try_lock() {
            Ok(guard) => Ok(latest_frame_of_generation(&guard, self.generation)),
            Err(TryLockError::WouldBlock) => Err(()),
            Err(TryLockError::Poisoned(poisoned)) => Ok(latest_frame_of_generation(
                &poisoned.into_inner(),
                self.generation,
            )),
        }
    }

    /// While the screen is hidden (plan 210 S7): the store's newest frame
    /// only when it is the Hide screen still. A consumer that composes from
    /// this store while hidden (the compositor, the Windows D3D11 session's
    /// BGRA stand-in) must never pick up a live frame from before the hide
    /// edge, nor one published between the gate closing and `screen.hide`
    /// covering the store; until the still is there it draws no screen at
    /// all. No frame beats a live one.
    #[cfg(any(target_os = "windows", test))]
    pub fn try_latest_still_frame_result(
        &self,
    ) -> Result<Option<FrameHandle<PreviewScreenPixelFormat>>, ()> {
        self.try_latest_confirmed_still()
            .map(|still| still.map(|(frame, _)| frame))
    }

    /// The Hide screen still and nothing else (`try_latest_still_frame_result`),
    /// with the capture's last word on it, read under the same lock.
    pub fn try_latest_confirmed_still(&self) -> Result<Option<ConfirmedScreenFrame>, ()> {
        let still = |guard: &PreviewScreenShared| {
            latest_frame_of_generation(guard, self.generation)
                .filter(|frame| Some(frame.storage_identity()) == guard.still_identity)
                .map(|frame| (frame, guard.confirmed_current_at))
        };
        match self.shared.try_lock() {
            Ok(guard) => Ok(still(&guard)),
            Err(TryLockError::WouldBlock) => Err(()),
            Err(TryLockError::Poisoned(poisoned)) => Ok(still(&poisoned.into_inner())),
        }
    }

    /// Plan 278 F1's screen side: this capture's newest frame for a reader
    /// that looks at the picture (Point's word reading). Refused while Hide
    /// screen is on, which also covers the moment between the gate closing
    /// and `screen.hide` frosting the store, so neither the still nor a
    /// frame from before the hide is handed over. While the store still
    /// shows the still after a Show there is nothing to read yet.
    pub(crate) fn readable_frame(
        &self,
    ) -> Result<crate::screen_frames::ScreenFrameView, crate::screen_frames::Refused> {
        use crate::screen_frames::{Refused, ScreenFrameView};
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let view = guard.privacy.view();
        if view.hidden {
            return Err(Refused::Hidden);
        }
        let frame = latest_frame_of_generation(&guard, self.generation)
            .filter(|frame| Some(frame.storage_identity()) != guard.still_identity)
            .ok_or(Refused::NoFrame)?;
        Ok(ScreenFrameView::new(
            frame,
            view.span,
            Arc::clone(&guard.privacy),
        ))
    }

    /// [`Self::try_latest_frame_result`] with the capture's last word that the
    /// screen still looks like it, read under the same lock.
    pub fn try_latest_confirmed_frame(&self) -> Result<Option<ConfirmedScreenFrame>, ()> {
        let read = |guard: &PreviewScreenShared| {
            latest_frame_of_generation(guard, self.generation)
                .map(|frame| (frame, guard.confirmed_current_at))
        };
        match self.shared.try_lock() {
            Ok(guard) => Ok(read(&guard)),
            Err(TryLockError::WouldBlock) => Err(()),
            Err(TryLockError::Poisoned(poisoned)) => Ok(read(&poisoned.into_inner())),
        }
    }

    pub fn latest_confirmed_frame_blocking(&self) -> Option<ConfirmedScreenFrame> {
        let guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        latest_frame_of_generation(&guard, self.generation)
            .map(|frame| (frame, guard.confirmed_current_at))
    }

    /// Only the talk show's room reads the screen without its confirmation.
    #[cfg(any(test, backend_room))]
    pub fn latest_frame_blocking(&self) -> Option<FrameHandle<PreviewScreenPixelFormat>> {
        latest_frame_of_generation(
            &self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            self.generation,
        )
    }

    /// [`withdraw_unproven_picture`], asked for by a reader. Its capture then
    /// opens again: on a still screen no other picture would come.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn withdraw_unproven_picture(&self, noticed_at: Instant) {
        let mut guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if withdraw_unproven_picture(&mut guard, noticed_at) {
            guard.reopen_wanted = true;
        }
    }

    #[cfg(target_os = "windows")]
    pub fn begin_direct_d3d11_recording(&self) -> Option<PreviewScreenD3D11FrameSource> {
        {
            let guard = self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.d3d11_frame_store.latest()?;
        }
        Some(PreviewScreenD3D11FrameSource {
            shared: Arc::clone(&self.shared),
            lease: PreviewScreenDirectD3d11ConsumerLease::acquire(&self.shared),
        })
    }
}

/// The newest stored frame when it carries `generation` (plan 210 S3).
fn latest_frame_of_generation(
    guard: &PreviewScreenShared,
    generation: u64,
) -> Option<FrameHandle<PreviewScreenPixelFormat>> {
    (guard.latest_frame_generation == generation)
        .then(|| guard.frame_store.latest())
        .flatten()
}

/// Plan 210 S3: the capture now delivers another window or display into the
/// same store. Frames from here on carry `generation`, and the Hide screen
/// gate treats it as a fresh capture: its first frame frosts itself, never
/// publishes live. The previous target's held live frame keeps its own
/// generation, so a show before the next frame publishes it under the scene
/// that still names that target.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn begin_capture_generation(guard: &mut PreviewScreenShared, generation: u64) {
    // A word about the previous target says nothing about the next.
    guard.confirmed_current_at = None;
    // Two targets at the same place, or no place known for the previous
    // one, cannot be told apart by their frames: the completion's stamp
    // decides, and nothing is left to attribute.
    if guard.swap_attribution.is_some_and(|attribution| {
        attribution.previous_rect.is_none_or(|previous| {
            attribution
                .next_rect
                .is_some_and(|next| screen_rects_match(previous, next))
        })
    }) {
        guard.swap_attribution = None;
    }
    if guard.capture_generation == generation {
        return;
    }
    guard.capture_generation = generation;
    guard.privacy_cursor = ScreenPrivacyCursor::opened_now();
    #[cfg(target_os = "windows")]
    {
        guard.d3d11_privacy_cursor = ScreenPrivacyCursor::opened_now();
    }
}

/// A window's or display's rectangle in screen points: x, y, width, height.
type ScreenRect = (f64, f64, f64, f64);

/// Plan 210 S3: while a swap is in flight, how to tell the two targets'
/// frames apart. ScreenCaptureKit may deliver the next target's first frame
/// before the update's completion handler runs, or one more frame of the
/// previous target after it; each frame's screen rectangle says which
/// window or display it came from, so the stamp follows the frame, not the
/// clock. Armed before the stream updates, cleared by the first frame
/// attributed to the next target. Two targets at the same place are told
/// apart by the completion alone.
///
/// It never holds back a frame captured once the stream had settled on the
/// next target ([`swap_has_settled`]): a window that moves to exactly where
/// the previous one was is that window, not a straggler.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SwapAttribution {
    next_generation: u64,
    /// Where the next target is, when the shareable content says.
    next_rect: Option<ScreenRect>,
    previous_generation: u64,
    previous_rect: Option<ScreenRect>,
    /// Frames of the new generation still to publish before the attribution
    /// expires; a straggler of the previous target never arrives this late.
    frames_left: u8,
}

const SWAP_ATTRIBUTION_FRAMES: u8 = 12;

/// What says that the newest picture is the running target's, and not a late
/// one of the target before.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum PictureProof {
    /// It was captured after the stream took the target, or the stream never
    /// had another.
    #[default]
    Certain,
    /// It is at this target's place, where the one before was not when last
    /// asked.
    Place,
    /// Nothing, or no picture came yet.
    Missing,
}

fn screen_rects_match(left: ScreenRect, right: ScreenRect) -> bool {
    (left.0 - right.0).abs() < 0.5
        && (left.1 - right.1).abs() < 0.5
        && (left.2 - right.2).abs() < 0.5
        && (left.3 - right.3).abs() < 0.5
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn arm_capture_generation(guard: &mut PreviewScreenShared, attribution: SwapAttribution) {
    guard.swap_attribution = Some(SwapAttribution {
        frames_left: SWAP_ATTRIBUTION_FRAMES,
        ..attribution
    });
    guard.generation_began_early = false;
    guard.swap_confirmed_at = None;
    guard.swap_next_rect = attribution.next_rect;
    guard.picture_proof = PictureProof::Missing;
    guard.idle_since_swap = false;
}

/// The capture said at `at` that nothing changed. Said after the stream took
/// the next target, it shows that the stream still runs. It says nothing about
/// whose picture is in the store: a stream says it also when it never sent one
/// of the next target.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn note_idle_capture(guard: &mut PreviewScreenShared, at: Instant) {
    if captured_after_swap(guard, at) {
        guard.idle_since_swap = true;
    }
}

/// W162: whether one picture taken beside the stream may be this swap's first.
/// Only while the stream itself says the target stands still
/// ([`note_idle_capture`]): a stream that says nothing may be stuck, and a
/// picture over it would stay up while its window moves on. Never over a
/// picture the stream sent, and never for another swap.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn still_picture_wanted(guard: &PreviewScreenShared, generation: u64) -> bool {
    guard.idle_since_swap
        && !guard.ended.load(Ordering::SeqCst)
        && guard.capture_generation == generation
        && guard.latest_frame_generation != generation
        && guard
            .swap_attribution
            .is_none_or(|attribution| attribution.next_generation == generation)
}

/// How a swap that begins now tells the two targets' frames apart.
/// `place_now` is where the previous target is at this moment. `place_then` is
/// where it was when the stream switched to it: only a stand-in, because it
/// may have moved since, even to the next target's place.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn begin_swap(
    guard: &mut PreviewScreenShared,
    next_generation: u64,
    next_rect: Option<ScreenRect>,
    place_now: Option<ScreenRect>,
    place_then: Option<ScreenRect>,
) {
    let previous_generation = guard.capture_generation;
    guard.followed_size = None;
    arm_capture_generation(
        guard,
        SwapAttribution {
            next_generation,
            next_rect,
            previous_generation,
            previous_rect: place_now.or(place_then),
            frames_left: 0,
        },
    );
}

/// Where the previous target is once the stream took the next one. When it
/// moved onto the next one's place during the swap, no place tells their
/// frames apart, and a picture that began the next generation early may be
/// the previous target's.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn note_previous_target_place(guard: &mut PreviewScreenShared, place: Option<ScreenRect>) {
    let same_place = place
        .zip(guard.swap_next_rect)
        .is_some_and(|(place, next)| screen_rects_match(place, next));
    if same_place {
        if guard.picture_proof == PictureProof::Place {
            guard.picture_proof = PictureProof::Missing;
        }
        if let Some(attribution) = guard.swap_attribution.as_mut() {
            attribution.previous_rect = place;
        }
    }
}

/// How long a picture nothing could tell from the previous target's may stay
/// up. A window that moves sends its next one well before; waiting longer
/// brings nothing, because a still window sends no second picture (0 of 118
/// switches, macOS 26.5.1).
const SWAP_PROOF_TIMEOUT: Duration = Duration::from_millis(250);

/// Whether the stream had already taken the next target when a picture was
/// captured. No margin here, unlike [`swap_has_settled`]: a still window's
/// only picture comes 0 to 35 ms after the confirmation, and doubting it would
/// start the capture again on every switch between two windows at one place.
/// No picture of the previous window was ever captured after the confirmation
/// (0 of 198 switches).
fn captured_after_swap(guard: &PreviewScreenShared, captured_at: Instant) -> bool {
    guard
        .swap_confirmed_at
        .is_some_and(|confirmed_at| captured_at > confirmed_at)
}

/// Whether the picture on air may be the previous target's and no later one
/// came to replace it: the next window stands still, or sends nothing at all
/// (minimized). True once per swap; the capture then starts afresh, and a new
/// stream has only ever shown its own target.
fn take_unproven_picture(guard: &mut PreviewScreenShared, now: Instant) -> bool {
    let due = guard.picture_proof == PictureProof::Missing
        && guard
            .swap_confirmed_at
            .is_some_and(|confirmed_at| now >= confirmed_at + SWAP_PROOF_TIMEOUT);
    if due {
        guard.picture_proof = PictureProof::Certain;
    }
    due
}

/// The stream took the next target: both updates completed. Returns when.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn confirm_capture_generation(guard: &mut PreviewScreenShared, generation: u64) -> Instant {
    begin_capture_generation(guard, generation);
    let confirmed_at = Instant::now();
    guard.swap_confirmed_at = Some(confirmed_at);
    confirmed_at
}

/// Whether a frame captured at `captured_at` can only be the next target's:
/// the stream had taken it by then, with [`FILTER_SETTLE`] to spare. The
/// capture time decides, not the arrival, so a frame of the previous target
/// stays a straggler however late it is handed over. Counting frames alone
/// never ends for a window that stands still: it sends hardly any.
fn swap_has_settled(guard: &PreviewScreenShared, captured_at: Instant) -> bool {
    guard
        .swap_confirmed_at
        .is_some_and(|confirmed_at| captured_at > confirmed_at + FILTER_SETTLE)
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn disarm_capture_generation(guard: &mut PreviewScreenShared) {
    guard.swap_attribution = None;
}

/// The generation a frame about to be published carries, given the screen
/// rectangle it was captured from (plan 210 S3), or `None` for a frame to
/// discard. While a swap is armed, a frame of the next target begins the new
/// generation at once (a fresh capture for the Hide screen gate too). A frame
/// no rectangle attributes is discarded until the completion: it may be the
/// next target's. A frame of the previous target is live content until the
/// new generation began; after that it is a straggler, and publishing it
/// would put the previous window over the next one's first frame in the
/// depth-one store (the compositor would then hold the previous window under
/// the new scene), so it is discarded. Without a rectangle, or with both targets at the same
/// place, the completion's stamp decides: after it such a frame is the next
/// target's. The attribution expires a few frames into the new generation, and
/// holds back no frame captured once the swap had settled.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn frame_capture_generation(
    guard: &mut PreviewScreenShared,
    screen_rect: Option<ScreenRect>,
    captured_at: Instant,
) -> Option<u64> {
    if guard.ended.load(Ordering::SeqCst) {
        return None;
    }
    let proven_by_time = captured_after_swap(guard, captured_at);
    let Some(attribution) = guard.swap_attribution else {
        if proven_by_time {
            guard.picture_proof = PictureProof::Certain;
        }
        return Some(guard.capture_generation);
    };
    let (next, previous) = screen_rect
        .map(|rect| {
            (
                attribution
                    .next_rect
                    .is_some_and(|next| screen_rects_match(rect, next)),
                attribution
                    .previous_rect
                    .is_some_and(|previous| screen_rects_match(rect, previous)),
            )
        })
        .unwrap_or((false, false));
    let began = guard.capture_generation == attribution.next_generation;
    if previous && !next {
        if !began {
            return Some(attribution.previous_generation);
        }
        if !swap_has_settled(guard, captured_at) {
            return None;
        }
    }
    if next && !previous && !began {
        guard.generation_began_early = true;
        begin_capture_generation(guard, attribution.next_generation);
    } else if !began {
        // Release pass 2026-11-23: no rectangle proves this frame the
        // previous target's, and the next target may deliver before the
        // completion (same place, no rectangle, or its place unknown).
        // Stamped with the previous generation, the scene still on air took
        // the next window as its own and held it in the old layout until the
        // switch committed. Discarded, the previous target's last frame stays
        // on air until the completion decides.
        return None;
    }
    guard.picture_proof = if proven_by_time {
        PictureProof::Certain
    } else if next && !previous {
        PictureProof::Place
    } else {
        PictureProof::Missing
    };
    let generation = guard.capture_generation;
    if generation == attribution.next_generation {
        match guard.swap_attribution.as_mut() {
            Some(attribution) if attribution.frames_left > 1 => attribution.frames_left -= 1,
            _ => guard.swap_attribution = None,
        }
    }
    Some(generation)
}

/// Refcount lease on the Windows Graphics Capture D3D11 frame store's
/// direct-recording consumer. While held, the capture thread throttles its
/// CPU preview readback (the recording reads textures directly, or the
/// Windows D3D11 session draws from its own capture: see
/// [`PreviewScreenFrameSource::slow_cpu_copies`]). Released
/// exactly once: explicitly by the recording stop path, or by `Drop` as the
/// safety net when the bridge writer thread outlives stop. Releasing twice is
/// a no-op, so the explicit release and the drop can both happen.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug)]
pub struct PreviewScreenDirectD3d11ConsumerLease {
    shared: Arc<StdMutex<PreviewScreenShared>>,
    released: AtomicBool,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl PreviewScreenDirectD3d11ConsumerLease {
    fn acquire(shared: &Arc<StdMutex<PreviewScreenShared>>) -> Arc<Self> {
        {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.direct_d3d11_consumers = guard.direct_d3d11_consumers.saturating_add(1);
        }
        Arc::new(Self {
            shared: Arc::clone(shared),
            released: AtomicBool::new(false),
        })
    }

    /// Returns true only for the call that actually released the consumer.
    pub fn release(&self) -> bool {
        if self.released.swap(true, Ordering::AcqRel) {
            return false;
        }
        let mut guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.direct_d3d11_consumers = guard.direct_d3d11_consumers.saturating_sub(1);
        true
    }
}

impl Drop for PreviewScreenDirectD3d11ConsumerLease {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug)]
pub struct PreviewScreenD3D11FrameSource {
    shared: Arc<StdMutex<PreviewScreenShared>>,
    lease: Arc<PreviewScreenDirectD3d11ConsumerLease>,
}

#[cfg(target_os = "windows")]
impl PreviewScreenD3D11FrameSource {
    /// The capture's newest texture. The gate closes before `screen.hide`
    /// covers the stores, so a hidden screen is covered here first: the
    /// recording can never read the live texture in between.
    pub fn latest_frame(&self) -> Option<FrameHandle<PreviewScreenPixelFormat>> {
        let mut guard = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.privacy.view().hidden {
            let cpu = frost_cpu_store_now(&mut guard);
            frost_d3d11_store_like_cpu(&mut guard, cpu);
        }
        guard.d3d11_frame_store.latest()
    }

    /// A handle the recording stop path keeps so it can release the consumer
    /// without waiting for the bridge writer (which owns `self`) to exit.
    pub fn consumer_lease(&self) -> Arc<PreviewScreenDirectD3d11ConsumerLease> {
        Arc::clone(&self.lease)
    }
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
pub struct PreviewScreenD3D11FrameSource;

#[derive(Debug, Default)]
pub struct PreviewScreenShared {
    frame_store: FrameStore<PreviewScreenPixelFormat>,
    #[cfg(target_os = "windows")]
    d3d11_frame_store: FrameStore<PreviewScreenPixelFormat>,
    /// Live direct-D3D11 recording consumers (see
    /// [`PreviewScreenDirectD3d11ConsumerLease`]). Kept cfg-independent so
    /// the lease's once-only release is unit-tested on every platform.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    direct_d3d11_consumers: usize,
    /// A reader withdrew the newest picture (W141): the Windows Graphics
    /// Capture behind this store opens again.
    #[cfg(any(target_os = "windows", test))]
    reopen_wanted: bool,
    capture_callback_count: u64,
    /// When the capture last vouched for the picture in `frame_store`
    /// ([`note_picture_current`]).
    confirmed_current_at: Option<Instant>,
    /// The capture's newest picture was lost on its way here, so the one
    /// stored (or held) is older than what the capture calls unchanged.
    newest_frame_lost: bool,
    frames_captured: u64,
    dropped_frames: u64,
    frame_statuses: ScreenCaptureFrameStatusCounts,
    frames_in_window: u64,
    window_started_at: Option<Instant>,
    source_fps: Option<f64>,
    last_error: Option<String>,
    /// A running stream the system stopped (`stream:didStopWithError:`), held
    /// until the metrics poll decides between a restart and a failure.
    stream_stop: Option<ScreenStreamStop>,
    capture_timings: ScreenCaptureTimingWindow,
    /// Plan 210 S7: the Hide screen gate this capture publishes through, and
    /// each store's memory of the span it last frosted for.
    privacy: Arc<ScreenPrivacyGate>,
    privacy_cursor: ScreenPrivacyCursor,
    #[cfg(target_os = "windows")]
    d3d11_privacy_cursor: ScreenPrivacyCursor,
    /// The latest live frame kept out of each store while hidden, so a show
    /// publishes the current picture at once (a static screen sends nothing).
    held_live: Option<HeldLiveFrame>,
    #[cfg(target_os = "windows")]
    held_live_d3d11: Option<HeldLiveFrame>,
    /// Storage identity of the still in the CPU store, so a show never puts a
    /// held frame over a newer live one.
    still_identity: Option<u64>,
    /// When `screen.show` last opened the gate with a held frame waiting,
    /// for the release's diagnostic. Plan 210 D8: the held frame was captured
    /// while hidden, so a Show never publishes it by itself; on macOS it goes
    /// out once the capture proves it is still the screen after the Show
    /// ([`confirm_cpu_store_current`]), everywhere else the next trusted frame
    /// replaces the still ([`admit_screen_frame_at`]).
    show_pending_since: Option<Instant>,
    /// Live frames held back while hidden.
    privacy_held_frames: u64,
    /// Plan 263 R3: the protected ids the running ScreenCaptureKit display
    /// filter actually holds (matched against its window list), set at start
    /// and at every in-place filter update; `None` for a capture that builds
    /// no such filter (a window source, another platform).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    matched_protected_window_ids: Option<Vec<u32>>,
    /// Which frames may be published while a protected window (Notes) and
    /// the display filter don't agree yet.
    protected: CaptureFilterGate,
    /// The capture thread's own channel, for what the frame callback asks of
    /// it: [`NativeScreenCommand::RefreshFilter`] and
    /// [`NativeScreenCommand::WindowSizeChanged`].
    /// Weak: the supervisor's drop must still end the thread's loop.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    thread_commands: Weak<std_mpsc::Sender<NativeScreenCommand>>,
    /// W117: which window size the capture thread was last asked to look at.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    window_size: WindowSizeWatch,
    /// W117: the size the running capture took from its window by itself, for
    /// the status. `None` until it did, and again from the next swap on.
    followed_size: Option<FollowedWindowSize>,
    /// Plan 210 S3: the capture generation stamped on the next publish (a
    /// swap in place bumps it without replacing the store), and the
    /// generation of the frame now in `frame_store`. The compositor draws
    /// only frames of the generation its scene adopted, so the next window
    /// is never drawn under the previous scene's layout, and the previous
    /// window's last frame holds until the next window's first frame.
    capture_generation: u64,
    latest_frame_generation: u64,
    /// While a swap is in flight: how to tell the two targets' frames
    /// apart (see [`SwapAttribution`]).
    swap_attribution: Option<SwapAttribution>,
    /// When the stream took the target of the last armed swap
    /// ([`swap_has_settled`]).
    swap_confirmed_at: Option<Instant>,
    /// Where that swap's next target is. It outlives the attribution.
    swap_next_rect: Option<ScreenRect>,
    /// Whether the newest picture is that target's ([`take_unproven_picture`]).
    picture_proof: PictureProof,
    /// The stream has said since that swap that its target stands still
    /// ([`still_picture_wanted`]).
    idle_since_swap: bool,
    /// Diagnostic: the next target's first frame came before the stream
    /// update's completion and began its generation itself.
    generation_began_early: bool,
    /// Screen Off ended this capture ([`end_screen_capture_now`]): from then on
    /// no picture of it is taken or kept, however long macOS needs to stop.
    ended: Arc<AtomicBool>,
}

/// Plan 210 S7: a live frame kept out of every store while the screen is
/// hidden. It has its own type on purpose: no `latest()` reader can reach it,
/// and only [`release_cpu_store_now`] publishes it, after the gate opens.
#[derive(Debug, Default)]
struct HeldLiveFrame {
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    /// The capture generation the frame belongs to (plan 210 S3).
    generation: u64,
    source_iosurface: Option<RetainedIoSurface>,
    source_pixel_buffer: Option<RetainedPixelBuffer>,
    /// Where the capture said the picture sits in the frame.
    content: Option<ContentPlace>,
}

/// `SCStreamErrorUserStopped`: the person ended sharing from the macOS menu
/// bar. That is a decision, not a fault, and is never restarted.
const SC_STREAM_ERROR_USER_STOPPED: isize = -3817;
/// A stopped screen stream is restarted at most this many times per window.
/// One `replayd` crash needs one restart; a stream that keeps stopping is a
/// real fault and is reported as one.
const SCREEN_STREAM_STOP_RESTART_LIMIT: usize = 3;
const SCREEN_STREAM_STOP_RESTART_WINDOW: Duration = Duration::from_secs(60);
pub(crate) const SCREEN_CAPTURE_STOPPED_CODE: &str = "screen-capture-stopped";
pub(crate) const SCREEN_CAPTURE_RESTORED_CODE: &str = "screen-capture-restored";

// Only ScreenCaptureKit reports a stopped stream; the policy around it is
// unit-tested on every platform.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct ScreenStreamStop {
    reason: String,
    code: isize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ScreenStreamStopDisposition {
    /// Start the same source again; `replayd` relaunches within a second.
    Restart,
    /// Leave the source failed with this message.
    Fail(String),
}

/// Plan 087: on 2026-10-01 `replayd` crashed under a live session and the
/// screen stayed frozen until the session was stopped. A stream stop was only
/// stored as a string: logged nowhere, and never restarted, because a Failed
/// source has no restart snapshot.
fn screen_stream_stop_disposition(
    stop: &ScreenStreamStop,
    recent_restarts: &mut VecDeque<Instant>,
    now: Instant,
) -> ScreenStreamStopDisposition {
    if stop.code == SC_STREAM_ERROR_USER_STOPPED {
        return ScreenStreamStopDisposition::Fail(
            "Screen sharing was stopped from the macOS menu bar. Select the screen again to resume."
                .to_string(),
        );
    }
    while recent_restarts
        .front()
        .is_some_and(|at| now.duration_since(*at) >= SCREEN_STREAM_STOP_RESTART_WINDOW)
    {
        recent_restarts.pop_front();
    }
    if recent_restarts.len() >= SCREEN_STREAM_STOP_RESTART_LIMIT {
        return ScreenStreamStopDisposition::Fail(format!(
            "ScreenCaptureKit stream stopped: {} (code {}). Videorc restarted it {} times in the last minute and it stopped again. Select the screen again to retry.",
            stop.reason, stop.code, SCREEN_STREAM_STOP_RESTART_LIMIT
        ));
    }
    recent_restarts.push_back(now);
    ScreenStreamStopDisposition::Restart
}

static SCREEN_STREAM_STOP_RESTARTS: StdMutex<VecDeque<Instant>> = StdMutex::new(VecDeque::new());

impl PreviewScreenShared {
    /// A capture session's store, publishing through the process-wide gate.
    fn new_capture(
        tracker: SurfaceBackingTrackerHandle,
        privacy: Arc<ScreenPrivacyGate>,
        protected: Arc<ProtectedWindows>,
        generation: u64,
    ) -> Self {
        Self {
            frame_store: FrameStore::new_with_surface_backing_tracker(1, tracker),
            privacy,
            protected: CaptureFilterGate::new(protected),
            privacy_cursor: ScreenPrivacyCursor::opened_now(),
            #[cfg(target_os = "windows")]
            d3d11_privacy_cursor: ScreenPrivacyCursor::opened_now(),
            capture_generation: generation,
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn with_privacy(privacy: Arc<ScreenPrivacyGate>) -> Self {
        Self {
            privacy,
            ..Self::default()
        }
    }

    /// The store as its capture and its readers share it, known to the gate
    /// from here on: a hide covers it whether or not it is installed yet.
    fn into_shared(self) -> Arc<StdMutex<Self>> {
        let gate = Arc::clone(&self.privacy);
        let shared = Arc::new(StdMutex::new(self));
        let weak: std::sync::Weak<StdMutex<Self>> = Arc::downgrade(&shared);
        gate.register_store(weak);
        shared
    }
}

// ---------------------------------------------------------------------------
// Plan 210 S7: Hide screen, held at the source
// ---------------------------------------------------------------------------

/// The one way a CPU-bytes publish point (Linux PipeWire, the Windows FFmpeg
/// and WGC readback paths, the test publisher) puts a frame in the store.
/// Visible, it publishes; hidden, it publishes the frosted still once per
/// hide and holds every later live frame; after a Show it holds what `time`
/// cannot prove is from after it ([`admit_screen_frame_at`]). `captured_at`
/// is the store's frame-age stamp. Returns a buffer for the caller's next
/// frame (the one it held last, when it fits). macOS publishes through
/// ScreenCaptureKit's own callback, so its production build has no caller.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "windows", test)),
    allow(dead_code)
)]
fn publish_gated_bgra_frame_at(
    guard: &mut PreviewScreenShared,
    sequence: u64,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    captured_at: Instant,
    time: ScreenFrameTime,
) -> Vec<u8> {
    let frame_len = bytes.len();
    let generation = guard.capture_generation;
    guard.newest_frame_lost = false;
    match admit_screen_frame_at(guard.privacy.view(), &mut guard.privacy_cursor, time) {
        ScreenFrameAdmission::Publish => {
            guard.held_live = None;
            guard.show_pending_since = None;
            guard.frame_store.publish_with_metadata(
                sequence,
                width,
                height,
                PreviewScreenPixelFormat::Bgra8,
                (),
                captured_at,
                bytes,
            );
            guard.latest_frame_generation = generation;
            guard.frame_store.checkout_overwrite_buffer(frame_len)
        }
        ScreenFrameAdmission::Frost => {
            let still = hidden_still_bgra(width, height);
            publish_cpu_still(
                guard,
                sequence,
                width,
                height,
                still,
                captured_at,
                generation,
            );
            hold_live_frame(
                guard,
                HeldLiveFrame {
                    width,
                    height,
                    bytes,
                    generation,
                    ..HeldLiveFrame::default()
                },
            );
            guard.frame_store.checkout_overwrite_buffer(frame_len)
        }
        ScreenFrameAdmission::Hold => {
            note_hidden_still_current(guard, captured_at);
            let previous = hold_live_frame(
                guard,
                HeldLiveFrame {
                    width,
                    height,
                    bytes,
                    generation,
                    ..HeldLiveFrame::default()
                },
            );
            match previous.map(|held| held.bytes) {
                Some(buffer) if buffer.len() == frame_len => buffer,
                _ => guard.frame_store.checkout_overwrite_buffer(frame_len),
            }
        }
    }
}

/// Test-only: [`publish_gated_bgra_frame_at`] for a frame the capture dated
/// at `captured_at` (the fixture publisher's frames carry their time).
#[cfg(test)]
fn publish_gated_bgra_frame(
    guard: &mut PreviewScreenShared,
    sequence: u64,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    captured_at: Instant,
) -> Vec<u8> {
    publish_gated_bgra_frame_at(
        guard,
        sequence,
        width,
        height,
        bytes,
        captured_at,
        ScreenFrameTime::Captured(captured_at),
    )
}

/// The picture kept while hidden may not be the screen any more: it is never
/// put on air (plan 210 D8). The still that stays after a Show is then not
/// the screen either, so the capture vouches for nothing until its next frame
/// ([`note_picture_current`]).
fn forget_kept_picture(guard: &mut PreviewScreenShared) {
    if guard.held_live.take().is_some() {
        guard.newest_frame_lost = true;
    }
}

/// The Notes gate (`protected_windows`) for one frame, before Hide screen's.
/// A frame it drops still says the screen changed, so the picture kept while
/// hidden is no longer the screen: it goes too. An idle callback after the
/// Show would otherwise put a picture of the hidden span back on air, as
/// "nothing changed since" (plan 210 D8). The still stays for the next frame.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn admit_past_protected_windows(
    guard: &mut PreviewScreenShared,
    captured_at: Instant,
    now: Instant,
    answer: Option<&Answer>,
) -> FrameVerdict {
    let verdict = guard.protected.admit(captured_at, now, answer);
    if verdict != FrameVerdict::Publish {
        forget_kept_picture(guard);
    }
    verdict
}

fn hold_live_frame(guard: &mut PreviewScreenShared, frame: HeldLiveFrame) -> Option<HeldLiveFrame> {
    guard.privacy_held_frames = guard.privacy_held_frames.saturating_add(1);
    guard.held_live.replace(frame)
}

/// The still as a frame of its own, for a reader that holds a picture no
/// store covers any more (the compositor, a window or display just left).
/// `covered` lends its size and sequence; the time is now, so nothing that
/// tells frames apart by them takes the still for the picture it covers.
pub(crate) fn hidden_still_frame(
    covered: &FrameHandle<PreviewScreenPixelFormat>,
) -> FrameHandle<PreviewScreenPixelFormat> {
    let mut store = PreviewScreenShared::default();
    publish_cpu_still(
        &mut store,
        covered.sequence,
        covered.width,
        covered.height,
        hidden_still_bgra(covered.width, covered.height),
        Instant::now(),
        0,
    );
    store
        .frame_store
        .latest()
        .expect("the still was just published")
}

/// The frosted still into the CPU store: the bytes always, and on macOS an
/// IOSurface of the same pixels so the Metal path keeps its zero-copy import.
fn publish_cpu_still(
    guard: &mut PreviewScreenShared,
    sequence: u64,
    width: u32,
    height: u32,
    still: Vec<u8>,
    captured_at: Instant,
    generation: u64,
) {
    #[cfg(target_os = "macos")]
    let surface = crate::screen_privacy::macos::create_bgra_iosurface(width, height, &still);
    #[cfg(not(target_os = "macos"))]
    let surface: Option<RetainedIoSurface> = None;
    let handle = guard.frame_store.publish_with_source_handles(
        sequence,
        width,
        height,
        PreviewScreenPixelFormat::Bgra8,
        captured_at,
        still,
        surface,
        None,
    );
    guard.still_identity = Some(handle.storage_identity());
    guard.latest_frame_generation = generation;
}

/// The hide RPC's synchronous half for the CPU store: frost whatever is
/// published now, so a static screen (no new frame coming) can't keep its
/// live picture in the store. The capture's next frame then holds. Returns
/// whether a still was published here.
fn frost_cpu_store_now(guard: &mut PreviewScreenShared) -> bool {
    let view = guard.privacy.view();
    if !view.hidden {
        return false;
    }
    let Some(frame) = guard.frame_store.latest() else {
        // Nothing published yet: the first frame frosts itself at the
        // publish point (a fresh cursor), so there is nothing to cover.
        return false;
    };
    if admit_screen_frame(view, &mut guard.privacy_cursor) != ScreenFrameAdmission::Frost {
        return false;
    }
    let (width, height) = (frame.width, frame.height);
    // A hide again before the previous show was confirmed: the store still
    // shows that still, and the live picture already waits in `held_live`.
    let covering_a_still = Some(frame.storage_identity()) == guard.still_identity;
    let still = hidden_still_bgra(width, height);
    guard.frames_captured = guard.frames_captured.saturating_add(1);
    let sequence = guard.frames_captured;
    // The still carries the CURRENT capture generation, not the covered
    // frame's. They differ only while a swap is in flight (plan 210 S3: the
    // completion stamped the next generation and the next target's first
    // frame hasn't arrived). Every leg draws only frames of the generation
    // its scene adopted, so a still under the previous generation would
    // leave the previous window's last live frame on air under "Screen
    // hidden" until the show, and the swap's first-frame wait would time
    // out into a restart. Under the current generation the program cuts to
    // the frost and the swap completes on it; the next target's first frame
    // then holds (one still per hide). The covered frame is held under its
    // own generation, so a show before that first frame publishes it only
    // to a scene still naming its window.
    let still_generation = guard.capture_generation;
    let held_generation = guard.latest_frame_generation;
    publish_cpu_still(
        guard,
        sequence,
        width,
        height,
        still,
        Instant::now(),
        still_generation,
    );
    // The live picture stays private for the show.
    if !covering_a_still {
        guard.held_live = Some(HeldLiveFrame {
            width,
            height,
            bytes: frame.bytes.clone(),
            generation: held_generation,
            source_iosurface: frame.source_iosurface.clone(),
            source_pixel_buffer: frame.source_pixel_buffer.clone(),
            content: frame.content(),
        });
    }
    guard.show_pending_since = None;
    true
}

/// A complete picture the capture delivered but nobody can use: the stored
/// one is no longer the newest, nor is the one kept while hidden.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn lose_screen_frame(shared: &StdMutex<PreviewScreenShared>) {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.dropped_frames = guard.dropped_frames.saturating_add(1);
    guard.held_live = None;
    guard.newest_frame_lost = true;
}

/// A picture [`frame_capture_generation`] discarded. Before the next target
/// began it may have been the running target's newest; after that it is a
/// straggler of the one before and says nothing about the picture stored.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn note_discarded_swap_frame(guard: &mut PreviewScreenShared) {
    if guard
        .swap_attribution
        .is_some_and(|swap| guard.capture_generation != swap.next_generation)
    {
        guard.held_live = None;
        guard.newest_frame_lost = true;
    }
}

/// The show RPC's half for the CPU store: publish the held live frame at
/// once, unless the capture already published a newer live one.
fn release_cpu_store_now(guard: &mut PreviewScreenShared) -> bool {
    if guard.privacy.view().hidden {
        return false;
    }
    let Some(held) = guard.held_live.take() else {
        return false;
    };
    let store_shows_still = guard
        .frame_store
        .latest()
        .is_some_and(|frame| Some(frame.storage_identity()) == guard.still_identity);
    if !store_shows_still {
        return false;
    }
    guard.frames_captured = guard.frames_captured.saturating_add(1);
    let sequence = guard.frames_captured;
    let generation = held.generation;
    guard.frame_store.publish_placed_with_source_handles(
        sequence,
        held.width,
        held.height,
        PreviewScreenPixelFormat::Bgra8,
        Instant::now(),
        held.bytes,
        held.source_iosurface,
        held.source_pixel_buffer,
        held.content,
    );
    guard.latest_frame_generation = generation;
    guard.still_identity = None;
    guard.show_pending_since = None;
    true
}

/// Plan 210 D8, the Show edge: the capture proved, with a callback taken at
/// `evidence_at`, that nothing changed since its last frame. When that
/// moment is after the Show, the held frame is the screen as it is now, not
/// as it was while hidden, and is published. Anything earlier, or the Show's
/// own clock reading, proves nothing: the still stays (the covered frame
/// wins). Returns the
/// time the show waited, when this published the held frame.
fn confirm_cpu_store_current(
    guard: &mut PreviewScreenShared,
    evidence_at: Instant,
) -> Option<Duration> {
    let view = guard.privacy.view();
    if view.hidden || guard.held_live.is_none() {
        return None;
    }
    if view.shown_at.is_none_or(|shown_at| evidence_at <= shown_at) {
        return None;
    }
    let waited = guard
        .show_pending_since
        .map(|since| since.elapsed())
        .unwrap_or_default();
    release_cpu_store_now(guard).then_some(waited)
}

/// The picture in the store is what its source shows at `evidence_at`: the
/// Preview's delay is measured from here. Only for a picture of the running
/// target, and never while a swap to the next target is in flight (the word
/// may be about either), nor when the newest picture was lost. While hidden
/// a lost picture doesn't matter: the still is the right one.
///
/// A swap counts as over once the next target's generation began. Its
/// [`SwapAttribution`] lives on for some frames, which a still window never
/// sends.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", test)),
    allow(dead_code)
)]
fn note_picture_current(guard: &mut PreviewScreenShared, evidence_at: Instant) {
    let swap_in_flight = guard
        .swap_attribution
        .is_some_and(|swap| guard.capture_generation != swap.next_generation);
    if swap_in_flight
        || guard.latest_frame_generation != guard.capture_generation
        || (guard.newest_frame_lost && !guard.privacy.view().hidden)
    {
        return;
    }
    guard.confirmed_current_at = guard.confirmed_current_at.max(Some(evidence_at));
}

/// A live frame held back while hidden: the capture runs, and the still is
/// the right picture. A screen that keeps moving sends no idle callback to
/// say so. A frame held back after a Show says nothing: the still waits then.
fn note_hidden_still_current(guard: &mut PreviewScreenShared, evidence_at: Instant) {
    if guard.privacy.view().hidden {
        note_picture_current(guard, evidence_at);
    }
}

/// A capture callback that carried no frame: nothing changed on the screen
/// at `evidence_at` since the last one. A show waiting on that proof
/// publishes ([`confirm_cpu_store_current`]).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn confirm_screen_current_at(shared: &Arc<StdMutex<PreviewScreenShared>>, evidence_at: Instant) {
    let mut guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    note_picture_current(&mut guard, evidence_at);
    if guard.held_live.is_none() {
        return;
    }
    if let Some(waited) = confirm_cpu_store_current(&mut guard, evidence_at) {
        drop(guard);
        tracing::info!(
            "[hide-screen] show published the held picture after {} ms, once the capture confirmed it unchanged after the show",
            waited.as_millis()
        );
    }
}

#[cfg(target_os = "windows")]
fn hold_live_d3d11_frame(
    guard: &mut PreviewScreenShared,
    frame: HeldLiveFrame,
) -> Option<HeldLiveFrame> {
    guard.privacy_held_frames = guard.privacy_held_frames.saturating_add(1);
    guard.held_live_d3d11.replace(frame)
}

/// The frosted still of a WGC texture into the texture store, and into the
/// CPU store when that one has no still for this span yet. When the still
/// can't be built, the texture store is emptied: no frame beats a live one.
///
/// `cpu_still` is the still `screen.hide` just published to the CPU store,
/// of this texture's size. Its pixels become the texture still as they are:
/// frosting the texture again (a GPU readback and a second blur) held the
/// capture lock another 35–82 ms, and the D3D11 media loop, which reads the
/// still through `try_lock`, drew black ticks until the lock was released.
#[cfg(target_os = "windows")]
fn frost_d3d11_texture_into_store(
    guard: &mut PreviewScreenShared,
    sequence: u64,
    texture: &RetainedD3D11Texture,
    captured_at: Instant,
    cpu_still: Option<&FrameHandle<PreviewScreenPixelFormat>>,
) {
    let built = match cpu_still {
        Some(still) => crate::screen_privacy::d3d11::create_bgra_texture(
            texture,
            still.width,
            still.height,
            &still.bytes,
        )
        .map(|texture| (still.width, still.height, texture, None)),
        None => crate::screen_privacy::d3d11::still_texture(texture)
            .map(|(width, height, still, frosted)| (width, height, still, Some(frosted))),
    };
    match built {
        Ok((width, height, still, frosted)) => {
            guard.d3d11_frame_store.publish_with_d3d11_texture(
                sequence,
                width,
                height,
                PreviewScreenPixelFormat::Bgra8,
                captured_at,
                Vec::new(),
                still,
            );
            // A reused still is already the CPU store's still for this span.
            if let Some(frosted) = frosted
                && admit_screen_frame(guard.privacy.view(), &mut guard.privacy_cursor)
                    == ScreenFrameAdmission::Frost
            {
                let generation = guard.capture_generation;
                publish_cpu_still(
                    guard,
                    sequence,
                    width,
                    height,
                    frosted,
                    captured_at,
                    generation,
                );
            }
        }
        Err(error) => {
            guard.d3d11_frame_store.retire();
            let message = format!(
                "Hide screen could not build the D3D11 still ({error}); the texture store was emptied"
            );
            tracing::error!(error = %error, "{message}");
            guard.last_error = Some(message);
        }
    }
}

/// The chosen monitor changed its place on the desktop (W141). A picture
/// published shortly before that was noticed can already be another
/// monitor's, and every reader keeps the last picture it got until the new
/// capture's first one, so no screen (black) takes its place. An older
/// picture stays: it is from before the change. Whether one was withdrawn.
#[cfg(any(target_os = "windows", test))]
fn withdraw_unproven_picture(guard: &mut PreviewScreenShared, noticed_at: Instant) -> bool {
    let unproven = |frame: &FrameHandle<PreviewScreenPixelFormat>| {
        noticed_at.saturating_duration_since(frame.captured_at)
            < crate::windows_displays::STAND_STILL
    };
    let mut withdrawn = false;
    #[cfg(target_os = "windows")]
    if !guard.privacy.view().hidden
        && let Some(frame) = guard.d3d11_frame_store.latest().filter(unproven)
    {
        withdrawn = true;
        let (width, height) = (frame.width, frame.height);
        let texture = frame.source_d3d11_texture.as_ref().and_then(|texture| {
            crate::screen_privacy::d3d11::create_bgra_texture(
                texture,
                width,
                height,
                &black_bgra(vec![0; width as usize * height as usize * 4]),
            )
            .ok()
        });
        if let Some(texture) = texture {
            guard.frames_captured = guard.frames_captured.saturating_add(1);
            guard.d3d11_frame_store.publish_with_d3d11_texture(
                guard.frames_captured,
                width,
                height,
                PreviewScreenPixelFormat::Bgra8,
                noticed_at,
                Vec::new(),
                texture,
            );
        } else {
            guard.d3d11_frame_store.retire();
        }
    }
    if let Some(frame) = guard.frame_store.latest().filter(unproven) {
        withdrawn = true;
        let (width, height, len) = (frame.width, frame.height, frame.bytes.len());
        drop(frame);
        guard.frames_captured = guard.frames_captured.saturating_add(1);
        let sequence = guard.frames_captured;
        let bytes = black_bgra(guard.frame_store.checkout_overwrite_buffer(len));
        publish_gated_bgra_frame_at(
            guard,
            sequence,
            width,
            height,
            bytes,
            noticed_at,
            ScreenFrameTime::Captured(noticed_at),
        );
    }
    withdrawn
}

#[cfg(any(target_os = "windows", test))]
fn black_bgra(mut bytes: Vec<u8>) -> Vec<u8> {
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[0, 0, 0, 255]);
    }
    bytes
}

/// [`frost_d3d11_store_now`] right after [`frost_cpu_store_now`], which
/// answered `cpu`. The texture still reuses the CPU still's pixels when the
/// sizes match, so the lock is held for one frost, not two.
#[cfg(target_os = "windows")]
fn frost_d3d11_store_like_cpu(guard: &mut PreviewScreenShared, cpu: bool) -> bool {
    let cpu_still = guard
        .frame_store
        .latest()
        .filter(|still| cpu && Some(still.storage_identity()) == guard.still_identity);
    frost_d3d11_store_now(guard, cpu_still.as_ref())
}

#[cfg(target_os = "windows")]
fn frost_d3d11_store_now(
    guard: &mut PreviewScreenShared,
    cpu_still: Option<&FrameHandle<PreviewScreenPixelFormat>>,
) -> bool {
    let view = guard.privacy.view();
    if !view.hidden {
        return false;
    }
    let Some(frame) = guard.d3d11_frame_store.latest() else {
        return false;
    };
    let Some(texture) = frame.source_d3d11_texture.clone() else {
        return false;
    };
    if admit_screen_frame(view, &mut guard.d3d11_privacy_cursor) != ScreenFrameAdmission::Frost {
        return false;
    }
    guard.frames_captured = guard.frames_captured.saturating_add(1);
    let sequence = guard.frames_captured;
    // Read before the still moves the store to the current generation: a
    // hide during an in-flight swap keeps the covered frame under its own.
    let held_generation = guard.latest_frame_generation;
    let cpu_still = cpu_still.filter(|still| {
        (still.width, still.height) == (frame.width, frame.height)
            && still.bytes.len() == still.width as usize * still.height as usize * 4
    });
    frost_d3d11_texture_into_store(guard, sequence, &texture, Instant::now(), cpu_still);
    // Plan 210 D8: only that a live frame is held; its texture is never put
    // back on air (the next trusted frame replaces the still), so it is not
    // kept and its capture slot goes back to the pool.
    guard.held_live_d3d11 = Some(HeldLiveFrame {
        width: frame.width,
        height: frame.height,
        generation: held_generation,
        ..HeldLiveFrame::default()
    });
    true
}

/// `screen.hide`: cover every capture's stores now, installed or still being
/// started or swapped in. The gate is already hidden, so a frame arriving
/// before this frosts itself and this finds nothing left to do; a frame
/// arriving after it holds. Either way exactly one still per store per hide.
/// Takes each store's own lock and nothing else, so no start, stop or slow
/// disk holds it up. Blocking work (a still is built): not for an async
/// worker.
pub fn hold_screen_now(state: &AppState) -> bool {
    cover_stores(&state.screen_privacy)
}

fn cover_stores(gate: &ScreenPrivacyGate) -> bool {
    let mut covered = false;
    for store in gate.stores() {
        covered |= store.cover_if_hidden();
    }
    covered
}

/// `screen.show`: the gate is open, and nothing restarts. Plan 210 D8: the
/// picture held while hidden was captured while hidden, so it is never put
/// back on air here. The still stays until the capture hands over a frame it
/// can trust is from after the Show ([`admit_screen_frame_at`]), or, on
/// macOS, proves the held picture is still the screen after it (an idle
/// callback, [`confirm_cpu_store_current`]). Returns whether a held picture
/// waits for that.
pub fn release_screen_now(state: &AppState) -> bool {
    let mut waits = false;
    for store in state.screen_privacy.stores() {
        waits |= store.release_if_shown();
    }
    waits
}

impl crate::screen_privacy::ScreenPrivacyStore for StdMutex<PreviewScreenShared> {
    fn cover_if_hidden(&self) -> bool {
        let started = Instant::now();
        let mut guard = self.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let locked = started.elapsed();
        let cpu = frost_cpu_store_now(&mut guard);
        let cpu_done = started.elapsed();
        #[cfg(target_os = "windows")]
        let texture = frost_d3d11_store_like_cpu(&mut guard, cpu);
        #[cfg(not(target_os = "windows"))]
        let texture = false;
        drop(guard);
        // Issue #1329: the capture and every leg wait on this lock while the
        // stills are built, so the hide's cost on air is this span.
        tracing::info!(
            "[hide-screen] covered the stores in {} ms (lock {} ms, cpu still {} ms: {}, texture still {} ms: {})",
            started.elapsed().as_millis(),
            locked.as_millis(),
            (cpu_done - locked).as_millis(),
            cpu,
            (started.elapsed() - cpu_done).as_millis(),
            texture
        );
        cpu || texture
    }

    fn release_if_shown(&self) -> bool {
        let mut guard = self.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.privacy.view().hidden {
            return false;
        }
        let cpu = guard.held_live.is_some();
        #[cfg(target_os = "windows")]
        let texture = guard.held_live_d3d11.is_some();
        #[cfg(not(target_os = "windows"))]
        let texture = false;
        if cpu || texture {
            guard.show_pending_since = Some(Instant::now());
        }
        cpu || texture
    }
}

#[derive(Debug, Default)]
struct ScreenCaptureTimingWindow {
    last_callback_at: Option<Instant>,
    callback_gap_ms: Vec<f64>,
    pixel_buffer_lock_ms: Vec<f64>,
    row_copy_ms: Vec<f64>,
    publish_ms: Vec<f64>,
    frame_bytes: u64,
}

impl ScreenCaptureTimingWindow {
    fn record_callback_at(&mut self, now: Instant) {
        if let Some(previous) = self.last_callback_at.replace(now) {
            push_timing_sample(
                &mut self.callback_gap_ms,
                now.duration_since(previous).as_secs_f64() * 1000.0,
            );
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

    fn snapshot(&self) -> PreviewScreenCaptureTimingStats {
        PreviewScreenCaptureTimingStats {
            capture_gap_p95_ms: percentile(&self.callback_gap_ms, 95),
            capture_gap_max_ms: max_sample(&self.callback_gap_ms),
            pixel_buffer_lock_p95_ms: percentile(&self.pixel_buffer_lock_ms, 95),
            row_copy_p95_ms: percentile(&self.row_copy_ms, 95),
            publish_p95_ms: percentile(&self.publish_ms, 95),
            frame_bytes: self.frame_bytes,
            capture_queue_depth: PREVIEW_SCREEN_CAPTURE_QUEUE_DEPTH,
        }
    }
}

fn push_timing_sample(samples: &mut Vec<f64>, value: f64) {
    if !value.is_finite() {
        return;
    }
    if samples.len() >= PREVIEW_SCREEN_TIMING_WINDOW {
        samples.remove(0);
    }
    samples.push(value);
}

fn percentile(samples: &[f64], p: u32) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let clamped = p.min(100) as f64 / 100.0;
    let index = ((sorted.len() - 1) as f64 * clamped).round() as usize;
    sorted.get(index).copied()
}

fn max_sample(samples: &[f64]) -> Option<f64> {
    samples.iter().copied().reduce(f64::max)
}

fn stable_capture_config_fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn screen_config_fingerprint(
    start_key: &PreviewScreenStartKey,
    include_cursor: bool,
    exclude_current_process_windows: bool,
) -> u64 {
    let encoded = serde_json::to_vec(&(
        &start_key.source_key,
        &start_key.ffmpeg_path,
        &start_key.video,
        start_key.target_fps,
        &start_key.protected_overlay_window_ids,
        include_cursor,
        exclude_current_process_windows,
    ))
    .unwrap_or_default();
    stable_capture_config_fingerprint(&encoded)
}

fn log_screen_generation(
    generation: u64,
    reason: &'static str,
    start_key: &PreviewScreenStartKey,
    include_cursor: bool,
    exclude_current_process_windows: bool,
) {
    let source = match start_key.source_key.kind {
        SourceKind::Window => "window",
        _ => "screen",
    };
    tracing::info!(
        "[capture-generation] source={} generation={} reason={} config={:016x}",
        source,
        generation,
        reason,
        screen_config_fingerprint(start_key, include_cursor, exclude_current_process_windows,),
    );
}

pub fn initial_preview_screen_state() -> PreviewScreenRuntime {
    PreviewScreenRuntime {
        status: idle_status(Some(SCREEN_PREVIEW_IDLE_MESSAGE.to_string())),
        protected_overlay_window_ids: Vec::new(),
        surface_backing_tracker: SurfaceBackingTrackerHandle::default(),
        run_id: None,
        source_key: None,
        starting: None,
        starting_layout_intent_id: None,
        start_generation: 0,
        active_generation: None,
        failed_recovery_retry: None,
        transition_gate: Arc::new(tokio::sync::Mutex::new(())),
        transition_sequence: 0,
        transition_order: Arc::new(PreviewScreenTransitionOrder::default()),
        native_supervisor: Arc::new(tokio::sync::Mutex::new(
            PreviewScreenNativeSupervisor::default(),
        )),
        active: None,
        poll_task: None,
        startup_phase: None,
        consent_cancel: None,
        capture_ended: None,
        last_start: None,
    }
}

pub async fn start_preview_screen(
    state: AppState,
    params: PreviewScreenStartParams,
) -> PreviewScreenStatus {
    start_preview_screen_with_restart_signal(state, params, None, None, None, false)
        .await
        .status
}

/// The live-layout deadline starts only after the old capture thread is fully
/// retired. Discovery and first-frame readiness get their whole source budget;
/// the bounded ScreenCaptureKit stop is accounted for separately.
pub(crate) async fn start_preview_screen_for_live_switch(
    state: AppState,
    params: PreviewScreenStartParams,
    restart_ready: oneshot::Sender<()>,
    layout_intent_id: u64,
    admission_ready: oneshot::Sender<Option<PreviewScreenStartingIdentity>>,
) -> PreviewScreenLayoutStart {
    start_preview_screen_with_restart_signal(
        state,
        params,
        Some(restart_ready),
        Some(layout_intent_id),
        Some(admission_ready),
        false,
    )
    .await
}

async fn start_preview_screen_with_restart_signal(
    state: AppState,
    params: PreviewScreenStartParams,
    mut restart_ready: Option<oneshot::Sender<()>>,
    layout_intent_id: Option<u64>,
    mut admission_ready: Option<oneshot::Sender<Option<PreviewScreenStartingIdentity>>>,
    monitor_returned: bool,
) -> PreviewScreenLayoutStart {
    #[cfg(test)]
    if matches!(
        params
            .sources
            .screen_id
            .as_deref()
            .or(params.sources.window_id.as_deref()),
        Some("screen:screencapturekit:4294967294" | "window:screencapturekit:4294967293")
    ) {
        if preview_screen_frame_source(&state).await.is_none() {
            let generation = state
                .preview_screen
                .lock()
                .await
                .start_generation
                .wrapping_add(1);
            let selected = params
                .sources
                .window_id
                .as_deref()
                .or(params.sources.screen_id.as_deref())
                .unwrap();
            test_install_live_screen_generation(&state, selected, generation, 1, &params.video)
                .await;
        }
        signal_screen_restart_ready(&mut restart_ready);
        signal_screen_layout_admission(&mut admission_ready, None);
        return PreviewScreenLayoutStart::without_admission(preview_screen_status(&state).await);
    }
    if state.process_shutdown_requested() {
        signal_screen_restart_ready(&mut restart_ready);
        signal_screen_layout_admission(&mut admission_ready, None);
        return PreviewScreenLayoutStart::without_admission(screen_start_rejected_for_shutdown(
            preview_screen_status(&state).await,
        ));
    }
    if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
        signal_screen_restart_ready(&mut restart_ready);
        signal_screen_layout_admission(&mut admission_ready, None);
        return PreviewScreenLayoutStart::without_admission(preview_screen_status(&state).await);
    }
    let Some(source) = selected_screen_source(&params) else {
        let status =
            status_for_missing_source(None, None, "No screen or window source is selected.");
        if layout_intent_id.is_none() {
            let _ = stop_preview_screen(&state).await;
            set_screen_status(&state, status.clone()).await;
        }
        signal_screen_restart_ready(&mut restart_ready);
        signal_screen_layout_admission(&mut admission_ready, None);
        return PreviewScreenLayoutStart::without_admission(status);
    };

    let target_fps = params.video.fps.clamp(1, 120);
    let include_cursor = true;
    // OBS-parity default: capture EVERYTHING on the display, including Videorc
    // itself (the preview-tunnel effect is expected behavior in every streaming
    // tool). The exclusion flag remains available for smoke/diagnostic runs, but
    // hiding windows from the user's recording is never a product default — it
    // already cost a real stream a browser window whose tab title matched the
    // old name heuristic.
    let exclude_current_process_windows = false;
    let protected_overlay_window_ids =
        normalized_protected_overlay_window_ids(params.protected_overlay_window_ids.clone());
    state
        .protected_windows
        .carried(&protected_overlay_window_ids);
    if let Some(window_id) = source.window_id
        && (protected_overlay_window_ids.contains(&window_id)
            || state.protected_windows.ids().contains(&window_id))
    {
        let status = status_for_missing_source(
            Some(source.source_id),
            Some(source.source_kind),
            "This Videorc window is hidden from capture and cannot be selected as a capture source.",
        );
        if layout_intent_id.is_none() {
            let _ = stop_preview_screen(&state).await;
            set_screen_status(&state, status.clone()).await;
        }
        signal_screen_restart_ready(&mut restart_ready);
        signal_screen_layout_admission(&mut admission_ready, None);
        return PreviewScreenLayoutStart::without_admission(status);
    }

    // Admission is deliberately separate from physical transition ownership.
    // Native work is queued while this brief guard is held, then continues in
    // a detached FIFO worker even if the caller is cancelled.
    let transition = acquire_preview_screen_transition(&state).await;
    let source_key = source_key_for_source(&source);
    let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path.clone());
    let start_key = PreviewScreenStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: ffmpeg_path.clone(),
        video: params.video.clone(),
        target_fps,
        protected_overlay_window_ids: protected_overlay_window_ids.clone(),
    };
    let starting = PreviewScreenStatus {
        state: PreviewScreenState::Starting,
        source_id: Some(source.source_id.clone()),
        source_kind: Some(source.source_kind.clone()),
        target_fps,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        include_cursor,
        exclude_current_process_windows,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string()),
        matched_protected_window_ids: None,
    };
    let start_lease = match begin_screen_start_for(
        &state,
        start_key.clone(),
        starting,
        layout_intent_id,
        monitor_returned,
    )
    .await
    {
        PreviewScreenStartRegistration::JoinExisting {
            admitted_starting_identity,
        } => {
            signal_screen_layout_admission(
                &mut admission_ready,
                admitted_starting_identity.clone(),
            );
            signal_screen_restart_ready(&mut restart_ready);
            drop(transition);
            return PreviewScreenLayoutStart {
                status: wait_for_screen_start(&state, &start_key).await,
                admitted_starting_identity,
            };
        }
        PreviewScreenStartRegistration::Reused {
            status,
            exclusion_update,
        } => {
            signal_screen_layout_admission(&mut admission_ready, None);
            signal_screen_restart_ready(&mut restart_ready);
            drop(transition);
            let status = match exclusion_update {
                Some(protected_overlay_window_ids) => {
                    apply_reused_screen_exclusion(&state, protected_overlay_window_ids, status)
                        .await
                }
                None => status,
            };
            return PreviewScreenLayoutStart::without_admission(status);
        }
        PreviewScreenStartRegistration::RejectedSuperseded(status)
        | PreviewScreenStartRegistration::RejectedShutdown(status) => {
            signal_screen_layout_admission(&mut admission_ready, None);
            signal_screen_restart_ready(&mut restart_ready);
            drop(transition);
            return PreviewScreenLayoutStart::without_admission(status);
        }
        PreviewScreenStartRegistration::Started { lease, transition } => (lease, transition),
    };
    let (start_lease, transition_ticket) = start_lease;

    log_screen_generation(
        start_lease.generation,
        "normal-start",
        &start_key,
        include_cursor,
        exclude_current_process_windows,
    );
    let admitted_starting_identity =
        layout_intent_id.map(|layout_intent_id| PreviewScreenStartingIdentity {
            source_key: start_lease.key.source_key.clone(),
            generation: start_lease.generation,
            layout_intent_id: Some(layout_intent_id),
        });
    let completion = queue_registered_preview_screen(
        state.clone(),
        PreparedScreenStart {
            source,
            ffmpeg_path,
            target_fps,
            include_cursor,
            exclude_current_process_windows,
            source_key,
            params,
            lease: start_lease,
            layout_intent_id,
            transition: transition_ticket,
            restart_ready,
            recovery: None,
        },
    );
    signal_screen_layout_admission(&mut admission_ready, admitted_starting_identity.clone());
    drop(transition);
    PreviewScreenLayoutStart {
        status: await_screen_transition_completion(&state, completion).await,
        admitted_starting_identity,
    }
}

fn queue_registered_preview_screen(
    state: AppState,
    prepared: PreparedScreenStart,
) -> oneshot::Receiver<PreviewScreenStatus> {
    let source_transition_guard = state.source_transition_fence.begin();
    let ticket = prepared.transition.sequence;
    let order = Arc::clone(&prepared.transition.order);
    let native_supervisor = Arc::clone(&prepared.transition.native_supervisor);
    let panic_lease = prepared.lease.clone();
    let panic_recovery = prepared.recovery.clone();
    let panic_status = failed_status(
        Some(prepared.source.source_id.clone()),
        Some(prepared.source.source_kind.clone()),
        prepared.target_fps,
        prepared.include_cursor,
        prepared.exclude_current_process_windows,
        "Native screen transition panicked after capture ownership was registered.".to_string(),
    );
    let (completion_tx, completion_rx) = oneshot::channel();
    let supervisor_state = state.clone();
    state.spawn_process_task(async move {
        let _source_transition_guard = source_transition_guard;
        wait_for_screen_transition_turn(&order, ticket).await;
        let turn = PreviewScreenTransitionTurn::new(Arc::clone(&order), ticket);
        let status = {
            let mut supervisor = native_supervisor.lock().await;
            match std::panic::AssertUnwindSafe(execute_registered_preview_screen(
                &supervisor_state,
                &mut supervisor,
                prepared,
            ))
            .catch_unwind()
            .await
            {
                Ok(status) => status,
                Err(_) => {
                    retire_panicked_screen_generation(
                        &supervisor_state,
                        &mut supervisor,
                        &panic_lease,
                        panic_status,
                        panic_recovery.as_ref(),
                    )
                    .await
                }
            }
        };
        drop(turn);
        let _ = completion_tx.send(status);
    });
    completion_rx
}

/// Ends the newest capture before its turn to stop comes: its thread gives up
/// what it waits for, a start that has no stream yet opens none, and every
/// picture from here on is dropped.
fn end_screen_capture_now(slot: &mut PreviewScreenRuntime) {
    if let Some(ended) = slot.capture_ended.take() {
        ended.store(true, Ordering::SeqCst);
    }
}

fn allocate_screen_transition_ticket(
    slot: &mut PreviewScreenRuntime,
) -> PreviewScreenTransitionTicket {
    // A start waiting on a person would hold this newer transition (FIFO)
    // until the share dialog closes: end that wait (plan 0010).
    if let Some(consent_cancel) = slot.consent_cancel.take() {
        consent_cancel.store(true, Ordering::SeqCst);
    }
    // A capture that isn't live yet only starts for the pick this transition
    // replaces. A live one may still change its target in place.
    if slot.active.is_none() {
        end_screen_capture_now(slot);
    }
    slot.transition_sequence = slot.transition_sequence.wrapping_add(1).max(1);
    PreviewScreenTransitionTicket {
        sequence: slot.transition_sequence,
        order: Arc::clone(&slot.transition_order),
        native_supervisor: Arc::clone(&slot.native_supervisor),
    }
}

async fn wait_for_screen_transition_turn(order: &PreviewScreenTransitionOrder, ticket: u64) {
    loop {
        let notified = order.notify.notified();
        if order.completed.load(Ordering::Acquire).wrapping_add(1) == ticket {
            return;
        }
        notified.await;
    }
}

fn finish_screen_transition_turn(order: &PreviewScreenTransitionOrder, ticket: u64) {
    order.completed.store(ticket, Ordering::Release);
    order.notify.notify_waiters();
}

async fn await_screen_transition_completion(
    state: &AppState,
    completion: oneshot::Receiver<PreviewScreenStatus>,
) -> PreviewScreenStatus {
    await_screen_transition_completion_with_timeout(
        state,
        completion,
        SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT,
    )
    .await
}

async fn await_screen_transition_completion_with_timeout(
    state: &AppState,
    completion: oneshot::Receiver<PreviewScreenStatus>,
    timeout: Duration,
) -> PreviewScreenStatus {
    match tokio::time::timeout(timeout, completion).await {
        Ok(Ok(status)) => status,
        Ok(Err(_)) => preview_screen_status(state).await,
        Err(_) => delayed_screen_transition_status(state).await,
    }
}

async fn delayed_screen_transition_status(state: &AppState) -> PreviewScreenStatus {
    let status = {
        let mut slot = state.preview_screen.lock().await;
        // A Linux start waiting on its share dialog keeps saying so (plan 0010).
        let consent_phase = slot.startup_phase.is_some_and(|(generation, phase)| {
            generation == slot.start_generation && phase != ScreenStartupPhase::Starting
        });
        if slot.status.state == PreviewScreenState::Starting && !consent_phase {
            slot.status.updated_at = Utc::now().to_rfc3339();
            slot.status.message = Some(
                "Screen transition is still retiring the previous native session; cleanup continues without overlapping capture."
                    .to_string(),
            );
        }
        slot.status.clone()
    };
    state.emit_event("preview.screen.status", status.clone());
    status
}

async fn execute_registered_preview_screen(
    state: &AppState,
    supervisor: &mut PreviewScreenNativeSupervisor,
    prepared: PreparedScreenStart,
) -> PreviewScreenStatus {
    let PreparedScreenStart {
        source,
        ffmpeg_path,
        target_fps,
        include_cursor,
        exclude_current_process_windows,
        source_key,
        params,
        lease: start_lease,
        layout_intent_id,
        transition: _,
        mut restart_ready,
        recovery,
    } = prepared;
    let protected_overlay_window_ids = params.protected_overlay_window_ids.clone();

    if let Err(status) = ensure_registered_preview_screen_start_is_current(
        state,
        &start_lease,
        layout_intent_id,
        recovery.as_ref(),
    )
    .await
    {
        signal_screen_restart_ready(&mut restart_ready);
        return *status;
    }
    publish_screen_starting_status(state, &start_lease).await;

    // Plan 210 S3: another window or display for a running ScreenCaptureKit
    // stream changes the stream's target in place; the compositor holds the
    // previous target's last frame until the next one's first frame. Any
    // refusal falls through to today's stop-then-start, under the same hold.
    #[cfg(target_os = "macos")]
    let swapped = swap_screen_in_place(
        state,
        supervisor,
        ScreenSwapPlan {
            source: &source,
            video: &params.video,
            ffmpeg_path: &ffmpeg_path,
            target_fps,
            include_cursor,
            exclude_current_process_windows,
            source_key: &source_key,
            lease: &start_lease,
            layout_intent_id,
            recovery: recovery.as_ref(),
        },
    )
    .await;
    #[cfg(not(target_os = "macos"))]
    let swapped: Option<PreviewScreenStatus> = None;
    if let Some(status) = swapped {
        signal_screen_restart_ready(&mut restart_ready);
        return status;
    }

    detach_screen_runtime_for_native_transition(state, false).await;
    stop_supervised_screen(supervisor, Some(start_lease.generation), "restart").await;
    signal_screen_restart_ready(&mut restart_ready);
    if let Err(status) = ensure_registered_preview_screen_start_is_current(
        state,
        &start_lease,
        layout_intent_id,
        recovery.as_ref(),
    )
    .await
    {
        return *status;
    }

    let run_id = Uuid::new_v4().to_string();
    let surface_backing_tracker = state
        .preview_screen
        .lock()
        .await
        .surface_backing_tracker
        .clone();
    let shared = PreviewScreenShared::new_capture(
        surface_backing_tracker,
        Arc::clone(&state.screen_privacy),
        Arc::clone(&state.protected_windows),
        start_lease.generation,
    )
    .into_shared();
    let (stop_tx, stop_rx) = std_mpsc::channel();
    let stop_tx = Arc::new(stop_tx);
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .thread_commands = Arc::downgrade(&stop_tx);
    let (startup_tx, startup_rx) = std_mpsc::channel();
    let consent_cancel = Arc::new(AtomicBool::new(false));
    let capture_ended = capture_ended_flag(&shared);
    let thread_shared = Arc::clone(&shared);
    let thread_config = NativeScreenPreviewConfig {
        source_id: source.source_id.clone(),
        source_kind: source.source_kind.clone(),
        display_id: source.display_id,
        window_id: source.window_id,
        ffmpeg_path: ffmpeg_path.clone(),
        video: params.video.clone(),
        include_cursor,
        exclude_current_process_windows,
        protected_overlay_window_ids: protected_overlay_window_ids.clone(),
        consent_cancel: Arc::clone(&consent_cancel),
    };

    // This is the final cancellation-free admission check before native
    // creation. Once the process shutdown latch is visible, a queued start may
    // retire its predecessor but must never create a replacement session.
    let join_handle = loop {
        let mut ownership_slot = state.preview_screen.lock().await;
        let layout_admission = state.lock_layout_source_admission();
        let lease_is_current = ownership_slot.start_generation == start_lease.generation
            && ownership_slot.starting.as_ref() == Some(&start_lease.key);
        let recovery_is_current = recovery
            .as_ref()
            .is_none_or(|recovery| state.capture_recovery_admission_is_current(recovery.epoch));
        let start_is_stale = !screen_layout_start_is_current_locked(
            state,
            &ownership_slot,
            &start_lease,
            layout_intent_id,
        );
        if state.process_shutdown_requested() || !lease_is_current || !recovery_is_current {
            drop(ownership_slot);
            drop(layout_admission);
            if !recovery_is_current {
                return retire_superseded_screen_recovery(
                    state,
                    &start_lease,
                    recovery
                        .as_ref()
                        .expect("stale screen recovery retains admission"),
                )
                .await;
            }
            let status = preview_screen_status(state).await;
            return if state.process_shutdown_requested() {
                screen_start_rejected_for_shutdown(status)
            } else {
                status
            };
        }
        if start_is_stale {
            drop(ownership_slot);
            drop(layout_admission);
            match ensure_screen_layout_start_is_current(state, &start_lease, layout_intent_id).await
            {
                Ok(()) => continue,
                Err(status) => return *status,
            }
        }

        ownership_slot.capture_ended = Some(capture_ended);
        let join_handle = thread::Builder::new()
            .name("videorc-preview-screen".to_string())
            .spawn(move || {
                run_native_screen_preview(thread_config, thread_shared, stop_rx, startup_tx)
            });
        drop(ownership_slot);
        drop(layout_admission);
        break join_handle;
    };

    let join_handle = match join_handle {
        Ok(join_handle) => join_handle,
        Err(error) => {
            let status = failed_status(
                Some(source.source_id),
                Some(source.source_kind),
                target_fps,
                include_cursor,
                exclude_current_process_windows,
                format!("Could not start screen preview thread: {error}"),
            );
            if set_screen_status_for_start(
                state,
                &start_lease,
                status.clone(),
                recovery.as_ref().map(|recovery| recovery.epoch),
            )
            .await
            {
                acquire_preview_screen_source(
                    state,
                    source_key,
                    SourceLifecycleStatus::Failed,
                    SourceIdentityConfidence::Exact,
                )
                .await;
                return status;
            }
            return screen_start_fallback_status(state, &start_lease, recovery.as_ref()).await;
        }
    };
    // From the first instruction after spawn succeeds, the persistent
    // supervisor owns both the stop sender and the join handle. The transition
    // panic boundary below can therefore always stop and join this generation.
    supervisor.active = Some(OwnedNativeScreenPreviewThread {
        stop_tx,
        join_handle: Some(join_handle),
    });

    let startup = await_native_screen_startup(
        state,
        &start_lease,
        startup_rx,
        &consent_cancel,
        ScreenStartupPhase::deadline,
    )
    .await;

    match startup {
        NativeScreenStartup::Live {
            native_width,
            native_height,
            requested_width,
            requested_height,
            width,
            height,
            selected_fps,
            message,
        } => {
            let initial_frame = {
                let guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (
                    guard.frames_captured,
                    guard.dropped_frames,
                    guard.source_fps,
                    guard.frame_store.latest(),
                    latest_d3d11_frame(&guard),
                )
            };
            let mut status = PreviewScreenStatus {
                state: PreviewScreenState::Live,
                source_id: Some(source.source_id.clone()),
                source_kind: Some(source.source_kind.clone()),
                target_fps,
                width: Some(width),
                height: Some(height),
                native_width: Some(native_width),
                native_height: Some(native_height),
                requested_width: Some(requested_width),
                requested_height: Some(requested_height),
                actual_width: None,
                actual_height: None,
                iosurface_available: None,
                d3d11_texture_available: None,
                source_fps: Some(selected_fps),
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                include_cursor,
                exclude_current_process_windows,
                updated_at: Utc::now().to_rfc3339(),
                message,
                // Neon review 2: what the new filter matched, from the start.
                matched_protected_window_ids: matched_protected_window_ids_of(&shared),
            };
            status.frames_captured = initial_frame.0;
            status.dropped_frames = initial_frame.1;
            status.source_fps = initial_frame.2.or(Some(selected_fps));
            if let Some(frame) = initial_frame.3 {
                status.width = Some(frame.width);
                status.height = Some(frame.height);
                status.actual_width = Some(frame.width);
                status.actual_height = Some(frame.height);
                status.iosurface_available =
                    Some(frame.source_iosurface.is_some() || frame.source_pixel_buffer.is_some());
                status.d3d11_texture_available = Some(initial_frame.4.is_some());
                if initial_frame.4.is_some() {
                    status.message = Some(
                        "Windows Graphics Capture retained a D3D11 source texture for direct recording."
                            .to_string(),
                    );
                }
                status.sequence = Some(frame.sequence);
                status.frame_age_ms = Some(frame.captured_at.elapsed().as_millis() as u64);
            }
            let mut started_thread = Some(NativeScreenPreviewThread {
                shared: Arc::clone(&shared),
                source: source.clone(),
                ffmpeg_path,
                video: params.video,
                include_cursor,
                exclude_current_process_windows,
                protected_overlay_window_ids,
            });
            let installed = {
                let mut slot = state.preview_screen.lock().await;
                if !claim_screen_start_if_admitted(
                    state,
                    &mut slot,
                    &start_lease,
                    recovery.as_ref().map(|recovery| recovery.epoch),
                ) {
                    false
                } else {
                    slot.failed_recovery_retry = None;
                    slot.status = status.clone();
                    slot.run_id = Some(run_id.clone());
                    slot.source_key = Some(source_key.clone());
                    slot.active = started_thread.take();
                    slot.active_generation = Some(start_lease.generation);
                    true
                }
            };
            if !installed {
                stop_supervised_screen(supervisor, Some(start_lease.generation), "stale-start")
                    .await;
                if let Some(recovery) = recovery.as_ref()
                    && !state.capture_recovery_admission_is_current(recovery.epoch)
                {
                    return retire_superseded_screen_recovery(state, &start_lease, recovery).await;
                }
                return preview_screen_status(state).await;
            }
            let poll_task = state.spawn_process_task(poll_screen_metrics(
                state.clone(),
                run_id.clone(),
                Arc::clone(&shared),
                target_fps,
            ));
            {
                let mut slot = state.preview_screen.lock().await;
                if slot.run_id.as_deref() == Some(run_id.as_str()) {
                    slot.poll_task = Some(poll_task);
                } else {
                    poll_task.abort();
                }
            }
            acquire_preview_screen_source(
                state,
                source_key,
                SourceLifecycleStatus::Live,
                SourceIdentityConfidence::Exact,
            )
            .await;
            state.emit_event("preview.screen.status", status.clone());
            status
        }
        NativeScreenStartup::PermissionNeeded(message) => {
            stop_supervised_screen(
                supervisor,
                Some(start_lease.generation),
                "permission-needed",
            )
            .await;
            let status = PreviewScreenStatus {
                state: PreviewScreenState::PermissionNeeded,
                source_id: Some(source.source_id),
                source_kind: Some(source.source_kind),
                target_fps,
                width: None,
                height: None,
                native_width: None,
                native_height: None,
                requested_width: None,
                requested_height: None,
                actual_width: None,
                actual_height: None,
                iosurface_available: None,
                d3d11_texture_available: None,
                source_fps: None,
                frame_age_ms: None,
                frames_captured: 0,
                dropped_frames: 0,
                sequence: None,
                include_cursor,
                exclude_current_process_windows,
                updated_at: Utc::now().to_rfc3339(),
                message: Some(message),
                matched_protected_window_ids: None,
            };
            if set_screen_status_for_start(
                state,
                &start_lease,
                status.clone(),
                recovery.as_ref().map(|recovery| recovery.epoch),
            )
            .await
            {
                acquire_preview_screen_source(
                    state,
                    source_key,
                    SourceLifecycleStatus::PermissionNeeded,
                    SourceIdentityConfidence::Exact,
                )
                .await;
                status
            } else {
                screen_start_fallback_status(state, &start_lease, recovery.as_ref()).await
            }
        }
        NativeScreenStartup::SourceMissing(message) => {
            tracing::warn!(
                source_id = %source.source_id,
                generation = start_lease.generation,
                %message,
                "screen preview start refused: source missing"
            );
            stop_supervised_screen(supervisor, Some(start_lease.generation), "source-missing")
                .await;
            let status = status_for_missing_source(
                Some(source.source_id),
                Some(source.source_kind),
                &message,
            );
            if set_screen_status_for_start(
                state,
                &start_lease,
                status.clone(),
                recovery.as_ref().map(|recovery| recovery.epoch),
            )
            .await
            {
                acquire_preview_screen_source(
                    state,
                    source_key,
                    SourceLifecycleStatus::SourceMissing,
                    SourceIdentityConfidence::Exact,
                )
                .await;
                status
            } else {
                screen_start_fallback_status(state, &start_lease, recovery.as_ref()).await
            }
        }
        NativeScreenStartup::AwaitingConsent | NativeScreenStartup::ConsentGranted => {
            unreachable!("startup phases are consumed by await_native_screen_startup")
        }
        NativeScreenStartup::Failed(message) => {
            stop_supervised_screen(supervisor, Some(start_lease.generation), "failed-start").await;
            let status = failed_status(
                Some(source.source_id),
                Some(source.source_kind),
                target_fps,
                include_cursor,
                exclude_current_process_windows,
                message,
            );
            if set_screen_status_for_start(
                state,
                &start_lease,
                status.clone(),
                recovery.as_ref().map(|recovery| recovery.epoch),
            )
            .await
            {
                acquire_preview_screen_source(
                    state,
                    source_key,
                    SourceLifecycleStatus::Failed,
                    SourceIdentityConfidence::Exact,
                )
                .await;
                status
            } else {
                screen_start_fallback_status(state, &start_lease, recovery.as_ref()).await
            }
        }
    }
}

/// Waits for the native thread's startup outcome. The Linux portal thread
/// first reports its consent phases; each phase has its own deadline and copy,
/// so a share dialog waiting on a person is never a 59 s device timeout, and a
/// granted share with no picture names the likely cause (plan 0010).
async fn await_native_screen_startup(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    startup_rx: std_mpsc::Receiver<NativeScreenStartup>,
    consent_cancel: &Arc<AtomicBool>,
    deadline: fn(ScreenStartupPhase) -> Duration,
) -> NativeScreenStartup {
    let mut startup_rx = startup_rx;
    let mut phase = ScreenStartupPhase::Starting;
    let outcome = loop {
        let wait = deadline(phase);
        let received = match tokio::task::spawn_blocking(move || {
            let received = startup_rx.recv_timeout(wait);
            (startup_rx, received)
        })
        .await
        {
            Ok((receiver, received)) => {
                startup_rx = receiver;
                received
            }
            Err(error) => {
                break NativeScreenStartup::Failed(format!("Screen startup task failed: {error}"));
            }
        };
        phase = match received {
            Ok(NativeScreenStartup::AwaitingConsent) => ScreenStartupPhase::AwaitingConsent,
            Ok(NativeScreenStartup::ConsentGranted) => ScreenStartupPhase::AwaitingFirstFrame,
            Ok(outcome) => break outcome,
            Err(_) => break phase.expired(wait),
        };
        publish_screen_startup_phase(state, lease, phase, consent_cancel).await;
    };
    let mut slot = state.preview_screen.lock().await;
    if slot
        .startup_phase
        .is_some_and(|(generation, _)| generation == lease.generation)
    {
        slot.startup_phase = None;
        slot.consent_cancel = None;
    }
    outcome
}

async fn publish_screen_startup_phase(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    phase: ScreenStartupPhase,
    consent_cancel: &Arc<AtomicBool>,
) {
    let status = {
        let mut slot = state.preview_screen.lock().await;
        if slot.start_generation != lease.generation || slot.starting.as_ref() != Some(&lease.key) {
            // Already superseded: a newer transition is queued behind this
            // start, so stop waiting on the person now.
            if phase == ScreenStartupPhase::AwaitingConsent {
                consent_cancel.store(true, Ordering::SeqCst);
            }
            return;
        }
        slot.startup_phase = Some((lease.generation, phase));
        slot.consent_cancel =
            (phase == ScreenStartupPhase::AwaitingConsent).then(|| Arc::clone(consent_cancel));
        if slot.status.state != PreviewScreenState::Starting {
            return;
        }
        slot.status.message = Some(phase.message().to_string());
        slot.status.updated_at = Utc::now().to_rfc3339();
        slot.status.clone()
    };
    tracing::info!(
        generation = lease.generation,
        phase = ?phase,
        "screen capture startup phase"
    );
    state.emit_event("preview.screen.status", status);
}

/// Why a session cannot start right now: a Linux share dialog is waiting on a
/// person. Session start drains every older source transition first, and that
/// one has no device deadline, so Record would otherwise hold the ordered
/// command lane until the dialog closes (plan 0010 addendum 3).
pub(crate) async fn session_start_blocked_by_share_dialog(state: &AppState) -> Option<String> {
    let slot = state.preview_screen.lock().await;
    let waiting = slot.starting.is_some()
        && slot.startup_phase == Some((slot.start_generation, ScreenStartupPhase::AwaitingConsent));
    waiting.then(|| SESSION_START_SHARE_DIALOG_MESSAGE.to_string())
}

async fn screen_start_is_current(state: &AppState, lease: &PreviewScreenStartLease) -> bool {
    let slot = state.preview_screen.lock().await;
    slot.start_generation == lease.generation && slot.starting.as_ref() == Some(&lease.key)
}

async fn ensure_registered_preview_screen_start_is_current(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
    recovery: Option<&PreparedScreenRecoveryAdmission>,
) -> std::result::Result<(), Box<PreviewScreenStatus>> {
    let recovery_is_stale = recovery
        .is_some_and(|recovery| !state.capture_recovery_admission_is_current(recovery.epoch));
    if recovery_is_stale {
        return Err(Box::new(
            retire_superseded_screen_recovery(
                state,
                lease,
                recovery.expect("stale screen recovery retains admission"),
            )
            .await,
        ));
    }
    if state.process_shutdown_requested() || !screen_start_is_current(state, lease).await {
        return Err(Box::new(preview_screen_status(state).await));
    }
    ensure_screen_layout_start_is_current(state, lease, layout_intent_id).await
}

async fn retire_superseded_screen_recovery(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    recovery: &PreparedScreenRecoveryAdmission,
) -> PreviewScreenStatus {
    let (status, lifecycle, release_source) = {
        let mut slot = state.preview_screen.lock().await;
        if slot.start_generation != lease.generation || slot.starting.as_ref() != Some(&lease.key) {
            return slot.status.clone();
        }
        slot.starting = None;
        slot.starting_layout_intent_id = None;
        slot.failed_recovery_retry = None;
        if slot.active.is_some() {
            slot.status = recovery.previous_status.clone();
            slot.run_id = recovery.previous_run_id.clone();
            (slot.status.clone(), SourceLifecycleStatus::Live, false)
        } else if matches!(
            recovery.previous_status.state,
            PreviewScreenState::Failed
                | PreviewScreenState::PermissionNeeded
                | PreviewScreenState::SourceMissing
        ) {
            slot.status = recovery.previous_status.clone();
            slot.run_id = None;
            (slot.status.clone(), SourceLifecycleStatus::Failed, false)
        } else {
            let status = idle_status(Some(
                "Screen recovery was superseded after the previous native session retired; no replacement was started."
                    .to_string(),
            ));
            slot.status = status.clone();
            slot.run_id = None;
            slot.source_key = None;
            slot.active_generation = None;
            (status, SourceLifecycleStatus::Stopped, true)
        }
    };
    {
        let mut registry = state.source_registry.lock().await;
        if release_source {
            registry.release(&lease.key.source_key, &SourceConsumerReason::Preview);
        }
        registry.set_status(lease.key.source_key.clone(), lifecycle);
    }
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.screen.status", status.clone());
    status
}

fn screen_layout_start_is_current_locked(
    state: &AppState,
    slot: &PreviewScreenRuntime,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
) -> bool {
    let Some(prepared_intent_id) = layout_intent_id else {
        return true;
    };
    let latest_intent_id = state.latest_layout_intent_id();
    prepared_intent_id == latest_intent_id
        || (slot.start_generation == lease.generation
            && slot.starting.as_ref() == Some(&lease.key)
            && slot.starting_layout_intent_id != Some(prepared_intent_id))
}

async fn screen_layout_start_is_current(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
) -> bool {
    let slot = state.preview_screen.lock().await;
    screen_layout_start_is_current_locked(state, &slot, lease, layout_intent_id)
}

async fn ensure_screen_layout_start_is_current(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
) -> std::result::Result<(), Box<PreviewScreenStatus>> {
    if screen_layout_start_is_current(state, lease, layout_intent_id).await {
        return Ok(());
    }
    let Some(layout_intent_id) = layout_intent_id else {
        return Ok(());
    };
    let expected = PreviewScreenStartingIdentity {
        source_key: lease.key.source_key.clone(),
        generation: lease.generation,
        layout_intent_id: Some(layout_intent_id),
    };
    let transition = acquire_preview_screen_transition(state).await;
    if let Some(stop) =
        begin_preview_screen_stop_if_starting_with_transition(state, transition, &expected).await
    {
        return Err(Box::new(stop.status));
    }
    if screen_layout_start_is_current(state, lease, Some(layout_intent_id)).await {
        Ok(())
    } else {
        Err(Box::new(preview_screen_status(state).await))
    }
}

async fn publish_screen_starting_status(state: &AppState, lease: &PreviewScreenStartLease) {
    let status = {
        let slot = state.preview_screen.lock().await;
        if slot.start_generation != lease.generation || slot.starting.as_ref() != Some(&lease.key) {
            return;
        }
        slot.status.clone()
    };
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
}

/// Plan 210 S3: whether a start can change the running capture in place
/// instead of stopping it: another ScreenCaptureKit window or display on the
/// same canvas. The same source restarts on purpose (recovery), and a canvas
/// or FFmpeg change needs a new session.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn screen_swap_eligibility(
    active: &NativeScreenPreviewThread,
    next: &SelectedScreenSource,
    key: &PreviewScreenStartKey,
    native_owner_present: bool,
) -> Result<(), &'static str> {
    if !native_owner_present {
        return Err("no running native capture to change");
    }
    if active.source.display_id.is_none() && active.source.window_id.is_none() {
        return Err("the running capture is not a ScreenCaptureKit stream");
    }
    if next.display_id.is_none() && next.window_id.is_none() {
        return Err("the next source is not a ScreenCaptureKit window or display");
    }
    if active.source.source_id == next.source_id {
        return Err("the same source restarts on purpose");
    }
    if active.video != key.video {
        return Err("the canvas changed");
    }
    if active.ffmpeg_path != key.ffmpeg_path {
        return Err("the FFmpeg path changed");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
struct ScreenSwapPlan<'a> {
    source: &'a SelectedScreenSource,
    video: &'a VideoSettings,
    ffmpeg_path: &'a str,
    target_fps: u32,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    source_key: &'a SourceKey,
    lease: &'a PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
    recovery: Option<&'a PreparedScreenRecoveryAdmission>,
}

fn capture_ended_flag(shared: &StdMutex<PreviewScreenShared>) -> Arc<AtomicBool> {
    Arc::clone(
        &shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .ended,
    )
}

/// `recv_timeout` for the capture thread, given up as soon as its capture
/// ended: macOS may take seconds to answer, and a Stop waits behind it.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn recv_unless_ended<T>(
    rx: &std_mpsc::Receiver<T>,
    timeout: Duration,
    ended: &AtomicBool,
) -> std::result::Result<T, std_mpsc::RecvTimeoutError> {
    let deadline = Instant::now() + timeout;
    loop {
        if ended.load(Ordering::SeqCst) {
            return Err(std_mpsc::RecvTimeoutError::Timeout);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(SCREEN_CAPTURE_ENDED_POLL)) {
            Err(std_mpsc::RecvTimeoutError::Timeout) if left > SCREEN_CAPTURE_ENDED_POLL => {}
            answer => return answer,
        }
    }
}

/// The next target's first picture, with what the store said beside it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct SwapPicture {
    frame: FrameHandle<PreviewScreenPixelFormat>,
    frames_captured: u64,
    dropped_frames: u64,
    source_fps: Option<f64>,
    began_early: bool,
}

/// How the wait for a swap's first picture ended.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum SwapPictureWait {
    Came {
        picture: SwapPicture,
        still_asked: bool,
    },
    TimedOut {
        waited: Duration,
        still_asked: bool,
    },
    /// Screen Off, or another pick, came while it waited.
    Superseded,
}

/// False once Screen Off, another pick or another scene replaced this swap.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
async fn swap_is_wanted(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
) -> bool {
    screen_start_is_current(state, lease).await
        && screen_layout_start_is_current(state, lease, layout_intent_id).await
}

/// Waits for the first picture of a swap the stream took at `stamped_at`, and
/// asks for a still one when the stream sends none. A Screen Off or a newer
/// pick ends the wait at once, before anything else is looked at: the next
/// transition waits behind this one, and a picture that comes now is nobody's.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
async fn wait_for_swap_picture(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    layout_intent_id: Option<u64>,
    shared: &StdMutex<PreviewScreenShared>,
    stamped_at: Instant,
    takes_still_pictures: bool,
    mut ask_still_picture: impl FnMut() -> bool,
) -> SwapPictureWait {
    let generation = lease.generation;
    let mut budget = SCREEN_SWAP_FIRST_FRAME_TIMEOUT;
    let mut still_asked = false;
    loop {
        if !swap_is_wanted(state, lease, layout_intent_id).await {
            return SwapPictureWait::Superseded;
        }
        let (picture, still_wanted) = {
            let guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                latest_frame_of_generation(&guard, generation).map(|frame| SwapPicture {
                    frame,
                    frames_captured: guard.frames_captured,
                    dropped_frames: guard.dropped_frames,
                    source_fps: guard.source_fps,
                    began_early: guard.generation_began_early,
                }),
                still_picture_wanted(&guard, generation),
            )
        };
        if let Some(picture) = picture {
            return SwapPictureWait::Came {
                picture,
                still_asked,
            };
        }
        let waited = stamped_at.elapsed();
        if waited >= budget {
            return SwapPictureWait::TimedOut {
                waited: budget,
                still_asked,
            };
        }
        if !still_asked
            && takes_still_pictures
            && still_wanted
            && waited >= SCREEN_SWAP_STILL_PICTURE_AFTER
            && ask_still_picture()
        {
            still_asked = true;
            budget += SCREEN_SWAP_STILL_PICTURE_GRACE;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// The caller then retires the capture, and starts none for a switch nobody
/// wants any more: no restart to report.
#[cfg(target_os = "macos")]
fn note_superseded_swap(source: &SelectedScreenSource, generation: u64) {
    tracing::info!(
        "[capture-generation] source={} generation={generation} reason=swap-superseded source_id={}",
        screen_source_log_kind(source),
        source.source_id,
    );
}

#[cfg(target_os = "macos")]
fn screen_source_log_kind(source: &SelectedScreenSource) -> &'static str {
    match source.source_kind {
        PreviewScreenSourceKind::Screen => "screen",
        PreviewScreenSourceKind::Window => "window",
    }
}

/// Plan 210 S3: change the running ScreenCaptureKit stream's target in place
/// (`updateContentFilter`, then `updateConfiguration` with the new size)
/// instead of stopping it and starting another. The slot's source changes;
/// its frame store does not, so the compositor keeps the previous window's
/// last frame until the next window's first frame arrives, then cuts. `None`
/// means the caller takes today's stop-then-start path, with the reason in
/// `compositor.status`.
#[cfg(target_os = "macos")]
async fn swap_screen_in_place(
    state: &AppState,
    supervisor: &mut PreviewScreenNativeSupervisor,
    plan: ScreenSwapPlan<'_>,
) -> Option<PreviewScreenStatus> {
    let requested_at = Instant::now();
    let generation = plan.lease.generation;
    let (shared, reply_rx, poll_task) = {
        let mut slot = state.preview_screen.lock().await;
        let shared = {
            let active = slot.active.as_ref()?;
            if let Err(reason) = screen_swap_eligibility(
                active,
                plan.source,
                &plan.lease.key,
                supervisor.active.is_some(),
            ) {
                drop(slot);
                note_screen_switch_restart(state, plan.source, generation, reason).await;
                return None;
            }
            Arc::clone(&active.shared)
        };
        let owner = supervisor.active.as_ref()?;
        let (reply_tx, reply_rx) = std_mpsc::channel();
        let request = ScreenSwapRequest {
            source: plan.source.clone(),
            ffmpeg_path: plan.ffmpeg_path.to_string(),
            video: plan.video.clone(),
            include_cursor: plan.include_cursor,
            exclude_current_process_windows: plan.exclude_current_process_windows,
            generation,
            reply: reply_tx,
        };
        if owner
            .stop_tx
            .send(NativeScreenCommand::Swap(request))
            .is_err()
        {
            drop(slot);
            note_screen_switch_restart(
                state,
                plan.source,
                generation,
                "the native capture thread has exited",
            )
            .await;
            return None;
        }
        // The metrics poll turns a Starting status Live from the store, which
        // still holds the previous target: pause it until the next delivers.
        slot.run_id = None;
        let poll_task = slot.poll_task.take();
        (shared, reply_rx, poll_task)
    };
    if let Some(task) = poll_task {
        task.abort();
    }
    let reply =
        tokio::task::spawn_blocking(move || reply_rx.recv_timeout(SCREEN_SWAP_REPLY_TIMEOUT)).await;
    if !swap_is_wanted(state, plan.lease, plan.layout_intent_id).await {
        note_superseded_swap(plan.source, generation);
        return None;
    }
    let outcome = match reply {
        Ok(Ok(Ok(outcome))) => outcome,
        Ok(Ok(Err(reason))) => {
            note_screen_switch_restart(state, plan.source, generation, reason).await;
            return None;
        }
        Ok(Err(_)) => {
            note_screen_switch_restart(
                state,
                plan.source,
                generation,
                format!(
                    "the native capture thread did not answer the in-place change within {} ms",
                    SCREEN_SWAP_REPLY_TIMEOUT.as_millis()
                ),
            )
            .await;
            return None;
        }
        Err(_) => {
            note_screen_switch_restart(
                state,
                plan.source,
                generation,
                "the in-place change wait task failed",
            )
            .await;
            return None;
        }
    };
    // The next target's first frame, within the swap budget.
    let owner = supervisor.active.as_ref();
    let waited = wait_for_swap_picture(
        state,
        plan.lease,
        plan.layout_intent_id,
        &shared,
        outcome.stamped_at,
        // Before macOS 14 nothing would answer: the capture restarts as before.
        macos::takes_still_pictures() && plan.source.window_id.is_some(),
        || {
            owner.is_some_and(|owner| {
                owner
                    .stop_tx
                    .send(NativeScreenCommand::StillPicture { generation })
                    .is_ok()
            })
        },
    )
    .await;
    let (picture, still_picture) = match waited {
        SwapPictureWait::Came {
            picture,
            still_asked,
        } => (picture, still_asked),
        SwapPictureWait::Superseded => {
            note_superseded_swap(plan.source, generation);
            return None;
        }
        SwapPictureWait::TimedOut {
            waited,
            still_asked,
        } => {
            note_screen_switch_restart(
                state,
                plan.source,
                generation,
                format!(
                    "the next target delivered no frame within {} ms of the in-place change (still picture asked: {still_asked})",
                    waited.as_millis()
                ),
            )
            .await;
            return None;
        }
    };
    let SwapPicture {
        frame,
        frames_captured,
        dropped_frames,
        source_fps,
        began_early,
    } = picture;
    let first_frame_ms = requested_at.elapsed().as_millis() as u64;
    let run_id = Uuid::new_v4().to_string();
    let status = PreviewScreenStatus {
        state: PreviewScreenState::Live,
        source_id: Some(plan.source.source_id.clone()),
        source_kind: Some(plan.source.source_kind.clone()),
        target_fps: plan.target_fps,
        width: Some(frame.width),
        height: Some(frame.height),
        native_width: Some(outcome.native_width),
        native_height: Some(outcome.native_height),
        requested_width: Some(outcome.requested_width),
        requested_height: Some(outcome.requested_height),
        actual_width: Some(frame.width),
        actual_height: Some(frame.height),
        iosurface_available: Some(
            frame.source_iosurface.is_some() || frame.source_pixel_buffer.is_some(),
        ),
        d3d11_texture_available: Some(false),
        source_fps: source_fps.or(Some(outcome.selected_fps)),
        frame_age_ms: Some(frame.captured_at.elapsed().as_millis() as u64),
        frames_captured,
        dropped_frames,
        sequence: Some(frame.sequence),
        include_cursor: plan.include_cursor,
        exclude_current_process_windows: plan.exclude_current_process_windows,
        updated_at: Utc::now().to_rfc3339(),
        message: outcome.message.clone(),
        // Neon review 2: what the swapped filter matched, from the start.
        matched_protected_window_ids: matched_protected_window_ids_of(&shared),
    };
    let installed = {
        let mut slot = state.preview_screen.lock().await;
        if !claim_screen_start_if_admitted(
            state,
            &mut slot,
            plan.lease,
            plan.recovery.map(|recovery| recovery.epoch),
        ) || slot.active.is_none()
        {
            false
        } else {
            let active = slot.active.as_mut().expect("checked above");
            active.source = plan.source.clone();
            active.protected_overlay_window_ids =
                plan.lease.key.protected_overlay_window_ids.clone();
            slot.failed_recovery_retry = None;
            slot.status = status.clone();
            slot.run_id = Some(run_id.clone());
            slot.source_key = Some(plan.source_key.clone());
            slot.active_generation = Some(generation);
            true
        }
    };
    if !installed {
        // Superseded while the stream changed target: retire it; the newer
        // transition starts its own capture.
        detach_screen_runtime_for_native_transition(state, false).await;
        stop_supervised_screen(supervisor, Some(generation), "stale-swap").await;
        if let Some(recovery) = plan.recovery
            && !state.capture_recovery_admission_is_current(recovery.epoch)
        {
            return Some(retire_superseded_screen_recovery(state, plan.lease, recovery).await);
        }
        return Some(preview_screen_status(state).await);
    }
    let poll_task = state.spawn_process_task(poll_screen_metrics(
        state.clone(),
        run_id.clone(),
        Arc::clone(&shared),
        plan.target_fps,
    ));
    {
        let mut slot = state.preview_screen.lock().await;
        if slot.run_id.as_deref() == Some(run_id.as_str()) {
            slot.poll_task = Some(poll_task);
        } else {
            poll_task.abort();
        }
    }
    acquire_preview_screen_source(
        state,
        plan.source_key.clone(),
        SourceLifecycleStatus::Live,
        SourceIdentityConfidence::Exact,
    )
    .await;
    tracing::info!(
        "[capture-generation] source={} generation={} reason=swap-in-place source_id={} content_ms={} content_cached={} update_ms={} first_frame_ms={} began_early={} still_picture={still_picture}",
        screen_source_log_kind(plan.source),
        generation,
        plan.source.source_id,
        outcome.content_ms,
        outcome.content_cached,
        outcome.update_ms,
        first_frame_ms,
        began_early,
    );
    crate::compositor::note_screen_switch(
        state,
        crate::protocol::ScreenSwitchStatus {
            mode: crate::protocol::ScreenSwitchMode::InPlace,
            reason: None,
            source_id: plan.source.source_id.clone(),
            generation,
            first_frame_ms: Some(first_frame_ms),
            updated_at: Utc::now().to_rfc3339(),
        },
    )
    .await;
    state.emit_event("preview.screen.status", status.clone());
    Some(status)
}

/// Plan 210 S3: the switch takes today's stop-then-start path; say why.
#[cfg(target_os = "macos")]
async fn note_screen_switch_restart(
    state: &AppState,
    source: &SelectedScreenSource,
    generation: u64,
    reason: impl Into<String>,
) {
    let reason = reason.into();
    tracing::info!(
        "[capture-generation] source={} generation={} reason=swap-fallback source_id={} detail={:?}",
        screen_source_log_kind(source),
        generation,
        source.source_id,
        reason,
    );
    crate::compositor::note_screen_switch(
        state,
        crate::protocol::ScreenSwitchStatus {
            mode: crate::protocol::ScreenSwitchMode::Restart,
            reason: Some(reason),
            source_id: source.source_id.clone(),
            generation,
            first_frame_ms: None,
            updated_at: Utc::now().to_rfc3339(),
        },
    )
    .await;
}

/// Plan 213 F2: a display's resolution or scale changed, and the device
/// watch lists it at its new pixel size. A running capture of that display
/// takes the new size in place: the same stream, filter and generation, so
/// the compositor keeps the last frame until one at the new size arrives and
/// the picture never goes black. When ScreenCaptureKit refuses the update,
/// the capture restarts under that held frame instead.
pub(crate) async fn follow_display_size(state: &AppState, devices: &[crate::protocol::Device]) {
    #[cfg(target_os = "macos")]
    {
        let Some(completion) = queue_display_resize(state, devices).await else {
            return;
        };
        if let Ok(Some(refused)) = completion.await {
            restart_resized_display(state, &refused).await;
        }
    }
    // Windows follows in `follow_windows_display_size`, which needs the
    // listing before the change too.
    #[cfg(not(target_os = "macos"))]
    let _ = (state, devices);
}

/// What a display listing change means for the running Windows screen
/// capture (gaps H1). Windows has no in-place resize: WGC sizes its frame
/// pool once and FFmpeg's ddagrab opens at one size, so the captured
/// display's new size needs a restart. A recording or stream draws no
/// screen while a restart reopens the capture, so inside a session the
/// restart waits for the session to end. The listed size before and after
/// the change decides, not the running size: the FFmpeg fallback reports
/// the session size as its native size.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsDisplayFollow {
    Unchanged,
    Restart,
    AfterSession,
}

#[cfg(any(target_os = "windows", test))]
fn listed_display_size(devices: &[crate::protocol::Device], source_id: &str) -> Option<(u32, u32)> {
    let listed = devices.iter().find(|device| {
        matches!(device.kind, crate::protocol::DeviceKind::Screen) && device.id == source_id
    })?;
    Some((
        listed.width.filter(|width| *width > 0)?,
        listed.height.filter(|height| *height > 0)?,
    ))
}

#[cfg(any(target_os = "windows", test))]
fn windows_display_follow(
    source: &SelectedScreenSource,
    before: &[crate::protocol::Device],
    after: &[crate::protocol::Device],
    in_session: bool,
) -> WindowsDisplayFollow {
    if source.source_kind != PreviewScreenSourceKind::Screen
        || !is_windows_monitor_screen_id(&source.source_id)
    {
        return WindowsDisplayFollow::Unchanged;
    }
    // A display that left the list (or lists no size) is the capture's own
    // failure to report, not a size to follow.
    let (Some(was), Some(is)) = (
        listed_display_size(before, &source.source_id),
        listed_display_size(after, &source.source_id),
    ) else {
        return WindowsDisplayFollow::Unchanged;
    };
    if was == is {
        WindowsDisplayFollow::Unchanged
    } else if in_session {
        WindowsDisplayFollow::AfterSession
    } else {
        WindowsDisplayFollow::Restart
    }
}

/// A recording or stream owns the capture, or its lock is busy (a session
/// starting or stopping): either way, not now.
#[cfg(target_os = "windows")]
fn capture_session_running(state: &AppState) -> bool {
    match state.recording.try_lock() {
        Ok(recording) => recording.is_some(),
        Err(_) => true,
    }
}

/// Follows the captured display's new size on Windows: restarts the capture
/// under the held last frame, on the screen transition FIFO, the way macOS
/// restarts a display whose resize was refused. Runs on its own task, so the
/// device watch never waits for a session to end.
#[cfg(target_os = "windows")]
pub(crate) async fn follow_windows_display_size(
    state: &AppState,
    before: &[crate::protocol::Device],
    after: &[crate::protocol::Device],
) {
    let Some(expected) = preview_screen_restart_snapshot(state).await else {
        return;
    };
    let source = &expected.config.source;
    let decision = windows_display_follow(source, before, after, capture_session_running(state));
    if decision == WindowsDisplayFollow::Unchanged {
        return;
    }
    tracing::info!(
        "[videorc-capture-sizing] kind={:?} source_id={} listed={:?}->{:?} follow={}",
        source.source_kind,
        source.source_id,
        listed_display_size(before, &source.source_id),
        listed_display_size(after, &source.source_id),
        if decision == WindowsDisplayFollow::Restart {
            "restart"
        } else {
            "after-session"
        },
    );
    let restart_state = state.clone();
    state.spawn_process_task(async move {
        // A later change or a source pick replaces the generation; the
        // restart then finds a stale snapshot and does nothing.
        while restart_followed_windows_display(&restart_state, &expected).await {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// `true` while a session holds the capture; the caller retries later.
#[cfg(target_os = "windows")]
async fn restart_followed_windows_display(
    state: &AppState,
    expected: &PreviewScreenRestartSnapshot,
) -> bool {
    // Cheap answers first, so a wait through a long take never queues on
    // the fence each second, and a capture the user replaced ends it.
    if preview_screen_restart_snapshot(state).await.as_ref() != Some(expected) {
        return false;
    }
    if capture_session_running(state) {
        return true;
    }
    let attempt = {
        // Session start takes this fence and then drains earlier source
        // transitions, so no session can start between the check and the
        // queued restart.
        let _session_start_source_transition_fence = state
            .session_start_source_transition_fence
            .clone()
            .lock_owned()
            .await;
        if state.process_shutdown_requested() {
            return false;
        }
        if capture_session_running(state) {
            return true;
        }
        let transition = acquire_preview_screen_transition(state).await;
        let prepared = begin_forced_screen_restart(state, expected, None).await;
        let attempt = prepared.map(|prepared| {
            queue_forced_preview_screen_restart(state, prepared, "display-resized")
        });
        drop(transition);
        attempt
    };
    if let Some(attempt) = attempt {
        let _ = complete_force_restart_preview_screen(state, attempt).await;
    }
    false
}

/// The captured Windows monitor was unplugged, or moved to another output.
/// Nothing else is captured; the monitor's own return starts it again.
#[cfg(any(target_os = "windows", test))]
const SCREEN_NOT_CONNECTED_MESSAGE: &str =
    "Your screen isn't connected. Reconnect it or choose another.";

/// A Windows monitor's capture has ended, though the status says so only at
/// the next metrics tick. Until then it is neither running nor reusable.
fn windows_screen_capture_ended(slot: &PreviewScreenRuntime) -> bool {
    slot.source_key
        .as_ref()
        .is_some_and(|key| is_windows_monitor_screen_id(&key.id))
        && slot.active.as_ref().is_some_and(|active| {
            active
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .last_error
                .is_some()
        })
}

/// The slot's capture is over and nothing has started since.
fn windows_screen_awaits_return(slot: &PreviewScreenRuntime) -> bool {
    slot.starting.is_none()
        && (matches!(
            slot.status.state,
            PreviewScreenState::Failed | PreviewScreenState::SourceMissing
        ) || windows_screen_capture_ended(slot))
}

/// The start to run again when `devices` lists the Windows monitor the slot
/// still wants and no capture of it runs. A stopped slot wants no source.
#[cfg(any(target_os = "windows", test))]
fn returned_windows_screen_start(
    slot: &PreviewScreenRuntime,
    devices: &[crate::protocol::Device],
) -> Option<PreviewScreenStartParams> {
    if !windows_screen_awaits_return(slot) {
        return None;
    }
    let start = slot.last_start.as_ref()?;
    let screen_id = &start.source_key.id;
    if slot.source_key.as_ref() != Some(&start.source_key)
        || !is_windows_monitor_screen_id(screen_id)
        || !devices.iter().any(|device| {
            device.kind == crate::protocol::DeviceKind::Screen
                && device.status == crate::protocol::DeviceStatus::Available
                && device.id == *screen_id
        })
    {
        return None;
    }
    Some(PreviewScreenStartParams {
        sources: SourceSelection {
            screen_id: Some(screen_id.clone()),
            window_id: None,
            camera_id: None,
            cameras: Vec::new(),
            microphone_id: None,
            test_pattern: false,
        },
        video: start.video.clone(),
        protected_overlay_window_ids: start.protected_overlay_window_ids.clone(),
        ffmpeg_path: Some(start.ffmpeg_path.clone()),
    })
}

/// The chosen monitor is back: its capture starts again, in a recording or
/// stream too, where no app action would.
#[cfg(target_os = "windows")]
pub(crate) async fn restore_returned_windows_screen(
    state: &AppState,
    devices: &[crate::protocol::Device],
) {
    let params = {
        let slot = state.preview_screen.lock().await;
        returned_windows_screen_start(&slot, devices)
    };
    let Some(params) = params else {
        return;
    };
    tracing::info!(
        source_id = params.sources.screen_id.as_deref(),
        "[device-watch] the chosen Windows monitor is back; starting its capture again"
    );
    let restart_state = state.clone();
    state.spawn_process_task(async move {
        let _ =
            start_preview_screen_with_restart_signal(restart_state, params, None, None, None, true)
                .await;
    });
}

/// Whether this tick is the one that says the monitor's capture ended.
#[cfg(any(target_os = "windows", test))]
fn windows_screen_just_left(before: &PreviewScreenState, after: &PreviewScreenStatus) -> bool {
    *before != PreviewScreenState::Failed
        && after.state == PreviewScreenState::Failed
        && after.message.as_deref() == Some(SCREEN_NOT_CONNECTED_MESSAGE)
}

/// The capture can end after the device watch has already looked: `ddagrab`
/// does when another monitor's unplug moves the chosen one to a new output.
/// No further change follows then, so the end itself asks once whether the
/// monitor is here. If it isn't, its return is the device watch's.
#[cfg(target_os = "windows")]
fn restore_windows_screen_that_moved(state: &AppState) {
    // Its own task: a start ends the metrics task that calls this.
    let restore_state = state.clone();
    state.spawn_process_task(async move {
        let listed = tokio::task::spawn_blocking(|| {
            // During a change Windows may not name its monitors yet.
            let asked_at = Instant::now();
            crate::windows_displays::wait_until_still(|| {
                asked_at.elapsed() > 2 * crate::windows_displays::STAND_STILL
            });
            crate::screen_capture::list_native_capture_sources().devices
        })
        .await;
        if let Ok(devices) = listed {
            restore_returned_windows_screen(&restore_state, &devices).await;
        }
    });
}

/// Admits the resize on the FIFO like any screen transition, so no start,
/// stop or swap runs beside it. Answers the snapshot to restart when the
/// stream refused its new size.
#[cfg(target_os = "macos")]
async fn queue_display_resize(
    state: &AppState,
    devices: &[crate::protocol::Device],
) -> Option<oneshot::Receiver<Option<PreviewScreenRestartSnapshot>>> {
    let transition = acquire_preview_screen_transition(state).await;
    let (expected, capture_request, ticket) = {
        let mut slot = state.preview_screen.lock().await;
        let expected = screen_restart_snapshot_from_slot(&slot)?;
        let capture_request = followed_display_capture_request(
            &expected.config.source,
            (slot.status.native_width, slot.status.native_height),
            devices,
            &expected.config.video,
            expected.config.include_cursor,
            expected.config.exclude_current_process_windows,
        )?;
        let ticket = allocate_screen_transition_ticket(&mut slot);
        (expected, capture_request, ticket)
    };
    let source_transition_guard = state.source_transition_fence.begin();
    let (completion_tx, completion_rx) = oneshot::channel();
    let supervisor_state = state.clone();
    state.spawn_process_task(async move {
        let _source_transition_guard = source_transition_guard;
        wait_for_screen_transition_turn(&ticket.order, ticket.sequence).await;
        let turn = PreviewScreenTransitionTurn::new(Arc::clone(&ticket.order), ticket.sequence);
        let refused = {
            let supervisor = ticket.native_supervisor.lock().await;
            resize_followed_display(&supervisor_state, &supervisor, &expected, capture_request)
                .await
        };
        drop(turn);
        let _ = completion_tx.send(refused.then_some(expected));
    });
    drop(transition);
    Some(completion_rx)
}

/// Under the FIFO turn: the running stream takes its new size, then the
/// status says what it captures at. `true` when ScreenCaptureKit refused or
/// never answered.
#[cfg(target_os = "macos")]
async fn resize_followed_display(
    state: &AppState,
    supervisor: &PreviewScreenNativeSupervisor,
    expected: &PreviewScreenRestartSnapshot,
    capture_request: PreviewScreenCaptureRequest,
) -> bool {
    let source = &expected.config.source;
    let reply_rx = {
        let slot = state.preview_screen.lock().await;
        // A start, stop, swap or restart got there first, at the size it found.
        if screen_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return false;
        }
        let Some(owner) = supervisor.active.as_ref() else {
            return false;
        };
        let (reply_tx, reply_rx) = std_mpsc::channel();
        let request = ScreenResizeRequest {
            capture_request,
            display_id: source.display_id,
            reply: reply_tx,
        };
        if owner
            .stop_tx
            .send(NativeScreenCommand::Resize(request))
            .is_err()
        {
            return false;
        }
        reply_rx
    };
    let reply =
        tokio::task::spawn_blocking(move || reply_rx.recv_timeout(SCREEN_SWAP_REPLY_TIMEOUT)).await;
    let message = match reply {
        Ok(Ok(Ok(message))) => message,
        Ok(Ok(Err(reason))) => {
            tracing::warn!(
                "[videorc-capture-sizing] kind={:?} source_id={} resize=refused detail={reason:?}",
                source.source_kind,
                source.source_id,
            );
            return true;
        }
        Ok(Err(_)) | Err(_) => {
            tracing::warn!(
                "[videorc-capture-sizing] kind={:?} source_id={} resize=unanswered within_ms={}",
                source.source_kind,
                source.source_id,
                SCREEN_SWAP_REPLY_TIMEOUT.as_millis(),
            );
            return true;
        }
    };
    let status = {
        let mut slot = state.preview_screen.lock().await;
        if screen_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return false;
        }
        slot.status.native_width = Some(capture_request.native_width);
        slot.status.native_height = Some(capture_request.native_height);
        slot.status.requested_width = Some(capture_request.requested_width);
        slot.status.requested_height = Some(capture_request.requested_height);
        slot.status.message = Some(message);
        slot.status.updated_at = Utc::now().to_rfc3339();
        slot.status.clone()
    };
    tracing::info!(
        "[videorc-capture-sizing] kind={:?} native={}x{} requested={}x{} session={}x{} scales_to_fit={} resize=true",
        source.source_kind,
        capture_request.native_width,
        capture_request.native_height,
        capture_request.requested_width,
        capture_request.requested_height,
        expected.config.video.width,
        expected.config.video.height,
        capture_request.scales_to_fit,
    );
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.screen.status", status);
    false
}

/// A refused resize: the same display, restarted at the size it has now,
/// as a stream the system stopped is.
#[cfg(target_os = "macos")]
async fn restart_resized_display(state: &AppState, expected: &PreviewScreenRestartSnapshot) {
    let attempt = {
        let _session_start_source_transition_fence = state
            .session_start_source_transition_fence
            .clone()
            .lock_owned()
            .await;
        if state.process_shutdown_requested() {
            return;
        }
        let transition = acquire_preview_screen_transition(state).await;
        let prepared = begin_forced_screen_restart(state, expected, None).await;
        let attempt = prepared.map(|prepared| {
            queue_forced_preview_screen_restart(state, prepared, "display-resized")
        });
        drop(transition);
        attempt
    };
    if let Some(attempt) = attempt {
        let _ = complete_force_restart_preview_screen(state, attempt).await;
    }
}

async fn detach_screen_runtime_for_native_transition(state: &AppState, clear_starting: bool) {
    let poll_task = {
        let mut slot = state.preview_screen.lock().await;
        slot.run_id = None;
        slot.active_generation = None;
        slot.active = None;
        if clear_starting {
            slot.source_key = None;
            slot.starting = None;
            slot.starting_layout_intent_id = None;
        }
        slot.poll_task.take()
    };
    if let Some(task) = poll_task {
        task.abort();
    }
}

async fn stop_supervised_screen(
    supervisor: &mut PreviewScreenNativeSupervisor,
    generation: Option<u64>,
    reason: &'static str,
) {
    if let Some(active) = supervisor.active.take() {
        stop_owned_native_screen(active, generation, reason).await;
    }
}

async fn retire_panicked_screen_generation(
    state: &AppState,
    supervisor: &mut PreviewScreenNativeSupervisor,
    lease: &PreviewScreenStartLease,
    failed: PreviewScreenStatus,
    recovery: Option<&PreparedScreenRecoveryAdmission>,
) -> PreviewScreenStatus {
    // The supervisor may still own the previous generation if the panic landed
    // before execute detached it. Since this transition will retire that owner
    // below, its runtime metadata must be retired as well.
    let supervisor_has_owner = supervisor.active.is_some();
    let (poll_task, publish_failed, recovery_was_superseded) = {
        let mut slot = state.preview_screen.lock().await;
        let recovery_was_superseded = recovery
            .is_some_and(|recovery| !state.capture_recovery_admission_is_current(recovery.epoch));
        let owns_active = slot.active_generation == Some(lease.generation);
        if supervisor_has_owner {
            slot.active = None;
            slot.active_generation = None;
            slot.run_id = None;
        }
        let publish_failed = slot.start_generation == lease.generation
            && (slot.starting.as_ref() == Some(&lease.key) || owns_active);
        if publish_failed && !recovery_was_superseded {
            slot.starting = None;
            slot.starting_layout_intent_id = None;
            slot.source_key = Some(lease.key.source_key.clone());
            slot.status = failed.clone();
        }
        (
            if supervisor_has_owner {
                slot.poll_task.take()
            } else {
                None
            },
            publish_failed && !recovery_was_superseded,
            recovery_was_superseded,
        )
    };
    if let Some(poll_task) = poll_task {
        poll_task.abort();
    }
    // This await completes while the transition still owns its FIFO turn, so a
    // replacement can never cross the panicked generation's native join.
    stop_supervised_screen(supervisor, Some(lease.generation), "panic").await;

    if recovery_was_superseded {
        return retire_superseded_screen_recovery(
            state,
            lease,
            recovery.expect("superseded screen recovery panic retains admission"),
        )
        .await;
    }

    let status = if publish_failed {
        acquire_preview_screen_source(
            state,
            lease.key.source_key.clone(),
            SourceLifecycleStatus::Failed,
            SourceIdentityConfidence::Exact,
        )
        .await;
        failed
    } else {
        preview_screen_status(state).await
    };
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.screen.status", status.clone());
    status
}

async fn stop_owned_native_screen(
    mut active: OwnedNativeScreenPreviewThread,
    generation: Option<u64>,
    reason: &'static str,
) {
    let _ = active.stop_tx.send(NativeScreenCommand::Stop);
    if let Some(join_handle) = active.join_handle.take() {
        join_screen_capture_thread(join_handle, generation, reason).await;
    }
}

#[allow(dead_code)]
pub(crate) async fn preview_screen_restart_snapshot(
    state: &AppState,
) -> Option<PreviewScreenRestartSnapshot> {
    let slot = state.preview_screen.lock().await;
    screen_restart_snapshot_from_slot(&slot)
}

pub(crate) async fn preview_screen_recovery_evidence(
    state: &AppState,
    expected: &PreviewScreenRestartSnapshot,
) -> Option<PreviewScreenRecoveryEvidence> {
    let shared = {
        let slot = state.preview_screen.lock().await;
        if screen_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return None;
        }
        Arc::clone(&slot.active.as_ref()?.shared)
    };
    let (
        capture_callback_count,
        frame_store_publications,
        latest_sequence,
        frame_age_ms,
        actual_width,
        actual_height,
    ) = {
        let capture = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let latest = capture.frame_store.latest();
        (
            capture.capture_callback_count,
            capture.frames_captured,
            latest.as_ref().map(|frame| frame.sequence),
            latest
                .as_ref()
                .map(|frame| frame.captured_at.elapsed().as_millis() as u64),
            latest.as_ref().map(|frame| frame.width),
            latest.as_ref().map(|frame| frame.height),
        )
    };
    {
        let slot = state.preview_screen.lock().await;
        if screen_restart_snapshot_from_slot(&slot).as_ref() != Some(expected)
            || !slot
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(&active.shared, &shared))
        {
            return None;
        }
    }
    Some(PreviewScreenRecoveryEvidence {
        source_key: expected.source_key.clone(),
        generation: expected.generation,
        target_fps: expected.config.target_fps,
        callback_cadence: expected.config.source.callback_cadence,
        capture_callback_count,
        frame_store_publications,
        latest_sequence,
        frame_age_ms,
        configured_width: expected.config.video.width,
        configured_height: expected.config.video.height,
        actual_width,
        actual_height,
    })
}

#[cfg(test)]
pub(crate) async fn force_restart_preview_screen(
    state: AppState,
    expected: &PreviewScreenRestartSnapshot,
) -> PreviewScreenForceRestartResult {
    let transition = acquire_preview_screen_transition(&state).await;
    let Some(prepared) = begin_forced_screen_restart(&state, expected, None).await else {
        drop(transition);
        return PreviewScreenForceRestartResult::RejectedStale;
    };
    let attempt = queue_forced_preview_screen_restart(&state, prepared, "force-recovery-test");
    drop(transition);
    complete_force_restart_preview_screen(&state, attempt).await
}

/// Compare-and-swap the exact Live screen generation and synchronously queue
/// its process-lifetime transition supervisor. Native teardown/startup is not
/// awaited here, so session startup needs to serialize only this short edge.
pub(crate) async fn admit_force_restart_preview_screen(
    state: &AppState,
    expected: &PreviewScreenRestartSnapshot,
    recovery_epoch: u64,
) -> Option<PreviewScreenForceRestartAttempt> {
    if state.process_shutdown_requested()
        || !state.capture_recovery_admission_is_current(recovery_epoch)
    {
        return None;
    }
    let transition = acquire_preview_screen_transition(state).await;
    let prepared = begin_forced_screen_restart(state, expected, Some(recovery_epoch)).await?;
    let attempt = queue_forced_preview_screen_restart(state, prepared, "force-recovery");
    drop(transition);
    Some(attempt)
}

/// Reserve the exact retained failed recovery config for a generation-safe
/// one-click retry, then synchronously hand it to the process supervisor.
pub(crate) async fn admit_failed_preview_screen_recovery_retry(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
    recovery_epoch: u64,
) -> Option<PreviewScreenForceRestartAttempt> {
    if state.process_shutdown_requested()
        || !state.capture_recovery_admission_is_current(recovery_epoch)
    {
        return None;
    }
    let transition = acquire_preview_screen_transition(state).await;
    let prepared = begin_failed_screen_recovery_retry(
        state,
        expected_source_key,
        expected_generation,
        recovery_epoch,
    )
    .await?;
    let attempt = queue_forced_preview_screen_restart(state, prepared, "force-recovery-retry");
    drop(transition);
    Some(attempt)
}

fn queue_forced_preview_screen_restart(
    state: &AppState,
    mut prepared: PreparedScreenStart,
    reason: &'static str,
) -> PreviewScreenForceRestartAttempt {
    let generation = prepared.lease.generation;
    let source_key = prepared.lease.key.source_key.clone();
    let (native_startup_ready_tx, native_startup_ready_rx) = oneshot::channel();
    debug_assert!(prepared.restart_ready.is_none());
    prepared.restart_ready = Some(native_startup_ready_tx);
    log_screen_generation(
        generation,
        reason,
        &prepared.lease.key,
        prepared.include_cursor,
        prepared.exclude_current_process_windows,
    );
    let completion = queue_registered_preview_screen(state.clone(), prepared);
    PreviewScreenForceRestartAttempt {
        generation,
        source_key,
        native_startup_ready: Some(native_startup_ready_rx),
        completion,
    }
}

/// Await an already-admitted screen transition. Dropping this waiter never
/// cancels the process-owned source transition or its native join.
pub(crate) async fn complete_force_restart_preview_screen(
    state: &AppState,
    attempt: PreviewScreenForceRestartAttempt,
) -> PreviewScreenForceRestartResult {
    let PreviewScreenForceRestartAttempt {
        generation,
        source_key,
        native_startup_ready: _,
        completion,
    } = attempt;
    // Recovery needs the exact native transition result. Its independent
    // coordinator watchdog bounds public state; applying the shorter
    // interactive-command timeout here would detach the waiter while teardown
    // and replacement were still process-owned, then misclassify that live
    // attempt as superseded before cadence verification could begin.
    let Ok(status) = completion.await else {
        return PreviewScreenForceRestartResult::RejectedStale;
    };
    let restart_still_current = {
        let slot = state.preview_screen.lock().await;
        slot.start_generation == generation
            && slot.source_key.as_ref() == Some(&source_key)
            && slot.starting.is_none()
    };
    if !restart_still_current {
        return PreviewScreenForceRestartResult::RejectedStale;
    }
    PreviewScreenForceRestartResult::Restarted { status, generation }
}

/// True only while the exact failed recovery generation still owns the
/// terminal screen runtime and its retained private configuration.
pub(crate) async fn failed_preview_screen_retry_is_current(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
) -> bool {
    let slot = state.preview_screen.lock().await;
    failed_screen_recovery_retry_from_slot(&slot, expected_source_key, expected_generation)
        .is_some()
}

#[allow(dead_code)]
fn screen_restart_snapshot_from_slot(
    slot: &PreviewScreenRuntime,
) -> Option<PreviewScreenRestartSnapshot> {
    if slot.status.state != PreviewScreenState::Live || slot.starting.is_some() {
        return None;
    }
    let active = slot.active.as_ref()?;
    let generation = slot.active_generation?;
    let source_key = slot.source_key.clone()?;
    if source_key != source_key_for_source(&active.source)
        || slot.status.source_id.as_ref() != Some(&active.source.source_id)
        || slot.status.source_kind.as_ref() != Some(&active.source.source_kind)
        || slot.status.include_cursor != active.include_cursor
        || slot.status.exclude_current_process_windows != active.exclude_current_process_windows
    {
        return None;
    }
    let config = PreviewScreenRestartConfig {
        source: active.source.clone(),
        ffmpeg_path: active.ffmpeg_path.clone(),
        video: active.video.clone(),
        target_fps: slot.status.target_fps,
        include_cursor: active.include_cursor,
        exclude_current_process_windows: active.exclude_current_process_windows,
        protected_overlay_window_ids: active.protected_overlay_window_ids.clone(),
    };
    let start_key = PreviewScreenStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: config.ffmpeg_path.clone(),
        video: config.video.clone(),
        target_fps: config.target_fps,
        protected_overlay_window_ids: config.protected_overlay_window_ids.clone(),
    };
    Some(PreviewScreenRestartSnapshot {
        source_key,
        generation,
        config_fingerprint: screen_config_fingerprint(
            &start_key,
            config.include_cursor,
            config.exclude_current_process_windows,
        ),
        config,
    })
}

fn failed_screen_recovery_retry_from_slot<'a>(
    slot: &'a PreviewScreenRuntime,
    expected_source_key: &SourceKey,
    expected_generation: u64,
) -> Option<&'a PreviewScreenFailedRecoveryRetry> {
    let retry = slot.failed_recovery_retry.as_ref()?;
    let terminal = matches!(
        slot.status.state,
        PreviewScreenState::Failed
            | PreviewScreenState::PermissionNeeded
            | PreviewScreenState::SourceMissing
    );
    let start_key = PreviewScreenStartKey {
        source_key: retry.source_key.clone(),
        ffmpeg_path: retry.config.ffmpeg_path.clone(),
        video: retry.config.video.clone(),
        target_fps: retry.config.target_fps,
        protected_overlay_window_ids: retry.config.protected_overlay_window_ids.clone(),
    };
    if !terminal
        || slot.active.is_some()
        || slot.active_generation.is_some()
        || slot.starting.is_some()
        || slot.run_id.is_some()
        || slot.start_generation != expected_generation
        || retry.generation != expected_generation
        || &retry.source_key != expected_source_key
        || slot.source_key.as_ref() != Some(expected_source_key)
        || expected_source_key != &source_key_for_source(&retry.config.source)
        || slot.status.source_id.as_ref() != Some(&retry.config.source.source_id)
        || slot.status.source_kind.as_ref() != Some(&retry.config.source.source_kind)
        || slot.status.target_fps != retry.config.target_fps
        || retry.config_fingerprint
            != screen_config_fingerprint(
                &start_key,
                retry.config.include_cursor,
                retry.config.exclude_current_process_windows,
            )
    {
        return None;
    }
    Some(retry)
}

#[allow(dead_code)]
async fn begin_forced_screen_restart(
    state: &AppState,
    expected: &PreviewScreenRestartSnapshot,
    recovery_epoch: Option<u64>,
) -> Option<PreparedScreenStart> {
    let (prepared, starting) = {
        let mut slot = state.preview_screen.lock().await;
        if state.process_shutdown_requested()
            || recovery_epoch
                .is_some_and(|epoch| !state.capture_recovery_admission_is_current(epoch))
        {
            return None;
        }
        if screen_restart_snapshot_from_slot(&slot).as_ref() != Some(expected) {
            return None;
        }

        let config = expected.config.clone();
        let recovery = recovery_epoch.map(|epoch| PreparedScreenRecoveryAdmission {
            epoch,
            previous_status: slot.status.clone(),
            previous_run_id: slot.run_id.clone(),
        });
        let start_key = PreviewScreenStartKey {
            source_key: expected.source_key.clone(),
            ffmpeg_path: config.ffmpeg_path.clone(),
            video: config.video.clone(),
            target_fps: config.target_fps,
            protected_overlay_window_ids: config.protected_overlay_window_ids.clone(),
        };
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let lease = PreviewScreenStartLease {
            key: start_key.clone(),
            generation: slot.start_generation,
        };
        let transition = allocate_screen_transition_ticket(&mut slot);
        slot.failed_recovery_retry = recovery_epoch.map(|_| PreviewScreenFailedRecoveryRetry {
            source_key: expected.source_key.clone(),
            generation: lease.generation,
            config_fingerprint: screen_config_fingerprint(
                &start_key,
                config.include_cursor,
                config.exclude_current_process_windows,
            ),
            config: config.clone(),
        });
        let starting = PreviewScreenStatus {
            state: PreviewScreenState::Starting,
            source_id: Some(config.source.source_id.clone()),
            source_kind: Some(config.source.source_kind.clone()),
            target_fps: config.target_fps,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: None,
            d3d11_texture_available: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: config.include_cursor,
            exclude_current_process_windows: config.exclude_current_process_windows,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(
                "Restarting native screen capture after verified degradation.".to_string(),
            ),
            matched_protected_window_ids: None,
        };
        slot.status = starting.clone();
        slot.run_id = None;
        slot.source_key = Some(expected.source_key.clone());
        slot.starting = Some(start_key);
        slot.starting_layout_intent_id = None;

        let (screen_id, window_id) = match &config.source.source_kind {
            PreviewScreenSourceKind::Screen => (Some(config.source.source_id.clone()), None),
            PreviewScreenSourceKind::Window => (None, Some(config.source.source_id.clone())),
        };
        let params = PreviewScreenStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id,
                window_id,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            video: config.video,
            protected_overlay_window_ids: config.protected_overlay_window_ids,
            ffmpeg_path: Some(config.ffmpeg_path.clone()),
        };
        (
            PreparedScreenStart {
                source: config.source,
                ffmpeg_path: config.ffmpeg_path,
                target_fps: config.target_fps,
                include_cursor: config.include_cursor,
                exclude_current_process_windows: config.exclude_current_process_windows,
                source_key: expected.source_key.clone(),
                params,
                lease,
                layout_intent_id: None,
                transition,
                restart_ready: None,
                recovery,
            },
            starting,
        )
    };

    state.emit_event("preview.screen.status", starting);
    Some(prepared)
}

async fn begin_failed_screen_recovery_retry(
    state: &AppState,
    expected_source_key: &SourceKey,
    expected_generation: u64,
    recovery_epoch: u64,
) -> Option<PreparedScreenStart> {
    let (prepared, starting) = {
        let mut slot = state.preview_screen.lock().await;
        if state.process_shutdown_requested()
            || !state.capture_recovery_admission_is_current(recovery_epoch)
        {
            return None;
        }
        let config = failed_screen_recovery_retry_from_slot(
            &slot,
            expected_source_key,
            expected_generation,
        )?
        .config
        .clone();
        let recovery = PreparedScreenRecoveryAdmission {
            epoch: recovery_epoch,
            previous_status: slot.status.clone(),
            previous_run_id: slot.run_id.clone(),
        };
        let start_key = PreviewScreenStartKey {
            source_key: expected_source_key.clone(),
            ffmpeg_path: config.ffmpeg_path.clone(),
            video: config.video.clone(),
            target_fps: config.target_fps,
            protected_overlay_window_ids: config.protected_overlay_window_ids.clone(),
        };
        slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
        let lease = PreviewScreenStartLease {
            key: start_key.clone(),
            generation: slot.start_generation,
        };
        let transition = allocate_screen_transition_ticket(&mut slot);
        slot.failed_recovery_retry = Some(PreviewScreenFailedRecoveryRetry {
            source_key: expected_source_key.clone(),
            generation: lease.generation,
            config_fingerprint: screen_config_fingerprint(
                &start_key,
                config.include_cursor,
                config.exclude_current_process_windows,
            ),
            config: config.clone(),
        });
        let starting = PreviewScreenStatus {
            state: PreviewScreenState::Starting,
            source_id: Some(config.source.source_id.clone()),
            source_kind: Some(config.source.source_kind.clone()),
            target_fps: config.target_fps,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: None,
            d3d11_texture_available: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: config.include_cursor,
            exclude_current_process_windows: config.exclude_current_process_windows,
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Retrying the failed native screen recovery generation.".to_string()),
            matched_protected_window_ids: None,
        };
        slot.status = starting.clone();
        slot.run_id = None;
        slot.source_key = Some(expected_source_key.clone());
        slot.starting = Some(start_key);
        slot.starting_layout_intent_id = None;

        let (screen_id, window_id) = match &config.source.source_kind {
            PreviewScreenSourceKind::Screen => (Some(config.source.source_id.clone()), None),
            PreviewScreenSourceKind::Window => (None, Some(config.source.source_id.clone())),
        };
        let params = PreviewScreenStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id,
                window_id,
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            video: config.video.clone(),
            protected_overlay_window_ids: config.protected_overlay_window_ids.clone(),
            ffmpeg_path: Some(config.ffmpeg_path.clone()),
        };
        (
            PreparedScreenStart {
                source: config.source,
                ffmpeg_path: config.ffmpeg_path,
                target_fps: config.target_fps,
                include_cursor: config.include_cursor,
                exclude_current_process_windows: config.exclude_current_process_windows,
                source_key: expected_source_key.clone(),
                params,
                lease,
                layout_intent_id: None,
                transition,
                restart_ready: None,
                recovery: Some(recovery),
            },
            starting,
        )
    };
    state.emit_event("preview.screen.status", starting);
    Some(prepared)
}

fn signal_screen_restart_ready(restart_ready: &mut Option<oneshot::Sender<()>>) {
    if let Some(restart_ready) = restart_ready.take() {
        let _ = restart_ready.send(());
    }
}

fn signal_screen_layout_admission(
    admission_ready: &mut Option<oneshot::Sender<Option<PreviewScreenStartingIdentity>>>,
    identity: Option<PreviewScreenStartingIdentity>,
) {
    if let Some(admission_ready) = admission_ready.take() {
        let _ = admission_ready.send(identity);
    }
}

pub async fn stop_preview_screen(state: &AppState) -> PreviewScreenStatus {
    let stop = begin_preview_screen_stop(state).await;
    finish_preview_screen_stop(stop).await
}

pub(crate) async fn begin_preview_screen_stop(state: &AppState) -> PreviewScreenStop {
    let transition_guard = acquire_preview_screen_transition(state).await;
    begin_preview_screen_stop_with_transition(state, transition_guard).await
}

/// Acquire transition ownership before a layout-intent mutex. The caller can
/// then perform its stale-intent check and detach atomically without waiting
/// for native shutdown while blocking newer intents.
pub(crate) async fn acquire_preview_screen_transition(
    state: &AppState,
) -> PreviewScreenTransitionGuard {
    let transition_gate = {
        let slot = state.preview_screen.lock().await;
        Arc::clone(&slot.transition_gate)
    };
    transition_gate.lock_owned().await
}

pub(crate) async fn begin_preview_screen_stop_with_transition(
    state: &AppState,
    transition_guard: PreviewScreenTransitionGuard,
) -> PreviewScreenStop {
    let mut stop = try_begin_preview_screen_stop_serialized(state, false, None, None)
        .await
        .expect("unconditional screen stop admission");
    stop._transition_guard = Some(transition_guard);
    stop
}

/// Cancel only a generation which is still pending startup. Transition
/// ownership blocks competing command admission, while the Starting check and
/// runtime invalidation share the preview lock. A late native Live publication
/// therefore wins cleanly instead of being torn down from stale readiness.
pub(crate) async fn begin_preview_screen_stop_if_starting_with_transition(
    state: &AppState,
    transition_guard: PreviewScreenTransitionGuard,
    expected: &PreviewScreenStartingIdentity,
) -> Option<PreviewScreenStop> {
    let mut stop =
        try_begin_preview_screen_stop_serialized(state, false, Some(expected), None).await?;
    stop._transition_guard = Some(transition_guard);
    Some(stop)
}

fn screen_starting_identity_from_slot(
    slot: &PreviewScreenRuntime,
) -> Option<PreviewScreenStartingIdentity> {
    let starting = slot.starting.as_ref()?;
    (slot.status.state == PreviewScreenState::Starting).then(|| PreviewScreenStartingIdentity {
        source_key: starting.source_key.clone(),
        generation: slot.start_generation,
        layout_intent_id: slot.starting_layout_intent_id,
    })
}

#[cfg(test)]
pub(crate) async fn preview_screen_status_and_starting_identity(
    state: &AppState,
) -> (PreviewScreenStatus, Option<PreviewScreenStartingIdentity>) {
    let slot = state.preview_screen.lock().await;
    (
        slot.status.clone(),
        screen_starting_identity_from_slot(&slot),
    )
}

/// Release only an abandoned, already-live source generation. A replacement
/// owner can never be stopped by a late transaction cleanup.
pub(crate) async fn stop_abandoned_screen_generation(
    state: &AppState,
    expected: &(SourceKey, u64),
) -> Option<PreviewScreenStop> {
    // Exact-generation CAS registers the supervisor ticket immediately. Do
    // not wait for the public transition gate: it may belong to native close.
    // The process-owned supervisor still serializes actual driver teardown.
    try_begin_preview_screen_stop_serialized(state, false, None, Some(expected)).await
}

async fn try_begin_preview_screen_stop_serialized(
    state: &AppState,
    force_shutdown: bool,
    expected_starting: Option<&PreviewScreenStartingIdentity>,
    expected_active: Option<&(SourceKey, u64)>,
) -> Option<PreviewScreenStop> {
    // Keep runtime intent and the Preview consumer transfer on one admission
    // edge. Cancellation while waiting for the registry occurs before either is
    // changed; after both guards are owned there is no suspension before the
    // stop ticket is registered.
    let (status, poll_task, generation, transition) = {
        let mut slot = state.preview_screen.lock().await;
        if expected_active
            .is_some_and(|expected| source_identity_locked(&slot).as_ref() != Some(expected))
        {
            return None;
        }

        if let Some(expected) = expected_starting
            && screen_starting_identity_from_slot(&slot).as_ref() != Some(expected)
        {
            return None;
        }
        let mut registry = state.source_registry.lock().await;
        let keep_alive = if let Some(source_key) = slot.source_key.as_ref() {
            let snapshot = registry.release(source_key, &SourceConsumerReason::Preview);
            !force_shutdown
                && snapshot
                    .entries
                    .iter()
                    .find(|entry| &entry.key == source_key)
                    .is_some_and(|entry| !entry.consumers.is_empty())
        } else {
            false
        };
        if keep_alive {
            let mut status = slot.status.clone();
            status.updated_at = Utc::now().to_rfc3339();
            status.message =
                Some("Preview consumer released; screen source is still in use.".to_string());
            slot.status = status.clone();
            (status, None, None, None)
        } else {
            let status = idle_status(Some(
                "Stopping native screen preview; teardown remains exclusively owned.".to_string(),
            ));
            let generation = slot.active_generation;
            slot.status = status.clone();
            slot.run_id = None;
            slot.source_key = None;
            slot.starting = None;
            slot.starting_layout_intent_id = None;
            slot.active_generation = None;
            slot.active = None;
            end_screen_capture_now(&mut slot);
            let transition = allocate_screen_transition_ticket(&mut slot);
            (
                slot.status.clone(),
                slot.poll_task.take(),
                generation,
                Some(transition),
            )
        }
    };

    if let Some(task) = poll_task {
        task.abort();
    }
    let completion = transition.map(|transition| {
        queue_public_screen_stop(state.clone(), transition, generation, status.clone())
    });
    if completion.is_none() {
        state.emit_event("preview.screen.status", status.clone());
        return Some(PreviewScreenStop {
            status,
            completion: None,
            _transition_guard: None,
        });
    }
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.screen.status", status.clone());
    Some(PreviewScreenStop {
        status,
        completion,
        _transition_guard: None,
    })
}

pub(crate) async fn finish_preview_screen_stop(mut stop: PreviewScreenStop) -> PreviewScreenStatus {
    // The command was already enqueued under admission ownership. Releasing
    // this guard lets newer commands enqueue behind it while the supervisor
    // retains exclusive physical ownership.
    drop(stop._transition_guard.take());
    if let Some(mut completion) = stop.completion.take()
        && let Ok(Ok(status)) =
            tokio::time::timeout(SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT, &mut completion).await
    {
        return status;
    }
    stop.status
}

/// Graceful application shutdown drains the physical screen owner even when a
/// stale logical consumer remains registered. The command wait is bounded; a
/// slow native join stays owned by the process-lifetime FIFO supervisor.
pub(crate) async fn shutdown_preview_screen(state: &AppState) -> bool {
    shutdown_preview_screen_with_timeout(state, SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT).await
}

async fn shutdown_preview_screen_with_timeout(state: &AppState, timeout: Duration) -> bool {
    let transition_guard = acquire_preview_screen_transition(state).await;
    let mut stop = try_begin_preview_screen_stop_serialized(state, true, None, None)
        .await
        .expect("unconditional screen shutdown admission");
    stop._transition_guard = Some(transition_guard);
    drop(stop._transition_guard.take());
    let Some(mut completion) = stop.completion.take() else {
        return true;
    };
    matches!(
        tokio::time::timeout(timeout, &mut completion).await,
        Ok(Ok(_))
    )
}

fn queue_public_screen_stop(
    state: AppState,
    transition: PreviewScreenTransitionTicket,
    generation: Option<u64>,
    admitted_status: PreviewScreenStatus,
) -> oneshot::Receiver<PreviewScreenStatus> {
    let source_transition_guard = state.source_transition_fence.begin();
    let (completion_tx, completion_rx) = oneshot::channel();
    let supervisor_state = state.clone();
    state.spawn_process_task(async move {
        let _source_transition_guard = source_transition_guard;
        wait_for_screen_transition_turn(&transition.order, transition.sequence).await;
        let turn =
            PreviewScreenTransitionTurn::new(Arc::clone(&transition.order), transition.sequence);
        {
            let mut supervisor = transition.native_supervisor.lock().await;
            stop_supervised_screen(&mut supervisor, generation, "stop").await;
        }
        // Native ownership is now fully retired. Release the FIFO before
        // publishing status so diagnostics latency cannot delay the next source.
        drop(turn);
        let status = {
            let mut slot = supervisor_state.preview_screen.lock().await;
            if slot.status == admitted_status && slot.starting.is_none() {
                let status = idle_status(Some(SCREEN_PREVIEW_STOPPED_MESSAGE.to_string()));
                slot.status = status.clone();
                status
            } else {
                slot.status.clone()
            }
        };
        {
            let mut diagnostics = supervisor_state.diagnostics.lock().await;
            *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
        }
        supervisor_state.emit_event("preview.screen.status", status.clone());
        let _ = completion_tx.send(status);
    });
    completion_rx
}

#[cfg(test)]
fn queue_supervised_screen_stop(
    transition: PreviewScreenTransitionTicket,
    generation: Option<u64>,
    reason: &'static str,
) -> oneshot::Receiver<()> {
    let (completion_tx, completion_rx) = oneshot::channel();
    tokio::spawn(async move {
        wait_for_screen_transition_turn(&transition.order, transition.sequence).await;
        let turn =
            PreviewScreenTransitionTurn::new(Arc::clone(&transition.order), transition.sequence);
        {
            let mut supervisor = transition.native_supervisor.lock().await;
            stop_supervised_screen(&mut supervisor, generation, reason).await;
        }
        drop(turn);
        let _ = completion_tx.send(());
    });
    completion_rx
}

pub(crate) async fn source_iso_protected_overlay_window_ids(state: &AppState) -> Vec<u32> {
    state
        .preview_screen
        .lock()
        .await
        .protected_overlay_window_ids
        .clone()
}

pub async fn preview_screen_status(state: &AppState) -> PreviewScreenStatus {
    let (shared, target_fps) = {
        let slot = state.preview_screen.lock().await;
        let Some(active) = slot.active.as_ref() else {
            return slot.status.clone();
        };
        (Arc::clone(&active.shared), slot.status.target_fps)
    };

    let snapshot = screen_shared_snapshot(&shared);
    let status = {
        let mut slot = state.preview_screen.lock().await;
        if slot
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&active.shared, &shared))
        {
            apply_screen_snapshot_to_status(&mut slot.status, &snapshot, target_fps);
        }
        slot.status.clone()
    };

    {
        let camera_frame_store_stats =
            crate::preview_camera::preview_camera_frame_store_stats(state).await;
        let mut diagnostics = state.diagnostics.lock().await;
        let stats = apply_preview_screen_source_stats(diagnostics.clone(), &status);
        let stats = apply_preview_screen_capture_stats(stats, snapshot.capture);
        let stats = apply_preview_screen_capture_timing_stats(stats, snapshot.capture_timings);
        *diagnostics = apply_preview_source_frame_store_stats(
            stats,
            camera_frame_store_stats,
            snapshot.frame_store_stats,
        );
    }

    status
}

pub async fn preview_screen_frame_store_stats(state: &AppState) -> FrameStoreStats {
    let shared = {
        let slot = state.preview_screen.lock().await;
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

pub async fn preview_screen_latest_frame_info(state: &AppState) -> Option<PreviewScreenFrameInfo> {
    let shared = {
        let slot = state.preview_screen.lock().await;
        Arc::clone(&slot.active.as_ref()?.shared)
    };
    let frame = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .frame_store
        .latest()?;
    Some(PreviewScreenFrameInfo {
        sequence: frame.sequence,
        width: frame.width,
        height: frame.height,
        frame_age_ms: frame.captured_at.elapsed().as_millis() as u64,
    })
}

pub(crate) fn source_identity_locked(slot: &PreviewScreenRuntime) -> Option<(SourceKey, u64)> {
    slot.active.as_ref()?;
    Some((slot.source_key.clone()?, slot.active_generation?))
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn available_frame_source_locked(
    slot: &PreviewScreenRuntime,
) -> Option<PreviewScreenFrameSource> {
    (slot.status.state == PreviewScreenState::Live)
        .then(|| frame_source_locked(slot))
        .flatten()
}

/// The frame source names what the running capture delivers: its own
/// source and generation. `slot.source_key` moves to the next source at
/// admission, before the stream does (plan 210 S3), and a compositor that
/// adopted it then would draw nothing under a scene still naming the
/// previous source.
pub(crate) fn frame_source_locked(slot: &PreviewScreenRuntime) -> Option<PreviewScreenFrameSource> {
    let active = slot.active.as_ref()?;
    let generation = slot.active_generation?;
    Some(PreviewScreenFrameSource {
        shared: Arc::clone(&active.shared),
        source_key: Some(source_key_for_source(&active.source)),
        generation,
    })
}

pub async fn preview_screen_frame_source(state: &AppState) -> Option<PreviewScreenFrameSource> {
    frame_source_locked(&*state.preview_screen.lock().await)
}

pub fn try_preview_screen_frame_source(
    state: &AppState,
) -> Result<Option<PreviewScreenFrameSource>, ()> {
    let slot = state.preview_screen.try_lock().map_err(|_| ())?;
    let Some(active) = slot.active.as_ref() else {
        return Ok(None);
    };
    let Some(generation) = slot.active_generation else {
        return Ok(None);
    };
    Ok(Some(PreviewScreenFrameSource {
        shared: Arc::clone(&active.shared),
        source_key: Some(source_key_for_source(&active.source)),
        generation,
    }))
}

/// Test-only: install a Live screen generation with a deterministic frame,
/// without exposing the module-private native source/session fields.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) async fn test_install_live_screen_generation(
    state: &AppState,
    source_id: &str,
    generation: u64,
    sequence: u64,
    video: &VideoSettings,
) {
    let source = SelectedScreenSource {
        source_id: source_id.to_string(),
        source_kind: if source_id.starts_with("window:") {
            PreviewScreenSourceKind::Window
        } else {
            PreviewScreenSourceKind::Screen
        },
        callback_cadence: if source_id.starts_with("screen:screencapturekit:") {
            ScreenCaptureCallbackCadence::Authoritative
        } else {
            ScreenCaptureCallbackCadence::DamageDriven
        },
        display_id: None,
        window_id: None,
    };
    let source_key = source_key_for_source(&source);
    let shared = PreviewScreenShared::with_privacy(Arc::clone(&state.screen_privacy)).into_shared();
    {
        // Through the gate, like a real first frame: a fixture installed while
        // hidden starts frosted.
        let mut guard = shared.lock().unwrap();
        guard.capture_generation = generation.max(1);
        guard.frames_captured = sequence;
        publish_gated_bgra_frame(
            &mut guard,
            sequence,
            video.width,
            video.height,
            vec![0; video.width as usize * video.height as usize * 4],
            Instant::now(),
        );
    }
    let mut slot = state.preview_screen.lock().await;
    slot.start_generation = generation.max(1);
    slot.active_generation = Some(slot.start_generation);
    slot.source_key = Some(source_key);
    slot.starting = None;
    slot.starting_layout_intent_id = None;
    slot.status.state = PreviewScreenState::Live;
    slot.status.source_id = Some(source_id.to_string());
    slot.status.source_kind = Some(source.source_kind.clone());
    slot.status.target_fps = video.fps;
    slot.status.width = Some(video.width);
    slot.status.height = Some(video.height);
    slot.status.requested_width = Some(video.width);
    slot.status.requested_height = Some(video.height);
    slot.status.actual_width = Some(video.width);
    slot.status.actual_height = Some(video.height);
    slot.status.frames_captured = sequence;
    slot.status.sequence = Some(sequence);
    slot.status.include_cursor = true;
    slot.status.exclude_current_process_windows = false;
    slot.capture_ended = Some(capture_ended_flag(&shared));
    slot.active = Some(NativeScreenPreviewThread {
        shared,
        source,
        ffmpeg_path: resolve_ffmpeg_path(None),
        video: video.clone(),
        include_cursor: true,
        exclude_current_process_windows: false,
        protected_overlay_window_ids: Vec::new(),
    });
}

/// Test-only: publish arbitrary BGRA bytes through the installed fixture
/// capture's real publish point (the Hide screen gate included). Returns
/// false without a live fixture.
#[cfg(test)]
pub(crate) async fn test_publish_screen_bgra(
    state: &AppState,
    sequence: u64,
    bytes: Vec<u8>,
    captured_at: Instant,
) -> bool {
    let (width, height, shared) = {
        let slot = state.preview_screen.lock().await;
        let Some(active) = slot.active.as_ref() else {
            return false;
        };
        (
            active.video.width,
            active.video.height,
            Arc::clone(&active.shared),
        )
    };
    assert_eq!(bytes.len(), width as usize * height as usize * 4);
    let mut shared = shared.lock().unwrap();
    shared.frames_captured = sequence;
    publish_gated_bgra_frame(&mut shared, sequence, width, height, bytes, captured_at);
    true
}

/// Test-only: the installed capture reports, as a ScreenCaptureKit idle
/// callback does, that nothing changed at `evidence_at`.
#[cfg(test)]
pub(crate) async fn test_confirm_screen_current(state: &AppState, evidence_at: Instant) {
    let shared = {
        let slot = state.preview_screen.lock().await;
        slot.active
            .as_ref()
            .map(|active| Arc::clone(&active.shared))
    };
    if let Some(shared) = shared {
        confirm_screen_current_at(&shared, evidence_at);
    }
}

/// Test-only: live frames the fixture capture held back while hidden.
#[cfg(test)]
pub(crate) async fn test_privacy_held_frames(state: &AppState) -> u64 {
    let slot = state.preview_screen.lock().await;
    slot.active
        .as_ref()
        .map(|active| active.shared.lock().unwrap().privacy_held_frames)
        .unwrap_or(0)
}

/// Paint an installed fixture capture without a native producer. The frame's
/// identity, generation and publication still use the real capture store.
#[cfg(test)]
pub(crate) async fn test_publish_screen_pixels(
    state: &AppState,
    sequence: u64,
    pixel: [u8; 4],
    captured_at: Instant,
) -> [u64; 4] {
    let began = Instant::now();
    let (width, height, shared) = {
        let slot = state.preview_screen.lock().await;
        let Some(active) = slot.active.as_ref() else {
            return [0; 4];
        };
        (
            active.video.width,
            active.video.height,
            Arc::clone(&active.shared),
        )
    };
    let admitted = Instant::now();
    // A recycled store buffer filled outside the lock, as the native callback
    // does: a fresh full-frame allocation per fixture frame can stall the
    // fixture on a busy Mac (the camera twin's 66 ms stall, S2.5).
    let mut pixels = shared
        .lock()
        .unwrap()
        .frame_store
        .checkout_overwrite_buffer((width * height) as usize * pixel.len());
    crate::frame_store::fill_with_pixel(&mut pixels, &pixel);
    // Match native callbacks: publishing owns a generation's shared store,
    // independently of the source admission authority, and goes through the
    // Hide screen gate (plan 210 S7).
    let allocated = Instant::now();
    let mut shared = shared.lock().unwrap();
    let locked = Instant::now();
    shared.frames_captured = sequence;
    publish_gated_bgra_frame(&mut shared, sequence, width, height, pixels, captured_at);
    let published = Instant::now();
    [
        admitted.duration_since(began).as_micros() as u64,
        allocated.duration_since(admitted).as_micros() as u64,
        locked.duration_since(allocated).as_micros() as u64,
        published.duration_since(locked).as_micros() as u64,
    ]
}

#[cfg(test)]
pub(crate) async fn test_install_starting_screen_generation(
    state: &AppState,
    source_id: &str,
    video: &VideoSettings,
    layout_intent_id: Option<u64>,
) -> PreviewScreenStartingIdentity {
    let source = SelectedScreenSource {
        source_id: source_id.to_string(),
        source_kind: PreviewScreenSourceKind::Screen,
        callback_cadence: if source_id.starts_with("screen:screencapturekit:") {
            ScreenCaptureCallbackCadence::Authoritative
        } else {
            ScreenCaptureCallbackCadence::DamageDriven
        },
        display_id: None,
        window_id: None,
    };
    let source_key = source_key_for_source(&source);
    let start_key = PreviewScreenStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: resolve_ffmpeg_path(None),
        video: video.clone(),
        target_fps: video.fps,
        protected_overlay_window_ids: Vec::new(),
    };
    let mut slot = state.preview_screen.lock().await;
    let mut registry = state.source_registry.lock().await;
    registry.acquire(source_key.clone(), SourceConsumerReason::Preview);
    registry.set_status(source_key.clone(), SourceLifecycleStatus::Starting);
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    slot.active_generation = None;
    slot.active = None;
    slot.source_key = Some(source_key.clone());
    slot.starting = Some(start_key);
    slot.starting_layout_intent_id = layout_intent_id;
    slot.status = PreviewScreenStatus {
        state: PreviewScreenState::Starting,
        source_id: Some(source_id.to_string()),
        source_kind: Some(PreviewScreenSourceKind::Screen),
        target_fps: video.fps,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        include_cursor: true,
        exclude_current_process_windows: false,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string()),
        matched_protected_window_ids: None,
    };
    PreviewScreenStartingIdentity {
        source_key,
        generation: slot.start_generation,
        layout_intent_id,
    }
}

/// Test-only: replace the active screen owner with a same-key new generation
/// and deterministic frame, returning the new generation identity.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) async fn test_advance_live_screen_generation(state: &AppState, sequence: u64) -> u64 {
    let mut slot = state.preview_screen.lock().await;
    let active = slot.active.as_ref().expect("test live screen");
    let source = active.source.clone();
    let ffmpeg_path = active.ffmpeg_path.clone();
    let video = active.video.clone();
    let include_cursor = active.include_cursor;
    let exclude_current_process_windows = active.exclude_current_process_windows;
    let protected_overlay_window_ids = active.protected_overlay_window_ids.clone();
    let width = slot.status.width.unwrap_or(video.width).max(1);
    let height = slot.status.height.unwrap_or(video.height).max(1);
    let shared = PreviewScreenShared::with_privacy(Arc::clone(&state.screen_privacy)).into_shared();
    let generation = slot.start_generation.wrapping_add(1).max(1);
    {
        let mut guard = shared.lock().unwrap();
        guard.capture_generation = generation;
        guard.frames_captured = sequence;
        publish_gated_bgra_frame(
            &mut guard,
            sequence,
            width,
            height,
            vec![0; width as usize * height as usize * 4],
            Instant::now(),
        );
    }
    slot.start_generation = generation;
    slot.active_generation = Some(generation);
    slot.status.state = PreviewScreenState::Live;
    slot.status.frames_captured = sequence;
    slot.status.sequence = Some(sequence);
    slot.status.actual_width = Some(width);
    slot.status.actual_height = Some(height);
    slot.active = Some(NativeScreenPreviewThread {
        shared,
        source,
        ffmpeg_path,
        video,
        include_cursor,
        exclude_current_process_windows,
        protected_overlay_window_ids,
    });
    generation
}

/// Test-only: retire the installed fixture capture the way the
/// stop-then-start path does before its new session exists.
#[cfg(test)]
pub(crate) async fn test_detach_live_screen(state: &AppState) {
    detach_screen_runtime_for_native_transition(state, false).await;
}

/// Test-only: change the installed fixture capture's source in place, the
/// way a ScreenCaptureKit swap does (plan 210 S3): the same store, a new
/// generation stamped on frames from here on, the gate's cursor fresh.
#[cfg(test)]
pub(crate) async fn test_swap_live_screen_generation(
    state: &AppState,
    source_id: &str,
    generation: u64,
) {
    let mut slot = state.preview_screen.lock().await;
    let source = SelectedScreenSource {
        source_id: source_id.to_string(),
        source_kind: if source_id.starts_with("window:") {
            PreviewScreenSourceKind::Window
        } else {
            PreviewScreenSourceKind::Screen
        },
        callback_cadence: if source_id.starts_with("screen:screencapturekit:") {
            ScreenCaptureCallbackCadence::Authoritative
        } else {
            ScreenCaptureCallbackCadence::DamageDriven
        },
        display_id: None,
        window_id: None,
    };
    let active = slot.active.as_mut().expect("test live screen");
    begin_capture_generation(&mut active.shared.lock().unwrap(), generation);
    active.source = source.clone();
    slot.start_generation = generation;
    slot.active_generation = Some(generation);
    slot.source_key = Some(source_key_for_source(&source));
    slot.status.source_id = Some(source_id.to_string());
    slot.status.source_kind = Some(source.source_kind);
}

pub async fn latest_preview_screen_png(
    state: &AppState,
    requested_max_width: Option<u32>,
) -> Option<Vec<u8>> {
    let frame = {
        let slot = state.preview_screen.lock().await;
        let active = slot.active.as_ref()?;
        let shared = Arc::clone(&active.shared);
        drop(slot);
        let guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.frame_store.latest()?
    };

    let max_width = preview_screen_png_max_width(requested_max_width);
    tokio::task::spawn_blocking(move || encode_preview_screen_png(frame, max_width))
        .await
        .ok()
        .flatten()
}

/// Latest-wins, uncompressed proof-surface transport for Windows. The BMP
/// wrapper carries the capture store's newest BGRA frame without PNG encode
/// work and exposes its sequence so clients can skip duplicate frames.
pub async fn latest_preview_screen_bmp(
    state: &AppState,
    requested_max_width: Option<u32>,
    cursor: Option<PreviewBmpCursor>,
    format: crate::preview_bmp::PreviewFrameFormat,
) -> Option<LatestPreviewBmpPoll> {
    let (generation, frame) = {
        let slot = state.preview_screen.lock().await;
        let active = slot.active.as_ref()?;
        let generation = slot.run_id.clone()?;
        let shared = Arc::clone(&active.shared);
        drop(slot);
        let guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (generation, guard.frame_store.latest()?)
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
    let max_width = preview_screen_png_max_width(requested_max_width);
    tokio::task::spawn_blocking(move || {
        let bytes = latest_preview_screen_bgra_bytes(&frame)?;
        match format {
            crate::preview_bmp::PreviewFrameFormat::Bmp => encode_latest_bgra_bmp(
                cursor.as_ref(),
                generation,
                frame.sequence,
                frame.width,
                frame.height,
                bytes.as_ref(),
                max_width,
            ),
            crate::preview_bmp::PreviewFrameFormat::I420 => crate::preview_bmp::encode_latest_i420(
                cursor.as_ref(),
                generation,
                frame.sequence,
                frame.width,
                frame.height,
                bytes.as_ref(),
                max_width,
            ),
        }
    })
    .await
    .ok()
    .flatten()
    .map(|poll| poll.captured_at(captured_at))
}

/// Materialize BGRA bytes only for the authenticated latest-frame proof route.
/// Production macOS capture intentionally leaves `bytes` empty while retaining
/// the source CVPixelBuffer for zero-copy Metal composition. A one-shot smoke
/// or fallback poll still needs truthful pixels, so read back that retained
/// buffer here without changing the capture callback or normal compositor path.
fn latest_preview_screen_bgra_bytes(
    frame: &FrameHandle<PreviewScreenPixelFormat>,
) -> Option<Cow<'_, [u8]>> {
    let row_bytes = usize::try_from(frame.width).ok()?.checked_mul(4)?;
    let expected_len = row_bytes.checked_mul(usize::try_from(frame.height).ok()?)?;
    if frame.bytes.len() >= expected_len {
        return Some(Cow::Borrowed(&frame.bytes[..expected_len]));
    }

    #[cfg(target_os = "macos")]
    {
        let pixel_buffer = frame.source_pixel_buffer.as_ref()?.pixel_buffer();
        let lock_result =
            unsafe { CVPixelBufferLockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly) };
        if lock_result != 0 {
            return None;
        }

        let copied = (|| {
            let source_stride = CVPixelBufferGetBytesPerRow(pixel_buffer);
            if source_stride < row_bytes {
                return None;
            }
            let base_address = CVPixelBufferGetBaseAddress(pixel_buffer);
            if base_address.is_null() {
                return None;
            }
            let mut bytes = vec![0_u8; expected_len];
            unsafe {
                let source = base_address.cast::<u8>();
                for row in 0..usize::try_from(frame.height).ok()? {
                    let source_row = source.add(row.checked_mul(source_stride)?);
                    let target_start = row.checked_mul(row_bytes)?;
                    let target_end = target_start.checked_add(row_bytes)?;
                    bytes[target_start..target_end]
                        .copy_from_slice(std::slice::from_raw_parts(source_row, row_bytes));
                }
            }
            Some(bytes)
        })();

        unsafe {
            CVPixelBufferUnlockBaseAddress(pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
        }
        copied.map(Cow::Owned)
    }

    #[cfg(not(target_os = "macos"))]
    None
}

fn encode_preview_screen_png(
    frame: FrameHandle<PreviewScreenPixelFormat>,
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
    let (rgba, width, height) =
        downscale_rgba_for_preview(rgba, frame.width, frame.height, max_width);

    let mut png = Vec::new();
    let encoder = PngEncoder::new(&mut png);
    encoder
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

fn preview_screen_png_max_width(requested_max_width: Option<u32>) -> u32 {
    requested_max_width
        .unwrap_or(PREVIEW_SCREEN_DEFAULT_DEBUG_PNG_WIDTH)
        .clamp(1, PREVIEW_SCREEN_MAX_DEBUG_PNG_WIDTH)
}

#[cfg(any(target_os = "macos", test))]
fn choose_preview_dimensions(
    source_width: u32,
    source_height: u32,
    video: &VideoSettings,
) -> (u32, u32) {
    let source_width = source_width.max(1);
    let source_height = source_height.max(1);
    let max_width = video
        .width
        .clamp(1, PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_WIDTH);
    let max_height = video
        .height
        .clamp(1, PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_HEIGHT);
    let scale = (f64::from(max_width) / f64::from(source_width))
        .min(f64::from(max_height) / f64::from(source_height))
        .clamp(0.001, 1.0);
    let width = (f64::from(source_width) * scale).round().max(1.0) as u32;
    let height = (f64::from(source_height) * scale).round().max(1.0) as u32;
    (width, height)
}

// Backing scales live in [1, 4] on shipping Macs (2x Retina, fractional
// "looks like" modes land between); anything outside that range is a broken
// display-mode readback and must not distort the capture request.
#[cfg(any(target_os = "macos", test))]
fn clamp_backing_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(1.0, 4.0)
    } else {
        1.0
    }
}

#[cfg(any(target_os = "macos", test))]
fn points_to_pixels(points: f64, scale: f64) -> u32 {
    (points.max(0.0) * clamp_backing_scale(scale))
        .round()
        .max(1.0) as u32
}

#[cfg(target_os = "macos")]
pub(crate) use macos::window_frame_is_capturable;

/// Shared F-021 decision for live capture and scene stills, independent of SCK.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn window_rect_is_capturable(
    frame: (f64, f64, f64, f64),
    displays: impl IntoIterator<Item = (f64, f64, f64, f64)>,
) -> bool {
    let (x, y, width, height) = frame;
    [x, y, width, height].iter().all(|value| value.is_finite())
        && width >= 1.0
        && height >= 1.0
        && displays
            .into_iter()
            .any(|(dx, dy, dw, dh)| rects_intersect(dx, dy, dw, dh, x, y, width, height))
}

#[cfg(any(target_os = "macos", test))]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn rects_intersect(
    a_x: f64,
    a_y: f64,
    a_width: f64,
    a_height: f64,
    b_x: f64,
    b_y: f64,
    b_width: f64,
    b_height: f64,
) -> bool {
    a_width > 0.0
        && a_height > 0.0
        && b_width > 0.0
        && b_height > 0.0
        && a_x < b_x + b_width
        && b_x < a_x + a_width
        && a_y < b_y + b_height
        && b_y < a_y + a_height
}

#[cfg(any(target_os = "macos", test))]
fn rect_contains_point(
    origin_x: f64,
    origin_y: f64,
    width: f64,
    height: f64,
    x: f64,
    y: f64,
) -> bool {
    x >= origin_x
        && x < origin_x + width.max(0.0)
        && y >= origin_y
        && y < origin_y + height.max(0.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
struct PreviewScreenCaptureRequest {
    native_width: u32,
    native_height: u32,
    requested_width: u32,
    requested_height: u32,
    requested_fps: u32,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    queue_depth: u32,
    preserves_aspect_ratio: bool,
    scales_to_fit: bool,
}

#[cfg(any(target_os = "macos", test))]
fn select_preview_screen_capture_request(
    source_kind: &PreviewScreenSourceKind,
    source_width: u32,
    source_height: u32,
    video: &VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
) -> PreviewScreenCaptureRequest {
    let native_width = source_width.max(1);
    let native_height = source_height.max(1);
    let (requested_width, requested_height) =
        choose_preview_dimensions(native_width, native_height, video);

    PreviewScreenCaptureRequest {
        native_width,
        native_height,
        requested_width,
        requested_height,
        requested_fps: video.fps.clamp(1, 120),
        include_cursor,
        exclude_current_process_windows,
        queue_depth: PREVIEW_SCREEN_CAPTURE_QUEUE_DEPTH,
        preserves_aspect_ratio: true,
        scales_to_fit: matches!(source_kind, PreviewScreenSourceKind::Window),
    }
}

/// W117: the size a running capture took from its window, and what the status
/// says of it.
#[derive(Debug, Clone, PartialEq)]
struct FollowedWindowSize {
    capture_request: PreviewScreenCaptureRequest,
    message: String,
}

/// W117: the capture a shared window calls for at `size` points on a display
/// of `scale` pixels per point, planned as a start at that size would be.
/// `None` when the capture already has it.
#[cfg(any(target_os = "macos", test))]
fn followed_window_capture_request(
    size: (f64, f64),
    scale: f64,
    running: (u32, u32),
    video: &VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
) -> Option<PreviewScreenCaptureRequest> {
    let capture_request = select_preview_screen_capture_request(
        &PreviewScreenSourceKind::Window,
        points_to_pixels(size.0, scale),
        points_to_pixels(size.1, scale),
        video,
        include_cursor,
        exclude_current_process_windows,
    );
    let wanted = (
        capture_request.requested_width,
        capture_request.requested_height,
    );
    (is_a_window_size(size) && wanted != running).then_some(capture_request)
}

/// W117: where a window is, from the window server's answer at this moment. A
/// switch may use a list up to a second old (`listed`), and the window may have
/// moved or been resized since. The list stands when the window server has no
/// answer, or one without a size.
#[cfg(any(target_os = "macos", test))]
fn place_now(answer: Option<ScreenRect>, listed: ScreenRect) -> ScreenRect {
    answer
        .filter(|place| is_a_window_size((place.2, place.3)))
        .unwrap_or(listed)
}

#[cfg(any(target_os = "macos", test))]
fn is_a_window_size((width, height): (f64, f64)) -> bool {
    width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0
}

/// Plan 213 F2: the capture a running display's listed pixel size calls
/// for once its resolution or scale changed, planned as a start at that size
/// would be. `None` for a window, a display listed without a size, or one
/// the capture already has.
#[cfg(any(target_os = "macos", test))]
fn followed_display_capture_request(
    source: &SelectedScreenSource,
    running: (Option<u32>, Option<u32>),
    devices: &[crate::protocol::Device],
    video: &VideoSettings,
    include_cursor: bool,
    exclude_current_process_windows: bool,
) -> Option<PreviewScreenCaptureRequest> {
    if source.source_kind != PreviewScreenSourceKind::Screen || source.display_id.is_none() {
        return None;
    }
    let listed = devices.iter().find(|device| {
        matches!(device.kind, crate::protocol::DeviceKind::Screen) && device.id == source.source_id
    })?;
    let width = listed.width.filter(|width| *width > 0)?;
    let height = listed.height.filter(|height| *height > 0)?;
    if running == (Some(width), Some(height)) {
        return None;
    }
    Some(select_preview_screen_capture_request(
        &source.source_kind,
        width,
        height,
        video,
        include_cursor,
        exclude_current_process_windows,
    ))
}

#[derive(Debug, Clone, PartialEq)]
struct SelectedScreenSource {
    source_id: String,
    source_kind: PreviewScreenSourceKind,
    callback_cadence: ScreenCaptureCallbackCadence,
    display_id: Option<u32>,
    window_id: Option<u32>,
}

fn normalized_protected_overlay_window_ids(mut window_ids: Vec<u32>) -> Vec<u32> {
    window_ids.retain(|id| *id > 0);
    window_ids.sort_unstable();
    window_ids.dedup();
    window_ids
}

/// Plan 263 R3 gap 3: the protected ids ScreenCaptureKit's window list
/// actually had, so the filter holds them: never an echo of the request. An
/// id absent from the list (a window not on screen, the panel not yet shown,
/// the `CurrentProcessContent` fallback that lists only this process) is
/// left out, and the status says so by its absence.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn matched_protected_overlay_window_ids(
    listed: impl IntoIterator<Item = u32>,
    protected_ids: &[u32],
) -> Vec<u32> {
    let mut matched: Vec<u32> = listed
        .into_iter()
        .filter(|window_id| should_exclude_protected_overlay_window(*window_id, protected_ids))
        .collect();
    matched.sort_unstable();
    matched.dedup();
    matched
}

#[cfg(any(target_os = "macos", test))]
fn should_exclude_protected_overlay_window(window_id: u32, protected_ids: &[u32]) -> bool {
    protected_ids.binary_search(&window_id).is_ok()
}

/// Plan 260 S1.8c c4b: a screen or window the host picked on the stage for
/// the backend's room that is not the one the preview runs. Its own native
/// capture (the preview's ScreenCaptureKit path) into its own store, which
/// publishes through the same process-wide Hide screen gate as every capture
/// store, so a hidden screen holds its still here too. At 1080p30, with the
/// preview's protected Videorc windows left out. Nothing else reads it: not
/// the preview, the compositor or a recording. Dropping it stops the stream.
#[cfg(target_os = "macos")]
pub(crate) struct RoomScreenCapture {
    stop_tx: Arc<std_mpsc::Sender<NativeScreenCommand>>,
    source: PreviewScreenFrameSource,
}

#[cfg(target_os = "macos")]
impl RoomScreenCapture {
    pub(crate) async fn start(state: &AppState, source_id: &str) -> Result<Self, String> {
        let (source_kind, display_id, window_id) =
            if let Some(window_id) = parse_screencapturekit_window_id(source_id) {
                (PreviewScreenSourceKind::Window, None, Some(window_id))
            } else if let Some(display_id) = parse_screencapturekit_display_id(source_id) {
                (PreviewScreenSourceKind::Screen, Some(display_id), None)
            } else {
                return Err("This screen can't be shared into the room here.".to_string());
            };
        let protected_overlay_window_ids = normalized_protected_overlay_window_ids(
            state
                .preview_screen
                .lock()
                .await
                .protected_overlay_window_ids
                .clone(),
        );
        if window_id.is_some_and(|id| {
            protected_overlay_window_ids.contains(&id)
                || state.protected_windows.ids().contains(&id)
        }) {
            return Err(
                "This Videorc window is hidden from capture and cannot be shared.".to_string(),
            );
        }
        let shared = PreviewScreenShared::new_capture(
            SurfaceBackingTrackerHandle::default(),
            Arc::clone(&state.screen_privacy),
            Arc::clone(&state.protected_windows),
            1,
        )
        .into_shared();
        let (stop_tx, stop_rx) = std_mpsc::channel();
        let stop_tx = Arc::new(stop_tx);
        shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thread_commands = Arc::downgrade(&stop_tx);
        let (startup_tx, startup_rx) = std_mpsc::channel();
        let config = NativeScreenPreviewConfig {
            source_id: source_id.to_string(),
            source_kind: source_kind.clone(),
            display_id,
            window_id,
            ffmpeg_path: crate::ffmpeg::default_ffmpeg_path(),
            video: VideoSettings {
                preset: crate::protocol::VideoPreset::Tutorial1080p30,
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate_kbps: 6000,
            },
            include_cursor: true,
            exclude_current_process_windows: false,
            protected_overlay_window_ids,
            consent_cancel: Arc::new(AtomicBool::new(false)),
        };
        let thread_shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("videorc-room-screen".to_string())
            .spawn(move || run_native_screen_preview(config, thread_shared, stop_rx, startup_tx))
            .map_err(|error| format!("Could not start the room's screen: {error}"))?;
        let startup = tokio::task::spawn_blocking(move || {
            startup_rx.recv_timeout(SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT)
        })
        .await
        .map_err(|error| format!("Could not start the room's screen: {error}"))?;
        let failed = match startup {
            Ok(NativeScreenStartup::Live { .. }) => None,
            Ok(
                NativeScreenStartup::PermissionNeeded(message)
                | NativeScreenStartup::SourceMissing(message)
                | NativeScreenStartup::Failed(message),
            ) => Some(message),
            Ok(_) | Err(_) => Some("The room's screen did not start.".to_string()),
        };
        if let Some(message) = failed {
            let _ = stop_tx.send(NativeScreenCommand::Stop);
            return Err(message);
        }
        let source_key = match source_kind {
            PreviewScreenSourceKind::Window => SourceKey::window(source_id),
            _ => SourceKey::screen(source_id),
        };
        Ok(Self {
            stop_tx,
            source: PreviewScreenFrameSource {
                shared,
                source_key: Some(source_key),
                generation: 1,
            },
        })
    }

    pub(crate) fn frame_source(&self) -> &PreviewScreenFrameSource {
        &self.source
    }
}

#[cfg(target_os = "macos")]
impl Drop for RoomScreenCapture {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(NativeScreenCommand::Stop);
    }
}

/// Plan 260 S1.8c c4b off macOS: the room has no second capture of its own
/// yet (Linux's portal would ask the host to pick again; Windows is owed), so
/// a hand-picked source the preview does not run is refused with a reason
/// the Studio shows. The scene's own screen is shared from the preview's
/// frames on every platform.
#[cfg(all(backend_room, not(target_os = "macos")))]
pub(crate) struct RoomScreenCapture {
    source: PreviewScreenFrameSource,
}

#[cfg(all(backend_room, not(target_os = "macos")))]
impl RoomScreenCapture {
    pub(crate) async fn start(_state: &AppState, _source_id: &str) -> Result<Self, String> {
        Err(
            "Only the scene's own screen can be shared into the room here. Add this screen \
             to the scene to share it."
                .to_string(),
        )
    }

    pub(crate) fn frame_source(&self) -> &PreviewScreenFrameSource {
        &self.source
    }
}

fn selected_screen_source(params: &PreviewScreenStartParams) -> Option<SelectedScreenSource> {
    if let Some(window_id) = params.sources.window_id.clone() {
        // Linux portal window: the portal's picker names the window, so the
        // id carries no native handle (Plan 0006).
        if parse_portal_source_id(&window_id).is_some() {
            return Some(SelectedScreenSource {
                source_id: window_id,
                source_kind: PreviewScreenSourceKind::Window,
                callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
                display_id: None,
                window_id: None,
            });
        }
        return parse_screencapturekit_window_id(&window_id).map(|native_window_id| {
            SelectedScreenSource {
                source_id: window_id,
                source_kind: PreviewScreenSourceKind::Window,
                callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                display_id: None,
                window_id: Some(native_window_id),
            }
        });
    }

    if let Some(screen_id) = params.sources.screen_id.clone() {
        if let Some(native_display_id) = parse_screencapturekit_display_id(&screen_id) {
            return Some(SelectedScreenSource {
                source_id: screen_id,
                source_kind: PreviewScreenSourceKind::Screen,
                callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                display_id: Some(native_display_id),
                window_id: None,
            });
        }
        // Windows: a monitor, looked up by its ID each time a capture opens,
        // so there is no number to keep. Linux portal monitor (Plan 0006):
        // PipeWire only delivers buffers on damage. Neither one's cadence can
        // prove a capture-rate collapse.
        if is_windows_monitor_screen_id(&screen_id)
            || is_windows_gdigrab_desktop_screen_id(&screen_id)
            || parse_portal_source_id(&screen_id).is_some()
        {
            return Some(SelectedScreenSource {
                source_id: screen_id,
                source_kind: PreviewScreenSourceKind::Screen,
                callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
                display_id: None,
                window_id: None,
            });
        }
    }

    None
}

fn source_key_for_source(source: &SelectedScreenSource) -> SourceKey {
    match source.source_kind {
        PreviewScreenSourceKind::Screen => SourceKey::screen(source.source_id.clone()),
        PreviewScreenSourceKind::Window => SourceKey::window(source.source_id.clone()),
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_screen_preview_backend(
    config: &NativeScreenPreviewConfig,
    ddagrab_output: Option<u32>,
) -> Result<crate::capture_input::WindowsScreenCaptureBackend, String> {
    if config.source_kind != PreviewScreenSourceKind::Screen {
        return Err(
            "Windows FFmpeg screen preview does not support window sources yet.".to_string(),
        );
    }
    if let Some(output_index) = ddagrab_output {
        return Ok(crate::capture_input::WindowsScreenCaptureBackend::Ddagrab { output_index });
    }
    if is_windows_gdigrab_desktop_screen_id(&config.source_id) {
        return Ok(crate::capture_input::WindowsScreenCaptureBackend::GdiGrabDesktop);
    }
    Err(format!(
        "Windows FFmpeg screen preview does not recognize source {}.",
        config.source_id
    ))
}

#[cfg(any(target_os = "windows", test))]
fn windows_screen_preview_output_dimensions(config: &NativeScreenPreviewConfig) -> (u32, u32) {
    (
        config
            .video
            .width
            .clamp(1, PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_WIDTH),
        config
            .video
            .height
            .clamp(1, PREVIEW_SCREEN_MAX_PRODUCTION_CAPTURE_HEIGHT),
    )
}

#[cfg(any(target_os = "windows", test))]
fn windows_screen_preview_ffmpeg_args(
    backend: &crate::capture_input::WindowsScreenCaptureBackend,
    width: u32,
    height: u32,
    fps: u32,
    include_cursor: bool,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-nostdin".to_string(),
    ];
    crate::capture_input::append_windows_screen_video_input(
        &mut args,
        backend,
        fps,
        include_cursor,
    );
    args.extend([
        "-an".to_string(),
        "-vf".to_string(),
        format!(
            "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,format=bgra"
        ),
        // Preserve the capture filter's real cadence. FFmpeg's default output
        // sync can otherwise manufacture duplicate raw frames when desktop
        // capture misses a requested tick, hiding the stall from diagnostics
        // and making the Windows preview/recording visibly hitch.
        "-fps_mode".to_string(),
        "passthrough".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "bgra".to_string(),
        "-".to_string(),
    ]);
    args
}

fn source_key_from_status(status: &PreviewScreenStatus) -> Option<SourceKey> {
    let source_id = status.source_id.clone()?;
    match status.source_kind {
        Some(PreviewScreenSourceKind::Screen) => Some(SourceKey::screen(source_id)),
        Some(PreviewScreenSourceKind::Window) => Some(SourceKey::window(source_id)),
        None => None,
    }
}

async fn set_screen_status(state: &AppState, status: PreviewScreenStatus) {
    {
        let mut slot = state.preview_screen.lock().await;
        slot.status = status.clone();
        slot.run_id = None;
        slot.source_key = source_key_from_status(&status);
        slot.starting = None;
        slot.starting_layout_intent_id = None;
        if slot.active.is_none() {
            slot.active_generation = None;
        }
    }
    state.emit_event("preview.screen.status", status);
}

async fn set_screen_status_for_start(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    status: PreviewScreenStatus,
    recovery_epoch: Option<u64>,
) -> bool {
    {
        let mut slot = state.preview_screen.lock().await;
        if !claim_screen_start_if_admitted(state, &mut slot, lease, recovery_epoch) {
            return false;
        }
        slot.status = status.clone();
        slot.run_id = None;
        slot.source_key = source_key_from_status(&status);
        if slot.active.is_none() {
            slot.active_generation = None;
        }
    }
    {
        let mut diagnostics = state.diagnostics.lock().await;
        *diagnostics = apply_preview_screen_source_stats(diagnostics.clone(), &status);
    }
    state.emit_event("preview.screen.status", status);
    true
}

async fn screen_start_fallback_status(
    state: &AppState,
    lease: &PreviewScreenStartLease,
    recovery: Option<&PreparedScreenRecoveryAdmission>,
) -> PreviewScreenStatus {
    if let Some(recovery) = recovery
        && !state.capture_recovery_admission_is_current(recovery.epoch)
    {
        return retire_superseded_screen_recovery(state, lease, recovery).await;
    }
    preview_screen_status(state).await
}

#[cfg(test)]
async fn stop_current_screen_for_restart(state: &AppState) {
    stop_current_screen_inner(state, false).await;
}

#[cfg(test)]
async fn stop_current_screen_inner(state: &AppState, clear_starting: bool) {
    let transition_guard = acquire_preview_screen_transition(state).await;
    let (poll_task, generation, transition) = {
        let mut slot = state.preview_screen.lock().await;
        let generation = slot.active_generation;
        slot.run_id = None;
        slot.active_generation = None;
        if clear_starting {
            slot.source_key = None;
            slot.starting = None;
            slot.starting_layout_intent_id = None;
        }
        slot.active = None;
        let transition = allocate_screen_transition_ticket(&mut slot);
        (slot.poll_task.take(), generation, transition)
    };

    if let Some(task) = poll_task {
        task.abort();
    }

    let completion = queue_supervised_screen_stop(
        transition,
        generation,
        if clear_starting { "retire" } else { "restart" },
    );
    drop(transition_guard);
    let _ = tokio::time::timeout(SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT, completion).await;
}

async fn join_screen_capture_thread(
    join_handle: thread::JoinHandle<()>,
    generation: Option<u64>,
    reason: &'static str,
) {
    let started_at = Instant::now();
    // ScreenCaptureKit's completion wait is internally bounded, but the owning
    // native thread remains the only authority that proves the session released
    // its source. Do not abandon the join and overlap a replacement session.
    let _ = tokio::task::spawn_blocking(move || join_handle.join()).await;
    let elapsed_ms = started_at.elapsed().as_millis() as u64;
    if elapsed_ms > 2_000 {
        tracing::warn!(
            "[capture-generation] source=screen generation={} reason={} stop_join_ms={} target_ms=2000 bounded=false",
            generation.unwrap_or_default(),
            reason,
            elapsed_ms,
        );
    } else {
        tracing::info!(
            "[capture-generation] source=screen generation={} reason={} stop_join_ms={}",
            generation.unwrap_or_default(),
            reason,
            elapsed_ms,
        );
    }
}

#[cfg(test)]
async fn begin_screen_start(
    state: &AppState,
    start_key: PreviewScreenStartKey,
    status: PreviewScreenStatus,
    layout_intent_id: Option<u64>,
) -> PreviewScreenStartRegistration {
    begin_screen_start_for(state, start_key, status, layout_intent_id, false).await
}

/// `monitor_returned`: nobody asked for this start, a Windows monitor came
/// back. It is admitted only while that monitor's ended capture still holds
/// the slot, so an Off or another pick made meanwhile stands.
async fn begin_screen_start_for(
    state: &AppState,
    start_key: PreviewScreenStartKey,
    status: PreviewScreenStatus,
    layout_intent_id: Option<u64>,
    monitor_returned: bool,
) -> PreviewScreenStartRegistration {
    // Lock-order invariant for atomic admission: a preview runtime may acquire
    // the source registry, but code holding the source registry must never wait
    // for a preview runtime. This is the only await after taking `slot`, and all
    // observable mutations happen synchronously after both guards are owned.
    let mut slot = state.preview_screen.lock().await;
    if state.process_shutdown_requested() {
        return PreviewScreenStartRegistration::RejectedShutdown(
            screen_start_rejected_for_shutdown(slot.status.clone()),
        );
    }
    if monitor_returned
        && !(slot.source_key.as_ref() == Some(&start_key.source_key)
            && windows_screen_awaits_return(&slot))
    {
        return PreviewScreenStartRegistration::RejectedSuperseded(slot.status.clone());
    }
    {
        let _layout_admission = state.lock_layout_source_admission();
        if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
            return PreviewScreenStartRegistration::RejectedSuperseded(slot.status.clone());
        }
        if slot.starting.as_ref() == Some(&start_key) {
            let admitted_starting_identity =
                match (slot.starting_layout_intent_id, layout_intent_id) {
                    (Some(current_owner), Some(intent_id)) if intent_id >= current_owner => {
                        slot.starting_layout_intent_id = Some(intent_id);
                        Some(PreviewScreenStartingIdentity {
                            source_key: start_key.source_key.clone(),
                            generation: slot.start_generation,
                            layout_intent_id: Some(intent_id),
                        })
                    }
                    (Some(_), Some(_)) => None,
                    (Some(_), None) => {
                        slot.starting_layout_intent_id = None;
                        None
                    }
                    (None, Some(_)) | (None, None) => None,
                };
            return PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity,
            };
        }
    }

    let previous_source_key = slot.source_key.clone();
    let mut registry = state.source_registry.lock().await;
    let _layout_admission = state.lock_layout_source_admission();
    if layout_intent_id.is_some_and(|intent_id| intent_id < state.latest_layout_intent_id()) {
        return PreviewScreenStartRegistration::RejectedSuperseded(slot.status.clone());
    }
    slot.protected_overlay_window_ids = start_key.protected_overlay_window_ids.clone();
    let exclusion_changed = slot.active.as_ref().is_some_and(|active| {
        active.protected_overlay_window_ids != start_key.protected_overlay_window_ids
    });
    if let Some(reused) = reuse_current_screen_source_locked(&mut slot, &start_key) {
        registry.acquire(start_key.source_key.clone(), SourceConsumerReason::Preview);
        registry.set_status(start_key.source_key.clone(), SourceLifecycleStatus::Live);
        registry.set_identity_confidence(
            start_key.source_key.clone(),
            SourceIdentityConfidence::Exact,
        );
        drop(registry);
        drop(slot);
        state.emit_event("preview.screen.status", reused.clone());
        return PreviewScreenStartRegistration::Reused {
            status: reused,
            exclusion_update: exclusion_changed
                .then(|| start_key.protected_overlay_window_ids.clone()),
        };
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
    registry.set_identity_confidence(
        start_key.source_key.clone(),
        SourceIdentityConfidence::Exact,
    );
    slot.start_generation = slot.start_generation.wrapping_add(1).max(1);
    slot.failed_recovery_retry = None;
    let lease = PreviewScreenStartLease {
        key: start_key.clone(),
        generation: slot.start_generation,
    };
    let transition = allocate_screen_transition_ticket(&mut slot);
    slot.status = status.clone();
    slot.run_id = None;
    slot.source_key = Some(start_key.source_key.clone());
    slot.last_start = Some(start_key.clone());
    slot.starting = Some(start_key);
    slot.starting_layout_intent_id = layout_intent_id;
    drop(registry);
    drop(_layout_admission);
    drop(slot);

    // Emission is synchronous. The caller queues the detached transition owner
    // immediately after this return, with no cancellation point in between.
    state.emit_event("preview.screen.status", status);
    PreviewScreenStartRegistration::Started { lease, transition }
}

fn screen_start_rejected_for_shutdown(mut status: PreviewScreenStatus) -> PreviewScreenStatus {
    status.updated_at = Utc::now().to_rfc3339();
    status.message =
        Some("Screen start rejected because backend shutdown is already in progress.".to_string());
    status
}

fn claim_screen_start(slot: &mut PreviewScreenRuntime, lease: &PreviewScreenStartLease) -> bool {
    if slot.start_generation != lease.generation || slot.starting.as_ref() != Some(&lease.key) {
        return false;
    }
    slot.starting = None;
    slot.starting_layout_intent_id = None;
    true
}

fn claim_screen_start_if_admitted(
    state: &AppState,
    slot: &mut PreviewScreenRuntime,
    lease: &PreviewScreenStartLease,
    recovery_epoch: Option<u64>,
) -> bool {
    !state.process_shutdown_requested()
        && recovery_epoch.is_none_or(|epoch| state.capture_recovery_admission_is_current(epoch))
        && claim_screen_start(slot, lease)
}

async fn wait_for_screen_start(
    state: &AppState,
    start_key: &PreviewScreenStartKey,
) -> PreviewScreenStatus {
    let timeout = SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT;
    let started_at = Instant::now();
    loop {
        let (still_starting, status) = {
            let slot = state.preview_screen.lock().await;
            (
                slot.starting.as_ref() == Some(start_key)
                    && matches!(slot.status.state, PreviewScreenState::Starting),
                slot.status.clone(),
            )
        };
        if !still_starting || started_at.elapsed() >= timeout {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
async fn current_screen_source_key(state: &AppState) -> Option<SourceKey> {
    state.preview_screen.lock().await.source_key.clone()
}

async fn acquire_preview_screen_source(
    state: &AppState,
    source_key: SourceKey,
    status: SourceLifecycleStatus,
    confidence: SourceIdentityConfidence,
) {
    let mut registry = state.source_registry.lock().await;
    registry.acquire(source_key.clone(), SourceConsumerReason::Preview);
    registry.set_status(source_key.clone(), status);
    registry.set_identity_confidence(source_key, confidence);
}

#[cfg(test)]
async fn release_current_preview_screen_source(state: &AppState) -> bool {
    let Some(source_key) = current_screen_source_key(state).await else {
        return false;
    };
    let snapshot = state
        .source_registry
        .lock()
        .await
        .release(&source_key, &SourceConsumerReason::Preview);
    snapshot
        .entries
        .iter()
        .find(|entry| entry.key == source_key)
        .is_some_and(|entry| !entry.consumers.is_empty())
}

fn reuse_current_screen_source_locked(
    slot: &mut PreviewScreenRuntime,
    start_key: &PreviewScreenStartKey,
) -> Option<PreviewScreenStatus> {
    if slot.source_key.as_ref() != Some(&start_key.source_key)
        || slot.starting.is_some()
        || slot.status.state != PreviewScreenState::Live
        || windows_screen_capture_ended(slot)
    {
        return None;
    }
    let can_reuse = slot.active.as_ref().is_some_and(|active| {
        active.ffmpeg_path == start_key.ffmpeg_path
            && active.video == start_key.video
            && slot.status.target_fps == start_key.target_fps
    });
    if !can_reuse {
        return None;
    }
    // A changed exclusion set must NEVER force a restart: opening/closing the
    // Notes window flips the id set, and the resulting SCK teardown mid-
    // recording froze the screen and corrupted colors (owner report,
    // 2026-08-19 — the same disease as the mid-recording camera restart).
    // The capture itself keeps Notes out meanwhile: a frame that could show a
    // protected window its filter doesn't hold is never published
    // (`protected_windows`; not every macOS honours content protection in
    // ScreenCaptureKit, so nothing relies on it). The stored set updates so
    // status stays truthful; on macOS the caller then hands the new set to
    // the running stream in place (plan 215 C2,
    // `apply_reused_screen_exclusion`: the Stream Manager's Hide from stream
    // has no content protection there, so the filter is its whole promise),
    // and elsewhere the SCK filter picks it up at the next real start.
    let ids_changed = slot.active.as_ref().is_some_and(|active| {
        active.protected_overlay_window_ids != start_key.protected_overlay_window_ids
    });
    if ids_changed && let Some(active) = slot.active.as_mut() {
        active.protected_overlay_window_ids = start_key.protected_overlay_window_ids.clone();
    }
    let mut status = slot.status.clone();
    status.updated_at = Utc::now().to_rfc3339();
    status.message = Some(if ids_changed {
        SCREEN_PREVIEW_REUSED_EXCLUSION_MESSAGE.to_string()
    } else {
        SCREEN_PREVIEW_REUSED_MESSAGE.to_string()
    });
    slot.status = status.clone();
    let (include_cursor, exclude_current_process_windows) = slot
        .active
        .as_ref()
        .map(|active| {
            (
                active.include_cursor,
                active.exclude_current_process_windows,
            )
        })
        .unwrap_or((true, false));
    log_screen_generation(
        slot.active_generation.unwrap_or(slot.start_generation),
        "reuse",
        start_key,
        include_cursor,
        exclude_current_process_windows,
    );
    Some(status)
}

#[cfg(test)]
async fn reuse_current_screen_source(
    state: &AppState,
    source_key: &SourceKey,
    ffmpeg_path: &str,
    video: &VideoSettings,
    target_fps: u32,
    protected_overlay_window_ids: &[u32],
) -> Option<PreviewScreenStatus> {
    let start_key = PreviewScreenStartKey {
        source_key: source_key.clone(),
        ffmpeg_path: ffmpeg_path.to_string(),
        video: video.clone(),
        target_fps,
        protected_overlay_window_ids: protected_overlay_window_ids.to_vec(),
    };
    let mut slot = state.preview_screen.lock().await;
    reuse_current_screen_source_locked(&mut slot, &start_key)
}

/// Plan 215 C2: the exclusion set changed under a running capture that was
/// reused as is. On macOS the running ScreenCaptureKit stream takes the new
/// content filter in place (plan 210's `updateContentFilter` path), under the
/// same generation and frame store: no stop, no restart, no hitch. The
/// status says whether it was applied or waits for the next start.
#[cfg(target_os = "macos")]
async fn apply_reused_screen_exclusion(
    state: &AppState,
    protected_overlay_window_ids: Vec<u32>,
    mut status: PreviewScreenStatus,
) -> PreviewScreenStatus {
    let requested_at = Instant::now();
    match update_screen_exclusion_in_place(state, &protected_overlay_window_ids).await {
        Ok(update_ms) => {
            tracing::info!(
                "[videorc-capture-exclusion] applied in place ids={:?} update_ms={} total_ms={}",
                protected_overlay_window_ids,
                update_ms,
                requested_at.elapsed().as_millis()
            );
            let mut slot = state.preview_screen.lock().await;
            // Only the capture this set was stored for: a newer start or stop
            // owns the status now.
            let still_current = slot.active.as_ref().is_some_and(|active| {
                active.protected_overlay_window_ids == protected_overlay_window_ids
            });
            if still_current && slot.status.state == PreviewScreenState::Live {
                // Plan 263 R3: what the updated filter matched, at once.
                let matched = slot.active.as_ref().and_then(|active| {
                    active
                        .shared
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .matched_protected_window_ids
                        .clone()
                });
                slot.status.matched_protected_window_ids = matched;
                slot.status.message =
                    Some(SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE.to_string());
                slot.status.updated_at = Utc::now().to_rfc3339();
                status = slot.status.clone();
                drop(slot);
                state.emit_event("preview.screen.status", status.clone());
            }
            status
        }
        Err(reason) => {
            tracing::warn!(
                "[videorc-capture-exclusion] not applied in place ids={:?}: {}; the set applies at the next capture start",
                protected_overlay_window_ids,
                reason
            );
            status
        }
    }
}

#[cfg(not(target_os = "macos"))]
async fn apply_reused_screen_exclusion(
    _state: &AppState,
    _protected_overlay_window_ids: Vec<u32>,
    status: PreviewScreenStatus,
) -> PreviewScreenStatus {
    // Windows hides the Stream Manager through content protection and its
    // monitor capture has no exclusion list; Linux cannot hide it (plan 215
    // D6). The stored set still applies at the next ScreenCaptureKit-free
    // start, which is to say never on these platforms.
    status
}

/// Asks the running native capture thread to take the exclusion set, and
/// waits for its answer (the update's duration in ms). The supervisor lock
/// is held only to hand the command over: the stream answers on its own
/// channel, and a Stop queued behind the update still ends the loop.
#[cfg(target_os = "macos")]
async fn update_screen_exclusion_in_place(
    state: &AppState,
    protected_overlay_window_ids: &[u32],
) -> Result<u64, String> {
    let native_supervisor = Arc::clone(&state.preview_screen.lock().await.native_supervisor);
    let reply_rx = {
        let supervisor = native_supervisor.lock().await;
        let Some(owner) = supervisor.active.as_ref() else {
            return Err("no running native capture to change".to_string());
        };
        let request = {
            let slot = state.preview_screen.lock().await;
            let Some(active) = slot.active.as_ref() else {
                return Err("no running capture to change".to_string());
            };
            if slot.status.state != PreviewScreenState::Live {
                return Err("the capture is not live".to_string());
            }
            if active.protected_overlay_window_ids != protected_overlay_window_ids {
                return Err("a newer exclusion set superseded this one".to_string());
            }
            if active.source.display_id.is_none() && active.source.window_id.is_none() {
                return Err("the running capture is not a ScreenCaptureKit stream".to_string());
            }
            let (reply_tx, reply_rx) = std_mpsc::channel();
            (
                ScreenFilterUpdateRequest {
                    source: active.source.clone(),
                    ffmpeg_path: active.ffmpeg_path.clone(),
                    video: active.video.clone(),
                    include_cursor: active.include_cursor,
                    exclude_current_process_windows: active.exclude_current_process_windows,
                    protected_overlay_window_ids: protected_overlay_window_ids.to_vec(),
                    reply: reply_tx,
                },
                reply_rx,
            )
        };
        let (request, reply_rx) = request;
        if owner
            .stop_tx
            .send(NativeScreenCommand::UpdateFilter(request))
            .is_err()
        {
            return Err("the native capture thread has exited".to_string());
        }
        reply_rx
    };
    match tokio::task::spawn_blocking(move || reply_rx.recv_timeout(SCREEN_EXCLUSION_REPLY_TIMEOUT))
        .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Err(format!(
            "the native capture thread did not answer the exclusion change within {} ms",
            SCREEN_EXCLUSION_REPLY_TIMEOUT.as_millis()
        )),
        Err(_) => Err("the exclusion change wait task failed".to_string()),
    }
}

fn screen_shared_snapshot(shared: &Arc<StdMutex<PreviewScreenShared>>) -> ScreenSharedSnapshot {
    let guard = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let latest_frame = guard.frame_store.latest();
    ScreenSharedSnapshot {
        frames_captured: guard.frames_captured,
        dropped_frames: guard.dropped_frames,
        source_fps: guard.source_fps,
        capture: PreviewScreenCaptureStats {
            callback_count: guard.capture_callback_count,
            frame_store_publications: guard.frames_captured,
            callback_age_ms: guard
                .capture_timings
                .last_callback_at
                .map(|at| at.elapsed().as_millis() as u64),
            latest_sequence: latest_frame.as_ref().map(|frame| frame.sequence),
            frame_statuses: guard.frame_statuses.diagnostic_stats(),
        },
        latest_frame,
        latest_d3d11_frame: latest_d3d11_frame(&guard),
        frame_store_stats: guard.frame_store.stats(),
        last_error: guard.last_error.clone(),
        capture_timings: guard.capture_timings.snapshot(),
        matched_protected_window_ids: guard.matched_protected_window_ids.clone(),
        followed_size: guard.followed_size.clone(),
    }
}

fn latest_d3d11_frame(
    shared: &PreviewScreenShared,
) -> Option<FrameHandle<PreviewScreenPixelFormat>> {
    #[cfg(target_os = "windows")]
    {
        shared.d3d11_frame_store.latest()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = shared;
        None
    }
}

/// Plan 263 R3: the protected ids the capture's filter holds now (set by
/// the native start, swap and in-place update), for a status built outside
/// the metrics poll.
fn matched_protected_window_ids_of(
    shared: &Arc<StdMutex<PreviewScreenShared>>,
) -> Option<Vec<u32>> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .matched_protected_window_ids
        .clone()
}

/// Windows and Linux capture a screen or window at its own size, so the
/// source's native size is the size of the frames it delivers. macOS may
/// scale a capture below the display's size (the native size is the
/// display's, not the frame's) and follows a display resize itself
/// (`queue_display_resize`).
const NATIVE_SIZE_IS_FRAME_SIZE: bool = !cfg!(target_os = "macos");

fn apply_screen_snapshot_to_status(
    status: &mut PreviewScreenStatus,
    snapshot: &ScreenSharedSnapshot,
    target_fps: u32,
) {
    status.frames_captured = snapshot.frames_captured;
    status.dropped_frames = snapshot.dropped_frames;
    status.source_fps = snapshot.source_fps.or(Some(f64::from(target_fps)));
    // Plan 263 R3: what the filter holds now, never the request.
    status.matched_protected_window_ids = snapshot.matched_protected_window_ids.clone();
    if let Some(followed) = snapshot.followed_size.as_ref() {
        status.native_width = Some(followed.capture_request.native_width);
        status.native_height = Some(followed.capture_request.native_height);
        status.requested_width = Some(followed.capture_request.requested_width);
        status.requested_height = Some(followed.capture_request.requested_height);
        status.message = Some(followed.message.clone());
    }
    if let Some(frame) = snapshot.latest_frame.as_ref() {
        status.state = PreviewScreenState::Live;
        status.width = Some(frame.width);
        status.height = Some(frame.height);
        status.actual_width = Some(frame.width);
        status.actual_height = Some(frame.height);
        if NATIVE_SIZE_IS_FRAME_SIZE {
            // Sources' size line reads the native size. A display or window
            // that changes size mid-session changes it here too.
            status.native_width = Some(frame.width);
            status.native_height = Some(frame.height);
        }
        status.iosurface_available =
            Some(frame.source_iosurface.is_some() || frame.source_pixel_buffer.is_some());
        status.d3d11_texture_available = Some(snapshot.latest_d3d11_frame.is_some());
        status.sequence = Some(frame.sequence);
        status.frame_age_ms = Some(frame.captured_at.elapsed().as_millis() as u64);
        match frame.pixel_format {
            PreviewScreenPixelFormat::Bgra8 => {}
        }
    }
    if let Some(error) = snapshot.last_error.as_ref() {
        status.state = PreviewScreenState::Failed;
        status.message = Some(error.clone());
    }
    status.updated_at = Utc::now().to_rfc3339();
}

fn emit_screen_capture_health_event(
    state: &AppState,
    level: crate::protocol::HealthLevel,
    code: &str,
    message: &str,
) {
    // Attach the event to the capture session when one is running, so it lands
    // in that session's record; never wait for the recording lock from here.
    let session_id = state
        .recording
        .try_lock()
        .ok()
        .and_then(|recording| recording.as_ref().map(|active| active.session_id.clone()));
    let _ = crate::recording::emit_health_event(state, session_id.as_deref(), level, code, message);
}

/// A picture held for a private window for longer than a moment is a frozen
/// recording: say so once, and say when it is over.
fn say_protected_window_hold(state: &AppState, shared: &Arc<StdMutex<PreviewScreenShared>>) {
    // Only ScreenCaptureKit's capture holds frames for one.
    if !cfg!(target_os = "macos") {
        return;
    }
    let notice = shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .protected
        .take_notice(Instant::now());
    let (level, code, message) = match notice {
        Some(HoldNotice::Held) => (
            crate::protocol::HealthLevel::Warn,
            SCREEN_CAPTURE_STOPPED_CODE,
            crate::protected_windows::HELD_MESSAGE,
        ),
        Some(HoldNotice::Released) => (
            crate::protocol::HealthLevel::Info,
            SCREEN_CAPTURE_RESTORED_CODE,
            crate::protected_windows::RELEASED_MESSAGE,
        ),
        None => return,
    };
    emit_screen_capture_health_event(state, level, code, message);
}

fn fail_stopped_screen_stream(shared: &Arc<StdMutex<PreviewScreenShared>>, message: String) {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .last_error = Some(message);
}

/// Start the capture `snapshot` describes again. `None` when the app is
/// closing, or when the source changed since: whatever replaced it owns the
/// screen now.
async fn restart_running_screen(
    state: &AppState,
    snapshot: &PreviewScreenRestartSnapshot,
    reason: &'static str,
) -> Option<PreviewScreenForceRestartResult> {
    let attempt = {
        let _session_start_source_transition_fence = state
            .session_start_source_transition_fence
            .clone()
            .lock_owned()
            .await;
        if state.process_shutdown_requested() {
            return None;
        }
        let transition = acquire_preview_screen_transition(state).await;
        let prepared = begin_forced_screen_restart(state, snapshot, None).await;
        let attempt =
            prepared.map(|prepared| queue_forced_preview_screen_restart(state, prepared, reason));
        drop(transition);
        attempt
    }?;
    Some(complete_force_restart_preview_screen(state, attempt).await)
}

/// The picture on air may be the previous target's ([`take_unproven_picture`]):
/// start the capture afresh. The last picture holds until the new stream's
/// first one; a window that can't be captured is then said to be missing.
async fn restart_unproven_screen(state: &AppState, run_id: &str) {
    let snapshot = {
        let slot = state.preview_screen.lock().await;
        if slot.run_id.as_deref() != Some(run_id) {
            return;
        }
        screen_restart_snapshot_from_slot(&slot)
    };
    let Some(snapshot) = snapshot else {
        return;
    };
    tracing::info!(
        "[capture-generation] reason=swap-unproven source_id={} detail=\"no picture after the switch proved to be the new source's\"",
        snapshot.config.source.source_id
    );
    let state = state.clone();
    // As in `handle_screen_stream_stop`: the restart retires the poll task.
    state.clone().spawn_process_task(async move {
        restart_running_screen(&state, &snapshot, "swap-unproven").await;
    });
}

/// The system stopped a running screen stream. Say so, then start the same
/// source again unless the person stopped it or it keeps stopping.
async fn handle_screen_stream_stop(
    state: &AppState,
    run_id: &str,
    shared: &Arc<StdMutex<PreviewScreenShared>>,
    stop: ScreenStreamStop,
) {
    let disposition = {
        let mut recent_restarts = SCREEN_STREAM_STOP_RESTARTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        screen_stream_stop_disposition(&stop, &mut recent_restarts, Instant::now())
    };
    let snapshot = match disposition {
        ScreenStreamStopDisposition::Fail(message) => {
            emit_screen_capture_health_event(
                state,
                crate::protocol::HealthLevel::Error,
                SCREEN_CAPTURE_STOPPED_CODE,
                &message,
            );
            fail_stopped_screen_stream(shared, message);
            return;
        }
        ScreenStreamStopDisposition::Restart => {
            let slot = state.preview_screen.lock().await;
            if slot.run_id.as_deref() != Some(run_id) {
                // A newer source already replaced this stream.
                return;
            }
            screen_restart_snapshot_from_slot(&slot)
        }
    };
    let stopped = format!(
        "ScreenCaptureKit stream stopped: {} (code {})",
        stop.reason, stop.code
    );
    let Some(snapshot) = snapshot else {
        // Not a Live, restartable generation (already starting or changing).
        fail_stopped_screen_stream(shared, stopped);
        return;
    };
    emit_screen_capture_health_event(
        state,
        crate::protocol::HealthLevel::Warn,
        SCREEN_CAPTURE_STOPPED_CODE,
        &format!(
            "{stopped}. Videorc is restarting screen capture; the picture is frozen until it is back."
        ),
    );
    let state = state.clone();
    let shared = Arc::clone(shared);
    // The restart retires this poll task with the generation it belongs to,
    // so the restart itself must be process-owned.
    state.clone().spawn_process_task(async move {
        let Some(result) = restart_running_screen(&state, &snapshot, "stream-stopped").await else {
            return;
        };
        match result {
            PreviewScreenForceRestartResult::Restarted { status, .. }
                if status.state != PreviewScreenState::Failed =>
            {
                emit_screen_capture_health_event(
                    &state,
                    crate::protocol::HealthLevel::Info,
                    SCREEN_CAPTURE_RESTORED_CODE,
                    "Screen capture is back after the system stopped it.",
                );
            }
            PreviewScreenForceRestartResult::Restarted { status, .. } => {
                let message = format!(
                    "{stopped}. Restarting it failed: {}",
                    status.message.as_deref().unwrap_or("no detail")
                );
                emit_screen_capture_health_event(
                    &state,
                    crate::protocol::HealthLevel::Error,
                    SCREEN_CAPTURE_STOPPED_CODE,
                    &message,
                );
            }
            PreviewScreenForceRestartResult::RejectedStale => {
                fail_stopped_screen_stream(&shared, stopped);
            }
        }
    });
}

async fn poll_screen_metrics(
    state: AppState,
    run_id: String,
    shared: Arc<StdMutex<PreviewScreenShared>>,
    target_fps: u32,
) {
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        ticker.tick().await;
        let stream_stop = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stream_stop
            .take();
        say_protected_window_hold(&state, &shared);
        if let Some(stop) = stream_stop {
            handle_screen_stream_stop(&state, &run_id, &shared, stop).await;
        }
        let unproven = take_unproven_picture(
            &mut shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Instant::now(),
        );
        if unproven {
            restart_unproven_screen(&state, &run_id).await;
        }
        let snapshot = screen_shared_snapshot(&shared);

        let status = {
            let mut slot = state.preview_screen.lock().await;
            if slot.run_id.as_deref() != Some(run_id.as_str()) {
                break;
            }
            #[cfg(target_os = "windows")]
            let before = slot.status.state.clone();
            apply_screen_snapshot_to_status(&mut slot.status, &snapshot, target_fps);
            #[cfg(target_os = "windows")]
            if windows_screen_just_left(&before, &slot.status) {
                restore_windows_screen_that_moved(&state);
            }
            slot.status.clone()
        };
        {
            let camera_frame_store_stats =
                crate::preview_camera::preview_camera_frame_store_stats(&state).await;
            let mut diagnostics = state.diagnostics.lock().await;
            let stats = apply_preview_screen_source_stats(diagnostics.clone(), &status);
            let stats = apply_preview_screen_capture_stats(stats, snapshot.capture);
            let stats = apply_preview_screen_capture_timing_stats(stats, snapshot.capture_timings);
            *diagnostics = apply_preview_source_frame_store_stats(
                stats,
                camera_frame_store_stats,
                snapshot.frame_store_stats,
            );
        }
        state.emit_event("preview.screen.status", status);
    }
}

#[derive(Debug)]
struct ScreenSharedSnapshot {
    frames_captured: u64,
    dropped_frames: u64,
    source_fps: Option<f64>,
    capture: PreviewScreenCaptureStats,
    latest_frame: Option<FrameHandle<PreviewScreenPixelFormat>>,
    latest_d3d11_frame: Option<FrameHandle<PreviewScreenPixelFormat>>,
    frame_store_stats: FrameStoreStats,
    last_error: Option<String>,
    capture_timings: PreviewScreenCaptureTimingStats,
    matched_protected_window_ids: Option<Vec<u32>>,
    followed_size: Option<FollowedWindowSize>,
}

fn idle_status(message: Option<String>) -> PreviewScreenStatus {
    PreviewScreenStatus {
        state: PreviewScreenState::SourceMissing,
        source_id: None,
        source_kind: None,
        target_fps: 0,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        include_cursor: true,
        exclude_current_process_windows: true,
        updated_at: Utc::now().to_rfc3339(),
        message,
        matched_protected_window_ids: None,
    }
}

fn status_for_missing_source(
    source_id: Option<String>,
    source_kind: Option<PreviewScreenSourceKind>,
    message: &str,
) -> PreviewScreenStatus {
    PreviewScreenStatus {
        state: PreviewScreenState::SourceMissing,
        source_id,
        source_kind,
        target_fps: 0,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        include_cursor: true,
        exclude_current_process_windows: true,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(message.to_string()),
        matched_protected_window_ids: None,
    }
}

fn failed_status(
    source_id: Option<String>,
    source_kind: Option<PreviewScreenSourceKind>,
    target_fps: u32,
    include_cursor: bool,
    exclude_current_process_windows: bool,
    message: String,
) -> PreviewScreenStatus {
    PreviewScreenStatus {
        state: PreviewScreenState::Failed,
        source_id,
        source_kind,
        target_fps,
        width: None,
        height: None,
        native_width: None,
        native_height: None,
        requested_width: None,
        requested_height: None,
        actual_width: None,
        actual_height: None,
        iosurface_available: None,
        d3d11_texture_available: None,
        source_fps: None,
        frame_age_ms: None,
        frames_captured: 0,
        dropped_frames: 0,
        sequence: None,
        include_cursor,
        exclude_current_process_windows,
        updated_at: Utc::now().to_rfc3339(),
        message: Some(message),
        matched_protected_window_ids: None,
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

#[derive(Clone)]
struct NativeScreenPreviewConfig {
    source_id: String,
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    // the Linux portal picks its own source
    source_kind: PreviewScreenSourceKind,
    // Windows captures a monitor by its ID (`windows_displays`), no number.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only ScreenCaptureKit reads it
    display_id: Option<u32>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only ScreenCaptureKit reads it
    window_id: Option<u32>,
    ffmpeg_path: String,
    video: VideoSettings,
    include_cursor: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only ScreenCaptureKit reads it
    exclude_current_process_windows: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only ScreenCaptureKit reads it
    protected_overlay_window_ids: Vec<u32>,
    /// Set when a newer screen transition is admitted while this start waits
    /// on its share dialog (plan 0010). Transitions run in FIFO order, so a
    /// queued stop or source change could otherwise wait for the person.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    consent_cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
enum NativeScreenStartup {
    /// Linux portal: the share dialog is about to wait on a person (plan 0010).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    AwaitingConsent,
    /// Linux portal: the share was granted; PipeWire's first frame is next.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ConsentGranted,
    Live {
        native_width: u32,
        native_height: u32,
        requested_width: u32,
        requested_height: u32,
        width: u32,
        height: u32,
        selected_fps: f64,
        message: Option<String>,
    },
    PermissionNeeded(String),
    SourceMissing(String),
    Failed(String),
}

fn run_native_screen_preview(
    config: NativeScreenPreviewConfig,
    shared: Arc<StdMutex<PreviewScreenShared>>,
    stop_rx: std_mpsc::Receiver<NativeScreenCommand>,
    startup_tx: std_mpsc::Sender<NativeScreenStartup>,
) {
    let _ = config.ffmpeg_path.as_str();

    #[cfg(target_os = "macos")]
    macos::run_native_screen_preview(config, shared, stop_rx, startup_tx);

    #[cfg(target_os = "windows")]
    {
        windows::run_native_screen_preview(config, shared, stop_rx, startup_tx);
    }

    #[cfg(target_os = "linux")]
    {
        linux::run_native_screen_preview(config, shared, stop_rx, startup_tx);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = config;
        let _ = shared;
        let _ = stop_rx;
        let _ = startup_tx.send(NativeScreenStartup::Failed(
            "Native screen preview is only available on macOS, Windows and Linux.".to_string(),
        ));
    }
}

/// Linux: `org.freedesktop.portal.ScreenCast` consent + a PipeWire read on
/// this thread (Plan 0006, L4). The portal owns the picker; a persisted
/// restore token makes later starts silent. Frames are memcpy'd into the
/// shared BGRA frame store the CPU compositor already consumes.
#[cfg(target_os = "linux")]
mod linux {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::linux_pipewire_stream::run_pipewire_capture;
    use crate::linux_portal_capture::{
        PortalCaptureState, PortalSourceType, RestoreTokenStore, parse_portal_source_id,
        portal_environment_available,
    };
    use crate::linux_portal_session::{
        PortalStart, portal_runtime, restore_token_refused, start_portal_session,
    };

    pub fn run_native_screen_preview(
        config: NativeScreenPreviewConfig,
        shared: Arc<StdMutex<PreviewScreenShared>>,
        stop_rx: std_mpsc::Receiver<NativeScreenCommand>,
        startup_tx: std_mpsc::Sender<NativeScreenStartup>,
    ) {
        let Some(source_type) = parse_portal_source_id(&config.source_id) else {
            let _ = startup_tx.send(NativeScreenStartup::SourceMissing(format!(
                "Linux screen preview only supports desktop portal sources; {} is not one.",
                config.source_id
            )));
            return;
        };
        if let Err(reason) = portal_environment_available(&|key| std::env::var(key).ok()) {
            let _ = startup_tx.send(NativeScreenStartup::Failed(
                PortalCaptureState::MissingSource { reason }.message(),
            ));
            return;
        }
        // Never a per-capture runtime: the portal connection outlives this
        // capture (see `portal_runtime`).
        let runtime = match portal_runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = startup_tx.send(NativeScreenStartup::Failed(error));
                return;
            }
        };
        let store = RestoreTokenStore::new(RestoreTokenStore::default_directory());
        let saved_token = store.token_for(&config.source_id);
        tracing::info!(
            source_id = %config.source_id,
            has_restore_token = saved_token.is_some(),
            "portal screen capture: requesting consent"
        );
        // Without a restore token the portal shows its share dialog, which
        // waits on a person: report that phase so the waiter neither applies
        // the device deadline nor lets Record queue behind it (plan 0010).
        if saved_token.is_none() {
            let _ = startup_tx.send(NativeScreenStartup::AwaitingConsent);
        }
        // The consent wait is cancellable: a stop (source change, shutdown,
        // an abandoned dialog) closes the portal session instead of waiting
        // for the person, so the supervisor's join stays bounded.
        let mut outcome = runtime.block_on(start_portal_session(
            source_type,
            saved_token.clone(),
            config.include_cursor,
            stop_requested(&stop_rx, &config.consent_cancel),
        ));
        // A refused token (revoked elsewhere, another session) shows the
        // picker once instead of failing forever.
        if saved_token.is_some() && restore_token_refused(&outcome) {
            let _ = store.forget(&config.source_id);
            let _ = startup_tx.send(NativeScreenStartup::AwaitingConsent);
            outcome = runtime.block_on(start_portal_session(
                source_type,
                None,
                config.include_cursor,
                stop_requested(&stop_rx, &config.consent_cancel),
            ));
        }
        let grant = match outcome {
            PortalStart::Granted(grant) => grant,
            PortalStart::Abandoned => {
                tracing::info!("portal screen capture: consent wait stopped by Videorc");
                let _ = startup_tx.send(NativeScreenStartup::PermissionNeeded(
                    "Videorc closed the share dialog because the screen source changed. Choose your screen again to share it."
                        .to_string(),
                ));
                return;
            }
            PortalStart::Denied(state) | PortalStart::Unavailable(state) => {
                let message = state.message();
                tracing::warn!(%message, "portal screen capture: not shared");
                let _ = startup_tx.send(match state.lifecycle_status() {
                    SourceLifecycleStatus::PermissionNeeded => {
                        NativeScreenStartup::PermissionNeeded(message)
                    }
                    SourceLifecycleStatus::SourceMissing => {
                        NativeScreenStartup::SourceMissing(message)
                    }
                    _ => NativeScreenStartup::Failed(message),
                });
                return;
            }
        };
        if let Err(error) = store.remember(&config.source_id, grant.restore_token.as_deref()) {
            tracing::warn!(error = %error, "portal restore token could not be saved");
        }
        tracing::info!(
            node_id = grant.node_id,
            size = ?grant.size,
            position = ?grant.position,
            "portal screen capture: granted"
        );
        // Plan 269 S6: Focus zoom and Point place the X11 pointer on the
        // shared monitor; a shared window has no place. Held until the read
        // ends: dropping it (also when unwinding) forgets the monitor (Neon
        // review, #3286).
        let monitor_share = (source_type == PortalSourceType::Monitor)
            .then(|| crate::focus_zoom_pointer::portal_monitor_shared(grant.position, grant.size));
        let _ = startup_tx.send(NativeScreenStartup::ConsentGranted);

        let revoked = Arc::clone(&grant.revoked);
        let startup = std::cell::RefCell::new(Some(startup_tx.clone()));
        let fps = config.video.fps.max(1);
        let publish_shared = Arc::clone(&shared);
        let result = grant
            .fd
            .try_clone()
            .map_err(|error| format!("could not duplicate the portal PipeWire fd: {error}"))
            .and_then(|fd| {
                run_pipewire_capture(
                    fd,
                    grant.node_id,
                    fps,
                    stop_rx,
                    move || revoked.load(Ordering::SeqCst),
                    move |frame| {
                        publish_bgra_frame(
                            &publish_shared,
                            frame.width,
                            frame.height,
                            frame.bgra,
                            frame.dequeued_at,
                            frame.captured_at,
                        );
                        if let Some(tx) = startup.borrow_mut().take() {
                            let _ = tx.send(NativeScreenStartup::Live {
                                native_width: frame.width,
                                native_height: frame.height,
                                requested_width: frame.width,
                                requested_height: frame.height,
                                width: frame.width,
                                height: frame.height,
                                selected_fps: fps as f64,
                                message: Some(
                                    PortalCaptureState::Granted {
                                        node_id: 0,
                                        restore_token: None,
                                        width: Some(frame.width),
                                        height: Some(frame.height),
                                    }
                                    .message(),
                                ),
                            });
                        }
                    },
                )
            });
        // Keep the session alive until the read ends, then close it so the
        // compositor stops the share.
        let was_revoked = grant.revoked.load(Ordering::SeqCst);
        drop(monitor_share);
        runtime.block_on(grant.close());
        match result {
            Ok(()) if was_revoked => {
                let message = PortalCaptureState::Revoked.message();
                tracing::warn!("{message}");
                let _ = startup_tx.send(NativeScreenStartup::SourceMissing(message.clone()));
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.last_error = Some(message);
            }
            Ok(()) => {}
            Err(error) => {
                tracing::warn!(error = %error, "portal PipeWire capture failed");
                let _ = startup_tx.send(NativeScreenStartup::Failed(error.clone()));
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.last_error = Some(error);
            }
        }
    }

    /// Resolves once the supervisor asks this capture to stop (or drops the
    /// sender). Polled from the portal runtime, so it can race the consent
    /// wait without a second thread.
    pub(super) async fn stop_requested(
        stop_rx: &std_mpsc::Receiver<NativeScreenCommand>,
        consent_cancel: &AtomicBool,
    ) {
        loop {
            if consent_cancel.load(Ordering::SeqCst) {
                return;
            }
            match stop_rx.try_recv() {
                Ok(_) | Err(std_mpsc::TryRecvError::Disconnected) => return,
                Err(std_mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    pub(super) fn publish_bgra_frame(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        width: u32,
        height: u32,
        bgra: &mut Vec<u8>,
        dequeued_at: Instant,
        captured_at: Option<Instant>,
    ) {
        let callback_started_at = Instant::now();
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .capture_timings
            .record_callback_at(callback_started_at);
        let now = Instant::now();
        guard.frames_captured = guard.frames_captured.saturating_add(1);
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
        let frame_len = bgra.len();
        // Plan 191: publish the converted frame itself and hand the stream the
        // store's checked-out buffer as its next conversion target, instead of
        // copying every frame into that buffer under this lock. Plan 210 S7:
        // through the Hide screen gate. D8 and W79: a frame the producer
        // dated (its SPA_META_Header pts) is held at the Show edge by when it
        // was taken, as on macOS and Windows; an undated one by when this
        // buffer was dequeued.
        let time = match captured_at {
            Some(captured_at) => ScreenFrameTime::Captured(captured_at),
            None => ScreenFrameTime::DeliveredFrom(dequeued_at),
        };
        let buffer = std::mem::take(bgra);
        let publish_started_at = Instant::now();
        *bgra = publish_gated_bgra_frame_at(&mut guard, sequence, width, height, buffer, now, time);
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard
            .capture_timings
            .record_valid_frame(0.0, 0.0, publish_ms, frame_len as u64);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_show_edge_tests {
    use super::*;

    const W: u32 = 8;
    const H: u32 = 4;

    /// Plan 210 D8 on the Linux PipeWire publish point, for a producer that
    /// sends no `SPA_META_Header`: an undated frame, so after a Show the
    /// still stays through the buffer dequeued before it and the first one
    /// dequeued after it.
    #[test]
    fn pipewire_holds_its_first_undated_delivery_after_the_show() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        let deliver = |value: u8, dequeued_at| {
            let mut bgra = vec![value; (W * H * 4) as usize];
            linux::publish_bgra_frame(&shared, W, H, &mut bgra, dequeued_at, None);
        };
        let on_air = || shared.lock().unwrap().frame_store.latest().unwrap();
        deliver(10, Instant::now());
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
        let still = on_air();
        let in_flight = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        gate.show();
        deliver(20, in_flight);
        deliver(20, Instant::now());
        assert_eq!(
            on_air().storage_identity(),
            still.storage_identity(),
            "a buffer queued before the show was published"
        );
        deliver(30, Instant::now());
        assert_eq!(on_air().bytes, vec![30; (W * H * 4) as usize]);
    }

    /// W79: a frame the producer dated (its pts) is judged by when it was
    /// taken, as on macOS and Windows. One taken before the Show holds however
    /// late it is dequeued; the first one taken after the Show goes out at
    /// once, so a screen that changes once and then stays still is not left
    /// behind the still (an undated capture holds that one frame).
    #[test]
    fn pipewire_judges_a_dated_frame_by_its_capture_time() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        let deliver = |value: u8, captured_at: Instant| {
            let mut bgra = vec![value; (W * H * 4) as usize];
            linux::publish_bgra_frame(&shared, W, H, &mut bgra, Instant::now(), Some(captured_at));
        };
        let on_air = || shared.lock().unwrap().frame_store.latest().unwrap();
        deliver(10, Instant::now());
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
        let still = on_air();
        let taken_while_hidden = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        gate.show();
        std::thread::sleep(Duration::from_millis(2));
        // Taken while hidden, dequeued after the Show: never on air.
        deliver(20, taken_while_hidden);
        assert_eq!(
            on_air().storage_identity(),
            still.storage_identity(),
            "a frame taken while hidden was published after the show"
        );
        // The first frame taken after the Show is trusted at once.
        deliver(30, Instant::now());
        assert_eq!(on_air().bytes, vec![30; (W * H * 4) as usize]);
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::capture_input::WindowsScreenCaptureBackend;
    use crate::process_job::spawn_owned_std;
    use crate::windows_displays::{CaptureHold, OpenedBy, ScreenWatch, WindowsScreenId};

    pub fn run_native_screen_preview(
        config: NativeScreenPreviewConfig,
        shared: Arc<StdMutex<PreviewScreenShared>>,
        stop_rx: std_mpsc::Receiver<NativeScreenCommand>,
        startup_tx: std_mpsc::Sender<NativeScreenStartup>,
    ) {
        // The streamer's cue for the captured display, kept out of every
        // capture, for as long as this display is captured (WGC or FFmpeg).
        let screen = WindowsScreenId::parse(&config.source_id);
        let _capture_outline =
            screen.and_then(crate::windows_capture_outline::CaptureOutline::show_for_source);
        // Also when a monitor came back or moved a moment ago: until the
        // displays stand still, its place can show another one's desktop.
        if screen.is_some()
            && !crate::windows_displays::wait_until_still(|| capture_stop_asked(&stop_rx))
        {
            return;
        }
        let mut graphics_capture_fallback_reason = None;
        if crate::windows_graphics_capture::enabled()
            && let Some(screen) = screen
        {
            match run_graphics_capture_preview(screen, &config, &shared, &stop_rx, &startup_tx) {
                Ok(()) => return,
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        source_id = %config.source_id,
                        "Windows Graphics Capture failed; retaining the FFmpeg capture fallback"
                    );
                    graphics_capture_fallback_reason = Some(error);
                }
            }
        }

        let ddagrab_display = match screen
            .map(crate::windows_displays::ddagrab_display)
            .transpose()
        {
            Ok(display) => display,
            Err(error) => {
                tracing::warn!(
                    source_id = %config.source_id,
                    ?error,
                    wgc_error = ?graphics_capture_fallback_reason,
                    "Refusing Windows FFmpeg ddagrab fallback because the chosen monitor is missing or on a non-default adapter"
                );
                let _ = startup_tx.send(NativeScreenStartup::SourceMissing(
                    crate::recording::CHOSEN_SCREEN_NOT_FOUND_MESSAGE.to_string(),
                ));
                return;
            }
        };
        let ddagrab_output = ddagrab_display.as_ref().map(|display| display.output_index);
        // FFmpeg opened a number. Whose it is gets asked again before the
        // first picture, and after every display change.
        let mut watch = screen
            .zip(ddagrab_display)
            .map(|(screen, display)| ScreenWatch::new(screen, display, OpenedBy::OutputNumber));

        let backend = match windows_screen_preview_backend(&config, ddagrab_output) {
            Ok(backend) => backend,
            Err(message) => {
                let _ = startup_tx.send(NativeScreenStartup::SourceMissing(message));
                return;
            }
        };
        let (width, height) = windows_screen_preview_output_dimensions(&config);
        let fps = config.video.fps.clamp(1, 120);
        let Some(frame_len) = bgra_frame_len(width, height) else {
            let _ = startup_tx.send(NativeScreenStartup::Failed(
                "Windows screen preview dimensions are too large.".to_string(),
            ));
            return;
        };
        let args =
            windows_screen_preview_ffmpeg_args(&backend, width, height, fps, config.include_cursor);
        let mut command = Command::new(&config.ffmpeg_path);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match spawn_owned_std(&mut command) {
            Ok(child) => child,
            Err(error) => {
                let _ = startup_tx.send(NativeScreenStartup::Failed(format!(
                    "Could not start {} for Windows screen preview: {error}",
                    config.ffmpeg_path
                )));
                return;
            }
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = startup_tx.send(NativeScreenStartup::Failed(
                "Windows screen preview did not expose FFmpeg stdout.".to_string(),
            ));
            return;
        };
        let stderr = collect_stderr(child.stderr.take());
        let child = Arc::new(StdMutex::new(child));
        let done = Arc::new(AtomicBool::new(false));
        let stop_thread = spawn_stop_killer(Arc::clone(&child), Arc::clone(&done), stop_rx);

        let mut startup_sent = false;
        let mut buffer = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .frame_store
            .checkout_overwrite_buffer(frame_len);
        loop {
            // Plan 210 D8: the raw pipe carries no capture time; the frame was
            // taken no later than this read began.
            let read_started_at = Instant::now();
            match stdout.read_exact(&mut buffer) {
                Ok(()) => {
                    match watch
                        .as_mut()
                        .map_or(CaptureHold::Publish, ScreenWatch::hold)
                    {
                        CaptureHold::Publish => {}
                        // Its end asks for a new one when the monitor is
                        // here (`restore_windows_screen_that_moved`).
                        hold @ (CaptureHold::Moved | CaptureHold::Stop(_)) => {
                            tracing::warn!(
                                source_id = %config.source_id,
                                ?hold,
                                "Windows FFmpeg screen preview stopped: its output is not the chosen monitor's"
                            );
                            withdraw_now(&shared);
                            if startup_sent {
                                set_capture_error(
                                    &shared,
                                    SCREEN_NOT_CONNECTED_MESSAGE.to_string(),
                                );
                            } else {
                                let _ = startup_tx.send(NativeScreenStartup::SourceMissing(
                                    crate::recording::CHOSEN_SCREEN_NOT_FOUND_MESSAGE.to_string(),
                                ));
                            }
                            let _ = child
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .kill();
                            break;
                        }
                    }
                    buffer = publish_bgra_frame(&shared, width, height, buffer, read_started_at);
                    if !startup_sent {
                        let _ = startup_tx.send(NativeScreenStartup::Live {
                            native_width: width,
                            native_height: height,
                            requested_width: width,
                            requested_height: height,
                            width,
                            height,
                            selected_fps: fps as f64,
                            message: Some(match graphics_capture_fallback_reason.as_deref() {
                                Some(reason) => format!(
                                    "Windows Graphics Capture fell back to FFmpeg {}: {reason}",
                                    backend_label(&backend)
                                ),
                                None => format!(
                                    "Windows FFmpeg screen preview is using {}.",
                                    backend_label(&backend)
                                ),
                            }),
                        });
                        startup_sent = true;
                    }
                }
                Err(error) => {
                    if !startup_sent {
                        let _ = startup_tx.send(NativeScreenStartup::Failed(format!(
                            "Windows FFmpeg screen preview ended before the first frame: {error}{}",
                            stderr_suffix(&stderr)
                        )));
                    } else if watch
                        .as_mut()
                        .is_some_and(|watch| watch.hold() != CaptureHold::Publish)
                    {
                        // `ddagrab` ends when the displays change. Said only
                        // when the monitor is gone, so its return restarts it.
                        withdraw_now(&shared);
                        set_capture_error(&shared, SCREEN_NOT_CONNECTED_MESSAGE.to_string());
                    }
                    break;
                }
            }
        }

        done.store(true, Ordering::Release);
        let _ = child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .wait();
        let _ = stop_thread.join();
    }

    fn run_graphics_capture_preview(
        screen: WindowsScreenId,
        config: &NativeScreenPreviewConfig,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        stop_rx: &std_mpsc::Receiver<NativeScreenCommand>,
        startup_tx: &std_mpsc::Sender<NativeScreenStartup>,
    ) -> Result<(), String> {
        let fps = config.video.fps.clamp(1, 120);
        let mut capture = crate::windows_graphics_capture::WindowsGraphicsCapture::start(
            screen,
            fps,
            config.include_cursor,
        )
        .map_err(|error| error.to_string())?;
        let mut cadence_gate = WindowsCaptureCadenceGate::new(fps);
        let mut first_frame_deadline = Instant::now() + Duration::from_secs(8);
        let mut startup_sent = false;
        let mut last_capture_drops = 0_u64;
        let mut buffer = Vec::new();
        let mut last_cpu_readback_at: Option<Instant> = None;
        let mut last_picture_at = Instant::now();
        let mut moved = false;
        let mut quiet = QuietDisplay::default();

        loop {
            if capture_stop_asked(stop_rx) {
                return Ok(());
            }
            if moved || reopen_wanted(shared) {
                let moved_at = Instant::now();
                withdraw_now(shared);
                crate::diagnostics::mark_session_capture_disturbed();
                drop(capture);
                if !crate::windows_displays::wait_until_still(|| capture_stop_asked(stop_rx)) {
                    return Ok(());
                }
                // Asked for during the wait: this new capture answers it too.
                reopen_wanted(shared);
                capture = match crate::windows_graphics_capture::WindowsGraphicsCapture::start(
                    screen,
                    fps,
                    config.include_cursor,
                ) {
                    Ok(capture) => capture,
                    Err(error) if !startup_sent => return Err(error.to_string()),
                    Err(error) => {
                        say_graphics_capture_ended(shared, &error);
                        return Ok(());
                    }
                };
                tracing::info!(
                    source_id = %config.source_id,
                    after_ms = moved_at.elapsed().as_millis() as u64,
                    "the chosen Windows monitor has a new place on the desktop; its capture was opened again"
                );
                cadence_gate = WindowsCaptureCadenceGate::new(fps);
                first_frame_deadline = Instant::now() + Duration::from_secs(8);
                last_capture_drops = 0;
                // What the old capture proved says nothing about the black
                // picture that took its place.
                quiet = QuietDisplay::default();
                moved = false;
            }
            // Right after a picture the monitor is asked for more often: a
            // capture that goes silent at a display change leaves its last
            // one standing until then.
            let patience = if last_picture_at.elapsed() < Duration::from_millis(100) {
                Duration::from_millis(10)
            } else {
                QUIET_DISPLAY_POLL
            };
            let delivered = match capture.recv_timeout(patience) {
                Ok(None) if startup_sent => {
                    quiet_display_picture(&mut capture, shared, &mut quiet, &mut buffer)
                }
                delivered => delivered.map(|frame| frame.map(|frame| (frame, None))),
            };
            // `checked` is how long the check took to copy its picture, which
            // is then already in `buffer`.
            let (frame, checked) = match delivered {
                Ok(Some(delivered)) => delivered,
                Ok(None) if !startup_sent && Instant::now() >= first_frame_deadline => {
                    return Err(
                        "Windows Graphics Capture did not deliver its first frame within 8 seconds"
                            .to_string(),
                    );
                }
                Ok(None) => continue,
                Err(error) if error.is::<crate::windows_graphics_capture::ScreenMoved>() => {
                    moved = true;
                    continue;
                }
                Err(error) if !startup_sent => return Err(error.to_string()),
                Err(error) => {
                    say_graphics_capture_ended(shared, &error);
                    return Ok(());
                }
            };
            if !cadence_gate.admit(frame.timestamp_100ns) {
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.dropped_frames = guard.dropped_frames.saturating_add(1);
                quiet.missed_a_frame();
                continue;
            }
            let capture_drops = capture.dropped_frames();
            let newest_dropped = capture_drops > last_capture_drops;
            if newest_dropped {
                let dropped = capture_drops - last_capture_drops;
                let mut guard = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.dropped_frames = guard.dropped_frames.saturating_add(dropped);
                last_capture_drops = capture_drops;
            }
            let retained_texture = frame.retained_texture(capture.adapter_luid());
            let frame_time = wgc_frame_time(frame.timestamp_100ns, Instant::now());
            last_picture_at = Instant::now();
            let sequence = publish_d3d11_texture_frame(
                shared,
                frame.width,
                frame.height,
                retained_texture,
                frame_time,
            );
            let direct_recording_active = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .direct_d3d11_consumers
                > 0;
            let cpu_readback_due = should_read_back_cpu_preview(
                direct_recording_active,
                startup_sent,
                last_cpu_readback_at.map(|last| last.elapsed()),
            );
            if !cpu_readback_due {
                quiet.missed_a_frame();
                continue;
            }
            let expected_len = bgra_frame_len(frame.width, frame.height)
                .ok_or_else(|| "Windows Graphics Capture dimensions are too large".to_string())?;
            if buffer.len() != expected_len {
                buffer = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .frame_store
                    .checkout_overwrite_buffer(expected_len);
            }
            let copied = match checked {
                Some(took) => Ok(took),
                None => capture.read_bgra(&frame, &mut buffer),
            };
            let readback_duration = match copied {
                Ok(duration) => duration,
                Err(error) if !startup_sent => return Err(error.to_string()),
                Err(error) => {
                    tracing::error!(
                        error = %error,
                        "Windows Graphics Capture CPU fallback readback failed"
                    );
                    set_capture_error(
                        shared,
                        format!(
                            "Windows Graphics Capture CPU fallback readback failed after becoming live: {error}"
                        ),
                    );
                    return Ok(());
                }
            };
            if !capture.still_on_its_monitor() {
                moved = true;
                continue;
            }
            last_cpu_readback_at = Some(Instant::now());
            // A picture only the check found says nothing good about the
            // capture: a hung one would pass for a still display.
            if newest_dropped || checked.is_some() {
                quiet.missed_a_frame();
            } else {
                quiet.delivered(Instant::now());
            }
            buffer = publish_bgra_readback_frame(
                shared,
                sequence,
                frame.width,
                frame.height,
                buffer,
                readback_duration,
                frame_time,
            );
            if !startup_sent {
                if startup_tx
                    .send(NativeScreenStartup::Live {
                        native_width: frame.width,
                        native_height: frame.height,
                        requested_width: config.video.width,
                        requested_height: config.video.height,
                        width: frame.width,
                        height: frame.height,
                        selected_fps: fps as f64,
                        message: Some(
                            "Windows Graphics Capture is retaining D3D11 source textures; CPU BGRA readback remains active for the current compositor fallback."
                                .to_string(),
                        ),
                    })
                    .is_err()
                {
                    return Ok(());
                }
                startup_sent = true;
            }
        }
    }

    fn withdraw_now(shared: &Arc<StdMutex<PreviewScreenShared>>) {
        withdraw_unproven_picture(
            &mut shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Instant::now(),
        );
    }

    /// A reader withdrew this capture's newest picture. Says so once.
    fn reopen_wanted(shared: &Arc<StdMutex<PreviewScreenShared>>) -> bool {
        std::mem::take(
            &mut shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reopen_wanted,
        )
    }

    /// A stop was asked for, or nobody holds this capture any more.
    fn capture_stop_asked(stop_rx: &std_mpsc::Receiver<NativeScreenCommand>) -> bool {
        !matches!(stop_rx.try_recv(), Err(std_mpsc::TryRecvError::Empty))
    }

    fn say_graphics_capture_ended(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        error: &anyhow::Error,
    ) {
        tracing::error!(
            error = %error,
            "Windows Graphics Capture stopped after becoming live"
        );
        let message = if error.is::<crate::windows_graphics_capture::ScreenGone>() {
            withdraw_now(shared);
            SCREEN_NOT_CONNECTED_MESSAGE.to_string()
        } else {
            format!("Windows Graphics Capture stopped after becoming live: {error}")
        };
        set_capture_error(shared, message);
    }

    fn set_capture_error(shared: &Arc<StdMutex<PreviewScreenShared>>, error: String) {
        shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_error = Some(error);
    }

    /// Half a 60 Hz vblank: the most a frame may arrive before its slot and
    /// still be admitted. Capture stamps jitter by a few hundred microseconds
    /// and `SetMinUpdateInterval` is best-effort, so a gate with no tolerance
    /// rejects a frame stamped 333_2xx after the last one at 30 fps and
    /// admits the next at ~666_6xx: bursts of 15 fps on a healthy source.
    const CADENCE_EARLY_TOLERANCE_100NS: i64 = 80_000;

    /// Admits frames on a fixed grid of the target interval. The grid, not
    /// the last admitted stamp, sets the next slot, so the early tolerance
    /// never compounds: on a 75, 144 or 165 Hz display a 30 fps target stays
    /// 30 fps instead of admitting every frame that clears the tolerance.
    struct WindowsCaptureCadenceGate {
        interval_100ns: i64,
        next_due_100ns: Option<i64>,
    }

    impl WindowsCaptureCadenceGate {
        fn new(fps: u32) -> Self {
            Self {
                interval_100ns: 10_000_000_i64 / i64::from(fps.max(1)),
                next_due_100ns: None,
            }
        }

        fn admit(&mut self, timestamp_100ns: i64) -> bool {
            let due = self.next_due_100ns.unwrap_or(timestamp_100ns);
            if timestamp_100ns < due.saturating_sub(self.early_tolerance_100ns()) {
                return false;
            }
            // A frame a whole interval past its slot (a stall) restarts the
            // grid from itself, so the frames after it are not a catch-up
            // burst.
            let next_due = if timestamp_100ns >= due.saturating_add(self.interval_100ns) {
                timestamp_100ns
            } else {
                due
            };
            self.next_due_100ns = Some(next_due.saturating_add(self.interval_100ns));
            true
        }

        /// Never more than a quarter of the interval, so a high target fps
        /// keeps rejecting duplicates.
        fn early_tolerance_100ns(&self) -> i64 {
            CADENCE_EARLY_TOLERANCE_100NS.min(self.interval_100ns / 4)
        }
    }

    fn bgra_frame_len(width: u32, height: u32) -> Option<usize> {
        (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)
    }

    fn backend_label(backend: &WindowsScreenCaptureBackend) -> &'static str {
        match backend {
            WindowsScreenCaptureBackend::Ddagrab { .. } => "ddagrab",
            WindowsScreenCaptureBackend::GdiGrabDesktop => "gdigrab",
        }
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

    fn spawn_stop_killer(
        child: Arc<StdMutex<Child>>,
        done: Arc<AtomicBool>,
        stop_rx: std_mpsc::Receiver<NativeScreenCommand>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                match stop_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(_) => {
                        let _ = child
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .kill();
                        return;
                    }
                    Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
    }

    fn publish_bgra_frame(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        read_started_at: Instant,
    ) -> Vec<u8> {
        let callback_started_at = Instant::now();
        let publish_started_at = Instant::now();
        let frame_len = bytes.len();
        let frame_bytes = frame_len as u64;
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .capture_timings
            .record_callback_at(callback_started_at);
        let now = Instant::now();
        guard.frames_captured = guard.frames_captured.saturating_add(1);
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
        // Plan 210 S7: through the Hide screen gate.
        let next_buffer = publish_gated_bgra_frame_at(
            &mut guard,
            sequence,
            width,
            height,
            bytes,
            now,
            ScreenFrameTime::DeliveredFrom(read_started_at),
        );
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard
            .capture_timings
            .record_valid_frame(0.0, 0.0, publish_ms, frame_bytes);
        next_buffer
    }

    /// Plan 210 D8: a Windows Graphics Capture frame's time on `Instant`'s
    /// clock (`SystemRelativeTime` is QPC in 100 ns units). Undated, from its
    /// arrival, when the counter can't be read.
    fn wgc_frame_time(timestamp_100ns: i64, arrived_at: Instant) -> ScreenFrameTime {
        match crate::screen_privacy::windows_clock::instant_for_system_relative_100ns(
            timestamp_100ns,
        ) {
            Some(captured_at) => ScreenFrameTime::Captured(captured_at),
            None => ScreenFrameTime::DeliveredFrom(arrived_at),
        }
    }

    /// The texture store's Hide screen decision for one Windows Graphics
    /// Capture frame, and its bookkeeping: a published frame ends any hold,
    /// a frosted or held one is counted as held (plan 210 S7). D8: a frame
    /// taken before a Show holds behind the still too, and nothing held is
    /// ever put back on air. Apart from the texture, so it is tested without
    /// a GPU.
    fn admit_d3d11_texture_frame(
        guard: &mut PreviewScreenShared,
        width: u32,
        height: u32,
        time: ScreenFrameTime,
    ) -> ScreenFrameAdmission {
        let view = guard.privacy.view();
        let admission = admit_screen_frame_at(view, &mut guard.d3d11_privacy_cursor, time);
        match admission {
            ScreenFrameAdmission::Publish => guard.held_live_d3d11 = None,
            ScreenFrameAdmission::Frost | ScreenFrameAdmission::Hold => {
                hold_live_d3d11_frame(
                    guard,
                    HeldLiveFrame {
                        width,
                        height,
                        ..HeldLiveFrame::default()
                    },
                );
            }
        }
        admission
    }

    fn publish_d3d11_texture_frame(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        width: u32,
        height: u32,
        texture: crate::frame_store::RetainedD3D11Texture,
        time: ScreenFrameTime,
    ) -> u64 {
        let callback_started_at = Instant::now();
        let publish_started_at = Instant::now();
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .capture_timings
            .record_callback_at(callback_started_at);
        let now = Instant::now();
        guard.frames_captured = guard.frames_captured.saturating_add(1);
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
        // Plan 210 S7: the texture store has its own cursor; the still is a
        // texture on the capture's device, so the direct D3D11 recording and
        // the D3D11 compositor keep reading textures.
        match admit_d3d11_texture_frame(&mut guard, width, height, time) {
            ScreenFrameAdmission::Publish => {
                guard.d3d11_frame_store.publish_with_d3d11_texture(
                    sequence,
                    width,
                    height,
                    PreviewScreenPixelFormat::Bgra8,
                    now,
                    Vec::new(),
                    texture,
                );
            }
            ScreenFrameAdmission::Frost => {
                frost_d3d11_texture_into_store(&mut guard, sequence, &texture, now, None);
            }
            ScreenFrameAdmission::Hold => {}
        }
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard
            .capture_timings
            .record_valid_frame(0.0, 0.0, publish_ms, 0);
        sequence
    }

    /// How long a frame, or a check that found the same picture, vouches for
    /// a quiet display.
    const QUIET_DISPLAY_PROOF: Duration = Duration::from_secs(5);
    /// How often a quiet display's picture is said to be current. Health calls a
    /// Preview late from 50 ms, and a picture waits up to a tick after this.
    const QUIET_DISPLAY_POLL: Duration = Duration::from_millis(25);
    /// The least time between two checks.
    const QUIET_DISPLAY_CHECK_INTERVAL: Duration = Duration::from_secs(1);
    const QUIET_DISPLAY_CHECK_TIMEOUT: Duration = Duration::from_millis(250);

    /// Windows Graphics Capture says nothing while a display is still, and
    /// nothing either when it hangs. So the capture's silence stands for "the
    /// picture is still right" only for [`QUIET_DISPLAY_PROOF`]; then a check
    /// has to say so ([`WindowsGraphicsCapture::current_frame`]).
    ///
    /// [`WindowsGraphicsCapture::current_frame`]: crate::windows_graphics_capture::WindowsGraphicsCapture::current_frame
    #[derive(Debug, Default)]
    struct QuietDisplay {
        proven_at: Option<Instant>,
        checked_at: Option<Instant>,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum QuietVerdict {
        /// The stored picture is what the display shows.
        Current,
        CheckDue,
        /// Not known, and too soon to check again.
        Unknown,
    }

    impl QuietDisplay {
        /// The newest frame is the stored picture.
        fn delivered(&mut self, now: Instant) {
            self.proven_at = Some(now);
        }

        /// A frame came and was not stored: the display may look different.
        fn missed_a_frame(&mut self) {
            self.proven_at = None;
        }

        fn checked(&mut self, now: Instant, same: bool) {
            self.checked_at = Some(now);
            self.proven_at = same.then_some(now);
        }

        fn verdict(&self, now: Instant) -> QuietVerdict {
            let within = |at: Option<Instant>, limit| {
                at.is_some_and(|at| now.saturating_duration_since(at) < limit)
            };
            if within(self.proven_at, QUIET_DISPLAY_PROOF) {
                QuietVerdict::Current
            } else if within(self.checked_at, QUIET_DISPLAY_CHECK_INTERVAL) {
                QuietVerdict::Unknown
            } else {
                QuietVerdict::CheckDue
            }
        }
    }

    /// The capture sent nothing for a while: say the stored picture is current
    /// when that is known. Whether a check has to say so.
    ///
    /// Not while hidden or until the first frame after a Show (that wait is the
    /// gate's), nor beside a direct recording, whose readbacks lag on purpose,
    /// nor once a reader withdrew the picture: the capture opens again then.
    fn quiet_display_check_due(
        guard: &mut PreviewScreenShared,
        quiet: &QuietDisplay,
        now: Instant,
    ) -> bool {
        if guard.reopen_wanted {
            return false;
        }
        if guard.privacy.view().hidden {
            note_picture_current(guard, now);
            return false;
        }
        if guard.show_pending_since.is_some() || guard.direct_d3d11_consumers > 0 {
            return false;
        }
        let verdict = quiet.verdict(now);
        if verdict == QuietVerdict::Current {
            note_picture_current(guard, now);
        }
        verdict == QuietVerdict::CheckDue
    }

    /// Checks a quiet display when that is due. Returns the display's picture,
    /// copied into `buffer`, and how long the copy took, when it is not the
    /// stored one: the capture missed it, and it takes the usual way in,
    /// through the Hide screen gate. Fails only when the monitor moved or is
    /// gone.
    fn quiet_display_picture(
        capture: &mut crate::windows_graphics_capture::WindowsGraphicsCapture,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        quiet: &mut QuietDisplay,
        buffer: &mut Vec<u8>,
    ) -> anyhow::Result<
        Option<(
            crate::windows_graphics_capture::WindowsCaptureFrame,
            Option<Duration>,
        )>,
    > {
        use crate::windows_graphics_capture::{ScreenGone, ScreenMoved};
        let now = Instant::now();
        if !quiet_display_check_due(
            &mut shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            quiet,
            now,
        ) {
            return Ok(None);
        }
        let checked = capture
            .current_frame(QUIET_DISPLAY_CHECK_TIMEOUT)
            .and_then(|frame| {
                let Some(frame) = frame else { return Ok(None) };
                let length = bgra_frame_len(frame.width, frame.height).unwrap_or_default();
                buffer.resize(length, 0);
                let took = capture.read_bgra(&frame, buffer)?;
                if !capture.still_on_its_monitor() {
                    return Err(ScreenMoved.into());
                }
                Ok(Some((frame, Some(took))))
            });
        let picture = match checked {
            Ok(picture) => picture,
            Err(error) if error.is::<ScreenMoved>() || error.is::<ScreenGone>() => {
                return Err(error);
            }
            Err(error) => {
                tracing::debug!(error = %error, "Could not check a quiet Windows display");
                None
            }
        };
        let same = picture.as_ref().is_some_and(|(frame, _)| {
            same_picture(shared, frame.width, frame.height, buffer).is_some_and(|same| {
                confirm_same_picture(
                    &mut shared
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                    &same,
                    ScreenFrameTime::DeliveredFrom(now),
                )
            })
        });
        quiet.checked(Instant::now(), same);
        Ok(picture.filter(|_| !same))
    }

    /// The stored frame this one repeats pixel for pixel, if it does. A display
    /// that shows the Preview redraws for every picture the Preview shows, so
    /// taking its unchanged frames for new ones would keep both going for ever.
    fn same_picture(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) -> Option<FrameHandle<PreviewScreenPixelFormat>> {
        let latest = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .frame_store
            .latest()?;
        (latest.width == width && latest.height == height && latest.bytes == bytes)
            .then_some(latest)
    }

    /// The screen still looks like `same`: says so instead of storing it again.
    /// Not when Hide screen is on, was on since, or `same` is no longer the
    /// stored frame; the frame then takes the usual way through the gate.
    fn confirm_same_picture(
        guard: &mut PreviewScreenShared,
        same: &FrameHandle<PreviewScreenPixelFormat>,
        time: ScreenFrameTime,
    ) -> bool {
        let stored = guard
            .frame_store
            .latest()
            .is_some_and(|latest| latest.as_ptr() == same.as_ptr());
        if !stored
            || guard.latest_frame_generation != guard.capture_generation
            || Some(same.storage_identity()) == guard.still_identity
            || guard.privacy.view().hidden
            || guard.show_pending_since.is_some()
        {
            return false;
        }
        let (ScreenFrameTime::Captured(at) | ScreenFrameTime::DeliveredFrom(at)) = time;
        guard.newest_frame_lost = false;
        note_picture_current(guard, at);
        true
    }

    fn publish_bgra_readback_frame(
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        sequence: u64,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        readback_duration: Duration,
        time: ScreenFrameTime,
    ) -> Vec<u8> {
        let publish_started_at = Instant::now();
        let frame_len = bytes.len();
        let frame_bytes = frame_len as u64;
        // Compared outside the lock: a full 1080p picture takes about half a
        // millisecond, and the compositor reads this store.
        let same_as = same_picture(shared, width, height, &bytes);
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(same) = same_as
            && confirm_same_picture(&mut guard, &same, time)
        {
            let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
            guard.capture_timings.record_valid_frame(
                0.0,
                readback_duration.as_secs_f64() * 1000.0,
                publish_ms,
                frame_bytes,
            );
            return bytes;
        }
        // Plan 210 S7: through the Hide screen gate, with the WGC frame's time.
        let next_buffer = publish_gated_bgra_frame_at(
            &mut guard,
            sequence,
            width,
            height,
            bytes,
            Instant::now(),
            time,
        );
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard.capture_timings.record_valid_frame(
            0.0,
            readback_duration.as_secs_f64() * 1000.0,
            publish_ms,
            frame_bytes,
        );
        next_buffer
    }

    fn should_read_back_cpu_preview(
        direct_recording_active: bool,
        startup_sent: bool,
        since_last_readback: Option<Duration>,
    ) -> bool {
        !direct_recording_active
            || !startup_sent
            || since_last_readback.is_none_or(|elapsed| elapsed >= Duration::from_millis(100))
    }

    fn stderr_suffix(stderr: &Arc<StdMutex<Vec<u8>>>) -> String {
        let bytes = stderr
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let message = String::from_utf8_lossy(&bytes).trim().to_string();
        if message.is_empty() {
            String::new()
        } else {
            format!(": {message}")
        }
    }

    /// Plan 210 D8 on each Windows publish point: Windows Graphics Capture
    /// frames are dated by their `SystemRelativeTime`, the FFmpeg pipe's are
    /// not, and the texture store decides like the CPU store. No GPU needed.
    #[cfg(test)]
    mod show_edge_tests {
        use super::*;
        // `::windows`: the crate, not this module, which `super::*` names too.
        use ::windows::Win32::System::Performance::{
            QueryPerformanceCounter, QueryPerformanceFrequency,
        };

        const W: u32 = 8;
        const H: u32 = 4;

        fn live(value: u8) -> Vec<u8> {
            vec![value; (W * H * 4) as usize]
        }

        /// "Now" as Windows Graphics Capture stamps it: QPC in 100 ns units.
        fn system_relative_now() -> i64 {
            let (mut frequency, mut ticks) = (0_i64, 0_i64);
            // SAFETY: valid out pointers.
            unsafe { QueryPerformanceFrequency(&mut frequency) }.unwrap();
            // SAFETY: valid out pointers.
            unsafe { QueryPerformanceCounter(&mut ticks) }.unwrap();
            i64::try_from(i128::from(ticks) * 10_000_000 / i128::from(frequency)).unwrap()
        }

        fn hidden_store() -> (Arc<ScreenPrivacyGate>, Arc<StdMutex<PreviewScreenShared>>) {
            let gate = Arc::new(ScreenPrivacyGate::default());
            let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
                Arc::clone(&gate),
            )));
            (gate, shared)
        }

        fn on_air(
            shared: &Arc<StdMutex<PreviewScreenShared>>,
        ) -> FrameHandle<PreviewScreenPixelFormat> {
            shared.lock().unwrap().frame_store.latest().unwrap()
        }

        #[test]
        fn graphics_capture_readback_holds_a_frame_taken_before_the_show() {
            let (gate, shared) = hidden_store();
            let readback = |sequence, bytes, stamp| {
                let time = wgc_frame_time(stamp, Instant::now());
                assert!(matches!(time, ScreenFrameTime::Captured(_)), "{time:?}");
                publish_bgra_readback_frame(&shared, sequence, W, H, bytes, Duration::ZERO, time);
            };
            readback(1, live(10), system_relative_now());
            assert_eq!(on_air(&shared).bytes, live(10));
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
            let still = on_air(&shared);
            let taken_before_show = system_relative_now();
            std::thread::sleep(Duration::from_millis(5));
            gate.show();
            // Handed over after the show, taken before it: held.
            readback(2, live(20), taken_before_show);
            assert_eq!(on_air(&shared).storage_identity(), still.storage_identity());
            std::thread::sleep(Duration::from_millis(2));
            readback(3, live(30), system_relative_now());
            assert_eq!(on_air(&shared).bytes, live(30));
        }

        #[test]
        fn ffmpeg_pipe_holds_its_first_delivery_after_the_show() {
            let (gate, shared) = hidden_store();
            let read = |bytes, started_at| {
                publish_bgra_frame(&shared, W, H, bytes, started_at);
            };
            read(live(10), Instant::now());
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
            let still = on_air(&shared);
            let in_flight = Instant::now();
            std::thread::sleep(Duration::from_millis(2));
            gate.show();
            read(live(20), in_flight);
            read(live(20), Instant::now());
            assert_eq!(
                on_air(&shared).storage_identity(),
                still.storage_identity(),
                "a frame the pipe may have held since before the show was published"
            );
            read(live(30), Instant::now());
            assert_eq!(on_air(&shared).bytes, live(30));
        }

        /// A texture of its own on WARP, as the capture hands them over.
        /// A display that shows the Preview redraws for each picture of it:
        /// the same pixels are no new frame, and say the stored one is current.
        #[test]
        fn a_frame_with_the_same_pixels_keeps_the_stored_picture() {
            let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(Arc::new(
                ScreenPrivacyGate::default(),
            ))));
            let publish = |sequence, bytes, at| {
                publish_bgra_readback_frame(
                    &shared,
                    sequence,
                    W,
                    H,
                    bytes,
                    Duration::ZERO,
                    ScreenFrameTime::Captured(at),
                );
                let guard = shared.lock().unwrap();
                (
                    guard.frame_store.latest().unwrap().sequence,
                    guard.confirmed_current_at,
                )
            };
            let start = Instant::now();
            let after = |ms| start + Duration::from_millis(ms);
            assert_eq!(publish(1, live(10), start), (1, None));
            assert_eq!(publish(2, live(10), after(33)), (1, Some(after(33))));
            assert_eq!(publish(3, live(11), after(66)).0, 3, "one changed pixel");
            assert_eq!(publish(4, live(11), after(99)), (3, Some(after(99))));
            // A lost frame in between: the next one with these pixels proves
            // the stored picture right again.
            shared.lock().unwrap().newest_frame_lost = true;
            assert_eq!(publish(5, live(11), after(132)), (3, Some(after(132))));
            assert!(!shared.lock().unwrap().newest_frame_lost);
        }

        /// The Hide screen gate decides alone while hidden and until the first
        /// frame after a Show, even when a frame has the still's own pixels.
        #[test]
        fn the_same_pixels_never_bypass_the_hide_screen_gate() {
            let (gate, shared) = hidden_store();
            let publish = |sequence, bytes| {
                publish_bgra_readback_frame(
                    &shared,
                    sequence,
                    W,
                    H,
                    bytes,
                    Duration::ZERO,
                    ScreenFrameTime::Captured(Instant::now()),
                );
            };
            publish(1, live(10));
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
            let confirm = |at| {
                let stored = shared.lock().unwrap().frame_store.latest().unwrap();
                let same = same_picture(&shared, W, H, &stored.bytes).expect("its own pixels");
                confirm_same_picture(
                    &mut shared.lock().unwrap(),
                    &same,
                    ScreenFrameTime::Captured(at),
                )
            };
            assert!(!confirm(Instant::now()), "hidden");
            gate.show();
            assert!(!confirm(Instant::now()), "the still after a Show");
            std::thread::sleep(Duration::from_millis(2));
            publish(2, live(10));
            assert_eq!(on_air(&shared).bytes, live(10));
            assert!(confirm(Instant::now()), "live again");
        }

        /// W141: a reader withdrew the picture when the displays changed. The
        /// black one in its place is not what the monitor shows, whatever the
        /// capture or a check that was under way proved about the one before.
        #[test]
        fn nothing_vouches_for_the_black_picture_after_a_display_change() {
            let (gate, shared) = hidden_store();
            let start = Instant::now();
            publish_bgra_readback_frame(
                &shared,
                1,
                W,
                H,
                live(10),
                Duration::ZERO,
                ScreenFrameTime::Captured(start),
            );
            let mut quiet = QuietDisplay::default();
            quiet.delivered(start);
            let due = |quiet: &QuietDisplay, at| {
                let mut guard = shared.lock().unwrap();
                let due = quiet_display_check_due(&mut guard, quiet, at);
                (due, guard.confirmed_current_at)
            };
            let after = |ms| start + Duration::from_millis(ms);
            assert_eq!(due(&quiet, after(25)), (false, Some(after(25))));

            let same = same_picture(&shared, W, H, &live(10)).expect("its own pixels");
            {
                let mut guard = shared.lock().unwrap();
                assert!(withdraw_unproven_picture(&mut guard, after(30)));
                guard.reopen_wanted = true;
                assert!(
                    !confirm_same_picture(
                        &mut guard,
                        &same,
                        ScreenFrameTime::DeliveredFrom(after(40))
                    ),
                    "a check that began before the change"
                );
            }
            let before = shared.lock().unwrap().confirmed_current_at;
            assert_eq!(due(&quiet, after(50)), (false, before), "not reopened yet");

            // The capture opened again and has not sent a picture yet.
            shared.lock().unwrap().reopen_wanted = false;
            assert_eq!(
                due(&QuietDisplay::default(), after(60)),
                (true, before),
                "only a check may say what the monitor shows"
            );
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert!(!due(&quiet, after(70)).0, "no check while hidden");
        }

        #[test]
        fn a_quiet_display_is_current_only_while_something_vouches_for_it() {
            let start = Instant::now();
            let at = |ms| start + Duration::from_millis(ms);
            let mut quiet = QuietDisplay::default();
            assert_eq!(quiet.verdict(start), QuietVerdict::CheckDue);
            quiet.delivered(start);
            assert_eq!(quiet.verdict(at(4_999)), QuietVerdict::Current);
            assert_eq!(quiet.verdict(at(5_000)), QuietVerdict::CheckDue);
            quiet.checked(at(5_000), true);
            assert_eq!(quiet.verdict(at(9_999)), QuietVerdict::Current);
            // Another picture, or no answer: not current, and one check a second.
            quiet.checked(at(10_000), false);
            assert_eq!(quiet.verdict(at(10_001)), QuietVerdict::Unknown);
            assert_eq!(quiet.verdict(at(11_000)), QuietVerdict::CheckDue);
            quiet.delivered(at(11_000));
            quiet.missed_a_frame();
            assert_ne!(quiet.verdict(at(11_001)), QuietVerdict::Current);
        }

        fn texture() -> crate::frame_store::RetainedD3D11Texture {
            use ::windows::Win32::Foundation::HMODULE;
            use ::windows::Win32::Graphics::Direct3D::{
                D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
            };
            use ::windows::Win32::Graphics::Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
                D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11CreateDevice,
            };
            use ::windows::Win32::Graphics::Dxgi::Common::{
                DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
            };
            let mut device = None;
            // SAFETY: valid out pointers.
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&[D3D_FEATURE_LEVEL_11_0]),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
            }
            .unwrap();
            let description = D3D11_TEXTURE2D_DESC {
                Width: W,
                Height: H,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let pixels = live(200);
            let initial = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: W * 4,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            // SAFETY: the pixels outlive the call and fill the texture.
            unsafe {
                device
                    .unwrap()
                    .CreateTexture2D(&description, Some(&initial), Some(&mut texture))
            }
            .unwrap();
            crate::frame_store::RetainedD3D11Texture::new(Arc::new(texture.unwrap()), 0)
        }

        /// The gate closes a moment before `screen.hide` covers the stores. A
        /// recording that reads the texture store in between gets the still.
        #[test]
        fn a_recording_never_reads_the_live_texture_once_the_gate_is_closed() {
            let (gate, shared) = hidden_store();
            let now = || ScreenFrameTime::Captured(Instant::now());
            publish_d3d11_texture_frame(&shared, W, H, texture(), now());
            let source = PreviewScreenD3D11FrameSource {
                shared: Arc::clone(&shared),
                lease: PreviewScreenDirectD3d11ConsumerLease::acquire(&shared),
            };
            let on_air = source.latest_frame().unwrap().storage_identity();
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            let still = source.latest_frame().unwrap();
            assert_ne!(still.storage_identity(), on_air, "the live texture");
            assert!(still.source_d3d11_texture.is_some());
            // `screen.hide` then finds the store covered: one still per hide.
            crate::screen_privacy::ScreenPrivacyStore::cover_if_hidden(&*shared);
            assert_eq!(
                source.latest_frame().unwrap().storage_identity(),
                still.storage_identity()
            );
        }

        #[test]
        fn texture_store_holds_a_frame_taken_before_the_show_and_never_puts_one_back() {
            let (gate, shared) = hidden_store();
            let mut guard = shared.lock().unwrap();
            let captured = ScreenFrameTime::Captured;
            assert_eq!(
                admit_d3d11_texture_frame(&mut guard, W, H, captured(Instant::now())),
                ScreenFrameAdmission::Publish
            );
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert_eq!(
                admit_d3d11_texture_frame(&mut guard, W, H, captured(Instant::now())),
                ScreenFrameAdmission::Frost
            );
            let taken_before_show = Instant::now();
            std::thread::sleep(Duration::from_millis(2));
            gate.show();
            let shown_at = gate.view().shown_at.unwrap();
            assert_eq!(
                admit_d3d11_texture_frame(&mut guard, W, H, captured(taken_before_show)),
                ScreenFrameAdmission::Hold
            );
            assert!(guard.held_live_d3d11.is_some());
            // Dated at the Show itself: not provably after it, so it holds.
            assert_eq!(
                admit_d3d11_texture_frame(&mut guard, W, H, captured(shown_at)),
                ScreenFrameAdmission::Hold
            );
            assert!(guard.held_live_d3d11.is_some());
            assert_eq!(
                admit_d3d11_texture_frame(
                    &mut guard,
                    W,
                    H,
                    captured(shown_at + Duration::from_nanos(1))
                ),
                ScreenFrameAdmission::Publish
            );
            assert!(guard.held_live_d3d11.is_none());
        }
    }

    #[cfg(test)]
    mod tests {
        use std::time::Duration;

        use super::{WindowsCaptureCadenceGate, should_read_back_cpu_preview};

        #[test]
        fn graphics_capture_cadence_gate_uses_source_timestamps() {
            let mut gate = WindowsCaptureCadenceGate::new(30);

            assert!(gate.admit(1_000_000));
            assert!(!gate.admit(1_100_000));
            assert!(!gate.admit(900_000));
            assert!(gate.admit(1_333_333));
        }

        #[test]
        fn graphics_capture_cadence_gate_tolerates_a_slightly_early_frame() {
            // 30 fps from a 60 Hz display: every other vblank, stamped a few
            // hundred microseconds early, must still pass as 30 fps.
            let mut gate = WindowsCaptureCadenceGate::new(30);
            assert!(gate.admit(0));
            assert!(!gate.admit(166_667));
            assert!(gate.admit(333_100));
            assert!(!gate.admit(499_800));
            assert!(gate.admit(666_300));
            // Much too early is still a duplicate.
            assert!(!gate.admit(666_300 + 250_000));

            // At 120 fps the tolerance shrinks so the gate keeps rejecting
            // duplicates inside the 83_333 interval.
            let mut fast = WindowsCaptureCadenceGate::new(120);
            assert!(fast.admit(0));
            assert!(!fast.admit(60_000));
            assert!(fast.admit(63_000));
        }

        #[test]
        fn graphics_capture_cadence_gate_holds_the_target_on_any_refresh_rate() {
            // The tolerance must not compound: a display whose refresh is not
            // a multiple of the target still yields the target, never more.
            for refresh_hz in [60_i64, 75, 90, 120, 144, 165, 240] {
                let mut gate = WindowsCaptureCadenceGate::new(30);
                let admitted = (0..refresh_hz * 10)
                    .filter(|frame| gate.admit(frame * 10_000_000 / refresh_hz))
                    .count();
                assert!(
                    (299..=301).contains(&admitted),
                    "{refresh_hz} Hz admitted {admitted} frames in 10 s at 30 fps"
                );
            }
        }

        #[test]
        fn graphics_capture_cadence_gate_restarts_its_grid_after_a_stall() {
            let mut gate = WindowsCaptureCadenceGate::new(30);
            assert!(gate.admit(0));
            // Half a second with no frames, then 60 Hz again: no burst.
            assert!(gate.admit(5_000_000));
            assert!(!gate.admit(5_166_667));
            assert!(gate.admit(5_333_333));
        }

        #[test]
        fn direct_recording_caps_only_the_cpu_preview_readback() {
            assert!(should_read_back_cpu_preview(
                false,
                true,
                Some(Duration::ZERO)
            ));
            assert!(should_read_back_cpu_preview(
                true,
                false,
                Some(Duration::ZERO)
            ));
            assert!(should_read_back_cpu_preview(true, true, None));
            assert!(!should_read_back_cpu_preview(
                true,
                true,
                Some(Duration::from_millis(99))
            ));
            assert!(should_read_back_cpu_preview(
                true,
                true,
                Some(Duration::from_millis(100))
            ));
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CStr;
    use std::ptr::NonNull;
    use std::slice;
    use std::sync::OnceLock;

    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, ProtocolObject};
    use objc2::{AnyThread, ClassType, DefinedClass, define_class, msg_send, sel};
    use objc2_core_foundation::{CFDictionary, CFNumber, CFType, CGRect};
    use objc2_core_graphics::{
        CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError,
        CGGetActiveDisplayList, CGPreflightScreenCaptureAccess,
    };
    use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetIOSurface, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelFormatType_32BGRA,
    };
    use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration,
        SCStreamDelegate, SCStreamFrameInfo, SCStreamFrameInfoContentRect,
        SCStreamFrameInfoContentScale, SCStreamFrameInfoScaleFactor, SCStreamFrameInfoStatus,
        SCStreamOutput, SCStreamOutputType, SCWindow,
    };

    use super::*;

    struct RetainedTransfer<T> {
        raw: Option<NonNull<T>>,
        release: unsafe fn(NonNull<T>),
    }

    impl<T> RetainedTransfer<T> {
        unsafe fn new(raw: NonNull<T>, release: unsafe fn(NonNull<T>)) -> Self {
            Self {
                raw: Some(raw),
                release,
            }
        }

        fn consume(mut self) -> NonNull<T> {
            self.raw
                .take()
                .expect("retained transfer must own a value until consumed")
        }
    }

    impl<T> Drop for RetainedTransfer<T> {
        fn drop(&mut self) {
            if let Some(raw) = self.raw.take() {
                unsafe { (self.release)(raw) };
            }
        }
    }

    struct ShareableContentTransfer(RetainedTransfer<SCShareableContent>);

    // SAFETY: the token never dereferences the ScreenCaptureKit object. It only
    // transfers one retained owner to the receiver or releases that owner when
    // the channel discards the value. This is the same cross-thread ownership
    // transfer performed by ScreenCaptureKit's asynchronous completion API,
    // now kept behind an RAII boundary instead of an unowned integer.
    unsafe impl Send for ShareableContentTransfer {}

    impl ShareableContentTransfer {
        fn new(content: Retained<SCShareableContent>) -> Self {
            let raw = NonNull::new(Retained::into_raw(content))
                .expect("a retained ScreenCaptureKit object must be non-null");
            Self(unsafe { RetainedTransfer::new(raw, release_shareable_content) })
        }

        fn consume(self) -> Option<Retained<SCShareableContent>> {
            let raw = self.0.consume();
            unsafe { Retained::from_raw(raw.as_ptr()) }
        }
    }

    unsafe fn release_shareable_content(raw: NonNull<SCShareableContent>) {
        drop(unsafe { Retained::from_raw(raw.as_ptr()) });
    }

    #[cfg(test)]
    mod retained_transfer_tests {
        use std::ptr::NonNull;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::RetainedTransfer;

        struct DropProbe {
            drops: Arc<AtomicUsize>,
        }

        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::SeqCst);
            }
        }

        unsafe fn release_probe(raw: NonNull<DropProbe>) {
            drop(unsafe { Box::from_raw(raw.as_ptr()) });
        }

        fn retained_probe(drops: &Arc<AtomicUsize>) -> RetainedTransfer<DropProbe> {
            let raw = NonNull::from(Box::leak(Box::new(DropProbe {
                drops: Arc::clone(drops),
            })));
            unsafe { RetainedTransfer::new(raw, release_probe) }
        }

        #[test]
        fn successful_receive_and_consume_transfers_the_retained_owner() {
            let drops = Arc::new(AtomicUsize::new(0));
            let (tx, rx) = std::sync::mpsc::channel();

            tx.send(retained_probe(&drops))
                .expect("receiver should accept the retained owner");
            let raw = rx
                .recv()
                .expect("receiver should receive the retained owner")
                .consume();

            assert_eq!(drops.load(Ordering::SeqCst), 0);
            drop(unsafe { Box::from_raw(raw.as_ptr()) });
            assert_eq!(drops.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn failed_send_after_receiver_drop_releases_the_retained_owner() {
            let drops = Arc::new(AtomicUsize::new(0));
            let (tx, rx) = std::sync::mpsc::channel();
            drop(rx);

            let error = tx
                .send(retained_probe(&drops))
                .expect_err("send should fail after the receiver is dropped");
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            drop(error);

            assert_eq!(drops.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn unread_receiver_drop_releases_the_enqueued_retained_owner() {
            let drops = Arc::new(AtomicUsize::new(0));
            let (tx, rx) = std::sync::mpsc::channel();

            tx.send(retained_probe(&drops))
                .expect("receiver should accept the retained owner");
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            drop(rx);

            assert_eq!(drops.load(Ordering::SeqCst), 1);
        }
    }

    /// Hide screen and the Notes gate through the real ScreenCaptureKit
    /// callback, fed samples made here: no screen is captured, no permission
    /// is needed and the window server is never asked.
    #[cfg(test)]
    mod made_up_capture_tests {
        use objc2_core_foundation::{CFMutableDictionary, CFRetained};
        use objc2_core_media::{
            CMClock, CMSampleTimingInfo, CMVideoFormatDescription,
            CMVideoFormatDescriptionCreateForImageBuffer, kCMTimeInvalid,
        };
        use objc2_core_video::{CVPixelBuffer, CVPixelBufferCreate, kCVPixelFormatType_32ARGB};

        use super::*;
        use crate::screen_privacy::ScreenPrivacyStore as _;

        const NOTES: u32 = 412;
        const DISPLAY: u32 = 1;
        const COMPLETE: i64 = 0;
        const IDLE: i64 = 1;

        /// A grey 64×36 picture ScreenCaptureKit would hand over now, with
        /// the frame status it would carry.
        fn sample(grey: u8, status: i64) -> CFRetained<CMSampleBuffer> {
            sample_in(kCVPixelFormatType_32BGRA, grey, status)
        }

        fn sample_in(pixel_format: u32, grey: u8, status: i64) -> CFRetained<CMSampleBuffer> {
            let mut buffer: *mut CVPixelBuffer = std::ptr::null_mut();
            let made = unsafe {
                CVPixelBufferCreate(None, 64, 36, pixel_format, None, NonNull::from(&mut buffer))
            };
            assert_eq!(made, 0);
            let buffer = unsafe { CFRetained::from_raw(NonNull::new(buffer).unwrap()) };
            unsafe {
                assert_eq!(
                    CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::empty()),
                    0
                );
                let bytes = CVPixelBufferGetBytesPerRow(&buffer) * 36;
                CVPixelBufferGetBaseAddress(&buffer)
                    .cast::<u8>()
                    .write_bytes(grey, bytes);
                CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::empty());
            }
            let mut format: *const CMVideoFormatDescription = std::ptr::null();
            assert_eq!(
                unsafe {
                    CMVideoFormatDescriptionCreateForImageBuffer(
                        None,
                        &buffer,
                        NonNull::from(&mut format),
                    )
                },
                0
            );
            let format = unsafe { CFRetained::from_raw(NonNull::new(format.cast_mut()).unwrap()) };
            let mut timing = CMSampleTimingInfo {
                duration: unsafe { kCMTimeInvalid },
                presentationTimeStamp: unsafe { CMClock::host_time_clock().time() },
                decodeTimeStamp: unsafe { kCMTimeInvalid },
            };
            let mut sample: *mut CMSampleBuffer = std::ptr::null_mut();
            let made = unsafe {
                CMSampleBuffer::create_for_image_buffer(
                    None,
                    &buffer,
                    true,
                    None,
                    std::ptr::null_mut(),
                    &format,
                    NonNull::from(&mut timing),
                    NonNull::from(&mut sample),
                )
            };
            assert_eq!(made, 0);
            let sample = unsafe { CFRetained::from_raw(NonNull::new(sample).unwrap()) };
            // SAFETY: CoreMedia makes one mutable dictionary per sample; the
            // key is a process-lifetime constant, toll-free with CFString.
            unsafe {
                let attachments = sample.sample_attachments_array(true).unwrap();
                let dictionaries =
                    attachments.cast_unchecked::<CFMutableDictionary<CFType, CFType>>();
                let key = &*(std::ptr::from_ref(SCStreamFrameInfoStatus).cast::<CFType>());
                let value = CFNumber::new_i64(status);
                dictionaries.get_unchecked(0).set(key, value.as_ref());
            }
            assert_eq!(sample_buffer_frame_status_raw(&sample), Some(status));
            sample
        }

        fn still_is_on_air(shared: &Arc<StdMutex<PreviewScreenShared>>) -> bool {
            let guard = shared.lock().unwrap();
            let latest = guard.frame_store.latest().expect("a picture is on air");
            Some(latest.storage_identity()) == guard.still_identity
        }

        #[derive(PartialEq)]
        enum Between {
            Nothing,
            /// Notes opens, and the frame of that change is dropped.
            NotesOpens,
            /// A frame in a pixel format the capture can't read.
            Unreadable,
        }

        /// Hide, something private on screen, then `between`; Show, and the
        /// screen stands still. Whether the hidden still is on air after that.
        fn show_on_a_screen_that_stands_still(between: Between) -> bool {
            let pause = || std::thread::sleep(Duration::from_millis(5));
            let gate = Arc::new(ScreenPrivacyGate::default());
            let windows = Arc::new(ProtectedWindows::default());
            let mut capture = PreviewScreenShared::with_privacy(Arc::clone(&gate));
            capture.protected = CaptureFilterGate::new(Arc::clone(&windows));
            capture.protected.starts(Some(DISPLAY), &[]);
            let shared = capture.into_shared();

            copy_sample_buffer(&sample(0x40, COMPLETE), &shared);
            assert!(!still_is_on_air(&shared));
            pause();
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            shared.cover_if_hidden();
            pause();
            // Something private, kept behind the still.
            copy_sample_buffer(&sample(0xff, COMPLETE), &shared);
            assert!(still_is_on_air(&shared));
            assert!(shared.lock().unwrap().held_live.is_some());
            if between == Between::NotesOpens {
                // Notes opens and the filter has just taken it: a frame from
                // now can still come from the old filter, so it is dropped.
                windows.declare(vec![NOTES]);
                let mut guard = shared.lock().unwrap();
                guard.protected.change_begins(Some(DISPLAY), &[NOTES]);
                guard
                    .protected
                    .change_done(Some(DISPLAY), &[NOTES], Instant::now());
                let before = guard.frames_captured;
                drop(guard);
                copy_sample_buffer(&sample(0x20, COMPLETE), &shared);
                assert_eq!(shared.lock().unwrap().frames_captured, before, "dropped");
            }
            if between == Between::Unreadable {
                let before = shared.lock().unwrap().dropped_frames;
                copy_sample_buffer(
                    &sample_in(kCVPixelFormatType_32ARGB, 0x20, COMPLETE),
                    &shared,
                );
                assert_eq!(shared.lock().unwrap().dropped_frames, before + 1);
            }
            pause();
            gate.show();
            shared.release_if_shown();
            pause();
            copy_sample_buffer(&sample(0x20, IDLE), &shared);
            let still = still_is_on_air(&shared);

            // The next change on the screen shows it again either way.
            std::thread::sleep(crate::protected_windows::FILTER_SETTLE + Duration::from_millis(20));
            copy_sample_buffer(&sample(0x60, COMPLETE), &shared);
            assert!(!still_is_on_air(&shared), "the screen never came back");
            still
        }

        #[test]
        fn a_show_after_notes_opened_while_hidden_keeps_the_still_on_a_still_screen() {
            // The control: nothing was dropped, so the kept picture is the
            // screen, and the idle callback puts it back.
            assert!(!show_on_a_screen_that_stands_still(Between::Nothing));
            // A frame was dropped: the kept picture is from the hidden time.
            for between in [Between::NotesOpens, Between::Unreadable] {
                assert!(
                    show_on_a_screen_that_stands_still(between),
                    "a picture of the hidden span is on air after the show"
                );
            }
        }
    }

    /// The capture on a macOS older than the one the tests run on.
    #[cfg(test)]
    mod older_macos_tests {
        use objc2::runtime::Bool;

        use super::*;

        // The setters `configure_stream` finds on macOS 13.0's
        // `SCStreamConfiguration`, read from that system's own
        // ScreenCaptureKit. Any other message to it fails, as it does there.
        define_class!(
            #[unsafe(super(NSObject))]
            #[thread_kind = AnyThread]
            struct Macos13Configuration;

            #[allow(non_snake_case)]
            impl Macos13Configuration {
                #[unsafe(method(setWidth:))]
                fn setWidth(&self, _width: usize) {}
                #[unsafe(method(setHeight:))]
                fn setHeight(&self, _height: usize) {}
                #[unsafe(method(setPixelFormat:))]
                fn setPixelFormat(&self, _format: u32) {}
                #[unsafe(method(setMinimumFrameInterval:))]
                fn setMinimumFrameInterval(&self, _interval: CMTime) {}
                #[unsafe(method(setQueueDepth:))]
                fn setQueueDepth(&self, _depth: isize) {}
                #[unsafe(method(setShowsCursor:))]
                fn setShowsCursor(&self, _shows: Bool) {}
                #[unsafe(method(setScalesToFit:))]
                fn setScalesToFit(&self, _scales: Bool) {}
                #[unsafe(method(setCapturesAudio:))]
                fn setCapturesAudio(&self, _captures: Bool) {}
            }
        );

        fn window_request() -> PreviewScreenCaptureRequest {
            PreviewScreenCaptureRequest {
                native_width: 1920,
                native_height: 1080,
                requested_width: 1280,
                requested_height: 720,
                requested_fps: 30,
                include_cursor: true,
                exclude_current_process_windows: false,
                queue_depth: 3,
                preserves_aspect_ratio: false,
                scales_to_fit: true,
            }
        }

        /// 0.39.12 and before called `setPreservesAspectRatio` (macOS 14) and
        /// `setCaptureMicrophone` (macOS 15) on every system.
        #[test]
        fn a_capture_is_configured_with_only_what_macos_13_has() {
            let older: Retained<Macos13Configuration> =
                unsafe { msg_send![Macos13Configuration::class(), new] };
            // SAFETY: both are plain NSObject subclasses, and only messages the
            // class above answers may reach it, which is what this checks.
            let older = unsafe { &*Retained::as_ptr(&older).cast::<SCStreamConfiguration>() };
            configure_stream(older, &window_request());
        }

        #[test]
        #[expect(clippy::disallowed_methods, reason = "each behind its version")]
        fn a_capture_still_gets_every_setting_this_macos_has() {
            let configuration = unsafe { SCStreamConfiguration::new() };
            configure_stream(&configuration, &window_request());
            unsafe {
                assert_eq!((configuration.width(), configuration.height()), (1280, 720));
                assert!(configuration.scalesToFit());
                if objc2::available!(macos = 14.0) {
                    assert!(!configuration.preservesAspectRatio());
                }
                if objc2::available!(macos = 15.0) {
                    assert!(!configuration.captureMicrophone());
                }
            }
        }

        #[test]
        fn a_frame_info_key_this_macos_lacks_is_no_key() {
            assert!(frame_info_key(c"SCStreamFrameInfoOfNoMacosAtAll").is_none());
            let known = frame_info_key(c"SCStreamFrameInfoStatus").expect("since macOS 12.3");
            assert_eq!(known.0, unsafe { SCStreamFrameInfoStatus });
        }

        #[test]
        fn one_process_is_listed_only_where_macos_can() {
            assert!(!lists_one_process(Macos13Configuration::class()));
            if objc2::available!(macos = 14.4) {
                assert!(lists_one_process(SCShareableContent::class()));
            }
        }
    }

    struct ScreenDelegateIvars {
        shared: Arc<StdMutex<PreviewScreenShared>>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = AnyThread]
        #[ivars = ScreenDelegateIvars]
        struct ScreenPreviewDelegate;

        unsafe impl NSObjectProtocol for ScreenPreviewDelegate {}

        #[allow(non_snake_case)]
        unsafe impl SCStreamOutput for ScreenPreviewDelegate {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            unsafe fn stream_didOutputSampleBuffer_ofType(
                &self,
                _stream: &SCStream,
                sample_buffer: &CMSampleBuffer,
                output_type: SCStreamOutputType,
            ) {
                if output_type != SCStreamOutputType::Screen {
                    return;
                }
                copy_sample_buffer(sample_buffer, &self.ivars().shared);
            }
        }

        #[allow(non_snake_case)]
        unsafe impl SCStreamDelegate for ScreenPreviewDelegate {
            #[unsafe(method(stream:didStopWithError:))]
            unsafe fn stream_didStopWithError(&self, _stream: &SCStream, error: &NSError) {
                let reason = ns_string_to_string(&error.localizedDescription())
                    .unwrap_or_else(|| "unknown error".to_string());
                let code = error.code();
                tracing::warn!(code, reason = %reason, "ScreenCaptureKit stopped the screen stream");
                let mut guard = self
                    .ivars()
                    .shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                // The metrics poll owns the verdict: restart the source, or
                // publish the failure.
                guard.stream_stop = Some(ScreenStreamStop { reason, code });
            }
        }
    );

    impl ScreenPreviewDelegate {
        fn new(shared: Arc<StdMutex<PreviewScreenShared>>) -> Retained<Self> {
            let delegate = Self::alloc().set_ivars(ScreenDelegateIvars { shared });
            unsafe { msg_send![super(delegate), init] }
        }
    }

    pub fn run_native_screen_preview(
        config: NativeScreenPreviewConfig,
        shared: Arc<StdMutex<PreviewScreenShared>>,
        stop_rx: std_mpsc::Receiver<NativeScreenCommand>,
        startup_tx: std_mpsc::Sender<NativeScreenStartup>,
    ) {
        autoreleasepool(|_| match start_stream(config, Arc::clone(&shared)) {
            Ok(mut session) => {
                let _ = startup_tx.send(NativeScreenStartup::Live {
                    native_width: session.native_width,
                    native_height: session.native_height,
                    requested_width: session.requested_width,
                    requested_height: session.requested_height,
                    width: session.width,
                    height: session.height,
                    selected_fps: session.selected_fps,
                    message: session.message.clone(),
                });
                // Plan 210 S3: the stream serves until it is stopped, changing
                // its target in place on request, and its size when its
                // display's resolution or scale changed (plan 213 F2). Each
                // change drains its own pool, or the content, filter and
                // configuration of every past target would live until the stop.
                // A Stop, or a dropped supervisor, ends the loop.
                // W117: once the window has kept its size until then, the
                // capture takes it.
                let mut window_settles_at: Option<Instant> = None;
                loop {
                    let command = match window_settles_at {
                        None => stop_rx
                            .recv()
                            .map_err(|_| std_mpsc::RecvTimeoutError::Disconnected),
                        Some(at) => {
                            stop_rx.recv_timeout(at.saturating_duration_since(Instant::now()))
                        }
                    };
                    match command {
                        Ok(NativeScreenCommand::Swap(request)) => {
                            let outcome =
                                autoreleasepool(|_| swap_stream(&mut session, &request, &shared));
                            // The wait was for the window before. The new one's
                            // first frame starts its own.
                            if outcome.is_ok() {
                                window_settles_at = None;
                            }
                            let _ = request.reply.send(outcome);
                        }
                        Ok(NativeScreenCommand::Resize(request)) => {
                            let outcome =
                                autoreleasepool(|_| resize_stream(&mut session, &request));
                            let _ = request.reply.send(outcome);
                        }
                        Ok(NativeScreenCommand::UpdateFilter(request)) => {
                            let outcome =
                                autoreleasepool(|_| update_filter(&mut session, &request));
                            let _ = request.reply.send(outcome);
                        }
                        Ok(NativeScreenCommand::RefreshFilter) => {
                            if let Err(reason) = autoreleasepool(|_| refresh_filter(&mut session)) {
                                tracing::warn!(
                                    "[videorc-capture-exclusion] the filter still lacks a protected window on this display; the last picture stays up: {reason}"
                                );
                            }
                        }
                        Ok(NativeScreenCommand::StillPicture { generation }) => {
                            autoreleasepool(|_| take_still_picture(&session, &shared, generation));
                        }
                        Ok(NativeScreenCommand::WindowSizeChanged) => {
                            window_settles_at = Some(Instant::now() + WINDOW_SIZE_SETTLE);
                        }
                        Err(std_mpsc::RecvTimeoutError::Timeout) => {
                            window_settles_at = None;
                            if let Err(reason) =
                                autoreleasepool(|_| follow_window_size(&mut session, &shared))
                            {
                                tracing::warn!(
                                    "[videorc-capture-sizing] the capture keeps its old size, and the resized window doesn't fill it: {reason}"
                                );
                            }
                        }
                        Ok(NativeScreenCommand::Stop)
                        | Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
                stop_stream(&session.stream);
                unsafe {
                    let _ = session.stream.removeStreamOutput_type_error(
                        ProtocolObject::from_ref(&*session.delegate),
                        SCStreamOutputType::Screen,
                    );
                }
            }
            Err(error) => {
                let _ = startup_tx.send(error);
            }
        });
    }

    struct ScreenSession {
        /// Plan 263 R3: where the filter's matched ids are kept.
        shared: Arc<StdMutex<PreviewScreenShared>>,
        stream: Retained<SCStream>,
        delegate: Retained<ScreenPreviewDelegate>,
        _filter: Retained<SCContentFilter>,
        _configuration: Retained<SCStreamConfiguration>,
        _queue: dispatch2::DispatchRetained<DispatchQueue>,
        _start_handler: RcBlock<dyn Fn(*mut NSError)>,
        native_width: u32,
        native_height: u32,
        requested_width: u32,
        requested_height: u32,
        width: u32,
        height: u32,
        selected_fps: f64,
        message: Option<String>,
        /// The target's rectangle in screen points, for swap attribution.
        screen_rect: Option<ScreenRect>,
        /// What the stream captures now, to build its filter again.
        config: NativeScreenPreviewConfig,
    }

    /// The display a capture of `config` shows, or `None` for one window.
    fn captured_display(config: &NativeScreenPreviewConfig) -> Option<u32> {
        config
            .display_id
            .filter(|_| matches!(config.source_kind, PreviewScreenSourceKind::Screen))
    }

    /// Where the window or display of `config` is at this moment, asked of the
    /// window server.
    fn target_place(config: &NativeScreenPreviewConfig) -> Option<ScreenRect> {
        match config.source_kind {
            PreviewScreenSourceKind::Screen => config
                .display_id
                .map(|display_id| screen_rect_of(&CGDisplayBounds(display_id))),
            PreviewScreenSourceKind::Window => config
                .window_id
                .and_then(crate::screen_capture::macos::window_place),
        }
    }

    /// The protected windows as the app last said, whatever list the request
    /// carried: it may be older.
    fn wanted_protected_ids(shared: &Arc<StdMutex<PreviewScreenShared>>) -> Vec<u32> {
        shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .protected
            .wanted_ids()
    }

    /// Asks the window server about the protected windows this capture's
    /// filter doesn't hold; no call at all while it holds every one.
    fn protected_windows_answer(shared: &Arc<StdMutex<PreviewScreenShared>>) -> Option<Answer> {
        let question = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .protected
            .question()?;
        let on_display = crate::screen_capture::macos::windows_on_displays(
            &question.windows,
            &question.displays,
        );
        Some(Answer {
            windows: question.windows,
            displays: question.displays,
            on_display,
        })
    }

    fn start_stream(
        mut config: NativeScreenPreviewConfig,
        shared: Arc<StdMutex<PreviewScreenShared>>,
    ) -> Result<ScreenSession, NativeScreenStartup> {
        if !CGPreflightScreenCaptureAccess() {
            return Err(NativeScreenStartup::PermissionNeeded(
                screen_capture_permission_message(),
            ));
        }

        config.protected_overlay_window_ids = wanted_protected_ids(&shared);
        let ended = capture_ended_flag(&shared);
        let content = load_shareable_content(&config.source_kind, &ended)?;
        let selected = select_content(&content, &config)?;
        let capture_request = select_preview_screen_capture_request(
            &config.source_kind,
            selected.source_width,
            selected.source_height,
            &config.video,
            config.include_cursor,
            config.exclude_current_process_windows,
        );
        // PT1 diagnostic (preview res/tearing plan): pins whether a soft source
        // was captured below its native pixel size (e.g. the window path
        // reporting points) before blaming the surface or present path.
        tracing::info!(
            "[videorc-capture-sizing] kind={:?} native={}x{} requested={}x{} session={}x{} scales_to_fit={}",
            config.source_kind,
            capture_request.native_width,
            capture_request.native_height,
            capture_request.requested_width,
            capture_request.requested_height,
            config.video.width,
            config.video.height,
            capture_request.scales_to_fit,
        );
        let stream_config = unsafe { SCStreamConfiguration::new() };
        configure_stream(&stream_config, &capture_request);
        let delegate = ScreenPreviewDelegate::new(Arc::clone(&shared));
        let delegate_protocol = ProtocolObject::from_ref(&*delegate);
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &selected.filter,
                &stream_config,
                Some(delegate_protocol),
            )
        };
        let queue = DispatchQueue::new("com.videorc.preview.screen", None);

        unsafe {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*delegate),
                    SCStreamOutputType::Screen,
                    Some(&queue),
                )
                .map_err(|error| {
                    NativeScreenStartup::Failed(format!(
                        "Could not attach ScreenCaptureKit output: {}",
                        ns_error_description(&error)
                    ))
                })?;
        }
        {
            // Before the stream starts: its first frame already asks.
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.matched_protected_window_ids = selected.matched_protected_window_ids.clone();
            guard
                .protected
                .starts(captured_display(&config), selected.filtered_ids());
        }
        // Screen Off came meanwhile: nothing of the screen is captured.
        if ended.load(Ordering::SeqCst) {
            return Err(capture_ended_early());
        }
        let start_handler = start_capture(&stream, &shared);

        let selected_fps = f64::from(capture_request.requested_fps);
        let message = Some(session_message(
            &config.source_kind,
            &capture_request,
            selected_fps,
        ));

        Ok(ScreenSession {
            shared: Arc::clone(&shared),
            stream,
            delegate,
            _filter: selected.filter,
            _configuration: stream_config,
            _queue: queue,
            _start_handler: start_handler,
            native_width: capture_request.native_width,
            native_height: capture_request.native_height,
            requested_width: capture_request.requested_width,
            requested_height: capture_request.requested_height,
            width: capture_request.requested_width,
            height: capture_request.requested_height,
            selected_fps,
            message,
            screen_rect: selected.screen_rect,
            config,
        })
    }

    struct SelectedContent {
        filter: Retained<SCContentFilter>,
        source_width: u32,
        source_height: u32,
        /// The target's rectangle in screen points (plan 210 S3).
        screen_rect: Option<ScreenRect>,
        /// Plan 263 R3: the protected ids the display filter matched;
        /// `None` for a window source (its filter is that one window).
        matched_protected_window_ids: Option<Vec<u32>>,
    }

    impl SelectedContent {
        fn filtered_ids(&self) -> &[u32] {
            self.matched_protected_window_ids
                .as_deref()
                .unwrap_or_default()
        }
    }

    /// Whether a protected window the filter doesn't hold is on the display
    /// the filter is for.
    fn lacks_a_window_in_sight(
        config: &NativeScreenPreviewConfig,
        selected: &SelectedContent,
    ) -> bool {
        let Some(display) = captured_display(config) else {
            return false;
        };
        let missing: Vec<u32> = config
            .protected_overlay_window_ids
            .iter()
            .copied()
            .filter(|id| !selected.filtered_ids().contains(id))
            .collect();
        !missing.is_empty()
            && crate::screen_capture::macos::windows_on_displays(&missing, &[display])
    }

    fn screen_rect_of(frame: &CGRect) -> ScreenRect {
        (
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        )
    }

    fn select_content(
        content: &SCShareableContent,
        config: &NativeScreenPreviewConfig,
    ) -> Result<SelectedContent, NativeScreenStartup> {
        match config.source_kind {
            PreviewScreenSourceKind::Screen => {
                let display_id = config.display_id.ok_or_else(|| {
                    NativeScreenStartup::SourceMissing(format!(
                        "Screen source is not a ScreenCaptureKit display: {}",
                        config.source_id
                    ))
                })?;
                let display = find_display(content, display_id).ok_or_else(|| {
                    NativeScreenStartup::SourceMissing(format!(
                        "ScreenCaptureKit display is missing: {}",
                        config.source_id
                    ))
                })?;
                let broad_excluded = if config.exclude_current_process_windows {
                    videorc_windows(content)
                } else {
                    NSArray::<SCWindow>::new()
                };
                let (excluded, matched) = protected_overlay_windows(
                    content,
                    &config.protected_overlay_window_ids,
                    broad_excluded,
                );
                if matched.len() < config.protected_overlay_window_ids.len() {
                    tracing::info!(
                        "[videorc-capture-exclusion] matched {:?} of {:?}: the rest are not in ScreenCaptureKit's on-screen window list",
                        matched,
                        config.protected_overlay_window_ids
                    );
                }
                let filter = unsafe {
                    SCContentFilter::initWithDisplay_excludingWindows(
                        SCContentFilter::alloc(),
                        &display,
                        &excluded,
                    )
                };
                let logical_width = positive_u32(unsafe { display.width() });
                let logical_height = positive_u32(unsafe { display.height() });
                let (source_width, source_height) =
                    display_capture_dimensions(display_id, logical_width, logical_height);
                let display_frame = unsafe { display.frame() };
                Ok(SelectedContent {
                    source_width,
                    source_height,
                    filter,
                    screen_rect: Some(screen_rect_of(&display_frame)),
                    matched_protected_window_ids: Some(matched),
                })
            }
            PreviewScreenSourceKind::Window => {
                let window_id = config.window_id.ok_or_else(|| {
                    NativeScreenStartup::SourceMissing(format!(
                        "Window source is not a ScreenCaptureKit window: {}",
                        config.source_id
                    ))
                })?;
                let window = find_window(content, window_id).ok_or_else(|| {
                    // Plan 219 S2: the on-screen list drops a window that is
                    // minimized, hidden or on another desktop; say which it
                    // is, so the streamer can act. The id stays in the log.
                    let presence = crate::screen_capture::window_presence(window_id);
                    tracing::warn!(
                        source_id = %config.source_id,
                        presence = ?presence,
                        "ScreenCaptureKit window is missing from the on-screen content"
                    );
                    NativeScreenStartup::SourceMissing(missing_window_message(&presence))
                })?;
                // F-013: a foreign-session window (the macOS login window)
                // ABORTS the process inside SkyLight when wrapped in an
                // SCContentFilter — reject it as source-missing instead, so a
                // stale persisted scene can never crash the backend on restore.
                let owning_app = unsafe { window.owningApplication() }
                    .map(|app| unsafe { app.applicationName() }.to_string());
                if crate::screen_capture::is_foreign_session_window_app(owning_app.as_deref()) {
                    return Err(NativeScreenStartup::SourceMissing(format!(
                        "ScreenCaptureKit window {} belongs to another login session and cannot be captured",
                        config.source_id
                    )));
                }
                let frame = unsafe { window.frame() };
                // F-021 (same class as F-013): wrapping a window whose frame
                // SkyLight cannot map to a live display ABORTS the process
                // inside SLSGetDisplaysWithRect (assert → SIGABRT) during
                // SCContentFilter init — seen as a crash loop when a window
                // sits on a disconnected display. Reject it as source-missing
                // BEFORE ScreenCaptureKit touches it.
                if !window_frame_is_capturable(&frame) {
                    return Err(NativeScreenStartup::SourceMissing(format!(
                        "ScreenCaptureKit window {} has no on-display frame (degenerate rect or a disconnected display) and cannot be captured",
                        config.source_id
                    )));
                }
                let filter = unsafe {
                    SCContentFilter::initWithDesktopIndependentWindow(
                        SCContentFilter::alloc(),
                        &window,
                    )
                };
                // SCWindow.frame is in display POINTS; sizing the capture from
                // it directly runs at half resolution on Retina. Convert to
                // real pixels via the containing display's point→pixel scale,
                // mirroring the display path's pixel_width intent (see
                // display_capture_dimensions).
                // W117: the size, the scale and the place its frames are known
                // by after a switch all come from where the window is now.
                let place = place_now(
                    crate::screen_capture::macos::window_place(window_id),
                    screen_rect_of(&frame),
                );
                let scale = window_backing_scale(content, place);
                Ok(SelectedContent {
                    source_width: points_to_pixels(place.2, scale),
                    source_height: points_to_pixels(place.3, scale),
                    filter,
                    screen_rect: Some(place),
                    matched_protected_window_ids: None,
                })
            }
        }
    }

    /// Plan 219 S2: the start refusal for a picked window that is not in
    /// the on-screen list, classified by where the window server says it is.
    fn missing_window_message(presence: &crate::screen_capture::WindowPresence) -> String {
        use crate::screen_capture::WindowPresence;
        match presence {
            WindowPresence::OffScreen { name } | WindowPresence::OnScreen { name } => {
                // OnScreen here is a race (listed by the window server, not
                // yet by ScreenCaptureKit): the same fix applies.
                WindowPresence::out_of_sight_start_message(name)
            }
            WindowPresence::Gone => WindowPresence::closed_message(),
        }
    }

    enum ShareableContentQuery {
        FullOnScreenContent,
        CurrentProcessContent,
    }

    fn capture_ended_early() -> NativeScreenStartup {
        NativeScreenStartup::Failed("The capture ended before it started.".to_string())
    }

    fn load_shareable_content(
        source_kind: &PreviewScreenSourceKind,
        ended: &AtomicBool,
    ) -> Result<Retained<SCShareableContent>, NativeScreenStartup> {
        let mut timed_out = false;
        for attempt in 1..=SCREEN_CAPTUREKIT_DISCOVERY_ATTEMPTS {
            match load_shareable_content_once(ShareableContentQuery::FullOnScreenContent, ended) {
                Ok(content) => return Ok(content),
                Err(NativeScreenStartup::Failed(message))
                    if message == SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT_MESSAGE =>
                {
                    timed_out = true;
                    if attempt < SCREEN_CAPTUREKIT_DISCOVERY_ATTEMPTS {
                        thread::sleep(Duration::from_millis(150));
                    }
                }
                Err(error) => return Err(error),
            }
        }

        if timed_out {
            if matches!(source_kind, PreviewScreenSourceKind::Screen)
                && let Ok(content) =
                    load_shareable_content_once(ShareableContentQuery::CurrentProcessContent, ended)
            {
                // Plan 263 R3 gap 4: this list holds only the backend's own
                // windows, never the app's, so no protected window (Notes,
                // the Stream Manager, the ring light) can be matched: the
                // status reports none matched and the app says so.
                tracing::warn!(
                    "[videorc-capture-exclusion] ScreenCaptureKit discovery timed out; the display capture runs on this process's content alone, so the app's protected windows are not in its filter"
                );
                return Ok(content);
            }
            return Err(NativeScreenStartup::Failed(format!(
                "{SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT_MESSAGE} Retried {SCREEN_CAPTUREKIT_DISCOVERY_ATTEMPTS} times."
            )));
        }

        Err(NativeScreenStartup::Failed(
            SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT_MESSAGE.to_string(),
        ))
    }

    fn load_shareable_content_once(
        query: ShareableContentQuery,
        ended: &AtomicBool,
    ) -> Result<Retained<SCShareableContent>, NativeScreenStartup> {
        load_shareable_content_once_within(query, SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT, ended)
    }

    /// Whether this macOS can list the content of one process (14.4+). It is
    /// a class method: `responds_to` would ask the class's instances.
    fn lists_one_process(shareable_content: &AnyClass) -> bool {
        shareable_content
            .class_method(sel!(
                getCurrentProcessShareableContentWithCompletionHandler:
            ))
            .is_some()
    }

    /// One discovery call, answered within `timeout` or reported as the
    /// discovery timeout. A swap in place (plan 210 S3) uses a short one:
    /// its fallback loads content on its own thread with the full budget.
    fn load_shareable_content_once_within(
        query: ShareableContentQuery,
        timeout: Duration,
        ended: &AtomicBool,
    ) -> Result<Retained<SCShareableContent>, NativeScreenStartup> {
        enum ShareableContentResult {
            Content(ShareableContentTransfer),
            Error(String),
        }

        // macOS 14.4+. Without it there is no second list to fall back to.
        if matches!(query, ShareableContentQuery::CurrentProcessContent)
            && !lists_one_process(SCShareableContent::class())
        {
            return Err(NativeScreenStartup::Failed(
                "This macOS lists no content for one process.".to_string(),
            ));
        }

        let (tx, rx) = std_mpsc::channel();
        let handler = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                let result = if !error.is_null() {
                    ShareableContentResult::Error(error_description(error))
                } else if content.is_null() {
                    ShareableContentResult::Error(
                        "ScreenCaptureKit returned no shareable content.".to_string(),
                    )
                } else if let Some(retained) = unsafe { Retained::retain(content) } {
                    ShareableContentResult::Content(ShareableContentTransfer::new(retained))
                } else {
                    ShareableContentResult::Error(
                        "ScreenCaptureKit shareable content could not be retained.".to_string(),
                    )
                };
                let _ = tx.send(result);
            },
        );

        unsafe {
            match query {
                ShareableContentQuery::FullOnScreenContent => {
                    SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                        true, true, &handler,
                    );
                }
                ShareableContentQuery::CurrentProcessContent => {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "only queried where `lists_one_process` says so"
                    )]
                    SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(
                        &handler,
                    );
                }
            }
        }

        match recv_unless_ended(&rx, timeout, ended) {
            Ok(ShareableContentResult::Content(content)) => {
                let content = content.consume().ok_or_else(|| {
                    NativeScreenStartup::Failed(
                        "ScreenCaptureKit shareable content pointer was invalid.".to_string(),
                    )
                })?;
                Ok(content)
            }
            Ok(ShareableContentResult::Error(error)) => {
                if is_permission_error(&error) {
                    Err(NativeScreenStartup::PermissionNeeded(error))
                } else {
                    Err(NativeScreenStartup::Failed(error))
                }
            }
            // Never tried again, unlike a list that is only late.
            Err(_) if ended.load(Ordering::SeqCst) => Err(capture_ended_early()),
            Err(_) => Err(NativeScreenStartup::Failed(
                SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT_MESSAGE.to_string(),
            )),
        }
    }

    fn configure_stream(
        stream_config: &SCStreamConfiguration,
        capture_request: &PreviewScreenCaptureRequest,
    ) {
        unsafe {
            stream_config.setWidth(capture_request.requested_width as usize);
            stream_config.setHeight(capture_request.requested_height as usize);
            stream_config.setPixelFormat(kCVPixelFormatType_32BGRA);
            stream_config
                .setMinimumFrameInterval(CMTime::new(1, capture_request.requested_fps as i32));
            stream_config.setQueueDepth(capture_request.queue_depth as isize);
            stream_config.setShowsCursor(capture_request.include_cursor);
            stream_config.setScalesToFit(capture_request.scales_to_fit);
            stream_config.setCapturesAudio(false);
            // macOS 14+. A setter this macOS lacks ends the whole backend.
            if stream_config.respondsToSelector(sel!(setPreservesAspectRatio:)) {
                #[expect(clippy::disallowed_methods, reason = "asked for just above")]
                stream_config.setPreservesAspectRatio(capture_request.preserves_aspect_ratio);
            }
            // `setCaptureMicrophone` (macOS 15+) is deliberately not called:
            // off is its default.
        }
    }

    fn start_capture(
        stream: &SCStream,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) -> RcBlock<dyn Fn(*mut NSError)> {
        let shared = Arc::clone(shared);
        let handler = RcBlock::new(move |error: *mut NSError| {
            if error.is_null() {
                return;
            }

            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.last_error = Some(format!(
                "ScreenCaptureKit stream failed to start: {}",
                error_description(error)
            ));
        });

        unsafe {
            stream.startCaptureWithCompletionHandler(Some(&handler));
        }
        handler
    }

    fn screen_capture_permission_message() -> String {
        let target = std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| "the Videorc capture helper".to_string());
        format!(
            "macOS Screen Recording permission is not granted for {target}. Grant Screen Recording permission to this capture helper, then quit and relaunch Videorc."
        )
    }

    fn stop_stream(stream: &SCStream) {
        let (tx, rx) = std_mpsc::channel();
        let handler = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe {
            stream.stopCaptureWithCompletionHandler(Some(&handler));
        }
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }

    fn session_message(
        source_kind: &PreviewScreenSourceKind,
        capture_request: &PreviewScreenCaptureRequest,
        selected_fps: f64,
    ) -> String {
        format!(
            "Native {} preview running at {}x{} from {}x{} source and {:.0} fps. Cursor {}, Videorc windows excluded {}.",
            match source_kind {
                PreviewScreenSourceKind::Screen => "screen",
                PreviewScreenSourceKind::Window => "window",
            },
            capture_request.requested_width,
            capture_request.requested_height,
            capture_request.native_width,
            capture_request.native_height,
            selected_fps,
            if capture_request.include_cursor {
                "visible"
            } else {
                "hidden"
            },
            if capture_request.exclude_current_process_windows {
                "yes"
            } else {
                "no"
            }
        )
    }

    /// Plan 210 S3: change the running stream's target in place. The content
    /// comes from the listing's one-second discovery cache when the renderer
    /// resolved the window just before (no second round trip), else from a
    /// bounded fresh load. Both updates are issued together and awaited
    /// under one deadline. The new generation is stamped only after both
    /// completed, so a frame of the new target is never stamped with the
    /// old generation; a frame of the old target delivered after that is
    /// the race the switch probe counts as a wrong-layout frame.
    fn swap_stream(
        session: &mut ScreenSession,
        request: &ScreenSwapRequest,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) -> Result<ScreenSwapOutcome, String> {
        let started_at = Instant::now();
        let ended = capture_ended_flag(shared);
        let config = NativeScreenPreviewConfig {
            source_id: request.source.source_id.clone(),
            source_kind: request.source.source_kind.clone(),
            display_id: request.source.display_id,
            window_id: request.source.window_id,
            ffmpeg_path: request.ffmpeg_path.clone(),
            video: request.video.clone(),
            include_cursor: request.include_cursor,
            exclude_current_process_windows: request.exclude_current_process_windows,
            protected_overlay_window_ids: wanted_protected_ids(shared),
            consent_cancel: Arc::new(AtomicBool::new(false)),
        };
        let (content, content_cached) =
            match crate::screen_capture::macos::recent_shareable_content() {
                Some(content) => (content, true),
                None => (
                    load_shareable_content_once_within(
                        ShareableContentQuery::FullOnScreenContent,
                        SCREEN_SWAP_UPDATE_TIMEOUT,
                        &ended,
                    )
                    .map_err(startup_failure_reason)?,
                    false,
                ),
            };
        let content_ms = started_at.elapsed().as_millis() as u64;
        let mut selected = select_content(&content, &config).map_err(startup_failure_reason)?;
        if content_cached && lacks_a_window_in_sight(&config, &selected) {
            // The cached list is from before Notes came up: a filter built
            // from it would hold the new screen's first frames.
            let content = load_shareable_content_once_within(
                ShareableContentQuery::FullOnScreenContent,
                SCREEN_SWAP_UPDATE_TIMEOUT,
                &ended,
            )
            .map_err(startup_failure_reason)?;
            selected = select_content(&content, &config).map_err(startup_failure_reason)?;
        }
        let capture_request = select_preview_screen_capture_request(
            &config.source_kind,
            selected.source_width,
            selected.source_height,
            &config.video,
            config.include_cursor,
            config.exclude_current_process_windows,
        );
        tracing::info!(
            "[videorc-capture-sizing] kind={:?} native={}x{} requested={}x{} session={}x{} scales_to_fit={} swap=true",
            config.source_kind,
            capture_request.native_width,
            capture_request.native_height,
            capture_request.requested_width,
            capture_request.requested_height,
            config.video.width,
            config.video.height,
            capture_request.scales_to_fit,
        );
        let stream_config = unsafe { SCStreamConfiguration::new() };
        configure_stream(&stream_config, &capture_request);
        let (filter_tx, filter_rx) = std_mpsc::channel::<Result<(), String>>();
        let filter_handler = RcBlock::new(move |error: *mut NSError| {
            let _ = filter_tx.send(if error.is_null() {
                Ok(())
            } else {
                Err(error_description(error))
            });
        });
        let (config_tx, config_rx) = std_mpsc::channel::<Result<(), String>>();
        let config_handler = RcBlock::new(move |error: *mut NSError| {
            let _ = config_tx.send(if error.is_null() {
                Ok(())
            } else {
                Err(error_description(error))
            });
        });
        // Where the previous target is now, not where it was when it was
        // switched to: it may have moved to the next one's place since.
        let previous_place = target_place(&session.config);
        // Armed even when the next target's place is unknown: until the
        // completion, a frame no rectangle proves to be the previous
        // target's is never published as its frame.
        {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .protected
                .change_begins(captured_display(&config), selected.filtered_ids());
            begin_swap(
                &mut guard,
                request.generation,
                selected.screen_rect,
                previous_place,
                session.screen_rect,
            );
        }
        let update_started_at = Instant::now();
        unsafe {
            session
                .stream
                .updateContentFilter_completionHandler(&selected.filter, Some(&filter_handler));
            session
                .stream
                .updateConfiguration_completionHandler(&stream_config, Some(&config_handler));
        }
        let deadline = update_started_at + SCREEN_SWAP_UPDATE_TIMEOUT;
        if let Err(reason) = await_stream_update(&filter_rx, deadline, "content filter", &ended)
            .and_then(|()| await_stream_update(&config_rx, deadline, "configuration", &ended))
        {
            disarm_capture_generation(
                &mut shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            return Err(reason);
        }
        let update_ms = update_started_at.elapsed().as_millis() as u64;
        let stamped_at = {
            let mut guard = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let stamped_at = confirm_capture_generation(&mut guard, request.generation);
            guard.protected.change_done(
                captured_display(&config),
                selected.filtered_ids(),
                stamped_at,
            );
            guard.matched_protected_window_ids = selected.matched_protected_window_ids.clone();
            stamped_at
        };
        // Asked after the stamp, so the question can't cost the next target its
        // first picture.
        let previous_place = target_place(&session.config);
        note_previous_target_place(
            &mut shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            previous_place,
        );
        session.screen_rect = selected.screen_rect;
        let selected_fps = f64::from(capture_request.requested_fps);
        let message = session_message(&config.source_kind, &capture_request, selected_fps);
        session.config = config;
        session._filter = selected.filter;
        session._configuration = stream_config;
        session.native_width = capture_request.native_width;
        session.native_height = capture_request.native_height;
        session.requested_width = capture_request.requested_width;
        session.requested_height = capture_request.requested_height;
        session.width = capture_request.requested_width;
        session.height = capture_request.requested_height;
        session.selected_fps = selected_fps;
        session.message = Some(message.clone());
        Ok(ScreenSwapOutcome {
            native_width: capture_request.native_width,
            native_height: capture_request.native_height,
            requested_width: capture_request.requested_width,
            requested_height: capture_request.requested_height,
            selected_fps,
            message: Some(message),
            content_cached,
            content_ms,
            update_ms,
            stamped_at,
        })
    }

    /// Plan 215 C2: a new exclusion set for the running stream, through
    /// `updateContentFilter` alone. The target, configuration, size,
    /// generation and frame store all stay, so frames of the same target
    /// keep flowing into the same store, now without the excluded windows.
    /// The shareable content is loaded fresh: the window to leave out (the
    /// Stream Manager, hidden a moment ago) may postdate the listing cache.
    fn update_filter(
        session: &mut ScreenSession,
        request: &ScreenFilterUpdateRequest,
    ) -> Result<u64, String> {
        let config = NativeScreenPreviewConfig {
            source_id: request.source.source_id.clone(),
            source_kind: request.source.source_kind.clone(),
            display_id: request.source.display_id,
            window_id: request.source.window_id,
            ffmpeg_path: request.ffmpeg_path.clone(),
            video: request.video.clone(),
            include_cursor: request.include_cursor,
            exclude_current_process_windows: request.exclude_current_process_windows,
            protected_overlay_window_ids: wanted_protected_ids(&session.shared),
            consent_cancel: Arc::new(AtomicBool::new(false)),
        };
        if config.protected_overlay_window_ids != request.protected_overlay_window_ids {
            tracing::info!(
                "[videorc-capture-exclusion] the app's list moved on from {:?} to {:?}: the filter takes the newer one",
                request.protected_overlay_window_ids,
                config.protected_overlay_window_ids
            );
        }
        apply_filter(session, config)
    }

    /// The same target's filter again, because a protected window came onto
    /// the display after the filter was built. Nothing to do when an update
    /// that was already queued took it.
    fn refresh_filter(session: &mut ScreenSession) -> Result<(), String> {
        let missing = session
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .protected
            .question()
            .is_some();
        if !missing {
            return Ok(());
        }
        let mut config = session.config.clone();
        config.protected_overlay_window_ids = wanted_protected_ids(&session.shared);
        let ids = config.protected_overlay_window_ids.clone();
        let update_ms = apply_filter(session, config)?;
        tracing::info!(
            "[videorc-capture-exclusion] built the filter again for {ids:?} update_ms={update_ms}"
        );
        Ok(())
    }

    fn apply_filter(
        session: &mut ScreenSession,
        config: NativeScreenPreviewConfig,
    ) -> Result<u64, String> {
        let started_at = Instant::now();
        let ended = capture_ended_flag(&session.shared);
        let content = load_shareable_content_once_within(
            ShareableContentQuery::FullOnScreenContent,
            SCREEN_EXCLUSION_UPDATE_TIMEOUT,
            &ended,
        )
        .map_err(startup_failure_reason)?;
        let selected = select_content(&content, &config).map_err(startup_failure_reason)?;
        let (filter_tx, filter_rx) = std_mpsc::channel::<Result<(), String>>();
        let filter_handler = RcBlock::new(move |error: *mut NSError| {
            let _ = filter_tx.send(if error.is_null() {
                Ok(())
            } else {
                Err(error_description(error))
            });
        });
        session
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .protected
            .change_begins(captured_display(&config), selected.filtered_ids());
        let update_started_at = Instant::now();
        unsafe {
            session
                .stream
                .updateContentFilter_completionHandler(&selected.filter, Some(&filter_handler));
        }
        await_stream_update(
            &filter_rx,
            update_started_at + SCREEN_SWAP_UPDATE_TIMEOUT,
            "content filter",
            &ended,
        )?;
        {
            let mut guard = session
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.protected.change_done(
                captured_display(&config),
                selected.filtered_ids(),
                Instant::now(),
            );
            guard.matched_protected_window_ids = selected.matched_protected_window_ids.clone();
        }
        session.config = config;
        session._filter = selected.filter;
        Ok(started_at.elapsed().as_millis() as u64)
    }

    /// Plan 213 F2: the display's resolution or scale changed under the
    /// running stream. The filter still names the display; only the output
    /// size follows, under the same generation, so frames keep flowing into
    /// the same store.
    fn resize_stream(
        session: &mut ScreenSession,
        request: &ScreenResizeRequest,
    ) -> Result<String, String> {
        let message = resize_capture(session, &request.capture_request)?;
        // A new scale moves the display's rectangle in points; a later swap
        // tells its frames apart by it.
        if let Some(display_id) = request.display_id {
            session.screen_rect = Some(screen_rect_of(&CGDisplayBounds(display_id)));
        }
        Ok(message)
    }

    /// W117: the running stream takes the size its window has now. Nothing to
    /// do for a display, for a window that is gone (its own checks say so), or
    /// when the capture already has that size.
    fn follow_window_size(
        session: &mut ScreenSession,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) -> Result<(), String> {
        let config = &session.config;
        if config.source_kind != PreviewScreenSourceKind::Window {
            return Ok(());
        }
        let Some(place) = target_place(config) else {
            return Ok(());
        };
        let Some(capture_request) = followed_window_capture_request(
            (place.2, place.3),
            backing_scale_at(place),
            (session.requested_width, session.requested_height),
            &config.video,
            config.include_cursor,
            config.exclude_current_process_windows,
        ) else {
            return Ok(());
        };
        let message = resize_capture(session, &capture_request)?;
        session.screen_rect = Some(place);
        tracing::info!(
            "[videorc-capture-sizing] kind={:?} native={}x{} requested={}x{} session={}x{} scales_to_fit={} followed=true",
            session.config.source_kind,
            capture_request.native_width,
            capture_request.native_height,
            capture_request.requested_width,
            capture_request.requested_height,
            session.config.video.width,
            session.config.video.height,
            capture_request.scales_to_fit,
        );
        shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .followed_size = Some(FollowedWindowSize {
            capture_request,
            message,
        });
        Ok(())
    }

    /// The running stream takes a new size, through `updateConfiguration`
    /// alone: the same target, filter, generation and frame store, so the last
    /// picture stays up until one at the new size arrives.
    fn resize_capture(
        session: &mut ScreenSession,
        capture_request: &PreviewScreenCaptureRequest,
    ) -> Result<String, String> {
        let stream_config = unsafe { SCStreamConfiguration::new() };
        configure_stream(&stream_config, capture_request);
        let (config_tx, config_rx) = std_mpsc::channel::<Result<(), String>>();
        let config_handler = RcBlock::new(move |error: *mut NSError| {
            let _ = config_tx.send(if error.is_null() {
                Ok(())
            } else {
                Err(error_description(error))
            });
        });
        let ended = capture_ended_flag(&session.shared);
        let update_started_at = Instant::now();
        unsafe {
            session
                .stream
                .updateConfiguration_completionHandler(&stream_config, Some(&config_handler));
        }
        await_stream_update(
            &config_rx,
            update_started_at + SCREEN_SWAP_UPDATE_TIMEOUT,
            "configuration",
            &ended,
        )?;
        let selected_fps = f64::from(capture_request.requested_fps);
        let message = session_message(&session.config.source_kind, capture_request, selected_fps);
        session._configuration = stream_config;
        session.native_width = capture_request.native_width;
        session.native_height = capture_request.native_height;
        session.requested_width = capture_request.requested_width;
        session.requested_height = capture_request.requested_height;
        session.width = capture_request.requested_width;
        session.height = capture_request.requested_height;
        session.selected_fps = selected_fps;
        session.message = Some(message.clone());
        Ok(message)
    }

    fn startup_failure_reason(startup: NativeScreenStartup) -> String {
        match startup {
            NativeScreenStartup::PermissionNeeded(message)
            | NativeScreenStartup::SourceMissing(message)
            | NativeScreenStartup::Failed(message) => message,
            NativeScreenStartup::AwaitingConsent
            | NativeScreenStartup::ConsentGranted
            | NativeScreenStartup::Live { .. } => "unexpected startup phase".to_string(),
        }
    }

    fn await_stream_update(
        rx: &std_mpsc::Receiver<Result<(), String>>,
        deadline: Instant,
        what: &str,
        ended: &AtomicBool,
    ) -> Result<(), String> {
        let left = deadline.saturating_duration_since(Instant::now());
        match recv_unless_ended(rx, left, ended) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(format!(
                "ScreenCaptureKit refused the {what} update: {error}"
            )),
            Err(_) if ended.load(Ordering::SeqCst) => {
                Err(format!("the capture ended during the {what} update"))
            }
            Err(_) => Err(format!(
                "ScreenCaptureKit did not complete the {what} update within {} ms",
                SCREEN_SWAP_UPDATE_TIMEOUT.as_millis()
            )),
        }
    }

    fn copy_sample_buffer(
        sample_buffer: &CMSampleBuffer,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
    ) {
        let callback_started_at = Instant::now();
        let frame_status = sample_buffer_frame_status(sample_buffer);
        let screen_rect = sample_buffer_screen_rect(sample_buffer);
        // Plan 210 D8: when ScreenCaptureKit took this frame (or found nothing
        // changed), so Hide screen's Show edge can tell a frame of the hidden
        // span from one of the screen shown again.
        let captured_at = sample_buffer_capture_instant(sample_buffer, callback_started_at);
        if !record_screen_capture_callback_status(shared, callback_started_at, frame_status) {
            // Keep the latest complete frame published. ScreenCaptureKit uses
            // idle and transition statuses for static content; clearing or
            // republishing them would turn a valid static frame into a false
            // source advance.
            if frame_status == ScreenCaptureFrameStatus::Idle {
                // Nothing changed since the last frame, at `captured_at`: a
                // show waiting on that proof publishes the held picture.
                confirm_screen_current_at(shared, captured_at);
                note_idle_capture(
                    &mut shared
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()),
                    captured_at,
                );
            }
            return;
        }
        publish_sample_buffer(sample_buffer, shared, captured_at, screen_rect, None);
    }

    /// Whether this macOS (14 and later) takes a picture beside a stream.
    pub(super) fn takes_still_pictures() -> bool {
        AnyClass::get(c"SCScreenshotManager").is_some()
    }

    fn wants_still_picture(shared: &Arc<StdMutex<PreviewScreenShared>>, generation: u64) -> bool {
        still_picture_wanted(
            &shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            generation,
        )
    }

    /// W162: one picture of the running target through the stream's own filter
    /// and configuration, so it can show nothing else, published like a frame
    /// of the stream (Hide screen's gate included). Dated when it was asked
    /// for: it was taken later, never earlier.
    fn take_still_picture(
        session: &ScreenSession,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        generation: u64,
    ) {
        let Some(manager) = AnyClass::get(c"SCScreenshotManager") else {
            return;
        };
        if !wants_still_picture(shared, generation) {
            return;
        }
        let asked_at = Instant::now();
        let shared = Arc::clone(shared);
        let handler = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
            if !error.is_null() {
                return;
            }
            // SAFETY: ScreenCaptureKit hands over a valid sample buffer for
            // this call, or null.
            if let Some(sample) = unsafe { sample.as_ref() } {
                // It calls from a queue of its own, which may have no pool.
                autoreleasepool(|_| {
                    publish_sample_buffer(sample, &shared, asked_at, None, Some(generation));
                });
            }
        });
        // SAFETY: the class exists, so macOS 14's selector does; the filter,
        // configuration and handler are of the types it takes, and it copies
        // the handler.
        unsafe {
            let _: () = msg_send![
                manager,
                captureSampleBufferWithFilter: &*session._filter,
                configuration: &*session._configuration,
                completionHandler: &*handler
            ];
        }
    }

    /// Publishes one picture. `still` is the swap a picture taken beside the
    /// stream was asked for ([`take_still_picture`]).
    fn publish_sample_buffer(
        sample_buffer: &CMSampleBuffer,
        shared: &Arc<StdMutex<PreviewScreenShared>>,
        captured_at: Instant,
        screen_rect: Option<ScreenRect>,
        still: Option<u64>,
    ) {
        // Asked before any copying, and again under the lock that publishes.
        if still.is_some_and(|generation| !wants_still_picture(shared, generation)) {
            return;
        }
        // A picture taken beside the stream says nothing about the stream's.
        let lose_frame = || {
            if still.is_none() {
                lose_screen_frame(shared);
            }
        };
        let Some(pixel_buffer) = (unsafe { sample_buffer.image_buffer() }) else {
            lose_frame();
            return;
        };

        let pixel_format = CVPixelBufferGetPixelFormatType(&pixel_buffer);
        if pixel_format != kCVPixelFormatType_32BGRA {
            lose_frame();
            return;
        }

        // Asked after the frame was taken, so a window that was on the display
        // then is still seen (`protected_windows`).
        let protected_answer = protected_windows_answer(shared);

        let width = CVPixelBufferGetWidth(&pixel_buffer) as u32;
        let height = CVPixelBufferGetHeight(&pixel_buffer) as u32;
        if width == 0 || height == 0 {
            lose_frame();
            return;
        }
        let report = sample_buffer_content_report(sample_buffer);
        let content =
            report.and_then(|(rect, scale)| ContentPlace::reported(rect, scale, (width, height)));

        let width_usize = width as usize;
        let height_usize = height as usize;
        let row_bytes = width_usize * 4;
        let frame_bytes = row_bytes * height_usize;

        // Zero-copy native preview and recording use retained CoreVideo storage directly.
        // Avoiding the extra 4K BGRA row copy keeps ScreenCaptureKit callbacks short under
        // recording load; `bytes` stays only as a diagnostic/fallback path.
        let source_zerocopy_enabled = crate::metal_compositor::source_zerocopy_enabled();
        let source_iosurface = if source_zerocopy_enabled {
            CVPixelBufferGetIOSurface(Some(&pixel_buffer))
                .map(crate::frame_store::RetainedIoSurface::new)
        } else {
            None
        };
        let source_pixel_buffer = if source_zerocopy_enabled {
            Some(crate::frame_store::RetainedPixelBuffer::new(
                pixel_buffer.clone(),
            ))
        } else {
            None
        };
        let skip_cpu_copy = should_skip_screen_capture_cpu_copy(
            source_iosurface.is_some() || source_pixel_buffer.is_some(),
        );
        let (bytes, pixel_buffer_lock_ms, row_copy_ms) = if skip_cpu_copy {
            (Vec::new(), 0.0, 0.0)
        } else {
            let lock_started_at = Instant::now();
            let lock_result = unsafe {
                CVPixelBufferLockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly)
            };
            let pixel_buffer_lock_ms = lock_started_at.elapsed().as_secs_f64() * 1000.0;
            if lock_result != 0 {
                lose_frame();
                return;
            }

            let bytes_per_row = CVPixelBufferGetBytesPerRow(&pixel_buffer);
            let base_address = CVPixelBufferGetBaseAddress(&pixel_buffer);
            if base_address.is_null() {
                unsafe {
                    CVPixelBufferUnlockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly)
                };
                lose_frame();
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
            let copy_started_at = Instant::now();
            unsafe {
                let source = base_address.cast::<u8>();
                for row in 0..height_usize {
                    let source_row = source.add(row * bytes_per_row);
                    let target_row = &mut bytes[row * row_bytes..(row + 1) * row_bytes];
                    target_row.copy_from_slice(slice::from_raw_parts(source_row, row_bytes));
                }
                CVPixelBufferUnlockBaseAddress(&pixel_buffer, CVPixelBufferLockFlags::ReadOnly);
            }
            (
                bytes,
                pixel_buffer_lock_ms,
                copy_started_at.elapsed().as_secs_f64() * 1000.0,
            )
        };

        let publish_started_at = Instant::now();
        let mut guard = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if still.is_some_and(|generation| !still_picture_wanted(&guard, generation)) {
            // The stream sent its own meanwhile, or another switch began.
            return;
        }
        // A frame that could show Notes, or another protected window, reaches
        // no store: the last picture stays up on every output.
        if let FrameVerdict::Hold { refresh } = admit_past_protected_windows(
            &mut guard,
            captured_at,
            Instant::now(),
            protected_answer.as_ref(),
        ) {
            let refresh = refresh.then(|| guard.thread_commands.upgrade()).flatten();
            drop(guard);
            if let Some(commands) = refresh {
                let _ = commands.send(NativeScreenCommand::RefreshFilter);
            }
            return;
        }
        // Plan 210 S3: frames carry their capture generation. While a swap
        // is in flight the frame's screen rectangle says which target it
        // came from; a straggler of the previous target after the next
        // one began is discarded, never published over its first frame.
        let Some(generation) = frame_capture_generation(&mut guard, screen_rect, captured_at)
        else {
            note_discarded_swap_frame(&mut guard);
            return;
        };
        guard.newest_frame_lost = false;
        // W117: before the Hide screen gate, so a window resized while hidden
        // fills its frame when it is shown again.
        let window = report.and_then(|(rect, scale)| {
            ReportedWindow::new(rect, sample_buffer_content_scale(sample_buffer)?, scale)
        });
        let window_changed = guard
            .window_size
            .changed(generation, window)
            .then(|| guard.thread_commands.upgrade())
            .flatten();
        let now = Instant::now();
        guard.frames_captured = guard.frames_captured.saturating_add(1);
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
        // Plan 210 S7: the Hide screen gate, decided under the store's lock at
        // the publish itself. A held frame keeps exactly what a live publish
        // would have published (handles, and bytes unless the copy is
        // skipped), so a show can publish it at once. D8: a frame taken
        // before the Show holds too, however late it is handed over.
        let mut show_waited = None;
        match admit_screen_frame_at(
            guard.privacy.view(),
            &mut guard.privacy_cursor,
            ScreenFrameTime::Captured(captured_at),
        ) {
            ScreenFrameAdmission::Publish => {
                guard.held_live = None;
                show_waited = guard.show_pending_since.take().map(|since| since.elapsed());
                guard.frame_store.publish_placed_with_source_handles(
                    sequence,
                    width,
                    height,
                    PreviewScreenPixelFormat::Bgra8,
                    now,
                    bytes,
                    source_iosurface,
                    source_pixel_buffer,
                    content,
                );
                guard.latest_frame_generation = generation;
            }
            ScreenFrameAdmission::Frost => {
                let still = hidden_still_bgra(width, height);
                publish_cpu_still(&mut guard, sequence, width, height, still, now, generation);
                hold_live_frame(
                    &mut guard,
                    HeldLiveFrame {
                        width,
                        height,
                        bytes,
                        generation,
                        source_iosurface,
                        source_pixel_buffer,
                        content,
                    },
                );
            }
            ScreenFrameAdmission::Hold => {
                note_hidden_still_current(&mut guard, captured_at);
                hold_live_frame(
                    &mut guard,
                    HeldLiveFrame {
                        width,
                        height,
                        bytes,
                        generation,
                        source_iosurface,
                        source_pixel_buffer,
                        content,
                    },
                );
            }
        }
        let publish_ms = publish_started_at.elapsed().as_secs_f64() * 1000.0;
        guard.capture_timings.record_valid_frame(
            pixel_buffer_lock_ms,
            row_copy_ms,
            publish_ms,
            frame_bytes as u64,
        );
        drop(guard);
        if let Some(commands) = window_changed {
            let _ = commands.send(NativeScreenCommand::WindowSizeChanged);
        }
        if let Some(waited) = show_waited {
            tracing::info!(
                "[hide-screen] show published a frame captured after the show, {} ms after it",
                waited.as_millis()
            );
        }
    }

    /// When ScreenCaptureKit took this sample: its PTS, on the CoreMedia host
    /// clock. Without a valid PTS the arrival time minus
    /// [`SCREEN_CAPTURE_TIME_UNKNOWN_MARGIN`] stands in, so an undated frame
    /// counts as older than it is (Hide screen's Show edge fails closed).
    fn sample_buffer_capture_instant(
        sample_buffer: &CMSampleBuffer,
        arrived_at: Instant,
    ) -> Instant {
        let pts = unsafe { sample_buffer.presentation_time_stamp() };
        crate::system_audio_capture::cm_time_to_host_nanos(
            pts.value,
            pts.timescale,
            pts.flags.contains(CMTimeFlags::Valid),
        )
        .and_then(crate::system_audio_capture::instant_for_host_nanos)
        .filter(|captured_at| *captured_at <= arrived_at + Duration::from_millis(5))
        .unwrap_or_else(|| {
            arrived_at
                .checked_sub(SCREEN_CAPTURE_TIME_UNKNOWN_MARGIN)
                .unwrap_or(arrived_at)
        })
    }

    fn sample_buffer_frame_status(sample_buffer: &CMSampleBuffer) -> ScreenCaptureFrameStatus {
        classify_screen_capture_frame_status(sample_buffer_frame_status_raw(sample_buffer))
    }

    fn sample_buffer_frame_status_raw(sample_buffer: &CMSampleBuffer) -> Option<i64> {
        // SAFETY: a process-lifetime constant; the extern static access is
        // contained here.
        let key = unsafe { SCStreamFrameInfoStatus };
        with_frame_info(sample_buffer, key, |value| {
            value.downcast_ref::<CFNumber>()?.as_i64()
        })
    }

    /// The screen rectangle this frame was captured from
    /// (`SCStreamFrameInfoScreenRect`), for plan 210 S3's swap attribution.
    /// `None` on macOS 13.0, which has no such key.
    fn sample_buffer_screen_rect(sample_buffer: &CMSampleBuffer) -> Option<ScreenRect> {
        static KEY: OnceLock<Option<FrameInfoKey>> = OnceLock::new();
        let key = KEY
            .get_or_init(|| frame_info_key(c"SCStreamFrameInfoScreenRect"))
            .as_ref()?
            .0;
        with_frame_info(sample_buffer, key, frame_info_rect)
    }

    struct FrameInfoKey(&'static SCStreamFrameInfo);

    // SAFETY: a framework's constant string: never changed and never freed.
    unsafe impl Send for FrameInfoKey {}
    unsafe impl Sync for FrameInfoKey {}

    /// One of ScreenCaptureKit's frame info keys, looked up at run time. Naming
    /// a key this macOS lacks (`SCStreamFrameInfoScreenRect` is macOS 13.1+)
    /// would link it, and the backend would not start at all there.
    fn frame_info_key(name: &CStr) -> Option<FrameInfoKey> {
        // SAFETY: a lookup in the loaded images by a NUL-terminated name.
        let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        // SAFETY: the symbol is a framework constant `NSString *`, which lives
        // as long as the process.
        let key = unsafe {
            symbol
                .cast::<*const SCStreamFrameInfo>()
                .as_ref()?
                .as_ref()?
        };
        Some(FrameInfoKey(key))
    }

    /// Where the screen or window sits in this frame: ScreenCaptureKit's
    /// `SCStreamFrameInfoContentRect`, in points of the frame, and
    /// `SCStreamFrameInfoScaleFactor`, its pixels per point.
    fn sample_buffer_content_report(sample_buffer: &CMSampleBuffer) -> Option<(ScreenRect, f64)> {
        // SAFETY: as in `sample_buffer_frame_status_raw`.
        let (rect, scale) = unsafe { (SCStreamFrameInfoContentRect, SCStreamFrameInfoScaleFactor) };
        Some((
            with_frame_info(sample_buffer, rect, frame_info_rect)?,
            with_frame_info(sample_buffer, scale, frame_info_number)?,
        ))
    }

    /// `SCStreamFrameInfoContentScale`: how much smaller than on the screen
    /// this frame shows it.
    fn sample_buffer_content_scale(sample_buffer: &CMSampleBuffer) -> Option<f64> {
        // SAFETY: as in `sample_buffer_frame_status_raw`.
        let key = unsafe { SCStreamFrameInfoContentScale };
        with_frame_info(sample_buffer, key, frame_info_number)
    }

    fn frame_info_number(value: &CFType) -> Option<f64> {
        value.downcast_ref::<CFNumber>()?.as_f64()
    }

    /// `read` on one value of the first per-sample attachment dictionary,
    /// where ScreenCaptureKit says what a frame is. This runs in the capture
    /// callback, so it is bounded and allocation-free: exactly one retained
    /// array element and one borrowed value, neither collection copied.
    fn with_frame_info<T>(
        sample_buffer: &CMSampleBuffer,
        key: &SCStreamFrameInfo,
        read: impl FnOnce(&CFType) -> Option<T>,
    ) -> Option<T> {
        let attachments = unsafe { sample_buffer.sample_attachments_array(false) }?;
        if attachments.is_empty() {
            return None;
        }
        // SAFETY: CoreMedia guarantees one CFDictionary per sample in this attachment array. The
        // array is retained and not mutated while the borrowed dictionary/value references live.
        let dictionaries = unsafe { attachments.cast_unchecked::<CFDictionary<CFType, CFType>>() };
        let dictionary = unsafe { dictionaries.get_unchecked(0) };
        // SAFETY: NSString is toll-free bridged with CFString, a CFType.
        let key = unsafe { &*(std::ptr::from_ref(key).cast::<CFType>()) };
        read(unsafe { dictionary.get_unchecked(key) }?)
    }

    /// A CGRect's dictionary representation: X, Y, Width and Height.
    fn frame_info_rect(value: &CFType) -> Option<ScreenRect> {
        // SAFETY: the documented value of ScreenCaptureKit's rectangle keys.
        let rect = unsafe {
            value
                .downcast_ref::<CFDictionary>()?
                .cast_unchecked::<CFType, CFType>()
        };
        let field = |name: &str| -> Option<f64> {
            let name = NSString::from_str(name);
            let name_key = unsafe { &*(std::ptr::from_ref::<NSString>(&name).cast::<CFType>()) };
            unsafe { rect.get_unchecked(name_key) }?
                .downcast_ref::<CFNumber>()?
                .as_f64()
        };
        Some((field("X")?, field("Y")?, field("Width")?, field("Height")?))
    }

    fn find_display(content: &SCShareableContent, display_id: u32) -> Option<Retained<SCDisplay>> {
        let displays = unsafe { content.displays() };
        for index in 0..displays.count() {
            let display = displays.objectAtIndex(index);
            if unsafe { display.displayID() } == display_id {
                return Some(display);
            }
        }
        None
    }

    fn find_window(content: &SCShareableContent, window_id: u32) -> Option<Retained<SCWindow>> {
        let windows = unsafe { content.windows() };
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            if unsafe { window.windowID() } == window_id {
                return Some(window);
            }
        }
        None
    }

    fn videorc_windows(content: &SCShareableContent) -> Retained<NSArray<SCWindow>> {
        let mut excluded = NSArray::<SCWindow>::new();
        let windows = unsafe { content.windows() };
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            if is_videorc_window(&window) {
                excluded = excluded.arrayByAddingObject(&window);
            }
        }
        excluded
    }

    /// The windows to leave out, and the protected ids among them: the ids
    /// ScreenCaptureKit listed, so the filter really holds them (plan 263
    /// R3 gap 3; an id it did not list is never reported as excluded).
    fn protected_overlay_windows(
        content: &SCShareableContent,
        protected_ids: &[u32],
        mut excluded: Retained<NSArray<SCWindow>>,
    ) -> (Retained<NSArray<SCWindow>>, Vec<u32>) {
        if protected_ids.is_empty() {
            return (excluded, Vec::new());
        }
        let windows = unsafe { content.windows() };
        let mut listed = Vec::new();
        for index in 0..windows.count() {
            let window = windows.objectAtIndex(index);
            let window_id = unsafe { window.windowID() };
            if should_exclude_protected_overlay_window(window_id, protected_ids) {
                excluded = excluded.arrayByAddingObject(&window);
                listed.push(window_id);
            }
        }
        (
            excluded,
            matched_protected_overlay_window_ids(listed, protected_ids),
        )
    }

    fn is_videorc_window(window: &SCWindow) -> bool {
        let current_pid = unsafe { libc::getpid() };
        let app = unsafe { window.owningApplication() };
        let app_name = app
            .as_ref()
            .and_then(|app| {
                let name = unsafe { app.applicationName() };
                ns_string_to_string(&name)
            })
            .unwrap_or_default()
            .to_lowercase();
        let process_id_matches = app
            .as_ref()
            .map(|app| unsafe { app.processID() } == current_pid)
            .unwrap_or(false);

        // Match by owning process or application name only. NEVER by window title:
        // title substrings silently removed unrelated apps from recordings (a browser
        // window became invisible because its active tab title contained "Videorc").
        process_id_matches || app_name.contains("videorc")
    }

    fn positive_u32(value: isize) -> u32 {
        value.max(1) as u32
    }

    // A window frame is capturable when it is a real rect (finite, ≥1pt) that
    // overlaps at least one CURRENT display — SkyLight asserts (aborts the
    // process) on rects it cannot map to a display, e.g. after that display
    // disconnects.
    pub(crate) fn window_frame_is_capturable(window_frame: &objc2_core_foundation::CGRect) -> bool {
        // SCK content can outlive a display disconnect or rearrangement.
        // Use fresh online IDs and bounds, never the snapshot's display list.
        let displays = crate::screen_capture::macos::online_display_ids();
        super::window_rect_is_capturable(
            (
                window_frame.origin.x,
                window_frame.origin.y,
                window_frame.size.width,
                window_frame.size.height,
            ),
            displays.into_iter().map(|id| {
                let frame = CGDisplayBounds(id);
                (
                    frame.origin.x,
                    frame.origin.y,
                    frame.size.width,
                    frame.size.height,
                )
            }),
        )
    }

    // Resolve the point→pixel scale of the display containing the window's
    // midpoint (SCWindow.frame and SCDisplay.frame share the global CG point
    // space). Falls back to the first display's scale, then 1.0 — a wrong 1.0
    // only reproduces the old too-soft behavior, never an upscaled capture,
    // because choose_preview_dimensions still clamps at the source size.
    fn window_backing_scale(content: &SCShareableContent, place: ScreenRect) -> f64 {
        let displays = unsafe { content.displays() };
        let displays = displays.iter().map(|display| unsafe {
            (display.displayID(), display.width() as f64, display.frame())
        });
        scale_of_display_under(place, displays)
    }

    /// [`window_backing_scale`] for a window at `place` now, without a list of
    /// shareable content.
    fn backing_scale_at(place: ScreenRect) -> f64 {
        let mut ids = [0; 16];
        let mut count = 0;
        // SAFETY: both pointers are valid, and `ids` holds the 16 it may write.
        let listed =
            unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        let count = if listed == CGError::Success {
            (count as usize).min(ids.len())
        } else {
            0
        };
        let displays = ids[..count].iter().map(|id| {
            let bounds = CGDisplayBounds(*id);
            (*id, bounds.size.width, bounds)
        });
        scale_of_display_under(place, displays)
    }

    /// The scale of the display (its id, width in points and rectangle) under
    /// the middle of `place`, or of the first one.
    fn scale_of_display_under(
        place: ScreenRect,
        displays: impl Iterator<Item = (CGDirectDisplayID, f64, CGRect)>,
    ) -> f64 {
        let mid_x = place.0 + place.2 / 2.0;
        let mid_y = place.1 + place.3 / 2.0;
        let mut first_display_scale: Option<f64> = None;
        for (display_id, logical_width, frame) in displays {
            let scale = display_point_scale(display_id, logical_width);
            if first_display_scale.is_none() {
                first_display_scale = scale;
            }
            let contains = rect_contains_point(
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
                mid_x,
                mid_y,
            );
            if contains && let Some(scale) = scale {
                return scale;
            }
        }
        first_display_scale.unwrap_or(1.0)
    }

    fn display_point_scale(display_id: CGDirectDisplayID, logical_width: f64) -> Option<f64> {
        if !(logical_width.is_finite() && logical_width >= 1.0) {
            return None;
        }
        let mode = CGDisplayCopyDisplayMode(display_id)?;
        let pixel_width = positive_usize_u32(CGDisplayMode::pixel_width(Some(&mode)))?;
        Some(clamp_backing_scale(f64::from(pixel_width) / logical_width))
    }

    fn display_capture_dimensions(
        display_id: CGDirectDisplayID,
        fallback_width: u32,
        fallback_height: u32,
    ) -> (u32, u32) {
        let Some(mode) = CGDisplayCopyDisplayMode(display_id) else {
            return (fallback_width, fallback_height);
        };
        let pixel_width = positive_usize_u32(CGDisplayMode::pixel_width(Some(&mode)));
        let pixel_height = positive_usize_u32(CGDisplayMode::pixel_height(Some(&mode)));
        match (pixel_width, pixel_height) {
            (Some(width), Some(height)) => (width, height),
            _ => (fallback_width, fallback_height),
        }
    }

    fn positive_usize_u32(value: usize) -> Option<u32> {
        if value == 0 {
            None
        } else {
            Some(u32::try_from(value).unwrap_or(u32::MAX))
        }
    }

    fn is_permission_error(error: &str) -> bool {
        let normalized = error.to_lowercase();
        normalized.contains("permission")
            || normalized.contains("denied")
            || normalized.contains("not authorized")
            || normalized.contains("tcc")
            || normalized.contains("declined")
    }

    fn error_description(error: *mut NSError) -> String {
        if error.is_null() {
            return "Unknown ScreenCaptureKit error.".to_string();
        }
        ns_error_description(unsafe { &*error })
    }

    fn ns_error_description(error: &NSError) -> String {
        let description = error.localizedDescription();
        ns_string_to_string(&description)
            .unwrap_or_else(|| "Unknown ScreenCaptureKit error.".to_string())
    }

    fn ns_string_to_string(value: &NSString) -> Option<String> {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{SourceSelection, VideoPreset};
    use crate::storage::Database;
    use tokio::sync::{broadcast, oneshot};

    #[test]
    fn stopped_screen_stream_restarts_unless_the_person_stopped_it_or_it_keeps_stopping() {
        let now = Instant::now();
        // The 2026-10-01 shape: replayd crashed under a live session.
        let crashed = ScreenStreamStop {
            reason: "The stream was stopped".to_string(),
            code: -3805,
        };
        let mut recent = VecDeque::new();
        for attempt in 0..SCREEN_STREAM_STOP_RESTART_LIMIT {
            assert_eq!(
                screen_stream_stop_disposition(
                    &crashed,
                    &mut recent,
                    now + Duration::from_secs(attempt as u64)
                ),
                ScreenStreamStopDisposition::Restart
            );
        }
        // It keeps stopping: report it instead of restarting for ever.
        let ScreenStreamStopDisposition::Fail(message) =
            screen_stream_stop_disposition(&crashed, &mut recent, now + Duration::from_secs(10))
        else {
            panic!("a stream that stops again and again must fail honestly");
        };
        assert!(message.contains("code -3805"));
        assert!(message.contains("stopped again"));
        // Old restarts age out of the window.
        assert_eq!(
            screen_stream_stop_disposition(
                &crashed,
                &mut recent,
                now + SCREEN_STREAM_STOP_RESTART_WINDOW + Duration::from_secs(5)
            ),
            ScreenStreamStopDisposition::Restart
        );

        // "Stop sharing" in the menu bar is a decision and never restarts.
        let user_stopped = ScreenStreamStop {
            reason: "The user stopped the stream".to_string(),
            code: SC_STREAM_ERROR_USER_STOPPED,
        };
        let mut untouched = VecDeque::new();
        let ScreenStreamStopDisposition::Fail(message) =
            screen_stream_stop_disposition(&user_stopped, &mut untouched, now)
        else {
            panic!("a user stop must not restart");
        };
        assert!(message.contains("macOS menu bar"));
        assert!(untouched.is_empty());
    }

    #[test]
    fn capture_drop_reason_screen_frame_status_classifies_complete_and_noncomplete_fixtures() {
        // (raw status, classification, publishes a picture, counts as a drop)
        let fixtures = [
            (Some(0), ScreenCaptureFrameStatus::Complete, true, false),
            (Some(1), ScreenCaptureFrameStatus::Idle, false, false),
            (Some(2), ScreenCaptureFrameStatus::Blank, false, false),
            (Some(3), ScreenCaptureFrameStatus::Suspended, false, false),
            (Some(4), ScreenCaptureFrameStatus::Started, false, false),
            (Some(5), ScreenCaptureFrameStatus::Stopped, false, false),
            (Some(99), ScreenCaptureFrameStatus::Unknown, false, true),
            (None, ScreenCaptureFrameStatus::Unknown, false, true),
        ];
        let mut counts = ScreenCaptureFrameStatusCounts::default();

        for (raw, expected, valid_current_image, dropped) in fixtures {
            let status = classify_screen_capture_frame_status(raw);
            assert_eq!(status, expected);
            assert_eq!(status.is_valid_current_image(), valid_current_image);
            assert_eq!(status.counts_as_dropped_frame(), dropped, "{status:?}");
            counts.record(status);
        }

        assert_eq!(counts.complete, 1);
        assert_eq!(counts.idle, 1);
        assert_eq!(counts.blank, 1);
        assert_eq!(counts.suspended, 1);
        assert_eq!(counts.started, 1);
        assert_eq!(counts.stopped, 1);
        assert_eq!(counts.unknown, 2);
        assert_eq!(counts.total(), 8);
    }

    #[test]
    fn capture_drop_reason_noncomplete_screen_callbacks_preserve_static_complete_frame() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let (expected_identity, expected_sequence) = {
            let mut guard = shared.lock().unwrap();
            guard.frames_captured = 1;
            let frame = guard.frame_store.publish(
                1,
                1,
                1,
                PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                vec![0; 4],
            );
            (frame.storage_identity(), frame.sequence)
        };

        for status in [
            ScreenCaptureFrameStatus::Idle,
            ScreenCaptureFrameStatus::Blank,
            ScreenCaptureFrameStatus::Suspended,
            ScreenCaptureFrameStatus::Started,
            ScreenCaptureFrameStatus::Stopped,
            ScreenCaptureFrameStatus::Unknown,
        ] {
            assert!(!record_screen_capture_callback_status(
                &shared,
                Instant::now(),
                status
            ));
        }

        let guard = shared.lock().unwrap();
        let latest = guard.frame_store.latest().expect("static complete frame");
        assert_eq!(latest.storage_identity(), expected_identity);
        assert_eq!(latest.sequence, expected_sequence);
        assert_eq!(guard.frames_captured, 1);
        assert_eq!(guard.capture_callback_count, 6);
        // Only the unknown status is a drop (#981); the rest say "nothing new".
        assert_eq!(guard.dropped_frames, 1);
        assert_eq!(guard.frame_statuses.idle, 1);
        assert_eq!(guard.frame_statuses.blank, 1);
        assert_eq!(guard.frame_statuses.suspended, 1);
        assert_eq!(guard.frame_statuses.started, 1);
        assert_eq!(guard.frame_statuses.stopped, 1);
        assert_eq!(guard.frame_statuses.unknown, 1);
        assert_eq!(guard.frame_statuses.complete, 0);
    }

    /// #981: a static screen is a stream of idle callbacks after one complete
    /// frame. They are not dropped frames; they stay visible in the per-status
    /// counts so Health can still say the screen is idle.
    #[test]
    fn capture_drop_reason_idle_screen_callbacks_are_not_dropped_frames() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        assert!(record_screen_capture_callback_status(
            &shared,
            Instant::now(),
            ScreenCaptureFrameStatus::Complete
        ));
        for _ in 0..300 {
            assert!(!record_screen_capture_callback_status(
                &shared,
                Instant::now(),
                ScreenCaptureFrameStatus::Idle
            ));
        }

        let guard = shared.lock().unwrap();
        assert_eq!(guard.capture_callback_count, 301);
        assert_eq!(guard.dropped_frames, 0);
        assert_eq!(guard.frame_statuses.complete, 1);
        assert_eq!(guard.frame_statuses.idle, 300);
        assert_eq!(guard.frame_statuses.diagnostic_stats().idle, 300);
    }

    #[test]
    fn direct_d3d11_consumer_lease_releases_exactly_once() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let consumers = |shared: &Arc<StdMutex<PreviewScreenShared>>| {
            shared.lock().unwrap().direct_d3d11_consumers
        };
        assert_eq!(consumers(&shared), 0);

        let lease = PreviewScreenDirectD3d11ConsumerLease::acquire(&shared);
        let stop_path_handle = Arc::clone(&lease);
        assert_eq!(consumers(&shared), 1);

        // The stop path releases without waiting for the writer thread.
        assert!(stop_path_handle.release());
        assert_eq!(consumers(&shared), 0);
        // A second explicit release is a no-op, not an underflow.
        assert!(!stop_path_handle.release());
        assert_eq!(consumers(&shared), 0);

        // The writer's handle dropping later (the safety net) changes nothing.
        drop(stop_path_handle);
        drop(lease);
        assert_eq!(consumers(&shared), 0);

        // Drop alone still releases when nobody called release explicitly.
        let orphan = PreviewScreenDirectD3d11ConsumerLease::acquire(&shared);
        assert_eq!(consumers(&shared), 1);
        drop(orphan);
        assert_eq!(consumers(&shared), 0);
    }

    #[test]
    fn backing_scale_clamps_to_shipping_range() {
        assert_eq!(clamp_backing_scale(1.0), 1.0);
        assert_eq!(clamp_backing_scale(2.0), 2.0);
        assert!((clamp_backing_scale(1.497) - 1.497).abs() < 1e-9);
        assert_eq!(clamp_backing_scale(0.5), 1.0);
        assert_eq!(clamp_backing_scale(8.0), 4.0);
        assert_eq!(clamp_backing_scale(f64::NAN), 1.0);
        assert_eq!(clamp_backing_scale(f64::INFINITY), 1.0);
    }

    #[test]
    fn window_points_convert_to_pixels_per_scale() {
        // The PT2 regression: a 1200x800-pt window on a 2x display must
        // request a 2400x1600-px capture, not 1200x800.
        assert_eq!(points_to_pixels(1200.0, 2.0), 2400);
        assert_eq!(points_to_pixels(800.0, 2.0), 1600);
        assert_eq!(points_to_pixels(1200.0, 1.0), 1200);
        // Fractional "looks like" modes round to whole pixels.
        assert_eq!(points_to_pixels(1000.0, 1.497), 1497);
        // Degenerate inputs stay harmless.
        assert_eq!(points_to_pixels(0.0, 2.0), 1);
        assert_eq!(points_to_pixels(-50.0, 2.0), 1);
    }

    #[test]
    fn window_pixel_capture_still_clamps_to_session_size() {
        // Doubling the source must not upscale the REQUEST past the session
        // output: the existing chooser stays the single clamp.
        let (width, height) = choose_preview_dimensions(2400, 1600, &test_video());
        let video = test_video();
        assert!(width <= video.width && height <= video.height);
        assert!(width >= 1 && height >= 1);
    }

    /// W117, from the log of 0.39.13 on a 2x display: sharing started with the
    /// title bar on top of a 960x624 window, so 960x656, and the window then
    /// went to 960x624 and to 640x392. Both were recorded into the first frame,
    /// at 95 and 90 % of their size, with 26 and 56 empty rows of 540 below.
    #[test]
    fn a_titled_window_resized_while_shared_fills_the_picture() {
        let video = VideoSettings {
            width: 1920,
            height: 1080,
            ..test_video()
        };
        // The frame's share the window covers, as ScreenCaptureKit fits it in.
        let covered = |window: (f64, f64), frame: (u32, u32)| {
            let (width, height) = (f64::from(frame.0), f64::from(frame.1));
            let fit = (width / (window.0 * 2.0))
                .min(height / (window.1 * 2.0))
                .min(1.0);
            (window.0 * 2.0 * fit / width, window.1 * 2.0 * fit / height)
        };
        let follow = |window: (f64, f64), running| {
            followed_window_capture_request(window, 2.0, running, &video, true, true)
        };
        let start = select_preview_screen_capture_request(
            &PreviewScreenSourceKind::Window,
            1920,
            1312,
            &video,
            true,
            true,
        );
        let mut running = (start.requested_width, start.requested_height);
        assert_eq!(running, (1580, 1080), "as the log says");
        assert_eq!(follow((960.0, 656.0), running), None, "nothing was resized");
        for (window, wanted) in [
            ((960.0, 624.0), (1662, 1080)),
            ((640.0, 392.0), (1280, 784)),
            // Larger than the picture, then tall and narrow.
            ((1720.0, 1300.0), (1429, 1080)),
            ((400.0, 1000.0), (432, 1080)),
        ] {
            let before = covered(window, running);
            assert!(before.0.min(before.1) < 0.97, "{window:?}: {before:?}");
            let request = follow(window, running).expect("a new size");
            assert_eq!(
                (request.requested_width, request.requested_height),
                wanted,
                "{window:?}"
            );
            assert_eq!(
                (request.native_width, request.native_height),
                ((window.0 * 2.0) as u32, (window.1 * 2.0) as u32)
            );
            assert!(request.scales_to_fit);
            assert_eq!(request.requested_fps, video.fps);
            running = wanted;
            let after = covered(window, running);
            assert!(after.0.min(after.1) > 0.998, "{window:?}: {after:?}");
            assert_eq!(follow(window, running), None, "{window:?} is taken");
        }
        // A window the window server gives no size.
        assert_eq!(follow((0.0, 0.0), running), None);
    }

    /// At 4K 60 the capture grows with its window, up to the output's size.
    #[test]
    fn a_window_that_grows_is_captured_as_large_as_the_output_takes() {
        let video = VideoSettings {
            width: 3840,
            height: 2160,
            fps: 60,
            ..test_video()
        };
        for (window, scale, wanted) in [
            ((1920.0, 1080.0), 2.0, (3840, 2160)),
            ((2560.0, 1440.0), 2.0, (3840, 2160)),
            // Moved to a 1x display.
            ((1920.0, 1080.0), 1.0, (1920, 1080)),
        ] {
            let request =
                followed_window_capture_request(window, scale, (1280, 784), &video, true, true)
                    .expect("a new size");
            assert_eq!(
                (request.requested_width, request.requested_height),
                wanted,
                "{window:?} at {scale}x"
            );
            assert_eq!(request.requested_fps, 60);
        }
    }

    /// A switch takes the window's place of this moment over the list's, as a
    /// whole: its frames are told apart by that place.
    #[test]
    fn a_switch_takes_the_window_where_it_is_now() {
        let listed = (100.0, 80.0, 960.0, 656.0);
        let resized = (100.0, 80.0, 640.0, 392.0);
        assert_eq!(place_now(Some(resized), listed), resized);
        assert_eq!(place_now(None, listed), listed);
        for (width, height) in [
            (0.0, 0.0),
            (0.5, 392.0),
            (640.0, 0.0),
            (f64::NAN, 392.0),
            (640.0, f64::INFINITY),
        ] {
            assert_eq!(
                place_now(Some((100.0, 80.0, width, height)), listed),
                listed,
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn the_status_says_the_size_a_window_was_followed_to_until_the_next_switch() {
        let capture_request = followed_window_capture_request(
            (640.0, 392.0),
            2.0,
            (1580, 1080),
            &test_video(),
            true,
            true,
        )
        .expect("a new size");
        let mut shared = PreviewScreenShared {
            followed_size: Some(FollowedWindowSize {
                capture_request,
                message: "followed".to_string(),
            }),
            ..Default::default()
        };
        let mut status = idle_status(None);
        let snapshot = |shared: PreviewScreenShared| {
            let shared = Arc::new(StdMutex::new(shared));
            screen_shared_snapshot(&shared)
        };
        begin_swap(&mut shared, 2, None, None, None);
        assert_eq!(shared.followed_size, None);
        shared.followed_size = Some(FollowedWindowSize {
            capture_request,
            message: "followed".to_string(),
        });
        apply_screen_snapshot_to_status(&mut status, &snapshot(shared), 30);
        assert_eq!(
            (status.native_width, status.native_height),
            (Some(1280), Some(784))
        );
        assert_eq!(
            (status.requested_width, status.requested_height),
            (
                Some(capture_request.requested_width),
                Some(capture_request.requested_height)
            )
        );
        assert_eq!(status.message.as_deref(), Some("followed"));
    }

    // F-021 regression: a window rect that maps to no live display must be
    // rejected before SCContentFilter init (SkyLight aborts the process on
    // such rects — seen as a backend crash loop after a display disconnect).
    #[test]
    fn window_rects_off_every_display_are_not_capturable() {
        let display = (0.0, 0.0, 1512.0, 982.0);
        // On-display window intersects.
        assert!(rects_intersect(
            display.0, display.1, display.2, display.3, 100.0, 100.0, 800.0, 600.0
        ));
        // A window parked on a disconnected display to the right: no overlap.
        assert!(!rects_intersect(
            display.0, display.1, display.2, display.3, 1600.0, 0.0, 800.0, 600.0
        ));
        // Straddling the edge still counts as capturable.
        assert!(rects_intersect(
            display.0, display.1, display.2, display.3, 1400.0, 100.0, 800.0, 600.0
        ));
        // Degenerate/negative sizes never intersect.
        assert!(!rects_intersect(
            display.0, display.1, display.2, display.3, 100.0, 100.0, 0.0, 0.0
        ));
        assert!(!rects_intersect(
            display.0, display.1, display.2, display.3, 100.0, 100.0, -50.0, -50.0
        ));
    }

    #[test]
    fn rect_containment_handles_negative_origin_displays() {
        // A second display arranged left of the primary has a negative origin
        // in the global CG space.
        assert!(rect_contains_point(
            -1920.0, 0.0, 1920.0, 1080.0, -960.0, 540.0
        ));
        assert!(!rect_contains_point(
            -1920.0, 0.0, 1920.0, 1080.0, 10.0, 540.0
        ));
        assert!(!rect_contains_point(0.0, 0.0, 1920.0, 1080.0, 1920.0, 0.0));
        assert!(!rect_contains_point(0.0, 0.0, -10.0, -10.0, 0.0, 0.0));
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

    fn test_video() -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Tutorial1080p30,
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 6000,
        }
    }

    // --- Plan 210 S7: Hide screen at the publish point ---

    const PRIVACY_W: u32 = 64;
    const PRIVACY_H: u32 = 36;

    /// Vertical stripes two pixels wide: a live picture the still never shows.
    fn privacy_stripes(phase: usize) -> Vec<u8> {
        let mut bytes = vec![0_u8; (PRIVACY_W * PRIVACY_H * 4) as usize];
        for (index, px) in bytes.chunks_exact_mut(4).enumerate() {
            let x = index % PRIVACY_W as usize;
            let value = if (x / 2 + phase).is_multiple_of(2) {
                255
            } else {
                0
            };
            px[..3].fill(value);
            px[3] = 255;
        }
        bytes
    }

    fn privacy_white() -> Vec<u8> {
        vec![0xff; (PRIVACY_W * PRIVACY_H * 4) as usize]
    }

    /// The hidden still at the frame's size, exactly: nothing of the live
    /// stripes, every pixel opaque.
    fn assert_hidden_still(bytes: &[u8]) {
        assert_eq!(bytes.len(), (PRIVACY_W * PRIVACY_H * 4) as usize);
        assert!(bytes.chunks_exact(4).all(|px| px[3] == 0xff));
        assert!(
            bytes == crate::screen_privacy::hidden_still_bgra(PRIVACY_W, PRIVACY_H).as_slice(),
            "not the hidden still"
        );
    }

    #[test]
    fn hidden_screen_publishes_one_frosted_still_then_holds_live_frames() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        let live = shared.frame_store.latest().unwrap();
        assert_eq!(live.bytes, privacy_stripes(0));

        // The hide RPC frosts the store at once: a static screen sends nothing.
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        let still = shared.frame_store.latest().unwrap();
        assert_ne!(still.storage_identity(), live.storage_identity());
        assert!(still.sequence > live.sequence);
        assert_hidden_still(&still.bytes);
        #[cfg(target_os = "macos")]
        assert!(
            still.source_iosurface.is_some(),
            "the still is IOSurface-backed for the Metal path"
        );
        assert!(!frost_cpu_store_now(&mut shared), "one still per hide");

        // Live frames while hidden are held, never published.
        for sequence in 2..5 {
            shared.frames_captured = sequence;
            publish_gated_bgra_frame(
                &mut shared,
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                privacy_white(),
                Instant::now(),
            );
            let latest = shared.frame_store.latest().unwrap();
            assert_eq!(latest.storage_identity(), still.storage_identity());
        }
        assert_eq!(shared.privacy_held_frames, 3);

        // Show publishes the held live frame at once; the next frame is live.
        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        assert_eq!(shared.frame_store.latest().unwrap().bytes, privacy_white());
        shared.frames_captured = 5;
        publish_gated_bgra_frame(
            &mut shared,
            5,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(1),
            Instant::now(),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(1)
        );

        // A second hide builds a new still from the latest live picture.
        gate.hide(
            crate::protocol::ScreenPrivacyReason::PasswordManager,
            "t2".into(),
        );
        assert!(frost_cpu_store_now(&mut shared));
        let second = shared.frame_store.latest().unwrap();
        assert_ne!(second.storage_identity(), still.storage_identity());
        assert_hidden_still(&second.bytes);
        shared.frames_captured = 6;
        publish_gated_bgra_frame(
            &mut shared,
            6,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().storage_identity(),
            second.storage_identity()
        );
    }

    #[test]
    fn a_capture_started_while_hidden_frosts_its_first_frame() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        // The hide found nothing to cover: nothing is published yet.
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        assert!(!frost_cpu_store_now(&mut shared));
        assert!(shared.frame_store.latest().is_none());
        // The swapped-in source's first frame is frosted, never live.
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        let still = shared.frame_store.latest().unwrap();
        assert_hidden_still(&still.bytes);
        shared.frames_captured = 2;
        publish_gated_bgra_frame(
            &mut shared,
            2,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().storage_identity(),
            still.storage_identity()
        );
        assert_eq!(shared.privacy_held_frames, 2);
        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        assert_eq!(shared.frame_store.latest().unwrap().bytes, privacy_white());
    }

    /// Plan 210 S3 under S7: a swap in place is a fresh capture for the
    /// gate. The next target's first frame frosts itself, carries the new
    /// generation (so the switch completes), and its live pixels wait for
    /// the show.
    #[test]
    fn a_swap_while_hidden_frosts_the_next_targets_first_frame() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.capture_generation = 1;
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        assert_eq!(shared.latest_frame_generation, 1);
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        assert_eq!(shared.latest_frame_generation, 1);

        begin_capture_generation(&mut shared, 2);
        shared.frames_captured = 3;
        publish_gated_bgra_frame(
            &mut shared,
            3,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        let still = shared.frame_store.latest().unwrap();
        assert_hidden_still(&still.bytes);
        assert_eq!(shared.latest_frame_generation, 2);
        assert_eq!(shared.held_live.as_ref().unwrap().generation, 2);
        // One still per hide: the next frame holds.
        shared.frames_captured = 4;
        publish_gated_bgra_frame(
            &mut shared,
            4,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(1),
            Instant::now(),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().storage_identity(),
            still.storage_identity()
        );
        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(1)
        );
        assert_eq!(shared.latest_frame_generation, 2);
    }

    /// The other order (plan 210 D5 under D8): the swap's completion has
    /// stamped the next generation, and the hide lands before the next
    /// target's first frame. Every leg draws only frames of the generation
    /// its scene adopted, so the still must carry the CURRENT generation:
    /// the program cuts to the frost (and the swap's first-frame wait
    /// completes on it) instead of holding the previous window's last live
    /// frame while the Studio says "Screen hidden". The previous window's
    /// live frame is held under its own generation; the next target's
    /// frames hold under theirs.
    #[test]
    fn a_hide_during_an_in_flight_swap_frosts_under_the_current_generation() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.capture_generation = 1;
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        begin_capture_generation(&mut shared, 2);
        assert_eq!(shared.latest_frame_generation, 1);

        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        let still = latest_frame_of_generation(&shared, 2)
            .expect("the still carries the current generation, so the switch cuts to it");
        assert_hidden_still(&still.bytes);
        assert_eq!(shared.latest_frame_generation, 2);
        assert!(latest_frame_of_generation(&shared, 1).is_none());
        assert_eq!(
            shared.held_live.as_ref().unwrap().generation,
            1,
            "the previous window's live frame keeps its own generation"
        );

        // The next target's first frame holds: one still per hide, nothing
        // restarts.
        shared.frames_captured = 3;
        publish_gated_bgra_frame(
            &mut shared,
            3,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().storage_identity(),
            still.storage_identity()
        );
        assert_eq!(shared.held_live.as_ref().unwrap().generation, 2);
        assert_eq!(shared.privacy_held_frames, 1);

        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        assert_eq!(shared.frame_store.latest().unwrap().bytes, privacy_white());
        assert_eq!(shared.latest_frame_generation, 2);
    }

    /// Where the capture said the picture sits belongs to that picture: the
    /// still has no such place, and the kept picture brings its own back.
    #[test]
    fn a_hidden_picture_comes_back_with_its_place() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        let place = ContentPlace::reported((0.0, 0.0, 1.0, 1.0), 1.0, (PRIVACY_W, PRIVACY_H));
        assert!(place.is_some());
        shared.frame_store.publish_placed_with_source_handles(
            1,
            PRIVACY_W,
            PRIVACY_H,
            PreviewScreenPixelFormat::Bgra8,
            Instant::now(),
            privacy_stripes(0),
            None,
            None,
            place,
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        assert_eq!(shared.frame_store.latest().unwrap().content(), None);
        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        let back = shared.frame_store.latest().unwrap();
        assert_eq!(back.bytes, privacy_stripes(0));
        assert_eq!(back.content(), place);
    }

    /// W141: the chosen monitor became the main display. The other
    /// monitor's picture may have been published a moment before Videorc
    /// noticed, and must not stand until the new capture's first picture.
    #[test]
    fn a_picture_from_just_before_a_display_change_does_not_stay() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        shared.lock().unwrap().capture_generation = 1;
        let source = PreviewScreenFrameSource {
            shared: Arc::clone(&shared),
            source_key: None,
            generation: 1,
        };
        let published_at = Instant::now();
        let publish = || {
            let mut guard = shared.lock().unwrap();
            guard.frames_captured += 1;
            let sequence = guard.frames_captured;
            publish_gated_bgra_frame(
                &mut guard,
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                privacy_stripes(0),
                published_at,
            );
            sequence
        };
        let noticed = |after: Duration| {
            source.withdraw_unproven_picture(published_at + after);
            std::mem::take(&mut shared.lock().unwrap().reopen_wanted)
        };
        let latest = || source.try_latest_frame_result().unwrap().unwrap();

        // Nothing changed on the screen for a while: the picture is from
        // before the change and stays.
        publish();
        assert!(!noticed(crate::windows_displays::STAND_STILL));
        assert_eq!(latest().bytes, privacy_stripes(0));

        // A new picture just before: whose it is, nobody knows.
        let sequence = publish();
        // On a still screen only a new capture brings a picture again.
        assert!(noticed(Duration::from_millis(40)));
        let withdrawn = latest();
        assert!(
            withdrawn.sequence > sequence,
            "readers take it as a new one"
        );
        assert_eq!((withdrawn.width, withdrawn.height), (PRIVACY_W, PRIVACY_H));
        assert!(
            withdrawn
                .bytes
                .chunks_exact(4)
                .all(|pixel| pixel == [0, 0, 0, 255])
        );

        // While the screen is hidden, the still is what is there.
        publish();
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(noticed(Duration::from_millis(40)));
        assert!(source.try_latest_still_frame_result().unwrap().is_some());
    }

    /// The Windows D3D11 session composes from this store while hidden. Its
    /// read answers only the still: never the live frame from before the
    /// hide edge (the gate closes before `screen.hide` covers the store),
    /// and nothing once the show released the live picture.
    #[test]
    fn a_hidden_consumer_reads_only_the_still_from_the_store() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        shared.lock().unwrap().capture_generation = 1;
        let source = PreviewScreenFrameSource {
            shared: Arc::clone(&shared),
            source_key: None,
            generation: 1,
        };
        {
            let mut guard = shared.lock().unwrap();
            guard.frames_captured = 1;
            publish_gated_bgra_frame(
                &mut guard,
                1,
                PRIVACY_W,
                PRIVACY_H,
                privacy_stripes(0),
                Instant::now(),
            );
        }
        assert!(source.try_latest_frame_result().unwrap().is_some());
        assert!(source.try_latest_still_frame_result().unwrap().is_none());

        // The gate closed; the store still holds the live frame.
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(
            source.try_latest_still_frame_result().unwrap().is_none(),
            "a live frame from before the hide edge is never the still"
        );
        assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
        let still = source
            .try_latest_still_frame_result()
            .unwrap()
            .expect("the still");
        assert_hidden_still(&still.bytes);
        assert_eq!(
            source
                .try_latest_frame_result()
                .unwrap()
                .unwrap()
                .storage_identity(),
            still.storage_identity()
        );

        gate.show();
        assert!(release_cpu_store_now(&mut shared.lock().unwrap()));
        assert!(source.try_latest_still_frame_result().unwrap().is_none());
        assert_eq!(
            source.try_latest_frame_result().unwrap().unwrap().bytes,
            privacy_stripes(0)
        );
    }

    /// Plan 278 F1's screen side: a reader of the picture gets the newest
    /// live frame, and nothing at all while the screen is hidden: not the
    /// live frame still in the store before `screen.hide` frosts it, not the
    /// still, and not the still left in the store after a Show.
    #[test]
    fn the_screen_reader_is_refused_while_hidden_and_never_gets_the_still() {
        use crate::screen_frames::Refused;
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        shared.lock().unwrap().capture_generation = 1;
        let source = PreviewScreenFrameSource {
            shared: Arc::clone(&shared),
            source_key: None,
            generation: 1,
        };
        assert_eq!(source.readable_frame().unwrap_err(), Refused::NoFrame);
        let publish = |sequence: u64, bytes: Vec<u8>| {
            let mut guard = shared.lock().unwrap();
            guard.frames_captured = sequence;
            publish_gated_bgra_frame(
                &mut guard,
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                bytes,
                Instant::now(),
            );
        };
        publish(1, privacy_stripes(0));
        let first = source.readable_frame().expect("the live frame");
        let reads = crate::screen_frames::cpu_reads();
        assert_eq!(
            first.bgra(PRIVACY_W).unwrap().bytes,
            privacy_stripes(0),
            "read at full size, as published"
        );
        assert!(
            crate::screen_frames::cpu_reads() > reads,
            "a CPU read is counted"
        );
        assert!(first.still_shown());

        // The gate closed; the live frame is still in the store.
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert_eq!(source.readable_frame().unwrap_err(), Refused::Hidden);
        assert!(
            !first.still_shown(),
            "a read that ends after a hide is dropped"
        );
        assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
        assert_eq!(source.readable_frame().unwrap_err(), Refused::Hidden);
        publish(2, privacy_white());
        assert_eq!(source.readable_frame().unwrap_err(), Refused::Hidden);

        // Shown again, the store still shows the still: nothing to read yet.
        gate.show();
        assert_eq!(source.readable_frame().unwrap_err(), Refused::NoFrame);
        assert!(
            !first.still_shown(),
            "a frame read before a hide stays stale after the show"
        );
        assert!(release_cpu_store_now(&mut shared.lock().unwrap()));
        let after = source.readable_frame().expect("the released live frame");
        assert_eq!(after.bgra(PRIVACY_W).unwrap().bytes, privacy_white());
        assert!(after.still_shown());

        // Another target's frame is not this source's.
        let next_source = PreviewScreenFrameSource {
            shared: Arc::clone(&shared),
            source_key: None,
            generation: 2,
        };
        assert_eq!(next_source.readable_frame().unwrap_err(), Refused::NoFrame);
    }

    /// Plan 278 F1's screen side, macOS zero-copy: a frame with no CPU bytes
    /// is read from its IOSurface, and from its pixel buffer when it has no
    /// surface, equal to the same picture read from bytes.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_zero_copy_screen_frame_reads_like_its_bytes() {
        use objc2_core_video::{
            CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetIOSurface,
            CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        };
        let (w, h) = (64_u32, 36_u32);
        let picture: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 4) as u8, (y * 7) as u8, ((x + y) * 3) as u8, 255]
            })
            .collect();
        let buffer =
            crate::metal_compositor::make_test_iosurface_bgra_pixel_buffer(w as usize, h as usize)
                .expect("a pixel buffer");
        unsafe {
            assert_eq!(
                CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags(0)),
                0
            );
            let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            let pitch = CVPixelBufferGetBytesPerRow(&buffer);
            for row in 0..h as usize {
                std::ptr::copy_nonoverlapping(
                    picture.as_ptr().add(row * w as usize * 4),
                    base.add(row * pitch),
                    w as usize * 4,
                );
            }
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags(0));
        }
        let surface = CVPixelBufferGetIOSurface(Some(&buffer))
            .map(crate::frame_store::RetainedIoSurface::new)
            .expect("an IOSurface-backed buffer");
        let gate = Arc::new(ScreenPrivacyGate::default());
        let expected = crate::screen_frames::downscale_bgra(&picture, w, h, w as usize * 4, 16)
            .unwrap()
            .bytes;
        let read = |surface: Option<crate::frame_store::RetainedIoSurface>| {
            let mut store = FrameStore::<PreviewScreenPixelFormat>::new(1);
            let frame = store.publish_with_source_handles(
                1,
                w,
                h,
                PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                Vec::new(),
                surface,
                Some(crate::frame_store::RetainedPixelBuffer::new(buffer.clone())),
            );
            let view = crate::screen_frames::ScreenFrameView::new(frame, 0, Arc::clone(&gate));
            assert!(!view.has_cpu_bytes());
            assert!(
                view.pixel_buffer().is_some(),
                "Vision gets the buffer as is"
            );
            view.bgra(16).expect("a zero-copy read").bytes
        };
        for (label, got) in [
            ("surface", read(Some(surface))),
            ("pixel buffer", read(None)),
        ] {
            assert_eq!(got.len(), expected.len(), "{label}");
            assert!(
                got.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1),
                "{label} read differs from the bytes"
            );
        }
    }

    /// A show between the swap and the next target's first frame publishes
    /// the previous target's held live frame under its own generation: the
    /// scene still naming it draws it; one naming the next target waits.
    #[test]
    fn a_show_before_the_next_targets_first_frame_keeps_its_generation() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.capture_generation = 1;
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        begin_capture_generation(&mut shared, 2);
        gate.show();
        assert!(release_cpu_store_now(&mut shared));
        assert_eq!(shared.frame_store.latest().unwrap().bytes, privacy_white());
        assert_eq!(shared.latest_frame_generation, 1);
        assert!(latest_frame_of_generation(&shared, 2).is_none());
        assert!(latest_frame_of_generation(&shared, 1).is_some());
    }

    /// Plan 263 R3 gap 3: the matched ids are the listed ones only, never
    /// the request: an id ScreenCaptureKit did not list is left out.
    #[test]
    fn matched_ids_exclude_an_id_absent_from_the_window_list() {
        let protected = normalized_protected_overlay_window_ids(vec![977, 412, 5]);
        assert_eq!(
            matched_protected_overlay_window_ids([3, 412, 88, 977, 412], &protected),
            vec![412, 977],
            "5 was requested but not listed"
        );
        assert!(matched_protected_overlay_window_ids([1, 2, 3], &protected).is_empty());
        assert!(matched_protected_overlay_window_ids([412], &[]).is_empty());
    }

    /// Plan 263 R3: the status carries what the filter holds now (set at
    /// start and at each in-place update in the shared state), and none for
    /// a capture that built no display filter.
    /// Neon review 2: a status built at a fresh start or a swap reads the
    /// filter's matched ids too, never an absent field.
    #[test]
    fn a_status_built_at_start_reads_the_matched_ids() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared {
            matched_protected_window_ids: Some(vec![977]),
            ..Default::default()
        }));
        assert_eq!(matched_protected_window_ids_of(&shared), Some(vec![977]));
        shared.lock().unwrap().matched_protected_window_ids = None;
        assert_eq!(matched_protected_window_ids_of(&shared), None);
    }

    #[test]
    fn the_status_carries_the_filters_matched_ids() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared {
            matched_protected_window_ids: Some(vec![412, 977]),
            ..Default::default()
        }));
        let mut status = idle_status(None);
        apply_screen_snapshot_to_status(&mut status, &screen_shared_snapshot(&shared), 30);
        assert_eq!(status.matched_protected_window_ids, Some(vec![412, 977]));
        // An in-place update that no longer finds the panel.
        shared.lock().unwrap().matched_protected_window_ids = Some(vec![412]);
        apply_screen_snapshot_to_status(&mut status, &screen_shared_snapshot(&shared), 30);
        assert_eq!(status.matched_protected_window_ids, Some(vec![412]));
        shared.lock().unwrap().matched_protected_window_ids = None;
        apply_screen_snapshot_to_status(&mut status, &screen_shared_snapshot(&shared), 30);
        assert_eq!(status.matched_protected_window_ids, None);
    }

    /// A display set from 1024x768 to 1280x800 mid-session (the Win11 VM
    /// check of #3182): the status's size follows the frames, so Sources
    /// says the new size. On macOS the native size stays the display's
    /// (the capture may be scaled below it); its resize path updates it.
    #[test]
    fn the_status_size_follows_a_display_that_changes_size() {
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let publish = |sequence: u64, width: u32, height: u32| {
            shared.lock().unwrap().frame_store.publish(
                sequence,
                width,
                height,
                PreviewScreenPixelFormat::Bgra8,
                Instant::now(),
                vec![0; (width * height * 4) as usize],
            );
        };
        let mut status = idle_status(None);
        status.native_width = Some(1024);
        status.native_height = Some(768);

        publish(1, 1024, 768);
        apply_screen_snapshot_to_status(&mut status, &screen_shared_snapshot(&shared), 30);
        assert_eq!((status.width, status.height), (Some(1024), Some(768)));
        assert_eq!(
            (status.native_width, status.native_height),
            (Some(1024), Some(768))
        );

        publish(2, 1280, 800);
        apply_screen_snapshot_to_status(&mut status, &screen_shared_snapshot(&shared), 30);
        assert_eq!((status.width, status.height), (Some(1280), Some(800)));
        let expected_native = if NATIVE_SIZE_IS_FRAME_SIZE {
            (Some(1280), Some(800))
        } else {
            (Some(1024), Some(768))
        };
        assert_eq!((status.native_width, status.native_height), expected_native);
    }

    /// Plan 210 S3: a frame's screen rectangle attributes it to a target
    /// while a swap is in flight, whichever side of the completion it lands.
    #[test]
    fn swap_attribution_stamps_frames_by_their_screen_rectangle() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let mut shared = PreviewScreenShared {
            capture_generation: 1,
            ..Default::default()
        };
        arm_capture_generation(
            &mut shared,
            SwapAttribution {
                next_generation: 2,
                next_rect: Some(beta),
                previous_generation: 1,
                previous_rect: Some(alpha),
                frames_left: 0,
            },
        );
        let attribution = |next: u64, next_rect, previous_rect| SwapAttribution {
            next_generation: next,
            next_rect: Some(next_rect),
            previous_generation: next - 1,
            previous_rect: Some(previous_rect),
            frames_left: 0,
        };
        // Before the completion: the previous target's frames keep 1 ...
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), Some(1));
        assert_eq!(shared.capture_generation, 1);
        // ... a frame without a rectangle may be either target's: it is
        // discarded until the completion decides ...
        assert_eq!(frame_capture_generation(&mut shared, None), None);
        assert_eq!(shared.capture_generation, 1);
        // ... and the next target's first frame begins its generation itself.
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(2));
        assert_eq!(shared.capture_generation, 2);
        assert!(shared.generation_began_early);
        // A straggler of the previous target is discarded, not published
        // over the next target's first frame.
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), None);
        // The completion then changes nothing.
        begin_capture_generation(&mut shared, 2);
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(2));
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), None);

        // The other order: the completion first, then a straggler of the
        // previous target, discarded; the next target's frames carry 3.
        let mut shared = PreviewScreenShared {
            capture_generation: 2,
            ..Default::default()
        };
        arm_capture_generation(&mut shared, attribution(3, alpha, beta));
        begin_capture_generation(&mut shared, 3);
        assert_eq!(shared.capture_generation, 3);
        assert!(!shared.generation_began_early);
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), None);
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), Some(3));
        // The attribution expires a few frames into the new generation.
        for _ in 0..SWAP_ATTRIBUTION_FRAMES {
            assert_eq!(frame_capture_generation(&mut shared, None), Some(3));
        }
        assert!(shared.swap_attribution.is_none());
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(3));

        // Two targets at the same place: the completion alone decides.
        let mut shared = PreviewScreenShared {
            capture_generation: 3,
            ..Default::default()
        };
        // Before it, a frame there may be the next target's: discarded.
        arm_capture_generation(&mut shared, attribution(4, alpha, alpha));
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), None);
        begin_capture_generation(&mut shared, 4);
        assert!(shared.swap_attribution.is_none());
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), Some(4));
        // A refused swap leaves no attribution behind.
        arm_capture_generation(&mut shared, attribution(5, beta, alpha));
        disarm_capture_generation(&mut shared);
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(4));
    }

    /// Release pass 2026-11-23 (smoke:smart-scenes rapid-keys, 1 run in 5):
    /// a scene switch swapped the capture to Beta's window in place while
    /// its camera started cold. ScreenCaptureKit handed over Beta's first
    /// frame before the update's completion, at Alpha's place (or with no
    /// rectangle to tell), and it carried Alpha's generation: the scene still
    /// on air took it as Alpha's frame and held it, so the recording showed
    /// Beta's window in Alpha's layout, frozen, until Beta's commit 0.9 s
    /// later. A frame no rectangle proves to be the previous target's never
    /// carries its generation while the swap is in flight.
    #[test]
    fn a_frame_the_swap_cannot_attribute_never_carries_the_previous_generation() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let in_flight = |previous_generation: u64, next_rect, previous_rect| {
            let mut shared = PreviewScreenShared {
                capture_generation: previous_generation,
                ..Default::default()
            };
            arm_capture_generation(
                &mut shared,
                SwapAttribution {
                    next_generation: previous_generation + 1,
                    next_rect,
                    previous_generation,
                    previous_rect,
                    frames_left: 0,
                },
            );
            shared
        };

        // Both windows at the same place: a frame there is ambiguous.
        let mut shared = in_flight(7, Some(alpha), Some(alpha));
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), None);
        assert_eq!(frame_capture_generation(&mut shared, None), None);
        assert_eq!(shared.capture_generation, 7);
        // The completion decides: every frame from then on is the next one's.
        begin_capture_generation(&mut shared, 8);
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), Some(8));

        // The next target's place unknown: only the previous target's own
        // place keeps its generation.
        let mut shared = in_flight(7, None, Some(alpha));
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), Some(7));
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), None);
        assert_eq!(frame_capture_generation(&mut shared, None), None);
        begin_capture_generation(&mut shared, 8);
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(8));
        // A straggler at the previous target's place is still discarded.
        assert_eq!(frame_capture_generation(&mut shared, Some(alpha)), None);

        // Neither place known: the completion alone decides.
        let mut shared = in_flight(7, None, None);
        assert_eq!(frame_capture_generation(&mut shared, Some(beta)), None);
        assert_eq!(frame_capture_generation(&mut shared, None), None);
        begin_capture_generation(&mut shared, 8);
        assert!(shared.swap_attribution.is_none());
        assert_eq!(frame_capture_generation(&mut shared, None), Some(8));

        // A refused swap gives every frame back to the previous target.
        let mut shared = in_flight(7, Some(beta), Some(alpha));
        disarm_capture_generation(&mut shared);
        assert_eq!(frame_capture_generation(&mut shared, None), Some(7));
    }

    /// A frame captured now, for the tests where the time doesn't matter.
    fn frame_capture_generation(
        shared: &mut PreviewScreenShared,
        screen_rect: Option<ScreenRect>,
    ) -> Option<u64> {
        super::frame_capture_generation(shared, screen_rect, Instant::now())
    }

    /// W162: a picture taken beside the stream is a switch's first one only
    /// while the stream says the window stands still, never over the stream's
    /// own picture and never for another switch.
    #[test]
    fn a_still_picture_needs_a_stream_that_runs_on_the_next_window() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let ms = Duration::from_millis;
        let mut shared = swap_in_flight(beta, alpha);
        let before = Instant::now();
        // Nothing is wanted before the stream took the window.
        note_idle_capture(&mut shared, before);
        assert!(!still_picture_wanted(&shared, 2));
        let confirmed_at = confirm_capture_generation(&mut shared, 2);
        // A stream that says nothing, or spoke of the window before, may be
        // stuck: the capture restarts.
        assert!(!still_picture_wanted(&shared, 2));
        note_idle_capture(&mut shared, before);
        assert!(!still_picture_wanted(&shared, 2));
        note_idle_capture(&mut shared, confirmed_at + ms(20));
        assert!(still_picture_wanted(&shared, 2));
        assert!(!still_picture_wanted(&shared, 1));
        // It counts as the next window's, with no place to tell it by.
        assert_eq!(
            super::frame_capture_generation(&mut shared, None, confirmed_at + ms(100)),
            Some(2)
        );
        assert_eq!(shared.picture_proof, PictureProof::Certain);
        // The stream's own picture came first.
        shared.latest_frame_generation = 2;
        assert!(!still_picture_wanted(&shared, 2));
        shared.latest_frame_generation = 1;
        assert!(still_picture_wanted(&shared, 2));
        // The next switch began: a late one is dropped before and after it.
        arm_capture_generation(
            &mut shared,
            SwapAttribution {
                next_generation: 3,
                next_rect: Some(alpha),
                previous_generation: 2,
                previous_rect: Some(beta),
                frames_left: 0,
            },
        );
        assert!(!still_picture_wanted(&shared, 2));
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        note_idle_capture(&mut shared, confirmed_at + ms(20));
        assert!(!still_picture_wanted(&shared, 2));
        assert!(still_picture_wanted(&shared, 3));
    }

    const STILL_A: &str = "window:screencapturekit:41";
    const STILL_B: &str = "window:screencapturekit:42";
    const STILL_C: &str = "window:screencapturekit:43";

    async fn pick_screen(state: &AppState, source_id: &str) -> PreviewScreenStartLease {
        let video = privacy_video();
        let key = SourceKey::screen(source_id);
        match begin_screen_start(
            state,
            test_screen_start_key(key.clone(), &video),
            starting_screen_status(&key, &video),
            None,
        )
        .await
        {
            PreviewScreenStartRegistration::Started { lease, .. } => lease,
            other => panic!("expected a started pick, got {other:?}"),
        }
    }

    fn privacy_video() -> VideoSettings {
        VideoSettings {
            width: PRIVACY_W,
            height: PRIVACY_H,
            ..test_video()
        }
    }

    /// W414: a live capture of a still window that the stream just switched to
    /// another still one: the stream says that one stands still, and sends no
    /// picture of it.
    async fn switched_between_still_windows(
        state: &AppState,
    ) -> (
        PreviewScreenStartLease,
        Arc<StdMutex<PreviewScreenShared>>,
        Instant,
    ) {
        test_install_live_screen_generation(state, STILL_A, 1, 1, &privacy_video()).await;
        let shared = {
            let slot = state.preview_screen.lock().await;
            Arc::clone(&slot.active.as_ref().unwrap().shared)
        };
        let lease = pick_screen(state, STILL_B).await;
        assert_eq!(lease.generation, 2);
        let confirmed_at = {
            let mut guard = shared.lock().unwrap();
            begin_swap(&mut guard, 2, None, None, None);
            let confirmed_at = confirm_capture_generation(&mut guard, 2);
            note_idle_capture(&mut guard, confirmed_at + Duration::from_millis(20));
            confirmed_at
        };
        (lease, shared, confirmed_at)
    }

    /// The next window's picture, as the stream or a still picture brings it.
    fn next_window_picture(shared: &StdMutex<PreviewScreenShared>) {
        let mut guard = shared.lock().unwrap();
        let now = Instant::now();
        if super::frame_capture_generation(&mut guard, None, now).is_some() {
            publish_gated_bgra_frame(&mut guard, 2, PRIVACY_W, PRIVACY_H, privacy_stripes(1), now);
        }
    }

    /// Waits for the switch's picture, does `meanwhile` once the still picture
    /// was asked for, and then lets that picture come.
    async fn switch_wait_with<F: std::future::Future<Output = ()>>(
        state: &AppState,
        meanwhile: impl FnOnce() -> F,
    ) -> SwapPictureWait {
        let (lease, shared, confirmed_at) = switched_between_still_windows(state).await;
        let (asked_tx, asked_rx) = oneshot::channel();
        let mut asked_tx = Some(asked_tx);
        // So late that the still picture is asked for at once.
        let stamped_at = confirmed_at - SCREEN_SWAP_STILL_PICTURE_AFTER;
        let wait = wait_for_swap_picture(state, &lease, None, &shared, stamped_at, true, || {
            asked_tx.take().expect("asked once").send(()).is_ok()
        });
        let other = async {
            asked_rx.await.expect("the still picture was asked for");
            meanwhile().await;
            next_window_picture(&shared);
        };
        tokio::join!(wait, other).0
    }

    #[tokio::test]
    async fn a_still_switch_takes_the_still_picture() {
        let state = test_state();
        let waited = switch_wait_with(&state, || async {}).await;
        let SwapPictureWait::Came {
            picture,
            still_asked,
        } = waited
        else {
            panic!("the next window's picture came in time");
        };
        assert!(still_asked);
        assert_eq!(picture.frame.bytes, privacy_stripes(1));
    }

    #[tokio::test]
    async fn screen_off_and_a_third_pick_drop_a_switch_under_way() {
        let state = test_state();
        let waited = switch_wait_with(&state, || async {
            let _ = begin_preview_screen_stop(&state).await;
        })
        .await;
        assert!(matches!(waited, SwapPictureWait::Superseded));
        assert!(preview_screen_frame_source(&state).await.is_none());

        let state = test_state();
        let waited = switch_wait_with(&state, || async {
            pick_screen(&state, STILL_C).await;
        })
        .await;
        assert!(matches!(waited, SwapPictureWait::Superseded));
    }

    /// Before the wait began, neither asks for a picture any more.
    #[tokio::test]
    async fn a_dropped_switch_asks_for_no_still_picture() {
        for off in [true, false] {
            let state = test_state();
            let (lease, shared, confirmed_at) = switched_between_still_windows(&state).await;
            if off {
                let _ = begin_preview_screen_stop(&state).await;
            } else {
                pick_screen(&state, STILL_C).await;
            }
            let stamped_at = confirmed_at - SCREEN_SWAP_STILL_PICTURE_AFTER;
            let waited =
                wait_for_swap_picture(&state, &lease, None, &shared, stamped_at, true, || {
                    panic!("asked for a picture nobody wants (off: {off})")
                })
                .await;
            assert!(matches!(waited, SwapPictureWait::Superseded));
        }
    }

    #[tokio::test]
    async fn hide_screen_during_a_switch_shows_only_the_cover() {
        let state = test_state();
        let waited = switch_wait_with(&state, || async {
            state
                .screen_privacy
                .hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            hold_screen_now(&state);
        })
        .await;
        let SwapPictureWait::Came { picture, .. } = waited else {
            panic!("the cover is the switch's picture");
        };
        assert_hidden_still(&picture.frame.bytes);
        // The next window's picture came meanwhile: held back, not on air.
        let slot = state.preview_screen.lock().await;
        let guard = slot.active.as_ref().unwrap().shared.lock().unwrap();
        assert_hidden_still(&latest_frame_of_generation(&guard, 2).unwrap().bytes);
    }

    /// W414: macOS may need its time to stop. No picture counts from Screen
    /// Off on, whatever the stream still sends.
    #[tokio::test]
    async fn screen_off_drops_every_later_picture() {
        let state = test_state();
        let (_, shared, _) = switched_between_still_windows(&state).await;
        {
            let mut guard = shared.lock().unwrap();
            assert!(still_picture_wanted(&guard, 2));
            assert_eq!(frame_capture_generation(&mut guard, None), Some(2));
        }
        // Another pick may still use the running stream.
        pick_screen(&state, STILL_C).await;
        assert!(!shared.lock().unwrap().ended.load(Ordering::SeqCst));
        let _ = begin_preview_screen_stop(&state).await;
        let mut guard = shared.lock().unwrap();
        assert_eq!(frame_capture_generation(&mut guard, None), None);
        assert!(!still_picture_wanted(&guard, 2));
    }

    /// W414: a start that still waits for macOS has no stream yet. Screen Off
    /// and another pick end it, so their turn comes without its time limit.
    #[tokio::test]
    async fn screen_off_and_another_pick_end_a_start_without_a_picture() {
        for off in [true, false] {
            let state = test_state();
            pick_screen(&state, STILL_A).await;
            let ended = Arc::new(AtomicBool::new(false));
            state.preview_screen.lock().await.capture_ended = Some(Arc::clone(&ended));
            if off {
                let _ = begin_preview_screen_stop(&state).await;
            } else {
                pick_screen(&state, STILL_B).await;
            }
            assert!(ended.load(Ordering::SeqCst), "off: {off}");
        }
    }

    #[test]
    fn the_capture_thread_gives_up_a_wait_once_its_capture_ended() {
        let (tx, rx) = std_mpsc::channel();
        let ended = Arc::new(AtomicBool::new(false));
        let long = Duration::from_secs(60);
        let short = Duration::from_millis(25);
        tx.send(7).unwrap();
        assert_eq!(recv_unless_ended(&rx, long, &ended), Ok(7));
        let started_at = Instant::now();
        assert!(recv_unless_ended(&rx, short, &ended).is_err());
        assert!(started_at.elapsed() >= short);

        let ender = {
            let ended = Arc::clone(&ended);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                ended.store(true, Ordering::SeqCst);
            })
        };
        let started_at = Instant::now();
        assert!(recv_unless_ended(&rx, long, &ended).is_err());
        assert!(started_at.elapsed() < long / 2);
        ender.join().unwrap();
        // An answer that came too late is no answer.
        tx.send(8).unwrap();
        assert!(recv_unless_ended(&rx, long, &ended).is_err());
    }

    /// A swap from a window at `previous` to one at `next`, before its
    /// completion.
    fn swap_in_flight(next: ScreenRect, previous: ScreenRect) -> PreviewScreenShared {
        let mut shared = PreviewScreenShared {
            capture_generation: 1,
            ..Default::default()
        };
        arm_capture_generation(
            &mut shared,
            SwapAttribution {
                next_generation: 2,
                next_rect: Some(next),
                previous_generation: 1,
                previous_rect: Some(previous),
                frames_left: 0,
            },
        );
        shared
    }

    /// Releases since 0.39.5, on a Mac: share window A, switch to B, then
    /// move B to exactly where A was. A window that stands still sends hardly
    /// any frames, so the attribution never counted down, took each frame of
    /// B there for a late one of A, and froze every output.
    #[test]
    fn a_window_that_lands_where_the_previous_one_was_is_never_held_back() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        // B's first frame came before the completion, after it, or not yet.
        for first in ["early", "after", "none"] {
            let mut shared = swap_in_flight(beta, alpha);
            if first == "early" {
                assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(2));
            }
            let confirmed_at = confirm_capture_generation(&mut shared, 2);
            if first == "after" {
                assert_eq!(frame_capture_generation(&mut shared, Some(beta)), Some(2));
            }
            // B stands still for a second, then lands on A's place.
            for ms in 1_000..1_040 {
                let captured_at = confirmed_at + Duration::from_millis(ms);
                assert_eq!(
                    super::frame_capture_generation(&mut shared, Some(alpha), captured_at),
                    Some(2),
                    "first frame {first}, {ms} ms after the switch"
                );
            }
        }
    }

    /// The protection the rule is there for: a frame of the previous window
    /// is known by when it was captured, however late it is handed over.
    #[test]
    fn a_late_frame_of_the_previous_window_is_still_discarded() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let at = super::frame_capture_generation;
        let mut shared = swap_in_flight(beta, alpha);
        let before = Instant::now();
        // No completion yet: B's own frame began it, so nothing has settled.
        assert_eq!(at(&mut shared, Some(beta), before), Some(2));
        let much_later = before + Duration::from_secs(60);
        assert_eq!(at(&mut shared, Some(alpha), much_later), None);

        let confirmed_at = confirm_capture_generation(&mut shared, 2);
        let settled_at = confirmed_at + FILTER_SETTLE;
        assert_eq!(at(&mut shared, Some(alpha), before), None);
        assert_eq!(at(&mut shared, Some(alpha), settled_at), None);
        // B is at A's place and on air. A's late frame stays out even now.
        let landed_at = settled_at + Duration::from_millis(1);
        assert_eq!(at(&mut shared, Some(alpha), landed_at), Some(2));
        assert_eq!(at(&mut shared, Some(alpha), before), None);
        assert_eq!(at(&mut shared, Some(alpha), settled_at), None);

        // The next switch starts over: the last one's completion says
        // nothing about it.
        arm_capture_generation(
            &mut shared,
            SwapAttribution {
                next_generation: 3,
                next_rect: Some(beta),
                previous_generation: 2,
                previous_rect: Some(alpha),
                frames_left: 0,
            },
        );
        assert_eq!(at(&mut shared, Some(alpha), much_later), Some(2));
        assert_eq!(at(&mut shared, Some(beta), much_later), Some(3));
        assert_eq!(at(&mut shared, Some(alpha), much_later), None);
    }

    /// Every way the window switched to can sit, move or go away and still be
    /// the window on air.
    #[test]
    fn a_switched_window_is_shown_wherever_it_goes() {
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let at = super::frame_capture_generation;
        let second = Duration::from_secs(1);

        // B is exactly where A is, and as large. Until the completion a frame
        // there may be either's; from then on it is B's, however long B stays.
        let mut shared = swap_in_flight(alpha, alpha);
        assert_eq!(at(&mut shared, Some(alpha), Instant::now()), None);
        let confirmed_at = confirm_capture_generation(&mut shared, 2);
        assert_eq!(at(&mut shared, Some(alpha), confirmed_at), Some(2));
        assert_eq!(at(&mut shared, Some(alpha), confirmed_at + second), Some(2));

        // B is moved or resized: at once anywhere else, A's corner or A's size
        // alone included, and at A's place and size once the swap settled.
        let mut shared = swap_in_flight(beta, alpha);
        let confirmed_at = confirm_capture_generation(&mut shared, 2);
        for elsewhere in [
            beta,
            (600.0, 10.0, 1280.0, 720.0),
            (200.0, 230.0, 900.0, 500.0),
            (40.0, 40.0, 900.0, 500.0),
            (41.0, 40.0, 1280.0, 720.0),
        ] {
            assert_eq!(
                at(&mut shared, Some(elsewhere), confirmed_at),
                Some(2),
                "{elsewhere:?}"
            );
        }
        assert!(shared.swap_attribution.is_some(), "the rule is still armed");
        assert_eq!(at(&mut shared, Some(alpha), confirmed_at + second), Some(2));

        // B is minimized for a minute: nothing comes. It returns at A's place.
        let mut shared = swap_in_flight(beta, alpha);
        let confirmed_at = confirm_capture_generation(&mut shared, 2);
        assert_eq!(at(&mut shared, Some(beta), confirmed_at), Some(2));
        assert_eq!(at(&mut shared, None, confirmed_at), Some(2));
        assert_eq!(
            at(&mut shared, Some(alpha), confirmed_at + 60 * second),
            Some(2)
        );

        // Back to A: B's late frame stays out, and A is shown at its own place
        // and when it is moved to B's.
        let switched_back_at = confirmed_at + 61 * second;
        arm_capture_generation(
            &mut shared,
            SwapAttribution {
                next_generation: 3,
                next_rect: Some(alpha),
                previous_generation: 2,
                previous_rect: Some(beta),
                frames_left: 0,
            },
        );
        assert_eq!(at(&mut shared, Some(beta), switched_back_at), Some(2));
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        assert_eq!(at(&mut shared, Some(beta), confirmed_at), None);
        assert_eq!(at(&mut shared, Some(alpha), confirmed_at), Some(3));
        assert_eq!(at(&mut shared, Some(beta), confirmed_at + second), Some(3));
    }

    /// Share A, switch to B, move B, then switch to a window that sits where B
    /// is now (or back to A, with B on A's place). B's picture at that place
    /// began the next window's generation and was shown as its first.
    #[test]
    fn a_previous_window_that_moved_never_passes_for_the_next_one() {
        let at = super::frame_capture_generation;
        let switched_to_at = (200.0, 230.0, 1280.0, 720.0);
        let elsewhere = Some(switched_to_at);
        let gamma = (40.0, 40.0, 1280.0, 720.0);
        let on_b = || PreviewScreenShared {
            capture_generation: 2,
            ..Default::default()
        };

        // B moved there before the switch: only the completion tells.
        let mut shared = on_b();
        begin_swap(
            &mut shared,
            3,
            Some(gamma),
            Some(gamma),
            Some(switched_to_at),
        );
        assert_eq!(at(&mut shared, Some(gamma), Instant::now()), None);
        assert_eq!(shared.capture_generation, 2);
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        note_previous_target_place(&mut shared, Some(gamma));

        // The picture that comes now may be either's. If it is the last one,
        // the capture starts afresh, once.
        assert_eq!(at(&mut shared, Some(gamma), confirmed_at), Some(3));
        let due_at = confirmed_at + SWAP_PROOF_TIMEOUT;
        assert!(!take_unproven_picture(
            &mut shared,
            due_at - Duration::from_millis(1)
        ));
        assert!(take_unproven_picture(&mut shared, due_at));
        assert!(!take_unproven_picture(&mut shared, due_at));

        // One captured after the completion is the next window's, and a still
        // window sends no other: no restart.
        let mut shared = on_b();
        begin_swap(&mut shared, 3, Some(gamma), Some(gamma), elsewhere);
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        note_previous_target_place(&mut shared, Some(gamma));
        let first = confirmed_at + Duration::from_millis(1);
        assert_eq!(at(&mut shared, Some(gamma), first), Some(3));
        let due_at = confirmed_at + SWAP_PROOF_TIMEOUT;
        assert!(!take_unproven_picture(&mut shared, due_at));
        // Also when that picture was quicker than the look at B's place.
        note_previous_target_place(&mut shared, Some(gamma));
        assert!(!take_unproven_picture(&mut shared, due_at));

        // B moves there during the switch, and its picture begins the next
        // generation early. Its place after the switch gives it away.
        let mut shared = on_b();
        begin_swap(&mut shared, 3, Some(gamma), elsewhere, elsewhere);
        assert_eq!(at(&mut shared, Some(gamma), Instant::now()), Some(3));
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        note_previous_target_place(&mut shared, Some(gamma));
        let due_at = confirmed_at + SWAP_PROOF_TIMEOUT;
        assert!(take_unproven_picture(&mut shared, due_at));

        // The same with so many pictures of B that the rule ran out before the
        // completion.
        let mut shared = on_b();
        begin_swap(&mut shared, 3, Some(gamma), elsewhere, elsewhere);
        for _ in 0..=SWAP_ATTRIBUTION_FRAMES {
            assert_eq!(at(&mut shared, Some(gamma), Instant::now()), Some(3));
        }
        assert!(shared.swap_attribution.is_none());
        let confirmed_at = confirm_capture_generation(&mut shared, 3);
        note_previous_target_place(&mut shared, Some(gamma));
        let due_at = confirmed_at + SWAP_PROOF_TIMEOUT;
        assert!(take_unproven_picture(&mut shared, due_at));

        // The next window sends nothing at all (minimized). Without a picture
        // the switch gives up by itself, but Hide screen's still can stand in
        // for one.
        for place in [gamma, switched_to_at] {
            let mut shared = on_b();
            begin_swap(&mut shared, 3, Some(gamma), Some(place), elsewhere);
            let confirmed_at = confirm_capture_generation(&mut shared, 3);
            note_previous_target_place(&mut shared, Some(place));
            let due_at = confirmed_at + SWAP_PROOF_TIMEOUT;
            assert!(take_unproven_picture(&mut shared, due_at), "{place:?}");
        }

        // B's place can't be asked any more (it closed): where it was serves.
        let mut shared = on_b();
        begin_swap(&mut shared, 3, Some(gamma), None, elsewhere);
        assert_eq!(at(&mut shared, elsewhere, Instant::now()), Some(2));
    }

    /// Starting the capture again is for a doubtful picture only.
    #[test]
    fn a_picture_known_to_be_the_next_windows_never_restarts_the_capture() {
        let at = super::frame_capture_generation;
        let alpha = (40.0, 40.0, 1280.0, 720.0);
        let beta = (200.0, 230.0, 1280.0, 720.0);
        let much_later = Instant::now() + Duration::from_secs(60);

        // A capture that never changed its target.
        let mut shared = PreviewScreenShared::default();
        assert!(at(&mut shared, Some(alpha), Instant::now()).is_some());
        assert!(!take_unproven_picture(&mut shared, much_later));

        // Two windows at different places, one picture each, then stillness:
        // before the completion or after it, the place is proof enough.
        for early in [true, false] {
            let mut shared = swap_in_flight(beta, alpha);
            if early {
                assert_eq!(at(&mut shared, Some(beta), Instant::now()), Some(2));
            }
            let confirmed_at = confirm_capture_generation(&mut shared, 2);
            note_previous_target_place(&mut shared, Some(alpha));
            if !early {
                assert_eq!(at(&mut shared, Some(beta), confirmed_at), Some(2));
            }
            // A late picture of A is dropped and casts no doubt.
            assert_eq!(at(&mut shared, Some(alpha), confirmed_at), None);
            assert!(!take_unproven_picture(&mut shared, much_later));
            // Nor do many quick pictures of B, past the end of the rule.
            for _ in 0..=SWAP_ATTRIBUTION_FRAMES {
                assert_eq!(at(&mut shared, Some(beta), confirmed_at), Some(2));
            }
            assert!(shared.swap_attribution.is_none());
            assert!(!take_unproven_picture(&mut shared, much_later));
        }

        // A switch that failed leaves no doubt behind.
        let mut shared = swap_in_flight(alpha, alpha);
        disarm_capture_generation(&mut shared);
        assert_eq!(at(&mut shared, Some(alpha), Instant::now()), Some(1));
        assert!(!take_unproven_picture(&mut shared, much_later));
    }

    #[test]
    fn a_swap_in_place_needs_another_screencapturekit_target_on_the_same_canvas() {
        let video = VideoSettings {
            preset: VideoPreset::Custom,
            width: 64,
            height: 36,
            fps: 30,
            bitrate_kbps: 2000,
        };
        let window = |id: u32| SelectedScreenSource {
            source_id: format!("window:screencapturekit:{id}"),
            source_kind: PreviewScreenSourceKind::Window,
            callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
            display_id: None,
            window_id: Some(id),
        };
        let active = NativeScreenPreviewThread {
            shared: Arc::new(StdMutex::new(PreviewScreenShared::default())),
            source: window(1),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            include_cursor: true,
            exclude_current_process_windows: false,
            protected_overlay_window_ids: Vec::new(),
        };
        let key = |video: &VideoSettings| PreviewScreenStartKey {
            source_key: SourceKey::window("window:screencapturekit:2"),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        };
        assert_eq!(
            screen_swap_eligibility(&active, &window(2), &key(&video), true),
            Ok(())
        );
        let display = SelectedScreenSource {
            source_id: "screen:screencapturekit:5".to_string(),
            source_kind: PreviewScreenSourceKind::Screen,
            callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
            display_id: Some(5),
            window_id: None,
        };
        assert_eq!(
            screen_swap_eligibility(&active, &display, &key(&video), true),
            Ok(())
        );
        assert_eq!(
            screen_swap_eligibility(&active, &window(2), &key(&video), false),
            Err("no running native capture to change")
        );
        assert_eq!(
            screen_swap_eligibility(&active, &window(1), &key(&video), true),
            Err("the same source restarts on purpose")
        );
        let portrait = VideoSettings {
            width: 36,
            height: 64,
            ..video.clone()
        };
        assert_eq!(
            screen_swap_eligibility(&active, &window(2), &key(&portrait), true),
            Err("the canvas changed")
        );
        let portal = SelectedScreenSource {
            source_id: "window:portal:1".to_string(),
            source_kind: PreviewScreenSourceKind::Window,
            callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
            display_id: None,
            window_id: None,
        };
        assert_eq!(
            screen_swap_eligibility(&active, &portal, &key(&video), true),
            Err("the next source is not a ScreenCaptureKit window or display")
        );
    }

    #[test]
    fn a_windows_display_restarts_at_a_new_listed_size_and_waits_out_a_session() {
        use crate::protocol::{Device, DeviceKind, DeviceStatus};
        use WindowsDisplayFollow::{AfterSession, Restart, Unchanged};

        let screen = |id: &str, size: Option<(u32, u32)>| Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: id.to_string(),
            name: "Generic PnP Monitor".to_string(),
            kind: DeviceKind::Screen,
            status: DeviceStatus::Available,
            detail: None,
            width: size.map(|(width, _)| width),
            height: size.map(|(_, height)| height),
        };
        let captured = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
        let other = "screen:dxgi:monitor:ffeeddccbbaa99887766554433221100";
        let display = SelectedScreenSource {
            source_id: captured.to_string(),
            source_kind: PreviewScreenSourceKind::Screen,
            callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
            display_id: None,
            window_id: None,
        };
        let before = [
            screen(captured, Some((1920, 1080))),
            screen(other, Some((2560, 1440))),
        ];
        let resized = [
            screen(captured, Some((1280, 720))),
            screen(other, Some((2560, 1440))),
        ];

        // The captured display changed size: restart now, or after the take.
        assert_eq!(
            windows_display_follow(&display, &before, &resized, false),
            Restart
        );
        assert_eq!(
            windows_display_follow(&display, &before, &resized, true),
            AfterSession
        );
        // No size change (a camera or mic plug), with or without a session.
        assert_eq!(
            windows_display_follow(&display, &before, &before, false),
            Unchanged
        );
        assert_eq!(
            windows_display_follow(&display, &before, &before, true),
            Unchanged
        );
        // Another display changed size: not this capture's.
        let other_resized = [
            screen(captured, Some((1920, 1080))),
            screen(other, Some((3840, 2160))),
        ];
        assert_eq!(
            windows_display_follow(&display, &before, &other_resized, false),
            Unchanged
        );
        // Unplugged or listed without a size: nothing to follow.
        assert_eq!(
            windows_display_follow(
                &display,
                &before,
                &[screen(other, Some((2560, 1440)))],
                false
            ),
            Unchanged
        );
        assert_eq!(
            windows_display_follow(&display, &before, &[screen(captured, None)], false),
            Unchanged
        );
        assert_eq!(
            windows_display_follow(&display, &[], &resized, false),
            Unchanged
        );
        // A window capture or the whole desktop never restarts.
        let window = SelectedScreenSource {
            source_kind: PreviewScreenSourceKind::Window,
            ..display.clone()
        };
        assert_eq!(
            windows_display_follow(&window, &before, &resized, false),
            Unchanged
        );
        let desktop = SelectedScreenSource {
            source_id: "screen:gdigrab:desktop".to_string(),
            ..display.clone()
        };
        assert_eq!(
            windows_display_follow(&desktop, &before, &resized, false),
            Unchanged
        );
    }

    #[test]
    fn a_display_listed_at_a_new_pixel_size_recomputes_its_capture_plan_213_f2() {
        use crate::protocol::{Device, DeviceKind, DeviceStatus};

        let video = VideoSettings {
            preset: VideoPreset::Custom,
            width: 1920,
            height: 1080,
            fps: 30,
            bitrate_kbps: 6000,
        };
        let display = SelectedScreenSource {
            source_id: "screen:screencapturekit:5".to_string(),
            source_kind: PreviewScreenSourceKind::Screen,
            callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
            display_id: Some(5),
            window_id: None,
        };
        let listed = |size: Option<(u32, u32)>| {
            vec![Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                only_known_display: None,
                id: "screen:screencapturekit:5".to_string(),
                name: "LG ULTRAWIDE".to_string(),
                kind: DeviceKind::Screen,
                status: DeviceStatus::Available,
                detail: None,
                width: size.map(|(width, _)| width),
                height: size.map(|(_, height)| height),
            }]
        };
        let follow = |source: &SelectedScreenSource, devices: &[Device]| {
            followed_display_capture_request(
                source,
                (Some(3440), Some(1440)),
                devices,
                &video,
                true,
                true,
            )
        };

        // Its resolution changed: planned as a start at the new size would be.
        let request = follow(&display, &listed(Some((2560, 1080)))).expect("a new size");
        assert_eq!(
            request,
            select_preview_screen_capture_request(
                &PreviewScreenSourceKind::Screen,
                2560,
                1080,
                &video,
                true,
                true,
            )
        );
        assert_eq!((request.native_width, request.native_height), (2560, 1080));
        assert_eq!(
            (request.requested_width, request.requested_height),
            choose_preview_dimensions(2560, 1080, &video)
        );
        assert_ne!(
            (request.requested_width, request.requested_height),
            choose_preview_dimensions(3440, 1440, &video)
        );
        assert!(!request.scales_to_fit);

        // The size it already captures, no size, another display or a window: nothing.
        assert_eq!(follow(&display, &listed(Some((3440, 1440)))), None);
        assert_eq!(follow(&display, &listed(None)), None);
        assert_eq!(follow(&display, &listed(Some((0, 1080)))), None);
        assert_eq!(follow(&display, &[]), None);
        let window = SelectedScreenSource {
            source_id: "screen:screencapturekit:5".to_string(),
            source_kind: PreviewScreenSourceKind::Window,
            callback_cadence: ScreenCaptureCallbackCadence::DamageDriven,
            display_id: None,
            window_id: Some(5),
        };
        assert_eq!(follow(&window, &listed(Some((2560, 1080)))), None);
    }

    #[test]
    fn show_never_puts_a_held_frame_over_a_newer_live_one() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        shared.frames_captured = 2;
        publish_gated_bgra_frame(
            &mut shared,
            2,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        gate.show();
        // The capture publishes a live frame before the show RPC's release.
        shared.frames_captured = 3;
        publish_gated_bgra_frame(
            &mut shared,
            3,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(1),
            Instant::now(),
        );
        assert!(!release_cpu_store_now(&mut shared));
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(1)
        );
        // And a show with nothing held changes nothing.
        assert!(!release_cpu_store_now(&mut shared));
    }

    /// Plan 210 D8, the Show edge (smart-scenes, S3 thread 2026-11-22): a
    /// capture that dates its frames (macOS ScreenCaptureKit) never puts a
    /// picture of the hidden span on air. The show keeps the still; a frame
    /// taken before the Show but handed over after it is held; an idle
    /// callback dated before the Show proves nothing; one dated after it
    /// publishes the held picture, which is then the screen as it is.
    #[test]
    fn a_show_never_publishes_a_frame_taken_while_hidden() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        let still = shared.frame_store.latest().unwrap();
        let taken_while_hidden = Instant::now();
        shared.frames_captured = 2;
        publish_gated_bgra_frame(
            &mut shared,
            2,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            taken_while_hidden,
        );
        std::thread::sleep(Duration::from_millis(2));
        gate.show();
        let shown_at = gate.view().shown_at.expect("the show is dated");
        let on_air = |shared: &PreviewScreenShared| shared.frame_store.latest().unwrap();

        // The capture's frame taken just before the show, handed over after
        // it (ScreenCaptureKit's delivery latency): it holds behind the still.
        shared.frames_captured = 3;
        publish_gated_bgra_frame(
            &mut shared,
            3,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(1),
            shown_at - Duration::from_millis(1),
        );
        assert_eq!(
            on_air(&shared).storage_identity(),
            still.storage_identity(),
            "a frame of the hidden span reached the store after the show"
        );
        // An idle callback taken before the show proves nothing.
        assert_eq!(
            confirm_cpu_store_current(&mut shared, shown_at - Duration::from_millis(1)),
            None
        );
        assert_eq!(on_air(&shared).storage_identity(), still.storage_identity());
        // One taken at the Show's own clock reading proves nothing either.
        assert_eq!(confirm_cpu_store_current(&mut shared, shown_at), None);
        assert_eq!(on_air(&shared).storage_identity(), still.storage_identity());
        // One taken after it: nothing changed since the last frame, so the
        // newest held picture is the screen now.
        assert!(
            confirm_cpu_store_current(&mut shared, shown_at + Duration::from_nanos(1)).is_some()
        );
        assert_eq!(on_air(&shared).bytes, privacy_stripes(1));
        assert!(shared.held_live.is_none());
        assert_eq!(confirm_cpu_store_current(&mut shared, Instant::now()), None);
        // The next frame publishes as always.
        shared.frames_captured = 4;
        publish_gated_bgra_frame(
            &mut shared,
            4,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        assert_eq!(on_air(&shared).bytes, privacy_white());
    }

    /// The Preview's delay is measured from the capture's last word, so the
    /// word must be about the picture stored, and about no other.
    #[test]
    fn the_capture_vouches_only_for_the_picture_stored() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::with_privacy(
            Arc::clone(&gate),
        )));
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let picture = |sequence: u64, captured_at: Instant| {
            publish_gated_bgra_frame(
                &mut shared.lock().unwrap(),
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                privacy_white(),
                captured_at,
            );
        };
        let idle = |ms: u64| {
            confirm_screen_current_at(&shared, at(ms));
            shared.lock().unwrap().confirmed_current_at
        };
        shared.lock().unwrap().capture_generation = 1;

        // Nothing stored yet: nothing to vouch for.
        assert_eq!(idle(1), None);
        picture(1, at(2));
        assert_eq!(idle(3), Some(at(3)));

        // The newest picture was lost: "unchanged" is about that one, until
        // the next arrives.
        lose_screen_frame(&shared);
        assert_eq!(idle(4), Some(at(3)));
        picture(2, at(5));
        assert_eq!(idle(6), Some(at(6)));

        // A swap in flight: the word may be about either target. A frame
        // nobody can attribute may have been this target's newest.
        let swap = SwapAttribution {
            next_generation: 2,
            next_rect: Some((0.0, 0.0, 10.0, 10.0)),
            previous_generation: 1,
            previous_rect: Some((50.0, 0.0, 10.0, 10.0)),
            frames_left: 0,
        };
        {
            let mut guard = shared.lock().unwrap();
            arm_capture_generation(&mut guard, swap);
            assert_eq!(frame_capture_generation(&mut guard, None), None);
            note_discarded_swap_frame(&mut guard);
        }
        assert_eq!(idle(7), Some(at(6)));
        disarm_capture_generation(&mut shared.lock().unwrap());
        assert_eq!(idle(8), Some(at(6)));
        picture(3, at(9));
        assert_eq!(idle(10), Some(at(10)));

        // The next target began and has sent nothing: a late word is about
        // the target before, and one that hangs is never vouched for.
        {
            let mut guard = shared.lock().unwrap();
            arm_capture_generation(&mut guard, swap);
            begin_capture_generation(&mut guard, 2);
        }
        assert_eq!(idle(11), None);
        // A still window sends one picture and then only idle callbacks, so
        // the attribution never runs out. A straggler changes nothing.
        picture(4, at(12));
        {
            let mut guard = shared.lock().unwrap();
            assert!(guard.swap_attribution.is_some());
            assert_eq!(
                frame_capture_generation(&mut guard, swap.previous_rect),
                None
            );
            note_discarded_swap_frame(&mut guard);
        }
        assert_eq!(idle(13), Some(at(13)));

        // Hidden over a moving screen: no idle callbacks, but each picture
        // held back says the still is right. After the Show none does.
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
        picture(5, at(14));
        assert_eq!(
            shared.lock().unwrap().confirmed_current_at,
            Some(at(14)),
            "the still is what a hidden screen shows"
        );
        gate.show();
        let shown_at = gate.view().shown_at.expect("the show is dated");
        shared.lock().unwrap().confirmed_current_at = None;
        picture(6, shown_at);
        assert_eq!(shared.lock().unwrap().confirmed_current_at, None);
    }

    /// Plan 210 D8 with the Notes gate: while hidden, the screen shows
    /// something private, then changes in a frame that is dropped because
    /// Notes came up. The picture kept from before is not the screen any
    /// more, so an idle callback after the Show ("nothing changed since the
    /// last frame") must not put it on air; the next frame does the Show.
    #[test]
    fn a_frame_dropped_for_notes_never_lets_a_show_bring_back_the_hidden_span() {
        const NOTES: u32 = 412;
        let gate = Arc::new(ScreenPrivacyGate::default());
        let windows = Arc::new(ProtectedWindows::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.protected = CaptureFilterGate::new(Arc::clone(&windows));
        shared.protected.starts(Some(1), &[]);
        let deliver = |shared: &mut PreviewScreenShared, bytes: Vec<u8>, at: Instant| {
            // As the capture does: nothing is asked while no window is wanted.
            let answer = shared.protected.question().map(|question| Answer {
                windows: question.windows,
                displays: question.displays,
                on_display: true,
            });
            let verdict = admit_past_protected_windows(shared, at, at, answer.as_ref());
            if verdict == FrameVerdict::Publish {
                shared.frames_captured += 1;
                let sequence = shared.frames_captured;
                publish_gated_bgra_frame(shared, sequence, PRIVACY_W, PRIVACY_H, bytes, at);
            }
            verdict
        };
        deliver(&mut shared, privacy_stripes(0), Instant::now());
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        let still = shared.frame_store.latest().unwrap().storage_identity();
        // Something private, kept behind the still.
        deliver(&mut shared, privacy_white(), Instant::now());
        assert_eq!(shared.held_live.as_ref().unwrap().bytes, privacy_white());
        // It is closed and Notes opens: that frame is dropped.
        windows.declare(vec![NOTES]);
        assert_eq!(
            deliver(&mut shared, privacy_stripes(1), Instant::now()),
            FrameVerdict::Hold { refresh: true }
        );
        gate.show();
        let after_show = gate.view().shown_at.unwrap() + Duration::from_millis(1);
        assert_eq!(confirm_cpu_store_current(&mut shared, after_show), None);
        assert_eq!(
            shared.frame_store.latest().unwrap().storage_identity(),
            still,
            "a picture of the hidden span is on air after the show"
        );
        // Nor does the capture vouch for the still that waits (#3319).
        note_picture_current(&mut shared, after_show);
        assert_ne!(shared.confirmed_current_at, Some(after_show));
        // The filter holds Notes: the next frame shows the screen again.
        shared.protected.change_done(Some(1), &[NOTES], after_show);
        let next = after_show + Duration::from_secs(1);
        assert_eq!(
            deliver(&mut shared, privacy_stripes(1), next),
            FrameVerdict::Publish
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(1)
        );
    }

    /// The same for every other callback that is not "nothing changed": the
    /// kept picture may not be the screen any more, so no idle callback after
    /// the Show puts it back.
    #[test]
    fn a_dropped_or_unreadable_frame_never_lets_a_show_bring_back_the_hidden_span() {
        use ScreenCaptureFrameStatus::{Blank, Idle, Started, Stopped, Suspended, Unknown};
        type Between = Box<dyn Fn(&Arc<StdMutex<PreviewScreenShared>>)>;
        let status = |status| -> Between {
            Box::new(move |shared: &Arc<StdMutex<PreviewScreenShared>>| {
                record_screen_capture_callback_status(shared, Instant::now(), status);
            })
        };
        let cases: Vec<(&str, bool, Between)> = vec![
            ("idle: the kept picture is the screen", true, status(Idle)),
            ("blank", false, status(Blank)),
            ("suspended", false, status(Suspended)),
            ("started", false, status(Started)),
            ("stopped", false, status(Stopped)),
            ("unknown", false, status(Unknown)),
            (
                "unreadable",
                false,
                Box::new(|shared: &Arc<StdMutex<PreviewScreenShared>>| lose_screen_frame(shared)),
            ),
            (
                "not known from which screen, in a switch",
                false,
                Box::new(|shared: &Arc<StdMutex<PreviewScreenShared>>| {
                    let mut guard = shared.lock().unwrap();
                    let previous = guard.capture_generation;
                    guard.swap_attribution = Some(SwapAttribution {
                        next_rect: Some((100.0, 0.0, 64.0, 36.0)),
                        previous_rect: Some((0.0, 0.0, 64.0, 36.0)),
                        next_generation: previous + 1,
                        previous_generation: previous,
                        frames_left: 5,
                    });
                    assert_eq!(frame_capture_generation(&mut guard, None), None);
                    note_discarded_swap_frame(&mut guard);
                    // The switch failed: the target before runs on.
                    disarm_capture_generation(&mut guard);
                }),
            ),
        ];
        for (name, comes_back, between) in cases {
            let gate = Arc::new(ScreenPrivacyGate::default());
            let shared = PreviewScreenShared::with_privacy(Arc::clone(&gate)).into_shared();
            let publish = |sequence, bytes| {
                publish_gated_bgra_frame(
                    &mut shared.lock().unwrap(),
                    sequence,
                    PRIVACY_W,
                    PRIVACY_H,
                    bytes,
                    Instant::now(),
                );
            };
            publish(1, privacy_stripes(0));
            gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
            assert!(frost_cpu_store_now(&mut shared.lock().unwrap()));
            publish(2, privacy_white());
            assert!(shared.lock().unwrap().held_live.is_some(), "{name}");
            between(&shared);
            gate.show();
            let after_show = gate.view().shown_at.unwrap() + Duration::from_millis(1);
            confirm_screen_current_at(&shared, after_show);
            let on_air = shared.lock().unwrap().frame_store.latest().unwrap();
            assert_eq!(on_air.bytes == privacy_white(), comes_back, "{name}");
            // The still is not the screen after a Show, so the capture's word
            // is never taken for it (#3319).
            assert_eq!(
                shared.lock().unwrap().confirmed_current_at == Some(after_show),
                comes_back,
                "{name}"
            );
        }
    }

    /// The Show edge's other proof: the capture's first frame taken after
    /// the Show publishes over the still and drops the held picture, which
    /// a later idle callback never brings back.
    #[test]
    fn a_frame_taken_after_the_show_replaces_the_still_and_the_held_picture() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_white(),
            Instant::now(),
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        std::thread::sleep(Duration::from_millis(1));
        gate.show();
        let shown_at = gate.view().shown_at.unwrap();
        shared.frames_captured = 2;
        publish_gated_bgra_frame(
            &mut shared,
            2,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            shown_at + Duration::from_millis(3),
        );
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(0)
        );
        assert!(shared.held_live.is_none());
        assert_eq!(confirm_cpu_store_current(&mut shared, Instant::now()), None);
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(0)
        );
    }

    /// Hidden again before the capture confirmed the show: the store still
    /// shows the still, and the live picture waiting for the show is kept,
    /// never replaced by the still itself.
    #[test]
    fn a_hide_before_the_show_is_confirmed_keeps_the_held_picture() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        shared.frames_captured = 1;
        publish_gated_bgra_frame(
            &mut shared,
            1,
            PRIVACY_W,
            PRIVACY_H,
            privacy_stripes(0),
            Instant::now(),
        );
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        gate.show();
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t2".into());
        assert!(frost_cpu_store_now(&mut shared));
        assert_hidden_still(&shared.frame_store.latest().unwrap().bytes);
        std::thread::sleep(Duration::from_millis(1));
        gate.show();
        assert!(confirm_cpu_store_current(&mut shared, Instant::now()).is_some());
        assert_eq!(
            shared.frame_store.latest().unwrap().bytes,
            privacy_stripes(0)
        );
    }

    /// Plan 210 D8 at the store, for a capture that doesn't date its frames
    /// (Linux PipeWire, the Windows FFmpeg pipe): after a Show the still
    /// stays through the frame in flight and the first delivery after it;
    /// nothing held while hidden is ever put back; the next frame is live.
    #[test]
    fn an_undated_capture_keeps_the_still_until_a_frame_from_after_the_show() {
        let gate = Arc::new(ScreenPrivacyGate::default());
        let mut shared = PreviewScreenShared::with_privacy(Arc::clone(&gate));
        let publish = |shared: &mut PreviewScreenShared, sequence, bytes, began_at| {
            shared.frames_captured = sequence;
            publish_gated_bgra_frame_at(
                shared,
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                bytes,
                Instant::now(),
                ScreenFrameTime::DeliveredFrom(began_at),
            );
        };
        publish(&mut shared, 1, privacy_stripes(0), Instant::now());
        gate.hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(frost_cpu_store_now(&mut shared));
        let still = shared.frame_store.latest().unwrap();
        publish(&mut shared, 2, privacy_white(), Instant::now());
        let in_flight = Instant::now();
        std::thread::sleep(Duration::from_millis(2));
        gate.show();
        let on_air = |shared: &PreviewScreenShared| shared.frame_store.latest().unwrap();
        // Nothing republishes at the show (an undated capture sends no idle
        // proof, so the held picture never comes back).
        assert_eq!(on_air(&shared).storage_identity(), still.storage_identity());
        // The frame being read when the show landed, then the first one
        // delivered after it (possibly queued before it): both held.
        publish(&mut shared, 3, privacy_stripes(1), in_flight);
        assert_eq!(on_air(&shared).storage_identity(), still.storage_identity());
        publish(&mut shared, 4, privacy_stripes(1), Instant::now());
        assert_eq!(
            on_air(&shared).storage_identity(),
            still.storage_identity(),
            "a frame that may predate the show reached the store"
        );
        // The next delivery is from after the show.
        publish(&mut shared, 5, privacy_white(), Instant::now());
        assert_eq!(on_air(&shared).bytes, privacy_white());
        assert!(shared.held_live.is_none());
    }

    /// A hide covers the capture a start is still bringing up: its store is
    /// not installed, and the start holds the slot. Both stay covered, and
    /// neither store lets a frame from before the Show back in.
    #[tokio::test]
    async fn a_hide_covers_a_store_a_start_has_not_installed_yet() {
        let state = test_state();
        let video = VideoSettings {
            preset: VideoPreset::Custom,
            width: PRIVACY_W,
            height: PRIVACY_H,
            fps: 30,
            bitrate_kbps: 2000,
        };
        test_install_live_screen_generation(&state, "screen:fixture", 1, 1, &video).await;
        assert!(test_publish_screen_bgra(&state, 2, privacy_stripes(0), Instant::now()).await);
        let installed = preview_screen_frame_source(&state).await.unwrap();
        let starting = PreviewScreenShared::new_capture(
            SurfaceBackingTrackerHandle::default(),
            Arc::clone(&state.screen_privacy),
            Arc::clone(&state.protected_windows),
            2,
        )
        .into_shared();
        let publish = |sequence, bytes| {
            publish_gated_bgra_frame(
                &mut starting.lock().unwrap(),
                sequence,
                PRIVACY_W,
                PRIVACY_H,
                bytes,
                Instant::now(),
            );
        };
        publish(1, privacy_stripes(1));
        let on_air = || starting.lock().unwrap().frame_store.latest().unwrap();
        assert_eq!(on_air().bytes, privacy_stripes(1));

        let slot = state.preview_screen.lock().await;
        state
            .screen_privacy
            .hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(hold_screen_now(&state));
        assert_hidden_still(&installed.latest_frame_blocking().unwrap().bytes);
        assert_hidden_still(&on_air().bytes);
        publish(2, privacy_stripes(0));
        assert_hidden_still(&on_air().bytes);
        state.screen_privacy.show();
        assert!(release_screen_now(&state));
        assert_hidden_still(&on_air().bytes);
        publish(3, privacy_white());
        assert_eq!(on_air().bytes, privacy_white());
        drop(slot);

        // A capture that ended leaves nothing behind in the gate.
        let before = state.screen_privacy.stores().len();
        drop(starting);
        assert_eq!(state.screen_privacy.stores().len(), before - 1);
    }

    #[tokio::test]
    async fn hold_and_release_cover_the_installed_capture_through_the_state() {
        let state = test_state();
        let video = VideoSettings {
            preset: VideoPreset::Custom,
            width: PRIVACY_W,
            height: PRIVACY_H,
            fps: 30,
            bitrate_kbps: 2000,
        };
        test_install_live_screen_generation(&state, "screen:fixture", 1, 1, &video).await;
        assert!(test_publish_screen_bgra(&state, 2, privacy_stripes(0), Instant::now()).await);
        let source = preview_screen_frame_source(&state).await.unwrap();
        assert_eq!(
            source.latest_frame_blocking().unwrap().bytes,
            privacy_stripes(0)
        );

        assert!(!hold_screen_now(&state), "visible: nothing to hold");
        state
            .screen_privacy
            .hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(hold_screen_now(&state));
        let still = source.latest_frame_blocking().unwrap();
        assert_hidden_still(&still.bytes);
        assert!(test_publish_screen_bgra(&state, 3, privacy_white(), Instant::now()).await);
        assert_eq!(
            source.latest_frame_blocking().unwrap().storage_identity(),
            still.storage_identity()
        );
        assert_eq!(test_privacy_held_frames(&state).await, 1);

        // Plan 210 D8: the show RPC never puts the picture held while hidden
        // back on air; the still stays until the capture hands over a frame
        // taken after the show.
        state.screen_privacy.show();
        assert!(release_screen_now(&state), "a held picture waits");
        assert_eq!(
            source.latest_frame_blocking().unwrap().storage_identity(),
            still.storage_identity(),
            "the show RPC published a frame taken while hidden"
        );
        assert!(test_publish_screen_bgra(&state, 4, privacy_white(), Instant::now()).await);
        assert_eq!(
            source.latest_frame_blocking().unwrap().bytes,
            privacy_white()
        );

        // macOS: an idle callback dated after the show puts the held picture
        // back once it proves the screen did not change.
        state
            .screen_privacy
            .hide(crate::protocol::ScreenPrivacyReason::You, "t".into());
        assert!(hold_screen_now(&state));
        let still = source.latest_frame_blocking().unwrap();
        assert_hidden_still(&still.bytes);
        assert!(test_publish_screen_bgra(&state, 6, privacy_stripes(1), Instant::now()).await);
        state.screen_privacy.show();
        assert!(release_screen_now(&state), "a held picture waits");
        assert_eq!(
            source.latest_frame_blocking().unwrap().storage_identity(),
            still.storage_identity(),
            "the show RPC published a frame taken while hidden"
        );
        test_confirm_screen_current(&state, Instant::now()).await;
        assert_eq!(
            source.latest_frame_blocking().unwrap().bytes,
            privacy_stripes(1)
        );

        // A new generation installed while hidden starts frosted.
        state.screen_privacy.hide(
            crate::protocol::ScreenPrivacyReason::PasswordManager,
            "t".into(),
        );
        test_install_live_screen_generation(&state, "screen:other", 2, 1, &video).await;
        let swapped = preview_screen_frame_source(&state).await.unwrap();
        let first = swapped.latest_frame_blocking().unwrap();
        assert!(
            first.bytes.chunks_exact(4).all(|px| px[3] == 0xff),
            "the swapped source's first frame is the still, not the zero frame"
        );
        state.screen_privacy.show();
    }

    fn test_video_with_dimensions(width: u32, height: u32) -> VideoSettings {
        VideoSettings {
            preset: VideoPreset::Record4k30,
            width,
            height,
            fps: 30,
            bitrate_kbps: 30_000,
        }
    }

    fn screen_params(screen_id: Option<&str>, window_id: Option<&str>) -> PreviewScreenStartParams {
        PreviewScreenStartParams {
            sources: SourceSelection {
                cameras: Vec::new(),
                screen_id: screen_id.map(str::to_string),
                window_id: window_id.map(str::to_string),
                camera_id: None,
                microphone_id: None,
                test_pattern: false,
            },
            video: test_video(),
            protected_overlay_window_ids: Vec::new(),
            ffmpeg_path: None,
        }
    }

    fn starting_screen_status(
        source_key: &SourceKey,
        video: &VideoSettings,
    ) -> PreviewScreenStatus {
        PreviewScreenStatus {
            state: PreviewScreenState::Starting,
            source_id: Some(source_key.id.clone()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: video.fps,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: None,
            d3d11_texture_available: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: false,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string()),
            matched_protected_window_ids: None,
        }
    }

    #[tokio::test]
    async fn source_iso_screen_retirement_preserves_admitted_overlay_exclusions() {
        let state = test_state();
        let video = test_video();
        test_install_live_screen_generation(
            &state,
            "screen:screencapturekit:4294967294",
            1,
            1,
            &video,
        )
        .await;
        let mut key = test_screen_start_key(
            SourceKey::screen("screen:screencapturekit:4294967294"),
            &video,
        );
        key.ffmpeg_path = resolve_ffmpeg_path(None);
        key.protected_overlay_window_ids = vec![17, 42];
        let status = preview_screen_status(&state).await;
        let admission = begin_screen_start(&state, key, status, None).await;
        assert!(matches!(
            admission,
            PreviewScreenStartRegistration::Reused { .. }
        ));
        stop_preview_screen(&state).await;
        assert_eq!(
            source_iso_protected_overlay_window_ids(&state).await,
            vec![17, 42]
        );
    }

    fn test_screen_start_key(
        source_key: SourceKey,
        video: &VideoSettings,
    ) -> PreviewScreenStartKey {
        PreviewScreenStartKey {
            source_key,
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        }
    }

    async fn assert_queued_screen_supervisor_survives_owner_transfer(
        next_layout_intent_id: Option<u64>,
    ) {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        let blocker = {
            let mut slot = state.preview_screen.lock().await;
            allocate_screen_transition_ticket(&mut slot)
        };
        state.publish_latest_layout_intent_id(100);
        let (lease, transition) = match begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            Some(100),
        )
        .await
        {
            PreviewScreenStartRegistration::Started { lease, transition } => (lease, transition),
            other => panic!("first layout must own the queued screen generation: {other:?}"),
        };
        let queued_state = state.clone();
        let queued_lease = lease.clone();
        let queued_order = Arc::clone(&transition.order);
        let queued_ticket = transition.sequence;
        let (queued_tx, queued_rx) = oneshot::channel();
        let queued = tokio::spawn(async move {
            let mut turn = Box::pin(wait_for_screen_transition_turn(
                &queued_order,
                queued_ticket,
            ));
            assert!(
                futures_util::poll!(&mut turn).is_pending(),
                "the blocker ticket must queue the registered screen supervisor"
            );
            let _ = queued_tx.send(());
            turn.await;
            let turn = PreviewScreenTransitionTurn::new(queued_order, queued_ticket);
            let result = ensure_registered_preview_screen_start_is_current(
                &queued_state,
                &queued_lease,
                Some(100),
                None,
            )
            .await;
            drop(turn);
            result
        });
        queued_rx.await.expect("screen supervisor queued");

        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(101);
        }
        let transition_guard = acquire_preview_screen_transition(&state).await;
        let transfer = begin_screen_start(
            &state,
            start_key,
            starting_screen_status(&source_key, &video),
            next_layout_intent_id,
        )
        .await;
        drop(transition_guard);
        match next_layout_intent_id {
            Some(101) => assert!(matches!(
                transfer,
                PreviewScreenStartRegistration::JoinExisting {
                    admitted_starting_identity: Some(_)
                }
            )),
            None => assert!(matches!(
                transfer,
                PreviewScreenStartRegistration::JoinExisting {
                    admitted_starting_identity: None
                }
            )),
            other => panic!("unexpected test owner transfer: {other:?}"),
        }

        finish_screen_transition_turn(&blocker.order, blocker.sequence);
        tokio::time::timeout(Duration::from_secs(1), queued)
            .await
            .expect("queued screen supervisor must resume")
            .expect("queued screen supervisor task")
            .expect("owner transfer must preserve the registered generation");
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, lease.generation);
        assert_eq!(slot.starting.as_ref(), Some(&lease.key));
        assert_eq!(slot.starting_layout_intent_id, next_layout_intent_id);
        assert_eq!(
            slot.transition_order.completed.load(Ordering::Acquire),
            transition.sequence
        );
    }

    /// Deterministic fake-native worker using the production FIFO ticket path.
    /// The function is synchronous through `tokio::spawn`, matching the
    /// cancellation-safe registration -> detached-owner production boundary.
    fn queue_fake_screen_transition(
        transition: PreviewScreenTransitionTicket,
        starts: Arc<AtomicU64>,
        active: Arc<AtomicU64>,
        max_active: Arc<AtomicU64>,
        entered: oneshot::Sender<()>,
        release: oneshot::Receiver<()>,
    ) -> oneshot::Receiver<()> {
        let (completion_tx, completion_rx) = oneshot::channel();
        tokio::spawn(async move {
            wait_for_screen_transition_turn(&transition.order, transition.sequence).await;
            starts.fetch_add(1, Ordering::SeqCst);
            let active_now = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(active_now, Ordering::SeqCst);
            let _ = entered.send(());
            let _ = release.await;
            active.fetch_sub(1, Ordering::SeqCst);
            finish_screen_transition_turn(&transition.order, transition.sequence);
            let _ = completion_tx.send(());
        });
        completion_rx
    }

    struct FakeNativeScreenControl {
        release_tx: std_mpsc::Sender<()>,
        stop_seen_rx: oneshot::Receiver<()>,
        exited_rx: oneshot::Receiver<()>,
    }

    async fn install_blocking_fake_native_screen(
        state: &AppState,
        live_sessions: Arc<AtomicU64>,
        max_live_sessions: Arc<AtomicU64>,
    ) -> FakeNativeScreenControl {
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let source = SelectedScreenSource {
            source_id: source_key.id.clone(),
            source_kind: PreviewScreenSourceKind::Screen,
            callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
            display_id: Some(5),
            window_id: None,
        };
        let (stop_tx, stop_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_seen_tx, stop_seen_rx) = oneshot::channel();
        let (exited_tx, exited_rx) = oneshot::channel();
        let thread_live_sessions = Arc::clone(&live_sessions);
        let thread_max_live_sessions = Arc::clone(&max_live_sessions);
        let join_handle = thread::Builder::new()
            .name("videorc-test-fake-screen".to_string())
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
            .expect("spawn fake screen native thread");
        tokio::time::timeout(Duration::from_secs(1), ready_rx)
            .await
            .expect("fake native screen readiness deadline")
            .expect("fake native screen readiness sender");

        let native_supervisor = {
            let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
            let mut status = starting_screen_status(&source_key, &video);
            status.state = PreviewScreenState::Live;
            status.width = Some(video.width);
            status.height = Some(video.height);
            status.native_width = Some(video.width);
            status.native_height = Some(video.height);
            status.requested_width = Some(video.width);
            status.requested_height = Some(video.height);
            status.actual_width = Some(video.width);
            status.actual_height = Some(video.height);
            status.frames_captured = 1;
            status.sequence = Some(1);
            status.message = Some("Fake native screen live.".to_string());
            let mut slot = state.preview_screen.lock().await;
            slot.start_generation = 1;
            slot.active_generation = Some(1);
            slot.source_key = Some(source_key);
            slot.status = status;
            slot.active = Some(NativeScreenPreviewThread {
                shared,
                source,
                ffmpeg_path: "ffmpeg".to_string(),
                video,
                include_cursor: true,
                exclude_current_process_windows: false,
                protected_overlay_window_ids: Vec::new(),
            });
            Arc::clone(&slot.native_supervisor)
        };
        native_supervisor.lock().await.active = Some(OwnedNativeScreenPreviewThread {
            stop_tx: Arc::new(stop_tx),
            join_handle: Some(join_handle),
        });

        FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        }
    }

    async fn install_restartable_screen(
        state: &AppState,
        generation: u64,
        video: &VideoSettings,
    ) -> (SourceKey, Arc<StdMutex<PreviewScreenShared>>) {
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let source = SelectedScreenSource {
            source_id: source_key.id.clone(),
            source_kind: PreviewScreenSourceKind::Screen,
            callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
            display_id: Some(5),
            window_id: None,
        };
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let mut slot = state.preview_screen.lock().await;
        slot.source_key = Some(source_key.clone());
        slot.start_generation = generation;
        slot.active_generation = Some(generation);
        slot.status = PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some(source_key.id.clone()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: video.fps,
            width: Some(video.width),
            height: Some(video.height),
            native_width: Some(video.width),
            native_height: Some(video.height),
            requested_width: Some(video.width),
            requested_height: Some(video.height),
            actual_width: Some(video.width),
            actual_height: Some(video.height),
            iosurface_available: Some(true),
            d3d11_texture_available: Some(false),
            source_fps: Some(f64::from(video.fps)),
            frame_age_ms: Some(1),
            frames_captured: 1,
            dropped_frames: 0,
            sequence: Some(1),
            include_cursor: true,
            exclude_current_process_windows: false,
            updated_at: Utc::now().to_rfc3339(),
            message: Some("Live".to_string()),
            matched_protected_window_ids: None,
        };
        slot.active = Some(NativeScreenPreviewThread {
            shared: Arc::clone(&shared),
            source,
            ffmpeg_path: "/resolved/ffmpeg".to_string(),
            video: video.clone(),
            include_cursor: true,
            exclude_current_process_windows: false,
            protected_overlay_window_ids: vec![7, 42],
        });
        (source_key, shared)
    }

    #[tokio::test]
    async fn screen_recovery_evidence_is_bound_to_the_exact_live_generation() {
        let state = test_state();
        let video = test_video();
        let (_source_key, shared) = install_restartable_screen(&state, 5, &video).await;
        {
            let mut capture = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            capture.capture_callback_count = 42;
            capture.frames_captured = 40;
            capture.frame_store.publish_with_metadata(
                40,
                video.width,
                video.height,
                PreviewScreenPixelFormat::Bgra8,
                (),
                Instant::now(),
                vec![0; 4],
            );
        }
        let snapshot = preview_screen_restart_snapshot(&state)
            .await
            .expect("live screen restart snapshot");
        let evidence = preview_screen_recovery_evidence(&state, &snapshot)
            .await
            .expect("exact generation evidence");
        assert_eq!(evidence.generation, 5);
        assert_eq!(evidence.capture_callback_count, 42);
        assert_eq!(evidence.frame_store_publications, 40);
        assert_eq!(evidence.latest_sequence, Some(40));

        state.preview_screen.lock().await.active_generation = Some(6);
        assert!(
            preview_screen_recovery_evidence(&state, &snapshot)
                .await
                .is_none(),
            "a superseded generation must never lend evidence to recovery"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn screen_recovery_completion_is_not_truncated_by_the_public_command_timeout() {
        let state = test_state();
        let video = test_video();
        let (source_key, _) = install_restartable_screen(&state, 7, &video).await;
        let generation = test_advance_live_screen_generation(&state, 2).await;
        let status = preview_screen_status(&state).await;
        let (completion_tx, completion_rx) = oneshot::channel();
        let completion_state = state.clone();
        let completion = tokio::spawn(async move {
            complete_force_restart_preview_screen(
                &completion_state,
                PreviewScreenForceRestartAttempt {
                    generation,
                    source_key,
                    native_startup_ready: None,
                    completion: completion_rx,
                },
            )
            .await
        });

        tokio::task::yield_now().await;
        tokio::time::advance(SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(
            !completion.is_finished(),
            "recovery owns the exact native result until the coordinator watchdog supersedes it"
        );

        completion_tx
            .send(status)
            .expect("complete process-owned recovery transition");
        assert!(matches!(
            completion.await.expect("screen recovery waiter"),
            PreviewScreenForceRestartResult::Restarted {
                generation: completed_generation,
                ..
            } if completed_generation == generation
        ));
    }

    #[tokio::test]
    async fn forced_screen_restart_is_generation_and_key_cas_and_preserves_exact_config() {
        let state = test_state();
        let video = test_video();
        let (source_key, _) = install_restartable_screen(&state, 5, &video).await;

        assert!(
            reuse_current_screen_source(
                &state,
                &source_key,
                "/resolved/ffmpeg",
                &video,
                video.fps,
                &[7, 42],
            )
            .await
            .is_some(),
            "the fixture is intentionally eligible for ordinary same-key reuse"
        );
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        assert_eq!(expected.source_key, source_key);
        assert_eq!(expected.generation, 5);
        assert_eq!(expected.config.source.display_id, Some(5));
        assert_eq!(expected.config.video, video);
        assert_eq!(expected.config.ffmpeg_path, "/resolved/ffmpeg");
        assert_eq!(expected.config.protected_overlay_window_ids, vec![7, 42]);

        let mut stale_generation = expected.clone();
        stale_generation.generation = 4;
        assert!(
            begin_forced_screen_restart(&state, &stale_generation, None)
                .await
                .is_none()
        );
        let mut stale_key = expected.clone();
        stale_key.source_key = SourceKey::window("window:screencapturekit:5");
        assert!(
            begin_forced_screen_restart(&state, &stale_key, None)
                .await
                .is_none()
        );

        let prepared = begin_forced_screen_restart(&state, &expected, None)
            .await
            .expect("exact snapshot must reserve a forced restart");
        assert_eq!(prepared.lease.generation, 6);
        assert_eq!(prepared.lease.key.source_key, source_key);
        assert_eq!(prepared.source.display_id, Some(5));
        assert_eq!(prepared.params.video, video);
        assert_eq!(
            prepared.params.ffmpeg_path.as_deref(),
            Some("/resolved/ffmpeg")
        );
        assert_eq!(prepared.params.protected_overlay_window_ids, vec![7, 42]);
        assert!(prepared.include_cursor);
        assert!(!prepared.exclude_current_process_windows);
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, 6);
        assert_eq!(slot.active_generation, Some(5));
        assert!(
            slot.active.is_some(),
            "CAS alone must not discard the old session"
        );
        drop(slot);
        stop_current_screen_for_restart(&state).await;
    }

    /// The running capture's own poll starts it again. Not on a Mac, where the
    /// restart would open a real screen.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn an_unproven_picture_starts_the_capture_again() {
        for unproven in [false, true] {
            let state = test_state();
            let video = test_video();
            let (_, shared) = install_restartable_screen(&state, 5, &video).await;
            {
                let mut guard = shared.lock().unwrap();
                guard.swap_confirmed_at = Instant::now().checked_sub(SWAP_PROOF_TIMEOUT);
                assert!(guard.swap_confirmed_at.is_some());
                if unproven {
                    guard.picture_proof = PictureProof::Missing;
                }
            }
            let run_id = {
                let mut slot = state.preview_screen.lock().await;
                slot.run_id.get_or_insert_with(|| "run".to_string()).clone()
            };
            let poll = tokio::spawn(poll_screen_metrics(
                state.clone(),
                run_id,
                shared,
                video.fps,
            ));
            let wait = Duration::from_secs(if unproven { 20 } else { 1 });
            let restarted = tokio::time::timeout(wait, async {
                while state.preview_screen.lock().await.start_generation == 5 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok();
            poll.abort();
            assert_eq!(restarted, unproven);
        }
    }

    #[tokio::test]
    async fn superseded_screen_recovery_before_detach_restores_the_live_predecessor() {
        let state = test_state();
        let video = test_video();
        let (source_key, _) = install_restartable_screen(&state, 5, &video).await;
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 41;
        state.set_capture_recovery_admission_epoch(recovery_epoch);

        let prepared = begin_forced_screen_restart(&state, &expected, Some(recovery_epoch))
            .await
            .expect("exact recovery admission");
        {
            let slot = state.preview_screen.lock().await;
            assert_eq!(slot.status.state, PreviewScreenState::Starting);
            assert_eq!(slot.active_generation, Some(5));
            assert!(slot.active.is_some());
            assert_eq!(
                slot.failed_recovery_retry
                    .as_ref()
                    .map(|retry| retry.generation),
                Some(6)
            );
        }

        state.invalidate_capture_recovery_admission();
        let status = ensure_registered_preview_screen_start_is_current(
            &state,
            &prepared.lease,
            None,
            prepared.recovery.as_ref(),
        )
        .await
        .expect_err("revoked recovery must retire before native detach");

        assert_eq!(status.state, PreviewScreenState::Live);
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.status.state, PreviewScreenState::Live);
        assert_eq!(slot.source_key.as_ref(), Some(&source_key));
        assert_eq!(slot.active_generation, Some(5));
        assert!(slot.active.is_some());
        assert!(slot.starting.is_none());
        assert!(slot.failed_recovery_retry.is_none());
    }

    #[tokio::test]
    async fn superseded_screen_recovery_after_detach_never_starts_a_replacement() {
        let state = test_state();
        let video = test_video();
        install_restartable_screen(&state, 9, &video).await;
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 42;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_screen_restart(&state, &expected, Some(recovery_epoch))
            .await
            .expect("exact recovery admission");

        detach_screen_runtime_for_native_transition(&state, false).await;
        state.invalidate_capture_recovery_admission();
        let status = ensure_registered_preview_screen_start_is_current(
            &state,
            &prepared.lease,
            None,
            prepared.recovery.as_ref(),
        )
        .await
        .expect_err("revoked recovery must retire after native detach");

        assert_eq!(status.state, PreviewScreenState::SourceMissing);
        assert!(
            status
                .message
                .as_deref()
                .is_some_and(|message| message.contains("no replacement was started"))
        );
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, 10);
        assert!(slot.active_generation.is_none());
        assert!(slot.active.is_none());
        assert!(slot.starting.is_none());
        assert!(slot.failed_recovery_retry.is_none());
    }

    #[tokio::test]
    async fn failed_screen_recovery_retry_retains_exact_private_config_and_generation() {
        let state = test_state();
        let video = test_video();
        let (source_key, _) = install_restartable_screen(&state, 12, &video).await;
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let first_epoch = 43;
        state.set_capture_recovery_admission_epoch(first_epoch);
        let prepared = begin_forced_screen_restart(&state, &expected, Some(first_epoch))
            .await
            .expect("exact recovery admission");
        detach_screen_runtime_for_native_transition(&state, false).await;
        let failed = failed_status(
            Some(source_key.id.clone()),
            Some(PreviewScreenSourceKind::Screen),
            video.fps,
            true,
            false,
            "synthetic replacement failure".to_string(),
        );
        assert!(
            set_screen_status_for_start(&state, &prepared.lease, failed, Some(first_epoch),).await
        );
        assert!(failed_preview_screen_retry_is_current(&state, &source_key, 13).await);
        assert!(!failed_preview_screen_retry_is_current(&state, &source_key, 12).await);

        let retry_epoch = 44;
        state.set_capture_recovery_admission_epoch(retry_epoch);
        let retry = begin_failed_screen_recovery_retry(&state, &source_key, 13, retry_epoch)
            .await
            .expect("exact failed generation admits retry");
        assert_eq!(retry.lease.generation, 14);
        assert_eq!(retry.source, expected.config.source);
        assert_eq!(retry.ffmpeg_path, expected.config.ffmpeg_path);
        assert_eq!(retry.params.video, expected.config.video);
        assert_eq!(
            retry.params.protected_overlay_window_ids,
            expected.config.protected_overlay_window_ids
        );
        assert_eq!(retry.include_cursor, expected.config.include_cursor);
        assert_eq!(
            retry.exclude_current_process_windows,
            expected.config.exclude_current_process_windows
        );

        state.invalidate_capture_recovery_admission();
        let restored = ensure_registered_preview_screen_start_is_current(
            &state,
            &retry.lease,
            None,
            retry.recovery.as_ref(),
        )
        .await
        .expect_err("superseded retry must not cross native creation");
        assert_eq!(restored.state, PreviewScreenState::Failed);
        assert!(!failed_preview_screen_retry_is_current(&state, &source_key, 14).await);
    }

    #[tokio::test]
    async fn public_stop_supersedes_a_reserved_screen_recovery_without_replacement() {
        let state = test_state();
        let video = test_video();
        let (source_key, _) = install_restartable_screen(&state, 20, &video).await;
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("live restart snapshot");
        let recovery_epoch = 45;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let prepared = begin_forced_screen_restart(&state, &expected, Some(recovery_epoch))
            .await
            .expect("exact recovery admission");

        let transition_guard = acquire_preview_screen_transition(&state).await;
        let stop = begin_preview_screen_stop_with_transition(&state, transition_guard).await;
        finish_screen_transition_turn(&prepared.transition.order, prepared.transition.sequence);
        let stopped = finish_preview_screen_stop(stop).await;
        assert_eq!(stopped.state, PreviewScreenState::SourceMissing);

        let stale = ensure_registered_preview_screen_start_is_current(
            &state,
            &prepared.lease,
            None,
            prepared.recovery.as_ref(),
        )
        .await
        .expect_err("operator stop owns the start/stop race");
        assert_eq!(stale.state, PreviewScreenState::SourceMissing);
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, 21);
        assert!(slot.active.is_none());
        assert!(slot.active_generation.is_none());
        assert!(slot.starting.is_none());
        drop(slot);
        assert!(!failed_preview_screen_retry_is_current(&state, &source_key, 21).await);
    }

    #[tokio::test]
    async fn same_key_new_screen_generation_replaces_source_and_releases_old_owner() {
        let state = test_state();
        let video = test_video();
        let (source_key, old_shared) = install_restartable_screen(&state, 31, &video).await;
        let old_source = preview_screen_frame_source(&state)
            .await
            .expect("old frame source");
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("restart snapshot");
        let prepared = begin_forced_screen_restart(&state, &expected, None)
            .await
            .expect("forced restart reservation");
        stop_current_screen_for_restart(&state).await;
        assert_eq!(
            Arc::strong_count(&old_shared),
            2,
            "only test + old reader remain"
        );

        let new_shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        {
            let mut slot = state.preview_screen.lock().await;
            assert!(claim_screen_start(&mut slot, &prepared.lease));
            slot.status.state = PreviewScreenState::Live;
            slot.source_key = Some(source_key);
            slot.active_generation = Some(prepared.lease.generation);
            slot.active = Some(NativeScreenPreviewThread {
                shared: Arc::clone(&new_shared),
                source: prepared.source,
                ffmpeg_path: prepared.ffmpeg_path,
                video: prepared.params.video,
                include_cursor: prepared.include_cursor,
                exclude_current_process_windows: prepared.exclude_current_process_windows,
                protected_overlay_window_ids: prepared.params.protected_overlay_window_ids,
            });
        }
        let new_source = preview_screen_frame_source(&state)
            .await
            .expect("new frame source");
        assert_eq!(old_source.source_key(), new_source.source_key());
        assert_eq!(old_source.generation(), 31);
        assert_eq!(new_source.generation(), 32);
        assert!(!Arc::ptr_eq(&old_source.shared, &new_source.shared));

        drop(old_source);
        assert_eq!(
            Arc::strong_count(&old_shared),
            1,
            "old reader releases its session owner"
        );
    }

    #[tokio::test]
    async fn public_screen_stop_waits_for_the_capture_transition_gate() {
        let state = test_state();
        let gate = Arc::clone(&state.preview_screen.lock().await.transition_gate);
        let guard = gate.lock_owned().await;
        let stop_state = state.clone();
        let stop = tokio::spawn(async move { stop_preview_screen(&stop_state).await });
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
        assert_eq!(status.state, PreviewScreenState::SourceMissing);
    }

    #[tokio::test]
    async fn graceful_screen_shutdown_forces_release_and_joins_the_native_owner() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_screen(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        {
            let mut registry = state.source_registry.lock().await;
            registry.acquire(source_key.clone(), SourceConsumerReason::Preview);
            registry.acquire(source_key, SourceConsumerReason::Recording);
        }

        let shutdown_state = state.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_preview_screen_with_timeout(&shutdown_state, Duration::from_secs(1)).await
        });
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("graceful shutdown must signal the screen owner")
            .expect("fake screen stop sender");
        assert!(
            !shutdown.is_finished(),
            "shutdown must retain the screen join until native teardown completes"
        );

        release_tx.send(()).expect("release shutdown screen join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("shutdown screen exit deadline")
            .expect("shutdown screen exit sender");
        assert!(
            shutdown.await.expect("screen shutdown supervisor"),
            "the graceful shutdown deadline must observe the completed join"
        );
        let slot = state.preview_screen.lock().await;
        assert!(slot.active.is_none());
        assert!(slot.active_generation.is_none());
        assert_eq!(slot.status.state, PreviewScreenState::SourceMissing);
        let native_supervisor = Arc::clone(&slot.native_supervisor);
        drop(slot);
        assert!(native_supervisor.lock().await.active.is_none());
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn recovery_startup_budget_waits_for_previous_native_owner_join() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_screen(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let expected = preview_screen_restart_snapshot(&state)
            .await
            .expect("fake live screen restart snapshot");
        let recovery_epoch = 81;
        state.set_capture_recovery_admission_epoch(recovery_epoch);
        let mut attempt = admit_force_restart_preview_screen(&state, &expected, recovery_epoch)
            .await
            .expect("exact recovery admission");

        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("recovery must signal the previous screen owner")
            .expect("fake screen stop sender");
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                attempt.await_native_startup_ready(),
            )
            .await
            .is_err(),
            "replacement startup budget must not begin while the old native join is blocked"
        );

        // Prevent the test transition from starting a real ScreenCaptureKit
        // owner after the fake predecessor retires.
        state.invalidate_capture_recovery_admission();
        release_tx
            .send(())
            .expect("release previous native screen owner");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("previous screen owner exit deadline")
            .expect("previous screen owner exit sender");
        assert!(
            tokio::time::timeout(Duration::from_secs(1), attempt.await_native_startup_ready(),)
                .await
                .expect("startup readiness follows the completed native join")
        );
        assert_eq!(
            complete_force_restart_preview_screen(&state, attempt).await,
            PreviewScreenForceRestartResult::RejectedStale
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn graceful_screen_shutdown_deadline_keeps_slow_join_process_owned() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_screen(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let started_at = Instant::now();
        assert!(
            !shutdown_preview_screen_with_timeout(&state, Duration::from_millis(20)).await,
            "a blocked screen join must be reported as continuing"
        );
        assert!(started_at.elapsed() < Duration::from_millis(500));
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("bounded shutdown must still signal the screen owner")
            .expect("fake screen stop sender");
        {
            let slot = state.preview_screen.lock().await;
            assert!(slot.active.is_none());
            assert!(slot.active_generation.is_none());
            assert!(
                slot.status
                    .message
                    .as_deref()
                    .is_some_and(|message| message.contains("exclusively owned"))
            );
        }

        release_tx
            .send(())
            .expect("release slow graceful screen join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("slow graceful screen exit deadline")
            .expect("slow graceful screen exit sender");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.preview_screen.lock().await;
                    slot.status.state == PreviewScreenState::SourceMissing
                        && slot
                            .status
                            .message
                            .as_deref()
                            .is_some_and(|message| message.contains("stopped"))
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("process-owned screen join must finish after deadline return");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn shutdown_latch_rejects_late_screen_start_and_recovery_without_new_native_generation() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_screen(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;
        let restart = preview_screen_restart_snapshot(&state)
            .await
            .expect("fake live screen must expose an exact restart snapshot");
        let generation = state.preview_screen.lock().await.start_generation;

        assert!(state.request_process_shutdown());
        let rejected = start_preview_screen(
            state.clone(),
            screen_params(Some("screen:screencapturekit:5"), None),
        )
        .await;
        assert!(
            rejected
                .message
                .as_deref()
                .is_some_and(|message| message.contains("shutdown"))
        );
        assert_eq!(
            state.preview_screen.lock().await.start_generation,
            generation
        );
        assert_eq!(
            force_restart_preview_screen(state.clone(), &restart).await,
            PreviewScreenForceRestartResult::RejectedStale
        );
        assert_eq!(
            state.preview_screen.lock().await.start_generation,
            generation
        );
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);

        let started_at = Instant::now();
        assert!(
            !shutdown_preview_screen_with_timeout(&state, Duration::from_millis(20)).await,
            "the process shutdown drain must stay bounded while the fake driver is blocked"
        );
        assert!(started_at.elapsed() < Duration::from_millis(500));
        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("shutdown must signal the original screen generation")
            .expect("fake screen stop sender");
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);

        release_tx
            .send(())
            .expect("release shutdown-latched screen join");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("shutdown-latched screen exit deadline")
            .expect("shutdown-latched screen exit sender");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.preview_screen.lock().await;
                    slot.status.state == PreviewScreenState::SourceMissing
                        && slot
                            .status
                            .message
                            .as_deref()
                            .is_some_and(|message| message.contains("stopped"))
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("process-owned screen drain must reach terminal state");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn screen_stop_survives_disposable_caller_runtime_drop_without_overlap() {
        let state = test_state();
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let FakeNativeScreenControl {
            release_tx,
            stop_seen_rx,
            exited_rx,
        } = install_blocking_fake_native_screen(
            &state,
            Arc::clone(&live_sessions),
            Arc::clone(&max_live_sessions),
        )
        .await;

        let caller_state = state.clone();
        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("disposable screen caller runtime");
            runtime.block_on(async move {
                let stop = begin_preview_screen_stop(&caller_state).await;
                drop(stop);
            });
        })
        .join()
        .expect("disposable screen caller thread");

        tokio::time::timeout(Duration::from_secs(1), stop_seen_rx)
            .await
            .expect("process supervisor must outlive the screen caller runtime")
            .expect("fake screen stop sender");
        let replacement_ticket = {
            let mut slot = state.preview_screen.lock().await;
            allocate_screen_transition_ticket(&mut slot)
        };
        let replacement_live = Arc::clone(&live_sessions);
        let replacement_max = Arc::clone(&max_live_sessions);
        let (replacement_started_tx, mut replacement_started_rx) = oneshot::channel();
        let replacement = state.spawn_process_task(async move {
            wait_for_screen_transition_turn(&replacement_ticket.order, replacement_ticket.sequence)
                .await;
            let turn = PreviewScreenTransitionTurn::new(
                Arc::clone(&replacement_ticket.order),
                replacement_ticket.sequence,
            );
            let supervisor = replacement_ticket.native_supervisor.lock().await;
            assert!(supervisor.active.is_none());
            let live = replacement_live.fetch_add(1, Ordering::SeqCst) + 1;
            replacement_max.fetch_max(live, Ordering::SeqCst);
            let _ = replacement_started_tx.send(());
            replacement_live.fetch_sub(1, Ordering::SeqCst);
            drop(supervisor);
            drop(turn);
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut replacement_started_rx)
                .await
                .is_err(),
            "runtime drop must not advance the FIFO before the screen join"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);

        release_tx
            .send(())
            .expect("release screen join after caller runtime drop");
        tokio::time::timeout(Duration::from_secs(1), exited_rx)
            .await
            .expect("screen exit after caller runtime drop")
            .expect("fake screen exit sender");
        replacement_started_rx
            .await
            .expect("replacement starts after old screen joins");
        replacement.await.expect("replacement screen task");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let terminal = {
                    let slot = state.preview_screen.lock().await;
                    slot.active.is_none()
                        && slot.active_generation.is_none()
                        && slot.status.state == PreviewScreenState::SourceMissing
                };
                if terminal {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("screen supervisor publishes terminal state");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn same_key_start_joins_one_transition_and_one_generation() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        let first = begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            None,
        )
        .await;
        let transition = match first {
            PreviewScreenStartRegistration::Started { lease, transition } => {
                assert_eq!(lease.generation, 1);
                transition
            }
            PreviewScreenStartRegistration::JoinExisting { .. } => panic!("first start must own"),
            PreviewScreenStartRegistration::Reused { .. } => panic!("first start cannot reuse"),
            PreviewScreenStartRegistration::RejectedSuperseded(_)
            | PreviewScreenStartRegistration::RejectedShutdown(_) => {
                panic!("start cannot be rejected before shutdown")
            }
        };
        assert_eq!(
            begin_screen_start(
                &state,
                start_key,
                starting_screen_status(&source_key, &video),
                None,
            )
            .await,
            PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity: None,
            }
        );

        let starts = Arc::new(AtomicU64::new(0));
        let active = Arc::new(AtomicU64::new(0));
        let max_active = Arc::new(AtomicU64::new(0));
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let completion = queue_fake_screen_transition(
            transition,
            Arc::clone(&starts),
            Arc::clone(&active),
            Arc::clone(&max_active),
            entered_tx,
            release_rx,
        );
        entered_rx.await.expect("fake native start");
        release_tx.send(()).expect("release fake native");
        completion.await.expect("fake transition completion");

        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, 1);
        assert_eq!(slot.transition_sequence, 1);
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn screen_layout_join_transfers_timeout_owner_forward_and_never_backward() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        state.publish_latest_layout_intent_id(100);
        let (first_lease, first_transition) = match begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            Some(100),
        )
        .await
        {
            PreviewScreenStartRegistration::Started { lease, transition } => (lease, transition),
            other => panic!("first layout must own a fresh generation: {other:?}"),
        };
        let stale_owner = PreviewScreenStartingIdentity {
            source_key: source_key.clone(),
            generation: first_lease.generation,
            layout_intent_id: Some(100),
        };

        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(101);
        }
        let winner = match begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            Some(101),
        )
        .await
        {
            PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity: Some(identity),
            } => identity,
            other => panic!("same-key winner must inherit the generation: {other:?}"),
        };
        assert_eq!(winner.generation, first_lease.generation);
        assert_eq!(winner.layout_intent_id, Some(101));

        assert!(matches!(
            begin_screen_start(
                &state,
                start_key,
                starting_screen_status(&source_key, &video),
                Some(100),
            )
            .await,
            PreviewScreenStartRegistration::RejectedSuperseded(_)
        ));
        assert_eq!(
            state.preview_screen.lock().await.starting_layout_intent_id,
            Some(101),
            "a delayed superseded source task must not steal timeout ownership backward"
        );
        let transition_guard = acquire_preview_screen_transition(&state).await;
        assert!(
            begin_preview_screen_stop_if_starting_with_transition(
                &state,
                transition_guard,
                &stale_owner,
            )
            .await
            .is_none(),
            "superseded layout token must stop matching after ownership transfer"
        );

        finish_screen_transition_turn(&first_transition.order, first_transition.sequence);
        let transition_guard = acquire_preview_screen_transition(&state).await;
        let stop = begin_preview_screen_stop_if_starting_with_transition(
            &state,
            transition_guard,
            &winner,
        )
        .await
        .expect("winning layout retains exact timeout cleanup authority");
        let status = finish_preview_screen_stop(stop).await;
        assert_ne!(status.state, PreviewScreenState::Starting);
    }

    #[tokio::test]
    async fn public_screen_join_revokes_layout_timeout_owner() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        state.publish_latest_layout_intent_id(200);
        let (lease, transition) = match begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            Some(200),
        )
        .await
        {
            PreviewScreenStartRegistration::Started { lease, transition } => (lease, transition),
            other => panic!("layout must own a fresh generation: {other:?}"),
        };
        let layout_owner = PreviewScreenStartingIdentity {
            source_key: source_key.clone(),
            generation: lease.generation,
            layout_intent_id: Some(200),
        };
        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(201);
        }
        assert!(matches!(
            begin_screen_start(
                &state,
                start_key,
                starting_screen_status(&source_key, &video),
                None,
            )
            .await,
            PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity: None
            }
        ));
        assert_eq!(
            state.preview_screen.lock().await.starting_layout_intent_id,
            None
        );
        let transition_guard = acquire_preview_screen_transition(&state).await;
        assert!(
            begin_preview_screen_stop_if_starting_with_transition(
                &state,
                transition_guard,
                &layout_owner,
            )
            .await
            .is_none(),
            "layout timeout cannot cancel a public-owned generation"
        );

        finish_screen_transition_turn(&transition.order, transition.sequence);
        let stop = begin_preview_screen_stop(&state).await;
        let status = finish_preview_screen_stop(stop).await;
        assert_ne!(status.state, PreviewScreenState::Starting);
    }

    #[tokio::test]
    async fn queued_screen_supervisor_survives_newer_layout_adoption() {
        assert_queued_screen_supervisor_survives_owner_transfer(Some(101)).await;
    }

    #[tokio::test]
    async fn queued_screen_supervisor_survives_public_owner_transfer() {
        assert_queued_screen_supervisor_survives_owner_transfer(None).await;
    }

    #[tokio::test(start_paused = true)]
    async fn screen_stop_response_timeout_does_not_release_source_transition_fence() {
        let state = test_state();
        let video = test_video();
        let blocker = {
            let mut slot = state.preview_screen.lock().await;
            allocate_screen_transition_ticket(&mut slot)
        };
        test_install_starting_screen_generation(&state, "screen:screencapturekit:5", &video, None)
            .await;
        let stop = begin_preview_screen_stop(&state).await;
        let transition_snapshot = state.source_transition_fence.observe();
        let response = tokio::spawn(finish_preview_screen_stop(stop));

        tokio::time::advance(SCREEN_TRANSITION_CALLER_WAIT_TIMEOUT + Duration::from_secs(1)).await;
        let status = response.await.expect("bounded screen stop response task");
        assert_eq!(status.state, PreviewScreenState::SourceMissing);
        let mut transition_wait = Box::pin(transition_snapshot.wait());
        assert!(
            futures_util::poll!(&mut transition_wait).is_pending(),
            "caller timeout must not release physical screen transition ownership"
        );

        finish_screen_transition_turn(&blocker.order, blocker.sequence);
        transition_wait.await;
    }

    #[tokio::test]
    async fn cancelling_same_key_waiter_does_not_cancel_native_owner() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        let transition = match begin_screen_start(
            &state,
            start_key.clone(),
            starting_screen_status(&source_key, &video),
            None,
        )
        .await
        {
            PreviewScreenStartRegistration::Started { transition, .. } => transition,
            PreviewScreenStartRegistration::JoinExisting { .. } => panic!("first start must own"),
            PreviewScreenStartRegistration::Reused { .. } => panic!("first start cannot reuse"),
            PreviewScreenStartRegistration::RejectedSuperseded(_)
            | PreviewScreenStartRegistration::RejectedShutdown(_) => {
                panic!("start cannot be rejected before shutdown")
            }
        };
        assert_eq!(
            begin_screen_start(
                &state,
                start_key.clone(),
                starting_screen_status(&source_key, &video),
                None,
            )
            .await,
            PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity: None,
            }
        );

        let starts = Arc::new(AtomicU64::new(0));
        let active = Arc::new(AtomicU64::new(0));
        let max_active = Arc::new(AtomicU64::new(0));
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let completion = queue_fake_screen_transition(
            transition,
            Arc::clone(&starts),
            Arc::clone(&active),
            Arc::clone(&max_active),
            entered_tx,
            release_rx,
        );
        entered_rx.await.expect("fake native start");

        let waiter_state = state.clone();
        let waiter =
            tokio::spawn(async move { wait_for_screen_start(&waiter_state, &start_key).await });
        tokio::task::yield_now().await;
        waiter.abort();
        let _ = waiter.await;
        assert_eq!(active.load(Ordering::SeqCst), 1);

        release_tx.send(()).expect("release fake native");
        completion
            .await
            .expect("owner completes after waiter abort");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn post_admission_owner_abort_cannot_abandon_detached_transition() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = test_screen_start_key(source_key.clone(), &video);
        let starts = Arc::new(AtomicU64::new(0));
        let active = Arc::new(AtomicU64::new(0));
        let max_active = Arc::new(AtomicU64::new(0));
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let (queued_tx, queued_rx) = oneshot::channel();
        let caller_state = state.clone();
        let caller_starts = Arc::clone(&starts);
        let caller_active = Arc::clone(&active);
        let caller_max_active = Arc::clone(&max_active);
        let caller = tokio::spawn(async move {
            let transition = match begin_screen_start(
                &caller_state,
                start_key,
                starting_screen_status(&source_key, &video),
                None,
            )
            .await
            {
                PreviewScreenStartRegistration::Started { transition, .. } => transition,
                PreviewScreenStartRegistration::JoinExisting { .. } => {
                    panic!("first start must own")
                }
                PreviewScreenStartRegistration::Reused { .. } => panic!("first start cannot reuse"),
                PreviewScreenStartRegistration::RejectedSuperseded(_)
                | PreviewScreenStartRegistration::RejectedShutdown(_) => {
                    panic!("start cannot be rejected before shutdown")
                }
            };
            // There is intentionally no await between admission returning and
            // this synchronous spawn. Cancellation can only happen after the
            // detached owner exists.
            let completion = queue_fake_screen_transition(
                transition,
                caller_starts,
                caller_active,
                caller_max_active,
                entered_tx,
                release_rx,
            );
            let _ = queued_tx.send(());
            let _ = completion.await;
        });
        queued_rx.await.expect("transition queued after admission");
        entered_rx.await.expect("detached owner entered");
        caller.abort();
        let _ = caller.await;
        assert_eq!(active.load(Ordering::SeqCst), 1);

        release_tx.send(()).expect("release detached owner");
        tokio::time::timeout(Duration::from_secs(1), async {
            while active.load(Ordering::SeqCst) != 0
                || state
                    .preview_screen
                    .lock()
                    .await
                    .transition_order
                    .completed
                    .load(Ordering::SeqCst)
                    != 1
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("detached owner must finish after caller abort");
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(
            state
                .preview_screen
                .lock()
                .await
                .transition_order
                .completed
                .load(Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn different_key_screen_layout_rechecks_supersession_after_registry_wait() {
        let state = test_state();
        let video = test_video();
        let current_key = SourceKey::screen("screen:screencapturekit:4");
        let stale_key = SourceKey::screen("screen:screencapturekit:5");
        state.publish_latest_layout_intent_id(300);
        let current_lease = match begin_screen_start(
            &state,
            test_screen_start_key(current_key.clone(), &video),
            starting_screen_status(&current_key, &video),
            Some(300),
        )
        .await
        {
            PreviewScreenStartRegistration::Started { lease, .. } => lease,
            other => panic!("current layout must own a fresh generation: {other:?}"),
        };
        let registry_guard = state.source_registry.lock().await;
        let registry_before = registry_guard.snapshot();
        let blocked_state = state.clone();
        let blocked_video = video.clone();
        let blocked_key = stale_key.clone();
        let blocked = tokio::spawn(async move {
            begin_screen_start(
                &blocked_state,
                test_screen_start_key(blocked_key.clone(), &blocked_video),
                starting_screen_status(&blocked_key, &blocked_video),
                Some(300),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            while state.preview_screen.try_lock().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("different-key screen admission must reach the registry wait");
        {
            let _layout_admission = state.lock_layout_source_admission();
            state.publish_latest_layout_intent_id(301);
        }
        drop(registry_guard);
        let stale = blocked.await.expect("blocked screen admission task");

        assert!(matches!(
            stale,
            PreviewScreenStartRegistration::RejectedSuperseded(_)
        ));
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.start_generation, current_lease.generation);
        assert_eq!(slot.starting.as_ref(), Some(&current_lease.key));
        assert_eq!(slot.source_key.as_ref(), Some(&current_key));
        assert_eq!(slot.transition_sequence, 1);
        drop(slot);
        assert_eq!(
            state.source_registry.lock().await.snapshot(),
            registry_before
        );
    }

    #[tokio::test]
    async fn cancellation_while_waiting_for_registry_admission_leaves_no_preview_consumer_leak() {
        let state = test_state();
        let video = test_video();
        let old_source_key = SourceKey::screen("screen:screencapturekit:4");
        let new_source_key = SourceKey::screen("screen:screencapturekit:5");
        let mut old_status = starting_screen_status(&old_source_key, &video);
        old_status.state = PreviewScreenState::Live;
        old_status.message = Some("Existing screen session remains live.".to_string());
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(old_source_key.clone());
            slot.status = old_status.clone();
            slot.start_generation = 7;
        }

        let mut registry_guard = state.source_registry.lock().await;
        registry_guard.acquire(old_source_key.clone(), SourceConsumerReason::Preview);
        registry_guard.set_status(old_source_key.clone(), SourceLifecycleStatus::Live);

        let caller_state = state.clone();
        let caller_new_source_key = new_source_key.clone();
        let caller_video = video.clone();
        let caller = tokio::spawn(async move {
            begin_screen_start(
                &caller_state,
                test_screen_start_key(caller_new_source_key.clone(), &caller_video),
                starting_screen_status(&caller_new_source_key, &caller_video),
                None,
            )
            .await
        });

        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if state.preview_screen.try_lock().is_err() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("start admission must reach the registry boundary");
        caller.abort();
        assert!(
            caller
                .await
                .expect_err("admission caller must abort")
                .is_cancelled()
        );
        drop(registry_guard);

        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.source_key.as_ref(), Some(&old_source_key));
        assert_eq!(slot.status, old_status);
        assert_eq!(slot.start_generation, 7);
        assert!(slot.starting.is_none());
        assert_eq!(slot.transition_sequence, 0);
        drop(slot);

        let snapshot = state.source_registry.lock().await.snapshot();
        let old_entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.key == old_source_key)
            .expect("old source registry entry");
        assert_eq!(old_entry.consumers, vec![SourceConsumerReason::Preview]);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.key != new_source_key),
            "a cancelled admission must not register the new Preview consumer"
        );
    }

    #[tokio::test]
    async fn fake_native_startup_timeout_stops_and_reaps_owner() {
        let state = test_state();
        let transition = {
            let mut slot = state.preview_screen.lock().await;
            allocate_screen_transition_ticket(&mut slot)
        };
        let active = Arc::new(AtomicU64::new(0));
        let stops = Arc::new(AtomicU64::new(0));
        let worker_active = Arc::clone(&active);
        let worker_stops = Arc::clone(&stops);
        let (entered_tx, entered_rx) = oneshot::channel();
        let (completion_tx, completion_rx) = oneshot::channel();
        tokio::spawn(async move {
            wait_for_screen_transition_turn(&transition.order, transition.sequence).await;
            worker_active.fetch_add(1, Ordering::SeqCst);
            let _ = entered_tx.send(());
            assert!(
                tokio::time::timeout(Duration::from_millis(20), std::future::pending::<()>())
                    .await
                    .is_err(),
                "fake startup readiness must time out"
            );
            worker_stops.fetch_add(1, Ordering::SeqCst);
            worker_active.fetch_sub(1, Ordering::SeqCst);
            finish_screen_transition_turn(&transition.order, transition.sequence);
            let _ = completion_tx.send(());
        });

        entered_rx.await.expect("fake native owner entered");
        completion_rx.await.expect("timed-out owner reaped");
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(
            state
                .preview_screen
                .lock()
                .await
                .transition_order
                .completed
                .load(Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn panic_after_native_spawn_reaps_owner_before_fifo_replacement_starts() {
        let state = test_state();
        let video = test_video();
        let old_source_key = SourceKey::screen("screen:screencapturekit:4");
        let new_source_key = SourceKey::screen("screen:screencapturekit:5");
        let lease = PreviewScreenStartLease {
            key: test_screen_start_key(new_source_key.clone(), &video),
            generation: 2,
        };
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let (first, second) = {
            let mut slot = state.preview_screen.lock().await;
            slot.start_generation = lease.generation;
            slot.starting = Some(lease.key.clone());
            slot.source_key = Some(new_source_key.clone());
            slot.status = starting_screen_status(&new_source_key, &video);
            slot.active_generation = Some(1);
            slot.active = Some(NativeScreenPreviewThread {
                shared,
                source: SelectedScreenSource {
                    source_id: old_source_key.id,
                    source_kind: PreviewScreenSourceKind::Screen,
                    callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                    display_id: Some(4),
                    window_id: None,
                },
                ffmpeg_path: "ffmpeg".to_string(),
                video: video.clone(),
                include_cursor: true,
                exclude_current_process_windows: false,
                protected_overlay_window_ids: Vec::new(),
            });
            (
                allocate_screen_transition_ticket(&mut slot),
                allocate_screen_transition_ticket(&mut slot),
            )
        };
        let live_sessions = Arc::new(AtomicU64::new(0));
        let max_live_sessions = Arc::new(AtomicU64::new(0));
        let thread_live_sessions = Arc::clone(&live_sessions);
        let thread_max_live_sessions = Arc::clone(&max_live_sessions);
        let (stop_tx, stop_rx) = std_mpsc::channel();
        let (release_tx, release_rx) = std_mpsc::channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_seen_tx, stop_seen_rx) = oneshot::channel();
        let (exited_tx, exited_rx) = oneshot::channel();
        let native = thread::spawn(move || {
            let live = thread_live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
            thread_max_live_sessions.fetch_max(live, Ordering::SeqCst);
            let _ = ready_tx.send(());
            let _ = stop_rx.recv();
            let _ = stop_seen_tx.send(());
            let _ = release_rx.recv();
            thread_live_sessions.fetch_sub(1, Ordering::SeqCst);
            let _ = exited_tx.send(());
        });
        ready_rx.await.expect("fake native screen readiness");

        let first_state = state.clone();
        let first_lease = lease.clone();
        let first_task = tokio::spawn(async move {
            wait_for_screen_transition_turn(&first.order, first.sequence).await;
            let turn = PreviewScreenTransitionTurn::new(Arc::clone(&first.order), first.sequence);
            let mut supervisor = first.native_supervisor.lock().await;
            supervisor.active = Some(OwnedNativeScreenPreviewThread {
                stop_tx: Arc::new(stop_tx),
                join_handle: Some(native),
            });
            let panicked = std::panic::AssertUnwindSafe(async {
                panic!("injected panic after native ownership registration");
            })
            .catch_unwind()
            .await;
            assert!(panicked.is_err());
            let status = retire_panicked_screen_generation(
                &first_state,
                &mut supervisor,
                &first_lease,
                failed_status(
                    Some(first_lease.key.source_key.id.clone()),
                    Some(PreviewScreenSourceKind::Screen),
                    first_lease.key.target_fps,
                    true,
                    false,
                    "Injected screen transition panic.".to_string(),
                ),
                None,
            )
            .await;
            assert_eq!(status.state, PreviewScreenState::Failed);
            drop(supervisor);
            drop(turn);
        });
        stop_seen_rx
            .await
            .expect("panic cleanup must signal the native owner");

        let second_live_sessions = Arc::clone(&live_sessions);
        let second_max_live_sessions = Arc::clone(&max_live_sessions);
        let (second_started_tx, mut second_started_rx) = oneshot::channel();
        let second_task = tokio::spawn(async move {
            wait_for_screen_transition_turn(&second.order, second.sequence).await;
            let turn = PreviewScreenTransitionTurn::new(Arc::clone(&second.order), second.sequence);
            let supervisor = second.native_supervisor.lock().await;
            assert!(supervisor.active.is_none());
            let live = second_live_sessions.fetch_add(1, Ordering::SeqCst) + 1;
            second_max_live_sessions.fetch_max(live, Ordering::SeqCst);
            let _ = second_started_tx.send(());
            second_live_sessions.fetch_sub(1, Ordering::SeqCst);
            drop(supervisor);
            drop(turn);
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut second_started_rx)
                .await
                .is_err(),
            "replacement must remain queued until the panicked owner is joined"
        );
        assert_eq!(live_sessions.load(Ordering::SeqCst), 1);
        release_tx
            .send(())
            .expect("release fake native screen join");
        exited_rx.await.expect("fake native screen exit");
        first_task.await.expect("panic cleanup transition");
        second_started_rx
            .await
            .expect("replacement starts after native join");
        second_task.await.expect("replacement transition");
        assert_eq!(live_sessions.load(Ordering::SeqCst), 0);
        assert_eq!(max_live_sessions.load(Ordering::SeqCst), 1);
        let slot = state.preview_screen.lock().await;
        assert!(slot.active.is_none());
        assert!(slot.active_generation.is_none());
        assert_eq!(slot.status.state, PreviewScreenState::Failed);
        drop(slot);
        assert_eq!(
            state
                .preview_screen
                .lock()
                .await
                .transition_order
                .completed
                .load(Ordering::SeqCst),
            2
        );
    }

    #[tokio::test]
    async fn stuck_join_returns_bounded_and_never_overlaps_next_start() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        {
            let mut slot = state.preview_screen.lock().await;
            slot.status = starting_screen_status(&source_key, &video);
        }
        let (first, second) = {
            let mut slot = state.preview_screen.lock().await;
            (
                allocate_screen_transition_ticket(&mut slot),
                allocate_screen_transition_ticket(&mut slot),
            )
        };
        let active = Arc::new(AtomicU64::new(0));
        let max_active = Arc::new(AtomicU64::new(0));
        let first_active = Arc::clone(&active);
        let first_max = Arc::clone(&max_active);
        let (join_entered_tx, join_entered_rx) = oneshot::channel();
        let (join_release_tx, join_release_rx) = oneshot::channel();
        let (first_completion_tx, first_completion_rx) = oneshot::channel();
        tokio::spawn(async move {
            wait_for_screen_transition_turn(&first.order, first.sequence).await;
            let active_now = first_active.fetch_add(1, Ordering::SeqCst) + 1;
            first_max.fetch_max(active_now, Ordering::SeqCst);
            let _ = join_entered_tx.send(());
            let _ = join_release_rx.await;
            first_active.fetch_sub(1, Ordering::SeqCst);
            finish_screen_transition_turn(&first.order, first.sequence);
            let _ = first_completion_tx.send(idle_status(Some("joined".to_string())));
        });

        let second_active = Arc::clone(&active);
        let second_max = Arc::clone(&max_active);
        let (second_started_tx, mut second_started_rx) = oneshot::channel();
        let (second_completion_tx, second_completion_rx) = oneshot::channel();
        tokio::spawn(async move {
            wait_for_screen_transition_turn(&second.order, second.sequence).await;
            let active_now = second_active.fetch_add(1, Ordering::SeqCst) + 1;
            second_max.fetch_max(active_now, Ordering::SeqCst);
            let _ = second_started_tx.send(());
            second_active.fetch_sub(1, Ordering::SeqCst);
            finish_screen_transition_turn(&second.order, second.sequence);
            let _ = second_completion_tx.send(());
        });

        join_entered_rx.await.expect("fake join became stuck");
        let started_at = Instant::now();
        let status = await_screen_transition_completion_with_timeout(
            &state,
            first_completion_rx,
            Duration::from_millis(20),
        )
        .await;
        assert_eq!(status.state, PreviewScreenState::Starting);
        assert!(started_at.elapsed() < Duration::from_millis(500));
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut second_started_rx)
                .await
                .is_err(),
            "next native start must remain queued behind the stuck join"
        );
        assert_eq!(active.load(Ordering::SeqCst), 1);

        join_release_tx.send(()).expect("release fake join");
        second_started_rx.await.expect("next start after full join");
        second_completion_rx
            .await
            .expect("second transition complete");
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn selects_window_source_before_screen_source() {
        let params = screen_params(
            Some("screen:screencapturekit:5"),
            Some("window:screencapturekit:42"),
        );

        let selected = selected_screen_source(&params).unwrap();

        assert_eq!(selected.source_kind, PreviewScreenSourceKind::Window);
        assert!(selected.callback_cadence.is_authoritative());
        assert_eq!(selected.window_id, Some(42));
        assert_eq!(selected.display_id, None);
    }

    #[test]
    fn selects_screen_source_when_no_window_source_exists() {
        let params = screen_params(Some("screen:screencapturekit:5"), None);

        let selected = selected_screen_source(&params).unwrap();

        assert_eq!(selected.source_kind, PreviewScreenSourceKind::Screen);
        assert!(selected.callback_cadence.is_authoritative());
        assert_eq!(selected.display_id, Some(5));
    }

    #[test]
    fn selects_windows_dxgi_screen_source() {
        let params = screen_params(Some("screen:dxgi:00000000000003f1:2"), None);

        let selected = selected_screen_source(&params).unwrap();

        assert_eq!(selected.source_kind, PreviewScreenSourceKind::Screen);
        assert_eq!(
            selected.callback_cadence,
            ScreenCaptureCallbackCadence::DamageDriven
        );
        assert_eq!(selected.source_id, "screen:dxgi:00000000000003f1:2");
        // No number to capture by: the monitor is looked up at each open.
        assert_eq!(selected.display_id, None);
        assert_eq!(
            source_key_for_source(&selected),
            SourceKey::screen(selected.source_id.clone())
        );
    }

    #[test]
    fn selects_windows_gdigrab_screen_source() {
        let params = screen_params(Some("screen:gdigrab:desktop"), None);

        let selected = selected_screen_source(&params).unwrap();

        assert_eq!(selected.source_kind, PreviewScreenSourceKind::Screen);
        assert_eq!(
            selected.callback_cadence,
            ScreenCaptureCallbackCadence::DamageDriven
        );
        assert_eq!(selected.source_id, "screen:gdigrab:desktop");
        assert_eq!(selected.display_id, None);
        assert_eq!(
            source_key_for_source(&selected),
            SourceKey::screen(selected.source_id.clone())
        );
    }

    #[test]
    fn windows_screen_preview_ffmpeg_args_emit_raw_bgra_frames() {
        let config = NativeScreenPreviewConfig {
            source_id: "screen:dxgi:00000000000003f1:2".to_string(),
            source_kind: PreviewScreenSourceKind::Screen,
            display_id: None,
            window_id: None,
            ffmpeg_path: "C:\\ffmpeg\\bin\\ffmpeg.exe".to_string(),
            video: test_video(),
            include_cursor: true,
            exclude_current_process_windows: false,
            protected_overlay_window_ids: Vec::new(),
            consent_cancel: Arc::new(AtomicBool::new(false)),
        };
        // The number comes only from a look-up of the monitor.
        assert!(windows_screen_preview_backend(&config, None).is_err());
        let backend = windows_screen_preview_backend(&config, Some(2)).unwrap();
        let (width, height) = windows_screen_preview_output_dimensions(&config);
        let args = windows_screen_preview_ffmpeg_args(&backend, width, height, 30, true);

        assert_eq!(
            backend,
            crate::capture_input::WindowsScreenCaptureBackend::Ddagrab { output_index: 2 }
        );
        assert_eq!((width, height), (1920, 1080));
        assert!(args.windows(2).any(|pair| pair == ["-f", "lavfi"]));
        assert!(args.iter().any(|arg| arg.contains("ddagrab=output_idx=2")));
        assert!(args.iter().any(|arg| arg.contains("draw_mouse=1")));
        assert!(args.iter().any(|arg| arg.contains("scale=1920:1080")));
        assert!(!args.iter().any(|arg| arg.starts_with("fps=")));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-fps_mode", "passthrough"])
        );
        assert!(args.windows(2).any(|pair| pair == ["-pix_fmt", "bgra"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "rawvideo"]));
        assert_eq!(args.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn windows_gdigrab_preview_uses_desktop_backend() {
        let config = NativeScreenPreviewConfig {
            source_id: "screen:gdigrab:desktop".to_string(),
            source_kind: PreviewScreenSourceKind::Screen,
            display_id: None,
            window_id: None,
            ffmpeg_path: "ffmpeg".to_string(),
            video: test_video(),
            include_cursor: false,
            exclude_current_process_windows: false,
            protected_overlay_window_ids: Vec::new(),
            consent_cancel: Arc::new(AtomicBool::new(false)),
        };
        let backend = windows_screen_preview_backend(&config, None).unwrap();
        let args = windows_screen_preview_ffmpeg_args(&backend, 1280, 720, 30, false);

        assert_eq!(
            backend,
            crate::capture_input::WindowsScreenCaptureBackend::GdiGrabDesktop
        );
        assert!(args.windows(2).any(|pair| pair == ["-f", "gdigrab"]));
        assert!(args.windows(2).any(|pair| pair == ["-i", "desktop"]));
        assert!(args.windows(2).any(|pair| pair == ["-draw_mouse", "0"]));
    }

    #[test]
    fn a_returned_windows_monitor_starts_again_and_another_one_never_does() {
        const CHOSEN: &str = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
        const OTHER: &str = "screen:dxgi:monitor:ffeeddccbbaa99887766554433221100";
        let listed = |id: &str| crate::protocol::Device {
            app: None,
            window_title: None,
            display_uuid: None,
            alternate_id: None,
            builtin: None,
            only_known_display: None,
            id: id.to_string(),
            name: "Acme 27".to_string(),
            kind: crate::protocol::DeviceKind::Screen,
            status: crate::protocol::DeviceStatus::Available,
            detail: None,
            width: Some(1920),
            height: Some(1080),
        };
        let mut slot = initial_preview_screen_state();
        slot.source_key = Some(SourceKey::screen(CHOSEN));
        slot.last_start = Some(PreviewScreenStartKey {
            source_key: SourceKey::screen(CHOSEN),
            ffmpeg_path: "ffmpeg".to_string(),
            video: test_video(),
            target_fps: 30,
            protected_overlay_window_ids: vec![7],
        });
        let again = |slot: &PreviewScreenRuntime, ids: &[&str]| {
            let devices: Vec<_> = ids.iter().map(|id| listed(id)).collect();
            returned_windows_screen_start(slot, &devices)
        };
        for state in [
            PreviewScreenState::Failed,
            PreviewScreenState::SourceMissing,
        ] {
            slot.status.state = state;
            // Unplugged: the monitor still here is no replacement.
            assert!(again(&slot, &[OTHER]).is_none());
            let params = again(&slot, &[OTHER, CHOSEN]).expect("the monitor is back");
            assert_eq!(params.sources.screen_id.as_deref(), Some(CHOSEN));
            assert_eq!(params.protected_overlay_window_ids, [7]);
        }
        slot.status.state = PreviewScreenState::Live;
        assert!(again(&slot, &[CHOSEN]).is_none(), "a running capture stays");
        slot.status.state = PreviewScreenState::SourceMissing;
        slot.source_key = None;
        assert!(again(&slot, &[CHOSEN]).is_none(), "a stopped one stays off");
    }

    #[tokio::test]
    async fn a_windows_capture_that_just_ended_is_not_reused_and_can_return_at_once() {
        const CHOSEN: &str = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
        const MAC: &str = "screen:screencapturekit:5";
        let video = test_video();
        for (id, reusable_after_error) in [(CHOSEN, false), (MAC, true)] {
            let state = test_state();
            test_install_live_screen_generation(&state, id, 7, 3, &video).await;
            let key = PreviewScreenStartKey {
                source_key: SourceKey::screen(id),
                ffmpeg_path: resolve_ffmpeg_path(None),
                video: video.clone(),
                target_fps: video.fps,
                protected_overlay_window_ids: Vec::new(),
            };
            let devices = [crate::protocol::Device {
                app: None,
                window_title: None,
                display_uuid: None,
                alternate_id: None,
                builtin: None,
                only_known_display: None,
                id: id.to_string(),
                name: "Acme 27".to_string(),
                kind: crate::protocol::DeviceKind::Screen,
                status: crate::protocol::DeviceStatus::Available,
                detail: None,
                width: Some(1920),
                height: Some(1080),
            }];
            let mut slot = state.preview_screen.lock().await;
            slot.last_start = Some(key.clone());
            assert!(reuse_current_screen_source_locked(&mut slot, &key).is_some());
            assert!(returned_windows_screen_start(&slot, &devices).is_none());

            // The capture thread ended; the status still says live.
            slot.active
                .as_ref()
                .unwrap()
                .shared
                .lock()
                .unwrap()
                .last_error = Some(SCREEN_NOT_CONNECTED_MESSAGE.to_string());
            assert_eq!(slot.status.state, PreviewScreenState::Live);
            assert_eq!(
                reuse_current_screen_source_locked(&mut slot, &key).is_some(),
                reusable_after_error,
                "{id}"
            );
            assert_eq!(
                returned_windows_screen_start(&slot, &devices).is_none(),
                reusable_after_error,
                "{id}"
            );
        }
    }

    #[tokio::test]
    async fn a_returned_monitor_never_starts_over_an_off_or_another_pick() {
        const CHOSEN: &str = "screen:dxgi:monitor:00112233445566778899aabbccddeeff";
        const OTHER: &str = "screen:dxgi:monitor:ffeeddccbbaa99887766554433221100";
        let video = test_video();
        let key = PreviewScreenStartKey {
            source_key: SourceKey::screen(CHOSEN),
            ffmpeg_path: resolve_ffmpeg_path(None),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        };
        let ended = async || {
            let state = test_state();
            test_install_live_screen_generation(&state, CHOSEN, 7, 3, &video).await;
            let slot = state.preview_screen.lock().await;
            let active = slot.active.as_ref().unwrap();
            active.shared.lock().unwrap().last_error =
                Some(SCREEN_NOT_CONNECTED_MESSAGE.to_string());
            drop(slot);
            state
        };
        let returned = async |state: &AppState| {
            let status = state.preview_screen.lock().await.status.clone();
            begin_screen_start_for(state, key.clone(), status, None, true).await
        };

        let state = ended().await;
        assert!(matches!(
            returned(&state).await,
            PreviewScreenStartRegistration::Started { .. }
        ));

        // Screen Off, after the restart was decided and before it began.
        let state = ended().await;
        stop_preview_screen(&state).await;
        assert!(matches!(
            returned(&state).await,
            PreviewScreenStartRegistration::RejectedSuperseded(_)
        ));
        assert!(state.preview_screen.lock().await.source_key.is_none());

        // Another screen, picked in the same moment.
        let state = ended().await;
        test_install_live_screen_generation(&state, OTHER, 8, 1, &video).await;
        assert!(matches!(
            returned(&state).await,
            PreviewScreenStartRegistration::RejectedSuperseded(_)
        ));
        assert_eq!(
            state.preview_screen.lock().await.source_key,
            Some(SourceKey::screen(OTHER))
        );
    }

    #[test]
    fn a_lost_windows_monitor_is_looked_for_once_when_its_capture_ends() {
        let mut status = initial_preview_screen_state().status;
        status.state = PreviewScreenState::Failed;
        status.message = Some(SCREEN_NOT_CONNECTED_MESSAGE.to_string());
        assert!(windows_screen_just_left(&PreviewScreenState::Live, &status));
        assert!(!windows_screen_just_left(
            &PreviewScreenState::Failed,
            &status
        ));
        // Another failure is not a lost monitor: no restart loop.
        status.message = Some("readback failed".to_string());
        assert!(!windows_screen_just_left(
            &PreviewScreenState::Live,
            &status
        ));
    }

    #[test]
    fn ignores_non_native_screen_sources() {
        let params = screen_params(Some("screen:avfoundation:1"), None);

        assert!(selected_screen_source(&params).is_none());
    }

    #[test]
    fn source_key_preserves_screen_or_window_kind() {
        let screen =
            selected_screen_source(&screen_params(Some("screen:screencapturekit:5"), None))
                .unwrap();
        let window =
            selected_screen_source(&screen_params(None, Some("window:screencapturekit:42")))
                .unwrap();

        assert_eq!(
            source_key_for_source(&screen),
            SourceKey::screen("screen:screencapturekit:5")
        );
        assert_eq!(
            source_key_for_source(&window),
            SourceKey::window("window:screencapturekit:42")
        );
    }

    #[test]
    fn protected_overlay_window_ids_are_normalized_and_exact() {
        let ids = normalized_protected_overlay_window_ids(vec![42, 0, 7, 42]);

        assert_eq!(ids, vec![7, 42]);
        assert!(should_exclude_protected_overlay_window(42, &ids));
        assert!(should_exclude_protected_overlay_window(7, &ids));
        assert!(!should_exclude_protected_overlay_window(4, &ids));
        assert!(!should_exclude_protected_overlay_window(420, &ids));
    }

    #[tokio::test]
    async fn rejects_protected_overlay_window_as_selected_source() {
        let state = test_state();
        let mut params = screen_params(None, Some("window:screencapturekit:42"));
        params.protected_overlay_window_ids = vec![42];

        let status = start_preview_screen(state, params).await;

        assert_eq!(status.state, PreviewScreenState::SourceMissing);
        assert_eq!(
            status.source_id.as_deref(),
            Some("window:screencapturekit:42")
        );
        assert_eq!(status.source_kind, Some(PreviewScreenSourceKind::Window));
        assert_eq!(
            status.message.as_deref(),
            Some(
                "This Videorc window is hidden from capture and cannot be selected as a capture source."
            )
        );
    }

    #[tokio::test]
    async fn layout_invalid_screen_sources_do_not_mutate_public_start() {
        let state = test_state();
        let video = test_video();
        let public_identity = test_install_starting_screen_generation(
            &state,
            "screen:screencapturekit:5",
            &video,
            None,
        )
        .await;
        let public_status = state.preview_screen.lock().await.status.clone();
        let registry_before = state.source_registry.lock().await.snapshot();
        state.publish_latest_layout_intent_id(400);
        let missing = screen_params(None, None);
        let mut protected = screen_params(None, Some("window:screencapturekit:42"));
        protected.protected_overlay_window_ids = vec![42];

        for params in [missing, protected] {
            let result = start_preview_screen_with_restart_signal(
                state.clone(),
                params,
                None,
                Some(400),
                None,
                false,
            )
            .await;
            assert_eq!(result.status.state, PreviewScreenState::SourceMissing);
            assert!(result.admitted_starting_identity.is_none());
            let slot = state.preview_screen.lock().await;
            assert_eq!(
                screen_starting_identity_from_slot(&slot),
                Some(public_identity.clone())
            );
            assert_eq!(slot.status, public_status);
            assert_eq!(slot.transition_sequence, 0);
            drop(slot);
            assert_eq!(
                state.source_registry.lock().await.snapshot(),
                registry_before
            );
        }
    }

    #[tokio::test]
    async fn public_invalid_screen_sources_still_stop_and_publish_missing_status() {
        let video = test_video();
        let missing = screen_params(None, None);
        let mut protected = screen_params(None, Some("window:screencapturekit:42"));
        protected.protected_overlay_window_ids = vec![42];

        for params in [missing, protected] {
            let state = test_state();
            let public_identity = test_install_starting_screen_generation(
                &state,
                "screen:screencapturekit:5",
                &video,
                None,
            )
            .await;

            let status = start_preview_screen(state.clone(), params).await;

            assert_eq!(status.state, PreviewScreenState::SourceMissing);
            let slot = state.preview_screen.lock().await;
            assert!(slot.starting.is_none());
            assert_eq!(slot.status, status);
            drop(slot);
            let snapshot = state.source_registry.lock().await.snapshot();
            assert!(snapshot.entries.iter().all(|entry| {
                entry.key != public_identity.source_key
                    || !entry.consumers.contains(&SourceConsumerReason::Preview)
            }));
        }
    }

    #[test]
    fn downscales_screen_preview_png_payload() {
        let bytes = vec![255; 8 * 4 * 4];

        let (scaled, width, height) = downscale_rgba_for_preview(bytes, 8, 4, 4);

        assert_eq!(width, 4);
        assert_eq!(height, 2);
        assert_eq!(scaled.len(), 4 * 2 * 4);
    }

    #[test]
    fn downscales_screen_preview_with_filtered_sampling() {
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
    fn screen_png_width_defaults_and_clamps_requested_quality() {
        assert_eq!(preview_screen_png_max_width(None), 1600);
        assert_eq!(preview_screen_png_max_width(Some(0)), 1);
        assert_eq!(preview_screen_png_max_width(Some(1920)), 1920);
        assert_eq!(preview_screen_png_max_width(Some(4096)), 2560);
    }

    #[test]
    fn production_capture_dimensions_allow_4k_output() {
        let video = test_video_with_dimensions(3840, 2160);

        assert_eq!(choose_preview_dimensions(3840, 2160, &video), (3840, 2160));
    }

    #[test]
    fn production_capture_dimensions_are_not_limited_by_debug_png_cap() {
        let video = test_video_with_dimensions(3840, 2160);

        assert_eq!(preview_screen_png_max_width(Some(4096)), 2560);
        assert_eq!(choose_preview_dimensions(3840, 2160, &video), (3840, 2160));
    }

    #[test]
    fn screen_capture_request_selects_native_4k_output_dimensions() {
        let video = test_video_with_dimensions(3840, 2160);

        let request = select_preview_screen_capture_request(
            &PreviewScreenSourceKind::Screen,
            3840,
            2160,
            &video,
            true,
            true,
        );

        assert_eq!(request.native_width, 3840);
        assert_eq!(request.native_height, 2160);
        assert_eq!(request.requested_width, 3840);
        assert_eq!(request.requested_height, 2160);
        assert_eq!(request.requested_fps, 30);
        assert!(request.include_cursor);
        assert!(request.exclude_current_process_windows);
        assert!(request.preserves_aspect_ratio);
        assert!(!request.scales_to_fit);
        assert!((1..=8).contains(&request.queue_depth));
    }

    #[test]
    fn screen_capture_request_preserves_source_aspect_ratio() {
        let video = test_video_with_dimensions(3840, 2160);

        let request = select_preview_screen_capture_request(
            &PreviewScreenSourceKind::Screen,
            3840,
            2400,
            &video,
            true,
            true,
        );

        assert_eq!(request.native_width, 3840);
        assert_eq!(request.native_height, 2400);
        assert_eq!(request.requested_width, 3456);
        assert_eq!(request.requested_height, 2160);
    }

    #[test]
    fn thread_startup_timeout_covers_screencapturekit_discovery_and_start() {
        let timeout = native_screen_preview_thread_startup_timeout();

        assert!(
            timeout
                >= SCREEN_CAPTUREKIT_DISCOVERY_TIMEOUT
                    .saturating_add(SCREEN_CAPTUREKIT_STREAM_START_TIMEOUT)
        );
        assert!(timeout > Duration::from_secs(5));
    }

    /// Plan 0010: a registered Starting generation for the phased waiter tests.
    async fn started_screen_lease(state: &AppState) -> PreviewScreenStartLease {
        let video = test_video();
        let source_key = SourceKey::screen("screen:portal:monitor");
        let start_key = PreviewScreenStartKey {
            source_key: source_key.clone(),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        };
        let mut starting = idle_status(None);
        starting.state = PreviewScreenState::Starting;
        starting.source_id = Some(source_key.id.clone());
        starting.source_kind = Some(PreviewScreenSourceKind::Screen);
        starting.message = Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string());
        match begin_screen_start(state, start_key, starting, None).await {
            PreviewScreenStartRegistration::Started { lease, .. } => lease,
            other => panic!("expected a started screen generation, got {other:?}"),
        }
    }

    fn short_startup_deadlines(phase: ScreenStartupPhase) -> Duration {
        match phase {
            ScreenStartupPhase::Starting => Duration::from_millis(400),
            ScreenStartupPhase::AwaitingConsent => Duration::from_secs(5),
            ScreenStartupPhase::AwaitingFirstFrame => Duration::from_millis(200),
        }
    }

    #[tokio::test]
    async fn a_share_dialog_outlives_the_device_deadline_and_ends_with_its_real_answer() {
        // Plan 0010: the picker answered (cancelled) after the device deadline.
        // The outcome is the portal's own answer, not a startup timeout, and
        // Record is refused fast while the dialog is open.
        let state = test_state();
        let lease = started_screen_lease(&state).await;
        let (tx, rx) = std_mpsc::channel();
        tx.send(NativeScreenStartup::AwaitingConsent).unwrap();
        let answer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(900));
            tx.send(NativeScreenStartup::PermissionNeeded(
                "Screen sharing was cancelled in the desktop portal dialog.".to_string(),
            ))
            .unwrap();
        });
        let waiter = {
            let state = state.clone();
            let lease = lease.clone();
            tokio::spawn(async move {
                await_native_screen_startup(
                    &state,
                    &lease,
                    rx,
                    &Arc::new(AtomicBool::new(false)),
                    short_startup_deadlines,
                )
                .await
            })
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while session_start_blocked_by_share_dialog(&state)
            .await
            .is_none()
        {
            assert!(
                Instant::now() < deadline,
                "the consent phase was never published"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let status = preview_screen_status(&state).await;
        assert_eq!(status.state, PreviewScreenState::Starting);
        assert_eq!(
            status.message.as_deref(),
            Some(SHARE_DIALOG_PENDING_MESSAGE)
        );

        let outcome = waiter.await.unwrap();
        answer.join().unwrap();
        assert!(
            matches!(&outcome, NativeScreenStartup::PermissionNeeded(message) if message.contains("cancelled")),
            "{outcome:?}"
        );
        assert_eq!(session_start_blocked_by_share_dialog(&state).await, None);
    }

    #[tokio::test]
    async fn a_granted_share_without_a_first_frame_names_the_sleeping_display() {
        let state = test_state();
        let lease = started_screen_lease(&state).await;
        let (tx, rx) = std_mpsc::channel();
        tx.send(NativeScreenStartup::ConsentGranted).unwrap();
        let outcome = await_native_screen_startup(
            &state,
            &lease,
            rx,
            &Arc::new(AtomicBool::new(false)),
            short_startup_deadlines,
        )
        .await;
        drop(tx);
        assert!(
            matches!(&outcome, NativeScreenStartup::SourceMissing(message) if message.contains("asleep")),
            "{outcome:?}"
        );
        assert_eq!(session_start_blocked_by_share_dialog(&state).await, None);
    }

    #[tokio::test]
    async fn a_device_start_keeps_the_single_startup_deadline() {
        let state = test_state();
        let lease = started_screen_lease(&state).await;
        let (tx, rx) = std_mpsc::channel::<NativeScreenStartup>();
        let outcome = await_native_screen_startup(
            &state,
            &lease,
            rx,
            &Arc::new(AtomicBool::new(false)),
            short_startup_deadlines,
        )
        .await;
        drop(tx);
        let NativeScreenStartup::Failed(message) = outcome else {
            panic!("expected the startup timeout");
        };
        assert!(message.starts_with("Timed out after"), "{message}");
        assert_eq!(
            cfg!(target_os = "linux"),
            !message.contains("native"),
            "{message}"
        );
    }

    #[test]
    fn linux_screen_startup_copy_never_claims_a_native_preview() {
        for phase in [
            ScreenStartupPhase::Starting,
            ScreenStartupPhase::AwaitingConsent,
            ScreenStartupPhase::AwaitingFirstFrame,
        ] {
            let expired = match phase.expired(phase.deadline()) {
                NativeScreenStartup::Failed(message)
                | NativeScreenStartup::PermissionNeeded(message)
                | NativeScreenStartup::SourceMissing(message) => message,
                other => panic!("unexpected {other:?}"),
            };
            if cfg!(target_os = "linux") {
                assert!(!phase.message().contains("native"), "{phase:?}");
                assert!(!expired.contains("native"), "{expired}");
            }
        }
        if cfg!(target_os = "linux") {
            for copy in [
                SCREEN_PREVIEW_IDLE_MESSAGE,
                SCREEN_PREVIEW_STOPPED_MESSAGE,
                SCREEN_PREVIEW_REUSED_MESSAGE,
                SCREEN_PREVIEW_REUSED_EXCLUSION_MESSAGE,
                SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE,
            ] {
                assert!(!copy.contains("ative"), "{copy}");
            }
        }
        assert_eq!(SHARE_DIALOG_WAIT, Duration::from_secs(600));
        assert!(matches!(
            ScreenStartupPhase::AwaitingConsent.expired(SHARE_DIALOG_WAIT),
            NativeScreenStartup::PermissionNeeded(message) if message.contains("10 minutes")
        ));
    }

    #[tokio::test]
    async fn record_fails_fast_while_a_share_dialog_holds_the_source_transition() {
        // Plan 0010 addendum 3: the screen start that opened the dialog holds
        // a source-transition guard until the person answers. Session start
        // must refuse with the reason, not wait (it held the ordered lane).
        let state = test_state();
        let lease = started_screen_lease(&state).await;
        let transition = state.source_transition_fence.begin();
        publish_screen_startup_phase(
            &state,
            &lease,
            ScreenStartupPhase::AwaitingConsent,
            &Arc::new(AtomicBool::new(false)),
        )
        .await;
        let refused = tokio::time::timeout(
            Duration::from_secs(2),
            crate::recording::test_admit_session_start_and_release(&state),
        )
        .await
        .expect("session start waited behind the share dialog")
        .expect_err("session start was admitted while the share dialog was open");
        assert!(refused.to_string().contains("share dialog"), "{refused}");

        // Once the dialog is answered the phase moves on and the drained
        // transition admits the start as before.
        publish_screen_startup_phase(
            &state,
            &lease,
            ScreenStartupPhase::AwaitingFirstFrame,
            &Arc::new(AtomicBool::new(false)),
        )
        .await;
        drop(transition);
        tokio::time::timeout(
            Duration::from_secs(2),
            crate::recording::test_admit_session_start_and_release(&state),
        )
        .await
        .expect("session start never drained the finished transition")
        .expect("session start refused after the dialog was answered");
    }

    #[tokio::test]
    async fn a_newer_screen_transition_ends_a_share_dialog_wait() {
        // Plan 0010: transitions run FIFO. A stop (scene without the screen,
        // another source) queued behind a start that waits on its share
        // dialog would otherwise wait for the person too.
        let state = test_state();
        let lease = started_screen_lease(&state).await;
        let consent_cancel = Arc::new(AtomicBool::new(false));
        publish_screen_startup_phase(
            &state,
            &lease,
            ScreenStartupPhase::AwaitingConsent,
            &consent_cancel,
        )
        .await;
        assert!(!consent_cancel.load(Ordering::SeqCst));
        {
            let mut slot = state.preview_screen.lock().await;
            let _ticket = allocate_screen_transition_ticket(&mut slot);
        }
        assert!(consent_cancel.load(Ordering::SeqCst));

        // A device phase is never cancelled this way: only the person-wait.
        let first_frame = Arc::new(AtomicBool::new(false));
        publish_screen_startup_phase(
            &state,
            &lease,
            ScreenStartupPhase::AwaitingFirstFrame,
            &first_frame,
        )
        .await;
        {
            let mut slot = state.preview_screen.lock().await;
            let _ticket = allocate_screen_transition_ticket(&mut slot);
        }
        assert!(!first_frame.load(Ordering::SeqCst));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_stop_ends_the_portal_consent_wait() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (stop_tx, stop_rx) = std_mpsc::channel();
        let started = Instant::now();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            stop_tx.send(NativeScreenCommand::Stop).unwrap();
        });
        runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                linux::stop_requested(&stop_rx, &AtomicBool::new(false)),
            )
            .await
            .expect("stop never ended the consent wait");
        });
        stopper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));

        // A newer transition's cancel flag ends it too.
        let (_stop_tx, stop_rx) = std_mpsc::channel::<NativeScreenCommand>();
        let cancelled = AtomicBool::new(true);
        runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(1),
                linux::stop_requested(&stop_rx, &cancelled),
            )
            .await
            .expect("the consent cancel flag never ended the consent wait");
        });

        // A dropped sender (supervisor gone) ends it too.
        let (stop_tx, stop_rx) = std_mpsc::channel::<NativeScreenCommand>();
        drop(stop_tx);
        runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(1),
                linux::stop_requested(&stop_rx, &AtomicBool::new(false)),
            )
            .await
            .expect("a dropped stop sender never ended the consent wait");
        });
    }

    #[tokio::test]
    async fn duplicate_screen_start_waits_for_in_flight_start() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = PreviewScreenStartKey {
            source_key: source_key.clone(),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        };
        let starting = PreviewScreenStatus {
            state: PreviewScreenState::Starting,
            source_id: Some(source_key.id.clone()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: video.fps,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: None,
            d3d11_texture_available: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: false,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string()),
            matched_protected_window_ids: None,
        };

        assert!(matches!(
            begin_screen_start(&state, start_key.clone(), starting.clone(), None).await,
            PreviewScreenStartRegistration::Started { .. }
        ));
        assert_eq!(
            begin_screen_start(&state, start_key.clone(), starting, None).await,
            PreviewScreenStartRegistration::JoinExisting {
                admitted_starting_identity: None,
            }
        );

        let waiter_state = state.clone();
        let waiter_key = start_key.clone();
        let waiter =
            tokio::spawn(async move { wait_for_screen_start(&waiter_state, &waiter_key).await });
        tokio::time::sleep(Duration::from_millis(25)).await;

        let live = PreviewScreenStatus {
            state: PreviewScreenState::Live,
            source_id: Some(source_key.id.clone()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: video.fps,
            width: Some(video.width),
            height: Some(video.height),
            native_width: Some(video.width),
            native_height: Some(video.height),
            requested_width: Some(video.width),
            requested_height: Some(video.height),
            actual_width: Some(video.width),
            actual_height: Some(video.height),
            iosurface_available: Some(true),
            d3d11_texture_available: Some(false),
            source_fps: Some(f64::from(video.fps)),
            frame_age_ms: Some(1),
            frames_captured: 1,
            dropped_frames: 0,
            sequence: Some(1),
            include_cursor: true,
            exclude_current_process_windows: false,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(SCREEN_PREVIEW_REUSED_MESSAGE.to_string()),
            matched_protected_window_ids: None,
        };
        set_screen_status(&state, live.clone()).await;

        let waited = waiter.await.expect("waiter task");
        assert_eq!(waited.state, PreviewScreenState::Live);
        assert_eq!(waited.frames_captured, 1);
        assert_eq!(waited.sequence, Some(1));
        assert!(state.preview_screen.lock().await.starting.is_none());
    }

    #[tokio::test]
    async fn screen_start_cannot_install_after_camera_only_retirement() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let start_key = PreviewScreenStartKey {
            source_key: source_key.clone(),
            ffmpeg_path: "ffmpeg".to_string(),
            video: video.clone(),
            target_fps: video.fps,
            protected_overlay_window_ids: Vec::new(),
        };
        let starting = PreviewScreenStatus {
            state: PreviewScreenState::Starting,
            source_id: Some(source_key.id.clone()),
            source_kind: Some(PreviewScreenSourceKind::Screen),
            target_fps: video.fps,
            width: None,
            height: None,
            native_width: None,
            native_height: None,
            requested_width: None,
            requested_height: None,
            actual_width: None,
            actual_height: None,
            iosurface_available: None,
            d3d11_texture_available: None,
            source_fps: None,
            frame_age_ms: None,
            frames_captured: 0,
            dropped_frames: 0,
            sequence: None,
            include_cursor: true,
            exclude_current_process_windows: false,
            updated_at: Utc::now().to_rfc3339(),
            message: Some(SCREEN_PREVIEW_STARTING_MESSAGE.to_string()),
            matched_protected_window_ids: None,
        };

        let lease = match begin_screen_start(&state, start_key, starting, None).await {
            PreviewScreenStartRegistration::Started { lease, .. } => lease,
            PreviewScreenStartRegistration::JoinExisting { .. } => {
                panic!("first start must own a lease")
            }
            PreviewScreenStartRegistration::Reused { .. } => panic!("first start cannot reuse"),
            PreviewScreenStartRegistration::RejectedSuperseded(_)
            | PreviewScreenStartRegistration::RejectedShutdown(_) => {
                panic!("start cannot be rejected before shutdown")
            }
        };

        let completion_state = state.clone();
        let (release_completion, completion_blocked) = oneshot::channel();
        let stale_completion = tokio::spawn(async move {
            completion_blocked
                .await
                .expect("stale completion should be released");
            let mut slot = completion_state.preview_screen.lock().await;
            claim_screen_start(&mut slot, &lease)
        });

        // Camera-only retires screen capture while the old native startup thread
        // is still discovering/starting its ScreenCaptureKit source.
        let stopped = stop_preview_screen(&state).await;
        assert_eq!(stopped.state, PreviewScreenState::SourceMissing);
        release_completion
            .send(())
            .expect("stale completion task should still be waiting");
        let stale_start_claimed = stale_completion.await.expect("stale completion task");

        assert!(!stale_start_claimed);
        assert_eq!(
            preview_screen_status(&state).await.state,
            PreviewScreenState::SourceMissing
        );
    }

    #[test]
    fn window_capture_request_preserves_cursor_and_fit_policy() {
        let video = test_video_with_dimensions(3840, 2160);
        let video = VideoSettings { fps: 240, ..video };

        let request = select_preview_screen_capture_request(
            &PreviewScreenSourceKind::Window,
            1920,
            1080,
            &video,
            false,
            false,
        );

        assert_eq!(request.requested_width, 1920);
        assert_eq!(request.requested_height, 1080);
        assert_eq!(request.requested_fps, 120);
        assert!(!request.include_cursor);
        assert!(!request.exclude_current_process_windows);
        assert!(request.preserves_aspect_ratio);
        assert!(request.scales_to_fit);
    }

    #[test]
    fn screen_capture_cpu_copy_is_skipped_only_for_native_zero_copy_source_handle() {
        assert!(should_skip_screen_capture_cpu_copy_for_config(
            true, true, true, false
        ));
        assert!(!should_skip_screen_capture_cpu_copy_for_config(
            false, true, true, false
        ));
        assert!(!should_skip_screen_capture_cpu_copy_for_config(
            true, false, true, false
        ));
        assert!(!should_skip_screen_capture_cpu_copy_for_config(
            true, true, false, false
        ));
        assert!(!should_skip_screen_capture_cpu_copy_for_config(
            true, true, true, true
        ));
    }

    #[tokio::test]
    async fn screen_registry_preview_consumer_releases_on_stop() {
        let state = test_state();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(source_key.clone());
        }

        acquire_preview_screen_source(
            &state,
            source_key.clone(),
            SourceLifecycleStatus::Live,
            SourceIdentityConfidence::Exact,
        )
        .await;
        let keep_alive = release_current_preview_screen_source(&state).await;
        let snapshot = state.source_registry.lock().await.snapshot();
        let entry = snapshot
            .entries
            .iter()
            .find(|entry| entry.key == source_key)
            .expect("screen source entry");

        assert!(!keep_alive);
        assert!(entry.consumers.is_empty());
        assert_eq!(entry.status, SourceLifecycleStatus::Stopped);
        assert_eq!(entry.identity_confidence, SourceIdentityConfidence::Exact);
    }

    #[tokio::test]
    async fn same_screen_source_reuse_keeps_run_and_status_sequence() {
        let state = test_state();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let video = test_video();
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(source_key.clone());
            slot.run_id = Some("run-1".to_string());
            slot.status = PreviewScreenStatus {
                state: PreviewScreenState::Live,
                source_id: Some(source_key.id.clone()),
                source_kind: Some(PreviewScreenSourceKind::Screen),
                target_fps: video.fps,
                width: Some(video.width),
                height: Some(video.height),
                native_width: Some(video.width),
                native_height: Some(video.height),
                requested_width: Some(video.width),
                requested_height: Some(video.height),
                actual_width: Some(video.width),
                actual_height: Some(video.height),
                iosurface_available: Some(false),
                d3d11_texture_available: Some(false),
                source_fps: Some(f64::from(video.fps)),
                frame_age_ms: Some(6),
                frames_captured: 24,
                dropped_frames: 0,
                sequence: Some(24),
                include_cursor: true,
                exclude_current_process_windows: true,
                updated_at: Utc::now().to_rfc3339(),
                message: Some("Live".to_string()),
                matched_protected_window_ids: None,
            };
            slot.start_generation = 1;
            slot.active_generation = Some(1);
            slot.active = Some(NativeScreenPreviewThread {
                shared: Arc::new(StdMutex::new(PreviewScreenShared::default())),
                source: SelectedScreenSource {
                    source_id: source_key.id.clone(),
                    source_kind: PreviewScreenSourceKind::Screen,
                    callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                    display_id: Some(5),
                    window_id: None,
                },
                ffmpeg_path: "ffmpeg".to_string(),
                video: video.clone(),
                include_cursor: true,
                exclude_current_process_windows: true,
                protected_overlay_window_ids: Vec::new(),
            });
        }

        assert!(
            reuse_current_screen_source(
                &state,
                &source_key,
                "/custom/ffmpeg",
                &video,
                video.fps,
                &[]
            )
            .await
            .is_none()
        );

        let status =
            reuse_current_screen_source(&state, &source_key, "ffmpeg", &video, video.fps, &[])
                .await
                .expect("screen source should be reused");
        let slot = state.preview_screen.lock().await;

        assert_eq!(status.sequence, Some(24));
        assert_eq!(slot.run_id.as_deref(), Some("run-1"));
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_MESSAGE)
        );
    }

    #[tokio::test]
    async fn changed_protected_overlay_windows_reuse_without_restart() {
        let state = test_state();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let video = test_video();
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(source_key.clone());
            slot.run_id = Some("run-1".to_string());
            slot.status = PreviewScreenStatus {
                state: PreviewScreenState::Live,
                source_id: Some(source_key.id.clone()),
                source_kind: Some(PreviewScreenSourceKind::Screen),
                target_fps: video.fps,
                width: Some(video.width),
                height: Some(video.height),
                native_width: Some(video.width),
                native_height: Some(video.height),
                requested_width: Some(video.width),
                requested_height: Some(video.height),
                actual_width: Some(video.width),
                actual_height: Some(video.height),
                iosurface_available: Some(false),
                d3d11_texture_available: Some(false),
                source_fps: Some(f64::from(video.fps)),
                frame_age_ms: Some(6),
                frames_captured: 24,
                dropped_frames: 0,
                sequence: Some(24),
                include_cursor: true,
                exclude_current_process_windows: false,
                updated_at: Utc::now().to_rfc3339(),
                message: Some("Live".to_string()),
                matched_protected_window_ids: None,
            };
            slot.start_generation = 1;
            slot.active_generation = Some(1);
            slot.active = Some(NativeScreenPreviewThread {
                shared: Arc::new(StdMutex::new(PreviewScreenShared::default())),
                source: SelectedScreenSource {
                    source_id: source_key.id.clone(),
                    source_kind: PreviewScreenSourceKind::Screen,
                    callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                    display_id: Some(5),
                    window_id: None,
                },
                ffmpeg_path: "ffmpeg".to_string(),
                video: video.clone(),
                include_cursor: true,
                exclude_current_process_windows: false,
                protected_overlay_window_ids: vec![42],
            });
        }

        assert!(
            reuse_current_screen_source(&state, &source_key, "ffmpeg", &video, video.fps, &[42])
                .await
                .is_some()
        );
        // A changed exclusion set must reuse, not restart: the SCK teardown it
        // used to force froze the screen mid-recording when the Notes window
        // opened/closed (2026-08-19). Content protection is the privacy layer;
        // the stored set updates so status stays truthful.
        let status =
            reuse_current_screen_source(&state, &source_key, "ffmpeg", &video, video.fps, &[7])
                .await
                .expect("an exclusion-set change alone must never force a restart");
        assert!(
            status
                .message
                .as_deref()
                .is_some_and(|message| message.contains("exclusion set updates")),
            "the reuse must say the filter change is deferred"
        );
        let slot = state.preview_screen.lock().await;
        assert_eq!(
            slot.run_id.as_deref(),
            Some("run-1"),
            "the running session must be untouched"
        );
        assert_eq!(
            slot.active
                .as_ref()
                .map(|active| active.protected_overlay_window_ids.clone()),
            Some(vec![7]),
            "the stored exclusion set must reflect the new truth"
        );
    }

    /// Plan 215 C2: Hide from stream flips the Stream Manager's window id
    /// in and out of the exclusion set while a capture runs. The running
    /// stream takes the new filter in place: the same run, the same
    /// generation, no Stop, and the status says the set was applied.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn exclusion_change_applies_to_the_running_capture_in_place() {
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let (stop_tx, stop_rx) = std_mpsc::channel::<NativeScreenCommand>();
        let observed = Arc::new(StdMutex::new(Vec::<Vec<u32>>::new()));
        let stop_seen = Arc::new(AtomicBool::new(false));
        let refuse_next = Arc::new(AtomicBool::new(false));
        let thread_observed = Arc::clone(&observed);
        let thread_stop_seen = Arc::clone(&stop_seen);
        let thread_refuse_next = Arc::clone(&refuse_next);
        let join_handle = thread::Builder::new()
            .name("videorc-test-fake-screen-filter".to_string())
            .spawn(move || {
                loop {
                    match stop_rx.recv() {
                        Ok(NativeScreenCommand::UpdateFilter(request)) => {
                            thread_observed
                                .lock()
                                .unwrap()
                                .push(request.protected_overlay_window_ids.clone());
                            let outcome = if thread_refuse_next.swap(false, Ordering::SeqCst) {
                                Err("the stream refused the filter".to_string())
                            } else {
                                Ok(3)
                            };
                            let _ = request.reply.send(outcome);
                        }
                        Ok(NativeScreenCommand::Swap(request)) => {
                            let _ = request.reply.send(Err("unexpected swap".to_string()));
                        }
                        Ok(NativeScreenCommand::Resize(request)) => {
                            let _ = request.reply.send(Err("unexpected resize".to_string()));
                        }
                        Ok(
                            NativeScreenCommand::RefreshFilter
                            | NativeScreenCommand::WindowSizeChanged
                            | NativeScreenCommand::StillPicture { .. },
                        ) => {}
                        Ok(NativeScreenCommand::Stop) => {
                            thread_stop_seen.store(true, Ordering::SeqCst);
                            break;
                        }
                        Err(_) => break,
                    }
                }
            })
            .expect("spawn fake screen native thread");
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(source_key.clone());
            slot.run_id = Some("run-1".to_string());
            let mut status = starting_screen_status(&source_key, &video);
            status.state = PreviewScreenState::Live;
            status.message = Some("Live".to_string());
            slot.status = status;
            slot.start_generation = 1;
            slot.active_generation = Some(1);
            slot.active = Some(NativeScreenPreviewThread {
                shared: Arc::new(StdMutex::new(PreviewScreenShared::default())),
                source: SelectedScreenSource {
                    source_id: source_key.id.clone(),
                    source_kind: PreviewScreenSourceKind::Screen,
                    callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                    display_id: Some(5),
                    window_id: None,
                },
                ffmpeg_path: resolve_ffmpeg_path(None),
                video: video.clone(),
                include_cursor: true,
                exclude_current_process_windows: false,
                protected_overlay_window_ids: vec![42],
            });
            slot.native_supervisor.lock().await.active = Some(OwnedNativeScreenPreviewThread {
                stop_tx: Arc::new(stop_tx),
                join_handle: Some(join_handle),
            });
        }

        // The Stream Manager (id 7) joins Notes (id 42) in the set.
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![42, 7];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(status.state, PreviewScreenState::Live);
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE)
        );
        assert_eq!(*observed.lock().unwrap(), vec![vec![7, 42]]);
        assert!(
            !stop_seen.load(Ordering::SeqCst),
            "an exclusion change must never stop the capture"
        );
        {
            let slot = state.preview_screen.lock().await;
            assert_eq!(slot.run_id.as_deref(), Some("run-1"), "the same run");
            assert_eq!(slot.active_generation, Some(1), "the same generation");
            assert_eq!(
                slot.active
                    .as_ref()
                    .map(|active| active.protected_overlay_window_ids.clone()),
                Some(vec![7, 42])
            );
        }

        // Off again: the window leaves the set the same way.
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![42];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE)
        );
        assert_eq!(*observed.lock().unwrap(), vec![vec![7, 42], vec![42]]);

        // The same set again is a plain reuse: nothing is sent.
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![42];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_MESSAGE)
        );
        assert_eq!(observed.lock().unwrap().len(), 2);

        // A refused update keeps the capture running and says the set waits
        // for the next start; the stored set is still the new truth.
        refuse_next.store(true, Ordering::SeqCst);
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![42, 7];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(status.state, PreviewScreenState::Live);
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_EXCLUSION_MESSAGE)
        );
        assert!(!stop_seen.load(Ordering::SeqCst));
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.run_id.as_deref(), Some("run-1"));
        assert_eq!(
            slot.active
                .as_ref()
                .map(|active| active.protected_overlay_window_ids.clone()),
            Some(vec![7, 42])
        );
    }

    /// Plan 263 fix 1: the ring light's panel joining and leaving the set
    /// while a screen capture runs is taken in place, never by a restart (the
    /// trade-off: no stop, the same run and generation), and the status
    /// carries what the updated filter matched at once, which is what the
    /// ring light confirms its exclusion from. The fake capture thread writes
    /// the matched ids as `update_filter` does after `updateContentFilter`.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_ring_light_panel_joins_a_running_capture_in_place_and_is_matched() {
        const NOTES: u32 = 42;
        const RING_LIGHT: u32 = 977;
        let state = test_state();
        let video = test_video();
        let source_key = SourceKey::screen("screen:screencapturekit:5");
        let shared = Arc::new(StdMutex::new(PreviewScreenShared::default()));
        let (command_tx, command_rx) = std_mpsc::channel::<NativeScreenCommand>();
        let observed = Arc::new(StdMutex::new(Vec::<Vec<u32>>::new()));
        let stop_seen = Arc::new(AtomicBool::new(false));
        let thread_shared = Arc::clone(&shared);
        let thread_observed = Arc::clone(&observed);
        let thread_stop_seen = Arc::clone(&stop_seen);
        let join_handle = thread::Builder::new()
            .name("videorc-test-fake-ring-light-filter".to_string())
            .spawn(move || {
                loop {
                    match command_rx.recv() {
                        Ok(NativeScreenCommand::UpdateFilter(request)) => {
                            let ids = request.protected_overlay_window_ids.clone();
                            thread_observed.lock().unwrap().push(ids.clone());
                            // Every protected window is on screen here.
                            thread_shared.lock().unwrap().matched_protected_window_ids =
                                Some(matched_protected_overlay_window_ids(ids.clone(), &ids));
                            let _ = request.reply.send(Ok(2));
                        }
                        Ok(NativeScreenCommand::Swap(request)) => {
                            let _ = request.reply.send(Err("unexpected swap".to_string()));
                        }
                        Ok(NativeScreenCommand::Resize(request)) => {
                            let _ = request.reply.send(Err("unexpected resize".to_string()));
                        }
                        Ok(
                            NativeScreenCommand::RefreshFilter
                            | NativeScreenCommand::WindowSizeChanged
                            | NativeScreenCommand::StillPicture { .. },
                        ) => {}
                        Ok(NativeScreenCommand::Stop) => {
                            thread_stop_seen.store(true, Ordering::SeqCst);
                            break;
                        }
                        Err(_) => break,
                    }
                }
            })
            .expect("spawn fake screen native thread");
        shared.lock().unwrap().matched_protected_window_ids = Some(vec![NOTES]);
        {
            let mut slot = state.preview_screen.lock().await;
            slot.source_key = Some(source_key.clone());
            slot.run_id = Some("run-1".to_string());
            let mut status = starting_screen_status(&source_key, &video);
            status.state = PreviewScreenState::Live;
            status.message = Some("Live".to_string());
            status.matched_protected_window_ids = Some(vec![NOTES]);
            slot.status = status;
            slot.start_generation = 1;
            slot.active_generation = Some(1);
            slot.active = Some(NativeScreenPreviewThread {
                shared: Arc::clone(&shared),
                source: SelectedScreenSource {
                    source_id: source_key.id.clone(),
                    source_kind: PreviewScreenSourceKind::Screen,
                    callback_cadence: ScreenCaptureCallbackCadence::Authoritative,
                    display_id: Some(5),
                    window_id: None,
                },
                ffmpeg_path: resolve_ffmpeg_path(None),
                video: video.clone(),
                include_cursor: true,
                exclude_current_process_windows: false,
                protected_overlay_window_ids: vec![NOTES],
            });
            slot.native_supervisor.lock().await.active = Some(OwnedNativeScreenPreviewThread {
                stop_tx: Arc::new(command_tx),
                join_handle: Some(join_handle),
            });
        }

        // The ring light arms: its panel joins Notes in the set.
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![NOTES, RING_LIGHT];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(status.state, PreviewScreenState::Live);
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE)
        );
        assert_eq!(
            status.matched_protected_window_ids,
            Some(vec![NOTES, RING_LIGHT]),
            "the ring light confirms from the matched ids at once"
        );

        // The light goes off: the panel leaves the set the same way.
        let mut params = screen_params(Some("screen:screencapturekit:5"), None);
        params.protected_overlay_window_ids = vec![NOTES];
        let status = start_preview_screen(state.clone(), params).await;
        assert_eq!(
            status.message.as_deref(),
            Some(SCREEN_PREVIEW_REUSED_EXCLUSION_APPLIED_MESSAGE)
        );
        assert_eq!(status.matched_protected_window_ids, Some(vec![NOTES]));

        assert_eq!(
            *observed.lock().unwrap(),
            vec![vec![NOTES, RING_LIGHT], vec![NOTES]]
        );
        assert!(
            !stop_seen.load(Ordering::SeqCst),
            "the ring light must never stop the capture"
        );
        let slot = state.preview_screen.lock().await;
        assert_eq!(slot.run_id.as_deref(), Some("run-1"), "the same run");
        assert_eq!(slot.active_generation, Some(1), "the same generation");
    }
}

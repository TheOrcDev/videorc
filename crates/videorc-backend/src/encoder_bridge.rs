use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, Write as StdWrite};
use std::path::{Path, PathBuf};
#[cfg(any(test, debug_assertions))]
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Condvar, Mutex as StdMutex, OnceLock};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
#[cfg(any(test, debug_assertions))]
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(any(test, debug_assertions))]
use tokio::process::Command;
#[cfg(any(test, debug_assertions))]
use tokio::sync::Mutex;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle as TokioJoinHandle;
use tokio::time::Duration;
#[cfg(any(test, debug_assertions))]
use tokio::time::MissedTickBehavior;
use uuid::Uuid;

#[cfg(target_os = "windows")]
use crate::compositor::render_camera_overlay_bgra;
use crate::compositor::source_iso_batch::{self, SourceIsoBatchStore, SourceIsoLeasedFrame};
use crate::compositor::{
    CompositorFrameExportHandle, CompositorFrameStore, CompositorPixelFormat,
    CompositorSourceIsoFrameStores,
};
use crate::compositor_synthetic::{SyntheticCompositorFrame, SyntheticMovingSource};
use crate::diagnostics::{
    EncoderBridgeDiagnosticSnapshot, apply_encoder_bridge_stats,
    apply_runtime_diagnostics_snapshot, starting_diagnostics,
};
#[cfg(any(test, debug_assertions))]
use crate::ffmpeg::resolve_ffmpeg_path;
use crate::frame_store::FrameHandle;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::mpeg_ts::{MpegTsH264Writer, timing_to_90khz};
#[cfg(target_os = "windows")]
use crate::preview_camera::PreviewCameraFrameSource;
use crate::preview_screen::PreviewScreenD3D11FrameSource;
#[cfg(any(test, debug_assertions))]
use crate::process_job::spawn_owned_tokio;
use crate::protocol::{
    DiagnosticStats, EncoderBridgeRoleDiagnosticStats, EncoderBridgeRoleOutputPressureStats,
    HealthLevel,
};
#[cfg(any(test, debug_assertions))]
use crate::protocol::{EncoderBridgeSyntheticParams, EncoderBridgeSyntheticResult};
use crate::recording_timeline::{BridgeStartupTrace, RecordingStartPhase};
#[cfg(target_os = "windows")]
use crate::scene_geometry::{PixelRect, SceneCrop, SceneMask};
use crate::session_epoch::SessionEpoch;
use crate::state::AppState;
#[cfg(target_os = "macos")]
use crate::video_toolbox_encoder::{
    VideoToolboxFrameTiming, VideoToolboxH264AnnexBFrame, VideoToolboxH264AsyncAnnexBFrame,
    VideoToolboxH264Session,
};
#[cfg(target_os = "windows")]
use crate::windows_d3d11_device::WindowsD3d11EncoderProgress;
#[cfg(target_os = "windows")]
use crate::windows_d3d11_session::{
    WindowsD3d11EncoderTicketSource, WindowsD3d11EncoderTicketSourceSnapshot,
};
#[cfg(target_os = "windows")]
use crate::windows_media_foundation_encoder::{
    D3D11BgraOverlay, DRAIN_TIMEOUT as MEDIA_FOUNDATION_DRAIN_TIMEOUT, MediaFoundationEncodedFrame,
    MediaFoundationEncoderConfig, MediaFoundationH264Encoder, MediaFoundationStartupStep,
};

const ENCODER_BRIDGE_DIAGNOSTIC_WINDOW: Duration = Duration::from_secs(2);

#[cfg(target_os = "windows")]
#[derive(Clone)]
pub struct DirectD3D11CameraOverlay {
    pub source: PreviewCameraFrameSource,
    pub compositor: crate::compositor::CompositorSlot,
    pub camera_look: crate::protocol::CameraLook,
    pub destination: PixelRect,
    pub crop: SceneCrop,
    pub contain: bool,
    pub pan: (f64, f64),
    pub mirror_x: bool,
    pub mask: SceneMask,
}
const ENCODER_BRIDGE_DEADLINE_LAG_THRESHOLD: Duration = Duration::from_millis(1);
/// Diagnostics are emitted at most once per two-second window plus terminal
/// events. A capacity-one watch channel keeps only the latest snapshot so a
/// stalled diagnostics consumer cannot retain memory or block the media writer.
const VIDEOTOOLBOX_FRESH_FRAME_HEADROOM: Duration = Duration::from_millis(4);
// Calibrated from the 2026-07-10 real-device baselines. The 4K recording leg
// peaked at depth 4 / 99ms and the companion 1080p stream leg at depth 2 /
// 35ms. These ceilings leave transient headroom without restoring the old
// generic 240-frame (eight-second at 30fps) hidden backlog.
const RECORDING_OUTPUT_QUEUE_MAX_FRAMES: usize = 16;
const RECORDING_OUTPUT_QUEUE_MAX_AGE: Duration = Duration::from_millis(250);
// Linux raw-YUV recording: FFmpeg stamps each frame when it reads it
// (`-use_wallclock_as_timestamps`), so every frame waiting here is stamped
// that much late while the microphone keeps its capture clock. Three frames
// (~100 ms at 30 fps) bound that skew; a deeper queue only turned a slow
// encoder into picture-behind-sound, longer files and a silent mic tail
// (retest 151: ~0.5 s with the 16-frame ceiling on a 1080p30 VAAPI take).
const ARRIVAL_STAMPED_RAW_RECORDING_QUEUE_MAX_FRAMES: usize = 3;
const STREAM_OUTPUT_QUEUE_COALESCE_FRAMES: usize = 4;
const STREAM_OUTPUT_QUEUE_COALESCE_AGE: Duration = Duration::from_millis(100);
const STREAM_OUTPUT_QUEUE_MAX_FRAMES: usize = 8;
const STREAM_OUTPUT_QUEUE_MAX_AGE: Duration = Duration::from_millis(150);
/// An output that made no progress at all for this long is wedged. Anything
/// shorter is a stall the session waits out: on 2026-10-01 a busy host starved
/// FFmpeg for a little over two seconds, and the two-second limits that stood
/// here ended a four-platform broadcast for the rest of the session (plan
/// 087). Waiting loses nothing: a skipped tick never reaches the encoder and
/// every encoded access unit is kept and written in order, so viewers see a
/// freeze and the file keeps a truthful gap.
/// The session audio writer waits as long (`session_audio.rs`).
pub(crate) const OUTPUT_WEDGED_TIMEOUT: Duration = Duration::from_secs(30);
/// Recording output pressure is recoverable while either VideoToolbox or the
/// FIFO writer is still advancing. Queue depth/age are pressure signals, not a
/// liveness verdict; only a complete lack of pipeline progress for this window
/// may stop the output.
/// VideoToolbox outputs wait `OUTPUT_WEDGED_TIMEOUT` instead (see
/// `encoder_bridge_recording_no_progress_timeout`).
const RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT: Duration = Duration::from_secs(2);
/// A stream output over its budget DEGRADES (latest-wins coalescing) for as
/// long as the pipeline still makes progress, and for this long without any.
/// A single over-budget sample used to be a death sentence: one 166ms-old
/// frame killed a 3-platform live session (2026-07-15 owner incident), and the
/// 2 s window that replaced it was still one (2026-10-01).
const STREAM_OUTPUT_WEDGED_TIMEOUT: Duration = OUTPUT_WEDGED_TIMEOUT;
/// A stream stall at least this long is reported to the streamer while it
/// lasts, and again when the stream resumes.
const STREAM_OUTPUT_STALL_NOTICE_THRESHOLD: Duration = Duration::from_secs(2);
// Raw stream frames receive wall-clock PTS at FFmpeg demux, so the stream leg
// may remain latest-wins under pressure. Recording/shared raw fallback has the
// same integrity contract as encoded output: preserve admitted frames in order
// inside the role's bounded queue, then stop on bounded no-progress instead of
// silently replacing content.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
const FIFO_FRAME_WRITE_HARD_TIMEOUT: Duration = Duration::from_secs(2);
/// How long one encoded access unit may wait on a FIFO that accepts no bytes
/// before the output counts as wedged. Both roles wait out a starved FFmpeg:
/// with only the stream waiting, a six-second freeze kept the stream and
/// condemned the recording (`smoke:multistream-endurance`, plan 087).
#[cfg(target_os = "macos")]
const VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE: Duration = OUTPUT_WEDGED_TIMEOUT;
#[cfg(all(target_os = "macos", debug_assertions))]
const VIDEORC_TEST_VT_FIFO_PAUSE_AFTER_FRAMES_ENV: &str = "VIDEORC_TEST_VT_FIFO_PAUSE_AFTER_FRAMES";
#[cfg(all(target_os = "macos", debug_assertions))]
const VIDEORC_TEST_VT_FIFO_PAUSE_MS_ENV: &str = "VIDEORC_TEST_VT_FIFO_PAUSE_MS";
/// Plan 076: repeat the pause this many times (default 1), each after one
/// more written access unit. Sustained pressure, never 2 s without progress.
#[cfg(all(target_os = "macos", debug_assertions))]
const VIDEORC_TEST_VT_FIFO_PAUSE_REPEAT_ENV: &str = "VIDEORC_TEST_VT_FIFO_PAUSE_REPEAT";
// Media Foundation can stop draining the raw-video pipe for several seconds
// while its MFT catches up. A raw YUV frame is indivisible once writing starts:
// timing it out truncates a plane, kills FFmpeg, strands the recovery MKV, and
// loses the remainder of the user's recording. Keep a bounded shutdown escape
// hatch, but give a progressing Windows recording enough time to recover.
//
// Linux has the same raw pipe with a slower reader: FFmpeg encoding through
// VAAPI on a throttled iGPU falls below realtime and pauses its reads for 4-6 s
// (ogre, 2026-11-06). The two-second budget cut the recording's frame partway,
// FFmpeg read a short last packet ("packet size 65536 < expected frame_size")
// and exited, and the take ended at the first such pause
// (`smoke:multistream-endurance` session B).
#[cfg(any(target_os = "windows", target_os = "linux"))]
const RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(target_os = "windows")]
const MEDIA_FOUNDATION_FIFO_WRITE_HARD_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
const RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT: Duration = FIFO_FRAME_WRITE_HARD_TIMEOUT;
// The raw writer's NO-PROGRESS tolerance is a PLATFORM contract, decoupled
// from the output queue's age budget. Issue #149 (real Windows device): the
// software Media Foundation MFT pauses draining the raw pipe for seconds at a
// time; the writer was using the recording queue's 250ms max_frame_age both
// as the initial deadline (anchored at SUBMIT time, so an admitted frame that
// waited in the output queue was dead before its first byte) and as the sliding
// no-progress window — making the 30s Windows hard timeout unreachable and
// killing healthy recordings ~1s in. Late is fine for a file; only a truly
// wedged pipe (no bytes for this long) is fatal. Linux's VAAPI pauses need the
// same window.
#[cfg(any(target_os = "windows", target_os = "linux"))]
const RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE: Duration = Duration::from_secs(10);
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
const RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE: Duration = FIFO_FRAME_WRITE_HARD_TIMEOUT;
pub(crate) const RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT: Duration = Duration::from_millis(2500);
#[cfg(target_os = "windows")]
const WINDOWS_D3D11_GENERATION_RECOVERY_TIMEOUT: Duration = Duration::from_secs(8);
#[cfg(target_os = "windows")]
const WINDOWS_D3D11_GENERATION_RECOVERY_POLL: Duration = Duration::from_millis(50);
/// Cadence of the encoder drain's bounded wait for a freshly published
/// primary frame. Small enough to drain two-frame pump bursts within one
/// clock period; large enough that the idle wait stays negligible.
#[cfg(target_os = "windows")]
const WINDOWS_D3D11_ENCODER_DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(1);

/// Whether a newly published primary sequence must be drained before the next
/// scheduled tick. `None` (no composition yet) is never newer.
#[cfg(any(target_os = "windows", test))]
const fn windows_d3d11_primary_sequence_is_newer(
    published: Option<u64>,
    last_seen: Option<u64>,
) -> bool {
    match (published, last_seen) {
        (Some(published), Some(seen)) => published > seen,
        (Some(_), None) => true,
        (None, _) => false,
    }
}
const FIFO_WRITE_PROGRESS_YIELD_BUDGET: u32 = 64;
const FIFO_WRITE_STALL_BACKOFF: Duration = Duration::from_micros(250);
#[cfg(target_os = "macos")]
const VIDEOTOOLBOX_OUTPUT_DRAIN_MAX_FRAMES_PER_TICK: usize = 8;
#[cfg(target_os = "macos")]
const VIDEOTOOLBOX_PROBE_ENV: &str = "VIDEORC_ENCODER_BRIDGE_VIDEOTOOLBOX_PROBE";

type CompositorFrameHandle = FrameHandle<CompositorPixelFormat, CompositorFrameExportHandle>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderBridgeVideoOutput {
    RawYuv420p,
    VideoToolboxH264AnnexB,
    VideoToolboxH264MpegTs,
    WindowsMediaFoundationH264MpegTs,
}

impl EncoderBridgeVideoOutput {
    const fn uses_video_toolbox(self) -> bool {
        matches!(
            self,
            Self::VideoToolboxH264AnnexB | Self::VideoToolboxH264MpegTs
        )
    }

    const fn uses_media_foundation(self) -> bool {
        matches!(self, Self::WindowsMediaFoundationH264MpegTs)
    }

    const fn uses_encoded_h264(self) -> bool {
        self.uses_video_toolbox() || self.uses_media_foundation()
    }
}

/// What a bridge writer does with the standby Media Foundation encoder
/// (`windows_mf_standby`, #1267 follow-up). Ignored off Windows and by every
/// output that is not the CPU-fed Media Foundation path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaFoundationStandbyUse {
    #[default]
    None,
    /// The Record's own leg: take the standby when its profile matches.
    Adopt,
    /// The replay-only Clips ring, running while the user is idle: once its
    /// first access unit is out, build a standby for the next Record.
    Arm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderBridgeOutputRole {
    Shared,
    Recording,
    Stream,
}

impl EncoderBridgeOutputRole {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Recording => "recording",
            Self::Stream => "stream",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncoderBridgeLifecycleSnapshot {
    pub live_outer_writers: usize,
    pub live_fifo_writers: usize,
    pub live_resources: usize,
    pub detached_writers: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderBridgeLifecycleTransition {
    pub sequence: u64,
    pub writer_id: String,
    pub session_id: String,
    pub role: EncoderBridgeOutputRole,
    pub state: &'static str,
    pub lifecycle: EncoderBridgeLifecycleSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EncoderBridgeLifecycleWorkerRecord {
    Transition(EncoderBridgeLifecycleTransition),
    Overflow {
        dropped_transitions: usize,
        latest_sequence: u64,
        lifecycle: EncoderBridgeLifecycleSnapshot,
    },
}

const ENCODER_BRIDGE_LIFECYCLE_TRANSITION_CAPACITY: usize = 64;

#[derive(Default)]
struct EncoderBridgeLifecycleOverflowState {
    dropped: AtomicUsize,
    version: AtomicU64,
    latest_sequence: AtomicU64,
    live_outer_writers: AtomicUsize,
    live_fifo_writers: AtomicUsize,
    live_resources: AtomicUsize,
    detached_writers: AtomicUsize,
    closed_gates: AtomicUsize,
}

impl EncoderBridgeLifecycleOverflowState {
    fn record(&self, transition: &EncoderBridgeLifecycleTransition) {
        // A tiny seqlock keeps the coalesced snapshot internally consistent
        // without ever blocking the stop/reap producer.
        self.version.fetch_add(1, Ordering::AcqRel);
        self.latest_sequence
            .store(transition.sequence, Ordering::Relaxed);
        self.live_outer_writers
            .store(transition.lifecycle.live_outer_writers, Ordering::Relaxed);
        self.live_fifo_writers
            .store(transition.lifecycle.live_fifo_writers, Ordering::Relaxed);
        self.live_resources
            .store(transition.lifecycle.live_resources, Ordering::Relaxed);
        self.detached_writers
            .store(transition.lifecycle.detached_writers, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::Release);
        self.dropped.fetch_add(1, Ordering::Release);
    }

    fn take(&self) -> Option<EncoderBridgeLifecycleWorkerRecord> {
        if self.closed_gates.load(Ordering::Acquire) > 0 {
            return None;
        }
        let dropped_transitions = self.dropped.swap(0, Ordering::AcqRel);
        if dropped_transitions == 0 {
            return None;
        }
        let (latest_sequence, lifecycle) = loop {
            let before = self.version.load(Ordering::Acquire);
            if !before.is_multiple_of(2) {
                thread::yield_now();
                continue;
            }
            let latest_sequence = self.latest_sequence.load(Ordering::Relaxed);
            let lifecycle = EncoderBridgeLifecycleSnapshot {
                live_outer_writers: self.live_outer_writers.load(Ordering::Relaxed),
                live_fifo_writers: self.live_fifo_writers.load(Ordering::Relaxed),
                live_resources: self.live_resources.load(Ordering::Relaxed),
                detached_writers: self.detached_writers.load(Ordering::Relaxed),
            };
            let after = self.version.load(Ordering::Acquire);
            if before == after {
                break (latest_sequence, lifecycle);
            }
        };
        Some(EncoderBridgeLifecycleWorkerRecord::Overflow {
            dropped_transitions,
            latest_sequence,
            lifecycle,
        })
    }
}

struct EncoderBridgeLifecyclePersistenceGateState {
    open: AtomicBool,
    overflow: Arc<EncoderBridgeLifecycleOverflowState>,
}

impl EncoderBridgeLifecyclePersistenceGateState {
    fn new(overflow: Arc<EncoderBridgeLifecycleOverflowState>) -> Self {
        Self {
            open: AtomicBool::new(true),
            overflow,
        }
    }

    fn close(&self) {
        if self.open.swap(false, Ordering::AcqRel) {
            self.overflow.closed_gates.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn open(&self) {
        if !self.open.swap(true, Ordering::AcqRel) {
            self.overflow.closed_gates.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }
}

impl Drop for EncoderBridgeLifecyclePersistenceGateState {
    fn drop(&mut self) {
        if !self.open.load(Ordering::Acquire) {
            self.overflow.closed_gates.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

struct EncoderBridgeLifecycleTransitionEnvelope {
    transition: EncoderBridgeLifecycleTransition,
    state: Option<AppState>,
    gate: Arc<EncoderBridgeLifecyclePersistenceGateState>,
}

#[derive(Clone)]
struct EncoderBridgeLifecycleTransitionPublisher {
    sender: std_mpsc::SyncSender<EncoderBridgeLifecycleTransitionEnvelope>,
    overflow: Arc<EncoderBridgeLifecycleOverflowState>,
}

impl EncoderBridgeLifecycleTransitionPublisher {
    fn publish(&self, envelope: EncoderBridgeLifecycleTransitionEnvelope) {
        match self.sender.try_send(envelope) {
            Ok(()) => {}
            Err(
                std_mpsc::TrySendError::Full(envelope)
                | std_mpsc::TrySendError::Disconnected(envelope),
            ) => {
                self.overflow.record(&envelope.transition);
            }
        }
    }

    fn persistence_gate(&self) -> Arc<EncoderBridgeLifecyclePersistenceGateState> {
        Arc::new(EncoderBridgeLifecyclePersistenceGateState::new(
            self.overflow.clone(),
        ))
    }
}

struct PendingEncoderBridgeLifecycleRecord {
    record: EncoderBridgeLifecycleWorkerRecord,
    state: Option<AppState>,
    gate: Option<Arc<EncoderBridgeLifecyclePersistenceGateState>>,
}

impl PendingEncoderBridgeLifecycleRecord {
    fn sequence(&self) -> u64 {
        match &self.record {
            EncoderBridgeLifecycleWorkerRecord::Transition(transition) => transition.sequence,
            EncoderBridgeLifecycleWorkerRecord::Overflow {
                latest_sequence, ..
            } => *latest_sequence,
        }
    }

    fn ready(&self) -> bool {
        self.gate.as_ref().is_none_or(|gate| gate.is_open())
    }
}

fn run_encoder_bridge_lifecycle_persistence_worker<F>(
    receiver: std_mpsc::Receiver<EncoderBridgeLifecycleTransitionEnvelope>,
    overflow: Arc<EncoderBridgeLifecycleOverflowState>,
    start: Option<std_mpsc::Receiver<()>>,
    mut persist: F,
) where
    F: FnMut(EncoderBridgeLifecycleWorkerRecord, Option<AppState>),
{
    if let Some(start) = start {
        let _ = start.recv();
    }
    let mut pending = BTreeMap::<u64, PendingEncoderBridgeLifecycleRecord>::new();
    let mut last_state = None;
    loop {
        let mut disconnected = false;
        // Nothing waits on a gate and no overflow is owed: sleep until the
        // next transition instead of waking 50 times a second for the life
        // of the backend. Otherwise poll, so a gate that opens is persisted
        // within 20 ms.
        let idle = pending.is_empty() && overflow.dropped.load(Ordering::Acquire) == 0;
        let received = if idle {
            receiver
                .recv()
                .map_err(|_| std_mpsc::RecvTimeoutError::Disconnected)
        } else {
            receiver.recv_timeout(Duration::from_millis(20))
        };
        match received {
            Ok(envelope) => {
                if envelope.state.is_some() {
                    last_state = envelope.state.clone();
                }
                let sequence = envelope.transition.sequence;
                pending.insert(
                    sequence,
                    PendingEncoderBridgeLifecycleRecord {
                        record: EncoderBridgeLifecycleWorkerRecord::Transition(envelope.transition),
                        state: envelope.state,
                        gate: Some(envelope.gate),
                    },
                );
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
        }
        while let Ok(envelope) = receiver.try_recv() {
            if envelope.state.is_some() {
                last_state = envelope.state.clone();
            }
            let sequence = envelope.transition.sequence;
            pending.insert(
                sequence,
                PendingEncoderBridgeLifecycleRecord {
                    record: EncoderBridgeLifecycleWorkerRecord::Transition(envelope.transition),
                    state: envelope.state,
                    gate: Some(envelope.gate),
                },
            );
        }
        if let Some(record) = overflow.take() {
            let item = PendingEncoderBridgeLifecycleRecord {
                record,
                state: last_state.clone(),
                gate: None,
            };
            pending.insert(item.sequence(), item);
        }
        while let Some(sequence) = pending.keys().next().copied() {
            if !pending.get(&sequence).is_some_and(|item| item.ready()) {
                break;
            }
            let item = pending
                .remove(&sequence)
                .expect("pending lifecycle record exists");
            persist(item.record, item.state);
        }
        if disconnected && pending.is_empty() && overflow.dropped.load(Ordering::Acquire) == 0 {
            break;
        }
        if disconnected {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn persist_encoder_bridge_lifecycle_worker_record(
    record: EncoderBridgeLifecycleWorkerRecord,
    state: Option<AppState>,
) {
    let Some(state) = state else {
        return;
    };
    match record {
        EncoderBridgeLifecycleWorkerRecord::Transition(transition) => {
            let message = format!(
                "sequence={} writerId={} sessionId={} role={} state={} liveOuter={} liveFifo={} liveResources={} detached={}",
                transition.sequence,
                transition.writer_id,
                transition.session_id,
                transition.role.label(),
                transition.state,
                transition.lifecycle.live_outer_writers,
                transition.lifecycle.live_fifo_writers,
                transition.lifecycle.live_resources,
                transition.lifecycle.detached_writers,
            );
            if let Ok(entry) = state.database.add_session_log(
                &transition.session_id,
                if transition.state == "detached" {
                    HealthLevel::Warn
                } else {
                    HealthLevel::Info
                },
                "encoder-bridge-writer-lifecycle",
                &message,
                None,
            ) {
                state.emit_event("session.log", entry);
            }
        }
        EncoderBridgeLifecycleWorkerRecord::Overflow {
            dropped_transitions,
            latest_sequence,
            lifecycle,
        } => state.emit_log(
            "warn",
            format!(
                "Encoder bridge lifecycle persistence queue overflowed by {dropped_transitions} transition(s); latestSequence={latest_sequence} liveOuter={} liveFifo={} liveResources={} detached={}",
                lifecycle.live_outer_writers,
                lifecycle.live_fifo_writers,
                lifecycle.live_resources,
                lifecycle.detached_writers,
            ),
        ),
    }
}

fn spawn_encoder_bridge_lifecycle_publisher<F>(
    capacity: usize,
    start: Option<std_mpsc::Receiver<()>>,
    persist: F,
) -> (
    EncoderBridgeLifecycleTransitionPublisher,
    thread::JoinHandle<()>,
)
where
    F: FnMut(EncoderBridgeLifecycleWorkerRecord, Option<AppState>) + Send + 'static,
{
    let (sender, receiver) = std_mpsc::sync_channel(capacity);
    let overflow = Arc::new(EncoderBridgeLifecycleOverflowState::default());
    let worker_overflow = overflow.clone();
    let worker = thread::Builder::new()
        .name("videorc-encoder-lifecycle-persistence".to_string())
        .spawn(move || {
            run_encoder_bridge_lifecycle_persistence_worker(
                receiver,
                worker_overflow,
                start,
                persist,
            );
        })
        .expect("could not start encoder lifecycle persistence worker");
    (
        EncoderBridgeLifecycleTransitionPublisher { sender, overflow },
        worker,
    )
}

static ENCODER_BRIDGE_LIFECYCLE_PUBLISHER: OnceLock<EncoderBridgeLifecycleTransitionPublisher> =
    OnceLock::new();

fn encoder_bridge_lifecycle_transition_publisher()
-> &'static EncoderBridgeLifecycleTransitionPublisher {
    ENCODER_BRIDGE_LIFECYCLE_PUBLISHER.get_or_init(|| {
        let (publisher, worker) = spawn_encoder_bridge_lifecycle_publisher(
            ENCODER_BRIDGE_LIFECYCLE_TRANSITION_CAPACITY,
            None,
            persist_encoder_bridge_lifecycle_worker_record,
        );
        drop(worker);
        publisher
    })
}

#[derive(Debug)]
struct EncoderBridgeWriterRegistryEntry {
    session_id: String,
    role: EncoderBridgeOutputRole,
    outer_live: bool,
    fifo_writers_live: usize,
    resource_live: bool,
    stop_signalled: bool,
    detached: bool,
}

#[derive(Debug, Default)]
struct EncoderBridgeWriterRegistry {
    writers: HashMap<String, EncoderBridgeWriterRegistryEntry>,
    next_transition_sequence: u64,
}

impl EncoderBridgeWriterRegistry {
    fn register(
        &mut self,
        writer_id: impl Into<String>,
        session_id: impl Into<String>,
        role: EncoderBridgeOutputRole,
    ) {
        self.writers.insert(
            writer_id.into(),
            EncoderBridgeWriterRegistryEntry {
                session_id: session_id.into(),
                role,
                outer_live: true,
                fifo_writers_live: 0,
                resource_live: true,
                stop_signalled: false,
                detached: false,
            },
        );
    }

    fn snapshot_excluding_session(
        &self,
        excluded_session_id: Option<&str>,
    ) -> EncoderBridgeLifecycleSnapshot {
        let mut snapshot = EncoderBridgeLifecycleSnapshot::default();
        for writer in self.writers.values().filter(|writer| {
            excluded_session_id.is_none_or(|session_id| writer.session_id != session_id)
        }) {
            snapshot.live_outer_writers += usize::from(writer.outer_live);
            snapshot.live_fifo_writers += writer.fifo_writers_live;
            snapshot.live_resources += usize::from(writer.resource_live);
            snapshot.detached_writers += usize::from(writer.detached && writer.resource_live);
        }
        snapshot
    }

    fn snapshot(&self) -> EncoderBridgeLifecycleSnapshot {
        self.snapshot_excluding_session(None)
    }

    fn admission_blocker(&self, next_session_id: &str) -> Option<EncoderBridgeLifecycleSnapshot> {
        let snapshot = self.snapshot_excluding_session(Some(next_session_id));
        (snapshot.live_resources > 0).then_some(snapshot)
    }

    fn sequenced_snapshot(&mut self) -> (u64, EncoderBridgeLifecycleSnapshot) {
        self.next_transition_sequence = self.next_transition_sequence.wrapping_add(1).max(1);
        (self.next_transition_sequence, self.snapshot())
    }

    fn signal_stop(&mut self, writer_id: &str) -> Option<(u64, EncoderBridgeLifecycleSnapshot)> {
        let writer = self.writers.get_mut(writer_id)?;
        if writer.stop_signalled {
            return None;
        }
        writer.stop_signalled = true;
        Some(self.sequenced_snapshot())
    }

    fn fifo_started(&mut self, writer_id: &str) -> Option<(u64, EncoderBridgeLifecycleSnapshot)> {
        let writer = self.writers.get_mut(writer_id)?;
        writer.fifo_writers_live = writer.fifo_writers_live.saturating_add(1);
        Some(self.sequenced_snapshot())
    }

    fn fifo_exited(
        &mut self,
        writer_id: &str,
    ) -> Option<(&'static str, u64, EncoderBridgeLifecycleSnapshot)> {
        let should_release = self.writers.get_mut(writer_id).is_some_and(|writer| {
            writer.fifo_writers_live = writer.fifo_writers_live.saturating_sub(1);
            !writer.outer_live && writer.fifo_writers_live == 0
        });
        if !self.writers.contains_key(writer_id) {
            return None;
        }
        if should_release {
            self.writers.remove(writer_id);
        }
        let (sequence, snapshot) = self.sequenced_snapshot();
        Some((
            if should_release {
                "fifo-exited/resource-released"
            } else {
                "fifo-exited"
            },
            sequence,
            snapshot,
        ))
    }

    fn outer_exited(
        &mut self,
        writer_id: &str,
    ) -> Option<(&'static str, u64, EncoderBridgeLifecycleSnapshot)> {
        let should_release = self.writers.get_mut(writer_id).is_some_and(|writer| {
            writer.outer_live = false;
            writer.fifo_writers_live == 0
        });
        if !self.writers.contains_key(writer_id) {
            return None;
        }
        if should_release {
            self.writers.remove(writer_id);
        }
        let (sequence, snapshot) = self.sequenced_snapshot();
        Some((
            if should_release {
                "outer-exited/resource-released"
            } else {
                "outer-exited"
            },
            sequence,
            snapshot,
        ))
    }

    fn mark_detached(&mut self, writer_id: &str) -> Option<(u64, EncoderBridgeLifecycleSnapshot)> {
        let writer = self.writers.get_mut(writer_id)?;
        writer.detached = true;
        Some(self.sequenced_snapshot())
    }
}

static ENCODER_BRIDGE_WRITER_REGISTRY: OnceLock<StdMutex<EncoderBridgeWriterRegistry>> =
    OnceLock::new();

#[cfg(test)]
pub(crate) static ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn encoder_bridge_writer_registry() -> &'static StdMutex<EncoderBridgeWriterRegistry> {
    ENCODER_BRIDGE_WRITER_REGISTRY
        .get_or_init(|| StdMutex::new(EncoderBridgeWriterRegistry::default()))
}

pub fn encoder_bridge_lifecycle_snapshot() -> EncoderBridgeLifecycleSnapshot {
    encoder_bridge_writer_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .snapshot()
}

pub async fn wait_for_encoder_bridge_start_admission(
    session_id: &str,
    grace: Duration,
) -> Result<EncoderBridgeLifecycleSnapshot> {
    let deadline = Instant::now() + grace;
    loop {
        let blocker = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .admission_blocker(session_id);
        match blocker {
            None => return Ok(encoder_bridge_lifecycle_snapshot()),
            Some(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Some(blocker) => {
                bail!(
                    "A previous recording still owns encoder resources (outer writers: {}, FIFO writers: {}, resources: {}, detached: {}). Restart Videorc to recover the encoder, then try recording again.",
                    blocker.live_outer_writers,
                    blocker.live_fifo_writers,
                    blocker.live_resources,
                    blocker.detached_writers,
                );
            }
        }
    }
}

#[derive(Clone)]
struct EncoderBridgeWriterLifecycle {
    state: Option<AppState>,
    writer_id: String,
    session_id: String,
    role: EncoderBridgeOutputRole,
    detached_ever: Arc<AtomicBool>,
    publisher: EncoderBridgeLifecycleTransitionPublisher,
    persistence_gate: Arc<EncoderBridgeLifecyclePersistenceGateState>,
}

impl std::fmt::Debug for EncoderBridgeWriterLifecycle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EncoderBridgeWriterLifecycle")
            .field("writer_id", &self.writer_id)
            .field("session_id", &self.session_id)
            .field("role", &self.role)
            .field("detached_ever", &self.detached_ever())
            .finish_non_exhaustive()
    }
}

impl EncoderBridgeWriterLifecycle {
    fn register(state: AppState, session_id: String, role: EncoderBridgeOutputRole) -> Self {
        let publisher = encoder_bridge_lifecycle_transition_publisher().clone();
        let lifecycle = Self {
            state: Some(state),
            writer_id: Uuid::new_v4().to_string(),
            session_id,
            role,
            detached_ever: Arc::new(AtomicBool::new(false)),
            persistence_gate: publisher.persistence_gate(),
            publisher,
        };
        encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register(
                lifecycle.writer_id.clone(),
                lifecycle.session_id.clone(),
                lifecycle.role,
            );
        lifecycle.emit("started", encoder_bridge_lifecycle_snapshot());
        lifecycle
    }

    #[cfg(test)]
    fn register_for_test(session_id: &str, role: EncoderBridgeOutputRole) -> Self {
        Self::register_for_test_with_publisher(
            session_id,
            role,
            encoder_bridge_lifecycle_transition_publisher().clone(),
        )
    }

    #[cfg(test)]
    fn register_for_test_with_publisher(
        session_id: &str,
        role: EncoderBridgeOutputRole,
        publisher: EncoderBridgeLifecycleTransitionPublisher,
    ) -> Self {
        let lifecycle = Self {
            state: None,
            writer_id: Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            role,
            detached_ever: Arc::new(AtomicBool::new(false)),
            persistence_gate: publisher.persistence_gate(),
            publisher,
        };
        encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .register(
                lifecycle.writer_id.clone(),
                lifecycle.session_id.clone(),
                lifecycle.role,
            );
        lifecycle
    }

    fn registered_role(&self) -> EncoderBridgeOutputRole {
        encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .writers
            .get(&self.writer_id)
            .map_or(self.role, |writer| writer.role)
    }

    fn stop_signalled(&self) {
        let mut registry = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = registry.signal_stop(&self.writer_id);
        if let Some((sequence, snapshot)) = transition {
            self.buffer_transition(sequence, "stop-signalled", snapshot);
        }
        drop(registry);
    }

    fn fifo_started(&self) {
        let mut registry = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = registry.fifo_started(&self.writer_id);
        if let Some((sequence, snapshot)) = transition {
            self.buffer_transition(sequence, "fifo-started", snapshot);
        }
        drop(registry);
    }

    fn fifo_exited(&self) {
        let mut registry = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = registry.fifo_exited(&self.writer_id);
        if let Some((state, sequence, snapshot)) = transition {
            self.buffer_transition(sequence, state, snapshot);
        }
        drop(registry);
    }

    fn outer_exited(&self) {
        let mut registry = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = registry.outer_exited(&self.writer_id);
        if let Some((state, sequence, snapshot)) = transition {
            self.buffer_transition(sequence, state, snapshot);
        }
        drop(registry);
    }

    fn mark_detached(&self) {
        if self.detached_ever.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut registry = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = registry.mark_detached(&self.writer_id);
        if let Some((sequence, snapshot)) = transition {
            self.buffer_transition(sequence, "detached", snapshot);
        }
        drop(registry);
    }

    fn detached_ever(&self) -> bool {
        self.detached_ever.load(Ordering::Acquire)
    }

    fn buffer_transition(
        &self,
        sequence: u64,
        state: &'static str,
        lifecycle: EncoderBridgeLifecycleSnapshot,
    ) {
        self.publisher
            .publish(EncoderBridgeLifecycleTransitionEnvelope {
                transition: EncoderBridgeLifecycleTransition {
                    sequence,
                    writer_id: self.writer_id.clone(),
                    session_id: self.session_id.clone(),
                    role: self.role,
                    state,
                    lifecycle,
                },
                state: self.state.clone(),
                gate: self.persistence_gate.clone(),
            });
    }

    fn persistence_gate(&self) -> Arc<EncoderBridgeLifecyclePersistenceGateState> {
        self.persistence_gate.clone()
    }

    fn cancel_failed_start(&self) {
        let snapshot = {
            let mut registry = encoder_bridge_writer_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            registry.writers.remove(&self.writer_id);
            registry.snapshot()
        };
        self.emit("start-failed/resource-released", snapshot);
    }

    fn emit(&self, transition: &str, snapshot: EncoderBridgeLifecycleSnapshot) {
        let Some(state) = self.state.as_ref() else {
            return;
        };
        let message = format!(
            "writerId={} role={} state={transition} liveOuter={} liveFifo={} liveResources={} detached={}",
            self.writer_id,
            encoder_bridge_output_role_label(self.registered_role()),
            snapshot.live_outer_writers,
            snapshot.live_fifo_writers,
            snapshot.live_resources,
            snapshot.detached_writers,
        );
        if let Ok(entry) = state.database.add_session_log(
            &self.session_id,
            if transition == "detached" {
                HealthLevel::Warn
            } else {
                HealthLevel::Info
            },
            "encoder-bridge-writer-lifecycle",
            &message,
            None,
        ) {
            state.emit_event("session.log", entry);
        }
    }
}

struct EncoderBridgeOuterWriterGuard {
    lifecycle: EncoderBridgeWriterLifecycle,
}

impl Drop for EncoderBridgeOuterWriterGuard {
    fn drop(&mut self) {
        self.lifecycle.outer_exited();
    }
}

struct EncoderBridgeFifoWriterGuard {
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
}

impl EncoderBridgeFifoWriterGuard {
    fn enter(lifecycle: Option<EncoderBridgeWriterLifecycle>) -> Self {
        if let Some(lifecycle) = lifecycle.as_ref() {
            lifecycle.fifo_started();
        }
        Self { lifecycle }
    }
}

impl Drop for EncoderBridgeFifoWriterGuard {
    fn drop(&mut self) {
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            lifecycle.fifo_exited();
        }
    }
}

type RegisteredFifoWriterTask = Box<dyn FnOnce() + Send + 'static>;

fn spawn_registered_fifo_writer<F>(
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
    builder: thread::Builder,
    writer: F,
) -> io::Result<thread::JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    spawn_registered_fifo_writer_with(lifecycle, writer, move |task| builder.spawn(task))
}

fn spawn_registered_fifo_writer_with<F, S>(
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
    writer: F,
    spawn: S,
) -> io::Result<thread::JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
    S: FnOnce(RegisteredFifoWriterTask) -> io::Result<thread::JoinHandle<()>>,
{
    // Registration is synchronous. The guard moves into the exact closure
    // handed to the thread spawner, so an unsuccessful spawn drops that
    // closure and immediately rolls back the live-FIFO registry count.
    let guard = EncoderBridgeFifoWriterGuard::enter(lifecycle);
    spawn(Box::new(move || {
        let _guard = guard;
        crate::host_pressure::promote_current_thread_for_live_media();
        writer();
    }))
}

/// Production admission decision made before a compositor frame enters
/// VideoToolbox. Encoded H.264 access units are never dropped because doing so
/// can break their dependent reference chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EncoderBridgePreEncodeAdmission {
    Submit,
    /// Streaming prioritizes bounded live latency. The compositor store is
    /// itself latest-wins, so skipping this submission coalesces superseded
    /// work and the next admitted tick reads the newest available frame.
    CoalesceLatestStreamFrame,
    /// Recording has no live-latency contract. When its bounded encoded queue
    /// is pressured but progressing, skip only the not-yet-encoded compositor
    /// tick. The bridge clock has already advanced, so the next admitted AU
    /// retains a truthful wall-time gap and every existing AU is delivered.
    PauseRecordingFrame,
    /// Recording/shared output fails before a long hidden backlog. Streaming
    /// also fails at its hard ceiling because dropping already-encoded access
    /// units would corrupt the stream until the next independently decodable
    /// frame.
    FailOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EncoderBridgeOutputQueuePolicy {
    role: EncoderBridgeOutputRole,
    coalesce_at_frames: Option<usize>,
    coalesce_at_age: Option<Duration>,
    max_frames: usize,
    max_age: Duration,
}

fn effective_encoder_bridge_output_role(
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeOutputRole {
    if diagnostics_context.role != EncoderBridgeOutputRole::Shared {
        return diagnostics_context.role;
    }
    match (
        diagnostics_context.recording_output.is_some(),
        diagnostics_context.stream_output.is_some(),
    ) {
        (true, false) => EncoderBridgeOutputRole::Recording,
        (false, true) => EncoderBridgeOutputRole::Stream,
        _ => EncoderBridgeOutputRole::Shared,
    }
}

fn encoder_bridge_output_queue_policy(
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeOutputQueuePolicy {
    let role = effective_encoder_bridge_output_role(diagnostics_context);
    match role {
        EncoderBridgeOutputRole::Stream => EncoderBridgeOutputQueuePolicy {
            role,
            coalesce_at_frames: Some(STREAM_OUTPUT_QUEUE_COALESCE_FRAMES),
            coalesce_at_age: Some(STREAM_OUTPUT_QUEUE_COALESCE_AGE),
            max_frames: STREAM_OUTPUT_QUEUE_MAX_FRAMES,
            max_age: STREAM_OUTPUT_QUEUE_MAX_AGE,
        },
        EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared => {
            EncoderBridgeOutputQueuePolicy {
                role,
                coalesce_at_frames: None,
                coalesce_at_age: None,
                max_frames: RECORDING_OUTPUT_QUEUE_MAX_FRAMES,
                max_age: RECORDING_OUTPUT_QUEUE_MAX_AGE,
            }
        }
    }
}

impl EncoderBridgeOutputQueuePolicy {
    /// Caps the recording ceiling where FFmpeg stamps raw frames on arrival
    /// (Linux raw YUV). Waiting adds no smoothing there: a backlog read in a
    /// burst is stamped together and thinned by the CFR filter exactly like
    /// skipped ticks, so the depth only shifts the picture behind the sound.
    /// The stream mailbox already keeps only the latest frame.
    fn for_arrival_stamped_raw_input(mut self, video_output: EncoderBridgeVideoOutput) -> Self {
        if cfg!(target_os = "linux")
            && video_output == EncoderBridgeVideoOutput::RawYuv420p
            && matches!(
                self.role,
                EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared
            )
        {
            self.max_frames = self
                .max_frames
                .min(ARRIVAL_STAMPED_RAW_RECORDING_QUEUE_MAX_FRAMES);
        }
        self
    }

    fn with_iso_audio_advance(mut self, fps: u32, advance_ms: u32) -> Self {
        if matches!(
            self.role,
            EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared
        ) {
            // A negative residual audio offset requires future audio samples.
            // FFmpeg therefore consumes video about this far behind capture.
            // Retain the corresponding encoded access units, plus the normal
            // pressure allowance. This does not retain raw/Metal frames or
            // change stream coalescing and no-progress failure deadlines.
            let lookahead_frames =
                (u64::from(fps) * u64::from(advance_ms.min(1000))).div_ceil(1000);
            self.max_frames += lookahead_frames as usize;
        }
        self
    }

    /// Plan 218 S3b: the stream's twin of `with_iso_audio_advance`. FFmpeg's
    /// scheduler keeps every output stream within 100 ms of the slowest, and
    /// the session audio reaches it a playout delay late (plus the split
    /// stream's audio advance and any negative microphone offset), so it
    /// deliberately holds each stream frame for that long before reading
    /// it. Shift the stream's coalesce and hard limits by that wait, so they
    /// measure our backlog instead of FFmpeg's interleave hold. The wedge
    /// bound is unchanged: an output that stops making progress still fails
    /// through `encoder_bridge_over_budget_escalation`.
    fn with_stream_interleave_allowance(mut self, fps: u32, allowance_ms: u32) -> Self {
        if self.role != EncoderBridgeOutputRole::Stream || allowance_ms == 0 {
            return self;
        }
        let allowance = Duration::from_millis(u64::from(allowance_ms.min(1000)));
        let allowance_frames =
            (u64::from(fps) * u64::from(allowance_ms.min(1000))).div_ceil(1000) as usize;
        self.coalesce_at_frames = self
            .coalesce_at_frames
            .map(|depth| depth + allowance_frames);
        self.coalesce_at_age = self.coalesce_at_age.map(|age| age + allowance);
        self.max_frames += allowance_frames;
        self.max_age += allowance;
        self
    }
}

fn encoder_bridge_pre_encode_admission(
    policy: EncoderBridgeOutputQueuePolicy,
    queue_depth: u64,
    oldest_frame_age: Option<Duration>,
) -> EncoderBridgePreEncodeAdmission {
    if queue_depth >= policy.max_frames as u64
        || oldest_frame_age.is_some_and(|age| age >= policy.max_age)
    {
        return EncoderBridgePreEncodeAdmission::FailOutput;
    }
    if policy.role == EncoderBridgeOutputRole::Stream
        && (policy
            .coalesce_at_frames
            .is_some_and(|depth| queue_depth >= depth as u64)
            || policy
                .coalesce_at_age
                .is_some_and(|limit| oldest_frame_age.is_some_and(|age| age >= limit)))
    {
        return EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame;
    }
    EncoderBridgePreEncodeAdmission::Submit
}

fn encoder_bridge_progress_aware_pre_encode_admission(
    policy: EncoderBridgeOutputQueuePolicy,
    queue_depth: u64,
    oldest_frame_age: Option<Duration>,
    last_progress_age: Duration,
    recording_no_progress_timeout: Duration,
) -> EncoderBridgePreEncodeAdmission {
    if policy.role == EncoderBridgeOutputRole::Stream {
        return encoder_bridge_pre_encode_admission(policy, queue_depth, oldest_frame_age);
    }

    // Recording age is evidence, not a live-latency SLA. Continue admitting
    // while the bounded depth still has room so the maintained pressure probe
    // can reproduce the exact 16-frame/~528ms incident shape. Once full, skip
    // only pre-encode ticks while downstream progress remains recent. Existing
    // encoded access units stay ordered and retained throughout the pause.
    if queue_depth < policy.max_frames as u64 {
        return EncoderBridgePreEncodeAdmission::Submit;
    }
    if last_progress_age < recording_no_progress_timeout {
        EncoderBridgePreEncodeAdmission::PauseRecordingFrame
    } else {
        EncoderBridgePreEncodeAdmission::FailOutput
    }
}

fn encoder_bridge_recording_no_progress_timeout(
    video_output: EncoderBridgeVideoOutput,
    raw_fifo_write_stall_tolerance: Duration,
) -> Duration {
    // Media Foundation retains the proven two-second bridge contract. Raw
    // fallback must not be failed on that shorter generic window when its
    // platform writer is explicitly allowed to wait longer for the next FIFO
    // byte (Windows MF). The writer's complete-frame hard timeout independently
    // bounds a write that keeps making byte progress.
    //
    // VideoToolbox waits out a starved FFmpeg (plan 087): its FIFO writer
    // tolerates the same window, so a recording pauses before encode through a
    // host stall and resumes with a truthful gap instead of ending.
    if video_output == EncoderBridgeVideoOutput::RawYuv420p {
        RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT.max(raw_fifo_write_stall_tolerance)
    } else if video_output.uses_video_toolbox() {
        OUTPUT_WEDGED_TIMEOUT
    } else {
        RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT
    }
}

fn refresh_raw_fifo_write_progress(
    writer: Option<&RawVideoFifoWriter>,
    observed_epoch: &mut u64,
    last_output_progress_at: &mut Instant,
) {
    let Some(writer) = writer else {
        return;
    };
    let current_epoch = writer.write_progress_epoch();
    if current_epoch != *observed_epoch {
        *observed_epoch = current_epoch;
        *last_output_progress_at = Instant::now();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EncoderBridgeOverBudgetEscalation {
    /// Keep the stream output alive: drop pre-encode like coalescing and re-check.
    Degrade,
    /// The violation is sustained (or the queue truly full): fail the output.
    Fail,
}

/// Stream output DEGRADES under pressure — its latest-wins coalescing makes
/// dropped frames an honest, visible quality trade. Recording uses the
/// separate progress-aware admission policy above.
/// A single over-age sample used to kill a recording outright — the
/// 2026-07-16 owner incident lost a 4K session 2s in at "oldest 251/250ms"
/// while the encoder was merely warming up (depth 6/16, still progressing).
///
/// Neither a full queue nor time spent over budget ends the stream: both are
/// what a starved host looks like, and the stream has no way back once its
/// writer exits. Only an output that made no progress at all for
/// `STREAM_OUTPUT_WEDGED_TIMEOUT` fails.
fn encoder_bridge_over_budget_escalation(
    last_progress_age: Duration,
) -> EncoderBridgeOverBudgetEscalation {
    if last_progress_age >= STREAM_OUTPUT_WEDGED_TIMEOUT {
        return EncoderBridgeOverBudgetEscalation::Fail;
    }
    EncoderBridgeOverBudgetEscalation::Degrade
}

/// Whether a finished stream stall was long enough to tell the streamer about.
fn stream_output_stall_is_notable(stall: Duration) -> bool {
    stall >= STREAM_OUTPUT_STALL_NOTICE_THRESHOLD
}

fn encoder_bridge_output_pressure_error(
    policy: EncoderBridgeOutputQueuePolicy,
    queue_depth: u64,
    oldest_frame_age: Option<Duration>,
    last_progress_age: Duration,
    recording_no_progress_timeout: Duration,
) -> io::Error {
    let age_ms = oldest_frame_age.map(|age| age.as_millis()).unwrap_or(0);
    let role = encoder_bridge_output_role_label(policy.role);
    let integrity = if policy.role == EncoderBridgeOutputRole::Stream {
        "encoded H.264 access units were preserved; the stream stopped instead of corrupting its reference chain"
    } else {
        "all queued encoded access units were preserved; the recording stopped only after downstream progress ceased"
    };
    if policy.role == EncoderBridgeOutputRole::Stream {
        io::Error::other(format!(
            "{role} encoder output made no progress for {}ms (limit {}ms; depth {queue_depth}/{}, oldest {age_ms}/{}ms); {integrity}",
            last_progress_age.as_millis(),
            STREAM_OUTPUT_WEDGED_TIMEOUT.as_millis(),
            policy.max_frames,
            policy.max_age.as_millis(),
        ))
    } else {
        io::Error::other(format!(
            "{role} encoder output made no progress for {}ms (limit {}ms; depth {queue_depth}/{}, oldest {age_ms}/{}ms); {integrity}",
            last_progress_age.as_millis(),
            recording_no_progress_timeout.as_millis(),
            policy.max_frames,
            policy.max_age.as_millis(),
        ))
    }
}

fn raw_video_fifo_capacity_pressure_error(policy: EncoderBridgeOutputQueuePolicy) -> io::Error {
    let role = encoder_bridge_output_role_label(policy.role);
    io::Error::other(format!(
        "{role} raw-video encoder output reached its bounded preserving queue capacity ({0}/{0} frames); admitted frames were preserved; the output stopped instead of replacing recording content",
        policy.max_frames,
    ))
}

const fn encoder_bridge_output_role_label(role: EncoderBridgeOutputRole) -> &'static str {
    match role {
        EncoderBridgeOutputRole::Recording => "recording",
        EncoderBridgeOutputRole::Stream => "stream",
        EncoderBridgeOutputRole::Shared => "shared recording/stream",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderBridgeOutputProfile {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

/// A record-only session has no stream to reassure the user about, and the
/// only fix within their reach is a smaller output, so say that.
pub(crate) fn recording_degraded_message(
    streaming: bool,
    produced_fps: f64,
    target_fps: u32,
) -> String {
    if streaming {
        format!(
            "Recording quality is degraded while streaming: the recording leg is producing {produced_fps:.0} fps against the selected {target_fps} fps. The saved file may be choppy. Check each destination for stream health."
        )
    } else {
        format!(
            "This computer can't keep up with the selected output: the recording is producing {produced_fps:.0} fps against the selected {target_fps} fps, so the saved file will be choppy. Choose a lower resolution in Output settings."
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderBridgeDiagnosticsContext {
    pub role: EncoderBridgeOutputRole,
    pub recording_output: Option<EncoderBridgeOutputProfile>,
    pub stream_output: Option<EncoderBridgeOutputProfile>,
    pub active_video_toolbox_output_encoders: u64,
    pub active_encoded_output_encoders: u64,
    pub separate_output_encoders_active: bool,
}

impl EncoderBridgeDiagnosticsContext {
    pub const fn shared() -> Self {
        Self {
            role: EncoderBridgeOutputRole::Shared,
            recording_output: None,
            stream_output: None,
            active_video_toolbox_output_encoders: 0,
            active_encoded_output_encoders: 0,
            separate_output_encoders_active: false,
        }
    }
}

impl Default for EncoderBridgeDiagnosticsContext {
    fn default() -> Self {
        Self::shared()
    }
}

#[cfg(any(test, debug_assertions))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct EncoderBridgeSettings {
    ffmpeg_path: String,
    output_path: PathBuf,
    width: u32,
    height: u32,
    fps: u32,
    duration_ms: u64,
    bitrate_kbps: u32,
}

#[cfg(any(test, debug_assertions))]
#[derive(Debug, Default, Clone)]
struct EncoderBridgeProgress {
    encoded_fps: Option<f64>,
    encoder_speed: Option<f64>,
    dropped_frames: u64,
    last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
struct EncoderBridgeRuntimeStats {
    queue_depth: u64,
    /// Peak combined pending encoder + FIFO depth observed this session.
    output_queue_high_water_frames: u64,
    /// Age of the oldest frame awaiting VideoToolbox completion or FIFO write.
    output_queue_oldest_frame_age_ms: Option<u64>,
    /// Peak oldest-frame age observed this session, retained after recovery.
    output_queue_oldest_frame_age_high_water_ms: Option<u64>,
    /// Time since the last encoder completion or complete FIFO AU write.
    output_last_progress_age_ms: Option<u64>,
    /// Number of ticks where a role-specific soft or hard output limit applied.
    output_queue_capacity_pressure_events: u64,
    /// Number of pressured intervals that returned to the healthy queue budget.
    output_pressure_recovery_events: u64,
    /// Frames coalesced before encoding by the stream latest-wins policy.
    /// This does not count encoded H.264 access units.
    output_queue_dropped_frames: u64,
    /// Recording ticks deliberately skipped before encode while queued AUs drain.
    output_pre_encode_skipped_frames: u64,
    /// Current per-stage VideoToolbox callback/in-flight depth.
    video_toolbox_pending_encode_frames: u64,
    /// Current per-stage encoded FIFO writer depth.
    video_toolbox_pending_fifo_frames: u64,
    /// Encoded H.264 AUs rejected after encode. Must remain zero in healthy and
    /// recoverable-pressure sessions.
    encoded_access_unit_dropped_frames: u64,
    input_fps: Option<f64>,
    dropped_frames: u64,
    encoder_speed: Option<f64>,
    /// Compositor frames re-fed to the encoder because no newer frame was ready by the
    /// CFR deadline — these become duplicate frames in the final file (the classic
    /// "frozen capture, ffmpeg duplicates the last frame" failure, now counted).
    repeated_fed_frames: u64,
    /// Number of distinct runs where the bridge re-fed one or more duplicate frames.
    repeated_frame_bursts: u64,
    /// Longest consecutive duplicate re-feed run observed by the bridge.
    max_repeated_frame_run: u64,
    /// Ticks where no usable compositor frame existed and synthetic filler was fed.
    synthetic_fallback_frames: u64,
    /// Max age (ms) of a compositor frame at the moment it was fed to the encoder.
    source_to_encode_age_ms: Option<u64>,
    /// P95 age (ms) of compositor frames at the moment they were fed to the encoder.
    source_to_encode_age_p95_ms: Option<f64>,
    /// P95 age (ms) of compositor frames that were re-fed as duplicate bridge frames.
    repeated_frame_age_p95_ms: Option<f64>,
    /// Max age (ms) of a compositor frame that was re-fed as a duplicate bridge frame.
    repeated_frame_age_max_ms: Option<u64>,
    /// Ticks where the bridge still copied YUV into FFmpeg, but the compositor frame also
    /// exposed an IOSurface-backed Metal target that a future VideoToolbox path can adopt.
    metal_target_frames: u64,
    /// Frames written through the raw-video FFmpeg bridge. Today this is the recording
    /// export hot path; zero-copy VideoToolbox export should drive it to zero.
    raw_video_copied_frames: u64,
    /// Raw-video FFmpeg writes whose source frame also exposed a Metal IOSurface target.
    metal_target_copied_frames: u64,
    /// Raw-video FFmpeg writes whose source frame carried the retained CoreVideo handle.
    metal_target_handle_frames: u64,
    /// Frames submitted to the encoder without a CPU raw-video copy.
    zero_copy_frames: u64,
    /// Retained Metal target frames encoded by the opt-in VideoToolbox sidecar probe.
    video_toolbox_probe_frames: u64,
    /// Encoded bytes copied from the opt-in VideoToolbox sidecar probe.
    video_toolbox_probe_bytes: u64,
    /// Failed attempts by the opt-in VideoToolbox sidecar probe.
    video_toolbox_probe_errors: u64,
    /// Retained Metal target frames written through the VideoToolbox H.264 output path.
    video_toolbox_output_frames: u64,
    /// Encoded bytes written through the VideoToolbox H.264 output path.
    video_toolbox_output_bytes: u64,
    /// Max inline VideoToolbox encode latency observed by the bridge writer.
    video_toolbox_output_encode_ms: Option<u64>,
    compositor_wait_p95_ms: Option<f64>,
    video_toolbox_submit_p95_ms: Option<f64>,
    /// P95 time the raw-video FIFO worker spent writing one frame into FFmpeg.
    raw_video_fifo_write_p95_ms: Option<f64>,
    video_toolbox_fifo_write_p95_ms: Option<f64>,
    video_toolbox_fifo_enqueue_p95_ms: Option<f64>,
    video_toolbox_fifo_enqueue_max_ms: Option<f64>,
    writer_loop_p95_ms: Option<f64>,
    writer_sleep_p95_ms: Option<f64>,
    writer_active_p95_ms: Option<f64>,
    deadline_lag_p95_ms: Option<f64>,
    deadline_lag_max_ms: Option<f64>,
    late_deadline_ticks: u64,
    schedule_skipped_ms: u64,
    /// Plan 218 S2: the encoded bytes of this diagnostics window as a bitrate.
    encoded_output_window_kbps: Option<f64>,
    /// Plan 218 S2: p95 age of the queue's oldest frame, sampled every tick.
    output_queue_age_p95_ms: Option<f64>,
    /// Plan 218 S2: stream coalesce trips, by the limit that tripped.
    output_queue_depth_trips: u64,
    output_queue_age_trips: u64,
    output_queue_last_trip: Option<StreamQueueTrip>,
    /// Plan 218 S3a: the stream encoder's bitrate right now and as chosen;
    /// `None` for a writer without an adaptive stream encoder.
    stream_bitrate_kbps: Option<u32>,
    stream_bitrate_chosen_kbps: Option<u32>,
    /// Plan 218 S3a: fifo overflows FFmpeg reported on this session's legs.
    stream_uplink_overflows: u64,
}

/// Which stream limit a coalesced tick hit (plan 218 S2). Depth wins when
/// both hold, as in `encoder_bridge_pre_encode_admission`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamQueueTrip {
    Depth,
    Age,
}

impl StreamQueueTrip {
    fn label(self) -> &'static str {
        match self {
            Self::Depth => "depth",
            Self::Age => "age",
        }
    }
}

fn stream_queue_trip(
    policy: EncoderBridgeOutputQueuePolicy,
    queue_depth: u64,
    oldest_frame_age: Option<Duration>,
) -> Option<StreamQueueTrip> {
    if policy.role != EncoderBridgeOutputRole::Stream {
        return None;
    }
    if policy
        .coalesce_at_frames
        .is_some_and(|depth| queue_depth >= depth as u64)
    {
        return Some(StreamQueueTrip::Depth);
    }
    if policy
        .coalesce_at_age
        .is_some_and(|limit| oldest_frame_age.is_some_and(|age| age >= limit))
    {
        return Some(StreamQueueTrip::Age);
    }
    None
}

// ---------------------------------------------------------------------------
// Plan 218 S3a: adaptive stream bitrate.
//
// One stream encode feeds every destination (owner decision D1), so the
// slowest connection sets the bitrate for all of them. The signal is FFmpeg's
// own word that a leg's fifo overflowed (the connection could not carry the
// stream; viewers there lost seconds of video), or sustained pressure in the
// bridge's stream queue. Each step lowers the encoder's AverageBitRate by
// 20 % of the chosen bitrate, down to a floor of 50 % (D2), where it holds
// and warns. Every clean 30 s gives 10 % back. The recording encoder is
// never touched.
// ---------------------------------------------------------------------------

/// A step down or up is this share of the chosen bitrate.
const STREAM_BITRATE_STEP_DOWN_SHARE: f64 = 0.20;
const STREAM_BITRATE_STEP_UP_SHARE: f64 = 0.10;
const STREAM_BITRATE_FLOOR_SHARE: f64 = 0.50;
/// After a step down, let the new rate show before stepping again: the leg's
/// fifo flushes on overflow, so the next overflow needs a fresh backlog.
const STREAM_BITRATE_STEP_DOWN_HOLD: Duration = Duration::from_secs(10);
/// A clean stretch this long earns a step back up.
const STREAM_BITRATE_RECOVER_AFTER: Duration = Duration::from_secs(30);
/// A rate that overflowed is a ceiling: recovery climbs to one step under
/// it and no further, or the stream saws between a rate the uplink carries
/// and one it does not (each tooth costs viewers seconds of video). After
/// this long without an overflow the ceiling lifts by one step, so a
/// congestion that passed does not pin the stream low for the session.
const STREAM_BITRATE_CEILING_RELAX_AFTER: Duration = Duration::from_secs(5 * 60);
/// The controller judges once per check interval, from session totals.
const STREAM_BITRATE_CHECK_INTERVAL: Duration = Duration::from_secs(2);
/// Bridge pressure counts as a signal when at least this share of the
/// interval's frames were coalesced (a start-up blip of two frames is not).
const STREAM_BITRATE_PRESSURE_SHARE: f64 = 0.10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamBitrateAction {
    Hold,
    StepDown(u32),
    StepUp(u32),
    /// A signal arrived while already at the floor.
    AtFloor,
}

#[derive(Debug)]
struct StreamBitrateController {
    chosen_kbps: u32,
    floor_kbps: u32,
    current_kbps: u32,
    fps: u32,
    last_overflows: u64,
    last_dropped: u64,
    last_check_at: Instant,
    last_step_down_at: Option<Instant>,
    last_step_up_at: Option<Instant>,
    clean_since: Instant,
    /// The lowest rate a leg overflowed at, and when the overflow signal
    /// last arrived; `None` once nothing overflowed or the ceiling relaxed
    /// up to the chosen rate.
    ceiling_kbps: Option<u32>,
    last_overflow_signal_at: Option<Instant>,
}

impl StreamBitrateController {
    /// Only a VideoToolbox stream encoder adapts today, so off macOS the
    /// controller is built by the tests alone.
    #[cfg(any(target_os = "macos", test))]
    fn new(chosen_kbps: u32, fps: u32, now: Instant) -> Self {
        Self {
            chosen_kbps,
            floor_kbps: ((f64::from(chosen_kbps) * STREAM_BITRATE_FLOOR_SHARE).round() as u32)
                .max(1),
            current_kbps: chosen_kbps,
            fps: fps.max(1),
            last_overflows: 0,
            last_dropped: 0,
            last_check_at: now,
            last_step_down_at: None,
            last_step_up_at: None,
            clean_since: now,
            ceiling_kbps: None,
            last_overflow_signal_at: None,
        }
    }

    fn step_up_kbps(&self) -> u32 {
        (f64::from(self.chosen_kbps) * STREAM_BITRATE_STEP_UP_SHARE).round() as u32
    }

    fn current_kbps(&self) -> u32 {
        self.current_kbps
    }

    fn at_floor(&self) -> bool {
        self.current_kbps <= self.floor_kbps
    }

    /// Feed the session totals of leg overflows and coalesced stream frames.
    fn observe(&mut self, now: Instant, overflows: u64, dropped: u64) -> StreamBitrateAction {
        let elapsed = now.saturating_duration_since(self.last_check_at);
        if elapsed < STREAM_BITRATE_CHECK_INTERVAL {
            return StreamBitrateAction::Hold;
        }
        let overflowed = overflows > self.last_overflows;
        let dropped_now = dropped.saturating_sub(self.last_dropped);
        let expected = f64::from(self.fps) * elapsed.as_secs_f64();
        let pressured =
            dropped_now >= 2 && dropped_now as f64 >= expected * STREAM_BITRATE_PRESSURE_SHARE;
        self.last_overflows = overflows;
        self.last_dropped = dropped;
        self.last_check_at = now;
        if overflowed || pressured {
            self.clean_since = now;
            if overflowed {
                self.last_overflow_signal_at = Some(now);
            }
            if self
                .last_step_down_at
                .is_some_and(|at| now.saturating_duration_since(at) < STREAM_BITRATE_STEP_DOWN_HOLD)
            {
                return StreamBitrateAction::Hold;
            }
            if overflowed {
                // The fifo was flushed at the last step, so an overflow now
                // is this rate's own: the uplink does not carry it.
                self.ceiling_kbps = Some(
                    self.ceiling_kbps
                        .map_or(self.current_kbps, |ceiling| ceiling.min(self.current_kbps)),
                );
            }
            if self.at_floor() {
                return StreamBitrateAction::AtFloor;
            }
            let step =
                (f64::from(self.chosen_kbps) * STREAM_BITRATE_STEP_DOWN_SHARE).round() as u32;
            self.current_kbps = self.current_kbps.saturating_sub(step).max(self.floor_kbps);
            self.last_step_down_at = Some(now);
            return StreamBitrateAction::StepDown(self.current_kbps);
        }
        if let (Some(ceiling), Some(at)) = (self.ceiling_kbps, self.last_overflow_signal_at)
            && now.saturating_duration_since(at) >= STREAM_BITRATE_CEILING_RELAX_AFTER
        {
            let lifted = ceiling.saturating_add(self.step_up_kbps());
            self.ceiling_kbps = (lifted < self.chosen_kbps).then_some(lifted);
            self.last_overflow_signal_at = Some(now);
        }
        if self.current_kbps < self.chosen_kbps
            && now.saturating_duration_since(self.clean_since) >= STREAM_BITRATE_RECOVER_AFTER
            && self
                .last_step_up_at
                .is_none_or(|at| now.saturating_duration_since(at) >= STREAM_BITRATE_RECOVER_AFTER)
        {
            let next = self
                .current_kbps
                .saturating_add(self.step_up_kbps())
                .min(self.chosen_kbps);
            if self.ceiling_kbps.is_some_and(|ceiling| next >= ceiling) {
                return StreamBitrateAction::Hold;
            }
            self.current_kbps = next;
            self.last_step_up_at = Some(now);
            return StreamBitrateAction::StepUp(self.current_kbps);
        }
        StreamBitrateAction::Hold
    }
}

/// The session's leg-overflow count, shared between the FFmpeg stderr
/// monitor (which counts) and the stream writer (which reads it every
/// tick). Keyed by session: a new session starts a new counter.
static STREAM_UPLINK_OVERFLOWS: StdMutex<Option<(String, Arc<AtomicU64>)>> = StdMutex::new(None);

pub(crate) fn stream_uplink_overflow_counter(session_id: &str) -> Arc<AtomicU64> {
    let mut guard = STREAM_UPLINK_OVERFLOWS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.as_ref() {
        Some((owner, counter)) if owner == session_id => counter.clone(),
        _ => {
            let counter = Arc::new(AtomicU64::new(0));
            *guard = Some((session_id.to_string(), counter.clone()));
            counter
        }
    }
}

/// Counts one fifo overflow on the session and returns the new total.
pub(crate) fn record_stream_uplink_overflow(session_id: &str) -> u64 {
    stream_uplink_overflow_counter(session_id).fetch_add(1, Ordering::AcqRel) + 1
}

/// The bytes written since the window opened, as kbps; `None` until the
/// window is long enough to mean anything.
fn encoded_window_kbps(
    total_bytes: u64,
    window_started_bytes: u64,
    window_started_at: Instant,
) -> Option<f64> {
    let elapsed = window_started_at.elapsed().as_secs_f64();
    if elapsed < 0.25 {
        return None;
    }
    Some(total_bytes.saturating_sub(window_started_bytes) as f64 * 8.0 / 1000.0 / elapsed)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct EncoderBridgeRoleProcessDiagnostics {
    raw_video_copied_frames: u64,
    dropped_frames: u64,
    encoder_speed: Option<f64>,
    recording_raw_video_copied_frames: u64,
    stream_raw_video_copied_frames: u64,
    recording_dropped_frames: u64,
    stream_dropped_frames: u64,
    recording_encoder_speed: Option<f64>,
    stream_encoder_speed: Option<f64>,
}

/// Generic artifact diagnostics describe the local recording whenever split
/// record/stream encoders are active. The post-recording freeze repair consumes
/// these fields, so a later stream snapshot must neither erase recording
/// evidence with zeroes nor inject stream-only defects into recording policy.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct EncoderBridgeRecordingArtifactDiagnostics {
    input_fps: Option<f64>,
    repeated_fed_frames: u64,
    repeated_frame_bursts: u64,
    max_repeated_frame_run: u64,
    synthetic_fallback_frames: u64,
    source_to_encode_age_ms: Option<u64>,
    source_to_encode_age_p95_ms: Option<f64>,
    repeated_frame_age_p95_ms: Option<f64>,
    repeated_frame_age_max_ms: Option<u64>,
}

impl EncoderBridgeRecordingArtifactDiagnostics {
    fn from_runtime(runtime: EncoderBridgeRuntimeStats) -> Self {
        Self {
            input_fps: runtime.input_fps,
            repeated_fed_frames: runtime.repeated_fed_frames,
            repeated_frame_bursts: runtime.repeated_frame_bursts,
            max_repeated_frame_run: runtime.max_repeated_frame_run,
            synthetic_fallback_frames: runtime.synthetic_fallback_frames,
            source_to_encode_age_ms: runtime.source_to_encode_age_ms,
            source_to_encode_age_p95_ms: runtime.source_to_encode_age_p95_ms,
            repeated_frame_age_p95_ms: runtime.repeated_frame_age_p95_ms,
            repeated_frame_age_max_ms: runtime.repeated_frame_age_max_ms,
        }
    }

    fn from_stats(stats: &DiagnosticStats) -> Self {
        Self {
            input_fps: stats.encoder_bridge_input_fps,
            repeated_fed_frames: stats.encoder_bridge_repeated_frames,
            repeated_frame_bursts: stats.encoder_bridge_repeated_frame_bursts,
            max_repeated_frame_run: stats.encoder_bridge_max_repeated_frame_run,
            synthetic_fallback_frames: stats.encoder_bridge_synthetic_frames,
            source_to_encode_age_ms: stats.encoder_bridge_source_age_ms,
            source_to_encode_age_p95_ms: stats.encoder_bridge_source_age_p95_ms,
            repeated_frame_age_p95_ms: stats.encoder_bridge_repeated_frame_age_p95_ms,
            repeated_frame_age_max_ms: stats.encoder_bridge_repeated_frame_age_max_ms,
        }
    }
}

fn merge_encoder_bridge_recording_artifact_diagnostics(
    base: &DiagnosticStats,
    runtime: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeRecordingArtifactDiagnostics {
    if diagnostics_context.separate_output_encoders_active
        && diagnostics_context.recording_output.is_some()
        && effective_encoder_bridge_output_role(diagnostics_context)
            == EncoderBridgeOutputRole::Stream
    {
        EncoderBridgeRecordingArtifactDiagnostics::from_stats(base)
    } else {
        EncoderBridgeRecordingArtifactDiagnostics::from_runtime(runtime)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct EncoderBridgeMergedRoleDiagnostics {
    recording: EncoderBridgeRoleDiagnosticStats,
    stream: EncoderBridgeRoleDiagnosticStats,
    aggregate: EncoderBridgeRoleDiagnosticStats,
}

fn runtime_role_diagnostics(
    runtime: EncoderBridgeRuntimeStats,
) -> EncoderBridgeRoleDiagnosticStats {
    EncoderBridgeRoleDiagnosticStats {
        metal_target_frames: runtime.metal_target_frames,
        metal_target_copied_frames: runtime.metal_target_copied_frames,
        metal_target_handle_frames: runtime.metal_target_handle_frames,
        zero_copy_frames: runtime.zero_copy_frames,
        video_toolbox_probe_frames: runtime.video_toolbox_probe_frames,
        video_toolbox_probe_bytes: runtime.video_toolbox_probe_bytes,
        video_toolbox_probe_errors: runtime.video_toolbox_probe_errors,
        video_toolbox_output_encode_ms: runtime.video_toolbox_output_encode_ms,
        compositor_wait_p95_ms: runtime.compositor_wait_p95_ms,
        video_toolbox_submit_p95_ms: runtime.video_toolbox_submit_p95_ms,
        raw_video_fifo_write_p95_ms: runtime.raw_video_fifo_write_p95_ms,
        video_toolbox_fifo_write_p95_ms: runtime.video_toolbox_fifo_write_p95_ms,
        video_toolbox_fifo_enqueue_p95_ms: runtime.video_toolbox_fifo_enqueue_p95_ms,
        video_toolbox_fifo_enqueue_max_ms: runtime.video_toolbox_fifo_enqueue_max_ms,
        writer_loop_p95_ms: runtime.writer_loop_p95_ms,
        writer_sleep_p95_ms: runtime.writer_sleep_p95_ms,
        writer_active_p95_ms: runtime.writer_active_p95_ms,
        deadline_lag_p95_ms: runtime.deadline_lag_p95_ms,
        deadline_lag_max_ms: runtime.deadline_lag_max_ms,
        late_deadline_ticks: runtime.late_deadline_ticks,
        schedule_skipped_ms: runtime.schedule_skipped_ms,
    }
}

fn max_optional_f64(left: Option<f64>, right: Option<f64>) -> Option<f64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn role_diagnostics_high_water(
    previous: EncoderBridgeRoleDiagnosticStats,
    current: EncoderBridgeRoleDiagnosticStats,
) -> EncoderBridgeRoleDiagnosticStats {
    EncoderBridgeRoleDiagnosticStats {
        metal_target_frames: previous
            .metal_target_frames
            .max(current.metal_target_frames),
        metal_target_copied_frames: previous
            .metal_target_copied_frames
            .max(current.metal_target_copied_frames),
        metal_target_handle_frames: previous
            .metal_target_handle_frames
            .max(current.metal_target_handle_frames),
        zero_copy_frames: previous.zero_copy_frames.max(current.zero_copy_frames),
        video_toolbox_probe_frames: previous
            .video_toolbox_probe_frames
            .max(current.video_toolbox_probe_frames),
        video_toolbox_probe_bytes: previous
            .video_toolbox_probe_bytes
            .max(current.video_toolbox_probe_bytes),
        video_toolbox_probe_errors: previous
            .video_toolbox_probe_errors
            .max(current.video_toolbox_probe_errors),
        video_toolbox_output_encode_ms: max_optional_u64(
            previous.video_toolbox_output_encode_ms,
            current.video_toolbox_output_encode_ms,
        ),
        compositor_wait_p95_ms: max_optional_f64(
            previous.compositor_wait_p95_ms,
            current.compositor_wait_p95_ms,
        ),
        video_toolbox_submit_p95_ms: max_optional_f64(
            previous.video_toolbox_submit_p95_ms,
            current.video_toolbox_submit_p95_ms,
        ),
        raw_video_fifo_write_p95_ms: max_optional_f64(
            previous.raw_video_fifo_write_p95_ms,
            current.raw_video_fifo_write_p95_ms,
        ),
        video_toolbox_fifo_write_p95_ms: max_optional_f64(
            previous.video_toolbox_fifo_write_p95_ms,
            current.video_toolbox_fifo_write_p95_ms,
        ),
        video_toolbox_fifo_enqueue_p95_ms: max_optional_f64(
            previous.video_toolbox_fifo_enqueue_p95_ms,
            current.video_toolbox_fifo_enqueue_p95_ms,
        ),
        video_toolbox_fifo_enqueue_max_ms: max_optional_f64(
            previous.video_toolbox_fifo_enqueue_max_ms,
            current.video_toolbox_fifo_enqueue_max_ms,
        ),
        writer_loop_p95_ms: max_optional_f64(
            previous.writer_loop_p95_ms,
            current.writer_loop_p95_ms,
        ),
        writer_sleep_p95_ms: max_optional_f64(
            previous.writer_sleep_p95_ms,
            current.writer_sleep_p95_ms,
        ),
        writer_active_p95_ms: max_optional_f64(
            previous.writer_active_p95_ms,
            current.writer_active_p95_ms,
        ),
        deadline_lag_p95_ms: max_optional_f64(
            previous.deadline_lag_p95_ms,
            current.deadline_lag_p95_ms,
        ),
        deadline_lag_max_ms: max_optional_f64(
            previous.deadline_lag_max_ms,
            current.deadline_lag_max_ms,
        ),
        late_deadline_ticks: previous
            .late_deadline_ticks
            .max(current.late_deadline_ticks),
        schedule_skipped_ms: previous
            .schedule_skipped_ms
            .max(current.schedule_skipped_ms),
    }
}

fn aggregate_role_diagnostics(
    recording: EncoderBridgeRoleDiagnosticStats,
    stream: EncoderBridgeRoleDiagnosticStats,
) -> EncoderBridgeRoleDiagnosticStats {
    EncoderBridgeRoleDiagnosticStats {
        metal_target_frames: recording
            .metal_target_frames
            .saturating_add(stream.metal_target_frames),
        metal_target_copied_frames: recording
            .metal_target_copied_frames
            .saturating_add(stream.metal_target_copied_frames),
        metal_target_handle_frames: recording
            .metal_target_handle_frames
            .saturating_add(stream.metal_target_handle_frames),
        zero_copy_frames: recording
            .zero_copy_frames
            .saturating_add(stream.zero_copy_frames),
        video_toolbox_probe_frames: recording
            .video_toolbox_probe_frames
            .saturating_add(stream.video_toolbox_probe_frames),
        video_toolbox_probe_bytes: recording
            .video_toolbox_probe_bytes
            .saturating_add(stream.video_toolbox_probe_bytes),
        video_toolbox_probe_errors: recording
            .video_toolbox_probe_errors
            .saturating_add(stream.video_toolbox_probe_errors),
        video_toolbox_output_encode_ms: max_optional_u64(
            recording.video_toolbox_output_encode_ms,
            stream.video_toolbox_output_encode_ms,
        ),
        compositor_wait_p95_ms: max_optional_f64(
            recording.compositor_wait_p95_ms,
            stream.compositor_wait_p95_ms,
        ),
        video_toolbox_submit_p95_ms: max_optional_f64(
            recording.video_toolbox_submit_p95_ms,
            stream.video_toolbox_submit_p95_ms,
        ),
        raw_video_fifo_write_p95_ms: max_optional_f64(
            recording.raw_video_fifo_write_p95_ms,
            stream.raw_video_fifo_write_p95_ms,
        ),
        video_toolbox_fifo_write_p95_ms: max_optional_f64(
            recording.video_toolbox_fifo_write_p95_ms,
            stream.video_toolbox_fifo_write_p95_ms,
        ),
        video_toolbox_fifo_enqueue_p95_ms: max_optional_f64(
            recording.video_toolbox_fifo_enqueue_p95_ms,
            stream.video_toolbox_fifo_enqueue_p95_ms,
        ),
        video_toolbox_fifo_enqueue_max_ms: max_optional_f64(
            recording.video_toolbox_fifo_enqueue_max_ms,
            stream.video_toolbox_fifo_enqueue_max_ms,
        ),
        writer_loop_p95_ms: max_optional_f64(
            recording.writer_loop_p95_ms,
            stream.writer_loop_p95_ms,
        ),
        writer_sleep_p95_ms: max_optional_f64(
            recording.writer_sleep_p95_ms,
            stream.writer_sleep_p95_ms,
        ),
        writer_active_p95_ms: max_optional_f64(
            recording.writer_active_p95_ms,
            stream.writer_active_p95_ms,
        ),
        deadline_lag_p95_ms: max_optional_f64(
            recording.deadline_lag_p95_ms,
            stream.deadline_lag_p95_ms,
        ),
        deadline_lag_max_ms: max_optional_f64(
            recording.deadline_lag_max_ms,
            stream.deadline_lag_max_ms,
        ),
        late_deadline_ticks: recording
            .late_deadline_ticks
            .saturating_add(stream.late_deadline_ticks),
        schedule_skipped_ms: recording
            .schedule_skipped_ms
            .saturating_add(stream.schedule_skipped_ms),
    }
}

fn merge_encoder_bridge_role_diagnostics(
    base: &DiagnosticStats,
    runtime: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeMergedRoleDiagnostics {
    let current = runtime_role_diagnostics(runtime);
    if !diagnostics_context.separate_output_encoders_active {
        return EncoderBridgeMergedRoleDiagnostics {
            recording: Default::default(),
            stream: Default::default(),
            aggregate: current,
        };
    }

    let mut recording = base.encoder_bridge_recording_role_diagnostics;
    let mut stream = base.encoder_bridge_stream_role_diagnostics;
    match effective_encoder_bridge_output_role(diagnostics_context) {
        EncoderBridgeOutputRole::Recording => {
            recording = role_diagnostics_high_water(recording, current);
        }
        EncoderBridgeOutputRole::Stream => {
            stream = role_diagnostics_high_water(stream, current);
        }
        EncoderBridgeOutputRole::Shared => {
            debug_assert!(
                false,
                "a shared bridge cannot report separate output encoders"
            );
        }
    }
    EncoderBridgeMergedRoleDiagnostics {
        recording,
        stream,
        aggregate: aggregate_role_diagnostics(recording, stream),
    }
}

fn encoder_bridge_recording_diagnostics_target_fps(
    target_fps: u32,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> u32 {
    if diagnostics_context.separate_output_encoders_active {
        diagnostics_context
            .recording_output
            .map_or(target_fps, |output| output.fps)
    } else {
        target_fps
    }
}

fn merge_encoder_bridge_recording_error(
    base: &DiagnosticStats,
    error: Option<String>,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> Option<String> {
    if diagnostics_context.separate_output_encoders_active
        && diagnostics_context.recording_output.is_some()
    {
        if effective_encoder_bridge_output_role(diagnostics_context)
            == EncoderBridgeOutputRole::Stream
        {
            return base.encoder_bridge_error.clone();
        }
        return error.or_else(|| base.encoder_bridge_error.clone());
    }
    error
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EncoderBridgeMergedOutputPressure {
    recording: EncoderBridgeRoleOutputPressureStats,
    stream: EncoderBridgeRoleOutputPressureStats,
    aggregate: EncoderBridgeRoleOutputPressureStats,
}

fn runtime_output_pressure(
    runtime: EncoderBridgeRuntimeStats,
) -> EncoderBridgeRoleOutputPressureStats {
    EncoderBridgeRoleOutputPressureStats {
        output_queue_high_water_frames: runtime.output_queue_high_water_frames,
        output_queue_oldest_frame_age_high_water_ms: runtime
            .output_queue_oldest_frame_age_high_water_ms,
        output_last_progress_age_ms: runtime.output_last_progress_age_ms,
        output_pressure_recovery_events: runtime.output_pressure_recovery_events,
        output_pre_encode_skipped_frames: runtime.output_pre_encode_skipped_frames,
        video_toolbox_pending_encode_frames: runtime.video_toolbox_pending_encode_frames,
        video_toolbox_pending_fifo_frames: runtime.video_toolbox_pending_fifo_frames,
        encoded_access_unit_dropped_frames: runtime.encoded_access_unit_dropped_frames,
    }
}

/// A bridge that has exited has no current queue or VideoToolbox stage depth.
/// Keep cumulative/high-water incident evidence, but do not let one stopped
/// split-output role make the surviving role look permanently backlogged.
fn mark_encoder_bridge_output_inactive(
    mut runtime: EncoderBridgeRuntimeStats,
) -> EncoderBridgeRuntimeStats {
    runtime.queue_depth = 0;
    runtime.output_queue_oldest_frame_age_ms = None;
    runtime.output_last_progress_age_ms = None;
    runtime.video_toolbox_pending_encode_frames = 0;
    runtime.video_toolbox_pending_fifo_frames = 0;
    runtime
}

fn max_optional_u64(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn aggregate_output_pressure(
    recording: EncoderBridgeRoleOutputPressureStats,
    stream: EncoderBridgeRoleOutputPressureStats,
) -> EncoderBridgeRoleOutputPressureStats {
    EncoderBridgeRoleOutputPressureStats {
        output_queue_high_water_frames: recording
            .output_queue_high_water_frames
            .max(stream.output_queue_high_water_frames),
        output_queue_oldest_frame_age_high_water_ms: max_optional_u64(
            recording.output_queue_oldest_frame_age_high_water_ms,
            stream.output_queue_oldest_frame_age_high_water_ms,
        ),
        output_last_progress_age_ms: max_optional_u64(
            recording.output_last_progress_age_ms,
            stream.output_last_progress_age_ms,
        ),
        output_pressure_recovery_events: recording
            .output_pressure_recovery_events
            .saturating_add(stream.output_pressure_recovery_events),
        output_pre_encode_skipped_frames: recording
            .output_pre_encode_skipped_frames
            .saturating_add(stream.output_pre_encode_skipped_frames),
        video_toolbox_pending_encode_frames: recording
            .video_toolbox_pending_encode_frames
            .saturating_add(stream.video_toolbox_pending_encode_frames),
        video_toolbox_pending_fifo_frames: recording
            .video_toolbox_pending_fifo_frames
            .saturating_add(stream.video_toolbox_pending_fifo_frames),
        encoded_access_unit_dropped_frames: recording
            .encoded_access_unit_dropped_frames
            .saturating_add(stream.encoded_access_unit_dropped_frames),
    }
}

fn merge_encoder_bridge_role_output_pressure(
    base: &DiagnosticStats,
    runtime: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeMergedOutputPressure {
    if !diagnostics_context.separate_output_encoders_active {
        return EncoderBridgeMergedOutputPressure {
            recording: Default::default(),
            stream: Default::default(),
            aggregate: runtime_output_pressure(runtime),
        };
    }

    let mut recording = base.encoder_bridge_recording_output_pressure;
    let mut stream = base.encoder_bridge_stream_output_pressure;
    match effective_encoder_bridge_output_role(diagnostics_context) {
        EncoderBridgeOutputRole::Recording => recording = runtime_output_pressure(runtime),
        EncoderBridgeOutputRole::Stream => stream = runtime_output_pressure(runtime),
        EncoderBridgeOutputRole::Shared => {
            debug_assert!(
                false,
                "a shared bridge cannot report separate output encoders"
            );
        }
    }

    EncoderBridgeMergedOutputPressure {
        recording,
        stream,
        aggregate: aggregate_output_pressure(recording, stream),
    }
}

fn merge_encoder_bridge_role_process_diagnostics(
    base: &DiagnosticStats,
    runtime: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
) -> EncoderBridgeRoleProcessDiagnostics {
    let mut recording_raw_video_copied_frames =
        base.encoder_bridge_recording_raw_video_copied_frames;
    let mut stream_raw_video_copied_frames = base.encoder_bridge_stream_raw_video_copied_frames;
    let mut recording_dropped_frames = base.encoder_bridge_recording_dropped_frames;
    let mut stream_dropped_frames = base.encoder_bridge_stream_dropped_frames;
    let mut recording_encoder_speed = base.encoder_bridge_recording_encoder_speed;
    let mut stream_encoder_speed = base.encoder_bridge_stream_encoder_speed;

    match effective_encoder_bridge_output_role(diagnostics_context) {
        EncoderBridgeOutputRole::Recording => {
            recording_raw_video_copied_frames = runtime.raw_video_copied_frames;
            recording_dropped_frames = runtime.dropped_frames;
            recording_encoder_speed = runtime.encoder_speed;
        }
        EncoderBridgeOutputRole::Stream => {
            stream_raw_video_copied_frames = runtime.raw_video_copied_frames;
            stream_dropped_frames = runtime.dropped_frames;
            stream_encoder_speed = runtime.encoder_speed;
        }
        EncoderBridgeOutputRole::Shared => {
            if diagnostics_context.recording_output.is_some() {
                recording_raw_video_copied_frames = runtime.raw_video_copied_frames;
                recording_dropped_frames = runtime.dropped_frames;
                recording_encoder_speed = runtime.encoder_speed;
            }
            if diagnostics_context.stream_output.is_some() {
                stream_raw_video_copied_frames = runtime.raw_video_copied_frames;
                stream_dropped_frames = runtime.dropped_frames;
                stream_encoder_speed = runtime.encoder_speed;
            }
        }
    }

    let slower_speed = |left: Option<f64>, right: Option<f64>| match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    };
    let (raw_video_copied_frames, dropped_frames, encoder_speed) =
        if diagnostics_context.separate_output_encoders_active {
            (
                recording_raw_video_copied_frames.saturating_add(stream_raw_video_copied_frames),
                recording_dropped_frames.saturating_add(stream_dropped_frames),
                slower_speed(recording_encoder_speed, stream_encoder_speed),
            )
        } else {
            (
                runtime.raw_video_copied_frames,
                runtime.dropped_frames,
                runtime.encoder_speed,
            )
        };

    EncoderBridgeRoleProcessDiagnostics {
        raw_video_copied_frames,
        dropped_frames,
        encoder_speed,
        recording_raw_video_copied_frames,
        stream_raw_video_copied_frames,
        recording_dropped_frames,
        stream_dropped_frames,
        recording_encoder_speed,
        stream_encoder_speed,
    }
}

#[cfg(test)]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceIsoSelectionTiming {
    index: u64,
    compositor_sequence: u64,
    pts_seconds: f64,
    captured_ms: f64,
    presented_ms: Option<f64>,
    epoch_ms: Option<f64>,
    selected_ms: f64,
    content_clock_met: Option<bool>,
    content_target_ms: Option<f64>,
}

// A common monotonic origin lets maintained runtime artifacts correlate the
// controlled capture callbacks with actual bridge selections. Never compiled
// into production and never written from a hot capture/encoding callback.
#[cfg(test)]
pub(crate) fn test_source_iso_trace_ms(at: Instant) -> f64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = *ORIGIN.get_or_init(Instant::now);
    if at >= origin {
        at.duration_since(origin).as_secs_f64() * 1000.0
    } else {
        -origin.duration_since(at).as_secs_f64() * 1000.0
    }
}

/// A compositor frame fed into the encoder FIFO on one tick.
#[derive(Clone)]
struct FedCompositorFrame {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    // held to keep the ISO lease alive; only Metal reads it
    iso_lease: Option<Arc<SourceIsoLeasedFrame>>,
    /// Retains the compositor's immutable allocation through FIFO delivery. Raw
    /// output writes these bytes directly instead of copying them into a second
    /// full-frame bridge buffer.
    frame: CompositorFrameHandle,
    sequence: u64,
    captured_at: Instant,
    age_ms: u64,
    has_metal_iosurface_target: bool,
    has_metal_export_handle: bool,
    #[cfg(target_os = "macos")]
    metal_target: Option<Arc<crate::metal_compositor::MetalCompositorTargetPixelBuffer>>,
}

#[derive(Debug)]
struct IsoVideoStopBoundary {
    local: StdMutex<Option<IsoLocalVideoStop>>,
    global: Arc<OnceLock<Instant>>,
}

#[derive(Debug)]
struct IsoLocalVideoStop {
    at: Instant,
    retained: Option<Arc<SourceIsoLeasedFrame>>,
}

impl IsoVideoStopBoundary {
    fn boundary(&self) -> Option<Instant> {
        let local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        local
            .as_ref()
            .map(|local| local.at)
            .into_iter()
            .chain(self.global.get().copied())
            .min()
    }

    fn request(&self, boundary: Instant, member: Option<&IsoBatchMember>) {
        let mut local = self.local.lock().unwrap_or_else(|p| p.into_inner());
        if local.as_ref().is_some_and(|local| local.at <= boundary) {
            return;
        }
        let retained = if self.global.get().is_none_or(|global| boundary < *global) {
            member.and_then(|member| member.store.retire(member.role, Some(boundary)))
        } else {
            None
        };
        *local = Some(IsoLocalVideoStop {
            at: boundary,
            retained,
        });
    }

    fn retained(&self) -> Option<FedCompositorFrame> {
        self.local
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(|local| local.retained.clone())
            .map(fed_iso_frame)
    }
}

#[derive(Clone, Debug)]
struct IsoBatchMember {
    store: Arc<SourceIsoBatchStore>,
    role: usize,
}
impl IsoBatchMember {
    fn active(&self) -> bool {
        self.store.membership().active[self.role]
    }
    fn retire(&self) {
        self.store.retire(self.role, None);
    }
    /// Plan 200 D1: frames this member's file keeps after the separate files
    /// were shed, or `None` while it records.
    fn shed_frames(&self) -> Option<u64> {
        self.store.shed_frames(self.role)
    }
}

/// W135: a separate file still catching up when Stop arrives may owe more than
/// `ISO_TERMINAL_VIDEO_DRAIN` can encode. Such a file ends at its own last tick, before
/// anyone reads the Stop boundary, instead of failing the drain.
fn shed_late_iso_member_at_stop(
    member: Option<&IsoBatchMember>,
    stop_at: Option<&IsoVideoStopBoundary>,
) {
    if let (Some(member), Some(stop_at)) = (member, stop_at)
        && stop_at.global.get().is_some()
    {
        member.store.shed_late_files_at_stop();
    }
}

/// Only the recording leg (or the shared leg) feeds the session's frame
/// accounting: a dedicated stream writer must not double-count it, and
/// neither may the Screen and Camera files' writers (#1631), which encode
/// beside Combined under the same Recording role.
fn bridge_accounts_session_frames(
    role: EncoderBridgeOutputRole,
    iso_member: Option<&IsoBatchMember>,
) -> bool {
    role != EncoderBridgeOutputRole::Stream && bridge_feeds_session_diagnostics(iso_member)
}

/// #3116 review: in an ISO take the session's encoder-bridge diagnostics are
/// Combined's. The Screen and Camera writers run under the parent session ID
/// and the Recording role, so their events would land on Combined's totals;
/// their last one (applied by the diagnostics task or replayed from the
/// shutdown report) lands after the Combined bridge has finished and before
/// the frame-accounting line at Stop reads the snapshot.
fn bridge_feeds_session_diagnostics(iso_member: Option<&IsoBatchMember>) -> bool {
    !iso_member.is_some_and(|member| member.role != source_iso_batch::COMBINED)
}

/// Plan 200 D1: a bridge lag above this, held for `ISO_SHED_LAG_HOLD`, sheds
/// the separate files so Combined gets the encoder back. The measured case:
/// three 4K30 hardware encodes ran at ~21 fps each and the bridge lag reached
/// 877 ms (plan 158).
const ISO_SHED_LAG: Duration = Duration::from_millis(250);
/// One host hiccup that the schedule absorbs is not encoder pressure.
const ISO_SHED_LAG_HOLD: Duration = Duration::from_millis(500);

/// Watches one writer's schedule lag for the shed trigger.
#[derive(Debug, Default)]
struct IsoShedLagWatch {
    /// Since when the lag is over the line, and how long it was then.
    over: Option<(Instant, Duration)>,
    /// A file went for this lag already.
    asked: bool,
}

impl IsoShedLagWatch {
    /// True once the lag stayed above `ISO_SHED_LAG` for `ISO_SHED_LAG_HOLD`,
    /// and again after each further hold. A lag that shrinks after a shed is an
    /// encoder that is catching up: that file was enough.
    fn observe(&mut self, lag: Duration, now: Instant) -> bool {
        if lag <= ISO_SHED_LAG {
            *self = Self::default();
            return false;
        }
        let (since, before) = *self.over.get_or_insert((now, lag));
        if now.saturating_duration_since(since) < ISO_SHED_LAG_HOLD {
            return false;
        }
        self.over = Some((now, lag));
        let enough = self.asked && lag <= before.mul_f64(0.9);
        self.asked |= !enough;
        !enough
    }
}

/// Plan 200 D1: a shed separate file ends at its own last latched tick,
/// through the same terminal drain as a local source removal. True when the
/// boundary is installed (the member was shed and the take has an epoch).
fn install_iso_shed_boundary(
    member: Option<&IsoBatchMember>,
    stop_at: Option<&IsoVideoStopBoundary>,
    epoch: Option<Instant>,
    fps: u32,
) -> bool {
    let (Some(member), Some(stop_at), Some(epoch)) = (member, stop_at, epoch) else {
        return false;
    };
    let Some(frames) = member.shed_frames() else {
        return false;
    };
    stop_at.request(
        source_iso_batch::source_iso_frame_boundary(epoch, fps, frames),
        None,
    );
    true
}
struct IsoBatchWriterGuard(Option<IsoBatchMember>);
impl Drop for IsoBatchWriterGuard {
    fn drop(&mut self) {
        if let Some(member) = self.0.as_ref() {
            member.retire();
        }
    }
}

// Match the existing audio Stop drain ceiling (150ms playout +100ms margin).
// This is part of the current Stop budget, never an extra teardown grace.
const ISO_TERMINAL_VIDEO_DRAIN: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
enum IsoTerminalVideoTick {
    Continue,
    Complete,
    TimedOut,
    MissingFinalFrame,
}

fn iso_terminal_video_tick(
    boundary: Instant,
    epoch: Instant,
    fps: u32,
    attempted: u64,
    submitted: u64,
    now: Instant,
) -> IsoTerminalVideoTick {
    let frames = (boundary.saturating_duration_since(epoch).as_nanos() * u128::from(fps.max(1)))
        .div_ceil(1_000_000_000);
    if u128::from(submitted) >= frames {
        IsoTerminalVideoTick::Complete
    } else if u128::from(attempted) >= frames {
        IsoTerminalVideoTick::MissingFinalFrame
    } else if now >= boundary + ISO_TERMINAL_VIDEO_DRAIN {
        IsoTerminalVideoTick::TimedOut
    } else {
        IsoTerminalVideoTick::Continue
    }
}

/// More than this missing at the end is an encoder that stopped, not one that
/// was slow at Stop.
const ISO_STOP_SHORTFALL_LIMIT: Duration = Duration::from_secs(2);

/// Ends a writer whose Stop drain did not reach the boundary, and answers the
/// failure, if it is one. A file that only ran out of time ends at its last
/// picture: one slow picture at Stop must not mark it as failed. FFmpeg's
/// `-shortest` ends its sound there too. The main recording (Combined) ends as
/// a recording without separate files does. A separate file ends like a shed
/// one: its supervisor reads the frames it kept, tells the user and records the
/// shorter length. Both still fail when no picture arrived, when more than
/// [`ISO_STOP_SHORTFALL_LIMIT`] is missing, or when the encoder reported an
/// error.
fn end_iso_video_short_of_stop(
    tick: IsoTerminalVideoTick,
    member: Option<&IsoBatchMember>,
    terminal_failure: &Arc<StdMutex<Option<String>>>,
    boundary: Instant,
    epoch: Instant,
    fps: u32,
    submitted: u64,
) -> Option<String> {
    let missing = boundary.saturating_duration_since(source_iso_batch::source_iso_frame_boundary(
        epoch, fps, submitted,
    ));
    if tick == IsoTerminalVideoTick::TimedOut
        && let Some(member) = member
        && submitted > 0
        && missing <= ISO_STOP_SHORTFALL_LIMIT
        && read_encoder_bridge_terminal_failure(terminal_failure).is_none()
    {
        if member.role != source_iso_batch::COMBINED {
            // Before the FIFO closes, so whoever sees FFmpeg leave sees this.
            member.store.end_short_at_stop(member.role, submitted);
        }
        tracing::warn!(
            role = member.role,
            missing_ms = missing.as_millis() as u64,
            drain_ms = ISO_TERMINAL_VIDEO_DRAIN.as_millis() as u64,
            "a file's encoder was still behind after Stop; the file ends at its last picture"
        );
        return None;
    }
    Some(record_encoder_bridge_terminal_failure(
        terminal_failure,
        "ISO video did not reach the committed source-clock Stop boundary within its drain deadline",
    ))
}

struct HeldIsoCompositorFrame {
    frame: FedCompositorFrame,
    #[cfg(target_os = "macos")]
    _native_lease: Option<crate::metal_compositor::MetalTargetInFlightGuard>,
}

impl HeldIsoCompositorFrame {
    fn new(frame: FedCompositorFrame) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            _native_lease: frame
                .iso_lease
                .is_none()
                .then(|| {
                    frame
                        .metal_target
                        .as_ref()
                        .map(|target| target.begin_in_flight())
                })
                .flatten(),
            frame,
        }
    }
}

/// How one encoder-bridge tick consumed a compositor frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BridgeFrameSource {
    /// A fresh compositor frame whose sequence advanced past the last fed one.
    Fresh,
    /// The same compositor frame as the previous tick — re-encoded as a CFR duplicate.
    Repeated,
    /// No usable compositor frame; synthetic filler was fed.
    SyntheticFallback,
}

impl BridgeFrameSource {
    const fn accounting_kind(self) -> crate::diagnostics::BridgeInputKind {
        match self {
            Self::Fresh => crate::diagnostics::BridgeInputKind::Fresh,
            Self::Repeated => crate::diagnostics::BridgeInputKind::Repeated,
            Self::SyntheticFallback => crate::diagnostics::BridgeInputKind::Synthetic,
        }
    }
}

/// Steady-state cap for the bridge writer's Media Foundation input-credit
/// wait: two frame intervals, but never under
/// [`MEDIA_FOUNDATION_WRITER_INPUT_CREDIT_FLOOR`]. A stalled MFT then costs a
/// skipped (counted) frame instead of freezing the CFR schedule for the
/// encoder's 3 s event timeout (tester: 119 encoded frames in 6.7 s at
/// 1080p60).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn media_foundation_writer_input_credit_timeout(target_fps: u32) -> Duration {
    Duration::from_secs_f64(2.0 / f64::from(target_fps.max(1)))
        .max(MEDIA_FOUNDATION_WRITER_INPUT_CREDIT_FLOOR)
}

/// #1074: NVIDIA's H.264 MFT withholds input credit for 67-167 ms during
/// ordinary takes (GTX 1650 SUPER, one frame in flight). Two intervals (66 ms
/// at 30 fps, 33 ms at 60) skipped a frame on every one of those stalls, and
/// each skip is a permanent hole in the take. Waiting past them costs no
/// frame: the absolute schedule feeds the ticks it fell behind on at once.
const MEDIA_FOUNDATION_WRITER_INPUT_CREDIT_FLOOR: Duration = Duration::from_millis(250);

/// #1074: how long the Media Foundation writer's final drain waits once Stop
/// was requested. A healthy NVIDIA, Intel or AMD MFT drains in tens of
/// milliseconds; a stuck NVIDIA MFT held the full 5 s `DRAIN_TIMEOUT` while
/// FFmpeg waited for the pipe's EOF, Stop's fallback TERMed FFmpeg at 3 s, and
/// the take was kept as recovery media. Must stay well under
/// `recording::STOP_TERM_DELAY` (pinned by a test there).
pub(crate) const MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

/// #1075: how long after the user's Stop the Windows Media Foundation
/// recording writer may keep encoding the ticks it still owes before the Stop
/// instant. The CPU compositor can leave the writer 0.4-0.8 s behind its
/// schedule at 1440p60, 4K30 or noisy 1080p60 (i5-8400, GTX 1650 SUPER), and a
/// writer that quit at the Stop flag ended the take that much early, taking the
/// matching audio with it. With the Stop drain it must stay under
/// `recording::STOP_TERM_DELAY` (pinned by a test there).
pub(crate) const MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET: Duration = Duration::from_secs(1);

/// What the Media Foundation recording writer does with its next tick once the
/// user pressed Stop at `stop_at` (#1075).
#[derive(Debug, PartialEq, Eq)]
enum MediaFoundationStopCatchUp {
    /// The tick is due at or before Stop: encode it.
    Continue,
    /// Every tick up to Stop is written.
    Complete,
    /// The catch-up budget ran out with `owed_ticks` still unwritten; the take
    /// ends early by that much, as it did before #1075.
    OutOfTime { owed_ticks: u64 },
}

fn media_foundation_stop_catch_up(
    tick_at: Instant,
    stop_at: Instant,
    now: Instant,
    frame_interval: Duration,
) -> MediaFoundationStopCatchUp {
    if tick_at > stop_at {
        return MediaFoundationStopCatchUp::Complete;
    }
    if now >= stop_at + MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET {
        let owed = stop_at.saturating_duration_since(tick_at);
        let owed_ticks = if frame_interval.is_zero() {
            1
        } else {
            (owed.as_nanos() / frame_interval.as_nanos()) as u64 + 1
        };
        return MediaFoundationStopCatchUp::OutOfTime { owed_ticks };
    }
    MediaFoundationStopCatchUp::Continue
}

/// The final drain's bound: short after Stop (the user is waiting and FFmpeg
/// needs the EOF), the encoder's full timeout otherwise.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn media_foundation_writer_drain_timeout(stop_requested: bool, full_timeout: Duration) -> Duration {
    if stop_requested {
        MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT.min(full_timeout)
    } else {
        full_timeout
    }
}

/// #1074: a Stop that arrives while the final drain is already waiting (an
/// encoder error ended the writer loop first, so the drain started with the
/// full bound) pulls the deadline in to the Stop bound from that moment. It
/// never moves a deadline out.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn media_foundation_drain_deadline_after_stop(deadline: Instant, stop_seen_at: Instant) -> Instant {
    deadline.min(stop_seen_at + MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT)
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
enum MediaFoundationDrainVerdict {
    Complete,
    /// After Stop: the encoder kept its last frames past the bound. The take
    /// loses them, not its ending.
    TailDropped {
        frames: usize,
    },
    Failed,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn media_foundation_drain_verdict(
    stop_requested: bool,
    complete: bool,
    abandoned_frames: usize,
) -> MediaFoundationDrainVerdict {
    if abandoned_frames == 0 && (complete || stop_requested) {
        MediaFoundationDrainVerdict::Complete
    } else if stop_requested {
        MediaFoundationDrainVerdict::TailDropped {
            frames: abandoned_frames,
        }
    } else {
        MediaFoundationDrainVerdict::Failed
    }
}

/// Classify a tick from the sequence of the frame it fed versus the last fed sequence.
/// A repeat means the compositor did not publish a new frame before the encoder's CFR
/// deadline, so the previous frame's bytes are encoded again as a duplicate.
fn classify_bridge_frame(last_fed: Option<u64>, fed: Option<u64>) -> BridgeFrameSource {
    match fed {
        None => BridgeFrameSource::SyntheticFallback,
        Some(sequence) => match last_fed {
            Some(previous) if previous == sequence => BridgeFrameSource::Repeated,
            _ => BridgeFrameSource::Fresh,
        },
    }
}

/// Lag past which the schedule stops trying to catch up frame-by-frame and
/// re-anchors with an explicit counted wall-time gap (app nap, display sleep).
/// Raw FIFO frames are demuxed with wall-clock PTS, so they can use the same
/// honest re-anchor as timestamped encoded outputs.
const ENCODER_BRIDGE_STALL_REANCHOR_THRESHOLD: Duration = Duration::from_secs(2);

/// Per-tick schedule decision (plan 026). The writer schedule is ABSOLUTE
/// (`next_frame_at += interval`); wall time is never silently dropped. The old
/// re-anchor (`next_frame_at = now + interval` whenever a tick overran) deleted
/// the overshoot from the video timeline every iteration — the encoder emitted
/// fewer than fps frames per wall second while stamping exact-CFR PTS, so video
/// ran fast and audio drifted late (~0.6-0.8s/min on macOS; ~8% timeline
/// compression on the first real Windows artifact, 2026-07-09).
#[derive(Debug, PartialEq, Eq)]
struct BridgeTickPlan {
    /// The loop is at/past its deadline: skip the fresh-frame wait and feed the
    /// latest available frame immediately (a repeat if unchanged) so the
    /// schedule converges instead of compressing.
    skip_fresh_wait: bool,
    /// Whole intervals dropped from the schedule as an explicit stall gap.
    /// Zero in every healthy tick.
    reanchor_skipped_intervals: u64,
}

fn plan_bridge_tick(lag: Duration, frame_interval: Duration) -> BridgeTickPlan {
    if frame_interval.is_zero() {
        return BridgeTickPlan {
            skip_fresh_wait: false,
            reanchor_skipped_intervals: 0,
        };
    }
    if lag >= ENCODER_BRIDGE_STALL_REANCHOR_THRESHOLD {
        let skipped = (lag.as_nanos() / frame_interval.as_nanos()) as u64;
        return BridgeTickPlan {
            skip_fresh_wait: true,
            reanchor_skipped_intervals: skipped,
        };
    }
    BridgeTickPlan {
        skip_fresh_wait: lag > Duration::ZERO,
        reanchor_skipped_intervals: 0,
    }
}

fn compositor_frame_wait_budget(
    video_output: EncoderBridgeVideoOutput,
    consecutive_repeated_frames: u64,
    frame_interval: Duration,
) -> Duration {
    if video_output.uses_encoded_h264() {
        // Wait for a fresh compositor target, but never spend the whole CFR interval.
        // VideoToolbox encoding and FIFO writes must keep a little headroom or the bridge
        // falls behind real time and starts feeding visible duplicates.
        return videotoolbox_fresh_frame_grace(frame_interval);
    }
    if consecutive_repeated_frames > 0 {
        frame_interval + frame_interval
    } else {
        frame_interval
    }
}

fn videotoolbox_fresh_frame_grace(frame_interval: Duration) -> Duration {
    frame_interval.saturating_sub(VIDEOTOOLBOX_FRESH_FRAME_HEADROOM)
}

fn record_encoder_bridge_terminal_failure(
    signal: &Arc<StdMutex<Option<String>>>,
    message: impl Into<String>,
) -> String {
    let mut failure = signal
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failure.get_or_insert_with(|| message.into()).clone()
}

fn read_encoder_bridge_terminal_failure(signal: &Arc<StdMutex<Option<String>>>) -> Option<String> {
    signal
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[derive(Debug, Default)]
struct EncoderBridgeDrainState {
    downstream_closed: bool,
}

impl EncoderBridgeDrainState {
    fn observe_error(&mut self, error: &io::Error) -> bool {
        let downstream_closed = io_error_is_downstream_closed(error);
        self.downstream_closed |= downstream_closed;
        downstream_closed
    }

    #[cfg(any(target_os = "macos", test))]
    fn pending_timeout_is_terminal(
        &self,
        pending_video_toolbox_frames: u64,
        pending_fifo_frames: u64,
    ) -> bool {
        !self.downstream_closed && (pending_video_toolbox_frames > 0 || pending_fifo_frames > 0)
    }

    fn record_main_loop_error(
        &mut self,
        terminal_failure: &Arc<StdMutex<Option<String>>>,
        role: EncoderBridgeOutputRole,
        error: &io::Error,
    ) -> String {
        if self.observe_error(error) {
            format!(
                "{} encoder output ended: downstream closed ({error})",
                encoder_bridge_output_role_label(role)
            )
        } else {
            record_encoder_bridge_terminal_failure(
                terminal_failure,
                format!(
                    "{} encoder output stopped: {error}",
                    encoder_bridge_output_role_label(role)
                ),
            )
        }
    }

    #[cfg(target_os = "macos")]
    fn record_video_toolbox_loop_error(
        &mut self,
        terminal_failure: &Arc<StdMutex<Option<String>>>,
        role: EncoderBridgeOutputRole,
        error: &io::Error,
    ) -> String {
        if self.observe_error(error) {
            format!(
                "{} VideoToolbox output ended: downstream closed ({error})",
                encoder_bridge_output_role_label(role)
            )
        } else {
            record_encoder_bridge_terminal_failure(
                terminal_failure,
                format!(
                    "{} VideoToolbox output stopped: {error}",
                    encoder_bridge_output_role_label(role)
                ),
            )
        }
    }
}

/// #1267: a CPU-fed Media Foundation writer builds its encoder while FFmpeg
/// is still starting, before it waits for the video FIFO to be opened. The
/// D3D11 ticket writer gets its encoder from the media thread instead.
#[cfg(any(test, target_os = "windows"))]
const fn media_foundation_encoder_precedes_fifo_open(
    video_output: EncoderBridgeVideoOutput,
    d3d11_ticket_input: bool,
) -> bool {
    video_output.uses_media_foundation() && !d3d11_ticket_input
}

/// How often the bridge asks the MFT for its first access unit between ticks.
#[cfg(target_os = "windows")]
const MEDIA_FOUNDATION_FIRST_OUTPUT_POLL: Duration = Duration::from_millis(2);

/// #1267: polls the MFT until `until` (the next frame tick) for the
/// session's first access unit and writes whatever it emits to the FIFO.
/// `Ok(true)` means at least one access unit reached FFmpeg. An error is the
/// same failure the next submit would have met; the caller hands it to the
/// tick's write path, which already knows how to end the writer on it.
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn poll_media_foundation_first_access_unit(
    encoder: &mut MediaFoundationH264Encoder,
    fifo: &mut crate::fifo::WriteEnd,
    ts_writer: &mut MediaFoundationTsWriter,
    stop: &AtomicBool,
    until: Instant,
    zero_copy_frames: &mut u64,
    output_frames: &mut u64,
    output_bytes: &mut u64,
    fifo_write_times_ms: &mut Vec<f64>,
) -> io::Result<bool> {
    loop {
        let frames = encoder
            .poll_output()
            .map_err(|error| io::Error::other(error.to_string()))?;
        if !frames.is_empty() {
            let written_before = *output_frames;
            write_media_foundation_frames(
                frames,
                fifo,
                ts_writer,
                stop,
                zero_copy_frames,
                output_frames,
                output_bytes,
                fifo_write_times_ms,
                |_| {},
            )?;
            return Ok(*output_frames > written_before);
        }
        let now = Instant::now();
        if now >= until || stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        thread::sleep((until - now).min(MEDIA_FOUNDATION_FIRST_OUTPUT_POLL));
    }
}

/// Folds the encoder's start-step stamps into the bridge's trace (#1267).
#[cfg(target_os = "windows")]
fn stamp_media_foundation_startup_steps(
    trace: &BridgeStartupTrace,
    encoder: &mut MediaFoundationH264Encoder,
) {
    for (step, at) in encoder.take_startup_steps() {
        let phase = match step {
            MediaFoundationStartupStep::RuntimeStarted => RecordingStartPhase::BridgeMfStartup,
            MediaFoundationStartupStep::Enumerated => RecordingStartPhase::BridgeMftEnumerate,
            MediaFoundationStartupStep::Activated => RecordingStartPhase::BridgeMftActivate,
            MediaFoundationStartupStep::InputSetup => RecordingStartPhase::BridgeInputSetup,
            MediaFoundationStartupStep::Configured => RecordingStartPhase::BridgeMftConfigure,
            MediaFoundationStartupStep::FirstInput => RecordingStartPhase::BridgeFirstInput,
            MediaFoundationStartupStep::OutputRenegotiated => {
                RecordingStartPhase::BridgeOutputRenegotiated
            }
            MediaFoundationStartupStep::FirstOutput => RecordingStartPhase::BridgeFirstOutput,
        };
        trace.stamp_at(phase, at);
    }
}

fn signal_encoder_bridge_startup(
    sender: &mut Option<oneshot::Sender<std::result::Result<(), String>>>,
    result: std::result::Result<(), String>,
) {
    if let Some(sender) = sender.take() {
        let _ = sender.send(result);
    }
}

#[derive(Debug)]
pub struct EncoderBridgeRecordingSession {
    stop: Arc<AtomicBool>,
    graceful_stop_at: Option<Arc<IsoVideoStopBoundary>>,
    /// #1075: the user's Stop instant on a Windows Media Foundation recording
    /// leg, which first writes the ticks it owes up to it. `None` elsewhere.
    stop_catch_up: Option<Arc<OnceLock<Instant>>>,
    iso_member: Option<IsoBatchMember>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    startup_ready: Option<oneshot::Receiver<std::result::Result<(), String>>>,
    preparation_deadline: Duration,
    /// How long FFmpeg may take in all to open a pipe whose writer is ready
    /// ([`Self::wait_for_slow_ffmpeg`]). `None` holds the whole start to
    /// `preparation_deadline`.
    pipe_open_deadline: Option<Duration>,
    /// The writer thread's start-step stamps (#1267), folded into the
    /// session's start timeline once the bridge is ready.
    startup_trace: Arc<BridgeStartupTrace>,
    bootstrap_reader: StdMutex<Option<crate::fifo::WriteEnd>>,
    fifo_path: PathBuf,
    writer: Option<thread::JoinHandle<()>>,
    diagnostics_task: Option<TokioJoinHandle<()>>,
    /// #3116 review: the writer's diagnostics as the session sees them (its
    /// own receiver on the writer's watch channel). After the reap the
    /// latest value is the writer's final event, whether or not the
    /// diagnostics task got to apply it.
    writer_events: Option<watch::Receiver<Option<EncoderBridgeWriterEvent>>>,
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
    #[cfg(target_os = "windows")]
    d3d11_input: Option<WindowsD3d11EncoderTicketSource>,
}

impl EncoderBridgeRecordingSession {
    pub fn stop(&self) {
        self.bootstrap_reader
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(member) = self.iso_member.as_ref() {
            member.retire();
        }
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            lifecycle.stop_signalled();
        }
    }

    /// The user's Stop. A Windows Media Foundation recording leg running behind
    /// its schedule first encodes the ticks it owes up to this instant, within
    /// [`MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET`], so the take keeps the last
    /// moments the user saw and heard (#1075). Every other leg stops at once,
    /// and Abort, Drop and teardown still use [`Self::stop`].
    pub fn stop_for_user(&self) {
        let Some(catch_up) = self.stop_catch_up.as_ref() else {
            self.stop();
            return;
        };
        self.bootstrap_reader
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        let _ = catch_up.set(Instant::now());
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            lifecycle.stop_signalled();
        }
    }

    /// Plan 200 D1: frames this separate file keeps after the separate files
    /// were shed so Combined keeps up, or `None` while it records.
    pub(crate) fn source_iso_shed_frames(&self) -> Option<u64> {
        self.iso_member
            .as_ref()
            .and_then(IsoBatchMember::shed_frames)
    }

    /// Reads [`Self::source_iso_shed_frames`] also after the bridge is reaped.
    pub(crate) fn source_iso_shed_reader(&self) -> impl Fn() -> Option<u64> + use<> {
        let member = self.iso_member.clone();
        move || member.as_ref().and_then(IsoBatchMember::shed_frames)
    }

    /// W135: once Stop has its boundary, end a separate file that is too far
    /// behind to reach it ([`shed_late_iso_member_at_stop`]).
    pub(crate) fn shed_source_iso_if_late_at_stop(&self) {
        shed_late_iso_member_at_stop(self.iso_member.as_ref(), self.graceful_stop_at.as_deref());
    }

    /// The computer had no encoder left for this file; the take starts without
    /// it (plan 279 M7).
    pub(crate) fn refused_for_encoder_limit(&self) -> bool {
        self.iso_member
            .as_ref()
            .is_some_and(|member| member.store.refused(member.role))
    }

    /// Which member fell too far behind when this file shed, and by how many
    /// ticks (W135), for the log.
    pub(crate) fn source_iso_shed_by(&self) -> Option<(usize, u64)> {
        let member = self.iso_member.as_ref()?;
        member.store.shed_by(member.role)
    }

    /// ISO local output closes on the shared content-clock boundary. Abort and
    /// Drop still use stop(), which immediately cancels this bounded drain.
    pub(crate) fn stop_at(&self, boundary: Instant) {
        if let Some(stop_at) = self.graceful_stop_at.as_ref() {
            self.bootstrap_reader
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            stop_at.request(boundary, self.iso_member.as_ref());
            if let Some(lifecycle) = self.lifecycle.as_ref() {
                lifecycle.stop_signalled();
            }
        } else {
            self.stop();
        }
    }

    /// Deterministic teardown: signal stop, then reap the writer thread within
    /// `deadline`. The report preserves terminal failures learned while the
    /// writer drains and keeps detached children visible to later admission.
    #[cfg(test)]
    fn stop_and_reap(self, deadline: Duration) -> EncoderBridgeShutdownReport {
        self.stop_and_reap_until(Instant::now() + deadline)
    }

    pub fn stop_and_reap_until(mut self, deadline_at: Instant) -> EncoderBridgeShutdownReport {
        let started_at = Instant::now();
        if self
            .graceful_stop_at
            .as_ref()
            .is_none_or(|at| at.boundary().is_none())
        {
            self.stop();
        }
        let outer_reaped = self.reap_writer_until(deadline_at);
        let mut unapplied_final_event = None;
        if let Some(task) = self.diagnostics_task.take() {
            // #3116 review: the writer's last counts (its final window and
            // the frames drained at Stop, or the totals it failed with) ride
            // its diagnostics channel. A reaped writer has dropped the
            // sender, so the task applies that last event and ends; wait for
            // it inside the same deadline instead of aborting it first, or a
            // short take reads zero encoded frames.
            if !(outer_reaped && diagnostics_task_finished_by(&task, deadline_at)) {
                task.abort();
                // The task was late or blocked: the report carries the
                // writer's final event itself, for the caller to apply. A
                // detached writer is still running, so it has none yet. A
                // Screen or Camera file's writer never speaks for the
                // session's (Combined's) totals.
                if outer_reaped && bridge_feeds_session_diagnostics(self.iso_member.as_ref()) {
                    unapplied_final_event = self
                        .writer_events
                        .as_ref()
                        .and_then(|events| events.borrow().clone())
                        .map(EncoderBridgeFinalWriterEvent);
                }
            }
        }
        let detached = !outer_reaped
            || self
                .lifecycle
                .as_ref()
                .is_some_and(EncoderBridgeWriterLifecycle::detached_ever);
        EncoderBridgeShutdownReport {
            writer_id: self
                .lifecycle
                .as_ref()
                .map(|lifecycle| lifecycle.writer_id.clone()),
            session_id: self
                .lifecycle
                .as_ref()
                .map(|lifecycle| lifecycle.session_id.clone()),
            role: self.lifecycle.as_ref().map(|lifecycle| lifecycle.role),
            reaped: outer_reaped && !detached,
            detached,
            terminal_failure: self.terminal_failure(),
            teardown_duration_ms: started_at.elapsed().as_millis() as u64,
            lifecycle: encoder_bridge_lifecycle_snapshot(),
            unapplied_final_event,
        }
    }

    fn reap_writer_until(&mut self, deadline_at: Instant) -> bool {
        let Some(writer) = self.writer.take() else {
            return true;
        };
        while !writer.is_finished() {
            let now = Instant::now();
            if now >= deadline_at {
                // Dropping the JoinHandle detaches the thread. The lifecycle
                // registry retains ownership until the actual outer/FIFO
                // guards leave, so the next recording still fails admission.
                self.stop();
                drop(writer);
                if let Some(lifecycle) = self.lifecycle.as_ref() {
                    lifecycle.mark_detached();
                }
                return false;
            }
            thread::sleep((deadline_at - now).min(Duration::from_millis(25)));
        }
        let _ = writer.join();
        true
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn stop_and_join_writer(&mut self) {
        self.stop();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }

    /// Returns the first terminal media-path failure reported by the bridge.
    ///
    /// FFmpeg can exit successfully after the bridge closes its FIFO at a
    /// complete raw-video frame boundary. Recording finalization must inspect
    /// this signal so that a shortened file is not published as successful.
    #[cfg(test)]
    pub(crate) fn test_terminal_failure(&self, message: &str) {
        record_encoder_bridge_terminal_failure(&self.terminal_failure, message);
    }

    pub fn terminal_failure(&self) -> Option<String> {
        read_encoder_bridge_terminal_failure(&self.terminal_failure)
    }

    pub fn startup_trace(&self) -> &Arc<BridgeStartupTrace> {
        &self.startup_trace
    }

    pub async fn wait_until_ready(&mut self) -> Result<()> {
        let Some(mut startup_ready) = self.startup_ready.take() else {
            return Ok(());
        };
        let started = tokio::time::Instant::now();
        let mut opened_after = None;
        loop {
            let waited = started.elapsed();
            if opened_after.is_none() && self.startup_trace.has(RecordingStartPhase::BridgeFifoOpen)
            {
                opened_after = Some(waited);
            }
            let limit = self.startup_limit(opened_after);
            if waited >= limit {
                return Err(self.startup_timed_out(waited, opened_after));
            }
            let step = (limit - waited).min(STARTUP_WAIT_STEP);
            match tokio::time::timeout(step, &mut startup_ready).await {
                Ok(Ok(Ok(()))) => return Ok(()),
                Ok(Ok(Err(message))) => bail!(message),
                Ok(Err(_)) => bail!("Encoder bridge stopped before its first frame was ready"),
                Err(_) => {}
            }
        }
    }

    /// W259: on a busy computer Windows can need more than
    /// [`PREPARATION_DEADLINE`] to load FFmpeg. With this the start waits for
    /// an FFmpeg that still runs, and its first frame gets its full time from
    /// the moment the pipe opened. An encoder that never reaches the pipe
    /// ends the start as before.
    pub fn wait_for_slow_ffmpeg(&mut self) {
        self.pipe_open_deadline = Some(SLOW_FFMPEG_PIPE_DEADLINE);
    }

    /// How long the start may take in all, as far as it has come.
    fn startup_limit(&self, opened_after: Option<Duration>) -> Duration {
        match (self.pipe_open_deadline, opened_after) {
            (Some(_), Some(opened_after)) => opened_after + self.preparation_deadline,
            (Some(pipe), None) if self.startup_trace.at_pipe() => {
                pipe.max(self.preparation_deadline)
            }
            _ => self.preparation_deadline,
        }
    }

    /// The person reads [`RECORDER_SLOW_TO_START`]; the session log names the
    /// step too.
    fn startup_timed_out(&self, waited: Duration, opened_after: Option<Duration>) -> anyhow::Error {
        let waited_ms = waited.as_millis();
        let step = match opened_after {
            Some(opened_after) => format!(
                "no first frame after {waited_ms} ms, FFmpeg had opened the video pipe after {} ms",
                opened_after.as_millis()
            ),
            None if self.startup_trace.at_pipe() => {
                format!("FFmpeg had not opened the video pipe after {waited_ms} ms")
            }
            None => format!("the encoder was not ready after {waited_ms} ms"),
        };
        anyhow!(step).context(RECORDER_SLOW_TO_START)
    }

    #[cfg(test)]
    pub(crate) fn blocked_for_lifecycle_test(
        session_id: &str,
        role: EncoderBridgeOutputRole,
    ) -> (Self, Arc<AtomicBool>, std_mpsc::Sender<()>) {
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(session_id, role);
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std_mpsc::sync_channel(1);
        let (release_tx, release_rx) = std_mpsc::channel();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            ready_tx.send(()).expect("publish blocked writer readiness");
            release_rx.recv().expect("release blocked writer");
        });
        ready_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("blocked lifecycle test writer became live");
        (
            Self {
                stop: stop.clone(),
                graceful_stop_at: None,
                stop_catch_up: None,
                iso_member: None,
                terminal_failure: Arc::new(StdMutex::new(None)),
                startup_ready: None,
                preparation_deadline: PREPARATION_DEADLINE,
                pipe_open_deadline: None,
                startup_trace: Arc::default(),
                bootstrap_reader: StdMutex::new(None),
                fifo_path: PathBuf::from("/nonexistent-test-fifo"),
                writer: Some(writer),
                diagnostics_task: None,
                writer_events: None,
                lifecycle: Some(lifecycle),
                #[cfg(target_os = "windows")]
                d3d11_input: None,
            },
            stop,
            release_tx,
        )
    }

    #[cfg(target_os = "windows")]
    #[allow(dead_code)]
    pub(crate) fn latest_d3d11_input_ticket(
        &self,
    ) -> Option<crate::windows_d3d11_device::WindowsD3d11TextureLeaseTicket> {
        self.d3d11_input
            .as_ref()?
            .latest_ticket()
            .map(|(_, _, ticket)| ticket)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn replace_d3d11_input_generation(
        &self,
        expected_generation: u64,
        replacement: &WindowsD3d11EncoderTicketSource,
    ) -> Result<bool, String> {
        self.d3d11_input
            .as_ref()
            .ok_or_else(|| "encoder bridge has no unified D3D11 ticket source".to_string())?
            .replace_generation(expected_generation, replacement)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn can_replace_d3d11_input_generation(
        &self,
        expected_generation: u64,
        replacement: &WindowsD3d11EncoderTicketSource,
    ) -> Result<bool, String> {
        self.d3d11_input
            .as_ref()
            .ok_or_else(|| "encoder bridge has no unified D3D11 ticket source".to_string())?
            .can_replace_generation(expected_generation, replacement)
    }
}

/// Waits, on the reaping (blocking) thread, until the diagnostics task has
/// applied what its writer sent and ended, or `deadline_at` passes.
fn diagnostics_task_finished_by(task: &TokioJoinHandle<()>, deadline_at: Instant) -> bool {
    loop {
        if task.is_finished() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline_at {
            return false;
        }
        thread::sleep((deadline_at - now).min(Duration::from_millis(2)));
    }
}

impl Drop for EncoderBridgeRecordingSession {
    fn drop(&mut self) {
        // Explicit recording exits use `begin_encoder_bridge_shutdown`, but a
        // partially constructed or panicking owner can still reach Drop. Keep
        // that last-resort cleanup bounded so Drop can never restore the old
        // unbounded process-shutdown/startup-failure hang.
        const DROP_JOIN_GRACE: Duration = Duration::from_millis(250);
        self.stop();
        self.reap_writer_until(Instant::now() + DROP_JOIN_GRACE);
        if let Some(task) = self.diagnostics_task.take() {
            task.abort();
        }
        let _ = crate::fifo::cleanup(&self.fifo_path);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderBridgeShutdownReport {
    pub writer_id: Option<String>,
    pub session_id: Option<String>,
    pub role: Option<EncoderBridgeOutputRole>,
    pub reaped: bool,
    pub detached: bool,
    pub terminal_failure: Option<String>,
    pub teardown_duration_ms: u64,
    pub lifecycle: EncoderBridgeLifecycleSnapshot,
    /// #3116 review: the reaped writer's final diagnostics, when the
    /// diagnostics task did not apply them inside the deadline. Carried
    /// here, independent of that task; [`apply_unapplied_final_writer_events`]
    /// applies them.
    pub(crate) unapplied_final_event: Option<EncoderBridgeFinalWriterEvent>,
}

/// A reaped writer's last diagnostics event, carried by the shutdown report.
#[derive(Debug, Clone)]
pub(crate) struct EncoderBridgeFinalWriterEvent(EncoderBridgeWriterEvent);

/// The runtime stats hold floats (no `Eq`); two carried events are the same
/// event when every field reads the same, which `Debug` spells out in full.
impl PartialEq for EncoderBridgeFinalWriterEvent {
    fn eq(&self, other: &Self) -> bool {
        format!("{:?}", self.0) == format!("{:?}", other.0)
    }
}

impl Eq for EncoderBridgeFinalWriterEvent {}

/// #3116 review: applies the final writer events a teardown carried because
/// the diagnostics task was late or blocked, so the take's last counts
/// (encoded frames and bytes, the drain at Stop) still land. The totals are
/// assigned, not added, so an event the task half-applied lands once.
pub(crate) async fn apply_unapplied_final_writer_events(
    state: &AppState,
    reports: &mut [EncoderBridgeShutdownReport],
) {
    for report in reports {
        if let Some(EncoderBridgeFinalWriterEvent(event)) = report.unapplied_final_event.take() {
            emit_encoder_bridge_diagnostics(
                state,
                &event.session_id,
                event.target_fps,
                event.stats,
                event.diagnostics_context,
                event.error,
            )
            .await;
        }
    }
}

/// A signal-all/reap-all teardown begun against one absolute deadline.
/// Lifecycle transitions are buffered without I/O while the deadline is live;
/// callers persist the returned drain only after `finish` completes.
pub struct EncoderBridgeShutdownBatch {
    started_at: Instant,
    reap_task: Option<TokioJoinHandle<Vec<EncoderBridgeShutdownReport>>>,
    persistence_gate: EncoderBridgeLifecyclePersistenceGate,
}

#[derive(Debug, Default)]
pub struct EncoderBridgeShutdownBatchReport {
    pub reports: Vec<EncoderBridgeShutdownReport>,
    pub lifecycle: EncoderBridgeLifecycleSnapshot,
    pub teardown_duration_ms: u64,
    pub task_error: Option<String>,
}

pub struct EncoderBridgeLifecyclePersistenceGate {
    gates: Vec<Arc<EncoderBridgeLifecyclePersistenceGateState>>,
    released: bool,
}

impl EncoderBridgeLifecyclePersistenceGate {
    fn release(&mut self) {
        if self.released {
            return;
        }
        for gate in &self.gates {
            gate.open();
        }
        self.released = true;
    }
}

impl Drop for EncoderBridgeLifecyclePersistenceGate {
    fn drop(&mut self) {
        self.release();
    }
}

pub fn gate_encoder_bridge_lifecycle_persistence<'a>(
    sessions: impl IntoIterator<Item = &'a EncoderBridgeRecordingSession>,
) -> EncoderBridgeLifecyclePersistenceGate {
    let gates = sessions
        .into_iter()
        .filter_map(|session| session.lifecycle.as_ref())
        .map(|lifecycle| lifecycle.persistence_gate())
        .collect::<Vec<_>>();
    for gate in &gates {
        gate.close();
    }
    EncoderBridgeLifecyclePersistenceGate {
        gates,
        released: false,
    }
}

pub fn begin_encoder_bridge_shutdown(
    sessions: Vec<EncoderBridgeRecordingSession>,
    deadline: Duration,
) -> Option<EncoderBridgeShutdownBatch> {
    if sessions.is_empty() {
        return None;
    }
    let started_at = Instant::now();
    let deadline_at = started_at + deadline;
    let persistence_gate = gate_encoder_bridge_lifecycle_persistence(&sessions);
    // Signal every leg before spawning the blocking reap and before callers
    // drop any other ActiveRecording-owned resource.
    for session in &sessions {
        session.stop();
    }
    let reap_task = tokio::task::spawn_blocking(move || {
        sessions
            .into_iter()
            .map(|session| session.stop_and_reap_until(deadline_at))
            .collect()
    });
    Some(EncoderBridgeShutdownBatch {
        started_at,
        reap_task: Some(reap_task),
        persistence_gate,
    })
}

impl EncoderBridgeShutdownBatch {
    pub async fn finish(mut self) -> EncoderBridgeShutdownBatchReport {
        let (reports, task_error) = match self
            .reap_task
            .take()
            .expect("encoder bridge reap task exists")
            .await
        {
            Ok(reports) => (reports, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        // Release only after the blocking reap resolves. The autonomous worker
        // may now persist all queued transitions; late detached exits use the
        // same already-open gate and persist without another recording.
        self.persistence_gate.release();
        EncoderBridgeShutdownBatchReport {
            reports,
            lifecycle: encoder_bridge_lifecycle_snapshot(),
            teardown_duration_ms: self.started_at.elapsed().as_millis() as u64,
            task_error,
        }
    }
}

#[cfg(any(test, debug_assertions))]
pub async fn run_synthetic_encoder_bridge(
    state: AppState,
    params: EncoderBridgeSyntheticParams,
) -> Result<EncoderBridgeSyntheticResult> {
    let settings = EncoderBridgeSettings::from_params(params)?;
    if let Some(parent) = settings.output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("Could not create {}", parent.display()))?;
    }

    let session_id = format!("encoder-bridge-{}", Uuid::new_v4());
    let _capture_permit = state.ffmpeg_work.begin_capture_when_available().await;
    emit_encoder_bridge_diagnostics(
        &state,
        &session_id,
        settings.fps,
        EncoderBridgeRuntimeStats {
            queue_depth: 0,
            input_fps: None,
            dropped_frames: 0,
            encoder_speed: None,
            ..Default::default()
        },
        EncoderBridgeDiagnosticsContext::default(),
        None,
    )
    .await;

    let progress = Arc::new(Mutex::new(EncoderBridgeProgress::default()));
    let mut command = Command::new(&settings.ffmpeg_path);
    command
        .args(encoder_bridge_ffmpeg_args(&settings))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = spawn_owned_tokio(&mut command)
        .with_context(|| format!("Could not start {}", settings.ffmpeg_path))?;

    let mut stdin = child
        .stdin
        .take()
        .context("FFmpeg encoder bridge stdin was unavailable")?;
    let stderr = child
        .stderr
        .take()
        .context("FFmpeg encoder bridge stderr was unavailable")?;
    let progress_task = tokio::spawn(read_encoder_progress(stderr, progress.clone()));

    let write_started_at = Instant::now();
    let mut window_started_at = Instant::now();
    let mut frames_in_window = 0_u64;
    let mut frames_written = 0_u64;
    let dropped_frames = 0_u64;
    let mut queue_depth = 0_u64;
    let mut max_queue_depth = 0_u64;
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));
    let frame_count = frame_count(settings.duration_ms, settings.fps);
    let source = SyntheticMovingSource;
    let mut bytes = vec![0; raw_rgba_len(settings.width, settings.height)?];
    let mut ticker = tokio::time::interval(frame_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    for sequence in 1..=frame_count {
        ticker.tick().await;
        let frame = source.render(sequence, settings.width, settings.height);
        render_synthetic_rgba_frame(&frame, &mut bytes);

        queue_depth = 1;
        max_queue_depth = max_queue_depth.max(queue_depth);
        stdin
            .write_all(&bytes)
            .await
            .context("Could not write compositor frame into FFmpeg")?;
        queue_depth = 0;
        frames_written = frames_written.saturating_add(1);
        frames_in_window = frames_in_window.saturating_add(1);

        if window_started_at.elapsed() >= ENCODER_BRIDGE_DIAGNOSTIC_WINDOW {
            let input_fps = Some(
                frames_in_window as f64 / window_started_at.elapsed().as_secs_f64().max(0.001),
            );
            let encoder_progress = progress.lock().await.clone();
            emit_encoder_bridge_diagnostics(
                &state,
                &session_id,
                settings.fps,
                EncoderBridgeRuntimeStats {
                    queue_depth,
                    input_fps,
                    dropped_frames: dropped_frames.saturating_add(encoder_progress.dropped_frames),
                    encoder_speed: encoder_progress.encoder_speed,
                    raw_video_copied_frames: frames_written,
                    ..Default::default()
                },
                EncoderBridgeDiagnosticsContext::default(),
                encoder_progress.last_error,
            )
            .await;
            window_started_at = Instant::now();
            frames_in_window = 0;
        }
    }

    stdin
        .shutdown()
        .await
        .context("Could not close FFmpeg encoder bridge stdin")?;
    drop(stdin);

    let status = child
        .wait()
        .await
        .context("Could not wait for encoder bridge FFmpeg")?;
    let final_progress = progress_task
        .await
        .context("Could not join encoder progress reader")?;
    if !status.success() {
        let error = final_progress
            .last_error
            .unwrap_or_else(|| format!("FFmpeg exited with {status}"));
        emit_encoder_bridge_diagnostics(
            &state,
            &session_id,
            settings.fps,
            EncoderBridgeRuntimeStats {
                queue_depth,
                input_fps: measured_input_fps(frames_written, write_started_at),
                dropped_frames: dropped_frames.saturating_add(final_progress.dropped_frames),
                encoder_speed: final_progress.encoder_speed,
                raw_video_copied_frames: frames_written,
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext::default(),
            Some(error.clone()),
        )
        .await;
        bail!("{error}");
    }

    let input_fps = measured_input_fps(frames_written, write_started_at);
    let dropped_frames = dropped_frames.saturating_add(final_progress.dropped_frames);
    emit_encoder_bridge_diagnostics(
        &state,
        &session_id,
        settings.fps,
        EncoderBridgeRuntimeStats {
            queue_depth,
            input_fps,
            dropped_frames,
            encoder_speed: final_progress.encoder_speed,
            raw_video_copied_frames: frames_written,
            ..Default::default()
        },
        EncoderBridgeDiagnosticsContext::default(),
        final_progress.last_error,
    )
    .await;

    let file_bytes = tokio::fs::metadata(&settings.output_path)
        .await
        .with_context(|| format!("Could not inspect {}", settings.output_path.display()))?
        .len();

    Ok(EncoderBridgeSyntheticResult {
        output_path: settings.output_path.display().to_string(),
        width: settings.width,
        height: settings.height,
        fps: settings.fps,
        duration_ms: settings.duration_ms,
        frames_written,
        queue_depth_max: max_queue_depth,
        input_fps,
        dropped_frames,
        encoder_speed: final_progress.encoder_speed,
        file_bytes,
    })
}

/// ISO-enabled encoders rendezvous after preparation, before consuming their
/// first retained compositor frame. FIFO bootstrap readers break FFmpeg's
/// audio-first probing dependency without starting an audio epoch early.
pub struct RecordingStartBarrier {
    participants: usize,
    origin_store: Option<CompositorFrameStore>,
    fps: u32,
    audio_advance_ms: u32,
    stop_at: Arc<OnceLock<Instant>>,
    iso_stores: Option<CompositorSourceIsoFrameStores>,
    state: StdMutex<RecordingStartBarrierState>,
    changed: std::sync::Condvar,
}

#[derive(Default)]
struct RecordingStartBarrierState {
    stores: Vec<Option<CompositorFrameStore>>,
    frames: Vec<Option<FedCompositorFrame>>,
    released_at: Option<Instant>,
    /// Further cameras' files the computer has no encoder for.
    withdrawn: usize,
    /// Why a leg could not start. The take has no start then, so the others
    /// stop waiting and say the same.
    failed: Option<String>,
    /// The take's epoch, set when the last leg is ready.
    epoch: Option<Arc<SessionEpoch>>,
}

impl RecordingStartBarrierState {
    fn ensure_none_failed(&self) -> Result<()> {
        match &self.failed {
            Some(error) => bail!("{error}"),
            None => Ok(()),
        }
    }
}

/// Preparing the take's encoders, and what each further camera's adds: they
/// open one after the other.
const PREPARATION_DEADLINE: Duration = Duration::from_secs(4);
const FURTHER_ENCODER_DEADLINE: Duration = Duration::from_millis(1500);

/// How long a slow FFmpeg may take to open the pipe (W259). The slowest that
/// went on to record took 5.3 s. The first frame then has
/// [`PREPARATION_DEADLINE`], and both fit in the 20 s Windows gives FFmpeg
/// from its launch to its first output.
const SLOW_FFMPEG_PIPE_DEADLINE: Duration = Duration::from_secs(12);
/// How often a waiting start looks whether the pipe has opened.
const STARTUP_WAIT_STEP: Duration = Duration::from_millis(100);

/// What a start that ran out of time says in both apps.
pub const RECORDER_SLOW_TO_START: &str = "The recorder took too long to start. This computer may be busy. Close other apps, then try again.";

/// The computer runs no more video encoders at once: `MF_E_UNSUPPORTED_D3D_TYPE`,
/// which NVIDIA's encoder answers past its session limit, and VideoToolbox's
/// `kVTVideoEncoderNotAvailableNowErr`.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn is_encoder_session_limit(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_uppercase();
    text.contains("0XC00D6D76") || text.contains("-12915")
}

impl RecordingStartBarrier {
    pub fn new(
        participants: usize,
        origin_store: Option<CompositorFrameStore>,
        fps: u32,
        track_shift_ms: i32,
        iso_stores: Option<CompositorSourceIsoFrameStores>,
    ) -> Arc<Self> {
        if let Some(iso) = iso_stores.as_ref() {
            iso.batches.set_fps(fps);
        }
        Arc::new(Self {
            participants,
            origin_store,
            fps,
            audio_advance_ms: track_shift_ms.saturating_neg().clamp(0, 1000) as u32,
            stop_at: Arc::new(OnceLock::new()),
            iso_stores,
            state: StdMutex::new(Default::default()),
            changed: std::sync::Condvar::new(),
        })
    }

    fn member_for(&self, store: Option<&CompositorFrameStore>) -> Option<IsoBatchMember> {
        let store = store?;
        let iso = self.iso_stores.as_ref()?;
        let role = if self
            .origin_store
            .as_ref()
            .is_some_and(|origin| Arc::ptr_eq(origin, store))
        {
            source_iso_batch::COMBINED
        } else if Arc::ptr_eq(store, &iso.screen) {
            source_iso_batch::SCREEN
        } else {
            // Dedicated stream encoder is not a local ISO member.
            let place = iso
                .cameras
                .iter()
                .position(|camera| Arc::ptr_eq(store, &camera.store))?;
            source_iso_batch::CAMERA + place
        };
        Some(IsoBatchMember {
            store: iso.batches.clone(),
            role,
        })
    }

    pub(crate) fn stop_boundary(&self) -> Arc<OnceLock<Instant>> {
        self.stop_at.clone()
    }

    fn further_cameras(&self) -> usize {
        let cameras = self.iso_stores.as_ref().map_or(0, |iso| iso.cameras.len());
        cameras.saturating_sub(1)
    }

    fn preparation_deadline(&self) -> Duration {
        PREPARATION_DEADLINE + FURTHER_ENCODER_DEADLINE * self.further_cameras() as u32
    }

    /// Opens a leg's encoder (plan 279 M7). Where the computer limits how many
    /// run at once, a further camera's file is the one to go without: it opens
    /// after every other leg and the cameras before it. Refused for the limit,
    /// it leaves the take, which starts without it. Any other failure, or any
    /// other leg's, fails the start.
    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    fn open_encoder<T>(
        &self,
        member: Option<&IsoBatchMember>,
        stop: &AtomicBool,
        open: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let further = member
            .and_then(|member| member.role.checked_sub(source_iso_batch::CAMERA + 1))
            .zip(member);
        let Some((place, member)) = further else {
            return open().inspect_err(|error| self.fail(error));
        };
        let first = self.participants - self.further_cameras() + place;
        let deadline = Instant::now() + self.preparation_deadline();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            while state.stores.len() + state.withdrawn < first {
                state.ensure_none_failed()?;
                anyhow::ensure!(
                    !stop.load(Ordering::Acquire),
                    "Recording start barrier was cancelled"
                );
                anyhow::ensure!(
                    Instant::now() < deadline,
                    "Recording encoder preparation barrier timed out"
                );
                (state, _) = self
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap_or_else(|p| p.into_inner());
            }
        }
        open().inspect_err(|error| {
            if is_encoder_session_limit(error) {
                member.store.refuse(member.role);
                let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                state.withdrawn += 1;
                self.changed.notify_all();
                if let Err(error) = self.release_when_complete(&mut state) {
                    tracing::warn!(%error, "the take's other encoders could not start");
                    state.failed.get_or_insert(format!("{error:#}"));
                }
            } else {
                self.fail(error);
            }
        })
    }

    /// A leg can't start: the others must not wait for it.
    #[cfg(any(target_os = "macos", target_os = "windows", test))]
    fn fail(&self, error: &anyhow::Error) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.failed.get_or_insert(format!("{error:#}"));
        self.changed.notify_all();
    }

    /// Hands every leg its first frame once all of them are ready.
    fn release_when_complete(&self, state: &mut RecordingStartBarrierState) -> Result<()> {
        if state.stores.len() + state.withdrawn != self.participants {
            return Ok(());
        }
        state.frames = state
            .stores
            .iter()
            .map(|store| {
                if let Some(member) = self.member_for(store.as_ref()) {
                    member
                        .store
                        .select(0, member.role, |_| true)
                        .ok()
                        .flatten()
                        .map(fed_iso_frame)
                } else {
                    latest_compositor_frame(store.as_ref())
                }
            })
            .collect();
        tracing::debug!(
            frames = ?state.frames.iter().map(Option::is_some).collect::<Vec<_>>(),
            "ISO start barrier full"
        );
        anyhow::ensure!(
            state.frames.iter().all(Option::is_some),
            "A separate recording encoder has no initial compositor frame"
        );
        let released_at = Instant::now();
        // Retained content comes from the most recent compositor tick.
        // Every leg uses this same audio origin, even a delayed muxer.
        let primary = self
            .origin_store
            .as_ref()
            .and_then(|origin| {
                state.stores.iter().position(|store| {
                    store
                        .as_ref()
                        .is_some_and(|store| Arc::ptr_eq(store, origin))
                })
            })
            .and_then(|index| state.frames[index].as_ref());
        let origin = primary.map_or(released_at, |frame| {
            recording_epoch(
                frame.captured_at,
                frame
                    .frame
                    .metadata
                    .presentation_at()
                    .unwrap_or(released_at),
                Duration::from_secs_f64(1.0 / f64::from(self.fps.max(1))),
            )
        });
        if let Some(epoch) = state.epoch.as_ref() {
            let _ = epoch.set(origin);
        }
        state.released_at = Some(released_at);
        self.changed.notify_all();
        Ok(())
    }

    fn prepared(
        &self,
        store: Option<CompositorFrameStore>,
        epoch: &Arc<SessionEpoch>,
        stop: &AtomicBool,
    ) -> Result<(Instant, Option<FedCompositorFrame>)> {
        let deadline = Instant::now() + self.preparation_deadline();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let index = state.stores.len();
        tracing::debug!(
            index,
            participants = self.participants,
            member = ?self.member_for(store.as_ref()).map(|member| member.role),
            "ISO start barrier arrival"
        );
        state.stores.push(store);
        state.epoch.get_or_insert_with(|| epoch.clone());
        self.changed.notify_all();
        if let Err(error) = self.release_when_complete(&mut state) {
            state.failed.get_or_insert(format!("{error:#}"));
            self.changed.notify_all();
            return Err(error);
        }
        loop {
            if let Some(at) = state.released_at {
                return Ok((at, state.frames[index].take()));
            }
            state.ensure_none_failed()?;
            anyhow::ensure!(
                !stop.load(Ordering::Acquire),
                "Recording start barrier was cancelled"
            );
            anyhow::ensure!(
                Instant::now() < deadline,
                "Recording encoder preparation barrier timed out"
            );
            (state, _) = self
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(|p| p.into_inner());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn start_synthetic_recording_bridge(
    state: AppState,
    session_id: String,
    target_fps: u32,
    width: u32,
    height: u32,
    fifo_path: PathBuf,
    frame_store: Option<CompositorFrameStore>,
    direct_d3d11_source: Option<PreviewScreenD3D11FrameSource>,
    #[cfg(target_os = "windows")] direct_d3d11_camera_overlay: Option<DirectD3D11CameraOverlay>,
    #[cfg(target_os = "windows")] d3d11_input: Option<WindowsD3d11EncoderTicketSource>,
    video_output: EncoderBridgeVideoOutput,
    bitrate_kbps: Option<u32>,
    // The Media Foundation input topology the hardware probe validated for
    // this leg (plan 065, B2). Ignored by non-MF outputs.
    mf_input_topology: crate::windows_d3d11_encoder_contract::MediaFoundationInputTopology,
    // True when a live leg consumes this output (streaming posture: speed over
    // quality, 1-frame delay cap). Record-only outputs pass false and the
    // VideoToolbox session spends its headroom on quality instead.
    low_latency: bool,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    // Set once at the bridge's first delivered frame: the shared session epoch the
    // audio FIFO writer aligns to (Studio Shell And Live Control Plan, slice A2).
    video_epoch: Arc<SessionEpoch>,
    start_barrier: Option<Arc<RecordingStartBarrier>>,
    // Plan 218 S3b: how long FFmpeg deliberately holds each stream frame to
    // interleave it with the later audio (`stream_queue_allowance_ms` in
    // recording.rs). Applied only when this writer runs the stream policy.
    stream_queue_allowance_ms: u32,
    mf_standby: MediaFoundationStandbyUse,
) -> Result<EncoderBridgeRecordingSession> {
    let byte_len = raw_yuv420p_len(width, height)?;
    #[cfg(unix)]
    let bootstrap_reader = if start_barrier.is_some() {
        Some(crate::fifo::open_write_end(&fifo_path, true)?)
    } else {
        None
    };
    #[cfg(not(unix))]
    let bootstrap_reader: Option<crate::fifo::WriteEnd> = None;
    let lifecycle = EncoderBridgeWriterLifecycle::register(
        state.clone(),
        session_id.clone(),
        effective_encoder_bridge_output_role(diagnostics_context),
    );
    let stop = Arc::new(AtomicBool::new(false));
    // #1631: Media Foundation legs share the ISO stop boundary too, so every
    // file of a take ends on the Combined file's last frame.
    let graceful_stop_at = (start_barrier.is_some()
        && video_output.uses_encoded_h264()
        && effective_encoder_bridge_output_role(diagnostics_context)
            != EncoderBridgeOutputRole::Stream)
        .then(|| {
            Arc::new(IsoVideoStopBoundary {
                local: StdMutex::new(None),
                global: start_barrier.as_ref().unwrap().stop_boundary(),
            })
        });
    let writer_graceful_stop_at = graceful_stop_at.clone();
    let stop_catch_up = (cfg!(target_os = "windows")
        && video_output.uses_media_foundation()
        && graceful_stop_at.is_none()
        && effective_encoder_bridge_output_role(diagnostics_context)
            == EncoderBridgeOutputRole::Recording)
        .then(|| Arc::new(OnceLock::new()));
    let writer_stop_catch_up = stop_catch_up.clone();
    let iso_member = start_barrier
        .as_ref()
        .and_then(|barrier| barrier.member_for(frame_store.as_ref()));
    let writer_iso_member = iso_member.clone();
    let preparation_deadline = start_barrier
        .as_ref()
        .map_or(PREPARATION_DEADLINE, |barrier| {
            barrier.preparation_deadline()
        });
    let terminal_failure = Arc::new(StdMutex::new(None));
    let (startup_ready_tx, startup_ready_rx) = oneshot::channel();
    let startup_trace = Arc::new(BridgeStartupTrace::default());
    let writer_startup_trace = startup_trace.clone();
    let writer_stop = stop.clone();
    let writer_terminal_failure = terminal_failure.clone();
    let writer_fifo_path = fifo_path.clone();
    #[cfg(target_os = "windows")]
    let writer_d3d11_input = d3d11_input.clone();
    let (diagnostics_tx, mut diagnostics_rx) =
        watch::channel::<Option<EncoderBridgeWriterEvent>>(None);
    let writer_events = diagnostics_rx.clone();
    let diagnostics_state = state.clone();
    let feeds_session_diagnostics = bridge_feeds_session_diagnostics(iso_member.as_ref());
    let diagnostics_task = tokio::spawn(async move {
        while diagnostics_rx.changed().await.is_ok() {
            let Some(event) = diagnostics_rx.borrow_and_update().clone() else {
                continue;
            };
            if !feeds_session_diagnostics {
                continue;
            }
            emit_encoder_bridge_diagnostics(
                &diagnostics_state,
                &event.session_id,
                event.target_fps,
                event.stats,
                event.diagnostics_context,
                event.error,
            )
            .await;
        }
    });
    let writer_lifecycle = lifecycle.clone();
    let writer = thread::Builder::new()
        .name("videorc-recording-encoder-bridge".to_string())
        .spawn(move || {
            crate::host_pressure::promote_current_thread_for_live_media();
            let params = SyntheticRecordingWriterParams {
                session_id,
                target_fps: target_fps.max(1),
                width: width.max(1),
                height: height.max(1),
                byte_len,
                fifo_path: writer_fifo_path,
                frame_store,
                direct_d3d11_source,
                #[cfg(target_os = "windows")]
                direct_d3d11_camera_overlay,
                #[cfg(target_os = "windows")]
                d3d11_input: writer_d3d11_input,
                video_output,
                bitrate_kbps,
                mf_input_topology,
                low_latency,
                diagnostics_context,
                stop: writer_stop,
                graceful_stop_at: writer_graceful_stop_at,
                stop_catch_up: writer_stop_catch_up,
                iso_member: writer_iso_member,
                terminal_failure: writer_terminal_failure,
                startup_ready_tx: Some(startup_ready_tx),
                startup_trace: writer_startup_trace,
                diagnostics_tx,
                video_epoch,
                start_barrier,
                stream_queue_allowance_ms,
                mf_standby,
                lifecycle: writer_lifecycle,
            };
            write_synthetic_recording_frames(params);
        });
    let writer = match writer {
        Ok(writer) => writer,
        Err(error) => {
            lifecycle.cancel_failed_start();
            return Err(error).context("Could not start recording encoder bridge writer thread");
        }
    };

    Ok(EncoderBridgeRecordingSession {
        stop,
        graceful_stop_at,
        stop_catch_up,
        iso_member,
        terminal_failure,
        bootstrap_reader: StdMutex::new(bootstrap_reader),
        startup_ready: Some(startup_ready_rx),
        preparation_deadline,
        pipe_open_deadline: None,
        startup_trace,
        fifo_path,
        writer: Some(writer),
        diagnostics_task: Some(diagnostics_task),
        writer_events: Some(writer_events),
        lifecycle: Some(lifecycle),
        #[cfg(target_os = "windows")]
        d3d11_input,
    })
}

#[cfg(any(test, debug_assertions))]
impl EncoderBridgeSettings {
    fn from_params(params: EncoderBridgeSyntheticParams) -> Result<Self> {
        let ffmpeg_path = resolve_ffmpeg_path(params.ffmpeg_path);
        let output_path = params
            .output_path
            .map(|path| PathBuf::from(path.trim()))
            .filter(|path| !path.as_os_str().is_empty())
            .context("outputPath is required")?;
        let width = params.width.unwrap_or(640);
        let height = params.height.unwrap_or(360);
        let fps = params.fps.unwrap_or(30);
        let duration_ms = params.duration_ms.unwrap_or(2_000);
        let bitrate_kbps = params.bitrate_kbps.unwrap_or(2_000);

        if !(16..=3840).contains(&width) || !(16..=2160).contains(&height) {
            bail!("Encoder bridge resolution must be between 16x16 and 3840x2160");
        }
        if !(1..=120).contains(&fps) {
            bail!("Encoder bridge FPS must be between 1 and 120");
        }
        if !(100..=60_000).contains(&duration_ms) {
            bail!("Encoder bridge duration must be between 100ms and 60000ms");
        }
        if !(100..=50_000).contains(&bitrate_kbps) {
            bail!("Encoder bridge bitrate must be between 100 and 50000 kbps");
        }

        Ok(Self {
            ffmpeg_path,
            output_path,
            width,
            height,
            fps,
            duration_ms,
            bitrate_kbps,
        })
    }
}

#[cfg(any(test, debug_assertions))]
fn encoder_bridge_ffmpeg_args(settings: &EncoderBridgeSettings) -> Vec<String> {
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-stats".to_string(),
        "-stats_period".to_string(),
        "1".to_string(),
        "-progress".to_string(),
        "pipe:2".to_string(),
        "-f".to_string(),
        "rawvideo".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "-video_size".to_string(),
        format!("{}x{}", settings.width, settings.height),
        "-framerate".to_string(),
        settings.fps.to_string(),
        "-i".to_string(),
        "pipe:0".to_string(),
        "-an".to_string(),
        "-vf".to_string(),
        "format=yuv420p".to_string(),
        "-r".to_string(),
        settings.fps.to_string(),
        "-c:v".to_string(),
        "mpeg4".to_string(),
        "-b:v".to_string(),
        format!("{}k", settings.bitrate_kbps),
        "-movflags".to_string(),
        "+faststart".to_string(),
        crate::ffmpeg::ffmpeg_file_path(&settings.output_path),
    ]
}

#[cfg(any(test, debug_assertions))]
fn render_synthetic_rgba_frame(frame: &SyntheticCompositorFrame, bytes: &mut [u8]) {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let marker_size = (width.min(height) / 10).clamp(8, 48);
    let marker_x = frame.marker_x as usize;
    let marker_y = frame.marker_y as usize;

    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) * 4;
            let in_marker =
                x.abs_diff(marker_x) < marker_size && y.abs_diff(marker_y) < marker_size;
            if in_marker {
                bytes[index] = 255;
                bytes[index + 1] = 240;
                bytes[index + 2] = 32;
                bytes[index + 3] = 255;
                continue;
            }

            bytes[index] = ((x * 255) / width.max(1)) as u8;
            bytes[index + 1] = ((y * 255) / height.max(1)) as u8;
            bytes[index + 2] = frame.sequence.wrapping_mul(3) as u8;
            bytes[index + 3] = 255;
        }
    }
}

fn render_synthetic_yuv420p_frame(frame: &SyntheticCompositorFrame, bytes: &mut [u8]) {
    let width = frame.width.max(1) as usize;
    let height = frame.height.max(1) as usize;
    let y_len = width * height;
    let uv_width = width.div_ceil(2);
    let uv_height = height.div_ceil(2);
    let u_start = y_len;
    let v_start = y_len + uv_width * uv_height;
    let marker_size = (width.min(height) / 10).clamp(8, 48);
    let marker_x = (frame.marker_x as usize).min(width.saturating_sub(1));
    let marker_y = (frame.marker_y as usize).min(height.saturating_sub(1));
    let marker_left = marker_x.saturating_sub(marker_size);
    let marker_top = marker_y.saturating_sub(marker_size);
    let marker_right = marker_x.saturating_add(marker_size).min(width);
    let marker_bottom = marker_y.saturating_add(marker_size).min(height);

    bytes[..y_len].fill(48_u8.saturating_add((frame.sequence % 96) as u8));
    bytes[u_start..v_start].fill(128);
    bytes[v_start..].fill(128);

    for y in marker_top..marker_bottom {
        let row_start = y * width + marker_left;
        let row_end = y * width + marker_right;
        bytes[row_start..row_end].fill(235);
    }

    let uv_left = marker_left / 2;
    let uv_top = marker_top / 2;
    let uv_right = marker_right.div_ceil(2).min(uv_width);
    let uv_bottom = marker_bottom.div_ceil(2).min(uv_height);
    for y in uv_top..uv_bottom {
        let row_start = y * uv_width + uv_left;
        let row_end = y * uv_width + uv_right;
        bytes[u_start + row_start..u_start + row_end].fill(60);
        bytes[v_start + row_start..v_start + row_end].fill(190);
    }
}

#[cfg(any(test, debug_assertions))]
fn raw_rgba_len(width: u32, height: u32) -> Result<usize> {
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .context("Raw RGBA frame size overflowed")?;
    usize::try_from(pixels).context("Raw RGBA frame size did not fit in memory")
}

fn raw_yuv420p_len(width: u32, height: u32) -> Result<usize> {
    let width = u64::from(width.max(1));
    let height = u64::from(height.max(1));
    let y = width
        .checked_mul(height)
        .context("Raw YUV frame size overflowed")?;
    let uv = width
        .div_ceil(2)
        .checked_mul(height.div_ceil(2))
        .and_then(|plane| plane.checked_mul(2))
        .context("Raw YUV frame size overflowed")?;
    usize::try_from(y.saturating_add(uv)).context("Raw YUV frame size did not fit in memory")
}

struct SyntheticRecordingWriterParams {
    session_id: String,
    target_fps: u32,
    width: u32,
    height: u32,
    byte_len: usize,
    stop: Arc<AtomicBool>,
    graceful_stop_at: Option<Arc<IsoVideoStopBoundary>>,
    stop_catch_up: Option<Arc<OnceLock<Instant>>>,
    iso_member: Option<IsoBatchMember>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    startup_ready_tx: Option<oneshot::Sender<std::result::Result<(), String>>>,
    startup_trace: Arc<BridgeStartupTrace>,
    fifo_path: PathBuf,
    frame_store: Option<CompositorFrameStore>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    direct_d3d11_source: Option<PreviewScreenD3D11FrameSource>,
    #[cfg(target_os = "windows")]
    direct_d3d11_camera_overlay: Option<DirectD3D11CameraOverlay>,
    #[cfg(target_os = "windows")]
    d3d11_input: Option<WindowsD3d11EncoderTicketSource>,
    video_output: EncoderBridgeVideoOutput,
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    bitrate_kbps: Option<u32>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    mf_input_topology: crate::windows_d3d11_encoder_contract::MediaFoundationInputTopology,
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
    low_latency: bool,
    diagnostics_tx: watch::Sender<Option<EncoderBridgeWriterEvent>>,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    video_epoch: Arc<SessionEpoch>,
    start_barrier: Option<Arc<RecordingStartBarrier>>,
    /// Plan 218 S3b: FFmpeg's deliberate interleave hold on this stream's
    /// frames; zero for a recording.
    stream_queue_allowance_ms: u32,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    mf_standby: MediaFoundationStandbyUse,
    lifecycle: EncoderBridgeWriterLifecycle,
}

#[derive(Debug, Clone)]
struct EncoderBridgeWriterEvent {
    session_id: String,
    target_fps: u32,
    stats: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    error: Option<String>,
}

fn write_synthetic_recording_frames(params: SyntheticRecordingWriterParams) {
    let SyntheticRecordingWriterParams {
        session_id,
        target_fps,
        width,
        height,
        byte_len,
        stop,
        graceful_stop_at,
        stop_catch_up,
        iso_member,
        terminal_failure,
        mut startup_ready_tx,
        startup_trace,
        fifo_path,
        frame_store,
        #[cfg(target_os = "windows")]
        direct_d3d11_source,
        #[cfg(not(target_os = "windows"))]
            direct_d3d11_source: _,
        #[cfg(target_os = "windows")]
        direct_d3d11_camera_overlay,
        #[cfg(target_os = "windows")]
        d3d11_input,
        video_output,
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        bitrate_kbps,
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            bitrate_kbps: _,
        #[cfg(target_os = "windows")]
        mf_input_topology,
        #[cfg(not(target_os = "windows"))]
            mf_input_topology: _,
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        low_latency,
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            low_latency: _,
        diagnostics_tx,
        diagnostics_context,
        video_epoch,
        start_barrier,
        stream_queue_allowance_ms,
        #[cfg(target_os = "windows")]
        mf_standby,
        #[cfg(not(target_os = "windows"))]
            mf_standby: _,
        lifecycle,
    } = params;
    let _iso_membership_guard = IsoBatchWriterGuard(iso_member.clone());
    // Declared after destructuring and before every writer-owned resource so
    // the registry cannot release admission until the outer thread has
    // dropped its encoder/FIFO state.
    let _outer_writer_guard = EncoderBridgeOuterWriterGuard {
        lifecycle: lifecycle.clone(),
    };
    #[cfg(target_os = "windows")]
    let direct_d3d11_enabled = direct_d3d11_source.is_some();
    #[cfg(not(target_os = "windows"))]
    let direct_d3d11_enabled = false;
    let mut output_queue_policy = encoder_bridge_output_queue_policy(diagnostics_context)
        .for_arrival_stamped_raw_input(video_output);
    if video_output.uses_encoded_h264()
        && let Some(barrier) = start_barrier.as_ref()
    {
        output_queue_policy =
            output_queue_policy.with_iso_audio_advance(target_fps, barrier.audio_advance_ms);
    }
    output_queue_policy =
        output_queue_policy.with_stream_interleave_allowance(target_fps, stream_queue_allowance_ms);
    if output_queue_policy.role == EncoderBridgeOutputRole::Stream {
        tracing::info!(
            allowance_ms = stream_queue_allowance_ms,
            coalesce_frames = ?output_queue_policy.coalesce_at_frames,
            coalesce_age_ms = ?output_queue_policy.coalesce_at_age.map(|age| age.as_millis()),
            max_frames = output_queue_policy.max_frames,
            max_age_ms = output_queue_policy.max_age.as_millis(),
            "stream output queue policy"
        );
    }
    let accounts_session_frames =
        bridge_accounts_session_frames(output_queue_policy.role, iso_member.as_ref());
    // #1267: build the Media Foundation encoder BEFORE waiting for FFmpeg to
    // open the video FIFO. FFmpeg opens its audio input first and reaches
    // this pipe only after its own start and the audio probe (about 0.5 s
    // warm on a UHD 620 laptop); MFT activation and configuration (0.3-0.5 s
    // warm, 1 s cold) used to start only after that. The pipe instance
    // already exists (recording.rs creates it before spawning FFmpeg), so
    // FFmpeg's open succeeds while the encoder is still being built, and a
    // failed build leaves only an unopened pipe that session cleanup removes.
    // The standby the Clips ring arms once its own first unit is out.
    #[cfg(target_os = "windows")]
    let mut standby_arm_config = None::<MediaFoundationEncoderConfig>;
    #[cfg(target_os = "windows")]
    let prepared_media_foundation_encoder = if media_foundation_encoder_precedes_fifo_open(
        video_output,
        d3d11_input.is_some(),
    ) {
        let config = MediaFoundationEncoderConfig {
            width,
            height,
            fps: target_fps.max(1),
            bitrate_kbps: bitrate_kbps.unwrap_or(6_000),
            low_latency,
            input_topology: mf_input_topology,
        };
        let first_direct_texture = direct_d3d11_source
            .as_ref()
            .and_then(PreviewScreenD3D11FrameSource::latest_frame)
            .and_then(|frame| frame.source_d3d11_texture.clone());
        let cpu_fed = first_direct_texture.is_none() && direct_d3d11_source.is_none();
        if cpu_fed && mf_standby == MediaFoundationStandbyUse::Arm {
            standby_arm_config = Some(config.clone());
        }
        let mut adopted_standby = false;
        let encoder_result = match first_direct_texture.as_ref() {
            Some(texture) => MediaFoundationH264Encoder::new_with_d3d11_texture(config, texture),
            None if direct_d3d11_source.is_some() => Err(anyhow::anyhow!(
                "direct D3D11 recording source had no retained capture texture"
            )),
            None if mf_standby == MediaFoundationStandbyUse::Adopt => {
                match crate::windows_mf_standby::take(&config) {
                    crate::windows_mf_standby::StandbyTake::Adopted { encoder, waited } => {
                        tracing::info!(
                            "[mf-standby] Record adopted standby encoder {} for {} (waited {} ms)",
                            encoder.identity(),
                            config.profile_label(),
                            waited.as_millis()
                        );
                        adopted_standby = true;
                        Ok(encoder)
                    }
                    crate::windows_mf_standby::StandbyTake::Missed(reason) => {
                        tracing::info!(
                            "[mf-standby] Record builds its own encoder for {}: {reason}",
                            config.profile_label()
                        );
                        MediaFoundationH264Encoder::new(config)
                    }
                }
            }
            None => match start_barrier.as_ref() {
                Some(barrier) => barrier.open_encoder(iso_member.as_ref(), &stop, || {
                    MediaFoundationH264Encoder::new(config)
                }),
                None => MediaFoundationH264Encoder::new(config),
            },
        };
        let encoder = match encoder_result {
            Ok(mut encoder) => {
                encoder.configure_for_bridge_writer(
                    media_foundation_writer_input_credit_timeout(target_fps),
                    accounts_session_frames,
                );
                stamp_media_foundation_startup_steps(&startup_trace, &mut encoder);
                if adopted_standby {
                    startup_trace.stamp(RecordingStartPhase::BridgeMftStandby);
                }
                encoder
            }
            Err(error) => {
                let error = record_encoder_bridge_terminal_failure(
                    &terminal_failure,
                    format!("Could not prepare Media Foundation encoder bridge output: {error}"),
                );
                signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
                emit_encoder_bridge_diagnostics_from_thread(
                    &diagnostics_tx,
                    session_id.clone(),
                    target_fps,
                    EncoderBridgeRuntimeStats::default(),
                    diagnostics_context,
                    Some(error),
                );
                return;
            }
        };
        Some(encoder)
    } else {
        None
    };
    // #1631: a Windows named pipe's writer waits here until FFmpeg connects,
    // and FFmpeg opens its inputs one at a time, probing each. A split stream
    // leg's pipe is opened only once the recording input carries data, which
    // the ISO start barrier holds back until every member has arrived, so a
    // member waiting on its pipe first deadlocks the take. Windows members
    // join the barrier before they open the pipe; Unix keeps a bootstrap
    // reader on the FIFO instead.
    #[cfg(target_os = "windows")]
    let mut barrier_start = match start_barrier.as_ref() {
        Some(barrier) => match barrier.prepared(frame_store.clone(), &video_epoch, &stop) {
            Ok(start) => Some(start),
            Err(error) => {
                let error =
                    record_encoder_bridge_terminal_failure(&terminal_failure, error.to_string());
                signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error));
                return;
            }
        },
        None => None,
    };
    #[cfg(not(target_os = "windows"))]
    let mut barrier_start: Option<(Instant, Option<FedCompositorFrame>)> = None;
    startup_trace.reach_pipe();
    let fifo = match open_recording_fifo_writer(&fifo_path, &stop, true) {
        Ok(fifo) => {
            startup_trace.stamp(RecordingStartPhase::BridgeFifoOpen);
            fifo
        }
        Err(error) => {
            let error = record_encoder_bridge_terminal_failure(
                &terminal_failure,
                format!(
                    "Could not open recording encoder bridge FIFO {}: {error}",
                    fifo_path.display()
                ),
            );
            signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                EncoderBridgeRuntimeStats {
                    queue_depth: 0,
                    input_fps: None,
                    dropped_frames: 0,
                    encoder_speed: None,
                    ..Default::default()
                },
                diagnostics_context,
                Some(error),
            );
            return;
        }
    };
    #[cfg(target_os = "windows")]
    if let Some(d3d11_input) = d3d11_input {
        if !video_output.uses_media_foundation() {
            let error = record_encoder_bridge_terminal_failure(
                &terminal_failure,
                "D3D11 encoder tickets require the Media Foundation H.264 output".to_string(),
            );
            signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id,
                target_fps,
                EncoderBridgeRuntimeStats::default(),
                diagnostics_context,
                Some(error),
            );
            return;
        }
        write_windows_d3d11_recording_frames(WindowsD3d11RecordingWriterParams {
            session_id,
            target_fps,
            fifo,
            input: d3d11_input,
            stop,
            terminal_failure,
            startup_ready_tx,
            diagnostics_tx,
            diagnostics_context,
            video_epoch,
            accounts_session_frames,
        });
        return;
    }
    #[cfg(target_os = "macos")]
    let (mut raw_fifo_writer, mut video_toolbox_fifo_writer) = if video_output.uses_video_toolbox()
    {
        (
            None,
            Some(VideoToolboxFifoWriter::start(
                fifo,
                video_output,
                output_queue_policy,
                stop.clone(),
                Some(lifecycle.clone()),
            )),
        )
    } else {
        (
            Some(RawVideoFifoWriter::start(
                fifo,
                output_queue_policy,
                stop.clone(),
                terminal_failure.clone(),
                Some(lifecycle.clone()),
            )),
            None,
        )
    };
    #[cfg(target_os = "windows")]
    let (
        mut raw_fifo_writer,
        mut media_foundation_encoder,
        mut media_foundation_fifo,
        mut media_foundation_ts_writer,
    ) = if let Some(encoder) = prepared_media_foundation_encoder {
        (
            None,
            Some(encoder),
            Some(fifo),
            Some(MediaFoundationTsWriter::new(&video_epoch)),
        )
    } else {
        video_epoch.keep_sleeps();
        (
            Some(RawVideoFifoWriter::start(
                fifo,
                output_queue_policy,
                stop.clone(),
                terminal_failure.clone(),
                Some(lifecycle.clone()),
            )),
            None,
            None,
            None,
        )
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut raw_fifo_writer = Some(RawVideoFifoWriter::start(
        fifo,
        output_queue_policy,
        stop.clone(),
        terminal_failure.clone(),
        Some(lifecycle.clone()),
    ));
    let recording_no_progress_timeout = encoder_bridge_recording_no_progress_timeout(
        video_output,
        RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE,
    );
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(target_fps.max(1)));
    let source = SyntheticMovingSource;
    let mut sequence = 0_u64;
    let mut frames_in_window = 0_u64;
    let mut raw_frames_delivered_in_window = 0_u64;
    let mut queue_depth = 0_u64;
    // Plan 218 S2: the queue's oldest-frame age, sampled every tick.
    let mut output_queue_age_times_ms = Vec::with_capacity(128);
    let mut repeated_fed_frames = 0_u64;
    let mut repeated_frame_bursts = 0_u64;
    let mut max_repeated_frame_run = 0_u64;
    let mut synthetic_fallback_frames = 0_u64;
    let mut max_source_to_encode_age_ms: Option<u64> = None;
    let mut source_to_encode_age_times_ms = Vec::with_capacity(128);
    let mut repeated_frame_age_times_ms = Vec::with_capacity(128);
    let mut max_repeated_frame_age_ms: Option<u64> = None;
    let mut metal_target_frames = 0_u64;
    let mut raw_video_copied_frames = 0_u64;
    let mut metal_target_copied_frames = 0_u64;
    let mut metal_target_handle_frames = 0_u64;
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows")),
        allow(unused_mut)
    )] // only native encoders write it
    let mut zero_copy_frames = 0_u64;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut video_toolbox_probe_frames = 0_u64;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut video_toolbox_probe_bytes = 0_u64;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut video_toolbox_probe_errors = 0_u64;
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows")),
        allow(unused_mut)
    )] // only native encoders write it
    let mut video_toolbox_output_frames = 0_u64;
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows")),
        allow(unused_mut)
    )] // only native encoders write it
    let mut video_toolbox_output_bytes = 0_u64;
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows")),
        allow(unused_mut)
    )] // only native encoders write it
    let mut max_video_toolbox_output_encode_ms: Option<u64> = None;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut pending_video_toolbox_output_frames = 0_u64;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut pending_video_toolbox_fifo_frames = 0_u64;
    let mut pending_raw_fifo_frames = 0_u64;
    let mut pending_raw_fifo_started_at = VecDeque::<Instant>::new();
    // Queued fallback frames own their allocations until written. Retain at
    // most one returned allocation for reuse after writer completion.
    let mut recycled_synthetic_buffer = None::<Vec<u8>>;
    #[cfg(target_os = "windows")]
    let mut direct_camera_overlay_bytes = Vec::new();
    #[cfg(target_os = "windows")]
    let mut direct_camera_overlay_sequence = None::<u64>;
    #[cfg(target_os = "windows")]
    let mut direct_camera_overlay_look = None::<crate::protocol::CameraLook>;
    #[cfg(target_os = "windows")]
    let mut direct_camera_overlay_revision = 0_u64;
    #[cfg(target_os = "macos")]
    let mut pending_video_toolbox_output_started_at = HashMap::<u64, Instant>::new();
    #[cfg(target_os = "macos")]
    let mut pending_video_toolbox_fifo_started_at = VecDeque::<Instant>::new();
    #[cfg(target_os = "macos")]
    let mut pending_completed_video_toolbox_frame = None::<CompletedVideoToolboxOutputFrame>;
    let mut output_queue_capacity_pressure_events = 0_u64;
    let mut output_queue_dropped_frames = 0_u64;
    let mut output_queue_high_water_frames = 0_u64;
    let mut output_queue_oldest_frame_age_high_water_ms = None::<u64>;
    let mut output_pressure_recovery_events = 0_u64;
    let mut output_pre_encode_skipped_frames = 0_u64;
    // Encoded access units are retained across callback and FIFO pressure.
    // This remains an explicit zero-valued integrity invariant for smoke gates.
    let encoded_access_unit_dropped_frames = 0_u64;
    let mut output_pressure_active = false;
    let mut last_output_progress_at = Instant::now();
    #[cfg(target_os = "windows")]
    let mut media_foundation_startup_poll_error: Option<io::Error> = None;
    let mut observed_raw_fifo_write_progress_epoch = raw_fifo_writer
        .as_ref()
        .map_or(0, RawVideoFifoWriter::write_progress_epoch);
    // First instant the output queue went over its hard budget; cleared the
    // moment it recovers. Drives the sustained-violation escalation.
    let mut output_over_budget_since: Option<Instant> = None;
    #[cfg(target_os = "macos")]
    macro_rules! oldest_output_queue_age {
        () => {
            if matches!(video_output, EncoderBridgeVideoOutput::RawYuv420p) {
                pending_raw_fifo_started_at
                    .front()
                    .copied()
                    .map(|started_at| started_at.elapsed())
            } else {
                oldest_pending_video_toolbox_frame_age(
                    &pending_video_toolbox_output_started_at,
                    &pending_video_toolbox_fifo_started_at,
                )
            }
        };
    }
    #[cfg(not(target_os = "macos"))]
    macro_rules! oldest_output_queue_age {
        () => {
            pending_raw_fifo_started_at
                .front()
                .copied()
                .map(|started_at| started_at.elapsed())
        };
    }
    #[cfg(target_os = "macos")]
    macro_rules! oldest_output_queue_age_ms {
        () => {
            oldest_output_queue_age!().map(|age| age.as_millis() as u64)
        };
    }
    macro_rules! observe_output_queue {
        ($depth:expr) => {{
            output_queue_high_water_frames = output_queue_high_water_frames.max($depth);
            if let Some(age_ms) = oldest_output_queue_age_ms!() {
                output_queue_oldest_frame_age_high_water_ms = Some(
                    output_queue_oldest_frame_age_high_water_ms
                        .map_or(age_ms, |current| current.max(age_ms)),
                );
                output_queue_age_times_ms.push(age_ms as f64);
            }
        }};
    }
    #[cfg(not(target_os = "macos"))]
    macro_rules! oldest_output_queue_age_ms {
        () => {
            oldest_output_queue_age!().map(|age| age.as_millis() as u64)
        };
    }
    let mut compositor_wait_times_ms = Vec::with_capacity(128);
    let mut video_toolbox_submit_times_ms = Vec::with_capacity(128);
    let mut video_toolbox_fifo_write_times_ms = Vec::with_capacity(128);
    let mut raw_video_fifo_write_times_ms = Vec::with_capacity(128);
    let mut video_toolbox_fifo_enqueue_times_ms = Vec::with_capacity(128);
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] // only VideoToolbox writes it
    let mut max_video_toolbox_fifo_enqueue_ms: Option<f64> = None;
    let mut writer_loop_times_ms = Vec::with_capacity(128);
    let mut writer_sleep_times_ms = Vec::with_capacity(128);
    let mut writer_active_times_ms = Vec::with_capacity(128);
    let mut deadline_lag_times_ms = Vec::with_capacity(128);
    let mut max_deadline_lag_ms: Option<f64> = None;
    let mut late_deadline_ticks = 0_u64;
    let mut schedule_skipped_ms = 0_u64;
    // Plan 218 S2: the window's encoded bytes and which limit tripped, so
    // the stream writer's own figures reach the diagnostics (the queue age
    // samples are declared with the queue above).
    let mut window_started_bytes = 0_u64;
    let mut output_queue_depth_trips = 0_u64;
    let mut output_queue_age_trips = 0_u64;
    let mut output_queue_last_trip = None::<StreamQueueTrip>;
    #[cfg(target_os = "macos")]
    let mut video_toolbox_probe = EncoderBridgeVideoToolboxProbe::new(
        video_output.uses_video_toolbox() || encoder_bridge_video_toolbox_probe_enabled(),
        width,
        height,
        target_fps,
        bitrate_kbps,
        low_latency,
    );
    // Plan 218 S3a: only a dedicated stream encoder adapts its bitrate. A
    // shared record+stream encoder would move the recording's too.
    #[cfg(target_os = "macos")]
    let mut stream_bitrate = (output_queue_policy.role == EncoderBridgeOutputRole::Stream
        && video_output.uses_video_toolbox())
    .then(|| {
        bitrate_kbps.map(|kbps| StreamBitrateController::new(kbps, target_fps, Instant::now()))
    })
    .flatten();
    #[cfg(not(target_os = "macos"))]
    let mut stream_bitrate: Option<StreamBitrateController> = None;
    let stream_uplink_overflows = (output_queue_policy.role == EncoderBridgeOutputRole::Stream)
        .then(|| stream_uplink_overflow_counter(&session_id));
    #[cfg(target_os = "macos")]
    if video_output.uses_video_toolbox()
        && let Err(error) = match start_barrier.as_ref() {
            Some(barrier) => barrier.open_encoder(iso_member.as_ref(), &stop, || {
                video_toolbox_probe.prepare_session()
            }),
            None => video_toolbox_probe.prepare_session(),
        }
    {
        let error = record_encoder_bridge_terminal_failure(
            &terminal_failure,
            format!("Could not prepare VideoToolbox encoder bridge output: {error}"),
        );
        signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
        emit_encoder_bridge_diagnostics_from_thread(
            &diagnostics_tx,
            session_id.clone(),
            target_fps,
            EncoderBridgeRuntimeStats {
                queue_depth: 0,
                input_fps: None,
                dropped_frames: 0,
                encoder_speed: None,
                ..Default::default()
            },
            diagnostics_context,
            Some(error),
        );
        return;
    }
    // VideoToolbox session creation can take several frame intervals. Start
    // the absolute CFR clock only after that one-time setup; otherwise the
    // first loop tries to catch up the setup delay by immediately re-feeding
    // one compositor frame, creating a visible startup freeze.
    #[cfg(test)]
    if start_barrier.is_some()
        && {
            let role = std::env::var("VIDEORC_SOURCE_ISO_RUNTIME_PREP_DELAY_ROLE")
                .unwrap_or_else(|_| "camera".into());
            let path = fifo_path.to_string_lossy();
            match role.as_str() {
                "screen" => path.contains("iso-screen-"),
                "combined" => !path.contains("iso-"),
                _ => path.contains("iso-camera-"),
            }
        }
        && let Ok(delay) = std::env::var("VIDEORC_SOURCE_ISO_RUNTIME_PREP_DELAY_MS")
    {
        // Deliberate fault injection, not a readiness handshake.
        if let Ok(delay) = delay.parse::<u64>() {
            thread::sleep(Duration::from_millis(delay.min(1000)));
        }
    }
    let (clock_start, mut initial_frame) = if let Some(start) = barrier_start.take() {
        start
    } else if let Some(barrier) = start_barrier.as_ref() {
        match barrier.prepared(frame_store.clone(), &video_epoch, &stop) {
            Ok(start) => start,
            Err(error) => {
                let error =
                    record_encoder_bridge_terminal_failure(&terminal_failure, error.to_string());
                signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error));
                return;
            }
        }
    } else {
        (Instant::now(), None)
    };
    let mut window_started_at = clock_start;
    let mut next_frame_at = clock_start;
    let mut last_fed_sequence: Option<u64> = None;
    let mut repeats_prime_frame = false;
    let mut last_iso_frame: Option<HeldIsoCompositorFrame> = None;
    #[allow(unused_mut)]
    let mut last_submitted_video_end = 0_u64;
    let mut iso_shed_lag = IsoShedLagWatch::default();
    let mut first_frame_wait_sequence =
        initial_bridge_wait_sequence(video_output, frame_store.as_ref());
    let mut consecutive_repeated_frames = 0_u64;
    let mut iso_content_clock_missed_ticks = 0_u64;
    #[cfg(test)]
    let trace_directory = start_barrier
        .as_ref()
        .and_then(|_| std::env::var_os("VIDEORC_SOURCE_ISO_RUNTIME_DIR"))
        .map(PathBuf::from);
    #[cfg(test)]
    let mut selection_trace = Vec::with_capacity(if trace_directory.is_some() { 512 } else { 0 });
    let mut terminal_writer_error = None;
    let mut drain_state = EncoderBridgeDrainState::default();

    macro_rules! current_input_fps {
        () => {
            measured_input_fps(
                encoder_bridge_input_frame_count(
                    video_output,
                    frames_in_window,
                    raw_frames_delivered_in_window,
                ),
                window_started_at,
            )
        };
    }

    macro_rules! current_runtime_stats {
        ($depth:expr) => {
            EncoderBridgeRuntimeStats {
                queue_depth: $depth,
                output_queue_high_water_frames,
                output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
                output_queue_oldest_frame_age_high_water_ms,
                output_last_progress_age_ms: Some(
                    last_output_progress_at.elapsed().as_millis() as u64
                ),
                output_queue_capacity_pressure_events,
                output_pressure_recovery_events,
                output_queue_dropped_frames,
                output_pre_encode_skipped_frames,
                video_toolbox_pending_encode_frames: pending_video_toolbox_output_frames,
                video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
                encoded_access_unit_dropped_frames,
                input_fps: current_input_fps!(),
                dropped_frames: 0,
                encoder_speed: None,
                repeated_fed_frames,
                repeated_frame_bursts,
                max_repeated_frame_run,
                synthetic_fallback_frames,
                source_to_encode_age_ms: max_source_to_encode_age_ms,
                source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
                repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
                repeated_frame_age_max_ms: max_repeated_frame_age_ms,
                metal_target_frames,
                raw_video_copied_frames,
                metal_target_copied_frames,
                metal_target_handle_frames,
                zero_copy_frames,
                video_toolbox_probe_frames,
                video_toolbox_probe_bytes,
                video_toolbox_probe_errors,
                video_toolbox_output_frames,
                video_toolbox_output_bytes,
                video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
                compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
                video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
                raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
                video_toolbox_fifo_write_p95_ms: p95_ms(&video_toolbox_fifo_write_times_ms),
                video_toolbox_fifo_enqueue_p95_ms: p95_ms(&video_toolbox_fifo_enqueue_times_ms),
                video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
                writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
                writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
                writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                deadline_lag_max_ms: max_deadline_lag_ms,
                late_deadline_ticks,
                schedule_skipped_ms,
                encoded_output_window_kbps: encoded_window_kbps(
                    video_toolbox_output_bytes,
                    window_started_bytes,
                    window_started_at,
                ),
                output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
                output_queue_depth_trips,
                output_queue_age_trips,
                output_queue_last_trip,
                stream_bitrate_kbps: stream_bitrate
                    .as_ref()
                    .map(StreamBitrateController::current_kbps),
                stream_bitrate_chosen_kbps: stream_bitrate
                    .as_ref()
                    .map(|controller| controller.chosen_kbps),
                stream_uplink_overflows: stream_uplink_overflows
                    .as_ref()
                    .map_or(0, |counter| counter.load(Ordering::Acquire)),
            }
        };
    }

    // Plan 191: both window resets share this list; deadline lag was the one sample never reset.
    macro_rules! clear_window_samples {
        () => {{
            window_started_bytes = video_toolbox_output_bytes;
            output_queue_age_times_ms.clear();
            compositor_wait_times_ms.clear();
            video_toolbox_submit_times_ms.clear();
            video_toolbox_fifo_write_times_ms.clear();
            raw_video_fifo_write_times_ms.clear();
            video_toolbox_fifo_enqueue_times_ms.clear();
            writer_loop_times_ms.clear();
            writer_sleep_times_ms.clear();
            writer_active_times_ms.clear();
            deadline_lag_times_ms.clear();
            source_to_encode_age_times_ms.clear();
            repeated_frame_age_times_ms.clear();
        }};
    }

    if matches!(video_output, EncoderBridgeVideoOutput::RawYuv420p) {
        // FFmpeg can take hundreds of milliseconds to initialise its input
        // graph and hardware encoder after opening the raw FIFO. Advancing the
        // 30fps clock during that one-time warmup creates avoidable pressure
        // before the wall-clock-stamped input has delivered any usable video.
        // Deliver exactly one complete priming frame first; only then start the
        // wall-clock input schedule and publish the recording as ready.
        let prime_wait_started_at = Instant::now();
        let prime_frame = next_raw_compositor_frame(
            frame_store.as_ref(),
            // The next one from now: opening the FIFO took a while, and its
            // timing below counts on a frame that was only just published.
            initial_bridge_wait_sequence(video_output, frame_store.as_ref()),
            frame_interval + frame_interval,
            byte_len,
        );
        compositor_wait_times_ms.push(prime_wait_started_at.elapsed().as_secs_f64() * 1000.0);
        let submitted_at = Instant::now();
        let clock = RawVideoClock::new(target_fps);
        let mut queued_prime = match prime_frame.as_ref() {
            Some(frame) => QueuedRawVideoFrame::compositor(frame),
            None => {
                synthetic_fallback_frames = synthetic_fallback_frames.saturating_add(1);
                let frame = source.render(1, width, height);
                let mut bytes =
                    take_recycled_synthetic_buffer(&mut recycled_synthetic_buffer, byte_len);
                render_synthetic_yuv420p_frame(&frame, &mut bytes);
                QueuedRawVideoFrame::synthetic(bytes)
            }
        };
        queued_prime.ends_on = Some(clock.clone());
        let prime_enqueue = raw_fifo_writer
            .as_ref()
            .expect("raw encoder bridge FIFO writer must be running")
            .enqueue_startup(queued_prime);
        if let Err(error) = prime_enqueue {
            let error = record_encoder_bridge_terminal_failure(
                &terminal_failure,
                format!(
                    "{} raw-video encoder startup prime failed: {error}",
                    encoder_bridge_output_role_label(output_queue_policy.role)
                ),
            );
            signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                current_runtime_stats!(0),
                diagnostics_context,
                Some(error),
            );
            return;
        }
        pending_raw_fifo_frames = 1;
        pending_raw_fifo_started_at.push_back(submitted_at);
        let prime_deadline = Instant::now() + RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT;
        while pending_raw_fifo_frames > 0 && !stop.load(Ordering::Relaxed) {
            let writer = raw_fifo_writer
                .as_mut()
                .expect("raw encoder bridge FIFO writer must be running");
            if let Err(error) = drain_raw_video_fifo_writer_results(
                writer,
                &mut pending_raw_fifo_frames,
                &mut pending_raw_fifo_started_at,
                &mut recycled_synthetic_buffer,
                &mut raw_video_copied_frames,
                &mut raw_frames_delivered_in_window,
                &mut metal_target_frames,
                &mut metal_target_copied_frames,
                &mut metal_target_handle_frames,
                &mut raw_video_fifo_write_times_ms,
            ) {
                let error = record_encoder_bridge_terminal_failure(
                    &terminal_failure,
                    format!(
                        "{} raw-video encoder startup prime stopped: {error}",
                        encoder_bridge_output_role_label(output_queue_policy.role)
                    ),
                );
                signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
                emit_encoder_bridge_diagnostics_from_thread(
                    &diagnostics_tx,
                    session_id.clone(),
                    target_fps,
                    current_runtime_stats!(pending_raw_fifo_frames),
                    diagnostics_context,
                    Some(error),
                );
                return;
            }
            if pending_raw_fifo_frames == 0 {
                break;
            }
            if Instant::now() >= prime_deadline {
                let error = record_encoder_bridge_terminal_failure(
                    &terminal_failure,
                    format!(
                        "{} raw-video encoder did not accept a complete startup frame within {}ms",
                        encoder_bridge_output_role_label(output_queue_policy.role),
                        RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT.as_millis()
                    ),
                );
                signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
                emit_encoder_bridge_diagnostics_from_thread(
                    &diagnostics_tx,
                    session_id.clone(),
                    target_fps,
                    current_runtime_stats!(pending_raw_fifo_frames),
                    diagnostics_context,
                    Some(error),
                );
                return;
            }
            thread::sleep(Duration::from_millis(2));
        }
        if stop.load(Ordering::Relaxed) {
            signal_encoder_bridge_startup(
                &mut startup_ready_tx,
                Err("Encoder bridge stopped during raw-video startup priming".to_string()),
            );
            return;
        }
        last_output_progress_at = Instant::now();
        if let Some(frame) = prime_frame.as_ref() {
            last_fed_sequence = Some(frame.sequence);
            let source_age_ms = frame.captured_at.elapsed().as_millis() as u64;
            max_source_to_encode_age_ms = Some(source_age_ms);
            source_to_encode_age_times_ms.push(source_age_ms as f64);
        }
        // Audio captured while FFmpeg was initialising is pre-roll: the shared
        // epoch waits for the complete video prime to reach the reader, and
        // counts back by how old the pictures are when FFmpeg takes them.
        let accepted_at = Instant::now();
        let stamped_at = clock.stamped_at.get().copied().unwrap_or(accepted_at);
        let content = prime_frame.as_ref().map(|frame| {
            let presented_at = frame.frame.metadata.presentation_at();
            (frame.captured_at, presented_at.unwrap_or(submitted_at))
        });
        if let Some((captured_at, presented_at)) = content {
            let starts = recording_epoch(captured_at, presented_at, frame_interval);
            startup_trace.set_first_picture_age(presented_at.saturating_duration_since(starts));
        }
        let (epoch, first_tick_at, repeats) = raw_prime_timing(content, stamped_at, frame_interval);
        if video_epoch.set(epoch).is_ok() {
            tracing::info!(
                accept_ms = accepted_at.duration_since(submitted_at).as_millis() as u64,
                epoch_age_ms = stamped_at.saturating_duration_since(epoch).as_millis() as u64,
                first_tick_ms = first_tick_at
                    .saturating_duration_since(stamped_at)
                    .as_millis() as u64,
                "Recording audio epoch established from the first raw video frame"
            );
        }
        sequence = 1;
        frames_in_window = 1;
        window_started_at = Instant::now();
        window_started_bytes = video_toolbox_output_bytes;
        next_frame_at = first_tick_at;
        repeats_prime_frame = repeats;
        first_frame_wait_sequence = None;
        signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
    } else if !video_output.uses_encoded_h264() {
        signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
    }
    // VideoToolbox outputs signal readiness at their FIRST FED FRAME below
    // (instant-record P4): `Recording` then means "the first frame is in the
    // encoder", not merely "the writer thread exists". Media Foundation
    // signals once its first access unit is in the FIFO (#1068), the same
    // proof the D3D11 writer gives, so its software first frame is paid
    // before `Recording` and FFmpeg's progress report can be a watchdog.

    // #2786: the writer paces each tick with `thread::sleep`, so it holds
    // the 1 ms timer period for its loop. On the direct D3D11 path no
    // compositor run holds one for it.
    let _frame_clock = crate::timer_resolution::FrameClockResolution::acquire();
    let mut stop_catch_up_ticks = 0_u64;
    while !stop.load(Ordering::Relaxed) {
        // #1075: after the user's Stop, write the ticks still owed up to the
        // Stop instant before closing the pipe, within a bound.
        if let Some(stop_at) = stop_catch_up.as_ref().and_then(|at| at.get().copied()) {
            match media_foundation_stop_catch_up(
                next_frame_at,
                stop_at,
                Instant::now(),
                frame_interval,
            ) {
                MediaFoundationStopCatchUp::Continue => {
                    stop_catch_up_ticks = stop_catch_up_ticks.saturating_add(1);
                    // An encoder that stalls at Stop must not hold the
                    // writer past the catch-up budget in a 3 s wait.
                    #[cfg(target_os = "windows")]
                    if let Some(encoder) = media_foundation_encoder.as_mut() {
                        encoder.bound_waits_until(stop_at + MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET);
                    }
                }
                MediaFoundationStopCatchUp::Complete => {
                    if stop_catch_up_ticks > 1 {
                        tracing::info!(
                            ticks = stop_catch_up_ticks,
                            "Media Foundation recording writer caught up to Stop before closing the take"
                        );
                    }
                    break;
                }
                MediaFoundationStopCatchUp::OutOfTime { owed_ticks } => {
                    tracing::warn!(
                        ticks = stop_catch_up_ticks,
                        owed_ticks,
                        budget_ms = MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET.as_millis() as u64,
                        "Media Foundation recording writer could not catch up to Stop; the take ends early"
                    );
                    break;
                }
            }
        }
        shed_late_iso_member_at_stop(iso_member.as_ref(), graceful_stop_at.as_deref());
        // Plan 200 D1: a shed separate file drains to its own last tick, even
        // while output pressure keeps it from selecting another frame.
        install_iso_shed_boundary(
            iso_member.as_ref(),
            graceful_stop_at.as_deref(),
            video_epoch.get().copied(),
            target_fps,
        );
        if let Some(boundary) = graceful_stop_at.as_ref().and_then(|at| at.boundary())
            && let Some(epoch) = video_epoch.get().copied()
        {
            match iso_terminal_video_tick(
                boundary,
                epoch,
                target_fps,
                sequence,
                last_submitted_video_end,
                Instant::now(),
            ) {
                IsoTerminalVideoTick::Complete => break,
                IsoTerminalVideoTick::Continue => {}
                tick @ (IsoTerminalVideoTick::TimedOut
                | IsoTerminalVideoTick::MissingFinalFrame) => {
                    if let Some(error) = end_iso_video_short_of_stop(
                        tick,
                        iso_member.as_ref(),
                        &terminal_failure,
                        boundary,
                        epoch,
                        target_fps,
                        last_submitted_video_end,
                    ) {
                        terminal_writer_error.get_or_insert(error);
                    }
                    break;
                }
            }
        }
        let loop_started_at = Instant::now();
        let now = Instant::now();
        let tick_lag = if initial_frame.is_some() {
            Duration::ZERO
        } else {
            now.saturating_duration_since(next_frame_at)
        };
        if now > next_frame_at && tick_lag >= ENCODER_BRIDGE_DEADLINE_LAG_THRESHOLD {
            let lag_ms = tick_lag.as_secs_f64() * 1000.0;
            deadline_lag_times_ms.push(lag_ms);
            max_deadline_lag_ms =
                Some(max_deadline_lag_ms.map_or(lag_ms, |current| current.max(lag_ms)));
            late_deadline_ticks = late_deadline_ticks.saturating_add(1);
        }
        // Plan 200 D1: any batch member falling behind real time sheds a
        // separate file (never after Stop, which owns its own drain).
        if let Some(member) = iso_member.as_ref()
            && graceful_stop_at
                .as_ref()
                .and_then(|at| at.boundary())
                .is_none()
            && iso_shed_lag.observe(tick_lag, now)
            && let Some(shed) = member.store.shed_for_lag(now)
        {
            tracing::warn!(
                shed,
                role = member.role,
                lag_ms = tick_lag.as_millis() as u64,
                "a separate source file was shed so the Combined recording keeps up"
            );
        }
        let tick_plan = plan_bridge_tick(tick_lag, frame_interval);
        if tick_plan.reanchor_skipped_intervals > 0 {
            // Pathological stall: drop whole intervals as an EXPLICIT gap. The
            // schedule stays wall-true (sequence advances by the same count,
            // keeping synthetic PTS honest on the encoded path) and the loss is
            // counted, never silent.
            next_frame_at += frame_interval * tick_plan.reanchor_skipped_intervals as u32;
            sequence = sequence.saturating_add(tick_plan.reanchor_skipped_intervals);
            let skipped_ms = (frame_interval.as_secs_f64()
                * tick_plan.reanchor_skipped_intervals as f64
                * 1000.0) as u64;
            schedule_skipped_ms = schedule_skipped_ms.saturating_add(skipped_ms);
            tracing::warn!(
                skipped_intervals = tick_plan.reanchor_skipped_intervals,
                skipped_ms,
                "encoder bridge schedule stalled; dropped intervals as an explicit gap"
            );
        }
        let sleep_started_at = Instant::now();
        // The Clips ring is up (its first unit reached FFmpeg): build the
        // next Record's encoder now, off the click path.
        #[cfg(target_os = "windows")]
        if startup_ready_tx.is_none()
            && media_foundation_encoder.is_some()
            && let Some(config) = standby_arm_config.take()
        {
            crate::windows_mf_standby::arm(config);
        }
        // #1267: until the first access unit is in the FIFO, answer the MFT
        // between ticks. It asks for its output type again and emits that
        // unit well inside one frame interval, but read only at each submit
        // they waited for two ticks (67 ms at 30 fps) on every Record.
        #[cfg(target_os = "windows")]
        if startup_ready_tx.is_some()
            && let (Some(encoder), Some(fifo), Some(ts_writer)) = (
                media_foundation_encoder.as_mut(),
                media_foundation_fifo.as_mut(),
                media_foundation_ts_writer.as_mut(),
            )
            && encoder.pending_frame_count() > 0
        {
            match poll_media_foundation_first_access_unit(
                encoder,
                fifo,
                ts_writer,
                &stop,
                next_frame_at,
                &mut zero_copy_frames,
                &mut video_toolbox_output_frames,
                &mut video_toolbox_output_bytes,
                &mut video_toolbox_fifo_write_times_ms,
            ) {
                Ok(true) => {
                    last_output_progress_at = Instant::now();
                    stamp_media_foundation_startup_steps(&startup_trace, encoder);
                    signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
                }
                Ok(false) => {}
                Err(error) => media_foundation_startup_poll_error = Some(error),
            }
        }
        let sleep_from = Instant::now();
        if sleep_from < next_frame_at {
            thread::sleep(next_frame_at - sleep_from);
        }
        let active_started_at = Instant::now();
        writer_sleep_times_ms.push(
            active_started_at
                .duration_since(sleep_started_at)
                .as_secs_f64()
                * 1000.0,
        );
        next_frame_at += frame_interval;
        sequence = sequence.saturating_add(1);

        // Drain completions before admitting another compositor frame. The old
        // path submitted first and only observed pressure afterwards, allowing
        // a 240-frame blocking FIFO to turn a slow sink into seconds of hidden
        // latency.
        let raw_fifo_drain_error = if let Some(writer) = raw_fifo_writer.as_mut() {
            let written_before = raw_video_copied_frames;
            let result = drain_raw_video_fifo_writer_results(
                writer,
                &mut pending_raw_fifo_frames,
                &mut pending_raw_fifo_started_at,
                &mut recycled_synthetic_buffer,
                &mut raw_video_copied_frames,
                &mut raw_frames_delivered_in_window,
                &mut metal_target_frames,
                &mut metal_target_copied_frames,
                &mut metal_target_handle_frames,
                &mut raw_video_fifo_write_times_ms,
            );
            if raw_video_copied_frames > written_before {
                last_output_progress_at = Instant::now();
            }
            result.err()
        } else {
            None
        };
        // A raw frame is indivisible, but a progressing Windows pipe can need
        // longer than the complete-frame accounting window to finish it. Byte
        // progress therefore refreshes liveness while queue depth remains full;
        // the writer's independent hard deadline still bounds the whole frame.
        refresh_raw_fifo_write_progress(
            raw_fifo_writer.as_ref(),
            &mut observed_raw_fifo_write_progress_epoch,
            &mut last_output_progress_at,
        );
        #[cfg(target_os = "macos")]
        let mut pipeline_error = if video_output.uses_video_toolbox() {
            let writer = video_toolbox_fifo_writer
                .as_mut()
                .expect("VideoToolbox FIFO writer must be running");
            let pending_encode_before = pending_video_toolbox_output_frames;
            let written_frames_before = video_toolbox_output_frames;
            let drain_result = drain_video_toolbox_output_frames(
                &mut video_toolbox_probe,
                writer,
                &mut pending_video_toolbox_output_frames,
                &mut pending_video_toolbox_fifo_frames,
                &mut pending_video_toolbox_output_started_at,
                &mut pending_video_toolbox_fifo_started_at,
                &mut pending_completed_video_toolbox_frame,
                &mut output_queue_capacity_pressure_events,
                &mut video_toolbox_probe_errors,
                &mut video_toolbox_fifo_enqueue_times_ms,
                &mut max_video_toolbox_fifo_enqueue_ms,
                Some(VIDEOTOOLBOX_OUTPUT_DRAIN_MAX_FRAMES_PER_TICK),
            )
            .and_then(|progress| {
                if progress.callback_completions > 0 {
                    last_output_progress_at = Instant::now();
                }
                drain_video_toolbox_fifo_writer_results(
                    writer,
                    &mut pending_video_toolbox_fifo_frames,
                    &mut pending_video_toolbox_fifo_started_at,
                    &mut zero_copy_frames,
                    &mut video_toolbox_output_frames,
                    &mut video_toolbox_output_bytes,
                    &mut video_toolbox_fifo_write_times_ms,
                )
            });
            if pending_video_toolbox_output_frames < pending_encode_before
                || video_toolbox_output_frames > written_frames_before
            {
                last_output_progress_at = Instant::now();
            }
            drain_result.err()
        } else {
            raw_fifo_drain_error
        };
        #[cfg(target_os = "windows")]
        let mut pipeline_error =
            raw_fifo_drain_error.or(media_foundation_startup_poll_error.take());
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        let mut pipeline_error = raw_fifo_drain_error;

        // Plan 218 S3a: a leg that overflowed or a pressured stream queue
        // lowers the stream encoder's bitrate; a clean stretch raises it.
        if let Some(controller) = stream_bitrate.as_mut() {
            let overflows = stream_uplink_overflows
                .as_ref()
                .map_or(0, |counter| counter.load(Ordering::Acquire));
            match controller.observe(Instant::now(), overflows, output_queue_dropped_frames) {
                StreamBitrateAction::Hold | StreamBitrateAction::AtFloor => {}
                StreamBitrateAction::StepDown(kbps) | StreamBitrateAction::StepUp(kbps) => {
                    #[cfg(target_os = "macos")]
                    match video_toolbox_probe.set_stream_bit_rate(kbps) {
                        Ok(()) => tracing::info!(
                            bitrate_kbps = kbps,
                            chosen_kbps = controller.chosen_kbps,
                            overflows,
                            "stream encoder bitrate retuned"
                        ),
                        Err(error) => tracing::warn!(
                            bitrate_kbps = kbps,
                            "stream encoder bitrate change refused: {error:#}"
                        ),
                    }
                    #[cfg(not(target_os = "macos"))]
                    let _ = kbps;
                }
            }
        }

        queue_depth = if video_output.uses_media_foundation() {
            #[cfg(target_os = "windows")]
            {
                media_foundation_encoder
                    .as_ref()
                    .map_or(0, |encoder| encoder.pending_frame_count() as u64)
            }
            #[cfg(not(target_os = "windows"))]
            {
                0
            }
        } else if video_output.uses_video_toolbox() {
            pending_video_toolbox_output_frames.saturating_add(pending_video_toolbox_fifo_frames)
        } else {
            pending_raw_fifo_frames
        };
        observe_output_queue!(queue_depth);
        let admission = if pipeline_error.is_some() {
            EncoderBridgePreEncodeAdmission::Submit
        } else {
            encoder_bridge_progress_aware_pre_encode_admission(
                output_queue_policy,
                queue_depth,
                oldest_output_queue_age!(),
                last_output_progress_at.elapsed(),
                recording_no_progress_timeout,
            )
        };
        // Over-budget is a death sentence only when the output is WEDGED: a
        // downstream stall degrades to latest-wins coalescing and recovers,
        // instead of an over-age sample (2026-07-15 incident) or a two-second
        // host stall (2026-10-01 incident) killing a live session.
        let admission = match admission {
            EncoderBridgePreEncodeAdmission::FailOutput
                if output_queue_policy.role == EncoderBridgeOutputRole::Stream =>
            {
                output_over_budget_since.get_or_insert_with(Instant::now);
                match encoder_bridge_over_budget_escalation(last_output_progress_at.elapsed()) {
                    EncoderBridgeOverBudgetEscalation::Degrade => {
                        EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame
                    }
                    EncoderBridgeOverBudgetEscalation::Fail => {
                        EncoderBridgePreEncodeAdmission::FailOutput
                    }
                }
            }
            EncoderBridgePreEncodeAdmission::FailOutput => {
                // Recording reaches this arm only after the independent
                // no-progress timeout. Do not restart another age/depth grace
                // window: that was the coupling which converted pressure into
                // either premature death or one last overflowing submission.
                EncoderBridgePreEncodeAdmission::FailOutput
            }
            other => {
                if let Some(since) = output_over_budget_since.take()
                    && stream_output_stall_is_notable(since.elapsed())
                {
                    tracing::warn!(
                        role = encoder_bridge_output_role_label(output_queue_policy.role),
                        stall_ms = since.elapsed().as_millis() as u64,
                        queue_depth,
                        "stream output resumed after a stall; no encoded frame was dropped"
                    );
                }
                other
            }
        };
        match admission {
            EncoderBridgePreEncodeAdmission::Submit => {
                if output_pressure_active {
                    output_pressure_active = false;
                    output_pressure_recovery_events =
                        output_pressure_recovery_events.saturating_add(1);
                    tracing::info!(
                        role = encoder_bridge_output_role_label(output_queue_policy.role),
                        queue_depth,
                        recoveries = output_pressure_recovery_events,
                        "encoder output queue recovered after bounded pressure"
                    );
                }
            }
            EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame
            | EncoderBridgePreEncodeAdmission::PauseRecordingFrame => {
                let recording_pause =
                    admission == EncoderBridgePreEncodeAdmission::PauseRecordingFrame;
                output_pressure_active = true;
                output_queue_capacity_pressure_events =
                    output_queue_capacity_pressure_events.saturating_add(1);
                startup_trace.miss_tick();
                if recording_pause {
                    output_pre_encode_skipped_frames =
                        output_pre_encode_skipped_frames.saturating_add(1);
                } else {
                    output_queue_dropped_frames = output_queue_dropped_frames.saturating_add(1);
                    if let Some(trip) = stream_queue_trip(
                        output_queue_policy,
                        queue_depth,
                        oldest_output_queue_age!(),
                    ) {
                        match trip {
                            StreamQueueTrip::Depth => {
                                output_queue_depth_trips =
                                    output_queue_depth_trips.saturating_add(1)
                            }
                            StreamQueueTrip::Age => {
                                output_queue_age_trips = output_queue_age_trips.saturating_add(1)
                            }
                        }
                        output_queue_last_trip = Some(trip);
                    }
                }
                writer_active_times_ms.push(active_started_at.elapsed().as_secs_f64() * 1000.0);
                writer_loop_times_ms.push(loop_started_at.elapsed().as_secs_f64() * 1000.0);
                if window_started_at.elapsed() >= ENCODER_BRIDGE_DIAGNOSTIC_WINDOW {
                    emit_encoder_bridge_diagnostics_from_thread(
                        &diagnostics_tx,
                        session_id.clone(),
                        target_fps,
                        current_runtime_stats!(queue_depth),
                        diagnostics_context,
                        None,
                    );
                    window_started_at = Instant::now();
                    frames_in_window = 0;
                    raw_frames_delivered_in_window = 0;
                    clear_window_samples!();
                }
                // `last_fed_sequence` intentionally does not advance. The next
                // admitted tick asks the latest-wins compositor store for the
                // newest frame and skips every superseded frame before encode.
                // The bridge timing sequence did advance above, so the next
                // MPEG-TS PTS carries an explicit wall-time gap; the maintained
                // final-artifact cadence/freeze gate checks that this remains
                // honest rather than compressing the timeline. For recording,
                // every already-encoded AU remains queued and ordered; only this
                // not-yet-encoded compositor tick is skipped.
                continue;
            }
            EncoderBridgePreEncodeAdmission::FailOutput => {
                output_pressure_active = true;
                output_queue_capacity_pressure_events =
                    output_queue_capacity_pressure_events.saturating_add(1);
                pipeline_error = Some(encoder_bridge_output_pressure_error(
                    output_queue_policy,
                    queue_depth,
                    oldest_output_queue_age!(),
                    last_output_progress_at.elapsed(),
                    recording_no_progress_timeout,
                ));
            }
        }
        let startup_wait_sequence = if last_fed_sequence.is_none() {
            first_frame_wait_sequence
        } else {
            None
        };
        let wait_budget = if startup_wait_sequence.is_some() {
            frame_interval + frame_interval
        } else if std::mem::take(&mut repeats_prime_frame) || tick_plan.skip_fresh_wait {
            // Behind schedule: feed the latest available frame immediately (a
            // repeat if unchanged) so the absolute schedule converges by
            // emitting honest repeats instead of compressing the timeline.
            // The tick after the raw prime can be due before the compositor's
            // next frame: waiting would put every picture a frame ahead of the
            // sound (`raw_prime_timing`).
            Duration::ZERO
        } else {
            compositor_frame_wait_budget(video_output, consecutive_repeated_frames, frame_interval)
        };
        let previous_sequence = last_fed_sequence.or(startup_wait_sequence);
        let iso_content_clock = start_barrier.as_ref().and_then(|_| {
            video_epoch.get().map(|epoch| {
                IsoCompositorContentClock::for_tick(
                    *epoch,
                    sequence,
                    target_fps,
                    next_frame_at,
                    tick_plan.skip_fresh_wait,
                    Instant::now(),
                )
            })
        });
        let compositor_wait_started_at = Instant::now();
        #[cfg(target_os = "windows")]
        let direct_d3d11_frame = direct_d3d11_source
            .as_ref()
            .and_then(PreviewScreenD3D11FrameSource::latest_frame);
        #[cfg(target_os = "windows")]
        let direct_camera_frame = direct_d3d11_camera_overlay
            .as_ref()
            .and_then(|overlay| overlay.source.latest_frame_blocking())
            .map(|(frame, _layout)| frame);
        let mut fed = if initial_frame.is_some() {
            initial_frame.take()
        } else if direct_d3d11_enabled {
            None
        } else {
            match video_output {
                EncoderBridgeVideoOutput::RawYuv420p => next_raw_compositor_frame(
                    frame_store.as_ref(),
                    previous_sequence,
                    wait_budget,
                    byte_len,
                ),
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB
                | EncoderBridgeVideoOutput::VideoToolboxH264MpegTs
                | EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs => {
                    if let Some(clock) = iso_content_clock {
                        let selected = if let Some(member) = iso_member.as_ref() {
                            match poll_iso_completed_batch(
                                member,
                                sequence.saturating_sub(1),
                                clock,
                                &stop,
                                |wait| {
                                    if !wait.is_zero() {
                                        thread::sleep(wait);
                                    }
                                    Instant::now()
                                },
                            ) {
                                Ok(frame) => frame,
                                Err(_) if stop.load(Ordering::Acquire) => break,
                                Err(_)
                                    if !member.active()
                                        && (install_iso_shed_boundary(
                                            Some(member),
                                            graceful_stop_at.as_deref(),
                                            video_epoch.get().copied(),
                                            target_fps,
                                        ) || graceful_stop_at
                                            .as_ref()
                                            .and_then(|at| at.boundary())
                                            .is_some()) =>
                                {
                                    graceful_stop_at
                                        .as_ref()
                                        .and_then(|at| at.retained())
                                        .or_else(|| {
                                            last_iso_frame.as_ref().map(|held| held.frame.clone())
                                        })
                                }
                                Err(error) => {
                                    let error = record_encoder_bridge_terminal_failure(
                                        &terminal_failure,
                                        error,
                                    );
                                    terminal_writer_error.get_or_insert(error);
                                    break;
                                }
                            }
                        } else {
                            poll_iso_compositor_frame(clock, &stop, |wait| {
                                if !wait.is_zero() {
                                    thread::sleep(wait);
                                }
                                (
                                    Instant::now(),
                                    latest_compositor_frame(frame_store.as_ref()),
                                )
                            })
                        };
                        if !selected.as_ref().is_some_and(|frame| clock.accepts(frame)) {
                            iso_content_clock_missed_ticks =
                                iso_content_clock_missed_ticks.saturating_add(1);
                        }
                        selected
                    } else {
                        next_compositor_frame(frame_store.as_ref(), previous_sequence, wait_budget)
                    }
                }
            }
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        if graceful_stop_at.is_some() {
            let boundary = graceful_stop_at.as_ref().and_then(|at| at.boundary());
            if let (Some(boundary), Some(epoch)) = (boundary, video_epoch.get().copied()) {
                // Stop can arrive while this tick sleeps or waits for a frame.
                // Do not encode a new tick after successful terminal coverage.
                match iso_terminal_video_tick(
                    boundary,
                    epoch,
                    target_fps,
                    sequence.saturating_sub(1),
                    last_submitted_video_end,
                    Instant::now(),
                ) {
                    IsoTerminalVideoTick::Complete => break,
                    IsoTerminalVideoTick::Continue => {}
                    tick @ (IsoTerminalVideoTick::TimedOut
                    | IsoTerminalVideoTick::MissingFinalFrame) => {
                        if let Some(error) = end_iso_video_short_of_stop(
                            tick,
                            iso_member.as_ref(),
                            &terminal_failure,
                            boundary,
                            epoch,
                            target_fps,
                            last_submitted_video_end,
                        ) {
                            terminal_writer_error.get_or_insert(error);
                        }
                        break;
                    }
                }
            }
            if fed
                .as_ref()
                .is_some_and(|frame| boundary.is_none_or(|at| frame.captured_at <= at))
            {
                last_iso_frame = fed.clone().map(HeldIsoCompositorFrame::new);
            } else if boundary.is_some() {
                // No future capture may enter the terminal interval. Retain an
                // explicitly held pre-Stop frame, including its native lease.
                fed = graceful_stop_at
                    .as_ref()
                    .and_then(|at| at.retained())
                    .filter(|frame| boundary.is_some_and(|at| frame.captured_at <= at))
                    .or_else(|| {
                        last_iso_frame
                            .as_ref()
                            .filter(|held| boundary.is_some_and(|at| held.frame.captured_at <= at))
                            .map(|held| held.frame.clone())
                    });
                if fed.is_none() {
                    let error = record_encoder_bridge_terminal_failure(
                        &terminal_failure,
                        "ISO terminal video has no retained pre-Stop frame",
                    );
                    terminal_writer_error.get_or_insert(error);
                    break;
                }
            }
        }
        #[cfg(test)]
        if trace_directory.is_some()
            && selection_trace.len() < 4096
            && let Some(frame) = fed.as_ref()
        {
            selection_trace.push(SourceIsoSelectionTiming {
                index: sequence.saturating_sub(1),
                compositor_sequence: frame.sequence,
                pts_seconds: sequence.saturating_sub(1) as f64 / f64::from(target_fps.max(1)),
                captured_ms: test_source_iso_trace_ms(frame.captured_at),
                presented_ms: frame
                    .frame
                    .metadata
                    .presentation_at()
                    .map(test_source_iso_trace_ms),
                epoch_ms: video_epoch.get().copied().map(test_source_iso_trace_ms),
                selected_ms: test_source_iso_trace_ms(Instant::now()),
                content_clock_met: iso_content_clock.map(|clock| clock.accepts(frame)),
                content_target_ms: iso_content_clock
                    .map(|clock| test_source_iso_trace_ms(clock.content_at)),
            });
        }
        compositor_wait_times_ms.push(compositor_wait_started_at.elapsed().as_secs_f64() * 1000.0);
        #[cfg(target_os = "windows")]
        let direct_sequence = direct_d3d11_frame.as_ref().map(|frame| frame.sequence);
        #[cfg(not(target_os = "windows"))]
        let direct_sequence = None;
        let current_sequence = direct_sequence.or_else(|| fed.as_ref().map(|frame| frame.sequence));
        let frame_source = classify_bridge_frame(last_fed_sequence, current_sequence);
        if accounts_session_frames {
            crate::diagnostics::RECORDING_FRAME_ACCOUNTING
                .record_bridge_input(frame_source.accounting_kind());
        }
        match frame_source {
            BridgeFrameSource::SyntheticFallback => {
                synthetic_fallback_frames = synthetic_fallback_frames.saturating_add(1);
                consecutive_repeated_frames = 0;
                if video_output.uses_encoded_h264() {
                    emit_encoder_bridge_diagnostics_from_thread(
                        &diagnostics_tx,
                        session_id.clone(),
                        target_fps,
                        EncoderBridgeRuntimeStats {
                            queue_depth,
                            output_queue_high_water_frames,
                            output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
                            output_queue_oldest_frame_age_high_water_ms,
                            output_last_progress_age_ms: Some(
                                last_output_progress_at.elapsed().as_millis() as u64,
                            ),
                            output_queue_capacity_pressure_events,
                            output_pressure_recovery_events,
                            output_queue_dropped_frames,
                            output_pre_encode_skipped_frames,
                            video_toolbox_pending_encode_frames:
                                pending_video_toolbox_output_frames,
                            video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
                            encoded_access_unit_dropped_frames,
                            input_fps: current_input_fps!(),
                            dropped_frames: 0,
                            encoder_speed: None,
                            repeated_fed_frames,
                            repeated_frame_bursts,
                            max_repeated_frame_run,
                            synthetic_fallback_frames,
                            source_to_encode_age_ms: max_source_to_encode_age_ms,
                            source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
                            repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
                            repeated_frame_age_max_ms: max_repeated_frame_age_ms,
                            metal_target_frames,
                            raw_video_copied_frames,
                            metal_target_copied_frames,
                            metal_target_handle_frames,
                            zero_copy_frames,
                            video_toolbox_probe_frames,
                            video_toolbox_probe_bytes,
                            video_toolbox_probe_errors,
                            video_toolbox_output_frames,
                            video_toolbox_output_bytes,
                            video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
                            compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
                            video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
                            raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
                            video_toolbox_fifo_write_p95_ms: p95_ms(
                                &video_toolbox_fifo_write_times_ms,
                            ),
                            video_toolbox_fifo_enqueue_p95_ms: p95_ms(
                                &video_toolbox_fifo_enqueue_times_ms,
                            ),
                            video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
                            writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
                            writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
                            writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                            deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                            deadline_lag_max_ms: max_deadline_lag_ms,
                            late_deadline_ticks,
                            schedule_skipped_ms,
                            encoded_output_window_kbps: encoded_window_kbps(
                                video_toolbox_output_bytes,
                                window_started_bytes,
                                window_started_at,
                            ),
                            output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
                            output_queue_depth_trips,
                            output_queue_age_trips,
                            output_queue_last_trip,
                            stream_bitrate_kbps: stream_bitrate
                                .as_ref()
                                .map(StreamBitrateController::current_kbps),
                            stream_bitrate_chosen_kbps: stream_bitrate
                                .as_ref()
                                .map(|controller| controller.chosen_kbps),
                            stream_uplink_overflows: stream_uplink_overflows
                                .as_ref()
                                .map_or(0, |counter| counter.load(Ordering::Acquire)),
                        },
                        diagnostics_context,
                        Some(
                            "VideoToolbox encoder bridge had no compositor frame to encode"
                                .to_string(),
                        ),
                    );
                    break;
                }
            }
            BridgeFrameSource::Repeated => {
                if consecutive_repeated_frames == 0 {
                    repeated_frame_bursts = repeated_frame_bursts.saturating_add(1);
                }
                startup_trace.miss_tick();
                repeated_fed_frames = repeated_fed_frames.saturating_add(1);
                consecutive_repeated_frames = consecutive_repeated_frames.saturating_add(1);
                max_repeated_frame_run = max_repeated_frame_run.max(consecutive_repeated_frames);
            }
            BridgeFrameSource::Fresh => {
                consecutive_repeated_frames = 0;
            }
        }
        #[cfg(target_os = "windows")]
        let direct_frame_metadata = direct_d3d11_frame.as_ref().map(|frame| {
            (
                frame.sequence,
                frame.captured_at,
                frame.captured_at.elapsed().as_millis() as u64,
            )
        });
        #[cfg(not(target_os = "windows"))]
        let direct_frame_metadata: Option<(u64, Instant, u64)> = None;
        let frame_metadata = direct_frame_metadata.or_else(|| {
            fed.as_ref()
                .map(|frame| (frame.sequence, frame.captured_at, frame.age_ms))
        });
        if let Some((frame_sequence, captured_at, frame_age_ms)) = frame_metadata {
            if last_fed_sequence.is_none() {
                // First video content of the session: audio before the epoch is
                // pre-roll. A direct D3D11 frame is presented as it is fed.
                let fed_at = Instant::now();
                let presented_at = fed
                    .as_ref()
                    .and_then(|frame| frame.frame.metadata.presentation_at())
                    .unwrap_or(fed_at);
                startup_trace.stamp_at(RecordingStartPhase::BridgeFirstFrame, fed_at);
                let epoch = recording_epoch(captured_at, presented_at, frame_interval);
                if video_epoch.set(epoch).is_ok() {
                    tracing::info!(
                        source_age_ms = frame_age_ms,
                        presentation_age_ms =
                            fed_at.saturating_duration_since(presented_at).as_millis() as u64,
                        epoch_age_ms = fed_at.saturating_duration_since(epoch).as_millis() as u64,
                        "Recording audio epoch established from first video presentation"
                    );
                }
                // No-op for outputs that already signalled at startup. Media
                // Foundation waits for its first access unit in the FIFO.
                if !video_output.uses_media_foundation() {
                    signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
                }
            }
            last_fed_sequence = Some(frame_sequence);
            max_source_to_encode_age_ms =
                Some(max_source_to_encode_age_ms.map_or(frame_age_ms, |age| age.max(frame_age_ms)));
            source_to_encode_age_times_ms.push(frame_age_ms as f64);
            if frame_source == BridgeFrameSource::Repeated {
                repeated_frame_age_times_ms.push(frame_age_ms as f64);
                max_repeated_frame_age_ms = Some(
                    max_repeated_frame_age_ms.map_or(frame_age_ms, |age| age.max(frame_age_ms)),
                );
            }
        }
        #[cfg(target_os = "macos")]
        let wrote_metal_target_frame = fed
            .as_ref()
            .is_some_and(|frame| frame.has_metal_iosurface_target);
        #[cfg(target_os = "macos")]
        let wrote_metal_target_handle = fed
            .as_ref()
            .is_some_and(|frame| frame.has_metal_export_handle);
        #[cfg(target_os = "macos")]
        if matches!(video_output, EncoderBridgeVideoOutput::RawYuv420p)
            && let Some(frame) = fed.as_ref()
        {
            match video_toolbox_probe.encode_frame(frame, sequence.saturating_sub(1)) {
                VideoToolboxProbeOutcome::Encoded { frame } => {
                    video_toolbox_probe_frames = video_toolbox_probe_frames.saturating_add(1);
                    video_toolbox_probe_bytes =
                        video_toolbox_probe_bytes.saturating_add(frame.bytes.len() as u64);
                }
                VideoToolboxProbeOutcome::Failed => {
                    video_toolbox_probe_errors = video_toolbox_probe_errors.saturating_add(1);
                }
                VideoToolboxProbeOutcome::Disabled
                | VideoToolboxProbeOutcome::NoTarget
                | VideoToolboxProbeOutcome::Submitted => {}
            }
        }

        queue_depth = if video_output.uses_media_foundation() {
            #[cfg(target_os = "windows")]
            {
                media_foundation_encoder
                    .as_ref()
                    .map_or(0, |encoder| encoder.pending_frame_count() as u64)
            }
            #[cfg(not(target_os = "windows"))]
            {
                0
            }
        } else if video_output.uses_video_toolbox() {
            pending_video_toolbox_output_frames.saturating_add(pending_video_toolbox_fifo_frames)
        } else {
            pending_raw_fifo_frames
        };
        let output_frames_before_write = video_toolbox_output_frames;
        let write_result = if let Some(error) = pipeline_error {
            Err(error)
        } else {
            match video_output {
                EncoderBridgeVideoOutput::RawYuv420p => {
                    let submitted_at = Instant::now();
                    let queued_frame = match fed.as_ref() {
                        Some(frame) => QueuedRawVideoFrame::compositor(frame),
                        None => {
                            let frame = source.render(sequence, width, height);
                            let mut bytes = take_recycled_synthetic_buffer(
                                &mut recycled_synthetic_buffer,
                                byte_len,
                            );
                            render_synthetic_yuv420p_frame(&frame, &mut bytes);
                            QueuedRawVideoFrame::synthetic(bytes)
                        }
                    };
                    match raw_fifo_writer
                        .as_ref()
                        .expect("raw encoder bridge FIFO writer must be running")
                        .enqueue(queued_frame, &mut output_queue_capacity_pressure_events)
                    {
                        Ok(RawVideoFifoEnqueueOutcome::Enqueued) => {
                            pending_raw_fifo_frames = pending_raw_fifo_frames.saturating_add(1);
                            pending_raw_fifo_started_at.push_back(submitted_at);
                            Ok(())
                        }
                        Ok(RawVideoFifoEnqueueOutcome::Coalesced(frame)) => {
                            output_queue_dropped_frames =
                                output_queue_dropped_frames.saturating_add(1);
                            // The one-slot mailbox retained the new latest frame
                            // and returned the superseded pending frame. Keep the
                            // age queue aligned with that replacement so health
                            // reports the frame the writer will actually consume.
                            if let Some(pending_started_at) = pending_raw_fifo_started_at.back_mut()
                            {
                                *pending_started_at = submitted_at;
                            }
                            retain_recycled_synthetic_buffer(
                                &mut recycled_synthetic_buffer,
                                frame.into_synthetic_buffer(),
                            );
                            Ok(())
                        }
                        Err(error) => Err(error),
                    }
                }
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB
                | EncoderBridgeVideoOutput::VideoToolboxH264MpegTs => {
                    #[cfg(target_os = "macos")]
                    {
                        match fed.as_ref() {
                            Some(frame) => {
                                let encode_started_at = Instant::now();
                                match video_toolbox_probe
                                    .submit_output_frame(frame, sequence.saturating_sub(1))
                                {
                                    VideoToolboxProbeOutcome::Submitted => {
                                        last_submitted_video_end = sequence;
                                        let encode_ms =
                                            encode_started_at.elapsed().as_millis() as u64;
                                        video_toolbox_submit_times_ms.push(
                                            encode_started_at.elapsed().as_secs_f64() * 1000.0,
                                        );
                                        max_video_toolbox_output_encode_ms = Some(
                                            max_video_toolbox_output_encode_ms
                                                .map_or(encode_ms, |current| {
                                                    current.max(encode_ms)
                                                }),
                                        );
                                        pending_video_toolbox_output_frames =
                                            pending_video_toolbox_output_frames.saturating_add(1);
                                        pending_video_toolbox_output_started_at
                                            .insert(sequence.saturating_sub(1), encode_started_at);
                                        if wrote_metal_target_frame {
                                            metal_target_frames =
                                                metal_target_frames.saturating_add(1);
                                        }
                                        if wrote_metal_target_handle {
                                            metal_target_handle_frames =
                                                metal_target_handle_frames.saturating_add(1);
                                        }
                                        Ok(())
                                    }
                                    VideoToolboxProbeOutcome::Failed => {
                                        video_toolbox_probe_errors =
                                            video_toolbox_probe_errors.saturating_add(1);
                                        Err(io::Error::other(
                                            "VideoToolbox encoder bridge failed to encode retained target",
                                        ))
                                    }
                                    VideoToolboxProbeOutcome::Disabled
                                    | VideoToolboxProbeOutcome::NoTarget
                                    | VideoToolboxProbeOutcome::Encoded { .. } => {
                                        Err(io::Error::other(
                                            "VideoToolbox encoder bridge had no retained target",
                                        ))
                                    }
                                }
                            }
                            None => Err(io::Error::other(
                                "VideoToolbox encoder bridge had no compositor frame",
                            )),
                        }
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        Err(io::Error::other(
                            "VideoToolbox encoder bridge output is only available on macOS",
                        ))
                    }
                }
                EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs => {
                    #[cfg(target_os = "windows")]
                    {
                        match (direct_d3d11_frame.as_ref(), fed.as_ref()) {
                            (Some(frame), _) => {
                                let encode_started_at = Instant::now();
                                let texture = frame.source_d3d11_texture.as_ref().ok_or_else(|| {
                                    io::Error::other(
                                        "direct D3D11 recording frame lost its retained texture",
                                    )
                                });
                                let overlay = direct_d3d11_camera_overlay
                                    .as_ref()
                                    .zip(direct_camera_frame.as_ref())
                                    .map(|(config, camera_frame)| {
                                        let look = config
                                            .compositor
                                            .try_lock()
                                            .ok()
                                            .and_then(|runtime| {
                                                runtime
                                                    .status
                                                    .scene_layout
                                                    .as_ref()
                                                    .map(|layout| layout.camera_look)
                                            })
                                            .or(direct_camera_overlay_look)
                                            .unwrap_or(config.camera_look);
                                        if direct_camera_overlay_sequence
                                            != Some(camera_frame.sequence)
                                            || direct_camera_overlay_look != Some(look)
                                        {
                                            if !render_camera_overlay_bgra(
                                                &camera_frame.bytes,
                                                camera_frame.width,
                                                camera_frame.height,
                                                config.destination.width,
                                                config.destination.height,
                                                config.crop,
                                                config.contain,
                                                config.pan,
                                                config.mirror_x,
                                                config.mask,
                                                look,
                                                &mut direct_camera_overlay_bytes,
                                            ) {
                                                return Err(io::Error::other(
                                                    "could not render direct D3D11 camera overlay",
                                                ));
                                            }
                                            direct_camera_overlay_sequence =
                                                Some(camera_frame.sequence);
                                            direct_camera_overlay_look = Some(look);
                                            direct_camera_overlay_revision =
                                                direct_camera_overlay_revision.wrapping_add(1);
                                        }
                                        Ok(D3D11BgraOverlay {
                                            bytes: &direct_camera_overlay_bytes,
                                            width: config.destination.width,
                                            height: config.destination.height,
                                            sequence: direct_camera_overlay_revision,
                                            destination: config.destination,
                                        })
                                    })
                                    .transpose();
                                match texture.and_then(|texture| {
                                    let overlay = overlay?;
                                    media_foundation_encoder
                                        .as_mut()
                                        .expect("Media Foundation encoder must be prepared")
                                        .encode_d3d11_texture_with_overlay(
                                            texture,
                                            overlay.as_ref(),
                                            sequence.saturating_sub(1),
                                        )
                                        .map_err(|error| io::Error::other(error.to_string()))
                                }) {
                                    Ok(frames) => {
                                        let encode_elapsed = encode_started_at.elapsed();
                                        video_toolbox_submit_times_ms
                                            .push(encode_elapsed.as_secs_f64() * 1000.0);
                                        let encode_ms = encode_elapsed.as_millis() as u64;
                                        max_video_toolbox_output_encode_ms = Some(
                                            max_video_toolbox_output_encode_ms
                                                .map_or(encode_ms, |current| {
                                                    current.max(encode_ms)
                                                }),
                                        );
                                        write_media_foundation_frames(
                                            frames,
                                            media_foundation_fifo
                                                .as_mut()
                                                .expect("Media Foundation FIFO must be prepared"),
                                            media_foundation_ts_writer.as_mut().expect(
                                                "Media Foundation MPEG-TS writer must be prepared",
                                            ),
                                            &stop,
                                            &mut zero_copy_frames,
                                            &mut video_toolbox_output_frames,
                                            &mut video_toolbox_output_bytes,
                                            &mut video_toolbox_fifo_write_times_ms,
                                            |_| {},
                                        )
                                    }
                                    Err(error) => Err(error),
                                }
                            }
                            (None, Some(frame)) => {
                                let encode_started_at = Instant::now();
                                let encoder = media_foundation_encoder
                                    .as_mut()
                                    .expect("Media Foundation encoder must be prepared");
                                let skipped_before = encoder.input_credit_timeouts();
                                match encoder
                                    .encode_frame(&frame.frame.bytes, sequence.saturating_sub(1))
                                {
                                    Ok(frames) => {
                                        // #1631: the ISO Stop drain counts
                                        // ticks the encoder accepted, as
                                        // VideoToolbox's `Submitted` does.
                                        // `Ok` with no input credit is a
                                        // skipped frame, not a submitted one.
                                        if encoder.input_credit_timeouts() == skipped_before {
                                            last_submitted_video_end = sequence;
                                        }
                                        let encode_elapsed = encode_started_at.elapsed();
                                        video_toolbox_submit_times_ms
                                            .push(encode_elapsed.as_secs_f64() * 1000.0);
                                        let encode_ms = encode_elapsed.as_millis() as u64;
                                        max_video_toolbox_output_encode_ms = Some(
                                            max_video_toolbox_output_encode_ms
                                                .map_or(encode_ms, |current| {
                                                    current.max(encode_ms)
                                                }),
                                        );
                                        write_media_foundation_frames(
                                            frames,
                                            media_foundation_fifo
                                                .as_mut()
                                                .expect("Media Foundation FIFO must be prepared"),
                                            media_foundation_ts_writer.as_mut().expect(
                                                "Media Foundation MPEG-TS writer must be prepared",
                                            ),
                                            &stop,
                                            &mut zero_copy_frames,
                                            &mut video_toolbox_output_frames,
                                            &mut video_toolbox_output_bytes,
                                            &mut video_toolbox_fifo_write_times_ms,
                                            |_| {},
                                        )
                                    }
                                    Err(error) => Err(io::Error::other(error.to_string())),
                                }
                            }
                            (None, None) => Err(io::Error::other(
                                "Media Foundation encoder bridge had no compositor frame",
                            )),
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        Err(io::Error::other(
                            "Media Foundation encoder bridge output is only available on Windows",
                        ))
                    }
                }
            }
        };
        if write_result.is_ok() && video_toolbox_output_frames > output_frames_before_write {
            last_output_progress_at = Instant::now();
            if video_output.uses_media_foundation() {
                // #1068: the first access unit reached FFmpeg's FIFO. Later
                // writes find the sender already taken.
                #[cfg(target_os = "windows")]
                if startup_ready_tx.is_some()
                    && let Some(encoder) = media_foundation_encoder.as_mut()
                {
                    stamp_media_foundation_startup_steps(&startup_trace, encoder);
                }
                signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
            }
        }
        if let Err(error) = write_result {
            // A closed downstream (EPIPE/EOF: FFmpeg exited or was stopped)
            // is not this bridge's verdict — the process exit status decides
            // the session outcome. Recording it as terminal made a STREAM
            // death condemn a healthy recording: the stream writer died, the
            // shared FFmpeg exited cleanly, and the recording writer's EPIPE
            // was then indistinguishable from a real encoder failure.
            let error = drain_state.record_main_loop_error(
                &terminal_failure,
                output_queue_policy.role,
                &error,
            );
            terminal_writer_error = Some(error.clone());
            // Before the first access unit, a waiting session start gets
            // this error instead of a generic "stopped before ready".
            signal_encoder_bridge_startup(&mut startup_ready_tx, Err(error.clone()));
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                EncoderBridgeRuntimeStats {
                    queue_depth,
                    output_queue_high_water_frames,
                    output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
                    output_queue_oldest_frame_age_high_water_ms,
                    output_last_progress_age_ms: Some(
                        last_output_progress_at.elapsed().as_millis() as u64,
                    ),
                    output_queue_capacity_pressure_events,
                    output_pressure_recovery_events,
                    output_queue_dropped_frames,
                    output_pre_encode_skipped_frames,
                    video_toolbox_pending_encode_frames: pending_video_toolbox_output_frames,
                    video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
                    encoded_access_unit_dropped_frames,
                    input_fps: current_input_fps!(),
                    dropped_frames: 0,
                    encoder_speed: None,
                    repeated_fed_frames,
                    repeated_frame_bursts,
                    max_repeated_frame_run,
                    synthetic_fallback_frames,
                    source_to_encode_age_ms: max_source_to_encode_age_ms,
                    source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
                    repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
                    repeated_frame_age_max_ms: max_repeated_frame_age_ms,
                    metal_target_frames,
                    raw_video_copied_frames,
                    metal_target_copied_frames,
                    metal_target_handle_frames,
                    zero_copy_frames,
                    video_toolbox_probe_frames,
                    video_toolbox_probe_bytes,
                    video_toolbox_probe_errors,
                    video_toolbox_output_frames,
                    video_toolbox_output_bytes,
                    video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
                    compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
                    video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
                    raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
                    video_toolbox_fifo_write_p95_ms: p95_ms(&video_toolbox_fifo_write_times_ms),
                    video_toolbox_fifo_enqueue_p95_ms: p95_ms(&video_toolbox_fifo_enqueue_times_ms),
                    video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
                    writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
                    writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
                    writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                    deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                    deadline_lag_max_ms: max_deadline_lag_ms,
                    late_deadline_ticks,
                    schedule_skipped_ms,
                    encoded_output_window_kbps: encoded_window_kbps(
                        video_toolbox_output_bytes,
                        window_started_bytes,
                        window_started_at,
                    ),
                    output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
                    output_queue_depth_trips,
                    output_queue_age_trips,
                    output_queue_last_trip,
                    stream_bitrate_kbps: stream_bitrate
                        .as_ref()
                        .map(StreamBitrateController::current_kbps),
                    stream_bitrate_chosen_kbps: stream_bitrate
                        .as_ref()
                        .map(|controller| controller.chosen_kbps),
                    stream_uplink_overflows: stream_uplink_overflows
                        .as_ref()
                        .map_or(0, |counter| counter.load(Ordering::Acquire)),
                },
                diagnostics_context,
                Some(error),
            );
            break;
        }
        #[cfg(target_os = "macos")]
        if video_output.uses_video_toolbox()
            && let Err(error) = drain_video_toolbox_output_frames(
                &mut video_toolbox_probe,
                video_toolbox_fifo_writer
                    .as_mut()
                    .expect("VideoToolbox FIFO writer must be running"),
                &mut pending_video_toolbox_output_frames,
                &mut pending_video_toolbox_fifo_frames,
                &mut pending_video_toolbox_output_started_at,
                &mut pending_video_toolbox_fifo_started_at,
                &mut pending_completed_video_toolbox_frame,
                &mut output_queue_capacity_pressure_events,
                &mut video_toolbox_probe_errors,
                &mut video_toolbox_fifo_enqueue_times_ms,
                &mut max_video_toolbox_fifo_enqueue_ms,
                Some(VIDEOTOOLBOX_OUTPUT_DRAIN_MAX_FRAMES_PER_TICK),
            )
            .and_then(|progress| {
                if progress.callback_completions > 0 {
                    last_output_progress_at = Instant::now();
                }
                let written_frames_before = video_toolbox_output_frames;
                let result = drain_video_toolbox_fifo_writer_results(
                    video_toolbox_fifo_writer
                        .as_mut()
                        .expect("VideoToolbox FIFO writer must be running"),
                    &mut pending_video_toolbox_fifo_frames,
                    &mut pending_video_toolbox_fifo_started_at,
                    &mut zero_copy_frames,
                    &mut video_toolbox_output_frames,
                    &mut video_toolbox_output_bytes,
                    &mut video_toolbox_fifo_write_times_ms,
                );
                if video_toolbox_output_frames > written_frames_before {
                    last_output_progress_at = Instant::now();
                }
                result
            })
        {
            let error = drain_state.record_video_toolbox_loop_error(
                &terminal_failure,
                output_queue_policy.role,
                &error,
            );
            terminal_writer_error = Some(error.clone());
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                EncoderBridgeRuntimeStats {
                    queue_depth: pending_video_toolbox_output_frames
                        .saturating_add(pending_video_toolbox_fifo_frames),
                    output_queue_high_water_frames,
                    output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
                    output_queue_oldest_frame_age_high_water_ms,
                    output_last_progress_age_ms: Some(
                        last_output_progress_at.elapsed().as_millis() as u64,
                    ),
                    output_queue_capacity_pressure_events,
                    output_pressure_recovery_events,
                    output_queue_dropped_frames,
                    output_pre_encode_skipped_frames,
                    video_toolbox_pending_encode_frames: pending_video_toolbox_output_frames,
                    video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
                    encoded_access_unit_dropped_frames,
                    input_fps: current_input_fps!(),
                    dropped_frames: 0,
                    encoder_speed: None,
                    repeated_fed_frames,
                    repeated_frame_bursts,
                    max_repeated_frame_run,
                    synthetic_fallback_frames,
                    source_to_encode_age_ms: max_source_to_encode_age_ms,
                    source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
                    repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
                    repeated_frame_age_max_ms: max_repeated_frame_age_ms,
                    metal_target_frames,
                    raw_video_copied_frames,
                    metal_target_copied_frames,
                    metal_target_handle_frames,
                    zero_copy_frames,
                    video_toolbox_probe_frames,
                    video_toolbox_probe_bytes,
                    video_toolbox_probe_errors,
                    video_toolbox_output_frames,
                    video_toolbox_output_bytes,
                    video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
                    compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
                    video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
                    raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
                    video_toolbox_fifo_write_p95_ms: p95_ms(&video_toolbox_fifo_write_times_ms),
                    video_toolbox_fifo_enqueue_p95_ms: p95_ms(&video_toolbox_fifo_enqueue_times_ms),
                    video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
                    writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
                    writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
                    writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                    deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                    deadline_lag_max_ms: max_deadline_lag_ms,
                    late_deadline_ticks,
                    schedule_skipped_ms,
                    encoded_output_window_kbps: encoded_window_kbps(
                        video_toolbox_output_bytes,
                        window_started_bytes,
                        window_started_at,
                    ),
                    output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
                    output_queue_depth_trips,
                    output_queue_age_trips,
                    output_queue_last_trip,
                    stream_bitrate_kbps: stream_bitrate
                        .as_ref()
                        .map(StreamBitrateController::current_kbps),
                    stream_bitrate_chosen_kbps: stream_bitrate
                        .as_ref()
                        .map(|controller| controller.chosen_kbps),
                    stream_uplink_overflows: stream_uplink_overflows
                        .as_ref()
                        .map_or(0, |counter| counter.load(Ordering::Acquire)),
                },
                diagnostics_context,
                Some(error),
            );
            break;
        }
        if let Some(writer) = raw_fifo_writer.as_mut() {
            let written_before = raw_video_copied_frames;
            if let Err(error) = drain_raw_video_fifo_writer_results(
                writer,
                &mut pending_raw_fifo_frames,
                &mut pending_raw_fifo_started_at,
                &mut recycled_synthetic_buffer,
                &mut raw_video_copied_frames,
                &mut raw_frames_delivered_in_window,
                &mut metal_target_frames,
                &mut metal_target_copied_frames,
                &mut metal_target_handle_frames,
                &mut raw_video_fifo_write_times_ms,
            ) {
                let error = if io_error_is_downstream_closed(&error) {
                    format!(
                        "{} raw-video encoder output ended: downstream closed ({error})",
                        encoder_bridge_output_role_label(output_queue_policy.role)
                    )
                } else {
                    record_encoder_bridge_terminal_failure(
                        &terminal_failure,
                        format!(
                            "{} raw-video encoder output stopped: {error}",
                            encoder_bridge_output_role_label(output_queue_policy.role)
                        ),
                    )
                };
                terminal_writer_error = Some(error.clone());
                emit_encoder_bridge_diagnostics_from_thread(
                    &diagnostics_tx,
                    session_id.clone(),
                    target_fps,
                    current_runtime_stats!(pending_raw_fifo_frames),
                    diagnostics_context,
                    Some(error),
                );
                break;
            }
            if raw_video_copied_frames > written_before {
                last_output_progress_at = Instant::now();
            }
        }
        queue_depth = if video_output.uses_media_foundation() {
            #[cfg(target_os = "windows")]
            {
                media_foundation_encoder
                    .as_ref()
                    .map_or(0, |encoder| encoder.pending_frame_count() as u64)
            }
            #[cfg(not(target_os = "windows"))]
            {
                0
            }
        } else if video_output.uses_video_toolbox() {
            pending_video_toolbox_output_frames.saturating_add(pending_video_toolbox_fifo_frames)
        } else {
            pending_raw_fifo_frames
        };
        writer_active_times_ms.push(active_started_at.elapsed().as_secs_f64() * 1000.0);
        writer_loop_times_ms.push(loop_started_at.elapsed().as_secs_f64() * 1000.0);
        // Plan 026: the schedule is absolute — no re-anchor. A tick that
        // overruns starts the next iteration behind, which zeroes the
        // fresh-frame wait (above) and converges with repeats; wall time is
        // never silently dropped from the video timeline.
        frames_in_window = frames_in_window.saturating_add(1);
        if startup_wait_sequence.is_some() {
            next_frame_at = Instant::now() + frame_interval;
            first_frame_wait_sequence = None;
        }

        if window_started_at.elapsed() >= ENCODER_BRIDGE_DIAGNOSTIC_WINDOW {
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                EncoderBridgeRuntimeStats {
                    queue_depth,
                    output_queue_high_water_frames,
                    output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
                    output_queue_oldest_frame_age_high_water_ms,
                    output_last_progress_age_ms: Some(
                        last_output_progress_at.elapsed().as_millis() as u64,
                    ),
                    output_queue_capacity_pressure_events,
                    output_pressure_recovery_events,
                    output_queue_dropped_frames,
                    output_pre_encode_skipped_frames,
                    video_toolbox_pending_encode_frames: pending_video_toolbox_output_frames,
                    video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
                    encoded_access_unit_dropped_frames,
                    input_fps: current_input_fps!(),
                    dropped_frames: 0,
                    encoder_speed: None,
                    repeated_fed_frames,
                    repeated_frame_bursts,
                    max_repeated_frame_run,
                    synthetic_fallback_frames,
                    source_to_encode_age_ms: max_source_to_encode_age_ms,
                    source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
                    repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
                    repeated_frame_age_max_ms: max_repeated_frame_age_ms,
                    metal_target_frames,
                    raw_video_copied_frames,
                    metal_target_copied_frames,
                    metal_target_handle_frames,
                    zero_copy_frames,
                    video_toolbox_probe_frames,
                    video_toolbox_probe_bytes,
                    video_toolbox_probe_errors,
                    video_toolbox_output_frames,
                    video_toolbox_output_bytes,
                    video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
                    compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
                    video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
                    raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
                    video_toolbox_fifo_write_p95_ms: p95_ms(&video_toolbox_fifo_write_times_ms),
                    video_toolbox_fifo_enqueue_p95_ms: p95_ms(&video_toolbox_fifo_enqueue_times_ms),
                    video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
                    writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
                    writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
                    writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                    deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                    deadline_lag_max_ms: max_deadline_lag_ms,
                    late_deadline_ticks,
                    schedule_skipped_ms,
                    encoded_output_window_kbps: encoded_window_kbps(
                        video_toolbox_output_bytes,
                        window_started_bytes,
                        window_started_at,
                    ),
                    output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
                    output_queue_depth_trips,
                    output_queue_age_trips,
                    output_queue_last_trip,
                    stream_bitrate_kbps: stream_bitrate
                        .as_ref()
                        .map(StreamBitrateController::current_kbps),
                    stream_bitrate_chosen_kbps: stream_bitrate
                        .as_ref()
                        .map(|controller| controller.chosen_kbps),
                    stream_uplink_overflows: stream_uplink_overflows
                        .as_ref()
                        .map_or(0, |counter| counter.load(Ordering::Acquire)),
                },
                diagnostics_context,
                None,
            );
            window_started_at = Instant::now();
            frames_in_window = 0;
            raw_frames_delivered_in_window = 0;
            clear_window_samples!();
        }
    }

    #[cfg(test)]
    if let Some(directory) = trace_directory {
        let name = fifo_path.file_name().unwrap_or_default().to_string_lossy();
        if let Err(error) = std::fs::write(
            directory.join(format!("bridge-timing-{name}.json")),
            serde_json::to_vec_pretty(&selection_trace).unwrap(),
        ) {
            tracing::warn!(%error, "could not persist source ISO runtime timing evidence");
        }
    }
    if iso_content_clock_missed_ticks > 0 {
        tracing::warn!(
            session_id,
            fifo = %fifo_path.display(),
            missed_ticks = iso_content_clock_missed_ticks,
            "ISO content clock deadlines used held frames without shifting the output timeline"
        );
    }

    #[cfg(target_os = "macos")]
    if video_output.uses_encoded_h264() {
        if let Err(error) = video_toolbox_probe.complete_pending() {
            video_toolbox_probe_errors = video_toolbox_probe_errors.saturating_add(1);
            let error = record_encoder_bridge_terminal_failure(
                &terminal_failure,
                format!(
                    "{} encoder final drain failed while completing VideoToolbox frames: {error}",
                    encoder_bridge_output_role_label(output_queue_policy.role),
                ),
            );
            terminal_writer_error.get_or_insert(error);
        }
        let drain_started_at = Instant::now();
        while (pending_video_toolbox_output_frames > 0 || pending_video_toolbox_fifo_frames > 0)
            && drain_started_at.elapsed() < Duration::from_secs(2)
        {
            let writer = video_toolbox_fifo_writer
                .as_mut()
                .expect("VideoToolbox FIFO writer must be running");
            let drain_result = drain_video_toolbox_output_frames(
                &mut video_toolbox_probe,
                writer,
                &mut pending_video_toolbox_output_frames,
                &mut pending_video_toolbox_fifo_frames,
                &mut pending_video_toolbox_output_started_at,
                &mut pending_video_toolbox_fifo_started_at,
                &mut pending_completed_video_toolbox_frame,
                &mut output_queue_capacity_pressure_events,
                &mut video_toolbox_probe_errors,
                &mut video_toolbox_fifo_enqueue_times_ms,
                &mut max_video_toolbox_fifo_enqueue_ms,
                None,
            )
            .and_then(|_progress| {
                drain_video_toolbox_fifo_writer_results(
                    writer,
                    &mut pending_video_toolbox_fifo_frames,
                    &mut pending_video_toolbox_fifo_started_at,
                    &mut zero_copy_frames,
                    &mut video_toolbox_output_frames,
                    &mut video_toolbox_output_bytes,
                    &mut video_toolbox_fifo_write_times_ms,
                )
            });
            if let Err(error) = drain_result {
                if !drain_state.observe_error(&error) {
                    let error = record_encoder_bridge_terminal_failure(
                        &terminal_failure,
                        format!(
                            "{} encoder final drain failed: {error}",
                            encoder_bridge_output_role_label(output_queue_policy.role),
                        ),
                    );
                    terminal_writer_error.get_or_insert(error);
                }
                break;
            }
            if pending_video_toolbox_output_frames > 0 || pending_video_toolbox_fifo_frames > 0 {
                thread::sleep(Duration::from_millis(2));
            }
        }
        if drain_state.pending_timeout_is_terminal(
            pending_video_toolbox_output_frames,
            pending_video_toolbox_fifo_frames,
        ) {
            let error = record_encoder_bridge_terminal_failure(
                &terminal_failure,
                format!(
                    "{} encoder final drain timed out with {} VideoToolbox frame(s) and {} FIFO frame(s) pending",
                    encoder_bridge_output_role_label(output_queue_policy.role),
                    pending_video_toolbox_output_frames,
                    pending_video_toolbox_fifo_frames,
                ),
            );
            terminal_writer_error.get_or_insert(error);
        }
        if let Some(writer) = video_toolbox_fifo_writer.as_mut() {
            writer.close_and_join();
            if let Err(error) = drain_video_toolbox_fifo_writer_results(
                writer,
                &mut pending_video_toolbox_fifo_frames,
                &mut pending_video_toolbox_fifo_started_at,
                &mut zero_copy_frames,
                &mut video_toolbox_output_frames,
                &mut video_toolbox_output_bytes,
                &mut video_toolbox_fifo_write_times_ms,
            ) && !io_error_is_downstream_closed(&error)
            {
                let error = record_encoder_bridge_terminal_failure(
                    &terminal_failure,
                    format!(
                        "{} encoder FIFO final drain failed: {error}",
                        encoder_bridge_output_role_label(output_queue_policy.role),
                    ),
                );
                terminal_writer_error.get_or_insert(error);
            }
        }
        queue_depth =
            pending_video_toolbox_output_frames.saturating_add(pending_video_toolbox_fifo_frames);
    }

    #[cfg(target_os = "windows")]
    if video_output.uses_media_foundation()
        && let (Some(encoder), Some(fifo), Some(ts_writer)) = (
            media_foundation_encoder.as_mut(),
            media_foundation_fifo.as_mut(),
            media_foundation_ts_writer.as_mut(),
        )
    {
        // #1074: FFmpeg sees the video EOF only when this thread closes the
        // pipe after the drain, so after Stop the drain must end well inside
        // Stop's TERM fallback, or a stuck encoder costs the whole take.
        let stop_requested_now = || {
            stop.load(Ordering::Relaxed)
                || stop_catch_up.as_ref().is_some_and(|at| at.get().is_some())
                || graceful_stop_at
                    .as_ref()
                    .and_then(|at| at.boundary())
                    .is_some()
        };
        let stop_requested = stop_requested_now();
        let drain_timeout =
            media_foundation_writer_drain_timeout(stop_requested, MEDIA_FOUNDATION_DRAIN_TIMEOUT);
        // A Stop that lands mid-drain must bound the drain too, or a drain
        // an encoder error started holds the full 5 s past Stop's fallback.
        let mut late_stop_at: Option<Instant> = None;
        let drained = encoder.drain_within_until(drain_timeout, |now, deadline| {
            if late_stop_at.is_none() && !stop_requested && stop_requested_now() {
                late_stop_at = Some(now);
            }
            late_stop_at.map_or(deadline, |at| {
                media_foundation_drain_deadline_after_stop(deadline, at)
            })
        });
        let stop_requested = stop_requested || late_stop_at.is_some() || stop_requested_now();
        match drained.and_then(|drain| {
            let verdict = media_foundation_drain_verdict(
                stop_requested,
                drain.complete,
                drain.abandoned_frames,
            );
            write_media_foundation_frames(
                drain.frames,
                fifo,
                ts_writer,
                &stop,
                &mut zero_copy_frames,
                &mut video_toolbox_output_frames,
                &mut video_toolbox_output_bytes,
                &mut video_toolbox_fifo_write_times_ms,
                |_| {},
            )
            .map_err(anyhow::Error::from)?;
            match verdict {
                MediaFoundationDrainVerdict::Complete => Ok(()),
                MediaFoundationDrainVerdict::TailDropped { frames } => {
                    tracing::warn!(
                        role = encoder_bridge_output_role_label(output_queue_policy.role),
                        dropped_frames = frames,
                        timeout_ms = drain_timeout.as_millis() as u64,
                        stop_arrived_mid_drain = late_stop_at.is_some(),
                        "Media Foundation encoder did not return its last frames after Stop; they were dropped so the recording could finish"
                    );
                    Ok(())
                }
                MediaFoundationDrainVerdict::Failed => Err(anyhow::anyhow!(
                    "bounded drain did not complete in {}ms (pending timestamps={})",
                    drain_timeout.as_millis(),
                    drain.abandoned_frames
                )),
            }
        }) {
            Ok(()) => {
                queue_depth = encoder.pending_frame_count() as u64;
            }
            Err(error) => {
                let error = record_encoder_bridge_terminal_failure(
                    &terminal_failure,
                    format!("Media Foundation encoder drain failed: {error}"),
                );
                terminal_writer_error = Some(error);
            }
        }
    }

    if let Some(writer) = raw_fifo_writer.as_mut() {
        writer.close_and_join();
        if let Err(error) = drain_raw_video_fifo_writer_results(
            writer,
            &mut pending_raw_fifo_frames,
            &mut pending_raw_fifo_started_at,
            &mut recycled_synthetic_buffer,
            &mut raw_video_copied_frames,
            &mut raw_frames_delivered_in_window,
            &mut metal_target_frames,
            &mut metal_target_copied_frames,
            &mut metal_target_handle_frames,
            &mut raw_video_fifo_write_times_ms,
        ) && !io_error_is_downstream_closed(&error)
        {
            terminal_writer_error.get_or_insert_with(|| {
                format!(
                    "{} raw-video encoder output stopped while draining: {error}",
                    encoder_bridge_output_role_label(output_queue_policy.role)
                )
            });
        }
        queue_depth = pending_raw_fifo_frames;
    }
    // Final-drain failures retain their exact depth/age in the high-water
    // fields and terminal error, while current-depth fields become truthful
    // for an output thread that no longer exists.
    output_queue_high_water_frames = output_queue_high_water_frames.max(queue_depth);
    if let Some(age_ms) = oldest_output_queue_age_ms!() {
        output_queue_oldest_frame_age_high_water_ms = Some(
            output_queue_oldest_frame_age_high_water_ms
                .map_or(age_ms, |current| current.max(age_ms)),
        );
    }
    emit_encoder_bridge_diagnostics_from_thread(
        &diagnostics_tx,
        session_id,
        target_fps,
        mark_encoder_bridge_output_inactive(EncoderBridgeRuntimeStats {
            queue_depth,
            output_queue_high_water_frames,
            output_queue_oldest_frame_age_ms: oldest_output_queue_age_ms!(),
            output_queue_oldest_frame_age_high_water_ms,
            output_last_progress_age_ms: Some(last_output_progress_at.elapsed().as_millis() as u64),
            output_queue_capacity_pressure_events,
            output_pressure_recovery_events,
            output_queue_dropped_frames,
            output_pre_encode_skipped_frames,
            video_toolbox_pending_encode_frames: pending_video_toolbox_output_frames,
            video_toolbox_pending_fifo_frames: pending_video_toolbox_fifo_frames,
            encoded_access_unit_dropped_frames,
            input_fps: current_input_fps!(),
            dropped_frames: 0,
            encoder_speed: None,
            repeated_fed_frames,
            repeated_frame_bursts,
            max_repeated_frame_run,
            synthetic_fallback_frames,
            source_to_encode_age_ms: max_source_to_encode_age_ms,
            source_to_encode_age_p95_ms: p95_ms(&source_to_encode_age_times_ms),
            repeated_frame_age_p95_ms: p95_ms(&repeated_frame_age_times_ms),
            repeated_frame_age_max_ms: max_repeated_frame_age_ms,
            metal_target_frames,
            raw_video_copied_frames,
            metal_target_copied_frames,
            metal_target_handle_frames,
            zero_copy_frames,
            video_toolbox_probe_frames,
            video_toolbox_probe_bytes,
            video_toolbox_probe_errors,
            video_toolbox_output_frames,
            video_toolbox_output_bytes,
            video_toolbox_output_encode_ms: max_video_toolbox_output_encode_ms,
            compositor_wait_p95_ms: p95_ms(&compositor_wait_times_ms),
            video_toolbox_submit_p95_ms: p95_ms(&video_toolbox_submit_times_ms),
            raw_video_fifo_write_p95_ms: p95_ms(&raw_video_fifo_write_times_ms),
            video_toolbox_fifo_write_p95_ms: p95_ms(&video_toolbox_fifo_write_times_ms),
            video_toolbox_fifo_enqueue_p95_ms: p95_ms(&video_toolbox_fifo_enqueue_times_ms),
            video_toolbox_fifo_enqueue_max_ms: max_video_toolbox_fifo_enqueue_ms,
            writer_loop_p95_ms: p95_ms(&writer_loop_times_ms),
            writer_sleep_p95_ms: p95_ms(&writer_sleep_times_ms),
            writer_active_p95_ms: p95_ms(&writer_active_times_ms),
            deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
            deadline_lag_max_ms: max_deadline_lag_ms,
            late_deadline_ticks,
            schedule_skipped_ms,
            encoded_output_window_kbps: encoded_window_kbps(
                video_toolbox_output_bytes,
                window_started_bytes,
                window_started_at,
            ),
            output_queue_age_p95_ms: p95_ms(&output_queue_age_times_ms),
            output_queue_depth_trips,
            output_queue_age_trips,
            output_queue_last_trip,
            stream_bitrate_kbps: stream_bitrate
                .as_ref()
                .map(StreamBitrateController::current_kbps),
            stream_bitrate_chosen_kbps: stream_bitrate
                .as_ref()
                .map(|controller| controller.chosen_kbps),
            stream_uplink_overflows: stream_uplink_overflows
                .as_ref()
                .map_or(0, |counter| counter.load(Ordering::Acquire)),
        }),
        diagnostics_context,
        terminal_writer_error,
    );
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct VideoToolboxBridgeEncoderConfig {
    width: usize,
    height: usize,
    expected_frame_rate: i32,
    max_key_frame_interval: i32,
    average_bit_rate_bps: Option<i64>,
    low_latency: bool,
}

#[cfg(target_os = "macos")]
impl VideoToolboxBridgeEncoderConfig {
    fn from_recording_profile(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: Option<u32>,
        low_latency: bool,
    ) -> Self {
        let expected_frame_rate = i32::try_from(fps.max(1)).unwrap_or(i32::MAX);
        Self {
            width: width.max(1) as usize,
            height: height.max(1) as usize,
            expected_frame_rate,
            max_key_frame_interval: expected_frame_rate.saturating_mul(2).max(1),
            average_bit_rate_bps: bitrate_kbps
                .map(|bitrate_kbps| i64::from(bitrate_kbps).saturating_mul(1_000)),
            low_latency,
        }
    }
}

#[cfg(target_os = "macos")]
struct EncoderBridgeVideoToolboxProbe {
    enabled: bool,
    config: VideoToolboxBridgeEncoderConfig,
    session: Option<VideoToolboxH264Session>,
    output_tx: std_mpsc::Sender<VideoToolboxH264AsyncAnnexBFrame>,
    output_rx: std_mpsc::Receiver<VideoToolboxH264AsyncAnnexBFrame>,
    disabled_after_error: bool,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
enum VideoToolboxProbeOutcome {
    Disabled,
    NoTarget,
    Submitted,
    Encoded { frame: VideoToolboxH264AnnexBFrame },
    Failed,
}

#[cfg(target_os = "macos")]
impl EncoderBridgeVideoToolboxProbe {
    fn new(
        enabled: bool,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: Option<u32>,
        low_latency: bool,
    ) -> Self {
        // The callback must never block while complete_pending_frames waits on
        // the bridge thread. Admission caps submitted frames at the output
        // policy ceiling, so this unbounded transport is logically bounded.
        let (output_tx, output_rx) = std_mpsc::channel();
        Self {
            enabled,
            config: VideoToolboxBridgeEncoderConfig::from_recording_profile(
                width,
                height,
                fps,
                bitrate_kbps,
                low_latency,
            ),
            session: None,
            output_tx,
            output_rx,
            disabled_after_error: false,
        }
    }

    fn encode_frame(
        &mut self,
        frame: &FedCompositorFrame,
        frame_index: u64,
    ) -> VideoToolboxProbeOutcome {
        if !self.enabled || self.disabled_after_error {
            return VideoToolboxProbeOutcome::Disabled;
        }
        let Some(target) = frame.metal_target.as_ref() else {
            return VideoToolboxProbeOutcome::NoTarget;
        };
        if self.session.is_none() && self.prepare_session().is_err() {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        }
        let Some(session) = self.session.as_ref() else {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        };
        let frame_index = match i64::try_from(frame_index) {
            Ok(frame_index) => frame_index,
            Err(_) => {
                self.disabled_after_error = true;
                return VideoToolboxProbeOutcome::Failed;
            }
        };
        let timing = match VideoToolboxFrameTiming::frame_index(
            frame_index,
            self.config.expected_frame_rate,
        ) {
            Ok(timing) => timing,
            Err(_) => {
                self.disabled_after_error = true;
                return VideoToolboxProbeOutcome::Failed;
            }
        };
        let frame =
            match session.encode_retained_target_annex_b_with_timing(target.as_ref(), timing) {
                Ok(frame) => frame,
                Err(_) => {
                    self.disabled_after_error = true;
                    return VideoToolboxProbeOutcome::Failed;
                }
            };
        if frame.bytes.is_empty() {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        }
        VideoToolboxProbeOutcome::Encoded { frame }
    }

    fn submit_output_frame(
        &mut self,
        frame: &FedCompositorFrame,
        frame_index: u64,
    ) -> VideoToolboxProbeOutcome {
        if !self.enabled || self.disabled_after_error {
            return VideoToolboxProbeOutcome::Disabled;
        }
        let Some(target) = frame.metal_target.as_ref() else {
            return VideoToolboxProbeOutcome::NoTarget;
        };
        if self.session.is_none() && self.prepare_session().is_err() {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        }
        let Some(session) = self.session.as_ref() else {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        };
        let frame_index_i64 = match i64::try_from(frame_index) {
            Ok(frame_index) => frame_index,
            Err(_) => {
                self.disabled_after_error = true;
                return VideoToolboxProbeOutcome::Failed;
            }
        };
        let timing = match VideoToolboxFrameTiming::frame_index(
            frame_index_i64,
            self.config.expected_frame_rate,
        ) {
            Ok(timing) => timing,
            Err(_) => {
                self.disabled_after_error = true;
                return VideoToolboxProbeOutcome::Failed;
            }
        };
        if session
            .submit_retained_target_annex_b_with_timing(
                target.clone(),
                timing,
                frame_index,
                self.output_tx.clone(),
            )
            .is_err()
        {
            self.disabled_after_error = true;
            return VideoToolboxProbeOutcome::Failed;
        }
        VideoToolboxProbeOutcome::Submitted
    }

    fn try_recv_output(&mut self) -> Option<VideoToolboxH264AsyncAnnexBFrame> {
        self.output_rx.try_recv().ok()
    }

    fn complete_pending(&self) -> Result<()> {
        if let Some(session) = self.session.as_ref() {
            session.complete_pending_frames()?;
        }
        Ok(())
    }

    fn prepare_session(&mut self) -> Result<()> {
        let session = VideoToolboxH264Session::new_tuned(
            self.config.width,
            self.config.height,
            self.config.expected_frame_rate,
            self.config.max_key_frame_interval,
            self.config.average_bit_rate_bps,
            self.config.low_latency,
        )?;
        session.prepare()?;
        self.session = Some(session);
        Ok(())
    }

    /// Plan 218 S3a: retune the running stream session's target bitrate.
    /// The config follows so a session prepared later starts at the new rate.
    fn set_stream_bit_rate(&mut self, bitrate_kbps: u32) -> Result<()> {
        let bps = i64::from(bitrate_kbps).saturating_mul(1_000);
        self.config.average_bit_rate_bps = Some(bps);
        match self.session.as_ref() {
            Some(session) => session.set_average_bit_rate(bps),
            None => Ok(()),
        }
    }
}

struct RawVideoFifoWriter {
    frame_sender: RawVideoFrameQueueSender,
    policy: EncoderBridgeOutputQueuePolicy,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    write_progress_epoch: Arc<AtomicU64>,
    result_rx: std_mpsc::Receiver<RawVideoFifoWriterResult>,
    join: Option<thread::JoinHandle<()>>,
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
}

enum RawVideoFrameQueueSender {
    Latest(Arc<LatestRawVideoFrameMailbox>),
    Preserving(Option<std_mpsc::SyncSender<QueuedRawVideoFrame>>),
}

enum RawVideoFrameQueueReceiver {
    Latest(Arc<LatestRawVideoFrameMailbox>),
    Preserving(std_mpsc::Receiver<QueuedRawVideoFrame>),
}

enum RawVideoFrameQueueOffer {
    Enqueued,
    Coalesced(QueuedRawVideoFrame),
    CapacityPressure(QueuedRawVideoFrame),
}

#[derive(Default)]
struct LatestRawVideoFrameMailbox {
    state: StdMutex<LatestRawVideoFrameMailboxState>,
    ready: Condvar,
}

#[derive(Default)]
struct LatestRawVideoFrameMailboxState {
    pending: Option<QueuedRawVideoFrame>,
    closed: bool,
}

enum LatestRawVideoFrameOffer {
    Enqueued,
    Replaced(QueuedRawVideoFrame),
}

impl LatestRawVideoFrameMailbox {
    fn offer(
        &self,
        frame: QueuedRawVideoFrame,
    ) -> std::result::Result<LatestRawVideoFrameOffer, QueuedRawVideoFrame> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return Err(frame);
        }
        let replaced = state.pending.replace(frame);
        self.ready.notify_one();
        Ok(match replaced {
            Some(frame) => LatestRawVideoFrameOffer::Replaced(frame),
            None => LatestRawVideoFrameOffer::Enqueued,
        })
    }

    fn receive(&self) -> Option<QueuedRawVideoFrame> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(frame) = state.pending.take() {
                return Some(frame);
            }
            if state.closed {
                return None;
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.closed = true;
        self.ready.notify_all();
    }
}

impl RawVideoFrameQueueSender {
    fn offer(
        &self,
        frame: QueuedRawVideoFrame,
    ) -> std::result::Result<RawVideoFrameQueueOffer, QueuedRawVideoFrame> {
        match self {
            Self::Latest(mailbox) => match mailbox.offer(frame)? {
                LatestRawVideoFrameOffer::Enqueued => Ok(RawVideoFrameQueueOffer::Enqueued),
                LatestRawVideoFrameOffer::Replaced(frame) => {
                    Ok(RawVideoFrameQueueOffer::Coalesced(frame))
                }
            },
            Self::Preserving(Some(tx)) => match offer_preserving_output_frame(tx, frame)? {
                PreservingOutputFrameOffer::Enqueued => Ok(RawVideoFrameQueueOffer::Enqueued),
                PreservingOutputFrameOffer::CapacityPressure(frame) => {
                    Ok(RawVideoFrameQueueOffer::CapacityPressure(frame))
                }
            },
            Self::Preserving(None) => Err(frame),
        }
    }

    fn close(&mut self) {
        match self {
            Self::Latest(mailbox) => mailbox.close(),
            Self::Preserving(tx) => {
                tx.take();
            }
        }
    }
}

impl RawVideoFrameQueueReceiver {
    fn receive(&self) -> Option<QueuedRawVideoFrame> {
        match self {
            Self::Latest(mailbox) => mailbox.receive(),
            Self::Preserving(rx) => rx.recv().ok(),
        }
    }
}

fn raw_video_frame_queue(
    policy: EncoderBridgeOutputQueuePolicy,
) -> (RawVideoFrameQueueSender, RawVideoFrameQueueReceiver) {
    match policy.role {
        EncoderBridgeOutputRole::Stream => {
            let mailbox = Arc::new(LatestRawVideoFrameMailbox::default());
            (
                RawVideoFrameQueueSender::Latest(mailbox.clone()),
                RawVideoFrameQueueReceiver::Latest(mailbox),
            )
        }
        EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared => {
            // `pending_raw_fifo_frames` remains the authority for the combined
            // waiting + in-flight ceiling. The physical channel needs one full
            // policy window because completion accounting can run before the
            // writer is scheduled to receive its next waiting frame.
            let (tx, rx) = std_mpsc::sync_channel(policy.max_frames);
            (
                RawVideoFrameQueueSender::Preserving(Some(tx)),
                RawVideoFrameQueueReceiver::Preserving(rx),
            )
        }
    }
}

enum RawVideoFramePayload {
    /// Immutable compositor allocation retained until the FIFO write finishes.
    Compositor(CompositorFrameHandle),
    /// Only synthetic fallback frames need bridge-owned storage.
    Synthetic(Vec<u8>),
}

impl RawVideoFramePayload {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Compositor(frame) => &frame.bytes,
            Self::Synthetic(bytes) => bytes,
        }
    }

    fn into_synthetic_buffer(self) -> Option<Vec<u8>> {
        match self {
            Self::Compositor(_) => None,
            Self::Synthetic(bytes) => Some(bytes),
        }
    }
}

// Carries NO timestamp on purpose (#149): frame age is a queue-admission
// concern; once a frame reaches the writer it is written or the pipe is
// declared stalled — the writer must be structurally unable to drop by age.
struct QueuedRawVideoFrame {
    payload: RawVideoFramePayload,
    had_metal_target: bool,
    had_metal_export_handle: bool,
    /// The first frame of a take ends at a boundary of FFmpeg's clock.
    ends_on: Option<RawVideoClock>,
}

/// FFmpeg stamps a raw frame as its last byte arrives, by the system clock and
/// in whole frames: it rounds to the nearest boundary of a grid of `1/fps`. A
/// first frame that ends halfway between two of them puts every later one a
/// whole frame off, or now on one and now on the other.
#[derive(Clone)]
struct RawVideoClock {
    fps: u32,
    /// The boundary the frame ended at.
    stamped_at: Arc<OnceLock<Instant>>,
}

impl RawVideoClock {
    fn new(fps: u32) -> Self {
        Self {
            fps: fps.max(1),
            stamped_at: Arc::default(),
        }
    }

    /// How long ago the last boundary was, when the system clock reads `wall`.
    /// Counted in whole frames of a second: a rounded frame length would be
    /// seconds off after all the frames since 1970.
    fn since_boundary(&self, wall: Duration) -> Duration {
        let parts = wall.as_nanos() * u128::from(self.fps) % 1_000_000_000;
        Duration::from_nanos((parts / u128::from(self.fps)) as u64)
    }

    fn since_boundary_now(&self) -> Duration {
        let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        self.since_boundary(wall.unwrap_or_default())
    }

    fn frame(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.fps))
    }

    fn wait_for_boundary(&self) {
        thread::sleep(self.frame().saturating_sub(self.since_boundary_now()));
    }

    /// The frame has just ended.
    fn stamp(&self) {
        let (now, since) = (Instant::now(), self.since_boundary_now());
        let next = self.frame().saturating_sub(since);
        let boundary = if since <= next {
            now.checked_sub(since).unwrap_or(now)
        } else {
            now + next
        };
        let _ = self.stamped_at.set(boundary);
    }
}

impl QueuedRawVideoFrame {
    fn compositor(frame: &FedCompositorFrame) -> Self {
        Self {
            payload: RawVideoFramePayload::Compositor(frame.frame.clone()),
            had_metal_target: frame.has_metal_iosurface_target,
            had_metal_export_handle: frame.has_metal_export_handle,
            ends_on: None,
        }
    }

    fn synthetic(bytes: Vec<u8>) -> Self {
        Self {
            payload: RawVideoFramePayload::Synthetic(bytes),
            had_metal_target: false,
            had_metal_export_handle: false,
            ends_on: None,
        }
    }

    fn bytes(&self) -> &[u8] {
        self.payload.bytes()
    }

    fn into_synthetic_buffer(self) -> Option<Vec<u8>> {
        self.payload.into_synthetic_buffer()
    }
}

enum RawVideoFifoEnqueueOutcome {
    Enqueued,
    Coalesced(QueuedRawVideoFrame),
}

#[derive(Debug)]
enum RawVideoFifoWriterResult {
    FrameWritten {
        synthetic_buffer: Option<Vec<u8>>,
        write_ms: f64,
        had_metal_target: bool,
        had_metal_export_handle: bool,
    },
    Error {
        synthetic_buffer: Option<Vec<u8>>,
        message: String,
        downstream_closed: bool,
    },
}

impl RawVideoFifoWriter {
    fn start(
        fifo: crate::fifo::WriteEnd,
        policy: EncoderBridgeOutputQueuePolicy,
        stop: Arc<AtomicBool>,
        terminal_failure: Arc<StdMutex<Option<String>>>,
        lifecycle: Option<EncoderBridgeWriterLifecycle>,
    ) -> Self {
        Self::start_with_sink(fifo, policy, stop, terminal_failure, lifecycle)
    }

    fn start_with_sink<W>(
        fifo: W,
        policy: EncoderBridgeOutputQueuePolicy,
        stop: Arc<AtomicBool>,
        terminal_failure: Arc<StdMutex<Option<String>>>,
        lifecycle: Option<EncoderBridgeWriterLifecycle>,
    ) -> Self
    where
        W: StdWrite + Send + 'static,
    {
        let (frame_sender, frame_receiver) = raw_video_frame_queue(policy);
        // Queue + one in-flight result + one terminal flush result.
        let (result_tx, result_rx) = std_mpsc::sync_channel(policy.max_frames + 2);
        let writer_terminal_failure = terminal_failure.clone();
        let write_progress_epoch = Arc::new(AtomicU64::new(0));
        let writer_progress_epoch = write_progress_epoch.clone();
        let join = spawn_registered_fifo_writer(
            lifecycle.clone(),
            thread::Builder::new().name(format!("videorc-{:?}-raw-video-fifo-writer", policy.role)),
            move || {
                run_raw_video_fifo_writer_loop_with_receiver_and_progress(
                    fifo,
                    || frame_receiver.receive(),
                    result_tx,
                    stop,
                    writer_terminal_failure,
                    policy.role,
                    writer_progress_epoch,
                );
            },
        )
        .expect("could not start raw-video FIFO writer thread");
        Self {
            frame_sender,
            policy,
            terminal_failure,
            write_progress_epoch,
            result_rx,
            join: Some(join),
            lifecycle,
        }
    }

    fn enqueue(
        &self,
        frame: QueuedRawVideoFrame,
        capacity_pressure_events: &mut u64,
    ) -> io::Result<RawVideoFifoEnqueueOutcome> {
        match self.frame_sender.offer(frame) {
            Ok(RawVideoFrameQueueOffer::Enqueued) => Ok(RawVideoFifoEnqueueOutcome::Enqueued),
            Ok(RawVideoFrameQueueOffer::Coalesced(frame)) => {
                *capacity_pressure_events = capacity_pressure_events.saturating_add(1);
                Ok(RawVideoFifoEnqueueOutcome::Coalesced(frame))
            }
            Ok(RawVideoFrameQueueOffer::CapacityPressure(frame)) => {
                *capacity_pressure_events = capacity_pressure_events.saturating_add(1);
                drop(frame);
                let error = raw_video_fifo_capacity_pressure_error(self.policy);
                Err(io::Error::other(record_encoder_bridge_terminal_failure(
                    &self.terminal_failure,
                    error.to_string(),
                )))
            }
            Err(_) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "raw-video FIFO writer stopped",
            )),
        }
    }

    fn enqueue_startup(&self, frame: QueuedRawVideoFrame) -> io::Result<()> {
        match self.frame_sender.offer(frame) {
            Ok(RawVideoFrameQueueOffer::Enqueued) => Ok(()),
            Ok(RawVideoFrameQueueOffer::Coalesced(frame)) => {
                drop(frame);
                Ok(())
            }
            Ok(RawVideoFrameQueueOffer::CapacityPressure(frame)) => {
                drop(frame);
                let error = raw_video_fifo_capacity_pressure_error(self.policy);
                Err(io::Error::other(record_encoder_bridge_terminal_failure(
                    &self.terminal_failure,
                    error.to_string(),
                )))
            }
            Err(_) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "raw-video FIFO writer stopped during startup priming",
            )),
        }
    }

    fn try_recv_result(&mut self) -> Option<RawVideoFifoWriterResult> {
        self.result_rx.try_recv().ok()
    }

    fn write_progress_epoch(&self) -> u64 {
        self.write_progress_epoch.load(Ordering::Relaxed)
    }

    fn close_and_join(&mut self) {
        const WRITER_CLOSE_JOIN_GRACE: Duration = Duration::from_secs(3);
        self.close_and_join_until(Instant::now() + WRITER_CLOSE_JOIN_GRACE);
    }

    fn close_and_join_until(&mut self, deadline_at: Instant) -> BoundedWriterJoinOutcome {
        self.frame_sender.close();
        if let Some(join) = self.join.take() {
            let outcome = bounded_writer_join_until(join, deadline_at);
            if outcome == BoundedWriterJoinOutcome::Detached
                && let Some(lifecycle) = self.lifecycle.as_ref()
            {
                lifecycle.mark_detached();
            }
            outcome
        } else {
            BoundedWriterJoinOutcome::Joined
        }
    }
}

impl Drop for RawVideoFifoWriter {
    fn drop(&mut self) {
        self.close_and_join();
    }
}

#[cfg(test)]
fn run_raw_video_fifo_writer_loop<W: StdWrite>(
    mut sink: W,
    frame_rx: std_mpsc::Receiver<QueuedRawVideoFrame>,
    result_tx: std_mpsc::SyncSender<RawVideoFifoWriterResult>,
    stop: Arc<AtomicBool>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    role: EncoderBridgeOutputRole,
) {
    run_raw_video_fifo_writer_loop_with_receiver(
        &mut sink,
        || frame_rx.recv().ok(),
        result_tx,
        stop,
        terminal_failure,
        role,
    );
}

#[cfg(test)]
fn run_raw_video_fifo_writer_loop_with_receiver<W, F>(
    sink: W,
    receive: F,
    result_tx: std_mpsc::SyncSender<RawVideoFifoWriterResult>,
    stop: Arc<AtomicBool>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    role: EncoderBridgeOutputRole,
) where
    W: StdWrite,
    F: FnMut() -> Option<QueuedRawVideoFrame>,
{
    run_raw_video_fifo_writer_loop_with_receiver_and_progress(
        sink,
        receive,
        result_tx,
        stop,
        terminal_failure,
        role,
        Arc::new(AtomicU64::new(0)),
    );
}

struct RawVideoWriteProgressSink<W> {
    inner: W,
    epoch: Arc<AtomicU64>,
}

impl<W: StdWrite> StdWrite for RawVideoWriteProgressSink<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        if written > 0 {
            self.epoch.fetch_add(1, Ordering::Relaxed);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// How long one raw frame may wait on FFmpeg before its output fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawVideoFifoWriteBudget {
    /// No byte accepted for this long ends the output.
    stall_tolerance: Duration,
    /// Bounds the whole frame, even while bytes keep trickling in.
    hard_timeout: Duration,
}

/// A raw stream frame waits out a starved FFmpeg like every other stream write
/// (plan 087): only `STREAM_OUTPUT_WEDGED_TIMEOUT` without progress fails the
/// stream. The two-second raw budget cut frames mid-plane whenever FFmpeg fell
/// below realtime and paused its reads for 4-6 s (ogre live lab, 2026-11-03);
/// the short packet ended the stream leg. Recording and shared raw output keep
/// their platform contract (ten seconds without progress on Windows and Linux).
fn raw_video_fifo_write_budget(role: EncoderBridgeOutputRole) -> RawVideoFifoWriteBudget {
    match role {
        EncoderBridgeOutputRole::Stream => RawVideoFifoWriteBudget {
            stall_tolerance: STREAM_OUTPUT_WEDGED_TIMEOUT.max(RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE),
            hard_timeout: STREAM_OUTPUT_WEDGED_TIMEOUT.max(RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT),
        },
        EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared => {
            RawVideoFifoWriteBudget {
                stall_tolerance: RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE,
                hard_timeout: RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT,
            }
        }
    }
}

fn run_raw_video_fifo_writer_loop_with_receiver_and_progress<W, F>(
    sink: W,
    mut receive: F,
    result_tx: std_mpsc::SyncSender<RawVideoFifoWriterResult>,
    stop: Arc<AtomicBool>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    role: EncoderBridgeOutputRole,
    write_progress_epoch: Arc<AtomicU64>,
) where
    W: StdWrite,
    F: FnMut() -> Option<QueuedRawVideoFrame>,
{
    let mut sink = RawVideoWriteProgressSink {
        inner: sink,
        epoch: write_progress_epoch,
    };
    let budget = raw_video_fifo_write_budget(role);
    while let Some(frame) = receive() {
        let write_started_at = Instant::now();
        // The deadline anchors at WRITE START, not submit time: an admitted
        // frame that waited out an encoder pause is still valid recording
        // content — a recording tolerates late frames, never dropped ones
        // (issue #149). Progress is judged by the role's stall tolerance;
        // the hard timeout bounds the whole frame.
        let deadline = write_started_at + budget.stall_tolerance;
        // Once any raw frame bytes reach FFmpeg, stopping mid-frame would
        // misalign every following YUV plane and can corrupt the final file.
        // Finish the in-flight frame; closing the queue prevents any new work
        // from being admitted during stop.
        let mut write = |bytes: &[u8], deadline| {
            write_all_until(
                &mut sink,
                bytes,
                &stop,
                deadline,
                budget.stall_tolerance,
                budget.hard_timeout,
                false,
            )
        };
        let written = match (&frame.ends_on, frame.bytes().split_last()) {
            (Some(clock), Some((last, bytes))) => write(bytes, deadline).and_then(|()| {
                clock.wait_for_boundary();
                write(
                    std::slice::from_ref(last),
                    Instant::now() + budget.stall_tolerance,
                )?;
                clock.stamp();
                Ok(())
            }),
            _ => write(frame.bytes(), deadline),
        };
        match written {
            Ok(()) => {
                let had_metal_target = frame.had_metal_target;
                let had_metal_export_handle = frame.had_metal_export_handle;
                let _ = result_tx.send(RawVideoFifoWriterResult::FrameWritten {
                    synthetic_buffer: frame.into_synthetic_buffer(),
                    write_ms: write_started_at.elapsed().as_secs_f64() * 1000.0,
                    had_metal_target,
                    had_metal_export_handle,
                });
            }
            Err(error) => {
                let downstream_closed = io_error_is_downstream_closed(&error);
                let message = if downstream_closed {
                    format!(
                        "{} raw-video encoder output ended: downstream closed ({error})",
                        encoder_bridge_output_role_label(role)
                    )
                } else {
                    record_encoder_bridge_terminal_failure(
                        &terminal_failure,
                        format!(
                            "{} raw-video encoder output stopped: {error}",
                            encoder_bridge_output_role_label(role)
                        ),
                    )
                };
                let _ = result_tx.send(RawVideoFifoWriterResult::Error {
                    synthetic_buffer: frame.into_synthetic_buffer(),
                    message,
                    downstream_closed,
                });
                return;
            }
        }
    }
    if !stop.load(Ordering::Relaxed)
        && let Err(error) = sink.flush()
    {
        let downstream_closed = io_error_is_downstream_closed(&error);
        let message = if downstream_closed {
            format!(
                "{} raw-video encoder output ended: downstream closed ({error})",
                encoder_bridge_output_role_label(role)
            )
        } else {
            record_encoder_bridge_terminal_failure(
                &terminal_failure,
                format!(
                    "{} raw-video encoder output flush failed: {error}",
                    encoder_bridge_output_role_label(role)
                ),
            )
        };
        let _ = result_tx.send(RawVideoFifoWriterResult::Error {
            synthetic_buffer: None,
            message,
            downstream_closed,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn drain_raw_video_fifo_writer_results(
    fifo_writer: &mut RawVideoFifoWriter,
    pending_frames: &mut u64,
    pending_started_at: &mut VecDeque<Instant>,
    recycled_synthetic_buffer: &mut Option<Vec<u8>>,
    raw_video_copied_frames: &mut u64,
    raw_frames_delivered_in_window: &mut u64,
    metal_target_frames: &mut u64,
    metal_target_copied_frames: &mut u64,
    metal_target_handle_frames: &mut u64,
    fifo_write_times_ms: &mut Vec<f64>,
) -> io::Result<()> {
    while let Some(result) = fifo_writer.try_recv_result() {
        match result {
            RawVideoFifoWriterResult::FrameWritten {
                synthetic_buffer,
                write_ms,
                had_metal_target,
                had_metal_export_handle,
            } => {
                *pending_frames = pending_frames.saturating_sub(1);
                pending_started_at.pop_front();
                *raw_video_copied_frames = raw_video_copied_frames.saturating_add(1);
                *raw_frames_delivered_in_window = raw_frames_delivered_in_window.saturating_add(1);
                if had_metal_target {
                    *metal_target_frames = metal_target_frames.saturating_add(1);
                    *metal_target_copied_frames = metal_target_copied_frames.saturating_add(1);
                }
                if had_metal_export_handle {
                    *metal_target_handle_frames = metal_target_handle_frames.saturating_add(1);
                }
                fifo_write_times_ms.push(write_ms);
                retain_recycled_synthetic_buffer(recycled_synthetic_buffer, synthetic_buffer);
            }
            RawVideoFifoWriterResult::Error {
                synthetic_buffer,
                message,
                downstream_closed,
            } => {
                retain_recycled_synthetic_buffer(recycled_synthetic_buffer, synthetic_buffer);
                *pending_frames = 0;
                pending_started_at.clear();
                let kind = if downstream_closed {
                    io::ErrorKind::BrokenPipe
                } else {
                    io::ErrorKind::Other
                };
                return Err(io::Error::new(kind, message));
            }
        }
    }
    Ok(())
}

fn take_recycled_synthetic_buffer(
    recycled_synthetic_buffer: &mut Option<Vec<u8>>,
    byte_len: usize,
) -> Vec<u8> {
    let mut buffer = recycled_synthetic_buffer
        .take()
        .unwrap_or_else(|| vec![0; byte_len]);
    buffer.resize(byte_len, 0);
    buffer
}

fn retain_recycled_synthetic_buffer(
    recycled_synthetic_buffer: &mut Option<Vec<u8>>,
    returned: Option<Vec<u8>>,
) {
    if recycled_synthetic_buffer.is_none() {
        *recycled_synthetic_buffer = returned;
    }
}

#[cfg(target_os = "macos")]
struct VideoToolboxFifoWriter {
    frame_tx: Option<std_mpsc::SyncSender<QueuedVideoToolboxFrame>>,
    result_rx: std_mpsc::Receiver<VideoToolboxFifoWriterResult>,
    join: Option<thread::JoinHandle<()>>,
    lifecycle: Option<EncoderBridgeWriterLifecycle>,
}

#[cfg(target_os = "macos")]
struct QueuedVideoToolboxFrame {
    frame: VideoToolboxH264AnnexBFrame,
}

#[cfg(target_os = "macos")]
struct CompletedVideoToolboxOutputFrame {
    frame_index: u64,
    frame: VideoToolboxH264AnnexBFrame,
    submitted_at: Instant,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct VideoToolboxOutputDrainProgress {
    callback_completions: u64,
}

#[cfg(target_os = "macos")]
enum VideoToolboxFifoEnqueueOutcome {
    Enqueued,
    CapacityPressure(VideoToolboxH264AnnexBFrame),
}

#[cfg(target_os = "macos")]
struct VideoToolboxFifoTestPause {
    after_frames: u64,
    duration: Duration,
    /// Pauses left; each later one comes after one more written access unit.
    remaining: u32,
}

#[cfg(target_os = "macos")]
impl VideoToolboxFifoTestPause {
    fn take_before_write(&mut self, written_frames: u64) -> Option<Duration> {
        if self.remaining == 0 || written_frames < self.after_frames {
            return None;
        }
        self.remaining -= 1;
        self.after_frames = written_frames + 1;
        Some(self.duration)
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn parse_video_toolbox_fifo_test_pause(
    role: EncoderBridgeOutputRole,
    after_frames: Option<&str>,
    pause_ms: Option<&str>,
    repeat: Option<&str>,
) -> Option<VideoToolboxFifoTestPause> {
    if !matches!(
        role,
        EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared
    ) {
        return None;
    }
    let after_frames = after_frames?.trim().parse::<u64>().ok()?;
    let pause_ms = pause_ms?.trim().parse::<u64>().ok()?;
    if pause_ms == 0 {
        return None;
    }
    let remaining = repeat
        .and_then(|repeat| repeat.trim().parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 20);
    Some(VideoToolboxFifoTestPause {
        after_frames,
        duration: Duration::from_millis(pause_ms),
        remaining,
    })
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn video_toolbox_fifo_test_pause_from_env(
    role: EncoderBridgeOutputRole,
) -> Option<VideoToolboxFifoTestPause> {
    parse_video_toolbox_fifo_test_pause(
        role,
        std::env::var(VIDEORC_TEST_VT_FIFO_PAUSE_AFTER_FRAMES_ENV)
            .ok()
            .as_deref(),
        std::env::var(VIDEORC_TEST_VT_FIFO_PAUSE_MS_ENV)
            .ok()
            .as_deref(),
        std::env::var(VIDEORC_TEST_VT_FIFO_PAUSE_REPEAT_ENV)
            .ok()
            .as_deref(),
    )
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
enum VideoToolboxFifoWriterResult {
    FrameWritten {
        encoded_bytes: u64,
        write_ms: f64,
    },
    Error {
        message: String,
        /// True when the write side saw EPIPE/EOF — the downstream FFmpeg
        /// closed or exited. That is not a bridge verdict: the process exit
        /// status is the authority, and treating it as a terminal bridge
        /// failure condemned healthy recordings when the STREAM writer died
        /// first and FFmpeg exited cleanly (2026-07-15 incident cascade).
        downstream_closed: bool,
    },
}

#[cfg(target_os = "macos")]
impl VideoToolboxFifoWriter {
    fn start(
        fifo: crate::fifo::WriteEnd,
        video_output: EncoderBridgeVideoOutput,
        policy: EncoderBridgeOutputQueuePolicy,
        stop: Arc<AtomicBool>,
        lifecycle: Option<EncoderBridgeWriterLifecycle>,
    ) -> Self {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(policy.max_frames);
        // The writer can have the full input queue plus one frame in flight.
        // One extra slot preserves a terminal flush error without deadlocking
        // close_and_join if the bridge is already tearing down.
        let (result_tx, result_rx) = std_mpsc::sync_channel(policy.max_frames + 2);
        #[cfg(debug_assertions)]
        let test_pause = video_toolbox_fifo_test_pause_from_env(policy.role);
        #[cfg(not(debug_assertions))]
        let test_pause = None;
        let join = spawn_registered_fifo_writer(
            lifecycle.clone(),
            thread::Builder::new().name(format!("videorc-{:?}-h264-fifo-writer", policy.role)),
            move || {
                run_video_toolbox_fifo_writer_loop(
                    fifo,
                    VideoToolboxH264PipeWriter::for_output(video_output),
                    frame_rx,
                    result_tx,
                    stop,
                    VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE,
                    test_pause,
                );
            },
        )
        .expect("could not start VideoToolbox FIFO writer thread");
        Self {
            frame_tx: Some(frame_tx),
            result_rx,
            join: Some(join),
            lifecycle,
        }
    }

    fn enqueue(
        &self,
        frame: VideoToolboxH264AnnexBFrame,
    ) -> io::Result<VideoToolboxFifoEnqueueOutcome> {
        let tx = self
            .frame_tx
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "H.264 FIFO writer closed"))?;
        match offer_preserving_output_frame(tx, QueuedVideoToolboxFrame { frame }) {
            Ok(PreservingOutputFrameOffer::Enqueued) => {
                Ok(VideoToolboxFifoEnqueueOutcome::Enqueued)
            }
            Ok(PreservingOutputFrameOffer::CapacityPressure(queued)) => Ok(
                VideoToolboxFifoEnqueueOutcome::CapacityPressure(queued.frame),
            ),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "H.264 FIFO writer stopped",
            )),
        }
    }

    fn try_recv_result(&mut self) -> Option<VideoToolboxFifoWriterResult> {
        self.result_rx.try_recv().ok()
    }

    fn close_and_join(&mut self) {
        self.frame_tx.take();
        if let Some(join) = self.join.take()
            && bounded_writer_join(join) == BoundedWriterJoinOutcome::Detached
            && let Some(lifecycle) = self.lifecycle.as_ref()
        {
            lifecycle.mark_detached();
        }
    }
}

/// Join a writer thread with a bounded grace, then DETACH it. A writer blocked
/// on a stalled sink (dead RTMP ingest, wedged fifo consumer) must not wedge
/// session teardown — the unbounded join here was one of the two places a
/// stop against an unresponsive Twitch endpoint hung until Force stop
/// (owner report, 2026-08-19). A detached thread is reaped when the fifo/pipe
/// closes or at process teardown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedWriterJoinOutcome {
    Joined,
    Detached,
}

#[cfg(target_os = "macos")]
fn bounded_writer_join<T>(join: std::thread::JoinHandle<T>) -> BoundedWriterJoinOutcome {
    const WRITER_CLOSE_JOIN_GRACE: Duration = Duration::from_secs(3);
    bounded_writer_join_until(join, Instant::now() + WRITER_CLOSE_JOIN_GRACE)
}

fn bounded_writer_join_until<T>(
    join: std::thread::JoinHandle<T>,
    deadline_at: Instant,
) -> BoundedWriterJoinOutcome {
    while !join.is_finished() {
        if Instant::now() >= deadline_at {
            drop(join);
            return BoundedWriterJoinOutcome::Detached;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = join.join();
    BoundedWriterJoinOutcome::Joined
}

enum PreservingOutputFrameOffer<T> {
    Enqueued,
    CapacityPressure(T),
}

fn offer_preserving_output_frame<T>(
    tx: &std_mpsc::SyncSender<T>,
    frame: T,
) -> std::result::Result<PreservingOutputFrameOffer<T>, T> {
    match tx.try_send(frame) {
        Ok(()) => Ok(PreservingOutputFrameOffer::Enqueued),
        Err(std_mpsc::TrySendError::Full(frame)) => {
            Ok(PreservingOutputFrameOffer::CapacityPressure(frame))
        }
        Err(std_mpsc::TrySendError::Disconnected(frame)) => Err(frame),
    }
}

#[cfg(target_os = "macos")]
impl Drop for VideoToolboxFifoWriter {
    fn drop(&mut self) {
        self.close_and_join();
    }
}

#[cfg(target_os = "macos")]
fn run_video_toolbox_fifo_writer_loop<W: StdWrite>(
    mut sink: W,
    mut h264_pipe_writer: VideoToolboxH264PipeWriter,
    frame_rx: std_mpsc::Receiver<QueuedVideoToolboxFrame>,
    result_tx: std_mpsc::SyncSender<VideoToolboxFifoWriterResult>,
    stop: Arc<AtomicBool>,
    write_stall_tolerance: Duration,
    mut test_pause: Option<VideoToolboxFifoTestPause>,
) {
    let mut written_frames = 0_u64;
    while let Ok(queued) = frame_rx.recv() {
        let encoded_bytes = queued.frame.bytes.len() as u64;
        if let Some(duration) = test_pause
            .as_mut()
            .and_then(|pause| pause.take_before_write(written_frames))
        {
            // Target lives under the crate namespace so the default
            // `RUST_LOG=videorc_backend=info` filter prints the marker the
            // recording-matrix transient-FIFO gate counts.
            tracing::warn!(
                target: "videorc_backend::encoder_bridge",
                test_hook = "videotoolbox-fifo-pause",
                written_frames,
                pause_ms = duration.as_millis() as u64,
                "VIDEORC_TEST_VT_FIFO_PAUSE_FIRED"
            );
            thread::sleep(duration);
        }
        let write_started_at = Instant::now();
        // Queue age is pressure diagnostics, not FIFO liveness. A recording
        // access unit that waited behind transient encoder pressure is still
        // valid content and must receive a fresh write window (#149's raw
        // writer contract). The hard timeout still bounds the complete write.
        let deadline = write_started_at + write_stall_tolerance;
        match h264_pipe_writer.write_frame_until(
            &mut sink,
            &queued.frame,
            &stop,
            deadline,
            write_stall_tolerance,
        ) {
            Ok(()) => {
                written_frames = written_frames.saturating_add(1);
                let _ = result_tx.send(VideoToolboxFifoWriterResult::FrameWritten {
                    encoded_bytes,
                    write_ms: write_started_at.elapsed().as_secs_f64() * 1000.0,
                });
            }
            Err(error) => {
                let _ = result_tx.send(VideoToolboxFifoWriterResult::Error {
                    message: error.to_string(),
                    downstream_closed: io_error_is_downstream_closed(&error),
                });
                return;
            }
        }
    }
    if !stop.load(Ordering::Relaxed)
        && let Err(error) = sink.flush()
    {
        let _ = result_tx.send(VideoToolboxFifoWriterResult::Error {
            message: error.to_string(),
            downstream_closed: io_error_is_downstream_closed(&error),
        });
    }
}

/// EPIPE/EOF class: the reader (FFmpeg) went away. The writer must stop, but
/// the SESSION verdict belongs to the process exit status, not this error.
/// Windows `ERROR_NO_DATA` (232) is the named-pipe equivalent of Unix EPIPE;
/// some Windows runtimes report it as `Other` rather than `BrokenPipe`.
fn io_error_is_downstream_closed(error: &io::Error) -> bool {
    #[cfg(target_os = "windows")]
    let os_pipe_closing = error.raw_os_error() == Some(232); // ERROR_NO_DATA
    #[cfg(unix)]
    let os_pipe_closing = error.raw_os_error() == Some(libc::EPIPE);
    #[cfg(not(any(target_os = "windows", unix)))]
    let os_pipe_closing = false;

    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::WriteZero | io::ErrorKind::UnexpectedEof
    ) || os_pipe_closing
}

#[cfg(target_os = "macos")]
enum VideoToolboxH264PipeWriter {
    AnnexB,
    MpegTs {
        writer: MpegTsH264Writer,
        access_unit_buffer: Vec<u8>,
        base_pts_90khz: Option<u64>,
    },
}

#[cfg(target_os = "macos")]
impl VideoToolboxH264PipeWriter {
    fn for_output(video_output: EncoderBridgeVideoOutput) -> Self {
        match video_output {
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs
            | EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs => Self::MpegTs {
                writer: MpegTsH264Writer::new(),
                access_unit_buffer: Vec::new(),
                base_pts_90khz: None,
            },
            EncoderBridgeVideoOutput::RawYuv420p
            | EncoderBridgeVideoOutput::VideoToolboxH264AnnexB => Self::AnnexB,
        }
    }

    #[cfg(test)]
    fn write_frame<W: StdWrite>(
        &mut self,
        sink: &mut W,
        frame: &VideoToolboxH264AnnexBFrame,
    ) -> io::Result<()> {
        let bytes = self.frame_bytes(frame)?;
        sink.write_all(bytes)
    }

    fn write_frame_until<W: StdWrite>(
        &mut self,
        sink: &mut W,
        frame: &VideoToolboxH264AnnexBFrame,
        stop: &AtomicBool,
        deadline: Instant,
        write_stall_tolerance: Duration,
    ) -> io::Result<()> {
        let bytes = self.frame_bytes(frame)?;
        write_all_until(
            sink,
            bytes,
            stop,
            deadline,
            write_stall_tolerance,
            // The stall tolerance also bounds the whole write, so a reader
            // that is merely starved is waited out (plan 087).
            write_stall_tolerance.max(FIFO_FRAME_WRITE_HARD_TIMEOUT),
            // Stop closes the sender and prevents new access units. Finish the
            // one already in flight so an ordinary user stop cannot manufacture
            // a bridge failure and strand a complete recording as recovery MKV.
            false,
        )
    }

    fn frame_bytes<'a>(
        &'a mut self,
        frame: &'a VideoToolboxH264AnnexBFrame,
    ) -> io::Result<&'a [u8]> {
        match self {
            Self::AnnexB => Ok(&frame.bytes),
            Self::MpegTs {
                writer,
                access_unit_buffer,
                base_pts_90khz,
            } => {
                let raw_pts_90khz = timing_to_90khz(
                    frame.timing.presentation_time_value,
                    frame.timing.presentation_time_scale,
                )
                .ok_or_else(|| {
                    io::Error::other("VideoToolbox frame timing cannot be mapped to MPEG-TS PTS")
                })?;
                // Rebase to the first frame: VideoToolbox stamps carry the
                // session-startup offset (seconds of host time), while the
                // audio leg starts at the shared video epoch = first frame.
                // Without this the container starts video ~startup-latency
                // AFTER audio (plan 023: 4000ms skew in the split baseline).
                let base = *base_pts_90khz.get_or_insert(raw_pts_90khz);
                let pts_90khz = raw_pts_90khz.saturating_sub(base);
                access_unit_buffer.clear();
                writer
                    .write_h264_access_unit(access_unit_buffer, pts_90khz, &frame.bytes)
                    .map(|_| ())?;
                Ok(access_unit_buffer)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FifoWriteWait {
    Yield,
    Sleep(Duration),
}

trait FifoWriteTiming {
    fn now(&self) -> Instant;
    fn wait(&mut self, action: FifoWriteWait);
}

struct SystemFifoWriteTiming;

impl FifoWriteTiming for SystemFifoWriteTiming {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait(&mut self, action: FifoWriteWait) {
        match action {
            FifoWriteWait::Yield => thread::yield_now(),
            FifoWriteWait::Sleep(duration) => thread::sleep(duration),
        }
    }
}

struct FifoWriteBudget {
    deadline: Instant,
    progress_timeout: Duration,
    hard_timeout: Duration,
    cancel_on_stop: bool,
}

fn write_all_until<W: StdWrite>(
    sink: &mut W,
    bytes: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
    progress_timeout: Duration,
    hard_timeout: Duration,
    cancel_on_stop: bool,
) -> io::Result<()> {
    write_all_until_with_timing(
        sink,
        bytes,
        stop,
        FifoWriteBudget {
            deadline,
            progress_timeout,
            hard_timeout,
            cancel_on_stop,
        },
        &mut SystemFifoWriteTiming,
    )
}

// Production and deterministic pressure tests execute the same byte-delivery
// loop. Only the monotonic clock and OS retry wait are replaceable.
fn write_all_until_with_timing<W: StdWrite>(
    sink: &mut W,
    mut bytes: &[u8],
    stop: &AtomicBool,
    budget: FifoWriteBudget,
    timing: &mut impl FifoWriteTiming,
) -> io::Result<()> {
    let FifoWriteBudget {
        mut deadline,
        progress_timeout,
        hard_timeout,
        cancel_on_stop,
    } = budget;
    let hard_deadline = timing
        .now()
        .checked_add(hard_timeout)
        .unwrap_or_else(|| timing.now());
    let mut consecutive_no_progress = 0_u32;
    while !bytes.is_empty() {
        if cancel_on_stop && stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Encoder FIFO writer stopped during a bounded write",
            ));
        }
        if timing.now() >= deadline || timing.now() >= hard_deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Encoder FIFO write exceeded the complete-frame delivery budget",
            ));
        }
        match sink.write(bytes) {
            Ok(0) => {
                consecutive_no_progress = consecutive_no_progress.saturating_add(1);
                wait_for_fifo_write_progress(
                    consecutive_no_progress,
                    deadline.min(hard_deadline),
                    timing,
                );
            }
            Ok(written) => {
                bytes = &bytes[written..];
                consecutive_no_progress = 0;
                // Raw frames are indivisible. Once part of one reaches FFmpeg,
                // aborting on the original queue-age deadline leaves a terminal
                // short packet and corrupts/truncates the recording. Continued
                // byte progress proves the reader is alive, so use a sliding
                // no-progress deadline until this frame is complete.
                if !bytes.is_empty() {
                    deadline = timing
                        .now()
                        .checked_add(progress_timeout)
                        .unwrap_or_else(|| timing.now())
                        .min(hard_deadline);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                consecutive_no_progress = consecutive_no_progress.saturating_add(1);
                wait_for_fifo_write_progress(
                    consecutive_no_progress,
                    deadline.min(hard_deadline),
                    timing,
                );
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Where the D3D11 writer's schedule slots went in one diagnostics window
/// (#1042): a frame the compositor published but the latest-wins store
/// replaced before this writer read it is `overwritten`; a slot that found
/// no newer frame than the last one submitted, even after waiting, is
/// `empty_slots`.
#[cfg(target_os = "windows")]
#[derive(Debug, Default)]
struct WindowsD3d11WriterSlotLoss {
    overwritten: u64,
    empty_slots: u64,
    /// Slots that found no new frame at their deadline and got one while
    /// waiting inside the slot.
    empty_slots_filled: u64,
    late_ticks: u64,
    lag_max_ms: Option<f64>,
    poll_max_ms: f64,
    submit_max_ms: f64,
    submit_total_ms: f64,
    submits: u64,
    /// Slots whose frame the encoder refused at first and accepted on a
    /// retry within the same slot.
    backpressure_recovered: u64,
}

#[cfg(target_os = "windows")]
impl WindowsD3d11WriterSlotLoss {
    fn observe_lag(&mut self, lag_ms: f64) {
        self.lag_max_ms = Some(
            self.lag_max_ms
                .map_or(lag_ms, |current| current.max(lag_ms)),
        );
    }

    fn observe_poll(&mut self, elapsed: Duration) {
        self.poll_max_ms = self.poll_max_ms.max(elapsed.as_secs_f64() * 1000.0);
    }

    fn observe_submit(&mut self, elapsed: Duration) {
        let ms = elapsed.as_secs_f64() * 1000.0;
        self.submit_max_ms = self.submit_max_ms.max(ms);
        self.submit_total_ms += ms;
        self.submits = self.submits.saturating_add(1);
    }

    fn submit_mean_ms(&self) -> f64 {
        if self.submits == 0 {
            0.0
        } else {
            self.submit_total_ms / self.submits as f64
        }
    }

    fn lost_or_rescued_a_slot(&self, pressure_skips: u64) -> bool {
        pressure_skips > 0
            || self.backpressure_recovered > 0
            || self.overwritten > 0
            || self.empty_slots_filled > 0
            || self.late_ticks > 0
    }
}

/// #1042: how long a D3D11 writer slot that found no new frame at its
/// deadline waits for one. The compositor and the writer run separate
/// clocks at the same rate, so on a loaded GPU (Intel UHD 620 at 1080p60)
/// a frame lands a few milliseconds after the deadline it was meant for.
/// Giving the slot up left a one-frame hole and pushed that frame into the
/// next slot, where the following frame then overwrote it. Waiting up to
/// half an interval gives the late frame its own slot; anything later is
/// the next slot's, so the wait never costs the schedule a tick.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_empty_slot_wait_until(
    next_slot_due: Instant,
    frame_interval: Duration,
) -> Instant {
    next_slot_due
        .checked_sub(frame_interval / 2)
        .unwrap_or(next_slot_due)
}

#[cfg(target_os = "windows")]
struct WindowsD3d11RecordingWriterParams {
    session_id: String,
    target_fps: u32,
    fifo: crate::fifo::WriteEnd,
    input: WindowsD3d11EncoderTicketSource,
    stop: Arc<AtomicBool>,
    terminal_failure: Arc<StdMutex<Option<String>>>,
    startup_ready_tx: Option<oneshot::Sender<std::result::Result<(), String>>>,
    diagnostics_tx: watch::Sender<Option<EncoderBridgeWriterEvent>>,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    video_epoch: Arc<SessionEpoch>,
    /// #3116: the recording (or shared) leg feeds the session's
    /// [`crate::diagnostics::RECORDING_FRAME_ACCOUNTING`], as the CPU
    /// writer does; a dedicated stream writer must not count twice.
    accounts_session_frames: bool,
}

/// #3116: the D3D11 writer's counts for the whole session. Its diagnostics
/// window resets every [`ENCODER_BRIDGE_DIAGNOSTIC_WINDOW`], but every reader
/// of the bridge's frame counters (the frame-accounting line at Stop, the
/// stream and acceptance gates) reads them as session totals, as the CPU
/// writer reports them. A 225 s take once read "25 encoded frames": the last
/// window's.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct WindowsD3d11WriterTotals {
    submitted_frames: u64,
    output_frames: u64,
    output_bytes: u64,
    pressure_skips: u64,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsD3d11WriterTotals {
    /// These totals with an open window's counts added.
    const fn with_window(
        self,
        submitted_frames: u64,
        output_frames: u64,
        output_bytes: u64,
        pressure_skips: u64,
    ) -> Self {
        Self {
            submitted_frames: self.submitted_frames.saturating_add(submitted_frames),
            output_frames: self.output_frames.saturating_add(output_frames),
            output_bytes: self.output_bytes.saturating_add(output_bytes),
            pressure_skips: self.pressure_skips.saturating_add(pressure_skips),
        }
    }

    /// The bridge's session counters from these totals; the window's rates
    /// and percentiles are the caller's.
    fn runtime_stats(self) -> EncoderBridgeRuntimeStats {
        EncoderBridgeRuntimeStats {
            output_queue_capacity_pressure_events: self.pressure_skips,
            zero_copy_frames: self.submitted_frames,
            video_toolbox_output_frames: self.output_frames,
            video_toolbox_output_bytes: self.output_bytes,
            ..Default::default()
        }
    }
}

/// #3116 review: the D3D11 writer's "submitted" and "mf" counts are inputs
/// Media Foundation's `ProcessInput` took, as each progress from the encoder
/// worker reports them, not inputs its queue accepted. The recording leg
/// feeds the session's Media Foundation count with them.
#[cfg(any(target_os = "windows", test))]
struct WindowsD3d11AcceptedInputs {
    accounts_session_frames: bool,
    window: u64,
    /// #3116 review: the current generation's worker's count of inputs Media
    /// Foundation took and no progress has carried yet. Held by the writer:
    /// a retiring generation clears its encoder registry (and recovery stops
    /// the old pump) before the writer installs the replacement, so the
    /// client can no longer find that worker by then.
    generation: Option<WindowsD3d11GenerationAcceptedInputs>,
}

/// Takes what one generation's encoder worker accepted since it was last
/// asked; see [`WindowsD3d11AcceptedInputs::adopt_generation`].
#[cfg(any(target_os = "windows", test))]
type WindowsD3d11GenerationAcceptedInputs = Box<dyn Fn() -> u64 + Send>;

#[cfg(any(target_os = "windows", test))]
impl WindowsD3d11AcceptedInputs {
    const fn new(accounts_session_frames: bool) -> Self {
        Self {
            accounts_session_frames,
            window: 0,
            generation: None,
        }
    }

    /// #3116 review: the writer now feeds `generation`'s encoder. What the
    /// retiring generation's worker took since the last progress is counted
    /// first, or a recovery loses it from the take.
    fn adopt_generation(&mut self, generation: Option<WindowsD3d11GenerationAcceptedInputs>) {
        self.collect_generation();
        self.generation = generation;
    }

    /// What the current generation's worker took since the last progress,
    /// also after it failed: its poll then answers only the error.
    fn collect_generation(&mut self) {
        if let Some(inputs) = self.generation.as_ref().map(|take| take()) {
            self.take(inputs);
        }
    }

    /// One progress's acceptances.
    fn take(&mut self, accepted: u64) {
        self.window = self.window.saturating_add(accepted);
        if self.accounts_session_frames {
            crate::diagnostics::RECORDING_FRAME_ACCOUNTING.record_mf_submitted_frames(accepted);
        }
    }

    /// The open window's acceptances; the window starts again.
    fn take_window(&mut self) -> u64 {
        std::mem::take(&mut self.window)
    }
}

#[cfg(target_os = "windows")]
fn write_windows_d3d11_recording_frames(params: WindowsD3d11RecordingWriterParams) {
    let WindowsD3d11RecordingWriterParams {
        session_id,
        target_fps,
        mut fifo,
        input,
        stop,
        terminal_failure,
        mut startup_ready_tx,
        diagnostics_tx,
        diagnostics_context,
        video_epoch,
        accounts_session_frames,
    } = params;
    let target_fps = target_fps.max(1);
    let frame_interval = Duration::from_secs_f64(1.0 / f64::from(target_fps));
    let encoder_started_at = Instant::now();
    let mut generation_started_at = encoder_started_at;
    let mut next_frame_at = encoder_started_at;
    let mut schedule_index = 0_u64;
    let mut last_submitted_sequence = None;
    // Set with the first picture the encoder takes; see
    // [`windows_d3d11_pts_shift_100ns`].
    let mut pts_shift_100ns = None;
    let mut first_output_written = false;
    let mut window_started_at = Instant::now();
    let mut input_frames = 0_u64;
    let mut output_frames = 0_u64;
    let mut output_bytes = 0_u64;
    let mut fifo_write_times_ms = Vec::with_capacity(128);
    let mut ts_writer = MediaFoundationTsWriter::new(&video_epoch);
    let mut pressure_skips = 0_u64;
    // Closed windows; the open one is added when a snapshot is sent.
    let mut totals = WindowsD3d11WriterTotals::default();
    // #3116 review: inputs Media Foundation took, as each progress reports.
    let mut accepted = WindowsD3d11AcceptedInputs::new(accounts_session_frames);
    let mut max_source_age_ms = None;
    let mut source_age_times_ms = Vec::with_capacity(128);
    let mut terminal_error = None;
    let mut current_input = input.current();
    let mut recovery_wait_started_at = None;
    // #1042: where the frames between the compositor and the encoder go.
    let mut slot_loss = WindowsD3d11WriterSlotLoss::default();
    let stall_evidence = crate::output_stall_cause::for_session(&session_id);
    let mut stall_track = WindowsD3d11StallTrack {
        evidence: &stall_evidence,
        track: windows_d3d11_stall_track_name(current_input.role),
        pts_zero_at: encoder_started_at,
    };
    let mut deadline_lag_times_ms = Vec::with_capacity(128);
    let mut writer_active_times_ms = Vec::with_capacity(128);
    // The frame store is single-slot latest-wins: a publish that lands while
    // this loop sleeps destroys the previous frame before it is read. Track
    // the newest sequence we have seen published so the pacing wait below can
    // wake the moment fresh work exists instead of one clock period late.
    let mut last_seen_published = current_input.latest_published_sequence();

    if let Err(error) = validate_windows_d3d11_encoder_input(&current_input) {
        finish_windows_d3d11_writer_failure(
            &terminal_failure,
            &mut startup_ready_tx,
            &diagnostics_tx,
            &session_id,
            target_fps,
            diagnostics_context,
            EncoderBridgeRuntimeStats::default(),
            error,
        );
        return;
    }
    accepted.adopt_generation(windows_d3d11_generation_accepted_inputs(&current_input));

    'ticks: while !stop.load(Ordering::Relaxed) {
        if let Some(error) = current_input.terminal_error() {
            match wait_for_windows_d3d11_generation_replacement(
                &input,
                &current_input,
                &mut recovery_wait_started_at,
                format!(
                    "Unified D3D11 media pump stopped before the {:?} encoder input: {error}",
                    current_input.role
                ),
            ) {
                Ok(Some(replacement)) => {
                    accepted
                        .adopt_generation(windows_d3d11_generation_accepted_inputs(&replacement));
                    current_input = replacement;
                    last_submitted_sequence = None;
                    last_seen_published = current_input.latest_published_sequence();
                    recovery_wait_started_at = None;
                    generation_started_at = Instant::now();
                    next_frame_at = generation_started_at;
                    schedule_index =
                        windows_d3d11_schedule_index_at(encoder_started_at.elapsed(), target_fps);
                }
                Ok(None) => {}
                Err(error) => {
                    terminal_error = Some(error);
                    break;
                }
            }
            continue;
        }
        let now = Instant::now();
        if now < next_frame_at {
            // Bounded wait for the scheduled tick, cut short as soon as the
            // pump publishes a sequence newer than the last one observed.
            // Polling at 1ms costs at most ~33 wakeups per second while
            // preserving the wall-anchored CFR schedule.
            let mut wait_now = now;
            while wait_now < next_frame_at {
                let published = current_input.latest_published_sequence();
                if windows_d3d11_primary_sequence_is_newer(published, last_seen_published) {
                    last_seen_published = published;
                    break;
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(WINDOWS_D3D11_ENCODER_DRAIN_POLL_INTERVAL);
                wait_now = Instant::now();
            }
            let published = current_input.latest_published_sequence();
            if windows_d3d11_primary_sequence_is_newer(published, last_seen_published) {
                last_seen_published = published;
            }
        }
        let active_started_at = Instant::now();
        let tick_lag = active_started_at.saturating_duration_since(next_frame_at);
        if tick_lag >= ENCODER_BRIDGE_DEADLINE_LAG_THRESHOLD {
            let lag_ms = tick_lag.as_secs_f64() * 1000.0;
            deadline_lag_times_ms.push(lag_ms);
            slot_loss.observe_lag(lag_ms);
            if tick_lag >= frame_interval {
                slot_loss.late_ticks = slot_loss.late_ticks.saturating_add(1);
            }
        }
        next_frame_at += frame_interval;
        schedule_index = schedule_index.saturating_add(1);

        let mut queue_depth = match current_input.client.poll_encoder(current_input.role) {
            Ok(progress) => {
                let queue_depth = progress.status.pending_frame_count as u64;
                if let Err(error) = write_windows_d3d11_encoder_progress(
                    progress,
                    &mut fifo,
                    &mut ts_writer,
                    &stop,
                    &mut output_frames,
                    &mut output_bytes,
                    &mut fifo_write_times_ms,
                    &mut accepted,
                    stall_track,
                ) {
                    terminal_error = Some(format!(
                        "{:?} D3D11 Media Foundation output stopped: {error}",
                        current_input.role
                    ));
                    break;
                }
                queue_depth
            }
            Err(error) => {
                // #3116 review: a worker that failed after Media Foundation
                // took inputs still counts them, before a replacement
                // generation (or the end of the take) drops the worker.
                accepted.collect_generation();
                match wait_for_windows_d3d11_generation_replacement(
                    &input,
                    &current_input,
                    &mut recovery_wait_started_at,
                    format!(
                        "Polling the {:?} D3D11 Media Foundation encoder failed: {error}",
                        current_input.role
                    ),
                ) {
                    Ok(Some(replacement)) => {
                        accepted.adopt_generation(windows_d3d11_generation_accepted_inputs(
                            &replacement,
                        ));
                        current_input = replacement;
                        last_submitted_sequence = None;
                        last_seen_published = current_input.latest_published_sequence();
                        recovery_wait_started_at = None;
                        generation_started_at = Instant::now();
                        next_frame_at = generation_started_at;
                        schedule_index = windows_d3d11_schedule_index_at(
                            encoder_started_at.elapsed(),
                            target_fps,
                        );
                    }
                    Ok(None) => {}
                    Err(error) => terminal_error = Some(error),
                }
                if terminal_error.is_some() {
                    break;
                }
                continue;
            }
        };

        slot_loss.observe_poll(active_started_at.elapsed());
        let mut slot_frame = current_input
            .latest_ticket()
            .filter(|(sequence, _, _)| last_submitted_sequence != Some(*sequence));
        if slot_frame.is_none() {
            // #1042: the frame meant for this slot may land a few
            // milliseconds after its deadline; wait for it inside the slot.
            let wait_until = windows_d3d11_empty_slot_wait_until(next_frame_at, frame_interval);
            while slot_frame.is_none()
                && Instant::now() < wait_until
                && !stop.load(Ordering::Relaxed)
            {
                thread::sleep(WINDOWS_D3D11_ENCODER_DRAIN_POLL_INTERVAL);
                let published = current_input.latest_published_sequence();
                if windows_d3d11_primary_sequence_is_newer(published, last_seen_published) {
                    last_seen_published = published;
                    slot_frame = current_input
                        .latest_ticket()
                        .filter(|(sequence, _, _)| last_submitted_sequence != Some(*sequence));
                }
            }
            if slot_frame.is_some() {
                slot_loss.empty_slots_filled = slot_loss.empty_slots_filled.saturating_add(1);
            } else {
                slot_loss.empty_slots = slot_loss.empty_slots.saturating_add(1);
            }
        }
        if let Some((sequence, captured_at, ticket)) = slot_frame {
            let source_age_ms = captured_at.elapsed().as_millis() as u64;
            max_source_age_ms = Some(
                max_source_age_ms.map_or(source_age_ms, |current: u64| current.max(source_age_ms)),
            );
            source_age_times_ms.push(source_age_ms as f64);
            let pts_100ns =
                scheduled_windows_d3d11_time_100ns(schedule_index.saturating_sub(1), target_fps);
            let next_pts_100ns = scheduled_windows_d3d11_time_100ns(schedule_index, target_fps);
            let duration_100ns = next_pts_100ns.saturating_sub(pts_100ns).max(1);
            // #1075: a refused frame (no input credit yet) used to skip its
            // tick for good, and a 1080p30 take came up 3% short. The credit
            // came back 2-13 ms later on the GTX 1650 SUPER, so poll the
            // encoder and submit the newest frame at this tick's time.
            let mut submission = (sequence, captured_at, ticket);
            let mut refused_since: Option<Instant> = None;
            loop {
                let (sequence, captured_at, ticket) = submission;
                let submit_started_at = Instant::now();
                let picture_at = recording_epoch(captured_at, submit_started_at, frame_interval);
                let shift = pts_shift_100ns.unwrap_or_else(|| {
                    windows_d3d11_pts_shift_100ns(
                        pts_100ns,
                        picture_at,
                        video_epoch.get().copied().unwrap_or(picture_at),
                    )
                });
                let submitted = current_input.client.submit_encoder_texture(
                    ticket,
                    pts_100ns.saturating_add(shift),
                    duration_100ns,
                    encoder_started_at.elapsed().as_micros() as u64,
                );
                slot_loss.observe_submit(submit_started_at.elapsed());
                match submitted {
                    Ok(progress) => {
                        if pts_shift_100ns.is_none() {
                            // #3322: audio sample zero is the first submitted
                            // picture's own time, as on the CPU path, however
                            // long the encoder holds that picture. Taking the
                            // time when its access unit came out put all sound
                            // that much ahead of the picture.
                            let _ = video_epoch.set(picture_at);
                            pts_shift_100ns = Some(shift);
                            stall_track.pts_zero_at =
                                windows_d3d11_pts_zero_at(encoder_started_at, shift);
                            tracing::info!(
                                role = ?current_input.role,
                                picture_age_ms = submit_started_at
                                    .saturating_duration_since(captured_at)
                                    .as_millis() as u64,
                                first_pts_ms = pts_100ns.saturating_add(shift) / 10_000,
                                "D3D11 writer's first picture placed on the audio clock"
                            );
                        }
                        if let Some(previous) = last_submitted_sequence {
                            slot_loss.overwritten = slot_loss.overwritten.saturating_add(
                                sequence.saturating_sub(previous).saturating_sub(1),
                            );
                        }
                        if refused_since.is_some() {
                            slot_loss.backpressure_recovered =
                                slot_loss.backpressure_recovered.saturating_add(1);
                        }
                        last_submitted_sequence = Some(sequence);
                        input_frames = input_frames.saturating_add(1);
                        if accounts_session_frames {
                            // Every submission is a frame the encoder has not
                            // had: the writer never re-feeds a sequence. Its
                            // Media Foundation submit is counted when
                            // `ProcessInput` takes it (`accepted`).
                            crate::diagnostics::RECORDING_FRAME_ACCOUNTING
                                .record_bridge_input(crate::diagnostics::BridgeInputKind::Fresh);
                        }
                        queue_depth = progress.status.pending_frame_count as u64;
                        stall_track.submitted(progress.status.pending_frame_count);
                        if let Err(error) = write_windows_d3d11_encoder_progress(
                            progress,
                            &mut fifo,
                            &mut ts_writer,
                            &stop,
                            &mut output_frames,
                            &mut output_bytes,
                            &mut fifo_write_times_ms,
                            &mut accepted,
                            stall_track,
                        ) {
                            terminal_error = Some(format!(
                                "{:?} D3D11 Media Foundation output stopped: {error}",
                                current_input.role
                            ));
                            break 'ticks;
                        }
                        break;
                    }
                    Err(failure) => {
                        if let Some(progress) = failure.progress
                            && let Err(error) = write_windows_d3d11_encoder_progress(
                                *progress,
                                &mut fifo,
                                &mut ts_writer,
                                &stop,
                                &mut output_frames,
                                &mut output_bytes,
                                &mut fifo_write_times_ms,
                                &mut accepted,
                                stall_track,
                            )
                        {
                            terminal_error = Some(format!(
                                "{:?} D3D11 Media Foundation output stopped: {error}",
                                current_input.role
                            ));
                            break 'ticks;
                        }
                        if windows_d3d11_submission_is_backpressure(failure.error.code) {
                            let refused_at = *refused_since.get_or_insert_with(Instant::now);
                            if stop.load(Ordering::Relaxed)
                                || !windows_d3d11_backpressure_retry_allowed(
                                    refused_at.elapsed(),
                                    frame_interval,
                                )
                            {
                                pressure_skips = pressure_skips.saturating_add(1);
                                break;
                            }
                            thread::sleep(WINDOWS_D3D11_ENCODER_DRAIN_POLL_INTERVAL);
                            // A failed poll is the next tick's to recover.
                            let Ok(progress) =
                                current_input.client.poll_encoder(current_input.role)
                            else {
                                pressure_skips = pressure_skips.saturating_add(1);
                                break;
                            };
                            if let Err(error) = write_windows_d3d11_encoder_progress(
                                progress,
                                &mut fifo,
                                &mut ts_writer,
                                &stop,
                                &mut output_frames,
                                &mut output_bytes,
                                &mut fifo_write_times_ms,
                                &mut accepted,
                                stall_track,
                            ) {
                                terminal_error = Some(format!(
                                    "{:?} D3D11 Media Foundation output stopped: {error}",
                                    current_input.role
                                ));
                                break 'ticks;
                            }
                            // The refused ticket was released; lease the newest frame.
                            let Some(newest) = current_input.latest_ticket() else {
                                pressure_skips = pressure_skips.saturating_add(1);
                                break;
                            };
                            submission = newest;
                            continue;
                        }
                        match wait_for_windows_d3d11_generation_replacement(
                            &input,
                            &current_input,
                            &mut recovery_wait_started_at,
                            format!(
                                "{:?} D3D11 Media Foundation surface submission failed: {}",
                                current_input.role, failure.error
                            ),
                        ) {
                            Ok(Some(replacement)) => {
                                accepted.adopt_generation(
                                    windows_d3d11_generation_accepted_inputs(&replacement),
                                );
                                current_input = replacement;
                                last_submitted_sequence = None;
                                recovery_wait_started_at = None;
                                generation_started_at = Instant::now();
                                next_frame_at = generation_started_at;
                                schedule_index = windows_d3d11_schedule_index_at(
                                    encoder_started_at.elapsed(),
                                    target_fps,
                                );
                            }
                            Ok(None) => {}
                            Err(error) => terminal_error = Some(error),
                        }
                        if terminal_error.is_some() {
                            break 'ticks;
                        }
                        continue 'ticks;
                    }
                }
            }
        }
        writer_active_times_ms.push(active_started_at.elapsed().as_secs_f64() * 1000.0);
        // A complete poll/submission iteration proves that the current media
        // generation is responsive again; only consecutive failures share a
        // bounded recovery deadline.
        recovery_wait_started_at = None;

        if !first_output_written && output_frames > 0 {
            first_output_written = true;
            signal_encoder_bridge_startup(&mut startup_ready_tx, Ok(()));
        }
        if !first_output_written
            && generation_started_at.elapsed() >= RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT
        {
            terminal_error = Some(format!(
                "{:?} D3D11 Media Foundation encoder did not deliver a startup access unit within {}ms",
                current_input.role,
                RAW_VIDEO_FIFO_STARTUP_PRIME_TIMEOUT.as_millis()
            ));
            break;
        }
        if window_started_at.elapsed() >= ENCODER_BRIDGE_DIAGNOSTIC_WINDOW {
            let window_pressure_skips = pressure_skips;
            totals = totals.with_window(
                accepted.take_window(),
                output_frames,
                output_bytes,
                pressure_skips,
            );
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                session_id.clone(),
                target_fps,
                EncoderBridgeRuntimeStats {
                    queue_depth,
                    input_fps: measured_input_fps(input_frames, window_started_at),
                    source_to_encode_age_ms: max_source_age_ms,
                    source_to_encode_age_p95_ms: p95_ms(&source_age_times_ms),
                    video_toolbox_fifo_write_p95_ms: p95_ms(&fifo_write_times_ms),
                    writer_active_p95_ms: p95_ms(&writer_active_times_ms),
                    deadline_lag_p95_ms: p95_ms(&deadline_lag_times_ms),
                    deadline_lag_max_ms: slot_loss.lag_max_ms,
                    late_deadline_ticks: slot_loss.late_ticks,
                    ..totals.runtime_stats()
                },
                diagnostics_context,
                None,
            );
            // A window that lost or rescued a slot is worth a line in the
            // log; a clean one stays at debug so long recordings stay quiet.
            macro_rules! log_writer_window {
                ($level:ident) => {
                    tracing::$level!(
                        role = ?current_input.role,
                        submitted = input_frames,
                        overwritten = slot_loss.overwritten,
                        empty_slots = slot_loss.empty_slots,
                        empty_slots_filled = slot_loss.empty_slots_filled,
                        backpressure = window_pressure_skips,
                        backpressure_recovered = slot_loss.backpressure_recovered,
                        late_ticks = slot_loss.late_ticks,
                        lag_max_ms = slot_loss.lag_max_ms.unwrap_or(0.0),
                        poll_max_ms = slot_loss.poll_max_ms,
                        submit_max_ms = slot_loss.submit_max_ms,
                        submit_mean_ms = slot_loss.submit_mean_ms(),
                        "D3D11 encoder writer window (#1042)"
                    )
                };
            }
            if slot_loss.lost_or_rescued_a_slot(window_pressure_skips) {
                log_writer_window!(info);
            } else {
                log_writer_window!(debug);
            }
            slot_loss = WindowsD3d11WriterSlotLoss::default();
            deadline_lag_times_ms.clear();
            writer_active_times_ms.clear();
            input_frames = 0;
            output_frames = 0;
            output_bytes = 0;
            pressure_skips = 0;
            max_source_age_ms = None;
            source_age_times_ms.clear();
            fifo_write_times_ms.clear();
            window_started_at = Instant::now();
        }
    }

    if terminal_error.is_none() {
        match current_input.client.drain_encoder(
            current_input.role,
            u32::try_from(MEDIA_FOUNDATION_DRAIN_TIMEOUT.as_millis()).unwrap_or(2_000),
        ) {
            Ok(progress) => {
                if let Err(error) = write_windows_d3d11_encoder_progress(
                    progress,
                    &mut fifo,
                    &mut ts_writer,
                    &stop,
                    &mut output_frames,
                    &mut output_bytes,
                    &mut fifo_write_times_ms,
                    &mut accepted,
                    stall_track,
                ) {
                    terminal_error = Some(format!(
                        "Draining {:?} D3D11 Media Foundation output failed: {error}",
                        current_input.role
                    ));
                }
            }
            Err(error) => {
                terminal_error = Some(format!(
                    "Draining the {:?} D3D11 Media Foundation encoder failed: {error}",
                    current_input.role
                ));
            }
        }
    }
    // #3116 review: inputs accepted after the last successful poll (a
    // terminal error skips the drain), counted whether or not the FIFO
    // still takes output. What shutdown hands back was accepted too. The
    // writer's own hold reaches a worker its retired generation dropped.
    accepted.collect_generation();
    if let Ok(progress) = current_input
        .client
        .shutdown_encoder(current_input.role, 2_000)
    {
        accepted.take(progress.accepted_inputs);
    }
    if terminal_error.is_none()
        && let Err(error) = fifo.flush()
    {
        terminal_error = Some(format!(
            "Flushing {:?} D3D11 Media Foundation FIFO failed: {error}",
            current_input.role
        ));
    }
    // #3116: the last window and the drained frames, so the snapshot the
    // stop path reads counts the whole take, a failed one too.
    let session_stats = EncoderBridgeRuntimeStats {
        input_fps: measured_input_fps(input_frames, window_started_at),
        ..totals
            .with_window(
                accepted.take_window(),
                output_frames,
                output_bytes,
                pressure_skips,
            )
            .runtime_stats()
    };
    let failure = terminal_error.filter(|error| {
        !(io_error_message_is_downstream_closed(error) && stop.load(Ordering::Relaxed))
    });
    if failure.is_none() {
        emit_encoder_bridge_diagnostics_from_thread(
            &diagnostics_tx,
            session_id.clone(),
            target_fps,
            session_stats,
            diagnostics_context,
            None,
        );
    }
    if let Some(error) = failure {
        finish_windows_d3d11_writer_failure(
            &terminal_failure,
            &mut startup_ready_tx,
            &diagnostics_tx,
            &session_id,
            target_fps,
            diagnostics_context,
            session_stats,
            error,
        );
    } else if !first_output_written {
        signal_encoder_bridge_startup(
            &mut startup_ready_tx,
            Err("D3D11 encoder bridge stopped before startup completed".to_string()),
        );
    }
}

#[cfg(target_os = "windows")]
fn wait_for_windows_d3d11_generation_replacement(
    input: &WindowsD3d11EncoderTicketSource,
    current: &WindowsD3d11EncoderTicketSourceSnapshot,
    recovery_wait_started_at: &mut Option<Instant>,
    cause: String,
) -> Result<Option<WindowsD3d11EncoderTicketSourceSnapshot>, String> {
    if current.recovery_count() != 0 {
        return Err(format!(
            "Recovered unified D3D11 generation {} failed again before the {:?} encoder input: {cause}",
            current.generation(),
            current.role
        ));
    }
    let recovery_started_at = recovery_wait_started_at.get_or_insert_with(Instant::now);
    let observed_generation = current.generation();
    if recovery_started_at.elapsed() >= WINDOWS_D3D11_GENERATION_RECOVERY_TIMEOUT {
        return Err(format!(
            "Unified D3D11 generation {observed_generation} was not replaced before the {:?} encoder recovery deadline: {cause}",
            current.role
        ));
    }
    let Some(replacement) = input
        .wait_for_generation_change(observed_generation, WINDOWS_D3D11_GENERATION_RECOVERY_POLL)
    else {
        return Ok(None);
    };
    validate_windows_d3d11_encoder_input(&replacement)?;
    Ok(Some(replacement))
}

#[cfg(target_os = "windows")]
fn windows_d3d11_schedule_index_at(elapsed: Duration, fps: u32) -> u64 {
    let frame_index = elapsed.as_nanos().saturating_mul(u128::from(fps.max(1))) / 1_000_000_000;
    u64::try_from(frame_index).unwrap_or(u64::MAX)
}

/// #3116 review: the writer's hold on `input`'s encoder worker for the inputs
/// Media Foundation took, taken while its generation is live (the writer
/// validated it just now) so it still answers after that generation retires.
#[cfg(target_os = "windows")]
fn windows_d3d11_generation_accepted_inputs(
    input: &WindowsD3d11EncoderTicketSourceSnapshot,
) -> Option<WindowsD3d11GenerationAcceptedInputs> {
    let worker = input.client.encoder_accepted_inputs(input.role).ok()?;
    Some(Box::new(move || worker.take()))
}

#[cfg(target_os = "windows")]
fn validate_windows_d3d11_encoder_input(
    input: &WindowsD3d11EncoderTicketSourceSnapshot,
) -> Result<(), String> {
    match input.client.encoder_status(input.role) {
        Ok(status)
            if status.role == input.role
                && status.diagnostics.d3d11_aware
                && status.diagnostics.dxgi_manager_bound =>
        {
            Ok(())
        }
        Ok(_) => Err(format!(
            "{:?} Media Foundation encoder did not confirm D3D11/DXGI authority",
            input.role
        )),
        Err(error) => Err(format!(
            "Could not inspect the {:?} D3D11 Media Foundation encoder: {error}",
            input.role
        )),
    }
}

/// A refusal the D3D11 writer waits out instead of failing over: the encoder
/// has no input credit yet, or the device worker's queue is momentarily full.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_submission_is_backpressure(
    code: crate::windows_d3d11_device::WindowsD3d11ErrorCode,
) -> bool {
    use crate::windows_d3d11_device::WindowsD3d11ErrorCode;
    matches!(
        code,
        WindowsD3d11ErrorCode::CommandQueueFull | WindowsD3d11ErrorCode::EncoderBackpressure
    )
}

/// #1075: how long the D3D11 writer keeps resubmitting a refused tick. One
/// frame interval: the credit returned within 2-13 ms on NVENC, and a longer
/// wait would only push the next tick off the schedule instead.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_backpressure_retry_allowed(
    refused_for: Duration,
    frame_interval: Duration,
) -> bool {
    refused_for < frame_interval
}

/// #3322: what turns a D3D11 writer's slot times into PTS on the session's
/// clock, where PTS zero is audio sample zero. The first leg's first picture
/// is that zero. A split session's other leg starts later (FFmpeg opens its
/// pipe only after probing the first), so its first PTS is its distance from
/// zero, which FFmpeg keeps through `-isync`; both legs share one audio track.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_pts_shift_100ns(
    first_slot_100ns: i64,
    first_picture_at: Instant,
    audio_zero: Instant,
) -> i64 {
    let after_zero = first_picture_at.saturating_duration_since(audio_zero);
    i64::try_from(after_zero.as_nanos() / 100)
        .unwrap_or(i64::MAX)
        .saturating_sub(first_slot_100ns)
}

/// When a picture of PTS zero was due on a schedule that began at `started_at`.
#[cfg(any(target_os = "windows", test))]
fn windows_d3d11_pts_zero_at(started_at: Instant, shift_100ns: i64) -> Instant {
    let shift = Duration::from_nanos(shift_100ns.unsigned_abs().saturating_mul(100));
    let at = if shift_100ns < 0 {
        started_at.checked_add(shift)
    } else {
        started_at.checked_sub(shift)
    };
    at.unwrap_or(started_at)
}

#[cfg(target_os = "windows")]
fn scheduled_windows_d3d11_time_100ns(frame_index: u64, fps: u32) -> i64 {
    let value = u128::from(frame_index)
        .saturating_mul(10_000_000)
        .checked_div(u128::from(fps.max(1)))
        .unwrap_or_default();
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn write_windows_d3d11_encoder_progress<W: StdWrite>(
    progress: WindowsD3d11EncoderProgress,
    sink: &mut W,
    ts_writer: &mut MediaFoundationTsWriter,
    stop: &AtomicBool,
    output_frames: &mut u64,
    output_bytes: &mut u64,
    fifo_write_times_ms: &mut Vec<f64>,
    accepted: &mut WindowsD3d11AcceptedInputs,
    stall_track: WindowsD3d11StallTrack<'_>,
) -> io::Result<()> {
    accepted.take(progress.accepted_inputs);
    let mut zero_copy_frames = 0;
    write_media_foundation_frames(
        progress.encoded_frames,
        sink,
        ts_writer,
        stop,
        &mut zero_copy_frames,
        output_frames,
        output_bytes,
        fifo_write_times_ms,
        // Each frame as it goes out: a batch can block on its second frame.
        |pts_100ns| stall_track.written(pts_100ns),
    )
}

/// Issue #3214: where one D3D11 writer records, for explaining a stalled
/// session audio FIFO, when frames reached its encoder and when encoded video
/// reached FFmpeg.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct WindowsD3d11StallTrack<'a> {
    evidence: &'a crate::output_stall_cause::StallEvidence,
    track: &'static str,
    /// When a picture of PTS zero was due.
    pts_zero_at: Instant,
}

#[cfg(target_os = "windows")]
impl WindowsD3d11StallTrack<'_> {
    fn submitted(self, pending_frames: usize) {
        self.evidence.video_submitted(
            self.track,
            u32::try_from(pending_frames).unwrap_or(u32::MAX),
        );
    }

    /// The encoded frame scheduled at `pts_100ns` went out.
    fn written(self, pts_100ns: i64) {
        let behind_schedule = u64::try_from(pts_100ns).ok().map(|pts| {
            self.pts_zero_at
                .elapsed()
                .saturating_sub(Duration::from_nanos(pts.saturating_mul(100)))
        });
        self.evidence.video_written(self.track, behind_schedule);
    }
}

#[cfg(target_os = "windows")]
fn windows_d3d11_stall_track_name(
    role: crate::windows_d3d11_device::WindowsD3d11MediaRole,
) -> &'static str {
    use crate::windows_d3d11_device::WindowsD3d11MediaRole;
    match role {
        WindowsD3d11MediaRole::Record => "record",
        WindowsD3d11MediaRole::Stream => "stream",
        WindowsD3d11MediaRole::Compositor => "compositor",
        WindowsD3d11MediaRole::Preview => "preview",
    }
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn finish_windows_d3d11_writer_failure(
    terminal_failure: &Arc<StdMutex<Option<String>>>,
    startup_ready_tx: &mut Option<oneshot::Sender<std::result::Result<(), String>>>,
    diagnostics_tx: &watch::Sender<Option<EncoderBridgeWriterEvent>>,
    session_id: &str,
    target_fps: u32,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    // #3116 review: the session's totals so far; a failure keeps them.
    stats: EncoderBridgeRuntimeStats,
    error: String,
) {
    let error = record_encoder_bridge_terminal_failure(terminal_failure, error);
    signal_encoder_bridge_startup(startup_ready_tx, Err(error.clone()));
    emit_encoder_bridge_diagnostics_from_thread(
        diagnostics_tx,
        session_id.to_string(),
        target_fps,
        stats,
        diagnostics_context,
        Some(error),
    );
}

#[cfg(target_os = "windows")]
fn io_error_message_is_downstream_closed(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("broken pipe")
        || message.contains("write zero")
        || message.contains("unexpected eof")
}

/// The MPEG-TS a Media Foundation writer feeds FFmpeg, without the sleeps that
/// are cut from the take.
#[cfg(target_os = "windows")]
struct MediaFoundationTsWriter {
    ts: MpegTsH264Writer,
    cuts: crate::session_epoch::PictureCuts,
}

#[cfg(target_os = "windows")]
impl MediaFoundationTsWriter {
    fn new(epoch: &Arc<SessionEpoch>) -> Self {
        Self {
            ts: MpegTsH264Writer::new(),
            cuts: crate::session_epoch::PictureCuts::join(epoch.clone()),
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn write_media_foundation_frames<W: StdWrite>(
    frames: Vec<MediaFoundationEncodedFrame>,
    sink: &mut W,
    ts_writer: &mut MediaFoundationTsWriter,
    stop: &AtomicBool,
    zero_copy_frames: &mut u64,
    output_frames: &mut u64,
    output_bytes: &mut u64,
    fifo_write_times_ms: &mut Vec<f64>,
    mut frame_written: impl FnMut(i64),
) -> io::Result<()> {
    for frame in frames {
        let placed_at = ts_writer.cuts.place(frame.pts_100ns, Instant::now());
        let pts_90khz = timing_to_90khz(placed_at, 10_000_000).ok_or_else(|| {
            io::Error::other("Media Foundation frame timing cannot be mapped to MPEG-TS PTS")
        })?;
        let mut packetized = Vec::with_capacity(frame.bytes.len().saturating_add(564));
        ts_writer
            .ts
            .write_h264_access_unit(&mut packetized, pts_90khz, &frame.bytes)?;
        let write_started_at = Instant::now();
        write_all_until(
            sink,
            &packetized,
            stop,
            Instant::now() + MEDIA_FOUNDATION_FIFO_WRITE_HARD_TIMEOUT,
            MEDIA_FOUNDATION_FIFO_WRITE_HARD_TIMEOUT,
            MEDIA_FOUNDATION_FIFO_WRITE_HARD_TIMEOUT,
            false,
        )?;
        fifo_write_times_ms.push(write_started_at.elapsed().as_secs_f64() * 1000.0);
        *zero_copy_frames = zero_copy_frames.saturating_add(1);
        *output_frames = output_frames.saturating_add(1);
        *output_bytes = output_bytes.saturating_add(frame.bytes.len() as u64);
        frame_written(frame.pts_100ns);
    }
    Ok(())
}

fn wait_for_fifo_write_progress(
    consecutive_no_progress: u32,
    deadline: Instant,
    timing: &mut impl FifoWriteTiming,
) {
    // A 1080p YUV420 frame is 3.11 MiB, while Unix FIFOs commonly accept only
    // a few KiB per nonblocking write. Sleeping milliseconds after every full
    // pipe therefore turns one frame into hundreds of sleeps (~800ms in the
    // Windows regression repro). While the reader is actively draining, yield
    // so it can run and retry immediately. Only back off once repeated attempts
    // show that no progress is being made; the caller's deadlines stay binding.
    if consecutive_no_progress <= FIFO_WRITE_PROGRESS_YIELD_BUDGET {
        timing.wait(FifoWriteWait::Yield);
        return;
    }
    let remaining = deadline.saturating_duration_since(timing.now());
    if !remaining.is_zero() {
        timing.wait(FifoWriteWait::Sleep(
            remaining.min(FIFO_WRITE_STALL_BACKOFF),
        ));
    }
}

#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
fn drain_video_toolbox_output_frames(
    video_toolbox: &mut EncoderBridgeVideoToolboxProbe,
    fifo_writer: &mut VideoToolboxFifoWriter,
    pending_video_toolbox_output_frames: &mut u64,
    pending_video_toolbox_fifo_frames: &mut u64,
    pending_video_toolbox_output_started_at: &mut HashMap<u64, Instant>,
    pending_video_toolbox_fifo_started_at: &mut VecDeque<Instant>,
    pending_completed_video_toolbox_frame: &mut Option<CompletedVideoToolboxOutputFrame>,
    output_queue_capacity_pressure_events: &mut u64,
    video_toolbox_probe_errors: &mut u64,
    video_toolbox_fifo_enqueue_times_ms: &mut Vec<f64>,
    max_video_toolbox_fifo_enqueue_ms: &mut Option<f64>,
    max_frames: Option<usize>,
) -> io::Result<VideoToolboxOutputDrainProgress> {
    let mut drained = 0_usize;
    let mut progress = VideoToolboxOutputDrainProgress::default();

    // A callback may have completed after the bounded FIFO filled. Retain that
    // already-encoded AU in the bridge and retry it before receiving another
    // callback so encoded order cannot change and capacity never implies loss.
    if let Some(completed) = pending_completed_video_toolbox_frame.take() {
        match enqueue_completed_video_toolbox_output_frame(
            fifo_writer,
            completed,
            pending_video_toolbox_output_frames,
            pending_video_toolbox_fifo_frames,
            pending_video_toolbox_output_started_at,
            pending_video_toolbox_fifo_started_at,
            video_toolbox_fifo_enqueue_times_ms,
            max_video_toolbox_fifo_enqueue_ms,
        )? {
            Some(completed) => {
                *output_queue_capacity_pressure_events =
                    output_queue_capacity_pressure_events.saturating_add(1);
                *pending_completed_video_toolbox_frame = Some(completed);
                return Ok(progress);
            }
            None => drained = drained.saturating_add(1),
        }
    }

    while max_frames.is_none_or(|limit| drained < limit) {
        let Some(message) = video_toolbox.try_recv_output() else {
            break;
        };
        progress.callback_completions = progress.callback_completions.saturating_add(1);
        let frame_index = message.frame_index;
        let submitted_at = pending_video_toolbox_output_started_at
            .get(&frame_index)
            .copied()
            .unwrap_or_else(Instant::now);
        match message.result {
            Ok(frame) => {
                let completed = CompletedVideoToolboxOutputFrame {
                    frame_index,
                    frame,
                    submitted_at,
                };
                if let Some(completed) = enqueue_completed_video_toolbox_output_frame(
                    fifo_writer,
                    completed,
                    pending_video_toolbox_output_frames,
                    pending_video_toolbox_fifo_frames,
                    pending_video_toolbox_output_started_at,
                    pending_video_toolbox_fifo_started_at,
                    video_toolbox_fifo_enqueue_times_ms,
                    max_video_toolbox_fifo_enqueue_ms,
                )? {
                    *output_queue_capacity_pressure_events =
                        output_queue_capacity_pressure_events.saturating_add(1);
                    *pending_completed_video_toolbox_frame = Some(completed);
                    break;
                }
            }
            Err(error) => {
                pending_video_toolbox_output_started_at.remove(&frame_index);
                *pending_video_toolbox_output_frames =
                    pending_video_toolbox_output_frames.saturating_sub(1);
                *video_toolbox_probe_errors = video_toolbox_probe_errors.saturating_add(1);
                return Err(io::Error::other(error));
            }
        }
        drained = drained.saturating_add(1);
    }
    Ok(progress)
}

#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
fn enqueue_completed_video_toolbox_output_frame(
    fifo_writer: &VideoToolboxFifoWriter,
    completed: CompletedVideoToolboxOutputFrame,
    pending_video_toolbox_output_frames: &mut u64,
    pending_video_toolbox_fifo_frames: &mut u64,
    pending_video_toolbox_output_started_at: &mut HashMap<u64, Instant>,
    pending_video_toolbox_fifo_started_at: &mut VecDeque<Instant>,
    video_toolbox_fifo_enqueue_times_ms: &mut Vec<f64>,
    max_video_toolbox_fifo_enqueue_ms: &mut Option<f64>,
) -> io::Result<Option<CompletedVideoToolboxOutputFrame>> {
    let enqueue_started_at = Instant::now();
    let CompletedVideoToolboxOutputFrame {
        frame_index,
        frame,
        submitted_at,
    } = completed;
    match fifo_writer.enqueue(frame)? {
        VideoToolboxFifoEnqueueOutcome::Enqueued => {
            let enqueue_ms = enqueue_started_at.elapsed().as_secs_f64() * 1000.0;
            video_toolbox_fifo_enqueue_times_ms.push(enqueue_ms);
            *max_video_toolbox_fifo_enqueue_ms = Some(
                max_video_toolbox_fifo_enqueue_ms
                    .map_or(enqueue_ms, |current| current.max(enqueue_ms)),
            );
            pending_video_toolbox_output_started_at.remove(&frame_index);
            *pending_video_toolbox_output_frames =
                pending_video_toolbox_output_frames.saturating_sub(1);
            *pending_video_toolbox_fifo_frames =
                pending_video_toolbox_fifo_frames.saturating_add(1);
            pending_video_toolbox_fifo_started_at.push_back(submitted_at);
            Ok(None)
        }
        VideoToolboxFifoEnqueueOutcome::CapacityPressure(frame) => {
            Ok(Some(CompletedVideoToolboxOutputFrame {
                frame_index,
                frame,
                submitted_at,
            }))
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(clippy::too_many_arguments)]
fn drain_video_toolbox_fifo_writer_results(
    fifo_writer: &mut VideoToolboxFifoWriter,
    pending_video_toolbox_fifo_frames: &mut u64,
    pending_video_toolbox_fifo_started_at: &mut VecDeque<Instant>,
    zero_copy_frames: &mut u64,
    video_toolbox_output_frames: &mut u64,
    video_toolbox_output_bytes: &mut u64,
    video_toolbox_fifo_write_times_ms: &mut Vec<f64>,
) -> io::Result<()> {
    while let Some(result) = fifo_writer.try_recv_result() {
        match result {
            VideoToolboxFifoWriterResult::FrameWritten {
                encoded_bytes,
                write_ms,
            } => {
                *pending_video_toolbox_fifo_frames =
                    pending_video_toolbox_fifo_frames.saturating_sub(1);
                pending_video_toolbox_fifo_started_at.pop_front();
                *zero_copy_frames = zero_copy_frames.saturating_add(1);
                *video_toolbox_output_frames = video_toolbox_output_frames.saturating_add(1);
                *video_toolbox_output_bytes =
                    video_toolbox_output_bytes.saturating_add(encoded_bytes);
                video_toolbox_fifo_write_times_ms.push(write_ms);
            }
            VideoToolboxFifoWriterResult::Error {
                message,
                downstream_closed,
            } => {
                // Preserve the classification through the io::Error kind so
                // the terminal-failure funnel can tell "FFmpeg went away"
                // apart from a real bridge failure.
                let kind = if downstream_closed {
                    io::ErrorKind::BrokenPipe
                } else {
                    io::ErrorKind::Other
                };
                return Err(io::Error::new(kind, message));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn oldest_pending_video_toolbox_frame_age(
    encoder_pending: &HashMap<u64, Instant>,
    fifo_pending: &VecDeque<Instant>,
) -> Option<Duration> {
    encoder_pending
        .values()
        .copied()
        .chain(fifo_pending.front().copied())
        .min()
        .map(|started_at| started_at.elapsed())
}

#[cfg(target_os = "macos")]
fn encoder_bridge_video_toolbox_probe_enabled() -> bool {
    parse_video_toolbox_probe_enabled(std::env::var(VIDEOTOOLBOX_PROBE_ENV).ok().as_deref())
}

#[cfg(any(target_os = "macos", test))]
fn parse_video_toolbox_probe_enabled(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Live sources reach the compositor well inside this: owner sessions show a
/// 6-72 ms source-to-encode p95. Content older than this when it is presented
/// is held, not late.
const RECORDING_EPOCH_MAX_SOURCE_LATENCY: Duration = Duration::from_millis(100);

/// Audio sample zero: the capture time of the content shown at video PTS zero.
/// Live content keeps its source-to-presentation latency, so A/V alignment is
/// unchanged. An unchanged screen reuses pixels captured seconds ago, but they
/// are still current when presented: the epoch is the capture time a change
/// would have had, half a tick before presentation on average. Trusting the
/// held age maps every current audio sample seconds ahead of the bus cursor,
/// where the timeline drops it (plan 070).
pub(crate) fn recording_epoch(
    content_captured_at: Instant,
    presented_at: Instant,
    frame_interval: Duration,
) -> Instant {
    if presented_at.saturating_duration_since(content_captured_at)
        <= RECORDING_EPOCH_MAX_SOURCE_LATENCY
    {
        return content_captured_at;
    }
    presented_at
        .checked_sub(frame_interval / 2)
        .unwrap_or(presented_at)
}

/// Audio sample zero for raw frames, and when the frame after the first is due.
///
/// `stamped_at` is when the first frame ended, on a boundary of FFmpeg's clock
/// ([`RawVideoClock`]): PTS zero. The frame after it gets the next boundary's
/// time if it arrives less than half a frame before or after that. So its tick
/// comes as early as it may, which leaves a slow write the most time, and a
/// quarter of a frame or more from the compositor's frames on both sides:
/// nearer to one, a little jitter would decide which picture is shown.
///
/// `content` is when the first picture was captured and presented (see
/// `recording_epoch`). The compositor goes on from there, so it says how old the
/// picture of that next tick is, and the sound starts one frame before it. The
/// last value says that the next tick shows the first picture again: it comes
/// before the compositor's next one and must not wait for it.
fn raw_prime_timing(
    content: Option<(Instant, Instant)>,
    stamped_at: Instant,
    frame_interval: Duration,
) -> (Instant, Instant, bool) {
    let next_stamp = stamped_at + frame_interval;
    let Some((captured_at, presented_at)) = content else {
        return (stamped_at, next_stamp, false);
    };
    let quarter = frame_interval / 4;
    let earliest = next_stamp - quarter * 3 / 2;
    let frame = frame_interval.as_nanos().max(1);
    let past = |at: Instant| at.saturating_duration_since(presented_at).as_nanos();
    let after = Duration::from_nanos((past(earliest) % frame) as u64);
    let wait = if after < quarter {
        quarter - after
    } else if after > quarter * 3 {
        frame_interval + quarter - after
    } else {
        Duration::ZERO
    };
    let first_tick_at = earliest + wait;
    let pictures = Duration::from_nanos((past(first_tick_at) / frame * frame) as u64);
    let shown = recording_epoch(captured_at, presented_at, frame_interval) + pictures;
    (
        shown.checked_sub(frame_interval).unwrap_or(shown),
        first_tick_at,
        pictures.is_zero(),
    )
}

fn latest_compositor_frame(
    frame_store: Option<&CompositorFrameStore>,
) -> Option<FedCompositorFrame> {
    let frame = frame_store?
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .latest()?;
    Some(fed_compositor_frame(frame, None))
}

fn fed_iso_frame(lease: Arc<SourceIsoLeasedFrame>) -> FedCompositorFrame {
    fed_compositor_frame(lease.frame.clone(), Some(lease))
}

fn fed_compositor_frame(
    frame: CompositorFrameHandle,
    iso_lease: Option<Arc<SourceIsoLeasedFrame>>,
) -> FedCompositorFrame {
    #[cfg(target_os = "macos")]
    let metal_target = frame.metadata.metal_target_pixel_buffer();
    FedCompositorFrame {
        iso_lease,
        frame: frame.clone(),
        sequence: frame.sequence,
        captured_at: frame.captured_at,
        age_ms: frame.captured_at.elapsed().as_millis() as u64,
        has_metal_iosurface_target: frame.pixel_format.has_metal_iosurface_target(),
        has_metal_export_handle: frame.metadata.has_metal_iosurface_target(),
        #[cfg(target_os = "macos")]
        metal_target,
    }
}

fn initial_bridge_wait_sequence(
    video_output: EncoderBridgeVideoOutput,
    frame_store: Option<&CompositorFrameStore>,
) -> Option<u64> {
    if video_output.uses_encoded_h264() {
        return None;
    }
    latest_compositor_frame(frame_store).map(|frame| frame.sequence)
}

fn next_compositor_frame(
    frame_store: Option<&CompositorFrameStore>,
    previous_sequence: Option<u64>,
    wait_budget: Duration,
) -> Option<FedCompositorFrame> {
    if previous_sequence.is_none() || wait_budget.is_zero() {
        return latest_compositor_frame(frame_store);
    }

    let started_at = Instant::now();
    loop {
        let frame = latest_compositor_frame(frame_store);
        if frame
            .as_ref()
            .is_some_and(|frame| Some(frame.sequence) != previous_sequence)
            || started_at.elapsed() >= wait_budget
        {
            return frame;
        }
        let remaining = wait_budget.saturating_sub(started_at.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(2)));
    }
}

#[derive(Clone, Copy)]
struct IsoCompositorContentClock {
    content_at: Instant,
    frame_interval: Duration,
    wait_until: Instant,
}

impl IsoCompositorContentClock {
    fn for_tick(
        epoch: Instant,
        sequence: u64,
        fps: u32,
        next_frame_at: Instant,
        skip_fresh_wait: bool,
        now: Instant,
    ) -> Self {
        Self {
            // The writer increments sequence before selection; its PTS index
            // is sequence-1, including explicit pathological-stall gaps.
            content_at: epoch
                + Duration::from_secs_f64(
                    sequence.saturating_sub(1) as f64 / f64::from(fps.max(1)),
                ),
            frame_interval: Duration::from_secs_f64(1.0 / f64::from(fps.max(1))),
            wait_until: if skip_fresh_wait {
                now
            } else {
                next_frame_at
                    .checked_sub(VIDEOTOOLBOX_FRESH_FRAME_HEADROOM)
                    .unwrap_or(next_frame_at)
            },
        }
    }

    fn accepts(self, frame: &FedCompositorFrame) -> bool {
        let presented_at = frame
            .frame
            .metadata
            .presentation_at()
            .unwrap_or(frame.captured_at);
        self.accepts_times(frame.captured_at, presented_at)
    }

    fn accepts_times(self, captured_at: Instant, presented_at: Instant) -> bool {
        let minimum_content_at = self
            .content_at
            .checked_sub(Duration::from_millis(10))
            .unwrap_or(self.content_at);
        recording_epoch(captured_at, presented_at, self.frame_interval) >= minimum_content_at
    }
}

// A source event can land anywhere within a CFR frame; permit the additional
// 10ms source-clock granularity without admitting an entire stale tick merely
// because its sequence advanced. The absolute deadline reserves the existing
// encoding headroom and never re-anchors the output clock.
fn poll_iso_compositor_frame(
    clock: IsoCompositorContentClock,
    stop: &AtomicBool,
    mut poll: impl FnMut(Duration) -> (Instant, Option<FedCompositorFrame>),
) -> Option<FedCompositorFrame> {
    let mut wait = Duration::ZERO;
    loop {
        let (now, frame) = poll(wait);
        let current = frame.as_ref().is_some_and(|frame| clock.accepts(frame));
        if current || now >= clock.wait_until || stop.load(Ordering::Acquire) {
            // A stalled source remains an honest held frame. In particular,
            // never rejuvenate it using the time of this read.
            return frame;
        }
        wait = clock
            .wait_until
            .duration_since(now)
            .min(Duration::from_millis(2));
    }
}

fn poll_iso_completed_batch(
    member: &IsoBatchMember,
    index: u64,
    clock: IsoCompositorContentClock,
    stop: &AtomicBool,
    mut wait: impl FnMut(Duration) -> Instant,
) -> Result<Option<FedCompositorFrame>, &'static str> {
    let mut pause = Duration::ZERO;
    loop {
        let now = wait(pause);
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        if let Some(frame) = member.store.select(index, member.role, |timings| {
            now >= clock.wait_until
                || timings
                    .into_iter()
                    .flatten()
                    .all(|timing| clock.accepts_times(timing.captured_at, timing.presented_at))
        })? {
            return Ok(Some(fed_iso_frame(frame)));
        }
        if now >= clock.wait_until {
            return Err("ISO output has no completed compositor batch");
        }
        pause = clock
            .wait_until
            .saturating_duration_since(now)
            .min(Duration::from_millis(2));
    }
}

fn next_raw_compositor_frame(
    frame_store: Option<&CompositorFrameStore>,
    previous_sequence: Option<u64>,
    wait_budget: Duration,
    expected_byte_len: usize,
) -> Option<FedCompositorFrame> {
    let frame = next_compositor_frame(frame_store, previous_sequence, wait_budget)?;
    (frame.frame.bytes.len() == expected_byte_len).then_some(frame)
}

fn open_recording_fifo_writer(
    path: &Path,
    stop: &AtomicBool,
    nonblocking_writes: bool,
) -> io::Result<crate::fifo::WriteEnd> {
    crate::fifo::open_writer(
        path,
        stop,
        Duration::from_millis(10),
        // Keep Unix FIFOs nonblocking. The VideoToolbox writer applies a
        // role-specific deadline and cancellation check around every partial
        // write, so a stalled FFmpeg reader cannot retain a worker forever.
        // Windows keeps the named pipe in PIPE_NOWAIT for the same bounded
        // writer contract; full buffers surface as zero-byte writes and retry
        // only until the role-specific deadline.
        !nonblocking_writes,
        "recording encoder bridge writer stopped before FIFO opened",
    )
}

fn emit_encoder_bridge_diagnostics_from_thread(
    diagnostics_tx: &watch::Sender<Option<EncoderBridgeWriterEvent>>,
    session_id: String,
    target_fps: u32,
    stats: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    error: Option<String>,
) {
    let mut next = EncoderBridgeWriterEvent {
        session_id,
        target_fps,
        stats,
        diagnostics_context,
        error,
    };
    // Capacity-one/latest-wins diagnostics must never block the media writer.
    // Preserve a terminal error when final stats supersede it before the async
    // consumer observes the channel.
    diagnostics_tx.send_modify(move |current| {
        if next.error.is_none() {
            next.error = current.as_ref().and_then(|event| event.error.clone());
        }
        *current = Some(next);
    });
}

#[cfg(any(test, debug_assertions))]
async fn read_encoder_progress(
    stderr: tokio::process::ChildStderr,
    progress: Arc<Mutex<EncoderBridgeProgress>>,
) -> EncoderBridgeProgress {
    let mut reader = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = reader.next_line().await {
        let Some(update) = parse_encoder_progress_line(&line) else {
            if is_ffmpeg_error_line(&line) {
                progress.lock().await.last_error = Some(line.trim().to_string());
            }
            continue;
        };
        let mut progress = progress.lock().await;
        if let Some(encoded_fps) = update.encoded_fps {
            progress.encoded_fps = Some(encoded_fps);
        }
        if let Some(encoder_speed) = update.encoder_speed {
            progress.encoder_speed = Some(encoder_speed);
        }
        if let Some(dropped_frames) = update.dropped_frames {
            progress.dropped_frames = dropped_frames;
        }
    }
    progress.lock().await.clone()
}

#[cfg(any(test, debug_assertions))]
#[derive(Debug, Default, PartialEq)]
struct EncoderProgressUpdate {
    encoded_fps: Option<f64>,
    encoder_speed: Option<f64>,
    dropped_frames: Option<u64>,
}

#[cfg(any(test, debug_assertions))]
fn parse_encoder_progress_line(line: &str) -> Option<EncoderProgressUpdate> {
    let update = EncoderProgressUpdate {
        encoded_fps: parse_stat_f64(line, "fps="),
        encoder_speed: parse_stat_f64(line, "speed="),
        dropped_frames: parse_stat_u64(line, "drop_frames=")
            .or_else(|| parse_stat_u64(line, "drop=")),
    };
    if update.encoded_fps.is_none()
        && update.encoder_speed.is_none()
        && update.dropped_frames.is_none()
    {
        return None;
    }
    Some(update)
}

#[cfg(any(test, debug_assertions))]
fn parse_stat_f64(line: &str, label: &str) -> Option<f64> {
    let value = stat_value(line, label)?
        .trim_end_matches('x')
        .parse::<f64>()
        .ok()?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

#[cfg(any(test, debug_assertions))]
fn parse_stat_u64(line: &str, label: &str) -> Option<u64> {
    stat_value(line, label)?.parse::<u64>().ok()
}

#[cfg(any(test, debug_assertions))]
fn stat_value<'line>(line: &'line str, label: &str) -> Option<&'line str> {
    let start = line.find(label)? + label.len();
    let tail = &line[start..];
    let value = tail.split_whitespace().next()?.trim();
    if value.is_empty() || value == "N/A" {
        None
    } else {
        Some(value)
    }
}

#[cfg(any(test, debug_assertions))]
fn is_ffmpeg_error_line(line: &str) -> bool {
    let normalized = line.to_lowercase();
    normalized.contains("error") || normalized.contains("failed") || normalized.contains("invalid")
}

// --- Recording-leg degraded watch (plan 023 L4) ----------------------------
// The recording leg's input fps sitting below 80% of target for 5s is a
// mid-session quality incident (the owner found a 9fps 4K file AFTER the
// stream): say so while there is still time to act, like the mic-silent
// warning. Pure decision core; the diagnostics consumer drives it.

pub(crate) const RECORDING_DEGRADED_FPS_RATIO: f64 = 0.8;
const RECORDING_DEGRADED_HOLD_MS: u128 = 5_000;

#[derive(Default)]
pub(crate) struct RecordingFpsWatch {
    session_id: String,
    low_since_ms: Option<u128>,
    fired: bool,
}

/// Feed one recording-leg diagnostics sample; returns true exactly once per
/// session when the low-fps condition has held for the full window.
pub(crate) fn recording_fps_watch_update(
    watch: &mut RecordingFpsWatch,
    session_id: &str,
    input_fps: Option<f64>,
    target_fps: u32,
    now_ms: u128,
) -> bool {
    if watch.session_id != session_id {
        *watch = RecordingFpsWatch {
            session_id: session_id.to_string(),
            ..RecordingFpsWatch::default()
        };
    }
    let Some(input_fps) = input_fps else {
        return false;
    };
    if target_fps == 0 || watch.fired {
        return false;
    }
    if input_fps >= f64::from(target_fps) * RECORDING_DEGRADED_FPS_RATIO {
        watch.low_since_ms = None;
        return false;
    }
    let since = *watch.low_since_ms.get_or_insert(now_ms);
    if now_ms.saturating_sub(since) >= RECORDING_DEGRADED_HOLD_MS {
        watch.fired = true;
        return true;
    }
    false
}

static RECORDING_FPS_WATCH: std::sync::Mutex<Option<RecordingFpsWatch>> =
    std::sync::Mutex::new(None);

#[derive(Default)]
struct RecordingQueueDropWatch {
    session_id: String,
    fired: bool,
}

fn recording_queue_drop_watch_update(
    watch: &mut RecordingQueueDropWatch,
    session_id: &str,
    dropped_frames: u64,
) -> bool {
    if watch.session_id != session_id {
        *watch = RecordingQueueDropWatch {
            session_id: session_id.to_string(),
            ..RecordingQueueDropWatch::default()
        };
    }
    if dropped_frames == 0 || watch.fired {
        return false;
    }
    watch.fired = true;
    true
}

static RECORDING_QUEUE_DROP_WATCH: std::sync::Mutex<Option<RecordingQueueDropWatch>> =
    std::sync::Mutex::new(None);

// Plan 218 S2: the stream's delivery over a rolling 30 s window. This
// replaces the once-per-session `stream-output-pressure` notice, which fired
// 2 s into a session that then ran at 70 % of its frame rate for an hour
// without another word: a live state is news while it lasts.
pub(crate) const STREAM_DELIVERY_DEGRADED_CODE: &str = "stream-delivery-degraded";
pub(crate) const STREAM_DELIVERY_RECOVERED_CODE: &str = "stream-delivery-recovered";
const STREAM_DELIVERY_WINDOW: Duration = Duration::from_secs(30);
/// The window judges only once it covers this much; the first verdict comes
/// about 30 s into a stream.
const STREAM_DELIVERY_MIN_WINDOW: Duration = Duration::from_secs(28);
const STREAM_DELIVERY_DEGRADED_PERCENT: f64 = 10.0;
/// Hysteresis: a degraded stream must come back under this to clear.
const STREAM_DELIVERY_RECOVERED_PERCENT: f64 = 5.0;

#[derive(Debug, Clone, Copy)]
struct StreamDeliverySample {
    at: Instant,
    dropped: u64,
    encoded: u64,
}

#[derive(Debug, Default)]
struct StreamDeliveryWatch {
    session_id: String,
    samples: VecDeque<StreamDeliverySample>,
    degraded_since: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamDeliveryTransition {
    Unchanged,
    Degraded,
    Recovered,
}

/// Feed one stream-role diagnostics sample: the session totals of frames
/// coalesced before encode and frames encoded. Returns the window's state
/// and whether it just crossed the degraded threshold either way.
fn stream_delivery_watch_update(
    watch: &mut StreamDeliveryWatch,
    session_id: &str,
    now: Instant,
    now_rfc3339: &str,
    target_fps: u32,
    dropped: u64,
    encoded: u64,
) -> (
    crate::protocol::StreamDeliveryState,
    StreamDeliveryTransition,
) {
    if watch.session_id != session_id {
        *watch = StreamDeliveryWatch {
            session_id: session_id.to_string(),
            ..StreamDeliveryWatch::default()
        };
    }
    watch.samples.push_back(StreamDeliverySample {
        at: now,
        dropped,
        encoded,
    });
    // Keep one sample at or before the window's left edge so the deltas
    // cover the whole window, never less.
    while watch.samples.len() >= 2
        && watch.samples[1].at <= now.checked_sub(STREAM_DELIVERY_WINDOW).unwrap_or(now)
    {
        watch.samples.pop_front();
    }
    let oldest = watch
        .samples
        .front()
        .copied()
        .unwrap_or(StreamDeliverySample {
            at: now,
            dropped,
            encoded,
        });
    let span = now.saturating_duration_since(oldest.at);
    let dropped_in_window = dropped.saturating_sub(oldest.dropped);
    let encoded_in_window = encoded.saturating_sub(oldest.encoded);
    let total = dropped_in_window.saturating_add(encoded_in_window);
    let drop_percent = if total == 0 {
        0.0
    } else {
        dropped_in_window as f64 * 100.0 / total as f64
    };
    let delivered_fps = if span.is_zero() {
        0.0
    } else {
        encoded_in_window as f64 / span.as_secs_f64()
    };
    let transition = if span < STREAM_DELIVERY_MIN_WINDOW {
        StreamDeliveryTransition::Unchanged
    } else if watch.degraded_since.is_none() && drop_percent > STREAM_DELIVERY_DEGRADED_PERCENT {
        watch.degraded_since = Some(now_rfc3339.to_string());
        StreamDeliveryTransition::Degraded
    } else if watch.degraded_since.is_some() && drop_percent < STREAM_DELIVERY_RECOVERED_PERCENT {
        watch.degraded_since = None;
        StreamDeliveryTransition::Recovered
    } else {
        StreamDeliveryTransition::Unchanged
    };
    (
        crate::protocol::StreamDeliveryState {
            target_fps,
            delivered_fps,
            drop_percent,
            window_seconds: span.as_secs_f64(),
            degraded: watch.degraded_since.is_some(),
            degraded_since: watch.degraded_since.clone(),
            bitrate_kbps: None,
            chosen_bitrate_kbps: None,
            at_floor: false,
            uplink_overflows: 0,
        },
        transition,
    )
}

// Plan 218 S3a: the bitrate steps are news as they happen, and the floor is
// a warning that repeats (once a minute) while legs keep overflowing there.
pub(crate) const STREAM_BITRATE_LOWERED_CODE: &str = "stream-bitrate-lowered";
pub(crate) const STREAM_BITRATE_RESTORED_CODE: &str = "stream-bitrate-restored";
pub(crate) const STREAM_BITRATE_FLOOR_CODE: &str = "stream-bitrate-floor";
const STREAM_BITRATE_FLOOR_WARN_WINDOW: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
struct StreamBitrateWatch {
    session_id: String,
    last_kbps: Option<u32>,
    last_overflows: u64,
    last_floor_warned_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamBitrateTransition {
    Unchanged,
    Lowered {
        from_kbps: u32,
        to_kbps: u32,
    },
    Restored {
        to_kbps: u32,
    },
    /// Another overflow arrived at the floor and the minute is up.
    StillOverflowingAtFloor {
        kbps: u32,
    },
}

fn stream_bitrate_watch_update(
    watch: &mut StreamBitrateWatch,
    session_id: &str,
    now: Instant,
    bitrate_kbps: Option<u32>,
    chosen_kbps: Option<u32>,
    at_floor: bool,
    overflows: u64,
) -> StreamBitrateTransition {
    if watch.session_id != session_id {
        *watch = StreamBitrateWatch {
            session_id: session_id.to_string(),
            ..StreamBitrateWatch::default()
        };
    }
    let Some(kbps) = bitrate_kbps else {
        return StreamBitrateTransition::Unchanged;
    };
    let previous = watch.last_kbps.replace(kbps);
    let overflowed_since = overflows > watch.last_overflows;
    watch.last_overflows = overflows;
    match previous {
        Some(from_kbps) if kbps < from_kbps => {
            return StreamBitrateTransition::Lowered {
                from_kbps,
                to_kbps: kbps,
            };
        }
        Some(from_kbps) if kbps > from_kbps && Some(kbps) == chosen_kbps => {
            return StreamBitrateTransition::Restored { to_kbps: kbps };
        }
        _ => {}
    }
    if at_floor
        && overflowed_since
        && watch
            .last_floor_warned_at
            .is_none_or(|at| now.saturating_duration_since(at) >= STREAM_BITRATE_FLOOR_WARN_WINDOW)
    {
        watch.last_floor_warned_at = Some(now);
        return StreamBitrateTransition::StillOverflowingAtFloor { kbps };
    }
    StreamBitrateTransition::Unchanged
}

/// "6 Mbps", "4.8 Mbps".
fn format_stream_bitrate_mbps(kbps: u32) -> String {
    if kbps.is_multiple_of(1000) {
        format!("{} Mbps", kbps / 1000)
    } else {
        format!("{:.1} Mbps", f64::from(kbps) / 1000.0)
    }
}

static STREAM_BITRATE_WATCH: std::sync::Mutex<Option<StreamBitrateWatch>> =
    std::sync::Mutex::new(None);

fn stream_delivery_degraded_message(state: &crate::protocol::StreamDeliveryState) -> String {
    format!(
        "Your stream is running at {} of {} fps: {:.0} % of its frames were skipped in the last {:.0} s because they could not be sent in time. Viewers see a stutter; the recording is unaffected.",
        state.delivered_fps.round() as u64,
        state.target_fps,
        state.drop_percent,
        state.window_seconds
    )
}

fn stream_delivery_recovered_message(state: &crate::protocol::StreamDeliveryState) -> String {
    format!(
        "Your stream is back at its frame rate: {} of {} fps over the last {:.0} s.",
        state.delivered_fps.round() as u64,
        state.target_fps,
        state.window_seconds
    )
}

static STREAM_DELIVERY_WATCH: std::sync::Mutex<Option<StreamDeliveryWatch>> =
    std::sync::Mutex::new(None);

pub(crate) const STREAM_OUTPUT_STALLED_CODE: &str = "stream-output-stalled";
pub(crate) const STREAM_OUTPUT_RESUMED_CODE: &str = "stream-output-resumed";

#[derive(Default)]
struct StreamOutputStallWatch {
    session_id: String,
    /// Longest no-progress age sampled during the stall being reported.
    stalled_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamOutputStallTransition {
    Unchanged,
    Stalled { stalled_ms: u64 },
    Resumed { stalled_ms: u64 },
}

/// Feed one stream-leg diagnostics sample. A stall is frames waiting on an
/// output that has not moved for the notice threshold; it is reported once
/// when it starts and once when the output moves again.
fn stream_output_stall_watch_update(
    watch: &mut StreamOutputStallWatch,
    session_id: &str,
    queue_depth: u64,
    last_progress_age_ms: Option<u64>,
) -> StreamOutputStallTransition {
    if watch.session_id != session_id {
        *watch = StreamOutputStallWatch {
            session_id: session_id.to_string(),
            stalled_ms: None,
        };
    }
    let stalled_now = last_progress_age_ms.filter(|age_ms| {
        queue_depth > 0 && stream_output_stall_is_notable(Duration::from_millis(*age_ms))
    });
    match (watch.stalled_ms, stalled_now) {
        (None, Some(age_ms)) => {
            watch.stalled_ms = Some(age_ms);
            StreamOutputStallTransition::Stalled { stalled_ms: age_ms }
        }
        (Some(longest_ms), Some(age_ms)) => {
            watch.stalled_ms = Some(longest_ms.max(age_ms));
            StreamOutputStallTransition::Unchanged
        }
        (Some(longest_ms), None) => {
            watch.stalled_ms = None;
            // A writer that has exited reports no progress age at all. That
            // is the end of the output, not a recovery.
            if last_progress_age_ms.is_none() {
                return StreamOutputStallTransition::Unchanged;
            }
            StreamOutputStallTransition::Resumed {
                stalled_ms: longest_ms,
            }
        }
        (None, None) => StreamOutputStallTransition::Unchanged,
    }
}

static STREAM_OUTPUT_STALL_WATCH: std::sync::Mutex<Option<StreamOutputStallWatch>> =
    std::sync::Mutex::new(None);

async fn emit_encoder_bridge_diagnostics(
    state: &AppState,
    session_id: &str,
    target_fps: u32,
    runtime: EncoderBridgeRuntimeStats,
    diagnostics_context: EncoderBridgeDiagnosticsContext,
    error: Option<String>,
) {
    let recording_diagnostics_target_fps =
        encoder_bridge_recording_diagnostics_target_fps(target_fps, diagnostics_context);
    if matches!(
        effective_encoder_bridge_output_role(diagnostics_context),
        EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared
    ) {
        let fire = {
            let mut guard = RECORDING_QUEUE_DROP_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watch = guard.get_or_insert_with(RecordingQueueDropWatch::default);
            recording_queue_drop_watch_update(
                watch,
                session_id,
                runtime.output_pre_encode_skipped_frames,
            )
        };
        if fire {
            let message = format!(
                "Recording output is recovering from pressure: {} compositor tick(s) were skipped before encode. Every already-encoded frame is being preserved; the saved file keeps truthful timing but may show a brief held frame.",
                runtime.output_pre_encode_skipped_frames
            );
            let _ = crate::recording::emit_health_event(
                state,
                Some(session_id),
                crate::protocol::HealthLevel::Warn,
                "recording-output-pressure",
                &message,
            );
        }
        // The writer emits one event carrying its error when it gives up.
        // The handler reads the bridge's own terminal failure, so a writer
        // that merely saw FFmpeg exit (downstream closed) does not count.
        // A shared writer carries the stream too (always on Linux, plan 0016).
        if error.is_some() {
            crate::recording::handle_recording_output_failure_if_active(
                state,
                session_id,
                effective_encoder_bridge_output_role(diagnostics_context)
                    == EncoderBridgeOutputRole::Shared,
            );
        }
    }

    // Plan 087: the session record names an overloaded host while it is
    // overloaded, instead of leaving "this Mac was busy" to be reconstructed.
    // Plan 250 S9: and says when the overload is over, so the notice does not
    // outlive it by the rest of the stream.
    if let Some(notice) = crate::host_pressure::poll_host_overload_notice(session_id) {
        let level = if notice.is_overloaded() {
            tracing::warn!(session_id, "{}", notice.message());
            crate::protocol::HealthLevel::Warn
        } else {
            tracing::info!(session_id, "{}", notice.message());
            crate::protocol::HealthLevel::Info
        };
        let _ = crate::recording::emit_health_event(
            state,
            Some(session_id),
            level,
            notice.code(),
            notice.message(),
        );
    }

    // Plan 218 S2: the stream's delivery is a live state while the stream
    // runs, judged over the last 30 s, and it is news when it crosses the
    // line either way. (The watchdog degrades to latest-wins instead of
    // dying on one over-age sample, so this is the streamer's signal that
    // frames are being skipped while the stream still runs.)
    let mut stream_delivery = None;
    if effective_encoder_bridge_output_role(diagnostics_context) == EncoderBridgeOutputRole::Stream
    {
        let (mut delivery, transition) = {
            let mut guard = STREAM_DELIVERY_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watch = guard.get_or_insert_with(StreamDeliveryWatch::default);
            stream_delivery_watch_update(
                watch,
                session_id,
                Instant::now(),
                &chrono::Utc::now().to_rfc3339(),
                target_fps,
                runtime.output_queue_dropped_frames,
                runtime
                    .video_toolbox_output_frames
                    .max(runtime.raw_video_copied_frames),
            )
        };
        // Plan 218 S3a: the adaptive bitrate rides the same live state.
        delivery.bitrate_kbps = runtime.stream_bitrate_kbps;
        delivery.chosen_bitrate_kbps = runtime.stream_bitrate_chosen_kbps;
        delivery.at_floor = matches!(
            (runtime.stream_bitrate_kbps, runtime.stream_bitrate_chosen_kbps),
            (Some(kbps), Some(chosen))
                if u64::from(kbps) * 100 <= u64::from(chosen) * (STREAM_BITRATE_FLOOR_SHARE * 100.0) as u64
        );
        delivery.uplink_overflows = runtime.stream_uplink_overflows;
        let bitrate_transition = {
            let mut guard = STREAM_BITRATE_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watch = guard.get_or_insert_with(StreamBitrateWatch::default);
            stream_bitrate_watch_update(
                watch,
                session_id,
                Instant::now(),
                runtime.stream_bitrate_kbps,
                runtime.stream_bitrate_chosen_kbps,
                delivery.at_floor,
                runtime.stream_uplink_overflows,
            )
        };
        // The leg(s) FFmpeg attributed, when it could; "a destination" otherwise.
        let slow_legs = {
            let diagnostics = state.diagnostics.lock().await;
            diagnostics
                .stream_leg_overflows
                .as_ref()
                .map(|legs| {
                    legs.iter()
                        .map(|leg| leg.label.clone())
                        .collect::<Vec<_>>()
                        .join(" and ")
                })
                .filter(|labels| !labels.is_empty())
                .unwrap_or_else(|| "a destination".to_string())
        };
        match bitrate_transition {
            StreamBitrateTransition::Unchanged => {}
            StreamBitrateTransition::Lowered { from_kbps, to_kbps } => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Warn,
                    STREAM_BITRATE_LOWERED_CODE,
                    &format!(
                        "Your stream bitrate was lowered to {} (from {}) because {slow_legs} could not keep up with it from this connection. Viewers keep the full frame rate at a softer picture.",
                        format_stream_bitrate_mbps(to_kbps),
                        format_stream_bitrate_mbps(from_kbps)
                    ),
                );
            }
            StreamBitrateTransition::Restored { to_kbps } => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Info,
                    STREAM_BITRATE_RESTORED_CODE,
                    &format!(
                        "Your stream is back at its chosen bitrate of {}.",
                        format_stream_bitrate_mbps(to_kbps)
                    ),
                );
            }
            StreamBitrateTransition::StillOverflowingAtFloor { kbps } => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Warn,
                    STREAM_BITRATE_FLOOR_CODE,
                    &format!(
                        "Your stream is at its lowest bitrate ({}) and {slow_legs} still cannot keep up with it from this connection; viewers there keep losing seconds of video. Stream to fewer destinations, or pick a lower stream quality before going live.",
                        format_stream_bitrate_mbps(kbps)
                    ),
                );
            }
        }
        match transition {
            StreamDeliveryTransition::Unchanged => {}
            StreamDeliveryTransition::Degraded => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Warn,
                    STREAM_DELIVERY_DEGRADED_CODE,
                    &stream_delivery_degraded_message(&delivery),
                );
            }
            StreamDeliveryTransition::Recovered => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Info,
                    STREAM_DELIVERY_RECOVERED_CODE,
                    &stream_delivery_recovered_message(&delivery),
                );
            }
        }
        stream_delivery = Some(delivery);

        // Plan 087: a stalled stream is news while it lasts, not at stop.
        let stall = {
            let mut guard = STREAM_OUTPUT_STALL_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watch = guard.get_or_insert_with(StreamOutputStallWatch::default);
            stream_output_stall_watch_update(
                watch,
                session_id,
                runtime.queue_depth,
                runtime.output_last_progress_age_ms,
            )
        };
        match stall {
            StreamOutputStallTransition::Unchanged => {}
            StreamOutputStallTransition::Stalled { stalled_ms } => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Warn,
                    STREAM_OUTPUT_STALLED_CODE,
                    &format!(
                        "The live stream is frozen: its output has not moved for {} seconds because this computer is too busy. It resumes by itself when the computer catches up. Closing heavy apps helps.",
                        stalled_ms / 1000
                    ),
                );
            }
            StreamOutputStallTransition::Resumed { stalled_ms } => {
                let _ = crate::recording::emit_health_event(
                    state,
                    Some(session_id),
                    crate::protocol::HealthLevel::Info,
                    STREAM_OUTPUT_RESUMED_CODE,
                    &format!(
                        "The live stream resumed after a freeze of about {} seconds. Viewers saw a frozen picture; the stream stayed connected.",
                        stalled_ms / 1000
                    ),
                );
            }
        }
        if let Some(stream_error) = error.as_deref() {
            crate::recording::publish_stream_output_failure_if_active(
                state,
                session_id,
                stream_error,
            );
        }
    }

    // L4 (plan 023): announce a degraded recording leg mid-session.
    // Startup and teardown own this mutex while awaiting bridge tasks. Never
    // wait for it from diagnostics: missing ownership means no active notice.
    let active_recording = state.recording.try_lock().ok();
    if active_recording
        .as_ref()
        .and_then(|recording| recording.as_ref())
        .is_some_and(|active| {
            active.session_id == session_id
                && !active.stop_requested
                && !active.pipeline.status().stages.iter().any(|stage| {
                    stage.state == crate::protocol::RecordingPipelineStageState::Failed
                })
        })
        && matches!(
            effective_encoder_bridge_output_role(diagnostics_context),
            EncoderBridgeOutputRole::Recording | EncoderBridgeOutputRole::Shared
        )
    {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let fire = {
            let mut guard = RECORDING_FPS_WATCH
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let watch = guard.get_or_insert_with(RecordingFpsWatch::default);
            recording_fps_watch_update(
                watch,
                session_id,
                runtime.input_fps,
                recording_diagnostics_target_fps,
                now_ms,
            )
        };
        if fire {
            let message = recording_degraded_message(
                diagnostics_context.stream_output.is_some(),
                runtime.input_fps.unwrap_or(0.0),
                recording_diagnostics_target_fps,
            );
            let _ = crate::recording::emit_health_event(
                state,
                Some(session_id),
                crate::protocol::HealthLevel::Warn,
                "recording-degraded",
                &message,
            );
        }
    }

    drop(active_recording);

    let diagnostic_stats = {
        let mut diagnostics = state.diagnostics.lock().await;
        let base = if diagnostics.session_id.as_deref() == Some(session_id) {
            diagnostics.clone()
        } else {
            starting_diagnostics(
                session_id,
                recording_diagnostics_target_fps,
                "encoder-bridge",
            )
        };
        let recording_output = diagnostics_context.recording_output;
        let stream_output = diagnostics_context.stream_output;
        // Plan 218 S2: this writer's bytes are the stream's when it feeds
        // the stream: the dedicated stream writer, or the one shared encoder
        // of a record+stream session. A recording-role writer's are not.
        let feeds_stream = stream_output.is_some()
            && effective_encoder_bridge_output_role(diagnostics_context)
                != EncoderBridgeOutputRole::Recording;
        let role_process_diagnostics =
            merge_encoder_bridge_role_process_diagnostics(&base, runtime, diagnostics_context);
        let recording_artifact_diagnostics = merge_encoder_bridge_recording_artifact_diagnostics(
            &base,
            runtime,
            diagnostics_context,
        );
        let role_diagnostics =
            merge_encoder_bridge_role_diagnostics(&base, runtime, diagnostics_context);
        let role_output_pressure =
            merge_encoder_bridge_role_output_pressure(&base, runtime, diagnostics_context);
        let (
            recording_output_frames,
            recording_output_bytes,
            stream_output_frames,
            stream_output_bytes,
        ) = match diagnostics_context.role {
            EncoderBridgeOutputRole::Recording => (
                runtime.video_toolbox_output_frames,
                runtime.video_toolbox_output_bytes,
                base.encoder_bridge_stream_video_toolbox_output_frames,
                base.encoder_bridge_stream_video_toolbox_output_bytes,
            ),
            EncoderBridgeOutputRole::Stream => (
                base.encoder_bridge_recording_video_toolbox_output_frames,
                base.encoder_bridge_recording_video_toolbox_output_bytes,
                runtime.video_toolbox_output_frames,
                runtime.video_toolbox_output_bytes,
            ),
            EncoderBridgeOutputRole::Shared => (0, 0, 0, 0),
        };
        let video_toolbox_output_frames = if diagnostics_context.separate_output_encoders_active {
            recording_output_frames.saturating_add(stream_output_frames)
        } else {
            runtime.video_toolbox_output_frames
        };
        let video_toolbox_output_bytes = if diagnostics_context.separate_output_encoders_active {
            recording_output_bytes.saturating_add(stream_output_bytes)
        } else {
            runtime.video_toolbox_output_bytes
        };
        let (
            recording_input_fps,
            stream_input_fps,
            recording_writer_loop_p95_ms,
            stream_writer_loop_p95_ms,
            recording_writer_active_p95_ms,
            stream_writer_active_p95_ms,
            recording_video_toolbox_fifo_enqueue_p95_ms,
            stream_video_toolbox_fifo_enqueue_p95_ms,
            recording_video_toolbox_fifo_enqueue_max_ms,
            stream_video_toolbox_fifo_enqueue_max_ms,
        ) = match diagnostics_context.role {
            EncoderBridgeOutputRole::Recording => (
                runtime.input_fps,
                base.encoder_bridge_stream_input_fps,
                runtime.writer_loop_p95_ms,
                base.encoder_bridge_stream_writer_loop_p95_ms,
                runtime.writer_active_p95_ms,
                base.encoder_bridge_stream_writer_active_p95_ms,
                runtime.video_toolbox_fifo_enqueue_p95_ms,
                base.encoder_bridge_stream_video_toolbox_fifo_enqueue_p95_ms,
                runtime.video_toolbox_fifo_enqueue_max_ms,
                base.encoder_bridge_stream_video_toolbox_fifo_enqueue_max_ms,
            ),
            EncoderBridgeOutputRole::Stream => (
                base.encoder_bridge_recording_input_fps,
                runtime.input_fps,
                base.encoder_bridge_recording_writer_loop_p95_ms,
                runtime.writer_loop_p95_ms,
                base.encoder_bridge_recording_writer_active_p95_ms,
                runtime.writer_active_p95_ms,
                base.encoder_bridge_recording_video_toolbox_fifo_enqueue_p95_ms,
                runtime.video_toolbox_fifo_enqueue_p95_ms,
                base.encoder_bridge_recording_video_toolbox_fifo_enqueue_max_ms,
                runtime.video_toolbox_fifo_enqueue_max_ms,
            ),
            EncoderBridgeOutputRole::Shared => {
                (None, None, None, None, None, None, None, None, None, None)
            }
        };
        let (
            recording_queue_depth,
            recording_queue_oldest_frame_age_ms,
            recording_queue_capacity_pressure_events,
            recording_queue_dropped_frames,
            stream_queue_depth,
            stream_queue_oldest_frame_age_ms,
            stream_queue_capacity_pressure_events,
            stream_queue_dropped_frames,
        ) = match diagnostics_context.role {
            EncoderBridgeOutputRole::Recording => (
                runtime.queue_depth,
                runtime.output_queue_oldest_frame_age_ms,
                runtime.output_queue_capacity_pressure_events,
                runtime.output_queue_dropped_frames,
                base.encoder_bridge_stream_queue_depth,
                base.encoder_bridge_stream_queue_oldest_frame_age_ms,
                base.encoder_bridge_stream_queue_capacity_pressure_events,
                base.encoder_bridge_stream_queue_dropped_frames,
            ),
            EncoderBridgeOutputRole::Stream => (
                base.encoder_bridge_recording_queue_depth,
                base.encoder_bridge_recording_queue_oldest_frame_age_ms,
                base.encoder_bridge_recording_queue_capacity_pressure_events,
                base.encoder_bridge_recording_queue_dropped_frames,
                runtime.queue_depth,
                runtime.output_queue_oldest_frame_age_ms,
                runtime.output_queue_capacity_pressure_events,
                runtime.output_queue_dropped_frames,
            ),
            EncoderBridgeOutputRole::Shared => (
                recording_output.map_or(0, |_| runtime.queue_depth),
                recording_output.and(runtime.output_queue_oldest_frame_age_ms),
                recording_output.map_or(0, |_| runtime.output_queue_capacity_pressure_events),
                recording_output.map_or(0, |_| runtime.output_queue_dropped_frames),
                stream_output.map_or(0, |_| runtime.queue_depth),
                stream_output.and(runtime.output_queue_oldest_frame_age_ms),
                stream_output.map_or(0, |_| runtime.output_queue_capacity_pressure_events),
                stream_output.map_or(0, |_| runtime.output_queue_dropped_frames),
            ),
        };
        let output_queue_oldest_frame_age_ms =
            if diagnostics_context.separate_output_encoders_active {
                match (
                    recording_queue_oldest_frame_age_ms,
                    stream_queue_oldest_frame_age_ms,
                ) {
                    (Some(recording), Some(stream)) => Some(recording.max(stream)),
                    (Some(age), None) | (None, Some(age)) => Some(age),
                    (None, None) => None,
                }
            } else {
                runtime.output_queue_oldest_frame_age_ms
            };
        let output_queue_capacity_pressure_events =
            if diagnostics_context.separate_output_encoders_active {
                recording_queue_capacity_pressure_events
                    .saturating_add(stream_queue_capacity_pressure_events)
            } else {
                runtime.output_queue_capacity_pressure_events
            };
        let output_queue_dropped_frames = if diagnostics_context.separate_output_encoders_active {
            recording_queue_dropped_frames.saturating_add(stream_queue_dropped_frames)
        } else {
            runtime.output_queue_dropped_frames
        };
        let queue_depth = if diagnostics_context.separate_output_encoders_active {
            recording_queue_depth.saturating_add(stream_queue_depth)
        } else {
            runtime.queue_depth
        };
        let error = merge_encoder_bridge_recording_error(&base, error, diagnostics_context);
        let next = apply_encoder_bridge_stats(
            base,
            EncoderBridgeDiagnosticSnapshot {
                queue_depth,
                output_queue_high_water_frames: role_output_pressure
                    .aggregate
                    .output_queue_high_water_frames,
                output_queue_oldest_frame_age_ms,
                output_queue_oldest_frame_age_high_water_ms: role_output_pressure
                    .aggregate
                    .output_queue_oldest_frame_age_high_water_ms,
                output_last_progress_age_ms: role_output_pressure
                    .aggregate
                    .output_last_progress_age_ms,
                output_queue_capacity_pressure_events,
                output_pressure_recovery_events: role_output_pressure
                    .aggregate
                    .output_pressure_recovery_events,
                output_queue_dropped_frames,
                output_pre_encode_skipped_frames: role_output_pressure
                    .aggregate
                    .output_pre_encode_skipped_frames,
                video_toolbox_pending_encode_frames: role_output_pressure
                    .aggregate
                    .video_toolbox_pending_encode_frames,
                video_toolbox_pending_fifo_frames: role_output_pressure
                    .aggregate
                    .video_toolbox_pending_fifo_frames,
                encoded_access_unit_dropped_frames: role_output_pressure
                    .aggregate
                    .encoded_access_unit_dropped_frames,
                recording_output_pressure: role_output_pressure.recording,
                stream_output_pressure: role_output_pressure.stream,
                recording_role_diagnostics: role_diagnostics.recording,
                stream_role_diagnostics: role_diagnostics.stream,
                input_fps: recording_artifact_diagnostics.input_fps,
                dropped_frames: role_process_diagnostics.dropped_frames,
                encoder_speed: role_process_diagnostics.encoder_speed,
                recording_dropped_frames: role_process_diagnostics.recording_dropped_frames,
                stream_dropped_frames: role_process_diagnostics.stream_dropped_frames,
                recording_encoder_speed: role_process_diagnostics.recording_encoder_speed,
                stream_encoder_speed: role_process_diagnostics.stream_encoder_speed,
                repeated_fed_frames: recording_artifact_diagnostics.repeated_fed_frames,
                repeated_frame_bursts: recording_artifact_diagnostics.repeated_frame_bursts,
                max_repeated_frame_run: recording_artifact_diagnostics.max_repeated_frame_run,
                synthetic_fallback_frames: recording_artifact_diagnostics.synthetic_fallback_frames,
                source_to_encode_age_ms: recording_artifact_diagnostics.source_to_encode_age_ms,
                source_to_encode_age_p95_ms: recording_artifact_diagnostics
                    .source_to_encode_age_p95_ms,
                repeated_frame_age_p95_ms: recording_artifact_diagnostics.repeated_frame_age_p95_ms,
                repeated_frame_age_max_ms: recording_artifact_diagnostics.repeated_frame_age_max_ms,
                metal_target_frames: role_diagnostics.aggregate.metal_target_frames,
                raw_video_copied_frames: role_process_diagnostics.raw_video_copied_frames,
                recording_raw_video_copied_frames: role_process_diagnostics
                    .recording_raw_video_copied_frames,
                stream_raw_video_copied_frames: role_process_diagnostics
                    .stream_raw_video_copied_frames,
                metal_target_copied_frames: role_diagnostics.aggregate.metal_target_copied_frames,
                metal_target_handle_frames: role_diagnostics.aggregate.metal_target_handle_frames,
                zero_copy_frames: role_diagnostics.aggregate.zero_copy_frames,
                video_toolbox_probe_frames: role_diagnostics.aggregate.video_toolbox_probe_frames,
                video_toolbox_probe_bytes: role_diagnostics.aggregate.video_toolbox_probe_bytes,
                video_toolbox_probe_errors: role_diagnostics.aggregate.video_toolbox_probe_errors,
                video_toolbox_output_frames,
                video_toolbox_output_bytes,
                video_toolbox_output_encode_ms: role_diagnostics
                    .aggregate
                    .video_toolbox_output_encode_ms,
                recording_output_width: recording_output.map(|output| output.width),
                recording_output_height: recording_output.map(|output| output.height),
                recording_output_fps: recording_output.map(|output| output.fps),
                recording_output_bitrate_kbps: recording_output.map(|output| output.bitrate_kbps),
                stream_output_width: stream_output.map(|output| output.width),
                stream_output_height: stream_output.map(|output| output.height),
                stream_output_fps: stream_output.map(|output| output.fps),
                stream_output_bitrate_kbps: stream_output.map(|output| output.bitrate_kbps),
                active_video_toolbox_output_encoders: diagnostics_context
                    .active_video_toolbox_output_encoders,
                active_encoded_output_encoders: diagnostics_context.active_encoded_output_encoders,
                recording_video_toolbox_output_frames: recording_output_frames,
                recording_video_toolbox_output_bytes: recording_output_bytes,
                stream_video_toolbox_output_frames: stream_output_frames,
                stream_video_toolbox_output_bytes: stream_output_bytes,
                separate_output_encoders_active: diagnostics_context
                    .separate_output_encoders_active,
                compositor_wait_p95_ms: role_diagnostics.aggregate.compositor_wait_p95_ms,
                video_toolbox_submit_p95_ms: role_diagnostics.aggregate.video_toolbox_submit_p95_ms,
                raw_video_fifo_write_p95_ms: role_diagnostics.aggregate.raw_video_fifo_write_p95_ms,
                video_toolbox_fifo_write_p95_ms: role_diagnostics
                    .aggregate
                    .video_toolbox_fifo_write_p95_ms,
                video_toolbox_fifo_enqueue_p95_ms: role_diagnostics
                    .aggregate
                    .video_toolbox_fifo_enqueue_p95_ms,
                video_toolbox_fifo_enqueue_max_ms: role_diagnostics
                    .aggregate
                    .video_toolbox_fifo_enqueue_max_ms,
                writer_loop_p95_ms: role_diagnostics.aggregate.writer_loop_p95_ms,
                writer_sleep_p95_ms: role_diagnostics.aggregate.writer_sleep_p95_ms,
                writer_active_p95_ms: role_diagnostics.aggregate.writer_active_p95_ms,
                deadline_lag_p95_ms: role_diagnostics.aggregate.deadline_lag_p95_ms,
                deadline_lag_max_ms: role_diagnostics.aggregate.deadline_lag_max_ms,
                late_deadline_ticks: role_diagnostics.aggregate.late_deadline_ticks,
                schedule_skipped_ms: role_diagnostics.aggregate.schedule_skipped_ms,
                recording_input_fps,
                stream_input_fps,
                recording_queue_depth,
                recording_queue_oldest_frame_age_ms,
                recording_queue_capacity_pressure_events,
                recording_queue_dropped_frames,
                stream_queue_depth,
                stream_queue_oldest_frame_age_ms,
                stream_queue_capacity_pressure_events,
                stream_queue_dropped_frames,
                recording_writer_loop_p95_ms,
                stream_writer_loop_p95_ms,
                recording_writer_active_p95_ms,
                stream_writer_active_p95_ms,
                recording_video_toolbox_fifo_enqueue_p95_ms,
                stream_video_toolbox_fifo_enqueue_p95_ms,
                recording_video_toolbox_fifo_enqueue_max_ms,
                stream_video_toolbox_fifo_enqueue_max_ms,
                // Only an encoder that counted bytes measured anything: the
                // raw-frame path (FFmpeg encodes) reports a 0 kbps window over
                // none, which would overwrite FFmpeg's own packet count.
                stream_measured_bitrate_kbps: (feeds_stream
                    && runtime.video_toolbox_output_bytes > 0)
                    .then_some(runtime.encoded_output_window_kbps)
                    .flatten(),
                stream_output_total_bytes: (feeds_stream && runtime.video_toolbox_output_bytes > 0)
                    .then_some(runtime.video_toolbox_output_bytes),
                stream_video_toolbox_fifo_write_p95_ms: feeds_stream
                    .then_some(runtime.video_toolbox_fifo_write_p95_ms)
                    .flatten(),
                stream_queue_age_p95_ms: feeds_stream
                    .then_some(runtime.output_queue_age_p95_ms)
                    .flatten(),
                stream_queue_depth_trips: feeds_stream.then_some(runtime.output_queue_depth_trips),
                stream_queue_age_trips: feeds_stream.then_some(runtime.output_queue_age_trips),
                stream_queue_last_trip: feeds_stream
                    .then_some(runtime.output_queue_last_trip)
                    .flatten()
                    .map(|trip| trip.label().to_string()),
                stream_delivery,
                error,
            },
            recording_diagnostics_target_fps,
        );
        *diagnostics = next.clone();
        next
    };
    state.emit_event(
        "diagnostics.stats",
        apply_runtime_diagnostics_snapshot(diagnostic_stats, state.ffmpeg_work.snapshot()),
    );
}

fn measured_input_fps(frames_written: u64, started_at: Instant) -> Option<f64> {
    if frames_written == 0 {
        return None;
    }
    Some(frames_written as f64 / started_at.elapsed().as_secs_f64().max(0.001))
}

fn encoder_bridge_input_frame_count(
    video_output: EncoderBridgeVideoOutput,
    scheduled_frames: u64,
    raw_delivered_frames: u64,
) -> u64 {
    if matches!(video_output, EncoderBridgeVideoOutput::RawYuv420p) {
        raw_delivered_frames
    } else {
        scheduled_frames
    }
}

fn p95_ms(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.total_cmp(right));
    let index = (((95.0 / 100.0) * sorted.len() as f64).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    Some(sorted[index])
}

#[cfg(any(test, debug_assertions))]
fn frame_count(duration_ms: u64, fps: u32) -> u64 {
    duration_ms
        .saturating_mul(u64::from(fps))
        .saturating_add(999)
        / 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::idle_diagnostics;
    use std::cell::Cell;
    use std::rc::Rc;

    /// #3116 review: "submitted" counts what Media Foundation's
    /// `ProcessInput` took, as each encoder progress reports it, window by
    /// window; a queued input it never took is not counted.
    #[test]
    fn windows_d3d11_writer_counts_the_inputs_media_foundation_took() {
        let mut accepted = WindowsD3d11AcceptedInputs::new(false);
        accepted.take(2);
        accepted.take(0);
        accepted.take(1);
        assert_eq!(accepted.take_window(), 3);
        assert_eq!(accepted.take_window(), 0, "a window starts again");
        let totals = WindowsD3d11WriterTotals::default().with_window(3, 3, 9_000, 0);
        accepted.take(1);
        let session = totals.with_window(accepted.take_window(), 1, 3_000, 0);
        assert_eq!(session.runtime_stats().zero_copy_frames, 4);
    }

    /// #3116 review: Media Foundation took inputs after the writer's last
    /// poll, then the generation was replaced (pump stopped, poll failed or
    /// a submission failed). The retiring worker's remainder is counted once
    /// as the writer adopts the replacement; the new worker's from then on.
    #[test]
    fn windows_d3d11_writer_carries_accepted_inputs_across_a_generation_replacement() {
        let pending = |count: &Arc<AtomicU64>| -> WindowsD3d11GenerationAcceptedInputs {
            let count = Arc::clone(count);
            Box::new(move || count.swap(0, Ordering::SeqCst))
        };
        let retiring = Arc::new(AtomicU64::new(0));
        let replacement = Arc::new(AtomicU64::new(0));
        let mut accepted = WindowsD3d11AcceptedInputs::new(false);
        accepted.adopt_generation(Some(pending(&retiring)));
        accepted.take(3); // polled progress
        retiring.store(2, Ordering::SeqCst); // taken after the last poll
        accepted.adopt_generation(Some(pending(&replacement)));
        assert_eq!(accepted.take_window(), 5);
        retiring.store(7, Ordering::SeqCst);
        replacement.store(1, Ordering::SeqCst);
        accepted.collect_generation(); // the end of the take
        assert_eq!(
            accepted.take_window(),
            1,
            "only the current generation is collected"
        );
        accepted.collect_generation();
        assert_eq!(accepted.take_window(), 0, "collected once");
    }

    /// #3116: the D3D11 writer's two-second windows add up to session
    /// totals, which is how the frame accounting and the gates read them.
    #[test]
    fn windows_d3d11_writer_reports_session_totals_not_the_last_window() {
        let mut totals = WindowsD3d11WriterTotals::default();
        for _ in 0..112 {
            // A 225 s take at about 13 fps: two-second windows of 26 frames.
            totals = totals.with_window(26, 26, 337_000, 1);
        }
        // The last, open window and the frames drained at Stop.
        let session = totals.with_window(25, 27, 300_000, 0);
        assert_eq!(
            session,
            WindowsD3d11WriterTotals {
                submitted_frames: 2_937,
                output_frames: 2_939,
                output_bytes: 38_044_000,
                pressure_skips: 112,
            }
        );
        let stats = session.runtime_stats();
        assert_eq!(stats.zero_copy_frames, 2_937);
        assert_eq!(stats.video_toolbox_output_frames, 2_939);
        assert_eq!(stats.video_toolbox_output_bytes, 38_044_000);
        assert_eq!(stats.output_queue_capacity_pressure_events, 112);
    }

    /// #3322: what one run of the real D3D11 writer over a fake encoder did.
    #[cfg(target_os = "windows")]
    struct WindowsD3d11WriterRun {
        /// Audio sample zero, read when the writer reported its startup.
        epoch: Option<Instant>,
        startup: std::result::Result<(), String>,
        /// Every picture offered to the encoder, in order.
        offered: Vec<OfferedD3d11Picture>,
    }

    #[cfg(target_os = "windows")]
    #[derive(Clone, Copy)]
    struct OfferedD3d11Picture {
        captured_at: Instant,
        answered_at: Instant,
        pts_100ns: i64,
        taken: bool,
    }

    #[cfg(target_os = "windows")]
    impl WindowsD3d11WriterRun {
        fn first_taken(&self) -> OfferedD3d11Picture {
            *self
                .offered
                .iter()
                .find(|picture| picture.taken)
                .expect("a taken picture")
        }
    }

    /// Runs the real writer. The encoder holds `held_pictures` before its
    /// first access unit and refuses the first `refusals` pictures; a newer
    /// picture is published with every answer. `audio_zero` is the one another
    /// leg already set.
    #[cfg(target_os = "windows")]
    fn run_windows_d3d11_writer(
        held_pictures: usize,
        refusals: usize,
        audio_zero: Option<Instant>,
    ) -> WindowsD3d11WriterRun {
        use crate::compositor::{CompositorFrameExportHandle, CompositorPixelFormat};
        use crate::windows_d3d11_device::*;

        const GENERATION: u64 = 1;
        const ROLE: WindowsD3d11MediaRole = WindowsD3d11MediaRole::Record;
        let selection =
            WindowsDxgiOutputSelection::resolve("screen:dxgi:0000000000000007:0").unwrap();
        let store: CompositorFrameStore =
            Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        let publish = {
            let store = store.clone();
            let (release_sender, releases) =
                WindowsD3d11TextureLeaseReleaseSender::bounded(8).unwrap();
            move |sequence: u64| {
                while releases.try_recv().is_ok() {}
                let ticket = WindowsD3d11TextureLeaseTicket::new(
                    WindowsD3d11TextureLeaseMetadata {
                        generation: GENERATION,
                        lease_id: WindowsD3d11TextureLeaseId::from_u64(sequence),
                        adapter_luid: selection.adapter_luid,
                        width: 64,
                        height: 36,
                        format: WindowsD3d11TextureFormat::Nv12,
                        sequence,
                        synchronization: WindowsD3d11SynchronizationToken {
                            generation: GENERATION,
                            fence_value: sequence,
                        },
                        role: ROLE,
                    },
                    release_sender.clone(),
                )
                .unwrap();
                let captured_at = Instant::now();
                store.lock().unwrap().publish_with_metadata(
                    sequence,
                    64,
                    36,
                    CompositorPixelFormat::d3d11_nv12(64, 36),
                    CompositorFrameExportHandle::d3d11_texture(ticket),
                    captured_at,
                    Vec::new(),
                );
                captured_at
            }
        };
        let offered = Arc::new(StdMutex::new(Vec::new()));
        let mut newest = publish(1);
        let client = {
            let offered = offered.clone();
            fake_encoder_media_client(
                ROLE,
                selection,
                GENERATION,
                held_pictures,
                move |sequence, pts_100ns| {
                    let mut offered = offered.lock().unwrap();
                    let taken = offered.len() >= refusals;
                    offered.push(OfferedD3d11Picture {
                        captured_at: newest,
                        answered_at: Instant::now(),
                        pts_100ns,
                        taken,
                    });
                    newest = publish(sequence + 1);
                    taken
                },
            )
        };
        let input = WindowsD3d11EncoderTicketSource::without_pump(client, store, ROLE, GENERATION);
        let fifo_path =
            std::env::temp_dir().join(format!("videorc-d3d11-epoch-{}", uuid::Uuid::new_v4()));
        let stop = Arc::new(AtomicBool::new(false));
        let video_epoch = Arc::new(SessionEpoch::new());
        if let Some(zero) = audio_zero {
            video_epoch.set(zero).unwrap();
        }
        let (startup_ready_tx, startup_ready_rx) = oneshot::channel();
        let (diagnostics_tx, _diagnostics_rx) = watch::channel(None);
        let params = WindowsD3d11RecordingWriterParams {
            session_id: "d3d11-epoch".to_string(),
            target_fps: 30,
            fifo: std::fs::File::create(&fifo_path).unwrap().into(),
            input,
            stop: stop.clone(),
            terminal_failure: Arc::default(),
            startup_ready_tx: Some(startup_ready_tx),
            diagnostics_tx,
            diagnostics_context: EncoderBridgeDiagnosticsContext::shared(),
            video_epoch: video_epoch.clone(),
            accounts_session_frames: false,
        };
        let writer = thread::spawn(move || write_windows_d3d11_recording_frames(params));
        // The writer always answers: its first access unit, or its own
        // startup deadline.
        let startup = startup_ready_rx.blocking_recv().unwrap();
        let epoch = video_epoch.get().copied();
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        let _ = std::fs::remove_file(&fifo_path);
        let offered = offered.lock().unwrap().clone();
        WindowsD3d11WriterRun {
            epoch,
            startup,
            offered,
        }
    }

    /// #3322: all sound sat about 100 ms before the picture in D3D11 takes,
    /// because audio sample zero was the moment the encoder gave out its
    /// first access unit. It is the first submitted picture's own time,
    /// however many pictures the encoder holds first.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_audio_starts_at_the_first_submitted_picture_not_the_first_output() {
        for held_pictures in [0, 3, 12] {
            let run = run_windows_d3d11_writer(held_pictures, 0, None);
            assert_eq!(run.startup, Ok(()));
            assert!(run.offered.len() > held_pictures);
            let first = run.first_taken();
            let epoch = run.epoch.expect("audio sample zero");
            assert!(
                (first.captured_at..=first.answered_at).contains(&epoch),
                "{held_pictures} held: sound starts {:?} after the first picture was taken",
                epoch.saturating_duration_since(first.answered_at)
            );
            assert_eq!(first.pts_100ns, 0, "the first picture is PTS zero");
        }
    }

    /// #3322: a refused first picture never reaches the file, so it must not
    /// set audio sample zero; the newer one the encoder takes does.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_audio_start_ignores_a_picture_the_encoder_refused() {
        let run = run_windows_d3d11_writer(3, 2, None);
        assert_eq!(run.startup, Ok(()));
        let first = run.first_taken();
        let epoch = run.epoch.expect("audio sample zero");
        assert!((first.captured_at..=first.answered_at).contains(&epoch));
        assert_eq!(first.pts_100ns, 0);
    }

    /// #3322: a split session's stream leg starts after its recording leg and
    /// shares its audio, so its first picture keeps its distance from zero.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_second_legs_pictures_keep_their_distance_from_the_audio_start() {
        let zero = Instant::now() - Duration::from_millis(170);
        let run = run_windows_d3d11_writer(3, 0, Some(zero));
        assert_eq!(run.startup, Ok(()));
        assert_eq!(run.epoch, Some(zero), "the first leg's zero stands");
        let first = run.first_taken();
        let since_zero = |at: Instant| (at - zero).as_nanos() as i64 / 100;
        assert!(
            (since_zero(first.captured_at)..=since_zero(first.answered_at))
                .contains(&first.pts_100ns),
            "first PTS {} (100 ns) for a picture {:?} after zero",
            first.pts_100ns,
            first.captured_at - zero
        );
    }

    /// #3322: an encoder that never gives out a picture still fails the
    /// start; an early audio sample zero does not turn it into a take.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_d3d11_writer_fails_the_start_when_no_picture_ever_comes_out() {
        let run = run_windows_d3d11_writer(usize::MAX, 0, None);
        let error = run.startup.expect_err("no access unit, no take");
        assert!(error.contains("startup access unit"), "{error}");
    }

    #[test]
    fn windows_d3d11_pts_zero_is_the_audio_start_on_both_legs() {
        let zero = Instant::now();
        let slot = 666_666; // two empty slots before the first picture
        assert_eq!(windows_d3d11_pts_shift_100ns(slot, zero, zero), -slot);
        let later = zero + Duration::from_millis(170);
        assert_eq!(
            slot + windows_d3d11_pts_shift_100ns(slot, later, zero),
            1_700_000
        );
        // PTS zero was due as long before a slot as that slot's own PTS.
        assert_eq!(
            windows_d3d11_pts_zero_at(later, -slot),
            later + Duration::from_nanos(66_666_600)
        );
        assert_eq!(windows_d3d11_pts_zero_at(later, 1_700_000), zero);
    }

    #[test]
    fn only_combined_feeds_session_frame_accounting_during_an_iso_take() {
        // #1631: the Screen and Camera writers run under the Recording role
        // beside Combined; counting them tripled the session's fresh and MF
        // submitted frames and diluted the repeat ratio the freeze signal reads.
        let store = Arc::new(SourceIsoBatchStore::default());
        let member = |role| IsoBatchMember {
            store: store.clone(),
            role,
        };
        assert!(bridge_accounts_session_frames(
            EncoderBridgeOutputRole::Recording,
            Some(&member(source_iso_batch::COMBINED)),
        ));
        for role in [source_iso_batch::SCREEN, source_iso_batch::CAMERA] {
            assert!(!bridge_accounts_session_frames(
                EncoderBridgeOutputRole::Recording,
                Some(&member(role)),
            ));
            // #3116 review: nor do their diagnostics land on Combined's.
            assert!(!bridge_feeds_session_diagnostics(Some(&member(role))));
        }
        assert!(bridge_feeds_session_diagnostics(Some(&member(
            source_iso_batch::COMBINED
        ))));
        assert!(bridge_feeds_session_diagnostics(None));
        // Outside an ISO take nothing changes: Recording and Shared count,
        // a dedicated stream writer never does.
        assert!(bridge_accounts_session_frames(
            EncoderBridgeOutputRole::Recording,
            None
        ));
        assert!(bridge_accounts_session_frames(
            EncoderBridgeOutputRole::Shared,
            None
        ));
        assert!(!bridge_accounts_session_frames(
            EncoderBridgeOutputRole::Stream,
            None
        ));
    }

    fn store_recording_artifact_diagnostics(
        stats: &mut DiagnosticStats,
        recording: EncoderBridgeRecordingArtifactDiagnostics,
    ) {
        stats.encoder_bridge_input_fps = recording.input_fps;
        stats.encoder_bridge_repeated_frames = recording.repeated_fed_frames;
        stats.encoder_bridge_repeated_frame_bursts = recording.repeated_frame_bursts;
        stats.encoder_bridge_max_repeated_frame_run = recording.max_repeated_frame_run;
        stats.encoder_bridge_synthetic_frames = recording.synthetic_fallback_frames;
        stats.encoder_bridge_source_age_ms = recording.source_to_encode_age_ms;
        stats.encoder_bridge_source_age_p95_ms = recording.source_to_encode_age_p95_ms;
        stats.encoder_bridge_repeated_frame_age_p95_ms = recording.repeated_frame_age_p95_ms;
        stats.encoder_bridge_repeated_frame_age_max_ms = recording.repeated_frame_age_max_ms;
    }

    fn store_role_diagnostics(
        stats: &mut DiagnosticStats,
        diagnostics: EncoderBridgeMergedRoleDiagnostics,
    ) {
        stats.encoder_bridge_recording_role_diagnostics = diagnostics.recording;
        stats.encoder_bridge_stream_role_diagnostics = diagnostics.stream;
    }

    fn test_lifecycle_publisher(
        capacity: usize,
        start: Option<std_mpsc::Receiver<()>>,
    ) -> (
        EncoderBridgeLifecycleTransitionPublisher,
        std_mpsc::Receiver<EncoderBridgeLifecycleWorkerRecord>,
        thread::JoinHandle<()>,
    ) {
        let (record_tx, record_rx) = std_mpsc::channel();
        let (publisher, worker) =
            spawn_encoder_bridge_lifecycle_publisher(capacity, start, move |record, _state| {
                let _ = record_tx.send(record);
            });
        (publisher, record_rx, worker)
    }

    fn recv_lifecycle_records(
        receiver: &std_mpsc::Receiver<EncoderBridgeLifecycleWorkerRecord>,
        count: usize,
    ) -> Vec<EncoderBridgeLifecycleWorkerRecord> {
        (0..count)
            .map(|_| {
                receiver
                    .recv_timeout(Duration::from_secs(1))
                    .expect("autonomous lifecycle worker persists the next record")
            })
            .collect()
    }

    #[test]
    fn encoder_bridge_lifecycle_admission_refuses_a_live_previous_session_resource() {
        let mut registry = EncoderBridgeWriterRegistry::default();
        registry.register(
            "writer-previous",
            "session-previous",
            EncoderBridgeOutputRole::Shared,
        );

        let blocker = registry
            .admission_blocker("session-next")
            .expect("a capture-relevant writer from another session must fail admission");

        assert_eq!(blocker.live_outer_writers, 1);
        assert_eq!(blocker.live_fifo_writers, 0);
        assert_eq!(blocker.live_resources, 1);
        let writer = registry
            .writers
            .get("writer-previous")
            .expect("registered writer identity");
        assert_eq!(writer.session_id, "session-previous");
        assert_eq!(writer.role, EncoderBridgeOutputRole::Shared);
    }

    #[test]
    fn autonomous_lifecycle_worker_persists_without_a_recording_side_drain() {
        let (publisher, persisted, worker) = test_lifecycle_publisher(4, None);
        let gate = publisher.persistence_gate();
        publisher.publish(EncoderBridgeLifecycleTransitionEnvelope {
            transition: EncoderBridgeLifecycleTransition {
                sequence: 1,
                writer_id: "writer-autonomous".to_string(),
                session_id: "session-autonomous".to_string(),
                role: EncoderBridgeOutputRole::Recording,
                state: "outer-exited/resource-released",
                lifecycle: EncoderBridgeLifecycleSnapshot::default(),
            },
            state: None,
            gate: gate.clone(),
        });

        assert!(matches!(
            persisted
                .recv_timeout(Duration::from_secs(1))
                .expect("dedicated worker consumes on every platform"),
            EncoderBridgeLifecycleWorkerRecord::Transition(transition)
                if transition.sequence == 1
                    && transition.state == "outer-exited/resource-released"
        ));
        drop(gate);
        drop(publisher);
        worker.join().expect("test persistence worker joins");
    }

    #[test]
    fn lifecycle_queue_overflow_coalesces_the_latest_authoritative_snapshot() {
        let (start_tx, start_rx) = std_mpsc::channel();
        let (publisher, persisted, worker) = test_lifecycle_publisher(1, Some(start_rx));
        let gate = publisher.persistence_gate();
        for sequence in 1..=3 {
            publisher.publish(EncoderBridgeLifecycleTransitionEnvelope {
                transition: EncoderBridgeLifecycleTransition {
                    sequence,
                    writer_id: format!("writer-{sequence}"),
                    session_id: "session-overflow".to_string(),
                    role: EncoderBridgeOutputRole::Recording,
                    state: "overflow-fixture",
                    lifecycle: EncoderBridgeLifecycleSnapshot {
                        live_outer_writers: sequence as usize,
                        live_fifo_writers: sequence as usize,
                        live_resources: sequence as usize,
                        detached_writers: sequence as usize,
                    },
                },
                state: None,
                gate: gate.clone(),
            });
        }
        start_tx.send(()).expect("release persistence worker");

        let records = recv_lifecycle_records(&persisted, 2);
        assert!(matches!(
            &records[0],
            EncoderBridgeLifecycleWorkerRecord::Transition(transition)
                if transition.sequence == 1
        ));
        assert!(matches!(
            &records[1],
            EncoderBridgeLifecycleWorkerRecord::Overflow {
                dropped_transitions: 2,
                latest_sequence: 3,
                lifecycle,
            } if lifecycle.live_outer_writers == 3
                && lifecycle.live_fifo_writers == 3
                && lifecycle.live_resources == 3
                && lifecycle.detached_writers == 3
        ));
        drop(gate);
        drop(publisher);
        worker.join().expect("test persistence worker joins");
    }

    #[test]
    fn fifo_registration_precedes_spawn_and_failed_spawn_rolls_it_back() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (publisher, persisted, worker) = test_lifecycle_publisher(8, None);
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test_with_publisher(
            "session-failed-fifo-spawn",
            EncoderBridgeOutputRole::Recording,
            publisher.clone(),
        );

        let error = spawn_registered_fifo_writer_with(
            Some(lifecycle.clone()),
            || panic!("writer body must not run when spawn fails"),
            |task| {
                assert_eq!(encoder_bridge_lifecycle_snapshot().live_fifo_writers, 1);
                drop(task);
                Err(io::Error::other("injected thread spawn failure"))
            },
        )
        .expect_err("injected spawner fails");

        assert!(error.to_string().contains("injected thread spawn failure"));
        assert_eq!(encoder_bridge_lifecycle_snapshot().live_fifo_writers, 0);
        let records = recv_lifecycle_records(&persisted, 2);
        let transitions = records
            .iter()
            .filter_map(|record| match record {
                EncoderBridgeLifecycleWorkerRecord::Transition(transition) => Some(transition),
                EncoderBridgeLifecycleWorkerRecord::Overflow { .. } => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            transitions
                .iter()
                .map(|transition| transition.state)
                .collect::<Vec<_>>(),
            vec!["fifo-started", "fifo-exited"]
        );
        assert!(transitions[0].sequence < transitions[1].sequence);
        lifecycle.cancel_failed_start();
        assert_eq!(encoder_bridge_lifecycle_snapshot().live_resources, 0);
        drop(lifecycle);
        drop(publisher);
        worker.join().expect("test persistence worker joins");
    }

    #[test]
    fn media_foundation_final_drain_is_short_only_after_stop() {
        let full = Duration::from_secs(5);
        assert_eq!(
            media_foundation_writer_drain_timeout(true, full),
            MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT
        );
        assert_eq!(media_foundation_writer_drain_timeout(false, full), full);
        // Never longer than the encoder's own bound.
        assert_eq!(
            media_foundation_writer_drain_timeout(true, Duration::from_millis(200)),
            Duration::from_millis(200)
        );
    }

    #[test]
    fn a_stop_that_arrives_mid_drain_pulls_the_drain_deadline_in() {
        // #1074 review: an encoder error started the drain with the full 5 s
        // bound, then Stop arrived 300 ms in. The drain must end 1 s after
        // Stop, inside Stop's TERM fallback, not 5 s after it started.
        let start = Instant::now();
        let full_deadline = start + Duration::from_secs(5);
        let stop_at = start + Duration::from_millis(300);
        assert_eq!(
            media_foundation_drain_deadline_after_stop(full_deadline, stop_at),
            stop_at + MEDIA_FOUNDATION_STOP_DRAIN_TIMEOUT
        );
        // A deadline already sooner than the Stop bound is never extended.
        let near_deadline = start + Duration::from_millis(500);
        assert_eq!(
            media_foundation_drain_deadline_after_stop(near_deadline, stop_at),
            near_deadline
        );
    }

    #[test]
    fn a_writer_behind_its_schedule_at_stop_writes_the_ticks_it_owes_first() {
        // #1075: the CPU compositor left the writer 820 ms behind at noisy
        // 1080p60; quitting at the Stop flag ended the take 0.8 s early.
        let interval = Duration::from_secs_f64(1.0 / 60.0);
        let stop_at = Instant::now();
        let behind = stop_at - Duration::from_millis(820);
        assert_eq!(
            media_foundation_stop_catch_up(behind, stop_at, stop_at, interval),
            MediaFoundationStopCatchUp::Continue
        );
        // The tick due exactly at Stop is still written; the next one isn't.
        assert_eq!(
            media_foundation_stop_catch_up(stop_at, stop_at, stop_at, interval),
            MediaFoundationStopCatchUp::Continue
        );
        assert_eq!(
            media_foundation_stop_catch_up(stop_at + interval, stop_at, stop_at, interval),
            MediaFoundationStopCatchUp::Complete
        );
        // A writer on schedule completes at once: Stop costs it nothing.
        assert_eq!(
            media_foundation_stop_catch_up(
                stop_at + Duration::from_millis(5),
                stop_at,
                stop_at - Duration::from_millis(3),
                interval
            ),
            MediaFoundationStopCatchUp::Complete
        );
    }

    #[test]
    fn a_writer_that_cannot_catch_up_to_stop_gives_up_within_its_budget() {
        let interval = Duration::from_secs_f64(1.0 / 30.0);
        let stop_at = Instant::now();
        let behind = stop_at - interval * 3;
        let just_inside =
            stop_at + MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET - Duration::from_millis(1);
        assert_eq!(
            media_foundation_stop_catch_up(behind, stop_at, just_inside, interval),
            MediaFoundationStopCatchUp::Continue
        );
        assert_eq!(
            media_foundation_stop_catch_up(
                behind,
                stop_at,
                stop_at + MEDIA_FOUNDATION_STOP_CATCH_UP_BUDGET,
                interval
            ),
            MediaFoundationStopCatchUp::OutOfTime { owed_ticks: 4 }
        );
    }

    #[test]
    fn a_stuck_encoder_after_stop_drops_its_tail_instead_of_failing_the_take() {
        // #1074: NVIDIA's MFT held one frame and never signalled
        // DrainComplete; the take must end with the frame dropped.
        assert_eq!(
            media_foundation_drain_verdict(true, false, 1),
            MediaFoundationDrainVerdict::TailDropped { frames: 1 }
        );
        // After Stop, nothing pending is complete even without the event.
        assert_eq!(
            media_foundation_drain_verdict(true, false, 0),
            MediaFoundationDrainVerdict::Complete
        );
        assert_eq!(
            media_foundation_drain_verdict(true, true, 0),
            MediaFoundationDrainVerdict::Complete
        );
        // Without a Stop, an incomplete drain stays a terminal failure.
        assert_eq!(
            media_foundation_drain_verdict(false, false, 1),
            MediaFoundationDrainVerdict::Failed
        );
        assert_eq!(
            media_foundation_drain_verdict(false, false, 0),
            MediaFoundationDrainVerdict::Failed
        );
        assert_eq!(
            media_foundation_drain_verdict(false, true, 0),
            MediaFoundationDrainVerdict::Complete
        );
    }

    #[test]
    fn main_loop_downstream_close_survives_into_final_drain_timeout_verdict() {
        let terminal_failure = Arc::new(StdMutex::new(None));
        let mut drain_state = EncoderBridgeDrainState::default();
        let message = drain_state.record_main_loop_error(
            &terminal_failure,
            EncoderBridgeOutputRole::Recording,
            &io::Error::new(io::ErrorKind::BrokenPipe, "muxer closed FIFO"),
        );

        assert!(message.contains("downstream closed"));
        assert_eq!(
            read_encoder_bridge_terminal_failure(&terminal_failure),
            None
        );
        assert!(drain_state.downstream_closed);
        assert!(!drain_state.pending_timeout_is_terminal(3, 2));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_error_no_data_is_classified_as_a_closed_downstream() {
        let error = io::Error::from_raw_os_error(232); // ERROR_NO_DATA

        assert!(io_error_is_downstream_closed(&error));
    }

    #[cfg(unix)]
    #[test]
    fn unix_epipe_is_classified_as_a_closed_downstream() {
        let error = io::Error::from_raw_os_error(libc::EPIPE);

        assert!(io_error_is_downstream_closed(&error));
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn portable_pipe_kinds_are_classified_as_a_closed_downstream() {
        for kind in [
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::WriteZero,
            io::ErrorKind::UnexpectedEof,
        ] {
            assert!(
                io_error_is_downstream_closed(&io::Error::new(kind, "closed")),
                "{kind:?} must classify as a closed downstream"
            );
        }
        assert!(!io_error_is_downstream_closed(&io::Error::new(
            io::ErrorKind::TimedOut,
            "still a real writer failure"
        )));
    }

    fn test_session_with_writer(
        stop: Arc<AtomicBool>,
        writer: thread::JoinHandle<()>,
        lifecycle: EncoderBridgeWriterLifecycle,
    ) -> EncoderBridgeRecordingSession {
        EncoderBridgeRecordingSession {
            stop,
            graceful_stop_at: None,
            stop_catch_up: None,
            iso_member: None,
            terminal_failure: Arc::new(StdMutex::new(None)),
            startup_ready: None,
            preparation_deadline: PREPARATION_DEADLINE,
            pipe_open_deadline: None,
            startup_trace: Arc::default(),
            bootstrap_reader: StdMutex::new(None),
            fifo_path: PathBuf::from("/nonexistent-test-fifo"),
            writer: Some(writer),
            diagnostics_task: None,
            writer_events: None,
            lifecycle: Some(lifecycle),
            #[cfg(target_os = "windows")]
            d3d11_input: None,
        }
    }

    fn wait_for_lifecycle_resources_to_clear() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while encoder_bridge_lifecycle_snapshot().live_resources != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(encoder_bridge_lifecycle_snapshot().live_resources, 0);
    }

    #[test]
    fn stop_and_reap_joins_a_cooperative_writer_and_reports_success() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-cooperative",
            EncoderBridgeOutputRole::Shared,
        );
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            while !writer_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
        });
        let session = test_session_with_writer(stop, writer, lifecycle);
        let report = session.stop_and_reap(Duration::from_secs(2));
        assert!(report.reaped);
        assert_eq!(report.lifecycle.live_resources, 0);
    }

    /// #3116 review: the writer's last counts (sent once more after the
    /// drain at Stop) ride its diagnostics channel. Teardown waits, inside
    /// the deadline, for the task that applies them; when that task is late
    /// or blocked, the report itself carries the writer's final event.
    /// `gate_open` decides whether the task may apply anything at all.
    fn stop_and_reap_with_diagnostics_task(
        session_id: &str,
        gate_open: bool,
    ) -> (EncoderBridgeShutdownReport, u64) {
        stop_and_reap_iso_writer_with_diagnostics_task(session_id, gate_open, None)
    }

    /// The same teardown for a writer in an ISO take, `iso_role` naming its
    /// file (`source_iso_batch::COMBINED`, `SCREEN` or `CAMERA`).
    fn stop_and_reap_iso_writer_with_diagnostics_task(
        session_id: &str,
        gate_open: bool,
        iso_role: Option<usize>,
    ) -> (EncoderBridgeShutdownReport, u64) {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            session_id,
            EncoderBridgeOutputRole::Recording,
        );
        let (diagnostics_tx, mut diagnostics_rx) =
            watch::channel::<Option<EncoderBridgeWriterEvent>>(None);
        let writer_events = diagnostics_rx.clone();
        let applied = Arc::new(AtomicU64::new(0));
        let task_applied = applied.clone();
        // An explicit gate: closed, the task never applies an event (a
        // delayed consumer however long the reaper is descheduled).
        let gate = Arc::new(tokio::sync::Semaphore::new(usize::from(gate_open)));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let diagnostics_task = runtime.spawn(async move {
            while diagnostics_rx.changed().await.is_ok() {
                let Some(event) = diagnostics_rx.borrow_and_update().clone() else {
                    continue;
                };
                let _permit = gate.acquire().await.expect("gate");
                task_applied.store(event.stats.video_toolbox_output_frames, Ordering::SeqCst);
            }
        });
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer_session = session_id.to_string();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            while !writer_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
            // The drain's totals, sent as the writer leaves.
            emit_encoder_bridge_diagnostics_from_thread(
                &diagnostics_tx,
                writer_session,
                30,
                EncoderBridgeRuntimeStats {
                    video_toolbox_output_frames: 42,
                    ..Default::default()
                },
                EncoderBridgeDiagnosticsContext::default(),
                None,
            );
        });
        let mut session = test_session_with_writer(stop, writer, lifecycle);
        session.diagnostics_task = Some(diagnostics_task);
        session.writer_events = Some(writer_events);
        session.iso_member = iso_role.map(|role| IsoBatchMember {
            store: Arc::new(SourceIsoBatchStore::default()),
            role,
        });
        // The reap blocks this thread, as it blocks its own in production.
        let report = session.stop_and_reap(Duration::from_millis(500));
        (report, applied.load(Ordering::SeqCst))
    }

    #[test]
    fn stop_and_reap_lets_the_writers_last_counts_land() {
        let (report, applied) = stop_and_reap_with_diagnostics_task("session-last-counts", true);
        assert!(report.reaped);
        assert_eq!(applied, 42);
        assert!(
            report.unapplied_final_event.is_none(),
            "the task applied it"
        );
    }

    #[test]
    fn a_blocked_diagnostics_task_leaves_the_last_counts_in_the_report() {
        let (report, applied) =
            stop_and_reap_with_diagnostics_task("session-blocked-counts", false);
        assert!(report.reaped);
        assert_eq!(applied, 0, "the gate held the task");
        let EncoderBridgeFinalWriterEvent(event) = report
            .unapplied_final_event
            .expect("the report carries the writer's final event");
        assert_eq!(event.session_id, "session-blocked-counts");
        assert_eq!(event.stats.video_toolbox_output_frames, 42);
    }

    /// #3116 review: a Screen or Camera file's writer runs under the parent
    /// session ID and the Recording role. Its final event must not be
    /// replayed onto the session's totals, which are Combined's: the Combined
    /// bridge finishes first, so the replay would overwrite them before the
    /// frame-accounting line at Stop reads them. Combined's own is replayed.
    #[test]
    fn an_iso_file_writer_never_replays_its_counts_onto_combined() {
        for role in [source_iso_batch::SCREEN, source_iso_batch::CAMERA] {
            let (report, applied) = stop_and_reap_iso_writer_with_diagnostics_task(
                "session-iso-file-counts",
                false,
                Some(role),
            );
            assert!(report.reaped);
            assert_eq!(applied, 0, "the gate held the task");
            assert!(
                report.unapplied_final_event.is_none(),
                "ISO role {role} carried its final event for the session's totals"
            );
        }
        let (report, _) = stop_and_reap_iso_writer_with_diagnostics_task(
            "session-iso-combined-counts",
            false,
            Some(source_iso_batch::COMBINED),
        );
        let EncoderBridgeFinalWriterEvent(event) = report
            .unapplied_final_event
            .expect("Combined's final event is the session's");
        assert_eq!(event.stats.video_toolbox_output_frames, 42);
    }

    #[test]
    fn encoder_bridge_lifecycle_tracks_cooperative_outer_and_fifo_exit() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-outer-fifo",
            EncoderBridgeOutputRole::Recording,
        );
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let (fifo_ready_tx, fifo_ready_rx) = std_mpsc::channel();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle.clone(),
            };
            let fifo_stop = writer_stop.clone();
            let fifo_lifecycle = writer_lifecycle.clone();
            let fifo = thread::spawn(move || {
                let _fifo = EncoderBridgeFifoWriterGuard::enter(Some(fifo_lifecycle));
                fifo_ready_tx.send(()).expect("publish FIFO readiness");
                while !fifo_stop.load(Ordering::Relaxed) {
                    thread::yield_now();
                }
            });
            while !writer_stop.load(Ordering::Relaxed) {
                thread::yield_now();
            }
            fifo.join().expect("cooperative FIFO writer joins");
        });
        fifo_ready_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("FIFO writer became live");
        let live = encoder_bridge_lifecycle_snapshot();
        assert_eq!(live.live_outer_writers, 1);
        assert_eq!(live.live_fifo_writers, 1);
        assert_eq!(live.live_resources, 1);

        let session = test_session_with_writer(stop, writer, lifecycle);
        let report = session.stop_and_reap(Duration::from_secs(1));
        assert!(report.reaped);
        assert!(!report.detached);
        assert_eq!(report.lifecycle, EncoderBridgeLifecycleSnapshot::default());
    }

    #[test]
    fn raw_fifo_close_and_join_detach_remains_visible_after_outer_exit() {
        struct BlockingSink {
            started: Option<std_mpsc::SyncSender<()>>,
            release: std_mpsc::Receiver<()>,
        }

        impl StdWrite for BlockingSink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if let Some(started) = self.started.take() {
                    started.send(()).map_err(|_| {
                        io::Error::new(io::ErrorKind::BrokenPipe, "test observer closed")
                    })?;
                }
                self.release.recv().map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "test release closed")
                })?;
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (publisher, persisted, worker) = test_lifecycle_publisher(16, None);
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test_with_publisher(
            "session-nested-fifo-detach",
            EncoderBridgeOutputRole::Recording,
            publisher.clone(),
        );
        let outer_guard = EncoderBridgeOuterWriterGuard {
            lifecycle: lifecycle.clone(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let terminal_failure = Arc::new(StdMutex::new(None));
        let (started_tx, started_rx) = std_mpsc::sync_channel(1);
        let (release_tx, release_rx) = std_mpsc::channel();
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let mut fifo_writer = RawVideoFifoWriter::start_with_sink(
            BlockingSink {
                started: Some(started_tx),
                release: release_rx,
            },
            policy,
            stop.clone(),
            terminal_failure.clone(),
            Some(lifecycle.clone()),
        );
        fifo_writer
            .enqueue_startup(QueuedRawVideoFrame::synthetic(vec![1, 2, 3, 4]))
            .expect("enqueue frame into production mailbox path");
        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("nested FIFO entered its real sink write");
        assert_eq!(
            fifo_writer.close_and_join_until(Instant::now() + Duration::from_millis(80)),
            BoundedWriterJoinOutcome::Detached,
        );
        drop(outer_guard);

        let session = EncoderBridgeRecordingSession {
            stop,
            graceful_stop_at: None,
            stop_catch_up: None,
            iso_member: None,
            terminal_failure,
            startup_ready: None,
            preparation_deadline: PREPARATION_DEADLINE,
            pipe_open_deadline: None,
            startup_trace: Arc::default(),
            bootstrap_reader: StdMutex::new(None),
            fifo_path: PathBuf::from("/nonexistent-test-fifo"),
            writer: None,
            diagnostics_task: None,
            writer_events: None,
            lifecycle: Some(lifecycle),
            #[cfg(target_os = "windows")]
            d3d11_input: None,
        };
        let report = session.stop_and_reap(Duration::ZERO);
        assert!(report.detached);
        assert!(!report.reaped);
        assert_eq!(report.lifecycle.live_outer_writers, 0);
        assert_eq!(report.lifecycle.live_fifo_writers, 1);
        assert_eq!(report.lifecycle.live_resources, 1);
        assert_eq!(report.lifecycle.detached_writers, 1);
        assert!(
            encoder_bridge_writer_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .admission_blocker("session-after-nested-detach")
                .is_some(),
            "a detached nested FIFO must block the next session"
        );

        release_tx.send(()).expect("release nested FIFO sink");
        drop(fifo_writer);
        wait_for_lifecycle_resources_to_clear();
        assert!(
            report.detached,
            "the per-bridge report retains detach history"
        );
        let records = recv_lifecycle_records(&persisted, 5);
        let transitions = records
            .iter()
            .filter_map(|record| match record {
                EncoderBridgeLifecycleWorkerRecord::Transition(transition) => Some(transition),
                EncoderBridgeLifecycleWorkerRecord::Overflow { .. } => None,
            })
            .collect::<Vec<_>>();
        assert!(transitions.iter().any(|transition| {
            transition.state == "fifo-started"
                && transition.session_id == "session-nested-fifo-detach"
                && transition.role == EncoderBridgeOutputRole::Recording
        }));
        assert!(transitions.iter().any(|transition| {
            transition.state == "detached"
                && transition.lifecycle.live_fifo_writers == 1
                && transition.lifecycle.detached_writers == 1
        }));
        assert!(transitions.iter().any(|transition| {
            transition.state == "fifo-exited/resource-released"
                && transition.lifecycle.live_resources == 0
        }));
        assert!(
            transitions
                .windows(2)
                .all(|pair| pair[0].sequence < pair[1].sequence),
            "autonomous persistence preserves registry mutation order"
        );
        drop(publisher);
        worker.join().expect("test persistence worker joins");
    }

    #[test]
    fn encoder_bridge_lifecycle_reaps_after_unsolicited_outer_exit() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-unsolicited-exit",
            EncoderBridgeOutputRole::Shared,
        );
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (exit_tx, exit_rx) = std_mpsc::channel();
        let (exited_tx, exited_rx) = std_mpsc::channel();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            exit_rx.recv().expect("simulate muxer exit");
            drop(_outer);
            exited_tx.send(()).expect("publish writer exit");
        });
        let session = test_session_with_writer(stop.clone(), writer, lifecycle);
        exit_tx
            .send(())
            .expect("release writer without stop intent");
        exited_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("writer exited before monitor reap");
        assert!(!stop.load(Ordering::Relaxed));

        let report = session.stop_and_reap(Duration::from_secs(1));
        assert!(report.reaped);
        assert!(stop.load(Ordering::Relaxed));
        assert_eq!(report.lifecycle.live_resources, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    #[allow(
        clippy::await_holding_lock,
        reason = "the std lock also serializes the sync lifecycle tests; this test owns its current-thread runtime, so the guard blocks no other task"
    )]
    async fn shutdown_batch_signals_both_bridges_and_shares_one_absolute_deadline() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (publisher, persisted, worker) = test_lifecycle_publisher(16, None);
        let mut sessions = Vec::new();
        let mut releases = Vec::new();
        let mut stops = Vec::new();
        for (suffix, role) in [
            ("recording", EncoderBridgeOutputRole::Recording),
            ("stream", EncoderBridgeOutputRole::Stream),
        ] {
            let lifecycle = EncoderBridgeWriterLifecycle::register_for_test_with_publisher(
                &format!("session-two-bridges-{suffix}"),
                role,
                publisher.clone(),
            );
            let writer_lifecycle = lifecycle.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let (ready_tx, ready_rx) = std_mpsc::channel();
            let (release_tx, release_rx) = std_mpsc::channel();
            let writer = thread::spawn(move || {
                let _outer = EncoderBridgeOuterWriterGuard {
                    lifecycle: writer_lifecycle,
                };
                ready_tx.send(()).expect("publish writer readiness");
                release_rx.recv().expect("release detached writer");
            });
            ready_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("writer became live");
            stops.push(stop.clone());
            sessions.push(test_session_with_writer(stop, writer, lifecycle));
            releases.push(release_tx);
        }
        let started_at = Instant::now();
        let batch = begin_encoder_bridge_shutdown(sessions, Duration::from_millis(120))
            .expect("two sessions start one batch");
        assert!(
            stops.iter().all(|stop| stop.load(Ordering::Relaxed)),
            "both bridge stop edges happen synchronously before reap begins"
        );
        assert!(
            matches!(
                persisted.recv_timeout(Duration::from_millis(50)),
                Err(std_mpsc::RecvTimeoutError::Timeout)
            ),
            "deadline gate withholds lifecycle I/O until reap finishes"
        );
        let report = batch.finish().await;
        assert!(report.reports.iter().all(|bridge| bridge.detached));
        assert!(
            started_at.elapsed() < Duration::from_millis(300),
            "two bridges must not receive sequential teardown budgets"
        );
        assert!(report.task_error.is_none());
        let teardown_records = recv_lifecycle_records(&persisted, 4);
        assert_eq!(
            teardown_records
                .iter()
                .filter(|record| matches!(
                    record,
                    EncoderBridgeLifecycleWorkerRecord::Transition(transition)
                        if transition.state == "stop-signalled"
                ))
                .count(),
            2
        );
        assert_eq!(encoder_bridge_lifecycle_snapshot().detached_writers, 2);
        for release in releases {
            release.send(()).expect("release detached writer");
        }
        wait_for_lifecycle_resources_to_clear();
        let late_records = recv_lifecycle_records(&persisted, 2);
        assert!(late_records.iter().all(|record| matches!(
            record,
            EncoderBridgeLifecycleWorkerRecord::Transition(transition)
                if transition.state == "outer-exited/resource-released"
        )));
        drop(publisher);
        worker.join().expect("test persistence worker joins");
    }

    #[test]
    fn encoder_bridge_lifecycle_preserves_failure_discovered_during_final_drain() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-final-drain-failure",
            EncoderBridgeOutputRole::Recording,
        );
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let writer_stop = stop.clone();
        let terminal_failure = Arc::new(StdMutex::new(None));
        let writer_failure = terminal_failure.clone();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            while !writer_stop.load(Ordering::Relaxed) {
                thread::yield_now();
            }
            record_encoder_bridge_terminal_failure(
                &writer_failure,
                "final FIFO drain failed".to_string(),
            );
        });
        let session = EncoderBridgeRecordingSession {
            stop,
            graceful_stop_at: None,
            stop_catch_up: None,
            iso_member: None,
            terminal_failure,
            startup_ready: None,
            preparation_deadline: PREPARATION_DEADLINE,
            pipe_open_deadline: None,
            startup_trace: Arc::default(),
            bootstrap_reader: StdMutex::new(None),
            fifo_path: PathBuf::from("/nonexistent-test-fifo"),
            writer: Some(writer),
            diagnostics_task: None,
            writer_events: None,
            lifecycle: Some(lifecycle),
            #[cfg(target_os = "windows")]
            d3d11_input: None,
        };

        let report = session.stop_and_reap(Duration::from_secs(1));
        assert!(report.reaped);
        assert_eq!(
            report.terminal_failure.as_deref(),
            Some("final FIFO drain failed")
        );
        assert_eq!(report.lifecycle.live_resources, 0);
    }

    #[tokio::test(flavor = "current_thread")]
    #[allow(
        clippy::await_holding_lock,
        reason = "the std lock also serializes the sync lifecycle tests; this test owns its current-thread runtime, so the guard blocks no other task"
    )]
    async fn encoder_bridge_lifecycle_start_admission_refuses_live_resource() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-admission-blocker",
            EncoderBridgeOutputRole::Shared,
        );
        let error =
            wait_for_encoder_bridge_start_admission("session-admission-next", Duration::ZERO)
                .await
                .expect_err("a previous live writer must fail closed");
        assert!(error.to_string().contains("Restart Videorc"));
        lifecycle.cancel_failed_start();
        assert_eq!(encoder_bridge_lifecycle_snapshot().live_resources, 0);
    }

    #[test]
    fn stop_and_reap_detaches_a_hung_writer_and_reports_the_leak() {
        let _serial = ENCODER_BRIDGE_LIFECYCLE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let lifecycle = EncoderBridgeWriterLifecycle::register_for_test(
            "session-hung",
            EncoderBridgeOutputRole::Shared,
        );
        let writer_lifecycle = lifecycle.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let writer = thread::spawn(move || {
            let _outer = EncoderBridgeOuterWriterGuard {
                lifecycle: writer_lifecycle,
            };
            // Deliberately ignores the stop flag until released, like the
            // leaked writers in the 2026-08-24 incident.
            let _ = release_rx.recv();
        });
        let session = test_session_with_writer(stop.clone(), writer, lifecycle);
        let report = session.stop_and_reap(Duration::from_millis(120));
        assert!(!report.reaped);
        assert!(report.detached);
        assert!(stop.load(Ordering::Relaxed), "stop flag must still be set");
        assert_eq!(report.lifecycle.live_outer_writers, 1);
        assert_eq!(report.lifecycle.live_resources, 1);
        assert_eq!(report.lifecycle.detached_writers, 1);
        let blocker = encoder_bridge_writer_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .admission_blocker("session-next");
        assert!(blocker.is_some(), "detached writer must fail admission");
        release_tx.send(()).expect("release the fake writer");
        wait_for_lifecycle_resources_to_clear();
    }

    #[test]
    fn a_refused_d3d11_tick_waits_out_a_brief_nvenc_credit_gap_but_never_a_whole_frame() {
        use crate::windows_d3d11_device::WindowsD3d11ErrorCode;

        // #1075: the refusal used to skip the tick and leave a hole.
        assert!(windows_d3d11_submission_is_backpressure(
            WindowsD3d11ErrorCode::EncoderBackpressure
        ));
        assert!(windows_d3d11_submission_is_backpressure(
            WindowsD3d11ErrorCode::CommandQueueFull
        ));
        // A broken encoder still goes to generation replacement.
        assert!(!windows_d3d11_submission_is_backpressure(
            WindowsD3d11ErrorCode::EncoderUnavailable
        ));

        // The longest measured credit gap (13 ms) is waited out at 30 and 60 fps.
        for fps in [30_u32, 60] {
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            assert!(windows_d3d11_backpressure_retry_allowed(
                Duration::from_millis(13),
                interval
            ));
            // The next tick is due: stop retrying rather than slip the schedule.
            assert!(!windows_d3d11_backpressure_retry_allowed(
                interval, interval
            ));
        }
    }

    #[test]
    fn media_foundation_writer_input_credit_cap_outlasts_an_ordinary_nvenc_stall() {
        // #1074: stalls of 67-167 ms were measured; neither 30 nor 60 fps
        // may skip a frame on one.
        for fps in [24, 30, 60, 120] {
            let cap = media_foundation_writer_input_credit_timeout(fps);
            assert!(cap >= Duration::from_millis(167), "{fps} fps cap {cap:?}");
            assert!(cap < ENCODER_BRIDGE_STALL_REANCHOR_THRESHOLD);
        }
        assert_eq!(
            media_foundation_writer_input_credit_timeout(60),
            MEDIA_FOUNDATION_WRITER_INPUT_CREDIT_FLOOR
        );
        // Low rates keep two frame intervals.
        assert_eq!(
            media_foundation_writer_input_credit_timeout(5),
            Duration::from_secs_f64(2.0 / 5.0)
        );
        // A zero target can never produce an infinite wait.
        assert_eq!(
            media_foundation_writer_input_credit_timeout(0),
            Duration::from_secs(2)
        );
    }

    #[test]
    fn only_a_cpu_fed_media_foundation_writer_builds_its_encoder_before_the_fifo_opens() {
        // #1267: the MFT is built while FFmpeg is still reaching the video
        // FIFO. The D3D11 ticket writer's encoder comes from the media thread,
        // and every other output has no in-process encoder to build.
        assert!(media_foundation_encoder_precedes_fifo_open(
            EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs,
            false
        ));
        assert!(!media_foundation_encoder_precedes_fifo_open(
            EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs,
            true
        ));
        for output in [
            EncoderBridgeVideoOutput::RawYuv420p,
            EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
        ] {
            assert!(!media_foundation_encoder_precedes_fifo_open(output, false));
        }
    }

    #[test]
    fn bridge_frame_sources_map_onto_session_accounting_kinds() {
        use crate::diagnostics::BridgeInputKind;
        assert_eq!(
            BridgeFrameSource::Fresh.accounting_kind(),
            BridgeInputKind::Fresh
        );
        assert_eq!(
            BridgeFrameSource::Repeated.accounting_kind(),
            BridgeInputKind::Repeated
        );
        assert_eq!(
            BridgeFrameSource::SyntheticFallback.accounting_kind(),
            BridgeInputKind::Synthetic
        );
    }

    #[test]
    fn windows_d3d11_primary_sequence_newer_only_for_unseen_publications() {
        assert!(!windows_d3d11_primary_sequence_is_newer(None, None));
        assert!(!windows_d3d11_primary_sequence_is_newer(None, Some(7)));
        assert!(windows_d3d11_primary_sequence_is_newer(Some(1), None));
        assert!(windows_d3d11_primary_sequence_is_newer(Some(8), Some(7)));
        assert!(!windows_d3d11_primary_sequence_is_newer(Some(7), Some(7)));
        assert!(!windows_d3d11_primary_sequence_is_newer(Some(6), Some(7)));
    }

    #[test]
    fn an_empty_d3d11_slot_waits_half_an_interval_for_its_late_frame() {
        // #1042: a frame that lands just after its deadline keeps its own
        // slot; the wait ends half an interval before the next slot is due.
        for fps in [30_u32, 60] {
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            let slot_due = Instant::now() + Duration::from_secs(1);
            let next_slot_due = slot_due + interval;
            let wait_until = windows_d3d11_empty_slot_wait_until(next_slot_due, interval);
            assert_eq!(wait_until, next_slot_due - interval / 2);
            // Half an interval either way, to the nanosecond.
            let waited = wait_until - slot_due;
            assert!(waited.abs_diff(interval / 2) <= Duration::from_nanos(1));
            assert!(wait_until > slot_due);
            assert!(wait_until < next_slot_due);
        }
    }

    #[test]
    fn diagnostics_channel_is_latest_wins_without_losing_terminal_error() {
        let (tx, rx) = watch::channel::<Option<EncoderBridgeWriterEvent>>(None);
        emit_encoder_bridge_diagnostics_from_thread(
            &tx,
            "session".to_string(),
            30,
            EncoderBridgeRuntimeStats {
                queue_depth: 1,
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext::default(),
            Some("encoder failed".to_string()),
        );
        emit_encoder_bridge_diagnostics_from_thread(
            &tx,
            "session".to_string(),
            30,
            EncoderBridgeRuntimeStats {
                queue_depth: 2,
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext::default(),
            None,
        );

        let latest = rx.borrow().clone().expect("latest diagnostics event");
        assert_eq!(latest.stats.queue_depth, 2);
        assert_eq!(latest.error.as_deref(), Some("encoder failed"));
    }

    #[test]
    fn stream_policy_coalesces_before_encode_then_fails_at_the_hard_latency_ceiling() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Stream,
            ..EncoderBridgeDiagnosticsContext::default()
        });

        assert_eq!(policy.max_frames, 8);
        assert_eq!(policy.max_age, Duration::from_millis(150));
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 3, Some(Duration::from_millis(99))),
            EncoderBridgePreEncodeAdmission::Submit
        );
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 4, Some(Duration::from_millis(35))),
            EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame
        );
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 2, Some(Duration::from_millis(100))),
            EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame
        );
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 8, Some(Duration::from_millis(35))),
            EncoderBridgePreEncodeAdmission::FailOutput
        );
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 2, Some(Duration::from_millis(150))),
            EncoderBridgePreEncodeAdmission::FailOutput
        );
    }

    // Plan 218 S2: the stream writer names the limit it tripped on.
    #[test]
    fn stream_queue_trip_names_the_limit_that_coalesced() {
        let stream = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Stream,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        assert_eq!(
            stream_queue_trip(stream, 3, Some(Duration::from_millis(99))),
            None
        );
        assert_eq!(
            stream_queue_trip(stream, 4, Some(Duration::from_millis(120))),
            Some(StreamQueueTrip::Depth),
            "depth wins when both hold, as in admission"
        );
        assert_eq!(
            stream_queue_trip(stream, 2, Some(Duration::from_millis(100))),
            Some(StreamQueueTrip::Age)
        );
        assert_eq!(StreamQueueTrip::Age.label(), "age");
        let recording = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        assert_eq!(
            stream_queue_trip(recording, 16, Some(Duration::from_millis(500))),
            None,
            "a recording never coalesces"
        );
    }

    // Plan 218 S3b: FFmpeg's interleave hold shifts the stream's limits only.
    #[test]
    fn stream_interleave_allowance_shifts_only_the_stream_policy() {
        let stream = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Stream,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        assert_eq!(stream.with_stream_interleave_allowance(30, 0), stream);
        let shifted = stream.with_stream_interleave_allowance(30, 50);
        assert_eq!(shifted.coalesce_at_frames, Some(4 + 2));
        assert_eq!(shifted.coalesce_at_age, Some(Duration::from_millis(150)));
        assert_eq!(shifted.max_frames, 8 + 2);
        assert_eq!(shifted.max_age, Duration::from_millis(200));
        assert_eq!(
            encoder_bridge_pre_encode_admission(shifted, 4, Some(Duration::from_millis(149))),
            EncoderBridgePreEncodeAdmission::Submit,
            "the structural wait no longer coalesces"
        );
        assert_eq!(
            encoder_bridge_pre_encode_admission(shifted, 6, Some(Duration::from_millis(20))),
            EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame,
            "a real backlog still does"
        );
        let split = stream.with_stream_interleave_allowance(30, 180);
        assert_eq!(split.coalesce_at_frames, Some(4 + 6));
        assert_eq!(split.max_age, Duration::from_millis(330));
        let recording = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        assert_eq!(
            recording.with_stream_interleave_allowance(30, 180),
            recording,
            "the recording policy never moves"
        );
    }

    #[test]
    fn encoded_window_kbps_needs_a_quarter_second() {
        let started = Instant::now();
        assert_eq!(encoded_window_kbps(1_000_000, 0, started), None);
        let old = started - Duration::from_secs(2);
        let kbps = encoded_window_kbps(1_500_000, 0, old).expect("a window");
        assert!(
            (kbps - 6_000.0).abs() < 60.0,
            "{kbps} kbps for 1.5 MB in 2 s"
        );
        assert_eq!(
            encoded_window_kbps(10, 20, old),
            Some(0.0),
            "a counter that moved backwards reads as nothing"
        );
    }

    // Plan 218 S2: the live delivery state judges a full 30 s window.
    #[test]
    fn stream_delivery_watch_judges_a_full_window_with_hysteresis() {
        let mut watch = StreamDeliveryWatch::default();
        let start = Instant::now();
        let mut feed = |secs: u64, dropped: u64, encoded: u64| {
            stream_delivery_watch_update(
                &mut watch,
                "session",
                start + Duration::from_secs(secs),
                "2026-11-05T18:00:00Z",
                30,
                dropped,
                encoded,
            )
        };
        let (state, transition) = feed(0, 0, 0);
        assert_eq!(transition, StreamDeliveryTransition::Unchanged);
        assert!(!state.degraded);
        // 30 % dropped from the start, but the window is not full yet.
        let (state, transition) = feed(10, 90, 210);
        assert_eq!(transition, StreamDeliveryTransition::Unchanged);
        assert!((state.drop_percent - 30.0).abs() < 0.01);
        assert!(!state.degraded, "no verdict before the window covers 28 s");
        let (state, transition) = feed(30, 270, 630);
        assert_eq!(transition, StreamDeliveryTransition::Degraded);
        assert!(state.degraded);
        assert_eq!(
            state.degraded_since.as_deref(),
            Some("2026-11-05T18:00:00Z")
        );
        assert!((state.delivered_fps - 21.0).abs() < 0.01);
        assert!((state.window_seconds - 30.0).abs() < 0.01);
        // 7 % over the next 30 s: under the entry line, over the exit line.
        let (state, transition) = feed(60, 270 + 63, 630 + 837);
        assert_eq!(transition, StreamDeliveryTransition::Unchanged);
        assert!(state.degraded, "7 % keeps a degraded stream degraded");
        // Clean: the window now holds only the clean stretch.
        let (state, transition) = feed(90, 333, 1467 + 900);
        assert_eq!(transition, StreamDeliveryTransition::Recovered);
        assert!(!state.degraded);
        assert_eq!(state.drop_percent, 0.0);
        assert!((state.delivered_fps - 30.0).abs() < 0.01);
        // A new session starts a new window.
        let (state, _) = stream_delivery_watch_update(
            &mut watch,
            "next",
            start + Duration::from_secs(120),
            "t",
            60,
            0,
            0,
        );
        assert_eq!(state.target_fps, 60);
        assert_eq!(state.window_seconds, 0.0);
    }

    // Plan 218 S3a: the bitrate steps down 20 % of the chosen rate per
    // signal, holds at half, and climbs 10 % per clean 30 s.
    #[test]
    fn stream_bitrate_controller_steps_down_holds_at_the_floor_and_recovers() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut controller = StreamBitrateController::new(6_000, 30, start);
        assert_eq!(controller.floor_kbps, 3_000);
        assert_eq!(
            controller.observe(at(1), 0, 0),
            StreamBitrateAction::Hold,
            "nothing before the check interval"
        );
        assert_eq!(controller.observe(at(2), 0, 0), StreamBitrateAction::Hold);
        // A start-up blip of two coalesced frames is not pressure.
        assert_eq!(controller.observe(at(4), 0, 2), StreamBitrateAction::Hold);
        // One leg overflow steps down 20 % of the chosen bitrate.
        assert_eq!(
            controller.observe(at(6), 1, 2),
            StreamBitrateAction::StepDown(4_800)
        );
        // Another overflow inside the hold waits.
        assert_eq!(controller.observe(at(8), 2, 2), StreamBitrateAction::Hold);
        assert_eq!(
            controller.observe(at(16), 3, 2),
            StreamBitrateAction::StepDown(3_600)
        );
        // Sustained bridge pressure is a signal too (10 % of the interval's
        // frames), but inside the hold it waits; then it steps.
        assert_eq!(
            controller.observe(at(18), 3, 2 + 30),
            StreamBitrateAction::Hold
        );
        assert_eq!(
            controller.observe(at(28), 3, 32 + 30),
            StreamBitrateAction::StepDown(3_000)
        );
        assert!(controller.at_floor());
        assert_eq!(
            controller.observe(at(40), 4, 62),
            StreamBitrateAction::AtFloor,
            "the floor holds and says so"
        );
        // The floor overflowed too, so the ceiling sits on it: 30 clean
        // seconds earn nothing to climb to.
        assert_eq!(controller.ceiling_kbps, Some(3_000));
        assert_eq!(controller.observe(at(70), 4, 62), StreamBitrateAction::Hold);
        assert_eq!(
            controller.observe(at(100), 4, 62),
            StreamBitrateAction::Hold
        );
        assert_eq!(controller.current_kbps(), 3_000);
        // Five clean minutes lift the ceiling one step; the climb may go to
        // one step under it, so the first lift still holds.
        assert_eq!(
            controller.observe(at(40 + 300), 4, 62),
            StreamBitrateAction::Hold
        );
        assert_eq!(controller.ceiling_kbps, Some(3_600));
        assert_eq!(
            controller.observe(at(40 + 600), 4, 62),
            StreamBitrateAction::StepUp(3_600)
        );
        assert_eq!(controller.ceiling_kbps, Some(4_200));
        // An overflow during recovery steps straight back down and lowers
        // the ceiling to the rate that overflowed.
        assert_eq!(
            controller.observe(at(642), 5, 62),
            StreamBitrateAction::StepDown(3_000)
        );
        assert_eq!(controller.ceiling_kbps, Some(3_600));
        assert_eq!(
            controller.observe(at(680), 5, 62),
            StreamBitrateAction::Hold
        );
        // Pressure without an overflow steps down but sets no ceiling.
        let mut pressured = StreamBitrateController::new(6_000, 30, start);
        assert_eq!(
            pressured.observe(at(2), 0, 30),
            StreamBitrateAction::StepDown(4_800)
        );
        assert_eq!(pressured.ceiling_kbps, None);
        // Back to the chosen rate, never above it.
        let mut quiet = StreamBitrateController::new(6_000, 30, start);
        quiet.current_kbps = 5_700;
        quiet.clean_since = start;
        assert_eq!(
            quiet.observe(at(30), 0, 0),
            StreamBitrateAction::StepUp(6_000)
        );
        assert_eq!(quiet.observe(at(60), 0, 0), StreamBitrateAction::Hold);
    }

    #[test]
    fn stream_bitrate_watch_reports_steps_and_the_floor_once_a_minute() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut watch = StreamBitrateWatch::default();
        let feed = |watch: &mut StreamBitrateWatch, secs, kbps, floor, overflows| {
            stream_bitrate_watch_update(
                watch,
                "s",
                at(secs),
                Some(kbps),
                Some(6_000),
                floor,
                overflows,
            )
        };
        assert_eq!(
            feed(&mut watch, 0, 6_000, false, 0),
            StreamBitrateTransition::Unchanged
        );
        assert_eq!(
            feed(&mut watch, 2, 4_800, false, 1),
            StreamBitrateTransition::Lowered {
                from_kbps: 6_000,
                to_kbps: 4_800
            }
        );
        assert_eq!(
            feed(&mut watch, 4, 3_000, true, 2),
            StreamBitrateTransition::Lowered {
                from_kbps: 4_800,
                to_kbps: 3_000
            }
        );
        assert_eq!(
            feed(&mut watch, 6, 3_000, true, 2),
            StreamBitrateTransition::Unchanged,
            "no new overflow at the floor"
        );
        assert_eq!(
            feed(&mut watch, 8, 3_000, true, 3),
            StreamBitrateTransition::StillOverflowingAtFloor { kbps: 3_000 }
        );
        assert_eq!(
            feed(&mut watch, 20, 3_000, true, 4),
            StreamBitrateTransition::Unchanged,
            "the floor warning repeats once a minute"
        );
        assert_eq!(
            feed(&mut watch, 70, 3_000, true, 5),
            StreamBitrateTransition::StillOverflowingAtFloor { kbps: 3_000 }
        );
        assert_eq!(
            feed(&mut watch, 100, 3_600, false, 5),
            StreamBitrateTransition::Unchanged,
            "a partial climb is not news"
        );
        assert_eq!(
            feed(&mut watch, 130, 6_000, false, 5),
            StreamBitrateTransition::Restored { to_kbps: 6_000 }
        );
        assert_eq!(
            stream_bitrate_watch_update(&mut watch, "s", at(131), None, None, false, 5),
            StreamBitrateTransition::Unchanged,
            "a writer without an adaptive encoder says nothing"
        );
        assert_eq!(format_stream_bitrate_mbps(4_800), "4.8 Mbps");
        assert_eq!(format_stream_bitrate_mbps(6_000), "6 Mbps");
    }

    #[test]
    fn stream_over_budget_degrades_until_the_output_is_wedged() {
        // The 2026-07-15 shape (one over-age sample) and both 2026-10-01
        // shapes (a FIFO that accepted nothing for 2 s; an encoder holding one
        // frame for 2090 ms) degrade instead of killing the stream.
        for last_progress_age in [
            Duration::ZERO,
            Duration::from_millis(166),
            Duration::from_millis(2_090),
            STREAM_OUTPUT_WEDGED_TIMEOUT - Duration::from_millis(1),
        ] {
            assert_eq!(
                encoder_bridge_over_budget_escalation(last_progress_age),
                EncoderBridgeOverBudgetEscalation::Degrade,
                "{last_progress_age:?} without progress is a stall, not a wedge"
            );
        }
        // No encoder completion and no FIFO write for the whole window.
        assert_eq!(
            encoder_bridge_over_budget_escalation(STREAM_OUTPUT_WEDGED_TIMEOUT),
            EncoderBridgeOverBudgetEscalation::Fail
        );
    }

    #[test]
    fn stream_stall_watch_reports_a_stall_once_and_its_end_once() {
        let mut watch = StreamOutputStallWatch::default();
        // Healthy: frames flow, or nothing is waiting.
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 1, Some(20)),
            StreamOutputStallTransition::Unchanged
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 0, Some(9_000)),
            StreamOutputStallTransition::Unchanged,
            "an idle output with nothing queued is not a stall"
        );
        // The 2026-10-01 shape: frames queued, nothing moving.
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 8, Some(2_100)),
            StreamOutputStallTransition::Stalled { stalled_ms: 2_100 }
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 8, Some(4_100)),
            StreamOutputStallTransition::Unchanged
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 2, Some(40)),
            StreamOutputStallTransition::Resumed { stalled_ms: 4_100 }
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 2, Some(40)),
            StreamOutputStallTransition::Unchanged
        );
        // A new session never inherits the previous one's stall.
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s1", 8, Some(3_000)),
            StreamOutputStallTransition::Stalled { stalled_ms: 3_000 }
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s2", 1, Some(10)),
            StreamOutputStallTransition::Unchanged
        );
        // A writer that exits mid-stall did not recover.
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s2", 8, Some(5_000)),
            StreamOutputStallTransition::Stalled { stalled_ms: 5_000 }
        );
        assert_eq!(
            stream_output_stall_watch_update(&mut watch, "s2", 0, None),
            StreamOutputStallTransition::Unchanged
        );
    }

    #[test]
    fn stream_stall_notice_ignores_ordinary_jitter() {
        assert!(!stream_output_stall_is_notable(Duration::from_millis(166)));
        assert!(stream_output_stall_is_notable(
            STREAM_OUTPUT_STALL_NOTICE_THRESHOLD
        ));
    }

    #[test]
    fn recording_pressure_pauses_while_progressing_and_fails_only_after_no_progress() {
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role,
                ..EncoderBridgeDiagnosticsContext::default()
            });
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    6,
                    Some(Duration::from_millis(528)),
                    Duration::from_millis(20),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                ),
                EncoderBridgePreEncodeAdmission::Submit,
                "recording age is diagnostic while bounded depth remains"
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    16,
                    Some(Duration::from_millis(528)),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT - Duration::from_millis(1),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                ),
                EncoderBridgePreEncodeAdmission::PauseRecordingFrame
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    16,
                    Some(Duration::from_millis(528)),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                ),
                EncoderBridgePreEncodeAdmission::FailOutput
            );
        }
    }

    #[test]
    fn partial_raw_fifo_bytes_refresh_full_recording_queue_liveness() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let no_progress_timeout = Duration::from_millis(20);
        let stop = Arc::new(AtomicBool::new(false));
        let (blocked_tx, blocked_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let mut writer = RawVideoFifoWriter::start_with_sink(
            ProgressThenPauseSink {
                writes: 0,
                blocked: blocked_tx,
                release: release_rx,
            },
            policy,
            stop,
            Arc::new(StdMutex::new(None)),
            None,
        );
        writer
            .enqueue_startup(QueuedRawVideoFrame::synthetic(vec![7; 3]))
            .expect("queue progressing raw frame");

        let blocked = blocked_rx.recv_timeout(Duration::from_secs(2));
        if blocked.is_err() {
            let _ = release_tx.send(());
            writer.close_and_join();
        }
        blocked.expect("second write reached its explicit blocking boundary");
        assert!(
            writer.write_progress_epoch() > 0,
            "the first positive byte write must publish progress before frame completion"
        );
        assert!(
            writer.try_recv_result().is_none(),
            "the frame must still be in flight while byte progress is observed"
        );

        let mut observed_epoch = 0;
        let mut last_output_progress_at = Instant::now() - no_progress_timeout;
        let refresh_started_at = Instant::now();
        refresh_raw_fifo_write_progress(
            Some(&writer),
            &mut observed_epoch,
            &mut last_output_progress_at,
        );
        assert!(last_output_progress_at >= refresh_started_at);
        assert_eq!(observed_epoch, writer.write_progress_epoch());
        assert_eq!(
            encoder_bridge_progress_aware_pre_encode_admission(
                policy,
                policy.max_frames as u64,
                Some(Duration::from_millis(528)),
                Duration::ZERO,
                no_progress_timeout,
            ),
            EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
            "partial FIFO bytes must keep a full recording queue alive"
        );

        // Advance the admission clock while the sink is explicitly blocked.
        // A scheduler pause cannot create another byte-progress event here.
        let stopped_progress_at = Instant::now() - no_progress_timeout;
        last_output_progress_at = stopped_progress_at;
        refresh_raw_fifo_write_progress(
            Some(&writer),
            &mut observed_epoch,
            &mut last_output_progress_at,
        );
        assert_eq!(
            encoder_bridge_progress_aware_pre_encode_admission(
                policy,
                policy.max_frames as u64,
                Some(Duration::from_millis(528)),
                last_output_progress_at.elapsed(),
                no_progress_timeout,
            ),
            EncoderBridgePreEncodeAdmission::FailOutput,
            "a full queue must fail after actual byte progress stops"
        );

        assert_eq!(last_output_progress_at, stopped_progress_at);
        release_tx.send(()).expect("release owned writer");
        writer.close_and_join();
    }

    #[test]
    fn simulated_windows_raw_recording_full_queue_honors_the_fifo_writer_stall_contract() {
        let windows_raw_fifo_stall_tolerance = Duration::from_secs(10);
        let no_progress_timeout = encoder_bridge_recording_no_progress_timeout(
            EncoderBridgeVideoOutput::RawYuv420p,
            windows_raw_fifo_stall_tolerance,
        );
        assert_eq!(no_progress_timeout, windows_raw_fifo_stall_tolerance);
        assert_eq!(
            encoder_bridge_recording_no_progress_timeout(
                EncoderBridgeVideoOutput::RawYuv420p,
                RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            ),
            RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            "macOS raw fallback keeps its existing two-second contract",
        );
        assert_eq!(
            encoder_bridge_recording_no_progress_timeout(
                EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs,
                windows_raw_fifo_stall_tolerance,
            ),
            RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            "Media Foundation keeps the existing two-second bridge contract",
        );
        for video_output in [
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
            EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
        ] {
            assert_eq!(
                encoder_bridge_recording_no_progress_timeout(
                    video_output,
                    windows_raw_fifo_stall_tolerance,
                ),
                OUTPUT_WEDGED_TIMEOUT,
                "a VideoToolbox recording waits out a starved FFmpeg (plan 087)",
            );
        }
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role,
                ..EncoderBridgeDiagnosticsContext::default()
            });
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    Some(Duration::from_millis(528)),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT + Duration::from_millis(1),
                    no_progress_timeout,
                ),
                EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
                "a full Windows raw {role:?} queue must not fail while its in-flight frame remains inside the writer's ten-second no-progress contract",
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    Some(windows_raw_fifo_stall_tolerance),
                    windows_raw_fifo_stall_tolerance,
                    no_progress_timeout,
                ),
                EncoderBridgePreEncodeAdmission::FailOutput,
                "a full Windows raw {role:?} queue still fails at the bounded writer deadline",
            );
            let error = encoder_bridge_output_pressure_error(
                policy,
                policy.max_frames as u64,
                Some(windows_raw_fifo_stall_tolerance),
                windows_raw_fifo_stall_tolerance + Duration::from_millis(1),
                no_progress_timeout,
            )
            .to_string();
            assert!(error.contains("no progress for 10001ms (limit 10000ms"));
            assert!(
                !error.contains("limit 2000ms"),
                "the terminal message must report the active raw FIFO timeout: {error}",
            );
        }
    }

    #[test]
    fn raw_recording_full_queue_uses_the_active_platform_fifo_stall_window() {
        let no_progress_timeout = encoder_bridge_recording_no_progress_timeout(
            EncoderBridgeVideoOutput::RawYuv420p,
            RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE,
        );
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role,
                ..EncoderBridgeDiagnosticsContext::default()
            });
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    Some(Duration::from_millis(528)),
                    no_progress_timeout - Duration::from_millis(1),
                    no_progress_timeout,
                ),
                EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    Some(no_progress_timeout),
                    no_progress_timeout,
                    no_progress_timeout,
                ),
                EncoderBridgePreEncodeAdmission::FailOutput,
            );
        }
    }

    #[test]
    fn recording_policy_preserves_every_frame_and_fails_before_hidden_latency() {
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role,
                ..EncoderBridgeDiagnosticsContext::default()
            });
            assert_eq!(policy.coalesce_at_frames, None);
            assert_eq!(policy.coalesce_at_age, None);
            assert_eq!(policy.max_frames, 16);
            assert_eq!(policy.max_age, Duration::from_millis(250));
            assert_eq!(
                encoder_bridge_pre_encode_admission(policy, 15, Some(Duration::from_millis(249))),
                EncoderBridgePreEncodeAdmission::Submit
            );
            assert_eq!(
                encoder_bridge_pre_encode_admission(policy, 16, Some(Duration::from_millis(99))),
                EncoderBridgePreEncodeAdmission::FailOutput
            );
            assert_eq!(
                encoder_bridge_pre_encode_admission(policy, 4, Some(Duration::from_millis(250))),
                EncoderBridgePreEncodeAdmission::FailOutput
            );
        }
    }

    #[test]
    fn progressing_recording_pressure_at_the_incident_ceiling_does_not_stop_output() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            recording_output: Some(EncoderBridgeOutputProfile {
                width: 3840,
                height: 2160,
                fps: 30,
                bitrate_kbps: 8_000,
            }),
            ..EncoderBridgeDiagnosticsContext::default()
        });

        assert_eq!(
            encoder_bridge_progress_aware_pre_encode_admission(
                policy,
                16,
                Some(Duration::from_millis(528)),
                Duration::from_millis(12),
                RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            ),
            EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
            "the reproduced 4K30 depth 16/16, oldest 528ms sample was still making downstream progress and must pause before encode instead of stopping the recording",
        );
    }

    #[test]
    fn hard_pressure_error_names_the_role_budget_and_integrity_choice() {
        let recording_policy =
            encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role: EncoderBridgeOutputRole::Recording,
                ..EncoderBridgeDiagnosticsContext::default()
            });
        let recording_error = encoder_bridge_output_pressure_error(
            recording_policy,
            16,
            Some(Duration::from_millis(251)),
            RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
        )
        .to_string();
        assert!(recording_error.contains("recording encoder output"));
        assert!(recording_error.contains("depth 16/16"));
        assert!(recording_error.contains("oldest 251/250ms"));
        assert!(recording_error.contains("no progress for 2000ms"));
        assert!(recording_error.contains("all queued encoded access units were preserved"));

        let stream_policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Stream,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let stream_error = encoder_bridge_output_pressure_error(
            stream_policy,
            8,
            Some(Duration::from_millis(151)),
            Duration::from_millis(20),
            RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
        )
        .to_string();
        assert!(stream_error.contains("stream encoder output"));
        assert!(stream_error.contains("encoded H.264 access units were preserved"));
    }

    #[test]
    fn stream_only_shared_diagnostics_use_stream_overload_policy() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Shared,
            recording_output: None,
            stream_output: Some(EncoderBridgeOutputProfile {
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate_kbps: 6_000,
            }),
            ..EncoderBridgeDiagnosticsContext::default()
        });

        assert_eq!(policy.role, EncoderBridgeOutputRole::Stream);
        assert_eq!(
            encoder_bridge_pre_encode_admission(policy, 4, None),
            EncoderBridgePreEncodeAdmission::CoalesceLatestStreamFrame
        );
    }

    #[test]
    fn source_iso_encoded_queue_covers_only_the_configured_audio_lookahead() {
        for fps in [30, 60] {
            let base = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role: EncoderBridgeOutputRole::Recording,
                ..Default::default()
            });
            assert_eq!(base.with_iso_audio_advance(fps, 0), base);
            let policy = base.with_iso_audio_advance(fps, 1000);
            assert_eq!(policy.max_frames, 16 + fps as usize);
            assert_eq!(policy.max_age, base.max_age);
            let shared = EncoderBridgeOutputQueuePolicy {
                role: EncoderBridgeOutputRole::Shared,
                ..base
            };
            assert_eq!(
                shared.with_iso_audio_advance(fps, 1000).max_frames,
                policy.max_frames
            );
            assert_eq!(shared.coalesce_at_frames, None);
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64 - 1,
                    None,
                    Duration::ZERO,
                    Duration::from_secs(2)
                ),
                EncoderBridgePreEncodeAdmission::Submit
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    None,
                    Duration::ZERO,
                    Duration::from_secs(2)
                ),
                EncoderBridgePreEncodeAdmission::PauseRecordingFrame
            );
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    policy.max_frames as u64,
                    None,
                    Duration::from_secs(2),
                    Duration::from_secs(2)
                ),
                EncoderBridgePreEncodeAdmission::FailOutput
            );
            {
                let role = EncoderBridgeOutputRole::Stream;
                let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                    role,
                    ..Default::default()
                });
                assert_eq!(policy.with_iso_audio_advance(fps, 1000), policy);
            }
        }
    }

    #[test]
    fn record_only_shared_diagnostics_use_recording_role_and_label() {
        let context = EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Shared,
            recording_output: Some(EncoderBridgeOutputProfile {
                width: 3840,
                height: 2160,
                fps: 30,
                bitrate_kbps: 8_000,
            }),
            stream_output: None,
            ..EncoderBridgeDiagnosticsContext::default()
        };

        let policy = encoder_bridge_output_queue_policy(context);
        assert_eq!(policy.role, EncoderBridgeOutputRole::Recording);
        assert_eq!(encoder_bridge_output_role_label(policy.role), "recording");
    }

    #[test]
    fn split_output_process_diagnostics_preserve_both_roles_and_use_conservative_aggregate() {
        let mut base = idle_diagnostics();
        base.encoder_bridge_recording_raw_video_copied_frames = 120;
        base.encoder_bridge_recording_dropped_frames = 3;
        base.encoder_bridge_recording_encoder_speed = Some(0.82);

        let merged = merge_encoder_bridge_role_process_diagnostics(
            &base,
            EncoderBridgeRuntimeStats {
                raw_video_copied_frames: 90,
                dropped_frames: 1,
                encoder_speed: Some(1.03),
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext {
                role: EncoderBridgeOutputRole::Stream,
                recording_output: Some(EncoderBridgeOutputProfile {
                    width: 3840,
                    height: 2160,
                    fps: 30,
                    bitrate_kbps: 30_000,
                }),
                stream_output: Some(EncoderBridgeOutputProfile {
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 6_000,
                }),
                separate_output_encoders_active: true,
                ..EncoderBridgeDiagnosticsContext::default()
            },
        );

        assert_eq!(merged.recording_raw_video_copied_frames, 120);
        assert_eq!(merged.stream_raw_video_copied_frames, 90);
        assert_eq!(merged.raw_video_copied_frames, 210);
        assert_eq!(merged.recording_dropped_frames, 3);
        assert_eq!(merged.stream_dropped_frames, 1);
        assert_eq!(merged.dropped_frames, 4);
        assert_eq!(merged.recording_encoder_speed, Some(0.82));
        assert_eq!(merged.stream_encoder_speed, Some(1.03));
        assert_eq!(merged.encoder_speed, Some(0.82));
    }

    #[test]
    fn split_output_diagnostics_are_order_independent_and_reset_between_sessions() {
        let recording_context = EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            recording_output: Some(EncoderBridgeOutputProfile {
                width: 3840,
                height: 2160,
                fps: 30,
                bitrate_kbps: 30_000,
            }),
            stream_output: Some(EncoderBridgeOutputProfile {
                width: 1920,
                height: 1080,
                fps: 60,
                bitrate_kbps: 6_000,
            }),
            separate_output_encoders_active: true,
            ..EncoderBridgeDiagnosticsContext::default()
        };
        let stream_context = EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Stream,
            ..recording_context
        };
        let recording_runtime = EncoderBridgeRuntimeStats {
            input_fps: Some(29.7),
            repeated_fed_frames: 737,
            repeated_frame_bursts: 11,
            max_repeated_frame_run: 303,
            synthetic_fallback_frames: 2,
            source_to_encode_age_ms: Some(211),
            source_to_encode_age_p95_ms: Some(48.0),
            repeated_frame_age_p95_ms: Some(132.0),
            repeated_frame_age_max_ms: Some(211),
            metal_target_frames: 1_001,
            metal_target_copied_frames: 3,
            metal_target_handle_frames: 1_001,
            zero_copy_frames: 998,
            video_toolbox_probe_frames: 7,
            video_toolbox_probe_bytes: 8_192,
            video_toolbox_probe_errors: 1,
            video_toolbox_output_encode_ms: Some(44),
            compositor_wait_p95_ms: Some(4.5),
            video_toolbox_submit_p95_ms: Some(2.5),
            raw_video_fifo_write_p95_ms: Some(11.0),
            video_toolbox_fifo_write_p95_ms: Some(3.0),
            video_toolbox_fifo_enqueue_p95_ms: Some(7.0),
            video_toolbox_fifo_enqueue_max_ms: Some(14.0),
            writer_loop_p95_ms: Some(12.0),
            writer_sleep_p95_ms: Some(8.0),
            writer_active_p95_ms: Some(4.0),
            deadline_lag_p95_ms: Some(4.0),
            deadline_lag_max_ms: Some(9.0),
            late_deadline_ticks: 7,
            schedule_skipped_ms: 33,
            ..Default::default()
        };
        let stream_runtime = EncoderBridgeRuntimeStats {
            input_fps: Some(8.88),
            repeated_fed_frames: 0,
            repeated_frame_bursts: 0,
            max_repeated_frame_run: 0,
            synthetic_fallback_frames: 91,
            source_to_encode_age_ms: Some(900),
            source_to_encode_age_p95_ms: Some(800.0),
            repeated_frame_age_p95_ms: Some(700.0),
            repeated_frame_age_max_ms: Some(900),
            metal_target_frames: 88,
            metal_target_copied_frames: 77,
            metal_target_handle_frames: 66,
            zero_copy_frames: 55,
            video_toolbox_probe_frames: 44,
            video_toolbox_probe_bytes: 33,
            video_toolbox_probe_errors: 22,
            video_toolbox_output_encode_ms: Some(999),
            compositor_wait_p95_ms: Some(662.0),
            video_toolbox_submit_p95_ms: Some(661.0),
            raw_video_fifo_write_p95_ms: Some(660.0),
            video_toolbox_fifo_write_p95_ms: Some(659.0),
            video_toolbox_fifo_enqueue_p95_ms: Some(658.0),
            video_toolbox_fifo_enqueue_max_ms: Some(657.0),
            writer_loop_p95_ms: Some(656.0),
            writer_sleep_p95_ms: Some(655.0),
            writer_active_p95_ms: Some(654.0),
            deadline_lag_p95_ms: Some(653.0),
            deadline_lag_max_ms: Some(652.0),
            late_deadline_ticks: 651,
            schedule_skipped_ms: 650,
            ..Default::default()
        };
        let expected_artifact =
            EncoderBridgeRecordingArtifactDiagnostics::from_runtime(recording_runtime);
        let recording_role = runtime_role_diagnostics(recording_runtime);
        let stream_role = runtime_role_diagnostics(stream_runtime);
        let expected_role_diagnostics = EncoderBridgeMergedRoleDiagnostics {
            recording: recording_role,
            stream: stream_role,
            aggregate: aggregate_role_diagnostics(recording_role, stream_role),
        };
        let recording_error = Some("recording encoder failed".to_string());
        let stream_error = Some("stream encoder failed".to_string());

        let mut stream_then_recording_stats = idle_diagnostics();
        let stream_first_artifact = merge_encoder_bridge_recording_artifact_diagnostics(
            &stream_then_recording_stats,
            stream_runtime,
            stream_context,
        );
        assert_eq!(
            stream_first_artifact,
            EncoderBridgeRecordingArtifactDiagnostics::from_stats(&stream_then_recording_stats),
            "a stream report cannot claim recording-owned artifact diagnostics"
        );
        let stream_first_role_diagnostics = merge_encoder_bridge_role_diagnostics(
            &stream_then_recording_stats,
            stream_runtime,
            stream_context,
        );
        let stream_first_error = merge_encoder_bridge_recording_error(
            &stream_then_recording_stats,
            stream_error.clone(),
            stream_context,
        );
        assert_eq!(stream_first_error, None);
        store_recording_artifact_diagnostics(
            &mut stream_then_recording_stats,
            stream_first_artifact,
        );
        store_role_diagnostics(
            &mut stream_then_recording_stats,
            stream_first_role_diagnostics,
        );
        stream_then_recording_stats.encoder_bridge_error = stream_first_error;
        let retained_stream_high_water = merge_encoder_bridge_role_diagnostics(
            &stream_then_recording_stats,
            EncoderBridgeRuntimeStats {
                metal_target_frames: 1,
                compositor_wait_p95_ms: Some(1.0),
                late_deadline_ticks: 1,
                ..Default::default()
            },
            stream_context,
        );
        assert_eq!(retained_stream_high_water.stream, stream_role);

        let stream_then_recording_artifact = merge_encoder_bridge_recording_artifact_diagnostics(
            &stream_then_recording_stats,
            recording_runtime,
            recording_context,
        );
        let stream_then_recording_role_diagnostics = merge_encoder_bridge_role_diagnostics(
            &stream_then_recording_stats,
            recording_runtime,
            recording_context,
        );
        let stream_then_recording_error = merge_encoder_bridge_recording_error(
            &stream_then_recording_stats,
            recording_error.clone(),
            recording_context,
        );

        let mut recording_then_stream_stats = idle_diagnostics();
        let recording_first_artifact = merge_encoder_bridge_recording_artifact_diagnostics(
            &recording_then_stream_stats,
            recording_runtime,
            recording_context,
        );
        let recording_first_role_diagnostics = merge_encoder_bridge_role_diagnostics(
            &recording_then_stream_stats,
            recording_runtime,
            recording_context,
        );
        let recording_first_error = merge_encoder_bridge_recording_error(
            &recording_then_stream_stats,
            recording_error,
            recording_context,
        );
        store_recording_artifact_diagnostics(
            &mut recording_then_stream_stats,
            recording_first_artifact,
        );
        store_role_diagnostics(
            &mut recording_then_stream_stats,
            recording_first_role_diagnostics,
        );
        recording_then_stream_stats.encoder_bridge_error = recording_first_error;
        assert_eq!(
            merge_encoder_bridge_recording_error(
                &recording_then_stream_stats,
                None,
                recording_context,
            ),
            recording_then_stream_stats.encoder_bridge_error,
            "a later healthy sample cannot erase a recorded recording-leg error"
        );
        let recording_then_stream_artifact = merge_encoder_bridge_recording_artifact_diagnostics(
            &recording_then_stream_stats,
            stream_runtime,
            stream_context,
        );
        let recording_then_stream_role_diagnostics = merge_encoder_bridge_role_diagnostics(
            &recording_then_stream_stats,
            stream_runtime,
            stream_context,
        );
        let recording_then_stream_error = merge_encoder_bridge_recording_error(
            &recording_then_stream_stats,
            stream_error,
            stream_context,
        );

        assert_eq!(stream_then_recording_artifact, expected_artifact);
        assert_eq!(recording_then_stream_artifact, expected_artifact);
        assert_eq!(
            stream_then_recording_artifact,
            recording_then_stream_artifact
        );
        assert_eq!(
            stream_then_recording_role_diagnostics,
            expected_role_diagnostics
        );
        assert_eq!(
            recording_then_stream_role_diagnostics,
            expected_role_diagnostics
        );
        assert_eq!(
            stream_then_recording_error.as_deref(),
            Some("recording encoder failed")
        );
        assert_eq!(recording_then_stream_error, stream_then_recording_error);
        assert_eq!(
            expected_role_diagnostics.aggregate.metal_target_frames,
            1_089
        );
        assert_eq!(
            expected_role_diagnostics
                .aggregate
                .video_toolbox_probe_errors,
            23
        );
        assert_eq!(
            expected_role_diagnostics
                .aggregate
                .video_toolbox_output_encode_ms,
            Some(999)
        );
        assert_eq!(
            expected_role_diagnostics.aggregate.compositor_wait_p95_ms,
            Some(662.0)
        );
        assert_eq!(expected_role_diagnostics.aggregate.late_deadline_ticks, 658);
        assert_eq!(expected_role_diagnostics.aggregate.schedule_skipped_ms, 683);
        assert_eq!(
            encoder_bridge_recording_diagnostics_target_fps(60, recording_context),
            30
        );
        assert_eq!(
            encoder_bridge_recording_diagnostics_target_fps(60, stream_context),
            30,
            "stream-first diagnostics must classify recording cadence against the recording profile"
        );
        assert_eq!(
            merge_encoder_bridge_recording_artifact_diagnostics(
                &idle_diagnostics(),
                stream_runtime,
                EncoderBridgeDiagnosticsContext::default(),
            ),
            EncoderBridgeRecordingArtifactDiagnostics::from_runtime(stream_runtime),
            "a non-split bridge remains the owner of generic diagnostics"
        );
        assert_eq!(
            merge_encoder_bridge_role_diagnostics(
                &idle_diagnostics(),
                stream_runtime,
                EncoderBridgeDiagnosticsContext::default(),
            )
            .aggregate,
            stream_role
        );
        assert_eq!(
            merge_encoder_bridge_recording_error(
                &idle_diagnostics(),
                Some("shared encoder failed".to_string()),
                EncoderBridgeDiagnosticsContext::default(),
            )
            .as_deref(),
            Some("shared encoder failed")
        );
        assert_eq!(
            encoder_bridge_recording_diagnostics_target_fps(
                60,
                EncoderBridgeDiagnosticsContext::default(),
            ),
            60
        );

        store_recording_artifact_diagnostics(
            &mut recording_then_stream_stats,
            recording_then_stream_artifact,
        );
        store_role_diagnostics(
            &mut recording_then_stream_stats,
            recording_then_stream_role_diagnostics,
        );
        recording_then_stream_stats.encoder_bridge_error = recording_then_stream_error;
        let next_session = starting_diagnostics("next-session", 30, "encoder-bridge");
        assert_eq!(
            next_session.encoder_bridge_recording_role_diagnostics,
            EncoderBridgeRoleDiagnosticStats::default()
        );
        assert_eq!(
            next_session.encoder_bridge_stream_role_diagnostics,
            EncoderBridgeRoleDiagnosticStats::default()
        );
        assert_eq!(next_session.encoder_bridge_repeated_frames, 0);
        assert_eq!(next_session.encoder_bridge_error, None);
        assert_eq!(
            merge_encoder_bridge_recording_artifact_diagnostics(
                &next_session,
                stream_runtime,
                stream_context,
            ),
            EncoderBridgeRecordingArtifactDiagnostics::default()
        );
        let next_session_stream =
            merge_encoder_bridge_role_diagnostics(&next_session, stream_runtime, stream_context);
        assert_eq!(next_session_stream.recording, Default::default());
        assert_eq!(next_session_stream.stream, stream_role);
        assert_eq!(next_session_stream.aggregate, stream_role);
        assert_eq!(
            merge_encoder_bridge_recording_error(
                &next_session,
                Some("new stream error".to_string()),
                stream_context,
            ),
            None
        );
    }

    #[test]
    fn split_output_pressure_diagnostics_preserve_recording_incident_when_stream_reports_last() {
        let recording_context = EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            recording_output: Some(EncoderBridgeOutputProfile {
                width: 3840,
                height: 2160,
                fps: 30,
                bitrate_kbps: 30_000,
            }),
            stream_output: Some(EncoderBridgeOutputProfile {
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate_kbps: 6_000,
            }),
            separate_output_encoders_active: true,
            ..EncoderBridgeDiagnosticsContext::default()
        };
        let recording = merge_encoder_bridge_role_output_pressure(
            &idle_diagnostics(),
            EncoderBridgeRuntimeStats {
                output_queue_high_water_frames: 16,
                output_queue_oldest_frame_age_high_water_ms: Some(528),
                output_last_progress_age_ms: Some(42),
                output_pressure_recovery_events: 1,
                output_pre_encode_skipped_frames: 3,
                video_toolbox_pending_encode_frames: 10,
                video_toolbox_pending_fifo_frames: 6,
                encoded_access_unit_dropped_frames: 0,
                ..Default::default()
            },
            recording_context,
        );
        let mut base = idle_diagnostics();
        base.encoder_bridge_recording_output_pressure = recording.recording;
        base.encoder_bridge_stream_output_pressure = recording.stream;

        let stream = merge_encoder_bridge_role_output_pressure(
            &base,
            EncoderBridgeRuntimeStats {
                output_queue_high_water_frames: 2,
                output_queue_oldest_frame_age_high_water_ms: Some(35),
                output_last_progress_age_ms: Some(7),
                output_pressure_recovery_events: 2,
                output_pre_encode_skipped_frames: 0,
                video_toolbox_pending_encode_frames: 1,
                video_toolbox_pending_fifo_frames: 1,
                encoded_access_unit_dropped_frames: 0,
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext {
                role: EncoderBridgeOutputRole::Stream,
                ..recording_context
            },
        );

        assert_eq!(stream.recording, recording.recording);
        assert_eq!(stream.stream.output_queue_high_water_frames, 2);
        assert_eq!(stream.aggregate.output_queue_high_water_frames, 16);
        assert_eq!(
            stream.aggregate.output_queue_oldest_frame_age_high_water_ms,
            Some(528)
        );
        assert_eq!(stream.aggregate.output_last_progress_age_ms, Some(42));
        assert_eq!(stream.aggregate.output_pressure_recovery_events, 3);
        assert_eq!(stream.aggregate.output_pre_encode_skipped_frames, 3);
        assert_eq!(stream.aggregate.video_toolbox_pending_encode_frames, 11);
        assert_eq!(stream.aggregate.video_toolbox_pending_fifo_frames, 7);
        assert_eq!(stream.aggregate.encoded_access_unit_dropped_frames, 0);
    }

    #[test]
    fn stopped_split_output_clears_current_depth_but_retains_incident_evidence() {
        let inactive = mark_encoder_bridge_output_inactive(EncoderBridgeRuntimeStats {
            queue_depth: 16,
            output_queue_high_water_frames: 16,
            output_queue_oldest_frame_age_ms: Some(528),
            output_queue_oldest_frame_age_high_water_ms: Some(528),
            output_last_progress_age_ms: Some(2_000),
            output_queue_capacity_pressure_events: 9,
            output_pressure_recovery_events: 1,
            output_pre_encode_skipped_frames: 4,
            video_toolbox_pending_encode_frames: 10,
            video_toolbox_pending_fifo_frames: 6,
            encoded_access_unit_dropped_frames: 0,
            ..Default::default()
        });

        assert_eq!(inactive.queue_depth, 0);
        assert_eq!(inactive.output_queue_oldest_frame_age_ms, None);
        assert_eq!(inactive.output_last_progress_age_ms, None);
        assert_eq!(inactive.video_toolbox_pending_encode_frames, 0);
        assert_eq!(inactive.video_toolbox_pending_fifo_frames, 0);
        assert_eq!(inactive.output_queue_high_water_frames, 16);
        assert_eq!(
            inactive.output_queue_oldest_frame_age_high_water_ms,
            Some(528)
        );
        assert_eq!(inactive.output_queue_capacity_pressure_events, 9);
        assert_eq!(inactive.output_pressure_recovery_events, 1);
        assert_eq!(inactive.output_pre_encode_skipped_frames, 4);
        assert_eq!(inactive.encoded_access_unit_dropped_frames, 0);
    }

    #[test]
    fn shared_output_attributes_runtime_to_each_active_role_without_double_counting() {
        let merged = merge_encoder_bridge_role_process_diagnostics(
            &idle_diagnostics(),
            EncoderBridgeRuntimeStats {
                raw_video_copied_frames: 60,
                dropped_frames: 2,
                encoder_speed: Some(0.91),
                ..Default::default()
            },
            EncoderBridgeDiagnosticsContext {
                role: EncoderBridgeOutputRole::Shared,
                recording_output: Some(EncoderBridgeOutputProfile {
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 8_000,
                }),
                stream_output: Some(EncoderBridgeOutputProfile {
                    width: 1920,
                    height: 1080,
                    fps: 30,
                    bitrate_kbps: 8_000,
                }),
                ..EncoderBridgeDiagnosticsContext::default()
            },
        );

        assert_eq!(merged.recording_raw_video_copied_frames, 60);
        assert_eq!(merged.stream_raw_video_copied_frames, 60);
        assert_eq!(merged.raw_video_copied_frames, 60);
        assert_eq!(merged.recording_dropped_frames, 2);
        assert_eq!(merged.stream_dropped_frames, 2);
        assert_eq!(merged.dropped_frames, 2);
        assert_eq!(merged.recording_encoder_speed, Some(0.91));
        assert_eq!(merged.stream_encoder_speed, Some(0.91));
        assert_eq!(merged.encoder_speed, Some(0.91));
    }

    #[test]
    fn bounded_fifo_offer_reports_pressure_without_blocking_the_realtime_bridge() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        frame_tx.send(1_u64).expect("fill bounded queue");
        let offered = offer_preserving_output_frame(&frame_tx, 2_u64)
            .expect("bounded FIFO remains connected");
        let PreservingOutputFrameOffer::CapacityPressure(preserved) = offered else {
            panic!("full FIFO must report capacity pressure")
        };
        assert_eq!(preserved, 2);
        assert_eq!(frame_rx.recv().expect("drain oldest frame"), 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn full_videotoolbox_fifo_retries_completed_access_unit_without_dropping_it() {
        let frame = |value| VideoToolboxH264AnnexBFrame {
            timing: VideoToolboxFrameTiming::new(value, 30, 1, 30),
            bytes: vec![value as u8; 4],
            nal_types: vec![5],
            is_idr: true,
        };
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        frame_tx
            .send(QueuedVideoToolboxFrame { frame: frame(1) })
            .expect("fill bounded FIFO");
        let (_result_tx, result_rx) = std_mpsc::channel();
        let mut fifo_writer = VideoToolboxFifoWriter {
            frame_tx: Some(frame_tx),
            result_rx,
            join: None,
            lifecycle: None,
        };
        let mut video_toolbox =
            EncoderBridgeVideoToolboxProbe::new(false, 3_840, 2_160, 30, Some(8_000), false);
        video_toolbox
            .output_tx
            .send(VideoToolboxH264AsyncAnnexBFrame {
                frame_index: 2,
                result: Ok(frame(2)),
            })
            .expect("queue completed callback AU");

        let submitted_at = Instant::now();
        let mut pending_output_frames = 1;
        let mut pending_fifo_frames = 1;
        let mut pending_output_started_at = HashMap::from([(2, submitted_at)]);
        let mut pending_fifo_started_at = VecDeque::from([submitted_at]);
        let mut retained_completed_frame = None;
        let mut pressure_events = 0;
        let mut probe_errors = 0;
        let mut enqueue_times_ms = Vec::new();
        let mut max_enqueue_ms = None;

        let first_progress = drain_video_toolbox_output_frames(
            &mut video_toolbox,
            &mut fifo_writer,
            &mut pending_output_frames,
            &mut pending_fifo_frames,
            &mut pending_output_started_at,
            &mut pending_fifo_started_at,
            &mut retained_completed_frame,
            &mut pressure_events,
            &mut probe_errors,
            &mut enqueue_times_ms,
            &mut max_enqueue_ms,
            None,
        )
        .expect("full FIFO is pressure, not loss");

        assert_eq!(first_progress.callback_completions, 1);
        assert!(retained_completed_frame.is_some());
        assert_eq!(pending_output_frames, 1);
        assert_eq!(pending_fifo_frames, 1);
        assert!(pending_output_started_at.contains_key(&2));
        assert_eq!(pressure_events, 1);
        assert_eq!(probe_errors, 0);
        let first = frame_rx.recv().expect("drain first AU");
        assert_eq!(first.frame.bytes, vec![1; 4]);

        let retry_progress = drain_video_toolbox_output_frames(
            &mut video_toolbox,
            &mut fifo_writer,
            &mut pending_output_frames,
            &mut pending_fifo_frames,
            &mut pending_output_started_at,
            &mut pending_fifo_started_at,
            &mut retained_completed_frame,
            &mut pressure_events,
            &mut probe_errors,
            &mut enqueue_times_ms,
            &mut max_enqueue_ms,
            None,
        )
        .expect("retained AU retries after drain");

        assert_eq!(
            retry_progress.callback_completions, 0,
            "retrying a retained AU must not double-count encoder progress",
        );
        assert!(retained_completed_frame.is_none());
        assert_eq!(pending_output_frames, 0);
        assert_eq!(pending_fifo_frames, 2);
        assert!(!pending_output_started_at.contains_key(&2));
        assert_eq!(pressure_events, 1);
        assert_eq!(probe_errors, 0);
        let second = frame_rx.recv().expect("receive preserved second AU");
        assert_eq!(second.frame.bytes, vec![2; 4]);
    }

    #[test]
    fn busy_raw_fifo_replaces_the_pending_frame_with_the_latest_tick() {
        let mailbox = LatestRawVideoFrameMailbox::default();
        assert!(matches!(
            mailbox.offer(QueuedRawVideoFrame::synthetic(vec![1])),
            Ok(LatestRawVideoFrameOffer::Enqueued)
        ));
        let replaced = mailbox
            .offer(QueuedRawVideoFrame::synthetic(vec![2]))
            .unwrap_or_else(|_| panic!("latest frame mailbox remains open"));
        let LatestRawVideoFrameOffer::Replaced(frame) = replaced else {
            panic!("second tick must replace the pending first tick")
        };
        assert_eq!(frame.into_synthetic_buffer(), Some(vec![1]));
        assert_eq!(
            mailbox
                .receive()
                .and_then(QueuedRawVideoFrame::into_synthetic_buffer),
            Some(vec![2])
        );
    }

    #[test]
    fn linux_raw_recording_queue_is_capped_where_ffmpeg_stamps_on_arrival() {
        let policy = |role| {
            encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
                role,
                ..EncoderBridgeDiagnosticsContext::default()
            })
        };
        let raw = EncoderBridgeVideoOutput::RawYuv420p;
        let capped = if cfg!(target_os = "linux") {
            ARRIVAL_STAMPED_RAW_RECORDING_QUEUE_MAX_FRAMES
        } else {
            RECORDING_OUTPUT_QUEUE_MAX_FRAMES
        };
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let adjusted = policy(role).for_arrival_stamped_raw_input(raw);
            assert_eq!(adjusted.max_frames, capped);
            // Same pause semantics, just earlier: a full queue skips the tick
            // while FFmpeg still makes progress.
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    adjusted,
                    capped as u64,
                    None,
                    Duration::from_millis(1),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                ),
                EncoderBridgePreEncodeAdmission::PauseRecordingFrame
            );
        }
        // Encoders that carry their own timestamps keep the calibrated ceiling.
        for output in [
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
            EncoderBridgeVideoOutput::WindowsMediaFoundationH264MpegTs,
        ] {
            assert_eq!(
                policy(EncoderBridgeOutputRole::Recording)
                    .for_arrival_stamped_raw_input(output)
                    .max_frames,
                RECORDING_OUTPUT_QUEUE_MAX_FRAMES
            );
        }
        // The stream leg keeps its latest-frame mailbox policy.
        let stream = policy(EncoderBridgeOutputRole::Stream);
        assert_eq!(
            stream.for_arrival_stamped_raw_input(raw).max_frames,
            stream.max_frames
        );
    }

    #[test]
    fn recording_raw_fifo_completion_accounting_can_precede_the_next_worker_receive() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let (mut sender, receiver) = raw_video_frame_queue(policy);

        // Model a full 16-frame output: one frame has just completed its FIFO
        // write and the other 15 are still physically waiting. The accounting
        // thread observes the completion first, while the writer has not yet
        // been scheduled to receive the next waiting frame.
        for value in 0..policy.max_frames - 1 {
            assert!(matches!(
                sender.offer(QueuedRawVideoFrame::synthetic(vec![value as u8])),
                Ok(RawVideoFrameQueueOffer::Enqueued)
            ));
        }
        let mut pending_frames = policy.max_frames as u64;
        pending_frames = pending_frames.saturating_sub(1);
        assert_eq!(pending_frames, policy.max_frames as u64 - 1);

        // The newly available policy slot must be usable even though the worker
        // has not run `recv` yet. The old max_frames - 1 channel failed here and
        // turned this benign scheduling window into a terminal recording error.
        assert!(matches!(
            sender.offer(QueuedRawVideoFrame::synthetic(vec![
                (policy.max_frames - 1) as u8,
            ])),
            Ok(RawVideoFrameQueueOffer::Enqueued)
        ));
        pending_frames = pending_frames.saturating_add(1);
        assert_eq!(pending_frames, policy.max_frames as u64);
        assert_eq!(
            encoder_bridge_progress_aware_pre_encode_admission(
                policy,
                pending_frames,
                Some(Duration::from_millis(528)),
                Duration::from_millis(1),
                RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            ),
            EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
            "the accounting ceiling still prevents a seventeenth pending frame",
        );

        sender.close();
        let preserved = std::iter::from_fn(|| receiver.receive())
            .map(|frame| {
                frame
                    .into_synthetic_buffer()
                    .expect("test frame is synthetic")[0]
            })
            .collect::<Vec<_>>();
        assert_eq!(preserved, (0..policy.max_frames as u8).collect::<Vec<_>>());
    }

    #[test]
    fn recording_raw_fifo_preserves_admitted_frames_in_order_while_writer_is_blocked() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let stop = Arc::new(AtomicBool::new(false));
        let terminal_failure = Arc::new(StdMutex::new(None));
        let (first_write_started_tx, first_write_started_rx) = std_mpsc::sync_channel(1);
        let (release_first_write_tx, release_first_write_rx) = std_mpsc::sync_channel(1);
        let sink = SharedCountingSink::default();
        let mut writer = RawVideoFifoWriter::start_with_sink(
            GatedFirstWriteSink {
                written: sink.clone(),
                first_write_started: Some(first_write_started_tx),
                release_first_write: release_first_write_rx,
            },
            policy,
            stop,
            terminal_failure.clone(),
            None,
        );

        writer
            .enqueue_startup(QueuedRawVideoFrame::synthetic(vec![0]))
            .expect("queue first recording frame");
        first_write_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("writer starts the first frame");
        let mut pressure_events = 0;
        for value in 1..=3 {
            assert!(matches!(
                writer.enqueue(
                    QueuedRawVideoFrame::synthetic(vec![value]),
                    &mut pressure_events,
                ),
                Ok(RawVideoFifoEnqueueOutcome::Enqueued)
            ));
        }

        release_first_write_tx
            .send(())
            .expect("release first recording write");
        writer.close_and_join();

        assert_eq!(sink.bytes(), vec![0, 1, 2, 3]);
        assert_eq!(pressure_events, 0);
        assert!(
            terminal_failure
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none()
        );
    }

    #[test]
    fn recording_raw_fifo_admission_stops_at_total_pending_capacity_without_replacement() {
        let policy = encoder_bridge_output_queue_policy(EncoderBridgeDiagnosticsContext {
            role: EncoderBridgeOutputRole::Recording,
            ..EncoderBridgeDiagnosticsContext::default()
        });
        let stop = Arc::new(AtomicBool::new(false));
        let terminal_failure = Arc::new(StdMutex::new(None));
        let (first_write_started_tx, first_write_started_rx) = std_mpsc::sync_channel(1);
        let (release_first_write_tx, release_first_write_rx) = std_mpsc::sync_channel(1);
        let sink = SharedCountingSink::default();
        let mut writer = RawVideoFifoWriter::start_with_sink(
            GatedFirstWriteSink {
                written: sink.clone(),
                first_write_started: Some(first_write_started_tx),
                release_first_write: release_first_write_rx,
            },
            policy,
            stop,
            terminal_failure.clone(),
            None,
        );

        writer
            .enqueue_startup(QueuedRawVideoFrame::synthetic(vec![0]))
            .expect("queue in-flight recording frame");
        first_write_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("writer blocks on the in-flight frame");
        let mut pressure_events = 0;
        let mut pending_frames = 1_u64;
        for value in 1..policy.max_frames {
            assert_eq!(
                encoder_bridge_progress_aware_pre_encode_admission(
                    policy,
                    pending_frames,
                    None,
                    Duration::from_millis(1),
                    RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
                ),
                EncoderBridgePreEncodeAdmission::Submit,
            );
            assert!(matches!(
                writer.enqueue(
                    QueuedRawVideoFrame::synthetic(vec![value as u8]),
                    &mut pressure_events,
                ),
                Ok(RawVideoFifoEnqueueOutcome::Enqueued)
            ));
            pending_frames = pending_frames.saturating_add(1);
        }
        assert_eq!(pending_frames, policy.max_frames as u64);
        assert_eq!(
            encoder_bridge_progress_aware_pre_encode_admission(
                policy,
                pending_frames,
                None,
                Duration::from_millis(1),
                RECORDING_OUTPUT_NO_PROGRESS_TIMEOUT,
            ),
            EncoderBridgePreEncodeAdmission::PauseRecordingFrame,
            "the total pending ceiling must suppress the seventeenth submission",
        );
        assert_eq!(pressure_events, 0);
        assert_eq!(
            terminal_failure
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref(),
            None
        );

        release_first_write_tx
            .send(())
            .expect("release first recording write");
        writer.close_and_join();
        assert_eq!(
            sink.bytes(),
            (0..policy.max_frames as u8).collect::<Vec<_>>(),
            "all 16 admitted frames must survive in FIFO order"
        );
    }

    #[test]
    fn raw_bridge_cadence_counts_only_frames_delivered_to_ffmpeg() {
        assert_eq!(
            encoder_bridge_input_frame_count(EncoderBridgeVideoOutput::RawYuv420p, 30, 11),
            11
        );
        assert_eq!(
            encoder_bridge_input_frame_count(
                EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
                30,
                11,
            ),
            30
        );
    }

    #[test]
    fn source_iso_terminal_video_covers_the_committed_content_boundary() {
        let epoch = Instant::now();
        for fps in [30, 60] {
            let boundary = epoch + Duration::from_millis(4072);
            let required = (4072_u64 * u64::from(fps)).div_ceil(1000);
            let before = required - 1;
            assert_eq!(
                iso_terminal_video_tick(boundary, epoch, fps, before, before, boundary),
                IsoTerminalVideoTick::Continue
            );
            assert_eq!(
                iso_terminal_video_tick(boundary, epoch, fps, required, required, boundary),
                IsoTerminalVideoTick::Complete
            );
            // Admission pressure at the final attempted tick cannot pretend
            // that its unsubmitted PTS reached the muxer's terminal boundary.
            assert_eq!(
                iso_terminal_video_tick(boundary, epoch, fps, required, before, boundary),
                IsoTerminalVideoTick::MissingFinalFrame
            );
            assert_eq!(
                iso_terminal_video_tick(
                    boundary,
                    epoch,
                    fps,
                    before,
                    before,
                    boundary + ISO_TERMINAL_VIDEO_DRAIN
                ),
                IsoTerminalVideoTick::TimedOut
            );
            let exact = epoch + Duration::from_secs(4);
            assert_eq!(
                iso_terminal_video_tick(
                    exact,
                    epoch,
                    fps,
                    u64::from(fps) * 4,
                    u64::from(fps) * 4,
                    exact
                ),
                IsoTerminalVideoTick::Complete
            );
        }
    }

    /// Runs the drain's end as the writer does and answers the file's failure,
    /// and the frames its supervisor reads when it ends early.
    fn end_file_short_of_stop(
        role: usize,
        attempted: u64,
        submitted: u64,
        stop_ms: u64,
        encoder_error: Option<&str>,
    ) -> (Option<String>, Option<u64>) {
        let epoch = Instant::now();
        let boundary = epoch + Duration::from_millis(stop_ms);
        let member = IsoBatchMember {
            store: Arc::new(SourceIsoBatchStore::default()),
            role,
        };
        let terminal_failure = Arc::new(StdMutex::new(encoder_error.map(str::to_owned)));
        let tick = iso_terminal_video_tick(
            boundary,
            epoch,
            30,
            attempted,
            submitted,
            boundary + ISO_TERMINAL_VIDEO_DRAIN,
        );
        let answered = end_iso_video_short_of_stop(
            tick,
            Some(&member),
            &terminal_failure,
            boundary,
            epoch,
            30,
            submitted,
        );
        let recorded = read_encoder_bridge_terminal_failure(&terminal_failure);
        assert_eq!(answered, recorded, "the session reads the recorded failure");
        (recorded, member.shed_frames())
    }

    fn end_short_of_stop(
        role: usize,
        attempted: u64,
        submitted: u64,
        stop_ms: u64,
        encoder_error: Option<&str>,
    ) -> Option<String> {
        end_file_short_of_stop(role, attempted, submitted, stop_ms, encoder_error).0
    }

    #[test]
    fn a_main_recording_that_is_slow_at_stop_ends_at_its_last_picture() {
        let combined = source_iso_batch::COMBINED;
        // Hosted Mac takes: one picture of 125 missing, and 0.37 s missing.
        assert_eq!(end_short_of_stop(combined, 124, 124, 4_137, None), None);
        assert_eq!(end_short_of_stop(combined, 48, 48, 1_967, None), None);
        // Up to the limit, at the end of a longer take.
        assert_eq!(end_short_of_stop(combined, 240, 240, 10_000, None), None);
    }

    #[test]
    fn a_main_recording_that_is_really_short_still_fails() {
        let combined = source_iso_batch::COMBINED;
        // More than 2 s missing: the encoder stopped long before Stop.
        assert!(end_short_of_stop(combined, 239, 239, 10_000, None).is_some());
        // No picture at all, however short the take.
        assert!(end_short_of_stop(combined, 0, 0, 300, None).is_some());
        // The encoder's own error is the take's error.
        assert_eq!(
            end_short_of_stop(combined, 124, 124, 4_137, Some("encoder error")).as_deref(),
            Some("encoder error")
        );
        // The last picture was tried and refused.
        assert!(end_short_of_stop(combined, 125, 124, 4_137, None).is_some());
    }

    #[test]
    fn a_separate_file_that_is_slow_at_stop_ends_early_at_its_last_picture() {
        for role in [source_iso_batch::SCREEN, source_iso_batch::CAMERA] {
            for (kept, stop_ms) in [(124, 4_137), (48, 1_967), (240, 10_000)] {
                assert_eq!(
                    end_file_short_of_stop(role, kept, kept, stop_ms, None),
                    (None, Some(kept))
                );
            }
        }
        // The main recording ends short too, but it is never a shed file.
        assert_eq!(
            end_file_short_of_stop(source_iso_batch::COMBINED, 124, 124, 4_137, None),
            (None, None)
        );
    }

    #[test]
    fn a_separate_file_that_is_really_short_still_fails() {
        for role in [source_iso_batch::SCREEN, source_iso_batch::CAMERA] {
            for (attempted, submitted, stop_ms, error) in [
                (239, 239, 10_000, None),
                (0, 0, 300, None),
                (124, 124, 4_137, Some("encoder error")),
                (125, 124, 4_137, None),
            ] {
                let (failure, kept) =
                    end_file_short_of_stop(role, attempted, submitted, stop_ms, error);
                assert!(failure.is_some());
                assert_eq!(kept, None, "a failed file is no shed one");
            }
        }
    }

    #[test]
    fn source_iso_stop_boundary_is_shared_and_preserves_earlier_removal() {
        let global = Arc::new(OnceLock::new());
        let first = IsoVideoStopBoundary {
            local: StdMutex::new(None),
            global: global.clone(),
        };
        let second = IsoVideoStopBoundary {
            local: StdMutex::new(None),
            global: global.clone(),
        };
        let removed = Instant::now();
        let stopped = removed + Duration::from_millis(9);
        global.set(stopped).unwrap();
        assert_eq!(first.boundary(), Some(stopped));
        assert_eq!(second.boundary(), Some(stopped));
        first.request(removed, None);
        assert_eq!(first.boundary(), Some(removed));
        assert_eq!(second.boundary(), Some(stopped));
        assert!(global.set(stopped + Duration::from_secs(1)).is_err());
        assert_eq!(second.boundary(), Some(stopped));
    }

    #[test]
    fn source_iso_shed_lag_needs_a_held_lag_not_one_hiccup() {
        let mut watch = IsoShedLagWatch::default();
        let start = Instant::now();
        // One 300 ms hiccup the schedule absorbs never sheds.
        assert!(!watch.observe(Duration::from_millis(300), start));
        assert!(!watch.observe(
            Duration::from_millis(280),
            start + Duration::from_millis(200)
        ));
        assert!(!watch.observe(
            Duration::from_millis(40),
            start + Duration::from_millis(400)
        ));
        assert!(!watch.observe(
            Duration::from_millis(300),
            start + Duration::from_millis(800)
        ));
        // Encoder pressure: the lag stays above 250 ms for the hold.
        assert!(!watch.observe(
            ISO_SHED_LAG + Duration::from_millis(1),
            start + Duration::from_millis(1_000)
        ));
        assert!(watch.observe(
            Duration::from_millis(900),
            start + Duration::from_millis(800) + ISO_SHED_LAG_HOLD
        ));
        // The file it cost was enough: the lag shrinks and no other one goes.
        let shed_at = start + Duration::from_millis(800) + ISO_SHED_LAG_HOLD;
        assert!(!watch.observe(Duration::from_millis(600), shed_at + ISO_SHED_LAG_HOLD));
        // It was not: the lag stays where it is.
        assert!(watch.observe(Duration::from_millis(600), shed_at + ISO_SHED_LAG_HOLD * 2));
        // A spike that settles above the line is pressure from the start.
        let mut settles = IsoShedLagWatch::default();
        assert!(!settles.observe(Duration::from_millis(500), start));
        assert!(settles.observe(Duration::from_millis(440), start + ISO_SHED_LAG_HOLD));
        // Exactly 250 ms is not over the line.
        let mut edge = IsoShedLagWatch::default();
        assert!(!edge.observe(ISO_SHED_LAG, start));
        assert!(!edge.observe(ISO_SHED_LAG, start + Duration::from_secs(5)));
    }

    #[test]
    fn source_iso_shed_drains_a_separate_file_to_its_own_last_tick() {
        let store = Arc::new(SourceIsoBatchStore::default());
        let at = Instant::now();
        let mut frames = crate::frame_store::FrameStore::new(1);
        frames.publish_with_metadata(
            7,
            2,
            2,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            CompositorFrameExportHandle::default().with_presentation_time(at),
            at,
            vec![0; 6],
        );
        let frame = frames.latest();
        assert!(store.publish(
            store.membership(),
            7,
            std::array::from_fn(|_| frame.clone())
        ));
        for role in [
            source_iso_batch::COMBINED,
            source_iso_batch::SCREEN,
            source_iso_batch::CAMERA,
        ] {
            store.select(0, role, |_| true).unwrap();
        }
        let camera = IsoBatchMember {
            store: store.clone(),
            role: source_iso_batch::CAMERA,
        };
        let stop_at = IsoVideoStopBoundary {
            local: StdMutex::new(None),
            global: Arc::new(OnceLock::new()),
        };
        let epoch = at;
        // Recording: nothing to install.
        assert!(!install_iso_shed_boundary(
            Some(&camera),
            Some(&stop_at),
            Some(epoch),
            30
        ));
        assert_eq!(stop_at.boundary(), None);
        assert_eq!(
            store.shed_for_lag(Instant::now()),
            Some(source_iso_batch::CAMERA)
        );
        assert!(!camera.active());
        // No epoch yet, or no graceful boundary: never a shed install.
        assert!(!install_iso_shed_boundary(
            Some(&camera),
            Some(&stop_at),
            None,
            30
        ));
        assert!(!install_iso_shed_boundary(
            Some(&camera),
            None,
            Some(epoch),
            30
        ));
        assert!(install_iso_shed_boundary(
            Some(&camera),
            Some(&stop_at),
            Some(epoch),
            30
        ));
        let boundary = stop_at.boundary().expect("shed boundary");
        // Camera latched index 0, so its file keeps exactly one frame: the
        // terminal check completes once that frame was submitted.
        assert_eq!(
            iso_terminal_video_tick(boundary, epoch, 30, 1, 1, Instant::now()),
            IsoTerminalVideoTick::Complete
        );
        // W135: Stop with Camera 20 ticks late, more than the drain can encode.
        // It ends at its own last tick, and that is a complete file.
        let store = Arc::new(SourceIsoBatchStore::default());
        store.set_fps(30);
        let camera = IsoBatchMember {
            store: store.clone(),
            role: source_iso_batch::CAMERA,
        };
        for index in 0..=20 {
            frames.publish_with_metadata(
                index + 8,
                2,
                2,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                CompositorFrameExportHandle::default().with_presentation_time(at),
                at,
                vec![0; 6],
            );
            let frame = frames.latest();
            assert!(store.publish(
                store.membership(),
                index + 8,
                std::array::from_fn(|_| frame.clone())
            ));
            for role in [
                source_iso_batch::COMBINED,
                source_iso_batch::SCREEN,
                source_iso_batch::CAMERA,
            ] {
                if role != source_iso_batch::CAMERA || index == 0 {
                    store.select(index, role, |_| true).unwrap();
                }
            }
        }
        let stop_at = IsoVideoStopBoundary {
            local: StdMutex::new(None),
            global: Arc::new(OnceLock::new()),
        };
        shed_late_iso_member_at_stop(Some(&camera), Some(&stop_at));
        assert!(camera.active(), "no Stop yet");
        let stop = epoch + Duration::from_millis(700);
        stop_at.global.set(stop).unwrap();
        // Before the fix this was the drain: one frame of 21 after 250 ms.
        assert_eq!(
            iso_terminal_video_tick(stop, epoch, 30, 1, 1, stop + ISO_TERMINAL_VIDEO_DRAIN),
            IsoTerminalVideoTick::TimedOut
        );
        shed_late_iso_member_at_stop(Some(&camera), Some(&stop_at));
        assert!(install_iso_shed_boundary(
            Some(&camera),
            Some(&stop_at),
            Some(epoch),
            30
        ));
        assert_eq!(
            iso_terminal_video_tick(
                stop_at.boundary().unwrap(),
                epoch,
                30,
                1,
                1,
                stop + ISO_TERMINAL_VIDEO_DRAIN
            ),
            IsoTerminalVideoTick::Complete
        );
        // Combined never installs a shed boundary.
        let combined = IsoBatchMember {
            store,
            role: source_iso_batch::COMBINED,
        };
        let combined_stop = IsoVideoStopBoundary {
            local: StdMutex::new(None),
            global: Arc::new(OnceLock::new()),
        };
        assert!(!install_iso_shed_boundary(
            Some(&combined),
            Some(&combined_stop),
            Some(epoch),
            30
        ));
        assert!(combined.active());
    }

    type StartupReady = oneshot::Sender<std::result::Result<(), String>>;

    /// A session whose writer the test plays: it reaches the pipe, opens it
    /// and answers when the test says so.
    fn starting_session() -> (
        EncoderBridgeRecordingSession,
        Arc<BridgeStartupTrace>,
        StartupReady,
    ) {
        let (ready, startup_ready) = oneshot::channel();
        let trace = Arc::<BridgeStartupTrace>::default();
        let session = EncoderBridgeRecordingSession {
            stop: Arc::new(AtomicBool::new(false)),
            graceful_stop_at: None,
            stop_catch_up: None,
            iso_member: None,
            terminal_failure: Arc::new(StdMutex::new(None)),
            startup_ready: Some(startup_ready),
            preparation_deadline: PREPARATION_DEADLINE,
            pipe_open_deadline: None,
            startup_trace: trace.clone(),
            bootstrap_reader: StdMutex::new(None),
            fifo_path: PathBuf::from("/nonexistent-test-fifo"),
            writer: None,
            diagnostics_task: None,
            writer_events: None,
            lifecycle: None,
            #[cfg(target_os = "windows")]
            d3d11_input: None,
        };
        (session, trace, ready)
    }

    /// Runs the wait with a writer that opens its pipe and has its first
    /// frame at these times, and says how long the wait took.
    async fn wait_for_start(
        mut session: EncoderBridgeRecordingSession,
        trace: Arc<BridgeStartupTrace>,
        ready: StartupReady,
        opens_ms: Option<u64>,
        first_frame_ms: Option<u64>,
    ) -> (Result<()>, u128) {
        let started = tokio::time::Instant::now();
        let writer = async move {
            if let Some(at) = opens_ms {
                tokio::time::sleep_until(started + Duration::from_millis(at)).await;
                trace.stamp(RecordingStartPhase::BridgeFifoOpen);
            }
            match first_frame_ms {
                Some(at) => {
                    tokio::time::sleep_until(started + Duration::from_millis(at)).await;
                    let _ = ready.send(Ok(()));
                }
                None => std::future::pending::<()>().await,
            }
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            result = session.wait_until_ready() => result,
            () = writer => unreachable!("the writer never ends"),
        };
        (result, started.elapsed().as_millis())
    }

    /// W259: a Windows 11 computer under load needed more than 4 s to load
    /// FFmpeg, and the first recording was refused though FFmpeg still ran.
    #[tokio::test(start_paused = true)]
    async fn a_start_waits_for_an_ffmpeg_that_is_slow_to_open_the_pipe() {
        for (opens, first_frame) in [(5_300, 5_400), (3_950, 4_050), (10_000, 13_900)] {
            let (mut session, trace, ready) = starting_session();
            session.wait_for_slow_ffmpeg();
            trace.reach_pipe();
            let (result, waited) =
                wait_for_start(session, trace, ready, Some(opens), Some(first_frame)).await;
            result.expect("the recording starts");
            assert_eq!(waited, u128::from(first_frame));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_that_runs_out_of_time_says_so_and_logs_the_step() {
        // (at the pipe, waits for a slow FFmpeg, opens at, ends at, the step).
        // The pipe opens between two looks, so the look that sees it is known.
        for (at_pipe, slow, opens, ends, step) in [
            (
                true,
                true,
                None,
                12_000,
                "FFmpeg had not opened the video pipe after 12000 ms",
            ),
            (
                true,
                true,
                Some(10_950),
                15_000,
                "no first frame after 15000 ms, FFmpeg had opened the video pipe after 11000 ms",
            ),
            (
                false,
                true,
                None,
                4_000,
                "the encoder was not ready after 4000 ms",
            ),
            (
                true,
                false,
                None,
                4_000,
                "FFmpeg had not opened the video pipe after 4000 ms",
            ),
            (
                true,
                false,
                Some(2_950),
                4_000,
                "no first frame after 4000 ms, FFmpeg had opened the video pipe after 3000 ms",
            ),
        ] {
            let (mut session, trace, ready) = starting_session();
            if slow {
                session.wait_for_slow_ffmpeg();
            }
            if at_pipe {
                trace.reach_pipe();
            }
            let (result, waited) = wait_for_start(session, trace, ready, opens, None).await;
            let error = result.expect_err("the start is refused");
            assert_eq!(waited, ends, "{step}");
            assert_eq!(error.to_string(), RECORDER_SLOW_TO_START);
            assert_eq!(
                format!("{error:#}"),
                format!("{RECORDER_SLOW_TO_START}: {step}")
            );
        }
    }

    #[test]
    fn recording_session_exposes_the_first_terminal_bridge_failure() {
        let terminal_failure = Arc::new(StdMutex::new(None));
        let session = EncoderBridgeRecordingSession {
            stop: Arc::new(AtomicBool::new(false)),
            graceful_stop_at: None,
            stop_catch_up: None,
            iso_member: None,
            terminal_failure: terminal_failure.clone(),
            startup_ready: None,
            preparation_deadline: PREPARATION_DEADLINE,
            pipe_open_deadline: None,
            startup_trace: Arc::default(),
            bootstrap_reader: StdMutex::new(None),
            fifo_path: std::env::temp_dir().join(format!(
                "videorc-missing-terminal-signal-test-{}",
                Uuid::new_v4()
            )),
            writer: None,
            diagnostics_task: None,
            writer_events: None,
            lifecycle: None,
            #[cfg(target_os = "windows")]
            d3d11_input: None,
        };

        assert_eq!(session.terminal_failure(), None);
        record_encoder_bridge_terminal_failure(&terminal_failure, "raw FIFO timed out");
        record_encoder_bridge_terminal_failure(&terminal_failure, "later secondary error");

        assert_eq!(
            session.terminal_failure().as_deref(),
            Some("raw FIFO timed out")
        );
    }

    #[test]
    fn raw_fifo_writer_returns_the_owned_buffer_after_an_ordered_write() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(2);
        let (result_tx, result_rx) = std_mpsc::sync_channel(4);
        let sink = SharedCountingSink::default();
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(vec![1, 2, 3, 4]))
            .expect("queue raw frame");
        drop(frame_tx);

        run_raw_video_fifo_writer_loop(
            sink.clone(),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(StdMutex::new(None)),
            EncoderBridgeOutputRole::Recording,
        );

        assert_eq!(sink.bytes(), vec![1, 2, 3, 4]);
        let result = result_rx.recv().expect("raw writer result");
        let RawVideoFifoWriterResult::FrameWritten {
            synthetic_buffer, ..
        } = result
        else {
            panic!("raw frame must be reported as written")
        };
        assert_eq!(synthetic_buffer, Some(vec![1, 2, 3, 4]));
    }

    #[test]
    fn raw_fifo_writer_does_not_promote_a_closed_downstream_to_terminal_failure() {
        struct DownstreamClosedSink;

        impl StdWrite for DownstreamClosedSink {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "The pipe is being closed.",
                ))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(2);
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(vec![1, 2, 3]))
            .expect("queue raw frame");
        drop(frame_tx);
        let terminal_failure = Arc::new(StdMutex::new(None));

        run_raw_video_fifo_writer_loop(
            DownstreamClosedSink,
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            terminal_failure.clone(),
            EncoderBridgeOutputRole::Shared,
        );

        let RawVideoFifoWriterResult::Error {
            downstream_closed,
            message,
            ..
        } = result_rx.recv().expect("closed downstream result")
        else {
            panic!("closed downstream must surface as a writer error")
        };
        assert!(downstream_closed);
        assert!(message.contains("downstream closed"));
        assert_eq!(
            read_encoder_bridge_terminal_failure(&terminal_failure),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn raw_fifo_writer_does_not_promote_unix_epipe_to_terminal_failure() {
        struct EpipeSink;

        impl StdWrite for EpipeSink {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::from_raw_os_error(libc::EPIPE))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(2);
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(vec![1, 2, 3]))
            .expect("queue raw frame");
        drop(frame_tx);
        let terminal_failure = Arc::new(StdMutex::new(None));

        run_raw_video_fifo_writer_loop(
            EpipeSink,
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            terminal_failure.clone(),
            EncoderBridgeOutputRole::Shared,
        );

        let RawVideoFifoWriterResult::Error {
            downstream_closed,
            message,
            ..
        } = result_rx.recv().expect("EPIPE result")
        else {
            panic!("Unix EPIPE must surface as a writer error")
        };
        assert!(downstream_closed);
        assert!(message.contains("downstream closed"));
        assert_eq!(
            read_encoder_bridge_terminal_failure(&terminal_failure),
            None
        );
    }

    #[test]
    fn raw_fifo_writer_reads_and_releases_the_shared_compositor_allocation() {
        let width = 8;
        let height = 8;
        let expected = vec![0x5a; raw_yuv420p_len(width, height).unwrap()];
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            1,
        )));
        let published = publish_test_compositor_frame(&frame_store, 1, width, height, &expected);
        let fed =
            next_raw_compositor_frame(Some(&frame_store), None, Duration::ZERO, expected.len())
                .expect("shared compositor frame");
        assert!(CompositorFrameHandle::ptr_eq(&published, &fed.frame));

        let queued = QueuedRawVideoFrame::compositor(&fed);
        assert_eq!(queued.bytes().as_ptr(), published.bytes.as_ptr());
        let retained_before_write = published.strong_count();
        drop(fed);

        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let sink = SharedCountingSink::default();
        frame_tx.send(queued).expect("queue shared raw frame");
        drop(frame_tx);

        run_raw_video_fifo_writer_loop(
            sink.clone(),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(StdMutex::new(None)),
            EncoderBridgeOutputRole::Recording,
        );

        assert_eq!(sink.bytes(), expected);
        let result = result_rx.recv().expect("raw writer result");
        let RawVideoFifoWriterResult::FrameWritten {
            synthetic_buffer, ..
        } = result
        else {
            panic!("shared raw frame must be reported as written")
        };
        assert!(synthetic_buffer.is_none());
        assert_eq!(published.strong_count(), retained_before_write - 2);
    }

    #[test]
    fn slow_raw_writer_consumes_pending_latest_frames_without_waiting_for_another_tick() {
        let mailbox = Arc::new(LatestRawVideoFrameMailbox::default());
        let writer_mailbox = mailbox.clone();
        let (result_tx, result_rx) = std_mpsc::sync_channel(4);
        let (first_write_started_tx, first_write_started_rx) = std_mpsc::sync_channel(1);
        let (release_first_write_tx, release_first_write_rx) = std_mpsc::sync_channel(1);
        let sink = SharedCountingSink::default();
        let writer_sink = sink.clone();
        let writer = thread::spawn(move || {
            run_raw_video_fifo_writer_loop_with_receiver(
                GatedFirstWriteSink {
                    written: writer_sink,
                    first_write_started: Some(first_write_started_tx),
                    release_first_write: release_first_write_rx,
                },
                || writer_mailbox.receive(),
                result_tx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(StdMutex::new(None)),
                EncoderBridgeOutputRole::Stream,
            );
        });

        assert!(matches!(
            mailbox
                .offer(QueuedRawVideoFrame::synthetic(vec![0]))
                .unwrap_or_else(|_| panic!("raw mailbox remains open")),
            LatestRawVideoFrameOffer::Enqueued
        ));
        first_write_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("writer starts the first frame");
        assert!(matches!(
            mailbox
                .offer(QueuedRawVideoFrame::synthetic(vec![1]))
                .unwrap_or_else(|_| panic!("raw mailbox remains open")),
            LatestRawVideoFrameOffer::Enqueued
        ));
        let replacement = mailbox
            .offer(QueuedRawVideoFrame::synthetic(vec![2]))
            .unwrap_or_else(|_| panic!("raw mailbox remains open"));
        let LatestRawVideoFrameOffer::Replaced(replaced) = replacement else {
            panic!("latest tick must replace the pending frame while the writer is blocked")
        };
        assert_eq!(replaced.into_synthetic_buffer(), Some(vec![1]));
        mailbox.close();
        release_first_write_tx
            .send(())
            .expect("release the first frame write");
        writer.join().expect("slow raw writer joins");

        let delivered = result_rx
            .try_iter()
            .filter(|result| matches!(result, RawVideoFifoWriterResult::FrameWritten { .. }))
            .count();
        assert_eq!(delivered, 2);
        assert_eq!(sink.bytes(), vec![0, 2]);
    }

    #[test]
    fn synthetic_buffer_recycling_retains_at_most_one_spare() {
        let mut recycled = None;
        retain_recycled_synthetic_buffer(&mut recycled, Some(vec![1; 4]));
        retain_recycled_synthetic_buffer(&mut recycled, Some(vec![2; 8]));

        assert_eq!(recycled.as_deref(), Some([1, 1, 1, 1].as_slice()));
        let reused = take_recycled_synthetic_buffer(&mut recycled, 6);
        assert_eq!(reused.len(), 6);
        assert!(recycled.is_none());
    }

    #[test]
    fn raw_fifo_writer_writes_a_frame_older_than_any_queue_age_budget() {
        // Issue #149: the deadline was anchored at SUBMIT time with the
        // recording queue's 250ms age budget, so an admitted frame that waited
        // out a Media Foundation pause was declared dead before its
        // first byte. Recording semantics: late frames are written, not
        // dropped — QueuedRawVideoFrame now carries no timestamp at all, so
        // the writer cannot even observe how long a frame waited; only a
        // truly stalled pipe (zero byte progress for the platform stall
        // tolerance) is fatal.
        let (result_tx, result_rx) = std_mpsc::sync_channel(4);
        let stale = QueuedRawVideoFrame::synthetic(vec![7; 32]);
        let mut frames = vec![stale].into_iter();
        let mut sink: Vec<u8> = Vec::new();
        run_raw_video_fifo_writer_loop_with_receiver(
            &mut sink,
            || frames.next(),
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(StdMutex::new(None)),
            EncoderBridgeOutputRole::Recording,
        );
        assert_eq!(sink, vec![7; 32], "the stale frame must still be written");
        assert!(matches!(
            result_rx.try_recv(),
            Ok(RawVideoFifoWriterResult::FrameWritten { .. })
        ));
    }

    #[test]
    fn raw_fifo_write_stall_tolerance_is_a_platform_contract_not_the_queue_age() {
        // The sliding no-progress window must come from the platform contract
        // (Media Foundation pauses for seconds on Windows), never from the
        // 250ms recording queue budget that killed real recordings in #149.
        assert!(RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE > RECORDING_OUTPUT_QUEUE_MAX_AGE);
        assert!(RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE <= RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT);
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        assert_eq!(
            RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE,
            Duration::from_secs(10)
        );
    }

    #[test]
    fn raw_fifo_writer_uses_a_windows_safe_complete_frame_timeout() {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        assert_eq!(
            RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT,
            Duration::from_secs(30)
        );
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert_eq!(
            RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT,
            FIFO_FRAME_WRITE_HARD_TIMEOUT
        );
    }

    /// Ogre, 2026-11-06: FFmpeg encoding through VAAPI on a throttled iGPU
    /// paused its reads for 4-6 s, and the two-second budget ended the take.
    /// A recording or shared frame now waits the pause out; only a reader
    /// silent past the platform tolerance still fails it.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    fn a_raw_recording_frame_survives_ffmpeg_pausing_its_reads_mid_frame() {
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let budget = raw_video_fifo_write_budget(role);
            let (result, written, frame_len) =
                write_full_hd_frame_through_a_starved_reader(budget, Duration::from_secs(6));
            result.unwrap_or_else(|error| {
                panic!("a {role:?} frame must wait for FFmpeg to read again: {error}")
            });
            assert_eq!(written, frame_len);

            let (result, written, frame_len) = write_full_hd_frame_through_a_starved_reader(
                budget,
                budget.stall_tolerance + Duration::from_secs(1),
            );
            let error = result.expect_err("a reader silent past the tolerance still fails");
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(written < frame_len);
        }
    }

    #[test]
    fn raw_fifo_writer_finishes_an_inflight_frame_when_stop_arrives_mid_write() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let stop = Arc::new(AtomicBool::new(false));
        let written = SharedCountingSink::default();
        let frame = vec![1, 2, 3, 4, 5, 6, 7, 8];
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(frame.clone()))
            .expect("queue raw frame");
        drop(frame_tx);

        run_raw_video_fifo_writer_loop(
            StopAfterPartialWriteSink {
                written: written.clone(),
                stop: stop.clone(),
                first_write: true,
            },
            frame_rx,
            result_tx,
            stop,
            Arc::new(StdMutex::new(None)),
            EncoderBridgeOutputRole::Recording,
        );

        assert_eq!(written.bytes(), frame);
        let result = result_rx.recv().expect("raw writer result");
        assert!(matches!(
            result,
            RawVideoFifoWriterResult::FrameWritten { .. }
        ));
    }

    #[test]
    fn raw_fifo_writer_finishes_a_frame_while_the_reader_keeps_making_progress() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let written = SharedCountingSink::default();
        let frame = vec![1, 2, 3, 4, 5, 6, 7, 8];
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(frame.clone()))
            .expect("queue raw frame");
        drop(frame_tx);

        run_raw_video_fifo_writer_loop(
            SlowProgressSink {
                written: written.clone(),
                chunk_size: 2,
                delay: Duration::from_millis(12),
            },
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(StdMutex::new(None)),
            EncoderBridgeOutputRole::Recording,
        );

        assert_eq!(written.bytes(), frame);
        let result = result_rx.recv().expect("raw writer result");
        assert!(matches!(
            result,
            RawVideoFifoWriterResult::FrameWritten { .. }
        ));
    }

    struct VirtualFifoWriteTiming {
        now: Instant,
        waits: Vec<FifoWriteWait>,
    }

    impl FifoWriteTiming for VirtualFifoWriteTiming {
        fn now(&self) -> Instant {
            self.now
        }

        fn wait(&mut self, action: FifoWriteWait) {
            self.waits.push(action);
            self.now += match action {
                FifoWriteWait::Yield => Duration::from_micros(1),
                FifoWriteWait::Sleep(duration) => duration,
            };
        }
    }

    #[test]
    fn intermittent_pipe_pressure_does_not_throttle_a_full_hd_raw_frame() {
        for pressure in [PipePressure::WouldBlock, PipePressure::ZeroWrite] {
            let mut sink = AlternatingBackpressureSink {
                written: 0,
                chunk_size: 8 * 1024,
                pressure_next: true,
                pressure,
            };
            let stop = AtomicBool::new(false);
            let bytes = vec![7; raw_yuv420p_len(1920, 1080).expect("1080p frame size")];
            let mut timing = VirtualFifoWriteTiming {
                now: Instant::now(),
                waits: Vec::new(),
            };
            let deadline = timing.now() + Duration::from_millis(500);

            write_all_until_with_timing(
                &mut sink,
                &bytes,
                &stop,
                FifoWriteBudget {
                    deadline,
                    progress_timeout: Duration::from_millis(500),
                    hard_timeout: Duration::from_millis(500),
                    cancel_on_stop: false,
                },
                &mut timing,
            )
            .expect("active FIFO draining must not pay a millisecond sleep per pipe-sized chunk");

            assert_eq!(sink.written, bytes.len());
            assert_eq!(timing.waits.len(), bytes.len().div_ceil(8 * 1024));
            assert!(
                timing
                    .waits
                    .iter()
                    .all(|action| *action == FifoWriteWait::Yield),
                "each successful partial write must reset backoff; scheduler wall pauses do not model pipe stalls"
            );
        }
    }

    #[test]
    fn fifo_write_virtual_stall_backs_off_and_obeys_hard_deadline() {
        let began = Instant::now();
        let mut timing = VirtualFifoWriteTiming {
            now: began,
            waits: Vec::new(),
        };
        let hard_timeout = Duration::from_millis(10);
        let error = write_all_until_with_timing(
            &mut AlwaysWouldBlockSink,
            &[7],
            &AtomicBool::new(false),
            FifoWriteBudget {
                deadline: began + Duration::from_secs(1),
                progress_timeout: Duration::from_secs(1),
                hard_timeout,
                cancel_on_stop: false,
            },
            &mut timing,
        )
        .expect_err("persistent pressure must still terminate");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(timing.now.duration_since(began), hard_timeout);
        assert!(
            timing.waits[..FIFO_WRITE_PROGRESS_YIELD_BUDGET as usize]
                .iter()
                .all(|action| *action == FifoWriteWait::Yield)
        );
        assert!(matches!(
            timing.waits[FIFO_WRITE_PROGRESS_YIELD_BUDGET as usize],
            FifoWriteWait::Sleep(_)
        ));
        assert!(timing.waits.iter().all(|action| match action {
            FifoWriteWait::Yield => true,
            FifoWriteWait::Sleep(duration) =>
                !duration.is_zero() && *duration <= FIFO_WRITE_STALL_BACKOFF,
        }));
    }

    #[test]
    fn fifo_write_virtual_cancellation_prevents_delivery_and_waits() {
        let began = Instant::now();
        let mut timing = VirtualFifoWriteTiming {
            now: began,
            waits: Vec::new(),
        };
        let mut sink = Vec::new();
        let error = write_all_until_with_timing(
            &mut sink,
            &[7],
            &AtomicBool::new(true),
            FifoWriteBudget {
                deadline: began + Duration::from_millis(500),
                progress_timeout: Duration::from_millis(500),
                hard_timeout: Duration::from_millis(500),
                cancel_on_stop: true,
            },
            &mut timing,
        )
        .expect_err("cancellation stays authoritative");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(sink.is_empty());
        assert!(timing.waits.is_empty());
        assert_eq!(timing.now, began);
    }

    #[test]
    fn progressing_fifo_write_still_honors_a_complete_frame_hard_limit() {
        let written = SharedCountingSink::default();
        let mut sink = SlowProgressSink {
            written: written.clone(),
            chunk_size: 1,
            delay: Duration::from_millis(10),
        };
        let stop = AtomicBool::new(false);
        let bytes = vec![7; 100];
        let started_at = Instant::now();

        let error = write_all_until(
            &mut sink,
            &bytes,
            &stop,
            Instant::now() + Duration::from_millis(20),
            Duration::from_millis(20),
            Duration::from_millis(55),
            false,
        )
        .expect_err("continuous one-byte progress must not keep shutdown blocked forever");

        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started_at.elapsed() < Duration::from_millis(250));
        assert!(written.bytes().len() < bytes.len());
    }

    #[test]
    fn stalled_raw_fifo_writer_times_out_without_blocking_the_scheduler() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(vec![0x44; 64]))
            .expect("queue raw frame");
        drop(frame_tx);

        let started_at = Instant::now();
        let terminal_failure = Arc::new(StdMutex::new(None));
        run_raw_video_fifo_writer_loop(
            AlwaysWouldBlockSink,
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            terminal_failure.clone(),
            EncoderBridgeOutputRole::Recording,
        );

        // A wedged pipe fails within the PLATFORM stall tolerance (#149: no
        // longer the 250ms queue budget) plus scheduling slack.
        assert!(
            started_at.elapsed() < RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE + Duration::from_secs(1)
        );
        let result = result_rx.recv().expect("terminal raw writer result");
        let RawVideoFifoWriterResult::Error { message, .. } = result else {
            panic!("stalled raw writer must fail explicitly")
        };
        assert!(message.contains("complete-frame delivery budget"));
        assert_eq!(
            read_encoder_bridge_terminal_failure(&terminal_failure).as_deref(),
            Some(message.as_str())
        );
    }

    #[test]
    fn raw_stream_writer_waits_out_a_starved_ffmpeg_like_every_stream_write() {
        // Plan 087: a stream fails only after the wedged timeout without
        // progress. Recording and shared raw output keep the platform budget.
        let stream = raw_video_fifo_write_budget(EncoderBridgeOutputRole::Stream);
        assert_eq!(stream.stall_tolerance, STREAM_OUTPUT_WEDGED_TIMEOUT);
        assert!(stream.hard_timeout >= stream.stall_tolerance);
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            assert_eq!(
                raw_video_fifo_write_budget(role),
                RawVideoFifoWriteBudget {
                    stall_tolerance: RAW_VIDEO_FIFO_WRITE_STALL_TOLERANCE,
                    hard_timeout: RAW_VIDEO_FIFO_FRAME_WRITE_HARD_TIMEOUT,
                }
            );
        }
    }

    /// FFmpeg below realtime (ogre live lab, 2026-11-03): it reads part of a
    /// frame, then nothing until `resume_at`, then drains again.
    struct StarvedMidFrameSink {
        clock: Rc<Cell<Instant>>,
        written: usize,
        stall_after: usize,
        resume_at: Instant,
    }

    impl StdWrite for StarvedMidFrameSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.written >= self.stall_after && self.clock.get() < self.resume_at {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            }
            let written = bytes.len().min(64 * 1024);
            self.written += written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Virtual time that the sink reads too.
    struct SharedVirtualFifoWriteTiming(Rc<Cell<Instant>>);

    impl FifoWriteTiming for SharedVirtualFifoWriteTiming {
        fn now(&self) -> Instant {
            self.0.get()
        }

        fn wait(&mut self, action: FifoWriteWait) {
            self.0.set(
                self.0.get()
                    + match action {
                        FifoWriteWait::Yield => Duration::from_micros(1),
                        FifoWriteWait::Sleep(duration) => duration,
                    },
            );
        }
    }

    /// Writes one 1080p frame the way the raw writer loop does, through a
    /// reader that pauses for `stall` a third of the way in. Returns the
    /// result, the bytes FFmpeg got and the frame size.
    fn write_full_hd_frame_through_a_starved_reader(
        budget: RawVideoFifoWriteBudget,
        stall: Duration,
    ) -> (io::Result<()>, usize, usize) {
        let began = Instant::now();
        let clock = Rc::new(Cell::new(began));
        let bytes = vec![7; raw_yuv420p_len(1920, 1080).expect("1080p frame size")];
        let mut sink = StarvedMidFrameSink {
            clock: clock.clone(),
            written: 0,
            stall_after: bytes.len() / 3,
            resume_at: began + stall,
        };
        let result = write_all_until_with_timing(
            &mut sink,
            &bytes,
            &AtomicBool::new(false),
            FifoWriteBudget {
                deadline: began + budget.stall_tolerance,
                progress_timeout: budget.stall_tolerance,
                hard_timeout: budget.hard_timeout,
                cancel_on_stop: false,
            },
            &mut SharedVirtualFifoWriteTiming(clock),
        );
        (result, sink.written, bytes.len())
    }

    #[test]
    fn a_raw_stream_frame_survives_ffmpeg_pausing_its_reads_mid_frame() {
        // Longer than the raw budget that used to cut the stream (the
        // recording's), shorter than the stream's wedged timeout. On ogre the
        // pauses ran 4-6 s against a two-second budget.
        let recording = raw_video_fifo_write_budget(EncoderBridgeOutputRole::Recording);
        let stall = recording.stall_tolerance + Duration::from_secs(4);
        assert!(stall < STREAM_OUTPUT_WEDGED_TIMEOUT);

        let (result, written, frame_len) = write_full_hd_frame_through_a_starved_reader(
            raw_video_fifo_write_budget(EncoderBridgeOutputRole::Stream),
            stall,
        );
        result.expect("a stream frame must wait for FFmpeg to read again");
        assert_eq!(written, frame_len);

        // The old budget cut the same frame short: FFmpeg's rawvideo demuxer
        // then hit EOF mid-packet and the stream leg ended.
        let (result, written, frame_len) =
            write_full_hd_frame_through_a_starved_reader(recording, stall);
        let error = result.expect_err("the recording budget still bounds a stall");
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(written < frame_len);
    }

    /// A reader that takes the first bytes of a frame, then nothing until
    /// `ready_at`.
    struct StalledMidFrameThenReadySink {
        accept_before_stall: usize,
        accepted: usize,
        ready_at: Instant,
        written: SharedCountingSink,
    }

    impl StdWrite for StalledMidFrameThenReadySink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let len = if self.accepted < self.accept_before_stall {
                bytes.len().min(self.accept_before_stall - self.accepted)
            } else if Instant::now() < self.ready_at {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            } else {
                bytes.len()
            };
            self.accepted += len;
            self.written.write(&bytes[..len])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The writer loop gives a stream frame the stream budget. A pause just
    /// past the old two-second raw budget used to end the stream leg.
    #[test]
    fn raw_stream_writer_loop_finishes_a_frame_across_a_reader_stall() {
        let stall = Duration::from_millis(2_400);
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert!(
            stall > raw_video_fifo_write_budget(EncoderBridgeOutputRole::Recording).stall_tolerance
        );
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let frame = vec![0x44; 64];
        frame_tx
            .send(QueuedRawVideoFrame::synthetic(frame.clone()))
            .expect("queue raw frame");
        drop(frame_tx);
        let written = SharedCountingSink::default();
        let terminal_failure = Arc::new(StdMutex::new(None));
        let started_at = Instant::now();

        run_raw_video_fifo_writer_loop(
            StalledMidFrameThenReadySink {
                accept_before_stall: 16,
                accepted: 0,
                ready_at: started_at + stall,
                written: written.clone(),
            },
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            terminal_failure.clone(),
            EncoderBridgeOutputRole::Stream,
        );

        assert!(started_at.elapsed() >= stall);
        let result = result_rx.recv().expect("raw writer result");
        assert!(
            matches!(result, RawVideoFifoWriterResult::FrameWritten { .. }),
            "the stream writer must wait out a {stall:?} stall"
        );
        assert_eq!(written.bytes(), frame);
        assert_eq!(
            read_encoder_bridge_terminal_failure(&terminal_failure),
            None
        );
    }

    // Plan 023 L4: the recording-degraded watch fires exactly once per session
    // after the low-fps condition holds for the full 5s window.
    #[test]
    fn recording_degraded_does_not_claim_provider_delivery() {
        assert!(!super::recording_degraded_message(true, 16.0, 30).contains("stream continues"));
    }

    #[test]
    fn recording_fps_watch_fires_once_after_sustained_low_fps() {
        use super::{RecordingFpsWatch, recording_fps_watch_update};
        let mut watch = RecordingFpsWatch::default();
        // Healthy: 30 target, 29 input — never fires.
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(29.0),
            30,
            0
        ));
        // Low but not yet sustained.
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(9.0),
            30,
            1_000
        ));
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(9.0),
            30,
            4_000
        ));
        // Recovery resets the window.
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(28.0),
            30,
            5_000
        ));
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(9.0),
            30,
            6_000
        ));
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(9.0),
            30,
            10_000
        ));
        // Sustained past the hold window: fire once…
        assert!(recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(9.0),
            30,
            11_100
        ));
        // …and never again for the same session.
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s1",
            Some(2.0),
            30,
            30_000
        ));
        // A NEW session re-arms.
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s2",
            Some(9.0),
            30,
            40_000
        ));
        assert!(recording_fps_watch_update(
            &mut watch,
            "s2",
            Some(9.0),
            30,
            45_100
        ));
        // Missing fps samples and zero targets never fire.
        assert!(!recording_fps_watch_update(
            &mut watch, "s3", None, 30, 50_000
        ));
        assert!(!recording_fps_watch_update(
            &mut watch,
            "s3",
            Some(1.0),
            0,
            55_100
        ));
    }

    #[test]
    fn recording_queue_drop_watch_surfaces_each_affected_session_once() {
        let mut watch = RecordingQueueDropWatch::default();
        assert!(!recording_queue_drop_watch_update(&mut watch, "s1", 0));
        assert!(recording_queue_drop_watch_update(&mut watch, "s1", 1));
        assert!(!recording_queue_drop_watch_update(&mut watch, "s1", 9));
        assert!(!recording_queue_drop_watch_update(&mut watch, "s2", 0));
        assert!(recording_queue_drop_watch_update(&mut watch, "s2", 2));
    }

    #[cfg(target_os = "macos")]
    use crate::compositor::CompositorFrameExportHandle;
    use crate::compositor::CompositorPixelFormat;
    #[cfg(target_os = "macos")]
    use crate::metal_compositor::{GpuSource, GpuSourceKind, MetalSceneCompositor};

    #[test]
    fn video_toolbox_probe_env_is_opt_in() {
        assert!(!parse_video_toolbox_probe_enabled(None));
        assert!(!parse_video_toolbox_probe_enabled(Some("")));
        assert!(!parse_video_toolbox_probe_enabled(Some("0")));
        assert!(!parse_video_toolbox_probe_enabled(Some("false")));
        assert!(parse_video_toolbox_probe_enabled(Some("1")));
        assert!(parse_video_toolbox_probe_enabled(Some("true")));
        assert!(parse_video_toolbox_probe_enabled(Some(" yes ")));
        assert!(parse_video_toolbox_probe_enabled(Some("ON")));
    }

    #[test]
    fn bridge_frame_with_no_compositor_frame_is_synthetic_fallback() {
        assert_eq!(
            classify_bridge_frame(Some(4), None),
            BridgeFrameSource::SyntheticFallback
        );
        assert_eq!(
            classify_bridge_frame(None, None),
            BridgeFrameSource::SyntheticFallback
        );
    }

    #[test]
    fn bridge_frame_with_unchanged_sequence_is_a_repeat() {
        assert_eq!(
            classify_bridge_frame(Some(7), Some(7)),
            BridgeFrameSource::Repeated
        );
    }

    #[test]
    fn bridge_frame_with_advancing_or_first_sequence_is_fresh() {
        assert_eq!(
            classify_bridge_frame(Some(7), Some(8)),
            BridgeFrameSource::Fresh
        );
        assert_eq!(
            classify_bridge_frame(None, Some(1)),
            BridgeFrameSource::Fresh
        );
    }

    #[test]
    fn videotoolbox_bridge_keeps_bounded_fresh_frame_grace() {
        let frame_interval = Duration::from_millis(33);
        let normal_grace = videotoolbox_fresh_frame_grace(frame_interval);

        assert_eq!(normal_grace, Duration::from_millis(29));
        assert_eq!(
            compositor_frame_wait_budget(
                EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
                0,
                frame_interval
            ),
            normal_grace
        );
        assert_eq!(
            compositor_frame_wait_budget(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
                0,
                frame_interval
            ),
            normal_grace
        );
        assert_eq!(
            compositor_frame_wait_budget(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
                1,
                frame_interval
            ),
            normal_grace
        );
        assert_eq!(
            compositor_frame_wait_budget(
                EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
                1,
                frame_interval
            ),
            normal_grace
        );
    }

    #[test]
    fn raw_bridge_keeps_fresh_frame_wait_budget() {
        let frame_interval = Duration::from_millis(33);

        assert_eq!(
            compositor_frame_wait_budget(EncoderBridgeVideoOutput::RawYuv420p, 0, frame_interval),
            frame_interval
        );
        assert_eq!(
            compositor_frame_wait_budget(EncoderBridgeVideoOutput::RawYuv420p, 1, frame_interval),
            frame_interval + frame_interval
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_config_maps_4k30_recording_profile_to_realtime_h264_settings() {
        let config = VideoToolboxBridgeEncoderConfig::from_recording_profile(
            3840,
            2160,
            30,
            Some(30_000),
            false,
        );

        assert_eq!(config.width, 3840);
        assert_eq!(config.height, 2160);
        assert_eq!(config.expected_frame_rate, 30);
        assert_eq!(config.max_key_frame_interval, 60);
        assert_eq!(config.average_bit_rate_bps, Some(30_000_000));
        // Record-only 4K encodes for quality, not for a live leg's deadline.
        assert!(!config.low_latency);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_config_maps_4k60_recording_profile_to_two_second_keyframes() {
        let config = VideoToolboxBridgeEncoderConfig::from_recording_profile(
            3840,
            2160,
            60,
            Some(50_000),
            true,
        );

        assert_eq!(config.expected_frame_rate, 60);
        assert_eq!(config.max_key_frame_interval, 120);
        assert_eq!(config.average_bit_rate_bps, Some(50_000_000));
        assert!(config.low_latency);
    }

    #[test]
    fn first_bridge_tick_consumes_ready_compositor_frame() {
        let width = 64;
        let height = 36;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let expected = vec![42; raw_yuv420p_len(width, height).unwrap()];
        let captured_at = Instant::now()
            .checked_sub(Duration::from_millis(80))
            .unwrap_or_else(Instant::now);
        let published = {
            let mut store = frame_store.lock().unwrap();
            let mut buffer = store.checkout_buffer(expected.len());
            buffer.copy_from_slice(&expected);
            store.publish(
                11,
                width,
                height,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                captured_at,
                buffer,
            )
        };

        let fed =
            next_raw_compositor_frame(Some(&frame_store), None, Duration::ZERO, expected.len())
                .expect("ready compositor frame");

        assert!(CompositorFrameHandle::ptr_eq(&fed.frame, &published));
        assert_eq!(fed.sequence, 11);
        assert_eq!(fed.captured_at, captured_at);
        assert!(fed.age_ms >= 80);
        assert!(!fed.has_metal_iosurface_target);
        assert!(!fed.has_metal_export_handle);
        assert_eq!(
            classify_bridge_frame(None, Some(fed.sequence)),
            BridgeFrameSource::Fresh
        );
        assert_eq!(fed.frame.bytes, expected);
    }

    #[test]
    fn copied_compositor_frame_reports_metal_target_candidate() {
        let width = 64;
        let height = 36;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let expected = vec![84; raw_yuv420p_len(width, height).unwrap()];
        let published = {
            let mut store = frame_store.lock().unwrap();
            let mut buffer = store.checkout_buffer(expected.len());
            buffer.copy_from_slice(&expected);
            store.publish(
                12,
                width,
                height,
                CompositorPixelFormat::yuv420p_with_metal_iosurface_target(width, height),
                Instant::now(),
                buffer,
            )
        };

        let fed =
            next_raw_compositor_frame(Some(&frame_store), None, Duration::ZERO, expected.len())
                .expect("ready compositor frame");

        assert!(CompositorFrameHandle::ptr_eq(&fed.frame, &published));
        assert_eq!(fed.sequence, 12);
        assert!(fed.has_metal_iosurface_target);
        assert!(!fed.has_metal_export_handle);
        assert_eq!(fed.frame.bytes, expected);
    }

    #[test]
    fn next_compositor_frame_reports_metadata_without_yuv_copy_buffer() {
        let width = 64;
        let height = 36;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        {
            let mut store = frame_store.lock().unwrap();
            let buffer = store.checkout_buffer(raw_yuv420p_len(width, height).unwrap());
            store.publish(
                14,
                width,
                height,
                CompositorPixelFormat::yuv420p_with_metal_iosurface_target(width, height),
                Instant::now(),
                buffer,
            );
        }

        let fed = next_compositor_frame(Some(&frame_store), None, Duration::ZERO)
            .expect("ready compositor frame");

        assert_eq!(fed.sequence, 14);
        assert!(fed.has_metal_iosurface_target);
        assert!(!fed.has_metal_export_handle);
        assert_eq!(
            fed.frame.bytes.len(),
            raw_yuv420p_len(width, height).unwrap()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn copied_compositor_frame_retains_metal_target_handle_or_skips() {
        let Some(mut compositor) = MetalSceneCompositor::new() else {
            eprintln!("skipping: no Metal device available in this environment");
            return;
        };
        let width = 64;
        let height = 64;
        let sources = [GpuSource {
            kind: GpuSourceKind::Image,
            bgra: &[0, 64, 255, 255],
            content_key: None,
            iosurface: None,
            pixel_buffer: None,
            texture: None,
            width: 1,
            height: 1,
            dest: [0.0, 0.0, 1.0, 1.0],
            crop: [0.0; 4],
            mirror: false,
            mask: crate::metal_compositor::SourceMask::None,
            blend: false,
            chroma_key: None,
            camera_look: None,
            corners: None,
            sampler: crate::metal_compositor::GpuSourceSampler::Scene,
            opacity: 1.0,
        }];
        compositor
            .compose_bgra(
                width as usize,
                height as usize,
                [0.0, 0.0, 0.0, 1.0],
                &sources,
            )
            .expect("compose retained Metal target");
        let Some(target) = compositor.latest_target_pixel_buffer() else {
            eprintln!("skipping: IOSurface-backed Metal target unavailable");
            return;
        };
        if !target.has_iosurface() {
            eprintln!("skipping: retained Metal target is not IOSurface-backed");
            return;
        }

        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let expected = vec![21; raw_yuv420p_len(width, height).unwrap()];
        let published = {
            let mut store = frame_store.lock().unwrap();
            let mut buffer = store.checkout_buffer(expected.len());
            buffer.copy_from_slice(&expected);
            store.publish_with_metadata(
                13,
                width,
                height,
                CompositorPixelFormat::yuv420p_with_metal_iosurface_target(width, height),
                CompositorFrameExportHandle::metal_target(target),
                Instant::now(),
                buffer,
            )
        };

        let fed =
            next_raw_compositor_frame(Some(&frame_store), None, Duration::ZERO, expected.len())
                .expect("ready compositor frame");

        assert!(CompositorFrameHandle::ptr_eq(&fed.frame, &published));
        assert_eq!(fed.sequence, 13);
        assert!(fed.has_metal_iosurface_target);
        assert!(fed.has_metal_export_handle);
        assert!(fed.metal_target.is_some());
        assert_eq!(fed.frame.bytes, expected);
    }

    // The wait returns the moment the fresh sequence lands, so a passing run
    // never spends this budget. It only has to outlast a loaded runner that
    // starves the publisher thread: a full Windows suite once missed 50 ms.
    // The tests after the wait budget prove the wait stays bounded.
    const FRESH_SEQUENCE_TEST_WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn bridge_waits_for_fresh_compositor_sequence_before_repeating() {
        let width = 8;
        let height = 8;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let first = vec![1; raw_yuv420p_len(width, height).unwrap()];
        let second = vec![2; first.len()];
        let _first = publish_test_compositor_frame(&frame_store, 11, width, height, &first);

        let publisher = {
            let frame_store = Arc::clone(&frame_store);
            let second = second.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(5));
                let _ = publish_test_compositor_frame(&frame_store, 12, width, height, &second);
            })
        };

        let fed = next_raw_compositor_frame(
            Some(&frame_store),
            Some(11),
            FRESH_SEQUENCE_TEST_WAIT,
            first.len(),
        )
        .expect("fresh compositor frame");
        publisher.join().expect("publisher");
        let latest = frame_store.lock().unwrap().latest().expect("latest frame");

        assert_eq!(fed.sequence, 12);
        assert!(CompositorFrameHandle::ptr_eq(&fed.frame, &latest));
        assert_eq!(fed.frame.bytes, second);
    }

    #[test]
    fn bridge_reuses_latest_compositor_sequence_after_wait_budget() {
        let width = 8;
        let height = 8;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let expected = vec![3; raw_yuv420p_len(width, height).unwrap()];
        let published = publish_test_compositor_frame(&frame_store, 11, width, height, &expected);

        let fed = next_raw_compositor_frame(
            Some(&frame_store),
            Some(11),
            Duration::from_millis(1),
            expected.len(),
        )
        .expect("latest compositor frame");

        assert_eq!(fed.sequence, 11);
        assert!(CompositorFrameHandle::ptr_eq(&fed.frame, &published));
        assert_eq!(fed.frame.bytes, expected);
    }

    #[test]
    fn videotoolbox_bridge_waits_bounded_for_fresh_compositor_sequence() {
        let width = 8;
        let height = 8;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let _ = publish_test_compositor_frame(
            &frame_store,
            21,
            width,
            height,
            &vec![5; raw_yuv420p_len(width, height).unwrap()],
        );

        let publisher = {
            let frame_store = Arc::clone(&frame_store);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(5));
                let _ = publish_test_compositor_frame(
                    &frame_store,
                    22,
                    width,
                    height,
                    &vec![6; raw_yuv420p_len(width, height).unwrap()],
                );
            })
        };
        let fed = next_compositor_frame(Some(&frame_store), Some(21), FRESH_SEQUENCE_TEST_WAIT)
            .expect("fresh compositor frame");
        publisher.join().expect("publisher");

        assert_eq!(fed.sequence, 22);
    }

    #[test]
    fn videotoolbox_bridge_reuses_latest_compositor_sequence_after_wait_budget() {
        let width = 8;
        let height = 8;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let _ = publish_test_compositor_frame(
            &frame_store,
            21,
            width,
            height,
            &vec![5; raw_yuv420p_len(width, height).unwrap()],
        );

        let fed = next_compositor_frame(Some(&frame_store), Some(21), Duration::from_millis(1))
            .expect("latest compositor frame");

        assert_eq!(fed.sequence, 21);
        assert_eq!(
            classify_bridge_frame(Some(21), Some(fed.sequence)),
            BridgeFrameSource::Repeated
        );
    }

    #[test]
    fn source_iso_barrier_retains_content_and_native_capture_epoch() {
        let make_store = || Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        let primary = make_store();
        let camera = make_store();
        let presented = Instant::now();
        let captured = presented - Duration::from_millis(72);
        for store in [&primary, &camera] {
            store.lock().unwrap().publish_with_metadata(
                7,
                4,
                4,
                CompositorPixelFormat::yuv420p_cpu_buffer(),
                crate::compositor::CompositorFrameExportHandle::default()
                    .with_presentation_time(presented),
                captured,
                vec![42; 24],
            );
        }
        let barrier = RecordingStartBarrier::new(2, Some(primary.clone()), 30, 0, None);
        let epoch = Arc::new(SessionEpoch::new());
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std_mpsc::channel();
        let worker_barrier = barrier.clone();
        let worker_epoch = epoch.clone();
        let worker_stop = stop.clone();
        let worker = std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            worker_barrier.prepared(Some(primary), &worker_epoch, &worker_stop)
        });
        ready_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let camera_result = barrier.prepared(Some(camera.clone()), &epoch, &stop);
        let primary_result = worker.join().unwrap();
        let (camera_at, camera_frame) = camera_result.unwrap();
        let (primary_at, primary_frame) = primary_result.unwrap();
        assert_eq!(camera_at, primary_at);
        assert_eq!(epoch.get(), Some(&captured));
        publish_test_compositor_frame(&camera, 8, 4, 4, &[99; 24]);
        assert_eq!(camera_frame.unwrap().sequence, 7);
        assert_eq!(primary_frame.unwrap().sequence, 7);
    }

    /// W135: on every busy Mac the Screen and Camera files ended after 1 to 8
    /// pictures, because one encoder paused for about 100 ms at the start. The
    /// take's own start barrier must let it catch up.
    #[test]
    fn source_iso_take_survives_one_encoder_pausing_at_its_start() {
        let primary = Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        let leg = crate::compositor::SourceIsoCameraLeg {
            camera_id: "camera:1".into(),
            size: (4, 4),
        };
        let iso = CompositorSourceIsoFrameStores::new(true, vec![leg]);
        let (screen, camera) = (iso.screen.clone(), iso.cameras[0].store.clone());
        let batches = iso.batches.clone();
        let _barrier = RecordingStartBarrier::new(3, Some(primary.clone()), 30, 0, Some(iso));
        let at = Instant::now();
        let clock = |index: u64, now: Instant| {
            IsoCompositorContentClock::for_tick(at, index + 1, 30, now, true, now)
        };
        let read = |role: usize, index: u64| {
            let now = Instant::now();
            let member = IsoBatchMember {
                store: batches.clone(),
                role,
            };
            poll_iso_completed_batch(
                &member,
                index,
                clock(index, now),
                &AtomicBool::new(false),
                |_| now,
            )
            .map(|frame| frame.map(|frame| frame.sequence))
        };
        let roles = [
            source_iso_batch::COMBINED,
            source_iso_batch::SCREEN,
            source_iso_batch::CAMERA,
        ];
        for index in 0..=4 {
            let frames = [&primary, &screen, &camera].map(|store| {
                publish_test_compositor_frame(store, index + 1, 4, 4, &[0; 24]);
                store.lock().unwrap().latest()
            });
            let frames = std::array::from_fn(|role| frames.get(role).cloned().flatten());
            assert!(batches.publish(batches.membership(), index + 1, frames));
            for role in roles {
                // The Camera encoder stands still after its first picture.
                if role != source_iso_batch::CAMERA || index == 0 {
                    assert_eq!(read(role, index), Ok(Some(index + 1)));
                }
            }
        }
        for index in 1..=4 {
            let sequence = read(source_iso_batch::CAMERA, index);
            assert!(
                matches!(sequence, Ok(Some(4 | 5))),
                "the Camera file ended at picture {index}: {sequence:?}"
            );
        }
        assert_eq!(batches.membership().active[..3], [true; 3]);
        assert_eq!(batches.shed_frames(source_iso_batch::SCREEN), None);
    }

    /// Plan 279 M7: a computer that runs three encoders at once keeps the
    /// Screen file and the first camera's; the take starts without the others.
    #[test]
    fn only_a_further_cameras_file_goes_without_an_encoder() {
        const LIMIT: &str = "no encoder: The type is unsupported. (0xC00D6D76)";
        let make_store = || Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        let leg = |number| crate::compositor::SourceIsoCameraLeg {
            camera_id: format!("camera:{number}"),
            size: (4, 4),
        };
        let combined = make_store();
        let iso = CompositorSourceIsoFrameStores::new(true, vec![leg(1), leg(2), leg(3)]);
        let stores = [combined.clone(), iso.screen.clone()]
            .into_iter()
            .chain(iso.cameras.iter().map(|camera| camera.store.clone()))
            .collect::<Vec<_>>();
        for store in &stores {
            publish_test_compositor_frame(store, 7, 4, 4, &[42; 24]);
        }
        let membership = iso.batches.membership();
        assert!(iso.batches.publish(
            membership,
            7,
            std::array::from_fn(|role| stores.get(role)?.lock().unwrap().latest()),
        ));
        let barrier = RecordingStartBarrier::new(5, Some(combined), 30, 0, Some(iso.clone()));
        let epoch = Arc::new(SessionEpoch::new());
        let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // The cameras' threads first: the order they start in must not matter.
        let workers: Vec<_> = stores
            .iter()
            .rev()
            .map(|store| {
                let (barrier, epoch) = (barrier.clone(), epoch.clone());
                let (running, store) = (running.clone(), store.clone());
                std::thread::spawn(move || -> Result<u64> {
                    let stop = AtomicBool::new(false);
                    let member = barrier.member_for(Some(&store));
                    barrier.open_encoder(member.as_ref(), &stop, || {
                        std::thread::sleep(Duration::from_millis(20));
                        let before = running.fetch_add(1, Ordering::SeqCst);
                        anyhow::ensure!(before < 3, LIMIT);
                        Ok(())
                    })?;
                    let (_, frame) = barrier.prepared(Some(store), &epoch, &stop)?;
                    Ok(frame.context("a first frame")?.sequence)
                })
            })
            .collect();
        let mut started: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap().ok())
            .collect();
        started.reverse();
        assert_eq!(started, [Some(7), Some(7), Some(7), None, None]);
        assert!(epoch.get().is_some());
        let active = iso.batches.membership().active;
        assert_eq!(active, [true, true, true, false, false, false]);
        assert!(iso.batches.refused(source_iso_batch::CAMERA + 1));
        assert!(!iso.batches.refused(source_iso_batch::CAMERA));
        // It never recorded, so it is no shed.
        assert_eq!(iso.batches.shed_frames(source_iso_batch::CAMERA + 1), None);
    }

    /// A leg that can't start ends the wait of the others at once, with its own
    /// words, wherever it is in the order.
    #[test]
    fn a_leg_that_cannot_start_ends_the_wait_of_the_others() {
        let make_store = || Arc::new(StdMutex::new(crate::frame_store::FrameStore::new(2)));
        let leg = |number| crate::compositor::SourceIsoCameraLeg {
            camera_id: format!("camera:{number}"),
            size: (4, 4),
        };
        for failing in 0..4 {
            let combined = make_store();
            let iso = CompositorSourceIsoFrameStores::new(true, vec![leg(1), leg(2)]);
            let stores = [combined.clone(), iso.screen.clone()]
                .into_iter()
                .chain(iso.cameras.iter().map(|camera| camera.store.clone()));
            let barrier = RecordingStartBarrier::new(4, Some(combined), 30, 0, Some(iso.clone()));
            let started_at = Instant::now();
            let workers: Vec<_> = stores
                .enumerate()
                .map(|(place, store)| {
                    let barrier = barrier.clone();
                    std::thread::spawn(move || -> Result<()> {
                        let stop = AtomicBool::new(false);
                        let member = barrier.member_for(Some(&store));
                        barrier.open_encoder(member.as_ref(), &stop, || {
                            anyhow::ensure!(place != failing, "the driver is gone");
                            Ok(())
                        })?;
                        barrier.prepared(Some(store), &Arc::new(SessionEpoch::new()), &stop)?;
                        Ok(())
                    })
                })
                .collect();
            for worker in workers {
                let error = worker.join().unwrap().expect_err("the take cannot start");
                assert_eq!(error.to_string(), "the driver is gone");
            }
            assert!(started_at.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn compositor_presentation_time_survives_encoder_frame_handoff() {
        let store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let presentation = Instant::now();
        let content = presentation - Duration::from_secs(30);
        store.lock().unwrap().publish_with_metadata(
            1,
            4,
            4,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            crate::compositor::CompositorFrameExportHandle::default()
                .with_presentation_time(presentation),
            content,
            vec![0; 24],
        );
        let fed = latest_compositor_frame(Some(&store)).unwrap();
        assert_eq!(fed.captured_at, content);
        assert!(fed.age_ms >= 30_000);
        assert_eq!(fed.frame.metadata.presentation_at(), Some(presentation));
    }

    fn iso_clock_test_frame(
        sequence: u64,
        captured_at: Instant,
        presented_at: Instant,
    ) -> FedCompositorFrame {
        let store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        store.lock().unwrap().publish_with_metadata(
            sequence,
            4,
            4,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            crate::compositor::CompositorFrameExportHandle::default()
                .with_presentation_time(presented_at),
            captured_at,
            vec![0; 24],
        );
        latest_compositor_frame(Some(&store)).unwrap()
    }

    #[test]
    fn source_iso_content_clock_realigns_after_a_newer_but_held_tick() {
        for fps in [30, 60] {
            let epoch = Instant::now();
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            let desired = epoch + Duration::from_secs_f64(3.0 / f64::from(fps));
            let clock = IsoCompositorContentClock::for_tick(
                epoch,
                4,
                fps,
                desired + interval,
                false,
                desired,
            );
            assert_eq!(
                clock.content_at, desired,
                "incremented sequence4 represents PTS index3"
            );
            assert_eq!(
                clock.wait_until,
                desired + interval - VIDEOTOOLBOX_FRESH_FRAME_HEADROOM
            );
            // Seq4 is newer than previously encoded seq3, but content is one
            // tick late. Sequence-only selection would immediately accept it.
            let stale = iso_clock_test_frame(4, desired - interval, desired - interval);
            let current = iso_clock_test_frame(5, desired, desired);
            let mut polls = 0;
            let selected = poll_iso_compositor_frame(clock, &AtomicBool::new(false), |wait| {
                assert_eq!(
                    wait,
                    if polls == 0 {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(2)
                    }
                );
                polls += 1;
                (
                    desired + Duration::from_millis((polls - 1) * 2),
                    Some(if polls < 3 {
                        stale.clone()
                    } else {
                        current.clone()
                    }),
                )
            })
            .unwrap();
            assert_eq!(polls, 3);
            assert_eq!(selected.sequence, 5);
            // The next CFR index uses the original origin, not late arrival.
            let next = IsoCompositorContentClock::for_tick(
                epoch,
                5,
                fps,
                desired + interval * 2,
                false,
                desired + interval,
            );
            assert_eq!(
                next.content_at,
                epoch + Duration::from_secs_f64(4.0 / f64::from(fps))
            );
            let selected = poll_iso_compositor_frame(next, &AtomicBool::new(false), |wait| {
                assert!(wait.is_zero());
                (
                    next.content_at,
                    Some(iso_clock_test_frame(6, next.content_at, next.content_at)),
                )
            })
            .unwrap();
            assert_eq!(selected.sequence, 6);
            let first =
                IsoCompositorContentClock::for_tick(epoch, 1, fps, epoch + interval, false, epoch);
            assert_eq!(first.content_at, epoch);
            let late = IsoCompositorContentClock::for_tick(
                epoch,
                4,
                fps,
                desired + interval,
                true,
                desired,
            );
            assert_eq!(
                late.wait_until, desired,
                "late ticks keep zero fresh-frame wait"
            );
        }
    }

    #[test]
    fn source_iso_content_clock_preserves_native_latency_and_held_presentation() {
        let content = Instant::now();
        let interval = Duration::from_secs_f64(1.0 / 30.0);
        let clock = IsoCompositorContentClock {
            content_at: content,
            frame_interval: interval,
            wait_until: content + Duration::from_millis(100),
        };
        for frame in [
            iso_clock_test_frame(1, content, content + Duration::from_millis(72)),
            iso_clock_test_frame(2, content - Duration::from_secs(30), content + interval / 2),
        ] {
            let selected = poll_iso_compositor_frame(clock, &AtomicBool::new(false), |wait| {
                assert!(
                    wait.is_zero(),
                    "calibrated current content needs no extra wait"
                );
                (content + Duration::from_millis(72), Some(frame.clone()))
            })
            .unwrap();
            assert_eq!(selected.sequence, frame.sequence);
        }
    }

    #[test]
    fn source_iso_content_clock_bounds_stalls_and_stop_without_rejuvenating_frames() {
        let now = Instant::now();
        let clock = IsoCompositorContentClock {
            content_at: now,
            frame_interval: Duration::from_secs_f64(1.0 / 60.0),
            wait_until: now + Duration::from_millis(5),
        };
        let held = iso_clock_test_frame(
            1,
            now - Duration::from_secs(30),
            now - Duration::from_secs(1),
        );
        let mut elapsed = Duration::ZERO;
        let mut polls = 0;
        let selected = poll_iso_compositor_frame(clock, &AtomicBool::new(false), |wait| {
            elapsed += wait;
            polls += 1;
            (now + elapsed, Some(held.clone()))
        })
        .unwrap();
        assert_eq!(elapsed, Duration::from_millis(5));
        assert_eq!(polls, 4);
        assert_eq!(selected.captured_at, held.captured_at);
        for (stop, at) in [(true, now), (false, clock.wait_until)] {
            let mut polls = 0;
            poll_iso_compositor_frame(clock, &AtomicBool::new(stop), |wait| {
                assert!(wait.is_zero());
                polls += 1;
                (at, Some(held.clone()))
            });
            assert_eq!(polls, 1, "Stop and an overdue tick must never add a wait");
        }
    }

    #[test]
    fn recording_epoch_keeps_live_latency_and_presents_held_content_as_current() {
        let presented = Instant::now();
        let tick = Duration::from_secs_f64(1.0 / 30.0);
        // Live camera/screen content: the calibrated capture-time epoch stands.
        for latency_ms in [0, 16, 40, 72, 100] {
            let content = presented - Duration::from_millis(latency_ms);
            assert_eq!(recording_epoch(content, presented, tick), content);
        }
        // Held static pixels: current at presentation, as a change would be
        // after waiting half a tick. 8,849 ms is the 0.9.119 incident's age.
        for age_ms in [101, 2_000, 8_849, 30_000] {
            let content = presented - Duration::from_millis(age_ms);
            assert_eq!(
                recording_epoch(content, presented, tick),
                presented - tick / 2
            );
        }
        let tick_60 = Duration::from_secs_f64(1.0 / 60.0);
        assert_eq!(
            recording_epoch(presented - Duration::from_secs(9), presented, tick_60),
            presented - tick_60 / 2
        );
        // A frame stamped after its composition start is not moved earlier.
        let later = presented + Duration::from_millis(3);
        assert_eq!(recording_epoch(later, presented, tick), later);
    }

    #[test]
    fn a_raw_recordings_sound_starts_with_its_first_picture() {
        let ms = Duration::from_millis;
        let tick = ms(40);
        let start = Instant::now() + ms(1_000);
        // However long FFmpeg took to open, and wherever its clock's frames are
        // between the compositor's: from the moment the first one is shown.
        for stamped in (0..400).map(|step| start + ms(step)) {
            let (epoch, first_tick_at, repeats) =
                raw_prime_timing(Some((start - ms(30), start)), stamped, tick);
            let mut fed = 0;
            for n in 1..=100_u32 {
                // Every write a little late, the compositor early or late.
                let (late, jitter) = (ms(u64::from(n % 5)), ms(u64::from(n * 7 % 11)));
                let mut ticked = first_tick_at + tick * (n - 1) + late;
                // Its frames come up to 5 ms early or late.
                let shown = (ticked + ms(5)).saturating_duration_since(start + jitter);
                let mut picture = (shown.as_nanos() / tick.as_nanos()) as u32;
                // `next_compositor_frame` waits for one it has not fed yet.
                if picture == fed && !(n == 1 && repeats) {
                    picture += 1;
                    ticked = start + tick * picture;
                }
                fed = picture;
                let stamp = ((ticked + tick / 2).duration_since(stamped).as_nanos()
                    / tick.as_nanos()) as u32;
                assert_eq!(stamp, n, "FFmpeg's time, in frames");
                let captured = start - ms(30) + tick * picture;
                assert_eq!(captured.duration_since(epoch), tick * n, "its sound");
            }
        }
        // A screen still for seconds is current when the compositor shows it.
        let still = Some((start - ms(9_000), start));
        assert_eq!(
            raw_prime_timing(still, start, tick),
            (start - ms(60), start + ms(25), true)
        );
        // A synthetic frame has no age.
        assert_eq!(
            raw_prime_timing(None, start, tick),
            (start, start + tick, false)
        );
    }

    #[test]
    fn a_takes_first_raw_frame_ends_on_ffmpegs_clock() {
        let clock = RawVideoClock::new(30);
        // As FFmpeg counts: microseconds since 1970, times 30.
        let boundary = Duration::from_secs(1_798_000_000) + Duration::from_nanos(33_333_334);
        assert_eq!(clock.since_boundary(boundary).as_micros(), 0);
        let later = clock.since_boundary(boundary + Duration::from_millis(20));
        assert_eq!(later.as_millis(), 20);

        let written = Arc::new(StdMutex::new(Vec::new()));
        struct Sink(Arc<StdMutex<Vec<(Instant, usize)>>>);
        impl StdWrite for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().push((Instant::now(), bytes.len()));
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (frames, frame_rx) = std_mpsc::channel();
        let (result_tx, results) = std_mpsc::sync_channel(2);
        let mut first = QueuedRawVideoFrame::synthetic(vec![1; 8]);
        first.ends_on = Some(clock.clone());
        frames.send(first).unwrap();
        frames
            .send(QueuedRawVideoFrame::synthetic(vec![2; 8]))
            .unwrap();
        drop(frames);
        run_raw_video_fifo_writer_loop(
            Sink(written.clone()),
            frame_rx,
            result_tx,
            Arc::default(),
            Arc::default(),
            EncoderBridgeOutputRole::Recording,
        );
        assert_eq!(results.iter().count(), 2);
        let written = written.lock().unwrap();
        let sizes: Vec<_> = written.iter().map(|(_, size)| *size).collect();
        assert_eq!(sizes, [7, 1, 8], "only the first frame waits");
        let stamped_at = *clock.stamped_at.get().unwrap();
        let since = clock.since_boundary_now();
        let whole = (stamped_at.elapsed().saturating_sub(since)).as_secs_f64() * 30.0;
        assert!((whole - whole.round()).abs() < 0.1, "{whole} frames");
        assert!(written[1].0 >= written[0].0);
    }

    #[test]
    fn encoded_bridge_consumes_startup_validated_frame_without_waiting() {
        let width = 8;
        let height = 8;
        let frame_store = Arc::new(std::sync::Mutex::new(crate::frame_store::FrameStore::new(
            2,
        )));
        let _ = publish_test_compositor_frame(
            &frame_store,
            31,
            width,
            height,
            &vec![7; raw_yuv420p_len(width, height).unwrap()],
        );

        assert_eq!(
            initial_bridge_wait_sequence(EncoderBridgeVideoOutput::RawYuv420p, Some(&frame_store)),
            Some(31)
        );
        assert_eq!(
            initial_bridge_wait_sequence(
                EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
                Some(&frame_store)
            ),
            None
        );
        assert_eq!(
            initial_bridge_wait_sequence(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
                Some(&frame_store)
            ),
            None
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mpeg_ts_pipe_writer_coalesces_access_unit_to_single_fifo_write() {
        let mut pipe_writer = VideoToolboxH264PipeWriter::for_output(
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
        );
        let frame = VideoToolboxH264AnnexBFrame {
            timing: VideoToolboxFrameTiming::new(1, 30, 1, 30),
            bytes: vec![0x55; 600],
            nal_types: vec![5],
            is_idr: true,
        };
        let mut sink = CountingSink::default();

        pipe_writer
            .write_frame(&mut sink, &frame)
            .expect("write MPEG-TS frame");

        assert_eq!(sink.write_calls, 1);
        assert_eq!(sink.bytes.len() % 188, 0);
        assert!(sink.bytes.len() > frame.bytes.len());
        assert_eq!(sink.bytes[0], 0x47);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mpeg_ts_pipe_writer_preserves_intentional_pre_encode_pts_gaps() {
        let mut pipe_writer = VideoToolboxH264PipeWriter::for_output(
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
        );
        let mut sink = CountingSink::default();
        for frame_index in [0, 3] {
            pipe_writer
                .write_frame(
                    &mut sink,
                    &VideoToolboxH264AnnexBFrame {
                        timing: VideoToolboxFrameTiming::new(frame_index, 30, 1, 30),
                        bytes: vec![0x55; 64],
                        nal_types: vec![1],
                        is_idr: false,
                    },
                )
                .expect("write MPEG-TS frame");
        }

        let pts = sink
            .bytes
            .chunks_exact(188)
            .filter(|packet| {
                let pid = (u16::from(packet[1] & 0x1f) << 8) | u16::from(packet[2]);
                pid == 0x0101 && packet[1] & 0x40 != 0
            })
            .filter_map(|packet| {
                let payload = match (packet[3] >> 4) & 0x03 {
                    1 => &packet[4..],
                    3 => &packet[5 + usize::from(packet[4])..],
                    _ => return None,
                };
                (payload.len() >= 14 && payload.starts_with(&[0x00, 0x00, 0x01, 0xe0]))
                    .then(|| decode_test_pts(&payload[9..14]))
            })
            .collect::<Vec<_>>();

        // Stream coalescing advances the bridge tick/VideoToolbox timing while
        // skipping only the pre-encode submission. MPEG-TS therefore carries a
        // wall-true 100ms gap instead of compressing three ticks into one.
        assert_eq!(pts, vec![0, 9_000]);
    }

    /// 2026-11-28: takes of the Annex-B output (`videotoolbox-h264`) carried
    /// 61-155 near-zero inter-frame deltas (runs of 2-18 frames on one stamp)
    /// while the MPEG-TS takes of the same scene carried none. Neither writer
    /// reads a clock, so "delivery in a burst" is simply "written back to
    /// back": what differs is whether each access unit carries its own PTS.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_delivery_burst_keeps_regular_pts_in_mpeg_ts_and_leaves_annex_b_nothing_to_stamp_with() {
        let frames = (0..30)
            .map(|frame_index| VideoToolboxH264AnnexBFrame {
                timing: VideoToolboxFrameTiming::new(frame_index, 30, 1, 30),
                bytes: vec![0x55; 64],
                nal_types: vec![1],
                is_idr: false,
            })
            .collect::<Vec<_>>();

        // MPEG-TS: thirty frames written with no time between them still carry
        // VideoToolbox's own PTS, one 30 fps tick (3000 ticks of 90 kHz) apart.
        let mut mpeg_ts = VideoToolboxH264PipeWriter::for_output(
            EncoderBridgeVideoOutput::VideoToolboxH264MpegTs,
        );
        let mut ts_sink = CountingSink::default();
        for frame in &frames {
            mpeg_ts
                .write_frame(&mut ts_sink, frame)
                .expect("write MPEG-TS frame");
        }
        let pts = ts_sink
            .bytes
            .chunks_exact(188)
            .filter(|packet| {
                let pid = (u16::from(packet[1] & 0x1f) << 8) | u16::from(packet[2]);
                pid == 0x0101 && packet[1] & 0x40 != 0
            })
            .filter_map(|packet| {
                let payload = match (packet[3] >> 4) & 0x03 {
                    1 => &packet[4..],
                    3 => &packet[5 + usize::from(packet[4])..],
                    _ => return None,
                };
                (payload.len() >= 14 && payload.starts_with(&[0x00, 0x00, 0x01, 0xe0]))
                    .then(|| decode_test_pts(&payload[9..14]))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            pts,
            (0..30)
                .map(|frame_index| frame_index * 3_000)
                .collect::<Vec<u64>>(),
            "a burst must not be able to put two frames on one stamp"
        );

        // Annex-B: the same frames reach the FIFO as bytes only. Their timing
        // is dropped, so a reader can only stamp them by when it reads them
        // (`-use_wallclock_as_timestamps 1`), and a burst is one stamp.
        let mut annex_b = VideoToolboxH264PipeWriter::for_output(
            EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
        );
        let mut annex_sink = CountingSink::default();
        for frame in &frames {
            annex_b
                .write_frame(&mut annex_sink, frame)
                .expect("write Annex-B frame");
        }
        assert_eq!(
            annex_sink.bytes,
            frames
                .iter()
                .flat_map(|frame| frame.bytes.iter().copied())
                .collect::<Vec<u8>>(),
            "the Annex-B writer adds no timestamps; that is why it is a diagnostic output only"
        );
    }

    #[cfg(target_os = "macos")]
    fn decode_test_pts(bytes: &[u8]) -> u64 {
        (u64::from((bytes[0] >> 1) & 0x07) << 30)
            | (u64::from(bytes[1]) << 22)
            | (u64::from((bytes[2] >> 1) & 0x7f) << 15)
            | (u64::from(bytes[3]) << 7)
            | u64::from((bytes[4] >> 1) & 0x7f)
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn videotoolbox_fifo_test_pause_is_disabled_for_missing_or_invalid_configuration() {
        for (after_frames, pause_ms) in [
            (None, None),
            (Some("60"), None),
            (None, Some("350")),
            (Some(""), Some("350")),
            (Some("sixty"), Some("350")),
            (Some("60"), Some("")),
            (Some("60"), Some("0")),
            (Some("60"), Some("-1")),
        ] {
            assert!(
                parse_video_toolbox_fifo_test_pause(
                    EncoderBridgeOutputRole::Recording,
                    after_frames,
                    pause_ms,
                    None,
                )
                .is_none(),
                "invalid pause configuration must remain disabled"
            );
        }
        assert!(
            parse_video_toolbox_fifo_test_pause(
                EncoderBridgeOutputRole::Stream,
                Some("60"),
                Some("350"),
                None,
            )
            .is_none(),
            "the recording-pressure hook must never pause the stream-only writer"
        );
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn videotoolbox_fifo_test_pause_parses_recording_and_shared_configuration() {
        for role in [
            EncoderBridgeOutputRole::Recording,
            EncoderBridgeOutputRole::Shared,
        ] {
            let pause =
                parse_video_toolbox_fifo_test_pause(role, Some(" 60 "), Some(" 350 "), None)
                    .expect("valid recording pressure hook");
            assert_eq!(pause.after_frames, 60);
            assert_eq!(pause.duration, Duration::from_millis(350));
        }
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn videotoolbox_fifo_test_pause_fires_once_before_the_selected_access_unit() {
        let mut pause = parse_video_toolbox_fifo_test_pause(
            EncoderBridgeOutputRole::Recording,
            Some("2"),
            Some("350"),
            None,
        )
        .expect("valid recording pressure hook");

        assert_eq!(pause.take_before_write(0), None);
        assert_eq!(pause.take_before_write(1), None);
        assert_eq!(pause.take_before_write(2), Some(Duration::from_millis(350)));
        assert_eq!(pause.take_before_write(2), None);
        assert_eq!(pause.take_before_write(3), None);
    }

    /// Plan 076: sustained pressure, one access unit of progress between
    /// pauses, so no single pause trips the 2 s no-progress watchdog.
    #[cfg(all(target_os = "macos", debug_assertions))]
    #[test]
    fn videotoolbox_fifo_test_pause_repeats_after_each_next_access_unit() {
        let mut pause = parse_video_toolbox_fifo_test_pause(
            EncoderBridgeOutputRole::Recording,
            Some("2"),
            Some("900"),
            Some("3"),
        )
        .expect("valid repeating pressure hook");
        let pause_ms = Some(Duration::from_millis(900));
        assert_eq!(pause.take_before_write(1), None);
        assert_eq!(pause.take_before_write(2), pause_ms);
        assert_eq!(pause.take_before_write(2), None, "one access unit first");
        assert_eq!(pause.take_before_write(3), pause_ms);
        assert_eq!(pause.take_before_write(4), pause_ms);
        assert_eq!(pause.take_before_write(5), None, "three in all");
        let clamped = parse_video_toolbox_fifo_test_pause(
            EncoderBridgeOutputRole::Recording,
            Some("0"),
            Some("10"),
            Some("500"),
        )
        .unwrap();
        assert_eq!(clamped.remaining, 20);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_writer_reports_written_frames() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(2);
        let (result_tx, result_rx) = std_mpsc::sync_channel(4);
        for frame_index in 0..2 {
            frame_tx
                .send(QueuedVideoToolboxFrame {
                    frame: VideoToolboxH264AnnexBFrame {
                        timing: VideoToolboxFrameTiming::new(frame_index, 30, 1, 30),
                        bytes: vec![0x44; 64],
                        nal_types: vec![1],
                        is_idr: false,
                    },
                })
                .expect("queue frame");
        }
        drop(frame_tx);

        run_video_toolbox_fifo_writer_loop(
            CountingSink::default(),
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(250),
            None,
        );

        let results = result_rx.try_iter().collect::<Vec<_>>();
        assert_eq!(results.len(), 2);
        for result in results {
            match result {
                VideoToolboxFifoWriterResult::FrameWritten {
                    encoded_bytes,
                    write_ms,
                } => {
                    assert_eq!(encoded_bytes, 64);
                    assert!(write_ms >= 0.0);
                }
                VideoToolboxFifoWriterResult::Error { message, .. } => {
                    panic!("unexpected FIFO writer error: {message}");
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_writer_writes_an_access_unit_older_than_the_queue_age_budget() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let bytes = vec![0x44; 64];
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: bytes.clone(),
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);
        // Model an access unit that has already waited behind transient
        // encoder/FIFO pressure for longer than the queue-health budget.
        thread::sleep(RECORDING_OUTPUT_QUEUE_MAX_AGE + Duration::from_millis(50));
        let sink = SharedCountingSink::default();

        run_video_toolbox_fifo_writer_loop(
            sink.clone(),
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            RECORDING_OUTPUT_QUEUE_MAX_AGE,
            None,
        );

        assert_eq!(
            sink.bytes(),
            bytes,
            "a late recording access unit must still be written completely"
        );
        assert!(matches!(
            result_rx.recv().expect("written frame result"),
            VideoToolboxFifoWriterResult::FrameWritten { .. }
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_write_stall_tolerance_is_not_the_queue_age_budget() {
        assert!(
            VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE > RECORDING_OUTPUT_QUEUE_MAX_AGE,
            "queue pressure must not become a FIFO liveness verdict"
        );
        // Plan 087: a starved reader is waited out; only a wedged one fails.
        assert_eq!(
            VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE,
            OUTPUT_WEDGED_TIMEOUT
        );
        assert!(VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE > FIFO_FRAME_WRITE_HARD_TIMEOUT);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_writer_finishes_in_flight_access_unit_after_stop() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let bytes = vec![0x44; 64];
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: bytes.clone(),
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);
        let stop = Arc::new(AtomicBool::new(true));
        let sink = SharedCountingSink::default();

        run_video_toolbox_fifo_writer_loop(
            sink.clone(),
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            stop,
            Duration::from_millis(250),
            None,
        );

        assert_eq!(sink.bytes(), bytes);
        assert!(matches!(
            result_rx.recv().expect("written frame result"),
            VideoToolboxFifoWriterResult::FrameWritten { .. }
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stalled_videotoolbox_fifo_writer_times_out_and_joins_without_detaching() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: vec![0x44; 64],
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);

        let started_at = Instant::now();
        run_video_toolbox_fifo_writer_loop(
            AlwaysWouldBlockSink,
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(20),
            None,
        );

        assert!(started_at.elapsed() < Duration::from_millis(500));
        let result = result_rx.recv().expect("terminal writer result");
        let VideoToolboxFifoWriterResult::Error {
            message,
            downstream_closed,
        } = result
        else {
            panic!("stalled writer must fail explicitly")
        };
        assert!(message.contains("complete-frame delivery budget"));
        // A timeout is a REAL failure, not a closed downstream — it must
        // still reach the terminal-failure funnel.
        assert!(!downstream_closed);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_writer_finishes_an_access_unit_while_the_sink_makes_progress() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        let bytes = vec![0x44; 8];
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: bytes.clone(),
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);
        let written = SharedCountingSink::default();

        run_video_toolbox_fifo_writer_loop(
            SlowProgressSink {
                written: written.clone(),
                chunk_size: 2,
                delay: Duration::from_millis(10),
            },
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(25),
            None,
        );

        assert_eq!(written.bytes(), bytes);
        assert!(matches!(
            result_rx.recv().expect("written frame result"),
            VideoToolboxFifoWriterResult::FrameWritten { .. }
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn videotoolbox_fifo_writer_classifies_a_closed_downstream() {
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: vec![0x44; 64],
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);

        struct BrokenPipeSink;
        impl StdWrite for BrokenPipeSink {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "EPIPE"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        run_video_toolbox_fifo_writer_loop(
            BrokenPipeSink,
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(250),
            None,
        );

        let result = result_rx.recv().expect("terminal writer result");
        let VideoToolboxFifoWriterResult::Error {
            downstream_closed, ..
        } = result
        else {
            panic!("EPIPE must surface as a writer error")
        };
        // FFmpeg going away is the process exit's story, not a bridge verdict.
        assert!(downstream_closed);
    }

    /// A reader that accepts nothing until `ready_at`: FFmpeg starved by a
    /// busy host, then running again.
    #[cfg(target_os = "macos")]
    struct StalledThenReadySink {
        ready_at: Instant,
        written: SharedCountingSink,
    }

    #[cfg(target_os = "macos")]
    impl StdWrite for StalledThenReadySink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if Instant::now() < self.ready_at {
                return Err(io::Error::from(io::ErrorKind::WouldBlock));
            }
            self.written.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Plan 087 regression: the 2026-10-01 stream died because FFmpeg read
    /// nothing for a little over two seconds. The writer now waits that out.
    #[cfg(target_os = "macos")]
    #[test]
    fn fifo_writer_outlasts_a_reader_stall_longer_than_the_old_two_second_limit() {
        let stall = Duration::from_millis(2_400);
        let (frame_tx, frame_rx) = std_mpsc::sync_channel(1);
        let (result_tx, result_rx) = std_mpsc::sync_channel(3);
        frame_tx
            .send(QueuedVideoToolboxFrame {
                frame: VideoToolboxH264AnnexBFrame {
                    timing: VideoToolboxFrameTiming::new(0, 30, 1, 30),
                    bytes: vec![0x44; 8],
                    nal_types: vec![1],
                    is_idr: false,
                },
            })
            .expect("queue frame");
        drop(frame_tx);
        let written = SharedCountingSink::default();
        run_video_toolbox_fifo_writer_loop(
            StalledThenReadySink {
                ready_at: Instant::now() + stall,
                written: written.clone(),
            },
            VideoToolboxH264PipeWriter::for_output(
                EncoderBridgeVideoOutput::VideoToolboxH264AnnexB,
            ),
            frame_rx,
            result_tx,
            Arc::new(AtomicBool::new(false)),
            VIDEOTOOLBOX_FIFO_WRITE_STALL_TOLERANCE,
            None,
        );
        let result = result_rx.recv().expect("writer result");
        assert!(
            matches!(result, VideoToolboxFifoWriterResult::FrameWritten { .. }),
            "the writer must wait out a {stall:?} stall: {result:?}"
        );
        assert_eq!(written.bytes(), vec![0x44; 8]);
    }

    struct AlwaysWouldBlockSink;

    impl StdWrite for AlwaysWouldBlockSink {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::WouldBlock))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct SharedCountingSink(Arc<std::sync::Mutex<Vec<u8>>>);

    impl SharedCountingSink {
        fn bytes(&self) -> Vec<u8> {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl StdWrite for SharedCountingSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct GatedFirstWriteSink {
        written: SharedCountingSink,
        first_write_started: Option<std_mpsc::SyncSender<()>>,
        release_first_write: std_mpsc::Receiver<()>,
    }

    impl StdWrite for GatedFirstWriteSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(started) = self.first_write_started.take() {
                started
                    .send(())
                    .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "test gate closed"))?;
                self.release_first_write
                    .recv_timeout(Duration::from_secs(1))
                    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "test gate timed out"))?;
            }
            self.written.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct StopAfterPartialWriteSink {
        written: SharedCountingSink,
        stop: Arc<AtomicBool>,
        first_write: bool,
    }

    struct SlowProgressSink {
        written: SharedCountingSink,
        chunk_size: usize,
        delay: Duration,
    }

    struct ProgressThenPauseSink {
        writes: usize,
        blocked: std::sync::mpsc::SyncSender<()>,
        release: std::sync::mpsc::Receiver<()>,
    }

    #[derive(Clone, Copy)]
    enum PipePressure {
        WouldBlock,
        ZeroWrite,
    }

    struct AlternatingBackpressureSink {
        written: usize,
        chunk_size: usize,
        pressure_next: bool,
        pressure: PipePressure,
    }

    impl StdWrite for AlternatingBackpressureSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.pressure_next {
                self.pressure_next = false;
                return match self.pressure {
                    PipePressure::WouldBlock => Err(io::Error::from(io::ErrorKind::WouldBlock)),
                    PipePressure::ZeroWrite => Ok(0),
                };
            }
            self.pressure_next = true;
            let written = bytes.len().min(self.chunk_size);
            self.written += written;
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl StdWrite for SlowProgressSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            thread::sleep(self.delay);
            let written = bytes.len().min(self.chunk_size);
            self.written
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(&bytes[..written]);
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl StdWrite for ProgressThenPauseSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.writes = self.writes.saturating_add(1);
            if self.writes == 2 {
                self.blocked.send(()).map_err(io::Error::other)?;
                self.release
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(io::Error::other)?;
            }
            Ok(bytes.len().min(1))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl StdWrite for StopAfterPartialWriteSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let written = if self.first_write {
                bytes.len().div_ceil(2)
            } else {
                bytes.len()
            };
            self.written
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(&bytes[..written]);
            if self.first_write {
                self.first_write = false;
                self.stop.store(true, Ordering::Relaxed);
            }
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[cfg(target_os = "macos")]
    #[derive(Default)]
    struct CountingSink {
        write_calls: usize,
        bytes: Vec<u8>,
    }

    #[cfg(target_os = "macos")]
    impl StdWrite for CountingSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.write_calls += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn publish_test_compositor_frame(
        frame_store: &CompositorFrameStore,
        sequence: u64,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) -> CompositorFrameHandle {
        let mut store = frame_store.lock().unwrap();
        let mut buffer = store.checkout_buffer(bytes.len());
        buffer.copy_from_slice(bytes);
        store.publish(
            sequence,
            width,
            height,
            CompositorPixelFormat::yuv420p_cpu_buffer(),
            Instant::now(),
            buffer,
        )
    }

    fn test_settings() -> EncoderBridgeSettings {
        EncoderBridgeSettings {
            ffmpeg_path: "ffmpeg".to_string(),
            output_path: PathBuf::from("/tmp/bridge.mp4"),
            width: 640,
            height: 360,
            fps: 30,
            duration_ms: 2_000,
            bitrate_kbps: 2_000,
        }
    }

    #[test]
    fn bridge_args_feed_raw_rgba_frames_into_ffmpeg() {
        let args = encoder_bridge_ffmpeg_args(&test_settings());

        assert!(args.contains(&"-f".to_string()));
        assert!(args.contains(&"rawvideo".to_string()));
        assert!(args.contains(&"-pix_fmt".to_string()));
        assert!(args.contains(&"rgba".to_string()));
        assert!(args.contains(&"-video_size".to_string()));
        assert!(args.contains(&"640x360".to_string()));
        assert!(args.contains(&"-framerate".to_string()));
        assert!(args.contains(&"30".to_string()));
        assert!(args.contains(&"pipe:0".to_string()));
        assert!(args.contains(&"-progress".to_string()));
        assert!(args.contains(&"pipe:2".to_string()));
    }

    #[test]
    fn synthetic_frame_renders_rgba_pixels_and_marker() {
        let frame = SyntheticMovingSource.render(1, 32, 24);
        let mut bytes = vec![0; raw_rgba_len(frame.width, frame.height).unwrap()];

        render_synthetic_rgba_frame(&frame, &mut bytes);

        assert_eq!(bytes.len(), 32 * 24 * 4);
        assert!(bytes.chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert!(
            bytes
                .chunks_exact(4)
                .any(|pixel| pixel[0] == 255 && pixel[1] == 240 && pixel[2] == 32)
        );
    }

    #[test]
    fn synthetic_recording_frame_renders_yuv420p_pixels_and_marker() {
        let frame = SyntheticMovingSource.render(1, 32, 24);
        let mut bytes = vec![0; raw_yuv420p_len(frame.width, frame.height).unwrap()];

        render_synthetic_yuv420p_frame(&frame, &mut bytes);

        let y_len = 32 * 24;
        let uv_len = 16 * 12;
        assert_eq!(bytes.len(), y_len + uv_len * 2);
        assert!(bytes[..y_len].contains(&235));
        assert!(bytes[y_len..y_len + uv_len].contains(&60));
    }

    #[test]
    fn progress_parser_reads_speed_fps_and_drops() {
        let progress =
            parse_encoder_progress_line("fps=29.95 speed=0.99x drop_frames=3").expect("progress");

        assert_eq!(progress.encoded_fps, Some(29.95));
        assert_eq!(progress.encoder_speed, Some(0.99));
        assert_eq!(progress.dropped_frames, Some(3));
    }

    #[test]
    fn progress_parser_rejects_non_finite_and_negative_floats() {
        for invalid in ["NaN", "inf", "-inf", "-0.01"] {
            assert_eq!(
                parse_stat_f64(&format!("fps={invalid}"), "fps="),
                None,
                "fps={invalid} must be rejected"
            );
            assert_eq!(
                parse_stat_f64(&format!("speed={invalid}x"), "speed="),
                None,
                "speed={invalid}x must be rejected"
            );
        }

        assert_eq!(parse_stat_f64("fps=0", "fps="), Some(0.0));
        assert_eq!(parse_stat_f64("speed=0x", "speed="), Some(0.0));
    }

    #[test]
    fn frame_count_rounds_up_to_cover_duration() {
        assert_eq!(frame_count(2_000, 30), 60);
        assert_eq!(frame_count(1_001, 30), 31);
    }

    #[test]
    fn params_reject_empty_output_path() {
        let params = EncoderBridgeSyntheticParams {
            ffmpeg_path: None,
            output_path: Some(" ".to_string()),
            width: Some(640),
            height: Some(360),
            fps: Some(30),
            duration_ms: Some(2_000),
            bitrate_kbps: Some(2_000),
        };

        assert!(EncoderBridgeSettings::from_params(params).is_err());
    }

    #[test]
    fn params_accept_4k30_recording_profile_bitrate() {
        let params = EncoderBridgeSyntheticParams {
            ffmpeg_path: None,
            output_path: Some("/tmp/bridge-4k30.mp4".to_string()),
            width: Some(3840),
            height: Some(2160),
            fps: Some(30),
            duration_ms: Some(2_000),
            bitrate_kbps: Some(30_000),
        };

        let settings = EncoderBridgeSettings::from_params(params).expect("4K30 bridge settings");

        assert_eq!(settings.width, 3840);
        assert_eq!(settings.height, 2160);
        assert_eq!(settings.fps, 30);
        assert_eq!(settings.bitrate_kbps, 30_000);
    }

    // Plan 026 S1: the writer schedule must NEVER silently compress the video
    // timeline. Simulates the loop arithmetic against a compositor slower than
    // the target fps (the exact shape that produced audio drifting ~0.7s/min on
    // macOS and ~8% timeline compression in the first Windows artifact): every
    // on-schedule tick waits ~34ms for a fresh 29.4fps frame, so the loop
    // overruns its 33.33ms deadline every single iteration. With the absolute
    // schedule + zero-wait catch-up the emitted frame count must track wall
    // time; the old re-anchor design fails this by ~1.3% (≈780ms over 60s).
    #[test]
    fn bridge_schedule_never_compresses_under_a_slow_compositor() {
        let interval = Duration::from_nanos(1_000_000_000 / 30);
        let fresh_wait = Duration::from_micros(34_000); // 29.4fps compositor
        let catchup_cost = Duration::from_millis(2); // instant repeat + write

        let mut wall = Duration::ZERO;
        let mut next_frame_at = Duration::ZERO;
        let mut frames = 0_u64;
        let simulated = Duration::from_secs(60);

        while wall < simulated {
            let lag = wall.saturating_sub(next_frame_at);
            let plan = plan_bridge_tick(lag, interval);
            assert_eq!(
                plan.reanchor_skipped_intervals, 0,
                "a merely-slow compositor must never trigger the stall gap"
            );
            if wall < next_frame_at {
                wall = next_frame_at; // sleep to the deadline
            }
            next_frame_at += interval;
            wall += if plan.skip_fresh_wait {
                catchup_cost
            } else {
                fresh_wait
            };
            frames += 1;
        }

        let timeline = interval * frames as u32;
        let drift = timeline.abs_diff(wall);
        assert!(
            drift <= Duration::from_millis(100),
            "video timeline drifted {}ms from wall clock over 60s (frames {frames})",
            drift.as_millis()
        );
    }

    #[test]
    fn bridge_schedule_stall_gap_is_explicit_and_wall_true() {
        let interval = Duration::from_nanos(1_000_000_000 / 30);

        // Sub-threshold lag: catch up with repeats, never drop intervals.
        let behind = plan_bridge_tick(Duration::from_millis(500), interval);
        assert!(behind.skip_fresh_wait);
        assert_eq!(behind.reanchor_skipped_intervals, 0);

        // On schedule: normal fresh-frame wait.
        let on_time = plan_bridge_tick(Duration::ZERO, interval);
        assert!(!on_time.skip_fresh_wait);
        assert_eq!(on_time.reanchor_skipped_intervals, 0);

        // Pathological stall (app nap): drop WHOLE intervals as an explicit,
        // counted gap so PTS stay wall-true instead of compressing.
        let raw_stalled = plan_bridge_tick(Duration::from_secs(5), interval);
        assert!(raw_stalled.skip_fresh_wait);
        assert_eq!(raw_stalled.reanchor_skipped_intervals, 150);

        let raw_just_below_threshold = plan_bridge_tick(
            ENCODER_BRIDGE_STALL_REANCHOR_THRESHOLD - Duration::from_nanos(1),
            interval,
        );
        assert_eq!(raw_just_below_threshold.reanchor_skipped_intervals, 0);
        let raw_at_threshold = plan_bridge_tick(ENCODER_BRIDGE_STALL_REANCHOR_THRESHOLD, interval);
        assert!(raw_at_threshold.reanchor_skipped_intervals > 0);

        let timestamped_stalled = plan_bridge_tick(Duration::from_secs(5), interval);
        assert!(timestamped_stalled.skip_fresh_wait);
        assert_eq!(timestamped_stalled.reanchor_skipped_intervals, 150); // 5s / 33.33ms
    }
}

#[cfg(test)]
mod recording_degraded_message_tests {
    use super::recording_degraded_message;

    #[test]
    fn record_only_copy_never_mentions_a_stream_and_has_no_whitespace_runs() {
        let record_only = recording_degraded_message(false, 4.2, 30);
        assert!(!record_only.to_ascii_lowercase().contains("stream"));
        assert!(record_only.contains("4 fps") && record_only.contains("30 fps"));
        assert!(record_only.contains("Output settings"));
        let streaming = recording_degraded_message(true, 8.0, 30);
        assert!(!streaming.contains("The stream continues"));
        assert!(streaming.contains("Check each destination for stream health"));
        for message in [record_only, streaming] {
            assert!(
                !message.contains("  "),
                "line-continuation whitespace leaked: {message}"
            );
        }
    }
}
